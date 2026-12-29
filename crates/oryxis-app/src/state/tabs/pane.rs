//! A pane: one live session inside a tab.
//!
//! What it is connected to (`PaneOrigin`, `TerminalTransport`), what the
//! shell has told us about itself (`PromptState` and the capture state
//! command history reads), the Files sidebar mounted beside it, and the
//! transfer surfaces that ride on it (ZMODEM, OS drops).

use super::super::*;

/// What a pane reconnects to, so a saved session group can reference it.
/// This is an explicit discriminator rather than inferring "local" from a
/// missing connection id: cloud/SSM/ECS panes also lack a saved
/// `Connection`, so `None`-means-local would mis-save them. `Ephemeral`
/// covers those (and any pane we can't reference by id); they are pruned
/// when a tab is saved as a session group.
#[derive(Debug, Clone)]
pub(crate) enum PaneOrigin {
    /// Live reference to a saved Connection by id.
    Host(Uuid),
    /// Quick-connect host: the id points into `Oryxis.quick_connects`, an
    /// in-memory store that is never persisted. Kept apart from `Host` so
    /// vault-backed features (edit in place, session groups, pin restore)
    /// opt in deliberately instead of dereferencing a dangling vault id.
    QuickHost(Uuid),
    /// A local terminal; the spec is captured so the same shell is restored.
    Local(LocalShellSpec),
    /// Cloud/SSM/ECS or otherwise non-referenceable pane.
    Ephemeral,
}

/// How a pane's session ended, once it has (`Pane::ended`).
///
/// A remote pane loses its link; a local shell EXITS, and the OS says
/// with what. The two used to share one word, "disconnected", which is
/// the wrong word for a shell that was asked to leave and left with a
/// code the user may want to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PaneEndVerdict {
    /// The remote session dropped.
    Disconnected,
    /// The remote session ENDED: its shell exited or its server closed
    /// it. Never dialled again by itself.
    LoggedOut,
    /// The local shell exited, with the status the OS reported when it
    /// reported one.
    Exited(Option<oryxis_terminal::ChildExit>),
}

impl PaneEndVerdict {
    /// The words for it, as the header suffix and the grid notice show
    /// them. A clean exit is just "exited": the code only appears when
    /// it says something (non-zero, or a signal).
    pub(crate) fn text(&self) -> String {
        use crate::i18n::t;
        match self {
            Self::Disconnected => t("status_bar_disconnected").to_string(),
            Self::LoggedOut | Self::Exited(None) => t("pane_exited").to_string(),
            Self::Exited(Some(exit)) => match (&exit.signal, exit.code) {
                (Some(signal), _) => t("pane_exited_signal").replacen("{signal}", signal, 1),
                (None, 0) => t("pane_exited").to_string(),
                // A code above `i32::MAX` is Windows reporting an
                // NTSTATUS (`0xC0000005` for an access violation), which
                // reads as one in hex and as noise in decimal.
                (None, code) if code > i32::MAX as u32 => {
                    t("pane_exited_code").replacen("{code}", &format!("0x{code:08X}"), 1)
                }
                (None, code) => t("pane_exited_code").replacen("{code}", &code.to_string(), 1),
            },
        }
    }
}

/// What a pane's session is FOR, which is not the same question as what
/// it connects to (`PaneOrigin`) or how (`TerminalTransport`).
///
/// It exists because the SFTP console (issue #188) dials through the
/// ordinary SSH path: it needs the host key prompt, the password prompt,
/// the proxy consent and the expanded jump chain, and the repo's answer
/// to "reuse the whole connect experience" is the one mosh already
/// established, which is to branch inside the `SshConnected` handler
/// rather than grow a second dialler.
///
/// So the dial has to carry the intent, and carrying it on the PANE is
/// what makes reconnect correct for free: `spawn_ssh_for_pane_conn`
/// rebuilds a pane's session in place, and without this a console whose
/// link dropped would come back as a SHELL, changing what the tab is
/// without anybody asking.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum PanePurpose {
    /// An interactive session with whatever is on the far side.
    #[default]
    Shell,
    /// An SFTP console. The dial ends with `open_sftp()` and the
    /// transport becomes `TerminalTransport::SftpShell`.
    SftpConsole,
}

/// Where a pane's remote shell stands in the OSC 133 prompt cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PromptState {
    /// No OSC 133 mark seen yet: the host has no shell integration and the
    /// command-history capture falls back to the echo heuristic.
    NoIntegration,
    /// `PromptEnd` (B) seen: the shell is reading a command line that starts
    /// at `col` of absolute grid row `abs_line`.
    AtPrompt { abs_line: i64, col: u16 },
    /// A command is running or the prompt is being redrawn; input is a
    /// program's stdin and must never be recorded.
    Busy,
}

/// Per-pane state of the history-suggest popup (issue #266), the one
/// that offers commands from the host's history as the user types.
///
/// The popup is driven from the OUTPUT funnel, not from the keystroke:
/// what the user typed is only known to be a command line once its echo
/// is on the grid at a prompt, which is the same evidence the history
/// capture itself demands. So a user write marks the pane `pending`, and
/// the next output batch for it reads the line back and decides.
#[derive(Debug, Default)]
pub(crate) struct HistorySuggestState {
    /// A user write reached this pane since the last probe. Consumed by
    /// the probe that finds the echo (or finds nothing to complete),
    /// kept while the grid has not caught up with the mirror yet.
    pub pending: bool,
    /// Esc, or a pick, holds the popup down for the rest of this line:
    /// cleared when the line is submitted or emptied.
    pub muted: bool,
    /// The host's history (most recently used first), decrypted once per
    /// composed line and dropped when the line is submitted or emptied.
    pub pool: Option<Vec<String>>,
}

/// A command submitted while `AtPrompt` whose echo had not reached the grid
/// yet (a paste with a trailing newline arrives before the round trip). The
/// echoed line is read back from these coordinates when `OutputStart`
/// confirms the shell accepted a command.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PendingCapture {
    pub b_abs: i64,
    pub b_col: u16,
}

/// In-band command capture: what the shell itself reported it parsed, via
/// `OSC 633 ; E`. This is the only capture path that survives a multiplexer
/// (under tmux the app's grid is tmux's repaint of every pane, so reading
/// the command back from it would splice the neighbouring pane's row into
/// the text), and the only one that can't mistake a keystroke for a command:
/// the text comes from the shell, not from the screen.
#[derive(Debug, Default, Clone)]
pub(crate) struct InbandCapture {
    /// True once this pane saw its first `E`. From then on the grid-reading
    /// and heuristic paths are off for this pane: keeping them alongside
    /// would double-record every command, and under tmux the outer grid's
    /// prompt belongs to whichever pane tmux drew there last.
    pub seen: bool,
    /// The reported command line, held until the `OutputStart` that confirms
    /// the shell actually ran it (a bare Enter or a Ctrl+C never reaches one).
    pub pending: Option<String>,
}

/// The live remote transport feeding a terminal pane. SSH and Telnet
/// expose the same session surface (write / resize / senders /
/// is_alive / close), so every generic pane path calls through this
/// enum; features that need the SSH machinery underneath (SFTP mounts,
/// OS detection, exec channels) reach it via [`TerminalTransport::ssh`]
/// and simply don't exist for Telnet panes. An enum rather than a
/// trait object because only the pane path branches, and the SSH arm
/// must keep handing out its concrete `Arc<SshSession>`.
#[derive(Debug, Clone)]
pub(crate) enum TerminalTransport {
    Ssh(Arc<SshSession>),
    Telnet(Arc<oryxis_telnet::TelnetSession>),
    Serial(Arc<oryxis_serial::SerialSession>),
    /// A session carried over mosh. It was STARTED by SSH and does not
    /// hold on to it: the SSH connection is TCP and dies the moment the
    /// address changes, which is the moment mosh exists for, so keeping
    /// it would give the tab two lifetimes and let half of it break
    /// exactly when the other half proved its worth. What needs SSH
    /// asks for its own; see `mosh_files_open_in_new_tab`.
    Mosh(Arc<oryxis_mosh::MoshSession>),
    /// An interactive SFTP console (issue #188): the pane's far side is
    /// not a shell but a REPL of ours, speaking `sftp(1)`'s command set
    /// over a channel on a live SSH session.
    ///
    /// `ssh()` answers `None` even though there IS an SSH session
    /// underneath, and that is the point rather than an oversight. What
    /// that accessor gates is the feature set a SHELL pane offers (an
    /// SFTP mount beside it, OS detection, the AI exec channel), and
    /// none of those mean anything pointed at a console: a mount beside
    /// a mount, a probe that would have to type into a prompt that does
    /// not run commands. The console holds its own `Arc<SshSession>`
    /// for the one thing it needs it for, which is knowing whether the
    /// link is still there.
    SftpShell(Arc<oryxis_ssh::sftp_shell::SftpShellSession>),
}

impl TerminalTransport {
    /// The inner SSH session, for the SSH-only feature paths.
    pub fn ssh(&self) -> Option<&Arc<SshSession>> {
        match self {
            TerminalTransport::Ssh(s) => Some(s),
            TerminalTransport::Telnet(_)
            | TerminalTransport::Serial(_)
            | TerminalTransport::Mosh(_)
            | TerminalTransport::SftpShell(_) => None,
        }
    }

    /// The inner mosh session, for the one thing only mosh can answer.
    ///
    /// Every other transport reports its health by being up or down, and
    /// `is_alive` covers both. mosh is up while it is out of touch, on
    /// purpose, so "alive" stops being the whole answer and something
    /// has to carry the rest.
    pub fn mosh(&self) -> Option<&Arc<oryxis_mosh::MoshSession>> {
        match self {
            TerminalTransport::Mosh(s) => Some(s),
            TerminalTransport::Ssh(_)
            | TerminalTransport::Telnet(_)
            | TerminalTransport::Serial(_)
            | TerminalTransport::SftpShell(_) => None,
        }
    }

