#![cfg(target_os = "linux")]
//! The VNC client against a real server: TigerVNC's `Xvnc` (a whole X
//! server with VNC built in), started per test on a display and port of its
//! own. `ORYXIS_VNC_XVNC` names the binary (`Xtigervnc` / `Xvnc`);
//! `ORYXIS_VNC_PASSWD` the password-file tool (`tigervncpasswd` /
//! `vncpasswd`). The tests are ignored without them:
//! `cargo test -p oryxis-vnc --test against_server -- --ignored`.
//!
//! Content is drawn with `xsetroot` (from x11-xserver-utils) on the
//! server's display.

use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use oryxis_vnc::{DesktopEvent, DesktopInput, Password, ReconnectPolicy, SessionEnd, Surface, VncConfig, VncError};

/// One Xvnc, killed when dropped.
struct Server {
    child: Child,
    port: u16,
    display: String,
    _dir: tempdir::Dir,
}

mod tempdir {
    /// A directory removed when dropped (no dependency for one test file).
    pub struct Dir(pub std::path::PathBuf);

    impl Dir {
        pub fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!("oryxis-vnc-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("temp dir");
            Self(path)
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn xvnc() -> PathBuf {
    std::env::var_os("ORYXIS_VNC_XVNC").map(PathBuf::from).expect("ORYXIS_VNC_XVNC names the Xvnc binary")
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// A display number nobody holds (no lock file), never the same twice
/// in this process (two tests starting together would otherwise pick the
/// same one before either server wrote its lock), apart per process.
fn free_display() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let base = 40 + (std::process::id() % 64) as u16 * 8;
    loop {
        let n = base + NEXT.fetch_add(1, Ordering::Relaxed) % 2000;
        if !std::path::Path::new(&format!("/tmp/.X{n}-lock")).exists() {
            return n;
        }
    }
}

impl Server {
    /// Start Xvnc with these security types (and this password, when
    /// VncAuth is among them), at 640x480.
    fn start(tag: &str, security: &str, password: Option<&str>) -> Self {
        Self::start_with(tag, security, password, &[])
    }

    /// [`Self::start`] with more Xvnc options.
    fn start_with(tag: &str, security: &str, password: Option<&str>, extra: &[&str]) -> Self {
        let dir = tempdir::Dir::new(tag);
        let port = free_port();
        let display = format!(":{}", free_display());
        let mut command = Command::new(xvnc());
        command
            .arg(&display)
            .args(["-rfbport", &port.to_string(), "-SecurityTypes", security])
            .args(["-geometry", "640x480", "-depth", "24", "-localhost", "-nolisten", "tcp"])
            .args(extra)
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(password) = password {
            let file = dir.0.join("passwd");
            let tool = std::env::var_os("ORYXIS_VNC_PASSWD").expect("ORYXIS_VNC_PASSWD names the password tool");
            let mut child = Command::new(tool)
                .arg("-f")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .expect("password tool");
            use std::io::Write as _;
            child.stdin.take().unwrap().write_all(format!("{password}\n").as_bytes()).unwrap();
            let output = child.wait_with_output().unwrap();
            std::fs::write(&file, output.stdout).unwrap();
            command.args(["-PasswordFile".as_ref(), file.as_os_str()]);
        }
        let child = command.spawn().expect("Xvnc starts");
        let server = Self { child, port, display, _dir: dir };
        // Up when the port answers.
        for _ in 0..100 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return server;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("Xvnc did not open its port");
    }

    /// Run `xev` on the server's display in a window at the top left,
    /// collecting what it prints (the events the X server delivered).
    fn xev(&self) -> Xev {
        let mut child = Command::new("xev")
            .args(["-display", &self.display, "-geometry", "300x200+0+0", "-event", "keyboard", "-event", "button"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("xev (x11-utils)");
        let out = Arc::new(Mutex::new(String::new()));
        let stdout = child.stdout.take().unwrap();
        let sink = Arc::clone(&out);
        std::thread::spawn(move || {
            use std::io::BufRead as _;
            for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(mut out) = sink.lock() {
                    out.push_str(&line);
                    out.push('\n');
                }
            }
        });
        // Mapped by then (no window manager on the display).
        std::thread::sleep(Duration::from_millis(800));
        Xev { child, out }
    }

    /// Draw [`picture`] on the root window, through the X protocol.
    fn draw_picture(&self) {
        draw_picture_on(&self.display);
    }

    /// Paint the root window one colour.
    fn paint_root(&self, colour: &str) {
        let status = Command::new("xsetroot").args(["-display", &self.display, "-solid", colour]).status().unwrap();
        assert!(status.success());
    }
}

/// An X connection to `display` through its abstract socket (the one
/// Xvnc and Xvfb always open on Linux; WSL's /tmp/.X11-unix is read-only).
fn x_connect(display: &str) -> x11rb::rust_connection::RustConnection {
    use std::os::linux::net::SocketAddrExt as _;
    // A display by host (Xtightvnc: X over TCP only).
    if !display.starts_with(':') {
        return x11rb::rust_connection::RustConnection::connect(Some(display)).expect("an X connection over TCP").0;
    }
    let name = format!("/tmp/.X11-unix/X{}", display.trim_start_matches(':'));
    // The path socket where /tmp/.X11-unix is writable (CI), else the
    // abstract one.
    let socket = std::os::unix::net::UnixStream::connect(&name).or_else(|_| {
        let address = std::os::unix::net::SocketAddr::from_abstract_name(name.as_bytes()).unwrap();
        std::os::unix::net::UnixStream::connect_addr(&address)
    });
    let socket = socket.expect("the X server's socket");
    let (stream, _) = x11rb::rust_connection::DefaultStream::from_unix_stream(socket).unwrap();
    x11rb::rust_connection::RustConnection::connect_to_stream(stream, 0).expect("an X connection")
}

/// [`picture`] drawn on the root window of `display`.
fn draw_picture_on(display: &str) {
    draw_rgba_on(display, &picture());
}

/// A 640x480 RGBA image drawn on the root window of `display`.
fn draw_rgba_on(display: &str, rgba: &[u8]) {
    {
        use x11rb::connection::Connection as _;
        use x11rb::protocol::xproto::{ConnectionExt as _, CreateGCAux, ImageFormat};
        let conn = x_connect(display);
        let screen = 0;
        let root = conn.setup().roots[screen].root;
        let little = conn.setup().image_byte_order == x11rb::protocol::xproto::ImageOrder::LSB_FIRST;
        let gc = conn.generate_id().unwrap();
        conn.create_gc(gc, root, &CreateGCAux::new()).unwrap();
        // 32 bits a pixel at depth 24, in the server's byte order; a band of
        // rows per request (requests are capped near 256 KiB).
        for band in (0..HEIGHT).step_by(64) {
            let rows = (HEIGHT - band).min(64);
            let mut data = Vec::with_capacity(WIDTH * rows * 4);
            for y in band..band + rows {
                for x in 0..WIDTH {
                    let p = &rgba[(y * WIDTH + x) * 4..];
                    if little {
                        data.extend_from_slice(&[p[2], p[1], p[0], 0]);
                    } else {
                        data.extend_from_slice(&[0, p[0], p[1], p[2]]);
                    }
                }
            }
            conn.put_image(ImageFormat::Z_PIXMAP, root, gc, WIDTH as u16, rows as u16, 0, band as i16, 0, 24, &data)
                .unwrap();
        }
        // A round trip: everything above has been drawn.
        conn.get_input_focus().unwrap().reply().unwrap();
    }
}

/// libvncserver's x11vnc on an Xvfb (`ORYXIS_VNC_X11VNC`,
/// `ORYXIS_VNC_XVFB`): the encodings TigerVNC does not send (Zlib).
struct X11vnc {
    _vnc: Reaped,
    _xvfb: Reaped,
    port: u16,
}

/// A child killed and reaped when dropped, a panic on the way included.
struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl X11vnc {
    /// Xvfb at 640x480x24 with [`picture`] drawn, x11vnc serving it (its
    /// own cursor kept out of the picture).
    fn start() -> Self {
        Self::start_with(&[])
    }

    /// [`Self::start`] with more of x11vnc's options.
    fn start_with(extra: &[&str]) -> Self {
        let display = format!(":{}", free_display());
        let xvfb = Reaped(
            Command::new(std::env::var_os("ORYXIS_VNC_XVFB").expect("ORYXIS_VNC_XVFB names Xvfb"))
                .args([display.as_str(), "-screen", "0", "640x480x24", "-nolisten", "tcp"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("Xvfb starts"),
        );
        // Up when its socket is listed (path or abstract).
        let socket_name = format!("/tmp/.X11-unix/X{}", display.trim_start_matches(':'));
        let up = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(50));
            std::fs::read_to_string("/proc/net/unix").is_ok_and(|t| t.contains(&socket_name))
        });
        assert!(up, "Xvfb did not come up");
        let port = free_port();
        let vnc = Reaped(Command::new(std::env::var_os("ORYXIS_VNC_X11VNC").expect("ORYXIS_VNC_X11VNC names x11vnc"))
            .args(["-display", &display, "-rfbport", &port.to_string(), "-localhost", "-nopw", "-forever", "-shared", "-norc", "-quiet", "-noxdamage", "-nocursor"])
            .args(extra)
            // A desktop session's Wayland variables make x11vnc refuse
            // the X display it was given.
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("XDG_SESSION_TYPE")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("x11vnc starts"));
        for _ in 0..200 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                // x11vnc takes what changes once it runs (a picture drawn
                // before is not in its first frame): drawn now.
                std::thread::sleep(Duration::from_millis(500));
                draw_picture_on(&display);
                return Self { _vnc: vnc, _xvfb: xvfb, port };
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("x11vnc did not open its port");
    }
}

const WIDTH: usize = 640;
const HEIGHT: usize = 480;

/// A 640x480 picture with something for every encoding's every branch: a
/// smooth gradient (left half, top), noise (right half, top: raw tiles),
/// stripes of a few colours (left half, bottom: palettes, runs), and a
/// flat colour (right half, bottom: solid tiles and Tight's fill) with
/// small blocks on its right half (sub-rectangles). RGBA.
fn picture() -> Vec<u8> {
    let mut rgba = vec![0u8; WIDTH * HEIGHT * 4];
    let mut seed = 0x2545_f491_u32;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let colour = match (x < WIDTH / 2, y < HEIGHT / 2) {
                (true, true) => [(x * 255 / (WIDTH / 2)) as u8, (y * 255 / (HEIGHT / 2)) as u8, 128],
                (false, true) => {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    [seed as u8, (seed >> 8) as u8, (seed >> 16) as u8]
                }
                (true, false) => [[200, 30, 30], [30, 200, 30], [30, 30, 200]][(x / 7 + y / 5) % 3],
                (false, false) => {
                    if x >= WIDTH * 3 / 4 && (x / 12 + y / 9) % 5 == 0 && x % 12 < 6 { [250, 250, 250] } else { [40, 44, 52] }
                }
            };
            let at = (y * WIDTH + x) * 4;
            rgba[at..at + 3].copy_from_slice(&colour);
            rgba[at + 3] = 255;
        }
    }
    rgba
}

/// `xev`, killed when dropped.
struct Xev {
    child: Child,
    out: Arc<Mutex<String>>,
}

impl Drop for Xev {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Xev {
    /// Wait (at most 5 s) until xev has printed `needle`.
    async fn saw(&self, needle: &str) -> bool {
        for _ in 0..100 {
            if self.out.lock().is_ok_and(|out| out.contains(needle)) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        false
    }

    fn printed(&self) -> String {
        self.out.lock().map(|o| o.clone()).unwrap_or_default()
    }
}

fn config(password: &str) -> VncConfig {
    VncConfig {
        server_name: "127.0.0.1".into(),
        username: String::new(),
        xvp_target: String::new(),
        password: Password::new(password),
        shared: true,
        apple_profile: true,
        clipboard: true,
        reconnect: ReconnectPolicy::default(),
        encodings: None,
        security: None,
        require_tls: false,
        openh264_library: std::env::var_os("ORYXIS_OPENH264_LIBRARY").map(Into::into),
        quality: Default::default(),
        view_only: false,
        audio: false,
        audio_tap: None,
        tally: None,
    }
}

struct Running {
    session: oryxis_vnc::VncSession,
    events: tokio::sync::mpsc::UnboundedReceiver<DesktopEvent>,
    surface: Arc<Mutex<Surface>>,
    wake: Arc<AtomicBool>,
}

fn start(port: u16, config: VncConfig) -> Result<Running, VncError> {
    start_checked(port, config, Arc::new(|_| false))
}

/// [`start`] with a certificate decision.
fn start_checked(port: u16, config: VncConfig, check: oryxis_vnc::CertificateCheck) -> Result<Running, VncError> {
    let surface = Arc::new(Mutex::new(Surface::new(1, 1)));
    let wake = Arc::new(AtomicBool::new(false));
    let (events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let session = oryxis_vnc::start(
        move |target: Option<(String, u16)>| async move {
            let stream = match target {
                Some((host, at)) => tokio::net::TcpStream::connect((host.as_str(), at)).await?,
                None => tokio::net::TcpStream::connect(("127.0.0.1", port)).await?,
            };
            Ok::<_, std::io::Error>((stream, SocketAddr::from(([127, 0, 0, 1], 0))))
        },
        config,
        check,
        Arc::clone(&surface),
        events_tx,
        Arc::clone(&wake),
    )?;
    Ok(Running { session, events, surface, wake })
}

impl Running {
    /// Wait (at most 10 s) until `done` holds of the surface, clearing the
    /// wake flag as the pane would.
    async fn until(&mut self, what: &str, done: impl Fn(&Surface) -> bool) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if self.surface.lock().map(|s| done(&s)).unwrap_or(false) {
                return;
            }
            self.wake.store(false, std::sync::atomic::Ordering::Release);
            match tokio::time::timeout_at(deadline, self.events.recv()).await {
                Ok(Some(_)) => {}
                Ok(None) => panic!("the session ended waiting for {what}: {:?}", (&mut self.session.finished).await),
                Err(_) => panic!("timed out waiting for {what}"),
            }
        }
    }
}

#[tokio::test]
#[ignore = "needs Xvnc: ORYXIS_VNC_XVNC"]
async fn a_server_with_no_password_shows_its_desktop() {
    let server = Server::start("none", "None", None);
    server.paint_root("#00a0ff");
    let mut running = start(server.port, config("")).unwrap();
    running.until("the painted root", |s| s.width() == 640 && s.pixel(10, 10) == [0x00, 0xa0, 0xff, 0xff]).await;
    // A colour painted while the session runs arrives by an incremental
    // update.
    server.paint_root("#ff8000");
    running.until("the repaint", |s| s.pixel(320, 240) == [0xff, 0x80, 0x00, 0xff]).await;
    running.session.stop.stop();

    // Pushed by the server (continuous updates, with its fences answered):
    // a repaint arrives with no request for it.
    let tally = Arc::new(oryxis_vnc::decode::Tally::default());
    let mut pushed = config("");
    pushed.tally = Some(Arc::clone(&tally));
    let mut running = start(server.port, pushed).unwrap();
    running.until("the desktop", |s| s.pixel(320, 240) == [0xff, 0x80, 0x00, 0xff]).await;
    for colour in ["#103050", "#f0e0d0", "#00a0ff"] {
        server.paint_root(colour);
        let want = u32::from_str_radix(&colour[1..], 16).unwrap().to_be_bytes();
        running.until("a pushed repaint", |s| s.pixel(320, 240) == [want[1], want[2], want[3], 0xff]).await;
    }
    assert!(tally.get(oryxis_vnc::decode::CONTINUOUS_UPDATES) > 0, "Xvnc did not take continuous updates");
    running.session.stop.stop();
    assert!(matches!(running.session.finished.await, Ok(SessionEnd::Stopped)));
}

#[tokio::test]
#[ignore = "needs Xvnc: ORYXIS_VNC_XVNC"]
async fn vnc_authentication_takes_the_right_password_and_refuses_another() {
    let server = Server::start("auth", "VncAuth", Some("s3cret"));
    server.paint_root("#20c040");
    let mut running = start(server.port, config("s3cret")).unwrap();
    running.until("the desktop", |s| s.pixel(5, 5) == [0x20, 0xc0, 0x40, 0xff]).await;
    running.session.stop.stop();

    // No password: asked for, nothing sent.
    let running = start(server.port, config("")).unwrap();
    assert!(matches!(running.session.finished.await, Err(VncError::PasswordNeeded)));
    // A wrong one: refused, and never tried again by itself.
    let running = start(server.port, config("wrong")).unwrap();
    match running.session.finished.await {
        Err(VncError::AuthFailed(_)) => {}
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
#[ignore = "needs Xvnc: ORYXIS_VNC_XVNC"]
async fn the_desktop_follows_the_size_the_pane_asks_for() {
    let server = Server::start("resize", "None", None);
    let mut running = start(server.port, config("")).unwrap();
    running.until("the desktop", |s| s.width() == 640).await;
    // ExtendedDesktopSize arrives with the first update; the resize goes
    // once the server has said it takes one.
    running.session.input.send(DesktopInput::Resize { width: 800, height: 600, scale_percent: 100 });
    running.until("the new size", |s| (s.width(), s.height()) == (800, 600)).await;
}

#[tokio::test]
#[ignore = "needs Xvnc: ORYXIS_VNC_XVNC"]
async fn keys_and_the_pointer_reach_the_desktop_as_keysyms_and_as_scan_codes() {
    use oryxis_vnc::{MouseButton, decode};
    // RawKeyboard: Xvnc types a key with a scan code by that code, not by
    // the keysym beside it (its default maps the keysym), so the test can
    // tell which of the two arrived.
    let server = Server::start_with("keys", "None", None, &["-RawKeyboard=1"]);
    let xev = server.xev();

    // Keysyms only (no QEMU extended key event announced).
    let mut plain = config("");
    plain.encodings = Some(vec![decode::RAW, decode::COPY_RECT, decode::DESKTOP_SIZE]);
    let mut running = start(server.port, plain).unwrap();
    running.until("the desktop", |s| s.width() == 640).await;
    let input = &running.session.input;
    input.send(DesktopInput::MouseMove { x: 50, y: 50 });
    input.send(DesktopInput::MouseButton { button: MouseButton::Left, pressed: true });
    input.send(DesktopInput::MouseButton { button: MouseButton::Left, pressed: false });
    assert!(xev.saw("ButtonPress event").await, "the click: {}", xev.printed());
    // A key as the local layout typed it, and a character with no key
    // behind it (a dead key's composition): both by keysym.
    input.send(DesktopInput::KeyPressed { code: 0x1e, extended: false, keysym: 0x61 });
    input.send(DesktopInput::KeyReleased { code: 0x1e, extended: false, keysym: 0x61 });
    assert!(xev.saw("(keysym 0x61, a)").await, "a: {}", xev.printed());
    input.send(DesktopInput::UnicodePressed('á'));
    input.send(DesktopInput::UnicodeReleased('á'));
    assert!(xev.saw("(keysym 0xe1, aacute)").await, "á: {}", xev.printed());
    running.session.stop.stop();

    // With QEMU's extended key event (Xvnc announces it): the scan code
    // goes too, and a raw-keyboard server types by it (b's position, with
    // c's keysym beside it).
    let mut running = start(server.port, config("")).unwrap();
    running.until("the desktop", |s| s.width() == 640).await;
    let input = &running.session.input;
    input.send(DesktopInput::MouseMove { x: 60, y: 60 });
    // Give the announce (it rides the first update) time to land.
    tokio::time::sleep(Duration::from_millis(300)).await;
    input.send(DesktopInput::KeyPressed { code: 0x30, extended: false, keysym: 0x63 });
    input.send(DesktopInput::KeyReleased { code: 0x30, extended: false, keysym: 0x63 });
    assert!(xev.saw("(keysym 0x62, b)").await, "b by scan code: {}", xev.printed());
    assert!(!xev.printed().contains("(keysym 0x63, c)"), "the keysym was used: {}", xev.printed());
}

/// Connect announcing only `encoding` (and DesktopSize), wait for the
/// picture to arrive exact, and say how many rectangles of that encoding
/// were read: the comparison is to the picture as drawn, so a decoder's
/// mistake anywhere shows, and a count of zero says the server sent the
/// picture some other way and the decoder never ran.
async fn picture_through(port: u16, encoding: i32) -> u64 {
    let tally = Arc::new(oryxis_vnc::decode::Tally::default());
    let mut config = config("");
    // The cursor apart (a server without it paints its cursor into the
    // picture).
    config.encodings = Some(vec![encoding, oryxis_vnc::decode::DESKTOP_SIZE, oryxis_vnc::decode::CURSOR]);
    config.tally = Some(Arc::clone(&tally));
    let expected = picture();
    let mut running = start(port, config).unwrap();
    let matches = |s: &Surface| {
        s.width() as usize == WIDTH
            && (0..HEIGHT).step_by(7).all(|y| (0..WIDTH).step_by(3).all(|x| {
                let at = (y * WIDTH + x) * 4;
                s.pixel(x as u16, y as u16) == [expected[at], expected[at + 1], expected[at + 2], 255]
            }))
    };
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !running.surface.lock().map(|s| matches(&s)).unwrap_or(false) {
        running.wake.store(false, std::sync::atomic::Ordering::Release);
        if tokio::time::timeout_at(deadline, running.events.recv()).await.is_err() {
            let surface = running.surface.lock().unwrap();
            let mut wrong = 0;
            let mut first = None;
            for y in 0..HEIGHT.min(surface.height() as usize) {
                for x in 0..WIDTH.min(surface.width() as usize) {
                    let at = (y * WIDTH + x) * 4;
                    let want = [expected[at], expected[at + 1], expected[at + 2], 255];
                    let got = surface.pixel(x as u16, y as u16);
                    if got != want {
                        wrong += 1;
                        first.get_or_insert((x, y, got, want));
                    }
                }
            }
            panic!(
                "encoding {encoding}: the picture did not arrive ({}x{}, {wrong} pixels wrong, first {first:?}, {} rectangles of it)",
                surface.width(),
                surface.height(),
                tally.get(encoding)
            );
        }
    }
    // Every pixel, once it has settled.
    let surface = running.surface.lock().unwrap();
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let at = (y * WIDTH + x) * 4;
            assert_eq!(
                surface.pixel(x as u16, y as u16),
                [expected[at], expected[at + 1], expected[at + 2], 255],
                "pixel ({x}, {y}) through encoding {encoding}"
            );
        }
    }
    drop(surface);
    running.session.stop.stop();
    tally.get(encoding)
}

#[tokio::test]
#[ignore = "needs Xvnc: ORYXIS_VNC_XVNC"]
async fn every_encoding_xvnc_sends_decodes_to_the_picture_as_drawn() {
    use oryxis_vnc::decode;
    let server = Server::start("encodings", "None", None);
    server.draw_picture();
    for (name, encoding) in [("Raw", decode::RAW), ("RRE", decode::RRE), ("Hextile", decode::HEXTILE), ("ZRLE", decode::ZRLE)] {
        let read = picture_through(server.port, encoding).await;
        assert!(read > 0, "Xvnc sent no {name} rectangle: the decoder never ran");
    }
}

#[tokio::test]
#[ignore = "needs x11vnc and Xvfb: ORYXIS_VNC_X11VNC, ORYXIS_VNC_XVFB"]
async fn the_encodings_only_libvncserver_sends_decode_to_the_picture_as_drawn() {
    use oryxis_vnc::decode;
    let server = X11vnc::start();
    // TRLE: no server here sends it (TigerVNC and libvncserver both do
    // not); its tiles are ZRLE's, and its palette reuse is a unit test.
    for (name, encoding) in [
        ("Raw", decode::RAW),
        ("Zlib", decode::ZLIB),
        ("Hextile", decode::HEXTILE),
        ("ZRLE", decode::ZRLE),
        ("CoRRE", decode::CORRE),
        ("Ultra", decode::ULTRA),
    ] {
        let read = picture_through(server.port, encoding).await;
        assert!(read > 0, "x11vnc sent no {name} rectangle: the decoder never ran");
    }
    // Tight PNG: this build of x11vnc sends none (it falls back); a unit
    // test decodes a real PNG rectangle.
    // ZYWRLE (lossy wavelets inside ZRLE), which libvncserver uses only as
    // the client's FIRST encoding, at the level the JPEG quality says.
    for quality in [9, 5, 1] {
        let encodings = vec![decode::ZYWRLE, decode::jpeg_quality(quality), decode::DESKTOP_SIZE];
        let tally = picture_judged(server.port, encodings, |s, expected| {
            let quarters = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|q| quarter_error(s, expected, q));
            eprintln!("ZYWRLE quality {quality}: quarters {quarters:.2?}");
            quarters[0] < 4.0 && quarters[2] < 12.0 && quarters[3] < 2.0
        })
        .await;
        assert!(tally.get(decode::ZYWRLE) > 0, "x11vnc sent no ZYWRLE rectangle at quality {quality}");
    }
    // libvncserver's Tight, lossless, at its top zlib level.
    let tally =
        picture_judged(server.port, vec![decode::TIGHT, decode::DESKTOP_SIZE, decode::compression_level(9)], exact).await;
    assert!(tally.get(decode::TIGHT) > 0, "x11vnc sent no Tight rectangle");
    // Its gradient filter never ran here (libvncserver keeps it for a
    // smooth image at a low JPEG quality it did not choose on this
    // picture): a unit test covers it.
    assert!(tally.get(decode::tight::PALETTE) + tally.get(decode::tight::COPY) > 0);
}

/// A smooth gradient over the whole desktop (Tight's gradient filter).
fn gradient() -> Vec<u8> {
    let mut rgba = vec![0u8; WIDTH * HEIGHT * 4];
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let at = (y * WIDTH + x) * 4;
            rgba[at..at + 4].copy_from_slice(&[(x * 255 / WIDTH) as u8, (y * 255 / HEIGHT) as u8, ((x + y) * 255 / (WIDTH + HEIGHT)) as u8, 255]);
        }
    }
    rgba
}

