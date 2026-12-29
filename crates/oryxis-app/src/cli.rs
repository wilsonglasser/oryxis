//! The command line of the app (issues #346 and #347).
//!
//! Parsed once, before anything touches the disk, so a mistyped value is an
//! error on the terminal instead of a window that ignored it. The options
//! that mirror a setting last for the run and never write it: the setting is
//! what the next plain start goes back to.

use std::sync::OnceLock;

/// What `--help` prints.
pub const HELP: &str = "\
Usage: oryxis [OPTIONS] [USER@HOST[:PORT]]

Connects to USER@HOST in a tab, in the window already open if there is one.
Without it, just opens the app.

Options:
  -t, --title <NAME>        Name of the tab USER@HOST opens
      --connect <ID>        Open a saved host, by its id
      --render-mode <MODE>  Graphics renderer for this run: auto, opengl or
                            software (no graphics card)
      --performance-mode    Turn Performance mode on for this run
      --offline             Turn Offline mode on for this run
      --debug-log           Write the debug log for the whole run
  -h, --help                Show this help

--render-mode, --performance-mode and --offline do not change the settings.
They reach a window this command opens, not one that was already open.
";

/// The renderer a launch asks for: the choices of Settings > Interface >
/// Graphics renderer, by the names the setting is stored under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderMode {
    Auto,
    OpenGl,
    Software,
}

impl RenderMode {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "opengl" => Some(Self::OpenGl),
            "software" => Some(Self::Software),
            _ => None,
        }
    }

    /// The value of the `renderer_backend` setting it stands for.
    pub fn setting(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::OpenGl => "opengl",
            Self::Software => "software",
        }
    }
}

/// A parsed command line.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Cli {
    pub help: bool,
    pub title: Option<String>,
    pub connect: Option<uuid::Uuid>,
    pub render_mode: Option<RenderMode>,
    pub performance_mode: bool,
    pub offline: bool,
    pub debug_log: bool,
    /// Read the master password from stdin and unlock the vault with it.
    pub inherit_vault: bool,
    /// This process replaces another one, which is still closing.
    pub relaunch: bool,
    /// An `oryxis://` or `ssh://` link the system handed over, unchecked.
    pub link: Option<String>,
    /// Canonical-looking `user@host[:port]`.
    pub target: Option<String>,
    /// Options nobody knows. Not an error: a shortcut made by a newer
    /// version, or an argument the system adds, must still open the app.
    pub unknown: Vec<String>,
}

/// The run-only options of this process, for the code that applies them.
static RUN: OnceLock<Cli> = OnceLock::new();

/// Publish the command line of this process.
pub fn install(cli: Cli) {
    let _ = RUN.set(cli);
}

/// `--offline` was given.
pub fn offline() -> bool {
    RUN.get().is_some_and(|cli| cli.offline)
}

/// `--performance-mode` was given.
pub fn performance_mode() -> bool {
    RUN.get().is_some_and(|cli| cli.performance_mode)
}

/// The options a restart of the app by itself has to keep. The renderer is
/// not one of them: that restart is how a newly picked one is applied.
pub fn kept_on_restart() -> impl Iterator<Item = &'static str> {
    [
        ("--offline", offline()),
        ("--performance-mode", performance_mode()),
    ]
    .into_iter()
    .filter_map(|(flag, on)| on.then_some(flag))
}

/// Parse the arguments after the program's name.
///
/// `Err` is the message to show: an option that takes a value and got none,
/// or one it does not know.
pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Cli, String> {
    let mut cli = Cli::default();
    let mut args = args.into_iter().peekable();

    while let Some(arg) = args.next() {
        // `--option=value`, for the ones that take a value.
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value))
                if matches!(flag, "--title" | "--connect" | "--render-mode") =>
            {
                (flag, Some(value.to_string()))
            }
            _ => (arg.as_str(), None),
        };
        // The value is consumed with its option, so one that reads like
        // `root@db` is never taken for the host. Another option in its
        // place means that it was forgotten.
        let mut value = |what: &str| {
            inline
                .clone()
                .or_else(|| args.next_if(|next| !next.starts_with("--")))
                .filter(|value| !value.is_empty())
                .ok_or_else(|| format!("{flag} needs {what}"))
        };

        match flag {
            "-h" | "--help" => cli.help = true,
            "-t" | "--title" => {
                cli.title = crate::deep_link::clean_title(&value("a name")?);
            }
            "--connect" => {
                let value = value("the id of a saved host")?;
                let id = uuid::Uuid::parse_str(&value)
                    .map_err(|_| format!("--connect: \"{value}\" is not the id of a saved host"))?;
                cli.connect = Some(id);
            }
            "--render-mode" => {
                const MODES: &str = "auto, opengl or software";
                let value = value(MODES)?;
                let mode = RenderMode::parse(&value)
                    .ok_or_else(|| format!("--render-mode: \"{value}\" is not {MODES}"))?;
                cli.render_mode = Some(mode);
            }
            "--performance-mode" => cli.performance_mode = true,
            "--offline" => cli.offline = true,
            "--debug-log" => cli.debug_log = true,
            "--inherit-vault" => cli.inherit_vault = true,
            "--relaunch" => cli.relaunch = true,
            url if url.starts_with("oryxis://") || url.starts_with("ssh://") => {
                cli.link = Some(arg);
            }
            // The `@` is REQUIRED, which is both the documented shape and
            // what keeps a file manager's `%u` (the desktop entry passes
            // one) from turning a double-clicked file name into a connect
            // attempt. Only the first positional counts.
            target if !target.starts_with('-') => {
                if cli.target.is_none()
                    && target.contains('@')
                    && oryxis_core::ssh_target::SshTarget::parse(target).is_some()
                {
                    cli.target = Some(arg);
                }
            }
            _ => cli.unknown.push(arg),
        }
    }
    Ok(cli)
}

