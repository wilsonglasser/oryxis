//! Pure utility functions, no UI, no state.

/// `~` / `~/rest` against the OS home directory. Only a LEADING `~` on
/// its own path segment expands (`~user` is another user's home, which
/// we cannot resolve portably, and a `~` anywhere else is a literal
/// character in a filename). Falls through unchanged when there is no
/// home directory to expand against.
///
/// Shared by every field that takes a TYPED path rather than a picked
/// one (the folder-sync snapshot directory, a local host's start
/// folder): `~/work` is what a person writes, and without this it
/// resolves to a literal `./~` that exists nowhere.
pub(crate) fn expand_home(input: &str) -> std::path::PathBuf {
    use std::path::PathBuf;
    let rest = match input.strip_prefix('~') {
        Some("") => "",
        Some(rest) if rest.starts_with(['/', '\\']) => &rest[1..],
        _ => return PathBuf::from(input),
    };
    match dirs::home_dir() {
        Some(home) if rest.is_empty() => home,
        Some(home) => home.join(rest),
        None => PathBuf::from(input),
    }
}

/// File-name-safe version of a label (ASCII alphanumerics, `-`, `_`;
/// everything else collapses to `_`, capped at 48 chars). Used by the
/// command-history and session-recording exports.
pub(crate) fn sanitize_file_stem(label: &str) -> String {
    let mut s: String = label
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    s.truncate(48);
    if s.is_empty() {
        s.push('_');
    }
    // A leading dash would make the file name an OPTION to `cat`, `tail`
    // and everything else the file exists to be handed to.
    if s.starts_with('-') {
        s.replace_range(0..1, "_");
    }
    s
}

/// Display label + unique local temp path for an edit-in-place download
/// (SFTP "Edit" / "Open with"). The label is the remote basename,
/// verbatim. The temp file name swaps out characters that are path
/// separators or reserved on any supported OS: a remote Unix file name
/// may legally contain `\`, `:` or `"`, which on Windows would split the
/// path or fail the write, and `\` would even escape the temp dir via
/// `Path::join`. Non-ASCII stays intact so the name the editor shows
/// remains recognizable. A UUID tag keeps concurrent edits of same-named
/// files apart; long names truncate keeping the extension so the OS
/// name-length limit (255) is never hit and file-type association works.
pub(crate) fn edit_temp_file(remote_path: &str) -> (String, std::path::PathBuf) {
    let label = remote_path
        .rsplit('/')
        .find(|s| !s.is_empty())
        .unwrap_or(remote_path)
        .to_string();
    let mut safe: String = label
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if (c as u32) < 0x20 => '_',
            c => c,
        })
        .collect();
    const MAX_CHARS: usize = 120;
    if safe.chars().count() > MAX_CHARS {
        // Keep a short extension on the truncated name: the earliest dot
        // whose suffix fits 16 bytes, so ".tar.gz" survives whole.
        let ext: String = safe
            .char_indices()
            .filter(|&(_, c)| c == '.')
            .map(|(i, _)| i)
            .find(|&i| safe.len() - i <= 16)
            .map(|i| safe[i..].to_string())
            .unwrap_or_default();
        safe = safe
            .chars()
            .take(MAX_CHARS - ext.chars().count())
            .collect::<String>()
            + &ext;
    }
    if safe.is_empty() {
        safe.push('_');
    }
    let temp_path = std::env::temp_dir().join(format!("oryxis-{}-{}", uuid::Uuid::new_v4(), safe));
    (label, temp_path)
}

/// Parse a comma-separated tag field: trim, drop empties, dedup
/// case-insensitively while keeping the first spelling and the typed
/// order. Shared by the snippet and host editors.
pub(crate) fn parse_tags(input: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in input.split(',') {
        let tag = raw.trim();
        if tag.is_empty() {
            continue;
        }
        if !out.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
            out.push(tag.to_string());
        }
    }
    out
}

/// `text` cut to at most `max` characters, with "..." when it was cut.
/// Counts characters, never bytes: a byte index can fall inside a
/// multi-byte character (an accent, a CJK glyph) and slicing there panics.
pub(crate) fn elide_chars(text: &str, max: usize) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(max).collect();
    if chars.next().is_some() { format!("{head}...") } else { head }
}

/// Snippet variable placeholders: `{name}` / `{name:default}` where
/// `name` starts with a letter or `_` and continues with `[\w-]`.
/// Deliberately narrow so shell text never trips it: `${VAR}` (the
/// brace is preceded by `$`), `{}` (find/awk, empty name), `{print $1}`
/// (spaces / `$` in the name) all pass through untouched. Returns the
/// distinct placeholders in first-appearance order, first default wins.
pub(crate) fn snippet_placeholders(body: &str) -> Vec<(String, String)> {
    let bytes = body.as_bytes();
    let mut out: Vec<(String, String)> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'{' || (i > 0 && bytes[i - 1] == b'$') {
            i += 1;
            continue;
        }
        let Some(close_rel) = body[i + 1..].find('}') else { break };
        let inner = &body[i + 1..i + 1 + close_rel];
        let (name, default) = match inner.split_once(':') {
            Some((n, d)) => (n, d),
            None => (inner, ""),
        };
        let valid = !name.is_empty()
            && name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if valid {
            if !out.iter().any(|(n, _)| n == name) {
                out.push((name.to_string(), default.to_string()));
            }
            i += close_rel + 2;
        } else {
            i += 1;
        }
    }
    out
}

/// The placeholders a login script references, in first-appearance
/// order across its steps. Same grammar as snippet variables, reused
/// deliberately: a user who has met `{name}` in a snippet already knows
/// this syntax, and the parser is the one that has been proven not to
/// trip over shell text.
///
/// Only the parts a user can type are scanned. A `Secret` step carries
/// a reference, not text, so a credential can never become a variable
/// no matter what the script says.
pub(crate) fn login_script_placeholders(
    steps: &[oryxis_core::login_script::LoginStep],
) -> Vec<(String, String)> {
    use oryxis_core::login_script::{ExpectPattern, SendPayload};
    let mut out: Vec<(String, String)> = Vec::new();
    for step in steps {
        let mut scan = |text: &str| {
            for (name, default) in snippet_placeholders(text) {
                if !out.iter().any(|(n, _)| *n == name) {
                    out.push((name, default));
                }
            }
        };
        match &step.expect {
            Some(ExpectPattern::Suffix(s)) => scan(s),
            // A regex can legitimately contain braces (`a{2,3}`), and
            // the placeholder grammar rejects those shapes, so scanning
            // it is safe and lets a pattern vary per host.
            Some(ExpectPattern::Regex(r)) => scan(r),
            None => {}
        }
        if let SendPayload::Text(t) = &step.send {
            scan(t);
        }
    }
    out
}

/// Substitute every `{name}` / `{name:*}` occurrence with its value
/// (same validity rules as [`snippet_placeholders`]; unknown names and
/// shell-shaped braces stay literal).
pub(crate) fn substitute_snippet_vars(body: &str, vars: &[(String, String)]) -> String {
    let bytes = body.as_bytes();
    let mut out = String::with_capacity(body.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'{'
            && !(i > 0 && bytes[i - 1] == b'$')
            && let Some(close_rel) = body[i + 1..].find('}')
        {
            let inner = &body[i + 1..i + 1 + close_rel];
            let name = inner.split_once(':').map(|(n, _)| n).unwrap_or(inner);
            if let Some((_, value)) = vars.iter().find(|(n, _)| n == name) {
                out.push_str(value);
                i += close_rel + 2;
                continue;
            }
        }
        let ch = body[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Format byte size for display (e.g. "12.3 KB").
pub(crate) fn format_data_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{} B", bytes)
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Open the OS screen-capture tool. On Windows this launches the
/// modern Snipping Tool region overlay via the `ms-screenclip:` URI,
/// matching the default PrintScreen behavior. winit hands PrintScreen
/// to the focused window without forwarding it to `DefWindowProc`, so
/// Windows' own PrintScreen handler never fires while Oryxis has focus;
/// we trigger the snip explicitly. No-op elsewhere (on Linux/macOS the
/// desktop environment owns the key and it reaches the OS normally).
#[cfg(target_os = "windows")]
pub(crate) fn open_screenshot_tool() {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    // UTF-16, NUL-terminated. The "open" verb on the ms-screenclip:
    // scheme launches the Snip & Sketch region picker (same as the
    // Win+Shift+S shortcut and the Win11 default PrintScreen action).
    let verb: Vec<u16> = std::ffi::OsStr::new("open")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let target: Vec<u16> = std::ffi::OsStr::new("ms-screenclip:")
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// How the terminal reacts to the bell (BEL / `\a`). Persisted as its `code()`
/// string in the `terminal_bell_mode` setting. Default `Beep`.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) enum BellMode {
    /// Ignore the bell entirely.
    Off,
    /// Briefly flash the terminal pane (visual bell).
    Flash,
    /// Audible system beep (best-effort native).
    #[default]
    Beep,
}

impl BellMode {
    pub(crate) const ALL: [BellMode; 3] = [BellMode::Off, BellMode::Flash, BellMode::Beep];

    pub(crate) fn code(self) -> &'static str {
        match self {
            BellMode::Off => "off",
            BellMode::Flash => "flash",
            BellMode::Beep => "beep",
        }
    }

    pub(crate) fn from_code(code: &str) -> Self {
        match code {
            "off" => BellMode::Off,
            "flash" => BellMode::Flash,
            _ => BellMode::Beep,
        }
    }

    /// i18n key for the localized label shown in the settings pick-list.
    pub(crate) fn label_key(self) -> &'static str {
        match self {
            BellMode::Off => "bell_off",
            BellMode::Flash => "bell_flash",
            BellMode::Beep => "bell_beep",
        }
    }
}

/// i18n key for an ambiguous-width choice.
///
/// A free function rather than a method because the enum is a `oryxis-core`
/// model, and both surfaces that offer the pick (the host editor's Terminal
/// card and the sidebar's Host config tab) must label it identically.
pub(crate) fn ambiguous_width_key(
    width: oryxis_core::models::connection::AmbiguousWidth,
) -> &'static str {
    use oryxis_core::models::connection::AmbiguousWidth;
    match width {
        AmbiguousWidth::Auto => "ambiguous_width_auto",
        AmbiguousWidth::Narrow => "ambiguous_width_narrow",
        AmbiguousWidth::Wide => "ambiguous_width_wide",
    }
}

