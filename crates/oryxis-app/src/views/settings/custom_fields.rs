//! Settings -> Connection: the person's own host fields (issue #321). A
//! summary card on the page; making and editing them happens in the
//! dialog it opens, laid out like the AI provider one.

use super::*;
use iced::widget::column;

use crate::app::{CustomFieldsMessage, NavigationMessage};
use oryxis_core::models::{CustomField, CustomFieldKind};

/// How many field names the card spells out before "+N".
const CARD_NAMES: usize = 4;

fn msg(m: CustomFieldsMessage) -> Message {
    Message::Settings(SettingsMessage::CustomFields(m))
}

impl Oryxis {
    /// The card: the fields there are, and the button to the dialog.
    pub(super) fn custom_fields_card(&self) -> Element<'_, Message> {
        let c = OryxisColors::t();
        let fields = &self.vaults.cur().custom_fields;
        let summary = if fields.is_empty() {
            t("custom_fields_none").to_string()
        } else {
            let mut names: Vec<String> =
                fields.iter().take(CARD_NAMES).map(|f| f.name.clone()).collect();
            if fields.len() > CARD_NAMES {
                names.push(format!("+{}", fields.len() - CARD_NAMES));
            }
            names.join(" · ")
        };
        let open = msg(CustomFieldsMessage::OpenDialog);
        panel_section(column![
            dir_row(vec![
                column![
                    text(t("custom_fields")).size(13).color(c.text_primary),
                    Space::new().height(4),
                    text(t("custom_fields_desc")).size(11).color(c.text_muted),
                    Space::new().height(8),
                    text(summary).size(12).color(c.text_secondary),
                ]
                .width(Length::Fill)
                .align_x(dir_align_x())
                .boxed(),
                Space::new().width(12).boxed(),
                self.settings_nav_slot_labeled(
                    t("custom_fields"),
                    crate::keynav::RowAction::activate(open.clone()),
                    6.0,
                    styled_button(t("custom_fields_edit"), open, c.accent),
                ),
            ])
            .align_y(iced::Alignment::Center),
        ])
    }

    /// Whether the dialog is on screen: open, and over the page it
    /// belongs to.
    pub(crate) fn custom_fields_shown(&self) -> bool {
        self.vaults.cur().custom_fields_ui.open
            && self.cur_active_tab().is_none()
            && self.cur_view() == crate::state::View::Settings
            && self.settings_section == SettingsSection::Connection
    }

    /// How many hosts have a value for the field.
    fn custom_field_uses(&self, id: &uuid::Uuid) -> usize {
        self.vaults
            .cur()
            .connections
            .iter()
            .filter(|c| c.custom_fields.iter().any(|v| v.field_id == *id))
            .count()
    }
}

/// The type's name in the app's language. One this build does not know
/// is shown by its code.
pub(crate) fn field_kind_label(kind: &CustomFieldKind) -> &str {
    match kind {
        CustomFieldKind::Text => t("field_kind_text"),
        CustomFieldKind::Multiline => t("field_kind_multiline"),
        CustomFieldKind::Link => t("field_kind_link"),
        CustomFieldKind::List => t("field_kind_list"),
        CustomFieldKind::Date => t("field_kind_date"),
        CustomFieldKind::Secret => t("field_kind_secret"),
        CustomFieldKind::Other(code) => code,
    }
}

pub(crate) fn field_kind_icon<'a>(kind: &CustomFieldKind) -> iced::widget::Text<'a> {
    use iced_fonts::lucide;
    match kind {
        CustomFieldKind::Text | CustomFieldKind::Other(_) => lucide::text_cursor_input(),
        CustomFieldKind::Multiline => lucide::file_text(),
        CustomFieldKind::Link => lucide::link(),
        CustomFieldKind::List => lucide::list(),
        CustomFieldKind::Date => lucide::calendar(),
        CustomFieldKind::Secret => lucide::lock(),
    }
}

