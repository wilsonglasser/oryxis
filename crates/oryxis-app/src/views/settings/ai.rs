//! Settings -> AI: the assistant and, under it, the MCP server. The
//! assistant's provider is a summary card here; picking it, and its
//! model, URL and key, happen in the "Set a provider" dialog, so the
//! page stays a short list of switches.

use super::*;
use iced::widget::column;

impl Oryxis {
    pub(crate) fn view_settings_ai(&self) -> Element<'_, Message> {
        // Keyboard rows are recorded in visual order: the assistant's,
        // then the MCP block's.
        self.keynav_settings_reset();
        let mut content_col = iced::widget::Column::<iced::Element<'_, _>>::new()
            .width(Length::Fill)
            .align_x(dir_align_x());

        // Enable/disable lives on the Plugins screen; each block only
        // renders while its feature is on.
        if self.vaults.cur().ai.enabled {
            content_col = content_col
                .push(group_heading(t("ai_assistant")))
                .push(Space::new().height(8).boxed())
                // The assistant runs commands on connected servers
                // (some auto-execute); keep the warning in view.
                .push(text(t("ai_enable_warning")).size(12).color(OryxisColors::t().text_muted).boxed())
                .push(Space::new().height(12).boxed())
                .push(self.ai_provider_card())
                .push(Space::new().height(12).boxed())
                .push(panel_section(column![
                    self.settings_nav_slot_labeled(
                        t("ai_reasoning"),
                        crate::keynav::RowAction::activate(Message::Ai(AiMessage::ToggleAiReasoning)),
                        8.0,
                        crate::widgets::toggle_row_desc(
                            t("ai_reasoning"),
                            t("ai_reasoning_desc"),
                            self.vaults.cur().ai.reasoning,
                            Message::Ai(AiMessage::ToggleAiReasoning),
                        ),
                    ),
                    Space::new().height(12),
                    self.settings_nav_slot_labeled(
                        t("ai_save_history"),
                        crate::keynav::RowAction::activate(Message::Ai(AiMessage::ToggleAiSaveHistory)),
                        8.0,
                        crate::widgets::toggle_row_desc(
                            t("ai_save_history"),
                            t("ai_save_history_desc"),
                            self.vaults.cur().ai.save_history,
                            Message::Ai(AiMessage::ToggleAiSaveHistory),
                        ),
                    ),
                ]));

            // System prompt, multi-line editor that grows with the
            // content. `Length::Shrink` lets the editor auto-resize
            // to fit its text, capped by the panel's scroll area.
            let prompt_editor: Element<'_, Message> = iced::widget::text_editor(&self.vaults.cur().ai.system_prompt)
                .placeholder(t("ai_system_prompt_placeholder"))
                .on_action(|v| Message::Ai(AiMessage::AiSystemPromptAction(v)))
                .padding(10)
                .height(Length::Shrink)
                .style(crate::widgets::rounded_text_editor_style)
                .boxed();
            content_col = content_col.push(Space::new().height(12).boxed()).push(panel_section(column![
                panel_field(t("additional_system_prompt"), prompt_editor),
                Space::new().height(4),
                text(t("ai_system_prompt_desc")).size(11).color(OryxisColors::t().text_muted),
            ]));
        }

        if self.cloud_provider_installed("mcp") {
            if self.vaults.cur().ai.enabled {
                content_col = content_col.push(Space::new().height(28).boxed());
            }
            content_col = content_col
                .push(group_heading(t("mcp_heading")))
                .push(Space::new().height(8).boxed())
                .push(self.view_settings_mcp_block());
        }

