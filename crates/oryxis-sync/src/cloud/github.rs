//! GitHub, in a repository the person chose and installed Oryxis's
//! GitHub App on (Contents read and write, that repository only: a
//! GitHub App's user token reaches only what both the person and the
//! installation reach).
//!
//! The same two files the Git transport commits (the snapshot and its
//! signature), in the vault's own folder of the repository, written in
//! ONE commit through the Git data API (blobs, a tree on the head's
//! tree, a commit on the head) and published by moving the branch
//! WITHOUT force: GitHub refuses a move that is not a fast forward (422),
//! which is the compare-and-swap. The head is the whole repository's, so
//! two vaults in one repository make each other lose it now and then; the
//! loser reads again, finds its own folder as it left it, and writes on
//! the new head. An empty repository has no head to build on, so its
//! first commit goes through the contents API and the round reads again.

use base64::Engine as _;
use serde::Deserialize;
use serde_json::json;

use super::http::{self, Client, transport};
use super::{Account, CloudError, MAX_SIGNATURE, MAX_SNAPSHOT, Remote, SIGNATURE_NAME, SNAPSHOT_NAME, Version, Wrote, file_in};

/// The REST API version these requests are written against.
const API_VERSION: &str = "2022-11-28";
/// Repositories per page of the installation listing (GitHub's maximum).
const PAGE: usize = 100;
/// Pages read per installation. CHOSEN: 5 000 repositories is past any
/// person's installation; the bound only stops a loop on a server that
/// keeps answering.
const MAX_PAGES: usize = 50;

/// The page that installs the app (`APP-NAME` is its slug), where the
/// person picks "Only select repositories".
pub fn install_url(slug: &str) -> String {
    format!("https://github.com/apps/{slug}/installations/new")
}

/// GitHub's new-repository page, filled in for a sync repository: a
/// private one named `oryxis-sync`. The person still presses Create:
/// making it from here would need the app's Administration permission,
/// which can also delete repositories.
pub fn new_repository_url() -> String {
    "https://github.com/new?name=oryxis-sync&visibility=private&description=Oryxis+vault+sync+%28encrypted%29".to_owned()
}

/// A repository the app reaches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repository {
    /// `owner/name`.
    pub full_name: String,
    pub private: bool,
}