    /// Whether this session outlives the network changing underneath
    /// it.
    ///
    /// What it decides is where the tab's file browsing LIVES. The
    /// hybrid surfaces multiplex SFTP on the pane's own SSH connection,
    /// and a session that survives roaming does not have one to
    /// multiplex on: the SSH that started it was let go precisely
    /// because it would not have survived. So those surfaces open a
    /// tab of their own instead, where the connection is visibly its
    /// own thing and can die without taking the shell with it.
    pub fn survives_roaming(&self) -> bool {
        matches!(self, TerminalTransport::Mosh(_))
    }

    pub fn write(&self, data: &[u8]) -> Result<(), String> {
        match self {
            TerminalTransport::Ssh(s) => s.write(data).map_err(|e| e.to_string()),
            TerminalTransport::Telnet(s) => s.write(data).map_err(|e| e.to_string()),
            TerminalTransport::Serial(s) => s.write(data).map_err(|e| e.to_string()),
            TerminalTransport::Mosh(s) => s.write(data).map_err(|e| e.to_string()),
            TerminalTransport::SftpShell(s) => s.write(data).map_err(|e| e.to_string()),
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        match self {
            TerminalTransport::Ssh(s) => s.resize(cols, rows),
            TerminalTransport::Telnet(s) => s.resize(cols, rows),
            TerminalTransport::Mosh(s) => s.resize(cols, rows),
            // The console redraws its own prompt and re-columnizes its
            // own listings, so it wants the width even though nothing
            // remote is listening for it.
            TerminalTransport::SftpShell(s) => s.resize(cols, rows),
            // A serial line has no window size; resize is a no-op.
            TerminalTransport::Serial(_) => {}
        }
    }

    /// Clone of the resize sender (SSH window-change / Telnet NAWS) so
    /// the terminal state forwards viewport changes directly. `None`
    /// for serial, which has no viewport concept.
    pub fn resize_sender(&self) -> Option<tokio::sync::mpsc::UnboundedSender<(u16, u16)>> {
        match self {
            TerminalTransport::Ssh(s) => Some(s.resize_sender()),
            TerminalTransport::Telnet(s) => Some(s.resize_sender()),
            TerminalTransport::Mosh(s) => Some(s.resize_sender()),
            TerminalTransport::SftpShell(s) => Some(s.resize_sender()),
            TerminalTransport::Serial(_) => None,
        }
    }

    /// Clone of the input sender for in-band query replies (cursor
    /// position report, DECRQM, ...), which remote programs block on.
    pub fn write_sender(&self) -> tokio::sync::mpsc::UnboundedSender<Vec<u8>> {
        match self {
            TerminalTransport::Ssh(s) => s.write_sender(),
            TerminalTransport::Telnet(s) => s.write_sender(),
            TerminalTransport::Serial(s) => s.write_sender(),
            TerminalTransport::Mosh(s) => s.write_sender(),
            TerminalTransport::SftpShell(s) => s.write_sender(),
        }
    }

    /// Whether the session is over because its far side ENDED it (the
    /// shell exited, the server closed the connection), as opposed to
    /// the link going away under it. What decides whether the pane is
    /// dialled again by itself: nobody who logs out wants to be logged
    /// back in. Settled by the time [`Self::is_alive`] answers `false`.
    pub fn ended_cleanly(&self) -> bool {
        match self {
            TerminalTransport::Ssh(s) => s.shell_exited(),
            TerminalTransport::Telnet(s) => s.closed_by_server(),
            TerminalTransport::Mosh(s) => s.finished(),
            TerminalTransport::SftpShell(s) => s.quit(),
            // A serial line has no far side that says goodbye: it stops
            // when the device goes away.
            TerminalTransport::Serial(_) => false,
        }
    }

    /// Whether the session behind this pane is still usable.
    ///
    /// **Every arm owes one ordering guarantee: it must read as DEAD
    /// BEFORE its output stream ends.** A new transport added here
    /// inherits that debt, and the compiler cannot name it: the match
    /// below will demand an arm, and say nothing about when the answer
    /// has to be settled.
    ///
    /// The reason is `SshDisconnected`. The end of a transport's output
    /// stream is what produces that message, and the handler discards it
    /// while this still says "alive", because since the mosh handover a
    /// superseded session reporting its own death is ordinary rather
    /// than exotic. So a session that really died and still answered
    /// "alive" here would get its own disconnect thrown away, leaving
    /// the tab reading connected over a dead link until the 30 s
    /// liveness sweep caught it (longer while the vault is soft-locked,
    /// which unmounts that sweep).
    ///
    /// The four existing arms satisfy it the same way: the reader task
    /// stores its death flag and only then drops the output sender, in
    /// one task with no await between (`reader_done` on SSH / Telnet /
    /// Serial, `alive` on mosh). Anything that settles a task later
    /// (a `JoinHandle`, a channel some OTHER task closes) is a race, not
    /// a guarantee, and was exactly what this replaced.
    pub fn is_alive(&self) -> bool {
        match self {
            TerminalTransport::Ssh(s) => s.is_alive(),
            TerminalTransport::Telnet(s) => s.is_alive(),
            TerminalTransport::Serial(s) => s.is_alive(),
            TerminalTransport::Mosh(s) => s.is_alive(),
            TerminalTransport::SftpShell(s) => s.is_alive(),
        }
    }

    /// Tear the session down (idempotent on every arm).
    pub fn close(&self) {
        match self {
            TerminalTransport::Ssh(s) => s.close(),
            TerminalTransport::Telnet(s) => s.close(),
            TerminalTransport::Serial(s) => s.close(),
            TerminalTransport::Mosh(s) => s.close(),
            TerminalTransport::SftpShell(s) => s.close(),
        }
    }
}

/// Sidebar Files tab state, one instance per pane: an SFTP channel
/// multiplexed on this pane's SSH session plus the browsing state.
/// The channel dies with the session, so `SshDisconnected` resets the
/// whole struct (keeping only the user's follow / hidden preferences).
/// A row of the sidebar Files browser as the double-click detector sees
/// it: the `..` row has no path of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FilesClickKey {
    Parent,
    Entry(String),
}

#[derive(Default)]
pub(crate) struct PaneFiles {
    /// The browser's backend: the SFTP channel on this pane's live
    /// `client::Handle`, or the app's own filesystem for a local shell
    /// (issue #145). `None` until the Files tab is first opened
    /// (mounted lazily so panes that never browse pay nothing).
    pub client: Option<crate::local_files::FilesClient>,
    /// True while the initial mount (open channel + first listing) is
    /// in flight, the guard against double-mounting on rapid clicks.
    pub mounting: bool,
    /// Current directory (absolute remote POSIX path). Empty until the
    /// first listing lands.
    pub path: String,
    /// The session's home directory, resolved at mount. Expands the
    /// `~`-relative cwd the OSC 0/2 title fallback produces.
    pub home: Option<String>,
    /// In-progress manual path edit (the header path is clickable,
    /// mirroring the SFTP pane's path editing); `None` = display mode.
    pub path_editing: Option<String>,
    /// In-progress inline rename: `(full remote path, edited name)`.
    pub rename: Option<(String, String)>,
    /// In-progress inline create: `(kind, typed name)`, rendered as an
    /// input row at the top of the list.
    pub new_entry: Option<(SftpEntryKind, String)>,
    /// Entries of `path`, sorted dirs-first / name-insensitive.
    pub entries: Vec<SftpEntry>,
    /// True while a `list_dir` (navigation or cwd follow) is in flight.
    pub loading: bool,
    /// Monotonic request stamp: every mount / list task carries the
    /// value at dispatch time and its completion is dropped unless it
    /// still matches (latest request wins). Bumped by
    /// `reset_for_disconnect` too, so a mount racing a reconnect can't
    /// install a client whose channel rode the dead session.
    pub req_seq: u64,
    pub error: Option<String>,
    /// An operation failed over a listing that is still valid (a
    /// transfer, a rename, a delete, a new entry): a dismissible banner
    /// above the rows, which stay. `error` takes the body over instead,
    /// and is for a listing that could not be produced. Lives until
    /// dismissed, a navigation elsewhere or a fresh mount; a re-list of
    /// the same folder keeps it.
    pub notice: Option<String>,
    /// Whether the browser follows the shell's OSC 7 cwd. `true` for a
    /// fresh pane; the pin toggle flips it.
    pub follow_disabled: bool,
    pub show_hidden: bool,
    /// Directories this browser actually adopted, most recent first,
    /// deduped, capped (issue #85; the SFTP pane's `path_history`
    /// sibling). Feeds the path combo-box dropdown. In-memory and
    /// host-scoped: `reset_for_disconnect` clears it.
    pub path_history: Vec<String>,
    /// Back / forward stacks; see `PaneState`'s for why they are not the
    /// recency list.
    pub nav_back: Vec<String>,
    pub nav_fwd: Vec<String>,
    pub nav_replay: bool,
    /// Whether the path combo-box dropdown is open.
    pub path_history_open: bool,
    /// Full paths of the selected rows (the SFTP pane's multi-select
    /// rule): a plain click selects one, Ctrl/Cmd-click toggles,
    /// Shift-click extends a range from `selection_anchor`. Cleared on
    /// navigation / mount / disconnect.
    pub selected: Vec<String>,
    /// Anchor row for shift-click range selection (mirrors the SFTP
    /// pane's `selection_anchor`); follows the last click that set a
    /// single selection or toggled a row.
    pub selection_anchor: Option<String>,
    /// Judges each row press against the previous one, on the OS's
    /// double-click terms (`crate::double_click`, the SFTP pane's rule).
    /// Fed by `SidebarFilesRowPressed`, which the row publishes ahead of
    /// its own press message.
    pub click_tracker: crate::double_click::ClickTracker<FilesClickKey>,
    /// What the last row press was, for the row message that follows it
    /// (taken only when the key matches).
    pub press_verdict: Option<(FilesClickKey, crate::double_click::ClickReport)>,
    /// The `..` row is the selection: a single click put it there (a
    /// double click goes up). Drawn only while no entry is selected, and
    /// cleared by a click on any entry and by every way out of the folder.
    pub parent_selected: bool,
    /// This browser's own transfer, run by the same queue machinery the
    /// dual-pane SFTP surface uses.
    ///
    /// Per PANE rather than per tab, because that is where the browser
    /// lives: a split tab can have two panes browsing two hosts, and one
    /// shared slot would make them fight. It also outlives the sidebar
    /// being closed and the tab losing focus, which is what lets a long
    /// transfer keep running and keep reporting from the tab strip.
    ///
    /// Deliberately NOT cleared by `reset_for_disconnect`: a transfer
    /// that died with its session still has to show why.
    pub transfer: crate::state::TransferSlot,
}

