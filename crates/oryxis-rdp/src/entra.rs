//! The Microsoft Entra ID login of a desktop (RDS AAD, [MS-RDPBCGR]
//! 5.4.5.4): the person signs in in the browser, Entra hands back a
//! proof-of-possession token for that desktop, and the session signs the
//! desktop's nonce with it instead of sending a password.
//!
//! The browser half follows OAuth for native apps (RFC 8252): the
//! authorization code comes back to a port this machine listens on at the
//! loopback address only while the sign-in runs, guarded by `state` and
//! PKCE, and the PoP key never leaves this process. The token and the
//! assertion are IronRDP's (`ironrdp-client/src/entra.rs`, MIT /
//! Apache-2.0), ported here because the connector only carries the
//! exchange: the client that owns the OAuth half is not a library this
//! app takes.
//!
//! The assertion is not bound to the TLS channel: TLS alone authenticates
//! the server (5.4.5.4). A certificate accepted by mistake hands the
//! login to whoever presented it, which is why the app's question says so
//! for an Entra host.
//!
//! [MS-RDPBCGR]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/

use std::fmt;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ironrdp_connector::ClientConnector;
use picky::jose::jwk::Jwk;
use picky::jose::jws::{Jws, JwsAlg};
use picky::key::PrivateKey;
use serde::{Deserialize, Serialize};
use sha2::Digest as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use zeroize::{Zeroize as _, Zeroizing};

use crate::RdpError;

/// Oryxis's own registration in Entra: a multi-tenant public client whose
/// redirect is `http://localhost` (any port). A tenant's administrator
/// approves it once; [`EntraApp`] can name another one instead.
pub const ORYXIS_ENTRA_CLIENT_ID: &str = "b5cc3899-961b-4874-aec2-5cfb1e138f42";

const LOGIN_HOST: &str = "https://login.microsoftonline.com";
/// The authority a multi-tenant app signs in at: any work or school
/// account, the tenant decided by the account.
const COMMON: &str = "common";
const MAX_AUTHORITY_RESPONSE: usize = 64 * 1024;
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
/// CHOSEN: long enough for a password, a second factor and a consent
/// page; past it the port closes and the dial ends.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// The browser's request at the loopback port: a request line, headers
/// and (`form_post`) a form. Anything bigger is not Entra's answer.
const MAX_REQUEST: usize = 16 * 1024;
const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(10);

/// The app registration the sign-in runs as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntraApp {
    /// The application (client) id.
    pub client_id: String,
    /// The directory (tenant) id or domain the app lives in, for an app
    /// registered for one tenant only (Entra refuses those at the common
    /// authority). `None` = any tenant.
    pub tenant: Option<String>,
}

impl Default for EntraApp {
    fn default() -> Self {
        Self { client_id: ORYXIS_ENTRA_CLIENT_ID.to_owned(), tenant: None }
    }
}

impl EntraApp {
    /// The authority every request of the sign-in goes to.
    fn authority(&self) -> Result<String, RdpError> {
        let tenant = match self.tenant.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            None => COMMON,
            Some(tenant) => {
                // A tenant is a GUID or a domain: nothing else may reach
                // the URL path.
                if !tenant.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') {
                    return Err(RdpError::Entra(format!("the tenant {tenant:?} is not a tenant id or domain")));
                }
                tenant
            }
        };
        Ok(format!("{LOGIN_HOST}/{tenant}"))
    }
}

/// The resource a token for this desktop is asked for (MS-RDPBCGR
/// 4.11): the desktop by the name the person gave it.
fn resource_uri(host: &str) -> Result<String, RdpError> {
    if host.is_empty() || host.chars().any(char::is_control) {
        return Err(RdpError::Entra("the desktop has no name to sign in for".into()));
    }
    let mut uri = url::Url::parse("ms-device-service://termsrv.wvd.microsoft.com/")
        .map_err(|e| RdpError::Entra(e.to_string()))?;
    uri.path_segments_mut()
        .map_err(|()| RdpError::Entra("the resource address".into()))?
        .pop_if_empty()
        .push("name")
        .push(host)
        .push("user_impersonation");
    Ok(uri.into())
}