fn draw_gradient_on(display: &str) {
    draw_rgba_on(display, &gradient());
}

/// The picture through these encodings, judged by `close` (how near the
/// surface must come to the picture as drawn), and the tally of what was
/// read on the way.
async fn picture_judged(port: u16, encodings: Vec<i32>, close: impl Fn(&Surface, &[u8]) -> bool) -> Arc<oryxis_vnc::decode::Tally> {
    picture_judged_against(port, encodings, picture(), close).await
}

/// [`picture_judged`] against another expected image.
async fn picture_judged_against(
    port: u16,
    encodings: Vec<i32>,
    expected: Vec<u8>,
    close: impl Fn(&Surface, &[u8]) -> bool,
) -> Arc<oryxis_vnc::decode::Tally> {
    let tally = Arc::new(oryxis_vnc::decode::Tally::default());
    let mut config = config("");
    let mut encodings = encodings;
    encodings.push(oryxis_vnc::decode::CURSOR);
    config.encodings = Some(encodings.clone());
    config.tally = Some(Arc::clone(&tally));
    let mut running = start(port, config).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !running.surface.lock().map(|s| s.width() as usize == WIDTH && close(&s, &expected)).unwrap_or(false) {
        running.wake.store(false, std::sync::atomic::Ordering::Release);
        if tokio::time::timeout_at(deadline, running.events.recv()).await.is_err() {
            let error = running.surface.lock().map(|s| mean_error(&s, &expected)).unwrap_or(f64::NAN);
            panic!("through {encodings:?}: the picture did not come close (mean error {error:.2})");
        }
    }
    running.session.stop.stop();
    tally
}

