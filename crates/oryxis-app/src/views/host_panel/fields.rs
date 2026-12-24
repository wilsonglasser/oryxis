//! Host editor: the host's custom fields (issue #321), under the note.

use super::*;
use iced::widget::column;

use crate::app::{CustomFieldsMessage, HostFieldMessage, SettingsMessage};
use crate::dispatch_editor::host_field_input_id;
use crate::state::HostField;
use crate::views::settings::field_kind_icon;
use crate::views::terminal::icon_tooltip;
use oryxis_core::models::{CustomField, CustomFieldKind};
use uuid::Uuid;

/// What the "add a field" picker offers.
#[derive(Debug, Clone, PartialEq)]
enum AddField {
    Field(Uuid, String),
    /// Off to Settings, where fields are made.
    Manage,
}

fn edit(m: HostFieldMessage) -> Message {
    Message::Editor(EditorMessage::EditorField(m))
}

/// A date the app itself would write, or nothing yet.
fn date_ok(value: &str) -> bool {
    value.trim().is_empty()
        || chrono::NaiveDate::parse_from_str(value.trim(), "%Y-%m-%d").is_ok()
}

impl Oryxis {
    /// The section's body: the note, the fields the host has, and the
    /// picker that adds one.
    pub(super) fn hp_note_and_fields(&self, is_ssh: bool) -> Element<'_, Message> {
        let ov = self.vaults.cur();
        let mut col = column![panel_field(t("host_note"), self.hp_note_block(is_ssh))]
            .width(Length::Fill)
            .align_x(dir_align_x());
        for (def, field) in self.editor_fields() {
            col = col.push(Space::new().height(ROW_GAP).boxed()).push(self.hp_field(def, field));
        }

