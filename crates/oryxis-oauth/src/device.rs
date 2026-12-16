//! The device authorization grant (RFC 8628): the app asks for a code,
//! shows it, and polls the token endpoint while the person types it on
//! the provider's page. No port opens on this machine and no redirect is
//! registered, which is why GitHub recommends it to desktop apps.

use std::fmt;
use std::time::{Duration, Instant};

use serde::Deserialize;
use zeroize::{Zeroize as _, Zeroizing};

use crate::http::{form, post_form};
use crate::{Error, Tokens, token};

/// RFC 8628 3.5: the interval when the server names none.
const DEFAULT_INTERVAL: Duration = Duration::from_secs(5);
/// RFC 8628 3.5: what a `slow_down` adds to the interval.
const SLOW_DOWN_STEP: Duration = Duration::from_secs(5);
/// A ceiling on what a server may ask the app to wait between polls.
const MAX_INTERVAL: Duration = Duration::from_secs(60);
/// A ceiling on how long a code may be polled for, whatever the server
/// says (15 minutes is GitHub's default).
const MAX_LIFETIME: Duration = Duration::from_secs(30 * 60);
/// The grant type of the poll (RFC 8628 3.4).
const GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// A code handed out for the person to type.
pub struct DeviceCode {
    /// What the person types (`ABCD-1234`).
    pub user_code: String,
    /// Where they type it.
    pub verification_uri: String,
    /// The same page with the code filled in, when the server offers one.
    pub verification_uri_complete: Option<String>,
    device_code: Zeroizing<String>,
    interval: Duration,
    /// What a `slow_down` adds ([`SLOW_DOWN_STEP`]; the tests' is short).
    slow_down: Duration,
    expires_at: Instant,
}

impl fmt::Debug for DeviceCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceCode")
            .field("user_code", &self.user_code)
            .field("verification_uri", &self.verification_uri)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct Raw {
    device_code: String,
    user_code: String,
    verification_uri: String,
    verification_uri_complete: Option<String>,
    expires_in: Option<u64>,
    interval: Option<u64>,
}

impl Drop for Raw {
    fn drop(&mut self) {
        self.device_code.zeroize();
    }
}

/// Ask for a code (RFC 8628 3.1).
pub async fn start(endpoint: &str, client_id: &str, scope: Option<&str>) -> Result<DeviceCode, Error> {
    if client_id.trim().is_empty() {
        return Err(Error::other("no application (client) id"));
    }
    let mut pairs = vec![("client_id", client_id.trim())];
    if let Some(scope) = scope {
        pairs.push(("scope", scope));
    }
    let body = post_form(endpoint, form(&pairs).as_bytes()).await?;
    let mut raw: Raw = serde_json::from_slice(&body).map_err(|e| Error::other(format!("the device code answer: {e}")))?;
    if raw.device_code.is_empty() || raw.user_code.is_empty() {
        return Err(Error::other("the device code answer is empty"));
    }
    // The page the person is sent to must be a web page of the provider,
    // never something else a hostile answer could name.
    for uri in std::iter::once(&raw.verification_uri).chain(raw.verification_uri_complete.iter()) {
        let scheme_ok = url::Url::parse(uri).is_ok_and(|u| u.scheme() == "https" || crate::http::is_loopback_http(uri));
        if !scheme_ok {
            return Err(Error::other(format!("the verification page {uri:?} is not an HTTPS address")));
        }
    }
    let lifetime = raw.expires_in.map(Duration::from_secs).unwrap_or(MAX_LIFETIME).min(MAX_LIFETIME);
    let interval = raw.interval.map(Duration::from_secs).unwrap_or(DEFAULT_INTERVAL).clamp(Duration::from_secs(1), MAX_INTERVAL);
    Ok(DeviceCode {
        user_code: std::mem::take(&mut raw.user_code),
        verification_uri: std::mem::take(&mut raw.verification_uri),
        verification_uri_complete: raw.verification_uri_complete.take(),
        device_code: Zeroizing::new(std::mem::take(&mut raw.device_code)),
        interval,
        slow_down: SLOW_DOWN_STEP,
        expires_at: Instant::now() + lifetime,
    })
}