/// The words of the page the browser shows once the answer arrived (the
/// app's, in the person's language).
#[derive(Debug, Clone)]
pub struct SignInPage {
    /// The sign-in reached the app.
    pub done: String,
    /// Entra refused; the reason follows on the page.
    pub failed: String,
}

/// A sign-in under way: the browser has to be sent to [`Self::url`], then
/// [`Self::finish`] waits for its answer.
pub struct EntraSignIn {
    url: String,
    listeners: Vec<TcpListener>,
    page: SignInPage,
    pending: Pending,
}

impl fmt::Debug for EntraSignIn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EntraSignIn").field("redirect_uri", &self.pending.redirect_uri).finish_non_exhaustive()
    }
}

/// What the token request needs once the code arrives.
struct Pending {
    client_id: String,
    authority: String,
    redirect_uri: String,
    state: String,
    code_verifier: Zeroizing<String>,
    resource_uri: String,
    key: PopKey,
}

impl EntraSignIn {
    /// Open the loopback port and prepare the sign-in for the desktop
    /// named `host`.
    pub async fn begin(app: &EntraApp, host: &str, page: SignInPage) -> Result<Self, RdpError> {
        if app.client_id.trim().is_empty() {
            return Err(RdpError::Entra("no application (client) id".into()));
        }
        let authority = app.authority()?;
        let resource_uri = resource_uri(host)?;
        let listeners = loopback_listeners().await?;
        let port = listeners[0].local_addr().map_err(|e| RdpError::Entra(e.to_string()))?.port();
        // Written exactly as registered (`http://localhost`, no path):
        // Entra ignores a loopback redirect's port and nothing else.
        let redirect_uri = format!("http://localhost:{port}");
        let key = tokio::task::spawn_blocking(PopKey::generate)
            .await
            .map_err(|e| RdpError::Entra(format!("the proof-of-possession key: {e}")))??;
        let state = random_token()?;
        let code_verifier = Zeroizing::new(random_token()?);
        let code_challenge = URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(code_verifier.as_bytes()));
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", app.client_id.trim())
            .append_pair("response_type", "code")
            // The code comes back in the address the browser opens (what
            // MSAL's desktop flow does over loopback); the port also takes
            // a `form_post` (see `read_answer`).
            .append_pair("response_mode", "query")
            .append_pair("scope", &resource_uri)
            .append_pair("redirect_uri", &redirect_uri)
            .append_pair("state", &state)
            .append_pair("code_challenge", &code_challenge)
            .append_pair("code_challenge_method", "S256")
            .append_pair("prompt", "select_account")
            .finish();
        let url = format!("{authority}/oauth2/v2.0/authorize?{query}");
        Ok(Self {
            url,
            listeners,
            page,
            pending: Pending {
                client_id: app.client_id.trim().to_owned(),
                authority,
                redirect_uri,
                state,
                code_verifier,
                resource_uri,
                key,
            },
        })
    }

    /// Where the browser goes to sign in.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Wait for the browser's answer (at most [`SIGN_IN_TIMEOUT`]) and
    /// trade its code for the desktop's token. Dropping the future closes
    /// the port.
    pub async fn finish(self) -> Result<EntraLogin, RdpError> {
        let code = tokio::time::timeout(SIGN_IN_TIMEOUT, wait_for_code(&self.listeners, &self.pending.state, &self.page))
            .await
            .map_err(|_| RdpError::Entra("the sign-in in the browser did not finish in time".into()))??;
        drop(self.listeners);
        let pending = self.pending;
        let req_cnf = pending.key.req_cnf()?;
        let form = Zeroizing::new(
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("client_id", &pending.client_id)
                .append_pair("grant_type", "authorization_code")
                .append_pair("code", &code)
                .append_pair("scope", &pending.resource_uri)
                .append_pair("req_cnf", &req_cnf)
                .append_pair("redirect_uri", &pending.redirect_uri)
                .append_pair("code_verifier", &pending.code_verifier)
                .finish(),
        );
        let body = authority_post(&format!("{}/oauth2/v2.0/token", pending.authority), form.as_bytes())
            .await
            .map_err(|e| RdpError::Entra(e.to_string()))?;
        let token: TokenResponse =
            serde_json::from_slice(&body).map_err(|e| RdpError::Entra(format!("the token answer: {e}")))?;
        let lifetime = validate_token(&token, &pending.resource_uri)?;
        Ok(EntraLogin {
            access_token: Zeroizing::new(token.access_token.clone()),
            expires_at: Instant::now() + lifetime,
            key: pending.key,
            resource_uri: pending.resource_uri,
            authority: pending.authority,
        })
    }
}

