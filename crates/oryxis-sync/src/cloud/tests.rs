//! Each provider's API played on this machine, with the semantics the
//! round depends on (a missing file, the compare-and-swap, the token
//! renewal), and the round run against it from real vaults.
//!
//! Played from the providers' documentation, not recorded from them: no
//! test here proves a provider behaves so (the owner's QA does), only
//! that the round does the right thing when it does.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use oryxis_core::models::connection::Connection;
use oryxis_vault::VaultStore;
use serde_json::{json, Value};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

use super::*;

const SECRET: [u8; 32] = [7u8; 32];
/// The vault folder most tests sync in.
const FOLDER: &str = "work";

fn snapshot_in(folder: &str) -> String {
    file_in(folder, SNAPSHOT_NAME)
}

fn vault_with(labels: &[&str]) -> Arc<Mutex<VaultStore>> {
    let tmp = NamedTempFile::new().unwrap();
    let path = tmp.path().to_path_buf();
    std::mem::forget(tmp);
    let mut vault = VaultStore::open(&path).unwrap();
    vault.set_master_password("test").unwrap();
    for label in labels {
        vault.save_connection(&Connection::new(*label, "10.0.0.1"), None).unwrap();
    }
    Arc::new(Mutex::new(vault))
}

fn labels(vault: &Arc<Mutex<VaultStore>>) -> Vec<String> {
    let mut labels: Vec<String> = vault.lock().unwrap().list_connections().unwrap().into_iter().map(|c| c.label).collect();
    labels.sort();
    labels
}

/// What the played provider holds, and what it saw.
#[derive(Default)]
struct World {
    /// OneDrive / Dropbox: path below the app folder -> (version, bytes).
    files: HashMap<String, (u64, Vec<u8>)>,
    /// OneDrive / Dropbox: the folders made in the app folder. A file
    /// goes only into one of them (no parent is made for an upload).
    folders: HashSet<String>,
    /// GitHub: object store and the branch head.
    blobs: HashMap<String, Vec<u8>>,
    trees: HashMap<String, HashMap<String, String>>,
    commits: HashMap<String, (String, Option<String>)>,
    head: Option<String>,
    next: u64,
    /// Writes of the snapshot that landed.
    snapshot_writes: usize,
    /// Set: the next snapshot write finds THIS (path, bytes) written
    /// first by another device: it loses when the path is its own.
    interfere: Option<(String, Vec<u8>)>,
    /// Token requests seen, in order, and whether an API request came
    /// before the renewed grant was saved.
    token_requests: Vec<String>,
    api_before_save: bool,
    /// The token endpoint refuses every renewal.
    refuse_renewal: bool,
    /// The next API request is refused as unauthorized (an access token
    /// the service no longer takes: a laptop that slept past its end).
    reject_once: bool,
    /// Refresh tokens already spent: GitHub and Microsoft retire one at
    /// its first use.
    spent: Vec<String>,
}

impl World {
    fn id(&mut self, kind: &str) -> String {
        self.next += 1;
        format!("{kind}{}", self.next)
    }

    fn put_file(&mut self, name: &str, bytes: Vec<u8>) {
        let version = self.next + 1;
        self.next = version;
        self.files.insert(name.to_owned(), (version, bytes));
    }

    /// GitHub: a commit of `files` on the head, the head moved to it.
    fn commit(&mut self, files: &[(&str, Vec<u8>)]) {
        let mut tree = match &self.head {
            Some(head) => self.trees[&self.commits[head].0].clone(),
            None => HashMap::new(),
        };
        for (name, bytes) in files {
            let blob = self.id("b");
            self.blobs.insert(blob.clone(), bytes.clone());
            tree.insert((*name).to_owned(), blob);
        }
        let tree_id = self.id("t");
        self.trees.insert(tree_id.clone(), tree);
        let commit = self.id("c");
        self.commits.insert(commit.clone(), (tree_id, self.head.clone()));
        self.head = Some(commit);
    }

    /// The folder a file goes into exists (OneDrive / Dropbox).
    fn parent_made(&self, path: &str) -> bool {
        path.split_once('/').is_none_or(|(folder, _)| self.folders.contains(folder))
    }

    /// Another device's write, if one is armed, before this one lands.
    fn interfere_now(&mut self) {
        if let Some((path, theirs)) = self.interfere.take() {
            if let Some((folder, _)) = path.split_once('/') {
                self.folders.insert(folder.to_owned());
            }
            self.put_file(&path, theirs);
        }
    }