/// OSC 52 clipboard access policy. Persisted as `code()` in the
/// `terminal_clipboard_access` setting. Default `WriteOnly`: apps may set the
/// system clipboard (tmux/vim yank) but not read it (read is a privacy risk).
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) enum ClipboardAccess {
    /// Ignore OSC 52 entirely.
    Off,
    /// Apps may set the clipboard, not read it.
    #[default]
    WriteOnly,
    /// Apps may both set and read the clipboard.
    ReadWrite,
}

impl ClipboardAccess {
    pub(crate) const ALL: [ClipboardAccess; 3] = [
        ClipboardAccess::Off,
        ClipboardAccess::WriteOnly,
        ClipboardAccess::ReadWrite,
    ];

    pub(crate) fn code(self) -> &'static str {
        match self {
            ClipboardAccess::Off => "off",
            ClipboardAccess::WriteOnly => "write",
            ClipboardAccess::ReadWrite => "readwrite",
        }
    }

    pub(crate) fn from_code(code: &str) -> Self {
        match code {
            "off" => ClipboardAccess::Off,
            "readwrite" => ClipboardAccess::ReadWrite,
            _ => ClipboardAccess::WriteOnly,
        }
    }

    pub(crate) fn label_key(self) -> &'static str {
        match self {
            ClipboardAccess::Off => "clipboard_off",
            ClipboardAccess::WriteOnly => "clipboard_write",
            ClipboardAccess::ReadWrite => "clipboard_readwrite",
        }
    }

    /// `(write, read)` flags for `oryxis_terminal::set_clipboard_access`.
    pub(crate) fn flags(self) -> (bool, bool) {
        match self {
            ClipboardAccess::Off => (false, false),
            ClipboardAccess::WriteOnly => (true, false),
            ClipboardAccess::ReadWrite => (true, true),
        }
    }
}

/// How an OSC 9 notification from the shell is surfaced. Persisted as `code()`
/// in `terminal_notification`. Default `Os`: a notification's whole point is to
/// reach you when the window isn't visible, so the native OS notification is
/// the useful one; the in-app toast only helps when the app is already on
/// screen (where you'd have seen the output anyway).
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) enum NotificationMode {
    /// Ignore OSC 9 notifications.
    Off,
    /// Show an in-app toast.
    Toast,
    /// Show a native OS notification (falls back to a toast if it fails).
    #[default]
    Os,
}

impl NotificationMode {
    pub(crate) const ALL: [NotificationMode; 3] = [
        NotificationMode::Off,
        NotificationMode::Toast,
        NotificationMode::Os,
    ];

    pub(crate) fn code(self) -> &'static str {
        match self {
            NotificationMode::Off => "off",
            NotificationMode::Toast => "toast",
            NotificationMode::Os => "os",
        }
    }

    pub(crate) fn from_code(code: &str) -> Self {
        match code {
            "off" => NotificationMode::Off,
            "toast" => NotificationMode::Toast,
            _ => NotificationMode::Os,
        }
    }

    pub(crate) fn label_key(self) -> &'static str {
        match self {
            NotificationMode::Off => "notify_off",
            NotificationMode::Toast => "notify_toast",
            NotificationMode::Os => "notify_os",
        }
    }
}

/// What a terminal right-click does (PuTTY's three schemes). Persisted
/// as `code()`; maps to `oryxis_terminal::RightClickAction` at build.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) enum RightClickMode {
    /// Open a context menu (Copy Screen / Save Output As / Paste / Clear Scrollback).
    Menu,
    /// Paste the clipboard (current default; also the only mode where
    /// the copy-on-select "copy on right-click" sub-option applies).
    #[default]
    Paste,
    /// Extend the current selection to the click point, then copy (xterm).
    Extend,
}

impl RightClickMode {
    pub(crate) const ALL: [RightClickMode; 3] = [
        RightClickMode::Menu,
        RightClickMode::Paste,
        RightClickMode::Extend,
    ];

    pub(crate) fn code(self) -> &'static str {
        match self {
            RightClickMode::Menu => "menu",
            RightClickMode::Paste => "paste",
            RightClickMode::Extend => "extend",
        }
    }

    pub(crate) fn from_code(code: &str) -> Self {
        match code {
            "menu" => RightClickMode::Menu,
            "extend" => RightClickMode::Extend,
            _ => RightClickMode::Paste,
        }
    }

    pub(crate) fn label_key(self) -> &'static str {
        match self {
            RightClickMode::Menu => "right_click_menu",
            RightClickMode::Paste => "right_click_paste",
            RightClickMode::Extend => "right_click_extend",
        }
    }

    pub(crate) fn to_widget(self) -> oryxis_terminal::RightClickAction {
        match self {
            RightClickMode::Menu => oryxis_terminal::RightClickAction::Menu,
            RightClickMode::Paste => oryxis_terminal::RightClickAction::Paste,
            RightClickMode::Extend => oryxis_terminal::RightClickAction::Extend,
        }
    }
}

/// The terminal caret's shape while the program in the pane has not
/// picked one (Settings > Terminal). Persisted as `code()` in
/// `terminal_cursor_shape`; a program's DECSCUSR still wins, see
/// `oryxis_terminal::TerminalCursorShape`.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) enum CursorShapeMode {
    #[default]
    Block,
    Bar,
    Underline,
}

impl CursorShapeMode {
    pub(crate) const ALL: [CursorShapeMode; 3] =
        [CursorShapeMode::Block, CursorShapeMode::Bar, CursorShapeMode::Underline];

    pub(crate) fn code(self) -> &'static str {
        match self {
            CursorShapeMode::Block => "block",
            CursorShapeMode::Bar => "bar",
            CursorShapeMode::Underline => "underline",
        }
    }

    pub(crate) fn from_code(code: &str) -> Self {
        match code {
            "bar" => CursorShapeMode::Bar,
            "underline" => CursorShapeMode::Underline,
            _ => CursorShapeMode::Block,
        }
    }

    pub(crate) fn label_key(self) -> &'static str {
        match self {
            CursorShapeMode::Block => "cursor_shape_block",
            CursorShapeMode::Bar => "cursor_shape_bar",
            CursorShapeMode::Underline => "cursor_shape_underline",
        }
    }

    pub(crate) fn to_widget(self) -> oryxis_terminal::TerminalCursorShape {
        match self {
            CursorShapeMode::Block => oryxis_terminal::TerminalCursorShape::Block,
            CursorShapeMode::Bar => oryxis_terminal::TerminalCursorShape::Bar,
            CursorShapeMode::Underline => oryxis_terminal::TerminalCursorShape::Underline,
        }
    }
}

/// How terminal teaching hints (the "hold Shift to select" mouse-capture
/// toast, the "hold Ctrl and click" link toast) are surfaced. Default
/// `Once`: each hint shows a single time per terminal pane, enough to teach
/// without nagging, and returns on a fresh pane (new tab / host). `Always`
/// shows it on every trigger; `Never` silences them. Replaces the old
/// persisted "shown once forever" flag + "Reset hints" button.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) enum HintMode {
    /// Show the hint every time its trigger fires.
    Always,
    /// Show the hint once per pane, then retire it for that pane.
    #[default]
    Once,
    /// Never show terminal hints.
    Never,
}

impl HintMode {
    pub(crate) const ALL: [HintMode; 3] =
        [HintMode::Always, HintMode::Once, HintMode::Never];

    pub(crate) fn code(self) -> &'static str {
        match self {
            HintMode::Always => "always",
            HintMode::Once => "once",
            HintMode::Never => "never",
        }
    }

    pub(crate) fn from_code(code: &str) -> Self {
        match code {
            "always" => HintMode::Always,
            "never" => HintMode::Never,
            _ => HintMode::Once,
        }
    }

    pub(crate) fn label_key(self) -> &'static str {
        match self {
            HintMode::Always => "hint_mode_always",
            HintMode::Once => "hint_mode_once",
            HintMode::Never => "hint_mode_never",
        }
    }

    /// Whether a hint should render now, given whether it has already been
    /// shown for this pane. `Always` ignores the flag; `Once` honours it;
    /// `Never` is always silent.
    pub(crate) fn should_show(self, already_shown: bool) -> bool {
        match self {
            HintMode::Always => true,
            HintMode::Once => !already_shown,
            HintMode::Never => false,
        }
    }
}

