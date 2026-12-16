//! OneDrive through Microsoft Graph, in the app's own folder
//! (`Apps/Oryxis`, the `approot` special folder), one folder per vault
//! inside it: the `Files.ReadWrite.AppFolder` permission reaches nothing
//! else of the drive.
//!
//! A vault's folder is CREATED before its first write (a POST to the
//! app folder's children, an existing one being fine): no Graph page
//! says the path-addressed upload makes a missing parent.
//!
//! The write is guarded by the eTag the read saw (`If-Match`, 412 when
//! another device wrote since), and a first write may only create
//! (`@microsoft.graph.conflictBehavior=fail`, 409 when the file appeared
//! meanwhile). Graph documents both errors (`errors` concept page) but
//! not on the simple upload's own page: never run against a real drive
//! here, the owner's QA.

use base64::Engine as _;
use serde::Deserialize;

use super::http::{self, Client, transport};
use super::{Account, App, CloudError, LIST_PAGES, MAX_SIGNATURE, MAX_SNAPSHOT, Remote, SIGNATURE_NAME, SNAPSHOT_NAME, Version, Wrote, file_in};

/// The scopes asked: the app folder, a refresh token, and the account's
/// name for the card (OpenID).
pub(crate) const SCOPE: &str = "openid profile offline_access Files.ReadWrite.AppFolder";

pub(crate) fn authorization_request(app: &App) -> oryxis_oauth::AuthorizationRequest {
    oryxis_oauth::AuthorizationRequest {
        authorize_url: app.endpoints.authorize.clone(),
        token_url: app.endpoints.token.clone(),
        client_id: app.client_id.clone(),
        scope: Some(SCOPE.to_owned()),
        // Microsoft takes a loopback redirect on any port, registered as
        // `http://localhost` (no path): the Entra login's own rule.
        ports: oryxis_oauth::Ports::Any,
        redirect_host: "localhost",
        redirect_path: "",
        extra: vec![("prompt", "select_account".to_owned())],
    }
}

fn item(client: &Client, name: &str) -> String {
    format!("{}/me/drive/special/approot:/{name}", client.api)
}

#[derive(Deserialize)]
struct Item {
    #[serde(rename = "eTag")]
    etag: Option<String>,
    #[serde(rename = "@microsoft.graph.downloadUrl")]
    download_url: Option<String>,
}

/// A file of the app folder: its eTag and its bytes, `None` when absent.
async fn fetch(client: &Client, bearer: &str, name: &str, cap: usize) -> Result<Option<(Option<String>, Vec<u8>)>, CloudError> {
    let response = client.inner.get(item(client, name)).bearer_auth(bearer).send().await.map_err(transport)?;
    match response.status() {
        reqwest::StatusCode::NOT_FOUND => return Ok(None),
        reqwest::StatusCode::FORBIDDEN => return Err(CloudError::NoAccess),
        s if s.is_success() => {}
        _ => return Err(http::unexpected(response).await),
    }
    let found: Item = http::json(response).await?;
    // The pre-authenticated address carries its own authorization: the
    // bearer never goes with it (Graph's download page says so).
    let Some(url) = found.download_url else {
        return Err(CloudError::Service("OneDrive gave no download address".into()));
    };
    let response = client.inner.get(url).send().await.map_err(transport)?;
    if !response.status().is_success() {
        return Err(http::unexpected(response).await);
    }
    Ok(Some((found.etag, http::body(response, cap).await?)))
}

pub(crate) async fn read(client: &Client, bearer: &str, folder: &str) -> Result<Remote, CloudError> {
    let (version, snapshot) = match fetch(client, bearer, &file_in(folder, SNAPSHOT_NAME), MAX_SNAPSHOT).await? {
        None => (Version::Absent, None),
        // A drive item always carries an eTag; one without cannot be
        // written over safely, so it reads as a conflict-free create
        // that will fail and say so rather than overwrite blind.
        Some((etag, bytes)) => (etag.map_or(Version::Absent, Version::Tag), Some(bytes)),
    };
    let signature = fetch(client, bearer, &file_in(folder, SIGNATURE_NAME), MAX_SIGNATURE)
        .await?
        .map(|(_, bytes)| String::from_utf8_lossy(&bytes).trim().to_owned());
    Ok(Remote { snapshot, signature, version })
}

