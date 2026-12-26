//! `Oryxis::update`, the master message-dispatch table. ~5k lines of
//! match arms; pulled out of `app.rs` so the wiring file stays trim.
//! All `pub(crate)` helpers it relies on live in sibling modules
//! (`sftp_helpers`, `sftp_methods`, `connect_methods`, `util`,
//! `boot`, `mcp`, `state`).

#![allow(clippy::collapsible_if)]
#![allow(clippy::collapsible_match)]
#![allow(clippy::too_many_lines)]

use iced::Task;


use crate::app::{SftpMessage, TabsMessage, TerminalMessage, Message, Oryxis};

/// How long a dynamic group's resolved host list stays "fresh" before
/// re-opening the group triggers a background re-resolve. Cloud
/// resources (ECS tasks especially) recycle, so a list older than this
/// is likely to contain dead rows that fail on click. 60s balances
/// freshness against hammering the cloud API on every navigation.
pub(crate) const DYNAMIC_GROUP_CACHE_TTL_SECS: i64 = 60;

/// A message routed to the sub-handler that owns its variant came back
/// declined: the router's group list and the sub's match went out of
/// sync (the variant was listed under the wrong group). Loud so the
/// drift is caught in development instead of silently dropping the
/// message, which is the exact bug class the exhaustive routers exist
/// to eliminate.
pub(crate) fn unrouted<M: std::fmt::Debug>(message: M) -> Task<Message> {
    debug_assert!(false, "message declined by its owning sub-handler: {message:?}");
    tracing::error!("message declined by its owning sub-handler: {message:?}");
    Task::none()
}

/// The one step an armed drag-out takes this pass, decided while the
/// gesture is borrowed and acted on after (see `advance_drag_out`).
enum DragOutStep {
    /// Threshold crossed: resolve the payload, raise the ghost.
    Resolve,
    /// Cursor left the window: hand the resolved payload to the OS.
    Escalate,
}

impl Oryxis {
    /// Run one message. Every follow-up its task yields runs on the vault
    /// this update worked on (`Message::on_vault`), the way a window's
    /// follow-ups run in that window: a window switched to another vault
    /// meanwhile must not receive the first vault's results. The vault is
    /// read when the update ENDS: a switch of the window starts work for
    /// the vault it switched to (its first load), never for the one it
    /// left.
    pub fn update(&mut self, message: Message) -> Task<Message> {
        #[cfg(target_os = "windows")]
        crate::tray_beat::note_message(&message);
        let sessions = self.terminal_count();
        let mut task = self.update_here(message);
        if self.terminal_count() < sessions {
            task = Task::batch([task, crate::heap::release_soon()]);
        }
        self.settle_output_pace();
        let vault = self.vaults.current_id();
        task.map(move |m| m.on_vault(vault))
    }

    /// How many terminals are open, in every tab.
    fn terminal_count(&self) -> usize {
        self.tabs.iter().map(|t| t.terms().count()).sum()
    }