/// The desktop's token and the key it is bound to, for as long as the
/// session lives: every connection (a reconnect included) signs a fresh
/// assertion with it. It is not refreshed; once it expires the person
/// signs in again.
pub struct EntraLogin {
    access_token: Zeroizing<String>,
    expires_at: Instant,
    key: PopKey,
    resource_uri: String,
    authority: String,
}

impl fmt::Debug for EntraLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EntraLogin")
            .field("access_token", &"<redacted>")
            .field("resource_uri", &self.resource_uri)
            .finish_non_exhaustive()
    }
}

impl EntraLogin {
    pub fn is_expired(&self) -> bool {
        Instant::now() >= self.expires_at
    }

    /// The assertion that answers `server_nonce`, with a fresh nonce from
    /// Entra (one per handshake, 5.4.5.4).
    async fn assertion(&self, server_nonce: &str) -> Result<Zeroizing<String>, AssertionError> {
        if self.is_expired() {
            return Err(AssertionError::Expired);
        }
        if server_nonce.is_empty() {
            return Err(AssertionError::Refused("the desktop sent an empty nonce".into()));
        }
        let body = authority_post(&format!("{}/oauth2/token", self.authority), b"grant_type=srv_challenge")
            .await
            .map_err(|e| match e {
                AuthorityError::Network(text) => AssertionError::Network(text),
                other => AssertionError::Refused(other.to_string()),
            })?;
        let nonce: NonceResponse = serde_json::from_slice(&body)
            .map_err(|e| AssertionError::Refused(format!("Entra's nonce answer: {e}")))?;
        if nonce.nonce.is_empty() {
            return Err(AssertionError::Refused("Entra sent an empty nonce".into()));
        }
        self.key
            .sign_assertion(&self.access_token, &self.resource_uri, server_nonce, &nonce.nonce)
            .map_err(|e| AssertionError::Refused(e.to_string()))
    }
}

#[derive(Debug)]
enum AssertionError {
    Expired,
    /// Entra could not be reached: nothing of the login left, so the
    /// session may dial again.
    Network(String),
    Refused(String),
}

/// The RDS AAD exchange, right after the TLS upgrade: the desktop sends
/// its nonce, the session answers with the signed assertion, the desktop
/// answers with the result. A failure once the assertion is on its way is
/// never the network's to retry.
pub(crate) async fn exchange(
    framed: &mut crate::connect::Framed,
    connector: &mut ClientConnector,
    login: &EntraLogin,
) -> Result<(), RdpError> {
    use ironrdp_tokio::FramedWrite as _;

    let mut output = ironrdp_core::WriteBuf::new();
    let mut sent = false;
    while connector.should_perform_entra_auth() {
        if let Some(server_nonce) = connector.entra_server_nonce().map(str::to_owned) {
            let assertion = login.assertion(&server_nonce).await.map_err(|e| match e {
                AssertionError::Expired => RdpError::EntraExpired,
                AssertionError::Network(text) => RdpError::Transport(format!("reaching Microsoft Entra ID: {text}")),
                AssertionError::Refused(text) => RdpError::Entra(text),
            })?;
            let written = connector
                .submit_entra_assertion(&assertion, &mut output)
                .map_err(|e| RdpError::Connect(e.to_string()))?;
            if written.size().is_some() {
                let written_out = framed.write_all(output.filled()).await;
                output.filled_mut().zeroize();
                output.clear();
                sent = true;
                written_out.map_err(|e| RdpError::Connect(format!("sending the Entra assertion: {e}")))?;
            }
        } else {
            // The nonce, then the result, read with the connector's
            // hints. Before the assertion left, a dropped connection is
            // the network's.
            let step = ironrdp_tokio::single_sequence_step(framed, connector, &mut output).await;
            output.filled_mut().zeroize();
            output.clear();
            step.map_err(|e| {
                if !sent && crate::connect::chain_is_network(&e) {
                    RdpError::Transport(e.to_string())
                } else {
                    RdpError::Connect(e.to_string())
                }
            })?;
        }
    }
    Ok(())
}