/// What happens to a pane when its session ends (issue #208). Default
/// `Prompt`: the pane stays, holding whatever it was showing, and offers
/// restart and close. `Close` drops it immediately and lets the siblings
/// take the room back (on a lone pane, closing it closes its tab).
///
/// Consulted for every pane of a split tab, and for a local shell in a
/// tab of its own. NOT for a lone remote pane: that tab stays, under its
/// bar, and is reconnected (`crate::reconnect`).
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(crate) enum PaneEndAction {
    /// Keep the pane and offer restart / close.
    #[default]
    Prompt,
    /// Close the pane as soon as its session ends.
    Close,
}

impl PaneEndAction {
    pub(crate) const ALL: [PaneEndAction; 2] =
        [PaneEndAction::Prompt, PaneEndAction::Close];

    pub(crate) fn code(self) -> &'static str {
        match self {
            PaneEndAction::Prompt => "prompt",
            PaneEndAction::Close => "close",
        }
    }

    pub(crate) fn from_code(code: &str) -> Self {
        match code {
            "close" => PaneEndAction::Close,
            _ => PaneEndAction::Prompt,
        }
    }

    pub(crate) fn label_key(self) -> &'static str {
        match self {
            PaneEndAction::Prompt => "pane_end_action_prompt",
            PaneEndAction::Close => "pane_end_action_close",
        }
    }
}

/// Middle-truncate a string to at most `max` characters, keeping both ends so
/// a long URL's scheme + host and its tail both stay legible
/// (`https://a.example.com/…/tail`). Char-based, so it never splits a UTF-8
/// codepoint. Returns the input untouched when it already fits.
pub(crate) fn truncate_middle(s: &str, max: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max {
        return s.to_string();
    }
    let keep = max.saturating_sub(1); // one char spent on the ellipsis
    let head = keep.div_ceil(2);
    let tail = keep - head;
    let mut out: String = chars[..head].iter().collect();
    out.push('\u{2026}');
    out.extend(&chars[chars.len() - tail..]);
    out
}

/// A notice that answers a click: shown under `tag` (what
/// [`close_os_notification`] names it by), a click waited for up to
/// `wait`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NoticeClick {
    pub tag: String,
    pub wait: std::time::Duration,
}

/// What became of a notice.
#[derive(Debug)]
pub(crate) enum NoticeShown {
    /// No notification daemon answered (Linux) or the toast pipeline
    /// failed (Windows): the caller owes an in-app toast.
    Refused,
    Shown,
    /// A clickable notice is up: `true` arrives on a click, `false` when
    /// it closes or the app takes it back. Read with [`await_click`],
    /// which bounds the wait whatever the OS does.
    Waiting(tokio::sync::mpsc::UnboundedReceiver<bool>),
}

/// Whether the notice behind `answers` was clicked within `wait`. The
/// one place a click is waited for, on the async side: no thread of the
/// runtime's blocking pool is held (the runtime waits for those on its
/// way down), and a notice service that never says the notice closed
/// costs `wait`, never more.
pub(crate) async fn await_click(mut answers: tokio::sync::mpsc::UnboundedReceiver<bool>, wait: std::time::Duration) -> bool {
    matches!(tokio::time::timeout(wait, answers.recv()).await, Ok(Some(true)))
}

/// The clickable notices up, by tag, and the tags taken back before
/// their notice was up (the take-back can win the race with the show):
/// such a notice is closed as soon as it is.
#[derive(Debug)]
pub(crate) struct NoticeRegistry<T> {
    waiting: std::collections::HashMap<String, T>,
    taken_back: std::collections::HashSet<String>,
}

impl<T> Default for NoticeRegistry<T> {
    fn default() -> Self {
        Self { waiting: Default::default(), taken_back: Default::default() }
    }
}

impl<T> NoticeRegistry<T> {
    /// A notice is up under `tag`: kept, or handed back when the app took
    /// it back already (the caller closes it).
    pub(crate) fn register(&mut self, tag: &str, notice: T) -> Result<(), T> {
        if self.taken_back.remove(tag) {
            return Err(notice);
        }
        self.waiting.insert(tag.to_string(), notice);
        Ok(())
    }

    /// The app takes `tag` back: the notice when it is up (the caller
    /// closes it), else a mark that closes it when it comes up.
    pub(crate) fn take_back(&mut self, tag: &str) -> Option<T> {
        let notice = self.waiting.remove(tag);
        if notice.is_none() {
            self.taken_back.insert(tag.to_string());
        }
        notice
    }

    /// The notice ended by itself (clicked, closed): forget it.
    pub(crate) fn forget(&mut self, tag: &str) -> Option<T> {
        self.waiting.remove(tag)
    }
}

/// A clickable notice up: how to stop its waiter, and on Linux the
/// handle that closes it.
#[cfg(not(target_os = "macos"))]
struct WaitingNotice {
    stop: tokio::sync::mpsc::UnboundedSender<bool>,
    #[cfg(not(target_os = "windows"))]
    handle: notify_rust::NotificationHandle,
}

#[cfg(not(target_os = "macos"))]
impl WaitingNotice {
    /// Stop the wait and take the notice off the screen. BLOCKING on
    /// Linux (a D-Bus call).
    fn close(self) {
        let _ = self.stop.send(false);
        #[cfg(not(target_os = "windows"))]
        self.handle.close();
    }
}

#[cfg(not(target_os = "macos"))]
fn notices() -> std::sync::MutexGuard<'static, NoticeRegistry<WaitingNotice>> {
    static NOTICES: std::sync::OnceLock<std::sync::Mutex<NoticeRegistry<WaitingNotice>>> = std::sync::OnceLock::new();
    NOTICES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Take back the clickable notice shown under `tag`, shown or still to
/// be. BLOCKING on Linux (a D-Bus call): from a blocking task only, like
/// the show. macOS keeps no clickable notice.
pub(crate) fn close_os_notification(tag: &str) {
    #[cfg(not(target_os = "macos"))]
    {
        let notice = notices().take_back(tag);
        if let Some(notice) = notice {
            notice.close();
        }
    }
    #[cfg(target_os = "macos")]
    let _ = tag;
}

/// Show a native OS notification and report what became of it (see
/// [`NoticeShown`]). With `click`, a clickable notice comes back as
/// [`NoticeShown::Waiting`]: the click is waited for by the caller
/// ([`await_click`]), never here. macOS keeps no clickable notice
/// (clicking a notice activates the app, which is what the click is for,
/// and a wait there would spin the run loop issue #217 is about).
///
/// BLOCKING, and never to be called on the UI thread. On macOS
/// `mac-notification-sys` waits for the delivery callback by spinning the
/// current run loop (`runUntilDate:`, up to two seconds), and on the main
/// thread that is the run loop winit's event handler is executing in, so
/// the sources it services re-enter the handler mid-event. On Linux the
/// D-Bus round trip stalls the frame. The one caller is the blocking task
/// in `dispatch_global::take_os_notice_tasks`; app code queues through
/// `Oryxis::push_os_notice` / `notify_away`, and a test there pins the
/// call sites.
#[cfg(target_os = "macos")]
pub(crate) fn show_os_notification(summary: &str, body: &str, _click: Option<&NoticeClick>) -> NoticeShown {
    let shown = notify_rust::Notification::new().summary(summary).body(body).appname("Oryxis").show().is_ok();
    if shown { NoticeShown::Shown } else { NoticeShown::Refused }
}

/// Linux and the BSDs: the XDG notification service over D-Bus.
#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
pub(crate) fn show_os_notification(summary: &str, body: &str, click: Option<&NoticeClick>) -> NoticeShown {
    let mut notice = notify_rust::Notification::new();
    notice.summary(summary).body(body).appname("Oryxis");
    let Some(click) = click else {
        return if notice.show().is_ok() { NoticeShown::Shown } else { NoticeShown::Refused };
    };
    // "default" is the click on the notice's body.
    notice
        .action("default", "Oryxis")
        .timeout(notify_rust::Timeout::Milliseconds(u32::try_from(click.wait.as_millis()).unwrap_or(u32::MAX)));
    let Ok(handle) = notice.show() else {
        return NoticeShown::Refused;
    };
    let id = handle.id();
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let registered = notices().register(&click.tag, WaitingNotice { stop: tx.clone(), handle });
    if let Err(already_over) = registered {
        already_over.close();
        return NoticeShown::Shown;
    }
    // The click is heard on a thread of its own, never one of the
    // runtime's: it ends on the click or the notice closing (its timeout,
    // the person dismissing it, the app taking it back), and a close that
    // lands before it subscribed leaves it parked until the process ends,
    // costing a thread, never the caller's wait (`await_click`). The
    // listener unwraps its own session-bus connection: a bus that answered
    // the show a moment ago and not this is no reason to take the app down.
    let tag = click.tag.clone();
    let spawned = std::thread::Builder::new().name("notice-click".into()).spawn(move || {
        let mut clicked = false;
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            notify_rust::handle_action(id, |response: &notify_rust::ActionResponse<'_>| {
                clicked = matches!(response, notify_rust::ActionResponse::Custom("default"));
            })
        }));
        let _ = tx.send(clicked);
        notices().forget(&tag);
    });
    if spawned.is_err() {
        return NoticeShown::Shown;
    }
    NoticeShown::Waiting(rx)
}