/// Every pixel exactly as drawn.
fn exact(surface: &Surface, expected: &[u8]) -> bool {
    (0..HEIGHT).all(|y| {
        (0..WIDTH).all(|x| {
            let at = (y * WIDTH + x) * 4;
            surface.pixel(x as u16, y as u16) == [expected[at], expected[at + 1], expected[at + 2], 255]
        })
    })
}

/// The mean absolute difference per colour component.
/// [`mean_error`] over one quarter of the picture: (0, 0) the gradient,
/// (1, 0) the noise, (0, 1) the stripes, (1, 1) the flat field.
fn quarter_error(surface: &Surface, expected: &[u8], (qx, qy): (usize, usize)) -> f64 {
    let (w, h) = (WIDTH / 2, HEIGHT / 2);
    let mut total = 0u64;
    for y in qy * h..(qy + 1) * h {
        for x in qx * w..(qx + 1) * w {
            let at = (y * WIDTH + x) * 4;
            let got = surface.pixel(x as u16, y as u16);
            for c in 0..3 {
                total += u64::from(got[c].abs_diff(expected[at + c]));
            }
        }
    }
    total as f64 / (w * h * 3) as f64
}

fn mean_error(surface: &Surface, expected: &[u8]) -> f64 {
    let mut total = 0u64;
    for y in 0..HEIGHT.min(surface.height() as usize) {
        for x in 0..WIDTH.min(surface.width() as usize) {
            let at = (y * WIDTH + x) * 4;
            let got = surface.pixel(x as u16, y as u16);
            for c in 0..3 {
                total += u64::from(got[c].abs_diff(expected[at + c]));
            }
        }
    }
    total as f64 / (WIDTH * HEIGHT * 3) as f64
}

