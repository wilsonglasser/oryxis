//! Settings -> Connection: the "Custom fields" dialog (issue #321).
//!
//! An existing field is saved on every edit that leaves it valid; a new
//! one is only a draft until Create.

use super::*;

use crate::app::CustomFieldsMessage;
use crate::i18n::t;
use crate::state::{CustomFieldsUi, SettingsSection};

impl Oryxis {
    pub(super) fn handle_custom_fields(&mut self, message: CustomFieldsMessage) -> Task<Message> {
        match message {
            CustomFieldsMessage::OpenDialog => {
                // The host editor asks for it too, from another view.
                let here = self.cur_active_tab().is_none()
                    && self.cur_view() == View::Settings
                    && self.settings_section == SettingsSection::Connection;
                let show = if here {
                    Task::none()
                } else {
                    self.update(Message::Tabs(TabsMessage::OpenSettingsSection(
                        SettingsSection::Connection,
                    )))
                };
                let first = self.vaults.cur().custom_fields.first().map(|f| f.id);
                self.select_custom_field(first);
                // Chained: the page focuses its own search, which the
                // dialog covers.
                return show.chain(focus_name());
            }
            CustomFieldsMessage::CloseDialog => {
                self.vaults.cur_mut().custom_fields_ui = CustomFieldsUi::default();
            }
            CustomFieldsMessage::FinishDialog => {
                let ui = &self.vaults.cur().custom_fields_ui;
                if ui.selected.is_none() && !ui.name.trim().is_empty() {
                    self.take_typed_option();
                    self.create_custom_field();
                    if self.vaults.cur().custom_fields_ui.error.is_some() {
                        return Task::none();
                    }
                }
                self.vaults.cur_mut().custom_fields_ui = CustomFieldsUi::default();
            }
            CustomFieldsMessage::SelectField(id) => self.select_custom_field(Some(id)),
            CustomFieldsMessage::New => {
                self.select_custom_field(None);
                return focus_name();
            }
            CustomFieldsMessage::NameChanged(v) => {
                self.vaults.cur_mut().custom_fields_ui.name = v;
                self.save_selected_custom_field();
            }
            CustomFieldsMessage::KindChanged(kind) => {
                self.vaults.cur_mut().custom_fields_ui.kind = kind;
                self.save_selected_custom_field();
            }
            CustomFieldsMessage::OptionInputChanged(v) => {
                self.vaults.cur_mut().custom_fields_ui.option_input = v;
            }
            CustomFieldsMessage::AddOption => {
                self.take_typed_option();
                self.save_selected_custom_field();
            }
            CustomFieldsMessage::RemoveOption(i) => {
                let ui = &mut self.vaults.cur_mut().custom_fields_ui;
                if i < ui.options.len() {
                    ui.options.remove(i);
                }
                self.save_selected_custom_field();
            }
            CustomFieldsMessage::CreateField => {
                // An option typed and not yet entered is part of the field.
                self.take_typed_option();
                self.create_custom_field();
            }
            CustomFieldsMessage::RequestDelete => {
                self.vaults.cur_mut().custom_fields_ui.confirm_delete = true;
            }
            CustomFieldsMessage::CancelDelete => {
                self.vaults.cur_mut().custom_fields_ui.confirm_delete = false;
            }
            CustomFieldsMessage::Delete => self.delete_selected_custom_field(),
        }
        Task::none()
    }

    /// Show a field on the dialog's right side, `None` = a new one.
    fn select_custom_field(&mut self, id: Option<uuid::Uuid>) {
        let ov = self.vaults.cur_mut();
        let field = id.and_then(|id| ov.custom_fields.iter().find(|f| f.id == id)).cloned();
        ov.custom_fields_ui = match field {
            Some(f) => CustomFieldsUi {
                open: true,
                selected: Some(f.id),
                name: f.name,
                kind: f.kind,
                options: f.options,
                ..Default::default()
            },
            None => CustomFieldsUi { open: true, ..Default::default() },
        };
    }

    fn take_typed_option(&mut self) {
        let ui = &mut self.vaults.cur_mut().custom_fields_ui;
        let option = std::mem::take(&mut ui.option_input).trim().to_string();
        if !option.is_empty() && !ui.options.contains(&option) {
            ui.options.push(option);
        }
    }

