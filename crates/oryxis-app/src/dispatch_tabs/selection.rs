//! Host-card multi-selection, "Move to group" and the card drag onto a
//! folder (issue #230): the three doors through which a host changes
//! folder without opening its editor.
//!
//! The selection itself is built by Ctrl / Shift + click, by the check
//! on a card, and by Space on a ringed card. The toolbar's multi-select
//! mode is the fourth way in, and the only discoverable one: while it is
//! on, every card click toggles instead of dialling, so a batch is
//! gathered by pointing at cards. Ctrl+click alone is invisible to
//! anyone who does not already know it exists.
//!
//! A move is an EDIT: `group_id` set, `updated_at` stamped,
//! `save_connection(conn, None)` (the password column untouched), the
//! same shape as the folder-delete re-home in `groups.rs`. That is the
//! opposite of the `last_used` stamp on connect, which is deliberately
//! a narrow UPDATE because connecting is not an edit; moving is one,
//! and must out-rank an older copy under last-writer-wins.

use super::*;
use uuid::Uuid;

/// Most host labels the batch-remove dialog spells out before it falls
/// back to a count. Six wrap to about two lines in the dialog, which is
/// as much as anyone reads before deciding; past that a wall of names
/// is worse than the number.
const REMOVE_CONFIRM_NAMES: usize = 6;

