//! The client against a real RDP server: IronRDP's own, built from
//! `test-server/` (outside the workspace; see its manifest). The tests are
//! ignored unless asked for, and then need `ORYXIS_RDP_TEST_SERVER` to
//! name the built binary; asked for without it, they fail saying so.
//!
//!   cargo build --manifest-path crates/oryxis-rdp/test-server/Cargo.toml
//!   ORYXIS_RDP_TEST_SERVER=<target>/debug/oryxis-rdp-test-server \
//!     cargo test -p oryxis-rdp --test against_server -- --include-ignored

use std::io::BufRead as _;
use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use oryxis_rdp::{CertificateCheck, Password, RdpConfig, RdpError, RdpEvent, RdpSurface};

/// A running test server, killed on drop.
struct Server {
    child: Child,
    port: u16,
    fingerprint: String,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn server(security: &str) -> Server {
    let path = std::env::var("ORYXIS_RDP_TEST_SERVER").expect(
        "ORYXIS_RDP_TEST_SERVER must name the built test server (crates/oryxis-rdp/test-server)",
    );
    let mut child = Command::new(path)
        .args(["--security", security, "--user", "alice", "--password", "s3cret"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("starting the test server");
    let mut line = String::new();
    std::io::BufReader::new(child.stdout.take().expect("piped stdout"))
        .read_line(&mut line)
        .expect("reading the server's first line");
    let mut parts = line.split_whitespace();
    assert_eq!(parts.next(), Some("listening"), "unexpected first line: {line:?}");
    let port = parts.next().and_then(|p| p.parse().ok()).expect("a port");
    let fingerprint = parts.next().expect("a fingerprint").to_owned();
    Server { child, port, fingerprint }
}

fn config(password: &str) -> RdpConfig {
    RdpConfig {
        server_name: "localhost".into(),
        username: "alice".into(),
        password: Password::new(password),
        domain: None,
        desktop_width: 640,
        desktop_height: 480,
        client_name: "oryxis-test".into(),
    }
}

/// Accepts exactly the server's own certificate.
fn pinned(fingerprint: &str) -> CertificateCheck {
    let fingerprint = fingerprint.to_owned();
    Arc::new(move |cert| cert.sha256 == fingerprint)
}

async fn dial(server: &Server, password: &str, check: CertificateCheck) -> Result<oryxis_rdp::Connected, RdpError> {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", server.port)).await.expect("tcp connect");
    let local: SocketAddr = stream.local_addr().expect("local addr");
    tokio::time::timeout(Duration::from_secs(20), oryxis_rdp::connect(stream, local, &config(password), check))
        .await
        .expect("the connection sequence finished in time")
}

/// Wait until the surface satisfies `ok`, or fail after `secs`.
async fn until(surface: &Arc<Mutex<RdpSurface>>, secs: u64, what: &str, ok: impl Fn(&RdpSurface) -> bool) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        if ok(&surface.lock().unwrap()) {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

const RED: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const WHITE: [u8; 4] = [255, 255, 255, 255];
const YELLOW: [u8; 4] = [255, 255, 0, 255];
const MAGENTA: [u8; 4] = [255, 0, 255, 255];

async fn draws_the_known_picture(security: &str) {
    let server = server(security);
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", server.port)).await.expect("tcp connect");
    let local = stream.local_addr().expect("local addr");
    let surface = Arc::new(Mutex::new(RdpSurface::new(1, 1)));
    let (events, mut heard) = tokio::sync::mpsc::unbounded_channel();
    let pending = Arc::new(AtomicBool::new(false));
    let session = oryxis_rdp::start(
        stream,
        local,
        config("s3cret"),
        pinned(&server.fingerprint),
        Arc::clone(&surface),
        events,
        Arc::clone(&pending),
    )
    .expect("session thread");
    let first = tokio::time::timeout(Duration::from_secs(20), heard.recv()).await.expect("connected in time");
    assert_eq!(first, Some(RdpEvent::Connected { width: 640, height: 480 }));

    // The quadrants, read back from the surface the pane draws, alpha
    // included (an image takes it as real transparency).
    until(&surface, 10, "the four quadrants", |s| {
        s.width() == 640
            && s.pixel(160, 120) == RED
            && s.pixel(480, 120) == GREEN
            && s.pixel(160, 360) == BLUE
            && s.pixel(480, 360) == WHITE
    })
    .await;
    // The changes keep coming, and the owner is woken for them once the
    // flag it clears is clear.
    until(&surface, 5, "the yellow square", |s| s.pixel(320, 240) == YELLOW).await;
    while heard.try_recv().is_ok() {}
    pending.store(false, Ordering::Release);
    until(&surface, 5, "the magenta square", |s| s.pixel(320, 240) == MAGENTA).await;
    let woke = tokio::time::timeout(Duration::from_secs(5), heard.recv()).await.expect("a wake-up");
    assert_eq!(woke, Some(RdpEvent::Changed));
    // A tile outside the square did not move with it.
    let quiet = surface.lock().unwrap().tile_generation(0, 0);
    until(&surface, 5, "yellow again", |s| s.pixel(320, 240) == YELLOW).await;
    assert_eq!(surface.lock().unwrap().tile_generation(0, 0), quiet);

    // Dropping the handle's future stops it, and says so.
    let ended = tokio::time::timeout(Duration::from_secs(5), async {
        let finished = session.finished();
        tokio::pin!(finished);
        // Polled once so it is running, then dropped: the stop.
        let _ = futures_poll_once(finished.as_mut()).await;
    })
    .await;
    assert!(ended.is_ok());
}

/// Poll a future once and give up on it.
async fn futures_poll_once<F: std::future::Future + Unpin>(fut: F) -> Option<F::Output> {
    let mut fut = fut;
    std::future::poll_fn(|cx| match std::pin::Pin::new(&mut fut).poll(cx) {
        std::task::Poll::Ready(v) => std::task::Poll::Ready(Some(v)),
        std::task::Poll::Pending => std::task::Poll::Ready(None),
    })
    .await
}

#[tokio::test]
#[ignore = "needs the test server: see the module docs"]
async fn nla_connects_and_draws_the_known_picture() {
    draws_the_known_picture("nla").await;
}

#[tokio::test]
#[ignore = "needs the test server: see the module docs"]
async fn tls_without_nla_connects_and_draws_the_known_picture() {
    draws_the_known_picture("tls").await;
}

#[tokio::test]
#[ignore = "needs the test server: see the module docs"]
async fn a_wrong_password_is_refused_by_nla() {
    let server = server("nla");
    let error = dial(&server, "wrong", pinned(&server.fingerprint)).await.expect_err("refused");
    assert!(matches!(error, RdpError::Connect(_)), "{error}");
}

#[tokio::test]
#[ignore = "needs the test server: see the module docs"]
async fn a_certificate_the_caller_refuses_ends_the_connect_and_is_reported() {
    let server = server("nla");
    let error = dial(&server, "s3cret", Arc::new(|_| false)).await.expect_err("refused");
    match error {
        RdpError::CertificateRefused(cert) => assert_eq!(cert.sha256, server.fingerprint),
        other => panic!("expected a refused certificate, got {other}"),
    }
}