/// `owner/name`, each half of the characters GitHub allows: nothing else
/// may reach a request path.
pub(crate) fn check_repo_name(repo: &str) -> Result<(), CloudError> {
    let valid_part = |part: &str| {
        !part.is_empty()
            && part != "."
            && part != ".."
            && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    match repo.split_once('/') {
        Some((owner, name)) if valid_part(owner) && valid_part(name) => Ok(()),
        _ => Err(CloudError::Service(format!("{repo:?} is not a repository name"))),
    }
}

/// A branch name inside a request path: every segment percent-encoded,
/// the slashes kept (`git/ref/heads/feature/x`).
fn branch_path(branch: &str) -> String {
    branch
        .split('/')
        .map(|segment| url::form_urlencoded::byte_serialize(segment.as_bytes()).collect::<String>().replace('+', "%20"))
        .collect::<Vec<_>>()
        .join("/")
}

fn request(client: &Client, method: reqwest::Method, path: &str, bearer: &str) -> reqwest::RequestBuilder {
    request_as(client, method, path, bearer, "application/vnd.github+json")
}

fn request_as(client: &Client, method: reqwest::Method, path: &str, bearer: &str, accept: &str) -> reqwest::RequestBuilder {
    client
        .inner
        .request(method, format!("{}{path}", client.api))
        .bearer_auth(bearer)
        .header(reqwest::header::ACCEPT, accept)
        .header("X-GitHub-Api-Version", API_VERSION)
}

#[derive(Deserialize)]
struct Repo {
    default_branch: String,
}

#[derive(Deserialize)]
struct Ref {
    object: Object,
}

#[derive(Deserialize)]
struct Object {
    sha: String,
}

/// The repository's default branch, or `NoAccess`.
async fn default_branch(client: &Client, bearer: &str, repo: &str) -> Result<String, CloudError> {
    let response = request(client, reqwest::Method::GET, &format!("/repos/{repo}"), bearer).send().await.map_err(transport)?;
    match response.status() {
        reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::FORBIDDEN => return Err(CloudError::NoAccess),
        s if s.is_success() => {}
        _ => return Err(http::unexpected(response).await),
    }
    Ok(http::json::<Repo>(response).await?.default_branch)
}

/// The branch head, `None` for an empty repository.
async fn head(client: &Client, bearer: &str, repo: &str, branch: &str) -> Result<Option<String>, CloudError> {
    let path = format!("/repos/{repo}/git/ref/heads/{}", branch_path(branch));
    let response = request(client, reqwest::Method::GET, &path, bearer).send().await.map_err(transport)?;
    match response.status() {
        // 409 "Git Repository is empty"; 404 a branch not created yet.
        reqwest::StatusCode::CONFLICT | reqwest::StatusCode::NOT_FOUND => Ok(None),
        s if s.is_success() => Ok(Some(http::json::<Ref>(response).await?.object.sha)),
        _ => Err(http::unexpected(response).await),
    }
}

/// A file at `commit`, raw, `None` when absent.
async fn file_at(client: &Client, bearer: &str, repo: &str, name: &str, commit: &str, cap: usize) -> Result<Option<Vec<u8>>, CloudError> {
    let path = format!("/repos/{repo}/contents/{name}?ref={commit}");
    // The raw form serves files up to 100 MB; the JSON form only to 1.
    let response = request_as(client, reqwest::Method::GET, &path, bearer, "application/vnd.github.raw+json")
        .send()
        .await
        .map_err(transport)?;
    match response.status() {
        reqwest::StatusCode::NOT_FOUND => Ok(None),
        s if s.is_success() => Ok(Some(http::body(response, cap).await?)),
        _ => Err(http::unexpected(response).await),
    }
}

pub(crate) async fn read(client: &Client, bearer: &str, repo: &str, folder: &str) -> Result<Remote, CloudError> {
    let branch = default_branch(client, bearer, repo).await?;
    let Some(commit) = head(client, bearer, repo, &branch).await? else {
        return Ok(Remote { snapshot: None, signature: None, version: Version::Absent });
    };
    let snapshot = file_at(client, bearer, repo, &file_in(folder, SNAPSHOT_NAME), &commit, MAX_SNAPSHOT).await?;
    let signature = file_at(client, bearer, repo, &file_in(folder, SIGNATURE_NAME), &commit, MAX_SIGNATURE)
        .await?
        .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned());
    // The version is the HEAD, not the file: the branch move below is
    // what is compared, and it covers both files at once.
    Ok(Remote { snapshot, signature, version: Version::Tag(commit) })
}

/// A vault's folder in a repository.
#[derive(Clone, Copy)]
pub(crate) struct InRepo<'a> {
    pub repo: &'a str,
    pub folder: &'a str,
}

#[derive(Deserialize)]
struct Created {
    sha: String,
}

#[derive(Deserialize)]
struct Commit {
    tree: Object,
}

/// POST `body` to `path` and read the created object's sha.
async fn create(client: &Client, bearer: &str, path: &str, body: serde_json::Value) -> Result<String, CloudError> {
    let response = request(client, reqwest::Method::POST, path, bearer).json(&body).send().await.map_err(transport)?;
    match response.status() {
        reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::FORBIDDEN => Err(CloudError::NoAccess),
        s if s.is_success() => Ok(http::json::<Created>(response).await?.sha),
        _ => Err(http::unexpected(response).await),
    }
}

