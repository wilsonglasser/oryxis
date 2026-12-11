//! The Apple profile (macOS Screen Sharing's 3.889) against Remora's
//! loopback peer (`ard_peer.py`: an SRP server, the record layer and the
//! MVS frames written a second time, in Python, from the wire description;
//! https://github.com/sadiksaifi/remora, `Packages/RemoraKit/Tests/...`).
//! The peer runs on macOS as published (CommonCrypto); a copy whose AES is
//! `cryptography`'s runs here, named by `ORYXIS_VNC_APPLE_PEER`. Each case
//! is one of the peer's outcomes; its JSON report says what it saw. The
//! peer is not in this repository (it is Remora's), so without the
//! variable every case says so and passes.

use std::io::{BufRead as _, BufReader};
use std::net::SocketAddr;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use oryxis_vnc::{DesktopEvent, DesktopInput, MouseButton, Password, ReconnectPolicy, Surface, VncConfig, VncError};
use serde_json::Value;

/// One peer, serving one outcome.
struct Peer {
    child: Child,
    port: u16,
    lines: std::sync::mpsc::Receiver<String>,
}

/// The peer's path, or a note that the case did not run.
fn peer_path() -> Option<String> {
    let path = std::env::var("ORYXIS_VNC_APPLE_PEER").ok();
    if path.is_none() {
        eprintln!("ORYXIS_VNC_APPLE_PEER is not set: the Apple profile's peer cases did not run");
    }
    path
}

impl Peer {
    fn start(offers: &str, outcome: &str) -> Self {
        let script = std::env::var("ORYXIS_VNC_APPLE_PEER").expect("ORYXIS_VNC_APPLE_PEER names the peer");
        let mut child = Command::new("python3")
            .args(["-I", "-u", &script, offers, outcome])
            .stdout(Stdio::piped())
            .spawn()
            .expect("python3 runs the peer");
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                let _ = tx.send(line);
            }
        });
        let hello: Value = serde_json::from_str(&lines.recv_timeout(Duration::from_secs(10)).unwrap()).unwrap();
        let port = hello["loopback_port"].as_u64().unwrap() as u16;
        Self { child, port, lines }
    }

    /// The peer's report, once it is done.
    fn report(mut self) -> Value {
        let line = self.lines.recv_timeout(Duration::from_secs(30)).expect("the peer reports");
        let _ = self.child.wait();
        serde_json::from_str(&line).unwrap()
    }
}