impl PaneFiles {
    /// Follow-cwd is stored inverted so `Default` gives "on".
    pub fn follow(&self) -> bool {
        !self.follow_disabled
    }

    /// Drop everything tied to the dead SSH session, keeping only the
    /// user's preferences (follow / hidden) for the reconnect. The
    /// request stamp bumps so any in-flight mount / listing on the old
    /// session is dropped when it completes.
    pub fn reset_for_disconnect(&mut self) {
        self.client = None;
        self.mounting = false;
        self.path.clear();
        self.home = None;
        self.path_editing = None;
        self.rename = None;
        self.new_entry = None;
        self.entries.clear();
        self.loading = false;
        self.req_seq += 1;
        self.error = None;
        // Host-scoped: a reconnect may land on another host's tree, so the
        // in-memory list goes. It is no longer a loss: the history is
        // persisted per host and `hydrate_files_recent` refills this on the
        // next mount (issue #114). Before that, closing the host was the
        // end of it.
        self.path_history.clear();
        self.path_history_open = false;
        self.selected.clear();
        self.selection_anchor = None;
        self.click_tracker.reset();
        self.parent_selected = false;
    }

    /// Record an adopted directory in the combo-box history: most
    /// recent first, a revisit moves the entry to the top, capped so
    /// the dropdown stays scannable (issue #85, the SFTP pane's rule).
    /// Record leaving `previous` for a new directory. Clears the forward
    /// stack, because branching off mid-history is a new future.
    pub fn push_nav(&mut self, previous: String) {
        const NAV_CAP: usize = 100;
        // A back / forward step consumes the flag instead of recording:
        // its arrival is the history being replayed, not a new visit.
        if std::mem::take(&mut self.nav_replay) {
            return;
        }
        if previous.is_empty() {
            return;
        }
        self.nav_back.push(previous);
        self.nav_fwd.clear();
        if self.nav_back.len() > NAV_CAP {
            self.nav_back.remove(0);
        }
    }

    /// Pop the previous directory, remembering `current` so Forward can
    /// come back to it. `None` when there is nowhere to go.
    pub fn nav_go_back(&mut self, current: String) -> Option<String> {
        let target = self.nav_back.pop()?;
        self.nav_fwd.push(current);
        self.nav_replay = true;
        Some(target)
    }

    /// The mirror of [`Self::nav_go_back`].
    pub fn nav_go_forward(&mut self, current: String) -> Option<String> {
        let target = self.nav_fwd.pop()?;
        self.nav_back.push(current);
        self.nav_replay = true;
        Some(target)
    }

    pub fn push_path_history(&mut self, path: String) {
        const PATH_HISTORY_CAP: usize = 20;
        if path.is_empty() {
            return;
        }
        self.path_history.retain(|p| p != &path);
        self.path_history.insert(0, path);
        self.path_history.truncate(PATH_HISTORY_CAP);
    }

    /// Stamp a new outgoing request (mount or listing) and return its
    /// sequence value for the completion message to carry.
    pub fn next_req(&mut self) -> u64 {
        self.req_seq += 1;
        self.req_seq
    }
}

/// A login script answering an interactive bastion on one pane.
///
/// Holds NO secrets: `conn_id` is what a fired `SecretRef` is resolved
/// against at send time, so a soft vault lock (which zeroizes the key)
/// simply makes the next resolution fail instead of leaving a decrypted
/// credential parked in app state.
#[derive(Debug)]
pub(crate) struct LoginScriptRun {
    pub runner: oryxis_core::login_script::ScriptRunner,
    /// Whose credentials the script's `SecretRef` steps mean.
    pub conn_id: Uuid,
    /// Deferred until the run finishes: sending it up front would land
    /// in the bastion's menu instead of the asset's shell, and a
    /// menu-driven bastion drains type-ahead it did not ask for.
    pub pending_startup: Option<String>,
    /// The startup snippet's actions, held the same way: started as a
    /// run when the script finishes, dropped with it on an abort.
    pub pending_run: Option<(String, Vec<oryxis_core::models::SnippetStep>)>,
    /// Generation for the timeout tick, so a stale wake-up from a run
    /// that already finished cannot abort the one after it.
    pub generation: u64,
}

impl Pane {
    /// The SAVED connection this pane runs on, if any. `None` for local
    /// shells, cloud / ephemeral panes, and quick-connect hosts, which
    /// live outside `Oryxis::connections` and so carry no stored
    /// per-host settings to look up.
    pub fn saved_conn_id(&self) -> Option<Uuid> {
        match &self.origin {
            PaneOrigin::Host(id) => Some(*id),
            PaneOrigin::QuickHost(_) | PaneOrigin::Local(_) | PaneOrigin::Ephemeral => None,
        }
    }

    /// What to CALL this pane: the shell's own title when auto-title is
    /// on and it set one, else the pane's connection label.
    ///
    /// The pane-scoped twin of `TerminalTab::auto_label`, which answers
    /// the same question for a whole tab and reaches into
    /// `self.active()` to do it. A pane has no `custom_name` to
    /// outrank either source, because renaming is a tab gesture.
    ///
    /// `auto_title` is resolved by the caller (`Oryxis::tab_auto_title`)
    /// because it depends on the focused host's override, which a
    /// `Pane` cannot reach. Every pane of one tab therefore takes that
    /// tab's answer, which is also what the tab chip does.
    pub fn display_label(&self, auto_title: bool) -> &str {
        if auto_title
            && let Some(t) = self.term().and_then(|t| t.osc_title.as_deref())
            && !t.is_empty()
        {
            return t;
        }
        &self.label
    }
}

/// What one highlight rule has done on one pane this session (C6).
#[derive(Debug, Default)]
pub(crate) struct TriggerRuntime {
    /// When the rule's action last ran, so a log full of the same word
    /// produces one notification rather than one per line.
    pub last_fired: Option<std::time::Instant>,
    /// The user's answer to "may this rule type into this session".
    /// `None` = never asked, `Some(false)` = refused, and a refusal is
    /// remembered for the session so a hostile stream cannot re-ask
    /// until the user clicks the wrong button.
    pub snippet_allowed: Option<bool>,
    /// Set while the confirmation is on screen, so the next matching
    /// line does not queue a second one behind it.
    pub asking: bool,
}

/// How long a rule waits before its action can run again on the same
/// pane. Output arrives in bursts (a `tail -f` on a failing service, a
/// build printing the same warning per file), and a notification per
/// line is not a notification, it is a denial of service on the user's
/// attention.
pub(crate) const TRIGGER_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(5);

impl TriggerRuntime {
    /// Whether the action may run now, stamping the time when it may.
    pub fn take_turn(&mut self, now: std::time::Instant) -> bool {
        if let Some(last) = self.last_fired
            && now.duration_since(last) < TRIGGER_COOLDOWN
        {
            return false;
        }
        self.last_fired = Some(now);
        true
    }
}

/// One pane of a tab's grid. What every pane has, whatever it shows: its
/// identity, its label and where it was last drawn. What it SHOWS is the
/// [`PaneContent`]; today a terminal, and the remote desktop (embedded RDP /
/// VNC, EMBEDDED_RDP_PLAN.md) is the next kind. A path that only makes
/// sense for a terminal reaches it through [`Pane::term`] /
/// [`Pane::term_mut`], so a pane of another kind is passed over
/// explicitly, never by accident.
pub(crate) struct Pane {
    /// Stable identity used to route PTY output / session events to the
    /// right pane (the `pane_grid::Pane` handle is only unique within a
    /// tab's grid, this `Uuid` is unique across all tabs).
    pub id: Uuid,
    /// This pane's own connection label ("user@host", "Local Shell", ...).
    /// The tab bar shows the *focused* pane's label + icon, so a tab split
    /// across two hosts reads as whichever pane you're in.
    pub label: String,
    /// Screen rect of this pane's canvas as last drawn, written by a
    /// `bounds_reporter` wrapper each frame. Read by the OS-drop router
    /// to find the pane under the cursor: a split tab can hold panes on
    /// different hosts, so "the focused pane" is not always the pane the
    /// user dropped onto.
    pub bounds: crate::widgets::BoundsCell,
    /// What this pane reconnects to when restored from a saved session group.
    /// Defaults to `Ephemeral`; the creating site overrides it to `Host` or
    /// `Local` when the pane is referenceable.
    pub origin: PaneOrigin,
    /// What the pane shows.
    pub content: PaneContent,
}

