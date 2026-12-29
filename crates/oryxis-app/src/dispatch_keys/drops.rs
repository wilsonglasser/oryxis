//! A key file dragged in from the OS (Finder, Explorer, a file manager).
//!
//! `FileDropped` is one window event per file and reaches
//! `handle_sftp_domain` first, which asks [`Oryxis::key_drop_target`]
//! before the SFTP and terminal routes: those surfaces and the ones
//! here are never on screen together. The files are read after a short
//! debounce, so a key dropped with its `.pub` and its certificate is one
//! gesture and each file finds its own field.

#![allow(clippy::result_large_err)]

use std::path::PathBuf;

use iced::Task;
use iced::widget::text_editor;

use crate::app::{KeysMessage, Message, Oryxis};
use crate::i18n::t;
use crate::key_file::Dropped;
use crate::state::View;

/// The SFTP and terminal drops wait as long for the rest of a gesture.
const FLUSH_DEBOUNCE_MS: u64 = 150;

/// Where a dropped key file goes, by what is on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeyDropTarget {
    /// The import form is open for a new key: fill it.
    Form,
    /// The Keychain with no form, or with a saved key open: a new key.
    /// Never the saved one, whose Update would then replace it.
    Keychain,
    /// A host's editor showing its key row: the dialog over it.
    Host,
}

impl Oryxis {
    pub(crate) fn key_drop_target(&self) -> Option<KeyDropTarget> {
        if self.vaults.cur().vault_ui.state != crate::state::VaultState::Unlocked {
            return None;
        }
        if self.key_dialog_shown() {
            return self.floats_here().then_some(KeyDropTarget::Form);
        }
        if self.cur_active_tab().is_some() || self.any_modal_blocks_input() {
            return None;
        }
        match self.cur_view() {
            View::Keys => {
                let ov = self.vaults.cur();
                let filling = ov.panels.key_panel && ov.keys_ui.import_form.editing_id.is_none();
                Some(if filling { KeyDropTarget::Form } else { KeyDropTarget::Keychain })
            }
            View::Dashboard if self.host_editor_visible() && self.host_takes_key() => {
                Some(KeyDropTarget::Host)
            }
            _ => None,
        }
    }

    /// A file is being dragged over the window and releasing it would
    /// send it to `target`. Display only.
    pub(crate) fn key_file_over(&self, target: KeyDropTarget) -> bool {
        self.os_drop_hover && self.key_drop_target() == Some(target)
    }

    /// Take one dropped file; the first of the gesture opens the form
    /// and arms the flush.
    pub(crate) fn drop_key_file(&mut self, target: KeyDropTarget, path: PathBuf) -> Task<Message> {
        self.os_drop_hover = false;
        self.sftp.drop_active = false;
        let first = self.vaults.cur().keys_ui.pending_drops.is_empty();
        let opened = match target {
            KeyDropTarget::Form => Task::none(),
            KeyDropTarget::Keychain => self.handle_keys(KeysMessage::ShowKeyPanel),
            KeyDropTarget::Host => self.handle_keys(KeysMessage::AddKeyForHost),
        };
        self.vaults.cur_mut().keys_ui.pending_drops.push(path);
        if !first {
            return opened;
        }
        let flush = Task::perform(
            async {
                tokio::time::sleep(std::time::Duration::from_millis(FLUSH_DEBOUNCE_MS)).await;
            },
            |_| Message::Keys(KeysMessage::KeyDropFlush),
        );
        Task::batch([opened, flush])
    }

    pub(super) fn handle_keys_drops(
        &mut self,
        message: KeysMessage,
    ) -> Result<Task<Message>, KeysMessage> {
        match message {
            KeysMessage::KeyDropFlush => {
                let paths = std::mem::take(&mut self.vaults.cur_mut().keys_ui.pending_drops);
                if paths.is_empty() {
                    return Ok(Task::none());
                }
                Ok(Task::perform(
                    tokio::task::spawn_blocking(move || {
                        paths.iter().map(|p| crate::key_file::read_dropped(p)).collect()
                    }),
                    |read| Message::Keys(KeysMessage::KeyDropRead(read.unwrap_or_default())),
                ))
            }
            KeysMessage::KeyDropRead(files) => {
                // Closed (Esc, a lock) while the files were read.
                if self.vaults.cur().panels.key_panel || self.vaults.cur().keys_ui.over_host {
                    self.fill_key_form_from_drop(files);
                }
                Ok(Task::none())
            }
            m => Err(m),
        }
    }

    fn fill_key_form_from_drop(&mut self, files: Vec<Dropped>) {
        let mut error = None;
        let mut loaded: Option<String> = None;
        let mut lines = Vec::new();
        for file in files {
            match file {
                Dropped::Private { name, pem, public, cert } => match &loaded {
                    None => {
                        self.fill_key_form(name.clone(), pem, public, cert);
                        loaded = Some(name);
                    }
                    // The form holds one key.
                    Some(first) => {
                        error = Some(t("key_drop_one_at_a_time").replace("{file}", first));
                    }
                },
                line @ (Dropped::Public { .. } | Dropped::Certificate { .. }) => lines.push(line),
                Dropped::NotAKey { name } => {
                    error = Some(t("key_drop_not_a_key").replace("{file}", &name));
                }
                Dropped::Unreadable { name, error: why } => {
                    error = Some(
                        t("key_drop_unreadable").replace("{file}", &name).replace("{error}", &why),
                    );
                }
            }
        }
        // After the key: a line dropped with it wins over the one found
        // beside it on disk.
        let ui = &mut self.vaults.cur_mut().keys_ui;
        for line in lines {
            match line {
                Dropped::Public { name, line } => {
                    if ui.import_form.label.is_empty() {
                        ui.import_form.label = name.trim_end_matches(".pub").to_string();
                        ui.import_form.label_from_file = true;
                    }
                    ui.import_public_content = text_editor::Content::with_text(&line);
                    ui.import_form.public_key = line;
                    ui.import_form.public_from_file = true;
                }
                Dropped::Certificate { line, .. } => {
                    ui.import_cert_content = text_editor::Content::with_text(&line);
                    ui.import_form.certificate = line;
                    ui.import_form.cert_detected = true;
                }
                _ => {}
            }
        }
        ui.error = error;
    }
}