pub(crate) async fn write(
    client: &Client,
    bearer: &str,
    at: InRepo<'_>,
    snapshot: Vec<u8>,
    signature: &str,
    version: &Version,
    device: &str,
) -> Result<Wrote, CloudError> {
    let InRepo { repo, folder } = at;
    let snapshot_path = file_in(folder, SNAPSHOT_NAME);
    let signature_path = file_in(folder, SIGNATURE_NAME);
    let b64 = base64::engine::general_purpose::STANDARD;
    let message = format!("oryxis: sync from {device}");
    let branch = default_branch(client, bearer, repo).await?;
    let Version::Tag(parent) = version else {
        // An empty repository: its first commit, through the contents
        // API (the data API has no tree to start from). It only CREATES:
        // a file that appeared since the read is a conflict.
        let body = json!({ "message": message, "content": b64.encode(&snapshot), "branch": branch });
        let response = request(client, reqwest::Method::PUT, &format!("/repos/{repo}/contents/{snapshot_path}"), bearer)
            .json(&body)
            .send()
            .await
            .map_err(transport)?;
        return match response.status() {
            reqwest::StatusCode::CONFLICT | reqwest::StatusCode::UNPROCESSABLE_ENTITY => Ok(Wrote::Conflict),
            reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::FORBIDDEN => Err(CloudError::NoAccess),
            s if s.is_success() => Ok(Wrote::Again),
            _ => Err(http::unexpected(response).await),
        };
    };

    let snapshot_blob = create(client, bearer, &format!("/repos/{repo}/git/blobs"), json!({ "content": b64.encode(&snapshot), "encoding": "base64" })).await?;
    let signature_blob = create(client, bearer, &format!("/repos/{repo}/git/blobs"), json!({ "content": signature, "encoding": "utf-8" })).await?;
    let response = request(client, reqwest::Method::GET, &format!("/repos/{repo}/git/commits/{parent}"), bearer)
        .send()
        .await
        .map_err(transport)?;
    if !response.status().is_success() {
        return Err(http::unexpected(response).await);
    }
    let base_tree = http::json::<Commit>(response).await?.tree.sha;
    let tree = create(
        client,
        bearer,
        &format!("/repos/{repo}/git/trees"),
        json!({
            "base_tree": base_tree,
            "tree": [
                { "path": snapshot_path, "mode": "100644", "type": "blob", "sha": snapshot_blob },
                { "path": signature_path, "mode": "100644", "type": "blob", "sha": signature_blob },
            ],
        }),
    )
    .await?;
    let commit = create(
        client,
        bearer,
        &format!("/repos/{repo}/git/commits"),
        json!({ "message": message, "tree": tree, "parents": [parent] }),
    )
    .await?;
    let path = format!("/repos/{repo}/git/refs/heads/{}", branch_path(&branch));
    let response = request(client, reqwest::Method::PATCH, &path, bearer)
        .json(&json!({ "sha": commit, "force": false }))
        .send()
        .await
        .map_err(transport)?;
    match response.status() {
        // "Update is not a fast forward": another device moved the head.
        reqwest::StatusCode::UNPROCESSABLE_ENTITY | reqwest::StatusCode::CONFLICT => Ok(Wrote::Conflict),
        reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::FORBIDDEN => Err(CloudError::NoAccess),
        s if s.is_success() => Ok(Wrote::Done),
        _ => Err(http::unexpected(response).await),
    }
}

#[derive(Deserialize)]
struct Tree {
    #[serde(default)]
    tree: Vec<TreeEntry>,
}

#[derive(Deserialize)]
struct TreeEntry {
    path: String,
    #[serde(rename = "type")]
    kind: String,
}

/// The folders of the repository that hold a snapshot (`<folder>/`
/// [`SNAPSHOT_NAME`], one level down), read from the head's whole tree
/// in one request. An empty repository holds none.
pub(crate) async fn folders(client: &Client, bearer: &str, repo: &str) -> Result<Vec<String>, CloudError> {
    let branch = default_branch(client, bearer, repo).await?;
    let Some(commit) = head(client, bearer, repo, &branch).await? else {
        return Ok(Vec::new());
    };
    let path = format!("/repos/{repo}/git/trees/{commit}?recursive=1");
    let response = request(client, reqwest::Method::GET, &path, bearer).send().await.map_err(transport)?;
    match response.status() {
        reqwest::StatusCode::NOT_FOUND | reqwest::StatusCode::FORBIDDEN => return Err(CloudError::NoAccess),
        s if s.is_success() => {}
        _ => return Err(http::unexpected(response).await),
    }
    let tree: Tree = http::json(response).await?;
    Ok(tree
        .tree
        .into_iter()
        .filter(|e| e.kind == "blob")
        .filter_map(|e| {
            let (folder, name) = e.path.split_once('/')?;
            (name == SNAPSHOT_NAME).then(|| folder.to_owned())
        })
        .collect())
}

