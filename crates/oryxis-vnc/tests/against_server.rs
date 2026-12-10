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

/// A display number nobody holds (no lock file).
fn free_display() -> u16 {
    (40..400)
        .find(|n| !std::path::Path::new(&format!("/tmp/.X{n}-lock")).exists())
        .expect("a free X display")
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

    /// Paint the root window one colour.
    fn paint_root(&self, colour: &str) {
        let status = Command::new("xsetroot").args(["-display", &self.display, "-solid", colour]).status().unwrap();
        assert!(status.success());
    }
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
        password: Password::new(password),
        shared: true,
        clipboard: true,
        reconnect: ReconnectPolicy::default(),
        encodings: None,
    }
}

struct Running {
    session: oryxis_vnc::VncSession,
    events: tokio::sync::mpsc::UnboundedReceiver<DesktopEvent>,
    surface: Arc<Mutex<Surface>>,
    wake: Arc<AtomicBool>,
}

fn start(port: u16, config: VncConfig) -> Result<Running, VncError> {
    let surface = Arc::new(Mutex::new(Surface::new(1, 1)));
    let wake = Arc::new(AtomicBool::new(false));
    let (events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let session = oryxis_vnc::start(
        move || async move {
            let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
            Ok::<_, std::io::Error>((stream, SocketAddr::from(([127, 0, 0, 1], 0))))
        },
        config,
        Arc::new(|_| false),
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