    fn github_file(&self, commit: &str, name: &str) -> Option<Vec<u8>> {
        let (tree, _) = self.commits.get(commit)?;
        self.blobs.get(self.trees.get(tree)?.get(name)?).cloned()
    }
}

struct Played {
    world: Arc<Mutex<World>>,
    saved: Arc<AtomicBool>,
    base: String,
}

fn bearer_ok(headers: &HeaderMap) -> bool {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("Bearer at-"))
}

fn reply(status: StatusCode, body: Value) -> Response {
    (status, [("content-type", "application/json")], body.to_string()).into_response()
}

async fn serve(provider: Provider) -> Played {
    let world = Arc::new(Mutex::new(World::default()));
    let saved = Arc::new(AtomicBool::new(true));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let handler = {
        let world = Arc::clone(&world);
        let saved = Arc::clone(&saved);
        let base = base.clone();
        move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
            let world = Arc::clone(&world);
            let saved = Arc::clone(&saved);
            let base = base.clone();
            async move {
                let mut w = world.lock().unwrap();
                let path = uri.path().to_owned();
                if path == "/token" {
                    let form = String::from_utf8_lossy(&body).to_string();
                    w.token_requests.push(form.clone());
                    let spent = form.split('&').find_map(|p| p.strip_prefix("refresh_token=")).map(str::to_owned);
                    if w.refuse_renewal || spent.as_ref().is_some_and(|t| w.spent.contains(t)) {
                        return reply(StatusCode::BAD_REQUEST, json!({ "error": "invalid_grant", "error_description": "revoked" }));
                    }
                    w.spent.extend(spent);
                    // The renewed grant is not saved yet: an API request
                    // before the app saves it is the bug this records.
                    saved.store(false, Ordering::SeqCst);
                    let n = w.id("");
                    return reply(StatusCode::OK, json!({ "access_token": format!("at-{n}"), "refresh_token": format!("rt-{n}"), "expires_in": 3600 }));
                }
                if path.starts_with("/download/") {
                    let name = path.trim_start_matches("/download/");
                    return match w.files.get(name) {
                        Some((_, bytes)) => (StatusCode::OK, bytes.clone()).into_response(),
                        None => StatusCode::NOT_FOUND.into_response(),
                    };
                }
                if !saved.load(Ordering::SeqCst) {
                    w.api_before_save = true;
                }
                if !bearer_ok(&headers) || std::mem::take(&mut w.reject_once) {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                match provider {
                    Provider::OneDrive => onedrive(&mut w, &base, &method, &uri, &headers, body),
                    Provider::Dropbox => dropbox(&mut w, &uri, &headers, body),
                    Provider::GitHub => github(&mut w, &method, &uri, body),
                }
            }
        }
    };
    let app = axum::Router::new().fallback(handler);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Played { world, saved, base }
}