/// Let `--help` and an error reach the terminal the app was started from: on
/// Windows a graphical program is born without one.
#[cfg(windows)]
fn attach_terminal() -> bool {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

    // SAFETY: no pointers; it fails when the parent has no console.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) != 0 }
}

/// Print the help and leave.
pub fn exit_with_help() -> ! {
    #[cfg(windows)]
    if !attach_terminal() {
        message_box(HELP, false);
        std::process::exit(0);
    }
    print!("{HELP}");
    std::process::exit(0);
}

/// Say what is wrong with the command line and leave.
pub fn exit_with_error(error: &str) -> ! {
    let text = format!("oryxis: {error}\nTry 'oryxis --help'.");
    // Started from a shortcut: without a terminal the program would just
    // not open.
    #[cfg(windows)]
    if !attach_terminal() {
        message_box(&text, true);
        std::process::exit(2);
    }
    eprintln!("{text}");
    std::process::exit(2);
}

#[cfg(windows)]
fn message_box(text: &str, error: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MessageBoxW,
    };

    let wide = |text: &str| -> Vec<u16> { text.encode_utf16().chain([0]).collect() };
    let (text, title) = (wide(text), wide("Oryxis"));
    let icon = if error { MB_ICONERROR } else { MB_ICONINFORMATION };
    // SAFETY: both strings end in a zero and outlive the call.
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | icon);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Cli, String> {
        parse(args.iter().map(ToString::to_string))
    }

    #[test]
    fn several_options_and_a_host() {
        let cli = run(&[
            "--offline",
            "--render-mode",
            "software",
            "--performance-mode",
            "-t",
            "root@db",
            "user@bastion:2222",
        ])
        .unwrap();
        assert!(cli.offline && cli.performance_mode);
        assert_eq!(cli.render_mode, Some(RenderMode::Software));
        assert_eq!(cli.title.as_deref(), Some("root@db"));
        assert_eq!(cli.target.as_deref(), Some("user@bastion:2222"));
        assert!(cli.unknown.is_empty());
    }

    #[test]
    fn a_value_may_follow_an_equals_sign() {
        let cli = run(&["--title=a=b", "--render-mode=opengl"]).unwrap();
        assert_eq!(cli.title.as_deref(), Some("a=b"));
        assert_eq!(cli.render_mode, Some(RenderMode::OpenGl));
    }

    #[test]
    fn a_wrong_value_is_an_error_and_never_a_host() {
        assert_eq!(
            run(&["--render-mode", "user@host"]).unwrap_err(),
            "--render-mode: \"user@host\" is not auto, opengl or software"
        );
        assert!(run(&["--render-mode", "Software"]).is_err());
        assert!(run(&["--connect", "abc"]).is_err());
    }

    #[test]
    fn a_missing_value_is_an_error() {
        assert_eq!(
            run(&["--render-mode"]).unwrap_err(),
            "--render-mode needs auto, opengl or software"
        );
        // Not the name "--offline".
        assert_eq!(run(&["--title", "--offline"]).unwrap_err(), "--title needs a name");
        assert!(run(&["--render-mode="]).is_err());
    }

    #[test]
    fn what_the_system_adds_still_opens_the_app() {
        // A file manager's `%u`, macOS's process number, a newer option.
        let cli = run(&["/home/me/notes.txt", "-psn_0_1", "--from-the-future"]).unwrap();
        assert_eq!(cli.target, None);
        assert_eq!(cli.unknown, ["-psn_0_1", "--from-the-future"]);
    }

    #[test]
    fn links_and_hosts_are_told_apart() {
        let cli = run(&["ssh://user@host"]).unwrap();
        assert_eq!((cli.link.as_deref(), cli.target), (Some("ssh://user@host"), None));
        let cli = run(&["a@first", "b@second"]).unwrap();
        assert_eq!(cli.target.as_deref(), Some("a@first"));
    }

    #[test]
    fn the_help_lists_every_option() {
        for flag in [
            "--title", "--connect", "--render-mode", "--performance-mode", "--offline",
            "--debug-log", "--help",
        ] {
            assert!(HELP.contains(flag), "{flag}");
        }
        for mode in [RenderMode::Auto, RenderMode::OpenGl, RenderMode::Software] {
            assert_eq!(RenderMode::parse(mode.setting()), Some(mode));
            assert!(HELP.contains(mode.setting()));
        }
    }
}