/// The loopback port, on IPv4 and (when it can be had) the same port on
/// IPv6: `localhost` in the browser may resolve to either.
async fn loopback_listeners() -> Result<Vec<TcpListener>, RdpError> {
    let v4 = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|e| RdpError::Entra(format!("opening a port for the browser's answer: {e}")))?;
    let port = v4.local_addr().map_err(|e| RdpError::Entra(e.to_string()))?.port();
    let mut listeners = vec![v4];
    match TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, port)).await {
        Ok(v6) => listeners.push(v6),
        Err(e) => tracing::debug!("rdp: entra: no IPv6 loopback on port {port}: {e}"),
    }
    Ok(listeners)
}

/// 32 random bytes, Base64URL: the `state` and the PKCE verifier.
fn random_token() -> Result<String, RdpError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| RdpError::Entra(format!("the random source: {e}")))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// Accept connections until one carries the answer to THIS sign-in (its
/// `state`): a code, or Entra's refusal. Anything else (a favicon, a
/// stray request, another sign-in's answer) is answered and passed over.
/// Each connection is read on its own, so a browser's idle preconnect
/// cannot hold up the one that carries the answer.
async fn wait_for_code(listeners: &[TcpListener], state: &str, page: &SignInPage) -> Result<Zeroizing<String>, RdpError> {
    let state: std::sync::Arc<str> = state.into();
    let page = std::sync::Arc::new(page.clone());
    let mut reading = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            accepted = accept_any(listeners) => {
                let stream = accepted.map_err(|e| RdpError::Entra(e.to_string()))?;
                reading.spawn(serve_request(stream, std::sync::Arc::clone(&state), std::sync::Arc::clone(&page)));
            }
            Some(served) = reading.join_next(), if !reading.is_empty() => {
                match served {
                    Ok(Some(Ok(code))) => return Ok(code),
                    Ok(Some(Err(reason))) => return Err(RdpError::Entra(reason)),
                    Ok(None) | Err(_) => {}
                }
            }
        }
    }
}

/// One connection at the loopback port: read, judged, answered. `None`
/// when it was not this sign-in's answer.
async fn serve_request(mut stream: TcpStream, state: std::sync::Arc<str>, page: std::sync::Arc<SignInPage>) -> Option<Result<Zeroizing<String>, String>> {
    let request = match tokio::time::timeout(REQUEST_READ_TIMEOUT, read_request(&mut stream)).await {
        Ok(Ok(request)) => request,
        Ok(Err(e)) => {
            tracing::debug!("rdp: entra: a request at the loopback port was not read: {e}");
            return None;
        }
        Err(_) => return None,
    };
    match read_answer(&request, &state) {
        Answer::Code(code) => {
            respond(&mut stream, "200 OK", &page_html(&page.done, None)).await;
            Some(Ok(code))
        }
        Answer::Refused(reason) => {
            respond(&mut stream, "200 OK", &page_html(&page.failed, Some(&reason))).await;
            Some(Err(reason))
        }
        Answer::NotThisSignIn => {
            respond(&mut stream, "400 Bad Request", "").await;
            None
        }
        Answer::NotFound => {
            respond(&mut stream, "404 Not Found", "").await;
            None
        }
    }
}

async fn accept_any(listeners: &[TcpListener]) -> std::io::Result<TcpStream> {
    std::future::poll_fn(|cx| {
        for listener in listeners {
            if let std::task::Poll::Ready(accepted) = listener.poll_accept(cx) {
                return std::task::Poll::Ready(accepted.map(|(stream, _)| stream));
            }
        }
        std::task::Poll::Pending
    })
    .await
}

/// One HTTP request as it arrived: what is needed of it.
#[derive(Debug)]
struct Request {
    method: String,
    target: String,
    content_type: String,
    body: Vec<u8>,
}

impl Drop for Request {
    fn drop(&mut self) {
        // The code rides the target or the body.
        self.target.zeroize();
        self.body.zeroize();
    }
}