/// Windows half, calling the same backend notify-rust would (0.8 builds
/// on `windows` 0.62, the major everything else in the tree already
/// uses, while notify-rust pins the 0.7 line to 0.61). Same contract as
/// the other half: blocking, called from the blocking task only. WinRT
/// activation from a thread that never initialized COM is fine, the
/// `windows` crate joins the MTA on `CO_E_NOTINITIALIZED` itself.
///
/// Toasts are attributed to whatever AppUserModelID they are sent under,
/// so the id decides the name and icon Windows prints on the banner and
/// in the Action Center. `toast_app_id` resolves ours; the historical
/// `POWERSHELL_APP_ID` fallback (which labelled every notification
/// "Windows PowerShell") only survives for the case where the HKCU
/// registration itself is refused, where a mislabelled toast still beats
/// a silently dropped one.
///
/// Deliberately NOT calling `SetCurrentProcessExplicitAppUserModelID` to
/// wire this up: `jumplist.rs` explains why the process AUMID is left
/// alone. The notifier takes the id explicitly, no process state needed.
#[cfg(target_os = "windows")]
pub(crate) fn show_os_notification(summary: &str, body: &str, click: Option<&NoticeClick>) -> NoticeShown {
    use tauri_winrt_notification::Toast;
    let toast = Toast::new(&toast_app_id()).title(summary).text1(body);
    let Some(click) = click else {
        return if toast.show().is_ok() { NoticeShown::Shown } else { NoticeShown::Refused };
    };
    // The toast's Activated event (a click on it, in the banner or in the
    // Action Center while this process lives) answers on the channel; no
    // thread waits for it.
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let on_click = tx.clone();
    let tag = click.tag.clone();
    let toast = toast.on_activated(move |_| {
        let _ = on_click.send(true);
        notices().forget(&tag);
        Ok(())
    });
    if toast.show().is_err() {
        return NoticeShown::Refused;
    }
    if let Err(already_over) = notices().register(&click.tag, WaitingNotice { stop: tx }) {
        already_over.close();
        return NoticeShown::Shown;
    }
    NoticeShown::Waiting(rx)
}

/// The AppUserModelID toasts are filed under.
///
/// Packaged (MSIX) processes must use the package identity: Windows
/// already registered `<PackageFamilyName>!<AppId>` with the Store
/// metadata's name and logo, and any other id would either fail or
/// misattribute the toast. Unpackaged builds self-register
/// `jumplist::AUMID` under `HKCU\Software\Classes\AppUserModelId` once
/// per process; that key is what makes the shell render "Oryxis" + our
/// logo instead of demanding a Start-menu shortcut carry the id.
#[cfg(target_os = "windows")]
fn toast_app_id() -> String {
    if crate::packaged::is_packaged()
        && let Some(id) = crate::packaged::application_user_model_id()
    {
        return id;
    }
    static REGISTERED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *REGISTERED.get_or_init(register_toast_aumid) {
        crate::jumplist::AUMID.to_string()
    } else {
        tauri_winrt_notification::Toast::POWERSHELL_APP_ID.to_string()
    }
}

/// Register `jumplist::AUMID` as a toast-capable app identity:
/// `HKCU\Software\Classes\AppUserModelId\<AUMID>` with `DisplayName` and
/// `IconUri`, the documented registration path for unpackaged apps.
/// HKCU is writable at any integrity level and merges over an HKLM
/// entry, so one code path serves the system install, the per-user
/// install and portable/dev runs alike. Idempotent by construction
/// (create-or-open + set), and the uninstallers sweep the key.
#[cfg(target_os = "windows")]
fn register_toast_aumid() -> bool {
    use windows_sys::Win32::Foundation::ERROR_SUCCESS;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_WRITE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    let subkey = wide(&format!(
        "Software\\Classes\\AppUserModelId\\{}",
        crate::jumplist::AUMID
    ));
    let mut hkey: HKEY = std::ptr::null_mut();
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        tracing::debug!("toast: AUMID registration failed to open key: {rc}");
        return false;
    }
    let set = |name: &str, value: &str| -> bool {
        let name_w = wide(name);
        let value_w = wide(value);
        let rc = unsafe {
            RegSetValueExW(
                hkey,
                name_w.as_ptr(),
                0,
                REG_SZ,
                value_w.as_ptr().cast(),
                (value_w.len() * std::mem::size_of::<u16>()) as u32,
            )
        };
        rc == ERROR_SUCCESS
    };
    // The display name is what fixes the "Windows PowerShell" label; the
    // icon is best-effort on top (a missing one only costs the banner
    // its logo, never the toast).
    let ok = set("DisplayName", "Oryxis");
    if let Some(icon) = toast_icon_path() {
        set("IconUri", &icon.to_string_lossy());
    }
    unsafe { RegCloseKey(hkey) };
    ok
}

/// Icon for the AUMID registration. Installed builds ship `logo.ico`
/// next to the exe (both NSIS scripts lay it down); portable/dev runs
/// materialize the embedded 64px logo under `~/.oryxis/runtime/` once,
/// since `IconUri` only accepts a filesystem path, not an exe resource.
#[cfg(target_os = "windows")]
fn toast_icon_path() -> Option<std::path::PathBuf> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(ico) = exe.parent().map(|dir| dir.join("logo.ico"))
        && ico.exists()
    {
        return Some(ico);
    }
    let dir = oryxis_core::paths::oryxis_dir()?.join("runtime");
    std::fs::create_dir_all(&dir).ok()?;
    let png = dir.join("toast-icon.png");
    if !png.exists() {
        std::fs::write(&png, include_bytes!("../../../resources/logo_64.png")).ok()?;
    }
    Some(png)
}

/// Best-effort native system beep, no audio dependency. Windows uses
/// `MessageBeep`; macOS shells out to `osascript -e beep`; Linux tries the
/// freedesktop bell through whichever player is present. Silent if none is
/// available, which is exactly why the visual `Flash` mode exists as the
/// reliable alternative. Never blocks the UI thread.
pub(crate) fn play_system_beep() {
    #[cfg(target_os = "windows")]
    {
        // 0xFFFFFFFF = a simple speaker beep, independent of the sound scheme.
        unsafe {
            windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(0xFFFF_FFFF);
        }
    }
    #[cfg(target_os = "macos")]
    {
        spawn_and_reap(std::process::Command::new("osascript").args(["-e", "beep"]));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // First player that launches wins; each is a no-op if not installed.
        const BELL_OGA: &str = "/usr/share/sounds/freedesktop/stereo/bell.oga";
        let mut canberra = std::process::Command::new("canberra-gtk-play");
        canberra.args(["-i", "bell"]);
        let mut paplay = std::process::Command::new("paplay");
        paplay.arg(BELL_OGA);
        let mut pw_play = std::process::Command::new("pw-play");
        pw_play.arg(BELL_OGA);
        for cmd in [&mut canberra, &mut paplay, &mut pw_play] {
            if spawn_and_reap(cmd) {
                break;
            }
        }
    }
}

/// Spawn a fire-and-forget child and reap it on a detached thread so it never
/// becomes a zombie. Returns whether the spawn itself succeeded.
#[cfg(unix)]
fn spawn_and_reap(cmd: &mut std::process::Command) -> bool {
    use std::process::Stdio;
    match cmd.stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}


/// Snap the chat sidebar's scrollable to its bottom, used after the
/// user sends a message and after the assistant response arrives, so
/// the conversation stays anchored at the latest exchange.
pub(crate) fn chat_scroll_to_end() -> iced::Task<crate::app::Message> {
    iced::widget::operation::scrollable::snap_to_end(
        iced::widget::Id::new("chat-scroll"),
        iced::widget::operation::Animation::Instant,
    )
}

/// Strip non-digit characters and clamp the result against `max`.
/// Empty / fully-invalid input collapses to `"0"`. Used to keep numeric
/// setting fields from accepting garbage like "abc" or
/// "999999999999999".
pub(crate) fn sanitize_uint(input: &str, max: u64) -> String {
    let digits: String = input.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return "0".to_string();
    }
    let value: u64 = digits.parse().unwrap_or(max);
    value.min(max).to_string()
}

/// Web-facing schemes this function will hand to the OS. Everything the
/// app opens today is `https`; `http` and `mailto` are the headroom.
///
/// The gate matters because of what sits behind it on Windows: the OS
/// handler resolves a bare path or a UNC name to a program and RUNS it,
/// so an unvalidated string is an execution primitive, not a navigation.
/// The updater's `html_url` is the case that proves the point, it comes
/// from release metadata a download mirror is free to author (mirrors
/// are untrusted by design, `net_mirror`), and nothing else on that path
/// checks it.
fn browser_scheme_allowed(url: &str) -> bool {
    let Some((scheme, _)) = url.split_once(':') else {
        return false;
    };
    // RFC 3986: ALPHA *( ALPHA / DIGIT / "+" / "-" / "." ). A leading
    // space or a control char anywhere in the run fails to parse, so
    // " https:" or "http\n:" can never be mistaken for a match.
    let mut chars = scheme.chars();
    if !chars.next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return false;
    }
    matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https" | "mailto")
}