impl Oryxis {
    pub(super) fn handle_tabs_selection(&mut self, message: TabsMessage) -> Task<Message> {
        match message {
            TabsMessage::CardPressed(idx) => {
                let Some(id) = self.vaults.cur().connections.get(idx).map(|c| c.id) else {
                    return Task::none();
                };
                // `button` publishes no modifiers; the app tracks them
                // from the keyboard subscription, the way the SFTP rows
                // read theirs.
                let ctrl = self.modifiers.control() || self.modifiers.command();
                let shift = self.modifiers.shift();
                // Multi-select mode (issue #230): a mode, not a modifier.
                // While it is on, a click on a card is a way of ADDING it
                // to the selection and never a dial, so a whole batch is
                // built by pointing at cards. The mode deliberately
                // out-ranks the modifiers: a click that lands without a
                // held Ctrl must not dial a host the user was only
                // pointing at, which is the whole reason the mode exists.
                // Shift still ranges, from the anchor a previous click
                // set; without one it is a plain toggle.
                if self.cur_nav().dash_multi_select {
                    if !shift || !self.extend_selection_to(id) {
                        self.nav.dash_selection.toggle(id);
                    }
                    return Task::none();
                }
                if ctrl {
                    self.nav.dash_selection.toggle(id);
                    return Task::none();
                }
                if shift && self.extend_selection_to(id) {
                    return Task::none();
                }
                // A plain click is what it always was: connect. The
                // selection is a way of acting on several hosts at once,
                // and connecting leaves for a terminal tab, so it ends.
                self.nav.dash_selection.clear();
                self.update(Message::Ssh(SshMessage::ConnectSsh(idx)))
            }
            TabsMessage::ToggleMultiSelect => {
                // The mode and the selection are one gesture: leaving the
                // mode hands the cards back to click-connects, and a
                // selection left behind would keep the action bar up over
                // hosts whose cards no longer read as chosen. Turning it
                // ON keeps whatever Ctrl+click had already gathered.
                self.nav.dash_multi_select = !self.cur_nav().dash_multi_select;
                if !self.nav.dash_multi_select {
                    self.nav.dash_selection.clear();
                }
                Task::none()
            }
            TabsMessage::CardSelectToggle(id) => {
                self.nav.dash_selection.toggle(id);
                Task::none()
            }
            TabsMessage::SelectionClear => {
                self.nav.dash_selection.clear();
                Task::none()
            }
            TabsMessage::SelectionSelectAll => {
                let visible: Vec<Uuid> = self
                    .dashboard_visible_host_order()
                    .into_iter()
                    .map(|i| self.vaults.cur().connections[i].id)
                    .collect();
                self.nav.dash_selection.extend(visible);
                Task::none()
            }
            TabsMessage::SelectionDelete => {
                // Destructive, so it asks first - the same guard the
                // single-host kebab and the host editor go through
                // (`confirm_remove`). A selection is cheap to build and
                // cheap to lose, which is exactly why the dialog is the
                // only thing between a slip of the wrist and a vault
                // with holes in it.
                let ids = self.selected_hosts_in_view_order();
                if ids.is_empty() {
                    return Task::none();
                }
                let body = self.remove_confirm_body(&ids);
                self.confirm_remove_body(
                    body,
                    Message::Tabs(TabsMessage::SelectionDeleteConfirmed(ids)),
                );
                Task::none()
            }
            TabsMessage::SelectionDeleteConfirmed(ids) => {
                // Batch delete, through the same door the single host
                // goes through (`remove_hosts`). The ids rode through the
                // dialog, never indices.
                self.remove_hosts(&ids);
                self.nav.dash_selection.clear();
                Task::none()
            }
            TabsMessage::SelectionConnect => {
                // Batch connect: one tab per selected host, in the order
                // the dashboard shows them, so the tabs land in the order
                // the eye reads them. The dials are QUEUED, not fired
                // together: the host-key, 2FA and command-proxy answers
                // ride single staging slots, so eight freshly imported
                // hosts dialled at once would hand the approval the user
                // gave one host's prompt to another host's dial. The
                // queue starts the first dial in this same update (the
                // funnel runs after this arm) and each next one once
                // nothing is in flight; see `advance_batch_dials`.
                let ids = self.selected_hosts_in_view_order();
                // The card's kebab menu reaches this too (the collapsed
                // selection menu), so any open menu closes with the
                // action, the way `ConnectSsh` closes it for the single
                // host it dials.
                self.card_context_menu = None;
                self.overlay = None;
                // Connecting leaves for terminal tabs, so the selection
                // ends, the way a plain click ends it.
                self.nav.dash_selection.clear();
                for id in ids {
                    if !self.vaults.cur().batch_dials.contains(&id) {
                        self.vaults.cur_mut().batch_dials.push_back(id);
                    }
                }
                Task::none()
            }
            TabsMessage::BatchConnectCancelRemaining => {
                // Only what has not been dialled yet: the dial in flight
                // (or the failed card holding the queue) is the user's to
                // finish or close, and the tabs already opened stay.
                self.vaults.cur_mut().batch_dials.clear();
                Task::none()
            }
            TabsMessage::MoveHostsPick(ids) => {
                if ids.is_empty() {
                    return Task::none();
                }
                // Replaces the kebab (anchored where it was) or opens at
                // the ringed row / the cursor from the selection bar.
                let anchor = match self.overlay.take() {
                    Some(o) => (o.x, o.y),
                    None => self.keynav_take_menu_anchor(),
                };
                self.card_context_menu = None;
                self.vaults.cur_mut().group_picker_search.clear();
                self.vaults.cur_mut().move_hosts_pending = ids;
                self.overlay = Some(OverlayState {
                    content: OverlayContent::GroupPicker(
                        crate::state::GroupPickerTarget::MoveHosts,
                    ),
                    x: anchor.0,
                    y: anchor.1,
                });
                Task::none()
            }
            m => crate::dispatch::unrouted(m),
        }
    }