async fn read_request(stream: &mut TcpStream) -> std::io::Result<Request> {
    let invalid = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_owned());
    let mut buffer = Zeroizing::new(Vec::with_capacity(2048));
    let head_end = loop {
        if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break end;
        }
        if buffer.len() >= MAX_REQUEST {
            return Err(invalid("request too large"));
        }
        let mut chunk = [0u8; 2048];
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Err(invalid("the request ended early"));
        }
        buffer.extend_from_slice(&chunk[..read]);
        chunk.zeroize();
    };
    let head = std::str::from_utf8(&buffer[..head_end]).map_err(|_| invalid("the request head is not text"))?;
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next().unwrap_or_default().split(' ');
    let mut request = Request {
        method: request_line.next().unwrap_or_default().to_owned(),
        target: request_line.next().unwrap_or_default().to_owned(),
        content_type: String::new(),
        body: Vec::new(),
    };
    let mut length = 0usize;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = value.parse().map_err(|_| invalid("a bad content length"))?;
        } else if name.eq_ignore_ascii_case("content-type") {
            request.content_type = value.to_ascii_lowercase();
        }
    }
    let body_start = head_end + 4;
    let body_end = body_start.checked_add(length).filter(|end| *end <= MAX_REQUEST).ok_or_else(|| invalid("request too large"))?;
    while buffer.len() < body_end {
        let mut chunk = [0u8; 2048];
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Err(invalid("the request ended early"));
        }
        buffer.extend_from_slice(&chunk[..read]);
        chunk.zeroize();
    }
    request.body = buffer[body_start..body_end].to_vec();
    Ok(request)
}

#[derive(Debug, PartialEq, Eq)]
enum Answer {
    Code(Zeroizing<String>),
    /// Entra's `error` (and its description) for this sign-in.
    Refused(String),
    /// A request at the right address that is not this sign-in's answer.
    NotThisSignIn,
    NotFound,
}

/// What a request at the loopback port says: the parameters ride the
/// address (`query`) or a form (`form_post`), at the root path.
fn read_answer(request: &Request, state: &str) -> Answer {
    let (path, query) = request.target.split_once('?').unwrap_or((request.target.as_str(), ""));
    if path != "/" && !path.is_empty() {
        return Answer::NotFound;
    }
    let params: &[u8] = match request.method.as_str() {
        "GET" => query.as_bytes(),
        "POST" if request.content_type.starts_with("application/x-www-form-urlencoded") => &request.body,
        _ => return Answer::NotThisSignIn,
    };
    let (mut code, mut returned_state, mut error, mut description) = (None, None, None, None);
    for (name, value) in url::form_urlencoded::parse(params) {
        match name.as_ref() {
            "code" => code = Some(Zeroizing::new(value.into_owned())),
            "state" => returned_state = Some(value.into_owned()),
            "error" => error = Some(value.into_owned()),
            "error_description" => description = Some(value.into_owned()),
            _ => {}
        }
    }
    if returned_state.as_deref() != Some(state) {
        return Answer::NotThisSignIn;
    }
    match (code, error) {
        (_, Some(error)) => Answer::Refused(match description {
            Some(description) => format!("{error}: {description}"),
            None => error,
        }),
        (Some(code), None) if !code.is_empty() => Answer::Code(code),
        _ => Answer::NotThisSignIn,
    }
}

async fn respond(stream: &mut TcpStream, status: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn page_html(headline: &str, detail: Option<&str>) -> String {
    let detail = detail.map(|d| format!("<p><code>{}</code></p>", escape_html(d))).unwrap_or_default();
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Oryxis</title></head>\
         <body style=\"font-family:system-ui,sans-serif;margin:3em\"><h2>{}</h2>{detail}</body></html>",
        escape_html(headline)
    )
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

#[derive(Debug)]
enum AuthorityError {
    Network(String),
    /// Entra answered with an error (its `error_description` when it
    /// sent one: the AADSTS code says what the tenant refused).
    Refused(String),
    Other(String),
}

impl fmt::Display for AuthorityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(text) | Self::Refused(text) | Self::Other(text) => f.write_str(text),
        }
    }
}

