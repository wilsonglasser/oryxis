//! Snippet groups (issue #348): folding the sidebar's tree, the group
//! menu, and renaming or moving a group or a snippet.
//!
//! A group is the path its snippets carry, so changing one rewrites that
//! path on every snippet in it, in one transaction. Each rewritten
//! snippet gets a new `updated_at`, which is what carries the change to
//! the other synced devices.

use iced::Task;
use oryxis_core::models::{
    normalize_snippet_group, rebase_snippet_group, snippet_group_name, snippet_group_parent,
    snippet_group_within, SNIPPET_GROUP_SEPARATOR,
};

use crate::app::{Message, Oryxis};
use crate::messages::SnippetMessage;
use crate::snippet_tree::{group_key, SnippetMove};
use crate::state::{GroupPickerTarget, OverlayContent, OverlayState};

pub(crate) const RENAME_INPUT_ID: &str = "snippet-group-rename";

impl Oryxis {
    pub(crate) fn handle_snippet_groups(&mut self, message: SnippetMessage) -> Task<Message> {
        match message {
            SnippetMessage::ToggleSnippetGroup(path) => {
                // A search unfolds everything by itself: a fold made under
                // it would show nothing and surprise once it clears.
                if !self.sidebar_snippet_search.is_empty() {
                    return Task::none();
                }
                let key = group_key(&path);
                let open = &mut self.vaults.cur_mut().snippet_groups_open;
                if !open.remove(&key) {
                    open.insert(key);
                }
                self.save_open_snippet_groups();
            }
            SnippetMessage::SnippetGroupHovered(path) => {
                self.nav.hover.snippet_group = Some(path);
            }
            SnippetMessage::SnippetGroupUnhovered(path) => {
                self.nav.hover.leave_snippet_group(path);
            }
            SnippetMessage::ShowSnippetGroupMenu(path) => {
                self.snippet_context_menu = None;
                let (x, y) = self.keynav_take_menu_anchor();
                self.overlay =
                    Some(OverlayState { content: OverlayContent::SnippetGroupActions(path), x, y });
            }
            SnippetMessage::StartRenameSnippetGroup(path) => {
                self.overlay = None;
                let name = snippet_group_name(&path).to_string();
                self.vaults.cur_mut().snippet_group_rename = Some((path, name));
                return crate::widgets::focus_input(iced::widget::Id::new(RENAME_INPUT_ID));
            }
            SnippetMessage::SnippetGroupRenameInput(v) => {
                if let Some((_, name)) = &mut self.vaults.cur_mut().snippet_group_rename {
                    *name = v;
                }
            }
            SnippetMessage::ConfirmRenameSnippetGroup => {
                if let Some((path, name)) = self.vaults.cur_mut().snippet_group_rename.take()
                    && let Some(name) = normalize_snippet_group(&name)
                {
                    self.relocate_snippet_group(&path, &join(snippet_group_parent(&path), &name));
                }
            }
            SnippetMessage::CancelRenameSnippetGroup => {
                self.vaults.cur_mut().snippet_group_rename = None;
            }
            SnippetMessage::MoveSnippetPick(id) => {
                return self.open_snippet_move_picker(SnippetMove::Snippet(id));
            }
            SnippetMessage::MoveSnippetGroupPick(path) => {
                return self.open_snippet_move_picker(SnippetMove::Group(path));
            }
            m => return crate::dispatch::unrouted(m),
        }
        Task::none()
    }

    /// The picker takes the place of the menu that asked for it.
    fn open_snippet_move_picker(&mut self, what: SnippetMove) -> Task<Message> {
        let (x, y) = match self.overlay.take() {
            Some(menu) => (menu.x, menu.y),
            None => self.keynav_take_menu_anchor(),
        };
        self.snippet_context_menu = None;
        let ov = self.vaults.cur_mut();
        ov.group_picker_search.clear();
        ov.move_snippets_pending = Some(what);
        self.overlay = Some(OverlayState {
            content: OverlayContent::GroupPicker(GroupPickerTarget::MoveSnippets),
            x,
            y,
        });
        crate::widgets::focus_input(iced::widget::Id::new(crate::state::GROUP_PICKER_SEARCH_ID))
    }

    /// The groups the picker offers: never the moved group itself, nor
    /// one inside it.
    pub(crate) fn snippet_move_targets(&self) -> Vec<String> {
        let mut paths = self.snippet_group_paths();
        if let Some(SnippetMove::Group(moved)) = &self.vaults.cur().move_snippets_pending {
            paths.retain(|p| !snippet_group_within(p, moved));
        }
        paths
    }

    /// The picker's answer: a group's path, blank for the top level.
    pub(crate) fn move_pending_snippets(&mut self, to: &str) {
        let to = normalize_snippet_group(to);
        match self.vaults.cur_mut().move_snippets_pending.take() {
            Some(SnippetMove::Snippet(id)) => {
                if self.regroup_snippets(vec![(id, to.clone())]) {
                    self.snippet_groups_changed(to.as_deref());
                }
            }
            Some(SnippetMove::Group(path)) => {
                if to.as_deref().is_some_and(|to| snippet_group_within(to, &path)) {
                    return;
                }
                let name = snippet_group_name(&path).to_string();
                self.relocate_snippet_group(&path, &join(to, &name));
            }
            None => {}
        }
    }

