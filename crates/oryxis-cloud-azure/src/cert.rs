//! Pure-Rust Entra ID (AAD) SSH certificate minting.
//!
//! Replaces `az ssh cert` by sending an OpenSSH `ssh-rsa` public key as
//! JWK (`req_cnf`) directly to Microsoft's OAuth2 v2.0 token endpoint with
//! `token_type=ssh-cert`.

use std::fs;

use base64::engine::general_purpose::{STANDARD, URL_SAFE};
use base64::Engine;
use serde::Deserialize;

use oryxis_cloud::CloudError;

use crate::auth::{
    http_client, load_token_cache, now_epoch_secs, perform_browser_login, save_token_cache,
    AZURE_PUBLIC_CLIENT_ID, SSH_SCOPE,
};

const TOKEN_ENDPOINT: &str = "https://login.microsoftonline.com/organizations/oauth2/v2.0/token";

/// Build the `req_cnf` JWK JSON string from an OpenSSH `ssh-rsa` public key.
pub fn build_rsa_jwk_req_cnf(pub_text: &str, key_id: &str) -> Result<String, CloudError> {
    let parts: Vec<&str> = pub_text.split_whitespace().collect();
    if parts.len() < 2 || parts[0] != "ssh-rsa" {
        return Err(CloudError::InvalidConfig(
            "Public key must be in 'ssh-rsa <base64>' format".into(),
        ));
    }
    let key_bytes = STANDARD
        .decode(parts[1])
        .map_err(|e| CloudError::InvalidConfig(format!("invalid base64 public key: {e}")))?;

    let mut fields: Vec<&[u8]> = Vec::new();
    let mut offset = 0;
    while offset + 4 <= key_bytes.len() {
        let len = u32::from_be_bytes([
            key_bytes[offset],
            key_bytes[offset + 1],
            key_bytes[offset + 2],
            key_bytes[offset + 3],
        ]) as usize;
        offset += 4;
        if offset + len > key_bytes.len() {
            return Err(CloudError::InvalidConfig(
                "Malformed ssh-rsa public key bytes".into(),
            ));
        }
        fields.push(&key_bytes[offset..offset + len]);
        offset += len;
    }
    if fields.len() < 3 || fields[0] != b"ssh-rsa" {
        return Err(CloudError::InvalidConfig(
            "Encoded public key is not valid ssh-rsa".into(),
        ));
    }

    Ok(serde_json::json!({
        "kty": "RSA",
        "n": URL_SAFE.encode(fields[2]),
        "e": URL_SAFE.encode(fields[1]),
        "kid": key_id,
    })
    .to_string())
}

/// Mint a 1-hour Entra ID OpenSSH certificate directly via OAuth2 REST API
/// from an in-memory OpenSSH `ssh-rsa` public key string, returning the full
/// `ssh-rsa-cert-v01@openssh.com <cert>` line without writing to disk.
pub fn mint_aad_ssh_cert_from_pub(pub_text: &str) -> Result<String, CloudError> {
    let key_id = format!("oryxis-az-{}", now_epoch_secs());
    let req_cnf = build_rsa_jwk_req_cnf(pub_text, &key_id)?;

    let mut cache = load_token_cache();
    if cache.refresh_token.is_none() {
        cache = perform_browser_login()?;
    }
    let refresh_token = cache
        .refresh_token
        .clone()
        .ok_or_else(|| CloudError::Auth("No OAuth2 refresh_token available".into()))?;

    #[derive(Deserialize)]
    struct SshCertResp {
        access_token: String,
        #[serde(default)]
        refresh_token: Option<String>,
    }

    let client = http_client(15);
    let send_cert_req = |rt: &str| {
        client
            .post(TOKEN_ENDPOINT)
            .form(&[
                ("client_id", AZURE_PUBLIC_CLIENT_ID),
                ("grant_type", "refresh_token"),
                ("refresh_token", rt),
                ("scope", SSH_SCOPE),
                ("token_type", "ssh-cert"),
                ("req_cnf", &req_cnf),
                ("key_id", &key_id),
            ])
            .send()
            .and_then(|r| r.error_for_status())
    };

    let resp = match send_cert_req(&refresh_token) {
        Ok(r) => r,
        Err(_) => {
            // Refresh token expired or revoked: re-authenticate interactively
            // via browser login and retry minting once.
            cache = perform_browser_login()?;
            let fresh_rt = cache
                .refresh_token
                .clone()
                .ok_or_else(|| CloudError::Auth("No OAuth2 refresh_token available".into()))?;
            send_cert_req(&fresh_rt)
                .map_err(|e| CloudError::Auth(format!("AAD SSH cert request failed: {e}")))?
        }
    };

    let cert_resp: SshCertResp = resp
        .json()
        .map_err(|e| CloudError::Auth(format!("AAD SSH cert JSON parse failed: {e}")))?;

    if let Some(new_rt) = cert_resp.refresh_token {
        cache.refresh_token = Some(new_rt);
        save_token_cache(&cache);
    }

    Ok(format!("ssh-rsa-cert-v01@openssh.com {}", cert_resp.access_token))
}

