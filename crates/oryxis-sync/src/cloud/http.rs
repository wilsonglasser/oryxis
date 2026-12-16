//! The HTTP half every provider shares: one bounded client, answers read
//! capped, statuses turned into [`CloudError`]s.

use std::time::Duration;

use super::{App, CloudError};

/// A request's budget, the WebDAV transport's: generous for a snapshot
/// over any connection, short enough that a black-holed network cannot
/// wedge the transport (a round that hangs would hold `in_progress`
/// forever and stop every later round).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// The largest JSON answer read (a repository list page is ~100 KB).
pub(crate) const MAX_JSON: usize = 4 * 1024 * 1024;

pub(crate) struct Client {
    pub inner: reqwest::Client,
    pub api: String,
    pub content: String,
}

/// Whether `url` is on this machine's loopback address: the played
/// servers of the tests, the one place plain HTTP is allowed.
fn is_loopback(url: &str) -> bool {
    let rest = url.strip_prefix("http://").unwrap_or_default();
    rest.starts_with("127.0.0.1") || rest.starts_with("[::1]") || rest.starts_with("localhost")
}

impl Client {
    pub fn new(app: &App) -> Result<Self, CloudError> {
        let endpoints = &app.endpoints;
        let plain_ok = is_loopback(&endpoints.api) && is_loopback(&endpoints.content);
        let inner = reqwest::Client::builder()
            .https_only(!plain_ok)
            // A provider that redirects a request elsewhere is followed
            // by hand where it is expected (OneDrive's download URL),
            // never by the client with the bearer attached.
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_TIMEOUT)
            // GitHub refuses a request without one.
            .user_agent(concat!("Oryxis/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| CloudError::Service(format!("the HTTPS client: {e}")))?;
        Ok(Self { inner, api: endpoints.api.trim_end_matches('/').to_owned(), content: endpoints.content.trim_end_matches('/').to_owned() })
    }
}

/// A `reqwest` failure: unreachable or timed out is the network's.
pub(crate) fn transport(e: reqwest::Error) -> CloudError {
    if e.is_connect() || e.is_timeout() || e.is_request() {
        CloudError::Network(e.to_string())
    } else {
        CloudError::Service(e.to_string())
    }
}

/// Read a body, refusing one past `cap`.
pub(crate) async fn body(mut response: reqwest::Response, cap: usize) -> Result<Vec<u8>, CloudError> {
    if response.content_length().is_some_and(|length| length > cap as u64) {
        return Err(CloudError::Service("the answer is larger than a snapshot can be".into()));
    }
    let mut out = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(transport)? {
        if out.len() + chunk.len() > cap {
            return Err(CloudError::Service("the answer is larger than a snapshot can be".into()));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Read a JSON body.
pub(crate) async fn json<T: serde::de::DeserializeOwned>(response: reqwest::Response) -> Result<T, CloudError> {
    let bytes = body(response, MAX_JSON).await?;
    serde_json::from_slice(&bytes).map_err(|e| CloudError::Service(format!("an unexpected answer: {e}")))
}

/// A status the round has no use for, with the first line of what the
/// service said about it.
pub(crate) async fn unexpected(response: reqwest::Response) -> CloudError {
    let status = response.status();
    if status == reqwest::StatusCode::UNAUTHORIZED {
        // The access token, not the grant: the caller renews once.
        return CloudError::Unauthorized;
    }
    let said = body(response, 64 * 1024)
        .await
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).lines().next().unwrap_or_default().chars().take(300).collect::<String>())
        .filter(|line| !line.trim().is_empty());
    CloudError::Service(match said {
        Some(said) => format!("HTTP {status}: {said}"),
        None => format!("HTTP {status}"),
    })
}