        scrollable(
            container(content_col)
                .padding(Padding { top: 24.0, right: 24.0, bottom: 24.0, left: 24.0 }),
        )
        // Stable id so the keyboard router can keep the selected row
        // in view.
        .id(iced::widget::Id::new("settings-ai-scroll"))
        .on_scroll(|s| Message::Settings(SettingsMessage::SectionScrolled(s.viewport.relative_offset().y)))
        .height(Length::Fill)
        .boxed()
    }

    /// The provider in use, as a card: its logo and name, the model and
    /// whether a key is saved, and the button that opens the dialog
    /// (the "Provider" search target).
    fn ai_provider_card(&self) -> Element<'_, Message> {
        let ai = &self.vaults.cur().ai;
        let info = crate::ai::provider_info(&ai.provider);
        let model = if ai.model.trim().is_empty() { "—" } else { ai.model.as_str() };
        let key = if ai.api_key_set { t("api_key_saved") } else { t("no_api_key") };
        let summary = dir_row(vec![
            super::mcp::logo_box(provider_logo(info, 22.0, None), 30.0),
            Space::new().width(12).boxed(),
            column![
                text(info.display).size(14).color(OryxisColors::t().text_primary),
                Space::new().height(2),
                text(format!("{model}  ·  {key}")).size(12).color(OryxisColors::t().text_muted),
            ]
            .width(Length::Fill)
            .align_x(dir_align_x())
            .boxed(),
        ])
        .align_y(iced::Alignment::Center);

        let open = Message::Ai(AiMessage::OpenAiProvider);
        panel_section(column![
            text(t("provider")).size(12).color(OryxisColors::t().text_muted),
            Space::new().height(10),
            dir_row(vec![
                container(summary).width(Length::Fill).boxed(),
                Space::new().width(12).boxed(),
                self.settings_nav_slot_labeled(
                    t("provider"),
                    crate::keynav::RowAction::activate(open.clone()),
                    6.0,
                    styled_button(t("ai_provider_open"), open, OryxisColors::t().accent),
                ),
            ])
            .align_y(iced::Alignment::Center),
        ])
    }

    /// Whether the "Set a provider" dialog is on screen: open, and the
    /// page that draws it is the one showing.
    pub(crate) fn ai_provider_shown(&self) -> bool {
        self.vaults.cur().ai.provider_open
            && self.vaults.cur().ai.enabled
            && self.cur_view() == crate::state::View::Settings
            && self.settings_section == SettingsSection::AI
    }
}

/// A provider's logo: the brand mark where one is bundled (in its brand
/// colour, or `ink` when given), a plug for your own endpoint, else a
/// monogram of its initial.
fn provider_logo<'a>(info: &crate::ai::ProviderInfo, side: f32, ink: Option<Color>) -> Element<'a, Message> {
    let fallback = ink.unwrap_or(OryxisColors::t().text_primary);
    if let Some((icon, color)) = crate::os_icon::ai_brand_icon(info.id, OryxisColors::t().text_primary) {
        return icon.view(side, ink.unwrap_or(color));
    }
    if info.kind == crate::ai::ProviderKind::Custom {
        return iced_fonts::lucide::plug().size(side).color(fallback).boxed();
    }
    let initial: String = info.display.chars().take(1).collect();
    container(text(initial).size((side * 0.6).round()).color(fallback).font(iced::Font {
        weight: iced::font::Weight::Bold,
        ..iced::Font::DEFAULT
    }))
    .width(side)
    .height(side)
    .center_x(side)
    .center_y(side)
    .style(move |_| container::Style {
        border: Border { radius: Radius::from(side / 2.0), color: fallback, width: 1.0 },
        ..Default::default()
    })
    .boxed()
}

/// One provider on the dialog's list: logo and name, the one in use
/// tinted and ticked. Picking it makes it the provider in use.
fn provider_row<'a>(app: &'a Oryxis, info: &'static crate::ai::ProviderInfo, active: bool) -> Element<'a, Message> {
    let name_color = if active { OryxisColors::t().accent } else { OryxisColors::t().text_primary };
    let mut items: Vec<Element<'_, Message>> = vec![
        super::mcp::logo_box(provider_logo(info, 16.0, None), 22.0),
        Space::new().width(10).boxed(),
        container(text(info.display).size(13).color(name_color)).width(Length::Fill).boxed(),
    ];
    if active {
        items.push(iced_fonts::lucide::check().size(14).color(OryxisColors::t().accent).boxed());
    }
    let msg = Message::Ai(AiMessage::AiProviderChanged(info.id.to_string()));
    let btn: Element<'_, Message> = button(
        container(dir_row(items).align_y(iced::Alignment::Center))
            .width(Length::Fill)
            .padding(Padding { top: 8.0, right: 10.0, bottom: 8.0, left: 8.0 }),
    )
    .on_press(msg.clone())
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
    app.modal_nav_slot(crate::keynav::RowAction::activate(msg), 8.0, false, btn)
}