#[derive(Deserialize)]
struct User {
    id: u64,
    login: String,
}

pub(crate) async fn account(client: &Client, bearer: &str) -> Result<Account, CloudError> {
    let response = request(client, reqwest::Method::GET, "/user", bearer).send().await.map_err(transport)?;
    if !response.status().is_success() {
        return Err(http::unexpected(response).await);
    }
    let user: User = http::json(response).await?;
    Ok(Account { id: user.id.to_string(), name: user.login })
}

#[derive(Deserialize)]
struct Installations {
    installations: Vec<Installation>,
}

#[derive(Deserialize)]
struct Installation {
    id: u64,
}

#[derive(Deserialize)]
struct RepositoryPage {
    total_count: Option<usize>,
    repositories: Vec<RepoEntry>,
}

#[derive(Deserialize)]
struct RepoEntry {
    full_name: String,
    #[serde(default)]
    private: bool,
}

pub(crate) async fn repositories(client: &Client, bearer: &str) -> Result<Vec<super::Repository>, CloudError> {
    let response = request(client, reqwest::Method::GET, &format!("/user/installations?per_page={PAGE}"), bearer)
        .send()
        .await
        .map_err(transport)?;
    if !response.status().is_success() {
        return Err(http::unexpected(response).await);
    }
    let installations: Installations = http::json(response).await?;
    let mut found = Vec::new();
    for installation in installations.installations {
        for page in 1..=MAX_PAGES {
            let path = format!("/user/installations/{}/repositories?per_page={PAGE}&page={page}", installation.id);
            let response = request(client, reqwest::Method::GET, &path, bearer).send().await.map_err(transport)?;
            if !response.status().is_success() {
                return Err(http::unexpected(response).await);
            }
            let listed: RepositoryPage = http::json(response).await?;
            let count = listed.repositories.len();
            found.extend(
                listed
                    .repositories
                    .into_iter()
                    .filter(|r| check_repo_name(&r.full_name).is_ok())
                    .map(|r| Repository { full_name: r.full_name, private: r.private }),
            );
            if count < PAGE || listed.total_count.is_some_and(|total| page * PAGE >= total) {
                break;
            }
        }
    }
    found.sort_by_key(|r| r.full_name.to_lowercase());
    found.dedup_by(|a, b| a.full_name.eq_ignore_ascii_case(&b.full_name));
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_new_repository_page_is_filled_in_for_a_private_one() {
        let url = new_repository_url();
        assert!(url.starts_with("https://github.com/new?"), "{url}");
        assert!(url.contains("visibility=private"), "{url}");
        assert!(url.contains("name=oryxis-sync"), "{url}");
    }

    #[test]
    fn only_a_repository_name_reaches_a_path() {
        assert!(check_repo_name("me/vault").is_ok());
        assert!(check_repo_name("my-org/oryxis.sync_1").is_ok());
        for hostile in ["me", "/vault", "me/", "me/../x", "../x", "me/a/b", "me/a?b", "me/a b", "me/.."] {
            assert!(check_repo_name(hostile).is_err(), "{hostile}");
        }
    }

    #[test]
    fn a_branch_keeps_its_slashes_and_nothing_else() {
        assert_eq!(branch_path("main"), "main");
        assert_eq!(branch_path("feature/sync"), "feature/sync");
        assert_eq!(branch_path("a b#c"), "a%20b%23c");
    }
}