    /// Start the next dial a batch connect still owes (issue #230), once
    /// no dial is in flight anywhere. Called from the update funnel next
    /// to `advance_launch_dials`, whose in-flight rule it shares with one
    /// difference: a FAILED progress card also holds the queue. Each
    /// batch dial is a foreground connect with a card of its own, and
    /// starting the next one would take that card over and leave the
    /// failed tab blank, so the failure waits for the user (Retry, Close
    /// or Edit clear the card, and the queue moves on from there).
    ///
    /// A dial that never raises a card (a remote desktop launch, a local
    /// shell that spawned at once, a host deleted since the pick) lets
    /// the loop go straight on to the next id in the same update.
    pub(crate) fn advance_batch_dials(&mut self) -> Option<Task<Message>> {
        if self.vaults.cur().batch_dials.is_empty() {
            return None;
        }
        // Credentials and known hosts are read from the vault at dial
        // time, so a soft lock pauses the queue rather than draining it
        // into failures.
        if self.vaults.cur().vault_ui.state != crate::state::VaultState::Unlocked {
            return None;
        }
        let mut tasks: Vec<Task<Message>> = Vec::new();
        while !self.batch_dial_in_flight() {
            let Some(id) = self.vaults.cur_mut().batch_dials.pop_front() else {
                break;
            };
            if !self.vaults.cur().connections.iter().any(|c| c.id == id) {
                continue;
            }
            // By id: the dial resolves the row at fire time, after the
            // previous dial's editor flush may have re-sorted the list.
            // In the window the hosts were sent to, when "Connect in New
            // Window" queued them; the main one otherwise (and when that
            // window is gone by now).
            let window = self
                .batch_dial_windows
                .remove(&id)
                .filter(|w| self.extra_windows.contains_key(w))
                .or_else(|| self.window_on_vault(self.vaults.current_id()).flatten());
            tasks.push(self.run_in_window(window, |s| {
                s.update(Message::Ssh(SshMessage::ConnectSavedHost(id)))
            }));
        }
        (!tasks.is_empty()).then(|| Task::batch(tasks))
    }

    /// Whether a dial is still running (or a failed card still waits for
    /// the user), which is when a batch connect holds its next host.
    fn batch_dial_in_flight(&self) -> bool {
        self.connecting.is_some()
            || self
                .tabs
                .iter()
                .flat_map(|t| t.pane_grid.panes.values())
                // Any kind of pane: a remote desktop dialling holds the
                // queue too (its prompts ride the same answer slots).
                .any(|p| p.is_dialing())
    }

    /// What the dashboard is showing right now, as far as the selection
    /// is concerned. Read by the update funnel, which drops a selection
    /// built under another scope (`DashSelection::rescope`).
    pub(crate) fn dash_selection_scope(&self) -> crate::state::SelectionScope {
        crate::state::SelectionScope {
            group: self.cur_nav().active_group,
            search: self.cur_nav().host_search.trim().to_string(),
            view_mode: self.vaults.cur().prefs.host_view_mode,
            cloud_profile: self.cur_nav().host_filter_cloud_profile,
            tags: self.cur_nav().host_filter_tags.clone(),
        }
    }

    /// Drop the selection once the dashboard shows a different set of
    /// hosts than the one it was built in (issue #230 follow-up). Every
    /// verb then acts on the same hosts: before this, Connect and Delete
    /// read the visible order while Move, the drag and the count read
    /// the raw ids, so a host picked in "Prod" travelled with a Move
    /// issued from "Dev". Called from the update funnel.
    pub(crate) fn rescope_dash_selection(&mut self) {
        // Compared field by field against the live inputs first: this
        // runs after every update (each PTY batch included), and building
        // a scope allocates the search and the tag list.
        //
        // The search is part of the scope OUTSIDE the multi-select mode
        // only. Inside it the user is deliberately building a selection,
        // and "search web, pick three, search db, pick two" is how a
        // selection spanning the list gets built; the verbs then act on
        // every selected host and the bar says how many the search hides.
        let current = &self.cur_nav().dash_selection.scope;
        if current.group == self.cur_nav().active_group
            && current.view_mode == self.vaults.cur().prefs.host_view_mode
            && current.cloud_profile == self.cur_nav().host_filter_cloud_profile
            && (self.cur_nav().dash_multi_select || current.search == self.cur_nav().host_search.trim())
            && current.tags == self.cur_nav().host_filter_tags
        {
            return;
        }
        let scope = self.dash_selection_scope();
        self.nav.dash_selection.rescope(scope);
    }

    /// The selected hosts, in the order the dashboard is showing them.
    /// Every batch action reads the selection through this - the tabs a
    /// batch connect opens, the hosts a batch delete removes or moves,
    /// the count on the bar, what a drag carries, and the labels the
    /// card menu and the remove dialog spell out - so they all act on
    /// the same hosts and land in the order the eye reads them. In Tree
    /// mode that is the tree walk's order, nested folders included.
    pub(crate) fn selected_hosts_in_view_order(&self) -> Vec<Uuid> {
        self.selected_hosts_split().0
    }

