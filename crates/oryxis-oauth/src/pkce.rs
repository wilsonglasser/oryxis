//! PKCE (RFC 7636) and the random values a sign-in carries.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::Digest as _;
use zeroize::Zeroizing;

use crate::Error;

/// 32 random bytes, Base64URL (43 characters): a `state`, or a PKCE
/// verifier (RFC 7636 4.1 asks 43 to 128 unreserved characters).
pub fn random_token() -> Result<String, Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| Error::other(format!("the random source: {e}")))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// A verifier and its S256 challenge. The verifier stays in this process
/// until the code is traded; only the challenge goes to the browser.
pub struct Pkce {
    pub verifier: Zeroizing<String>,
    pub challenge: String,
}

impl Pkce {
    pub fn new() -> Result<Self, Error> {
        let verifier = Zeroizing::new(random_token()?);
        let challenge = challenge_of(&verifier);
        Ok(Self { verifier, challenge })
    }
}

/// `BASE64URL(SHA256(verifier))`, RFC 7636 4.2.
fn challenge_of(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(verifier.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_is_rfc_7636s() {
        // RFC 7636 Appendix B.
        assert_eq!(
            challenge_of("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn tokens_are_long_enough_and_unreserved() {
        let token = random_token().unwrap();
        assert_eq!(token.len(), 43);
        assert!(token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        assert_ne!(token, random_token().unwrap());
    }
}