    /// The dialog's name, or why it cannot be saved. Two fields of one
    /// name would be told apart nowhere: not on a host, not over MCP.
    fn checked_custom_field_name(&self) -> Result<String, &'static str> {
        let ov = self.vaults.cur();
        let name = ov.custom_fields_ui.name.trim();
        if name.is_empty() {
            return Err("custom_field_name_required");
        }
        let taken = ov.custom_fields.iter().any(|f| {
            Some(f.id) != ov.custom_fields_ui.selected
                && f.name.to_lowercase() == name.to_lowercase()
        });
        if taken { Err("custom_field_name_taken") } else { Ok(name.to_string()) }
    }

    /// Save the selected field as the dialog has it. A new one waits for
    /// Create; an invalid name says so and leaves the saved field alone.
    fn save_selected_custom_field(&mut self) {
        let Some(id) = self.vaults.cur().custom_fields_ui.selected else {
            self.vaults.cur_mut().custom_fields_ui.error = None;
            return;
        };
        let name = match self.checked_custom_field_name() {
            Ok(name) => name,
            Err(key) => {
                self.vaults.cur_mut().custom_fields_ui.error = Some(t(key).to_string());
                return;
            }
        };
        let ov = self.vaults.cur_mut();
        let Some(slot) = ov.custom_fields.iter_mut().find(|f| f.id == id) else {
            // Deleted on another device while the dialog was open.
            self.select_custom_field(None);
            return;
        };
        let mut field = slot.clone();
        field.name = name;
        field.options = ov.custom_fields_ui.options.clone();
        // A stored secret is encrypted and a plain value is not, so
        // neither can turn into the other.
        if field.is_secret() == (ov.custom_fields_ui.kind == oryxis_core::models::CustomFieldKind::Secret) {
            field.kind = ov.custom_fields_ui.kind.clone();
        }
        if field == *slot {
            ov.custom_fields_ui.error = None;
            return;
        }
        field.updated_at = chrono::Utc::now();
        if let Some(vault) = &ov.store
            && let Err(e) = vault.save_custom_field(&field)
        {
            ov.custom_fields_ui.error = Some(e.to_string());
            return;
        }
        *slot = field;
        ov.custom_fields_ui.error = None;
    }

    fn create_custom_field(&mut self) {
        let name = match self.checked_custom_field_name() {
            Ok(name) => name,
            Err(key) => {
                self.vaults.cur_mut().custom_fields_ui.error = Some(t(key).to_string());
                return;
            }
        };
        let ov = self.vaults.cur_mut();
        let Some(vault) = &ov.store else { return };
        let ui = &ov.custom_fields_ui;
        let saved = vault.new_custom_field(&name, ui.kind.clone()).and_then(|mut field| {
            field.options = ui.options.clone();
            vault.save_custom_field(&field).map(|()| field)
        });
        match saved {
            Ok(field) => {
                let id = field.id;
                ov.custom_fields.push(field);
                self.select_custom_field(Some(id));
            }
            Err(e) => ov.custom_fields_ui.error = Some(e.to_string()),
        }
    }

    fn delete_selected_custom_field(&mut self) {
        let ov = self.vaults.cur_mut();
        let Some(id) = ov.custom_fields_ui.selected else { return };
        if let Some(vault) = &ov.store
            && let Err(e) = vault.delete_custom_field(&id)
        {
            ov.custom_fields_ui.error = Some(e.to_string());
            return;
        }
        ov.custom_fields.retain(|f| f.id != id);
        // The vault cleared the values; the copies in memory have to
        // agree, or the next save of a host would write them back.
        for conn in &mut ov.connections {
            conn.custom_fields.retain(|v| v.field_id != id);
        }
        ov.editor_form.custom_fields.retain(|f| f.field_id != id);
        let first = ov.custom_fields.first().map(|f| f.id);
        self.select_custom_field(first);
    }
}

fn focus_name() -> Task<Message> {
    crate::widgets::focus_input(iced::widget::Id::new("set-custom-field-name"))
}