    /// Both answers from ONE walk of the visible order: the selected
    /// hosts in the order every verb acts on, and how many of them the
    /// view does not show.
    ///
    /// In the multi-select mode the selection survives a search (see
    /// `rescope_dash_selection`), so the hosts the view hides are still
    /// selected and still acted on: they follow the visible ones, in the
    /// order they were picked. Outside it nothing hidden is selected.
    pub(crate) fn selected_hosts_split(&self) -> (Vec<Uuid>, usize) {
        let mut out: Vec<Uuid> = self
            .dashboard_visible_host_order()
            .into_iter()
            .map(|i| self.vaults.cur().connections[i].id)
            .filter(|id| self.cur_nav().dash_selection.contains(*id))
            .collect();
        if !self.cur_nav().dash_multi_select {
            return (out, 0);
        }
        let shown: std::collections::HashSet<Uuid> = out.iter().copied().collect();
        let alive: std::collections::HashSet<Uuid> =
            self.vaults.cur().connections.iter().map(|c| c.id).collect();
        let before = out.len();
        out.extend(
            self.cur_nav().dash_selection
                .ids
                .iter()
                .copied()
                .filter(|id| !shown.contains(id) && alive.contains(id)),
        );
        let hidden = out.len() - before;
        (out, hidden)
    }

    /// The confirmation body for a batch removal: the hosts' labels while
    /// the list still reads, the count once it does not. Names are the
    /// point when they fit - they are what the user checks the dialog
    /// against - and the number is what they check when they do not.
    pub(crate) fn remove_confirm_body(&self, ids: &[Uuid]) -> String {
        if ids.len() > REMOVE_CONFIRM_NAMES {
            return crate::i18n::host_count(ids.len());
        }
        let labels: Vec<&str> = ids
            .iter()
            .filter_map(|id| self.vaults.cur().connections.iter().find(|c| c.id == *id))
            .map(|c| c.label.as_str())
            .collect();
        if labels.is_empty() {
            return crate::i18n::host_count(ids.len());
        }
        labels.join(", ")
    }

    /// Extend the selection with every visible host between the anchor
    /// and `id` (a Shift+click). `false` when there is nothing to range
    /// from - no anchor, or one that left the list - so the caller can
    /// fall back to a plain toggle instead of doing nothing.
    fn extend_selection_to(&mut self, id: Uuid) -> bool {
        // Range over the order the dashboard is showing.
        let Some(anchor) = self.cur_nav().dash_selection.anchor else {
            return false;
        };
        let order: Vec<Uuid> = self
            .dashboard_visible_host_order()
            .into_iter()
            .map(|i| self.vaults.cur().connections[i].id)
            .collect();
        let a = order.iter().position(|x| *x == anchor);
        let b = order.iter().position(|x| *x == id);
        let (Some(a), Some(b)) = (a, b) else {
            return false;
        };
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        self.nav.dash_selection.extend(order[lo..=hi].iter().copied());
        true
    }

    /// Put `ids` in `target` (`None` = the top level). Refuses a target
    /// that is not an existing MANUAL folder: a dynamic group's contents
    /// come from its query. Hosts already there are left alone, so a
    /// no-op move writes nothing and bumps no `updated_at`.
    pub(crate) fn move_hosts_to_group(&mut self, ids: &[Uuid], target: Option<Uuid>) -> Task<Message> {
        if let Some(gid) = target
            && !self.vaults.cur().groups.iter().any(|g| g.id == gid && g.cloud_query.is_none())
        {
            return Task::none();
        }
        // The host editor may be open on one of the hosts: persist what it
        // holds first (an interrupted flush, so a half-typed Parent Group
        // is not materialized), and remember whether anything is still
        // pending, so the form can follow the move afterwards without
        // either reverting it or dropping the user's other edits.
        let editing_moved = self
            .vaults.cur().editor_form
            .editing_id
            .is_some_and(|e| ids.contains(&e));
        let editor_was_dirty = if editing_moved {
            self.editor_flush_interrupted();
            self.editor_autosave_dirty()
        } else {
            false
        };
        let mut moved = 0usize;
        let mut failed = 0usize;
        let ov = self.vaults.cur_mut();
        for conn in ov.connections.iter_mut().filter(|c| ids.contains(&c.id)) {
            if conn.group_id == target {
                continue;
            }
            conn.group_id = target;
            conn.updated_at = chrono::Utc::now();
            match &ov.store {
                Some(vault) => match vault.save_connection(conn, None) {
                    Ok(()) => moved += 1,
                    Err(e) => {
                        tracing::error!("move host {}: {e}", conn.id);
                        failed += 1;
                    }
                },
                None => failed += 1,
            }
        }
        if editing_moved {
            self.editor_follow_moved_host(editor_was_dirty);
        }
        self.nav.dash_selection.clear();
        if failed > 0 {
            self.set_toast(crate::i18n::t("hosts_move_failed").to_string());
        } else if moved > 0 {
            let group = match target {
                Some(gid) => oryxis_core::models::Group::path_of(&self.vaults.cur().groups, gid),
                None => crate::i18n::t("group_picker_root").to_string(),
            };
            self.set_toast(
                crate::i18n::t("hosts_moved")
                    .replace("{hosts}", &crate::i18n::host_count(moved))
                    .replace("{group}", &group),
            );
        }
        Task::none()
    }

