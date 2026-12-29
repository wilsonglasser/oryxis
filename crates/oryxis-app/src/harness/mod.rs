//! Headless end-to-end harness (feature `harness`).
//!
//! Runs the real application (vault, subscriptions, SSH tasks, side
//! effects) inside `iced_test`'s [`Emulator`], with no window and no
//! display server, and exposes four emulator entry points (plus the
//! `--harness-ctl` client) parsed from the CLI before anything else
//! in `main()`:
//!
//! - `oryxis --harness-run <dir>` (`--harness-shard <i>/<n>` for one
//!   slice of it): batch-runs every `.ice` test file
//!   in `<dir>`, in file-name order, each on a freshly wiped sandbox
//!   (first-run state), with the harness line grammar (instructions
//!   plus `settle` / `wait` / `timeout` / `screenshot` / `#`
//!   comments) and a per-instruction timeout so a live PTY can't
//!   deadlock a test. A failing instruction dumps a PNG screenshot
//!   plus a reproduction `.ice` into `<dir>/errors/` and exits
//!   non-zero. This is the CI mode (see `batch.rs`).
//! - `oryxis --harness-repl`: an interactive line protocol on
//!   stdin/stdout for driving the app step by step (see `repl.rs`).
//! - `oryxis --harness-mcp`: an MCP (Model Context Protocol) server
//!   over stdio exposing the same driving surface as typed tools, so
//!   an AI agent can interact with the app, validate it visually
//!   (screenshots come back inline as image content) and save the
//!   interaction as a replayable `.ice` test (see `mcp.rs`).
//! - `oryxis --harness-serve [--port N]`: a long-lived TCP daemon on
//!   127.0.0.1 speaking the REPL line protocol, driven by the
//!   `oryxis --harness-ctl [command]` one-shot client, which gives
//!   agents CLI ergonomics with full lifecycle control (see
//!   `serve.rs` and `.claude/skills/harness/SKILL.md`).
//!
//! Both interactive modes execute `.ice` instructions (`click
//! "Hosts"`, `type "ls"`, `type enter`, `type ctrl+shift+f`,
//! `scroll (0, -3)`, `expect "Connected"`, `move (100, 200)`, ...)
//! and record the ones that execute into a session history that
//! `save_ice` turns into a test file.
//!
//! Isolation: every mode redirects `$HOME` to a sandbox directory
//! (default `<tmp>/oryxis-harness`, override with `--home <dir>`)
//! *before* anything reads the vault, so a harness run can never
//! touch the real `~/.oryxis`. The sandbox persists across runs by
//! design: a master password set in one session is still there in
//! the next, which keeps iterative QA cheap. `reset` (REPL command /
//! MCP tool) reboots the emulated app in place, optionally wiping
//! the sandbox's `.oryxis` first for a first-run state.
//!
//! Flags shared by all modes: `--home <dir>`, `--shots <dir>`,
//! `--viewport <WxH>` (default 1200x750), `--scale <factor>`
//! (default 1), `--mode zen|patient|immediate` (default zen, see
//! [`emulator::Mode`]) and `--timeout-ms <ms>` (default 20000).
//!
//! Fonts: the emulator path never runs the shell's boot-time font
//! loading, so [`run`] pushes `fonts::BUNDLED_FONTS` straight into
//! the global font system before booting; without this every icon
//! renders as tofu and text selectors still match but screenshots
//! are useless.

mod batch;
mod commands;
mod mcp;
mod repl;
mod serve;

use std::borrow::Cow;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use iced::{Program, Size};
use iced_test::Instruction;
use iced_test::core::Rectangle;
use iced_test::core::clipboard;
use iced_test::core::theme;
use iced_test::core::widget::Id;
use iced_test::core::widget::operation::Operation;
use iced_test::emulator::{self, Emulator, Event};
use iced_test::futures::futures::channel::mpsc::{self, TryRecvError};

/// How long the initial boot (vault open, font tasks, update check)
/// may take before the interactive modes give up waiting and hand
/// control over anyway. Generous because a cold tokio +
/// headless-renderer start under a software rasterizer can be slow.
const BOOT_TIMEOUT: Duration = Duration::from_secs(120);
/// The least a boot waits after its last event before it is taken as
/// up with a session still streaming (`Session::pump_boot`).
const BOOT_QUIET_FLOOR: Duration = Duration::from_secs(2);
/// The least `wait "Text"` waits for its text before failing
/// (`Session::wait_for_text`): the default per-instruction timeout.
const WAIT_TEXT_FLOOR: Duration = Duration::from_secs(20);
/// How often `wait "Text"` walks the tree again while it waits.
const WAIT_TEXT_POLL: Duration = Duration::from_millis(25);

/// Which harness front-end was requested on the CLI.
enum Frontend {
    /// `--harness-repl`: line protocol on stdin/stdout.
    Repl,
    /// `--harness-run <dir>`: batch `.ice` runner.
    Batch(PathBuf),
    /// `--harness-mcp`: MCP server over stdio.
    Mcp,
    /// `--harness-serve`: long-lived TCP daemon on 127.0.0.1, driven
    /// by the `--harness-ctl` one-shot client.
    Serve(u16),
}

/// A parsed harness CLI. [`Parsed::Ctl`] is a pure network client: it
/// never boots the emulator and never touches the sandbox.
enum Parsed {
    /// No harness flag present (normal app run).
    None,
    /// `--harness-ctl [command...]`.
    Ctl { port: u16, command: Option<String> },
    /// A mode that boots the emulated app.
    Mode(Box<Options>),
}

/// A parsed harness invocation. Returned by [`options_from_args`]
/// and consumed by [`run`].
pub struct Options {
    frontend: Frontend,
    /// The sandbox directory `$HOME` was redirected to.
    home: PathBuf,
    /// Where `screenshot` PNGs land.
    shots: PathBuf,
    /// Logical viewport of the emulated window.
    viewport: Size,
    /// Screenshot scale factor (1.0 = one pixel per logical unit).
    scale: f32,
    /// Task-waiting strategy for the emulator.
    mode: emulator::Mode,
    /// Per-instruction completion timeout in the interactive modes.
    timeout: Duration,
    /// `--harness-shard <i>/<n>`: the slice of the batch this process
    /// runs, so CI can spread one directory over several runners.
    shard: Option<Shard>,
}

/// One slice of a batch run: the files at positions `index - 1`,
/// `index - 1 + count`, ... of the directory's name-sorted list.
///
/// Round-robin over the sorted names, so every slice is decided by
/// the directory's content alone and a file added or removed moves
/// the others by at most one slot. Every file runs on a freshly wiped
/// sandbox, which is what makes the slices independent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shard {
    /// 1-based.
    index: usize,
    count: usize,
}

impl Shard {
    /// Parses `<i>/<n>` with `1 <= i <= n`.
    fn parse(raw: &str) -> Result<Self, String> {
        let (index, count) = raw
            .split_once('/')
            .ok_or_else(|| format!("--harness-shard wants <i>/<n>, got {raw:?}"))?;
        let index = index
            .trim()
            .parse::<usize>()
            .map_err(|e| format!("--harness-shard index: {e}"))?;
        let count = count
            .trim()
            .parse::<usize>()
            .map_err(|e| format!("--harness-shard count: {e}"))?;
        if count == 0 || index == 0 || index > count {
            return Err(format!("--harness-shard {raw:?}: want 1 <= i <= n"));
        }
        Ok(Self { index, count })
    }

    /// Whether the file at `position` of the sorted list is this
    /// slice's.
    pub fn holds(self, position: usize) -> bool {
        position % self.count == self.index - 1
    }
}

/// Parses harness flags out of the process arguments. Returns `None`
/// when no harness mode was requested (the normal app path). On a
/// malformed harness invocation it prints the problem and exits,
/// a test tool must never silently mis-run.
///
/// When a mode IS requested, this redirects `$HOME` (and
/// `%USERPROFILE%` on Windows) to the sandbox before returning, and
/// points `ORYXIS_HOME` at it too: the app's entire `.oryxis` tree
/// (vault, plugin cache, fonts, logs, tray runtime, agent socket)
/// resolves through `oryxis_core::paths`, which honors that override
/// on every platform, including Windows where `dirs::home_dir()` is
/// a WinAPI call that ignores both env vars. User files outside
/// `.oryxis` (`~/.ssh/config`, `~/.aws`, the OS download folder)
/// keep resolving against the env-redirected home on Unix and the
/// real profile on Windows; the harness only ever reads those.
pub fn options_from_args() -> Option<Options> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let options = match parse(&args) {
        Ok(Parsed::None) => return None,
        // The ctl client talks to a running daemon and exits; it must
        // not redirect $HOME (it never opens a vault) nor boot iced.
        Ok(Parsed::Ctl { port, command }) => serve::ctl(port, command),
        Ok(Parsed::Mode(options)) => *options,
        Err(reason) => {
            eprintln!("oryxis harness: {reason}");
            std::process::exit(2);
        }
    };

    if let Err(e) = std::fs::create_dir_all(&options.home)
        .and_then(|()| std::fs::create_dir_all(&options.shots))
    {
        eprintln!("oryxis harness: cannot create sandbox dirs: {e}");
        std::process::exit(2);
    }

    // SAFETY: called at the very top of `main()`, still
    // single-threaded, so mutating the process environment is sound
    // under the Rust 2024 contract (same rationale as the renderer
    // env knobs in `main.rs`).
    unsafe {
        std::env::set_var("HOME", &options.home);
        #[cfg(windows)]
        std::env::set_var("USERPROFILE", &options.home);
        // `dirs::home_dir()` on Windows is `SHGetKnownFolderPath`
        // (WinAPI) and ignores `$HOME` / `%USERPROFILE%`, so the
        // `.oryxis` tree would still resolve to the REAL profile.
        // `ORYXIS_HOME` is the override `oryxis_core::paths` honors
        // when resolving that tree; point it at the sandbox on every
        // platform so a harness run can never touch the real
        // ~/.oryxis.
        std::env::set_var("ORYXIS_HOME", &options.home);
    }
    SANDBOXED.store(true, std::sync::atomic::Ordering::Relaxed);

    Some(options)
}

