//! Pure-Rust Entra ID (Azure AD) OAuth2 authentication and token cache.
//!
//! Eliminates external `az` CLI calls for token acquisition and refresh:
//! - Reuses cached ARM / SSH access tokens (with a 5-minute safety margin)
//! - Refreshes tokens directly against Microsoft's OAuth2 v2.0 endpoint
//! - Opens the system browser for interactive PKCE login when needed
//! - Shares the same `~/.az-ssh-token-cache.json` cache format used by `az-ssh`

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use oryxis_cloud::CloudError;

/// Azure CLI public client ID (supports Azure ARM + AAD SSH cert scopes).
pub const AZURE_PUBLIC_CLIENT_ID: &str = "04b07795-8ddb-461a-bbee-02f9e1bf7b46";
pub const ARM_SCOPE: &str = "https://management.azure.com/.default offline_access openid profile";
pub const SSH_SCOPE: &str =
    "https://pas.windows.net/CheckMyAccess/Linux/.default offline_access openid profile";
const TOKEN_ENDPOINT: &str = "https://login.microsoftonline.com/organizations/oauth2/v2.0/token";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct CachedToken {
    pub access_token: String,
    pub expires_at_epoch: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TokenCache {
    pub arm: Option<CachedToken>,
    pub ssh: Option<CachedToken>,
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub extensions_verified: bool,
}

#[derive(Deserialize)]
struct OAuthTokenResp {
    access_token: String,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    refresh_token: Option<String>,
}

pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn token_cache_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".az-ssh-token-cache.json")
}

pub fn load_token_cache() -> TokenCache {
    let path = token_cache_path();
    fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<TokenCache>(&s).ok())
        .unwrap_or_default()
}

pub fn save_token_cache(cache: &TokenCache) {
    let path = token_cache_path();
    if let Ok(json) = serde_json::to_string_pretty(cache) {
        let _ = fs::write(path, json);
    }
}

/// A token is considered valid if non-empty and has at least 5 minutes left.
pub fn is_token_valid(tok: &CachedToken) -> bool {
    !tok.access_token.is_empty() && tok.expires_at_epoch > now_epoch_secs() + 300
}

pub(crate) fn http_client(timeout_secs: u64) -> reqwest::blocking::Client {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .unwrap_or_else(|_| reqwest::blocking::Client::new())
}

/// Exchange an OAuth2 refresh token for a fresh access token.
pub fn refresh_token_via_oauth2(
    refresh_token: &str,
    scope: &str,
) -> Result<(CachedToken, Option<String>), CloudError> {
    let client = http_client(15);
    let resp = client
        .post(TOKEN_ENDPOINT)
        .form(&[
            ("client_id", AZURE_PUBLIC_CLIENT_ID),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("scope", scope),
        ])
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| CloudError::Auth(format!("OAuth2 token refresh failed: {e}")))?;

    let parsed: OAuthTokenResp = resp
        .json()
        .map_err(|e| CloudError::Auth(format!("OAuth2 token JSON parse failed: {e}")))?;

    let expires_at_epoch = now_epoch_secs() + parsed.expires_in.unwrap_or(3600);
    Ok((
        CachedToken {
            access_token: parsed.access_token,
            expires_at_epoch,
        },
        parsed.refresh_token,
    ))
}