/// The provider in use, set up: its name and group, then its model,
/// its URL (your own endpoint only) and its key.
fn provider_detail(app: &Oryxis) -> Element<'_, Message> {
    let ai = &app.vaults.cur().ai;
    let info = crate::ai::provider_info(&ai.provider);
    let group = crate::ai::PROVIDER_GROUPS
        .iter()
        .find(|(_, ids)| ids.contains(&info.id))
        .map(|(heading, _)| t(heading))
        .unwrap_or("");

    let mut col = column![
        dir_row(vec![
            super::mcp::logo_box(provider_logo(info, 26.0, None), 34.0),
            Space::new().width(12).boxed(),
            column![
                text(info.display).size(17).color(OryxisColors::t().text_primary),
                Space::new().height(2),
                text(group).size(12).color(OryxisColors::t().text_muted),
            ]
            .align_x(dir_align_x())
            .boxed(),
        ])
        .align_y(iced::Alignment::Center),
    ]
    .width(Length::Fill)
    .align_x(dir_align_x());
    if info.kind == crate::ai::ProviderKind::Custom {
        col = col.push(Space::new().height(10).boxed()).push(
            text(t("ai_providers_custom_desc")).size(12).color(OryxisColors::t().text_secondary).boxed(),
        );
    }

    let model_id = iced::widget::Id::new("set-ai-model");
    let model_input = app.modal_nav_slot(
        crate::keynav::RowAction::input(model_id.clone()),
        10.0,
        false,
        text_input(t("ai_model_placeholder"), &ai.model)
            .size(crate::widgets::FIELD_TEXT_SIZE)
            .id(model_id)
            .on_input(|v| Message::Ai(AiMessage::AiModelChanged(v)))
            .padding(10)
            .width(Length::Fill)
            .style(crate::widgets::rounded_input_style)
            .align_x(dir_align_x())
            .boxed(),
    );
    col = col.push(Space::new().height(18).boxed()).push(panel_field(t("model"), model_input));

    if info.kind == crate::ai::ProviderKind::Custom {
        let url_id = iced::widget::Id::new("set-ai-url");
        let url_input = app.modal_nav_slot(
            crate::keynav::RowAction::input(url_id.clone()),
            10.0,
            false,
            text_input("https://api.example.com/v1/chat/completions", &ai.api_url)
                .size(crate::widgets::FIELD_TEXT_SIZE)
                .id(url_id)
                .on_input(|v| Message::Ai(AiMessage::AiApiUrlChanged(v)))
                .padding(10)
                .width(Length::Fill)
                .style(crate::widgets::rounded_input_style)
                .align_x(dir_align_x())
                .boxed(),
        );
        col = col.push(Space::new().height(12).boxed()).push(panel_field(t("api_url"), url_input));
    }

    // When a key is already stored, the input is empty for security but
    // the placeholder says one exists; typing replaces it on save.
    let key_placeholder = if ai.api_key_set { t("ai_key_saved_placeholder") } else { "sk-..." };
    // The field row is recorded before the widget is built (the eye
    // slot records during construction), so the rows record in visual
    // order: field, eye, Save.
    let key_row_idx = app.modal_nav_record(crate::keynav::RowAction::input(iced::widget::Id::new("set-ai-key")));
    let key_input = app.modal_nav_ring_at(
        key_row_idx,
        10.0,
        false,
        container(crate::widgets::password_input_with_eye_nav(
            key_placeholder,
            &ai.api_key,
            |v| Message::Ai(AiMessage::AiApiKeyChanged(v.into())),
            Some(Message::Ai(AiMessage::SaveAiApiKey)),
            app.vaults.cur().revealed_secrets.contains(&crate::state::SecretField::AiApiKey),
            Message::Settings(SettingsMessage::ToggleSecretVisibility(crate::state::SecretField::AiApiKey)),
            10.0,
            Some(iced::widget::Id::new("set-ai-key")),
            |eye| {
                app.modal_nav_slot(
                    crate::keynav::RowAction::activate(Message::Settings(SettingsMessage::ToggleSecretVisibility(
                        crate::state::SecretField::AiApiKey,
                    ))),
                    6.0,
                    false,
                    eye,
                )
            },
        ))
        .width(Length::Fill)
        .boxed(),
    );
    let save_btn = app.modal_nav_slot(
        crate::keynav::RowAction::activate(Message::Ai(AiMessage::SaveAiApiKey)),
        6.0,
        true,
        styled_button(t("save"), Message::Ai(AiMessage::SaveAiApiKey), OryxisColors::t().accent),
    );
    let (icon, status, color) = if ai.api_key_set {
        (iced_fonts::lucide::circle_check(), t("api_key_saved"), OryxisColors::t().success)
    } else {
        (iced_fonts::lucide::circle_alert(), t("no_api_key"), OryxisColors::t().text_muted)
    };
    col = col
        .push(Space::new().height(12).boxed())
        .push(panel_field(
            t("api_key"),
            dir_row(vec![key_input, Space::new().width(8).boxed(), save_btn])
                .align_y(iced::Alignment::Center)
                .boxed(),
        ))
        .push(Space::new().height(6).boxed())
        .push(
            dir_row(vec![
                icon.size(13).color(color).boxed(),
                Space::new().width(6).boxed(),
                text(status).size(12).color(color).boxed(),
            ])
            .align_y(iced::Alignment::Center)
            .boxed(),
        );
    col.boxed()
}