/// Open an external URL in the user's default browser. Best-effort
/// the UI falls back to copying the URL to the clipboard if this fails,
/// so the io::Error here is something the caller can swallow.
pub(crate) fn open_in_browser(url: &str) -> Result<(), std::io::Error> {
    if !browser_scheme_allowed(url) {
        return Err(std::io::Error::other(format!(
            "refusing to open {url:?}: scheme is not http/https/mailto"
        )));
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        // ShellExecuteW hands the string to the registered handler with no
        // shell parser in between. `cmd /C start "" <url>` had one: std
        // quotes an argument only when it holds a space or tab, a URL holds
        // neither, so `&`, `|`, `^` reached cmd.exe as operators and `%VAR%`
        // expanded. A release note whose `html_url` read
        // `https://github.com/x&calc` ran `calc` on the click. Quoting the
        // argument would not have been enough either, a `"` in the URL
        // closes the quote. Same idiom as `update::launch_installer`.
        let mut file: Vec<u16> = std::ffi::OsStr::new(url).encode_wide().collect();
        file.push(0);

        let hinst = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                std::ptr::null(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        // HINSTANCE-shaped sentinel: values > 32 mean success.
        if (hinst as isize) <= 32 {
            return Err(std::io::Error::other(format!(
                "ShellExecute failed ({}) for {url:?}",
                hinst as isize
            )));
        }
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(url).spawn()?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open").arg(url).spawn()?;
    }
    Ok(())
}

/// Reveal a local path in the OS file manager. A directory opens in
/// place; a file opens its containing folder with the file selected
/// where the platform supports it (Windows `explorer /select`, macOS
/// `open -R`, Linux freedesktop `FileManager1.ShowItems` with a
/// fall back to opening the parent folder). Best-effort: the io::Error
/// is surfaced so the caller can show it.
pub(crate) fn reveal_in_file_manager(
    path: &std::path::Path,
    is_dir: bool,
) -> Result<(), std::io::Error> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW so the launch doesn't flash a console window.
        let mut cmd = std::process::Command::new("explorer");
        if is_dir {
            cmd.arg(path);
        } else {
            // "/select," must be glued to the path in a single argument;
            // explorer parses the comma-separated form itself.
            cmd.arg(format!("/select,{}", path.display()));
        }
        cmd.creation_flags(0x0800_0000).spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        if is_dir {
            cmd.arg(path);
        } else {
            // -R reveals (selects) the item in Finder.
            cmd.arg("-R").arg(path);
        }
        cmd.spawn()?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if is_dir {
            std::process::Command::new("xdg-open").arg(path).spawn()?;
        } else {
            // Ask the freedesktop file manager to show + select the item.
            // Most managers (Nautilus, Dolphin, Nemo, ...) implement this;
            // if D-Bus or the service is missing, fall back to opening the
            // containing directory so the action never silently no-ops.
            let uri = format!("file://{}", path.display());
            let shown = std::process::Command::new("dbus-send")
                .args([
                    "--session",
                    "--dest=org.freedesktop.FileManager1",
                    "--type=method_call",
                    "/org/freedesktop/FileManager1",
                    "org.freedesktop.FileManager1.ShowItems",
                    &format!("array:string:{uri}"),
                    "string:",
                ])
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            if !shown {
                let parent = path.parent().unwrap_or(path);
                std::process::Command::new("xdg-open").arg(parent).spawn()?;
            }
        }
    }
    Ok(())
}

/// Resolve the effective SSH keepalive duration for a connection.
/// `per_host` mirrors `Connection.keepalive_interval`: `None` falls
/// back to the parsed `global` string; `Some(0)` explicitly disables
/// keepalive on this host even when the global default is non-zero;
/// `Some(n)` overrides with `n` seconds. `global` is the raw value
/// from the settings text input, so non-numeric or empty input
/// degrades gracefully to disabled.
pub(crate) fn resolve_keepalive(
    per_host: Option<u32>,
    global: &str,
) -> Option<std::time::Duration> {
    let secs = match per_host {
        Some(n) => u64::from(n),
        None => global.parse().unwrap_or(0),
    };
    (secs > 0).then(|| std::time::Duration::from_secs(secs))
}

/// The connection's address as the UI shows it: `user@host[:port]` for
/// SSH / Telnet (each protocol's default port omitted, so the common case
/// stays short), and `port @ baud` for a serial line, where a TCP port and
/// a username are meaningless.
///
/// `username` is the EFFECTIVE one (`Oryxis::effective_username`: the
/// host's own, else its folder's default, else its identity's), never
/// `conn.username` read raw, which is why the app-side wrapper
/// `Oryxis::host_address_label` is what the views call. `None` shows
/// what the engine will do with it: log in as `DEFAULT_USERNAME`.
///
/// Shared by the dashboard card subtitle (`show_host_address`), the two
/// hosts trees and the tab's second line (`show_tab_host_address`) so
/// none of them can disagree about what a host's address looks like.
/// Privacy masking is the caller's, because the surfaces reveal on
/// different gestures (card hover vs tab hover).
pub(crate) fn host_address_label(
    conn: &oryxis_core::models::Connection,
    username: Option<&str>,
) -> String {
    use oryxis_core::models::connection::ConnectionProtocol;
    match conn.protocol {
        ConnectionProtocol::Serial => {
            let baud = conn.serial.map(|s| s.baud).unwrap_or(9600);
            format!("{} @ {}", conn.hostname, baud)
        }
        // A local host has no address: what identifies it is the shell
        // it opens and, when set, the folder it opens in. The shell's
        // saved LABEL is used rather than a lookup, so this stays a
        // pure function of the connection.
        ConnectionProtocol::Local => {
            let shell = conn
                .local
                .as_ref()
                .and_then(|l| l.terminal_label.as_deref())
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .unwrap_or_else(|| crate::i18n::t("local_default_shell"));
            match conn.local.as_ref().and_then(|l| l.effective_cwd()) {
                Some(cwd) => format!("{shell} · {cwd}"),
                None => shell.to_string(),
            }
        }
        // Raw authenticates nobody, so prefixing a username (or the
        // "root" placeholder) would invent a login the protocol has no
        // concept of. The port always shows: it is the whole address.
        ConnectionProtocol::Raw => format!("{}:{}", conn.hostname, conn.port),
        _ => {
            let default_port = conn.protocol.default_port().unwrap_or(22);
            let port_part = if conn.port == default_port {
                String::new()
            } else {
                format!(":{}", conn.port)
            };
            format!(
                "{}@{}{}",
                username.unwrap_or(oryxis_core::models::inheritance::DEFAULT_USERNAME),
                conn.hostname,
                port_part
            )
        }
    }
}

/// Whether a host matches a search needle (already lowercased; empty =
/// everything). The ONE predicate behind the dashboard grid, the
/// dashboard tree and the sidebar hosts tree, so the same query can
/// never find a host on one surface and miss it on another (the two
/// #102 trees shipped with divergent field sets: tags on one,
/// username on the other; this is their union).
///
/// `username` is the effective one (`Oryxis::effective_username`), the
/// same word the card shows: a host inheriting `deploy` from its folder
/// is found by "deploy" because that is who it logs in as.
pub(crate) fn host_matches_search(
    conn: &oryxis_core::models::Connection,
    username: Option<&str>,
    needle_lower: &str,
) -> bool {
    needle_lower.is_empty()
        || host_fields_match(conn, username, needle_lower)
        || conn.notes.as_deref().is_some_and(|n| n.to_lowercase().contains(needle_lower))
        || conn.custom_fields.iter().any(|v| v.value.to_lowercase().contains(needle_lower))
}

/// [`host_matches_search`] over what a host card already shows or says:
/// everything but the note and the custom fields.
fn host_fields_match(
    conn: &oryxis_core::models::Connection,
    username: Option<&str>,
    needle_lower: &str,
) -> bool {
    conn.label.to_lowercase().contains(needle_lower)
        || conn.hostname.to_lowercase().contains(needle_lower)
        || conn.tags.iter().any(|tg| tg.to_lowercase().contains(needle_lower))
        || username.is_some_and(|u| u.to_lowercase().contains(needle_lower))
}

/// The line of the host's note, or its custom field, that answers a
/// search the rest of the host does not, cut around the match and headed
/// by where it is. `None` when the card already shows why it matched
/// (label, address, tag, user), or nothing did.
pub(crate) fn note_search_excerpt(
    conn: &oryxis_core::models::Connection,
    fields: &[oryxis_core::models::CustomField],
    username: Option<&str>,
    needle_lower: &str,
) -> Option<String> {
    if needle_lower.is_empty() || host_fields_match(conn, username, needle_lower) {
        return None;
    }
    if let Some(line) = conn.notes.as_deref().and_then(|n| excerpt_around(n, needle_lower)) {
        return Some(format!("{}: {line}", crate::i18n::t("host_note")));
    }
    conn.custom_fields.iter().find_map(|v| {
        let line = excerpt_around(&v.value, needle_lower)?;
        let field = fields.iter().find(|f| f.id == v.field_id)?;
        Some(format!("{}: {line}", field.name))
    })
}

/// The first line of `text` that holds the needle, cut around it.
fn excerpt_around(text: &str, needle_lower: &str) -> Option<String> {
    /// Characters kept before the match, and in all.
    const LEAD: usize = 12;
    const SHOWN: usize = 44;
    text.lines().find_map(|line| {
        let lower = line.to_lowercase();
        let at = lower[..lower.find(needle_lower)?].chars().count();
        let start = at.saturating_sub(LEAD);
        let tail: String = line.chars().skip(start).collect();
        let lead = if start > 0 { "..." } else { "" };
        Some(format!("{lead}{}", elide_chars(&tail, SHOWN)))
    })
}

