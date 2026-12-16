//! The port a browser's sign-in answers at (RFC 8252 7.3): open on the
//! loopback address only, only while the sign-in runs, reading nothing
//! but the request that carries this sign-in's `state`.

use std::sync::Arc;

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use zeroize::{Zeroize as _, Zeroizing};

use crate::Error;

/// The browser's request at the loopback port: a request line, headers
/// and (`form_post`) a form. Anything bigger is not a provider's answer.
const MAX_REQUEST: usize = 16 * 1024;
const REQUEST_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Which port the sign-in may listen on.
#[derive(Debug, Clone, Copy)]
pub enum Ports {
    /// Any free port: for a provider that takes a loopback redirect on
    /// any port (Microsoft's identity platform; RFC 8252 7.3).
    Any,
    /// The first of these that is free: for a provider that matches the
    /// registered redirect exactly, port included (Dropbox).
    OneOf(&'static [u16]),
}

/// The words of the page the browser shows once the answer arrived (the
/// app's, in the person's language).
#[derive(Debug, Clone)]
pub struct Page {
    /// The sign-in reached the app.
    pub done: String,
    /// The provider refused; the reason follows on the page.
    pub failed: String,
}

/// The open port: IPv4 and (when it can be had) the same port on IPv6,
/// since `localhost` in the browser may resolve to either. Dropping it
/// closes the port.
pub struct Loopback {
    listeners: Vec<TcpListener>,
    port: u16,
}

impl std::fmt::Debug for Loopback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Loopback").field("port", &self.port).finish_non_exhaustive()
    }
}

impl Loopback {
    pub async fn open(ports: Ports) -> Result<Self, Error> {
        let opening = |e: std::io::Error| Error::other(format!("opening a port for the browser's answer: {e}"));
        let v4 = match ports {
            Ports::Any => TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).await.map_err(opening)?,
            Ports::OneOf(candidates) => {
                let mut last = None;
                let mut bound = None;
                for port in candidates {
                    match TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, *port)).await {
                        Ok(listener) => {
                            bound = Some(listener);
                            break;
                        }
                        Err(e) => last = Some(e),
                    }
                }
                match (bound, last) {
                    (Some(listener), _) => listener,
                    (None, Some(e)) => {
                        let list: Vec<String> = candidates.iter().map(u16::to_string).collect();
                        return Err(Error::other(format!(
                            "every port the sign-in may answer at is in use ({}): {e}",
                            list.join(", ")
                        )));
                    }
                    (None, None) => return Err(Error::other("no port to answer at")),
                }
            }
        };
        let port = v4.local_addr().map_err(opening)?.port();
        let mut listeners = vec![v4];
        match TcpListener::bind((std::net::Ipv6Addr::LOCALHOST, port)).await {
            Ok(v6) => listeners.push(v6),
            Err(e) => tracing::debug!("oauth: no IPv6 loopback on port {port}: {e}"),
        }
        Ok(Self { listeners, port })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Accept connections until one carries the answer to THIS sign-in
    /// (its `state`): a code, or the provider's refusal. Anything else (a
    /// favicon, a stray request, another sign-in's answer) is answered
    /// and passed over. Each connection is read on its own, so a
    /// browser's idle preconnect cannot hold up the one that carries the
    /// answer. Unbounded: the caller puts the time limit around it.
    pub async fn wait_for_code(&self, state: &str, page: &Page) -> Result<Zeroizing<String>, Error> {
        let state: Arc<str> = state.into();
        let page = Arc::new(page.clone());
        let mut reading = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                accepted = accept_any(&self.listeners) => {
                    let stream = accepted.map_err(|e| Error::other(e.to_string()))?;
                    reading.spawn(serve_request(stream, Arc::clone(&state), Arc::clone(&page)));
                }
                Some(served) = reading.join_next(), if !reading.is_empty() => {
                    match served {
                        Ok(Some(Ok(code))) => return Ok(code),
                        Ok(Some(Err(refused))) => return Err(refused),
                        Ok(None) | Err(_) => {}
                    }
                }
            }
        }
    }
}