/// The dialog: the fields on the leading side, the selected (or new) one
/// on the other, Done.
pub(super) fn custom_fields_modal(app: &Oryxis) -> Element<'_, Message> {
    app.modal_nav_reset();
    let c = OryxisColors::t();
    let ov = app.vaults.cur();

    let header = column![
        text(t("custom_fields")).size(18).color(c.text_primary),
        Space::new().height(6),
        text(t("custom_fields_desc")).size(12).color(c.text_secondary),
    ]
    .width(Length::Fill)
    .align_x(dir_align_x());

    let mut list = iced::widget::Column::<iced::Element<'_, _>>::new()
        .width(Length::Fill)
        .spacing(2)
        .align_x(dir_align_x());
    for field in &ov.custom_fields {
        list = list.push(field_row(app, field, ov.custom_fields_ui.selected == Some(field.id)));
    }
    list = list.push(new_field_row(app, ov.custom_fields_ui.selected.is_none()));

    let vline: Element<'_, Message> = container(Space::new().width(1))
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(OryxisColors::t().border)),
            ..Default::default()
        })
        .boxed();

    let body = column![
        container(header).padding(Padding { top: 24.0, right: 24.0, bottom: 16.0, left: 24.0 }),
        hairline(),
        dir_row(vec![
            container(
                scrollable(container(list).padding(Padding { top: 0.0, right: 12.0, bottom: 0.0, left: 0.0 }))
                    .id(iced::widget::Id::new("custom-fields-list-scroll"))
                    .height(Length::Fill),
            )
            .width(Length::Fixed(260.0))
            .height(Length::Fill)
            .padding(Padding { top: 12.0, right: 4.0, bottom: 12.0, left: 16.0 })
            .boxed(),
            vline,
            container(
                scrollable(container(field_detail(app)).padding(Padding { top: 0.0, right: 12.0, bottom: 0.0, left: 0.0 }))
                    .id(iced::widget::Id::new("custom-fields-detail-scroll"))
                    .height(Length::Fill),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .padding(Padding { top: 20.0, right: 12.0, bottom: 12.0, left: 24.0 })
            .boxed(),
        ])
        .height(Length::Fill)
        .boxed(),
        hairline(),
        dialog_done_footer(app, msg(CustomFieldsMessage::FinishDialog)),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    settings_dialog(app, body.boxed(), 760.0, msg(CustomFieldsMessage::CloseDialog))
}

fn field_row<'a>(app: &'a Oryxis, field: &'a CustomField, active: bool) -> Element<'a, Message> {
    let c = OryxisColors::t();
    let trailing: Element<'a, Message> = if active {
        iced_fonts::lucide::check().size(14).color(c.accent).boxed()
    } else {
        text(field_kind_label(&field.kind)).size(11).color(c.text_muted).boxed()
    };
    list_row(
        app,
        field_kind_icon(&field.kind),
        &field.name,
        trailing,
        active,
        if active { c.accent } else { c.text_primary },
        CustomFieldsMessage::SelectField(field.id),
    )
}

fn new_field_row(app: &Oryxis, active: bool) -> Element<'_, Message> {
    list_row(
        app,
        iced_fonts::lucide::plus(),
        t("custom_field_new"),
        Space::new().boxed(),
        active,
        OryxisColors::t().accent,
        CustomFieldsMessage::New,
    )
}

fn list_row<'a>(
    app: &'a Oryxis,
    icon: iced::widget::Text<'a>,
    label: &'a str,
    trailing: Element<'a, Message>,
    active: bool,
    ink: Color,
    press: CustomFieldsMessage,
) -> Element<'a, Message> {
    let icon_ink = if ink == OryxisColors::t().text_primary { OryxisColors::t().text_muted } else { ink };
    let press = msg(press);
    let row = button(
        container(
            dir_row(vec![
                icon.size(14).color(icon_ink).boxed(),
                Space::new().width(10).boxed(),
                container(text(label).size(13).color(ink)).width(Length::Fill).boxed(),
                Space::new().width(8).boxed(),
                trailing,
            ])
            .align_y(iced::Alignment::Center),
        )
        .width(Length::Fill)
        .padding(Padding { top: 9.0, right: 10.0, bottom: 9.0, left: 10.0 }),
    )
    .on_press(press.clone())
    .padding(0)
    .width(Length::Fill)
    .style(move |_, status| {
        let bg = if active {
            Color { a: 0.12, ..OryxisColors::t().accent }
        } else {
            match status {
                BtnStatus::Hovered => OryxisColors::t().bg_hover,
                BtnStatus::Pressed => Color { a: 0.18, ..OryxisColors::t().accent },
                _ => Color::TRANSPARENT,
            }
        };
        button::Style {
            background: Some(Background::Color(bg)),
            border: Border { radius: Radius::from(8.0), ..Default::default() },
            ..Default::default()
        }
    })
    .boxed();
    app.modal_nav_slot(crate::keynav::RowAction::activate(press), 8.0, false, row)
}