    /// Arm a card drag from the global left press: the whole selection
    /// when the pressed card is part of it, else that card alone.
    ///
    /// The folder hovers are reset here, the way the tab drag clears
    /// `hover.tab` before arming: the press is on a HOST card by
    /// construction, so any folder hover still recorded is stale (a
    /// folder card that scrolled out from under a resting cursor gets
    /// no `on_exit`), and a stale one would aim a drop released over
    /// empty space at a folder nobody pointed at. Only the enters that
    /// arrive DURING the drag name a target.
    pub(crate) fn arm_card_drag(&mut self, id: Uuid) {
        self.nav.hover.folder_card = None;
        self.nav.hover.folder_back = false;
        // Through the visible order, like every other verb, so the drag
        // carries exactly the hosts the bar counts.
        let ids = if self.cur_nav().dash_selection.contains(id) {
            self.selected_hosts_in_view_order()
        } else {
            vec![id]
        };
        let ids = if ids.is_empty() { vec![id] } else { ids };
        let label = if ids.len() == 1 {
            self.vaults.cur().connections
                .iter()
                .find(|c| c.id == id)
                .map(|c| c.label.clone())
                .unwrap_or_default()
        } else {
            crate::i18n::host_count(ids.len())
        };
        self.card_drag = Some(crate::state::CardDrag {
            ids,
            start: self.cur_mouse(),
            active: false,
            label,
        });
    }

    /// The folder a card drag released now would land in, read from the
    /// hover state the drop targets write: a manual folder card or tree
    /// row (`hover.folder_card`), or the folder header's back arrow,
    /// which means the open folder's PARENT. Read by the view to paint
    /// the target and by the release to perform the drop, from the same
    /// inputs, so the two agree by construction. `None` = no target.
    pub(crate) fn card_drop_target(&self) -> Option<Option<Uuid>> {
        if self.cur_nav().hover.folder_back {
            let open = self.cur_nav().active_group?;
            let parent = self.vaults.cur().groups.iter().find(|g| g.id == open).and_then(|g| g.parent_id);
            return match parent.and_then(|pid| self.vaults.cur().groups.iter().find(|g| g.id == pid)) {
                // A dynamic parent's contents come from its query: the
                // drop is refused, never redirected to the top level.
                Some(p) if p.cloud_query.is_some() => None,
                Some(p) => Some(Some(p.id)),
                // No parent, or one that no longer resolves (the
                // dashboard shows such a folder at the top level).
                None => Some(None),
            };
        }
        let gid = self.cur_nav().hover.folder_card?;
        self.vaults.cur().groups
            .iter()
            .any(|g| g.id == gid && g.cloud_query.is_none())
            .then_some(Some(gid))
    }

    /// The global release with an ACTIVE card drag: move onto whatever
    /// target the cursor is over, or nothing.
    pub(crate) fn drop_dragged_cards(&mut self, drag: crate::state::CardDrag) -> Task<Message> {
        match self.card_drop_target() {
            Some(target) => self.move_hosts_to_group(&drag.ids, target),
            None => Task::none(),
        }
    }
}