/// One connection at the loopback port: read, judged, answered. `None`
/// when it was not this sign-in's answer.
async fn serve_request(mut stream: TcpStream, state: Arc<str>, page: Arc<Page>) -> Option<Result<Zeroizing<String>, Error>> {
    let request = match tokio::time::timeout(REQUEST_READ_TIMEOUT, read_request(&mut stream)).await {
        Ok(Ok(request)) => request,
        Ok(Err(e)) => {
            tracing::debug!("oauth: a request at the loopback port was not read: {e}");
            return None;
        }
        Err(_) => return None,
    };
    match read_answer(&request, &state) {
        Answer::Code(code) => {
            respond(&mut stream, "200 OK", &page_html(&page.done, None)).await;
            Some(Ok(code))
        }
        Answer::Refused { code, description } => {
            let shown = match &description {
                Some(description) => format!("{code}: {description}"),
                None => code.clone(),
            };
            respond(&mut stream, "200 OK", &page_html(&page.failed, Some(&shown))).await;
            Some(Err(Error::Refused { code, description }))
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
    /// The provider's `error` (and its description) for this sign-in.
    Refused { code: String, description: Option<String> },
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
        (_, Some(error)) => Answer::Refused { code: error, description },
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
    fn a_refusal_is_reported_with_its_reason() {
        let refused = read_answer(
            &request("GET", "/?error=consent_required&error_description=AADSTS65001%3A+no+consent&state=s1", "", ""),
            "s1",
        );
        assert_eq!(
            refused,
            Answer::Refused { code: "consent_required".into(), description: Some("AADSTS65001: no consent".into()) }
        );
        // A refusal for another sign-in is not this one's.
        assert_eq!(read_answer(&request("GET", "/?error=x&state=s2", "", ""), "s1"), Answer::NotThisSignIn);
    }

    #[test]
    fn the_page_never_carries_markup_from_the_answer() {
        assert!(!page_html("done", Some("<script>x</script>")).contains("<script>"));
    }

    async fn ask(port: u16, target: &str) -> String {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stream
            .write_all(format!("GET {target} HTTP/1.1\r\nHost: localhost\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).await.unwrap();
        answer
    }

    #[tokio::test]
    async fn the_loopback_port_hands_back_the_code() {
        let loopback = Loopback::open(Ports::Any).await.unwrap();
        let port = loopback.port();
        let page = Page { done: "Signed in".into(), failed: "Failed".into() };
        let waiting = tokio::spawn(async move { loopback.wait_for_code("s1", &page).await.map(|c| c.to_string()) });
        // An idle connection (a browser's preconnect) holds nothing up.
        let _idle = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        // A stray request: answered, and the port keeps waiting.
        assert!(ask(port, "/favicon.ico").await.starts_with("HTTP/1.1 404"));
        let done = ask(port, "/?code=the-code&state=s1").await;
        assert!(done.starts_with("HTTP/1.1 200") && done.contains("Signed in"), "{done}");
        assert_eq!(waiting.await.unwrap().unwrap(), "the-code");
    }

    #[tokio::test]
    async fn a_fixed_port_list_takes_the_first_free_one() {
        // Hold one port, offer it first: the sign-in moves to the next.
        let held = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let busy = held.local_addr().unwrap().port();
        let free = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let next = free.local_addr().unwrap().port();
        drop(free);
        let ports: &'static [u16] = Box::leak(vec![busy, next].into_boxed_slice());
        let loopback = Loopback::open(Ports::OneOf(ports)).await.unwrap();
        assert_eq!(loopback.port(), next);
        drop(loopback);

        // Every port taken: said, with the ports.
        let all_busy: &'static [u16] = Box::leak(vec![busy].into_boxed_slice());
        let refused = Loopback::open(Ports::OneOf(all_busy)).await.unwrap_err();
        assert!(refused.to_string().contains(&busy.to_string()), "{refused}");
        drop(held);
    }
}
