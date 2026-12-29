//! Starting a session from a pick: a saved host from the list, or a
//! typed `user@host` that was never saved.
//!
//! Both first check whether the pick is filling a pending split, in
//! which case the per-pane path runs instead of opening a new tab.
//! The dial itself is `connect::start_ssh_tab`.

use super::*;

impl Oryxis {
    pub(super) fn handle_ssh_launch(&mut self, message: SshMessage) -> Task<Message> {
        match message {
            // -- SSH connection --
            SshMessage::ConnectSsh(idx) => {
                // The drawer has no Save button, so "fix the port, then
                // reconnect" is one gesture with a 700ms debounce in the
                // middle: dial the row the user is looking at, not the
                // one the vault still holds. Every other consumer of the
                // edited host flushes first; this is the one that dials.
                self.editor_flush_pending();
                self.card_context_menu = None;
                self.overlay = None;
                // Close the new-tab picker if the connection was picked there.
                self.vaults.cur_mut().panels.new_tab_picker = false;
                // If this pick is filling a split pane (not a new tab),
                // route to the per-pane connect path instead.
                if let Some((tab_id, target, axis)) = self.pending_pane_split.take() {
                    // The tab the split was aimed at may be gone (closed,
                    // or merged into another). Falling through to the
                    // normal path opens the session as its own tab, which
                    // is what the user asked for minus the placement.
                    if let Some(tab_idx) = self.tab_index_by_id(tab_id) {
                        return self.connect_ssh_into_pane(idx, tab_idx, target, axis);
                    }
                }
                if let Some(conn) = self.vaults.cur().connections.get(idx).cloned() {
                    let id = conn.id;
                    return self.start_ssh_tab(conn, crate::state::ProgressOrigin::Saved(id));
                }
            }
            SshMessage::ConnectSavedHost(id) => {
                // The host may be gone (deleted, or a sync apply
                // dropped it) by the time the retry fires; declining is
                // the only honest answer, the progress card is already
                // showing the failure.
                if let Some(idx) = self.vaults.cur().connections.iter().position(|c| c.id == id) {
                    return self.update(Message::Ssh(SshMessage::ConnectSsh(idx)));
                }
            }
            SshMessage::QuickConnectProtocolPicked(protocol) => {
                self.quick_connect_protocol = protocol;
            }
            SshMessage::QuickConnect(entry) => {
                self.card_context_menu = None;
                self.overlay = None;
                self.vaults.cur_mut().panels.new_tab_picker = false;
                // Reuse an existing entry for the same id: a retry after the
                // legacy-algorithm dialog must see its in-place mutations.
                // First connects insert the incoming entry.
                let id = entry.conn.id;
                let tab_name = entry.tab_name.clone();
                let conn = self
                    .vaults.cur_mut().quick_connects
                    .entry(id)
                    .or_insert_with(|| *entry)
                    .conn
                    .clone();
                if let Some((tab_id, target, axis)) = self.pending_pane_split.take()
                    && let Some(tab_idx) = self.tab_index_by_id(tab_id)
                {
                    return self.quick_connect_into_pane(id, tab_idx, target, axis);
                }
                // Every protocol pushes its tab in here, so the name goes on
                // once, on whichever tab came up.
                let before = self.tabs.len();
                let task = self.start_ssh_tab(conn, crate::state::ProgressOrigin::Quick(id));
                if tab_name.is_some()
                    && self.tabs.len() > before
                    && let Some(tab) = self.tabs.last_mut()
                {
                    tab.custom_name = tab_name;
                }
                return task;
            }
            // The router sends only this family here, so anything
            // else is a grouping mistake, not a runtime case.
            m => return crate::dispatch::unrouted(m),
        }
        Task::none()
    }
}