/// The selected field, or the draft of a new one: name, type, a list's
/// options, and Delete or Create.
fn field_detail(app: &Oryxis) -> Element<'_, Message> {
    let c = OryxisColors::t();
    let ui = &app.vaults.cur().custom_fields_ui;
    let creating = ui.selected.is_none();
    let uses = ui.selected.map_or(0, |id| app.custom_field_uses(&id));

    let title = if creating { t("custom_field_new") } else { ui.name.as_str() };
    let subtitle = if creating {
        field_kind_label(&ui.kind).to_string()
    } else {
        t("custom_field_used_by").replace("{count}", &uses.to_string())
    };
    let mut col = column![
        dir_row(vec![
            super::mcp::logo_box(field_kind_icon(&ui.kind).size(18).color(c.text_primary).boxed(), 34.0),
            Space::new().width(12).boxed(),
            column![
                text(title).size(17).color(c.text_primary),
                Space::new().height(2),
                text(subtitle).size(12).color(c.text_muted),
            ]
            .width(Length::Fill)
            .align_x(dir_align_x())
            .boxed(),
        ])
        .align_y(iced::Alignment::Center),
        Space::new().height(18),
    ]
    .width(Length::Fill)
    .align_x(dir_align_x());

    let name_id = iced::widget::Id::new("set-custom-field-name");
    let mut name = text_input(t("name"), &ui.name)
        .size(crate::widgets::FIELD_TEXT_SIZE)
        .id(name_id.clone())
        .on_input(|v| msg(CustomFieldsMessage::NameChanged(v)))
        .padding(10)
        .width(Length::Fill)
        .style(crate::widgets::rounded_input_style)
        .align_x(dir_align_x());
    if creating {
        name = name.on_submit(msg(CustomFieldsMessage::CreateField));
    }
    col = col.push(panel_field(
        t("name"),
        app.modal_nav_slot(
            crate::keynav::RowAction::input(name_id),
            crate::widgets::INPUT_RADIUS,
            false,
            name.boxed(),
        ),
    ));
    if let Some(error) = &ui.error {
        col = col
            .push(Space::new().height(6).boxed())
            .push(text(error.clone()).size(11).color(c.error).boxed());
    }

    col = col.push(Space::new().height(12).boxed());
    if !creating && ui.kind == CustomFieldKind::Secret {
        // Encrypted where other values are not, so its type is fixed.
        col = col.push(panel_field(
            t("type_label"),
            text(t("custom_field_secret_fixed")).size(12).color(c.text_secondary).boxed(),
        ));
    } else {
        let mut kinds: Vec<CustomFieldKind> = CustomFieldKind::ALL
            .into_iter()
            .filter(|k| creating || *k != CustomFieldKind::Secret)
            .collect();
        if !kinds.contains(&ui.kind) {
            kinds.push(ui.kind.clone());
        }
        let pick = |k| msg(CustomFieldsMessage::KindChanged(k));
        let (prev, next) = crate::keynav::slots::cycle_pair(&kinds, &ui.kind, pick);
        col = col.push(panel_field(
            t("type_label"),
            app.modal_nav_slot(
                crate::keynav::RowAction::picker(prev, next),
                crate::widgets::INPUT_RADIUS,
                false,
                iced::widget::pick_list(Some(ui.kind.clone()), kinds, |k: &CustomFieldKind| {
                    field_kind_label(k).to_string()
                })
                .text_size(crate::widgets::FIELD_TEXT_SIZE)
                .on_select(pick)
                .id(iced::widget::Id::new("set-custom-field-kind"))
                .on_open(Message::Navigation(NavigationMessage::PickOpenChanged(true)))
                .on_close(Message::Navigation(NavigationMessage::PickOpenChanged(false)))
                .width(Length::Fill)
                .padding(10)
                .style(crate::widgets::rounded_pick_list_style)
                .boxed(),
            ),
        ));
    }

    if ui.kind == CustomFieldKind::List {
        col = col
            .push(Space::new().height(12).boxed())
            .push(panel_field(t("custom_field_options"), field_options(app)));
    }

    col = col.push(Space::new().height(20).boxed());
    if creating {
        col = col.push(app.modal_nav_slot(
            crate::keynav::RowAction::activate(msg(CustomFieldsMessage::CreateField)),
            6.0,
            true,
            styled_button(t("custom_field_create"), msg(CustomFieldsMessage::CreateField), c.accent),
        ));
    } else if ui.confirm_delete {
        let delete = msg(CustomFieldsMessage::Delete);
        let cancel = msg(CustomFieldsMessage::CancelDelete);
        col = col
            .push(
                text(t("custom_field_delete_confirm").replace("{count}", &uses.to_string()))
                    .size(12)
                    .color(c.warning)
                    .boxed(),
            )
            .push(Space::new().height(8).boxed())
            .push(
                dir_row(vec![
                    app.modal_nav_slot(
                        crate::keynav::RowAction::activate(delete.clone()),
                        6.0,
                        true,
                        styled_button(t("custom_field_delete"), delete, c.error),
                    ),
                    Space::new().width(8).boxed(),
                    app.modal_nav_slot(
                        crate::keynav::RowAction::activate(cancel.clone()),
                        6.0,
                        false,
                        crate::widgets::cancel_button(cancel),
                    ),
                ])
                .boxed(),
            );
    } else {
        let request = msg(CustomFieldsMessage::RequestDelete);
        col = col.push(app.modal_nav_slot(
            crate::keynav::RowAction::activate(request.clone()),
            6.0,
            false,
            crate::widgets::outlined_button_owned(t("custom_field_delete").to_string(), Some(request)),
        ));
    }
    col.boxed()
}

