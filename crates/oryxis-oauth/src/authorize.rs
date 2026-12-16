//! The authorization code with PKCE, answered at a loopback port: build
//! the address the browser opens, wait for the code, trade it.

use std::fmt;

use zeroize::Zeroizing;

use crate::loopback::{Loopback, Page, Ports};
use crate::pkce::{Pkce, random_token};
use crate::{Error, SIGN_IN_TIMEOUT, Tokens, token};

/// What a provider's authorization request is made of.
#[derive(Debug, Clone)]
pub struct AuthorizationRequest {
    /// The provider's authorization endpoint.
    pub authorize_url: String,
    /// The token endpoint the code is traded at.
    pub token_url: String,
    pub client_id: String,
    /// Space separated, `None` when the provider takes the app's
    /// registered permissions instead (Dropbox's scoped apps take both).
    pub scope: Option<String>,
    /// The ports the redirect may name.
    pub ports: Ports,
    /// The redirect's host as REGISTERED (`localhost` or `127.0.0.1`):
    /// providers compare the string, not the address.
    pub redirect_host: &'static str,
    /// The redirect's path as REGISTERED: `""` (Microsoft's
    /// `http://localhost`, which ignores the port and nothing else) or
    /// `"/"`. The port reads the root either way.
    pub redirect_path: &'static str,
    /// Provider parameters beyond the standard (`prompt`,
    /// `token_access_type`, ...).
    pub extra: Vec<(&'static str, String)>,
}

impl AuthorizationRequest {
    /// Open the port and build the address the browser goes to.
    pub async fn begin(&self) -> Result<PendingSignIn, Error> {
        if self.client_id.trim().is_empty() {
            return Err(Error::other("no application (client) id"));
        }
        let loopback = Loopback::open(self.ports).await?;
        let redirect_uri = format!("http://{}:{}{}", self.redirect_host, loopback.port(), self.redirect_path);
        let state = random_token()?;
        let pkce = Pkce::new()?;
        let mut query = url::form_urlencoded::Serializer::new(String::new());
        query
            .append_pair("client_id", self.client_id.trim())
            .append_pair("response_type", "code")
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("state", &state)
            .append_pair("code_challenge", &pkce.challenge)
            .append_pair("code_challenge_method", "S256");
        if let Some(scope) = &self.scope {
            query.append_pair("scope", scope);
        }
        for (name, value) in &self.extra {
            query.append_pair(name, value);
        }
        let separator = if self.authorize_url.contains('?') { '&' } else { '?' };
        let url = format!("{}{separator}{}", self.authorize_url, query.finish());
        Ok(PendingSignIn {
            url,
            loopback,
            state,
            verifier: pkce.verifier,
            redirect_uri,
            token_url: self.token_url.clone(),
            client_id: self.client_id.trim().to_owned(),
        })
    }
}

/// A sign-in under way: the browser has to be sent to [`Self::url`],
/// then [`Self::finish`] waits for its answer. Dropping it closes the
/// port.
pub struct PendingSignIn {
    url: String,
    loopback: Loopback,
    state: String,
    verifier: Zeroizing<String>,
    redirect_uri: String,
    token_url: String,
    client_id: String,
}

impl fmt::Debug for PendingSignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PendingSignIn").field("redirect_uri", &self.redirect_uri).finish_non_exhaustive()
    }
}

impl PendingSignIn {
    /// Where the browser goes to sign in.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Wait for the browser's answer (at most [`SIGN_IN_TIMEOUT`]) and
    /// trade its code at the token endpoint.
    pub async fn finish(self, page: &Page) -> Result<Tokens, Error> {
        let code = tokio::time::timeout(SIGN_IN_TIMEOUT, self.loopback.wait_for_code(&self.state, page))
            .await
            .map_err(|_| Error::TimedOut)??;
        drop(self.loopback);
        token::exchange_code(&self.token_url, &self.client_id, &code, Some(&self.redirect_uri), &self.verifier, &[])
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(ports: Ports) -> AuthorizationRequest {
        AuthorizationRequest {
            authorize_url: "https://login.example.com/authorize".into(),
            token_url: "https://login.example.com/token".into(),
            client_id: " app-id ".into(),
            scope: Some("files offline_access".into()),
            ports,
            redirect_host: "localhost",
            redirect_path: "/",
            extra: vec![("token_access_type", "offline".into())],
        }
    }

    #[tokio::test]
    async fn the_address_carries_pkce_state_and_the_exact_redirect() {
        let pending = request(Ports::Any).begin().await.unwrap();
        let url = url::Url::parse(pending.url()).unwrap();
        let get = |name: &str| url.query_pairs().find(|(n, _)| n == name).map(|(_, v)| v.into_owned());
        assert_eq!(get("client_id").as_deref(), Some("app-id"));
        assert_eq!(get("response_type").as_deref(), Some("code"));
        assert_eq!(get("code_challenge_method").as_deref(), Some("S256"));
        assert_eq!(get("scope").as_deref(), Some("files offline_access"));
        assert_eq!(get("token_access_type").as_deref(), Some("offline"));
        assert_eq!(get("state").as_deref(), Some(pending.state.as_str()));
        assert_eq!(
            get("redirect_uri").as_deref(),
            Some(format!("http://localhost:{}/", pending.loopback.port()).as_str())
        );
        // The verifier never leaves this process.
        assert!(!pending.url().contains(pending.verifier.as_str()));
    }

    #[tokio::test]
    async fn no_app_id_is_refused_before_a_port_opens() {
        let mut empty = request(Ports::Any);
        empty.client_id = "  ".into();
        assert!(empty.begin().await.is_err());
    }
}