/// Set once a harness mode redirects `$HOME`, and never cleared.
static SANDBOXED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether this process is running inside a harness sandbox.
///
/// Read by the parts of the app whose state lives OUTSIDE the `.oryxis`
/// tree, which the `$HOME` redirect cannot reach on its own: today that
/// is the plugin dev-binary probe, which reads `target/debug`. The env
/// vars are not the signal to test, because `ORYXIS_HOME` is also a
/// legitimate user override and pointing it somewhere is not the same
/// as asking for a reproducible run.
pub fn is_sandboxed() -> bool {
    SANDBOXED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Pure argument parser, split from [`options_from_args`] so it can
/// be unit-tested without touching the environment.
fn parse(args: &[String]) -> Result<Parsed, String> {
    // `--harness-ctl` swallows every following argument as the command
    // line, so it is resolved before the flag loop. Only `--port` may
    // precede it: the client has no sandbox, viewport or timeout.
    if let Some(pos) = args.iter().position(|a| a == "--harness-ctl") {
        let mut port = serve::DEFAULT_PORT;
        let mut i = 0;
        while i < pos {
            match args[i].as_str() {
                "--port" => {
                    let raw = args
                        .get(i + 1)
                        .ok_or_else(|| "--port requires a value".to_string())?;
                    port = raw
                        .parse::<u16>()
                        .map_err(|e| format!("--port: {e}"))?;
                    i += 2;
                }
                other => {
                    return Err(format!(
                        "{other} cannot be combined with --harness-ctl \
                         (only --port may precede it)"
                    ));
                }
            }
        }
        let words = &args[pos + 1..];
        let command = (!words.is_empty()).then(|| words.join(" "));
        return Ok(Parsed::Ctl { port, command });
    }

    let mut repl = false;
    let mut mcp = false;
    let mut serve_daemon = false;
    let mut port = serve::DEFAULT_PORT;
    let mut port_given = false;
    let mut batch: Option<PathBuf> = None;
    let mut home: Option<PathBuf> = None;
    let mut shots: Option<PathBuf> = None;
    let mut viewport = Size::new(1200.0, 750.0);
    let mut scale = 1.0f32;
    let mut mode = emulator::Mode::Zen;
    let mut timeout = Duration::from_millis(20_000);
    let mut shard: Option<Shard> = None;
    // Harness-only flags seen without a harness mode are an error,
    // not a silent no-op: `--home` on a normal launch means the user
    // thought they were sandboxed when they weren't.
    let mut harness_flags: Vec<&str> = Vec::new();

    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let mut value = |flag: &'static str| {
            it.next().ok_or_else(|| format!("{flag} requires a value"))
        };
        match arg.as_str() {
            "--harness-repl" => repl = true,
            "--harness-mcp" => mcp = true,
            "--harness-serve" => serve_daemon = true,
            "--port" => {
                harness_flags.push("--port");
                port_given = true;
                port = value("--port")?
                    .parse::<u16>()
                    .map_err(|e| format!("--port: {e}"))?;
            }
            "--harness-run" => {
                batch = Some(PathBuf::from(value("--harness-run")?));
            }
            "--harness-shard" => {
                harness_flags.push("--harness-shard");
                shard = Some(Shard::parse(value("--harness-shard")?)?);
            }
            "--home" => {
                harness_flags.push("--home");
                home = Some(PathBuf::from(value("--home")?));
            }
            "--shots" => {
                harness_flags.push("--shots");
                shots = Some(PathBuf::from(value("--shots")?));
            }
            "--viewport" => {
                harness_flags.push("--viewport");
                let raw = value("--viewport")?;
                let (w, h) = raw
                    .split_once(['x', 'X'])
                    .ok_or_else(|| format!("--viewport wants WxH, got {raw:?}"))?;
                let (w, h) = (
                    w.parse::<f32>().map_err(|e| format!("--viewport width: {e}"))?,
                    h.parse::<f32>().map_err(|e| format!("--viewport height: {e}"))?,
                );
                if !(w.is_finite() && h.is_finite() && w >= 200.0 && h >= 200.0) {
                    return Err(format!("--viewport {raw:?} is out of range"));
                }
                viewport = Size::new(w, h);
            }
            "--scale" => {
                harness_flags.push("--scale");
                let raw = value("--scale")?;
                scale = raw.parse::<f32>().map_err(|e| format!("--scale: {e}"))?;
                if !(scale.is_finite() && (0.25..=4.0).contains(&scale)) {
                    return Err(format!("--scale {raw:?} is out of range (0.25..=4)"));
                }
            }
            "--mode" => {
                harness_flags.push("--mode");
                mode = match value("--mode")?.as_str() {
                    "zen" => emulator::Mode::Zen,
                    "patient" => emulator::Mode::Patient,
                    "immediate" => emulator::Mode::Immediate,
                    other => {
                        return Err(format!(
                            "--mode {other:?} (want zen, patient or immediate)"
                        ));
                    }
                };
            }
            "--timeout-ms" => {
                harness_flags.push("--timeout-ms");
                let ms = value("--timeout-ms")?
                    .parse::<u64>()
                    .map_err(|e| format!("--timeout-ms: {e}"))?;
                timeout = Duration::from_millis(ms.clamp(100, 600_000));
            }
            // Anything else belongs to the normal CLI (`--connect`,
            // `--relaunch`, ...) and is left for `main()`'s own loop.
            _ => {}
        }
    }

    let requested = usize::from(repl)
        + usize::from(mcp)
        + usize::from(serve_daemon)
        + usize::from(batch.is_some());
    if requested == 0 {
        if let Some(flag) = harness_flags.first() {
            return Err(format!(
                "{flag} only makes sense with --harness-repl, --harness-mcp, \
                 --harness-serve or --harness-run"
            ));
        }
        return Ok(Parsed::None);
    }
    if requested > 1 {
        return Err(
            "--harness-repl, --harness-mcp, --harness-serve and --harness-run \
             are mutually exclusive"
                .into(),
        );
    }
    if port_given && !serve_daemon {
        return Err("--port only makes sense with --harness-serve or --harness-ctl".into());
    }
    if shard.is_some() && batch.is_none() {
        return Err("--harness-shard only makes sense with --harness-run".into());
    }

    let frontend = if let Some(dir) = batch {
        Frontend::Batch(dir)
    } else if mcp {
        Frontend::Mcp
    } else if serve_daemon {
        Frontend::Serve(port)
    } else {
        Frontend::Repl
    };

    let home = home.unwrap_or_else(|| std::env::temp_dir().join("oryxis-harness"));
    let shots = shots.unwrap_or_else(|| home.join("shots"));

    Ok(Parsed::Mode(Box::new(Options {
        frontend,
        home,
        shots,
        viewport,
        scale,
        mode,
        timeout,
        shard,
    })))
}

/// Entry point called from `main()` with the fully configured
/// application builder (`iced::Application` implements
/// [`Program`], so the emulator runs the exact program the shell
/// would, window settings aside).
pub fn run<P>(program: P, options: Options) -> iced::Result
where
    P: Program + 'static,
    P::Message: OsEventMessages,
{
    load_bundled_fonts();

    match &options.frontend {
        Frontend::Batch(dir) => {
            let dir = dir.clone();
            batch::serve(program, options, &dir)
        }
        Frontend::Repl => repl::serve(program, options),
        Frontend::Mcp => mcp::serve(program, options),
        Frontend::Serve(port) => {
            let port = *port;
            serve::serve(program, options, port)
        }
    }
}

/// The emulator never runs the shell's boot-time font loading (and
/// `runtime::Action::Font` is a TODO upstream), so push the bundled
/// fonts straight into the global cosmic-text font system the
/// headless renderers resolve glyphs through.
fn load_bundled_fonts() {
    let mut font_system = iced::advanced::graphics::text::font_system()
        .write()
        .expect("write font system");
    for font in crate::fonts::BUNDLED_FONTS {
        font_system.load_font(Cow::Borrowed(*font));
    }
}

/// Outcome of pumping the emulator event channel while an
/// instruction is in flight.
enum Pump {
    Ready,
    Failed(Instruction),
    Timeout,
    Closed,
}

/// Outcome of executing one instruction line.
enum RunOutcome {
    /// Executed and quiesced.
    Done,
    /// The instruction could not be executed (target not found /
    /// expectation not met).
    Failed(Instruction),
    /// Executed, but tasks were still pending when the instruction
    /// timeout passed (normal once a live terminal session exists).
    Timeout,
    /// The emulator died.
    Closed,
    /// The line is not a valid `.ice` instruction.
    Parse(String),
}

/// App hook for harness commands that synthesize the messages the
/// windowed shell would produce from OS events the emulator cannot
/// receive. The emulator has no OS to drag files from, so the `drop`
/// command enters the pipeline one step downstream, at the exact
/// messages `subscription.rs` maps `window::Event::FileHovered` /
/// `FilesHoveredLeft` / `FileDropped` to; everything from the dispatch
/// on (routing, debounce, upload, the drop hint) runs for real.
///
/// `pane blank "Label"` is the same kind of hook for a state no gesture
/// reaches yet: a pane that is not a terminal (`PaneContent::Blank`).
pub trait OsEventMessages: Sized {
    fn file_hovered() -> Self;
    fn files_hovered_left() -> Self;
    fn file_dropped(path: PathBuf) -> Self;
    fn blank_pane(label: String) -> Self;
    fn embedded_desktop() -> Self;
    fn rdp_host(label: String, password: Option<String>, via_ssh: Option<String>) -> Self;
    fn vnc_host(spec: VncHostSpec) -> Self;
}