fn urlencode_simple(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn open_system_browser(url: &str) -> bool {
    #[cfg(windows)]
    {
        // Use rundll32 directly instead of `cmd /c start` so `&` query
        // parameters in the OAuth2 URL are never split by cmd.exe.
        Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(url).spawn().is_ok()
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(url).spawn().is_ok()
    }
}

/// Interactive Entra ID login via system browser + localhost callback.
pub fn perform_browser_login() -> Result<TokenCache, CloudError> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| CloudError::Auth(format!("failed to bind OAuth callback port: {e}")))?;
    let port = listener
        .local_addr()
        .map_err(|e| CloudError::Auth(format!("failed to read callback port: {e}")))?
        .port();

    let redirect_uri = format!("http://localhost:{port}");
    let verifier = format!(
        "oryxis_{}_{}_pkce_verifier_padding_0123456789abcdef",
        now_epoch_secs(),
        std::process::id()
    );
    let state = format!("st_{}_{}", now_epoch_secs(), port);

    let auth_url = format!(
        "https://login.microsoftonline.com/organizations/oauth2/v2.0/authorize?client_id={}&response_type=code&redirect_uri={}&response_mode=query&scope={}&state={}&code_challenge={}&code_challenge_method=plain",
        AZURE_PUBLIC_CLIENT_ID,
        urlencode_simple(&redirect_uri),
        urlencode_simple(ARM_SCOPE),
        urlencode_simple(&state),
        urlencode_simple(&verifier),
    );

    if !open_system_browser(&auth_url) {
        return Err(CloudError::Auth("failed to launch system browser for Entra ID login".into()));
    }

    let (mut stream, _) = listener
        .accept()
        .map_err(|e| CloudError::Auth(format!("OAuth callback accept failed: {e}")))?;

    let mut buf = [0u8; 4096];
    let n = stream.read(&mut buf).unwrap_or(0);
    let req_line = String::from_utf8_lossy(&buf[..n])
        .lines()
        .next()
        .unwrap_or("")
        .to_string();

    let query = req_line
        .split_whitespace()
        .nth(1)
        .and_then(|p| p.split_once('?').map(|x| x.1))
        .unwrap_or("");

    let code = query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        if k == "code" {
            Some(v.to_string())
        } else {
            None
        }
    });

    let html = if code.is_some() {
        "<html><body style='font-family:sans-serif;text-align:center;padding:40px'><h2>Oryxis Azure Login Complete</h2><p>You can close this window and return to Oryxis.</p></body></html>"
    } else {
        "<html><body style='font-family:sans-serif;text-align:center;padding:40px'><h2>Oryxis Azure Login Failed</h2><p>Please check the error in Oryxis.</p></body></html>"
    };
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n{}",
        html.len(),
        html
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();

    let code = code.ok_or_else(|| CloudError::Auth("OAuth callback did not contain code".into()))?;

    let client = http_client(15);
    let resp = client
        .post(TOKEN_ENDPOINT)
        .form(&[
            ("client_id", AZURE_PUBLIC_CLIENT_ID),
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &redirect_uri),
            ("code_verifier", &verifier),
            ("scope", ARM_SCOPE),
        ])
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| CloudError::Auth(format!("OAuth2 token exchange failed: {e}")))?;

    let tok: OAuthTokenResp = resp
        .json()
        .map_err(|e| CloudError::Auth(format!("OAuth2 exchange JSON parse failed: {e}")))?;

    let mut cache = load_token_cache();
    cache.arm = Some(CachedToken {
        access_token: tok.access_token,
        expires_at_epoch: now_epoch_secs() + tok.expires_in.unwrap_or(3600),
    });
    if let Some(rt) = tok.refresh_token {
        cache.refresh_token = Some(rt.clone());
        if let Ok((ssh_tok, new_rt)) = refresh_token_via_oauth2(&rt, SSH_SCOPE) {
            cache.ssh = Some(ssh_tok);
            if let Some(rt2) = new_rt {
                cache.refresh_token = Some(rt2);
            }
        }
    }
    cache.extensions_verified = true;
    save_token_cache(&cache);
    Ok(cache)
}

/// Obtain a valid ARM bearer token without invoking `az` CLI.
///
/// Order:
/// 1. Cached valid ARM token (if not `force_refresh`)
/// 2. Refresh via cached OAuth2 `refresh_token`
/// 3. Interactive browser login popup
pub fn get_arm_token(force_refresh: bool, allow_interactive: bool) -> Result<String, CloudError> {
    let mut cache = load_token_cache();
    if !force_refresh
        && let Some(ref tok) = cache.arm
        && is_token_valid(tok)
    {
        return Ok(tok.access_token.clone());
    }

    if let Some(ref rt) = cache.refresh_token.clone()
        && let Ok((tok, new_rt)) = refresh_token_via_oauth2(rt, ARM_SCOPE)
    {
        if let Some(rt2) = new_rt {
            cache.refresh_token = Some(rt2);
        }
        let access = tok.access_token.clone();
        cache.arm = Some(tok);
        save_token_cache(&cache);
        return Ok(access);
    }

    if allow_interactive {
        let new_cache = perform_browser_login()?;
        if let Some(tok) = new_cache.arm {
            return Ok(tok.access_token);
        }
    }

    Err(CloudError::Auth(
        "No valid Azure Entra ID token cached. Please sign in with Entra ID.".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_validity_respects_5min_margin() {
        let now = now_epoch_secs();
        assert!(!is_token_valid(&CachedToken {
            access_token: "".into(),
            expires_at_epoch: now + 3600,
        }));
        assert!(!is_token_valid(&CachedToken {
            access_token: "abc".into(),
            expires_at_epoch: now + 120,
        }));
        assert!(is_token_valid(&CachedToken {
            access_token: "abc".into(),
            expires_at_epoch: now + 600,
        }));
    }

    #[test]
    fn urlencode_encodes_spaces_and_symbols() {
        assert_eq!(
            urlencode_simple("http://localhost:8080/a b"),
            "http%3A%2F%2Flocalhost%3A8080%2Fa%20b"
        );
    }
}