/// The "Set a provider" dialog, over the whole Settings page: the
/// providers in groups on the leading side (the labs that make the
/// models, the platforms that serve open models, your own endpoint),
/// the one in use set up on the other, Done.
pub(super) fn ai_provider_modal(app: &Oryxis) -> Element<'_, Message> {
    app.modal_nav_reset();
    let current = crate::ai::provider_info(&app.vaults.cur().ai.provider).id;

    let header = column![
        text(t("ai_provider_title")).size(18).color(OryxisColors::t().text_primary),
        Space::new().height(6),
        text(t("ai_provider_desc")).size(12).color(OryxisColors::t().text_secondary),
    ]
    .width(Length::Fill)
    .align_x(dir_align_x());

    let mut list = iced::widget::Column::<iced::Element<'_, _>>::new()
        .width(Length::Fill)
        .align_x(dir_align_x());
    for (i, (heading, ids)) in crate::ai::PROVIDER_GROUPS.iter().enumerate() {
        if i > 0 {
            list = list.push(Space::new().height(12).boxed());
        }
        list = list.push(group_heading(t(heading))).push(Space::new().height(4).boxed());
        for id in *ids {
            let info = crate::ai::provider_info(id);
            list = list
                .push(provider_row(app, info, info.id == current))
                .push(Space::new().height(2).boxed());
        }
    }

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
                    .id(iced::widget::Id::new("ai-provider-list-scroll"))
                    .height(Length::Fill),
            )
            .width(Length::Fixed(260.0))
            .height(Length::Fill)
            .padding(Padding { top: 12.0, right: 4.0, bottom: 12.0, left: 16.0 })
            .boxed(),
            vline,
            container(
                scrollable(container(provider_detail(app)).padding(Padding { top: 0.0, right: 12.0, bottom: 0.0, left: 0.0 }))
                    .id(iced::widget::Id::new("ai-provider-detail-scroll"))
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
        dialog_done_footer(app, Message::Ai(AiMessage::CloseAiProvider)),
    ]
    .width(Length::Fill)
    .height(Length::Fill);

    settings_dialog(app, body.boxed(), 760.0, Message::Ai(AiMessage::CloseAiProvider))
}
