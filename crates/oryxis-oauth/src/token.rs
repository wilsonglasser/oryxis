//! The token endpoint's two requests a desktop app makes: trading an
//! authorization code (RFC 6749 4.1.3, with PKCE's verifier) and
//! refreshing (RFC 6749 6). A public client: no secret goes with either.

use std::fmt;
use std::time::Duration;

use serde::Deserialize;
use zeroize::{Zeroize as _, Zeroizing};

use crate::Error;
use crate::http::{form, post_form};

/// What a token endpoint granted.
pub struct Tokens {
    pub access_token: Zeroizing<String>,
    /// How long the access token lives, when the provider said.
    pub expires_in: Option<Duration>,
    /// Present when the grant can be renewed without the person. Some
    /// providers hand out a NEW one at every refresh and retire the old
    /// at once (GitHub, Microsoft): the caller keeps the latest.
    pub refresh_token: Option<Zeroizing<String>>,
    /// The scopes granted, space separated, when the provider said.
    pub scope: Option<String>,
    /// OpenID Connect's id token, when one was asked for.
    pub id_token: Option<Zeroizing<String>>,
}

impl fmt::Debug for Tokens {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tokens")
            .field("access_token", &"<redacted>")
            .field("expires_in", &self.expires_in)
            .field("refresh_token", &self.refresh_token.as_ref().map(|_| "<redacted>"))
            .field("scope", &self.scope)
            .finish_non_exhaustive()
    }
}

#[derive(Deserialize)]
struct Raw {
    access_token: Option<String>,
    expires_in: Option<u64>,
    refresh_token: Option<String>,
    scope: Option<String>,
    id_token: Option<String>,
}

impl Drop for Raw {
    fn drop(&mut self) {
        for secret in [&mut self.access_token, &mut self.refresh_token, &mut self.id_token].into_iter().flatten() {
            secret.zeroize();
        }
    }
}

/// Read a successful token answer.
pub fn parse(body: &[u8]) -> Result<Tokens, Error> {
    let mut raw: Raw = serde_json::from_slice(body).map_err(|e| Error::other(format!("the token answer: {e}")))?;
    let access_token = raw.access_token.take().filter(|t| !t.is_empty());
    let Some(access_token) = access_token else {
        return Err(Error::other("the token answer carries no access token"));
    };
    Ok(Tokens {
        access_token: Zeroizing::new(access_token),
        // 0 means nothing useful; treat it as "not said".
        expires_in: raw.expires_in.filter(|s| *s > 0).map(Duration::from_secs),
        refresh_token: raw.refresh_token.take().filter(|t| !t.is_empty()).map(Zeroizing::new),
        scope: raw.scope.take(),
        id_token: raw.id_token.take().filter(|t| !t.is_empty()).map(Zeroizing::new),
    })
}

/// Trade the code the browser brought back. `redirect_uri` must be the
/// one the authorization request carried (RFC 6749 4.1.3), `None` when
/// it carried none (Dropbox's copy-the-code page). `extra` adds what a
/// provider wants beyond the standard (a scope, a key binding).
pub async fn exchange_code(
    token_url: &str,
    client_id: &str,
    code: &str,
    redirect_uri: Option<&str>,
    verifier: &str,
    extra: &[(&str, &str)],
) -> Result<Tokens, Error> {
    let mut pairs = vec![
        ("client_id", client_id),
        ("grant_type", "authorization_code"),
        ("code", code),
        ("code_verifier", verifier),
    ];
    if let Some(redirect_uri) = redirect_uri {
        pairs.push(("redirect_uri", redirect_uri));
    }
    pairs.extend_from_slice(extra);
    let body = post_form(token_url, form(&pairs).as_bytes()).await?;
    parse(&body)
}

/// Renew the access token with a refresh token. A refusal that
/// [`Error::needs_sign_in`] means the grant is gone.
pub async fn refresh(
    token_url: &str,
    client_id: &str,
    refresh_token: &str,
    extra: &[(&str, &str)],
) -> Result<Tokens, Error> {
    let mut pairs = vec![
        ("client_id", client_id),
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
    ];
    pairs.extend_from_slice(extra);
    let body = post_form(token_url, form(&pairs).as_bytes()).await?;
    parse(&body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_answer_is_read_and_printed_redacted() {
        let tokens = parse(
            br#"{"access_token":"at","token_type":"bearer","expires_in":28800,
                "refresh_token":"rt","scope":"","id_token":"it"}"#,
        )
        .unwrap();
        assert_eq!(tokens.access_token.as_str(), "at");
        assert_eq!(tokens.refresh_token.as_deref().map(String::as_str), Some("rt"));
        assert_eq!(tokens.expires_in, Some(Duration::from_secs(28800)));
        let printed = format!("{tokens:?}");
        assert!(!printed.contains("\"at\"") && !printed.contains("rt\""), "{printed}");
    }

    #[test]
    fn an_answer_without_an_access_token_is_not_a_grant() {
        assert!(parse(br#"{"token_type":"bearer"}"#).is_err());
        assert!(parse(br#"{"access_token":""}"#).is_err());
        let bare = parse(br#"{"access_token":"x","expires_in":0,"refresh_token":""}"#).unwrap();
        assert_eq!((bare.expires_in, bare.refresh_token.is_none()), (None, true));
    }
}