/// Mint a 1-hour Entra ID OpenSSH certificate directly via OAuth2 REST API
/// and write it to `cert_path`.
pub fn mint_aad_ssh_cert(pub_key_path: &str, cert_path: &str) -> Result<(), CloudError> {
    let pub_text = fs::read_to_string(pub_key_path)
        .map_err(|e| CloudError::Other(format!("failed to read public key: {e}")))?;
    let cert_line = mint_aad_ssh_cert_from_pub(&pub_text)?;
    fs::write(cert_path, cert_line)
        .map_err(|e| CloudError::Other(format!("failed to write SSH cert: {e}")))?;
    Ok(())
}

/// Extract the login principal (e.g. `user@company.com`) from an OpenSSH
/// AAD certificate using pure-Rust `ssh-key` parsing (no external `ssh-keygen`).
pub fn extract_principal_from_cert(cert_path: &str) -> Result<String, CloudError> {
    let text = fs::read_to_string(cert_path)
        .map_err(|e| CloudError::Other(format!("failed to read SSH certificate: {e}")))?;
    extract_principal_from_cert_str(&text)
}

/// Parse an OpenSSH certificate line and return its first valid principal.
pub(crate) fn extract_principal_from_cert_str(cert_text: &str) -> Result<String, CloudError> {
    let cert = ssh_key::Certificate::from_openssh(cert_text.trim())
        .map_err(|e| CloudError::Other(format!("failed to parse OpenSSH certificate: {e}")))?;
    cert.valid_principals()
        .first()
        .map(|p| p.to_lowercase())
        .ok_or_else(|| {
            CloudError::Other("could not find principal (username) in AAD SSH certificate".into())
        })
}

/// Generate an ephemeral OpenSSH RSA keypair in memory (pure Rust, no disk
/// writes and no external `ssh-keygen`).
fn generate_rsa_keypair_in_memory() -> Result<(String, String), CloudError> {
    let mut rng = rand::rng();
    let priv_key = ssh_key::PrivateKey::random(&mut rng, ssh_key::Algorithm::Rsa { hash: None })
        .map_err(|e| CloudError::Other(format!("failed to generate RSA keypair: {e}")))?;

    let priv_openssh = priv_key
        .to_openssh(ssh_key::LineEnding::LF)
        .map_err(|e| CloudError::Other(format!("failed to encode OpenSSH private key: {e}")))?
        .to_string();
    let pub_openssh = priv_key
        .public_key()
        .to_openssh()
        .map_err(|e| CloudError::Other(format!("failed to encode OpenSSH public key: {e}")))?;

    Ok((priv_openssh, pub_openssh))
}

#[derive(Clone)]
struct InMemorySharedCert {
    private_key_pem: String,
    cert_text: String,
    username: String,
    created_at_epoch: u64,
}

static SHARED_CERT_CACHE: std::sync::OnceLock<std::sync::Mutex<Option<InMemorySharedCert>>> =
    std::sync::OnceLock::new();

/// Reuse an in-memory ephemeral RSA keypair and 1-hour AAD SSH certificate
/// across connections (50-minute reuse window). Never writes private keys or
/// certificates to disk in plaintext.
///
/// Returns `(private_key_pem, cert_openssh_text, principal_username)`.
pub fn ensure_shared_ssh_cert(force_refresh: bool) -> Result<(String, String, String), CloudError> {
    let lock = SHARED_CERT_CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if !force_refresh
        && let Ok(guard) = lock.lock()
        && let Some(cached) = guard.as_ref()
        && now_epoch_secs().saturating_sub(cached.created_at_epoch) <= 3000
    {
        return Ok((
            cached.private_key_pem.clone(),
            cached.cert_text.clone(),
            cached.username.clone(),
        ));
    }

    let (private_key_pem, pub_openssh) = generate_rsa_keypair_in_memory()?;
    let cert_text = mint_aad_ssh_cert_from_pub(&pub_openssh)?;
    let username = extract_principal_from_cert_str(&cert_text)?;

    if let Ok(mut guard) = lock.lock() {
        *guard = Some(InMemorySharedCert {
            private_key_pem: private_key_pem.clone(),
            cert_text: cert_text.clone(),
            username: username.clone(),
            created_at_epoch: now_epoch_secs(),
        });
    }

    Ok((private_key_pem, cert_text, username))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_in_memory_rsa_keypair_and_builds_jwk() {
        let (priv_pem, pub_openssh) = generate_rsa_keypair_in_memory().unwrap();
        assert!(priv_pem.contains("BEGIN OPENSSH PRIVATE KEY"));
        assert!(pub_openssh.starts_with("ssh-rsa "));
        let jwk = build_rsa_jwk_req_cnf(&pub_openssh, "test-kid").unwrap();
        assert!(jwk.contains("\"kty\":\"RSA\""));
        assert!(jwk.contains("\"kid\":\"test-kid\""));
    }

    #[test]
    fn rejects_non_rsa_public_key() {
        let err = build_rsa_jwk_req_cnf("ssh-ed25519 AAAA", "k1").unwrap_err();
        assert!(matches!(err, CloudError::InvalidConfig(_)));
    }

    #[test]
    fn rejects_malformed_base64_rsa_key() {
        let err = build_rsa_jwk_req_cnf("ssh-rsa !!!invalid!!!", "k2").unwrap_err();
        assert!(matches!(err, CloudError::InvalidConfig(_)));
    }
}