    fn update_here(&mut self, message: Message) -> Task<Message> {
        // Stall watchdog (#104): heartbeat + in-flight marker for this
        // message, dropped on every exit path. No-op unless the debug
        // logging toggle is on.
        let _stall_guard = crate::stall_watchdog::message_guard(&message);
        // From an extra window: run it with that window's strip, active
        // tab and geometry swapped in (see `window_ctx`).
        let message = match message {
            Message::InWindow(id, inner) => return self.update_in_window(id, *inner),
            Message::ForPane(pane, inner) => return self.update_for_pane(pane, *inner),
            Message::ForVault(vault, inner) => return self.update_on_vault(vault, *inner),
            other => other,
        };
        // Sync the cursor position from the event listener's atomics.
        // CursorMoved is only forwarded as a message while something
        // consumes continuous positions (see `mouse_interest` below), so
        // this top-of-update sync is what keeps click-time readers (drag
        // press anchors, the kebab-menu position) fresh the rest of the
        // time. A change since the previous message means the user
        // physically moved the mouse: restore the hover highlight that
        // keyboard navigation muted and count it as activity for the
        // vault auto-lock idle clock (the 30 s AutoLockTick is itself a
        // message, so a moving-but-not-clicking user is registered here
        // before the lock decision runs).
        let (live_window, live_mouse) = crate::subscription::live_mouse();
        // The position is in the coordinates of the window the cursor is
        // over, so it only means something to that window.
        let here = match (live_window, self.window_ctx.as_ref().map(|c| c.id)) {
            (Some(live), Some(current)) => live == current,
            (Some(live), None) => !self.extra_windows.contains_key(&live),
            (None, current) => current.is_none(),
        };
        if here && live_mouse != self.cur_mouse() {
            self.mouse_position = live_mouse;
            self.sftp.suppress_hover = false;
            self.vaults.window_vault_mut().last_user_activity = std::time::Instant::now();
        }
        // An armed drag-out (issue #167) advances here, off the two
        // cursor moments it rides on. The armed flag keeps
        // `mouse_interest` on, which is what streams the CursorMoved
        // messages both checks read; the global left-release message
        // disarms below, so a finished click can never fire either.
        let drag_out_started: Option<Task<Message>> = self.advance_drag_out();
        // A drag-out released back INSIDE the window comes back to us
        // as an ordinary OS drop, and a LOCAL payload (real paths, the
        // one format the OS drop path understands) would then be
        // uploaded or pasted from the very browser it left. Those
        // events are the echo of our own gesture, so they are dropped
        // here rather than in each of the three handlers.
        //
        // The guard matches the PATHS we offered and forgets each one
        // as it comes home, which is what keeps it self-clearing. A
        // window / burst guard cannot be, because the only signal that
        // a burst ended is another message, and after a drag-out the
        // app can legitimately sit with nothing to say: cursor moves
        // stop producing messages once nothing consumes them, so a
        // guard waiting for one would still be closed when the user's
        // NEXT drag arrives from Explorer.
        if !self.drag_out_echo.is_empty()
            && let Message::Sftp(SftpMessage::SftpFileDropped(path)) = &message
            && let Some(i) = self.drag_out_echo.iter().position(|p| p == path)
        {
            self.drag_out_echo.swap_remove(i);
            return drag_out_started.unwrap_or_else(Task::none);
        }
        // Any user input event resets the auto-lock idle clock of the
        // window's vault.
        // These are the raw-event messages `subscription.rs` maps from
        // iced's global listener, so presence is detected app-wide
        // without touching individual handlers.
        if matches!(
            message,
            Message::Terminal(
                TerminalMessage::KeyboardEvent(_) | TerminalMessage::KeyboardEventCaptured(_)
            ) | Message::Tabs(TabsMessage::MouseMoved(_))
                | Message::Sftp(SftpMessage::SftpMouseLeftPressed)
                | Message::Terminal(TerminalMessage::TerminalImeCommit(_))
        ) {
            self.vaults.window_vault_mut().last_user_activity = std::time::Instant::now();
        }
        // Was the host editor on screen before this message? Compared
        // against the post-dispatch answer below, that is the "the
        // drawer just left" edge the auto-save writes on.
        let editor_visible_before = self.host_editor_visible();
        let floats_before = self.float_signature();
        let side_panel_before = self.side_panel_wanted_on(self.active_view);
        // SFTP async-continuation messages target a specific tab that may no
        // longer be focused. Swap the owning tab's state into `self.sftp` for
        // the duration so the (unchanged) handlers route to the right tab,
        // then swap back. See `route_sftp_async`.
        let task = if let Some(id) = message.sftp_async_owner() {
            self.route_sftp_async(id, message)
        } else {
            self.dispatch_message(message)
        };
        // The drag-out task rides along with whatever the triggering
        // message returned (usually a MouseMoved's Task::none()).
        let task = match drag_out_started {
            Some(started) => Task::batch([task, started]),
            None => task,
        };
        // The host editor writes when it LEAVES THE SCREEN, and this is
        // what makes that true for every path instead of the ones
        // someone remembered. The drawer can go away without any
        // handler mentioning it: navigating to another view, focusing a
        // terminal tab, or another Dashboard panel taking the slot
        // ahead of it in the render chain (`side_panel_open`). Those
        // handlers do not touch `editor_form`, so the edits are still
        // here to persist. The paths that DO replace or destroy the
        // form (opening another host, the vault locking, the window
        // closing) flush inside their own handler, before the reset;
        // this net then finds the form clean and does nothing.
        if editor_visible_before && !self.host_editor_visible() {
            self.editor_flush_on_close();
        }
        // And the RISING edge re-arms it. The closing flush drops the
        // baseline (that is what makes a form nobody can see inert), but
        // the paths above only HIDE the drawer: focusing a terminal tab,
        // changing view, a cloud panel taking the slot. None of them
        // touch `editor_form`, so coming back re-renders the same live
        // form with no baseline to compare against, and
        // `editor_autosave_kick` alone never fires again (it only runs on
        // Editor / Settings messages, and it runs AFTER the handler, so
        // the first field change would be folded into the baseline it
        // records: that edit is then equal to its own baseline and never
        // written). Re-recording here, on the edge, is what makes the
        // second visit save exactly like the first.
        else if !editor_visible_before && self.host_editor_visible() {
            self.editor_autosave_kick();
        }
        // A selected host card that was deleted, or replaced by a sync
        // apply, leaves the selection; same funnel as the strip order.
        if !self.cur_nav().dash_selection.is_empty() {
            let alive: std::collections::HashSet<uuid::Uuid> =
                self.vaults.cur().connections.iter().map(|c| c.id).collect();
            self.nav.dash_selection.prune(|id| alive.contains(&id));
        }
        // A selection belongs to the folder / search / filter / view mode
        // it was built in; leaving that scope ends it.
        self.rescope_dash_selection();
        // The multi-select mode is a DASHBOARD gesture, and its toggle
        // only exists in the host toolbar. Leaving the view drops it, so
        // the next visit starts on click-connects; a mode that survived
        // a trip through the keychain would make card clicks look broken
        // to a user who had forgotten the button they pressed. The
        // selection goes with it, the way every other exit from the mode
        // takes it (the toggle, Esc): a selection with no mode would keep
        // the bar up over cards that dial again.
        if self.cur_nav().dash_multi_select && self.active_view != crate::state::View::Dashboard {
            self.nav.dash_multi_select = false;
            self.nav.dash_selection.clear();
        }
        // Another window's values are in the per-window fields: the
        // hooks below are app-wide (the dashboard selection, the
        // persisted strip, the dial queues), so they stand down and
        // `update_in_window` runs them once, with the resident window's
        // values back. The strip order is the one
        // thing this window needs kept in step.
        // A menu, a modal or a drag that this message raised belongs
        // to the window it was raised from.
        self.claim_floats(floats_before);
        // This machine's clipboard, handed to a desktop about to get the
        // keyboard in this window (see `remote_desktop_clipboard_sync`).
        let task = match self.remote_desktop_clipboard_sync() {
            clip if clip.units() == 0 => task,
            clip => Task::batch([task, clip]),
        };
        // A held pointer (a desktop taking movement) is let go when that
        // desktop no longer has the keyboard here.
        let task = match self.remote_desktop_pointer_housekeeping() {
            grab if grab.units() == 0 => task,
            grab => Task::batch([task, grab]),
        };
        // Same for a side panel this message opened.
        if !side_panel_before && self.side_panel_wanted_on(self.active_view) {
            self.panel_window = self.window_ctx.as_ref().map(|c| c.id);
        }
        // The theme this message left in force is the vault's it ran for
        // (a theme change, a vault unlock): every window on that vault
        // draws in it.
        self.vaults.cur_mut().ui_theme = crate::theme::ThemeSelection::current();
        // Before the window split below: every window shows its own tab.
        self.refresh_sidebar_note();
        if self.window_ctx.is_some() {
            self.reconcile_tab_order();
            self.reconcile_hybrid_sftp();
            self.reconcile_tab_mru();
            return task;
        }
        // Keep the unified strip order (terminal + SFTP) in sync with the live
        // tabs after every message: new tabs appended, closed ones dropped,
        // drag-reordered order preserved.
        self.reconcile_tab_order();
        // A tab context menu is keyed by tab id; drop the popover when
        // that tab left in this update, so the menu never outlives what
        // it acts on.
        self.reconcile_overlay_tab_target();
        // A callback tunnel keyed by a pane id that a restart re-keyed.
        self.prune_link_forwards();
        // Repair the hybrid-tab SFTP ownership invariant: drop a dangling
        // owner (tab removed by a path that bypasses CloseTab) and hoist
        // an active Files-mode tab that some direct `active_tab = ...`
        // assignment focused without going through SelectTab.
        self.reconcile_hybrid_sftp();
        // Track most-recently-used tab order for Ctrl+Tab. Must run after
        // `reconcile_tab_order`: the cycle's fallback walk order reads
        // `ordered_tab_refs`, which is derived from the freshly-synced
        // `tab_order`.
        self.reconcile_tab_mru();
        // Re-snapshot the strip for restore-on-launch, but only when it
        // actually changed: one funnel for every path that opens or
        // closes a tab, gated by a signature so the ordinary message
        // costs a hash and nothing else (issue #206).
        self.persist_open_tabs_if_changed();
        // Republish the cursor-forwarding gate from the post-update
        // state. Doing it here, once, after every message, means the
        // flag can never drift from the drag/fullscreen state that
        // demands continuous positions: the press that arms a drag is
        // itself a message, so the gate is already open by the time the
        // first CursorMoved of that drag arrives.
        crate::subscription::set_mouse_interest(self.mouse_interest());
        // Same republish for the Shortcuts capture: the subscription
        // forwards wheel notches only while one is armed, and every
        // path that arms or cancels one is a message.
        crate::subscription::set_hotkey_capture(self.editing_hotkey.is_some());
        // Clipboard work the terminal crate queued for us this cycle
        // (copy-on-select, the copy chord, right-click copy, OSC 52). The
        // widget layer has no clipboard of its own on purpose: every access
        // in the process has to be serialized by the runtime, or two
        // concurrent Win32 clipboard opens kill the app outright. See
        // `oryxis_terminal::host_clipboard`.
        let mut extra: Vec<Task<Message>> =
            crate::dispatch_global::serve_terminal_clipboard_requests()
                .into_iter()
                .collect();
        // Native OS notifications this cycle asked for. The blocking call
        // runs off the UI thread, one task per notice, and a notice the OS
        // refused comes back as `ToastShow`. Same funnel shape as the
        // clipboard above: no caller hands the OS a notification itself.
        extra.extend(self.take_os_notice_tasks());
        // The next restored tab owed a dial under "connect at launch"
        // (issue #229), once no dial is in flight anywhere. Here rather
        // than in the completion arms, so a completion path added later
        // cannot forget to hand the queue its turn; the queue is empty
        // for the life of an ordinary session, so this costs a length
        // check.
        // Each open vault has its own queue; one dial in flight across
        // all of them (the prompt slots are the app's).
        extra.extend(self.on_each_open_vault(Self::advance_launch_dials));
        // A batch connect from the host list (issue #230) drains the same
        // way and under the same in-flight rule, one dial at a time.
        extra.extend(self.on_each_open_vault(Self::advance_batch_dials));
        // A snippet run whose pane went away (closed, its tab torn down)
        // ends with it, whichever path closed the pane; one waiting on
        // the Save Output dialog goes on once it is answered.
        extra.extend(self.snippet_runs_housekeeping());
        // A desktop's certificate question whose pane went away (closed,
        // its tab torn down, restarted) is no question any more.
        self.rdp_certificate_housekeeping();
        // A queued sudo approval that took the screen in this update is
        // scrolled to its head, whichever path answered the one before.
        extra.extend(self.mcp_sudo_housekeeping());
        // Extra windows: close the ones left without a tab, bring the
        // main window forward when one of its verbs was used elsewhere.
        extra.extend(self.window_housekeeping());
        // An inline rename whose row a listing moved gets its focus back
        // (see `inline_edit_focus`), whichever arm replaced the listing.
        extra.extend(self.refocus_displaced_inline_edits());
        // One-shot Privacy Mode hint (issue #78): the first time a
        // redaction bar actually draws, spell out how the reveal works
        // ("hover to peek, click to pin"); getting silently masked with
        // no affordance is exactly how the #53 confusion happened. The
        // widget's draw pass has no message path, so it raises a
        // process-wide flag this loop swaps. Fires once per install
        // (`hint_` settings are per-install bookkeeping, excluded from
        // portable export).
        if oryxis_terminal::take_privacy_mask_drawn() && !self.vaults.cur().privacy.hint_shown {
            self.vaults.cur_mut().privacy.hint_shown = true;
            self.persist_setting("hint_privacy_mask", "true");
            extra.push(self.show_toast_secs(crate::i18n::t("privacy_hint_toast").to_string(), 6));
        }
        if extra.is_empty() {
            return task;
        }
        extra.insert(0, task);
        Task::batch(extra)
    }