/// POST a form to Entra over HTTPS (platform roots, no redirects), the
/// answer capped. A client per call: the session thread has its own
/// runtime and a client's pooled connections belong to the one that made
/// them.
async fn authority_post(url: &str, form: &[u8]) -> Result<Zeroizing<Vec<u8>>, AuthorityError> {
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(HTTP_TIMEOUT)
        .build()
        .map_err(|e| AuthorityError::Other(format!("the HTTPS client: {e}")))?;
    let network = |e: reqwest::Error| {
        if e.is_connect() || e.is_timeout() {
            AuthorityError::Network(e.to_string())
        } else {
            AuthorityError::Other(e.to_string())
        }
    };
    let mut response = client
        .post(url)
        .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(form.to_vec())
        .send()
        .await
        .map_err(network)?;
    let status = response.status();
    let mut body = Zeroizing::new(Vec::new());
    while let Some(chunk) = response.chunk().await.map_err(network)? {
        if body.len() + chunk.len() > MAX_AUTHORITY_RESPONSE {
            return Err(AuthorityError::Other("Entra's answer is too large".into()));
        }
        body.extend_from_slice(&chunk);
    }
    if !status.is_success() {
        let described = serde_json::from_slice::<ErrorResponse>(&body)
            .ok()
            .and_then(|e| e.error_description.or(e.error))
            .map(|d| d.lines().next().unwrap_or_default().to_owned());
        return Err(AuthorityError::Refused(match described {
            Some(text) => text,
            None => format!("Entra answered HTTP {status}"),
        }));
    }
    Ok(body)
}

fn validate_token(token: &TokenResponse, resource_uri: &str) -> Result<Duration, RdpError> {
    if !token.token_type.eq_ignore_ascii_case("pop") {
        return Err(RdpError::Entra("Entra did not bind the token to this machine's key".into()));
    }
    if token.access_token.is_empty() || token.expires_in == 0 {
        return Err(RdpError::Entra("Entra sent an empty or expired token".into()));
    }
    if let Some(scope) = &token.scope
        && !scope.split_ascii_whitespace().any(|granted| granted.eq_ignore_ascii_case(resource_uri))
    {
        return Err(RdpError::Entra("Entra's token is not for this desktop".into()));
    }
    Ok(Duration::from_secs(token.expires_in))
}

/// The ephemeral 2048-bit RSA key the token is bound to.
struct PopKey {
    private_key: PrivateKey,
    public_jwk: Jwk,
    /// The RFC 7638 thumbprint of the public key.
    key_id: String,
}

impl PopKey {
    fn generate() -> Result<Self, RdpError> {
        let fail = |what: &str, e: &dyn fmt::Display| RdpError::Entra(format!("the proof-of-possession key ({what}): {e}"));
        let private_key = PrivateKey::generate_rsa(2048).map_err(|e| fail("generate", &e))?;
        let public_key = private_key.to_public_key().map_err(|e| fail("public half", &e))?;
        let public_jwk = Jwk::from_public_key(&public_key).map_err(|e| fail("JWK", &e))?;
        let json = serde_json::to_value(&public_jwk).map_err(|e| fail("JWK", &e))?;
        let key_id = rsa_jwk_thumbprint(&json)?;
        Ok(Self { private_key, public_jwk, key_id })
    }

    /// The `req_cnf` that binds a token request to this key.
    fn req_cnf(&self) -> Result<String, RdpError> {
        let json = serde_json::to_vec(&serde_json::json!({ "kid": self.key_id }))
            .map_err(|e| RdpError::Entra(e.to_string()))?;
        Ok(URL_SAFE_NO_PAD.encode(json))
    }

    fn sign_assertion(
        &self,
        access_token: &str,
        resource_uri: &str,
        server_nonce: &str,
        aad_nonce: &str,
    ) -> Result<Zeroizing<String>, RdpError> {
        let fail = |e: &dyn fmt::Display| RdpError::Entra(format!("signing the assertion: {e}"));
        let timestamp = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| fail(&e))?.as_secs();
        let client_claims = serde_json::to_string(&ClientClaims { aad_nonce }).map_err(|e| fail(&e))?;
        let mut jwk = serde_json::to_value(&self.public_jwk).map_err(|e| fail(&e))?;
        if let Some(object) = jwk.as_object_mut() {
            object.insert("alg".to_owned(), serde_json::Value::String("RS256".to_owned()));
        }
        let claims = AssertionClaims {
            ts: timestamp.to_string(),
            at: access_token,
            u: resource_uri,
            nonce: server_nonce,
            cnf: Confirmation { jwk },
            client_claims,
        };
        let payload = Zeroizing::new(serde_json::to_vec(&claims).map_err(|e| fail(&e))?);
        let mut jws = Jws::new(JwsAlg::RS256, payload.to_vec());
        jws.header.kid = Some(self.req_cnf()?);
        let encoded = jws.encode(&self.private_key);
        jws.payload.zeroize();
        encoded.map(Zeroizing::new).map_err(|e| fail(&e))
    }
}