/// A pane's own fields, borrowed beside its content
/// ([`Pane::split_term_mut`]).
pub(crate) struct PaneHead<'a> {
    pub id: Uuid,
    pub label: &'a str,
    pub origin: &'a PaneOrigin,
    pub bounds: &'a crate::widgets::BoundsCell,
}

/// The kinds of content a [`Pane`] can show.
pub(crate) enum PaneContent {
    /// A terminal: an alacritty grid fed by a PTY or a remote session.
    Terminal(Box<TerminalPane>),
    /// A pane that shows nothing and is connected to nothing. Only the
    /// headless harness (`pane blank`) and the unit tests make one: it is
    /// how the grid, the strip and every terminal-only path are proven to
    /// treat a pane that is NOT a terminal before the remote desktop
    /// arrives as the first real one.
    #[cfg_attr(not(any(test, feature = "harness")), allow(dead_code))]
    Blank,
    /// A remote desktop (embedded RDP, EMBEDDED_RDP_PLAN.md): the
    /// session's framebuffer, drawn by `widgets::remote_desktop_view`.
    RemoteDesktop(Box<RemoteDesktopPane>),
}

/// A remote desktop pane's own state.
pub(crate) struct RemoteDesktopPane {
    /// The framebuffer the session thread writes and the widget reads.
    pub surface: Arc<Mutex<oryxis_rdp::RdpSurface>>,
    /// Set by the session when it has news, cleared by the frame that
    /// reads the surface: one wake-up per frame, however many updates.
    pub wake: Arc<std::sync::atomic::AtomicBool>,
    pub status: RemoteDesktopStatus,
    /// When it ended, for the keys that act on a dead pane
    /// (`Oryxis::dead_pane_key`). Only read while `status` says `Ended`.
    pub ended_at: Option<std::time::Instant>,
    /// Sends keys and the mouse to the session; a detached sender while
    /// the session is not up.
    pub input: oryxis_rdp::RdpInputSender,
    /// The dial generation this pane is on: a restart or a redial after
    /// the certificate question bumps it, and news, ends and openings
    /// carrying an older one are dropped (the stopped session's own end
    /// lands after the new dial began).
    pub seq: u64,
    /// The dial through an SSH gateway while it runs (the tunnel and the
    /// prompts it raises): closing the pane aborts it.
    pub dial_task: Option<iced::task::Handle>,
    /// The password the user typed for this desktop (none was stored),
    /// written by the dial that asked, kept for the redial after the
    /// certificate question and dropped once the session is up or over.
    /// Shared with the dial task so it never rides a `Message`.
    pub typed_password: Arc<Mutex<Option<oryxis_rdp::Password>>>,
    /// The same for the RD Gateway's password, when its identity keeps
    /// none: one dial through a gateway may stop on two certificate
    /// questions, and neither redial asks for it again.
    pub typed_gateway_password: Arc<Mutex<Option<oryxis_rdp::Password>>>,
    /// The Microsoft Entra ID sign-in this dial got, kept like a typed
    /// password: the redial after the certificate question does not send
    /// the person to the browser again.
    pub entra_login: Arc<Mutex<Option<Arc<oryxis_rdp::EntraLogin>>>>,
    /// Certificate fingerprints the user let through for this dial only
    /// ("Connect once", and "Trust" when the pin could not be written):
    /// a list, because one dial through an RD Gateway may ask twice (the
    /// gateway's certificate, then the desktop's), each answer redialling
    /// with the earlier ones still let through. Emptied by `redial`.
    pub accept_once: Vec<String>,
    /// Every key goes to the desktop, the app's own chords included
    /// (toggled by Ctrl+Alt+Enter); off, the app keeps its window, tab
    /// and pane chords.
    pub capture_all: bool,
    /// The desktop takes the pointer's MOVEMENT (a virtual machine with
    /// a relative mouse, QEMU's Pointer Motion Change): a click holds the
    /// local cursor (`Oryxis::pointer_grab`) and Ctrl+Alt+G lets it go.
    /// Said again by every connection that is so.
    pub relative_pointer: bool,
    /// The host is view only (its `rd_options`, read at the dial): no
    /// input goes, so the pointer is never held for it.
    pub view_only: bool,
    /// The End key went down with Ctrl and Alt and was sent as Delete
    /// (mstsc's Ctrl+Alt+End): its release lets go of Delete.
    pub end_as_delete: bool,
    /// The host shares the clipboard with the desktop (its
    /// `rd_options`, read at the dial): this machine's text is handed in
    /// when the desktop is about to get the keyboard.
    pub clipboard: bool,
    /// The name of the folder of this device the desktop sees (and may
    /// change), while one is shared; said when the session comes up and
    /// on the status bar.
    pub shared_folder: Option<String>,
    /// The connect of this dial has said so already (a reconnect does
    /// not say it again).
    pub folder_announced: bool,
    /// Stops the session when dropped. In a mutex because teardown asks
    /// through `&Pane` ([`Pane::close_session`]).
    pub stop: Mutex<Option<oryxis_rdp::RdpStop>>,
    /// The tiles' images, kept between frames by the widget.
    pub tiles: crate::widgets::TileCache,
    /// The desktop's bell is flashing it (the terminal's bell setting,
    /// Flash), cleared by `TerminalBellFlashEnd`.
    pub bell_flash: bool,
    /// The server can shut down, reboot and reset the machine (VNC's xvp):
    /// the pane's menu offers it. Cleared at each dial.
    pub power: bool,
    /// A VNC session's file transfer (asked what its connection speaks
    /// whenever it is needed); `None` for RDP and while dialling.
    pub files: Option<oryxis_vnc::VncFiles>,
}

/// The certificate question a remote desktop dial stopped on: an
/// endpoint whose certificate this device has not pinned (or pinned as
/// another one), asked in `Modal::RdpCertificate`.
#[derive(Debug, Clone)]
pub(crate) struct RdpCertificateQuestion {
    pub pane_id: Uuid,
    /// The pane's dial generation when it was asked: an answer for a pane
    /// that moved on since (restarted, closed) is dropped.
    pub seq: u64,
    pub hostname: String,
    pub port: u16,
    /// The SSH gateway the desktop is reached through: part of the pin.
    pub gateway_id: Option<Uuid>,
    /// The RD Gateway the desktop is reached through (its key form):
    /// part of the pin. `None` for the gateway's own certificate.
    pub rd_gateway: Option<String>,
    /// The certificate is the RD Gateway's own, not the desktop's.
    pub of_rd_gateway: bool,
    /// The desktop logs in with Microsoft Entra ID: its login is not
    /// bound to the certificate, so the question says what a wrong one
    /// costs.
    pub entra: bool,
    pub sha256: String,
    /// The fingerprint pinned for this endpoint before, when it is a
    /// different one: the certificate CHANGED.
    pub pinned: Option<String>,
}

/// How a remote desktop dial or session ended.
#[derive(Debug, Clone)]
pub(crate) enum DesktopEnd {
    /// The server closed it, with the reason.
    Closed(String),
    /// Its owner stopped it.
    Stopped,
    /// It failed, with what to say.
    Failed(String),
    /// The server's certificate is not one this device trusts for it:
    /// the user is asked, and the pane dials again on an answer.
    CertificateRefused(Box<oryxis_rdp::ServerCertificate>),
    /// The RD Gateway's certificate is not one this device trusts for
    /// it: asked the same way, pinned as the gateway's own endpoint.
    GatewayCertificateRefused(Box<oryxis_rdp::ServerCertificate>),
    /// No password was stored and the user dismissed the question.
    PasswordDeclined,
}

/// A started session's handles, from the dial task to `update`. A slot
/// because `Message` is `Clone` and the stop is not; taken once. Dropped
/// untaken (the pane went first), the stop drops with it, which ends the
/// session.
#[derive(Clone, Default)]
pub(crate) struct DesktopSessionSlot(Arc<Mutex<Option<StartedSession>>>);

/// What a session that started hands its pane.
pub(crate) struct StartedSession {
    pub stop: oryxis_rdp::RdpStop,
    pub input: oryxis_rdp::RdpInputSender,
    /// A VNC session's file transfer.
    pub files: Option<oryxis_vnc::VncFiles>,
}

impl DesktopSessionSlot {
    pub fn new(stop: oryxis_rdp::RdpStop, input: oryxis_rdp::RdpInputSender) -> Self {
        Self(Arc::new(Mutex::new(Some(StartedSession { stop, input, files: None }))))
    }

    /// A VNC session, with its file transfer.
    pub fn vnc(stop: oryxis_rdp::RdpStop, input: oryxis_rdp::RdpInputSender, files: oryxis_vnc::VncFiles) -> Self {
        Self(Arc::new(Mutex::new(Some(StartedSession { stop, input, files: Some(files) }))))
    }

    pub fn take(&self) -> Option<StartedSession> {
        self.0.lock().ok().and_then(|mut slot| slot.take())
    }
}

impl std::fmt::Debug for DesktopSessionSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DesktopSessionSlot")
    }
}

/// Where a remote desktop session stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RemoteDesktopStatus {
    Connecting,
    /// The dial stopped on the server's certificate and the user is being
    /// asked about it: not dialling, so a launch queue moves on.
    Asking,
    Connected { width: u16, height: u16 },
    /// The connection went away and the session is dialling again by
    /// itself (`attempt` of at most `of`), the last picture still shown.
    /// Not a dial the launch queues wait on: it asks nobody anything.
    Reconnecting { attempt: u32, of: u32 },
    /// Waiting on the person to sign in with Microsoft Entra ID in the
    /// browser (the page the dial opened). Still dialling: the dial holds
    /// its prompt bridges and may ask more after it, so the launch and
    /// batch queues wait (Restart is allowed: it starts a new sign-in).
    SigningIn,
    /// Over, with what to say about it.
    Ended(String),
}

