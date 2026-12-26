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
    server_with(security, "s3cret")
}

fn server_with(security: &str, password: &str) -> Server {
    let path = std::env::var("ORYXIS_RDP_TEST_SERVER").expect(
        "ORYXIS_RDP_TEST_SERVER must name the built test server (crates/oryxis-rdp/test-server)",
    );
    let mut child = Command::new(path)
        .args(["--security", security, "--user", "alice", "--password", password])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // `ORYXIS_RDP_TEST_SERVER_STDERR` set: the server's own messages
        // come through (what it refused, what it could not send).
        .stderr(if std::env::var_os("ORYXIS_RDP_TEST_SERVER_STDERR").is_some() { Stdio::inherit() } else { Stdio::null() })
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
        scale_percent: 100,
        display_control: true,
        reconnect: oryxis_rdp::ReconnectPolicy::default(),
        clipboard: true,
        audio: oryxis_rdp::RemoteAudio::Here,
        shared_folder: None,
        graphics_pipeline: true,
        openh264_library: None,
        rd_gateway: None,
        kerberos: None,
        kdc_tunnel: None,
        entra: None,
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
    input.send(RdpInput::KeyPressed { code: 0x1E, extended: false, keysym: 0 });
    input.send(RdpInput::KeyReleased { code: 0x1E, extended: false, keysym: 0 });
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
    input.send(RdpInput::KeyPressed { code: 0x2A, extended: false, keysym: 0 });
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
    input.send(RdpInput::KeyPressed { code: 0x19, extended: false, keysym: 0 });
    input.send(RdpInput::KeyReleased { code: 0x19, extended: false, keysym: 0 });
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
    session.input.send(oryxis_rdp::RdpInput::Resize { width: 1000, height: 700, scale_percent: 100 });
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
    session.input.send(oryxis_rdp::RdpInput::Resize { width: 900, height: 600, scale_percent: 100 });
    session.input.send(oryxis_rdp::RdpInput::Resize { width: 800, height: 500, scale_percent: 150 });
    until(&surface, 10, "the last size asked", |s| s.width() == 800 && s.height() == 500 && s.pixel(799, 499) == WHITE)
        .await;
    session.stop.stop();
    let ended = tokio::time::timeout(Duration::from_secs(10), session.finished).await.expect("ended in time");
    assert!(matches!(ended, Ok(oryxis_rdp::SessionEnd::Stopped)), "{ended:?}");
}

/// A stream the test can cut, as a network that goes away would: once
/// cut, every read and write fails with a reset.
struct Cuttable {
    inner: tokio::net::TcpStream,
    cut: Arc<AtomicBool>,
}

impl Cuttable {
    fn check(&self) -> std::io::Result<()> {
        if self.cut.load(Ordering::Acquire) {
            Err(std::io::Error::from(std::io::ErrorKind::ConnectionReset))
        } else {
            Ok(())
        }
    }
}