    /// Advance an armed drag-out (issue #167) through the two cursor
    /// moments it waits on, both read from the freshly-synced position
    /// at the top of `update`.
    ///
    /// Crossing the movement threshold RESOLVES the payload (and raises
    /// the ghost); leaving the window ESCALATES it to the OS. Splitting
    /// them is what makes the gesture legible: `start` blocks the UI
    /// thread for the whole OS drag, so escalating at the threshold
    /// freezes the window while the cursor is still over it, with
    /// nothing following the cursor to say a drag began (the field
    /// report this split answers). Resolving early also keeps the
    /// remote round trip off the critical path, so a quick flick out of
    /// the window finds the payload already prepared instead of handing
    /// `DoDragDrop` a button that is already up.
    pub(crate) fn advance_drag_out(&mut self) -> Option<Task<Message>> {
        // Scoped so the borrow ends before either arm mutates.
        let step = {
            let arm = self.drag_out_arm.as_ref()?;
            match arm.stage {
                crate::drag_out::DragOutStage::Armed(_)
                    if arm.press.distance(self.cur_mouse())
                        >= crate::drag_out::DRAG_THRESHOLD =>
                {
                    DragOutStep::Resolve
                }
                crate::drag_out::DragOutStage::Ready(_) if self.cursor_outside_window() => {
                    DragOutStep::Escalate
                }
                _ => return None,
            }
        };
        match step {
            DragOutStep::Resolve => {
                let arm = self.drag_out_arm.as_mut()?;
                let crate::drag_out::DragOutStage::Armed(payload) = std::mem::replace(
                    &mut arm.stage,
                    crate::drag_out::DragOutStage::Resolving,
                ) else {
                    return None;
                };
                Some(Task::perform(crate::drag_out::prepare(payload), |result| {
                    Message::Tabs(TabsMessage::DragOutReady(result))
                }))
            }
            DragOutStep::Escalate => {
                let arm = self.drag_out_arm.take()?;
                let crate::drag_out::DragOutStage::Ready(prepared) = arm.stage else {
                    return None;
                };
                // These three go BEFORE the launch, all for the same
                // reason: the OS drag owns the rest of this gesture.
                // Our ghost would freeze mid-air where `start` blocks
                // the UI thread, an SFTP internal drag left armed would
                // treat the release (which now lands in another
                // application) as a cross-pane drop, and the paths we
                // are about to offer are the ones a drop back onto our
                // own window would be re-importing.
                self.sftp.drag = None;
                self.drag_out_echo = match &prepared {
                    crate::drag_out::Prepared::Local(paths) => paths.clone(),
                    // A remote payload is served as virtual files, a
                    // format the OS drop path doesn't read, so it can
                    // never come back as a drop.
                    crate::drag_out::Prepared::Remote { .. } => Vec::new(),
                };
                Some(crate::drag_out::launch(prepared))
            }
        }
    }