impl RemoteDesktopPane {
    /// A pane whose session is not up yet: it dials, then takes the
    /// session's handles with [`Self::attach`].
    pub fn dialing() -> Self {
        Self {
            surface: Arc::new(Mutex::new(oryxis_rdp::RdpSurface::new(1, 1))),
            wake: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            status: RemoteDesktopStatus::Connecting,
            ended_at: None,
            input: oryxis_rdp::RdpInputSender::detached(),
            seq: 0,
            dial_task: None,
            typed_password: Arc::new(Mutex::new(None)),
            typed_gateway_password: Arc::new(Mutex::new(None)),
            entra_login: Arc::new(Mutex::new(None)),
            accept_once: Vec::new(),
            capture_all: false,
            relative_pointer: false,
            view_only: false,
            end_as_delete: false,
            bell_flash: false,
            power: false,
            files: None,
            clipboard: true,
            shared_folder: None,
            folder_announced: false,
            stop: Mutex::new(None),
            tiles: crate::widgets::TileCache::default(),
        }
    }

    /// The session is over, with what to say about it.
    pub fn end(&mut self, said: String) {
        self.status = RemoteDesktopStatus::Ended(said);
        self.ended_at = Some(std::time::Instant::now());
    }

    /// The session started for this pane: its stop and its input.
    pub fn attach(&mut self, started: StartedSession) {
        if let Ok(mut slot) = self.stop.lock()
            && let Some(old) = slot.replace(started.stop)
        {
            old.stop();
        }
        self.input = started.input;
        self.files = started.files;
        self.dial_task = None;
    }

    /// Start over on the same pane (a restart, the redial after the
    /// certificate question): whatever runs stops, the picture is
    /// cleared, and the next dial gets a new generation, returned.
    /// Drop every password typed for this desktop (its own, its RD
    /// Gateway's) and its Entra sign-in: the session is up (it keeps its
    /// own copy), or over.
    pub fn forget_typed_passwords(&self) {
        for cell in [&self.typed_password, &self.typed_gateway_password] {
            if let Ok(mut typed) = cell.lock() {
                *typed = None;
            }
        }
        if let Ok(mut login) = self.entra_login.lock() {
            *login = None;
        }
    }

    pub fn redial(&mut self) -> u64 {
        self.stop();
        self.seq = self.seq.wrapping_add(1);
        self.status = RemoteDesktopStatus::Connecting;
        self.input = oryxis_rdp::RdpInputSender::detached();
        self.files = None;
        self.capture_all = false;
        self.relative_pointer = false;
        self.accept_once.clear();
        if let Ok(mut surface) = self.surface.lock() {
            *surface = oryxis_rdp::RdpSurface::new(1, 1);
        }
        self.tiles = crate::widgets::TileCache::default();
        self.seq
    }

    /// End the session now (the thread stops, the connection closes), or
    /// the dial still in flight.
    pub fn stop(&self) {
        if let Some(dial) = &self.dial_task {
            dial.abort();
        }
        if let Ok(mut slot) = self.stop.lock()
            && let Some(stop) = slot.take()
        {
            stop.stop();
        }
    }
}