fn onedrive(w: &mut World, base: &str, method: &Method, uri: &Uri, headers: &HeaderMap, body: Bytes) -> Response {
    let path = uri.path();
    let Some(rest) = path.strip_prefix("/me/drive/special/approot") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if rest.is_empty() {
        return reply(StatusCode::OK, json!({ "id": "root", "parentReference": { "driveId": "drive-1" } }));
    }
    if rest == "/children" {
        return match method.as_str() {
            "POST" => {
                let posted: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let name = posted["name"].as_str().unwrap_or_default().to_owned();
                assert!(posted["folder"].is_object() && posted["@microsoft.graph.conflictBehavior"] == "fail");
                if !w.folders.insert(name.clone()) {
                    return reply(StatusCode::CONFLICT, json!({ "error": { "code": "nameAlreadyExists" } }));
                }
                reply(StatusCode::CREATED, json!({ "name": name, "folder": {} }))
            }
            _ => {
                let mut names: Vec<&String> = w.folders.iter().collect();
                names.sort();
                // One page, then a second through the next link, so the
                // listing is seen to follow it.
                let (page, next) = if uri.query().is_some_and(|q| q.contains("skip")) { (&names[1.min(names.len())..], None) } else {
                    (&names[..1.min(names.len())], (names.len() > 1).then(|| format!("{base}/me/drive/special/approot/children?skip")))
                };
                let mut value: Vec<Value> = page.iter().map(|n| json!({ "name": n, "folder": { "childCount": 2 } })).collect();
                value.push(json!({ "name": "stray.txt", "file": {} }));
                let mut answer = json!({ "value": value });
                if let Some(next) = next {
                    answer["@odata.nextLink"] = json!(next);
                }
                reply(StatusCode::OK, answer)
            }
        };
    }
    let rest = rest.strip_prefix(":/").unwrap_or(rest);
    let (name, content) = match rest.strip_suffix(":/content") {
        Some(name) => (name.to_owned(), true),
        None => (rest.to_owned(), false),
    };
    match (method.as_str(), content) {
        ("GET", false) => match w.files.get(&name) {
            Some((version, _)) => reply(
                StatusCode::OK,
                json!({ "eTag": format!("\"{version}\""), "@microsoft.graph.downloadUrl": format!("{base}/download/{name}") }),
            ),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        ("PUT", true) => {
            if !w.parent_made(&name) {
                return reply(StatusCode::NOT_FOUND, json!({ "error": { "code": "itemNotFound" } }));
            }
            if name.ends_with(SNAPSHOT_NAME) {
                w.interfere_now();
            }
            let current = w.files.get(&name).map(|(v, _)| format!("\"{v}\""));
            let create_only = uri.query().is_some_and(|q| q.contains("conflictBehavior=fail"));
            if create_only && current.is_some() {
                return reply(StatusCode::CONFLICT, json!({ "error": { "code": "nameAlreadyExists" } }));
            }
            if let Some(expected) = headers.get("if-match").and_then(|v| v.to_str().ok()) {
                if current.as_deref() != Some(expected) {
                    return reply(StatusCode::PRECONDITION_FAILED, json!({ "error": { "code": "resourceModified" } }));
                }
            }
            if name.ends_with(SNAPSHOT_NAME) {
                w.snapshot_writes += 1;
            }
            w.put_file(&name, body.to_vec());
            reply(StatusCode::CREATED, json!({ "name": name }))
        }
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

fn dropbox(w: &mut World, uri: &Uri, headers: &HeaderMap, body: Bytes) -> Response {
    // A content call carries its argument in a header, an RPC call in
    // its body.
    let arg: Value = headers
        .get("dropbox-api-arg")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| serde_json::from_str(v).ok())
        .unwrap_or_else(|| serde_json::from_slice(&body).unwrap_or(Value::Null));
    let name = arg["path"].as_str().unwrap_or_default().trim_start_matches('/').to_owned();
    match uri.path() {
        "/2/files/download" => match w.files.get(&name) {
            Some((version, bytes)) => {
                let result = json!({ "name": name, "rev": format!("r{version}") }).to_string();
                (StatusCode::OK, [("dropbox-api-result", result)], bytes.clone()).into_response()
            }
            None => reply(StatusCode::CONFLICT, json!({ "error_summary": "path/not_found/." })),
        },
        "/2/files/create_folder_v2" => {
            assert_eq!(arg["autorename"], false);
            if !w.folders.insert(name.clone()) {
                return reply(StatusCode::CONFLICT, json!({ "error_summary": "path/conflict/folder/." }));
            }
            reply(StatusCode::OK, json!({ "metadata": { "name": name } }))
        }
        "/2/files/list_folder" | "/2/files/list_folder/continue" => {
            let mut names: Vec<String> = w.folders.iter().cloned().collect();
            names.sort();
            // Two pages, so the cursor is seen to be followed.
            let first = uri.path() == "/2/files/list_folder";
            if first {
                assert_eq!(arg["path"], "", "the app folder's root is the empty path");
            }
            let split = 1.min(names.len());
            let page = if first { &names[..split] } else { &names[split..] };
            let mut entries: Vec<Value> = page.iter().map(|n| json!({ ".tag": "folder", "name": n })).collect();
            entries.push(json!({ ".tag": "file", "name": "stray.txt" }));
            reply(StatusCode::OK, json!({ "entries": entries, "cursor": "c1", "has_more": first && names.len() > 1 }))
        }
        "/2/files/upload" => {
            if !w.parent_made(&name) {
                return reply(StatusCode::CONFLICT, json!({ "error_summary": "path/not_found/." }));
            }
            if name.ends_with(SNAPSHOT_NAME) {
                w.interfere_now();
            }
            let current = w.files.get(&name).map(|(v, _)| format!("r{v}"));
            let mode = &arg["mode"];
            let refused = if mode == "add" {
                current.is_some()
            } else if mode[".tag"] == "update" {
                current.as_deref() != mode["update"].as_str()
            } else {
                false
            };
            if refused {
                return reply(StatusCode::CONFLICT, json!({ "error_summary": "path/conflict/file/." }));
            }
            if name.ends_with(SNAPSHOT_NAME) {
                w.snapshot_writes += 1;
            }
            w.put_file(&name, body.to_vec());
            reply(StatusCode::OK, json!({ "name": name }))
        }
        "/2/users/get_current_account" => {
            reply(StatusCode::OK, json!({ "account_id": "dbid:me", "email": "me@example.com", "name": { "display_name": "Me" } }))
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn github(w: &mut World, method: &Method, uri: &Uri, body: Bytes) -> Response {
    let path = uri.path();
    let posted: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let b64 = base64::engine::general_purpose::STANDARD;
    match (method.as_str(), path) {
        ("GET", "/user") => reply(StatusCode::OK, json!({ "id": 42, "login": "me" })),
        ("GET", "/user/installations") => reply(StatusCode::OK, json!({ "total_count": 1, "installations": [{ "id": 9 }] })),
        ("GET", "/user/installations/9/repositories") => reply(
            StatusCode::OK,
            json!({ "total_count": 2, "repositories": [
                { "full_name": "me/vault", "private": true },
                { "full_name": "me/../evil", "private": true },
            ] }),
        ),
        ("GET", "/repos/me/vault") => reply(StatusCode::OK, json!({ "default_branch": "main", "private": true })),
        ("GET", "/repos/me/vault/git/ref/heads/main") => match &w.head {
            Some(head) => reply(StatusCode::OK, json!({ "object": { "sha": head } })),
            None => reply(StatusCode::CONFLICT, json!({ "message": "Git Repository is empty." })),
        },
        ("PUT", p) if p.starts_with("/repos/me/vault/contents/") => {
            let name = p.trim_start_matches("/repos/me/vault/contents/");
            if w.head.is_some() {
                return reply(StatusCode::UNPROCESSABLE_ENTITY, json!({ "message": "\"sha\" wasn't supplied." }));
            }
            let bytes = b64.decode(posted["content"].as_str().unwrap_or_default()).unwrap();
            w.snapshot_writes += 1;
            w.commit(&[(name, bytes)]);
            reply(StatusCode::CREATED, json!({ "content": { "name": name } }))
        }
        ("GET", p) if p.starts_with("/repos/me/vault/contents/") => {
            let name = p.trim_start_matches("/repos/me/vault/contents/");
            let commit = uri.query().and_then(|q| q.strip_prefix("ref=")).unwrap_or_default();
            match w.github_file(commit, name) {
                Some(bytes) => (StatusCode::OK, bytes).into_response(),
                None => StatusCode::NOT_FOUND.into_response(),
            }
        }
        ("POST", "/repos/me/vault/git/blobs") => {
            let content = posted["content"].as_str().unwrap_or_default();
            let bytes = if posted["encoding"] == "base64" { b64.decode(content).unwrap() } else { content.as_bytes().to_vec() };
            let id = w.id("b");
            w.blobs.insert(id.clone(), bytes);
            reply(StatusCode::CREATED, json!({ "sha": id }))
        }
        ("GET", p) if p.starts_with("/repos/me/vault/git/commits/") => {
            let id = p.trim_start_matches("/repos/me/vault/git/commits/");
            match w.commits.get(id) {
                Some((tree, _)) => reply(StatusCode::OK, json!({ "tree": { "sha": tree } })),
                None => StatusCode::NOT_FOUND.into_response(),
            }
        }
        ("POST", "/repos/me/vault/git/trees") => {
            let mut tree = w.trees.get(posted["base_tree"].as_str().unwrap_or_default()).cloned().unwrap_or_default();
            for entry in posted["tree"].as_array().cloned().unwrap_or_default() {
                tree.insert(entry["path"].as_str().unwrap().to_owned(), entry["sha"].as_str().unwrap().to_owned());
            }
            let id = w.id("t");
            w.trees.insert(id.clone(), tree);
            reply(StatusCode::CREATED, json!({ "sha": id }))
        }
        ("POST", "/repos/me/vault/git/commits") => {
            let id = w.id("c");
            let parent = posted["parents"][0].as_str().map(str::to_owned);
            w.commits.insert(id.clone(), (posted["tree"].as_str().unwrap().to_owned(), parent));
            reply(StatusCode::CREATED, json!({ "sha": id }))
        }
        ("GET", p) if p.starts_with("/repos/me/vault/git/trees/") => {
            assert_eq!(uri.query(), Some("recursive=1"));
            let commit = p.trim_start_matches("/repos/me/vault/git/trees/");
            let Some((tree, _)) = w.commits.get(commit) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            // A flat map of paths: the folders a recursive listing shows
            // as trees of their own are implied.
            let mut entries: Vec<Value> = w.trees[tree].keys().map(|path| json!({ "path": path, "type": "blob" })).collect();
            entries.push(json!({ "path": "notes", "type": "tree" }));
            entries.push(json!({ "path": "notes/readme.md", "type": "blob" }));
            reply(StatusCode::OK, json!({ "tree": entries, "truncated": false }))
        }
        ("PATCH", "/repos/me/vault/git/refs/heads/main") => {
            if let Some((path, theirs)) = w.interfere.take() {
                w.commit(&[(path.as_str(), theirs)]);
            }
            let commit = posted["sha"].as_str().unwrap_or_default().to_owned();
            let parent = w.commits.get(&commit).and_then(|(_, p)| p.clone());
            if posted["force"] != false || parent != w.head {
                return reply(StatusCode::UNPROCESSABLE_ENTITY, json!({ "message": "Update is not a fast forward" }));
            }
            w.snapshot_writes += 1;
            w.head = Some(commit);
            reply(StatusCode::OK, json!({ "object": { "sha": w.head } }))
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

fn app_for(provider: Provider, base: &str) -> App {
    App {
        provider,
        client_id: "test-app".into(),
        slug: Some("oryxis-test".into()),
        endpoints: Endpoints {
            authorize: format!("{base}/authorize"),
            token: format!("{base}/token"),
            device: format!("{base}/device"),
            api: base.to_owned(),
            content: base.to_owned(),
        },
    }
}

fn place_for(provider: Provider) -> Place {
    match provider {
        Provider::GitHub => Place::Repository("me/vault".into()),
        _ => Place::AppFolder,
    }
}

/// A grant whose access token is fresh: no renewal on the way.
fn fresh_grant() -> SharedGrant {
    let tokens = oryxis_oauth::token::parse(br#"{"access_token":"at-0","expires_in":3600}"#).unwrap();
    let mut grant = Grant::from_tokens(tokens);
    grant.mark_saved();
    Arc::new(Mutex::new(Some(grant)))
}

async fn round(played: &Played, provider: Provider, grant: &SharedGrant, vault: &Arc<Mutex<VaultStore>>) -> Result<usize, CloudError> {
    round_in(played, provider, grant, vault, FOLDER).await
}

async fn round_in(
    played: &Played,
    provider: Provider,
    grant: &SharedGrant,
    vault: &Arc<Mutex<VaultStore>>,
    folder: &str,
) -> Result<usize, CloudError> {
    let app = app_for(provider, &played.base);
    let saved = Arc::clone(&played.saved);
    let save = move |_: &str| {
        saved.store(true, Ordering::SeqCst);
        Ok(())
    };
    let auth = Auth { app: &app, grant, save: &save };
    let target = Target { place: place_for(provider), folder: folder.to_owned() };
    sync_round(&target, &auth, Arc::clone(vault), SECRET, "test-device").await
}

async fn a_second_vault_reads_what_the_first_wrote(provider: Provider) {
    let played = serve(provider).await;
    let grant = fresh_grant();
    let first = vault_with(&["alpha"]);
    round(&played, provider, &grant, &first).await.unwrap();
    // GitHub's empty repository takes a seed commit first.
    let written = played.world.lock().unwrap().snapshot_writes;
    assert!(written >= 1);

    let second = vault_with(&[]);
    let pulled = round(&played, provider, &grant, &second).await.unwrap();
    assert!(pulled > 0);
    assert_eq!(labels(&second), vec!["alpha"]);

    // Nothing new on either side: no write at all (the signature beside
    // the snapshot already says this vault).
    round(&played, provider, &grant, &second).await.unwrap();
    round(&played, provider, &grant, &first).await.unwrap();
    assert_eq!(played.world.lock().unwrap().snapshot_writes, written, "an unchanged vault writes nothing");
}

async fn a_lost_compare_and_swap_merges_again(provider: Provider) {
    let played = serve(provider).await;
    let grant = fresh_grant();
    // Something is there already.
    round(&played, provider, &grant, &vault_with(&["charlie"])).await.unwrap();
    // Between this device's read and its write, another one writes: a
    // device that holds charlie too and added echo.
    let other = vault_with(&["echo"]);
    let current = {
        let world = played.world.lock().unwrap();
        match &world.head {
            Some(head) => world.github_file(head, &snapshot_in(FOLDER)),
            None => world.files.get(&snapshot_in(FOLDER)).map(|(_, bytes)| bytes.clone()),
        }
        .unwrap()
    };
    crate::merge_snapshot(&other, &current, &SECRET).unwrap();
    played.world.lock().unwrap().interfere = Some((snapshot_in(FOLDER), crate::build_full_snapshot(&other, &SECRET).unwrap()));
    let mine = vault_with(&["alpha"]);
    round(&played, provider, &grant, &mine).await.unwrap();
    assert_eq!(labels(&mine), vec!["alpha", "charlie", "echo"], "the other device's write was merged, not flattened");

    let reader = vault_with(&[]);
    round(&played, provider, &grant, &reader).await.unwrap();
    assert_eq!(labels(&reader), vec!["alpha", "charlie", "echo"]);
}

async fn a_renewed_grant_is_saved_before_it_is_used(provider: Provider) {
    let played = serve(provider).await;
    let grant: SharedGrant = Arc::new(Mutex::new(Grant::from_stored(r#"{"refresh_token":"rt-old"}"#)));
    round(&played, provider, &grant, &vault_with(&["alpha"])).await.unwrap();
    let world = played.world.lock().unwrap();
    assert_eq!(world.token_requests.len(), 1, "one renewal for the whole round");
    assert!(world.token_requests[0].contains("refresh_token=rt-old") && world.token_requests[0].contains("grant_type=refresh_token"));
    assert!(!world.api_before_save, "the API was called before the renewed grant was saved");
    let stored = grant.lock().unwrap().as_ref().unwrap().stored();
    assert!(stored.contains("rt-") && !stored.contains("rt-old"), "the rotated refresh token is the one kept");
}

async fn a_withdrawn_grant_asks_for_a_new_sign_in(provider: Provider) {
    let played = serve(provider).await;
    played.world.lock().unwrap().refuse_renewal = true;
    let grant: SharedGrant = Arc::new(Mutex::new(Grant::from_stored(r#"{"refresh_token":"rt-old"}"#)));
    let refused = round(&played, provider, &grant, &vault_with(&["alpha"])).await.unwrap_err();
    assert_eq!(refused, CloudError::SignInAgain);
    assert_eq!(played.world.lock().unwrap().snapshot_writes, 0);
}

/// A refused ACCESS token (a laptop that slept past its end) renews once
/// and the round goes on; the grant is kept, never dropped.
async fn a_refused_access_token_renews_and_keeps_the_grant(provider: Provider) {
    let played = serve(provider).await;
    let tokens = oryxis_oauth::token::parse(br#"{"access_token":"at-0","refresh_token":"rt-first","expires_in":3600}"#).unwrap();
    let grant: SharedGrant = Arc::new(Mutex::new(Some(Grant::from_tokens(tokens))));
    played.world.lock().unwrap().reject_once = true;
    round(&played, provider, &grant, &vault_with(&["alpha"])).await.unwrap();
    assert_eq!(played.world.lock().unwrap().token_requests.len(), 1, "one renewal after the refusal");
    assert!(grant.lock().unwrap().is_some(), "the grant survives a refused access token");
}

/// Two tasks needing a renewal at once (a round and the repository list)
/// renew ONCE: the refresh token is retired at its first use, so the
/// second would otherwise spend a dead one and lose the sign-in.
async fn concurrent_renewals_spend_the_refresh_token_once(provider: Provider) {
    let played = serve(provider).await;
    let grant: SharedGrant = Arc::new(Mutex::new(Grant::from_stored(r#"{"refresh_token":"rt-old"}"#)));
    let app = app_for(provider, &played.base);
    let noop = |_: &str| Ok(());
    let auth = Auth { app: &app, grant: &grant, save: &noop };
    let (a, b) = tokio::join!(auth.bearer(), auth.bearer());
    assert!(a.is_ok() && b.is_ok(), "{a:?} {b:?}");
    assert_eq!(played.world.lock().unwrap().token_requests.len(), 1);
}

/// Two vaults on one account, each in its folder: neither reads the
/// other's records, a write into the other folder between a read and a
/// write never makes a round merge them, and the listing names both.
async fn two_vaults_share_an_account_in_two_folders(provider: Provider) {
    let played = serve(provider).await;
    let grant = fresh_grant();
    let work = vault_with(&["alpha"]);
    let home = vault_with(&["beta"]);
    round_in(&played, provider, &grant, &work, "work").await.unwrap();
    round_in(&played, provider, &grant, &home, "home").await.unwrap();

    // While work writes again, home's device writes too. On GitHub the
    // head moved: work loses the swap, reads again, and writes on top.
    let other_home = vault_with(&["gamma"]);
    let current = {
        let world = played.world.lock().unwrap();
        match &world.head {
            Some(head) => world.github_file(head, &snapshot_in("home")),
            None => world.files.get(&snapshot_in("home")).map(|(_, bytes)| bytes.clone()),
        }
        .unwrap()
    };
    crate::merge_snapshot(&other_home, &current, &SECRET).unwrap();
    played.world.lock().unwrap().interfere = Some((snapshot_in("home"), crate::build_full_snapshot(&other_home, &SECRET).unwrap()));
    work.lock().unwrap().save_connection(&Connection::new("delta", "10.0.0.2"), None).unwrap();
    round_in(&played, provider, &grant, &work, "work").await.unwrap();
    assert_eq!(labels(&work), vec!["alpha", "delta"], "the other folder's write stays out");

    let reader = vault_with(&[]);
    round_in(&played, provider, &grant, &reader, "work").await.unwrap();
    assert_eq!(labels(&reader), vec!["alpha", "delta"]);
    let reader = vault_with(&[]);
    round_in(&played, provider, &grant, &reader, "home").await.unwrap();
    assert_eq!(labels(&reader), vec!["beta", "gamma"]);

    let app = app_for(provider, &played.base);
    let noop = |_: &str| Ok(());
    let listed = folders(&place_for(provider), &Auth { app: &app, grant: &grant, save: &noop }).await.unwrap();
    assert_eq!(listed, vec!["home", "work"], "files and other folders are not vault folders");
}

#[test]
fn a_folder_is_one_lower_case_segment() {
    for good in ["work", "my-vault", "a.b", "x_1", "v", "console", "com10", "com", "lpt"] {
        assert!(check_folder(good).is_ok(), "{good}");
    }
    let long = "a".repeat(MAX_FOLDER + 1);
    for bad in ["con", "nul.txt", "com1", "lpt9", "aux", "desktop.ini", "a_vti_b", "", ".", "..", ".hidden", "trailing.", "Work", "a/b", "a\\b", "a b", "caf\u{e9}", long.as_str()] {
        assert!(check_folder(bad).is_err(), "{bad:?}");
    }
    assert_eq!(folder_typed("Meu Cofre/Pessoal"), "meu-cofrepessoal");
    assert_eq!(folder_typed("Família"), "familia");
    assert_eq!(folder_from_name("  Trabalho -- Cliente X. "), "trabalho-cliente-x");
    assert_eq!(folder_from_name("工作"), FALLBACK_FOLDER);
    assert_eq!(folder_from_name("..."), FALLBACK_FOLDER);
    assert_eq!(folder_from_name("CON"), FALLBACK_FOLDER, "a device name falls back");
    for name in ["Pessoal", "工作", "a".repeat(200).as_str(), "-.-"] {
        assert!(check_folder(&folder_from_name(name)).is_ok(), "{name}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn onedrive_rounds() {
    a_second_vault_reads_what_the_first_wrote(Provider::OneDrive).await;
    a_lost_compare_and_swap_merges_again(Provider::OneDrive).await;
    a_renewed_grant_is_saved_before_it_is_used(Provider::OneDrive).await;
    a_withdrawn_grant_asks_for_a_new_sign_in(Provider::OneDrive).await;
    a_refused_access_token_renews_and_keeps_the_grant(Provider::OneDrive).await;
    concurrent_renewals_spend_the_refresh_token_once(Provider::OneDrive).await;
    two_vaults_share_an_account_in_two_folders(Provider::OneDrive).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dropbox_rounds() {
    a_second_vault_reads_what_the_first_wrote(Provider::Dropbox).await;
    a_lost_compare_and_swap_merges_again(Provider::Dropbox).await;
    a_renewed_grant_is_saved_before_it_is_used(Provider::Dropbox).await;
    a_withdrawn_grant_asks_for_a_new_sign_in(Provider::Dropbox).await;
    a_refused_access_token_renews_and_keeps_the_grant(Provider::Dropbox).await;
    concurrent_renewals_spend_the_refresh_token_once(Provider::Dropbox).await;
    two_vaults_share_an_account_in_two_folders(Provider::Dropbox).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn github_rounds() {
    a_second_vault_reads_what_the_first_wrote(Provider::GitHub).await;
    a_lost_compare_and_swap_merges_again(Provider::GitHub).await;
    a_renewed_grant_is_saved_before_it_is_used(Provider::GitHub).await;
    a_withdrawn_grant_asks_for_a_new_sign_in(Provider::GitHub).await;
    a_refused_access_token_renews_and_keeps_the_grant(Provider::GitHub).await;
    concurrent_renewals_spend_the_refresh_token_once(Provider::GitHub).await;
    two_vaults_share_an_account_in_two_folders(Provider::GitHub).await;
}

/// An empty repository: its first commit goes through the contents API,
/// the round reads again and commits the snapshot WITH its signature,
/// and the branch is only ever moved forward.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn github_starts_an_empty_repository_and_keeps_a_linear_history() {
    let played = serve(Provider::GitHub).await;
    let grant = fresh_grant();
    round(&played, Provider::GitHub, &grant, &vault_with(&["alpha"])).await.unwrap();
    let world = played.world.lock().unwrap();
    let head = world.head.clone().unwrap();
    assert!(world.github_file(&head, &snapshot_in(FOLDER)).is_some());
    assert!(world.github_file(&head, &file_in(FOLDER, SIGNATURE_NAME)).is_some(), "the signature rides the snapshot's commit");
    let mut depth = 0;
    let mut at = Some(head);
    while let Some(commit) = at {
        depth += 1;
        at = world.commits[&commit].1.clone();
    }
    assert_eq!(depth, 2, "the seed commit, then the snapshot with its signature");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn accounts_and_repositories_are_read() {
    for provider in Provider::ALL {
        let played = serve(provider).await;
        let app = app_for(provider, &played.base);
        let account = account(&app, "at-0", None).await.unwrap();
        let expected = match provider {
            Provider::OneDrive => "drive-1",
            Provider::Dropbox => "dbid:me",
            Provider::GitHub => "42",
        };
        assert_eq!(account.id, expected);
    }
    let played = serve(Provider::GitHub).await;
    let app = app_for(Provider::GitHub, &played.base);
    let grant = fresh_grant();
    let noop = |_: &str| Ok(());
    let repos = repositories(&Auth { app: &app, grant: &grant, save: &noop }).await.unwrap();
    assert_eq!(repos, vec![Repository { full_name: "me/vault".into(), private: true }], "a name that is not a repository is dropped");
}

#[test]
fn a_grant_round_trips_through_the_vault_text() {
    let tokens = oryxis_oauth::token::parse(br#"{"access_token":"at","refresh_token":"rt","expires_in":60}"#).unwrap();
    let grant = Grant::from_tokens(tokens);
    assert!(!grant.is_saved());
    let stored = grant.stored();
    assert!(!stored.contains("\"at\""), "with a refresh token, the access token is not kept");
    let back = Grant::from_stored(&stored).unwrap();
    assert!(back.usable_access().is_none(), "read back, it is renewed before use");

    // GitHub without expiring tokens: the access token IS the grant.
    let lone = Grant::from_tokens(oryxis_oauth::token::parse(br#"{"access_token":"ghu_x"}"#).unwrap());
    let back = Grant::from_stored(&lone.stored()).unwrap();
    assert_eq!(back.usable_access().as_deref().map(String::as_str), Some("ghu_x"));
    assert!(Grant::from_stored("{}").is_none());
    assert!(format!("{back:?}").contains("<redacted>"));
    let _: Zeroizing<String> = back.stored();
}
