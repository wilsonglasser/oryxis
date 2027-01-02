//! Pure-Rust Entra ID (Azure AD) OAuth2 authentication and in-memory token cache.
//!
//! Eliminates external `az` CLI calls for token acquisition and refresh:
//! - Reuses cached ARM / SSH access tokens (with a 5-minute safety margin)
//! - Refreshes tokens directly against Microsoft's OAuth2 v2.0 endpoint
//! - Delegates interactive browser PKCE login to `oryxis-oauth`
//! - Never writes plaintext files or prompts the OS keychain; callers
//!   persist the serialized cache inside Oryxis's encrypted vault.

use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use oryxis_cloud::CloudError;

/// Azure CLI public client ID (supports Azure ARM + AAD SSH cert scopes).
pub const AZURE_PUBLIC_CLIENT_ID: &str = "04b07795-8ddb-461a-bbee-02f9e1bf7b46";
pub const ARM_SCOPE: &str = "https://management.azure.com/.default offline_access openid profile";
pub const SSH_SCOPE: &str =
    "https://pas.windows.net/CheckMyAccess/Linux/.default offline_access openid profile";
const AUTHORIZE_ENDPOINT: &str =
    "https://login.microsoftonline.com/organizations/oauth2/v2.0/authorize";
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

static IN_MEMORY_TOKEN_CACHE: OnceLock<Mutex<Option<TokenCache>>> = OnceLock::new();
static OAUTH_PAGE_MESSAGES: OnceLock<Mutex<(String, String)>> = OnceLock::new();

/// Override the localized browser callback page messages used by `oryxis-oauth`.
pub fn set_oauth_page_messages(done: String, failed: String) {
    let lock = OAUTH_PAGE_MESSAGES.get_or_init(|| {
        Mutex::new((
            "Signed in to Azure. You can close this window and return to Oryxis.".to_string(),
            "Azure sign-in did not complete. Return to Oryxis for details.".to_string(),
        ))
    });
    if let Ok(mut guard) = lock.lock() {
        *guard = (done, failed);
    }
}

fn current_oauth_page() -> oryxis_oauth::Page {
    if let Some(lock) = OAUTH_PAGE_MESSAGES.get()
        && let Ok(guard) = lock.lock()
    {
        return oryxis_oauth::Page {
            done: guard.0.clone(),
            failed: guard.1.clone(),
        };
    }
    oryxis_oauth::Page {
        done: std::env::var("ORYXIS_OAUTH_PAGE_DONE").unwrap_or_else(|_| {
            "Signed in to Azure. You can close this window and return to Oryxis.".to_string()
        }),
        failed: std::env::var("ORYXIS_OAUTH_PAGE_FAILED").unwrap_or_else(|_| {
            "Azure sign-in did not complete. Return to Oryxis for details.".to_string()
        }),
    }
}

pub fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Seed the in-memory Entra ID token cache from a JSON string decrypted from
/// Oryxis's encrypted vault.
pub fn seed_token_cache_json(json: &str) {
    if let Ok(parsed) = serde_json::from_str::<TokenCache>(json) {
        let lock = IN_MEMORY_TOKEN_CACHE.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = lock.lock() {
            *guard = Some(parsed);
        }
    }
}

/// Export the current in-memory Entra ID token cache as JSON for encrypted
/// persistence in Oryxis's vault.
pub fn export_token_cache_json() -> Option<String> {
    let lock = IN_MEMORY_TOKEN_CACHE.get()?;
    let guard = lock.lock().ok()?;
    let cache = guard.as_ref()?;
    if cache.arm.is_none() && cache.ssh.is_none() && cache.refresh_token.is_none() {
        return None;
    }
    serde_json::to_string(cache).ok()
}

/// Load the Entra ID token cache from process memory.
pub fn load_token_cache() -> TokenCache {
    let lock = IN_MEMORY_TOKEN_CACHE.get_or_init(|| Mutex::new(None));
    lock.lock()
        .ok()
        .and_then(|guard| guard.clone())
        .unwrap_or_default()
}

