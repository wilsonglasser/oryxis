//! A chord that opens a saved host in a new tab (issue #296).
//!
//! The chord is the DEVICE's: it lives on the vault's entry in
//! `device.json` (`VaultEntry::host_hotkeys`), like the vault's own chord
//! and every other shortcut, so it neither syncs nor travels in an
//! export. It belongs to one vault's host and fires only in a window on
//! that vault, from any surface (a terminal included: the recorder
//! refuses the shell's own chords), like a vault's chord. A chord is held
//! by one thing at a time: an action in the table, a snippet, a vault or
//! a host of the same vault, and every recorder refuses the others'.

use iced::keyboard::{key::Named, Key, Modifiers};
use iced::Task;
use uuid::Uuid;

use crate::app::{Message, Oryxis};
use crate::hotkeys::HotkeyBinding;

impl Oryxis {
    /// Read every registered vault's host chords into `host_chords`.
    /// Called with the vault chords (`refresh_vault_presence`), so the two
    /// caches always come from the same read of the registry.
    pub(crate) fn refresh_host_chords(&mut self) {
        self.host_chords = self
            .registered_vaults()
            .iter()
            .flat_map(|entry| {
                entry.host_hotkeys.iter().filter_map(move |(host, text)| {
                    HotkeyBinding::parse(text).map(|chord| (entry.id, *host, chord))
                })
            })
            .collect();
    }

    /// The chord of host `host` of the vault code acts on.
    pub(crate) fn host_chord_of(&self, host: Uuid) -> Option<HotkeyBinding> {
        let vault = self.vaults.current_id();
        self.host_chords
            .iter()
            .find(|(v, h, _)| *v == vault && *h == host)
            .map(|(_, _, chord)| *chord)
    }

    /// The host of the acting vault this keypress opens, if any. A chord
    /// left behind by a deleted host opens nothing.
    pub(crate) fn host_chord_hit(&self, key: &Key, modifiers: &Modifiers) -> Option<Uuid> {
        let vault = self.vaults.current_id();
        self.host_chords
            .iter()
            .filter(|(v, _, _)| *v == vault)
            .find(|(_, _, chord)| chord.match_event(key, modifiers).is_some())
            .map(|(_, host, _)| *host)
            .filter(|host| self.vaults.cur().connections.iter().any(|c| c.id == *host))
    }

    /// The host of the acting vault holding `chord` (by keypress), other
    /// than `except`, with its label for the refusal.
    pub(crate) fn host_holding_chord(&self, chord: &HotkeyBinding, except: Option<Uuid>) -> Option<String> {
        let vault = self.vaults.current_id();
        self.host_chords
            .iter()
            .filter(|(v, h, held)| *v == vault && Some(*h) != except && held.shares_keypress(chord))
            .find_map(|(_, host, _)| {
                self.vaults.cur().connections.iter().find(|c| c.id == *host).map(|c| c.label.clone())
            })
    }

    /// Write (or clear) host `host`'s chord on the acting vault's entry
    /// and re-read the cache. A failed write is said, never swallowed.
    pub(crate) fn set_host_hotkey(&mut self, host: Uuid, chord: Option<HotkeyBinding>) {
        let vault = self.vaults.current_id();
        let text = chord.map(|c| c.serialize());
        if let Some(device) = oryxis_vault::device::installed()
            && let Err(e) = device.set_host_hotkey(vault, host, text.as_deref())
        {
            tracing::warn!("could not save the host's shortcut: {e}");
            self.set_toast(format!("{}: {e}", crate::i18n::t("editor_autosave_failed")));
        }
        self.refresh_host_chords();
    }

    /// Drop the shortcuts of hosts that are gone.
    pub(crate) fn forget_host_hotkeys(&mut self, hosts: &[Uuid]) {
        for host in hosts {
            if self.host_chord_of(*host).is_some() {
                self.set_host_hotkey(*host, None);
            }
        }
    }

    /// The host editor's recorder: the next chord becomes the host's,
    /// Esc cancels. Existing host: written at once. New host: held in the
    /// form and written by the save that gives it an id.
    pub(crate) fn handle_host_hotkey_capture(&mut self, key: &Key, modifiers: &Modifiers) -> Task<Message> {
        if matches!(key, Key::Named(Named::Escape)) {
            self.vaults.cur_mut().editor_form.hotkey_capturing = false;
            return Task::none();
        }
        if matches!(key, Key::Named(Named::Control | Named::Shift | Named::Alt | Named::Super | Named::Meta)) {
            return Task::none();
        }
        let refuse = |s: &mut Self, text: String| {
            s.set_toast(text);
            crate::shortcuts::toast_clear_after_secs(3)
        };
        let Some(binding) = crate::hotkeys::binding_from_event(key, modifiers, true) else {
            return refuse(self, crate::i18n::t("hotkey_must_have_modifier").to_string());
        };
        if binding.is_terminal_control_sequence() {
            return refuse(self, crate::i18n::t("snippet_hotkey_reserved").to_string());
        }
        if let Some(text) = self.chord_taken_elsewhere(&binding) {
            return refuse(self, text);
        }
        let editing = self.vaults.cur().editor_form.editing_id;
        if let Some(label) = self.host_holding_chord(&binding, editing) {
            return refuse(self, crate::i18n::t("host_hotkey_taken_by_host").replace("{name}", &label));
        }
        let form = &mut self.vaults.cur_mut().editor_form;
        form.hotkey_capturing = false;
        form.hotkey = Some(binding);
        if let Some(id) = editing {
            self.set_host_hotkey(id, Some(binding));
        }
        Task::none()
    }

    /// Who other than a host holds `chord`: an action of the table, a
    /// snippet, a vault. The refusal text, or `None` when it is free.
    fn chord_taken_elsewhere(&self, chord: &HotkeyBinding) -> Option<String> {
        if let Some(action) = crate::hotkeys::HotkeyAction::all()
            .iter()
            .find(|a| self.hotkey_bindings.get(a).is_some_and(|b| b.shares_keypress(chord)))
        {
            return Some(
                crate::i18n::t("vault_hotkey_taken_by_action").replace("{name}", crate::i18n::t(action.label_key())),
            );
        }
        if let Some(snippet) = self.vaults.cur().snippets.iter().find(|sn| {
            sn.hotkey
                .as_deref()
                .and_then(HotkeyBinding::parse)
                .is_some_and(|held| held.shares_keypress(chord))
        }) {
            return Some(crate::i18n::t("hotkey_taken_by_snippet").replace("{name}", &snippet.label));
        }
        if let Some(vault) = self.vault_holding_chord(chord, None) {
            return Some(crate::i18n::t("vault_hotkey_taken_by_vault").replace("{name}", &self.vault_name(vault)));
        }
        None
    }
}