impl OsEventMessages for crate::app::Message {
    fn file_hovered() -> Self {
        Self::Sftp(crate::app::SftpMessage::SftpFileHovered)
    }
    fn files_hovered_left() -> Self {
        Self::Sftp(crate::app::SftpMessage::SftpFilesHoveredLeft)
    }
    fn file_dropped(path: PathBuf) -> Self {
        Self::Sftp(crate::app::SftpMessage::SftpFileDropped(path))
    }
    fn blank_pane(label: String) -> Self {
        Self::Terminal(crate::app::TerminalMessage::HarnessBlankPane(label))
    }
    fn embedded_desktop() -> Self {
        Self::RemoteDesktop(crate::app::RemoteDesktopMessage::HarnessEmbeddedDesktop)
    }
    fn rdp_host(label: String, password: Option<String>, via_ssh: Option<String>) -> Self {
        Self::RemoteDesktop(crate::app::RemoteDesktopMessage::HarnessRdpHost(label, password, via_ssh))
    }
    fn vnc_host(spec: VncHostSpec) -> Self {
        Self::RemoteDesktop(crate::app::RemoteDesktopMessage::HarnessVncHost(
            spec.label,
            spec.password,
            spec.open,
            spec.via_ssh,
            spec.server,
        ))
    }
}

/// What `pane vnc host` saves.
pub(crate) struct VncHostSpec {
    pub label: String,
    /// The password stored for the desktop; `None`: none, the dial asks.
    pub password: Option<String>,
    /// The server asks for no password at all.
    pub open: bool,
    /// `user@host:port` of an SSH host saved as its gateway.
    pub via_ssh: Option<String>,
    /// Which test server it points at.
    pub server: VncTestServer,
}

/// The VNC test servers `pane vnc host` can start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VncTestServer {
    /// TigerVNC's Xvnc (`ORYXIS_VNC_TEST_XVNC`), the default.
    Xvnc,
    /// A server with TightVNC's file transfer (`ORYXIS_VNC_TEST_TIGHTFT`),
    /// asking for no password: `files`.
    Files,
    /// A virtual machine with no tablet, its mouse relative (QEMU,
    /// `ORYXIS_VNC_TEST_QEMU`), asking for no password: `machine`.
    Machine,
}

/// `pane vnc host`'s arguments: `"Label"`, then optionally `no password`
/// (the server asks for its password, none is stored: the dial asks),
/// `open` (the server asks for none), `files` (a server with TightVNC's
/// file transfer, asking for none) or `machine` (QEMU with a relative
/// mouse, asking for none), then optionally `via ssh
/// "user@host:port"`. By default the server's password is stored.
fn parse_vnc_host(args: &str) -> Option<VncHostSpec> {
    let after = args.trim_start().strip_prefix('"')?;
    let end = after.find('"')?;
    let label = after[..end].to_owned();
    let mut rest = after[end + 1..].trim();
    let mut via_ssh = None;
    if let Some(i) = rest.find("via ssh") {
        let target = rest[i + "via ssh".len()..].trim().strip_prefix('"')?;
        let close = target.find('"')?;
        if !target[close + 1..].trim().is_empty() {
            return None;
        }
        via_ssh = Some(target[..close].to_owned());
        rest = rest[..i].trim();
    }
    let (password, open, server) = match rest {
        "" => (Some(VNC_TEST_PASSWORD.to_owned()), false, VncTestServer::Xvnc),
        "no password" => (None, false, VncTestServer::Xvnc),
        "open" => (None, true, VncTestServer::Xvnc),
        "files" => (None, true, VncTestServer::Files),
        "machine" => (None, true, VncTestServer::Machine),
        _ => return None,
    };
    Some(VncHostSpec { label, password, open, via_ssh, server })
}

/// The password the VNC test server asks for (`pane vnc host`).
pub(crate) const VNC_TEST_PASSWORD: &str = "oryxis";

/// The colour the VNC test server's desktop is painted (`pane pixel`).
pub(crate) const VNC_TEST_COLOUR: &str = "#00a0ff";

/// The VNC test servers this process started: each runs under a shell
/// that kills it when its stdin closes, so it ends with the harness.
static VNC_TEST_SERVERS: std::sync::Mutex<Vec<(std::process::Child, std::process::ChildStdin)>> =
    std::sync::Mutex::new(Vec::new());

/// The file the VNC file transfer test server's root holds
/// (`pane vnc host "Label" files`).
pub(crate) const VNC_FILES_SEED: (&str, &str) = ("readme.txt", "hello from the desktop\n");

/// Start the TightVNC file transfer test server (`ORYXIS_VNC_TEST_TIGHTFT`)
/// on a port of its own, its root `vnc-files` inside the sandbox holding
/// [`VNC_FILES_SEED`], asking for no password. Its port.
pub(crate) fn vnc_files_test_server() -> Result<u16, String> {
    let server = std::env::var("ORYXIS_VNC_TEST_TIGHTFT")
        .map_err(|_| "pane vnc host files needs ORYXIS_VNC_TEST_TIGHTFT".to_string())?;
    let root = oryxis_core::paths::data_dir().ok_or("no data directory for the server's root")?.path.join("vnc-files");
    std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    std::fs::write(root.join(VNC_FILES_SEED.0), VNC_FILES_SEED.1).map_err(|e| format!("the seed file: {e}"))?;
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map_err(|e| format!("a free port: {e}"))?
        .port();
    let mut child = std::process::Command::new("sh")
        .arg("-c")
        .arg(r#""$@" >/dev/null 2>&1 & pid=$!; read _; kill "$pid""#)
        .arg("sh")
        .arg(&server)
        .args(["-rfbport", &port.to_string(), "-listen", "127.0.0.1", "-ftproot"])
        .arg(&root)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("starting {server}: {e}"))?;
    let stdin = child.stdin.take().ok_or("the file transfer test server has no stdin")?;
    if let Ok(mut servers) = VNC_TEST_SERVERS.lock() {
        servers.push((child, stdin));
    }
    let up = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    if up { Ok(port) } else { Err(format!("{server} did not open port {port}")) }
}

/// Start a virtual machine with no tablet (`ORYXIS_VNC_TEST_QEMU`; its
/// firmware folders in `ORYXIS_VNC_TEST_QEMU_BIOS`, a path list, when
/// they are not where QEMU looks): its only mouse is the PS/2 one, so it
/// takes the pointer's movement. No guest runs; the BIOS draws its
/// screen. Asking for no password. Its port.
pub(crate) fn vnc_machine_test_server() -> Result<u16, String> {
    let qemu = std::env::var("ORYXIS_VNC_TEST_QEMU")
        .map_err(|_| "pane vnc host machine needs ORYXIS_VNC_TEST_QEMU".to_string())?;
    let port = (5910..5990)
        .find(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok())
        .ok_or("no free VNC port for QEMU")?;
    let mut command = std::process::Command::new("sh");
    command
        .arg("-c")
        .arg(r#""$@" >/dev/null 2>&1 & pid=$!; read _; kill "$pid""#)
        .arg("sh")
        .arg(&qemu);
    if let Some(bios) = std::env::var_os("ORYXIS_VNC_TEST_QEMU_BIOS") {
        for dir in std::env::split_paths(&bios) {
            command.arg("-L").arg(dir);
        }
    }
    let mut child = command
        .args(["-nodefaults", "-vga", "std", "-m", "64", "-accel", "tcg", "-display", "none", "-vnc"])
        .arg(format!("127.0.0.1:{}", port - 5900))
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("starting {qemu}: {e}"))?;
    let stdin = child.stdin.take().ok_or("QEMU's shell has no stdin")?;
    if let Ok(mut servers) = VNC_TEST_SERVERS.lock() {
        servers.push((child, stdin));
    }
    let up = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    if up { Ok(port) } else { Err(format!("{qemu} did not open port {port}")) }
}