#[tokio::test]
#[ignore = "needs Xvnc: ORYXIS_VNC_XVNC"]
async fn tight_decodes_to_the_picture_exactly_and_through_jpeg_closely() {
    use oryxis_vnc::decode::{self, tight};
    let server = Server::start("tight", "None", None);
    server.draw_picture();
    // No JPEG quality named: lossless, so the picture comes back exact.
    let tally = picture_judged(server.port, vec![decode::TIGHT, decode::DESKTOP_SIZE], exact).await;
    for (name, kind) in [("palette", tight::PALETTE), ("copy", tight::COPY)] {
        assert!(tally.get(kind) > 0, "Xvnc sent no Tight {name} rectangle");
    }
    assert_eq!(tally.get(tight::JPEG), 0, "JPEG with no quality named");
    // A quality named: the photo-like parts come as JPEG, near the
    // picture (CHOSEN bound: a mean error of 8 out of 255 at quality 9).
    let tally = picture_judged(
        server.port,
        vec![decode::TIGHT, decode::DESKTOP_SIZE, decode::jpeg_quality(9)],
        |s, e| mean_error(s, e) < 8.0,
    )
    .await;
    assert!(tally.get(tight::JPEG) > 0, "Xvnc sent no JPEG rectangle");

    // A desktop of one colour comes as Tight's fill.
    server.paint_root("#3c78d8");
    let tally = picture_one_colour(server.port, vec![decode::TIGHT, decode::DESKTOP_SIZE], [0x3c, 0x78, 0xd8]).await;
    assert!(tally.get(tight::FILL) > 0, "Xvnc sent no Tight fill rectangle");
}

/// A desktop painted one colour, through these encodings: every pixel that
/// colour, and the tally of what was read.
async fn picture_one_colour(port: u16, encodings: Vec<i32>, rgb: [u8; 3]) -> Arc<oryxis_vnc::decode::Tally> {
    let tally = Arc::new(oryxis_vnc::decode::Tally::default());
    let mut config = config("");
    config.encodings = Some(encodings);
    config.tally = Some(Arc::clone(&tally));
    let mut running = start(port, config).unwrap();
    let want = [rgb[0], rgb[1], rgb[2], 255];
    running
        .until("the one colour", |s| {
            s.width() as usize == WIDTH
                && (0..HEIGHT as u16).step_by(5).all(|y| (0..WIDTH as u16).step_by(5).all(|x| s.pixel(x, y) == want))
        })
        .await;
    running.session.stop.stop();
    tally
}

/// A self-signed certificate for 127.0.0.1 made with `openssl`: the PEM
/// files Xvnc takes, and its SHA-256 as a pin compares it.
struct TestCertificate {
    dir: tempdir::Dir,
    sha256: String,
}