/// Make the vault's folder in the app folder; one already there is fine.
async fn make_folder(client: &Client, bearer: &str, folder: &str) -> Result<(), CloudError> {
    let response = client
        .inner
        .post(format!("{}/me/drive/special/approot/children", client.api))
        .bearer_auth(bearer)
        .json(&serde_json::json!({ "name": folder, "folder": {}, "@microsoft.graph.conflictBehavior": "fail" }))
        .send()
        .await
        .map_err(transport)?;
    match response.status() {
        // `nameAlreadyExists`: another device, or an earlier round.
        reqwest::StatusCode::CONFLICT => Ok(()),
        reqwest::StatusCode::FORBIDDEN => Err(CloudError::NoAccess),
        s if s.is_success() => Ok(()),
        _ => Err(http::unexpected(response).await),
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
    let url = format!("{}:/content", item(client, &file_in(folder, SNAPSHOT_NAME)));
    let request = match version {
        Version::Absent => client.inner.put(format!("{url}?@microsoft.graph.conflictBehavior=fail")),
        Version::Tag(etag) => client.inner.put(url).header(reqwest::header::IF_MATCH, etag.as_str()),
    };
    let response = request
        .bearer_auth(bearer)
        .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
        .body(snapshot)
        .send()
        .await
        .map_err(transport)?;
    match response.status() {
        reqwest::StatusCode::PRECONDITION_FAILED | reqwest::StatusCode::CONFLICT => return Ok(Wrote::Conflict),
        reqwest::StatusCode::FORBIDDEN => return Err(CloudError::NoAccess),
        s if s.is_success() => {}
        _ => return Err(http::unexpected(response).await),
    }
    // The signature follows the snapshot it describes. A failure here
    // costs one extra write on the next round, nothing more: a stale
    // signature never matches a vault that changed.
    let response = client
        .inner
        .put(format!("{}:/content", item(client, &file_in(folder, SIGNATURE_NAME))))
        .bearer_auth(bearer)
        .header(reqwest::header::CONTENT_TYPE, "text/plain")
        .body(signature.to_owned())
        .send()
        .await;
    match response {
        Ok(r) if r.status().is_success() => {}
        Ok(r) => tracing::warn!("cloud sync: OneDrive kept the snapshot but not its signature: HTTP {}", r.status()),
        Err(e) => tracing::warn!("cloud sync: OneDrive kept the snapshot but not its signature: {e}"),
    }
    Ok(Wrote::Done)
}

#[derive(Deserialize)]
struct Children {
    #[serde(default)]
    value: Vec<Child>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
}

#[derive(Deserialize)]
struct Child {
    name: String,
    /// Present on a folder only.
    folder: Option<serde_json::Value>,
}

/// The folders of the app folder, page by page. A next page is followed
/// only on Graph's own address: the bearer goes nowhere else.
pub(crate) async fn folders(client: &Client, bearer: &str) -> Result<Vec<String>, CloudError> {
    let mut url = format!("{}/me/drive/special/approot/children?$select=name,folder&$top=200", client.api);
    let mut found = Vec::new();
    for _ in 0..LIST_PAGES {
        let response = client.inner.get(&url).bearer_auth(bearer).send().await.map_err(transport)?;
        match response.status() {
            reqwest::StatusCode::FORBIDDEN => return Err(CloudError::NoAccess),
            s if s.is_success() => {}
            _ => return Err(http::unexpected(response).await),
        }
        let page: Children = http::json(response).await?;
        found.extend(page.value.into_iter().filter(|c| c.folder.is_some()).map(|c| c.name));
        match page.next {
            Some(next) if next.starts_with(&format!("{}/", client.api)) => url = next,
            _ => break,
        }
    }
    Ok(found)
}

#[derive(Deserialize)]
struct AppRoot {
    #[serde(rename = "parentReference")]
    parent: Option<Parent>,
}

#[derive(Deserialize)]
struct Parent {
    #[serde(rename = "driveId")]
    drive_id: Option<String>,
}

#[derive(Deserialize, Default)]
struct Claims {
    preferred_username: Option<String>,
    email: Option<String>,
    name: Option<String>,
}

/// The id token's claims. Its signature is not checked: it came straight
/// from the token endpoint over TLS, and only its NAME is used, for the
/// card (the account's identity is the drive's id, read from Graph).
fn claims(id_token: &str) -> Claims {
    id_token
        .split('.')
        .nth(1)
        .and_then(|payload| base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok())
        .and_then(|json| serde_json::from_slice(&json).ok())
        .unwrap_or_default()
}

pub(crate) async fn account(client: &Client, bearer: &str, id_token: Option<&str>) -> Result<Account, CloudError> {
    let response = client
        .inner
        .get(format!("{}/me/drive/special/approot", client.api))
        .bearer_auth(bearer)
        .send()
        .await
        .map_err(transport)?;
    if !response.status().is_success() {
        return Err(match response.status() {
            reqwest::StatusCode::FORBIDDEN => CloudError::NoAccess,
            _ => http::unexpected(response).await,
        });
    }
    let root: AppRoot = http::json(response).await?;
    let id = root
        .parent
        .and_then(|p| p.drive_id)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| CloudError::Service("OneDrive did not name the drive".into()))?;
    let claims = id_token.map(claims).unwrap_or_default();
    let name = claims.preferred_username.or(claims.email).or(claims.name).unwrap_or_else(|| "OneDrive".to_owned());
    Ok(Account { id, name })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_name_comes_from_the_id_token() {
        let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(br#"{"preferred_username":"me@outlook.com","name":"Me"}"#);
        assert_eq!(claims(&format!("h.{payload}.s")).preferred_username.as_deref(), Some("me@outlook.com"));
        assert!(claims("not a token").preferred_username.is_none());
    }
}