/// A terminal pane's own state: the grid and (optionally) the remote
/// session feeding it, and everything that hangs off the byte stream.
pub(crate) struct TerminalPane {
    pub terminal: Arc<Mutex<TerminalState>>,
    /// Remote transport handle (SSH or Telnet; None for local shell).
    pub session: Option<TerminalTransport>,
    /// What this pane's session is for. Set before the dial and read by
    /// `wire_connected_pane`, which is what makes a console survive a
    /// reconnect as a console. See [`PanePurpose`].
    pub purpose: PanePurpose,
    /// True while an in-place reconnect dial for this pane is in
    /// flight, making a repeat `ReconnectTab` a no-op (a held chord or
    /// an auto-reconnect tick racing a manual click must not stack a
    /// second dial). Set when the reconnect spawns the dial; cleared by
    /// every completion (`SshConnected` attach, `SshDisconnected`,
    /// `PaneConnectError`).
    pub connecting: bool,
    /// The task carrying this pane's in-place dial (a split, a reconnect,
    /// a restored tab dialled at launch), so closing the pane or its tab,
    /// or the manual lock, STOPS a dial still in flight, and with it a
    /// command proxy parked on a login (issue #223). A plain handle, never
    /// `abort_on_drop`: the same task carries the session once connected,
    /// and a pane moves between tabs without being dropped. Only aborted
    /// while `connecting` ([`Pane::abort_dial`]); a live session is torn
    /// down by `session.close()` as always.
    pub dial_task: Option<iced::task::Handle>,
    /// Session log ID for terminal recording.
    pub session_log_id: Option<Uuid>,
    /// Recorded bytes not yet flushed to the vault. PTY output appends
    /// here; `Oryxis::flush_session_logs` drains it (size threshold, a
    /// periodic tick, disconnect, or window close). Batching keeps the
    /// vault from taking one write per SSH chunk.
    pub session_log_buf: Vec<u8>,
    /// Recording clock zero: set on the first recorded output batch, so
    /// chunk offsets (asciicast timing) count from the session's first
    /// byte rather than the connect handshake.
    pub session_log_t0: Option<std::time::Instant>,
    /// Arrival marks into `session_log_buf`: (byte position, ms since
    /// `session_log_t0`), one per PTY output batch. The flush splits
    /// the drained bytes at newline-aligned marks so the stored chunks
    /// carry real replay timing without extra writes mid-session.
    pub session_log_marks: Vec<(usize, i64)>,
    /// Resize marks into `session_log_buf`: (byte position, ms since
    /// `session_log_t0`, cols, rows), recorded when an output batch is
    /// processed on a grid whose size differs from the last recorded
    /// one. The flush interleaves these as `kind='r'` rows between the
    /// output chunks, so replay resizes at the same stream position the
    /// live grid did (the first batch records the initial geometry).
    pub session_log_resizes: Vec<(usize, i64, u16, u16)>,
    /// Last terminal geometry written to the recording; a change
    /// appends a resize mark (output-batch path, or the flush-cadence
    /// fallback for a resize with no output after it).
    pub session_log_last_size: Option<(u16, u16)>,
    /// Plain-text mirror of this recording on disk, resolved on the
    /// first flush that has bytes for it and kept for the rest of the
    /// session so the name cannot drift mid-recording. `None` while the
    /// mirror is off, or before the first flush.
    pub session_log_file: Option<std::path::PathBuf>,
    /// The mirror failed for this recording and was switched off for it
    /// (`flush_session_logs_inner`). Separate from `session_log_file`
    /// being empty, which the resolver reads as "not resolved yet" and
    /// would otherwise resolve again on the next flush: a folder that
    /// went away would then be retried every tick, the toast re-stamped
    /// each time, and a folder that came back would start a new file.
    /// Cleared with the recording it belongs to.
    pub session_log_file_stopped: bool,
    /// This pane's session ended and the pane is still here, waiting for
    /// the user to restart it or close it (issue #208).
    ///
    /// Set on every pane, alone in its tab or in a split, local or
    /// remote, through [`TerminalPane::end_with`]; the bar under the pane
    /// is drawn from it. A lone remote pane's tab is ALSO relabelled
    /// "(disconnected)", which is what the strip, the tab jump and the
    /// host lookups read.
    ///
    /// Cleared by the restart that replaces the session
    /// ([`TerminalPane::clear_end`]).
    pub ended: bool,
    /// When it ended: Enter and Ctrl+D act on a dead pane only after a
    /// quiet moment (`Oryxis::dead_pane_key`).
    pub ended_at: Option<std::time::Instant>,
    /// HOW the session ended, for the header suffix and the notice in
    /// the grid: `ended` says that it did, this says what happened. Set
    /// together with `ended` and cleared with it, so a restarted pane
    /// that later drops never shows the code of a shell two sessions
    /// ago.
    pub end_verdict: Option<PaneEndVerdict>,
    /// What this pane is doing about the link it lost: the countdown, the
    /// tries, why the last one failed. Outlives the dials in between and
    /// goes when a session is attached again. `None` on a pane that never
    /// lost one, and on one whose session was ended on purpose.
    pub link_loss: Option<crate::reconnect::LinkLoss>,
    /// How many tries the last outage took and when it was over, so one
    /// that starts again right away goes on counting.
    pub came_back: Option<(u32, std::time::Instant)>,
    /// True when the PTY runs a cloud plugin process (AWS
    /// `session-manager-plugin` for SSM / ECS Exec, `kubectl exec`): the
    /// pane carries no `session` handle because its transport IS that
    /// local process. Two consequences ride on it. The session talks SSM
    /// over a websocket whose idle timer kills it after ~20 min, so a
    /// plugin pane gets the resize-based keepalive while the window is
    /// unfocused (`TerminalTab::ssm_keepalive`); and a pane with a PTY
    /// but no handle is only LOCAL when this is false. `spawn_plugin_tab`
    /// is the one site that raises it. A fact of the PANE, not the tab:
    /// a plugin pane moved into a split of SSH panes keeps it, and the
    /// tab it left stops having it.
    pub plugin_backed: bool,
    /// Message that re-creates this pane's session, for Duplicate Tab,
    /// the dormant reopen and the pin spec. Set only where no saved
    /// `Connection` can be looked up: cloud exec sessions (ECS Exec,
    /// `kubectl` pod) and quick-connect hosts. Connection-backed panes
    /// leave it `None` and duplicate by host lookup instead. Travels
    /// with the pane, since it describes the pane's own session.
    pub relaunch: Option<Box<crate::messages::Message>>,
    /// Which local PTY this pane is currently listening to. Bumped every
    /// time one is wired in; `LocalPaneEnded` carries the value it was
    /// armed with, so the exit of a PTY this pane has already replaced
    /// is discarded instead of declaring a live shell dead. Unused by
    /// remote panes, which have a transport handle to test instead.
    pub local_generation: u64,
    /// True while a one-shot `TerminalSyncFlush` timer is armed for this
    /// pane. A DEC `?2026` synchronized update buffers output in vte until
    /// the matching ESU, a 2 MiB overflow, or a host-driven flush; an app
    /// that opens one and then blocks on input (docker compose's `(y/N)`
    /// prompt) would otherwise freeze the screen on the pre-update frame.
    /// The flag is the rising-edge guard so a long sync burst (one
    /// `PtyOutput` per coalesced batch) arms a single timer, not one each.
    pub sync_flush_scheduled: bool,
    /// Snippet-run marks of batches that ended with a DEC `?2026`
    /// synchronized update still open, fed once the text they follow is
    /// on the grid (`snippet_run::marks_to_feed`).
    pub held_run_marks: Vec<crate::snippet_run::RunMark>,
    /// Latest window title the shell set via OSC 0/2 (`None` once an OSC
    /// ResetTitle, or never set). When auto-title is on, the tab strip shows
    /// this instead of the connection label so a tab reads as the running
    /// program / remote prompt, like every other terminal.
    pub osc_title: Option<String>,
    /// True while the visual bell flash is showing on this pane (bell mode =
    /// Flash). Set when the shell rings, cleared by a short
    /// `TerminalBellFlashEnd` timer; drives a brief overlay in the widget.
    pub bell_flash: bool,
    /// Working directory the shell last reported via OSC 7, or (fallback)
    /// parsed from the OSC 0/2 title when the shell has no OSC 7
    /// integration (default Debian/Ubuntu PS1 titles `\u@\h: \w`, so the
    /// title carries the cwd, possibly `~`-relative). Used by the sidebar
    /// Files follow and so a new local shell can open in the focused
    /// pane's directory.
    pub cwd: Option<String>,
    /// True once a real OSC 7 report arrived; from then on the title
    /// fallback is ignored (OSC 7 is exact, titles are a heuristic).
    pub cwd_from_osc7: bool,
    /// Where the remote shell stands in the OSC 133 prompt cycle, driven by
    /// the marks drained per output batch. Gates the command-history capture:
    /// only input submitted while `AtPrompt` can be a command; everything
    /// else is a running program's stdin (sudo passwords, editor keystrokes)
    /// and is never recorded.
    pub prompt: PromptState,
    /// Mirror of the remote line editor, fed with every byte of user input
    /// so the capture knows what was on the command line at Enter.
    pub input_tracker: oryxis_terminal::InputTracker,
    /// A command submitted at the prompt whose echo had not reached the grid
    /// yet (paste with a trailing newline). Resolved when `OutputStart`
    /// arrives, at which point the echoed line is read back from the grid.
    pub pending_capture: Option<PendingCapture>,
    /// In-band command capture (`OSC 633 ; E`) for this pane.
    pub inband: InbandCapture,
    /// Latest OSC 9;4 progress the shell reported, drawn as a growing border
    /// around the tab. `None` (or state 0) means no active progress.
    pub progress: Option<oryxis_terminal::Progress>,
    /// Smart tabs: the command currently running here, stamped at the OSC
    /// 133 `OutputStart` mark and resolved at `CommandEnd` / next prompt.
    /// Only integrated hosts ever set one. Cleared on disconnect (a dead
    /// transport voids any in-flight timing).
    pub running_cmd: Option<crate::smart_tabs::CommandRun>,
    /// Smart tabs: the last command line the input capture saw submitted,
    /// consumed by the next `OutputStart` to label `running_cmd`.
    pub last_submitted: Option<String>,
    /// Smart tabs: why this pane's tab wants the user's eye (attention
    /// dot on the tab strip); the tab shows its panes' highest-priority
    /// cause. Cleared when the tab is viewed.
    pub attention: Option<crate::smart_tabs::TabAttention>,
    /// Instant of the last PTY output batch, driving the quiet-period
    /// (output-after-silence) detection.
    pub last_output: Option<std::time::Instant>,
    /// ZMODEM initiation sniffer, fed every output batch while NOT already
    /// transferring. Cheap (a few bytes of held-back state); it flags a
    /// `sz` / `rz` on the remote and hands over the byte stream.
    pub zmodem_detector: oryxis_zmodem::ZmodemDetector,
    /// `Some` while a login script is answering an interactive bastion
    /// on this pane (issue #122). Armed at session-ready, fed every
    /// output batch, and dropped the moment the run ends, the user
    /// types, or the session dies, so a lingering runner can never
    /// answer a prompt from the shell the user is now driving.
    pub login_script: Option<LoginScriptRun>,
    /// Per-rule trigger bookkeeping for this pane's session (C6), keyed
    /// by rule id: when it last fired, and whether the user has allowed
    /// its snippet to be sent.
    ///
    /// Session-scoped on purpose. The grant is consent to let REMOTE
    /// output type into this shell, so it dies with the session it was
    /// given for, exactly like the agent server's per-fingerprint
    /// grants die at vault lock.
    pub triggers: std::collections::HashMap<String, TriggerRuntime>,
    /// The ambiguous-width answer this pane was HANDED OVER with, set
    /// only on a mosh pane (J4).
    ///
    /// Every other pane reads the host's current setting on every output
    /// batch, so an edit applies to new output. A mosh pane cannot: the
    /// `AlacrittyScreen` inside the protocol was built with one answer at
    /// handover and there is no path to re-`set_options` it, so letting
    /// the funnel flip the PANE afterwards would leave the model and the
    /// screen it feeds disagreeing about how wide `│` is, which is the
    /// exact failure the mosh screen exists to prevent. Pinned here, so
    /// the setting behaves like encoding and TERM on a mosh host: it
    /// applies on the next connect.
    pub mosh_ambiguous_width: Option<bool>,
    /// The password prompt this pane last raised a suggestion popup for
    /// (issue #117): `(prompt text, absolute grid row)`.
    ///
    /// Reading the prompt off the grid is stateless, so EVERY output
    /// batch re-detects a prompt that is still on screen. This makes the
    /// popup edge-triggered, and it doubles as the dismissal memory: Esc
    /// leaves the signature set, so the next byte that arrives cannot
    /// undo the dismissal. The retry after a wrong password lands on a
    /// new row, which is why the row is part of the identity.
    pub password_prompt_sig: Option<(String, i64)>,
    /// History suggestions while typing (issue #266): see
    /// [`HistorySuggestState`] and `dispatch_history_suggest.rs`.
    pub history_suggest: HistorySuggestState,
    /// `Some` while a ZMODEM transfer owns this pane's byte stream: output
    /// is diverted to the driver (not the emulator) and input is frozen.
    /// Cleared when the transfer ends, which resumes the terminal.
    pub zmodem: Option<ZmodemPane>,
    /// `Some` while an OS drag-and-drop upload runs over SFTP on this
    /// pane's session (`drop.rs`). Unlike `zmodem` this does NOT divert
    /// the byte stream: the upload rides its own subsystem channel, so
    /// the terminal stays fully interactive. Drives the same overlay
    /// card the ZMODEM transfers use.
    pub drop_upload: Option<DropUploadPane>,
    /// Files from an OS drop waiting for the ZMODEM detector: the app
    /// typed `rz -y` and, when the detector sees the remote receiver
    /// start, `begin_zmodem_transfer` consumes these instead of opening
    /// the file picker. Cleared by the detect-timeout (remote has no
    /// lrzsz) and on disconnect.
    pub pending_drop_sources: Vec<std::path::PathBuf>,
    /// `HintMode::Once` bookkeeping: set once the "hold Shift to select"
    /// mouse-capture toast has fired for this pane, so it retires here.
    /// In-memory only, a fresh pane (new tab / host) starts over.
    pub mouse_hint_shown: bool,
    /// `HintMode::Once` bookkeeping: set once the "hold Ctrl and click"
    /// link toast has fired for this pane, or once the user has
    /// ctrl-clicked a link here (either way the gesture is known),
    /// retiring the hint for the pane.
    pub link_hint_shown: bool,
    /// Sidebar Files tab: the SFTP browser multiplexed on this pane's
    /// SSH session. Lazily mounted; reset on disconnect.
    pub files: PaneFiles,
    /// Scrollback find-bar (C1): true while the overlay is shown. The match
    /// set + active index live on the widget's `TerminalState.search`; this
    /// flag and `search_query` are the app-owned UI mirror so the find-bar's
    /// `text_input` renders without locking the terminal mutex in `view()`.
    pub search_open: bool,
    /// Mirror of the find-bar needle (drives the `text_input` value).
    pub search_query: String,
    /// Broadcast input (C2): while its tab is armed (`TerminalTab.broadcast`),
    /// a pane with this set is excluded, staying an observer. Cleared when the
    /// tab disarms so a later re-arm starts clean.
    pub broadcast_opt_out: bool,
    /// Legacy keyboard modes + feature toggles (C5), RESOLVED for this pane's
    /// host at connect (a `None` on the connection resolves to
    /// `DEFAULT_QUIRKS`). Read on the hot key path (`key_to_named_bytes`) and
    /// by the widget (mouse / title / OSC 52 gates), so the vault is never
    /// consulted per keystroke. Local shells keep `DEFAULT_QUIRKS`.
    pub quirks: oryxis_core::models::terminal_quirks::TerminalQuirks,
    /// Whether the emulator sat on the alternate screen after the last
    /// output batch. The `PtyOutput` funnel compares it against the
    /// fresh value to edge-detect the flip, which is the closest thing
    /// to an attach/detach signal a tmux client gives: attaching draws
    /// the alternate screen, detaching leaves it. The tmux tab refreshes
    /// on that edge (issue #158) and the falling edge also retires the
    /// pane's "attached here" hint (issue #159). vim/htop flip it too;
    /// a spare listing on a visible tmux tab is the accepted cost.
    pub alt_screen: bool,
}