    /// Whether the cursor has left the window's client area. Reliable
    /// mid-gesture because a held button makes the OS capture the
    /// pointer, so positions keep arriving (unclamped, so they go
    /// negative past the top / left edge) instead of stopping at the
    /// edge.
    ///
    /// It is a GEOMETRY test, not a "which window is under the cursor"
    /// test: capture reports everything in our client coordinates, so a
    /// window floating OVER Oryxis is indistinguishable from Oryxis
    /// itself. Dropping onto a window that overlaps ours therefore
    /// can't be detected; side-by-side, the ordinary way to drag a file
    /// somewhere, works.
    fn cursor_outside_window(&self) -> bool {
        self.cursor_beyond_window(0.0)
    }

    /// [`Self::cursor_outside_window`] with a margin: the cursor is at
    /// least `margin` logical pixels past an edge. What a gesture that
    /// ENDS something uses (a tab torn off into its own window), so a
    /// drag that only brushes the edge does not count.
    pub(crate) fn cursor_beyond_window(&self, margin: f32) -> bool {
        // A window that never reported its size yet would read as
        // "cursor outside" for every position.
        self.cur_window_size().width > 1.0
            && self.cur_window_size().height > 1.0
            && (self.cur_mouse().x < -margin
                || self.cur_mouse().y < -margin
                || self.cur_mouse().x > self.cur_window_size().width + margin
                || self.cur_mouse().y > self.cur_window_size().height + margin)
    }

