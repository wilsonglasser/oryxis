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
        let dir = tempdir::Dir::new(tag);
        let port = free_port();
        let display = format!(":{}", free_display());
        let mut command = Command::new(xvnc());
        command
            .arg(&display)
            .args(["-rfbport", &port.to_string(), "-SecurityTypes", security])
            .args(["-geometry", "640x480", "-depth", "24", "-localhost", "-nolisten", "tcp"])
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

    /// Paint the root window one colour.
    fn paint_root(&self, colour: &str) {
        let status = Command::new("xsetroot").args(["-display", &self.display, "-solid", colour]).status().unwrap();
        assert!(status.success());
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