/// Process-wide auto-title gate (OSC 0/2). Mirrors the `LayoutDirection`
/// global: set once at boot and whenever the user toggles it, read at
/// display time by `display_label` so the per-pane `osc_title` capture stays
/// unconditional (toggling never loses the captured title, it just hides it).
///
/// Default OFF: Oryxis is connection-oriented (like PuTTY / Termius), so the
/// curated tab label ("Local Shell", the host name) is the better default than
/// the shell's `\u@\h: \w` title. Users who want emulator-style titles (the
/// running program in the tab) opt in via the Terminal setting.
static AUTO_TITLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Enable/disable showing the shell-set OSC title in the tab strip.
pub(crate) fn set_auto_title(on: bool) {
    AUTO_TITLE.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the tab strip shows the shell-set OSC title (the user setting).
pub(crate) fn auto_title_enabled() -> bool {
    AUTO_TITLE.load(std::sync::atomic::Ordering::Relaxed)
}

/// Process-wide default AI chat mode for freshly created tabs. Mirrors the
/// `AUTO_TITLE` pattern: set once at boot and whenever the user changes the
/// "Default mode" setting, read in `TerminalTab::new_single` so every tab
/// starts on the user's chosen default without threading it through every
/// construction site. Stored as the `ChatMode` discriminant (0 = Plan,
/// 1 = Ask, 2 = Auto).
static DEFAULT_CHAT_MODE: std::sync::atomic::AtomicU8 =
    std::sync::atomic::AtomicU8::new(2);

/// Set the default chat mode applied to new tabs.
pub(crate) fn set_default_chat_mode(mode: crate::state::ChatMode) {
    let v = match mode {
        crate::state::ChatMode::Plan => 0,
        crate::state::ChatMode::Ask => 1,
        crate::state::ChatMode::Auto => 2,
    };
    DEFAULT_CHAT_MODE.store(v, std::sync::atomic::Ordering::Relaxed);
}

/// The default chat mode for a new tab (the user's "Default mode" setting).
pub(crate) fn default_chat_mode() -> crate::state::ChatMode {
    match DEFAULT_CHAT_MODE.load(std::sync::atomic::Ordering::Relaxed) {
        0 => crate::state::ChatMode::Plan,
        1 => crate::state::ChatMode::Ask,
        _ => crate::state::ChatMode::Auto,
    }
}

impl Pane {
    /// A terminal pane over `terminal`, with a fresh identity.
    pub fn new(label: String, terminal: Arc<Mutex<TerminalState>>) -> Self {
        Self {
            id: Uuid::new_v4(),
            label,
            bounds: crate::widgets::new_bounds_cell(),
            origin: PaneOrigin::Ephemeral,
            content: PaneContent::Terminal(Box::new(TerminalPane::new(terminal))),
        }
    }

    /// A [`PaneContent::Blank`] pane.
    #[cfg(any(test, feature = "harness"))]
    pub fn blank(label: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            label,
            bounds: crate::widgets::new_bounds_cell(),
            origin: PaneOrigin::Ephemeral,
            content: PaneContent::Blank,
        }
    }

    /// A remote desktop pane: a saved host's (`origin`), or the
    /// harness's.
    pub fn remote_desktop(label: String, origin: PaneOrigin, desktop: RemoteDesktopPane) -> Self {
        Self {
            id: Uuid::new_v4(),
            label,
            bounds: crate::widgets::new_bounds_cell(),
            origin,
            content: PaneContent::RemoteDesktop(Box::new(desktop)),
        }
    }

    /// The terminal this pane shows, when it shows one.
    pub fn term(&self) -> Option<&TerminalPane> {
        match &self.content {
            PaneContent::Terminal(t) => Some(t),
            PaneContent::Blank | PaneContent::RemoteDesktop(_) => None,
        }
    }

    /// The terminal this pane shows, when it shows one.
    pub fn term_mut(&mut self) -> Option<&mut TerminalPane> {
        match &mut self.content {
            PaneContent::Terminal(t) => Some(t),
            PaneContent::Blank | PaneContent::RemoteDesktop(_) => None,
        }
    }

    /// The remote desktop this pane shows, when it shows one.
    pub fn desktop(&self) -> Option<&RemoteDesktopPane> {
        match &self.content {
            PaneContent::RemoteDesktop(d) => Some(d),
            PaneContent::Terminal(_) | PaneContent::Blank => None,
        }
    }

    /// The remote desktop this pane shows, when it shows one.
    pub fn desktop_mut(&mut self) -> Option<&mut RemoteDesktopPane> {
        match &mut self.content {
            PaneContent::RemoteDesktop(d) => Some(d),
            PaneContent::Terminal(_) | PaneContent::Blank => None,
        }
    }

    /// The pane's own fields and its terminal, borrowed apart so a
    /// handler holding the terminal mutably can still read the label and
    /// the origin.
    pub fn split_term_mut(&mut self) -> Option<(PaneHead<'_>, &mut TerminalPane)> {
        let Pane { id, label, origin, bounds, content } = self;
        match content {
            PaneContent::Terminal(t) => Some((PaneHead { id: *id, label, origin, bounds }, t)),
            PaneContent::Blank | PaneContent::RemoteDesktop(_) => None,
        }
    }

    /// Whether this pane is a terminal running an ordinary session (not
    /// a tab's SFTP console, and not a pane of another kind).
    pub fn is_shell(&self) -> bool {
        self.term().is_some_and(|t| t.purpose != PanePurpose::SftpConsole)
    }

    /// Whether this pane is a tab's SFTP console ([`PanePurpose`]).
    pub fn is_sftp_console(&self) -> bool {
        self.term().is_some_and(|t| t.purpose == PanePurpose::SftpConsole)
    }

    /// Shared twin of [`Pane::split_term_mut`].
    pub fn split_term(&self) -> Option<(PaneHead<'_>, &TerminalPane)> {
        let Pane { id, label, origin, bounds, content } = self;
        match content {
            PaneContent::Terminal(t) => Some((PaneHead { id: *id, label, origin, bounds }, t)),
            PaneContent::Blank | PaneContent::RemoteDesktop(_) => None,
        }
    }

    /// Whether closing this pane would end something the user may want
    /// to keep: a live session, or a plugin-backed one (SSM, ECS Exec,
    /// kubectl) that has no handle to ask and is live until its verdict
    /// says otherwise. `tab_lost` is the tab's own "(disconnected)"
    /// verdict, which is how a LONE pane ends.
    pub fn holds_live_session(&self, tab_lost: bool) -> bool {
        match &self.content {
            PaneContent::Terminal(t) => {
                t.session.as_ref().is_some_and(|s| s.is_alive())
                    || (t.plugin_backed && !t.ended && !tab_lost)
            }
            PaneContent::RemoteDesktop(d) => {
                matches!(d.status, RemoteDesktopStatus::Connected { .. } | RemoteDesktopStatus::Reconnecting { .. })
            }
            PaneContent::Blank => false,
        }
    }

    /// When this pane's session ended, if it did and nothing is dialling
    /// a new one.
    pub fn ended_at(&self) -> Option<std::time::Instant> {
        match &self.content {
            PaneContent::Terminal(t) => t.ended_at.filter(|_| t.ended && !t.connecting),
            PaneContent::RemoteDesktop(d) => d.ended_at.filter(|_| matches!(d.status, RemoteDesktopStatus::Ended(_))),
            PaneContent::Blank => None,
        }
    }

    /// Whether an in-place dial for this pane (a split, a reconnect, a
    /// restored tab) is in flight.
    pub fn is_dialing(&self) -> bool {
        match &self.content {
            PaneContent::Terminal(t) => t.connecting,
            // Signing in still holds the dial's prompt bridges (the SSH
            // gateway's questions, a password the RD Gateway needs come
            // after it): the queues wait, as for a typed password.
            PaneContent::RemoteDesktop(d) => {
                matches!(d.status, RemoteDesktopStatus::Connecting | RemoteDesktopStatus::SigningIn)
            }
            PaneContent::Blank => false,
        }
    }

    /// End whatever this pane is connected to: a dial still in flight
    /// stops and a live session closes. Every teardown path (a tab or a
    /// pane closed, the manual lock) goes through here, so a new kind of
    /// pane answers it once.
    pub fn close_session(&self) {
        match &self.content {
            PaneContent::Terminal(t) => {
                t.abort_dial();
                if let Some(session) = &t.session {
                    session.close();
                }
            }
            PaneContent::RemoteDesktop(d) => d.stop(),
            PaneContent::Blank => {}
        }
    }
}

impl TerminalPane {
    /// The session is over, and the pane stays to say so.
    pub fn end_with(&mut self, verdict: PaneEndVerdict, now: std::time::Instant) {
        self.ended = true;
        self.ended_at = Some(now);
        self.end_verdict = Some(verdict);
    }

    /// A new session replaces the one this pane was reporting on, or is
    /// being dialled to.
    pub fn clear_end(&mut self) {
        self.ended = false;
        self.ended_at = None;
        self.end_verdict = None;
    }

    /// A session is attached: the outage, if there was one, is over.
    pub fn attached(&mut self, now: std::time::Instant) {
        self.clear_end();
        self.came_back = self.link_loss.take().map(|loss| (loss.tries, now));
    }

