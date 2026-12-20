//! Settings -> AI assistant section view. Split out of views/settings/mod.rs.

use super::*;
use iced::widget::column;

impl Oryxis {
    pub(crate) fn view_settings_ai(&self) -> Element<'_, Message> {
        // Keyboard rows are recorded in visual order.
        self.keynav_settings_reset();
        // Enable/disable lives on the Plugins screen now; this
        // section only renders while AI is enabled.
        let mut content_col = column![
            // The assistant runs commands on connected servers
            // (some auto-execute); keep the warning in view.
            text(crate::i18n::t("ai_enable_warning")).size(12).color(OryxisColors::t().text_muted),
        ]
        .width(Length::Fill)
        .align_x(dir_align_x());

        if self.vaults.cur().ai.enabled {
            let current_info = crate::ai::provider_info(&self.vaults.cur().ai.provider);
            // The providers in groups, like an app's "add a provider"
            // menu: the labs that make the models, the platforms that
            // serve open models, then your own endpoint. One chip each,
            // the active one filled; the first chip carries the
            // "Provider" search label.
            let mut provider_groups = iced::widget::Column::<iced::Element<'_, _>>::new()
                .width(Length::Fill)
                .align_x(dir_align_x());
            let mut first = true;
            for (heading, ids) in crate::ai::PROVIDER_GROUPS {
                let mut chips: Vec<Element<'_, Message>> = Vec::new();
                for id in *ids {
                    let info = crate::ai::provider_info(id);
                    let selected = info.id == current_info.id;
                    let msg = Message::Ai(AiMessage::AiProviderChanged(info.id.to_string()));
                    let chip = chip_btn(
                        dir_row(vec![
                            provider_logo(info, selected),
                            Space::new().width(7).boxed(),
                            text(info.display).size(12).color(chip_text_color(selected)).boxed(),
                        ])
                        .align_y(iced::Alignment::Center)
                        .boxed(),
                        selected,
                        msg.clone(),
                    );
                    let action = crate::keynav::RowAction::activate(msg);
                    let slot = if first {
                        self.settings_nav_slot_labeled(t("provider"), action, 6.0, chip)
                    } else {
                        self.settings_nav_slot(action, 6.0, chip)
                    };
                    first = false;
                    if !chips.is_empty() {
                        chips.push(Space::new().width(6).boxed());
                    }
                    chips.push(slot);
                }
                provider_groups = provider_groups
                    .push(group_heading(t(heading)))
                    .push(Space::new().height(8).boxed())
                    .push(dir_row(chips).align_y(iced::Alignment::Center).wrap().boxed())
                    .push(Space::new().height(12).boxed());
            }
            if current_info.kind == crate::ai::ProviderKind::Custom {
                provider_groups = provider_groups.push(
                    text(t("ai_providers_custom_desc"))
                        .size(11)
                        .color(OryxisColors::t().text_muted)
                        .boxed(),
                );
            }
            let provider_pick: Element<'_, Message> = provider_groups.boxed();

            let model_input: Element<'_, Message> = self.settings_nav_slot_labeled(
                t("model"),
                crate::keynav::RowAction::input(iced::widget::Id::new("set-ai-model")),
                10.0,
                text_input(t("ai_model_placeholder"), &self.vaults.cur().ai.model).size(crate::widgets::FIELD_TEXT_SIZE)
                    .id(iced::widget::Id::new("set-ai-model"))
                    .on_input(|v| Message::Ai(AiMessage::AiModelChanged(v)))
                    .padding(10)
                    .width(300)
                    .style(crate::widgets::rounded_input_style)
                    .align_x(dir_align_x())
                    .boxed(),
            );

            let mut provider_col = column![
                panel_field(t("provider"), provider_pick),
                Space::new().height(12),
                panel_field(t("model"), model_input),
                Space::new().height(12),
                self.settings_nav_slot_labeled(
                    t("ai_reasoning"),
                    crate::keynav::RowAction::activate(Message::Ai(
                        AiMessage::ToggleAiReasoning,
                    )),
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
                    crate::keynav::RowAction::activate(Message::Ai(
                        AiMessage::ToggleAiSaveHistory,
                    )),
                    8.0,
                    crate::widgets::toggle_row_desc(
                        t("ai_save_history"),
                        t("ai_save_history_desc"),
                        self.vaults.cur().ai.save_history,
                        Message::Ai(AiMessage::ToggleAiSaveHistory),
                    ),
                ),
            ];

