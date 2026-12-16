//! Dropbox, in the app's own folder (`Apps/Oryxis`), one folder per
//! vault inside it: an "App folder" app reaches nothing else, and its
//! paths start at that folder.
//!
//! The write is guarded by the rev the read saw (`mode: update` with
//! `strict_conflict`, a `path/conflict` 409 when another device wrote
//! since), and a first write may only create (`mode: add`, no
//! autorename). Dropbox reports a missing file as a 409 too
//! (`path/not_found`), told apart by its `error_summary`.

use serde::Deserialize;
use serde_json::json;

use super::http::{self, Client, transport};
use super::{Account, App, CloudError, LIST_PAGES, MAX_SIGNATURE, MAX_SNAPSHOT, Remote, SIGNATURE_NAME, SNAPSHOT_NAME, Version, Wrote, file_in};

const SCOPE: &str =
    "account_info.read files.metadata.read files.content.read files.content.write";

/// The loopback ports the sign-in may answer at. Dropbox matches a
/// redirect EXACTLY, port included, so each one is registered with the
/// app as `http://localhost:PORT/`; the first free one is taken. CHOSEN
/// out of the IANA dynamic range, three of them so a busy port is not a
/// failed sign-in.
pub(crate) const PORTS: &[u16] = &[53417, 53418, 53419];

pub(crate) fn authorization_request(app: &App) -> oryxis_oauth::AuthorizationRequest {
    oryxis_oauth::AuthorizationRequest {
        authorize_url: app.endpoints.authorize.clone(),
        token_url: app.endpoints.token.clone(),
        client_id: app.client_id.clone(),
        scope: Some(SCOPE.to_owned()),
        ports: oryxis_oauth::Ports::OneOf(PORTS),
        redirect_host: "localhost",
        redirect_path: "/",
        // A refresh token: without it the grant would end with the first
        // access token (four hours).
        extra: vec![("token_access_type", "offline".to_owned())],
    }
}

fn path_of(name: &str) -> String {
    format!("/{name}")
}

#[derive(Deserialize)]
struct ApiError {
    error_summary: Option<String>,
}

async fn summary(response: reqwest::Response) -> String {
    match http::body(response, 64 * 1024).await {
        Ok(bytes) => serde_json::from_slice::<ApiError>(&bytes)
            .ok()
            .and_then(|e| e.error_summary)
            .unwrap_or_else(|| String::from_utf8_lossy(&bytes).chars().take(300).collect()),
        Err(_) => String::new(),
    }
}

#[derive(Deserialize)]
struct Metadata {
    rev: Option<String>,
}

/// A file of the app folder: its rev and its bytes, `None` when absent.
async fn download(client: &Client, bearer: &str, name: &str, cap: usize) -> Result<Option<(Option<String>, Vec<u8>)>, CloudError> {
    let arg = json!({ "path": path_of(name) }).to_string();
    let response = client
        .inner
        .post(format!("{}/2/files/download", client.content))
        .bearer_auth(bearer)
        .header("Dropbox-API-Arg", arg)
        .send()
        .await
        .map_err(transport)?;
    match response.status() {
        reqwest::StatusCode::CONFLICT => {
            let said = summary(response).await;
            return if said.starts_with("path/not_found") { Ok(None) } else { Err(CloudError::Service(said)) };
        }
        s if s.is_success() => {}
        _ => return Err(http::unexpected(response).await),
    }
    // A content endpoint answers its metadata in a header.
    let rev = response
        .headers()
        .get("Dropbox-API-Result")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| serde_json::from_str::<Metadata>(v).ok())
        .and_then(|m| m.rev);
    Ok(Some((rev, http::body(response, cap).await?)))
}

/// Upload `body` under `mode`; a conflict is reported, not an error.
async fn upload(client: &Client, bearer: &str, name: &str, mode: serde_json::Value, body: Vec<u8>) -> Result<Wrote, CloudError> {
    let arg = json!({
        "path": path_of(name),
        "mode": mode,
        "autorename": false,
        "mute": true,
        "strict_conflict": true,
    })
    .to_string();
    let response = client
        .inner
        .post(format!("{}/2/files/upload", client.content))
        .bearer_auth(bearer)
        .header("Dropbox-API-Arg", arg)
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .body(body)
        .send()
        .await
        .map_err(transport)?;
    match response.status() {
        reqwest::StatusCode::CONFLICT => {
            let said = summary(response).await;
            if said.starts_with("path/conflict") {
                Ok(Wrote::Conflict)
            } else {
                Err(CloudError::Service(said))
            }
        }
        s if s.is_success() => Ok(Wrote::Done),
        _ => Err(http::unexpected(response).await),
    }
}

pub(crate) async fn read(client: &Client, bearer: &str, folder: &str) -> Result<Remote, CloudError> {
    let (version, snapshot) = match download(client, bearer, &file_in(folder, SNAPSHOT_NAME), MAX_SNAPSHOT).await? {
        None => (Version::Absent, None),
        // Without a rev the write could only create, which fails while
        // the file exists: said, never written blind.
        Some((rev, bytes)) => (rev.map_or(Version::Absent, Version::Tag), Some(bytes)),
    };
    let signature = download(client, bearer, &file_in(folder, SIGNATURE_NAME), MAX_SIGNATURE)
        .await?
        .map(|(_, bytes)| String::from_utf8_lossy(&bytes).trim().to_owned());
    Ok(Remote { snapshot, signature, version })
}

