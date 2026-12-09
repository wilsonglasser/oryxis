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
    /// Held open: the server exits when its stdin closes.
    _stdin: std::process::ChildStdin,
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
        .stdin(Stdio::piped())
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
    let stdin = child.stdin.take().expect("piped stdin");
    Server { child, _stdin: stdin, port, fingerprint }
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
        keyboard_layout: 0,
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
const CYAN: [u8; 4] = [0, 255, 255, 255];
const ORANGE: [u8; 4] = [255, 128, 0, 255];
const DARK_GREEN: [u8; 4] = [0, 128, 0, 255];

/// The pointer the test server sends for the P key (its `pointer_rgba`).
fn pointer_rgba(x: u16, y: u16) -> [u8; 4] {
    if y < 4 {
        [200, 30, 10, 255]
    } else if x >= 8 && y >= 8 {
        [100, 100, 100, 128]
    } else {
        [10, 120, 220, 255]
    }
}

async fn draws_the_known_picture(security: &str) {
    let server = server(security);
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let port = server.port;
    let open = move || async move {
        let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        let local = stream.local_addr()?;
        Ok((stream, local))
    };
    let surface = Arc::new(Mutex::new(RdpSurface::new(1, 1)));
    let (events, mut heard) = tokio::sync::mpsc::unbounded_channel();
    let pending = Arc::new(AtomicBool::new(false));
    let session = oryxis_rdp::start(
        open,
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

    // Input reaches the server, which answers each kind on screen
    // (test-server/src/main.rs).
    use oryxis_rdp::{RdpInput, RdpMouseButton};
    let input = session.input.clone();
    input.send(RdpInput::KeyPressed { code: 0x1E, extended: false });
    input.send(RdpInput::KeyReleased { code: 0x1E, extended: false });
    until(&surface, 5, "the A key's cyan square", |s| s.pixel(20, 20) == CYAN).await;
    input.send(RdpInput::UnicodePressed('é'));
    input.send(RdpInput::UnicodeReleased('é'));
    until(&surface, 5, "the Unicode key's orange square", |s| s.pixel(60, 20) == ORANGE).await;
    input.send(RdpInput::MouseMove { x: 300, y: 100 });
    input.send(RdpInput::MouseButton { button: RdpMouseButton::Left, pressed: true });
    input.send(RdpInput::MouseButton { button: RdpMouseButton::Left, pressed: false });
    until(&surface, 5, "the left click's orange square", |s| s.pixel(328, 128) == ORANGE).await;
    input.send(RdpInput::Wheel { vertical: true, units: 120 });
    until(&surface, 5, "the wheel's green square", |s| s.pixel(100, 20) == DARK_GREEN).await;
    // A held key is let go when the pane loses the keyboard.
    input.send(RdpInput::KeyPressed { code: 0x2A, extended: false });
    input.send(RdpInput::ReleaseAll);
    until(&surface, 5, "the shift key's grey square", |s| s.pixel(20, 20) == [0x2A, 0x2A, 0x2A, 255]).await;

    // Input never starves the picture: with the pointer moving all the
    // time (a fast mouse), the centre square keeps alternating. The session
    // picks fairly between input and reading; tokio's cooperative budget
    // would also break a run of ready input, so this guards the property,
    // not that choice.
    let mover = {
        let input = input.clone();
        std::thread::spawn(move || {
            let until = std::time::Instant::now() + std::time::Duration::from_millis(1500);
            let mut x = 0u16;
            while std::time::Instant::now() < until {
                x = (x + 7) % 600;
                input.send(RdpInput::MouseMove { x, y: 300 });
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        })
    };
    let mut seen = Vec::new();
    let started = std::time::Instant::now();
    while started.elapsed() < std::time::Duration::from_millis(1400) {
        let centre = surface.lock().unwrap().pixel(320, 240);
        if seen.last() != Some(&centre) {
            seen.push(centre);
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    mover.join().unwrap();
    assert!(seen.len() >= 3, "the centre square stopped changing under input: {seen:?}");

    // A pointer from the server reaches the surface as its own picture,
    // top-down straight-alpha RGBA, and the desktop under it is left
    // alone (the pane draws it over the picture).
    input.send(RdpInput::MouseMove { x: 500, y: 400 });
    input.send(RdpInput::KeyPressed { code: 0x19, extended: false });
    input.send(RdpInput::KeyReleased { code: 0x19, extended: false });
    until(&surface, 5, "the server's pointer", |s| matches!(s.pointer(), oryxis_rdp::PointerShape::Bitmap(_))).await;
    {
        let s = surface.lock().unwrap();
        let oryxis_rdp::PointerShape::Bitmap(pointer) = s.pointer() else { unreachable!() };
        assert_eq!((pointer.width, pointer.height, pointer.hotspot_x, pointer.hotspot_y), (16, 16, 2, 3));
        let expected: Vec<u8> = (0..16u16).flat_map(|y| (0..16u16).flat_map(move |x| pointer_rgba(x, y))).collect();
        assert_eq!(pointer.rgba, expected, "the pointer's pixels, top-down RGBA");
        for (x, y) in [(500, 400), (502, 403), (510, 410)] {
            assert_eq!(s.pixel(x, y), WHITE, "the desktop under the pointer at ({x}, {y})");
        }
    }

    // Stopping it ends the session, and the end says so.
    let RdpSessionParts { stop, finished, .. } = parts(session);
    stop.stop();
    let ended = tokio::time::timeout(Duration::from_secs(5), finished).await.expect("ended in time");
    assert!(matches!(ended, Ok(oryxis_rdp::SessionEnd::Stopped)), "{ended:?}");
}

struct RdpSessionParts {
    stop: oryxis_rdp::RdpStop,
    #[allow(dead_code)]
    input: oryxis_rdp::RdpInputSender,
    finished: std::pin::Pin<Box<dyn std::future::Future<Output = Result<oryxis_rdp::SessionEnd, RdpError>> + Send>>,
}

fn parts(session: oryxis_rdp::RdpSession) -> RdpSessionParts {
    RdpSessionParts { stop: session.stop, input: session.input, finished: session.finished }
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

/// The pane's size reaches the server through Display Control, which
/// answers with a deactivation and reactivation at that size: the surface
/// takes it and the picture comes again, laid out for it.
#[tokio::test]
#[ignore = "needs the test server: see the module docs"]
async fn a_resize_reaches_the_server_and_the_desktop_follows() {
    let server = server("nla");
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let port = server.port;
    let open = move || async move {
        let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
        let local = stream.local_addr()?;
        Ok((stream, local))
    };
    let surface = Arc::new(Mutex::new(RdpSurface::new(1, 1)));
    let (events, mut heard) = tokio::sync::mpsc::unbounded_channel();
    let session = oryxis_rdp::start(
        open,
        config("s3cret"),
        pinned(&server.fingerprint),
        Arc::clone(&surface),
        events,
        Arc::new(AtomicBool::new(false)),
    )
    .expect("session thread");
    let first = tokio::time::timeout(Duration::from_secs(20), heard.recv()).await.expect("connected in time");
    assert_eq!(first, Some(RdpEvent::Connected { width: 640, height: 480 }));
    until(&surface, 10, "the first picture", |s| s.width() == 640 && s.pixel(480, 360) == WHITE).await;

    // Asked before the channel may be up: the session holds it until the
    // server's capabilities arrive.
    session.input.send(oryxis_rdp::RdpInput::Resize { width: 1000, height: 700 });
    until(&surface, 10, "the desktop at the new size", |s| {
        s.width() == 1000
            && s.height() == 700
            && s.pixel(250, 175) == RED
            && s.pixel(750, 175) == GREEN
            && s.pixel(250, 525) == BLUE
            && s.pixel(999, 699) == WHITE
    })
    .await;
    // The updates after it are laid out for the new size too: the square
    // blinks at the new centre.
    until(&surface, 5, "the square at the new centre", |s| matches!(s.pixel(500, 350), YELLOW | MAGENTA)).await;
    // Asked again, and again: the last one wins.
    session.input.send(oryxis_rdp::RdpInput::Resize { width: 900, height: 600 });
    session.input.send(oryxis_rdp::RdpInput::Resize { width: 800, height: 500 });
    until(&surface, 10, "the last size asked", |s| s.width() == 800 && s.height() == 500 && s.pixel(799, 499) == WHITE)
        .await;
    session.stop.stop();
    let ended = tokio::time::timeout(Duration::from_secs(10), session.finished).await.expect("ended in time");
    assert!(matches!(ended, Ok(oryxis_rdp::SessionEnd::Stopped)), "{ended:?}");
}