impl tokio::io::AsyncRead for Cuttable {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        self.check()?;
        // A cut while a read waits is seen at the next wake; the test
        // wakes it by having the server send (the blinking square).
        std::pin::Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl tokio::io::AsyncWrite for Cuttable {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        self.check()?;
        std::pin::Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Start a session whose every connection is a [`Cuttable`] stream; the
/// flag cuts the current one, the counter says how many were opened.
struct Cuttables {
    session: oryxis_rdp::RdpSession,
    surface: Arc<Mutex<RdpSurface>>,
    heard: tokio::sync::mpsc::UnboundedReceiver<RdpEvent>,
    /// The connection open now.
    current: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    /// How many were opened.
    opened: Arc<std::sync::atomic::AtomicU32>,
    /// Where the next one goes.
    port: Arc<std::sync::atomic::AtomicU16>,
}

impl Cuttables {
    fn cut(&self) {
        self.current.lock().unwrap().as_ref().expect("a connection").store(true, Ordering::Release);
    }

    fn opened(&self) -> u32 {
        self.opened.load(Ordering::Acquire)
    }
}

fn start_cuttable(server: &Server, config: RdpConfig) -> Cuttables {
    start_cuttable_checked(server, config, pinned(&server.fingerprint))
}

fn start_cuttable_checked(server: &Server, config: RdpConfig, check: CertificateCheck) -> Cuttables {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let port = Arc::new(std::sync::atomic::AtomicU16::new(server.port));
    let current: Arc<Mutex<Option<Arc<AtomicBool>>>> = Arc::default();
    let opened = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let open = {
        let current = Arc::clone(&current);
        let opened = Arc::clone(&opened);
        let port = Arc::clone(&port);
        move || {
            let current = Arc::clone(&current);
            let opened = Arc::clone(&opened);
            let port = port.load(Ordering::Acquire);
            async move {
                let inner = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
                let local = inner.local_addr()?;
                let cut = Arc::new(AtomicBool::new(false));
                *current.lock().unwrap() = Some(Arc::clone(&cut));
                opened.fetch_add(1, Ordering::AcqRel);
                Ok((Cuttable { inner, cut }, local))
            }
        }
    };
    let surface = Arc::new(Mutex::new(RdpSurface::new(1, 1)));
    let (events, heard) = tokio::sync::mpsc::unbounded_channel();
    let session = oryxis_rdp::start(
        open,
        config,
        check,
        Arc::clone(&surface),
        events,
        Arc::new(AtomicBool::new(false)),
    )
    .expect("session thread");
    Cuttables { session, surface, heard, current, opened, port }
}

/// The sky blue the test server's graphics pipeline paints at (200, 0).
const SKY: [u8; 4] = [0, 160, 255, 255];

/// Wait until the desktop is all up: the picture, and the graphics
/// pipeline's own paint. A test that drops the connection waits for this
/// first (the test server's event queue outlives a connection; see its
/// `paint_graphics_pipeline`).
async fn until_up(surface: &Arc<Mutex<RdpSurface>>) {
    until(surface, 15, "the desktop all up", |s| s.pixel(480, 360) == WHITE && s.pixel(220, 20) == SKY).await;
}

/// The next event that is not a picture change, or fail after `secs`.
async fn next_news(heard: &mut tokio::sync::mpsc::UnboundedReceiver<RdpEvent>, secs: u64) -> RdpEvent {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    loop {
        let event = tokio::time::timeout_at(deadline, heard.recv())
            .await
            .expect("an event in time")
            .expect("the session still talking");
        if event != RdpEvent::Changed && event != RdpEvent::LoggedOn {
            return event;
        }
    }
}

/// A connection the network takes away is dialled again by itself, with
/// the login that worked, and the desktop comes back in the same pane.
#[tokio::test]
#[ignore = "needs the test server: see the module docs"]
async fn a_lost_connection_is_dialled_again_and_the_desktop_comes_back() {
    let server = server("nla");
    let mut c = start_cuttable(&server, config("s3cret"));
    assert_eq!(next_news(&mut c.heard, 20).await, RdpEvent::Connected { width: 640, height: 480 });
    until_up(&c.surface).await;

    c.cut();
    assert_eq!(
        next_news(&mut c.heard, 10).await,
        RdpEvent::Reconnecting { attempt: 1, of: oryxis_rdp::ReconnectPolicy::default().attempts }
    );
    assert_eq!(next_news(&mut c.heard, 20).await, RdpEvent::Connected { width: 640, height: 480 });
    assert_eq!(c.opened(), 2, "one connection, then one more");
    // The new connection draws: its blinking square comes through, and
    // input reaches it.
    until(&c.surface, 10, "the picture again", |s| matches!(s.pixel(320, 240), YELLOW | MAGENTA)).await;
    c.session.input.send(oryxis_rdp::RdpInput::KeyPressed { code: 0x2A, extended: false, keysym: 0 });
    c.session.input.send(oryxis_rdp::RdpInput::KeyReleased { code: 0x2A, extended: false, keysym: 0 });
    until(&c.surface, 5, "the shift key's grey square", |s| s.pixel(20, 20) == [0x2A, 0x2A, 0x2A, 255]).await;

    c.session.stop.stop();
    let ended = tokio::time::timeout(Duration::from_secs(10), c.session.finished).await.expect("ended in time");
    assert!(matches!(ended, Ok(oryxis_rdp::SessionEnd::Stopped)), "{ended:?}");
}

/// A login the server refuses on a reconnect (the password was changed
/// there meanwhile) ends the session at once: the refused password goes
/// out once, never again by itself.
#[tokio::test]
#[ignore = "needs the test server: see the module docs"]
async fn a_refused_login_on_a_reconnect_ends_the_session_at_once() {
    // The same desktop with its password changed is another server on
    // another port, whose certificate the check takes too.
    let server = server("nla");
    let changed = server_with("nla", "changed");
    let both = [server.fingerprint.clone(), changed.fingerprint.clone()];
    let check: CertificateCheck = Arc::new(move |cert| both.contains(&cert.sha256));
    let mut c = start_cuttable_checked(&server, config("s3cret"), check);
    assert_eq!(next_news(&mut c.heard, 20).await, RdpEvent::Connected { width: 640, height: 480 });
    until_up(&c.surface).await;

    c.port.store(changed.port, Ordering::Release);
    c.cut();
    let opened = Arc::clone(&c.opened);
    let ended = tokio::time::timeout(Duration::from_secs(30), c.session.finished).await.expect("ended in time");
    assert!(matches!(ended, Err(RdpError::Connect(_))), "{ended:?}");
    assert_eq!(opened.load(Ordering::Acquire), 2, "one reconnect, then nothing more");
}

/// With no Display Control, a resize is a reconnect at the new size (as
/// from a server that never opens the channel).
#[tokio::test]
#[ignore = "needs the test server: see the module docs"]
async fn without_display_control_a_resize_reconnects_at_the_new_size() {
    let server = server("nla");
    let config = RdpConfig { display_control: false, ..config("s3cret") };
    let mut c = start_cuttable(&server, config);
    assert_eq!(next_news(&mut c.heard, 20).await, RdpEvent::Connected { width: 640, height: 480 });
    until_up(&c.surface).await;

    c.session.input.send(oryxis_rdp::RdpInput::Resize { width: 1000, height: 700, scale_percent: 100 });
    assert_eq!(
        next_news(&mut c.heard, 10).await,
        RdpEvent::Reconnecting { attempt: 1, of: oryxis_rdp::ReconnectPolicy::default().attempts }
    );
    assert_eq!(next_news(&mut c.heard, 20).await, RdpEvent::Connected { width: 1000, height: 700 });
    assert_eq!(c.opened(), 2);
    until(&c.surface, 10, "the desktop at the new size", |s| {
        s.width() == 1000 && s.pixel(250, 175) == RED && s.pixel(750, 525) == WHITE
    })
    .await;
    c.session.stop.stop();
    let _ = tokio::time::timeout(Duration::from_secs(10), c.session.finished).await.expect("ended in time");
}

/// A server that takes the login and drops the connection at once, every
/// time, is not dialled forever: a connection that did not stay up does
/// not start a new row of attempts, so the row runs out and the session
/// ends saying the connection was lost.
#[tokio::test]
#[ignore = "needs the test server: see the module docs"]
async fn a_server_that_drops_every_connection_at_once_is_given_up_on() {
    let server = server("nla");
    let policy = oryxis_rdp::ReconnectPolicy {
        attempts: 3,
        every: Duration::from_millis(50),
        stable_after: Duration::from_secs(30),
        attempt_timeout: Duration::from_secs(10),
    };
    // No graphics pipeline: its paint would be cut half-sent (see
    // `until_up`), and this is about the row of attempts, not the picture.
    let mut c = start_cuttable(&server, RdpConfig { reconnect: policy, graphics_pipeline: false, ..config("s3cret") });
    let mut seen = Vec::new();
    loop {
        match next_news(&mut c.heard, 20).await {
            RdpEvent::Connected { .. } => c.cut(),
            RdpEvent::Reconnecting { attempt, of } => seen.push((attempt, of)),
            other => panic!("unexpected {other:?}"),
        }
        if seen.len() == 3 && c.opened() == 4 {
            break;
        }
    }
    // The fourth connection was cut as it came up, and the row has run out.
    assert_eq!(seen, vec![(1, 3), (2, 3), (3, 3)]);
    let opened = Arc::clone(&c.opened);
    let ended = tokio::time::timeout(Duration::from_secs(20), c.session.finished).await.expect("ended in time");
    assert!(matches!(ended, Err(RdpError::Transport(_))), "{ended:?}");
    assert_eq!(opened.load(Ordering::Acquire), 4, "the first connection and three attempts, no more");
}

/// Text crosses the clipboard both ways: the local text handed in is
/// announced and given to the server when it asks; the test server puts
/// `echo:<it>` on its own clipboard, which the session fetches and hands
/// out. Line ends travel as CRLF and come back as this machine writes
/// them.
#[tokio::test]
#[ignore = "needs the test server: see the module docs"]
async fn clipboard_text_crosses_both_ways() {
    let _ = tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::from_default_env()).try_init();
    let server = server("nla");
    let mut c = start_cuttable(&server, config("s3cret"));
    assert_eq!(next_news(&mut c.heard, 20).await, RdpEvent::Connected { width: 640, height: 480 });
    c.session.input.send(oryxis_rdp::RdpInput::LocalClipboard("olá\nmundo".into()));
    let expected = if cfg!(windows) { "echo:olá\r\nmundo" } else { "echo:olá\nmundo" };
    assert_eq!(next_news(&mut c.heard, 10).await, RdpEvent::RemoteClipboard(expected.into()));
    // The same text handed in again is not announced twice, and the
    // desktop's own text handed back in is not announced back.
    c.session.input.send(oryxis_rdp::RdpInput::LocalClipboard(expected.into()));
    c.session.input.send(oryxis_rdp::RdpInput::LocalClipboard("segunda".into()));
    assert_eq!(next_news(&mut c.heard, 10).await, RdpEvent::RemoteClipboard("echo:segunda".into()));
    c.session.stop.stop();
    let _ = tokio::time::timeout(Duration::from_secs(10), c.session.finished).await.expect("ended in time");
}

/// The sound channel is offered when the sound plays here, and a format
/// is agreed (the test server paints its square teal when a client takes
/// one); off, the channel is not offered and the square stays the
/// desktop's.
#[tokio::test]
#[ignore = "needs the test server: see the module docs"]
async fn the_sound_channel_is_offered_only_when_the_sound_plays_here() {
    const TEAL: [u8; 4] = [0, 128, 128, 255];
    let server = server("nla");
    let mut c = start_cuttable(&server, config("s3cret"));
    assert_eq!(next_news(&mut c.heard, 20).await, RdpEvent::Connected { width: 640, height: 480 });
    until(&c.surface, 10, "the sound channel's square", |s| s.pixel(130, 10) == TEAL).await;
    // The next connection would get this one's graphics pipeline otherwise.
    until_up(&c.surface).await;
    c.session.stop.stop();
    let _ = tokio::time::timeout(Duration::from_secs(10), c.session.finished).await.expect("ended in time");

    for audio in [oryxis_rdp::RemoteAudio::Off, oryxis_rdp::RemoteAudio::OnServer] {
        let mut c = start_cuttable(&server, RdpConfig { audio, ..config("s3cret") });
        assert_eq!(next_news(&mut c.heard, 20).await, RdpEvent::Connected { width: 640, height: 480 });
        until(&c.surface, 10, "the first picture", |s| s.pixel(480, 360) == WHITE).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(c.surface.lock().unwrap().pixel(130, 10), RED, "{audio:?}: no sound channel");
        c.session.stop.stop();
        let _ = tokio::time::timeout(Duration::from_secs(10), c.session.finished).await.expect("ended in time");
    }
}

/// The graphics pipeline: a surface the server sends uncompressed lands
/// where the server mapped it; with Cisco's OpenH264 named by
/// `ORYXIS_OPENH264_LIBRARY` (CI's `rdp` job downloads it), an H.264 frame
/// is decoded too. Without the library H.264 is not offered, and the
/// server sends none.
#[tokio::test]
#[ignore = "needs the test server: see the module docs"]
async fn the_graphics_pipeline_paints_its_surfaces() {
    let library = std::env::var_os("ORYXIS_OPENH264_LIBRARY").map(std::path::PathBuf::from);
    let server = server("nla");
    let mut c = start_cuttable(&server, RdpConfig { openh264_library: library.clone(), ..config("s3cret") });
    assert_eq!(next_news(&mut c.heard, 20).await, RdpEvent::Connected { width: 640, height: 480 });
    until(&c.surface, 15, "the uncompressed surface", |s| s.pixel(220, 20) == SKY).await;
    if library.is_some() && !cfg!(windows) {
        // Mid grey through a lossy codec and whichever YUV range: grey,
        // near the middle.
        until(&c.surface, 15, "the H.264 surface", |s| {
            let [r, g, b, a] = s.pixel(310, 20);
            r.abs_diff(g) <= 4 && g.abs_diff(b) <= 4 && (110..=150).contains(&r) && a == 255
        })
        .await;
    } else {
        tokio::time::sleep(Duration::from_millis(500)).await;
        // (310, 20): inside where the grey surface would be, in the red
        // quadrant.
        assert_eq!(c.surface.lock().unwrap().pixel(310, 20), RED, "no H.264 without a decoder");
    }
    // Off, the server sends bitmaps only.
    c.session.stop.stop();
    let _ = tokio::time::timeout(Duration::from_secs(10), c.session.finished).await.expect("ended in time");
    let mut c = start_cuttable(&server, RdpConfig { graphics_pipeline: false, ..config("s3cret") });
    assert_eq!(next_news(&mut c.heard, 20).await, RdpEvent::Connected { width: 640, height: 480 });
    until(&c.surface, 10, "the first picture", |s| s.pixel(480, 360) == WHITE).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(c.surface.lock().unwrap().pixel(220, 20), RED, "no pipeline, no surface");
    c.session.stop.stop();
    let _ = tokio::time::timeout(Duration::from_secs(10), c.session.finished).await.expect("ended in time");
}