/// RFC 7638: SHA-256 over the required members in lexical order.
fn rsa_jwk_thumbprint(jwk: &serde_json::Value) -> Result<String, RdpError> {
    let member = |name: &str| {
        jwk.get(name)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| RdpError::Entra(format!("the key's JWK has no {name}")))
    };
    if member("kty")? != "RSA" {
        return Err(RdpError::Entra("the key is not RSA".into()));
    }
    let input = format!(r#"{{"e":"{}","kty":"RSA","n":"{}"}}"#, member("e")?, member("n")?);
    Ok(URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(input.as_bytes())))
}

#[derive(Serialize)]
struct ClientClaims<'a> {
    aad_nonce: &'a str,
}

#[derive(Serialize)]
struct Confirmation {
    jwk: serde_json::Value,
}

#[derive(Serialize)]
struct AssertionClaims<'a> {
    ts: String,
    at: &'a str,
    u: &'a str,
    nonce: &'a str,
    cnf: Confirmation,
    client_claims: String,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    token_type: String,
    expires_in: u64,
    scope: Option<String>,
}

impl Drop for TokenResponse {
    fn drop(&mut self) {
        self.access_token.zeroize();
    }
}

#[derive(Deserialize)]
struct NonceResponse {
    #[serde(rename = "Nonce")]
    nonce: String,
}

#[derive(Deserialize)]
struct ErrorResponse {
    error: Option<String>,
    error_description: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(method: &str, target: &str, content_type: &str, body: &str) -> Request {
        Request {
            method: method.into(),
            target: target.into(),
            content_type: content_type.into(),
            body: body.as_bytes().to_vec(),
        }
    }

    #[test]
    fn the_resource_is_the_desktop_by_name() {
        assert_eq!(
            resource_uri("desk01.corp.example.com").unwrap(),
            "ms-device-service://termsrv.wvd.microsoft.com/name/desk01.corp.example.com/user_impersonation"
        );
        assert!(resource_uri("").is_err());
    }

    #[test]
    fn the_authority_follows_the_tenant() {
        assert_eq!(EntraApp::default().authority().unwrap(), "https://login.microsoftonline.com/common");
        let own = EntraApp { client_id: "x".into(), tenant: Some(" contoso.onmicrosoft.com ".into()) };
        assert_eq!(own.authority().unwrap(), "https://login.microsoftonline.com/contoso.onmicrosoft.com");
        // Nothing but a tenant id or a domain reaches the path.
        let hostile = EntraApp { client_id: "x".into(), tenant: Some("evil/../x?y".into()) };
        assert!(hostile.authority().is_err());
    }

    #[test]
    fn the_thumbprint_is_rfc_7638s() {
        // RFC 7638 3.1's example key and thumbprint.
        let jwk = serde_json::json!({
            "kty": "RSA",
            "n": "0vx7agoebGcQSuuPiLJXZptN9nndrQmbXEps2aiAFbWhM78LhWx4cbbfAAtVT86zwu1RK7aPFFxuhDR1L6tSoc_BJECPebWKRXjBZCiFV4n3oknjhMstn64tZ_2W-5JsGY4Hc5n9yBXArwl93lqt7_RN5w6Cf0h4QyQ5v-65YGjQR0_FDW2QvzqY368QQMicAtaSqzs8KJZgnYb9c7d0zgdAZHzu6qMQvRL5hajrn1n91CbOpbISD08qNLyrdkt-bFTWhAI4vMQFh6WeZu0fM4lFd2NcRwr3XPksINHaQ-G_xBniIqbw0Ls1jF44-csFCur-kEgU8awapJzKnqDKgw",
            "e": "AQAB",
            "alg": "RS256",
            "kid": "2011-04-29"
        });
        assert_eq!(rsa_jwk_thumbprint(&jwk).unwrap(), "NzbLsXh8uDCcd-6MNwXF4W_7noWXFZAfHkxZsRGC9Xs");
    }