    /// Whether anything in the app currently consumes continuous cursor
    /// positions, i.e. whether `CursorMoved` events should be forwarded
    /// as messages at all. Mirrors the `needs_drag_update` set in the
    /// `MouseMoved` handler, plus the two level-triggered readers in
    /// `view()`: the fullscreen top-zone reveal and the
    /// post-keyboard-nav hover restore (which needs exactly one move to
    /// clear `suppress_hover`, after which the gate closes again).
    fn mouse_interest(&self) -> bool {
        self.vaults.cur().chat_ui.sidebar_drag.is_some()
            || self.panel_resize_drag.is_some()
            || self.sftp_chrome.split_drag.is_some()
            || self.sftp_chrome.log_drag.is_some()
            || self.sftp_chrome.col_resize.is_some()
            || self.sftp_chrome.col_drag.is_some()
            || self.cur_sftp().drag.is_some()
            || self.tab_drag.is_some()
            || self.card_drag.is_some()
            || self.window_carry.is_some()
            || self.drag_out_arm.is_some()
            || self.immersive_fullscreen()
            || self.cur_sftp().suppress_hover
    }

    /// Show a generic "remove this?" confirmation. Confirming dispatches
    /// `action` (the real `Delete*` message). Routes destructive removals
    /// (host, key, identity, snippet, session group) through an explicit
    /// confirm, mirroring the known-hosts / SFTP delete guards so a stray
    /// click can't silently drop an entry. Closes any open card menu first
    /// so it doesn't linger behind the dialog scrim.
    pub(crate) fn confirm_remove(&mut self, name: String, action: Message) {
        self.confirm_remove_body(format!("\"{name}\""), action);
    }