impl TestCertificate {
    fn new(tag: &str) -> Self {
        let dir = tempdir::Dir::new(&format!("cert-{tag}"));
        let status = Command::new("openssl")
            .args(["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=127.0.0.1"])
            .args(["-addext", "subjectAltName=IP:127.0.0.1"])
            .arg("-keyout")
            .arg(dir.0.join("key.pem"))
            .arg("-out")
            .arg(dir.0.join("cert.pem"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("openssl");
        assert!(status.success());
        let der = Command::new("openssl")
            .args(["x509", "-outform", "der", "-in"])
            .arg(dir.0.join("cert.pem"))
            .output()
            .unwrap()
            .stdout;
        let sha256 = oryxis_vnc::ServerCertificate::from_der(&der).sha256;
        Self { dir, sha256 }
    }

    fn args(&self) -> [String; 4] {
        [
            "-X509Cert".into(),
            self.dir.0.join("cert.pem").display().to_string(),
            "-X509Key".into(),
            self.dir.0.join("key.pem").display().to_string(),
        ]
    }
}

#[tokio::test]
#[ignore = "needs Xvnc: ORYXIS_VNC_XVNC"]
async fn vencrypt_checks_the_certificate_and_logs_in_inside_tls() {
    let cert = TestCertificate::new("x509");
    let args = cert.args();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let server = Server::start_with("x509none", "X509None", None, &args);
    server.paint_root("#00a0ff");
    // A certificate nobody vouches for: refused, carried for the question.
    let running = start(server.port, config("")).unwrap();
    match running.session.finished.await {
        Err(VncError::CertificateRefused(seen)) => assert_eq!(seen.sha256, cert.sha256),
        other => panic!("{other:?}"),
    }
    // Pinned: in.
    let pin = cert.sha256.clone();
    let mut running = start_checked(server.port, config(""), Arc::new(move |c| c.sha256 == pin)).unwrap();
    running.until("the desktop over TLS", |s| s.pixel(5, 5) == [0x00, 0xa0, 0xff, 0xff]).await;
    running.session.stop.stop();
    drop(server);

    // VNC Authentication inside the TLS.
    let server = Server::start_with("x509vnc", "X509Vnc", Some("s3cret"), &args);
    server.paint_root("#20c040");
    let pin = cert.sha256.clone();
    let mut running = start_checked(server.port, config("s3cret"), Arc::new(move |c| c.sha256 == pin)).unwrap();
    running.until("the desktop", |s| s.pixel(5, 5) == [0x20, 0xc0, 0x40, 0xff]).await;
    running.session.stop.stop();
    let pin = cert.sha256.clone();
    let running = start_checked(server.port, config("wrong"), Arc::new(move |c| c.sha256 == pin)).unwrap();
    assert!(matches!(running.session.finished.await, Err(VncError::AuthFailed(_))));
}

#[tokio::test]
#[ignore = "needs Xvnc: ORYXIS_VNC_XVNC"]
async fn anonymous_tls_carries_the_session_with_no_certificate() {
    // TigerVNC's own default: anonymous TLS (our TLS 1.2 client), VNC
    // Authentication inside it.
    let server = Server::start("anon-vnc", "TLSVnc,VncAuth", Some("s3cret"));
    server.paint_root("#ff8000");
    let mut running = start(server.port, config("s3cret")).unwrap();
    running.until("the desktop over anonymous TLS", |s| s.pixel(5, 5) == [0xff, 0x80, 0x00, 0xff]).await;
    server.paint_root("#103050");
    running.until("a repaint through it", |s| s.pixel(5, 5) == [0x10, 0x30, 0x50, 0xff]).await;
    running.session.stop.stop();
    let running = start(server.port, config("wrong")).unwrap();
    assert!(matches!(running.session.finished.await, Err(VncError::AuthFailed(_))));
    drop(server);
    // No login inside it.
    let server = Server::start("anon-none", "TLSNone", None);
    server.paint_root("#20c040");
    let mut running = start(server.port, config("")).unwrap();
    running.until("the desktop", |s| s.pixel(5, 5) == [0x20, 0xc0, 0x40, 0xff]).await;
    running.session.stop.stop();
    // A pinned endpoint (it spoke X509 before) never takes anonymous TLS.
    let mut pinned = config("");
    pinned.require_tls = true;
    let running = start(server.port, pinned).unwrap();
    assert!(matches!(running.session.finished.await, Err(VncError::TlsGone)));
}

/// TightVNC's own server (`ORYXIS_VNC_XTIGHTVNC`), the one that offers
/// the Tight security type; `ORYXIS_VNC_XFONTS` names a font path when the
/// system has none. It listens for X on TCP too (it has no abstract
/// socket), which is how `xsetroot` reaches it.
struct TightServer {
    _child: Reaped,
    port: u16,
    display: u16,
    _dir: tempdir::Dir,
}

impl TightServer {
    fn start(tag: &str, password: Option<&str>) -> Self {
        let dir = tempdir::Dir::new(tag);
        let port = free_port();
        let display = free_display();
        let mut command = Command::new(std::env::var_os("ORYXIS_VNC_XTIGHTVNC").expect("ORYXIS_VNC_XTIGHTVNC names Xtightvnc"));
        command
            .arg(format!(":{display}"))
            .args(["-rfbport", &port.to_string(), "-geometry", "640x480", "-depth", "24", "-localhost"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Some(fonts) = std::env::var_os("ORYXIS_VNC_XFONTS") {
            command.arg("-fp").arg(fonts);
        }
        if let Some(password) = password {
            let file = dir.0.join("passwd");
            let tool = std::env::var_os("ORYXIS_VNC_PASSWD").expect("ORYXIS_VNC_PASSWD names the password tool");
            let mut child = Command::new(tool).arg("-f").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            use std::io::Write as _;
            child.stdin.take().unwrap().write_all(format!("{password}\n").as_bytes()).unwrap();
            std::fs::write(&file, child.wait_with_output().unwrap().stdout).unwrap();
            command.arg("-rfbauth").arg(&file);
        }
        let child = Reaped(command.spawn().expect("Xtightvnc starts"));
        for _ in 0..100 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return Self { _child: child, port, display, _dir: dir };
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("Xtightvnc did not open its port");
    }

    fn paint_root(&self, colour: &str) {
        let status = Command::new("xsetroot")
            .args(["-display", &format!("127.0.0.1:{}", self.display), "-solid", colour])
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn draw_picture(&self) {
        draw_picture_on(&format!("127.0.0.1:{}", self.display));
    }
}

#[tokio::test]
#[ignore = "needs Xtightvnc: ORYXIS_VNC_XTIGHTVNC"]
async fn the_encodings_tightvnc_sends_decode_to_the_picture_as_drawn() {
    use oryxis_vnc::decode::{self, tight};
    let server = TightServer::start("tight-encodings", None);
    server.draw_picture();
    // zlibhex: no server here sends it (TigerVNC, libvncserver and
    // TightVNC 1.3 all leave it out); a unit test covers it.
    for (name, encoding) in [("CoRRE", decode::CORRE), ("Zlib", decode::ZLIB), ("Hextile", decode::HEXTILE)] {
        let read = picture_through(server.port, encoding).await;
        assert!(read > 0, "Xtightvnc sent no {name} rectangle: the decoder never ran");
    }
    // Its Tight, lossless at the top zlib level, on a desktop that is one
    // smooth gradient: the gradient filter.
    draw_gradient_on(&format!("127.0.0.1:{}", server.display));
    let tally = picture_judged_against(
        server.port,
        vec![decode::TIGHT, decode::DESKTOP_SIZE, decode::compression_level(9)],
        gradient(),
        exact,
    )
    .await;
    assert!(tally.get(tight::GRADIENT) > 0, "Xtightvnc sent no gradient-filtered rectangle");
}

#[tokio::test]
#[ignore = "needs Xtightvnc: ORYXIS_VNC_XTIGHTVNC"]
async fn the_tight_security_type_logs_in_with_and_without_a_password() {
    // With a password: VNC Authentication inside Tight's capabilities.
    let server = TightServer::start("tight-auth", Some("s3cret"));
    server.paint_root("#20c040");
    let mut tight = config("s3cret");
    tight.security = Some(vec![16]);
    let mut running = start(server.port, tight.clone()).unwrap();
    running.until("the desktop", |s| s.pixel(5, 5) == [0x20, 0xc0, 0x40, 0xff]).await;
    running.session.stop.stop();
    let mut wrong = tight.clone();
    wrong.password = Password::new("wrong");
    let running = start(server.port, wrong).unwrap();
    assert!(matches!(running.session.finished.await, Err(VncError::AuthFailed(_))));
    drop(server);
    // Without one: no authentication, and the capability lists after
    // ServerInit read past.
    let server = TightServer::start("tight-none", None);
    server.paint_root("#ff8000");
    let mut open = config("");
    open.security = Some(vec![16]);
    let mut running = start(server.port, open).unwrap();
    running.until("the desktop", |s| s.pixel(5, 5) == [0xff, 0x80, 0x00, 0xff]).await;
}

/// The X clipboard (the CLIPBOARD selection) of a display, through x11rb.
mod xclip {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use x11rb::connection::Connection as _;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{
        AtomEnum, ConnectionExt as _, CreateWindowAux, EventMask, PropMode, SELECTION_NOTIFY_EVENT, SelectionNotifyEvent,
        WindowClass,
    };
    use x11rb::wrapper::ConnectionExt as _;

    fn atom(conn: &impl x11rb::connection::Connection, name: &str) -> u32 {
        conn.intern_atom(false, name.as_bytes()).unwrap().reply().unwrap().atom
    }

    fn window(conn: &impl x11rb::connection::Connection) -> u32 {
        let root = conn.setup().roots[0].root;
        let window = conn.generate_id().unwrap();
        conn.create_window(0, window, root, 0, 0, 1, 1, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new())
            .unwrap();
        window
    }

    /// The clipboard's text as UTF-8, `None` when nobody holds it.
    pub fn read(display: &str) -> Option<String> {
        let conn = super::x_connect(display);
        let window = window(&conn);
        let (clipboard, utf8, property) = (atom(&conn, "CLIPBOARD"), atom(&conn, "UTF8_STRING"), atom(&conn, "ORYXIS_CLIP"));
        conn.convert_selection(window, clipboard, utf8, property, x11rb::CURRENT_TIME).unwrap();
        conn.flush().unwrap();
        for _ in 0..100 {
            if let Some(Event::SelectionNotify(notify)) = conn.poll_for_event().unwrap() {
                if notify.property == u32::from(AtomEnum::NONE) {
                    return None;
                }
                let value = conn.get_property(true, window, property, AtomEnum::ANY, 0, u32::MAX / 4).unwrap().reply().unwrap();
                return Some(String::from_utf8_lossy(&value.value).into_owned());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        None
    }

    /// Hold the clipboard with `text`, answering every request, until
    /// dropped.
    pub struct Owner(Arc<AtomicBool>, Option<std::thread::JoinHandle<()>>);

    impl Drop for Owner {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
            if let Some(thread) = self.1.take() {
                let _ = thread.join();
            }
        }
    }

    pub fn own(display: &str, text: &str) -> Owner {
        let conn = super::x_connect(display);
        let window = window(&conn);
        let (clipboard, utf8, targets) = (atom(&conn, "CLIPBOARD"), atom(&conn, "UTF8_STRING"), atom(&conn, "TARGETS"));
        conn.set_selection_owner(window, clipboard, x11rb::CURRENT_TIME).unwrap();
        conn.flush().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&stop);
        let text = text.to_owned();
        let thread = std::thread::spawn(move || {
            while !done.load(Ordering::Acquire) {
                let Some(event) = conn.poll_for_event().unwrap() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                let Event::SelectionRequest(request) = event else { continue };
                let property = if request.target == utf8 {
                    conn.change_property8(PropMode::REPLACE, request.requestor, request.property, utf8, text.as_bytes()).unwrap();
                    request.property
                } else if request.target == targets {
                    conn.change_property32(PropMode::REPLACE, request.requestor, request.property, AtomEnum::ATOM, &[targets, utf8])
                        .unwrap();
                    request.property
                } else {
                    u32::from(AtomEnum::NONE)
                };
                let notify = SelectionNotifyEvent {
                    response_type: SELECTION_NOTIFY_EVENT,
                    sequence: 0,
                    time: request.time,
                    requestor: request.requestor,
                    selection: request.selection,
                    target: request.target,
                    property,
                };
                conn.send_event(false, request.requestor, EventMask::NO_EVENT, notify).unwrap();
                conn.flush().unwrap();
            }
        });
        Owner(stop, Some(thread))
    }
}

#[tokio::test]
#[ignore = "needs Xvnc: ORYXIS_VNC_XVNC"]
async fn text_crosses_the_clipboard_both_ways_as_utf8() {
    let server = Server::start("clipboard", "None", None);
    let mut running = start(server.port, config("")).unwrap();
    running.until("the desktop", |s| s.width() == 640).await;
    // Give the server's clipboard capabilities time to arrive (they ride
    // the first update).
    tokio::time::sleep(Duration::from_millis(300)).await;
    // This side's text, outside Latin-1: the desktop's clipboard has it.
    let sent = "olá, мир ✓";
    running.session.input.send(DesktopInput::LocalClipboard(sent.into()));
    let mut seen = None;
    for _ in 0..50 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        seen = xclip::read(&server.display);
        if seen.as_deref() == Some(sent) {
            break;
        }
    }
    assert_eq!(seen.as_deref(), Some(sent));
    // The desktop's text comes back as an event.
    let theirs = "de volta: ação ✓";
    let _owner = xclip::own(&server.display, theirs);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match tokio::time::timeout_at(deadline, running.events.recv()).await {
            Ok(Some(DesktopEvent::RemoteClipboard(text))) if text == theirs => break,
            Ok(Some(_)) => running.wake.store(false, std::sync::atomic::Ordering::Release),
            other => panic!("the desktop's clipboard text did not arrive: {other:?}"),
        }
    }
}

#[tokio::test]
#[ignore = "needs Xvnc: ORYXIS_VNC_XVNC"]
async fn a_dead_key_composition_types_only_its_character_on_a_default_server() {
    // What the app sends on ABNT2 for ´ then a, to a default Xvnc (QEMU's
    // key event announced, the keysym mapped): á, and nothing for the dead
    // key's own scan code (which is [ on the server's US layout).
    let server = Server::start("deadkey", "None", None);
    let xev = server.xev();
    let mut running = start(server.port, config("")).unwrap();
    running.until("the desktop", |s| s.width() == 640).await;
    let input = &running.session.input;
    input.send(DesktopInput::MouseMove { x: 40, y: 40 });
    input.send(DesktopInput::MouseButton { button: oryxis_vnc::MouseButton::Left, pressed: true });
    input.send(DesktopInput::MouseButton { button: oryxis_vnc::MouseButton::Left, pressed: false });
    assert!(xev.saw("ButtonRelease event").await, "the click: {}", xev.printed());
    tokio::time::sleep(Duration::from_millis(300)).await;
    // A plain key first: Xvnc 1.13 installs a keysym its keymap lacks only
    // once its keyboard has seen a key (measured: a first key of á comes
    // as a key with no symbol).
    input.send(DesktopInput::KeyPressed { code: 0x39, extended: false, keysym: 0x20 });
    input.send(DesktopInput::KeyReleased { code: 0x39, extended: false, keysym: 0x20 });
    assert!(xev.saw("(keysym 0x20, space)").await, "space: {}", xev.printed());
    input.send(DesktopInput::KeyPressed { code: 0x1a, extended: false, keysym: 0 });
    input.send(DesktopInput::KeyReleased { code: 0x1a, extended: false, keysym: 0 });
    input.send(DesktopInput::KeyPressed { code: 0x1e, extended: false, keysym: 0xe1 });
    input.send(DesktopInput::KeyReleased { code: 0x1e, extended: false, keysym: 0x61 });
    assert!(xev.saw("(keysym 0xe1, aacute)").await, "á: {}", xev.printed());
    // ABNT2's own ç key (where US has ;): its character, not the position's.
    input.send(DesktopInput::KeyPressed { code: 0x27, extended: false, keysym: 0xe7 });
    input.send(DesktopInput::KeyReleased { code: 0x27, extended: false, keysym: 0xe7 });
    assert!(xev.saw("(keysym 0xe7, ccedilla)").await, "ç: {}", xev.printed());
    tokio::time::sleep(Duration::from_millis(300)).await;
    let printed = xev.printed();
    for wrong in ["bracketleft", "(keysym 0x61, a)", "semicolon"] {
        assert!(!printed.contains(wrong), "{wrong}: {printed}");
    }
}

#[tokio::test]
#[ignore = "needs Xvnc: ORYXIS_VNC_XVNC"]
async fn realvncs_rsa_aes_types_check_the_servers_key_and_log_in() {
    // Xvnc offers the types with no key and closes when one is chosen: it
    // gets one made with openssl.
    let keys = tempdir::Dir::new("ra2-key");
    let key_file = keys.0.join("rsa.pem");
    let made = Command::new("openssl").args(["genrsa", "-out"]).arg(&key_file).arg("2048").stderr(Stdio::null()).status().unwrap();
    assert!(made.success());
    let key_arg = key_file.display().to_string();
    for (name, number) in [("RA2", 5u8), ("RA2ne", 6), ("RA2_256", 129), ("RA2ne_256", 130)] {
        let server = Server::start_with(&format!("ra2-{number}"), name, Some("s3cret"), &["-RSAKey", &key_arg]);
        server.paint_root("#20c040");
        // An unknown key: refused, carried for the question, nothing sent.
        let running = start(server.port, config("s3cret")).unwrap();
        let key = match running.session.finished.await {
            Err(VncError::CertificateRefused(seen)) => seen.sha256,
            other => panic!("{name}: {other:?}"),
        };
        // Pinned: in, the picture through the (encrypted) session.
        let pin = key.clone();
        let mut running = start_checked(server.port, config("s3cret"), Arc::new(move |c| c.sha256 == pin)).unwrap();
        running.until(name, |s| s.pixel(5, 5) == [0x20, 0xc0, 0x40, 0xff]).await;
        server.paint_root("#ff8000");
        running.until("a repaint", |s| s.pixel(5, 5) == [0xff, 0x80, 0x00, 0xff]).await;
        running.session.stop.stop();
        // A wrong password: refused.
        let pin = key.clone();
        let running = start_checked(server.port, config("wrong"), Arc::new(move |c| c.sha256 == pin)).unwrap();
        assert!(matches!(running.session.finished.await, Err(VncError::AuthFailed(_))), "{name}");
    }
}

/// The lock keys `xset q` reports on `display`: Caps, Num, Scroll.
fn x_locks(display: &str) -> (bool, bool, bool) {
    let out = Command::new("xset").args(["-display", display, "q"]).output().expect("xset runs");
    let text = String::from_utf8_lossy(&out.stdout);
    let on = |name: &str| {
        text.split(name).nth(1).is_some_and(|rest| rest.trim_start_matches([':', ' ']).starts_with("on"))
    };
    (on("Caps Lock"), on("Num Lock"), on("Scroll Lock"))
}

#[tokio::test]
#[ignore = "needs Xvnc: ORYXIS_VNC_XVNC"]
async fn xvnc_sends_its_pointer_with_alpha_and_its_lock_keys_follow_this_machine() {
    use oryxis_vnc::decode;
    use oryxis_vnc::PointerShape;
    let server = Server::start("pointer-locks", "None", None);
    let tally = Arc::new(decode::Tally::default());
    let mut announced = config("");
    announced.tally = Some(Arc::clone(&tally));
    let mut running = start(server.port, announced).unwrap();
    running.until("the desktop", |s| s.width() == 640).await;
    // A cursor change makes it send the shape (a themed arrow, with a
    // soft shadow: partly transparent pixels).
    let status = Command::new("xsetroot").args(["-display", &server.display, "-cursor_name", "left_ptr"]).status().unwrap();
    assert!(status.success());
    running.session.input.send(DesktopInput::MouseMove { x: 100, y: 100 });
    running.until("the pointer as a bitmap", |s| matches!(s.pointer(), PointerShape::Bitmap(_))).await;
    assert!(tally.get(decode::CURSOR_WITH_ALPHA) > 0, "Xvnc sent its pointer another way");
    // Opaque, clear and partly transparent pixels, the colour of each
    // made straight (no channel above what its alpha allows once
    // premultiplied again).
    let PointerShape::Bitmap(pointer) = running.surface.lock().unwrap().pointer().clone() else { unreachable!() };
    let alphas: Vec<u8> = pointer.rgba.as_chunks::<4>().0.iter().map(|p| p[3]).collect();
    assert!(alphas.contains(&0) && alphas.contains(&255) && alphas.iter().any(|a| (1..255).contains(a)), "{alphas:?}");
    assert!(pointer.rgba.as_chunks::<4>().0.iter().any(|p| (1..128).contains(&p[3]) && p[0] > p[3]), "no colour was made straight");

    // The server said its locks (all off); this machine has Caps Lock on.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tally.get(decode::QEMU_LED_STATE) + tally.get(decode::VMWARE_LED_STATE) == 0 {
        assert!(tokio::time::Instant::now() < deadline, "Xvnc never said its lock keys");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(x_locks(&server.display), (false, false, false));
    running.session.input.send(DesktopInput::SyncLocks { caps: true, num: false, scroll: false });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while x_locks(&server.display) != (true, false, false) {
        assert!(tokio::time::Instant::now() < deadline, "Caps Lock did not follow: {:?}", x_locks(&server.display));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // In step now: the same sync toggles nothing.
    running.session.input.send(DesktopInput::SyncLocks { caps: true, num: false, scroll: false });
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(x_locks(&server.display), (true, false, false));
    running.session.stop.stop();
}

#[tokio::test]
#[ignore = "needs Xtightvnc: ORYXIS_VNC_XTIGHTVNC"]
async fn tightvnc_sends_its_pointer_as_an_x_cursor() {
    use oryxis_vnc::decode;
    use oryxis_vnc::PointerShape;
    let server = TightServer::start("x-cursor", None);
    let tally = Arc::new(decode::Tally::default());
    let mut announced = config("");
    announced.encodings = Some(vec![decode::RAW, decode::X_CURSOR, decode::DESKTOP_SIZE]);
    announced.tally = Some(Arc::clone(&tally));
    let mut running = start(server.port, announced).unwrap();
    running.until("the desktop", |s| s.width() == 640).await;
    // A cursor change makes it send the shape.
    let status = Command::new("xsetroot")
        .args(["-display", &format!("127.0.0.1:{}", server.display), "-cursor_name", "left_ptr"])
        .status()
        .unwrap();
    assert!(status.success());
    running.session.input.send(DesktopInput::MouseMove { x: 100, y: 100 });
    running.until("the pointer as a bitmap", |s| matches!(s.pointer(), PointerShape::Bitmap(_))).await;
    assert!(tally.get(decode::X_CURSOR) > 0);
    running.session.stop.stop();
}

/// QEMU (`ORYXIS_VNC_QEMU`, extra BIOS folders in `ORYXIS_VNC_QEMU_BIOS`,
/// colon-separated) running no guest past its BIOS, its VNC server on a
/// free port with a silent audio backend for the VNC stream.
struct Qemu {
    _child: Reaped,
    port: u16,
}

impl Qemu {
    fn start() -> Self {
        Self::start_with(&[], &[], ",audiodev=snd0")
    }

    /// QEMU with more arguments, more environment, and more VNC options.
    fn start_with(args: &[&str], env: &[(&str, &std::ffi::OsStr)], vnc_options: &str) -> Self {
        let port = free_port();
        let mut command = Command::new(std::env::var_os("ORYXIS_VNC_QEMU").expect("ORYXIS_VNC_QEMU names qemu-system-x86_64"));
        if let Some(bios) = std::env::var_os("ORYXIS_VNC_QEMU_BIOS") {
            for dir in std::env::split_paths(&bios) {
                command.arg("-L").arg(dir);
            }
        }
        command
            .args(["-nodefaults", "-vga", "std", "-m", "64", "-accel", "tcg", "-audiodev", "none,id=snd0"])
            .args(args)
            .envs(env.iter().copied())
            .arg("-vnc")
            .arg(format!("127.0.0.1:{}{vnc_options}", port - 5900))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = Reaped(command.spawn().expect("QEMU starts"));
        for _ in 0..100 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return Self { _child: child, port };
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("QEMU did not open its VNC port");
    }
}

#[tokio::test]
#[ignore = "needs QEMU: ORYXIS_VNC_QEMU"]
async fn qemu_takes_the_sound_stream_asked_in_the_players_format() {
    use oryxis_vnc::decode;
    let server = Qemu::start();
    let tally = Arc::new(decode::Tally::default());
    let tap = Arc::new(Mutex::new(Vec::new()));
    let mut asked = config("");
    asked.tally = Some(Arc::clone(&tally));
    asked.audio_tap = Some(Arc::clone(&tap));
    let mut running = start(server.port, asked).unwrap();
    running.until("the desktop", |s| s.width() > 0 && s.width() != 1).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tally.get(decode::QEMU_AUDIO) == 0 {
        assert!(tokio::time::Instant::now() < deadline, "QEMU never said it streams sound: {tally:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // Its lock keys and its keyboard by scan code came with it.
    assert!(tally.get(decode::QEMU_LED_STATE) > 0 && tally.get(decode::QEMU_EXTENDED_KEY) > 0, "{tally:?}");
    // The format and the start were taken: the session goes on.
    tokio::time::sleep(Duration::from_secs(1)).await;
    running.session.input.send(DesktopInput::MouseMove { x: 10, y: 10 });
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(50), &mut running.session.finished).await.is_err(),
        "the session ended after the sound was asked for"
    );
    running.session.stop.stop();
}

/// The lines of QEMU's trace log that name `event` so far.
fn trace_lines(log: &std::path::Path, event: &str) -> Vec<String> {
    std::fs::read_to_string(log).unwrap_or_default().lines().filter(|l| l.contains(event)).map(str::to_owned).collect()
}

#[tokio::test]
#[ignore = "needs QEMU: ORYXIS_VNC_QEMU"]
async fn a_machine_with_a_relative_mouse_gets_the_motion() {
    // A PC with no tablet has only its PS/2 mouse: QEMU says the pointer is
    // relative and reads a PointerEvent as motion from 0x7FFF.
    let dir = tempdir::Dir::new("qemu-rel");
    let log = dir.0.join("trace.log");
    let log_arg = log.to_str().unwrap().to_owned();
    let server = Qemu::start_with(&["-trace", "input_event_rel", "-D", &log_arg], &[], ",audiodev=snd0");
    let mut running = start(server.port, config("")).unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let event = tokio::time::timeout_at(deadline, running.events.recv()).await.expect("QEMU said nothing of its pointer");
        if matches!(event, Some(DesktopEvent::RelativePointer(true))) {
            break;
        }
    }
    // A position would be a jump to it: never sent.
    running.session.input.send(DesktopInput::MouseMove { x: 300, y: 200 });
    running.session.input.send(DesktopInput::MouseMotion { dx: 7, dy: -4 });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        let lines = trace_lines(&log, "input_event_rel");
        if lines.len() >= 2 {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "QEMU took no motion: {lines:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    let lines = trace_lines(&log, "input_event_rel");
    assert_eq!(lines.len(), 2, "one motion, and nothing for the position: {lines:?}");
    assert!(lines[0].ends_with("axis x, value 7") && lines[1].ends_with("axis y, value -4"), "{lines:?}");
    // A button moves nothing.
    running.session.input.send(DesktopInput::MouseButton { button: oryxis_desktop::MouseButton::Left, pressed: true });
    running.session.input.send(DesktopInput::MouseButton { button: oryxis_desktop::MouseButton::Left, pressed: false });
    tokio::time::sleep(Duration::from_millis(500)).await;
    let lines = trace_lines(&log, "input_event_rel");
    assert!(lines[2..].iter().all(|l| l.ends_with("value 0")), "a button moved the mouse: {lines:?}");
    running.session.stop.stop();
}

#[tokio::test]
#[ignore = "needs QEMU and Cyrus SASL: ORYXIS_VNC_QEMU, ORYXIS_VNC_SASLPASSWD"]
async fn qemu_logs_in_with_scram_inside_x509_tls() {
    use std::io::Write as _;
    // A SASL user database and QEMU's SASL configuration, SCRAM only.
    let dir = tempdir::Dir::new("sasl");
    let db = dir.0.join("passwd.db");
    // The realm QEMU's SASL server looks the user up in is this machine's
    // name, short or fully qualified depending on how its resolver answers,
    // and possibly lowered: the user goes in each spelling.
    let name = |args: &[&str]| String::from_utf8(Command::new("hostname").args(args).output().unwrap().stdout).unwrap().trim().to_owned();
    let mut realms = vec![name(&[]), name(&["-f"])];
    realms.extend(realms.clone().iter().map(|r| r.to_lowercase()));
    realms.dedup();
    for realm in realms {
        let mut make = Command::new(std::env::var_os("ORYXIS_VNC_SASLPASSWD").expect("ORYXIS_VNC_SASLPASSWD names saslpasswd2"))
            .args(["-p", "-a", "qemu", "-u", &realm, "-c", "-f"])
            .arg(&db)
            .arg("ana")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        make.stdin.take().unwrap().write_all(b"s3cret").unwrap();
        assert!(make.wait().unwrap().success());
    }
    std::fs::write(dir.0.join("qemu.conf"), format!("mech_list: scram-sha-256 scram-sha-1\nauxprop_plugin: sasldb\nsasldb_path: {}\n", db.display())).unwrap();
    // QEMU takes SCRAM (no SASL security layer) only inside X509 TLS: with
    // anonymous TLS it asks a strength factor of 56 and lists nothing.
    let creds = tempdir::Dir::new("qemu-creds");
    let pin_of_server = qemu_x509_creds(&creds.0);
    let object = format!("tls-creds-x509,id=tls0,endpoint=server,verify-peer=off,dir={}", creds.0.display());
    let server = Qemu::start_with(&["-object", &object], &[("SASL_CONF_PATH", dir.0.as_os_str())], ",tls-creds=tls0,sasl=on");
    let check: oryxis_vnc::CertificateCheck = Arc::new(move |c| c.sha256 == pin_of_server);
    // The right password: in.
    let mut login = config("s3cret");
    login.username = "ana".into();
    let mut running = start_checked(server.port, login, Arc::clone(&check)).unwrap();
    running.until("the desktop", |s| s.width() > 1).await;
    running.session.stop.stop();
    // A wrong one: refused, never dialled again.
    let mut wrong = config("nope");
    wrong.username = "ana".into();
    let running = start_checked(server.port, wrong, check).unwrap();
    match running.session.finished.await {
        Err(VncError::AuthFailed(_)) => {}
        other => panic!("a wrong password ended as {other:?}"),
    }
}

/// The folder QEMU's `tls-creds-x509` reads: a CA (`ca-cert.pem`) and a
/// server certificate it signed (`server-cert.pem`, not a CA, for server
/// authentication) with its key; QEMU refuses a self-signed server
/// certificate that says it is a CA. The server certificate's SHA-256.
fn qemu_x509_creds(dir: &std::path::Path) -> String {
    let openssl = |args: &[&str]| {
        let status = Command::new("openssl").args(args).current_dir(dir).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
        assert!(status.success(), "openssl {args:?}");
    };
    openssl(&["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", "/CN=Test CA", "-keyout", "ca-key.pem", "-out", "ca-cert.pem"]);
    openssl(&["req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=127.0.0.1", "-keyout", "server-key.pem", "-out", "server.csr"]);
    std::fs::write(
        dir.join("server.ext"),
        "basicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\nsubjectAltName=IP:127.0.0.1\n",
    )
    .unwrap();
    openssl(&[
        "x509", "-req", "-in", "server.csr", "-CA", "ca-cert.pem", "-CAkey", "ca-key.pem", "-CAcreateserial", "-days", "2",
        "-extfile", "server.ext", "-out", "server-cert.pem",
    ]);
    let der = Command::new("openssl").args(["x509", "-outform", "der", "-in"]).arg(dir.join("server-cert.pem")).output().unwrap().stdout;
    oryxis_vnc::ServerCertificate::from_der(&der).sha256
}

#[tokio::test]
#[ignore = "needs QEMU: ORYXIS_VNC_QEMU"]
async fn qemus_anonymous_tls_is_finite_field_dh() {
    // QEMU's anonymous TLS (GnuTLS "+ANON-DH") takes no ECDH: the session
    // comes up over TLS_DH_anon (VeNCrypt TLSNone, no password).
    let server = Qemu::start_with(&["-object", "tls-creds-anon,id=tls0,endpoint=server"], &[], ",tls-creds=tls0");
    let mut running = start(server.port, config("")).unwrap();
    running.until("the desktop", |s| s.width() > 1).await;
    running.session.stop.stop();
}

#[tokio::test]
#[ignore = "needs Xvnc: ORYXIS_VNC_XVNC"]
async fn a_server_can_send_the_session_to_another() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let target = Server::start("redirect-target", "None", None);
    target.paint_root("#00a0ff");
    // A server that takes the client in and sends it to the Xvnc.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let target_port = target.port;
    tokio::spawn(async move {
        let (mut client, _) = listener.accept().await.unwrap();
        client.write_all(b"RFB 003.008\n").await.unwrap();
        let mut banner = [0u8; 12];
        client.read_exact(&mut banner).await.unwrap();
        client.write_all(&[1, 1]).await.unwrap();
        assert_eq!(client.read_u8().await.unwrap(), 1);
        client.write_all(&0u32.to_be_bytes()).await.unwrap();
        client.read_u8().await.unwrap();
        let mut init = vec![0, 8, 0, 8];
        init.extend_from_slice(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
        init.extend_from_slice(&0u32.to_be_bytes());
        client.write_all(&init).await.unwrap();
        // The redirect: a zero rectangle, the port, the host, no subject.
        let mut update = vec![0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0];
        update.extend_from_slice(&oryxis_vnc::decode::CLIENT_REDIRECT.to_be_bytes());
        update.extend_from_slice(&target_port.to_be_bytes());
        update.extend_from_slice(&9u32.to_be_bytes());
        update.extend_from_slice(b"127.0.0.1");
        update.extend_from_slice(&0u32.to_be_bytes());
        client.write_all(&update).await.unwrap();
        // Hold the connection until the client leaves.
        let mut sink = Vec::new();
        let _ = client.read_to_end(&mut sink).await;
    });
    let mut running = start(port, config("")).unwrap();
    running.until("the redirect target's desktop", |s| s.width() == 640 && s.pixel(10, 10) == [0x00, 0xa0, 0xff, 0xff]).await;
    running.session.stop.stop();
}

/// A local folder as libvncserver's UltraVNC file transfer serves it: its
/// tree is the drive `C:` (the one path model: `/C:/tmp/x`).
fn ultra_path(path: &std::path::Path) -> String {
    format!("/C:{}", path.display())
}

#[tokio::test]
#[ignore = "needs x11vnc and Xvfb: ORYXIS_VNC_X11VNC, ORYXIS_VNC_XVFB"]
async fn ultravnc_file_transfer_lists_downloads_uploads_and_manages_files() {
    use oryxis_vnc::{FileError, FileProtocol};
    let dir = tempdir::Dir::new("ultra-ft");
    std::fs::write(dir.0.join("hello.txt"), b"hello, file transfer").unwrap();
    std::fs::create_dir(dir.0.join("sub")).unwrap();
    // Larger than a packet, half of it compressible (libvncserver zips a
    // packet only when that makes it smaller).
    let mut big = vec![0u8; 300_000];
    let mut seed = 0x1234_5678_u32;
    for b in big.iter_mut().take(150_000) {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        *b = seed as u8;
    }
    std::fs::write(dir.0.join("big.bin"), &big).unwrap();

    let server = X11vnc::start_with(&["-ultrafilexfer"]);
    let mut running = start(server.port, config("")).unwrap();
    running.until("the desktop", |s| s.width() == 640).await;
    let files = running.session.files.clone();
    assert_eq!(files.protocol(), Some(FileProtocol::UltraLibvnc));

    // `/` lists the drives; libvncserver has one.
    let top = files.list("/").await.unwrap();
    assert_eq!(top.entries.iter().map(|e| (e.name.as_str(), e.is_dir)).collect::<Vec<_>>(), [("C:", true)]);
    let here = ultra_path(&dir.0);
    let listing = files.list(&here).await.unwrap();
    assert_eq!(listing.path, here);
    let mut names: Vec<_> = listing.entries.iter().map(|e| (e.name.as_str(), e.is_dir, e.size)).collect();
    names.sort();
    assert_eq!(names, [("big.bin", false, 300_000), ("hello.txt", false, 20), ("sub", true, 4096)]);
    let modified = listing.entries.iter().find(|e| e.name == "hello.txt").unwrap().modified.unwrap();
    assert!(modified.elapsed().unwrap() < Duration::from_secs(600), "{modified:?}");

    for (name, want) in [("hello.txt", &b"hello, file transfer"[..]), ("big.bin", &big[..])] {
        let download = files.download(&format!("{here}/{name}")).await.unwrap();
        assert_eq!(download.size, Some(want.len() as u64));
        assert_eq!(download_all(download).await.unwrap().0, want, "{name}");
    }
    match files.download(&format!("{here}/missing")).await {
        Err(FileError::Refused(_)) => {}
        other => panic!("{:?}", other.map(|d| d.size)),
    }

    // Up: in more than one packet, then closed there (no answer comes:
    // the file is waited for).
    let sent: Vec<u8> = (0..50_000u32).map(|i| (i * 7) as u8).collect();
    let mut upload = files.upload(&format!("{here}/up.bin"), sent.len() as u64, None).await.unwrap();
    for part in sent.chunks(20_000) {
        upload.send(part.to_vec()).await.unwrap();
    }
    upload.finish().await.unwrap();
    let arrived = (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(50));
        std::fs::read(dir.0.join("up.bin")).is_ok_and(|b| b == sent)
    });
    assert!(arrived, "the upload did not arrive whole");

    files.create_dir(&format!("{here}/made")).await.unwrap();
    assert!(dir.0.join("made").is_dir());
    files.rename(&format!("{here}/up.bin"), &format!("{here}/moved.bin")).await.unwrap();
    assert!(dir.0.join("moved.bin").is_file() && !dir.0.join("up.bin").exists());
    files.delete(&format!("{here}/moved.bin")).await.unwrap();
    // A folder with something in it is not emptied from here (a link to a
    // folder looks the same); an empty one goes.
    std::fs::write(dir.0.join("made/inner"), b"x").unwrap();
    assert_eq!(files.delete_tree(&format!("{here}/made")).await, Err(FileError::FolderNotEmpty));
    assert!(dir.0.join("made/inner").is_file());
    std::fs::remove_file(dir.0.join("made/inner")).unwrap();
    files.delete_tree(&format!("{here}/made")).await.unwrap();
    assert!(!dir.0.join("moved.bin").exists() && !dir.0.join("made").exists());
    // A folder that is not there cannot be read; a path off the drive is
    // never sent (libvncserver would read it under its home).
    assert!(matches!(files.list(&format!("{here}/nowhere")).await, Err(FileError::Refused(_))));
    assert_eq!(files.list("/home").await.map(|l| l.path), Err(FileError::NotInTree));
    // Nothing is written onto a drive itself.
    assert_eq!(files.create_dir("/C:").await, Err(FileError::NotInTree));

    // The desktop went on all along.
    assert!(futures_not_done(&mut running.session.finished).await);
    running.session.stop.stop();
}

/// Whether a session has not ended (polled once).
async fn futures_not_done(
    finished: &mut std::pin::Pin<Box<dyn std::future::Future<Output = Result<oryxis_vnc::SessionEnd, VncError>> + Send>>,
) -> bool {
    tokio::time::timeout(Duration::from_millis(100), finished.as_mut()).await.is_err()
}

/// A download's bytes and its end's time.
async fn download_all(mut download: oryxis_vnc::Download) -> Result<(Vec<u8>, Option<std::time::SystemTime>), oryxis_vnc::FileError> {
    let mut got = Vec::new();
    loop {
        match download.chunks.recv().await.expect("the download ends with its end")? {
            oryxis_vnc::Chunk::Data(chunk) => got.extend_from_slice(&chunk),
            oryxis_vnc::Chunk::End { modified } => return Ok((got, modified)),
        }
    }
}

/// A libvncserver server with TightVNC 1.x's file transfer on
/// (`ORYXIS_VNC_TIGHTFT`: a few lines of C over libvncserver; Ubuntu's
/// x11vnc is built without it), its root a folder of its own.
struct TightFt {
    _server: Reaped,
    port: u16,
    root: tempdir::Dir,
}

impl TightFt {
    fn start(password: Option<&str>) -> Self {
        let root = tempdir::Dir::new("tight-ft");
        let port = free_port();
        let mut command = Command::new(std::env::var_os("ORYXIS_VNC_TIGHTFT").expect("ORYXIS_VNC_TIGHTFT names the server"));
        command.args(["-rfbport", &port.to_string(), "-ftproot"]).arg(&root.0);
        if let Some(password) = password {
            command.args(["-passwd", password]);
        }
        let server = Reaped(command.stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("the server starts"));
        for _ in 0..200 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return Self { _server: server, port, root };
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the TightVNC file transfer server did not open its port");
    }
}

#[tokio::test]
#[ignore = "needs the TightVNC file transfer server: ORYXIS_VNC_TIGHTFT"]
async fn tightvnc_file_transfer_lists_downloads_uploads_and_makes_folders() {
    use oryxis_vnc::{FileError, FileProtocol};
    for password in [None, Some("s3cret")] {
        let server = TightFt::start(password);
        let root = &server.root.0;
        std::fs::write(root.join("hello.txt"), b"hello, tight").unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        let big: Vec<u8> = (0..100_000u32).map(|i| (i * 31 + i / 7) as u8).collect();
        std::fs::write(root.join("sub/big.bin"), &big).unwrap();

        // Chosen through the Tight type (it wraps None and VNC
        // Authentication), whose capabilities announce the transfer.
        let mut running = start(server.port, config(password.unwrap_or(""))).unwrap();
        running.until("the desktop", |s| s.width() == 64).await;
        let files = running.session.files.clone();
        // libvncserver says who it is in its first update.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while files.protocol() != Some(FileProtocol::TightUnix) {
            assert!(std::time::Instant::now() < deadline, "{:?}", files.protocol());
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let listing = files.list("/").await.unwrap();
        let mut names: Vec<_> = listing.entries.iter().map(|e| (e.name.as_str(), e.is_dir, e.size)).collect();
        names.sort();
        assert_eq!(names, [("hello.txt", false, 12), ("sub", true, 0)]);
        assert!(listing.entries.iter().find(|e| e.name == "hello.txt").unwrap().modified.is_some());

        let (bytes, modified) = download_all(files.download("/sub/big.bin").await.unwrap()).await.unwrap();
        assert_eq!(bytes, big);
        assert!(modified.unwrap().elapsed().unwrap() < Duration::from_secs(600));
        let (bytes, _) = download_all(files.download("/hello.txt").await.unwrap()).await.unwrap();
        assert_eq!(bytes, b"hello, tight");
        // A failure carries libvncserver's extra byte: the session reads on.
        match download_all(files.download("/missing").await.unwrap()).await {
            Err(FileError::Refused(_)) => {}
            other => panic!("{other:?}"),
        }

        let sent: Vec<u8> = (0..30_000u32).map(|i| (i * 13) as u8).collect();
        let mut upload = files.upload("/sub/up.bin", sent.len() as u64, None).await.unwrap();
        upload.send(sent.clone()).await.unwrap();
        upload.finish().await.unwrap();
        let arrived = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(50));
            std::fs::read(root.join("sub/up.bin")).is_ok_and(|b| b == sent)
        });
        assert!(arrived, "the upload did not arrive whole");

        files.create_dir("/sub/made").await.unwrap();
        assert!(root.join("sub/made").is_dir());
        assert_eq!(files.delete("/sub/up.bin").await, Err(FileError::Unsupported));
        assert!(matches!(files.list("/nowhere").await, Err(FileError::Refused(_))));
        assert!(futures_not_done(&mut running.session.finished).await);
        running.session.stop.stop();
    }
}