/// POST a JSON RPC call; its 409 summary is handed back for the caller
/// to read.
async fn rpc(client: &Client, bearer: &str, endpoint: &str, arg: serde_json::Value) -> Result<Result<reqwest::Response, String>, CloudError> {
    let response = client
        .inner
        .post(format!("{}/2/{endpoint}", client.api))
        .bearer_auth(bearer)
        .json(&arg)
        .send()
        .await
        .map_err(transport)?;
    match response.status() {
        reqwest::StatusCode::CONFLICT => Ok(Err(summary(response).await)),
        s if s.is_success() => Ok(Ok(response)),
        _ => Err(http::unexpected(response).await),
    }
}

/// Make the vault's folder; one already there is fine. Explicit, as on
/// OneDrive, so the first upload never depends on a parent being made
/// for it.
async fn make_folder(client: &Client, bearer: &str, folder: &str) -> Result<(), CloudError> {
    match rpc(client, bearer, "files/create_folder_v2", json!({ "path": path_of(folder), "autorename": false })).await? {
        Ok(_) => Ok(()),
        Err(said) if said.starts_with("path/conflict") => Ok(()),
        Err(said) => Err(CloudError::Service(said)),
    }
}

pub(crate) async fn write(
    client: &Client,
    bearer: &str,
    folder: &str,
    snapshot: Vec<u8>,
    signature: &str,
    version: &Version,
) -> Result<Wrote, CloudError> {
    if *version == Version::Absent {
        make_folder(client, bearer, folder).await?;
    }
    let mode = match version {
        Version::Absent => json!("add"),
        Version::Tag(rev) => json!({ ".tag": "update", "update": rev }),
    };
    if upload(client, bearer, &file_in(folder, SNAPSHOT_NAME), mode, snapshot).await? == Wrote::Conflict {
        return Ok(Wrote::Conflict);
    }
    // The signature follows the snapshot it describes; a failure costs
    // one extra write on the next round.
    match upload(client, bearer, &file_in(folder, SIGNATURE_NAME), json!("overwrite"), signature.as_bytes().to_vec()).await {
        Ok(_) => {}
        Err(e) => tracing::warn!("cloud sync: Dropbox kept the snapshot but not its signature: {e}"),
    }
    Ok(Wrote::Done)
}

#[derive(Deserialize)]
struct Listing {
    #[serde(default)]
    entries: Vec<Entry>,
    cursor: Option<String>,
    #[serde(default)]
    has_more: bool,
}

#[derive(Deserialize)]
struct Entry {
    #[serde(rename = ".tag")]
    tag: String,
    name: String,
}

/// The folders at the top of the app folder (`""` is its root).
pub(crate) async fn folders(client: &Client, bearer: &str) -> Result<Vec<String>, CloudError> {
    let mut found = Vec::new();
    let mut call = ("files/list_folder", json!({ "path": "", "limit": 2000 }));
    for _ in 0..LIST_PAGES {
        let response = match rpc(client, bearer, call.0, call.1).await? {
            Ok(response) => response,
            Err(said) => return Err(CloudError::Service(said)),
        };
        let page: Listing = http::json(response).await?;
        found.extend(page.entries.into_iter().filter(|e| e.tag == "folder").map(|e| e.name));
        match page.cursor {
            Some(cursor) if page.has_more => call = ("files/list_folder/continue", json!({ "cursor": cursor })),
            _ => break,
        }
    }
    Ok(found)
}

#[derive(Deserialize)]
struct CurrentAccount {
    account_id: String,
    email: Option<String>,
    name: Option<Name>,
}

#[derive(Deserialize)]
struct Name {
    display_name: Option<String>,
}

pub(crate) async fn account(client: &Client, bearer: &str) -> Result<Account, CloudError> {
    // An RPC endpoint without arguments: no body at all.
    let response = client
        .inner
        .post(format!("{}/2/users/get_current_account", client.api))
        .bearer_auth(bearer)
        .send()
        .await
        .map_err(transport)?;
    if !response.status().is_success() {
        return Err(http::unexpected(response).await);
    }
    let current: CurrentAccount = http::json(response).await?;
    if current.account_id.is_empty() {
        return Err(CloudError::Service("Dropbox did not name the account".into()));
    }
    // The email reads best on the card; Dropbox says never to KEY on it.
    let name = current
        .email
        .or_else(|| current.name.and_then(|n| n.display_name))
        .unwrap_or_else(|| "Dropbox".to_owned());
    Ok(Account { id: current.account_id, name })
}

/// Give the token back (`auth/token/revoke`). Best effort.
pub(crate) async fn revoke(client: &Client, bearer: &str) {
    let result = client.inner.post(format!("{}/2/auth/token/revoke", client.api)).bearer_auth(bearer).send().await;
    if let Err(e) = result {
        tracing::info!("cloud sync: Dropbox token not revoked: {e}");
    }
}
