//! Terminal pane / PTY / input / search messages.

use iced::keyboard;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum TerminalMessage {
    PtyOutput(Uuid, Vec<u8>),  // (pane_id, bytes)
    /// Headless harness only (`pane blank "Label"`): split the focused
    /// pane of the tab in front with a pane that is not a terminal, or
    /// open one as a tab of its own when no terminal tab is in front.
    #[cfg(feature = "harness")]
    HarnessBlankPane(String),
    /// A local host's startup command is due: its pane produced output
    /// and then went quiet. Carries the output-batch count the timer was
    /// armed at, so a shell still printing (a MOTD, a slow profile)
    /// re-arms instead of firing into the middle of the banner.
    LocalStartupDue(Uuid, u64),
    /// One-shot wake-up that force-flushes a stalled DEC `?2026`
    /// synchronized update on the given pane (`pane_id`). Armed by the
    /// `PtyOutput` handler when output stops mid-update; without it an app
    /// that opens a sync update and blocks on input freezes the screen.
    TerminalSyncFlush(Uuid),
    /// Scrollback find-bar (C1). All four act on the ACTIVE pane of the
    /// active terminal tab (the bar only ever shows there).
    /// Open the find-bar (Ctrl+F over the terminal) and focus its input.
    TerminalSearchOpen,
    /// The find-bar needle changed: rebuild matches and scroll the first
    /// hit into view.
    TerminalSearchInput(String),
    /// Step the active match forward (`true`, Enter) or backward
    /// (`false`, Shift+Enter), wrapping, and scroll it into view.
    TerminalSearchStep(bool),
    /// Close the find-bar (Esc) and drop the match set; the terminal keeps
    /// focus.
    TerminalSearchClose,
    /// Wake-up for a running login script (issue #122). The engine
    /// checks its per-step deadline on poll, and poll is driven by
    /// output, so a bastion that goes silent would never time out
    /// without this. The generation makes a stale tick from a finished
    /// run a no-op instead of an abort of the run after it.
    LoginScriptTick(uuid::Uuid, u64),
    /// Password-suggest popup (issue #117). Move the selection by
    /// `i32` rows, wrapping. The first move ENGAGES the popup: until
    /// then nothing is selected and Enter still belongs to the prompt.
    PasswordSuggestNavigate(i32),
    /// Send the credential at `usize` to the pane the popup belongs to,
    /// then close. Decrypt happens here, never at show time. The row
    /// rides in the message rather than being read back from the
    /// selection: a click must work even when the popup opened under a
    /// stationary cursor, where no hover ever fires.
    PasswordSuggestPick(usize),
    /// Close the popup without sending anything (Esc, a click on the
    /// terminal, a tab switch, a disconnect). The prompt's signature
    /// stays recorded, so it does not immediately reopen.
    ///
    /// There is deliberately no Hover message: hover highlighting comes
    /// from the row button's own `Status::Hovered` styling, and letting
    /// hover set the SELECTION would arm Enter, so brushing the mouse
    /// across the popup (which opens at the caret, right where the
    /// pointer sits) plus an Enter aimed at the prompt would send a
    /// secret nobody picked.
    PasswordSuggestDismiss,
    /// New scroll offset of the popup's row list, reported by its own
    /// `on_scroll`. Tracked so keyboard navigation scrolls only when the
    /// selection would leave the viewport, instead of yanking the list
    /// on every arrow press (same contract as the SFTP row list).
    PasswordSuggestScrolled(f32),
    /// History-suggest popup (issue #266). Move the selection by `i32`
    /// rows, wrapping; the first move ENGAGES the popup, and until then
    /// Enter still belongs to the shell.
    HistorySuggestNavigate(i32),
    /// Put the command at `usize` on the line (the rest of it after the
    /// typed prefix, or the whole command over an erased line), and
    /// submit it when `bool` is set (Shift+Enter). The row rides in the
    /// message for the same reason the password pick's does: a click
    /// must work where no hover ever fired.
    HistorySuggestPick(usize, bool),
    /// Close the popup and keep it down until the line is submitted or
    /// emptied (Esc). Typing never sends this: the next echo refilters.
    HistorySuggestDismiss,
    /// Scroll offset of the popup's row list, from its own `on_scroll`.
    HistorySuggestScrolled(f32),
    /// Broadcast input (C2): arm / disarm fan-out of keystrokes, pastes and
    /// snippets to every pane of the tab at `usize`. Toggled by the status
    /// segment, the tab context menu and the `ToggleBroadcastInput` hotkey.
    /// Arming requires a split tab: on a single-pane tab the handler
    /// refuses with a hint toast (the segment and menu entry are not
    /// rendered there, so only the hotkey / palette reach it).
    ToggleTabBroadcast(usize),
    /// Broadcast input (C2): flip whether the pane at `Uuid` participates in
    /// its tab's broadcast (the per-pane observer opt-out).
    TogglePaneBroadcastOptOut(Uuid),
    KeyboardEvent(keyboard::Event),
    /// A keyboard event a widget already CAPTURED: a focused text input
    /// typed it (an edit, a caret move, its own Ctrl+A, an `on_submit`
    /// Enter). Handled exactly like `KeyboardEvent` except that it never
    /// reaches the SFTP list router, whose arrows / Backspace / type-ahead
    /// would otherwise act on the list behind the field being typed in,
    /// nor the PTY (issue #284: a focused chat field typed into the shell
    /// under the pointer as well).
    KeyboardEventCaptured(keyboard::Event),
    /// Text committed by the OS IME (e.g. a composed CJK character).
    /// Arrives separately from `KeyboardEvent`; forwarded to the active
    /// PTY in `dispatch_terminal` behind the same focus guards.
    TerminalImeCommit(String),
    /// IME preedit (composition) update, e.g. the pinyin syllables while a
    /// CJK input method is composing. Stored on the focused pane's
    /// `TerminalState` so the `ime_host` overlay can render it at the
    /// caret; an empty string clears it.
    TerminalImePreedit(String),
    /// Focus a pane (click). Routes keyboard / snippets / paste to it.
    FocusPane(iced::widget::pane_grid::Pane),
    /// Drag a pane divider to resize.
    ResizePane(iced::widget::pane_grid::ResizeEvent),
    /// Rearrange the panes of ONE tab by dragging a pane's header
    /// (issue #208 item 4). The grid resolves the target itself, so the
    /// event arrives already carrying where the pane was dropped.
    PaneDrag(iced::widget::pane_grid::DragEvent),
    /// Split the focused pane of the active tab along an axis, opening the
    /// connection picker to fill the new pane.
    SplitPane(iced::widget::pane_grid::Axis),
    /// Like `SplitPane` but targets a specific tab (from its right-click
    /// menu), so it works even when that tab isn't the active one.
    SplitTabPane(usize, iced::widget::pane_grid::Axis),
    /// Close a pane (closes its tab if it was the tab's last one).
    /// `Some(pane_id)` targets that exact pane, re-resolved at dispatch
    /// time (the context-menu row: focus and the active tab can change
    /// via hotkeys while the menu overlay is open, and the pane may be
    /// gone entirely, a safe no-op). `None` closes the focused pane of
    /// the active tab (the hotkey path).
    ClosePane(Option<Uuid>),
    /// Re-dial ONE pane in place, keeping its terminal and scrollback
    /// (issue #208). The pane-scoped counterpart of `ReconnectTab`,
    /// which is tab-wide and rebuilds a split tab's live siblings along
    /// with the dead pane. Raised by the ended pane's bar and by the
    /// pane header's button; the Reconnect action on a split
    /// tab reaches the same code directly, for whichever pane holds the
    /// focus, ended or not.
    RestartPane(Uuid),
    /// Bring one dead pane back, whatever it was: the bar's Reconnect
    /// button and the countdown. A lone remote pane goes through its
    /// tab's reconnect, anything else through [`Self::RestartPane`].
    ReconnectPane(Uuid),
    /// Stop trying to bring this pane back by itself, cancelling a dial
    /// that is running for it.
    StopReconnecting(Uuid),
    /// The same for whichever pane holds the focus (the palette action).
    StopReconnectingFocused,
    /// Bring back every pane of the vault whose link dropped.
    ReconnectAll,
    /// Every second while a pane is counting down to its next try.
    ReconnectTick,
    /// A local pane's shell exited, reported by the child-exit signal
    /// `PtyHandle` hands out. Deliberately not driven by the output
    /// stream ending: a pty's reader cannot see a child die (see
    /// `PtyHandle::take_child_exit`), so the stream would only ever
    /// report teardown.
    ///
    /// The generation is the guard, like `LoginScriptTick`'s: swapping a
    /// pane's `TerminalState` drops the old PTY, so a restart-in-place
    /// ends the OLD session and this message arrives for a pane that is
    /// alive again. A stale generation is discarded.
    /// The third field is how the shell ended, when the OS said.
    LocalPaneEnded(Uuid, u64, Option<oryxis_terminal::ChildExit>),
    /// Move focus to the adjacent pane in a direction (keyboard nav).
    FocusPaneDir(iced::widget::pane_grid::Direction),
    /// Expand the focused pane to the whole tab, and back. `None` targets
    /// the active tab (hotkey); `Some(idx)` a specific one (tab menu).
    ToggleMaximizePane(Option<usize>),
    /// Expand a SPECIFIC pane to the whole tab, and back. Carries the
    /// right-clicked pane's id for the same reason `ClosePane` does: the
    /// menu overlay is not modal, so focus and the active tab can move
    /// out from under it.
    ToggleMaximizePaneAt(Uuid),
    /// Flip the orientation of the split that separates this pane from
    /// its neighbour (stacked <-> side by side).
    FlipPaneSplit(Uuid),
    /// Break a pane out of its split into a tab of its own (issue #208
    /// item 4). Carries the right-clicked pane's id for the same reason
    /// `ClosePane` does: the menu overlay is not modal, so focus and the
    /// active tab can move out from under it.
    ///
    /// Nothing about the session ends, so this is not a close followed
    /// by a connect: the pane itself moves, whole.
    MovePaneToNewTab(Uuid),
    /// Right-click on a pane's HEADER: raise that pane's context menu.
    ///
    /// The same menu the canvas offers, reached from a strip no terminal
    /// setting governs, so the pane's own actions stay available with
    /// right-click left on Paste. Carries no coordinates because a
    /// `MouseArea` reports THAT a right press happened, not where; the
    /// handler anchors it on the tracked cursor.
    ShowPaneHeaderMenu(Uuid),
    /// Periodic flush of buffered session-log output to the vault.
    SessionLogFlushTick,
    /// Emitted by the terminal widget when the user right-clicks. The
    /// dispatcher reads the clipboard and routes the text to the SSH
    /// session (if active) or the local PTY, mirroring Ctrl+Shift+V.
    TerminalPasteFromClipboard,
    /// Clipboard text handed back by the runtime for a pending paste, with
    /// the tab index the paste was requested FROM (`None` text = empty or
    /// unavailable). Every paste path funnels through here: the runtime is
    /// the only clipboard reader in the process, so a second concurrent read
    /// can't corrupt the heap (see `oryxis_terminal::host_clipboard`). The
    /// tab rides along because the read resolves later and the user may have
    /// switched tabs in between.
    TerminalPasteResolved(Uuid, Option<super::Redacted>),
    /// PRIMARY selection handed back by the runtime for a middle-click /
    /// Shift+Insert paste, with the tab it was requested FROM and the text
    /// that pane last selected itself. The system buffer wins (the user may
    /// have highlighted in another window), the pane's own selection is the
    /// fallback, and an empty pair falls through to the clipboard, which is
    /// what the gesture did before a pane had ever been selected in.
    /// Only ever sent where `oryxis_terminal::has_primary_selection` holds.
    TerminalPasteSelectionResolved(Uuid, Option<super::Redacted>, super::Redacted),
    /// The clipboard held no text for a paste, and these are the files it
    /// holds instead (a Copy in a file manager: Explorer puts only a file
    /// list there), for the tab the paste was requested FROM. They go
    /// where a drop on that tab's focused pane goes. This is how files
    /// reach an elevated window on Windows, where every drag from
    /// Explorer is refused by the system.
    TerminalPasteFilesResolved(Uuid, Vec<std::path::PathBuf>),
    /// Careful-paste confirmation: send the multi-line text held in
    /// `pending_paste` to the tab it was captured for (not the currently
    /// active one, which may have changed since).
    ConfirmPendingPaste,
    /// Careful-paste confirmation dismissed: drop the held text.
    CancelPendingPaste,
    /// Raw input bytes synthesized by the terminal widget (mouse-tracking
    /// reports, wheel-to-arrow translation). Routed to the active SSH
    /// session, falling back to the local PTY.
    TerminalInput(Vec<u8>),
    /// The user left-dragged in a pane whose remote app has mouse tracking
    /// on, so the drag is being reported instead of selecting text. Shows
    /// the "hold Shift to select" toast. Fires at most once per pane.
    TerminalMouseCaptureHint,
    /// The user plain-clicked (no Ctrl) a link in the terminal, so it
    /// selected instead of opening. Shows the "hold Ctrl and click to
    /// open" toast; under `HintMode::Once` it fires at most once per pane.
    TerminalLinkClickHint,
    /// Open the terminal context menu for a pane at a window-absolute
    /// point (right-click scheme = Menu). `(pane_id, x, y, selection)`,
    /// where `selection` is the live selection's text captured by the
    /// widget (`None` when empty), so the menu can offer "Copy".
    ShowTerminalContextMenu(Uuid, f32, f32, Option<String>),
    /// Open a pane's context menu from the KEYBOARD (the Menu key, or the
    /// palette row): anchored at the text cursor instead of a click point,
    /// with the pane's live selection read from the emulator, since no
    /// widget event carried it. Opens whatever the right-click scheme.
    ShowTerminalContextMenuAtCursor(Uuid),
    /// Copy the captured selection text to the clipboard (context-menu
    /// "Copy").
    TerminalCopySelection(String),
    /// Paste the X11 PRIMARY selection into a pane: middle-click, the
    /// paste-selection action, or the context-menu row. `(pane_id, text)`;
    /// the pane is explicit because every sender knows it (the widget
    /// captures its own at build time, the menu carries the right-clicked
    /// one) and the focused pane can change before this is handled. Never
    /// touches the system clipboard.
    TerminalPasteSelection(Uuid, super::Redacted),
    /// Flush the buffered OS drop (a multi-file drop arrives as one
    /// FileDropped per file): resolve the target pane and route the
    /// batch to its transport. Fired by a short debounce after the
    /// first file of the gesture.
    TerminalDropFlush,
    /// The OS-drop SFTP upload task streamed a progress event for a
    /// pane. Terminal events (Done / Failed / Cancelled) clear the
    /// pane's card and toast the outcome.
    TerminalDropProgress(Uuid, crate::state::DropProgress),
    /// User asked to cancel the pane's in-flight OS-drop upload.
    TerminalDropCancel(Uuid),
    /// Take the whole buffer (scrollback + screen) of a pane and ask where
    /// it goes (context-menu "Save Output As..."). `pane_id`. The text is
    /// read here and parked in `Oryxis::save_output`, never carried by a
    /// message.
    TerminalSaveOutput(Uuid),
    /// The answer to the save-output dialog: where the parked text goes.
    TerminalSaveOutputTo(crate::dispatch_terminal::SaveOutputDestination),
    /// The save-output dialog was dismissed: the parked text is dropped.
    TerminalSaveOutputCancel,
    /// The file write finished: the path written, or the error. A save
    /// dialog the user dismissed reports nothing.
    TerminalSaveOutputWritten(Result<String, String>),
    /// Copy only the pane's displayed viewport, scroll position included and
    /// off-screen history excluded (context-menu "Copy Screen"). `pane_id`.
    TerminalCopyScreen(Uuid),
    /// Copy the last command the pane's shell ran, with its output, as
    /// the shell marked them (OSC 133). `pane_id`.
    TerminalCopyLastCommand(Uuid),
    /// Drop a pane's scrollback history (context-menu "Clear
    /// Scrollback"). `pane_id`.
    TerminalClearScrollback(Uuid),
    /// Clear a pane's visual-bell flash after its short display window.
    TerminalBellFlashEnd(Uuid),
    /// The answer to "may this highlight rule run its snippet on this
    /// session" (C6). Remembered for the session either way.
    TriggerConfirmDecision(bool),
    /// Ctrl+click activated a link in a pane: `(pane_id, url)`. The
    /// widget hands the resolved target over instead of opening it,
    /// because what happens next (confirm, tunnel a loopback callback)
    /// depends on the pane's session.
    TerminalLinkActivated(Uuid, String),
    /// Ctrl+click activated a link in a RECORDING (the session player or
    /// the history viewer). Remote text with no session behind it: it is
    /// confirmed like a remote pane's link and never tunnelled.
    TerminalLinkActivatedInRecording(String),
    /// The answer to "open this link?". `false` opens nothing.
    TerminalLinkDecision(bool),
    /// Copy the pending link's target instead of opening it. Also an
    /// answer to the question, so it closes the dialog.
    TerminalLinkCopy,
    /// A link's callback tunnel settled: `(pane_id, port, url, result)`.
    /// The browser is launched from here on success, never before: the
    /// redirect can arrive a second after the user finishes at the
    /// provider, so the listener has to be up first.
    TerminalLinkTunnelReady(
        Uuid,
        u16,
        String,
        Result<std::sync::Arc<oryxis_ssh::ForwardSession>, String>,
    ),
    /// A callback tunnel closed itself (served its redirect, or waited
    /// out its unused timeout): `(pane_id, port)`. Drops the app's
    /// bookkeeping entry.
    TerminalLinkTunnelClosed(Uuid, u16),
}
