//! The one way this crate talks to a provider: a form POSTed over HTTPS,
//! the answer read capped.

use std::time::Duration;

use serde::Deserialize;
use zeroize::Zeroizing;

use crate::Error;

/// The largest answer an authorization server sends to a token or
/// device request. A token response with an id token is a few KB.
const MAX_ANSWER: usize = 64 * 1024;
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);

/// Whether `url` may be spoken to in plain HTTP: only a server on this
/// machine's loopback address (the played servers of the tests). Every
/// provider endpoint is HTTPS.
pub(crate) fn is_loopback_http(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else { return false };
    parsed.scheme() == "http"
        && match parsed.host() {
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
            None => false,
        }
}

/// A client for one request: HTTPS only (bar loopback), no redirects (a
/// token endpoint that redirects is not one), bounded. A client per call
/// because callers run on runtimes of their own and a client's pooled
/// connections belong to the runtime that made them.
pub(crate) fn client_for(url: &str) -> Result<reqwest::Client, Error> {
    reqwest::Client::builder()
        .https_only(!is_loopback_http(url))
        .redirect(reqwest::redirect::Policy::none())
        .timeout(HTTP_TIMEOUT)
        .build()
        .map_err(|e| Error::other(format!("the HTTPS client: {e}")))
}

/// A `reqwest` error as this crate reports it: unreachable is
/// [`Error::Network`], the rest [`Error::Other`].
pub(crate) fn transport(e: reqwest::Error) -> Error {
    if e.is_connect() || e.is_timeout() {
        Error::Network(e.to_string())
    } else {
        Error::Other(e.to_string())
    }
}

#[derive(Deserialize)]
struct ErrorAnswer {
    error: Option<String>,
    error_description: Option<String>,
}

/// POST `form` (`application/x-www-form-urlencoded`) to `url` and return
/// the answer's body.
///
/// An OAuth error is [`Error::Refused`] whatever the status it came
/// with: RFC 6749 sends 400, GitHub's token endpoint sends 200 with an
/// `error` member, and a caller reading the body as tokens would report
/// "no access_token" instead of the reason.
pub async fn post_form(url: &str, form: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
    let client = client_for(url)?;
    let mut response = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        // GitHub answers in a form encoding unless asked for JSON.
        .header(reqwest::header::ACCEPT, "application/json")
        .body(form.to_vec())
        .send()
        .await
        .map_err(transport)?;
    let status = response.status();
    let mut body = Zeroizing::new(Vec::new());
    while let Some(chunk) = response.chunk().await.map_err(transport)? {
        if body.len() + chunk.len() > MAX_ANSWER {
            return Err(Error::other("the authorization server's answer is too large"));
        }
        body.extend_from_slice(&chunk);
    }
    if let Ok(ErrorAnswer { error: Some(code), error_description }) = serde_json::from_slice::<ErrorAnswer>(&body) {
        return Err(Error::Refused {
            code,
            description: error_description.map(|d| d.lines().next().unwrap_or_default().to_owned()),
        });
    }
    if !status.is_success() {
        return Err(Error::other(format!("the authorization server answered HTTP {status}")));
    }
    Ok(body)
}

/// A form body from name / value pairs, zeroized on drop (it carries a
/// code, a verifier or a refresh token).
pub(crate) fn form(pairs: &[(&str, &str)]) -> Zeroizing<String> {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (name, value) in pairs {
        serializer.append_pair(name, value);
    }
    Zeroizing::new(serializer.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_is_for_this_machine_only() {
        assert!(is_loopback_http("http://127.0.0.1:8080/token"));
        assert!(is_loopback_http("http://[::1]:8080/token"));
        assert!(is_loopback_http("http://localhost:1/"));
        assert!(!is_loopback_http("http://login.example.com/token"));
        assert!(!is_loopback_http("https://127.0.0.1/token"), "HTTPS needs no exception");
        assert!(!is_loopback_http("not a url"));
    }
}
