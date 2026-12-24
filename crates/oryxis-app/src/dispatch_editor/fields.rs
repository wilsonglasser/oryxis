//! The host's custom fields in the editor (issue #321).

use super::*;

use crate::app::HostFieldMessage;
use crate::state::HostField;
use iced::widget::text_editor::Content;
use uuid::Uuid;

impl Oryxis {
    /// A saved host's fields as the form holds them, in the order of
    /// their definitions. One whose definition is not on this device
    /// (yet) goes last: not shown, and not lost on save.
    pub(super) fn host_fields_of(&self, conn: &Connection) -> Vec<HostField> {
        let ov = self.vaults.cur();
        let secrets = ov
            .store
            .as_ref()
            .and_then(|v| v.host_secret_fields(&conn.id).ok())
            .unwrap_or_default();
        let mut fields: Vec<HostField> = conn
            .custom_fields
            .iter()
            .map(|v| HostField::saved(v, secrets.contains(&v.field_id)))
            .collect();
        fields.sort_by_key(|f| self.custom_field_rank(&f.field_id));
        fields
    }

    fn custom_field_rank(&self, id: &Uuid) -> usize {
        self.vaults.cur().custom_fields.iter().position(|f| f.id == *id).unwrap_or(usize::MAX)
    }

    pub(super) fn handle_editor_field(&mut self, message: HostFieldMessage) -> Task<Message> {
        match message {
            HostFieldMessage::Add(id) => {
                let at = self.custom_field_rank(&id);
                let mut fields = std::mem::take(&mut self.vaults.cur_mut().editor_form.custom_fields);
                if !fields.iter().any(|f| f.field_id == id) {
                    fields.push(HostField::new(id));
                    fields.sort_by_key(|f| self.custom_field_rank(&f.field_id));
                }
                let ov = self.vaults.cur_mut();
                ov.editor_form.custom_fields = fields;
                ov.editor_field_texts.insert(id, Content::new());
                if at != usize::MAX {
                    return crate::widgets::focus_input(host_field_input_id(&id));
                }
            }
            HostFieldMessage::Remove(id) => {
                let ov = self.vaults.cur_mut();
                ov.editor_form.custom_fields.retain(|f| f.field_id != id);
                ov.editor_field_texts.remove(&id);
            }
            HostFieldMessage::Changed(id, value) => {
                if let Some(f) = self.editor_field_mut(&id) {
                    f.value = value;
                    f.listed_blank = false;
                }
            }
            HostFieldMessage::TextChanged(id, action) => {
                let ov = self.vaults.cur_mut();
                let edited = action.is_edit();
                let content = ov.editor_field_texts.entry(id).or_default();
                content.perform(action);
                if edited {
                    let value = content.text();
                    if let Some(f) = self.editor_field_mut(&id) {
                        f.value = value;
                        f.listed_blank = false;
                    }
                }
            }
            HostFieldMessage::SecretChanged(id, v) => {
                if let Some(f) = self.editor_field_mut(&id) {
                    f.secret.set(v.into_inner());
                }
            }
            HostFieldMessage::ToggleSecret(id) => self.toggle_field_secret(&id),
        }
        Task::none()
    }

    fn editor_field_mut(&mut self, id: &Uuid) -> Option<&mut HostField> {
        self.vaults.cur_mut().editor_form.custom_fields.iter_mut().find(|f| f.field_id == *id)
    }

    /// [`Self::toggle_editor_secret`] for a secret field: decrypted into
    /// the buffer only while shown, unless the user typed it.
    fn toggle_field_secret(&mut self, id: &Uuid) {
        let crate::vault_slots::OpenVault { editor_form: form, store, .. } = self.vaults.cur_mut();
        let host = form.editing_id;
        let Some(f) = form.custom_fields.iter_mut().find(|f| f.field_id == *id) else { return };
        if f.secret_visible {
            if !f.secret.touched() {
                f.secret.clear();
            }
        } else if !f.secret.touched()
            && let (Some(host), Some(store)) = (host, store.as_ref())
            && let Ok(Some(secret)) = store.get_custom_field_secret(&host, id)
        {
            f.secret.prefill(secret);
        }
        f.secret_visible = !f.secret_visible;
    }

    /// The Note tab's eye on a secret field: shows it, or hides the one
    /// shown.
    pub(super) fn toggle_sidebar_secret(&mut self, host: Uuid, field: Uuid) {
        if self.sidebar_field_secret.as_ref().is_some_and(|(h, f, _)| (*h, *f) == (host, field)) {
            self.sidebar_field_secret = None;
            return;
        }
        self.sidebar_field_secret = self.host_field_secret(&host, &field).map(|s| (host, field, s));
        if self.sidebar_field_secret.is_none() {
            self.set_toast(crate::i18n::t("host_field_secret_absent").to_string());
        }
    }

    pub(super) fn host_field_secret(&self, host: &Uuid, field: &Uuid) -> Option<zeroize::Zeroizing<String>> {
        let vault = self.vaults.cur().store.as_ref()?;
        vault.get_custom_field_secret(host, field).ok().flatten().map(zeroize::Zeroizing::new)
    }
}

/// The input of one field in the editor.
pub(crate) fn host_field_input_id(id: &Uuid) -> iced::widget::Id {
    iced::widget::Id::from(format!("host-field-{id}"))
}