        let mut options: Vec<AddField> = ov
            .custom_fields
            .iter()
            .filter(|d| !ov.editor_form.custom_fields.iter().any(|f| f.field_id == d.id))
            .map(|d| AddField::Field(d.id, d.name.clone()))
            .collect();
        options.push(AddField::Manage);
        let id = iced::widget::Id::new("editor-add-field");
        let add = self.panel_nav_slot(
            crate::keynav::RowAction::input(id.clone()),
            crate::widgets::INPUT_RADIUS,
            pick_list(None::<AddField>, options, |o: &AddField| match o {
                AddField::Field(_, name) => name.clone(),
                AddField::Manage => t("host_field_manage").to_string(),
            })
            .placeholder(t("host_field_add"))
            .text_size(crate::widgets::FIELD_TEXT_SIZE)
            .on_select(move |o| match o {
                AddField::Field(id, _) => edit(HostFieldMessage::Add(id)),
                AddField::Manage => Message::Settings(SettingsMessage::CustomFields(
                    CustomFieldsMessage::OpenDialog,
                )),
            })
            .id(id)
            .on_open(Message::Navigation(NavigationMessage::PickOpenChanged(true)))
            .on_close(Message::Navigation(NavigationMessage::PickOpenChanged(false)))
            .width(Length::Fill)
            .padding(10)
            .style(crate::widgets::rounded_pick_list_style)
            .boxed(),
        );
        col.push(Space::new().height(ROW_GAP + 4.0).boxed()).push(add).boxed()
    }

    /// The form's fields that this device knows the definition of.
    pub(super) fn editor_fields(&self) -> impl Iterator<Item = (&CustomField, &HostField)> {
        let ov = self.vaults.cur();
        ov.editor_form
            .custom_fields
            .iter()
            .filter_map(|f| Some((ov.custom_fields.iter().find(|d| d.id == f.field_id)?, f)))
    }

    fn hp_field<'a>(&'a self, def: &'a CustomField, field: &'a HostField) -> Element<'a, Message> {
        let c = OryxisColors::t();
        let id = def.id;
        let input = self.hp_field_input(def, field);
        let remove = self.panel_nav_slot(
            crate::keynav::RowAction::activate(edit(HostFieldMessage::Remove(id))),
            4.0,
            icon_tooltip(
                button(iced_fonts::lucide::x().size(12).color(c.text_muted))
                    .on_press(edit(HostFieldMessage::Remove(id)))
                    .padding(Padding { top: 2.0, right: 4.0, bottom: 2.0, left: 4.0 })
                    .style(|_, status| button::Style {
                        background: Some(Background::Color(match status {
                            BtnStatus::Hovered | BtnStatus::Pressed => OryxisColors::t().bg_hover,
                            _ => Color::TRANSPARENT,
                        })),
                        border: Border { radius: Radius::from(4.0), ..Default::default() },
                        ..Default::default()
                    })
                    .boxed(),
                t("host_field_remove"),
            ),
        );
        let mut col = column![
            dir_row(vec![
                field_kind_icon(&def.kind).size(12).color(c.text_muted).boxed(),
                Space::new().width(6).boxed(),
                container(text(def.name.as_str()).size(12).color(c.text_muted))
                    .width(Length::Fill)
                    .boxed(),
                remove,
            ])
            .align_y(iced::Alignment::Center),
            Space::new().height(4),
            input,
        ]
        .width(Length::Fill)
        .align_x(dir_align_x());
        if def.kind == CustomFieldKind::Date && !date_ok(&field.value) {
            col = col
                .push(Space::new().height(4).boxed())
                .push(text(t("host_field_date_hint")).size(11).color(c.warning).boxed());
        }
        col.boxed()
    }

    fn hp_field_input<'a>(&'a self, def: &'a CustomField, field: &'a HostField) -> Element<'a, Message> {
        let id = def.id;
        let input_id = host_field_input_id(&id);
        let single = |placeholder: &'a str| {
            text_input(placeholder, &field.value)
                .size(crate::widgets::FIELD_TEXT_SIZE)
                .id(host_field_input_id(&id))
                .on_input(move |v| edit(HostFieldMessage::Changed(id, v)))
                .on_submit_maybe(self.hp_submit())
                .padding(10)
                .width(Length::Fill)
                .style(crate::widgets::rounded_input_style)
                .align_x(dir_align_x())
                .boxed()
        };
        let slot = |el| {
            self.panel_nav_slot(
                crate::keynav::RowAction::input(host_field_input_id(&id)),
                crate::widgets::INPUT_RADIUS,
                el,
            )
        };
        match &def.kind {
            CustomFieldKind::Text | CustomFieldKind::Other(_) => slot(single("")),
            CustomFieldKind::Date => slot(single("YYYY-MM-DD")),
            CustomFieldKind::Link => {
                let input = slot(single("https://"));
                // `open_in_browser` refuses anything but a web or mail
                // link: this one may have come by sync or import.
                let url = field.value.trim();
                let open: Element<'a, Message> = if url.is_empty() {
                    Space::new().boxed()
                } else {
                    let open = Message::OpenUrl(url.to_string());
                    self.panel_nav_slot(
                        crate::keynav::RowAction::activate(open.clone()),
                        6.0,
                        icon_tooltip(
                            crate::views::terminal::chat_header_btn(
                                iced_fonts::lucide::external_link(),
                                open,
                            ),
                            t("host_field_open"),
                        ),
                    )
                };
                // A row with or without the button: iced finds the
                // input's focus by its place, and the first letter must
                // not move it.
                dir_row(vec![input, open])
                    .spacing(if url.is_empty() { 0.0 } else { 6.0 })
                    .align_y(iced::Alignment::Center)
                    .boxed()
            }
            CustomFieldKind::Multiline => match self.vaults.cur().editor_field_texts.get(&id) {
                Some(content) => slot(
                    container(
                        text_editor(content)
                            .id(input_id)
                            .on_action(move |a| edit(HostFieldMessage::TextChanged(id, a)))
                            .size(crate::widgets::FIELD_TEXT_SIZE)
                            .padding(10)
                            .height(Length::Shrink.min(64.0))
                            .style(crate::widgets::rounded_editor_style),
                    )
                    .height(Length::Shrink.max(180.0))
                    .boxed(),
                ),
                None => slot(single("")),
            },
            CustomFieldKind::List => {
                // An option since taken off the list stays selectable on
                // the hosts that have it.
                let mut options = def.options.clone();
                if !field.value.is_empty() && !options.contains(&field.value) {
                    options.insert(0, field.value.clone());
                }
                let selected = (!field.value.is_empty()).then(|| field.value.clone());
                slot(
                    pick_list(selected, options, |o: &String| o.clone())
                        .placeholder(t("host_field_choose"))
                        .text_size(crate::widgets::FIELD_TEXT_SIZE)
                        .on_select(move |v| edit(HostFieldMessage::Changed(id, v)))
                        .id(input_id)
                        .on_open(Message::Navigation(NavigationMessage::PickOpenChanged(true)))
                        .on_close(Message::Navigation(NavigationMessage::PickOpenChanged(false)))
                        .width(Length::Fill)
                        .padding(10)
                        .style(crate::widgets::rounded_pick_list_style)
                        .boxed(),
                )
            }
            CustomFieldKind::Secret => {
                let placeholder: &'static str = if field.secret.touched() {
                    ""
                } else if field.has_secret {
                    "••••••••"
                } else if field.listed_blank {
                    t("host_field_secret_absent")
                } else {
                    ""
                };
                let toggle = edit(HostFieldMessage::ToggleSecret(id));
                // Recorded before the widget is built: the eye records
                // itself while it is.
                self.panel_nav_record(crate::keynav::RowAction::input(input_id.clone()));
                crate::widgets::password_input_with_eye_nav(
                    placeholder,
                    field.secret.as_str(),
                    move |v| edit(HostFieldMessage::SecretChanged(id, v.into())),
                    self.hp_submit(),
                    field.secret_visible,
                    toggle.clone(),
                    10.0,
                    Some(input_id),
                    |eye| self.panel_nav_slot(crate::keynav::RowAction::activate(toggle), 6.0, eye),
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_date_is_written_year_first() {
        assert!(super::date_ok(""));
        assert!(super::date_ok("2027-03-14"));
        assert!(!super::date_ok("14/03/2027"));
        assert!(!super::date_ok("2027-02-30"));
    }
}