/// Start TigerVNC's Xvnc (`ORYXIS_VNC_TEST_XVNC`) on a display and port
/// of its own, asking for [`VNC_TEST_PASSWORD`] unless `open` (the password
/// file made with `ORYXIS_VNC_TEST_PASSWD`, inside the sandbox), its
/// desktop painted [`VNC_TEST_COLOUR`] with `xsetroot`. Its port.
pub(crate) fn vnc_test_server(open: bool) -> Result<u16, String> {
    use std::io::Write as _;
    let xvnc = std::env::var("ORYXIS_VNC_TEST_XVNC").map_err(|_| "pane vnc host needs ORYXIS_VNC_TEST_XVNC (Xvnc)".to_string())?;
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map_err(|e| format!("a free port: {e}"))?
        .port();
    let display = (40..400)
        .find(|n| !std::path::Path::new(&format!("/tmp/.X{n}-lock")).exists())
        .map(|n| format!(":{n}"))
        .ok_or("no free X display")?;
    let mut args: Vec<String> = vec![
        display.clone(),
        "-rfbport".into(),
        port.to_string(),
        "-geometry".into(),
        "1024x768".into(),
        "-depth".into(),
        "24".into(),
        "-localhost".into(),
        "-nolisten".into(),
        "tcp".into(),
    ];
    if open {
        args.extend(["-SecurityTypes".into(), "None".into()]);
    } else {
        let tool = std::env::var("ORYXIS_VNC_TEST_PASSWD")
            .map_err(|_| "pane vnc host needs ORYXIS_VNC_TEST_PASSWD (vncpasswd)".to_string())?;
        let file = oryxis_core::paths::data_dir().ok_or("no data directory for the password file")?.path.join("vnc-test-passwd");
        let mut child = std::process::Command::new(&tool)
            .arg("-f")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("{tool}: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = writeln!(stdin, "{VNC_TEST_PASSWORD}");
        }
        let output = child.wait_with_output().map_err(|e| format!("{tool}: {e}"))?;
        std::fs::write(&file, output.stdout).map_err(|e| format!("the password file: {e}"))?;
        args.extend(["-SecurityTypes".into(), "VncAuth".into(), "-PasswordFile".into(), file.display().to_string()]);
    }
    // The shell starts Xvnc and kills it once its stdin (held here)
    // closes: Xvnc itself does not read stdin.
    let mut child = std::process::Command::new("sh")
        .arg("-c")
        .arg(r#""$@" >/dev/null 2>&1 & pid=$!; read _; kill "$pid""#)
        .arg("sh")
        .arg(&xvnc)
        .args(&args)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("starting {xvnc}: {e}"))?;
    let stdin = child.stdin.take().ok_or("the VNC test server has no stdin")?;
    if let Ok(mut servers) = VNC_TEST_SERVERS.lock() {
        servers.push((child, stdin));
    }
    let up = (0..100).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(50));
        std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
    });
    if !up {
        return Err(format!("{xvnc} did not open port {port}"));
    }
    let painted = std::process::Command::new("xsetroot")
        .args(["-display", &display, "-solid", VNC_TEST_COLOUR])
        .status()
        .map_err(|e| format!("xsetroot: {e}"))?;
    if !painted.success() {
        return Err("xsetroot failed".into());
    }
    Ok(port)
}

/// What `pane rdp host` saves.
pub(crate) struct RdpHostSpec {
    pub label: String,
    /// The password stored for the desktop; `None`: none, the dial asks.
    pub password: Option<String>,
    /// `user@host:port` of an SSH host saved as its gateway.
    pub via_ssh: Option<String>,
}

/// `pane rdp host`'s arguments: `"Label"`, then optionally `password
/// "text"` (that one stored instead of the server's own) or `no password`
/// (none stored, so the dial asks), then optionally `via ssh
/// "user@host:port"` (reached through that SSH host, saved as a host).
fn parse_rdp_host(args: &str) -> Option<RdpHostSpec> {
    fn first_quoted(text: &str) -> Option<(String, &str)> {
        let after = text.trim_start().strip_prefix('"')?;
        let end = after.find('"')?;
        Some((after[..end].to_owned(), after[end + 1..].trim_start()))
    }
    let (label, mut rest) = first_quoted(args)?;
    let mut password = Some(RDP_TEST_PASSWORD.to_owned());
    if let Some(after) = rest.strip_prefix("no password") {
        password = None;
        rest = after.trim_start();
    } else if let Some(after) = rest.strip_prefix("password") {
        let (given, after) = first_quoted(after)?;
        password = Some(given);
        rest = after;
    }
    let via_ssh = match rest.strip_prefix("via ssh") {
        Some(after) => {
            let (target, after) = first_quoted(after)?;
            rest = after;
            Some(target)
        }
        None => None,
    };
    rest.trim().is_empty().then_some(RdpHostSpec { label, password, via_ssh })
}

/// The login the RDP test server is started with (`pane rdp`).
pub(crate) const RDP_TEST_USER: &str = "oryxis";
pub(crate) const RDP_TEST_PASSWORD: &str = "oryxis-harness";

/// How long a test server waits after `pane rdp drop` before it serves
/// the reconnect.
const RDP_DROP_PAUSE_MS: u64 = 1500;

/// A running RDP test server: where it listens and the certificate it
/// presents.
pub(crate) struct RdpTestServer {
    pub port: u16,
    pub fingerprint: String,
}

/// The picture of the last `pane rdp` session, for `pane pixel`.
static RDP_TEST_SURFACE: std::sync::Mutex<Option<std::sync::Arc<std::sync::Mutex<oryxis_rdp::RdpSurface>>>> =
    std::sync::Mutex::new(None);

/// Remember the picture `pane pixel` reads.
pub(crate) fn remember_rdp_test_surface(surface: std::sync::Arc<std::sync::Mutex<oryxis_rdp::RdpSurface>>) {
    if let Ok(mut slot) = RDP_TEST_SURFACE.lock() {
        *slot = Some(surface);
    }
}

/// Where `pane pixel` looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PixelAt {
    Point(u16, u16),
    Anywhere,
}

/// `pixel (x, y) is #rrggbb` / `pixel any is #rrggbb` (after `pane`).
fn parse_pixel_assertion(rest: &str) -> Option<(PixelAt, [u8; 4])> {
    let (at, colour) = rest.split_once(" is ")?;
    let at = match at.trim() {
        "any" => PixelAt::Anywhere,
        point => {
            let (x, y) = point.strip_prefix('(')?.strip_suffix(')')?.split_once(',')?;
            PixelAt::Point(x.trim().parse().ok()?, y.trim().parse().ok()?)
        }
    };
    let hex = colour.trim().strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
    Some((at, [byte(0)?, byte(2)?, byte(4)?, 255]))
}