            if current_info.kind == crate::ai::ProviderKind::Custom {
                let url_input: Element<'_, Message> = self.settings_nav_slot_labeled(
                    t("api_url"),
                    crate::keynav::RowAction::input(iced::widget::Id::new("set-ai-url")),
                    10.0,
                    text_input("https://api.example.com/v1/chat/completions", &self.vaults.cur().ai.api_url).size(crate::widgets::FIELD_TEXT_SIZE)
                        .id(iced::widget::Id::new("set-ai-url"))
                        .on_input(|v| Message::Ai(AiMessage::AiApiUrlChanged(v)))
                        .padding(10)
                        .width(300)
                        .style(crate::widgets::rounded_input_style)
                        .align_x(dir_align_x())
                        .boxed(),
                );
                provider_col = provider_col
                    .push(Space::new().height(12).boxed())
                    .push(panel_field(crate::i18n::t("api_url"), url_input));
            }

            // When a key is already stored, the input is cleared
            // for security but the placeholder communicates that
            // a key exists, typing replaces it on save.
            let key_placeholder = if self.vaults.cur().ai.api_key_set {
                t("ai_key_saved_placeholder")
            } else {
                "sk-..."
            };
            // Keyboard rows: Enter on the ringed row focuses the input
            // via its id; the reveal eye is the next arrow stop. The
            // field row is recorded before the widget is built (the
            // eye slot records during construction). Built here, after
            // the Custom API-URL row, so the rows record in visual
            // order.
            let key_row_idx = self
                .settings_nav_record_labeled(t("api_key"), crate::keynav::RowAction::input(
                    iced::widget::Id::new("set-ai-key"),
                ));
            let key_input: Element<'_, Message> = self.settings_nav_ring_at(
                key_row_idx,
                10.0,
                container(
                    crate::widgets::password_input_with_eye_nav(
                        key_placeholder,
                        &self.vaults.cur().ai.api_key,
                        |v| Message::Ai(AiMessage::AiApiKeyChanged(v.into())),
                        Some(Message::Ai(AiMessage::SaveAiApiKey)),
                        self.vaults.cur().revealed_secrets
                            .contains(&crate::state::SecretField::AiApiKey),
                        Message::Settings(SettingsMessage::ToggleSecretVisibility(
                            crate::state::SecretField::AiApiKey,
                        )),
                        10.0,
                        Some(iced::widget::Id::new("set-ai-key")),
                        |eye| self.settings_nav_slot(
                            crate::keynav::RowAction::activate(
                                Message::Settings(SettingsMessage::ToggleSecretVisibility(
                                    crate::state::SecretField::AiApiKey,
                                )),
                            ),
                            6.0,
                            eye,
                        ),
                    ),
                )
                .width(280)
                .boxed(),
            );
            let save_btn = self.settings_nav_slot(
                crate::keynav::RowAction::activate(Message::Ai(AiMessage::SaveAiApiKey)),
                6.0,
                styled_button(crate::i18n::t("save"), Message::Ai(AiMessage::SaveAiApiKey), OryxisColors::t().accent),
            );
            let key_status: Element<'_, Message> = if self.vaults.cur().ai.api_key_set {
                dir_row(vec![
                    iced_fonts::lucide::circle_check().size(13).color(OryxisColors::t().success).boxed(),
                    Space::new().width(6).boxed(),
                    text(t("api_key_saved")).size(12).color(OryxisColors::t().success).boxed(),
                ])
                .align_y(iced::Alignment::Center)
                .boxed()
            } else {
                dir_row(vec![
                    iced_fonts::lucide::circle_alert().size(13).color(OryxisColors::t().text_muted).boxed(),
                    Space::new().width(6).boxed(),
                    text(t("no_api_key")).size(12).color(OryxisColors::t().text_muted).boxed(),
                ])
                .align_y(iced::Alignment::Center)
                .boxed()
            };

            provider_col = provider_col
                .push(Space::new().height(12).boxed())
                .push(panel_field(
                    crate::i18n::t("api_key"),
                    dir_row(vec![key_input, Space::new().width(8).boxed(), save_btn])
                        .align_y(iced::Alignment::Center)
                        .boxed(),
                ))
                .push(Space::new().height(4).boxed())
                .push(key_status);

            content_col = content_col
                .push(Space::new().height(12).boxed())
                .push(panel_section(provider_col));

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
            let prompt_section = panel_section(column![
                panel_field(t("additional_system_prompt"), prompt_editor),
                Space::new().height(4),
                text(t("ai_system_prompt_desc"))
                    .size(11).color(OryxisColors::t().text_muted),
            ]);
            content_col = content_col
                .push(Space::new().height(12).boxed())
                .push(prompt_section);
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
}

/// A provider's logo on its chip: the brand mark where one is bundled
/// (in its brand colour, or the chip's text colour on the filled active
/// chip), a plug for your own endpoint, else a monogram of its initial.
fn provider_logo<'a>(info: &crate::ai::ProviderInfo, selected: bool) -> Element<'a, Message> {
    const SIDE: f32 = 14.0;
    let ink = chip_text_color(selected);
    if let Some((icon, color)) = crate::os_icon::ai_brand_icon(info.id, OryxisColors::t().text_primary) {
        return icon.view(SIDE, if selected { ink } else { color });
    }
    if info.kind == crate::ai::ProviderKind::Custom {
        return iced_fonts::lucide::plug().size(SIDE).color(ink).boxed();
    }
    let initial: String = info.display.chars().take(1).collect();
    container(text(initial).size(9).color(ink).font(iced::Font {
        weight: iced::font::Weight::Bold,
        ..iced::Font::DEFAULT
    }))
    .width(SIDE)
    .height(SIDE)
    .center_x(SIDE)
    .center_y(SIDE)
    .style(move |_| container::Style {
        border: Border { radius: Radius::from(SIDE / 2.0), color: ink, width: 1.0 },
        ..Default::default()
    })
    .boxed()
}