// ── New-connection default helpers ──
//
// These translate the typed "default host profile" settings to / from
// their settings-table string form and the localized picker labels.

/// Whether an auth-method picker offers `SecurityKey`: where this build
/// can sign with a token, or when `current` already IS it (a host synced
/// from a machine that can), so the picker never silently rewrites a value
/// it cannot show.
pub(crate) fn security_key_method_offered(
    current: &oryxis_core::models::connection::AuthMethod,
) -> bool {
    oryxis_ssh::sk::native_signing_supported()
        || *current == oryxis_core::models::connection::AuthMethod::SecurityKey
}

/// Localized picker label for an auth method (mirrors the host editor's
/// auth picker).
pub(crate) fn auth_method_label(m: &oryxis_core::models::connection::AuthMethod) -> String {
    use crate::i18n::t;
    use oryxis_core::models::connection::AuthMethod;
    match m {
        AuthMethod::Auto => t("auth_auto"),
        AuthMethod::Password => t("auth_password"),
        AuthMethod::Key => t("auth_key"),
        AuthMethod::Agent => t("auth_agent"),
        AuthMethod::Interactive => t("auth_interactive"),
        AuthMethod::PasswordPrompt => t("auth_password_prompt"),
        AuthMethod::Certificate => t("auth_certificate"),
        AuthMethod::SecurityKey => t("auth_security_key"),
        AuthMethod::EntraId => t("auth_method_entra_id"),
    }
    .to_string()
}

// ── C5 quirk pick-list labels (mirror `auth_method_label`: the enums
//    live in oryxis-core with English `Display`; the picker uses these
//    localized labels and the dispatch handlers map them back). ──

pub(crate) fn quirk_backspace_label(
    m: oryxis_core::models::terminal_quirks::BackspaceMode,
) -> String {
    use crate::i18n::t;
    use oryxis_core::models::terminal_quirks::BackspaceMode;
    match m {
        BackspaceMode::Del127 => t("quirks_backspace_del"),
        BackspaceMode::CtrlH => t("quirks_backspace_ctrl_h"),
    }
    .to_string()
}

pub(crate) fn quirk_home_end_label(
    m: oryxis_core::models::terminal_quirks::HomeEndMode,
) -> String {
    use crate::i18n::t;
    use oryxis_core::models::terminal_quirks::HomeEndMode;
    match m {
        HomeEndMode::Standard => t("quirks_home_end_standard"),
        HomeEndMode::Rxvt => t("quirks_home_end_rxvt"),
    }
    .to_string()
}

pub(crate) fn quirk_fn_keys_label(
    m: oryxis_core::models::terminal_quirks::FunctionKeyMode,
) -> String {
    use crate::i18n::t;
    use oryxis_core::models::terminal_quirks::FunctionKeyMode;
    match m {
        FunctionKeyMode::Xterm => t("quirks_fn_xterm"),
        FunctionKeyMode::LinuxConsole => t("quirks_fn_linux"),
        FunctionKeyMode::Vt400 => t("quirks_fn_vt400"),
        FunctionKeyMode::Rxvt => t("quirks_fn_rxvt"),
    }
    .to_string()
}

pub(crate) fn quirk_option_as_meta_label(
    m: oryxis_core::models::terminal_quirks::OptionAsMeta,
) -> String {
    use crate::i18n::t;
    use oryxis_core::models::terminal_quirks::OptionAsMeta;
    match m {
        OptionAsMeta::None => t("quirks_option_meta_off"),
        OptionAsMeta::OnlyLeft => t("quirks_option_meta_left"),
        OptionAsMeta::OnlyRight => t("quirks_option_meta_right"),
        OptionAsMeta::Both => t("quirks_option_meta_both"),
    }
    .to_string()
}

pub(crate) fn quirk_option_as_meta_from_label(
    v: &str,
) -> oryxis_core::models::terminal_quirks::OptionAsMeta {
    use oryxis_core::models::terminal_quirks::OptionAsMeta;
    [
        OptionAsMeta::None,
        OptionAsMeta::OnlyLeft,
        OptionAsMeta::OnlyRight,
        OptionAsMeta::Both,
    ]
    .into_iter()
    .find(|m| v == quirk_option_as_meta_label(*m))
    .unwrap_or(OptionAsMeta::None)
}

pub(crate) fn quirk_backspace_from_label(
    v: &str,
) -> oryxis_core::models::terminal_quirks::BackspaceMode {
    use oryxis_core::models::terminal_quirks::BackspaceMode;
    if v == quirk_backspace_label(BackspaceMode::CtrlH) {
        BackspaceMode::CtrlH
    } else {
        BackspaceMode::Del127
    }
}

pub(crate) fn quirk_home_end_from_label(
    v: &str,
) -> oryxis_core::models::terminal_quirks::HomeEndMode {
    use oryxis_core::models::terminal_quirks::HomeEndMode;
    if v == quirk_home_end_label(HomeEndMode::Rxvt) {
        HomeEndMode::Rxvt
    } else {
        HomeEndMode::Standard
    }
}

pub(crate) fn quirk_fn_keys_from_label(
    v: &str,
) -> oryxis_core::models::terminal_quirks::FunctionKeyMode {
    use oryxis_core::models::terminal_quirks::FunctionKeyMode;
    [
        FunctionKeyMode::Xterm,
        FunctionKeyMode::LinuxConsole,
        FunctionKeyMode::Vt400,
        FunctionKeyMode::Rxvt,
    ]
    .into_iter()
    .find(|m| v == quirk_fn_keys_label(*m))
    .unwrap_or(FunctionKeyMode::Xterm)
}

pub(crate) fn quirk_osc52_label(
    m: Option<oryxis_core::models::terminal_quirks::Osc52Override>,
) -> String {
    use crate::i18n::t;
    use oryxis_core::models::terminal_quirks::Osc52Override;
    match m {
        Some(Osc52Override::On) => t("quirks_osc52_on"),
        Some(Osc52Override::Off) => t("quirks_osc52_off"),
        None => t("quirks_osc52_default"),
    }
    .to_string()
}

pub(crate) fn quirk_osc52_from_label(
    v: &str,
) -> Option<oryxis_core::models::terminal_quirks::Osc52Override> {
    use oryxis_core::models::terminal_quirks::Osc52Override;
    [Some(Osc52Override::On), Some(Osc52Override::Off)]
        .into_iter()
        .find(|m| v == quirk_osc52_label(*m))
        // Unknown labels (including the localized "Default") inherit the
        // global policy, mirroring the tri-state pick semantics.
        .unwrap_or(None)
}

/// Resolve a localized (or English) auth-picker label back to the enum.
/// Mirrors `EditorAuthMethodChanged`: English fallback keeps a label
/// persisted in another locale resolvable. Unknown values are `Auto`.
pub(crate) fn auth_method_from_label(v: &str) -> oryxis_core::models::connection::AuthMethod {
    use crate::i18n::t;
    use oryxis_core::models::connection::AuthMethod;
    if v == t("auth_password") || v == "Password" {
        AuthMethod::Password
    } else if v == t("auth_key") || v == "Key" {
        AuthMethod::Key
    } else if v == t("auth_agent") || v == "Agent" {
        AuthMethod::Agent
    } else if v == t("auth_interactive") || v == "Interactive" {
        AuthMethod::Interactive
    } else if v == t("auth_password_prompt") || v == "PasswordPrompt" {
        AuthMethod::PasswordPrompt
    } else if v == t("auth_certificate") || v == "Certificate" {
        AuthMethod::Certificate
    } else if v == t("auth_security_key") || v == "SecurityKey" {
        AuthMethod::SecurityKey
    } else if v == t("auth_method_entra_id") || v == "EntraId" || v == "Entra ID" {
        AuthMethod::EntraId
    } else {
        AuthMethod::Auto
    }
}

/// Stable settings-table string for an auth method (the variant name,
/// locale-independent so the persisted value survives a language switch).
pub(crate) fn auth_method_to_setting(m: &oryxis_core::models::connection::AuthMethod) -> String {
    use oryxis_core::models::connection::AuthMethod;
    match m {
        AuthMethod::Auto => "Auto",
        AuthMethod::Password => "Password",
        AuthMethod::Key => "Key",
        AuthMethod::Agent => "Agent",
        AuthMethod::Interactive => "Interactive",
        AuthMethod::PasswordPrompt => "PasswordPrompt",
        AuthMethod::Certificate => "Certificate",
        AuthMethod::SecurityKey => "SecurityKey",
        AuthMethod::EntraId => "EntraId",
    }
    .to_string()
}

/// Parse the settings-table auth-method string back to the enum; unknown
/// / legacy values fall back to `Auto`.
pub(crate) fn auth_method_from_setting(v: &str) -> oryxis_core::models::connection::AuthMethod {
    use oryxis_core::models::connection::AuthMethod;
    match v {
        "Password" => AuthMethod::Password,
        "Key" => AuthMethod::Key,
        "Agent" => AuthMethod::Agent,
        "Interactive" => AuthMethod::Interactive,
        "PasswordPrompt" => AuthMethod::PasswordPrompt,
        "Certificate" => AuthMethod::Certificate,
        "SecurityKey" => AuthMethod::SecurityKey,
        "EntraId" => AuthMethod::EntraId,
        _ => AuthMethod::Auto,
    }
}