    /// Stop this pane's dial if one is still in flight. A connected
    /// pane's task carries its live session, which is closed through the
    /// session instead, so this leaves it alone.
    pub fn abort_dial(&self) {
        if self.connecting
            && let Some(handle) = &self.dial_task
        {
            handle.abort();
        }
    }

    pub fn new(terminal: Arc<Mutex<TerminalState>>) -> Self {
        Self {
            terminal,
            session: None,
            purpose: PanePurpose::default(),
            connecting: false,
            dial_task: None,
            session_log_id: None,
            session_log_buf: Vec::new(),
            session_log_t0: None,
            session_log_marks: Vec::new(),
            session_log_resizes: Vec::new(),
            session_log_last_size: None,
            session_log_file: None,
            session_log_file_stopped: false,
            ended: false,
            ended_at: None,
            end_verdict: None,
            link_loss: None,
            came_back: None,
            plugin_backed: false,
            relaunch: None,
            local_generation: 0,
            sync_flush_scheduled: false,
            held_run_marks: Vec::new(),
            osc_title: None,
            bell_flash: false,
            cwd: None,
            cwd_from_osc7: false,
            prompt: PromptState::NoIntegration,
            input_tracker: oryxis_terminal::InputTracker::new(),
            pending_capture: None,
            inband: InbandCapture::default(),
            progress: None,
            running_cmd: None,
            last_submitted: None,
            attention: None,
            last_output: None,
            zmodem_detector: oryxis_zmodem::ZmodemDetector::new(),
            login_script: None,
            triggers: std::collections::HashMap::new(),
            mosh_ambiguous_width: None,
            password_prompt_sig: None,
            history_suggest: HistorySuggestState::default(),
            zmodem: None,
            drop_upload: None,
            pending_drop_sources: Vec::new(),
            mouse_hint_shown: false,
            link_hint_shown: false,
            files: PaneFiles::default(),
            search_open: false,
            search_query: String::new(),
            broadcast_opt_out: false,
            // Xterm defaults until resolved for a real host at connect.
            quirks: oryxis_core::models::terminal_quirks::DEFAULT_QUIRKS,
            alt_screen: false,
        }
    }

    /// Attach a fresh session log to this pane, resetting the whole
    /// recording state. A reconnect reuses the pane, and a stale clock
    /// zero / last recorded geometry would leak the previous log's
    /// timeline into the new recording: offsets counting from the old
    /// session's first byte, and no initial resize row (the grid
    /// matches the "last recorded" size, so the change detector stays
    /// quiet and replay falls back to 80x24).
    pub fn start_session_log(&mut self, log_id: Uuid) {
        self.session_log_id = Some(log_id);
        self.session_log_buf.clear();
        self.session_log_t0 = None;
        self.session_log_marks.clear();
        self.session_log_resizes.clear();
        self.session_log_last_size = None;
        // A reconnect reuses the pane and starts a NEW recording, so the
        // mirror starts a new file too rather than appending the next
        // session onto the end of the last one.
        self.session_log_file = None;
        self.session_log_file_stopped = false;
    }
}

/// Live state of a ZMODEM transfer that has seized a pane's byte stream.
/// While present, `PtyOutput` for the pane is routed into `wire_tx`
/// (the driver's input) instead of the emulator, and keyboard input is
/// suppressed; the fields below drive the progress overlay.
pub(crate) struct ZmodemPane {
    pub direction: oryxis_zmodem::Direction,
    /// Feeds diverted terminal output into the transfer driver.
    pub wire_tx: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
    /// Set to request a cooperative cancel (drives a ZCAN).
    pub abort: Arc<std::sync::atomic::AtomicBool>,
    /// Current file name (once the peer advertises it).
    pub file_name: Option<String>,
    /// `(k, n)` on a multi-file upload; `None` for single files and
    /// downloads.
    pub batch: Option<(usize, usize)>,
    /// Bytes moved so far, and the advertised total when known.
    pub transferred: u64,
    pub total: Option<u64>,
    /// Files of a download that the driver finished on disk (a
    /// `FileDone` with a path). A completed download with none has no
    /// "saved to" coming after it, so its plain "done" chip stays.
    pub files_landed: usize,
    /// Output that arrived after the driver ended but before its
    /// terminal `Progress` cleared the divert (the `wire_tx` send
    /// fails once the driver drops its receiver). Replayed into the
    /// emulator at teardown so a fast prompt is never swallowed.
    pub late: Vec<u8>,
}

/// Live state of an OS-drop upload running over SFTP on a pane's
/// session. Same overlay card as [`ZmodemPane`], different plumbing: the
/// upload rides its own subsystem channel, so nothing is diverted and
/// the terminal stays interactive throughout.
pub(crate) struct DropUploadPane {
    /// Current top-level entry being sent (file or folder root).
    pub file_name: Option<String>,
    /// `(k, n)` position across the drop's top-level entries.
    pub batch: Option<(usize, usize)>,
    /// Bytes moved so far across the whole drop, and the pre-walked
    /// total (known up front, unlike ZMODEM's advertised sizes).
    pub transferred: u64,
    pub total: Option<u64>,
    /// Set by the overlay's Cancel; the upload task checks it on its
    /// progress tick, aborts the in-flight file and removes the partial.
    pub abort: Arc<std::sync::atomic::AtomicBool>,
    /// Remote directory the drop lands in. Read at `Done` to refresh
    /// the sidebar Files browser when it is showing this directory, so
    /// the uploaded entries appear without a manual refresh.
    pub dest_dir: String,
    /// Context parked while a destination conflict paused the upload
    /// and the overwrite modal is up; the resolve handler resumes the
    /// upload with it once the user answers.
    pub paused: Option<DropUploadPaused>,
}

/// Everything the resume handler needs to continue a drop upload after
/// the user answered an overwrite prompt. The SFTP client is NOT kept:
/// it is re-opened from the pane's live session on resume, so this stays
/// `Debug + Clone` (it rides `DropProgress`).
#[derive(Debug, Clone)]
pub(crate) struct DropUploadPaused {
    /// Remaining top-level plans; the first entry's first item is the
    /// conflicted file the answer applies to.
    pub plans: Vec<(String, Vec<crate::state::TransferItem>)>,
    /// Bytes already transferred before the pause.
    pub completed: u64,
    /// 0-based position of the paused entry across the whole drop, so
    /// the resume keeps the same displayed `(k, n)` batch position.
    pub index: usize,
    pub of: usize,
    /// Remote directory the drop lands in (kept so the resume stream
    /// can refresh the sidebar Files browser at `Done`).
    pub dest_dir: String,
    pub temp_name: bool,
}

/// Progress events streamed by the OS-drop SFTP upload task
/// (`begin_drop_sftp_upload`) back to the update loop. One terminal
/// event (`Done` / `Failed` / `Cancelled`) is guaranteed; it clears
/// [`Pane::drop_upload`] and toasts the outcome.
#[derive(Debug, Clone)]
pub(crate) enum DropProgress {
    /// Emitted once after the local walk: the whole drop's byte total.
    Plan { total: u64 },
    /// A top-level entry started uploading. `(k, n)` across entries.
    Entry { name: String, index: usize, of: usize },
    /// Cumulative bytes moved across the whole drop.
    Advanced { transferred: u64 },
    /// A destination file already exists: the upload paused and the
    /// overwrite modal is up. `paused` is what the resolve handler
    /// resumes with once the user answers.
    Conflict {
        prompt: Box<crate::state::OverwritePrompt>,
        item: crate::state::TransferItem,
        paused: DropUploadPaused,
    },
    Done,
    Failed(String),
    Cancelled,
}

#[cfg(test)]
mod verdict_tests {
    use super::PaneEndVerdict;
    use oryxis_terminal::ChildExit;

    /// A clean exit is one word; a code or a signal is named when it
    /// says something; a remote pane keeps the tab's own word.
    #[test]
    fn the_verdict_says_how_the_shell_ended() {
        let exit = |code: u32, signal: Option<&str>| {
            PaneEndVerdict::Exited(Some(ChildExit { code, signal: signal.map(str::to_string) }))
        };
        assert_eq!(exit(0, None).text(), "exited");
        assert_eq!(exit(1, None).text(), "exited with code 1");
        assert_eq!(exit(137, Some("SIGKILL")).text(), "ended by signal SIGKILL");
        assert_eq!(exit(0xC000_0005, None).text(), "exited with code 0xC0000005");
        assert_eq!(PaneEndVerdict::Exited(None).text(), "exited");
        assert_eq!(PaneEndVerdict::Disconnected.text(), "disconnected");
    }
}

#[cfg(test)]
mod trigger_tests {
    use super::{TriggerRuntime, TRIGGER_COOLDOWN};
    use std::time::Instant;

    #[test]
    fn a_rule_fires_once_and_then_waits_out_its_cooldown() {
        // The case this exists for: `tail -f` on a log that repeats the
        // same word. One notification, not one per line.
        let mut rt = TriggerRuntime::default();
        let t0 = Instant::now();
        assert!(rt.take_turn(t0));
        assert!(!rt.take_turn(t0));
        assert!(!rt.take_turn(t0 + TRIGGER_COOLDOWN - std::time::Duration::from_millis(1)));
        assert!(rt.take_turn(t0 + TRIGGER_COOLDOWN));
    }

    #[test]
    fn a_refusal_is_remembered_and_a_grant_is_too() {
        // Both answers stick for the session: a rule that could re-ask
        // on the next matching line would be a way to wear the user
        // down, and a grant that expired per line would be a dialog
        // storm.
        let mut rt = TriggerRuntime::default();
        assert_eq!(rt.snippet_allowed, None);
        rt.snippet_allowed = Some(false);
        assert_eq!(rt.snippet_allowed, Some(false));
        rt.snippet_allowed = Some(true);
        assert_eq!(rt.snippet_allowed, Some(true));
    }
}
