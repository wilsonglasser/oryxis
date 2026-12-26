//! Tabs, tab strip, tab menu, folders, icon picker, command palette, new-tab picker, window controls.

use iced::Point;
use uuid::Uuid;
use super::Message;

#[derive(Debug, Clone)]
pub enum TabsMessage {
    SelectTab(usize),
    /// A left press landed on a terminal tab chip, at this point in the
    /// chip's content space. Published ahead of the chip's own release
    /// message so the press is judged (`double_click`) when it landed.
    TabChipPressed(usize, Point),
    /// The chip's own click (a button publishes on release). Selects the
    /// tab, or does what `tab_double_click` says when the press it began
    /// with was the second half of a double click (issue #277). Kept apart
    /// from `SelectTab`, which every keyboard and programmatic door sends.
    TabChipClicked(usize),
    CloseTab(usize),
    /// The strip's own close X, as opposed to `Ctrl+W`, the tab context
    /// menu or the terminal's close handling. Delegates to `CloseTab`
    /// immediately, and exists only to start the close streak that arms
    /// the next chip on arrival: after a close the strip slides the
    /// following tab under a cursor that never moved, so a mouse close
    /// is the one path where revealing the next X at once is what the
    /// user asked for.
    CloseTabFromStrip(usize),
    /// Second step of closing a GROUPED tab: the confirmation said yes,
    /// so tear it down without asking again (issue #112). Carries the
    /// tab's id, not its position: the modal can sit open across an
    /// auto-reconnect (a remove + rebuild), which shifts every index
    /// after the reconnected tab, and a cached position would close a
    /// different tab than the one the user just confirmed.
    ConfirmCloseGroupedTab(Uuid),
    /// Second step of closing a tab with a LIVE session: the confirmation
    /// said yes, so disconnect and tear it down without asking again.
    /// Id like `ConfirmCloseGroupedTab`, for the same reason.
    ConfirmCloseLiveTab(Uuid),
    /// Bring back the last closed tab (issue #186), terminal or SFTP.
    /// Pops `Oryxis::closed_tabs` and reopens it through the same spec
    /// resolution a dormant pinned tab uses.
    ReopenClosedTab,
    TabHovered(usize),
    /// A chip's hover dwell expired: reveal its close X, unless the
    /// pointer has moved on since. Carries the hover episode
    /// (`HoverState::tab_hover_seq`) the timer was started with, which is
    /// what tells "still resting here" from "already two tabs away".
    TabCloseDwell(u64),
    /// Cursor left the tab at this index. It carries the index because the
    /// next tab's enter can arrive FIRST (see `HoverState::leave_tab`), so
    /// the clear has to know whose exit it is.
    TabUnhovered(usize),
    /// Cursor entered the `+` button during an active tab-reorder drag:
    /// slide the dragged tab to the end of its partition.
    TabDragToEnd,
    /// The cursor moved over the chip of tab `id` during an active
    /// reorder drag, at this point inside the chip (so already in the
    /// scrolled strip's own coordinates): the live slide.
    TabDragOverChip(uuid::Uuid, iced::Point),
    ShowNewTabPicker,
    HideNewTabPicker,
    NewTabPickerSearchChanged(String),
    NewTabPickerScrolled(f32),
    /// Enter pressed in the picker search: quick-connect when the input
    /// parses as `user@host[:port]`, otherwise a no-op.
    NewTabPickerSubmit,
    /// Drill into a group in the new-tab picker. For a cloud-query group
    /// this also kicks off (or refreshes) the resolve so the ECS tasks /
    /// K8s pods load. `Uuid` is the group id.
    NewTabPickerOpenGroup(Uuid),
    /// Step back out of a drilled-into group to the top-level picker list.
    NewTabPickerBack,
    ShowTabJump,
    HideTabJump,
    TabJumpSearchChanged(String),
    /// Translate a vertical mouse-wheel delta over the tab bar into a
    /// horizontal scroll on the tab strip. Carries the y-pixel delta;
    /// sign flips for natural-feeling navigation (wheel-down moves
    /// later tabs into view).
    TabBarWheel(f32),
    /// Two-step dispatch: close the modal first, then fire the inner
    /// message (SelectTab, OpenLocalShell, etc). Boxed to keep the enum
    /// variant size from blowing up.
    TabJumpSelect(Box<Message>),
    /// Open the command palette (`Ctrl+Shift+P`): resets the query and
    /// focuses the search input. Refused while the vault is locked.
    ShowCommandPalette,
    HideCommandPalette,
    PaletteQueryChanged(String),
    /// Two-step dispatch like `TabJumpSelect`: close the palette, then
    /// fire the row's real message (carried, not re-derived by index).
    PaletteActivate(Box<Message>),
    /// Replay a hotkey action from a palette row (reuses the per-action
    /// context gating in `dispatch_hotkey_action`).
    RunHotkeyAction(crate::hotkeys::HotkeyAction),
    /// The same action `n` times in a row: one touchpad pinch event can
    /// complete several zoom steps, and the canvas publishes one message
    /// per event.
    RunHotkeyActionRepeated(crate::hotkeys::HotkeyAction, u32),
    /// Navigate to a Settings section from anywhere: switches to the
    /// Settings view AND selects the section (`ChangeSettingsSection`
    /// alone only sets the section, assuming the view is already open).
    OpenSettingsSection(crate::state::SettingsSection),
    ShowIconPicker(Uuid),
    /// The icon picker for the host editor's host not saved yet.
    ShowIconPickerForNewHost,
    HideIconPicker,
    IconPickerSelectIcon(String),
    IconPickerSelectColor(String),
    IconPickerHexInputChanged(String),
    IconPickerIconSearchChanged(String),
    /// Open the HSV color popover, anchored at the current cursor.
    IconPickerOpenColorPopover,
    /// Dismiss the HSV color popover (click outside / pick done).
    IconPickerCloseColorPopover,
    IconPickerSave,
    IconPickerResetAuto,
    ShowTabMenu(usize),
    /// Right-click landed on the tab strip itself rather than on a chip
    /// (issue #186): open the strip's own menu at the cursor. A chip
    /// captures its right press, so this only ever fires from the empty
    /// area the strip also drags the window by.
    ShowTabBarMenu,
    ReconnectTab(usize),
    DuplicateTab(usize),
    DuplicateInNewWindow(usize),
    /// Pin / unpin a tab (from its context menu). Pinned tabs render first
    /// and are restored on the next launch.
    ToggleTabPin(usize),
    /// Open the rename dialog for a terminal tab (from its context menu).
    /// The name is transient: it lives for the tab's lifetime only and is
    /// never written back to the host or the pin spec.
    StartRenameTab(usize),
    /// Open the rename dialog for an SFTP tab (same transient semantics).
    StartRenameSftpTab(usize),
    TabRenameInput(String),
    /// Commit the rename dialog. An empty (or whitespace-only) name clears
    /// the custom name, restoring the automatic label.
    ConfirmTabRename,
    CancelTabRename,
    /// Hybrid tab (issue #61): flip the terminal tab at this index
    /// between its Terminal and Files-full (dual-pane SFTP) states.
    /// Fired by the tab context menu and the hotkey. The mode glyph and
    /// the status-bar segments send `ShowTabSurface` instead: with an
    /// SFTP console in the tab there are three surfaces, and a toggle
    /// cannot name which one it means.
    ToggleTabFilesMode(usize),
    /// Show one of the terminal tab's surfaces (Terminal / SFTP console
    /// / Files). One message across two mechanisms: Files is a tab-level
    /// mode, the other two are panes of the grid.
    ShowTabSurface(usize, crate::state::TabSurface),
    /// Promote the terminal tab's SFTP session to a standalone SFTP tab
    /// (the server-to-server surface); the hybrid state moves out.
    DetachTabSftp(usize),
    /// Close ONLY the terminal tab's SFTP session (back to a plain
    /// terminal tab): drops the browsing state + channel, the mode
    /// glyph disappears. The terminal keeps running.
    CloseTabSftpSession(usize),
    /// From an SFTP tab's context menu: focus a live terminal tab on
    /// the mounted host, or connect one.
    OpenTerminalForSftpTab(usize),
    /// Copy the focused pane's host address (`Connection.hostname`, so a
    /// DNS name or a literal IP, whichever the host is saved with) to the
    /// clipboard. From the tab context menu.
    CopyTabAddress(usize),
    ShowFolderActions(Uuid),
    StartRenameFolder(Uuid),
    FolderRenameInput(String),
    ConfirmRenameFolder,
    CancelFolderModal,
    /// Open the manual host-group editor side panel for this group.
    EditGroup(Uuid),
    /// Open the group editor in create mode with this group prefilled
    /// as the parent (folder kebab's "New subgroup").
    NewSubgroup(Uuid),
    /// Open the group editor in create mode at the vault root (no
    /// parent): the toolbar / empty-state "New group" button.
    NewGroup,
    GroupEditLabelChanged(String),
    /// Parent-group combo text (label matching, empty = root).
    GroupEditParentChanged(String),
    /// Open the icon/color picker routed to the group editor.
    ShowGroupEditIconPicker,
    /// Expand / collapse the group editor's Defaults section (D4).
    /// Collapsed by default: most groups are folders, and the
    /// inheritance fields would otherwise dominate a panel whose usual
    /// job is renaming.
    GroupEditToggleDefaults,
    /// Group default: login user hosts inherit when they name none.
    GroupEditDefaultUsername(String),
    /// Group default: port a NEW host in this group is created with.
    /// Never applied to hosts that already exist.
    GroupEditDefaultPort(String),
    /// Group defaults picked from a list: the label, or `None` for the
    /// explicit "not set" row that means "keep inheriting".
    GroupEditDefaultIdentity(Option<String>),
    GroupEditDefaultProxyIdentity(Option<String>),
    GroupEditDefaultTheme(Option<String>),
    GroupEditDefaultSnippet(Option<String>),
    /// Group default environment variables, merged by name with the
    /// host's and the other ancestors'.
    GroupEditEnvAdd,
    GroupEditEnvRemove(usize),
    GroupEditEnvKey(usize, String),
    GroupEditEnvValue(usize, String),
    SaveGroupEdit,
    CancelGroupEdit,
    StartDeleteFolder(Uuid),
    DeleteFolderKeepHosts,
    DeleteFolderWithHosts,
    CloseOtherTabs(usize),
    /// Second step of "Close other tabs": at least one of the tabs being
    /// dropped held a live session and the confirmation said yes, so
    /// tear them down without asking again. Carries the ID of the tab
    /// to KEEP (resolved at execution time, like the other Confirm
    /// variants: the modal survives index moves).
    ConfirmCloseOtherTabs(Uuid),
    CloseAllTabs,
    /// Second step of "Close all tabs", same contract as
    /// `ConfirmCloseOtherTabs`.
    ConfirmCloseAllTabs,
    MouseMoved(Point),
    /// A drag-out's payload finished preparing (issue #167): remote
    /// handles opened, runtime captured. It waits in the armed gesture
    /// until the cursor leaves the window, which is when the OS drag
    /// starts. Lives in the window domain rather than either browser's:
    /// both file surfaces raise it, and what escalates it is a window
    /// geometry test, not anything either browser owns.
    DragOutReady(Result<crate::drag_out::Prepared, String>),
    WindowResized(iced::Size),
    /// A window's scale factor, when it opens and whenever it changes.
    /// Carries the window's id: the value is keyed by it, not swapped.
    WindowRescaled(iced::window::Id, f32),
    /// OS window moved; carries the new outer position in logical
    /// desktop coordinates (negative on monitors left of / above the
    /// primary). Feeds the persisted window geometry so the next launch
    /// reopens on the same monitor at the same spot.
    WindowMoved(Point),
    /// Post-boot sanity check for the restored window position: if the
    /// saved coordinates landed on a monitor that is no longer there,
    /// move the window back onto the current monitor.
    WindowEnsureOnScreen,
    /// OS window gained (`true`) or lost (`false`) focus. Gates the
    /// cloud SSM/ECS keepalive ticker: it only runs while unfocused.
    WindowFocusChanged(bool),
    /// Periodic tick (mounted only while the window is unfocused and at
    /// least one SSM/ECS tab is open) that nudges those tabs' terminal
    /// size so the SSM idle timer resets and a long alt-tab away doesn't
    /// drop the session.
    SsmKeepaliveTick,
    /// Animation tick for the strip's running-command indicator (issue
    /// #146). Mounted only while some pane has a command in flight
    /// (smart tabs on): fast while one is past the long-command
    /// threshold (it drives the marching dots), slow below it (it only
    /// has to catch the crossing).
    BusyAnimTick,
    /// Cursor entered / left a panel tab (Settings, network tools).
    /// Drives the hover-revealed close X, and the flag the press
    /// handler reads to arm a reorder drag, exactly like `TabHovered`
    /// does for a session tab.
    PanelTabHovered(crate::state::PanelKind),
    PanelTabUnhovered(crate::state::PanelKind),
    /// Close a panel tab (issue #120). Selecting one goes through
    /// `NavigationMessage::ChangeView(kind.view())` instead, so there is
    /// no matching Select variant.
    ClosePanelTab(crate::state::PanelKind),
    WindowDrag,
    WindowResizeDrag(iced::window::Direction),
    /// Press on the side-panel editor drawer's edge handle: arms a
    /// width-resize drag. `MouseMoved` tracks the cursor against the
    /// press position; the global left-release ends it (and persists
    /// the width, see `ChatSidebarResizeStop`).
    SidePanelResizeStart,
    /// Double-click on a N/S edge, fill the full monitor height while
    /// keeping horizontal position and width.
    WindowExpandVertical,
    WindowMinimize,
    WindowMaximizeToggle,
    /// OS truth about the maximized state, reconciled asynchronously
    /// after a `WindowResized`. Win+Up/Down, aero snap, the taskbar's
    /// Restore, and dragging the custom title bar down all change the
    /// OS state without firing `WindowMaximizeToggle`, so the optimistic
    /// flag would silently go stale and take the edge-resize border and
    /// `WindowResizeDrag` down with it. Carries the snapped size of the
    /// `WindowResized` that triggered the query: `window_windowed_size`
    /// is committed here, once the OS has answered, rather than in the
    /// resize handler where the stale flag could let a monitor-sized
    /// rectangle through as the "windowed" size.
    ///
    /// `fullscreen` is the OS truth too, but only where the OS can change
    /// it behind our back (`Some` on macOS, whose green button enters
    /// native fullscreen without ever reaching `WindowFullscreenToggle`,
    /// issue #238). `None` elsewhere: F11 is the only door there, and a
    /// value captured at resize time could land after an F11 and undo it.
    WindowStateSynced { maximized: bool, fullscreen: Option<bool>, size: iced::Size },
    /// macOS only: the fullscreen state read again once AppKit's
    /// transition has finished. Leaving native fullscreen resizes the
    /// window DURING the animation and clears winit's state only at
    /// `windowDidExitFullScreen`, after the last of those resizes, so the
    /// reconcile they trigger still reads "fullscreen". Carries nothing
    /// else, so a late arrival cannot commit a stale size.
    WindowFullscreenSettled(bool),
    WindowFullscreenToggle,
    /// Clears the "Press F11 to exit fullscreen" banner. Fired by a
    /// timed `Task::perform` 3 s after entering fullscreen.
    FullscreenHintHide,
    WindowClose,
    /// Second step of closing the WINDOW with live sessions: the
    /// confirmation said yes, so tear the window down without asking
    /// again. A distinct message (not a re-fired `WindowClose`) so the
    /// guard can never mistake the confirmation for a new close
    /// request, nor a later real request for a confirmed one.
    /// `whole_app` is what the dialog ASKED: the app's close (the last
    /// window) or one window of several. The windows can change while
    /// the dialog is up; a confirmation that no longer matches the
    /// count is asked again, never acted on under the other meaning.
    ConfirmCloseWindow { whole_app: bool },
    /// Open one more window, on the hosts screen. Triggered by
    /// Ctrl+Shift+N and the burger menu's "New Window" entry.
    SpawnNewWindow,
    /// Open the given saved hosts in a NEW window: the card menu's
    /// "Connect in New Window" (one host, or the whole selection).
    ConnectHostsInNewWindow(Vec<uuid::Uuid>),
    /// Move a tab (terminal or SFTP, by strip id) out of its window
    /// into an extra window of its own. The session goes with it
    /// untouched.
    MoveTabToNewWindow(uuid::Uuid),
    /// A tab dragged out of its window, once the screen position of
    /// every open window is known (`None` where the platform has no
    /// positions): the new window opens under the cursor, is carried by
    /// it until the release, and can dock on another window's strip.
    DetachTabAt(uuid::Uuid, Vec<(iced::window::Id, Option<iced::Point>)>),
    /// Whether the compositor took over carrying a torn-off tab's window
    /// (`window::drag_toplevel`, Wayland only): the answer for the
    /// window and the tab it was opened for.
    ToplevelDragStarted {
        started: bool,
        window: iced::window::Id,
        tab: uuid::Uuid,
    },
    /// A window carried by the compositor is over the window this came
    /// from, at this position; `None` when it left.
    CarryHovered(Option<iced::Point>),
    /// The compositor's carry ended: dropped on the window this came
    /// from, or let go anywhere (reported by the window it started in).
    CarryReleased,
    /// Move a tab (terminal or SFTP, by strip id) into another open
    /// window (`None` is the resident one, see `window_ctx`).
    MoveTabToWindow(uuid::Uuid, Option<iced::window::Id>),
    /// Focus the current view's primary search/filter input. Triggered
    /// by Ctrl+F outside the terminal. No-op when the active view has
    /// no search field (Snippets, Settings, History).
    FocusViewSearch,
    /// Activate the Nth slot of the visual tab strip (0-indexed). In
    /// Workspace mode slot 0 is Hosts, slot 1 is SFTP (when enabled),
    /// followed by terminal tabs. In Classic mode the strip only
    /// holds terminal tabs. Out-of-range slots are no-ops.
    ActivateStripSlot(usize),
    HideOverlayMenu,
    CardHovered(usize),
    CardUnhovered(usize),
    FolderCardHovered(Uuid),
    FolderCardUnhovered(uuid::Uuid),
    /// The folder header's back arrow, a drop target for a card drag.
    FolderBackHovered,
    FolderBackUnhovered,
    /// A host card's own click (issue #230): Ctrl toggles the card in the
    /// selection, Shift ranges from the anchor, a plain click connects.
    /// The modifiers are read from app state because `button` publishes
    /// none.
    CardPressed(usize),
    /// The hover check on a host card: toggle it in the selection.
    CardSelectToggle(Uuid),
    /// Selection bar: drop the selection.
    SelectionClear,
    /// Selection bar: select every host the dashboard is showing.
    SelectionSelectAll,
    /// Selection bar: connect every selected host, each in its own tab
    /// (batch connect).
    SelectionConnect,
    /// Connection card: drop the hosts a batch connect has not dialled
    /// yet. The dial in flight (or the failed card) is left alone.
    BatchConnectCancelRemaining,
    /// Toolbar: flip the dashboard's multi-select mode (issue #230).
    /// While on, a click on a host card toggles it in the selection
    /// instead of dialling it, so a batch is built by pointing at
    /// cards rather than by holding Ctrl.
    ToggleMultiSelect,
    /// Selection bar: ask to delete every selected host (confirm-gated,
    /// like every other destructive removal). The ids are resolved at the
    /// ask, so the dialog names what the user actually picked.
    SelectionDelete,
    /// Selection bar: the confirmed batch delete.
    SelectionDeleteConfirmed(Vec<Uuid>),
    /// Open the group picker to move these hosts (a card's kebab, the
    /// selection bar). The picker's pick performs the move.
    MoveHostsPick(Vec<Uuid>),
    KeyCardHovered(usize),
    KeyCardUnhovered(usize),
    IdentityCardHovered(usize),
    SnippetCardHovered(usize),
    SnippetCardUnhovered(usize),
    IdentityCardUnhovered(usize),
    ShowCardMenu(usize),
    /// Right-click / Menu-key on a host row of the sidebar Hosts tree
    /// (issue #102): the reduced card menu (no Remove, no dashboard
    /// filter), anchored at the cursor or the ringed row.
    ShowTreeHostMenu(usize),
    #[allow(dead_code)]
    HideCardMenu,
    /// Hover entered the `+` button: reveal the New-Tab / Split popover.
    /// No-op unless a terminal tab is open.
    ShowSplitMenu,
    /// Cursor entered the popover itself (keeps it open across the bridge).
    SplitMenuEnter,
    /// Cursor left the `+` button or the popover: schedule a close.
    SplitMenuLeave,
    /// Delayed close: hide the popover unless the cursor came back to it.
    SplitMenuCloseIfIdle,
    /// Picker "Local Shell" entry. Opens a local shell, into a split pane
    /// when `pending_pane_split` is set, otherwise a new tab.
    PickLocalShell,
    /// Show/hide the top-left burger menu (Settings / Updates / About /
    /// Exit). Mirrors Termius's `☰` strip at the start of the tab bar.
    ToggleBurgerMenu,
    /// Show/hide the vault sub-nav overflow ("…") menu listing the
    /// destinations that didn't fit in the pill strip.
    ToggleSubnavOverflow,
}