/// A list's options: one chip each, its × taking it off, and the input
/// that adds one.
fn field_options(app: &Oryxis) -> Element<'_, Message> {
    let c = OryxisColors::t();
    let ui = &app.vaults.cur().custom_fields_ui;
    let chips = ui
        .options
        .iter()
        .enumerate()
        .map(|(i, option)| {
            let remove = msg(CustomFieldsMessage::RemoveOption(i));
            let chip = button(
                dir_row(vec![
                    text(option.as_str()).size(12).color(c.text_primary).boxed(),
                    Space::new().width(6).boxed(),
                    iced_fonts::lucide::x().size(11).color(c.text_muted).boxed(),
                ])
                .align_y(iced::Alignment::Center),
            )
            .on_press(remove.clone())
            .padding(Padding { top: 4.0, right: 10.0, bottom: 4.0, left: 10.0 })
            .style(|_, status| {
                let accent = OryxisColors::t().accent;
                let a = if status == BtnStatus::Active { 0.12 } else { 0.24 };
                button::Style {
                    background: Some(Background::Color(Color { a, ..accent })),
                    border: Border {
                        radius: Radius::from(12.0),
                        color: Color { a: 0.6, ..accent },
                        width: 1.0,
                    },
                    ..Default::default()
                }
            })
            .boxed();
            app.modal_nav_slot(crate::keynav::RowAction::activate(remove), 12.0, false, chip)
        })
        .collect::<Vec<_>>();
    // Both slots stay with no chip in them: iced finds the input's focus
    // by its place in the column, and the first option must not move it.
    let above = if chips.is_empty() { 0.0 } else { 8.0 };
    let col = column![
        dir_row(chips).spacing(6).wrap().vertical_spacing(6),
        Space::new().height(above),
    ]
    .width(Length::Fill)
    .align_x(dir_align_x());
    let id = iced::widget::Id::new("set-custom-field-option");
    col.push(app.modal_nav_slot(
        crate::keynav::RowAction::input(id.clone()),
        crate::widgets::INPUT_RADIUS,
        false,
        text_input(t("custom_field_option_ph"), &ui.option_input)
            .size(crate::widgets::FIELD_TEXT_SIZE)
            .id(id)
            .on_input(|v| msg(CustomFieldsMessage::OptionInputChanged(v)))
            .on_submit(msg(CustomFieldsMessage::AddOption))
            .padding(10)
            .width(Length::Fill)
            .style(crate::widgets::rounded_input_style)
            .align_x(dir_align_x())
            .boxed(),
    ))
    .boxed()
}