    /// Group `from` becomes `to`, with every group inside it. Where `to`
    /// already exists the two become one, as two spellings of a name
    /// always were.
    fn relocate_snippet_group(&mut self, from: &str, to: &str) {
        let changes = self
            .vaults.cur().snippets
            .iter()
            .filter_map(|s| {
                let moved = rebase_snippet_group(s.group.as_deref()?, from, to)?;
                Some((s.id, Some(moved)))
            })
            .collect();
        if !self.regroup_snippets(changes) {
            return;
        }
        // What was unfolded stays unfolded under the new path, and a
        // window standing in the group stays in it.
        let open = &mut self.vaults.cur_mut().snippet_groups_open;
        *open = open
            .drain()
            .map(|key| rebase_snippet_group(&key, from, to).map_or(key, |moved| group_key(&moved)))
            .collect();
        if let Some(here) = &self.nav.active_snippet_group
            && let Some(moved) = rebase_snippet_group(here, from, to)
        {
            self.nav.active_snippet_group = Some(moved);
        }
        self.snippet_groups_changed(snippet_group_parent(to).as_deref());
    }

    /// File each snippet in its new group, all or none. `false` when
    /// nothing was written.
    fn regroup_snippets(&mut self, changes: Vec<(uuid::Uuid, Option<String>)>) -> bool {
        let now = chrono::Utc::now();
        let ov = self.vaults.cur();
        let changed: Vec<_> = changes
            .into_iter()
            .filter_map(|(id, group)| {
                let snip = ov.snippets.iter().find(|s| s.id == id)?;
                (snip.group != group).then(|| {
                    let mut snip = snip.clone();
                    snip.group = group;
                    snip.updated_at = now;
                    snip
                })
            })
            .collect();
        let Some(vault) = ov.store.as_ref().filter(|_| !changed.is_empty()) else {
            return false;
        };
        let written = vault.begin_batch().and_then(|()| {
            changed
                .iter()
                .try_for_each(|snip| vault.save_snippet(snip))
                .and_then(|()| vault.commit_batch())
                .inspect_err(|_| vault.rollback_batch())
        });
        if let Err(e) = written {
            tracing::warn!("snippet groups: could not move {} snippet(s): {e}", changed.len());
            self.set_toast(e.to_string());
            return false;
        }
        // An editor open on one of them follows, or its Save would file
        // the snippet back where it was. A group typed there meanwhile is
        // the user's newer answer and stays.
        let editing = self.vaults.cur().snippet_form.editing_id;
        if let Some(snip) = changed.iter().find(|s| Some(s.id) == editing) {
            let before = self.vaults.cur().snippets.iter().find(|s| s.id == snip.id);
            let before = before.and_then(|s| s.group.clone()).unwrap_or_default();
            let form = &mut self.vaults.cur_mut().snippet_form;
            if form.group == before {
                form.group = snip.group.clone().unwrap_or_default();
            }
        }
        self.load_data_from_vault();
        true
    }

    /// After snippets changed groups or went away: unfold the sidebar
    /// down to `reveal`, and leave a folder the vault view shows once
    /// nothing is left in it.
    pub(crate) fn snippet_groups_changed(&mut self, reveal: Option<&str>) {
        let mut group = reveal.map(str::to_string);
        while let Some(path) = group {
            group = snippet_group_parent(&path);
            self.vaults.cur_mut().snippet_groups_open.insert(group_key(&path));
        }
        self.save_open_snippet_groups();
        let paths = self.snippet_group_paths();
        while let Some(here) = self.nav.active_snippet_group.take() {
            if paths.iter().any(|p| group_key(p) == group_key(&here)) {
                self.nav.active_snippet_group = Some(here);
                break;
            }
            self.nav.active_snippet_group = snippet_group_parent(&here);
        }
    }

    /// Persist which groups are unfolded, forgetting the ones gone.
    fn save_open_snippet_groups(&mut self) {
        let known: std::collections::HashSet<String> =
            self.snippet_group_paths().iter().map(|p| group_key(p)).collect();
        let open = &mut self.vaults.cur_mut().snippet_groups_open;
        open.retain(|key| known.contains(key));
        let mut keys: Vec<&String> = open.iter().collect();
        keys.sort();
        let json = serde_json::to_string(&keys).unwrap_or_default();
        self.persist_setting("snippet_groups_open", &json);
    }
}

/// `name` inside the group `parent`, `None` being the top level.
fn join(parent: Option<String>, name: &str) -> String {
    match parent {
        Some(parent) => format!("{parent}{SNIPPET_GROUP_SEPARATOR}{name}"),
        None => name.to_string(),
    }
}