/// Whether the remembered picture shows `rgba` where asked, waiting up
/// to `PIXEL_WAIT` for it: the session draws on its own thread.
fn rdp_test_pixel(at: PixelAt, rgba: [u8; 4]) -> Result<(), String> {
    const PIXEL_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
    let surface = RDP_TEST_SURFACE
        .lock()
        .ok()
        .and_then(|slot| slot.clone())
        .ok_or_else(|| "pane pixel: no pane rdp session yet".to_string())?;
    let deadline = std::time::Instant::now() + PIXEL_WAIT;
    let mut seen = None;
    loop {
        if let Ok(surface) = surface.lock() {
            let found = match at {
                PixelAt::Point(x, y) => {
                    let pixel = (x < surface.width() && y < surface.height()).then(|| surface.pixel(x, y));
                    seen = pixel;
                    pixel == Some(rgba)
                }
                PixelAt::Anywhere => {
                    (0..surface.height()).any(|y| (0..surface.width()).any(|x| surface.pixel(x, y) == rgba))
                }
            };
            if found {
                return Ok(());
            }
        }
        if std::time::Instant::now() >= deadline {
            let [r, g, b, _] = rgba;
            return Err(match (at, seen) {
                (PixelAt::Point(x, y), Some([sr, sg, sb, _])) => {
                    format!("pane pixel ({x}, {y}) is #{sr:02x}{sg:02x}{sb:02x}, not #{r:02x}{g:02x}{b:02x}")
                }
                (PixelAt::Point(x, y), None) => format!("pane pixel ({x}, {y}) is outside the desktop"),
                (PixelAt::Anywhere, _) => format!("pane pixel: no #{r:02x}{g:02x}{b:02x} on the desktop"),
            });
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// The test servers this process started. Each holds its child's stdin:
/// the server exits when that pipe closes, so it ends with the harness
/// however the harness ends.
static RDP_TEST_SERVERS: std::sync::Mutex<Vec<(std::process::Child, std::process::ChildStdin)>> =
    std::sync::Mutex::new(Vec::new());

/// Close the connection every running test server is serving, with no
/// word to the client: the network going away, as a session sees it
/// (`pane rdp drop`). Each serves the next connection after
/// `RDP_DROP_PAUSE_MS`, so the client's reconnecting state is drawn long
/// enough to be seen.
pub(crate) fn drop_rdp_test_connections() -> Result<(), String> {
    use std::io::Write as _;
    let mut servers = RDP_TEST_SERVERS.lock().map_err(|_| "the RDP test servers' list is poisoned".to_string())?;
    if servers.is_empty() {
        return Err("pane rdp drop: no RDP test server is running (pane rdp or pane rdp host first)".to_string());
    }
    for (_, stdin) in servers.iter_mut() {
        stdin
            .write_all(format!("drop {RDP_DROP_PAUSE_MS}\n").as_bytes())
            .and_then(|()| stdin.flush())
            .map_err(|e| format!("telling the RDP test server to drop: {e}"))?;
    }
    Ok(())
}

/// Start the RDP test server named by `ORYXIS_RDP_TEST_SERVER` (built
/// from crates/oryxis-rdp/test-server) and read where it listens.
pub(crate) fn rdp_test_server() -> Result<RdpTestServer, String> {
    use std::io::BufRead as _;
    let path = std::env::var("ORYXIS_RDP_TEST_SERVER")
        .map_err(|_| "pane rdp needs ORYXIS_RDP_TEST_SERVER (crates/oryxis-rdp/test-server)".to_string())?;
    let mut child = std::process::Command::new(&path)
        .args(["--security", "nla", "--user", RDP_TEST_USER, "--password", RDP_TEST_PASSWORD])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        // `ORYXIS_RDP_TEST_SERVER_STDERR` set: the server's own messages
        // come through (what it refused, what it painted).
        .stderr(if std::env::var_os("ORYXIS_RDP_TEST_SERVER_STDERR").is_some() {
            std::process::Stdio::inherit()
        } else {
            std::process::Stdio::null()
        })
        .spawn()
        .map_err(|e| format!("starting the RDP test server {path}: {e}"))?;
    let mut line = String::new();
    let read = child
        .stdout
        .take()
        .map(|out| std::io::BufReader::new(out).read_line(&mut line));
    let mut parts = line.split_whitespace();
    let (Some(Ok(_)), Some("listening"), Some(port), Some(fingerprint)) =
        (read, parts.next(), parts.next().and_then(|p| p.parse().ok()), parts.next())
    else {
        let _ = child.kill();
        return Err(format!("the RDP test server did not say where it listens: {line:?}"));
    };
    let fingerprint = fingerprint.to_owned();
    let stdin = child.stdin.take().ok_or("the RDP test server has no stdin")?;
    if let Ok(mut servers) = RDP_TEST_SERVERS.lock() {
        servers.push((child, stdin));
    }
    Ok(RdpTestServer { port, fingerprint })
}

/// One interactive session over a booted emulator, shared by the
/// REPL and MCP front-ends.
struct Session<P>
where
    P: Program + 'static,
{
    emulator: Emulator<P>,
    receiver: mpsc::Receiver<Event<P>>,
    home: PathBuf,
    shots: PathBuf,
    viewport: Size,
    scale: f32,
    mode: emulator::Mode,
    timeout: Duration,
    shot_counter: u32,
    /// Every line that executed (including timed-out instructions,
    /// which did run; excluding failures and parse errors), in
    /// order: `.ice` instructions in their normalized form plus the
    /// harness lines the batch runner understands (`settle`, `wait`,
    /// `timeout`, `screenshot`), recorded by the front-ends.
    /// [`Session::save_ice`] turns this into a test file.
    history: Vec<String>,
}

impl<P> Session<P>
where
    P: Program + 'static,
{
    /// Boots the emulated application and pumps until the boot task
    /// settles ([`Session::pump_boot`]: `Ready`, a quiet channel, or
    /// [`BOOT_TIMEOUT`]).
    fn new(program: &P, options: &Options) -> (Self, Pump) {
        let (sender, receiver) = mpsc::channel(256);
        let mut session = Self {
            emulator: Emulator::new(sender, program, options.mode, options.viewport),
            receiver,
            home: options.home.clone(),
            shots: options.shots.clone(),
            viewport: options.viewport,
            scale: options.scale,
            mode: options.mode,
            timeout: options.timeout,
            shot_counter: 0,
            history: Vec::new(),
        };
        let boot = session.pump_boot(program);
        (session, boot)
    }

    /// Reboots the emulated application in place. With `wipe`, the
    /// sandbox's `.oryxis` directory is removed first so the app
    /// comes back in its first-run state (onboarding). Clears the
    /// instruction history.
    ///
    /// The old emulator (and its runtime) is dropped before the new
    /// one boots; on Unix the wipe also works while the old vault
    /// handle is still open, since unlinking open files is allowed.
    fn reset(&mut self, program: &P, wipe: bool) -> Result<Pump, String> {
        if wipe {
            let oryxis_dir = self.home.join(".oryxis");
            if oryxis_dir.exists() {
                std::fs::remove_dir_all(&oryxis_dir)
                    .map_err(|e| format!("wiping {}: {e}", oryxis_dir.display()))?;
            }
        }

        let (sender, receiver) = mpsc::channel(256);
        self.receiver = receiver;
        self.emulator = Emulator::new(sender, program, self.mode, self.viewport);
        self.history.clear();
        Ok(self.pump_boot(program))
    }

    /// Pumps a boot (first start or `reset`) until the app is ready,
    /// or until the channel has been QUIET for the per-instruction
    /// timeout, or until [`BOOT_TIMEOUT`] passes.
    ///
    /// The quiet exit is for a boot that opens a session: a restored
    /// tab dialled at launch (`restore_tabs_connect`), the landing on a
    /// live tab, a connect-at-launch host. Its stream lives as long as
    /// the session, so in Zen mode the emulator never counts its tasks
    /// down to zero and `Ready` never comes; before this, such a
    /// `reset` sat out the whole boot budget (120 s, twice in
    /// `restore-tabs-connect.ice`). Quiet, not elapsed: a boot that is
    /// still producing events (data load, the shell's first prompt) is
    /// never cut short, and a test that lowered `timeout` for its live
    /// session gets a reset that waits that long after the last event,
    /// the same deal every instruction after the open already has,
    /// under a floor: a boot has silent stretches an instruction does
    /// not (the vault open, the data load, the strip restored before
    /// the dial spawns), and a test's 500 ms would end it early on a
    /// loaded runner, with the next `expect` racing the boot. A plain
    /// boot still returns on `Ready`, in well under a second.
    fn pump_boot(&mut self, program: &P) -> Pump {
        let quiet = self.timeout.max(BOOT_QUIET_FLOOR);
        let deadline = Instant::now() + BOOT_TIMEOUT;
        let mut last_event = Instant::now();
        loop {
            match self.receiver.try_recv() {
                Ok(Event::Action(action)) => {
                    self.emulator.perform(program, action);
                    last_event = Instant::now();
                }
                Ok(Event::Ready) => return Pump::Ready,
                Ok(Event::Failed(instruction)) => return Pump::Failed(instruction),
                Err(TryRecvError::Closed) => return Pump::Closed,
                Err(TryRecvError::Empty) => {
                    let now = Instant::now();
                    if now >= deadline || now.duration_since(last_event) >= quiet {
                        return Pump::Timeout;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    /// Parses and executes one `.ice` instruction line, recording it
    /// in the session history when it actually ran.
    fn run_line(&mut self, program: &P, line: &str) -> RunOutcome {
        if let Some(target) = line.strip_prefix("click double ") {
            return self.run_double_click(program, line, target);
        }
        let instruction = match Instruction::parse(line) {
            Ok(instruction) => instruction,
            Err(error) => return RunOutcome::Parse(error.to_string()),
        };

        // A multi-character `type "text"` floods the bounded
        // per-subscription event channels: the emulator broadcasts
        // every interaction to subscriptions, and a live PTY tab
        // consumes its keystrokes there, so overflow silently DROPS
        // characters mid-string (a `printf` one-liner typed into bash
        // would lose random bytes and leave the shell at a `>`
        // continuation prompt). Feed literal text one character at a
        // time, draining the queue between characters so the channel
        // never fills; the original line is still recorded (and
        // replayed) as one instruction.
        use iced_test::instruction::{Interaction, Keyboard};
        if let Instruction::Interact(Interaction::Keyboard(Keyboard::Typewrite(text))) =
            &instruction
            && text.chars().count() > 1
        {
            let chars: Vec<char> = text.chars().collect();
            let last = chars.len() - 1;
            for (i, ch) in chars.into_iter().enumerate() {
                let single = Instruction::Interact(Interaction::Keyboard(
                    Keyboard::Typewrite(ch.to_string()),
                ));
                self.emulator.run(program, &single);
                if i < last {
                    self.drain(program);
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            let pump = self.pump_until_ready(program, self.timeout);
            // Per-character runs each emit their own Ready; sweep the
            // stragglers so the NEXT instruction's pump can't mistake
            // one for its own completion.
            self.drain(program);
            return match pump {
                Pump::Ready => {
                    self.history.push(instruction.to_string());
                    RunOutcome::Done
                }
                Pump::Timeout => {
                    self.history.push(instruction.to_string());
                    RunOutcome::Timeout
                }
                Pump::Failed(instruction) => RunOutcome::Failed(instruction),
                Pump::Closed => RunOutcome::Closed,
            };
        }

        // The running app draws a frame after every update, so the
        // pointer always lands on what was last drawn; the emulator only
        // draws when asked. That matters since iced pins a scrollable's
        // content translation to the LAST DRAWN frame for hit-testing: a
        // click right after a scroll (a settings search revealing its
        // row, a keynav jump) would otherwise be tested against the
        // offset from before the scroll and land on another widget.
        if let Instruction::Interact(Interaction::Mouse(_)) = &instruction {
            self.present_frame(program);
        }
        self.emulator.run(program, &instruction);
        match self.pump_until_ready(program, self.timeout) {
            Pump::Ready => {
                self.history.push(instruction.to_string());
                RunOutcome::Done
            }
            Pump::Timeout => {
                self.history.push(instruction.to_string());
                RunOutcome::Timeout
            }
            Pump::Failed(instruction) => RunOutcome::Failed(instruction),
            Pump::Closed => RunOutcome::Closed,
        }
    }

    /// `click double <target>`: both clicks of a double click, back to
    /// back on the same drawn frame, with no update in between: what a
    /// real double click looks like to a UI that draws once per frame.
    /// Two `click` lines cannot stand in for it: each draws a frame and
    /// waits for the app to settle first, so the gap between the presses
    /// is whatever that took, inside the system interval on a fast
    /// machine and outside it on a loaded CI runner. Recorded verbatim,
    /// so `save` replays it as one instruction.
    fn run_double_click(&mut self, program: &P, line: &str, target: &str) -> RunOutcome {
        let instruction = match Instruction::parse(&format!("click {target}")) {
            Ok(instruction) => instruction,
            Err(error) => return RunOutcome::Parse(error.to_string()),
        };
        self.present_frame(program);
        self.emulator.run(program, &instruction);
        self.emulator.run(program, &instruction);
        match self.pump_until_ready(program, self.timeout) {
            Pump::Ready => {
                self.history.push(line.to_owned());
                RunOutcome::Done
            }
            Pump::Timeout => {
                self.history.push(line.to_owned());
                RunOutcome::Timeout
            }
            Pump::Failed(instruction) => RunOutcome::Failed(instruction),
            Pump::Closed => RunOutcome::Closed,
        }
    }

    /// A path named by a test: `~/` is the sandbox's home, so it names a
    /// file inside it, never one of the machine running the harness.
    fn sandbox_path(&self, path: String) -> PathBuf {
        match path.strip_prefix("~/") {
            Some(rest) => self.home.join(rest),
            None => PathBuf::from(path),
        }
    }

    /// Draws one frame and discards it, which is what the windowed shell
    /// does after every update. See the pointer branch of [`run_line`].
    fn present_frame(&mut self, program: &P) {
        let theme = self
            .emulator
            .theme(program)
            .unwrap_or_else(|| <P::Theme as theme::Base>::default(theme::Mode::None));
        let _ = self.emulator.screenshot(program, &theme, self.scale);
    }

    /// Delivers a synthesized OS drag-and-drop message (issue #167):
    /// `hover` / `leave` for the drag feedback, or a quoted path for
    /// the drop itself (repeat for a multi-file gesture; the app's own
    /// debounce coalesces them exactly as it does real drops). See
    /// [`OsEventMessages`] for why this exists.
    fn os_drop(&mut self, program: &P, rest: &str) -> Result<(), String>
    where
        P::Message: OsEventMessages,
    {
        let message = match rest.trim() {
            "hover" => P::Message::file_hovered(),
            "leave" => P::Message::files_hovered_left(),
            raw => {
                let path = parse_quoted(raw).ok_or_else(|| {
                    "drop wants hover, leave or a quoted path: drop \"/tmp/x\"".to_string()
                })?;
                P::Message::file_dropped(self.sandbox_path(path))
            }
        };
        self.emulator.update(program, message);
        // `update` emits no Ready; sweep whatever tasks it queued (the
        // drop debounce, the upload stream) so they run before the
        // driver's next command reads the outcome.
        self.drain(program);
        Ok(())
    }

    /// Records a harness line (`settle`, `wait`, `timeout`,
    /// `screenshot`) in the session history so `save_ice` writes a
    /// test the batch runner replays with the same pacing. Instruction
    /// lines record themselves in [`Session::run_line`].
    fn record(&mut self, line: impl Into<String>) {
        self.history.push(line.into());
    }

    /// Serializes the session history as an `.ice` test file and
    /// writes it to `path`, returning the content.
    fn save_ice(&self, path: &std::path::Path) -> Result<String, String> {
        use std::fmt::Write as _;

        if self.history.is_empty() {
            return Err("no instructions recorded yet".into());
        }

        let mut content = String::new();
        let _ = writeln!(
            content,
            "viewport: {}x{}",
            self.viewport.width as u32, self.viewport.height as u32
        );
        let _ = writeln!(content, "mode: {}", self.mode);
        let _ = writeln!(content, "-----");
        for instruction in &self.history {
            let _ = writeln!(content, "{instruction}");
        }

        std::fs::write(path, &content).map_err(|e| format!("writing {}: {e}", path.display()))?;
        Ok(content)
    }

    /// Pumps the event channel, performing emulator actions, until a
    /// Ready/Failed for the in-flight instruction arrives or the
    /// timeout passes. Mirrors the loop in `iced_test::run`, with a
    /// deadline so a hung task hands control back to the driver.
    fn pump_until_ready(&mut self, program: &P, timeout: Duration) -> Pump {
        let deadline = Instant::now() + timeout;
        loop {
            match self.receiver.try_recv() {
                Ok(Event::Action(action)) => self.emulator.perform(program, action),
                Ok(Event::Ready) => return Pump::Ready,
                Ok(Event::Failed(instruction)) => return Pump::Failed(instruction),
                Err(TryRecvError::Closed) => return Pump::Closed,
                Err(TryRecvError::Empty) => {
                    if Instant::now() >= deadline {
                        return Pump::Timeout;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    /// Single pass over whatever is already queued. Stale
    /// Ready/Failed events (an earlier timed-out instruction finally
    /// settling) are deliberately dropped here so they can't be
    /// mistaken for the *next* instruction's completion.
    fn drain(&mut self, program: &P) {
        while let Ok(event) = self.receiver.try_recv() {
            if let Event::Action(action) = event {
                self.emulator.perform(program, action);
            }
        }
    }

    /// Pumps for a fixed wall-clock duration. `false` when the
    /// emulator channel closed on the way.
    fn wait(&mut self, program: &P, duration: Duration) -> bool {
        let deadline = Instant::now() + duration;
        loop {
            match self.receiver.try_recv() {
                Ok(Event::Action(action)) => self.emulator.perform(program, action),
                Ok(_) => {}
                Err(TryRecvError::Closed) => return false,
                Err(TryRecvError::Empty) => {
                    if Instant::now() >= deadline {
                        return true;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    /// `wait "Text"`: pumps until a drawn text reads exactly `needle`
    /// (what `expect` matches), failing once [`WAIT_TEXT_FLOOR`] or
    /// the per-instruction timeout, whichever is longer, has passed.
    /// Returns how long it took.
    ///
    /// The sync point for work that runs OFF the event stream. A task
    /// blocked on a thread (the first local shell's one-time scan of
    /// `PATH`) sends nothing until it ends, so `settle` takes its
    /// silence for the end of the work, and in Zen mode with a lowered
    /// `timeout` (any test about to open a shell) nothing else waits
    /// for it either. Its own deadline, not `timeout`: that is 500 ms
    /// exactly where this is needed.
    fn wait_for_text(&mut self, program: &P, needle: &str) -> Result<Duration, String> {
        let start = Instant::now();
        let limit = self.timeout.max(WAIT_TEXT_FLOOR);
        loop {
            if self.texts(program)?.iter().any(|(text, _)| text == needle) {
                return Ok(start.elapsed());
            }
            if start.elapsed() >= limit {
                return Err(format!("{needle:?} was not drawn within {} ms", limit.as_millis()));
            }
            if !self.wait(program, WAIT_TEXT_POLL) {
                return Err("emulator channel closed".to_owned());
            }
        }
    }

    /// Pumps until the channel stays quiet for `idle` (capped at
    /// `cap` total), a pragmatic "let the async dust settle".
    fn settle(&mut self, program: &P, idle: Duration, cap: Duration) {
        let start = Instant::now();
        let mut last_event = Instant::now();
        loop {
            match self.receiver.try_recv() {
                Ok(event) => {
                    if let Event::Action(action) = event {
                        self.emulator.perform(program, action);
                    }
                    last_event = Instant::now();
                }
                Err(TryRecvError::Closed) => return,
                Err(TryRecvError::Empty) => {
                    let now = Instant::now();
                    if now.duration_since(last_event) >= idle || now.duration_since(start) >= cap
                    {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    /// `windows` and `window <n> [at (x, y)]`: the emulated desktop.
    ///
    /// The emulator draws and instructs ONE window, the focused one. A
    /// window the app opens takes the focus, the way it does on a
    /// desktop; `window <n>` gives it to the n-th open window (1-based,
    /// in the order they were opened), and `window <n> at (x, y)` moves
    /// that window on the emulated screen, as a user dragging it would.
    /// Both reach the app as the window events the shell would send.
    ///
    /// A held mouse button stays with the window it was pressed in: its
    /// `move` and `release` are delivered there, in THAT window's
    /// coordinates, even after another window took the focus. That is
    /// what a real pointer does, and it is what lets a test drag a tab
    /// out of one window and drop it on another.
    /// `pane blank "Label"`: see [`OsEventMessages::blank_pane`].
    fn pane_command(&mut self, program: &P, rest: &str) -> Result<(), String>
    where
        P::Message: OsEventMessages,
    {
        let rest = rest.trim();
        if let Some(assertion) = rest.strip_prefix("pixel ") {
            let (at, rgba) = parse_pixel_assertion(assertion)
                .ok_or_else(|| "pane pixel wants (x, y) or any, then is #rrggbb".to_string())?;
            return rdp_test_pixel(at, rgba);
        }
        let message = if let Some(args) = rest.strip_prefix("rdp host") {
            let spec = parse_rdp_host(args.trim()).ok_or_else(|| {
                "pane rdp host wants a quoted label, then optionally password \"text\" or no password, then optionally via ssh \"user@host:port\"".to_string()
            })?;
            if std::env::var_os("ORYXIS_RDP_TEST_SERVER").is_none() {
                return Err("pane rdp host needs ORYXIS_RDP_TEST_SERVER (crates/oryxis-rdp/test-server)".to_string());
            }
            P::Message::rdp_host(spec.label, spec.password, spec.via_ssh)
        } else if let Some(args) = rest.strip_prefix("vnc host") {
            let spec = parse_vnc_host(args.trim())
                .ok_or_else(|| "pane vnc host wants a quoted label, then optionally no password, open, files or machine, then optionally via ssh \"user@host:port\"".to_string())?;
            let (variable, what) = match spec.server {
                VncTestServer::Xvnc => ("ORYXIS_VNC_TEST_XVNC", "pane vnc host needs ORYXIS_VNC_TEST_XVNC (TigerVNC's Xvnc)"),
                VncTestServer::Files => (
                    "ORYXIS_VNC_TEST_TIGHTFT",
                    "pane vnc host files needs ORYXIS_VNC_TEST_TIGHTFT (crates/oryxis-vnc/tests/servers/tightft-server.c)",
                ),
                VncTestServer::Machine => ("ORYXIS_VNC_TEST_QEMU", "pane vnc host machine needs ORYXIS_VNC_TEST_QEMU (qemu-system-x86_64)"),
            };
            if std::env::var_os(variable).is_none() {
                return Err(what.to_string());
            }
            P::Message::vnc_host(spec)
        } else if rest == "rdp drop" {
            drop_rdp_test_connections()?;
            self.drain(program);
            return Ok(());
        } else if rest == "rdp" {
            // Fail here, as itself, rather than as the next assertion.
            if std::env::var_os("ORYXIS_RDP_TEST_SERVER").is_none() {
                return Err("pane rdp needs ORYXIS_RDP_TEST_SERVER (crates/oryxis-rdp/test-server)".to_string());
            }
            P::Message::embedded_desktop()
        } else {
            let label = rest
                .strip_prefix("blank")
                .and_then(|r| parse_quoted(r.trim()))
                .ok_or_else(|| {
                    "pane wants rdp, rdp host \"Label\", vnc host \"Label\", pixel (x, y) is #rrggbb, or blank and a quoted label: pane blank \"Label\"".to_string()
                })?;
            P::Message::blank_pane(label)
        };
        self.emulator.update(program, message);
        self.drain(program);
        Ok(())
    }

    fn window_command(&mut self, program: &P, list: bool, rest: &str) -> Result<String, String> {
        let windows = self.emulator.windows();
        if list {
            let lines: Vec<String> = windows
                .iter()
                .enumerate()
                .map(|(i, w)| {
                    format!(
                        "window {} @ ({:.0}, {:.0}) {:.0}x{:.0}{}",
                        i + 1,
                        w.position.x,
                        w.position.y,
                        w.size.width,
                        w.size.height,
                        if w.focused { " focused" } else { "" },
                    )
                })
                .collect();
            return Ok(lines.join("\n== "));
        }
        let (index, place) = match rest.split_once(char::is_whitespace) {
            Some((index, place)) => (index, Some(place.trim())),
            None => (rest, None),
        };
        let usage = "window wants an index, optionally a place: window 2 / window 2 at (40, 60)";
        let n: usize = index.parse().map_err(|_| usage.to_owned())?;
        let target = n
            .checked_sub(1)
            .and_then(|i| windows.get(i))
            .ok_or_else(|| format!("no window {n} ({} open)", windows.len()))?;
        match place {
            None => {
                self.emulator.focus(target.id);
            }
            Some(place) => {
                let point = place
                    .strip_prefix("at")
                    .map(str::trim)
                    .and_then(|p| p.strip_prefix('('))
                    .and_then(|p| p.strip_suffix(')'))
                    .and_then(|p| p.split_once(','))
                    .and_then(|(x, y)| {
                        Some(iced::Point::new(x.trim().parse().ok()?, y.trim().parse().ok()?))
                    })
                    .ok_or_else(|| usage.to_owned())?;
                self.emulator.place(target.id, point);
            }
        }
        // The window events are delivered through the subscriptions:
        // let the app answer them before the next line runs.
        self.settle(program, Duration::from_millis(60), Duration::from_secs(5));
        Ok("ok".to_owned())
    }

    /// The `clipboard` family, shared by the ctl / REPL front-end and the
    /// batch runner so a committed `.ice` behaves exactly like a live
    /// session:
    ///
    /// - `clipboard` reports the emulated clipboard
    /// - `clipboard "text"` seeds it (`\n` escapes for multi-line content)
    /// - `clipboard is "text"` ASSERTS it, which is what makes copy paths
    ///   testable at all: the app's copies go through the iced runtime, so
    ///   they land in the emulated clipboard where a test can see them.
    ///
    /// A `primary` right after the verb addresses the emulated PRIMARY
    /// selection instead (`clipboard primary is "text"`), the separate
    /// buffer the terminal publishes selections to on X11 / Wayland.
    ///
    /// `Ok(line)` is the response to print, `Err(reason)` a failed assert or
    /// a syntax error (the batch runner turns either into a test failure).
    fn clipboard_command(&mut self, rest: &str) -> Result<String, String> {
        let (primary, rest) = match rest.strip_prefix("primary") {
            Some(rest) if rest.is_empty() || rest.starts_with(char::is_whitespace) => {
                (true, rest.trim())
            }
            _ => (false, rest),
        };
        let slot = if primary {
            self.emulator.clipboard_primary()
        } else {
            self.emulator.clipboard()
        };
        let current = match slot {
            Some(clipboard::Content::Text(text)) => Some(text.clone()),
            _ => None,
        };
        let (verb, arg) = match rest.split_once(char::is_whitespace) {
            Some((verb, arg)) => (verb, arg.trim()),
            None => (rest, ""),
        };
        if verb == "is" {
            let want = parse_quoted(arg)
                .map(|text| commands::unescape_clipboard(&text))
                .ok_or_else(|| {
                    "clipboard is wants a quoted string: clipboard is \"text\"".to_string()
                })?;
            return match current {
                Some(text) if text == want => Ok("ok".into()),
                Some(text) => Err(format!("clipboard is {want:?}, got {text:?}")),
                None => Err(format!("clipboard is {want:?}, got nothing")),
            };
        }
        let label = if primary { "clipboard primary" } else { "clipboard" };
        // What a file manager's Copy leaves: a file list and no text.
        if verb == "files" {
            let paths = parse_quoted_list(arg).ok_or_else(|| {
                format!("{label} files wants quoted paths: {label} files \"/a\" \"/b\"")
            })?;
            let paths = paths.into_iter().map(|p| self.sandbox_path(p)).collect();
            let content = Some(clipboard::Content::Files(paths));
            if primary {
                self.emulator.set_clipboard_primary(content);
            } else {
                self.emulator.set_clipboard(content);
            }
            return Ok("ok".into());
        }
        if rest.is_empty() {
            let slot = if primary {
                self.emulator.clipboard_primary()
            } else {
                self.emulator.clipboard()
            };
            return Ok(match slot {
                Some(clipboard::Content::Text(text)) => format!("{label} {text:?}"),
                Some(clipboard::Content::Html(html)) => format!("{label} html {html:?}"),
                Some(clipboard::Content::Files(files)) => format!("{label} files {files:?}"),
                Some(_) => format!("{label} <non-text content>"),
                None => format!("{label} empty"),
            });
        }
        // The wire protocol is line-based, so multi-line content (PEM blocks)
        // rides in as `\n` escapes.
        let text = parse_quoted(rest)
            .map(|text| commands::unescape_clipboard(&text))
            .ok_or_else(|| format!("{label} wants a quoted string: {label} \"secret\""))?;
        let content = Some(clipboard::Content::Text(text));
        if primary {
            self.emulator.set_clipboard_primary(content);
        } else {
            self.emulator.set_clipboard(content);
        }
        Ok("ok".into())
    }

    /// Renders the current UI straight from the emulator's own
    /// renderer and widget-state cache (scroll offsets, focus,
    /// carets all included), writes it as a PNG under the shots
    /// directory and returns both the path and the encoded bytes.
    fn screenshot(&mut self, program: &P, name: &str) -> Result<(PathBuf, Vec<u8>), String> {
        self.shot_counter += 1;
        let name = if name.is_empty() {
            format!("shot-{:04}", self.shot_counter)
        } else {
            sanitize_name(name)
        };

        let theme = self
            .emulator
            .theme(program)
            .unwrap_or_else(|| <P::Theme as theme::Base>::default(theme::Mode::None));
        let shot = self.emulator.screenshot(program, &theme, self.scale);

        let image =
            image::RgbaImage::from_raw(shot.size.width, shot.size.height, shot.rgba.to_vec())
                .ok_or("screenshot buffer size mismatch")?;
        let mut png = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(|e| e.to_string())?;

        let path = self.shots.join(format!("{name}.png"));
        std::fs::write(&path, &png).map_err(|e| e.to_string())?;
        Ok((path, png))
    }

    /// Collects every visible text widget with its bounds, sorted in
    /// reading order, from the emulator's live widget tree.
    fn texts(&mut self, program: &P) -> Result<Vec<(String, Rectangle)>, String> {
        let mut dump = DumpTexts::default();
        self.emulator.operate(program, &mut dump);

        let mut entries = dump.entries;
        entries.sort_by(|(_, a), (_, b)| {
            (a.y, a.x)
                .partial_cmp(&(b.y, b.x))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(entries)
    }
}

/// Widget-tree operation collecting every non-empty text with its
/// layout bounds.
#[derive(Default)]
struct DumpTexts {
    entries: Vec<(String, Rectangle)>,
}

impl Operation for DumpTexts {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<()>)) {
        operate(self);
    }

    fn text(
        &mut self,
        _id: Option<&Id>,
        bounds: Rectangle,
        state: &mut dyn iced::advanced::widget::operation::text::Text,
    ) {
        let text = state.text();
        let text = text.trim();
        if !text.is_empty() {
            self.entries.push((text.to_owned(), bounds));
        }
    }
}

fn format_text_entry(text: &str, bounds: Rectangle) -> String {
    format!(
        "text {text:?} @ ({x}, {y}) {w}x{h}",
        x = bounds.x.round(),
        y = bounds.y.round(),
        w = bounds.width.round(),
        h = bounds.height.round(),
    )
}

/// Extracts the payload of a double-quoted argument, tolerating an
/// unquoted single word for convenience.
fn parse_quoted(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if let Some(inner) = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')) {
        (!inner.is_empty()).then(|| inner.to_owned())
    } else {
        (!raw.is_empty() && !raw.contains('"')).then(|| raw.to_owned())
    }
}

/// Extracts every double-quoted argument of `raw`, in order (`order
/// "a" "b"`). `None` when something outside the quotes is not
/// whitespace, or when there are none.
fn parse_quoted_list(raw: &str) -> Option<Vec<String>> {
    let mut items = Vec::new();
    let mut rest = raw.trim();
    while !rest.is_empty() {
        let inner = rest.strip_prefix('"')?;
        let end = inner.find('"')?;
        if end == 0 {
            return None;
        }
        items.push(inner[..end].to_owned());
        rest = inner[end + 1..].trim_start();
    }
    (!items.is_empty()).then_some(items)
}

/// The `order "a" "b" ...` assertion: every needle is on screen exactly
/// once (an exact text match, so a needle cannot pass on a longer label
/// that contains it) and they read in the given order: top to bottom,
/// left to right within a row, two texts sharing a row when their
/// vertical spans overlap. What a reorder test needs: a mirrored (RTL)
/// strip lists its tabs in reverse, a side strip top to bottom.
fn check_order(entries: &[(String, Rectangle)], needles: &[String]) -> Result<(), String> {
    let mut found: Vec<(&str, Rectangle)> = Vec::new();
    for needle in needles {
        let hits: Vec<Rectangle> = entries
            .iter()
            .filter(|(text, _)| text == needle)
            .map(|(_, bounds)| *bounds)
            .collect();
        match hits.as_slice() {
            [bounds] => found.push((needle, *bounds)),
            [] => return Err(format!("{needle:?} is not on screen")),
            many => return Err(format!("{needle:?} is on screen {} times", many.len())),
        }
    }
    for pair in found.windows(2) {
        let ((a, ra), (b, rb)) = (pair[0], pair[1]);
        let same_row = ra.y < rb.y + rb.height && rb.y < ra.y + ra.height;
        let before = if same_row { ra.x < rb.x } else { ra.y < rb.y };
        if !before {
            return Err(format!(
                "{a:?} @ ({}, {}) does not come before {b:?} @ ({}, {})",
                ra.x.round(),
                ra.y.round(),
                rb.x.round(),
                rb.y.round(),
            ));
        }
    }
    Ok(())
}

/// Keeps screenshot names filesystem-safe.
fn sanitize_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_pixel_assertion_reads_its_point_and_colour() {
        use super::{parse_pixel_assertion, PixelAt};
        assert_eq!(parse_pixel_assertion("(20, 4) is #00ffff"), Some((PixelAt::Point(20, 4), [0, 255, 255, 255])));
        assert_eq!(parse_pixel_assertion("any is #8000FF"), Some((PixelAt::Anywhere, [128, 0, 255, 255])));
        assert_eq!(parse_pixel_assertion("(20, 4) is 00ffff"), None);
        assert_eq!(parse_pixel_assertion("any is #00ff"), None);
    }

    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn text_at(text: &str, x: f32, y: f32) -> (String, Rectangle) {
        (text.to_owned(), Rectangle { x, y, width: 40.0, height: 16.0 })
    }

    #[test]
    fn order_lists_quoted_needles() {
        assert_eq!(
            parse_quoted_list(r#""alpha"  "beta gamma" "x""#),
            Some(args(&["alpha", "beta gamma", "x"])),
        );
        assert_eq!(parse_quoted_list(r#""alpha" beta"#), None);
        assert_eq!(parse_quoted_list(r#""alpha" """#), None);
        assert_eq!(parse_quoted_list(""), None);
    }

    #[test]
    fn order_reads_rows_left_to_right_then_down() {
        let row = [text_at("beta", 300.0, 12.0), text_at("alpha", 100.0, 14.0), text_at("gamma", 500.0, 12.0)];
        assert_eq!(check_order(&row, &args(&["alpha", "beta", "gamma"])), Ok(()));
        assert!(check_order(&row, &args(&["beta", "alpha", "gamma"])).is_err());
        let column = [text_at("one", 10.0, 100.0), text_at("two", 10.0, 140.0)];
        assert_eq!(check_order(&column, &args(&["one", "two"])), Ok(()));
        assert!(check_order(&column, &args(&["two", "one"])).is_err());
    }

    #[test]
    fn order_wants_each_needle_exactly_once() {
        let twice = [text_at("alpha", 10.0, 10.0), text_at("alpha", 60.0, 10.0), text_at("alphabet", 120.0, 10.0)];
        assert!(check_order(&twice, &args(&["alpha"])).unwrap_err().contains("2 times"));
        assert!(check_order(&twice, &args(&["alph"])).unwrap_err().contains("not on screen"));
        assert_eq!(check_order(&twice, &args(&["alphabet"])), Ok(()));
    }

    /// Unwraps the emulator-booting variant.
    fn mode_options(parsed: Parsed) -> Options {
        match parsed {
            Parsed::Mode(options) => *options,
            _ => panic!("expected a harness mode"),
        }
    }

    #[test]
    fn no_harness_flags_means_normal_run() {
        assert!(matches!(
            parse(&args(&["--connect", "abc"])).unwrap(),
            Parsed::None
        ));
        assert!(matches!(parse(&[]).unwrap(), Parsed::None));
    }

    #[test]
    fn repl_mode_with_defaults() {
        let options = mode_options(parse(&args(&["--harness-repl"])).unwrap());
        assert!(matches!(options.frontend, Frontend::Repl));
        assert_eq!(options.viewport, Size::new(1200.0, 750.0));
        assert_eq!(options.mode, emulator::Mode::Zen);
    }

    #[test]
    fn mcp_mode_parses() {
        let options = mode_options(parse(&args(&["--harness-mcp"])).unwrap());
        assert!(matches!(options.frontend, Frontend::Mcp));
    }

    #[test]
    fn serve_mode_with_port() {
        let options = mode_options(parse(&args(&["--harness-serve"])).unwrap());
        assert!(matches!(options.frontend, Frontend::Serve(serve::DEFAULT_PORT)));

        let options =
            mode_options(parse(&args(&["--harness-serve", "--port", "7000"])).unwrap());
        assert!(matches!(options.frontend, Frontend::Serve(7000)));
    }

    #[test]
    fn ctl_swallows_the_rest_as_the_command() {
        match parse(&args(&["--harness-ctl", "click", "\"Keychain\""])).unwrap() {
            Parsed::Ctl { port, command } => {
                assert_eq!(port, serve::DEFAULT_PORT);
                assert_eq!(command.as_deref(), Some("click \"Keychain\""));
            }
            _ => panic!("expected ctl"),
        }
        // No command: the client reads stdin.
        match parse(&args(&["--harness-ctl"])).unwrap() {
            Parsed::Ctl { command, .. } => assert!(command.is_none()),
            _ => panic!("expected ctl"),
        }
        // Only --port may precede it.
        match parse(&args(&["--port", "7000", "--harness-ctl", "status"])).unwrap() {
            Parsed::Ctl { port, command } => {
                assert_eq!(port, 7000);
                assert_eq!(command.as_deref(), Some("status"));
            }
            _ => panic!("expected ctl"),
        }
        assert!(parse(&args(&["--harness-repl", "--harness-ctl", "x"])).is_err());
    }

    #[test]
    fn port_without_serve_or_ctl_is_an_error() {
        assert!(parse(&args(&["--harness-repl", "--port", "7000"])).is_err());
        assert!(parse(&args(&["--port", "7000"])).is_err());
    }

    #[test]
    fn run_mode_takes_a_directory_and_flags() {
        let options = mode_options(
            parse(&args(&[
                "--harness-run",
                "tests/e2e",
                "--viewport",
                "800x600",
                "--mode",
                "immediate",
            ]))
            .unwrap(),
        );
        assert!(matches!(
            &options.frontend,
            Frontend::Batch(dir) if dir == std::path::Path::new("tests/e2e")
        ));
        assert_eq!(options.viewport, Size::new(800.0, 600.0));
        assert_eq!(options.mode, emulator::Mode::Immediate);
    }

    #[test]
    fn harness_flags_without_a_mode_are_an_error() {
        assert!(parse(&args(&["--home", "/tmp/x"])).is_err());
        assert!(parse(&args(&["--harness-shard", "1/2"])).is_err());
    }

    #[test]
    fn a_shard_is_one_slice_of_a_batch_run() {
        let options =
            mode_options(parse(&args(&["--harness-run", "d", "--harness-shard", "2/3"])).unwrap());
        assert_eq!(options.shard, Some(Shard { index: 2, count: 3 }));
        // Only the batch runner has a list to slice.
        assert!(parse(&args(&["--harness-repl", "--harness-shard", "1/2"])).is_err());
        assert!(parse(&args(&["--harness-serve", "--harness-shard", "1/2"])).is_err());
        for bad in ["0/3", "4/3", "1/0", "2", "a/b", "1/"] {
            assert!(
                parse(&args(&["--harness-run", "d", "--harness-shard", bad])).is_err(),
                "{bad:?} parsed"
            );
        }
    }

    #[test]
    fn shards_partition_the_sorted_list_round_robin() {
        let shards: Vec<Shard> = (1..=3).map(|i| Shard::parse(&format!("{i}/3")).unwrap()).collect();
        for position in 0..10 {
            let holders: Vec<usize> = shards
                .iter()
                .filter(|s| s.holds(position))
                .map(|s| s.index)
                .collect();
            assert_eq!(holders, vec![position % 3 + 1], "position {position}");
        }
        let whole = Shard::parse("1/1").unwrap();
        assert!((0..10).all(|p| whole.holds(p)));
    }

    #[test]
    fn frontends_are_mutually_exclusive() {
        assert!(parse(&args(&["--harness-repl", "--harness-run", "d"])).is_err());
        assert!(parse(&args(&["--harness-repl", "--harness-mcp"])).is_err());
        assert!(parse(&args(&["--harness-mcp", "--harness-run", "d"])).is_err());
        assert!(parse(&args(&["--harness-serve", "--harness-repl"])).is_err());
    }

    #[test]
    fn quoted_parsing() {
        assert_eq!(parse_quoted("\"New Host\""), Some("New Host".into()));
        assert_eq!(parse_quoted("Hosts"), Some("Hosts".into()));
        assert_eq!(parse_quoted(""), None);
    }
}
