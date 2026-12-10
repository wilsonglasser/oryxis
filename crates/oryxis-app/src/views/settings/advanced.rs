//! Settings -> Advanced section view: the debug-logging file toggle and
//! the environment report for GitHub issues.

use super::*;
use iced::widget::column;

impl Oryxis {
    pub(crate) fn view_settings_advanced(&self) -> Element<'_, Message> {
        // Keyboard rows are recorded in visual order.
        self.keynav_settings_reset();
        // ── Network: offline mode, then the download mirror ──
        let network_section = self.network_section();
        // ── H.264 for remote desktops (Linux / macOS) ──
        let h264_section = self.openh264_section();
        // ── The Entra app remote desktops sign in as ──
        let entra_section = self.rdp_entra_section();
        // ── Debug logging ──
        let log_path = crate::logging::log_path()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "-".to_string());
        // Under `--debug-log` the sink is pinned on for the whole run, so
        // the row reports the flag instead of the usual description and
        // the toggle answers with the same sentence (see the handler).
        let forced = crate::logging::is_forced();
        let debug_desc = if forced { "debug_logging_forced" } else { "debug_logging_desc" };
        let debug_col = column![
            self.nav_toggle_row(
                t("debug_logging"),
                self.device_prefs.debug_logging || forced,
                Message::Settings(SettingsMessage::SettingToggleDebugLogging),
            ),
            Space::new().height(4),
            text(t(debug_desc)).size(11).color(OryxisColors::t().text_muted),
            Space::new().height(12),
            settings_row(t("debug_log_file"), log_path),
            Space::new().height(8),
            dir_row(vec![
                self.settings_nav_slot(
                    crate::keynav::RowAction::activate(Message::Settings(SettingsMessage::RevealDebugLog)),
                    6.0,
                    styled_button(
                        crate::i18n::open_in_file_manager_label(),
                        Message::Settings(SettingsMessage::RevealDebugLog),
                        OryxisColors::t().bg_selected,
                    ),
                ),
                Space::new().width(10).boxed(),
                self.settings_nav_slot(
                    crate::keynav::RowAction::activate(Message::Settings(SettingsMessage::ClearDebugLog)),
                    6.0,
                    styled_button(
                        t("debug_log_clear"),
                        Message::Settings(SettingsMessage::ClearDebugLog),
                        OryxisColors::t().bg_selected,
                    ),
                ),
            ]),
            // ── Performance HUD ──
            Space::new().height(16),
            self.nav_toggle_row(
                t("perf_overlay"),
                self.device_prefs.perf_overlay,
                Message::Settings(SettingsMessage::SettingTogglePerfOverlay),
            ),
            Space::new().height(4),
            text(t("perf_overlay_desc")).size(11).color(OryxisColors::t().text_muted),
        ];

        // ── Environment information ──
        // The report is rendered verbatim so the user sees exactly what
        // the Copy button puts on the clipboard, nothing hidden.
        let env_report = crate::logging::environment_report(self.renderer_active.as_ref());
        let report_block = container(
            text(env_report.clone())
                .size(11)
                .font(iced::Font::MONOSPACE)
                .color(OryxisColors::t().text_secondary),
        )
        .padding(12)
        .width(Length::Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(OryxisColors::t().bg_selected)),
            border: Border { radius: Radius::from(6.0), ..Default::default() },
            ..Default::default()
        });
        // Key-derivation parameters (E1). Read-only: shows the vault's
        // tuned Argon2id profile, or that it uses the crate defaults.
        let kdf_line = match self.vaults.cur().store.as_ref().and_then(|v| v.kdf_params()) {
            Some(p) => t("kdf_params_label")
                .replacen("{mib}", &(p.m_kib / 1024).to_string(), 1)
                .replacen("{t}", &p.t.to_string(), 1),
            None => t("kdf_params_default").to_string(),
        };
        // Debug logging, the performance HUD and the environment
        // report are one diagnostics theme, so they share a card.
        let diagnostics_section = panel_section(debug_col.push(Space::new().height(16).boxed()).push(column![
            text(t("env_info")).size(13).color(OryxisColors::t().text_primary),
            Space::new().height(4),
            text(t("env_info_desc")).size(11).color(OryxisColors::t().text_muted),
            Space::new().height(10),
            text(kdf_line).size(11).color(OryxisColors::t().text_secondary),
            Space::new().height(10),
            report_block,
            Space::new().height(10),
            self.settings_nav_slot_labeled(
                t("copy_env_info"),
                crate::keynav::RowAction::activate(Message::CopyToClipboard(
                    env_report.clone(),
                )),
                6.0,
                styled_button(
                    t("copy_env_info"),
                    Message::CopyToClipboard(env_report),
                    OryxisColors::t().accent,
                ),
            ),
        ].boxed()));

        scrollable(
            container(
                {
                    let mut sections = column![network_section, Space::new().height(12)];
                    // Present or not by PLATFORM only, so the column keeps
                    // its shape for the life of the process.
                    if let Some(h264) = h264_section {
                        sections = sections.push(h264).push(Space::new().height(12).boxed());
                    }
                    sections = sections.push(entra_section).push(Space::new().height(12).boxed());
                    sections.push(diagnostics_section).push(Space::new().height(24).boxed())
                }
                .width(Length::Fill)
                .align_x(dir_align_x()),
            )
            .padding(Padding { top: 24.0, right: 24.0, bottom: 24.0, left: 24.0 }),
        )
        // Stable id so the keyboard router can keep the selected row
        // in view.
        .id(iced::widget::Id::new("settings-advanced-scroll"))
        .on_scroll(|s| Message::Settings(SettingsMessage::SectionScrolled(s.viewport.relative_offset().y)))
        .height(Length::Fill)
        .boxed()
    }

    /// Cisco's OpenH264 (H.264 in the embedded remote desktop): the
    /// switch, the notice Cisco's terms ask for, its license, and where
    /// the download stands. Not built on Windows, which decodes H.264
    /// with Media Foundation.
    fn openh264_section(&self) -> Option<Element<'_, Message>> {
        if !crate::openh264::supported() {
            return None;
        }
        let c = OryxisColors::t();
        let status: Element<'_, Message> = match &self.openh264_status {
            crate::state::OpenH264Status::Downloading => text(t("openh264_downloading")).size(11).color(c.text_secondary).boxed(),
            crate::state::OpenH264Status::Offline => text(t("openh264_offline")).size(11).color(c.text_secondary).boxed(),
            crate::state::OpenH264Status::Failed(error) => {
                text(format!("{}: {error}", t("openh264_failed"))).size(11).color(c.error).boxed()
            }
            crate::state::OpenH264Status::Idle if self.device_prefs.openh264_enabled && crate::openh264::is_downloaded() => {
                text(t("openh264_ready")).size(11).color(c.text_secondary).boxed()
            }
            crate::state::OpenH264Status::Idle => Space::new().height(0).boxed(),
        };
        let license = Message::OpenUrl(crate::openh264::LICENSE_URL.to_string());
        Some(panel_section(column![
            self.nav_toggle_row(
                t("openh264"),
                self.device_prefs.openh264_enabled,
                Message::Settings(SettingsMessage::SettingToggleOpenH264),
            ),
            Space::new().height(4),
            text(t("openh264_desc")).size(11).color(c.text_muted),
            Space::new().height(4),
            text("OpenH264 Video Codec provided by Cisco Systems, Inc.").size(11).color(c.text_muted),
            Space::new().height(8),
            self.settings_nav_slot(
                crate::keynav::RowAction::activate(license.clone()),
                8.0,
                crate::widgets::settings_row_link(
                    t("openh264_license"),
                    "openh264.org".into(),
                    crate::openh264::LICENSE_URL.into(),
                ),
            ),
            Space::new().height(6),
            status,
        ]))
    }

    /// The Microsoft Entra ID app a remote desktop's Entra login signs in
    /// as: Oryxis's own unless an organization names its own registration
    /// (and, for an app of one tenant, that tenant). Saved by Save or
    /// Enter, checked for its shape first.
    fn rdp_entra_section(&self) -> Element<'_, Message> {
        let c = OryxisColors::t();
        let prefs = &self.vaults.cur().prefs;
        let title = t("rdp_entra_app");
        let client = self.rdp_entra_field(
            Some(title),
            "set-rdp-entra-client",
            t("rdp_entra_client_placeholder"),
            &prefs.rdp_entra_form.0,
            |v| Message::Settings(SettingsMessage::RdpEntraClientIdEdited(v)),
        );
        let tenant = self.rdp_entra_field(
            None,
            "set-rdp-entra-tenant",
            t("rdp_entra_tenant_placeholder"),
            &prefs.rdp_entra_form.1,
            |v| Message::Settings(SettingsMessage::RdpEntraTenantEdited(v)),
        );
        let save = self.settings_nav_slot(
            crate::keynav::RowAction::activate(Message::Settings(SettingsMessage::RdpEntraAppSaved)),
            6.0,
            styled_button(t("save"), Message::Settings(SettingsMessage::RdpEntraAppSaved), c.accent),
        );
        // Always pushed: the shape stays when the error comes and goes.
        let error: Element<'_, Message> = if prefs.rdp_entra_form_error {
            text(t("rdp_entra_app_invalid")).size(11).color(c.error).boxed()
        } else {
            Space::new().height(0).boxed()
        };
        panel_section(column![
            crate::widgets::setting_label(title, 13.0, c.text_primary),
            Space::new().height(4),
            text(t("rdp_entra_app_desc")).size(11).color(c.text_muted),
            Space::new().height(10),
            client,
            Space::new().height(8),
            tenant,
            Space::new().height(8),
            save,
            Space::new().height(6),
            error,
        ])
    }

    /// One field of the Entra app card: recorded as a keyboard row (the
    /// first under the card's searchable label), Enter saves.
    fn rdp_entra_field<'a>(
        &'a self,
        label: Option<&str>,
        id: &'static str,
        placeholder: &'a str,
        value: &'a str,
        on_input: fn(String) -> Message,
    ) -> Element<'a, Message> {
        let action = crate::keynav::RowAction::input(iced::widget::Id::new(id));
        let idx = match label {
            Some(label) => self.settings_nav_record_labeled(label, action),
            None => self.settings_nav_record(action),
        };
        self.settings_nav_ring_at(
            idx,
            10.0,
            text_input(placeholder, value)
                .id(iced::widget::Id::new(id))
                .on_input(on_input)
                .on_submit(Message::Settings(SettingsMessage::RdpEntraAppSaved))
                .padding(10)
                .width(360)
                .style(crate::widgets::rounded_input_style)
                .boxed(),
        )
    }

    /// One card for what the app fetches on its own: the offline switch
    /// first, then the download mirror it supersedes. While the switch
    /// is on the mirror rows are not built at all (a picker that could
    /// still be changed, and a Test that would only ever answer
    /// "offline", would be two controls pretending to do something) and
    /// one line says why.
    fn network_section(&self) -> Element<'_, Message> {
        let mut rows = column![
            self.nav_toggle_row(
                t("offline_mode"),
                self.device_prefs.offline_mode,
                Message::Settings(SettingsMessage::SettingToggleOfflineMode),
            ),
            Space::new().height(4),
            text(t("offline_mode_desc")).size(11).color(OryxisColors::t().text_muted),
            Space::new().height(16),
        ];
        if self.device_prefs.offline_mode {
            rows = rows.push(
                text(t("offline_mode_mirror_superseded"))
                    .size(11)
                    .color(OryxisColors::t().text_secondary).boxed(),
            );
        } else {
            rows = rows.push(self.download_mirror_rows());
        }
        panel_section(rows)
    }

    /// The download-mirror rows: picker (Auto / GitHub / Project /
    /// Custom), and while Custom is selected a URL field plus a Test
    /// button running the reachability probe. Content integrity never
    /// depends on the mirror (sha256/Ed25519 gates), so the URL is
    /// user-configurable without a trust prompt.
    fn download_mirror_rows(&self) -> Element<'_, Message> {
        let ui = &self.download_mirror;

        // `custom_pending` is the only case the choice can't answer:
        // the picker sits on Custom while the URL is still being typed
        // and nothing has been persisted yet.
        let selected_token = if ui.custom_pending {
            "custom"
        } else {
            ui.choice.token()
        };
        let display = |token: &String| {
            t(match token.as_str() {
                "github" => "download_mirror_github",
                "project" => "download_mirror_project",
                "custom" => "download_mirror_custom",
                _ => "download_mirror_auto",
            })
            .to_string()
        };
        let picker = self.nav_pick_row(
            t("download_mirror"),
            vec![
                "auto".into(),
                "github".into(),
                "project".into(),
                "custom".into(),
            ],
            selected_token.to_string(),
            display,
            220.0,
            |v| Message::Settings(SettingsMessage::DownloadMirrorPicked(v)),
        );

        let mut rows = column![
            picker,
            Space::new().height(4),
            text(t("download_mirror_desc")).size(11).color(OryxisColors::t().text_muted),
        ];

        // Test is offered by every mirror-first mode, since both have
        // an endpoint of their own to reach (`net_mirror::probe_target`
        // resolves which). Auto and GitHub-only dial GitHub first and
        // have nothing mirror-shaped to probe.
        let testable = matches!(selected_token, "custom" | "project");
        if testable {
            // Built where it is DRAWN, not hoisted: `settings_nav_slot`
            // records the keyboard row as a side effect of building, and
            // the ring walks in record order. Constructed before the URL
            // field, Test claimed the first slot while sitting last in
            // the row, so Tab went Test -> URL -> Save.
            let make_test_btn = |app: &Self| -> Element<'_, Message> {
                if ui.testing {
                    styled_button_opt(t("download_mirror_test_running"), None, OryxisColors::t().bg_selected)
                } else {
                    app.settings_nav_slot(
                        crate::keynav::RowAction::activate(Message::Settings(SettingsMessage::DownloadMirrorTest)),
                        6.0,
                        styled_button(
                            t("download_mirror_test"),
                            Message::Settings(SettingsMessage::DownloadMirrorTest),
                            OryxisColors::t().bg_selected,
                        ),
                    )
                }
            };
            if selected_token == "custom" {
                // Keyboard rows: the URL field (Enter commits), then
                // Save, then Test.
                let url_idx = self.settings_nav_record(crate::keynav::RowAction::input(
                    iced::widget::Id::new("set-download-mirror-url"),
                ));
                let url_field = self.settings_nav_ring_at(
                    url_idx,
                    10.0,
                    text_input(t("download_mirror_url_placeholder"), &ui.url_input)
                        .id(iced::widget::Id::new("set-download-mirror-url"))
                        .on_input(|v| Message::Settings(SettingsMessage::DownloadMirrorUrlEdited(v)))
                        .on_submit(Message::Settings(SettingsMessage::DownloadMirrorUrlCommitted))
                        .padding(10)
                        .width(360)
                        .style(crate::widgets::rounded_input_style)
                        .boxed(),
                );
                let save_btn = self.settings_nav_slot(
                    crate::keynav::RowAction::activate(Message::Settings(SettingsMessage::DownloadMirrorUrlCommitted)),
                    6.0,
                    styled_button(
                        t("save"),
                        Message::Settings(SettingsMessage::DownloadMirrorUrlCommitted),
                        OryxisColors::t().accent,
                    ),
                );
                let test_btn = make_test_btn(self);
                rows = rows
                    .push(Space::new().height(10).boxed())
                    .push(
                        dir_row(vec![
                            url_field,
                            Space::new().width(8).boxed(),
                            save_btn,
                            Space::new().width(8).boxed(),
                            test_btn,
                        ])
                        .align_y(iced::Alignment::Center).boxed(),
                    );
                if ui.url_error {
                    rows = rows.push(Space::new().height(6).boxed()).push(
                        text(t("download_mirror_https_required"))
                            .size(11)
                            .color(OryxisColors::t().error).boxed(),
                    );
                }
            } else {
                // The project mirror has no address to type: the host
                // is the app's own, so Test is the whole control.
                rows = rows
                    .push(Space::new().height(10).boxed())
                    .push(dir_row(vec![make_test_btn(self)]).align_y(iced::Alignment::Center).boxed());
            }
            match &ui.test_result {
                Some(Ok(ms)) => {
                    rows = rows.push(Space::new().height(6).boxed()).push(
                        text(format!("{} ({ms} ms)", t("download_mirror_test_ok")))
                            .size(11)
                            .color(OryxisColors::t().success).boxed(),
                    );
                }
                Some(Err(cause)) => {
                    rows = rows.push(Space::new().height(6).boxed()).push(
                        text(format!("{}: {cause}", t("download_mirror_test_fail")))
                            .size(11)
                            .color(OryxisColors::t().error).boxed(),
                    );
                }
                None => {}
            }
        }

        rows.boxed()
    }
}