    /// [`confirm_remove`] with the body spelled out, for a removal that
    /// names a SET rather than one entry (the dashboard's batch delete):
    /// one dialog, one danger styling, one Cancel-default keyboard, so a
    /// batch cannot invent its own confirmation language.
    pub(crate) fn confirm_remove_body(&mut self, body: String, action: Message) {
        self.card_context_menu = None;
        self.snippet_context_menu = None;
        self.vaults.cur_mut().keys_ui.context_menu = None;
        self.vaults.cur_mut().identity_context_menu = None;
        self.vaults.cur_mut().port_forward_context_menu = None;
        self.overlay = None;
        self.error_dialog = Some(crate::state::ErrorDialog {
            title: crate::i18n::t("remove_confirm_title").to_string(),
            body,
            link: None,
            action: Some(crate::state::ErrorDialogAction {
                label: crate::i18n::t("remove").to_string(),
                message: Box::new(action),
                danger: true,
            }),
        });
    }


    pub(crate) fn dispatch_message(&mut self, message: Message) -> Task<Message> {
        // Exhaustive routing table: every domain's sub-enum goes straight to
        // its type-safe `handle_*(XMessage) -> Task` handler; the cross-cutting
        // globals go to `handle_global`. No catch-all, so the compiler enforces
        // that every message wrapper is routed (add an arm for a new domain).
        // Replaced the old 34-deep `try_handler!` fall-through chain (Step C of
        // the Message sub-enum conversion).
        match message {
            // Reached only by a handler that re-dispatches a wrapped
            // message; `update` unwraps the ones iced delivers.
            Message::InWindow(id, inner) => self.update_in_window(id, *inner),
            Message::ForPane(pane, inner) => self.update_for_pane(pane, *inner),
            Message::ForVault(vault, inner) => self.update_on_vault(vault, *inner),
            Message::KnownHost(m) => self.handle_known_hosts(m),
            Message::RemoteDesktop(m) => self.handle_remote_desktop(m),
            Message::SessionGroup(m) => self.handle_session_group(m),
            Message::Zmodem(m) => self.handle_zmodem(m),
            Message::Update(m) => self.handle_update(m),
            Message::PortForward(m) => self.handle_port_forwards(m),
            Message::Agent(m) => self.handle_agent(m),
            Message::MultiVault(m) => self.handle_multi_vault(m),
            Message::ProxyIdentity(m) => self.handle_proxy_identity(m),
            Message::CommandHistory(m) => self.handle_command_history(m),
            Message::Navigation(m) => self.handle_navigation(m),
            Message::Ai(m) => self.handle_ai(m),
            Message::Plugin(m) => self.handle_plugins(m),
            Message::Snippet(m) => self.handle_snippets(m),
            Message::Vault(m) => self.handle_vault(m),
            Message::Sync(m) => self.handle_sync(m),
            Message::CloudSync(m) => self.handle_cloud_sync(m),
            Message::SyncSetup(m) => self.handle_sync_setup(m),
            Message::Mcp(m) => self.handle_mcp(m),
            Message::Editor(m) => {
                // Record the auto-save baseline once per opened host
                // (dispatch_editor/autosave.rs); the write itself
                // happens when the drawer closes.
                let task = self.handle_editor(m);
                self.editor_autosave_kick();
                task
            }
            Message::Share(m) => self.handle_share(m),
            Message::Tray(m) => self.handle_tray(m),
            Message::Onboarding(m) => self.handle_onboarding(m),
            Message::Player(m) => self.handle_player(m),
            Message::SidebarFiles(m) => self.handle_sidebar_files(m),
            Message::Monitor(m) => self.handle_monitor(m),
            Message::NetTools(m) => self.handle_net_tools(m),
            Message::Tmux(m) => self.handle_tmux(m),
            Message::History(m) => self.handle_history(m),
            Message::Settings(m) => {
                // Two settings-domain arms edit the OPEN host editor's
                // form (the host-scope highlight rules, a login-script
                // delete clearing its reference), so the baseline
                // recording extends here; it no-ops unless an existing
                // host is open without one.
                let task = self.handle_settings(m);
                self.editor_autosave_kick();
                task
            }
            Message::Keys(m) => self.handle_keys(m),
            Message::Cloud(m) => self.handle_cloud(m),
            Message::Ssh(m) => self.handle_ssh(m),
            Message::Tabs(m) => self.handle_tabs(m),
            Message::Sftp(m) => self.handle_sftp_domain(m),
            // `SftpFor` is always unwrapped by `route_sftp_async` (in
            // `update`), which hoists the OWNING tab's state before
            // re-dispatching the inner message. One reaching this match
            // skipped that hoist, so executing it here would mutate
            // whatever tab's state happens to be in the `self.sftp`
            // buffer -- the wrong tab. Drop it loudly instead.
            Message::SftpFor(owner, inner) => {
                debug_assert!(false, "SftpFor({owner}) reached dispatch_message: {inner:?}");
                tracing::error!(
                    "SftpFor({owner}) reached dispatch_message without the \
                     route_sftp_async owner hoist; dropping: {inner:?}"
                );
                Task::none()
            }
            // SFTP type-ahead / list-nav peek runs before the terminal owns
            // the key (preserves the old try-chain ordering).
            Message::Terminal(TerminalMessage::KeyboardEvent(ke)) => {
                match self.sftp_type_ahead(ke) {
                    Ok(task) => task,
                    Err(ke) => self.handle_terminal(TerminalMessage::KeyboardEvent(ke)),
                }
            }
            // A key a focused text input already consumed skips the SFTP
            // list router: Left / Right moved the caret, Backspace deleted
            // a character, Ctrl+A selected the field's text. Before, the
            // router acted on the list as well (Left in the Local filter
            // also sent the pane up a folder). It keeps its marker: the
            // PTY never gets it either.
            Message::Terminal(TerminalMessage::KeyboardEventCaptured(ke)) => {
                self.handle_terminal(TerminalMessage::KeyboardEventCaptured(ke))
            }
            Message::Terminal(m) => self.handle_terminal(m),
            // Cross-cutting globals (handled outside any single domain).
            Message::OpenUrl(_)
            | Message::CopyToClipboard(_)
            | Message::ClipboardWritten(_)
            | Message::ToastClear
            | Message::ToastDismiss
            | Message::ToastShow(_)
            | Message::ErrorDialogDismiss
            | Message::ErrorDialogRunAction
            | Message::TogglePrivacyReveal
            | Message::NoOp => self.handle_global(message),
        }
    }