/// Update the in-memory Entra ID token cache (persisted by the host app in
/// Oryxis's encrypted vault; never writes plaintext files or OS keychain).
pub fn save_token_cache(cache: &TokenCache) {
    let lock = IN_MEMORY_TOKEN_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(cache.clone());
    }
}

/// Clear the in-memory Entra ID token cache.
pub fn clear_token_cache() {
    let lock = IN_MEMORY_TOKEN_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = None;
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

fn open_system_browser(url: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        // Use rundll32 FileProtocolHandler rather than `cmd /c start`,
        // which splits URLs on `&` and drops OAuth2 query parameters.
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

/// Interactive Entra ID login via `oryxis-oauth` (S256 PKCE + loopback).
pub fn perform_browser_login() -> Result<TokenCache, CloudError> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

    let req = oryxis_oauth::AuthorizationRequest {
        authorize_url: AUTHORIZE_ENDPOINT.to_string(),
        token_url: TOKEN_ENDPOINT.to_string(),
        client_id: AZURE_PUBLIC_CLIENT_ID.to_string(),
        scope: Some(ARM_SCOPE.to_string()),
        ports: oryxis_oauth::Ports::Any,
        redirect_host: "localhost",
        redirect_path: "",
        extra: Vec::new(),
    };

    let page = current_oauth_page();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| CloudError::Other(format!("failed to start OAuth runtime: {e}")))?;

    let tokens = rt.block_on(async move {
        let pending = req
            .begin()
            .await
            .map_err(|e| CloudError::Auth(format!("failed to start Entra ID sign-in: {e}")))?;

        if !open_system_browser(pending.url()) {
            return Err(CloudError::Auth(
                "failed to launch system browser for Entra ID login".into(),
            ));
        }

        pending
            .finish(&page)
            .await
            .map_err(|e| CloudError::Auth(format!("Entra ID OAuth2 sign-in failed: {e}")))
    })?;

    let mut cache = load_token_cache();
    let expires_in = tokens.expires_in.map(|d| d.as_secs()).unwrap_or(3600);
    cache.arm = Some(CachedToken {
        access_token: tokens.access_token.to_string(),
        expires_at_epoch: now_epoch_secs() + expires_in,
    });
    if let Some(rt_val) = tokens.refresh_token {
        let rt_str = rt_val.to_string();
        cache.refresh_token = Some(rt_str.clone());
        if let Ok((ssh_tok, new_rt)) = refresh_token_via_oauth2(&rt_str, SSH_SCOPE) {
            cache.ssh = Some(ssh_tok);
            if let Some(r) = new_rt {
                cache.refresh_token = Some(r);
            }
        }
    }
    save_token_cache(&cache);
    Ok(cache)
}

/// Obtain a valid Azure ARM access token using pure-Rust cache -> refresh -> browser login.
pub fn get_arm_token(force_refresh: bool, allow_interactive: bool) -> Result<String, CloudError> {
    let mut cache = load_token_cache();
    if !force_refresh
        && let Some(ref tok) = cache.arm
        && is_token_valid(tok)
    {
        return Ok(tok.access_token.clone());
    }

    if let Some(ref rt) = cache.refresh_token
        && let Ok((tok, new_rt)) = refresh_token_via_oauth2(rt, ARM_SCOPE)
    {
        let access = tok.access_token.clone();
        cache.arm = Some(tok);
        if let Some(r) = new_rt {
            cache.refresh_token = Some(r);
        }
        save_token_cache(&cache);
        return Ok(access);
    }

    if allow_interactive {
        let fresh = perform_browser_login()?;
        if let Some(tok) = fresh.arm {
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
        let soon = CachedToken {
            access_token: "tok".into(),
            expires_at_epoch: now + 60,
        };
        assert!(!is_token_valid(&soon));

        let fresh = CachedToken {
            access_token: "tok".into(),
            expires_at_epoch: now + 600,
        };
        assert!(is_token_valid(&fresh));
    }
}