fn config(user: &str, password: &str) -> VncConfig {
    VncConfig {
        server_name: "127.0.0.1".into(),
        username: user.into(),
        xvp_target: String::new(),
        password: Password::new(password),
        shared: true,
        apple_profile: true,
        clipboard: true,
        // A session up that loses its peer ends: the peer serves once.
        reconnect: ReconnectPolicy { attempts: 0, attempt_timeout: Duration::from_secs(20), ..ReconnectPolicy::default() },
        encodings: None,
        security: None,
        require_tls: false,
        openh264_library: None,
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
}

fn start(port: u16, config: VncConfig) -> Running {
    let surface = Arc::new(Mutex::new(Surface::new(1, 1)));
    let (events_tx, events) = tokio::sync::mpsc::unbounded_channel();
    let session = oryxis_vnc::start(
        move |_| async move {
            let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
            Ok::<_, std::io::Error>((stream, SocketAddr::from(([127, 0, 0, 1], port))))
        },
        config,
        Arc::new(|_| false),
        Arc::clone(&surface),
        events_tx,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    Running { session, events, surface }
}

impl Running {
    /// The next event (at most 15 s), `None` when the session ended.
    async fn next(&mut self) -> Option<DesktopEvent> {
        tokio::time::timeout(Duration::from_secs(15), self.events.recv()).await.expect("an event in time")
    }

    /// Wait for an event `wanted` picks out.
    async fn until<T>(&mut self, what: &str, wanted: impl Fn(&DesktopEvent) -> Option<T>) -> T {
        loop {
            match self.next().await {
                Some(event) => {
                    if let Some(found) = wanted(&event) {
                        return found;
                    }
                }
                None => panic!("the session ended waiting for {what}: {:?}", (&mut self.session.finished).await),
            }
        }
    }

    async fn end(self) -> Result<oryxis_vnc::SessionEnd, VncError> {
        tokio::time::timeout(Duration::from_secs(30), self.session.finished).await.expect("the session ends")
    }
}

fn clean(report: &Value) {
    assert!(report.get("error_class").is_none(), "the peer failed: {report}");
}

fn logged_in(report: &Value) {
    clean(report);
    assert_eq!(report["credentials_valid"], true, "{report}");
    assert_eq!(report["selected_security_id"], 36, "{report}");
    assert_eq!(report["version_889"], true, "{report}");
    assert_eq!(report["client_init"], 0x81, "{report}");
}

const USER: &str = "fixture-user";
const PASSWORD: &str = "fixture-password";

#[tokio::test]
#[ignore = "needs the Apple peer: ORYXIS_VNC_APPLE_PEER"]
async fn a_mac_session_logs_in_by_srp_draws_mvs_and_takes_input() {
    if peer_path().is_none() {
        return;
    }
    let peer = Peer::start("apple-mixed", "apple-input");
    let mut running = start(peer.port, config(USER, PASSWORD));
    running.until("the connection", |e| matches!(e, DesktopEvent::Connected { .. }).then_some(())).await;
    // The full update, then a partial one and a cached tile, all drawn.
    let surface = Arc::clone(&running.surface);
    loop {
        running.until("a picture", |e| matches!(e, DesktopEvent::Changed).then_some(())).await;
        let drawn = surface.lock().map(|s| s.pixel(15, 7) != [0, 0, 0, 0] && s.pixel(0, 0) != [0, 0, 0, 0]).unwrap();
        if drawn {
            break;
        }
    }
    let input = running.session.input.clone();
    for keysym in [0xffe9, u32::from(b'a'), 0xffea, u32::from(b'z')] {
        input.send(DesktopInput::KeyPressed { code: 0x1e, extended: false, keysym });
        input.send(DesktopInput::KeyReleased { code: 0x1e, extended: false, keysym });
    }
    input.send(DesktopInput::MouseMove { x: 5, y: 3 });
    input.send(DesktopInput::MouseButton { button: MouseButton::Right, pressed: true });
    input.send(DesktopInput::Wheel { vertical: true, units: 120 });
    input.send(DesktopInput::Wheel { vertical: false, units: -120 });
    input.send(DesktopInput::MouseButton { button: MouseButton::Right, pressed: false });
    let report = peer.report();
    logged_in(&report);
    assert_eq!(report["subscriptions"], serde_json::json!([[0, 1, 0, 0, 0, 16, 8]]), "{report}");
    assert_eq!(report["subscribed_before_baseline"], true);
    // Option as Meta, both of them.
    let keys = report["keys"].as_array().unwrap();
    assert_eq!(keys[0], serde_json::json!([0xffe7, 1]));
    assert_eq!(keys[1], serde_json::json!([0xffe7, 0]));
    assert_eq!(keys[4], serde_json::json!([0xffe8, 1]));
    // Right is the Mac's middle bit; the wheel goes as scroll messages:
    // up is +1, left (RFB button 6) is +1 too.
    let pointers = report["pointers"].as_array().unwrap();
    assert!(pointers.contains(&serde_json::json!([2, 5, 3])), "{pointers:?}");
    assert_eq!(pointers.last().unwrap(), &serde_json::json!([0, 5, 3]));
    assert_eq!(report["scrolls"], serde_json::json!([[0, 1, 0, 65536, 0, 1, 5, 3], [1, 0, 65536, 0, 1, 0, 5, 3]]));
    assert!(matches!(running.end().await, Err(VncError::Transport(_))));
}

#[tokio::test]
#[ignore = "needs the Apple peer: ORYXIS_VNC_APPLE_PEER"]
async fn the_macs_pasteboard_crosses_both_ways() {
    if peer_path().is_none() {
        return;
    }
    let peer = Peer::start("apple-mixed", "apple-clipboard");
    let mut running = start(peer.port, config(USER, PASSWORD));
    // The text flavor of an item whose first flavor is something else.
    let text = running
        .until("the Mac's text", |e| match e {
            DesktopEvent::RemoteClipboard(text) => Some(text.clone()),
            _ => None,
        })
        .await;
    assert_eq!(text, "from Mac ✓\0");
    running.session.input.send(DesktopInput::LocalClipboard("from viewer 🦀".into()));
    // An empty text clears the Mac's pasteboard (an item of no flavor).
    running.session.input.send(DesktopInput::LocalClipboard(String::new()));
    // Invalid UTF-8 and a flavor of another type are no text; the next
    // text is past Remora's 1 MiB and within this client's 8 MiB.
    let big = running
        .until("the large text", |e| match e {
            DesktopEvent::RemoteClipboard(text) => Some(text.clone()),
            _ => None,
        })
        .await;
    assert_eq!(big.len(), 1024 * 1024 + 1);
    let report = peer.report();
    logged_in(&report);
    assert_eq!(report["clipboard_uploads"], serde_json::json!(["from viewer 🦀", ""]), "{report}");
    let _ = running.end().await;
}

#[tokio::test]
#[ignore = "needs the Apple peer: ORYXIS_VNC_APPLE_PEER"]
async fn a_pasteboard_change_during_the_key_exchange_is_fetched_after_it() {
    if peer_path().is_none() {
        return;
    }
    let peer = Peer::start("apple-mixed", "apple-clipboard-early");
    let mut running = start(peer.port, config(USER, PASSWORD));
    let text = running
        .until("the early text", |e| match e {
            DesktopEvent::RemoteClipboard(text) => Some(text.clone()),
            _ => None,
        })
        .await;
    assert_eq!(text, "changed during setup");
    let report = peer.report();
    logged_in(&report);
    assert_eq!(report["early_clipboard_fetched"], true);
    let _ = running.end().await;
}

#[tokio::test]
#[ignore = "needs the Apple peer: ORYXIS_VNC_APPLE_PEER"]
async fn pixels_never_sent_are_asked_for_whole_and_until_every_one_is_drawn() {
    if peer_path().is_none() {
        return;
    }
    // A partial update first: the whole screen asked for.
    for outcome in ["apple-no-baseline", "apple-region-uninitialized"] {
        let peer = Peer::start("apple-mixed", outcome);
        let running = start(peer.port, config(USER, PASSWORD));
        let report = peer.report();
        logged_in(&report);
        let _ = running.end().await;
    }
    // Retried every second while some pixel was never drawn: the first
    // request (and its first retry) dropped, a Raw tile that covers half.
    for (outcome, retries) in [("apple-retry-dropped", 2), ("apple-retry-raw", 1), ("apple-retry-quant", 1), ("apple-retry-controls", 1)] {
        let peer = Peer::start("apple-mixed", outcome);
        let running = start(peer.port, config(USER, PASSWORD));
        let report = peer.report();
        logged_in(&report);
        assert_eq!(report["requests_after_initial"], retries, "{outcome}: {report}");
        assert_eq!(report["subscriptions"], serde_json::json!([[0, 1, 0, 0, 0, 16, 8]]), "{outcome}: {report}");
        let _ = running.end().await;
    }
}

#[tokio::test]
#[ignore = "needs the Apple peer: ORYXIS_VNC_APPLE_PEER"]
async fn regions_matches_damage_and_a_new_size_draw() {
    if peer_path().is_none() {
        return;
    }
    for outcome in ["apple-regions", "apple-damage", "apple-sequence"] {
        let peer = Peer::start("apple-mixed", outcome);
        let running = start(peer.port, config(USER, PASSWORD));
        let report = peer.report();
        logged_in(&report);
        let _ = running.end().await;
    }
    let peer = Peer::start("apple-mixed", "apple-geometry");
    let running = start(peer.port, config(USER, PASSWORD));
    let surface = Arc::clone(&running.surface);
    let report = peer.report();
    logged_in(&report);
    let _ = running.end().await;
    assert_eq!(surface.lock().map(|s| (s.width(), s.height())).unwrap(), (32, 8));
}

#[tokio::test]
#[ignore = "needs the Apple peer: ORYXIS_VNC_APPLE_PEER"]
async fn a_withheld_server_init_is_dialled_again_once() {
    if peer_path().is_none() {
        return;
    }
    let peer = Peer::start("apple-mixed", "apple-init-withheld");
    let running = start(peer.port, config(USER, PASSWORD));
    let report = peer.report();
    logged_in(&report);
    assert_eq!(report["attempts"], 2, "{report}");
    assert_eq!(report["withheld_closed_without_input"], true, "{report}");
    assert_eq!(report["fresh_exchange"], true, "{report}");
    let _ = running.end().await;
    // A partial ServerInit is not the lost wake-up: never dialled again
    // (the attempt's limit under the peer's 16 s).
    let peer = Peer::start("apple-mixed", "apple-init-stalled-partial");
    let mut stalled = config(USER, PASSWORD);
    stalled.reconnect.attempt_timeout = Duration::from_secs(12);
    let running = start(peer.port, stalled);
    assert!(running.end().await.is_err());
    let report = peer.report();
    assert_eq!(report.get("second_connection"), Some(&Value::Bool(false)), "{report}");
}

#[tokio::test]
#[ignore = "needs the Apple peer: ORYXIS_VNC_APPLE_PEER"]
async fn what_the_profile_refuses_ends_the_session() {
    if peer_path().is_none() {
        return;
    }
    // A wrong login, a Mac that cannot prove it holds the account, SRP
    // parameters this client does not take, records that do not check,
    // renewed keys, a clear picture where the keys go.
    let cases: [(&str, &str, &str); 12] = [
        ("apple-reject", PASSWORD, "auth"),
        ("apple-sequence", "wrong", "auth"),
        ("apple-impersonator-proof", PASSWORD, "auth"),
        ("apple-proof-truncated", PASSWORD, "auth"),
        ("apple-srp-group", PASSWORD, "protocol"),
        ("apple-srp-generator", PASSWORD, "protocol"),
        ("apple-srp-public-modulus", PASSWORD, "protocol"),
        ("apple-srp-iterations-excessive", PASSWORD, "protocol"),
        ("apple-srp-options", PASSWORD, "protocol"),
        ("apple-invalid-digest", PASSWORD, "protocol"),
        ("apple-control-encryption", PASSWORD, "protocol"),
        ("apple-refuse", PASSWORD, "protocol"),
    ];
    for (outcome, password, kind) in cases {
        let peer = Peer::start("apple-mixed", outcome);
        let running = start(peer.port, config(USER, password));
        let ended = running.end().await;
        let report = peer.report();
        clean(&report);
        let matched = matches!(
            (kind, &ended),
            ("auth", Err(VncError::AuthFailed(_)))
                | ("protocol", Err(VncError::Protocol(_)))
        );
        assert!(matched, "{outcome} with {password:?}: {ended:?}, {report}");
        if outcome.starts_with("apple-srp-") {
            assert_eq!(report["closed_before_proof"], true, "{outcome}: {report}");
        }
        if outcome.starts_with("apple-impersonator-") {
            assert_eq!(report["proof_verified"], false, "{report}");
            assert_eq!(report["closed_after_proof"], true, "{report}");
        }
    }
}

#[tokio::test]
#[ignore = "needs the Apple peer: ORYXIS_VNC_APPLE_PEER"]
async fn a_mac_without_the_srp_login_is_spoken_to_as_rfb_38() {
    if peer_path().is_none() {
        return;
    }
    for offers in ["ard-only", "apple-ard", "tls-ard", "none-only"] {
        let peer = Peer::start(offers, "apple-policy-reject");
        let running = start(peer.port, config(USER, PASSWORD));
        // Nothing selected in the profile; the 3.8 dial after it finds the
        // peer gone.
        assert!(running.end().await.is_err());
        let report = peer.report();
        clean(&report);
        assert_eq!(report["selector_received"], false, "{offers}: {report}");
    }
    // After the login: a ServerInit asking to choose a session, or one
    // without the profile's extension. Closed with nothing more sent; the
    // 3.8 dial after it finds the peer gone.
    for outcome in ["apple-session-select", "apple-no-extension"] {
        let peer = Peer::start("apple-mixed", outcome);
        let running = start(peer.port, config(USER, PASSWORD));
        assert!(running.end().await.is_err());
        let report = peer.report();
        logged_in(&report);
        assert_eq!(report["unsupported_init_rejected"], true, "{outcome}: {report}");
    }
}