impl DeviceCode {
    /// Poll until the person approved (the tokens), refused
    /// ([`Error::Refused`] `access_denied`) or the code ran out
    /// ([`Error::TimedOut`]). Dropping the future stops polling.
    pub async fn poll(&self, token_url: &str, client_id: &str) -> Result<Tokens, Error> {
        let mut interval = self.interval;
        loop {
            tokio::time::sleep(interval).await;
            if Instant::now() >= self.expires_at {
                return Err(Error::TimedOut);
            }
            let pairs = [
                ("client_id", client_id.trim()),
                ("device_code", self.device_code.as_str()),
                ("grant_type", GRANT_TYPE),
            ];
            match post_form(token_url, form(&pairs).as_bytes()).await {
                Ok(body) => return token::parse(&body),
                Err(Error::Refused { code, .. }) if code == "authorization_pending" => {}
                Err(Error::Refused { code, .. }) if code == "slow_down" => {
                    // RFC 8628 3.5: five more seconds for this and every
                    // later poll (GitHub names the same new interval).
                    interval = (interval + self.slow_down).min(MAX_INTERVAL);
                }
                Err(Error::Refused { code, .. }) if code == "expired_token" => return Err(Error::TimedOut),
                // A network blip while the person is still typing is not
                // the end of the sign-in: the next poll asks again.
                Err(Error::Network(text)) => tracing::debug!("oauth: device poll did not reach the server: {text}"),
                Err(other) => return Err(other),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    /// A token endpoint played on this machine: each connection gets the
    /// next scripted body, and the forms it received are kept.
    async fn played(bodies: Vec<&'static str>) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://127.0.0.1:{}/token", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            let mut seen = Vec::new();
            for body in bodies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let read = stream.read(&mut chunk).await.unwrap();
                    request.extend_from_slice(&chunk[..read]);
                    let text = String::from_utf8_lossy(&request);
                    if let Some(head) = text.find("\r\n\r\n") {
                        let length = text[..head]
                            .lines()
                            .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap()))
                            .unwrap_or(0);
                        if request.len() >= head + 4 + length {
                            seen.push(text[head + 4..].to_string());
                            break;
                        }
                    }
                    if read == 0 {
                        break;
                    }
                }
                let answer = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(answer.as_bytes()).await.unwrap();
            }
            seen
        });
        (url, server)
    }

    fn code(interval: Duration) -> DeviceCode {
        DeviceCode {
            user_code: "ABCD-1234".into(),
            verification_uri: "https://example.com/device".into(),
            verification_uri_complete: None,
            device_code: Zeroizing::new("dc".into()),
            interval,
            slow_down: Duration::from_millis(20),
            expires_at: Instant::now() + Duration::from_secs(600),
        }
    }

    #[tokio::test]
    async fn polling_waits_through_pending_and_slow_down_then_takes_the_grant() {
        let (url, server) = played(vec![
            r#"{"error":"authorization_pending"}"#,
            r#"{"error":"slow_down","error_description":"too fast","interval":10}"#,
            r#"{"access_token":"ghu_x","refresh_token":"ghr_y","expires_in":28800}"#,
        ])
        .await;
        let tokens = code(Duration::from_millis(10)).poll(&url, "app").await.unwrap();
        assert_eq!(tokens.access_token.as_str(), "ghu_x");
        let forms = server.await.unwrap();
        assert_eq!(forms.len(), 3);
        assert!(forms.iter().all(|f| f.contains("device_code=dc") && f.contains("client_id=app")));
        assert!(forms[0].contains("grant_type=urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Adevice_code"));
    }

    #[tokio::test]
    async fn a_refusal_ends_the_poll_with_its_code() {
        let (url, _server) = played(vec![r#"{"error":"access_denied"}"#]).await;
        let refused = code(Duration::from_millis(10)).poll(&url, "app").await.unwrap_err();
        assert!(matches!(&refused, Error::Refused { code, .. } if code == "access_denied"), "{refused:?}");
    }

    #[tokio::test]
    async fn an_expired_code_is_a_timeout() {
        let (url, _server) = played(vec![r#"{"error":"expired_token"}"#]).await;
        assert_eq!(code(Duration::from_millis(10)).poll(&url, "app").await.unwrap_err(), Error::TimedOut);
    }

    #[tokio::test]
    async fn a_verification_page_must_be_https() {
        let (url, _server) = played(vec![
            r#"{"device_code":"d","user_code":"U","verification_uri":"javascript:alert(1)","expires_in":900,"interval":5}"#,
        ])
        .await;
        assert!(start(&url, "app", None).await.is_err());
    }

    #[tokio::test]
    async fn a_code_is_started() {
        let (url, server) = played(vec![
            r#"{"device_code":"d","user_code":"WDJB-MJHT","verification_uri":"https://github.com/login/device","expires_in":900,"interval":5}"#,
        ])
        .await;
        let code = start(&url, " app ", None).await.unwrap();
        assert_eq!((code.user_code.as_str(), code.verification_uri.as_str()), ("WDJB-MJHT", "https://github.com/login/device"));
        assert_eq!(code.interval, Duration::from_secs(5));
        assert_eq!(server.await.unwrap(), vec!["client_id=app".to_string()]);
    }
}