/// Serialize the default env-var rows to the JSON array stored in the
/// settings table. Rows with a blank key are dropped (key trimmed) so a
/// half-typed row never persists; values may contain `=`, hence JSON
/// rather than `KEY=VALUE` lines.
pub(crate) fn env_vars_to_setting(rows: &[crate::state::EnvVarForm]) -> String {
    let kept: Vec<oryxis_core::models::connection::EnvVar> = rows
        .iter()
        .filter(|e| !e.key.trim().is_empty())
        .map(|e| oryxis_core::models::connection::EnvVar {
            key: e.key.trim().to_string(),
            value: e.value.clone(),
        })
        .collect();
    serde_json::to_string(&kept).unwrap_or_else(|_| "[]".to_string())
}

/// Parse the settings-table env-vars JSON into editable form rows. A
/// malformed / legacy value yields an empty list rather than an error.
pub(crate) fn env_vars_from_setting(v: &str) -> Vec<crate::state::EnvVarForm> {
    serde_json::from_str::<Vec<oryxis_core::models::connection::EnvVar>>(v)
        .unwrap_or_default()
        .into_iter()
        .map(|e| crate::state::EnvVarForm { key: e.key, value: e.value })
        .collect()
}

/// Install the process-wide rustls crypto provider.
///
/// reqwest is built with `rustls-tls-webpki-roots-no-provider`, so it uses
/// whatever the process installed rather than bundling a backend of its own
/// (bundling one is how `ring` used to end up in the tree next to the
/// aws-lc-rs russh already links). Constructing a `reqwest::Client` before
/// this runs panics with "No provider set", so `main` calls it at startup,
/// and so must any test that builds a client, since tests never go through
/// `main`. `install_default` errors only when a provider is already set,
/// which makes this idempotent and cheap to repeat.
pub(crate) fn ensure_crypto_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

#[cfg(test)]
mod tests {
    fn host_with_note(note: &str) -> oryxis_core::models::Connection {
        let mut conn = oryxis_core::models::Connection::new("backup-sp", "10.20.9.5");
        conn.notes = Some(note.to_string());
        conn
    }

    #[test]
    fn a_host_is_found_by_its_note() {
        let conn = host_with_note("Nightly copy of GRU2\nCall Ana first");
        assert!(host_matches_search(&conn, None, "gru2"));
        assert!(host_matches_search(&conn, None, "call ana"));
        assert!(host_matches_search(&conn, None, "backup"));
        assert!(!host_matches_search(&conn, None, "sp4"));
    }

    #[test]
    fn the_note_excerpt_only_explains_what_the_card_does_not_show() {
        let conn = host_with_note("Role: storage\n- Nightly copy of GRU2 at 3 AM");
        assert_eq!(note_search_excerpt(&conn, &[], None, "storage").as_deref(), Some("Note: Role: storage"));
        assert_eq!(
            note_search_excerpt(&conn, &[], None, "gru2").as_deref(),
            Some("Note: ...tly copy of GRU2 at 3 AM")
        );
        // The label, the address or the user already answers.
        assert_eq!(note_search_excerpt(&conn, &[], None, "backup"), None);
        assert_eq!(note_search_excerpt(&conn, &[], Some("storage"), "storage"), None);
        assert_eq!(note_search_excerpt(&conn, &[], None, ""), None);
        assert_eq!(note_search_excerpt(&conn, &[], None, "absent"), None);
    }

    #[test]
    fn a_host_is_found_by_a_custom_field() {
        use oryxis_core::models::{CustomField, CustomFieldKind, CustomFieldValue};
        let site = CustomField::new("Datacenter", CustomFieldKind::List);
        let mut conn = host_with_note("Nightly copy");
        conn.custom_fields =
            vec![CustomFieldValue { field_id: site.id, value: "GRU2".into() }];
        let fields = [site];
        assert!(host_matches_search(&conn, None, "gru2"));
        assert_eq!(
            note_search_excerpt(&conn, &fields, None, "gru2").as_deref(),
            Some("Datacenter: GRU2")
        );
        // The note answers first, and a field unknown here has no name to show.
        assert_eq!(
            note_search_excerpt(&conn, &fields, None, "copy").as_deref(),
            Some("Note: Nightly copy")
        );
        assert_eq!(note_search_excerpt(&conn, &[], None, "gru2"), None);
    }

    #[test]
    fn an_excerpt_is_cut_on_characters_not_bytes() {
        let conn = host_with_note(&format!("{} manutenção às 2h {}", "ção ".repeat(20), "é".repeat(80)));
        let line = note_search_excerpt(&conn, &[], None, "manutenção").unwrap();
        assert!(line.contains("manutenção"), "{line}");
        assert!(line.chars().count() <= 56, "{line}");
    }

    #[test]
    fn elide_chars_cuts_on_characters_not_bytes() {
        assert_eq!(super::elide_chars("short", 30), "short");
        // Byte 30 of this falls inside a multi-byte character.
        let cjk = "部署到生产环境并重启所有服务然后检查日志确认没有错误";
        let cut = super::elide_chars(cjk, 10);
        assert_eq!(cut.chars().count(), 13);
        assert!(cut.ends_with("..."));
        assert_eq!(super::elide_chars("exactly", 7), "exactly");
    }

    use super::*;
    use std::time::Duration;

    #[test]
    fn snippet_placeholders_match_only_variable_shapes() {
        let ph = snippet_placeholders(
            "deploy {env:prod} --tag {tag} on ${HOME} with {} and {print $1} again {env}",
        );
        assert_eq!(
            ph,
            vec![
                ("env".to_string(), "prod".to_string()),
                ("tag".to_string(), String::new()),
            ]
        );
    }

    #[test]
    fn snippet_substitution_replaces_every_occurrence() {
        let vars = vec![
            ("env".to_string(), "staging".to_string()),
            ("tag".to_string(), "v2".to_string()),
        ];
        assert_eq!(
            substitute_snippet_vars("do {env} {tag} ${HOME} {env:prod}", &vars),
            "do staging v2 ${HOME} staging"
        );
    }

    #[test]
    fn parse_tags_trims_dedups_and_keeps_order() {
        assert_eq!(
            parse_tags(" prod, web ,PROD,, db "),
            vec!["prod", "web", "db"]
        );
        assert!(parse_tags("  ,, ").is_empty());
    }

    #[test]
    fn quirk_label_round_trips_for_every_variant() {
        use oryxis_core::models::terminal_quirks::{
            BackspaceMode, FunctionKeyMode, HomeEndMode, OptionAsMeta, Osc52Override,
        };
        // label(m) -> from_label -> m must be the identity for every
        // variant, so the host-editor pick can't silently map a mode to
        // the wrong enum (the reverse of the label helpers).
        for m in [BackspaceMode::Del127, BackspaceMode::CtrlH] {
            assert_eq!(quirk_backspace_from_label(&quirk_backspace_label(m)), m);
        }
        for m in [HomeEndMode::Standard, HomeEndMode::Rxvt] {
            assert_eq!(quirk_home_end_from_label(&quirk_home_end_label(m)), m);
        }
        for m in [
            FunctionKeyMode::Xterm,
            FunctionKeyMode::LinuxConsole,
            FunctionKeyMode::Vt400,
            FunctionKeyMode::Rxvt,
        ] {
            assert_eq!(quirk_fn_keys_from_label(&quirk_fn_keys_label(m)), m);
        }
        for m in [
            OptionAsMeta::None,
            OptionAsMeta::OnlyLeft,
            OptionAsMeta::OnlyRight,
            OptionAsMeta::Both,
        ] {
            assert_eq!(quirk_option_as_meta_from_label(&quirk_option_as_meta_label(m)), m);
        }
        for m in [Some(Osc52Override::On), Some(Osc52Override::Off), None] {
            assert_eq!(quirk_osc52_from_label(&quirk_osc52_label(m)), m);
        }
        // An unknown label falls back to the default (never panics).
        assert_eq!(quirk_backspace_from_label("garbage"), BackspaceMode::Del127);
        assert_eq!(quirk_fn_keys_from_label("garbage"), FunctionKeyMode::Xterm);
        assert_eq!(quirk_option_as_meta_from_label("garbage"), OptionAsMeta::None);
        assert_eq!(quirk_osc52_from_label("garbage"), None);
    }

    #[test]
    fn bell_mode_code_round_trips_and_defaults_to_beep() {
        for m in BellMode::ALL {
            assert_eq!(BellMode::from_code(m.code()), m);
        }
        // Unknown / legacy values fall back to the default (beep).
        assert_eq!(BellMode::from_code("garbage"), BellMode::Beep);
        assert_eq!(BellMode::default(), BellMode::Beep);
    }

    #[test]
    fn notification_mode_round_trips_and_defaults_to_os() {
        for m in NotificationMode::ALL {
            assert_eq!(NotificationMode::from_code(m.code()), m);
        }
        assert_eq!(NotificationMode::from_code("garbage"), NotificationMode::Os);
        assert_eq!(NotificationMode::default(), NotificationMode::Os);
    }

