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

/// Mint a 1-hour Entra ID OpenSSH certificate directly via OAuth2 REST API.
pub fn mint_aad_ssh_cert(pub_key_path: &str, cert_path: &str) -> Result<(), CloudError> {
    let pub_text = fs::read_to_string(pub_key_path)
        .map_err(|e| CloudError::Other(format!("failed to read public key: {e}")))?;
    let key_id = format!("oryxis-az-{}", now_epoch_secs());
    let req_cnf = build_rsa_jwk_req_cnf(&pub_text, &key_id)?;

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

    fs::write(
        cert_path,
        format!("ssh-rsa-cert-v01@openssh.com {}", cert_resp.access_token),
    )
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

/// Generate an OpenSSH RSA keypair in pure Rust (no external `ssh-keygen`).
fn generate_rsa_keypair_files(
    priv_key_path: &std::path::Path,
    pub_key_path: &std::path::Path,
) -> Result<(), CloudError> {
    let mut rng = rand::rng();
    let priv_key = ssh_key::PrivateKey::random(&mut rng, ssh_key::Algorithm::Rsa { hash: None })
        .map_err(|e| CloudError::Other(format!("failed to generate RSA keypair: {e}")))?;

    let priv_openssh = priv_key
        .to_openssh(ssh_key::LineEnding::LF)
        .map_err(|e| CloudError::Other(format!("failed to encode OpenSSH private key: {e}")))?;
    let pub_openssh = priv_key
        .public_key()
        .to_openssh()
        .map_err(|e| CloudError::Other(format!("failed to encode OpenSSH public key: {e}")))?;

    fs::write(priv_key_path, priv_openssh.as_bytes())
        .map_err(|e| CloudError::Other(format!("failed to write private key: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(priv_key_path, fs::Permissions::from_mode(0o600));
    }
    fs::write(pub_key_path, format!("{pub_openssh}\n"))
        .map_err(|e| CloudError::Other(format!("failed to write public key: {e}")))?;
    Ok(())
}

/// Reuse a shared ephemeral RSA keypair and 1-hour AAD SSH certificate
/// under `~/.az-ssh-sessions/_shared/` across all connections (matching
/// `az-ssh`'s 50-minute reuse window).
///
/// Returns `(private_key_path, cert_path, principal_username)`.
pub fn ensure_shared_ssh_cert(force_refresh: bool) -> Result<(String, String, String), CloudError> {
    #[derive(serde::Serialize, serde::Deserialize)]
    struct SharedCertMeta {
        username: String,
        created_at_epoch: u64,
    }

    let shared_dir = dirs::home_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join(".az-ssh-sessions")
        .join("_shared");
    fs::create_dir_all(&shared_dir)
        .map_err(|e| CloudError::Other(format!("failed to create shared cert dir: {e}")))?;

    let priv_key = shared_dir.join("id_rsa");
    let pub_key = shared_dir.join("id_rsa.pub");
    let cert_file = shared_dir.join("id_rsa.pub-aadcert.pub");
    let meta_file = shared_dir.join("cert_meta.json");

    let priv_str = priv_key.to_string_lossy().to_string();
    let pub_str = pub_key.to_string_lossy().to_string();
    let cert_str = cert_file.to_string_lossy().to_string();

    if !force_refresh
        && priv_key.exists()
        && cert_file.exists()
        && meta_file.exists()
        && let Ok(content) = fs::read_to_string(&meta_file)
        && let Ok(meta) = serde_json::from_str::<SharedCertMeta>(&content)
        && now_epoch_secs().saturating_sub(meta.created_at_epoch) <= 3000
    {
        return Ok((priv_str, cert_str, meta.username));
    }

    if !priv_key.exists() || !pub_key.exists() {
        generate_rsa_keypair_files(&priv_key, &pub_key)?;
    }

    mint_aad_ssh_cert(&pub_str, &cert_str)?;
    let username = extract_principal_from_cert(&cert_str)?;

    let meta = SharedCertMeta {
        username: username.clone(),
        created_at_epoch: now_epoch_secs(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&meta) {
        let _ = fs::write(&meta_file, json);
    }

    Ok((priv_str, cert_str, username))
}

#[cfg(test)]
mod tests {
    use super::*;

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