    /// Push the current window state (hidden + tab labels) into the
    /// tray_ipc registry so the primary's tray menu picks it up on
    /// its next scan. No-op for the primary itself (its tray rebuild
    /// reads from in-process Oryxis state directly, not via the
    /// filesystem registry).
    ///
    /// Signature-gated so 100 ms TrayPoll ticks don't churn the
    /// filesystem when nothing changed; explicit hide/show handlers
    /// also call this so the registry refreshes within one tick of
    /// the user action instead of waiting for the polling tick.
    pub(crate) fn broadcast_ipc_state_if_child(&mut self) {
        if crate::app::APP_IS_PRIMARY.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut h = DefaultHasher::new();
        self.is_window_hidden.hash(&mut h);
        self.tabs.len().hash(&mut h);
        for t in &self.tabs {
            t.label.hash(&mut h);
        }
        let sig = h.finish();
        if sig == self.ipc_state_signature {
            return;
        }
        self.ipc_state_signature = sig;
        let tabs: Vec<String> = self.tabs.iter().map(|t| t.label.clone()).collect();
        // Title: when the user has an active tab the label is what
        // they're staring at, otherwise fall back to a generic
        // "Oryxis" so the primary's submenu still has something to
        // show.
        let title = self
            .active_tab
            .and_then(|i| self.tabs.get(i))
            .map(|t| t.label.clone())
            .unwrap_or_else(|| "Oryxis".to_string());
        crate::tray_ipc::Child::write_state(crate::tray_ipc::InstanceState {
            pid: std::process::id(),
            title,
            tabs,
            is_hidden: self.is_window_hidden,
        });
    }
}