    #[test]
    fn clipboard_access_round_trips_and_defaults_to_write_only() {
        for m in ClipboardAccess::ALL {
            assert_eq!(ClipboardAccess::from_code(m.code()), m);
        }
        assert_eq!(ClipboardAccess::from_code("garbage"), ClipboardAccess::WriteOnly);
        assert_eq!(ClipboardAccess::default(), ClipboardAccess::WriteOnly);
        // Flag mapping: write-only allows write, blocks read; off blocks both.
        assert_eq!(ClipboardAccess::Off.flags(), (false, false));
        assert_eq!(ClipboardAccess::WriteOnly.flags(), (true, false));
        assert_eq!(ClipboardAccess::ReadWrite.flags(), (true, true));
    }

    #[test]
    fn keepalive_inherits_global_when_per_host_is_none() {
        assert_eq!(resolve_keepalive(None, "30"), Some(Duration::from_secs(30)));
        assert_eq!(resolve_keepalive(None, "60"), Some(Duration::from_secs(60)));
    }

    #[test]
    fn keepalive_global_zero_means_disabled() {
        assert_eq!(resolve_keepalive(None, "0"), None);
    }

    #[test]
    fn keepalive_per_host_zero_disables_even_when_global_is_set() {
        // Per-host explicit "0" must beat a non-zero global. This is
        // the escape hatch for users who want keepalive globally but
        // need it off on a specific host (rare, but it must work).
        assert_eq!(resolve_keepalive(Some(0), "30"), None);
        assert_eq!(resolve_keepalive(Some(0), "120"), None);
    }

    #[test]
    fn keepalive_per_host_overrides_global() {
        assert_eq!(resolve_keepalive(Some(60), "30"), Some(Duration::from_secs(60)));
        assert_eq!(resolve_keepalive(Some(15), "0"), Some(Duration::from_secs(15)));
    }

    #[test]
    fn keepalive_invalid_global_degrades_to_disabled() {
        // The settings field accepts arbitrary text; non-numeric values
        // must not panic. They collapse to disabled (parse() -> 0).
        assert_eq!(resolve_keepalive(None, "abc"), None);
        assert_eq!(resolve_keepalive(None, ""), None);
        assert_eq!(resolve_keepalive(None, "  "), None);
    }

    #[test]
    fn keepalive_per_host_wins_over_invalid_global() {
        // Even if the global setting is malformed, an explicit per-host
        // value must still apply.
        assert_eq!(resolve_keepalive(Some(45), "garbage"), Some(Duration::from_secs(45)));
    }

    #[test]
    fn default_auth_method_setting_round_trips_and_defaults_to_auto() {
        use oryxis_core::models::connection::AuthMethod;
        for m in [
            AuthMethod::Auto,
            AuthMethod::Password,
            AuthMethod::Key,
            AuthMethod::Agent,
            AuthMethod::Interactive,
            AuthMethod::PasswordPrompt,
            AuthMethod::Certificate,
            AuthMethod::SecurityKey,
        ] {
            let s = auth_method_to_setting(&m);
            assert_eq!(auth_method_from_setting(&s), m);
        }
        // Unknown / legacy values fall back to Auto, never panic.
        assert_eq!(auth_method_from_setting("garbage"), AuthMethod::Auto);
        assert_eq!(auth_method_from_setting(""), AuthMethod::Auto);
    }

    #[test]
    fn auth_method_picker_labels_round_trip() {
        // The editor stores the *localized* label and maps it back, so
        // both halves of the pair have to agree for every method the
        // picker offers: a missing arm silently degrades a saved host to
        // `Auto`, which is the failure this catches.
        use oryxis_core::models::connection::AuthMethod;
        for m in [
            AuthMethod::Password,
            AuthMethod::Key,
            AuthMethod::Agent,
            AuthMethod::Interactive,
            AuthMethod::PasswordPrompt,
            AuthMethod::Certificate,
            AuthMethod::SecurityKey,
        ] {
            let label = auth_method_label(&m);
            assert_eq!(auth_method_from_label(&label), m, "label was {label:?}");
        }
        // `Auto` has no label of its own: it is the fallback for anything
        // unrecognized, which is what makes a stale saved label survivable.
        assert_eq!(auth_method_from_label("nonsense"), AuthMethod::Auto);
    }

    #[test]
    fn default_env_vars_setting_round_trips_and_drops_blank_keys() {
        let rows = vec![
            crate::state::EnvVarForm { key: "LANG".into(), value: "en_US.UTF-8".into() },
            // Value carrying an '=' must survive (JSON, not KEY=VALUE lines).
            crate::state::EnvVarForm { key: "FLAGS".into(), value: "a=b=c".into() },
            // Blank / whitespace key is dropped; key is trimmed.
            crate::state::EnvVarForm { key: "  ".into(), value: "ignored".into() },
            crate::state::EnvVarForm { key: " LC_ALL ".into(), value: "C".into() },
        ];
        let serialized = env_vars_to_setting(&rows);
        let back = env_vars_from_setting(&serialized);
        assert_eq!(back.len(), 3);
        assert_eq!(back[0].key, "LANG");
        assert_eq!(back[0].value, "en_US.UTF-8");
        assert_eq!(back[1].value, "a=b=c");
        assert_eq!(back[2].key, "LC_ALL");
        // A malformed / legacy value yields an empty list, never an error.
        assert!(env_vars_from_setting("not json").is_empty());
        assert!(env_vars_from_setting("").is_empty());
    }

    #[test]
    fn edit_temp_file_sanitizes_hostile_basenames() {
        // The label keeps the remote name verbatim; the temp file name
        // must not let separators or reserved characters through.
        let (label, path) = edit_temp_file("/etc/we\"ird\\name:file.txt");
        assert_eq!(label, "we\"ird\\name:file.txt");
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.ends_with("we_ird_name_file.txt"), "{name}");
        // A backslash in the name must never escape the temp dir.
        assert_eq!(path.parent().unwrap(), std::env::temp_dir());

        let (_, path) = edit_temp_file("/tmp/../../x");
        assert_eq!(path.parent().unwrap(), std::env::temp_dir());
    }

    #[test]
    fn edit_temp_file_truncates_keeping_extension() {
        let long = format!("/d/{}.tar.gz", "a".repeat(300));
        let (label, path) = edit_temp_file(&long);
        assert_eq!(label.chars().count(), 307);
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.ends_with(".tar.gz"));
        // uuid prefix (43 chars incl. separators) + capped stem.
        assert!(name.chars().count() <= 43 + 120 + 1);

        // Unicode names survive intact.
        let (_, path) = edit_temp_file("/srv/配置ファイル.yaml");
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.ends_with("配置ファイル.yaml"));
    }

    /// A login script's variables come from every part a user can type,
    /// and NEVER from a secret step: a credential is a reference, so it
    /// has no text to scan in the first place.
    #[test]
    fn login_script_placeholders_scan_text_and_patterns_only() {
        use oryxis_core::login_script::{ExpectPattern, LoginStep, SecretRef, SendPayload};
        let steps = vec![
            LoginStep {
                expect: Some(ExpectPattern::Suffix("{env} opt>".into())),
                send: SendPayload::Text("{asset}".into()),
                timeout_ms: 0,
                optional: false,
            },
            LoginStep {
                expect: Some(ExpectPattern::Suffix("password:".into())),
                send: SendPayload::Secret(SecretRef::TargetPassword),
                timeout_ms: 0,
                optional: false,
            },
            // Repeated name keeps its first appearance and default.
            LoginStep {
                expect: None,
                send: SendPayload::Text("{asset:web-01}".into()),
                timeout_ms: 0,
                optional: false,
            },
        ];
        let vars = login_script_placeholders(&steps);
        assert_eq!(
            vars,
            vec![
                ("env".to_string(), String::new()),
                ("asset".to_string(), String::new()),
            ]
        );
    }

    /// A regex step can carry braces that are regex quantifiers, not
    /// placeholders; the shared grammar already rejects those shapes.
    #[test]
    fn login_script_placeholders_ignore_regex_quantifiers() {
        use oryxis_core::login_script::{ExpectPattern, LoginStep, SendPayload};
        let steps = vec![LoginStep {
            expect: Some(ExpectPattern::Regex(r"opt\d{2,3}>$".into())),
            send: SendPayload::Text("x".into()),
            timeout_ms: 0,
            optional: false,
        }];
        assert!(login_script_placeholders(&steps).is_empty());
    }
}

#[cfg(test)]
mod notice_tests {
    use super::{await_click, NoticeRegistry};
    use std::time::Duration;

    #[test]
    fn a_notice_taken_back_before_it_was_up_is_closed_when_it_comes_up() {
        let mut registry = NoticeRegistry::<u8>::default();
        assert_eq!(registry.take_back("a"), None);
        assert_eq!(registry.register("a", 1), Err(1), "handed back, to be closed");
        // The mark is spent: the tag is not refused forever.
        assert_eq!(registry.register("a", 2), Ok(()));
        assert_eq!(registry.take_back("a"), Some(2));
        assert_eq!(registry.forget("a"), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_click_wait_ends_on_the_click_the_take_back_or_its_bound() {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(true).unwrap();
        assert!(await_click(rx, Duration::from_secs(120)).await);
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        tx.send(false).unwrap();
        assert!(!await_click(rx, Duration::from_secs(120)).await);
        // A service that never says anything: the bound, no more.
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<bool>();
        let started = tokio::time::Instant::now();
        assert!(!await_click(rx, Duration::from_secs(120)).await);
        assert_eq!(started.elapsed(), Duration::from_secs(120));
        drop(tx);
    }
}