    #[test]
    fn the_code_is_taken_only_with_this_sign_ins_state() {
        let ok = read_answer(&request("GET", "/?code=abc&state=s1", "", ""), "s1");
        assert_eq!(ok, Answer::Code(Zeroizing::new("abc".into())));
        // Another sign-in's answer, or none at all, is passed over.
        assert_eq!(read_answer(&request("GET", "/?code=abc&state=other", "", ""), "s1"), Answer::NotThisSignIn);
        assert_eq!(read_answer(&request("GET", "/?code=abc", "", ""), "s1"), Answer::NotThisSignIn);
        assert_eq!(read_answer(&request("GET", "/favicon.ico", "", ""), "s1"), Answer::NotFound);
        // A form_post answer reads the same.
        let posted = read_answer(
            &request("POST", "/", "application/x-www-form-urlencoded", "code=xyz&state=s1"),
            "s1",
        );
        assert_eq!(posted, Answer::Code(Zeroizing::new("xyz".into())));
    }

    #[test]
    fn entras_refusal_is_reported_with_its_reason() {
        let refused = read_answer(
            &request("GET", "/?error=consent_required&error_description=AADSTS65001%3A+no+consent&state=s1", "", ""),
            "s1",
        );
        assert_eq!(refused, Answer::Refused("consent_required: AADSTS65001: no consent".into()));
        // A refusal for another sign-in is not this one's.
        assert_eq!(read_answer(&request("GET", "/?error=x&state=s2", "", ""), "s1"), Answer::NotThisSignIn);
    }

    #[test]
    fn the_token_must_be_bound_and_for_this_desktop() {
        let resource = resource_uri("desk").unwrap();
        let token = |kind: &str, scope: Option<&str>| TokenResponse {
            access_token: "t".into(),
            token_type: kind.into(),
            expires_in: 3600,
            scope: scope.map(str::to_owned),
        };
        assert_eq!(validate_token(&token("pop", Some(&resource)), &resource).unwrap(), Duration::from_secs(3600));
        assert!(validate_token(&token("Bearer", None), &resource).is_err());
        assert!(validate_token(&token("pop", Some("ms-device-service://other")), &resource).is_err());
    }

    #[test]
    fn the_assertion_is_signed_with_the_bound_key() {
        let key = PopKey::generate().unwrap();
        let signed = key.sign_assertion("the-token", "ms-device-service://r", "server-nonce", "aad-nonce").unwrap();
        let parts: Vec<&str> = signed.split('.').collect();
        assert_eq!(parts.len(), 3, "a compact JWS");
        let header: serde_json::Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
        assert_eq!(header["alg"], "RS256");
        assert_eq!(header["kid"], key.req_cnf().unwrap());
        let claims: serde_json::Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!((claims["at"].as_str(), claims["nonce"].as_str()), (Some("the-token"), Some("server-nonce")));
        assert_eq!(claims["client_claims"], r#"{"aad_nonce":"aad-nonce"}"#);
        assert_eq!(rsa_jwk_thumbprint(&claims["cnf"]["jwk"]).unwrap(), key.key_id);
    }

    #[test]
    fn the_page_never_carries_markup_from_the_answer() {
        assert!(!page_html("done", Some("<script>x</script>")).contains("<script>"));
    }

    #[tokio::test]
    async fn the_loopback_port_hands_back_the_code() {
        let listeners = loopback_listeners().await.unwrap();
        let port = listeners[0].local_addr().unwrap().port();
        let page = SignInPage { done: "Signed in".into(), failed: "Failed".into() };
        let waiting = tokio::spawn(async move { wait_for_code(&listeners, "s1", &page).await.map(|c| c.to_string()) });
        let ask = |target: &'static str| async move {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            stream
                .write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())
                .await
                .unwrap();
            let mut answer = String::new();
            stream.read_to_string(&mut answer).await.unwrap();
            answer
        };
        // An idle connection (a browser's preconnect) holds nothing up.
        let _idle = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        // A stray request: answered, and the port keeps waiting.
        assert!(ask("/favicon.ico").await.starts_with("HTTP/1.1 404"));
        let done = ask("/?code=the-code&state=s1").await;
        assert!(done.starts_with("HTTP/1.1 200") && done.contains("Signed in"), "{done}");
        assert_eq!(waiting.await.unwrap().unwrap(), "the-code");
    }
}
