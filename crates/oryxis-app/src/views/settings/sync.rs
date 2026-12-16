//! Settings -> Sync section view. Split out of views/settings/mod.rs.

use super::*;
use iced::widget::column;

impl Oryxis {
    /// Placeholder for the shared sync passphrase field. First-time
    /// setup asks what the field is ("shared secret for this sync
    /// group"); edit mode (the user just clicked the masked "saved"
    /// box, so they know a passphrase exists) asks for the replacement
    /// ("enter new passphrase"), the standard change-password wording.
    fn sync_passphrase_placeholder(&self) -> &'static str {
        if self.vaults.cur().sync.passphrase_known {
            crate::i18n::t("sync_passphrase_new_placeholder")
        } else {
            crate::i18n::t("sftp_sync_passphrase_placeholder")
        }
    }

    /// The live passphrase-match hint, shown only while the user is
    /// editing the shared group passphrase and a stored one exists:
    /// green when the typed value matches (re-entering the saved key
    /// keeps the group working), warning when it differs. The
    /// comparison itself lives in `set_sync_passphrase`; this only
    /// renders its outcome.
    fn sync_passphrase_hint(&self) -> Option<Element<'_, Message>> {
        match self.vaults.cur().sync.passphrase_matches {
            Some(true) => Some(
                text(crate::i18n::t("sync_passphrase_match_hint"))
                    .size(11)
                    .color(OryxisColors::t().success)
                    .boxed(),
            ),
            Some(false) => Some(
                text(crate::i18n::t("sync_passphrase_mismatch_hint"))
                    .size(11)
                    .color(OryxisColors::t().warning)
                    .boxed(),
            ),
            None => None,
        }
    }

    /// Recovery hint under a round that failed with a passphrase
    /// mismatch ("Decryption failed (wrong key?)"): the stored key no
    /// longer opens the remote snapshot, and the only way forward is
    /// to discard that snapshot and rebuild it with the passphrase
    /// typed now. Matched on the error text because the failure
    /// arrives as an engine `String`; "Decryption failed" is stable
    /// (pinned by the vault tests).
    pub(super) fn sync_passphrase_recovery_hint(
        &self,
        status: &Result<String, String>,
    ) -> Option<Element<'_, Message>> {
        let Err(e) = status else {
            return None;
        };
        if !e.contains("Decryption failed") {
            return None;
        }
        Some(
            text(crate::i18n::t("sync_passphrase_forgot_hint"))
                .size(11)
                .color(OryxisColors::t().text_muted)
                .boxed(),
        )
    }

    /// The shared group-passphrase field block for a snapshot-transport
    /// card. With a stored passphrase the field is READ-ONLY: a plain
    /// masked box with the same geometry as the real input (radius, 1px
    /// border, 10px padding) so the row keeps its shape when it flips to
    /// edit mode, because free typing is what let a mistyped re-entry
    /// swap the group key under the existing snapshot ("Decryption
    /// failed (wrong key?)" on the next round). The box is still a
    /// button: hover border + pointer cursor carry the clickability, and
    /// clicking opens the input, already focused, with the live match
    /// hint; clearing the field abandons the edit (there is no separate
    /// cancel button). The input is also the plain first-time form when
    /// no passphrase is stored yet. The keynav slot covers the whole
    /// read-only row (activate = change); in edit mode the field and its
    /// reveal eye are the stops.
    pub(super) fn sync_passphrase_block(
        &self,
        id: &'static str,
        width: Length,
    ) -> Element<'_, Message> {
        if self.vaults.cur().sync.passphrase_known && !self.vaults.cur().sync.passphrase_editing {
            let change = Message::Sync(SyncMessage::PassphraseChangeRequested(id));
            // The display IS the button: no pencil, no tooltip, so it
            // reads exactly like the other fields on the card: a masked
            // value that happens to be clickable. Hover/press are carried
            // by the border and a whisper of background, per the button
            // feedback convention.
            let display = button(
                container(
                    text("\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}")
                        .color(OryxisColors::t().text_muted),
                )
                .width(Length::Fill)
                .padding(10)
                .align_x(dir_align_x()),
            )
            .on_press(change.clone())
            .width(width)
            .padding(0)
            .style(|_t, status| {
                let c = OryxisColors::t();
                let border = match status {
                    BtnStatus::Hovered => c.accent_hover,
                    BtnStatus::Pressed => c.accent,
                    _ => c.border,
                };
                let bg = match status {
                    BtnStatus::Hovered => Color { a: 0.06, ..c.bg_surface },
                    BtnStatus::Pressed => Color { a: 0.10, ..c.bg_surface },
                    _ => c.bg_surface,
                };
                button::Style {
                    background: Some(Background::Color(bg)),
                    text_color: c.text_muted,
                    border: Border {
                        radius: Radius::from(crate::widgets::INPUT_RADIUS),
                        width: 1.0,
                        color: border,
                    },
                    ..Default::default()
                }
            });
            self.settings_nav_slot_labeled(
                t("sftp_sync_passphrase"),
                crate::keynav::RowAction::activate(change),
                8.0,
                display.boxed(),
            )
        } else {
            // Editable: the input with the live match hint below it.
            // Clearing the field keeps the edit open (the cursor is
            // still in it); a click outside the field abandons it, so
            // there is no separate cancel button. The same form serves
            // first-time setup. The bounds reporter feeds the blur
            // probe (`PassphraseBlurCheck`) with the field's position.
            //
            // The reveal eye is the only way to read back what the field
            // holds: the mask hides a stray character (a trailing space
            // a paste brought along, an IME artifact) well enough to make
            // a correct passphrase look wrong, and the match hint below
            // can only say THAT it differs, not where. The eye shows the
            // TYPED buffer only (never the stored value) and lives just
            // as long as the edit. It is a nav stop, so the field's row
            // is recorded before the widget is built, like the AI key
            // field; the input fills its parent, so the card's requested
            // width moves to the wrapper.
            let row_idx = self.settings_nav_record_labeled(
                t("sftp_sync_passphrase"),
                crate::keynav::RowAction::input(iced::widget::Id::new(id)),
            );
            let field = self.settings_nav_ring_at(
                row_idx,
                crate::widgets::INPUT_RADIUS,
                crate::widgets::bounds_reporter(
                    container(crate::widgets::password_input_with_eye_nav(
                        self.sync_passphrase_placeholder(),
                        self.vaults.cur().sync.passphrase_input.as_str(),
                        |v| Message::Sync(SyncMessage::PassphraseChanged(v.into())),
                        None,
                        self.vaults.cur().revealed_secrets
                            .contains(&crate::state::SecretField::SyncPassphrase),
                        Message::Settings(SettingsMessage::ToggleSecretVisibility(
                            crate::state::SecretField::SyncPassphrase,
                        )),
                        10.0,
                        Some(iced::widget::Id::new(id)),
                        |eye| {
                            self.settings_nav_slot(
                                crate::keynav::RowAction::activate(Message::Settings(
                                    SettingsMessage::ToggleSecretVisibility(
                                        crate::state::SecretField::SyncPassphrase,
                                    ),
                                )),
                                6.0,
                                eye,
                            )
                        },
                    ))
                    .width(width).boxed(),
                    self.vaults.cur().sync.passphrase_field_bounds.clone(),
                ),
            );
            let mut col = column![field];
            if let Some(hint) = self.sync_passphrase_hint() {
                col = col.push(Space::new().height(6).boxed()).push(hint);
            }
            col.boxed()
        }
    }

    /// Engine-state card at the top of the section. Keyboard slots
    /// record during construction, so `view_settings_sync` must call
    /// the per-card builders in on-screen order.
    fn sync_engine_state_card(&self, is_p2p: bool) -> Element<'_, Message> {
        // Enable/disable lives on the Plugins screen now.
        // Live engine state indicator, sits right under the
        // enable toggle so the user sees whether the QUIC /
        // mDNS background tasks are actually up. No snapshot
        // transport runs a background engine, so reporting
        // "Engine stopped" there would read as broken; show a
        // transport-appropriate label instead.
        let engine_state = if !is_p2p {
            let (label, color) = if self.vaults.cur().sync.enabled {
                (
                    crate::i18n::t(if self.vaults.cur().sync.transport == "sftp" {
                        "sftp_sync_active_label"
                    } else {
                        "snapshot_sync_active_label"
                    }),
                    OryxisColors::t().success,
                )
            } else {
                (
                    crate::i18n::t("sync_engine_stopped_label"),
                    OryxisColors::t().text_muted,
                )
            };
            text(label).size(11).color(color)
        } else if self.vaults.cur().sync.engine_running {
            text(crate::i18n::t("sync_engine_running_label"))
                .size(11)
                .color(OryxisColors::t().success)
        } else {
            text(crate::i18n::t("sync_engine_stopped_label"))
                .size(11)
                .color(OryxisColors::t().text_muted)
        };

        // Master enable panel sits at the top, same shape as
        // the Enable SFTP / Enable AI panels: a single toggle
        // (with the engine state hint right under it). When
        // the master toggle is off, every other Sync panel
        // is hidden below so the surface collapses to just
        // the on/off knob.
        let enable_section: iced::widget::Column<iced::Element<'_, Message>> = column![
            engine_state,
        ];

        panel_section(enable_section)
    }

    /// SFTP snapshot-transport config block: host, remote path,
    /// passphrase, and the group/known-host notes. Joins the
    /// Transport card right below the method picker.
    pub(super) fn sync_snapshot_card(&self) -> iced::widget::Column<iced::Element<'_, Message>> {
        // Host field opens the same rich "Select a host" modal as
        // the SFTP file browser (OS badge + label + address +
        // search), not a flat dropdown. The trigger shows the
        // current selection or a placeholder.
        let selected_conn = self
            .vaults.cur().sync.sftp.host_id
            .and_then(|id| self.vaults.cur().connections.iter().find(|c| c.id == id));
        let host_trigger_inner: Element<'_, Message> = if let Some(c) = selected_conn {
            dir_row(vec![
                host_badge(c, &self.vaults.cur().prefs.default_host_icon, 22.0),
                Space::new().width(10).boxed(),
                text(c.label.clone())
                    .size(13)
                    .color(OryxisColors::t().text_primary)
                    .boxed(),
                Space::new().width(Length::Fill).boxed(),
                text("\u{25BE}").size(12).color(OryxisColors::t().text_muted).boxed(),
            ])
            .align_y(iced::Alignment::Center)
            .boxed()
        } else {
            dir_row(vec![
                text(crate::i18n::t("select_a_host"))
                    .size(13)
                    .color(OryxisColors::t().text_muted)
                    .boxed(),
                Space::new().width(Length::Fill).boxed(),
                text("\u{25BE}").size(12).color(OryxisColors::t().text_muted).boxed(),
            ])
            .align_y(iced::Alignment::Center)
            .boxed()
        };
        let host_pick = self.settings_nav_slot_labeled(
            t("sftp_sync_host"),
            crate::keynav::RowAction::activate(Message::Sync(SyncMessage::SftpHostPickerOpen)),
            8.0,
            button(host_trigger_inner)
                .on_press(Message::Sync(SyncMessage::SftpHostPickerOpen))
                .padding(10)
                .width(300)
                .style(|_, status| {
                    let c = OryxisColors::t();
                    let border = match status {
                        BtnStatus::Hovered => c.accent_hover,
                        _ => c.border,
                    };
                    button::Style {
                        background: Some(Background::Color(c.bg_surface)),
                        text_color: c.text_primary,
                        border: Border {
                            radius: Radius::from(8.0),
                            width: 1.0,
                            color: border,
                        },
                        ..Default::default()
                    }
                })
                .boxed(),
        );
        let path_input = self.settings_nav_slot_labeled(
            t("sftp_sync_path"),
            crate::keynav::RowAction::input(iced::widget::Id::new("set-sync-sftp-path")),
            10.0,
            text_input(
                "/home/user/oryxis-sync/",
                &self.vaults.cur().sync.sftp.remote_path,
            ).size(crate::widgets::FIELD_TEXT_SIZE)
            .id(iced::widget::Id::new("set-sync-sftp-path"))
            .on_input(|v| Message::Sync(SyncMessage::SftpPathChanged(v)))
            .padding(10)
            .width(300)
            .style(crate::widgets::rounded_input_style)
            .align_x(dir_align_x())
            .boxed(),
        );
        let mut sftp_section_col = column![
            text(crate::i18n::t("sftp_sync_title"))
                .size(13)
                .color(OryxisColors::t().text_primary),
            Space::new().height(8),
            panel_field(crate::i18n::t("sftp_sync_host"), host_pick),
            Space::new().height(8),
            panel_field(crate::i18n::t("sftp_sync_path"), path_input),
            Space::new().height(8),
            panel_field(
                crate::i18n::t("sftp_sync_passphrase"),
                self.sync_passphrase_block("set-sync-sftp-passphrase", Length::Fixed(300.0)),
            ),
        ];
        // (The round status lives under the Sync Now button in the
        // options panel above, not here, so feedback sits next to
        // the control that triggers it.)
        sftp_section_col = sftp_section_col
            .push(Space::new().height(12).boxed())
            .push(
                text(crate::i18n::t("sftp_sync_note_group"))
                    .size(11)
                    .color(OryxisColors::t().text_muted).boxed(),
            )
            .push(Space::new().height(4).boxed())
            .push(
                text(crate::i18n::t("sftp_sync_note_bridge"))
                    .size(11)
                    .color(OryxisColors::t().text_muted).boxed(),
            )
            .push(Space::new().height(4).boxed())
            .push(
                text(crate::i18n::t("sftp_sync_note_hostkey"))
                    .size(11)
                    .color(OryxisColors::t().text_muted).boxed(),
            );
        sftp_section_col
    }

    /// The transports, as the cards group them: (group label key,
    /// [(token, name key, one-line key, mark)]).
    ///
    /// A TABLE and not a chain of `if`s, because the chain is what let
    /// the folder and Git transports ship with the P2P surface still
    /// attached: every place that had to name a transport named it by
    /// exclusion instead. Adding one here is a single row.
    const TRANSPORT_GROUPS: &'static [(&'static str, &'static [TransportCard])] = &[
        (
            "sync_transport_group_cloud",
            &[
                ("dropbox", "sync_transport_dropbox", "sync_transport_sub_app_folder", Mark::Brand("dropbox")),
                ("onedrive", "sync_transport_onedrive", "sync_transport_sub_app_folder", Mark::Glyph(Glyph::Cloud)),
                ("github", "sync_transport_github", "sync_transport_sub_github", Mark::Brand("github")),
            ],
        ),
        (
            "sync_transport_group_server",
            &[
                ("sftp", "sync_transport_sftp", "sync_transport_sub_sftp", Mark::Glyph(Glyph::Server)),
                ("git", "sync_transport_git", "sync_transport_sub_git", Mark::Brand("git")),
                ("webdav", "sync_transport_webdav", "sync_transport_sub_webdav", Mark::Glyph(Glyph::Globe)),
            ],
        ),
        (
            "sync_transport_group_local",
            &[
                ("p2p", "sync_transport_p2p", "sync_transport_sub_p2p", Mark::Glyph(Glyph::Network)),
                ("folder", "sync_transport_folder", "sync_transport_sub_folder", Mark::Glyph(Glyph::Folder)),
            ],
        ),
    ];

    /// Cards per row. CHOSEN: the largest group's size, so a group is one
    /// row and every card has the same width.
    const TRANSPORT_COLUMNS: usize = 3;

    /// One transport's card: its mark, name and one line, the chosen one
    /// outlined in the accent. A Settings row of its own (Enter picks).
    fn transport_tile<'a>(&self, card: &'a TransportCard, chosen: bool) -> Element<'a, Message> {
        let c = OryxisColors::t();
        let (token, name_key, line_key, mark) = *card;
        let glyph = match mark {
            Mark::Brand(id) => match crate::os_icon::service_icon(id, c.text_primary) {
                Some((icon, color)) => icon.view(18.0, color),
                None => iced_fonts::lucide::cloud().size(18).color(c.text_primary).boxed(),
            },
            Mark::Glyph(glyph) => glyph.text().size(18).color(c.text_primary).boxed(),
        };
        let chip = c.bg_selected;
        let chip = container(glyph)
            .width(36)
            .height(36)
            .center_x(36)
            .center_y(36)
            .style(move |_: &iced::Theme| container::Style {
                background: Some(Background::Color(chip)),
                border: Border { radius: Radius::from(8.0), ..Default::default() },
                ..Default::default()
            });
        let words = column![
            text(t(name_key)).size(13).color(c.text_primary),
            Space::new().height(2),
            text(t(line_key)).size(11).color(c.text_muted),
        ]
        .width(Length::Fill)
        .align_x(dir_align_x());
        let mut parts = vec![chip.boxed(), Space::new().width(10).boxed(), words.boxed()];
        if chosen {
            parts.push(iced_fonts::lucide::circle_check().size(16).color(c.accent).boxed());
        }
        let body = dir_row(parts).align_y(iced::Alignment::Center);
        let msg = Message::Sync(SyncMessage::TransportChanged(token.to_string()));
        let tile = button(body)
            .on_press(msg.clone())
            .padding(10)
            .width(Length::Fill)
            .style(move |_: &iced::Theme, status: BtnStatus| {
                let c = OryxisColors::t();
                let tint = |t: f32| crate::theme::mix(c.bg_selected, c.accent, t);
                let background = match (chosen, status) {
                    (true, BtnStatus::Pressed) => tint(0.26),
                    (true, BtnStatus::Hovered) => tint(0.18),
                    (true, _) => tint(0.10),
                    (false, BtnStatus::Pressed) => tint(0.12),
                    (false, BtnStatus::Hovered) => c.bg_selected,
                    (false, _) => c.bg_surface,
                };
                button::Style {
                    background: Some(Background::Color(background)),
                    text_color: c.text_primary,
                    border: Border {
                        radius: Radius::from(8.0),
                        color: if chosen { c.accent } else { c.border },
                        width: if chosen { 2.0 } else { 1.0 },
                    },
                    ..Default::default()
                }
            });
        self.settings_nav_slot_labeled(t(name_key), crate::keynav::RowAction::activate(msg), 8.0, tile.boxed())
    }

    /// The transport the cards show as chosen: the vault's, or P2P for a
    /// token this build does not know (a settings row from a newer build).
    pub(super) fn shown_transport(&self) -> &str {
        let current = self.vaults.cur().sync.transport.as_str();
        let known = Self::TRANSPORT_GROUPS.iter().any(|(_, cards)| cards.iter().any(|card| card.0 == current));
        if known { current } else { "p2p" }
    }

    /// The transports as cards in their groups, `chosen` outlined. With
    /// `hints` each group carries a line on when it fits (the setup
    /// assistant's method step).
    pub(super) fn transport_grid(&self, chosen: &str, hints: bool) -> iced::widget::Column<iced::Element<'_, Message>> {
        let c = OryxisColors::t();
        let mut transport_col = iced::widget::Column::<iced::Element<'_, _>>::new();
        for (i, (group_key, cards)) in Self::TRANSPORT_GROUPS.iter().enumerate() {
            if i > 0 {
                transport_col = transport_col.push(Space::new().height(12).boxed());
            }
            let mut row: Vec<Element<'_, Message>> = Vec::new();
            for slot in 0..Self::TRANSPORT_COLUMNS {
                if slot > 0 {
                    row.push(Space::new().width(8).boxed());
                }
                row.push(match cards.get(slot) {
                    Some(card) => container(self.transport_tile(card, card.0 == chosen)).width(Length::FillPortion(1)).boxed(),
                    None => Space::new().width(Length::FillPortion(1)).boxed(),
                });
            }
            transport_col = transport_col.push(text(t(group_key)).size(11).color(c.text_secondary).boxed());
            if hints {
                let hint = match *group_key {
                    "sync_transport_group_cloud" => "sync_setup_hint_cloud",
                    "sync_transport_group_server" => "sync_setup_hint_server",
                    _ => "sync_setup_hint_local",
                };
                transport_col = transport_col.push(text(t(hint)).size(11).color(c.text_muted).boxed());
            }
            transport_col = transport_col.push(Space::new().height(6).boxed()).push(dir_row(row).boxed());
        }
        transport_col
    }

    /// Transport card: the transports as cards in their groups plus,
    /// under them, the selected transport's config block.
    fn sync_transport_card(&self, is_sftp: bool) -> Element<'_, Message> {
        let mut transport_col = self.transport_grid(self.shown_transport(), false);
        // The selected transport's config joins the Transport card so
        // the picker and its settings read as one theme; built here so
        // the keyboard rows record before Options renders.
        let config: Option<Element<'_, Message>> = match self.vaults.cur().sync.transport.as_str() {
            _ if is_sftp => Some(self.sync_snapshot_card().boxed()),
            "folder" => Some(self.sync_folder_card()),
            "git" => Some(self.sync_git_card()),
            "webdav" => Some(self.sync_webdav_card()),
            other => oryxis_sync::cloud::Provider::from_token(other).map(|p| self.sync_cloud_card(p)),
        };
        if let Some(config) = config {
            // A rule between the choice and the chosen one's settings.
            let rule = container(Space::new().height(1)).width(Length::Fill).style(|_: &iced::Theme| container::Style {
                background: Some(Background::Color(OryxisColors::t().border)),
                ..Default::default()
            });
            transport_col = transport_col
                .push(Space::new().height(16).boxed())
                .push(rule.boxed())
                .push(Space::new().height(14).boxed())
                .push(config);
        }
        panel_section(transport_col)
    }

    /// One labelled, keynav-recorded text input for the WebDAV card.
    ///
    /// A method and not a closure because the row borrows `self` for
    /// the keynav ring AND the field value, and closure lifetime
    /// elision cannot express that the two live as long as the element.
    fn webdav_field<'a>(
        &'a self,
        label: &'static str,
        id: &'static str,
        value: &'a str,
        secure: bool,
        to_msg: fn(String) -> Message,
    ) -> Element<'a, Message> {
        self.settings_nav_slot_labeled(
            t(label),
            crate::keynav::RowAction::input(iced::widget::Id::new(id)),
            crate::widgets::INPUT_RADIUS,
            text_input(t(label), value).size(crate::widgets::FIELD_TEXT_SIZE)
                .id(iced::widget::Id::new(id))
                .on_input(to_msg)
                .secure(secure)
                .padding(10)
                .width(Length::Fill)
                .style(crate::widgets::rounded_input_style)
                .align_x(dir_align_x())
                .boxed(),
        )
    }

    /// WebDAV-transport config: the collection URL, the account, and
    /// the group passphrase.
    ///
    /// Three fields and no OAuth, which is the reason this transport
    /// exists in the first place. The password field is the account's
    /// credential on that server (an app password on Nextcloud), a
    /// different secret from the passphrase under it, and the labels
    /// say so because conflating the two silently puts a device in its
    /// own sync group.
    pub(super) fn sync_webdav_card(&self) -> Element<'_, Message> {
        let busy = self.vaults.cur().sync.webdav.in_progress;
        let mut col = column![
            text(t("webdav_sync_desc"))
                .size(11)
                .color(OryxisColors::t().text_muted),
            Space::new().height(10),
        ];

        for (label, id, value, secure, to_msg, placeholder) in [
            (
                "webdav_sync_url",
                "sync-webdav-url",
                self.vaults.cur().sync.webdav.url.as_str(),
                false,
                (|v| Message::Sync(SyncMessage::WebdavUrlChanged(v))) as fn(String) -> Message,
                Some("https://cloud.example.com/remote.php/dav/files/me/oryxis/"),
            ),
            (
                "webdav_sync_user",
                "sync-webdav-user",
                self.vaults.cur().sync.webdav.user.as_str(),
                false,
                |v| Message::Sync(SyncMessage::WebdavUserChanged(v)),
                None,
            ),
            (
                "webdav_sync_password",
                "sync-webdav-pass",
                self.vaults.cur().sync.webdav.password.as_str(),
                true,
                |v| Message::Sync(SyncMessage::WebdavPasswordChanged(v.into())),
                None,
            ),
        ] {
            col = col
                .push(
                    text(t(label))
                        .size(12)
                        .color(OryxisColors::t().text_secondary).boxed(),
                )
                .push(Space::new().height(4).boxed())
                .push(self.webdav_field(label, id, value, secure, to_msg));
            if let Some(hint) = placeholder {
                col = col.push(Space::new().height(4).boxed()).push(
                    text(hint).size(10).color(OryxisColors::t().text_muted).boxed(),
                );
            }
            col = col.push(Space::new().height(10).boxed());
        }
        // The group passphrase is deliberately NOT a webdav_field: with
        // a stored passphrase it is a read-only masked box until the
        // user clicks it to edit (same shared block as the other three
        // transports).
        col = col
            .push(
                text(t("sftp_sync_passphrase"))
                    .size(12)
                    .color(OryxisColors::t().text_secondary).boxed(),
            )
            .push(Space::new().height(4).boxed())
            .push(self.sync_passphrase_block("sync-webdav-passphrase", Length::Fill))
            .push(Space::new().height(10).boxed());

        col = col.push(Space::new().height(2).boxed()).push(
            self.settings_nav_slot_labeled(
                t("sync_now"),
                crate::keynav::RowAction::activate(Message::Sync(SyncMessage::WebdavSyncNow)),
                8.0,
                crate::widgets::styled_button_opt(
                    t("sync_now"),
                    (!busy).then_some(Message::Sync(SyncMessage::WebdavSyncNow)),
                    OryxisColors::t().accent,
                ),
            ),
        );

        // Cleartext warning. This is the first transport where a
        // credential crosses the wire at all: SFTP is encrypted, Git
        // hands authentication to ssh or a credential helper, and the
        // folder transport never leaves the machine. Basic auth over
        // `http://` is the account password in base64, readable by
        // anything on the path, so the card says so where the URL is
        // typed instead of leaving it to the manual. Loopback is
        // exempt because there is no path.
        if webdav_is_cleartext(&self.vaults.cur().sync.webdav.url) {
            col = col.push(Space::new().height(2).boxed()).push(
                text(t("webdav_sync_cleartext"))
                    .size(11)
                    .color(OryxisColors::t().warning).boxed(),
            );
        }

        if let Some(status) = &self.vaults.cur().sync.webdav.status {
            let (msg, color) = match status {
                Ok(s) => (s.clone(), OryxisColors::t().success),
                Err(e) => (e.clone(), OryxisColors::t().error),
            };
            col = col
                .push(Space::new().height(8).boxed())
                .push(text(msg).size(11).color(color).boxed());
            if let Some(hint) = self.sync_passphrase_recovery_hint(status) {
                col = col.push(Space::new().height(4).boxed()).push(hint);
            }
        }

        col = col.push(Space::new().height(10).boxed()).push(
            text(t("webdav_sync_cas_note"))
                .size(10)
                .color(OryxisColors::t().text_muted).boxed(),
        );
        col.boxed()
    }

    /// Git-transport config: the remote, the group passphrase, and the
    /// one requirement this transport has that no other does.
    ///
    /// The `git` check used to run here (in `view()`) so a machine
    /// without it said so while the user was still choosing. That froze
    /// the UI and flashed a console window per render on Windows (a
    /// subprocess spawn on the UI thread). It now runs as a task
    /// (`GitAvailabilityChecked`) at boot, on transport switch, on
    /// opening the Sync section and after each round; this card only
    /// reads the cached result.
    pub(super) fn sync_git_card(&self) -> Element<'_, Message> {
        let busy = self.vaults.cur().sync.git.in_progress;
        // `None` = probe in flight: the button waits a moment rather
        // than guessing, and no warning is shown until the probe
        // answers.
        let has_git = self.vaults.cur().sync.git.git_available.unwrap_or(false);
        let mut col = column![
            text(t("git_sync_desc"))
                .size(11)
                .color(OryxisColors::t().text_muted),
            Space::new().height(10),
        ];

        // The warning fills a slot that is always there: the probe
        // answers on its own, and a line inserted above the inputs below
        // dropped the focus of whichever one was being typed into.
        let mut no_git_slot = iced::widget::Column::<iced::Element<'_, _>>::new();
        if self.vaults.cur().sync.git.git_available == Some(false) {
            no_git_slot = no_git_slot
                .push(
                    text(t("git_sync_no_git"))
                        .size(11)
                        .color(OryxisColors::t().warning).boxed(),
                )
                .push(Space::new().height(10).boxed());
        }
        col = col.push(no_git_slot.boxed());

        col = col
            .push(
                text(t("git_sync_remote"))
                    .size(12)
                    .color(OryxisColors::t().text_secondary).boxed(),
            )
            .push(Space::new().height(4).boxed())
            .push(self.settings_nav_slot_labeled(
                t("git_sync_remote"),
                crate::keynav::RowAction::input(iced::widget::Id::new("sync-git-remote")),
                crate::widgets::INPUT_RADIUS,
                text_input("git@github.com:me/oryxis-vault.git", &self.vaults.cur().sync.git.remote).size(crate::widgets::FIELD_TEXT_SIZE)
                    .id(iced::widget::Id::new("sync-git-remote"))
                    .on_input(|v| Message::Sync(SyncMessage::GitRemoteChanged(v)))
                    .padding(10)
                    .width(Length::Fill)
                    .style(crate::widgets::rounded_input_style)
                    .align_x(dir_align_x())
                    .boxed(),
            ))
            .push(Space::new().height(10).boxed())
            .push(
                text(t("sftp_sync_passphrase"))
                    .size(12)
                    .color(OryxisColors::t().text_secondary).boxed(),
            )
            .push(Space::new().height(4).boxed())
            .push(self.sync_passphrase_block("sync-git-pass", Length::Fill))
            .push(Space::new().height(12).boxed());

        col = col.push(self.settings_nav_slot_labeled(
            t("sync_now"),
            crate::keynav::RowAction::activate(Message::Sync(SyncMessage::GitSyncNow)),
            8.0,
            crate::widgets::styled_button_opt(
                t("sync_now"),
                (!busy && has_git).then_some(Message::Sync(SyncMessage::GitSyncNow)),
                OryxisColors::t().accent,
            ),
        ));

        if let Some(status) = &self.vaults.cur().sync.git.status {
            let (msg, color) = match status {
                Ok(s) => (s.clone(), OryxisColors::t().success),
                Err(e) => (e.clone(), OryxisColors::t().error),
            };
            col = col
                .push(Space::new().height(8).boxed())
                .push(text(msg).size(11).color(color).boxed());
            if let Some(hint) = self.sync_passphrase_recovery_hint(status) {
                col = col.push(Space::new().height(4).boxed()).push(hint);
            }
        }

        col = col.push(Space::new().height(10).boxed()).push(
            text(t("git_sync_history_note"))
                .size(10)
                .color(OryxisColors::t().text_muted).boxed(),
        );
        col.boxed()
    }

    /// Folder-transport config: where the snapshot lives, the group
    /// passphrase, and the one caveat worth stating up front.
    ///
    /// The path is the whole feature. Whatever the OS mounts becomes a
    /// sync destination, so the field is deliberately a plain path with
    /// a picker rather than a provider list: adding OneDrive or Drive
    /// here would suggest Oryxis talks to them, when in fact it never
    /// leaves the filesystem.
    pub(super) fn sync_folder_card(&self) -> Element<'_, Message> {
        let busy = self.vaults.cur().sync.folder.in_progress;
        let mut col = column![
            text(t("folder_sync_desc"))
                .size(11)
                .color(OryxisColors::t().text_muted),
            Space::new().height(10),
        ];

        let path_row = dir_row(vec![
            self.settings_nav_slot_labeled(
                t("folder_sync_path"),
                crate::keynav::RowAction::input(iced::widget::Id::new("sync-folder-path")),
                crate::widgets::INPUT_RADIUS,
                text_input(t("folder_sync_path"), &self.vaults.cur().sync.folder.path).size(crate::widgets::FIELD_TEXT_SIZE)
                    .id(iced::widget::Id::new("sync-folder-path"))
                    .on_input(|v| Message::Sync(SyncMessage::FolderPathChanged(v)))
                    .padding(10)
                    .width(Length::Fill)
                    .style(crate::widgets::rounded_input_style)
                    .align_x(dir_align_x())
                    .boxed(),
            ),
            Space::new().width(8).boxed(),
            self.settings_nav_slot_labeled(
                t("folder_sync_pick"),
                crate::keynav::RowAction::activate(Message::Sync(
                    SyncMessage::FolderPickDirectory,
                )),
                8.0,
                crate::widgets::outlined_button_owned(t("folder_sync_pick").to_string(), Some(Message::Sync(SyncMessage::FolderPickDirectory))),
            ),
        ])
        .align_y(iced::Alignment::Center);
        col = col.push(path_row.boxed()).push(Space::new().height(10).boxed());

        // Same group passphrase as the SFTP transport, deliberately:
        // it derives the snapshot key, so two devices that disagree
        // here are two different sync groups pointed at one file.
        col = col
            .push(
                text(t("sftp_sync_passphrase"))
                    .size(12)
                    .color(OryxisColors::t().text_secondary).boxed(),
            )
            .push(Space::new().height(4).boxed())
            .push(self.sync_passphrase_block("sync-folder-pass", Length::Fill))
            .push(Space::new().height(12).boxed());

        col = col.push(self.settings_nav_slot_labeled(
            t("sync_now"),
            crate::keynav::RowAction::activate(Message::Sync(SyncMessage::FolderSyncNow)),
            8.0,
            crate::widgets::styled_button_opt(
                t("sync_now"),
                (!busy).then_some(Message::Sync(SyncMessage::FolderSyncNow)),
                OryxisColors::t().accent,
            ),
        ));

        if let Some(status) = &self.vaults.cur().sync.folder.status {
            let (msg, color) = match status {
                Ok(s) => (s.clone(), OryxisColors::t().success),
                Err(e) => (e.clone(), OryxisColors::t().error),
            };
            col = col
                .push(Space::new().height(8).boxed())
                .push(text(msg).size(11).color(color).boxed());
            if let Some(hint) = self.sync_passphrase_recovery_hint(status) {
                col = col.push(Space::new().height(4).boxed()).push(hint);
            }
        }

        // Stated in the UI rather than buried in docs: a user pointing
        // two machines at one cloud folder is choosing a trade-off, and
        // they can only choose it if they know it exists.
        col = col.push(Space::new().height(10).boxed()).push(
            text(t("folder_sync_shared_warning"))
                .size(10)
                .color(OryxisColors::t().text_muted).boxed(),
        );
        col.boxed()
    }

    /// Options card: the Auto/Manual mode picker, the password-sync
    /// toggle, the Sync Now / Cancel action and the status + health
    /// lines under it.
    pub(super) fn sync_options_card(&self, is_sftp: bool, is_p2p: bool) -> Element<'_, Message> {
        let mode_label = if self.vaults.cur().sync.mode == "auto" { t("sync_mode_auto") } else { t("sync_mode_manual") };
        let auto_label = t("sync_mode_auto").to_string();
        let manual_label = t("sync_mode_manual").to_string();
        let mode_options = vec![auto_label.clone(), manual_label.clone()];
        let mode_selected = mode_label.to_string();
        // Left/Right cycle Auto/Manual with the same mapping as
        // the dropdown's on_select below.
        let auto_label_for_cycle = auto_label.clone();
        let (mode_prev, mode_next) = crate::keynav::slots::cycle_pair(
            &mode_options,
            &mode_selected,
            move |v: String| {
                let mode = if v == auto_label_for_cycle || v == "Auto" {
                    "auto"
                } else {
                    "manual"
                };
                Message::Sync(SyncMessage::ModeChanged(mode.to_string()))
            },
        );
        let mode_pick = pick_list(
            Some(mode_selected),
            mode_options,
            |s: &String| s.clone(),
        )
        .on_select(move |v| {
            // Compare against localized labels first; fall back
            // to English so labels persisted in another locale
            // still resolve to a known mode.
            let mode = if v == auto_label || v == "Auto" {
                "auto"
            } else {
                "manual"
            };
            Message::Sync(SyncMessage::ModeChanged(mode.to_string()))
        })
        .on_open(Message::Navigation(NavigationMessage::PickOpenChanged(true)))
        .on_close(Message::Navigation(NavigationMessage::PickOpenChanged(false)))
        .text_size(13)
        .padding(10)
        .style(crate::widgets::rounded_pick_list_style);
        let mode_row = self.settings_nav_slot_labeled(
            t("sync_mode"),
            crate::keynav::RowAction::picker(mode_prev, mode_next),
            8.0,
            dir_row(vec![
                text(crate::i18n::t("sync_mode")).size(13).color(OryxisColors::t().text_secondary).boxed(),
                Space::new().width(Length::Fill).boxed(),
                mode_pick.boxed(),
            ])
            .align_y(iced::Alignment::Center)
            .boxed(),
        );

        let passwords_toggle = self.nav_toggle_row(
            crate::i18n::t("sync_passwords"),
            self.vaults.cur().sync.passwords,
            Message::Sync(SyncMessage::TogglePasswords),
        );

        let mut options_section: iced::widget::Column<iced::Element<'_, Message>> = column![
            mode_row,
            Space::new().height(8),
            passwords_toggle,
            Space::new().height(4),
            text(crate::i18n::t("sync_passwords_desc"))
                .size(11)
                .color(OryxisColors::t().text_muted),
        ];

        // Manual mode's action button. SFTP and P2P live here; the
        // folder, Git and WebDAV cards carry their own "Sync now" next
        // to the config it acts on, so a second one here would be a
        // duplicate (and, before the transport gates were fixed, a
        // button that fired the P2P path and did nothing at all).
        if self.vaults.cur().sync.mode == "manual" && (is_sftp || is_p2p) {
            if is_sftp {
                // SFTP round: relabel + disable the button while a
                // round is in flight so the click has immediate
                // feedback. There's no engine/Cancel path (the
                // transfer can't be safely aborted mid-write).
                // Recorded only while enabled, so Enter can't
                // re-fire a round already in flight.
                let (label, msg) = if self.vaults.cur().sync.sftp.in_progress {
                    (crate::i18n::t("sftp_sync_running"), None)
                } else {
                    (crate::i18n::t("sync_now"), Some(Message::Sync(SyncMessage::Now)))
                };
                let sync_btn =
                    styled_button_opt(label, msg.clone(), OryxisColors::t().accent);
                let sync_btn: Element<'_, Message> = if let Some(m) = msg {
                    self.settings_nav_slot_labeled(
                        t("sync_now"),
                        crate::keynav::RowAction::activate(m),
                        6.0,
                        sync_btn,
                    )
                } else {
                    sync_btn
                };
                options_section =
                    options_section.push(Space::new().height(8).boxed()).push(sync_btn);
            } else {
                // P2P: swap Sync Now <-> Cancel while a sync is in
                // flight. Cancel races a oneshot against the sync
                // future in dispatch; the click drops the QUIC
                // connection immediately.
                let action_btn = if self.vaults.cur().sync.in_progress {
                    self.settings_nav_slot_labeled(
                        t("sync_now"),
                        crate::keynav::RowAction::activate(Message::Sync(SyncMessage::CancelInProgress)),
                        6.0,
                        styled_button(
                            crate::i18n::t("sync_pairing_cancel"),
                            Message::Sync(SyncMessage::CancelInProgress),
                            OryxisColors::t().button_bg,
                        ),
                    )
                } else {
                    self.settings_nav_slot_labeled(
                        t("sync_now"),
                        crate::keynav::RowAction::activate(Message::Sync(SyncMessage::Now)),
                        6.0,
                        styled_button(
                            crate::i18n::t("sync_now"),
                            Message::Sync(SyncMessage::Now),
                            OryxisColors::t().accent,
                        ),
                    )
                };
                options_section = options_section
                    .push(Space::new().height(8).boxed())
                    .push(action_btn);
            }
        }

        // Status line directly under the action button. SFTP shows
        // its own round outcome (success muted / error red); P2P
        // keeps the engine status string. The other snapshot
        // transports report inside their own card.
        if is_sftp {
            if let Some(status) = &self.vaults.cur().sync.sftp.status {
                let (txt, color) = match status {
                    Ok(s) => (s.clone(), OryxisColors::t().text_muted),
                    Err(e) => (e.clone(), OryxisColors::t().error),
                };
                options_section = options_section
                    .push(Space::new().height(8).boxed())
                    .push(text(txt).size(12).color(color).boxed());
                if let Some(hint) = self.sync_passphrase_recovery_hint(status) {
                    options_section = options_section
                        .push(Space::new().height(4).boxed())
                        .push(hint);
                }
            }
        } else if is_p2p
            && let Some(status) = &self.vaults.cur().sync.status
        {
            options_section = options_section
                .push(Space::new().height(8).boxed())
                .push(text(status.as_str()).size(12).color(OryxisColors::t().text_muted).boxed());
        }

        // Persistent P2P health under the (transient) status line:
        // LAN discovery count plus the LAST signaling outcome, which
        // survives later events overwriting `status`, so "signaling
        // has been failing" stays visible instead of flashing once.
        if is_p2p {
            options_section = options_section.push(Space::new().height(8).boxed()).push(
                text(format!(
                    "{} {}",
                    self.vaults.cur().sync.discovered.len(),
                    crate::i18n::t("sync_health_lan"),
                ))
                .size(11)
                .color(OryxisColors::t().text_muted).boxed(),
            );
            if let Some(sig) = &self.vaults.cur().sync.signaling_last {
                let (txt, color) = match sig {
                    Ok(addr) => (
                        format!(
                            "{}: {addr}",
                            crate::i18n::t("sync_status_signaling_registered"),
                        ),
                        OryxisColors::t().text_muted,
                    ),
                    Err(reason) => (
                        format!(
                            "{}: {reason}",
                            crate::i18n::t("sync_status_signaling_failed"),
                        ),
                        OryxisColors::t().error,
                    ),
                };
                options_section = options_section
                    .push(Space::new().height(4).boxed())
                    .push(text(txt).size(11).color(color).boxed());
            }
        }

        panel_section(options_section)
    }

    /// Devices card (P2P only): the device-name field plus the
    /// pairing block (entry buttons / hosting code / join form per
    /// `sync_pairing.state`) and the paired-devices list.
    pub(super) fn sync_devices_card(&self) -> Element<'_, Message> {
        // Device info
        let device_name_input = self.settings_nav_slot_labeled(
            t("sync_device_name"),
            crate::keynav::RowAction::input(iced::widget::Id::new(
                "set-sync-device-name",
            )),
            10.0,
            text_input(
                crate::i18n::t("sync_device_name_hint"),
                &self.device_prefs.sync_device_name,
            ).size(crate::widgets::FIELD_TEXT_SIZE)
            .id(iced::widget::Id::new("set-sync-device-name"))
            .on_input(|v| Message::Sync(SyncMessage::DeviceNameChanged(v)))
            .padding(10)
            .width(300)
            .style(crate::widgets::rounded_input_style).align_x(dir_align_x())
            .boxed(),
        );

        let device_col = column![
            crate::widgets::setting_label(crate::i18n::t("sync_device_name"), 12.0, OryxisColors::t().text_muted),
            Space::new().height(4),
            device_name_input,
        ];

        // Pairing. The sub-view depends on `sync_pairing.state`:
        // Idle shows the two entry buttons; Hosting shows the
        // generated code; Joining shows the code + address form.
        let mut pairing_section: iced::widget::Column<iced::Element<'_, Message>> = column![
            text(crate::i18n::t("sync_pairing")).size(13).color(OryxisColors::t().text_primary),
            Space::new().height(8),
        ];

        match self.vaults.cur().sync.pairing.state {
            crate::state::SyncPairingState::Idle => {
                pairing_section = pairing_section.push(dir_row(vec![
                    self.settings_nav_slot_labeled(
                        t("sync_host_pairing"),
                        crate::keynav::RowAction::activate(Message::Sync(SyncMessage::StartPairing)),
                        6.0,
                        styled_button(
                            crate::i18n::t("sync_host_pairing"),
                            Message::Sync(SyncMessage::StartPairing),
                            OryxisColors::t().accent,
                        ),
                    ),
                    Space::new().width(8).boxed(),
                    self.settings_nav_slot_labeled(
                        t("sync_join_pairing"),
                        crate::keynav::RowAction::activate(
                            Message::Sync(SyncMessage::JoinPairingRequested),
                        ),
                        6.0,
                        styled_button(
                            crate::i18n::t("sync_join_pairing"),
                            Message::Sync(SyncMessage::JoinPairingRequested),
                            OryxisColors::t().button_bg,
                        ),
                    ),
                ]).boxed());
                // Live mDNS-discovered devices on the LAN.
                // One-click "Pair" switches to the join form
                // with the address pre-filled, so the user
                // only has to enter the 6-digit code.
                if !self.vaults.cur().sync.discovered.is_empty() {
                    pairing_section = pairing_section
                        .push(Space::new().height(14).boxed())
                        .push(text(crate::i18n::t("sync_discovered_devices"))
                            .size(12)
                            .color(OryxisColors::t().text_secondary).boxed())
                        .push(Space::new().height(6).boxed());
                    for peer in &self.vaults.cur().sync.discovered {
                        let label = if peer.device_name.is_empty() {
                            crate::i18n::t("sync_discovered_unnamed").to_string()
                        } else {
                            peer.device_name.clone()
                        };
                        let pair_btn = self.settings_nav_slot(
                            crate::keynav::RowAction::activate(
                                Message::Sync(SyncMessage::PairWithDiscovered(peer.device_id)),
                            ),
                            6.0,
                            styled_button(
                                crate::i18n::t("sync_pair_with_this"),
                                Message::Sync(SyncMessage::PairWithDiscovered(peer.device_id)),
                                OryxisColors::t().button_bg,
                            ),
                        );
                        pairing_section = pairing_section
                            .push(dir_row(vec![
                                text(label)
                                    .size(13)
                                    .color(OryxisColors::t().text_primary)
                                    .boxed(),
                                Space::new().width(8).boxed(),
                                text(peer.addr.to_string())
                                    .size(11)
                                    .color(OryxisColors::t().text_muted)
                                    .boxed(),
                                Space::new().width(Length::Fill).boxed(),
                                pair_btn,
                            ])
                            .align_y(iced::Alignment::Center).boxed())
                            .push(Space::new().height(4).boxed());
                    }
                }
            }
            crate::state::SyncPairingState::Hosting => {
                pairing_section = pairing_section
                    .push(text(crate::i18n::t("sync_pairing_show_code"))
                        .size(12)
                        .color(OryxisColors::t().text_secondary).boxed())
                    .push(Space::new().height(6).boxed());
                if let Some(code) = &self.vaults.cur().sync.pairing.code {
                    pairing_section = pairing_section
                        .push(text(code.as_str())
                            .size(30)
                            .color(OryxisColors::t().success).boxed());
                }
                // Cross-network pairing block: the link + a
                // Copy button + the QR. The link works only
                // when both ends have a signaling URL set
                // (Settings > Sync > Advanced).
                if let Some(link) = &self.vaults.cur().sync.pairing.link {
                    pairing_section = pairing_section
                        .push(Space::new().height(12).boxed())
                        .push(text(crate::i18n::t("sync_pairing_link_label"))
                            .size(12)
                            .color(OryxisColors::t().text_secondary).boxed())
                        .push(Space::new().height(4).boxed())
                        .push(text(link.as_str())
                            .size(11)
                            .color(OryxisColors::t().text_muted).boxed())
                        .push(Space::new().height(6).boxed())
                        .push(self.settings_nav_slot(
                            crate::keynav::RowAction::activate(
                                Message::CopyToClipboard(link.clone()),
                            ),
                            6.0,
                            styled_button(
                                crate::i18n::t("sync_pairing_copy_link"),
                                Message::CopyToClipboard(link.clone()),
                                OryxisColors::t().button_bg,
                            ),
                        ));
                }
                pairing_section = pairing_section
                    .push(Space::new().height(12).boxed())
                    .push(self.settings_nav_slot(
                        crate::keynav::RowAction::activate(
                            Message::Sync(SyncMessage::CancelHostingPairing),
                        ),
                        6.0,
                        styled_button(
                            crate::i18n::t("sync_pairing_cancel"),
                            Message::Sync(SyncMessage::CancelHostingPairing),
                            OryxisColors::t().button_bg,
                        ),
                    ));
            }
            crate::state::SyncPairingState::Joining => {
                let code_input = self.settings_nav_slot(
                    crate::keynav::RowAction::input(iced::widget::Id::new(
                        "set-sync-pair-code",
                    )),
                    10.0,
                    text_input(
                        crate::i18n::t("sync_pairing_code_placeholder"),
                        &self.vaults.cur().sync.pairing.join_code_input,
                    ).size(crate::widgets::FIELD_TEXT_SIZE)
                    .id(iced::widget::Id::new("set-sync-pair-code"))
                    .on_input(|v| Message::Sync(SyncMessage::JoinCodeChanged(v)))
                    .padding(8)
                    .width(280)
                    .style(crate::widgets::rounded_input_style)
                    .align_x(dir_align_x())
                    .boxed(),
                );
                let target_input = self.settings_nav_slot(
                    crate::keynav::RowAction::input(iced::widget::Id::new(
                        "set-sync-pair-target",
                    )),
                    10.0,
                    text_input(
                        crate::i18n::t("sync_pairing_target_placeholder"),
                        &self.vaults.cur().sync.pairing.join_target_input,
                    ).size(crate::widgets::FIELD_TEXT_SIZE)
                    .id(iced::widget::Id::new("set-sync-pair-target"))
                    .on_input(|v| Message::Sync(SyncMessage::JoinTargetChanged(v)))
                    .padding(8)
                    .width(320)
                    .style(crate::widgets::rounded_input_style)
                    .align_x(dir_align_x())
                    .boxed(),
                );
                let connect_btn = self.settings_nav_slot(
                    crate::keynav::RowAction::activate(Message::Sync(SyncMessage::JoinPairingConnect)),
                    6.0,
                    styled_button(
                        crate::i18n::t("sync_pairing_connect"),
                        Message::Sync(SyncMessage::JoinPairingConnect),
                        OryxisColors::t().accent,
                    ),
                );
                let cancel_btn = self.settings_nav_slot(
                    crate::keynav::RowAction::activate(Message::Sync(SyncMessage::JoinPairingCancel)),
                    6.0,
                    styled_button(
                        crate::i18n::t("sync_pairing_cancel"),
                        Message::Sync(SyncMessage::JoinPairingCancel),
                        OryxisColors::t().button_bg,
                    ),
                );
                // The link input is built after the Connect and
                // Cancel pair so the keyboard order matches the
                // on-screen order.
                let link_input = self.settings_nav_slot(
                    crate::keynav::RowAction::input(iced::widget::Id::new(
                        "set-sync-pair-link",
                    )),
                    10.0,
                    text_input(
                        crate::i18n::t("sync_pairing_link_placeholder"),
                        &self.vaults.cur().sync.pairing.join_link_input,
                    ).size(crate::widgets::FIELD_TEXT_SIZE)
                    .id(iced::widget::Id::new("set-sync-pair-link"))
                    .on_input(|v| Message::Sync(SyncMessage::JoinLinkChanged(v)))
                    .padding(8)
                    .width(360)
                    .style(crate::widgets::rounded_input_style)
                    .align_x(dir_align_x())
                    .boxed(),
                );
                let link_connect_btn = self.settings_nav_slot(
                    crate::keynav::RowAction::activate(Message::Sync(SyncMessage::JoinPairingByLink)),
                    6.0,
                    styled_button(
                        crate::i18n::t("sync_pairing_connect_with_link"),
                        Message::Sync(SyncMessage::JoinPairingByLink),
                        OryxisColors::t().accent,
                    ),
                );
                pairing_section = pairing_section
                    .push(code_input)
                    .push(Space::new().height(8).boxed())
                    .push(target_input)
                    .push(Space::new().height(10).boxed())
                    .push(dir_row(vec![
                        connect_btn,
                        Space::new().width(8).boxed(),
                        cancel_btn,
                    ]).boxed())
                    .push(Space::new().height(14).boxed())
                    .push(text(crate::i18n::t("sync_pairing_or_separator"))
                        .size(11)
                        .color(OryxisColors::t().text_muted).boxed())
                    .push(Space::new().height(6).boxed())
                    .push(link_input)
                    .push(Space::new().height(8).boxed())
                    .push(link_connect_btn);
            }
        }

        // Inline status banner inside the pairing card. The
        // same `sync_status` field also shows under "Sync Now"
        // in the Options card, but when the user is actively
        // pairing they're looking here, so we mirror it
        // adjacent to the form they're filling in.
        if !matches!(self.vaults.cur().sync.pairing.state, crate::state::SyncPairingState::Idle)
            && let Some(status) = &self.vaults.cur().sync.status
        {
            pairing_section = pairing_section
                .push(Space::new().height(8).boxed())
                .push(text(status.as_str())
                    .size(11)
                    .color(OryxisColors::t().text_muted).boxed());
        }

        // Paired devices list. Empty until the first successful
        // pairing on either side; pre-Phase B builds never
        // populated this because the engine wasn't wired.
        if !self.vaults.cur().sync.peers.is_empty() {
            pairing_section = pairing_section
                .push(Space::new().height(14).boxed())
                .push(text(crate::i18n::t("sync_paired_devices"))
                    .size(12)
                    .color(OryxisColors::t().text_secondary).boxed())
                .push(Space::new().height(6).boxed());
            for peer in &self.vaults.cur().sync.peers {
                let last_sync = peer.last_synced_at
                    // Stored UTC; show in the user's local timezone.
                    .map(|d| {
                        d.with_timezone(&chrono::Local)
                            .format("%Y-%m-%d %H:%M")
                            .to_string()
                    })
                    .unwrap_or_else(|| crate::i18n::t("sync_never").into());
                let unpair = self.settings_nav_slot(
                    crate::keynav::RowAction::activate(
                        Message::Sync(SyncMessage::UnpairDevice(peer.peer_id)),
                    ),
                    4.0,
                    button(
                        text(crate::i18n::t("sync_unpair")).size(11).color(OryxisColors::t().error)
                    ).on_press(Message::Sync(SyncMessage::UnpairDevice(peer.peer_id))).style(|_, _| button::Style {
                        background: Some(Background::Color(Color::TRANSPARENT)),
                        ..Default::default()
                    })
                    .boxed(),
                );
                pairing_section = pairing_section.push(
                    dir_row(vec![
                        text(&peer.device_name).size(13).color(OryxisColors::t().text_primary).boxed(),
                        Space::new().width(Length::Fill).boxed(),
                        text(last_sync).size(11).color(OryxisColors::t().text_muted).boxed(),
                        Space::new().width(8).boxed(),
                        unpair,
                    ]).align_y(iced::Alignment::Center).boxed(),
                ).push(Space::new().height(4).boxed());
            }
        }

        panel_section(
            device_col
                .push(Space::new().height(16).boxed())
                .push(pairing_section.boxed()),
        )
    }

    /// One of the wizard's text inputs, recorded on the Settings ring
    /// only while it can take input: a deploy in flight disables them,
    /// and a disabled input is not a stop of the walk (the same rule as
    /// disabled buttons).
    fn wizard_input_slot<'a>(
        &self,
        id: &'static str,
        input: Element<'a, Message>,
    ) -> Element<'a, Message> {
        // Frozen while a deploy is in flight, but still a stop of the
        // walk (inert): an omitted slot would renumber every row below
        // it under a ring that kept its index.
        let action = if self.vaults.cur().sync.relay_deploy.busy {
            crate::keynav::RowAction::default()
        } else {
            crate::keynav::RowAction::input(iced::widget::Id::new(id))
        };
        self.settings_nav_slot(action, 10.0, input)
    }

    /// "Set up your own relay" wizard: generates ready-to-paste
    /// server files for the self-hosted oryxis-relay and adopts
    /// the endpoint (signaling URL + token settings) once the
    /// reachability test passes. The in-app fast path for what
    /// SELF_HOSTING.md documents long-form.
    fn sync_relay_wizard_card(&self) -> iced::widget::Column<iced::Element<'_, Message>> {
        let w = &self.vaults.cur().sync.relay_wizard;
        // A deploy probe or run bakes the domain, public port and token
        // into its plan: they are frozen while one is in flight.
        let deploy_busy = self.vaults.cur().sync.relay_deploy.busy;
        let mut wizard_col: iced::widget::Column<iced::Element<'_, Message>> =
            column![self.settings_nav_slot_labeled(
                t("sync_wizard_button"),
                crate::keynav::RowAction::activate(Message::Sync(SyncMessage::WizardToggle)),
                6.0,
                styled_button(
                    crate::i18n::t("sync_wizard_button"),
                    Message::Sync(SyncMessage::WizardToggle),
                    OryxisColors::t().button_bg,
                ),
            )];
        if w.open {
            wizard_col = wizard_col
                .push(Space::new().height(8).boxed())
                .push(
                    text(crate::i18n::t("sync_wizard_intro"))
                        .size(11)
                        .color(OryxisColors::t().text_muted).boxed(),
                )
                .push(Space::new().height(10).boxed())
                .push(
                    text(crate::i18n::t("sync_wizard_domain"))
                        .size(12)
                        .color(OryxisColors::t().text_muted).boxed(),
                )
                .push(Space::new().height(4).boxed())
                .push(self.wizard_input_slot(
                    "set-sync-wizard-domain",
                    text_input("relay.example.com", &w.domain).size(crate::widgets::FIELD_TEXT_SIZE)
                        .id(iced::widget::Id::new("set-sync-wizard-domain"))
                        .on_input_maybe(
                            (!deploy_busy)
                                .then_some(|v| Message::Sync(SyncMessage::WizardDomainChanged(v))),
                        )
                        .padding(8)
                        .width(320)
                        .style(crate::widgets::rounded_input_style)
                        .align_x(dir_align_x())
                        .boxed(),
                ))
                .push(Space::new().height(8).boxed())
                .push(
                    text(crate::i18n::t("sync_wizard_public_port"))
                        .size(12)
                        .color(OryxisColors::t().text_muted).boxed(),
                )
                .push(Space::new().height(4).boxed())
                .push(self.wizard_input_slot(
                    "set-sync-wizard-port",
                    text_input("443", &w.port).size(crate::widgets::FIELD_TEXT_SIZE)
                        .id(iced::widget::Id::new("set-sync-wizard-port"))
                        .on_input_maybe(
                            (!deploy_busy)
                                .then_some(|v| Message::Sync(SyncMessage::WizardPortChanged(v))),
                        )
                        .padding(8)
                        .width(120)
                        .style(crate::widgets::rounded_input_style)
                        .align_x(dir_align_x())
                        .boxed(),
                ))
                .push(Space::new().height(8).boxed())
                .push(
                    text(format!(
                        "{}: {}",
                        crate::i18n::t("sync_wizard_token"),
                        w.token,
                    ))
                    .size(11)
                    .color(OryxisColors::t().text_muted).boxed(),
                )
                .push(Space::new().height(6).boxed())
                .push(if deploy_busy {
                    // Disabled, and an inert stop of the walk so the
                    // rows below keep their indices.
                    self.settings_nav_slot(
                        crate::keynav::RowAction::default(),
                        6.0,
                        styled_button_opt(
                            crate::i18n::t("sync_wizard_regen"),
                            None,
                            OryxisColors::t().button_bg,
                        ),
                    )
                } else {
                    self.settings_nav_slot(
                        crate::keynav::RowAction::activate(
                            Message::Sync(SyncMessage::WizardRegenToken),
                        ),
                        6.0,
                        styled_button(
                            crate::i18n::t("sync_wizard_regen"),
                            Message::Sync(SyncMessage::WizardRegenToken),
                            OryxisColors::t().button_bg,
                        ),
                    )
                });
            // Artifact format selector: three plain buttons (the
            // labels are proper nouns, identical in every locale),
            // accent marks the selected one.
            let fmt_btn = |label: &'static str,
                           fmt: crate::state::RelayWizardFormat|
             -> Element<'_, Message> {
                let selected = w.format == fmt;
                self.settings_nav_slot(
                    crate::keynav::RowAction::activate(
                        Message::Sync(SyncMessage::WizardFormatChanged(fmt)),
                    ),
                    6.0,
                    styled_button(
                        label,
                        Message::Sync(SyncMessage::WizardFormatChanged(fmt)),
                        if selected {
                            OryxisColors::t().accent
                        } else {
                            OryxisColors::t().button_bg
                        },
                    ),
                )
            };
            wizard_col = wizard_col.push(Space::new().height(12).boxed()).push(dir_row(vec![
                fmt_btn("Docker Compose", crate::state::RelayWizardFormat::Compose),
                Space::new().width(8).boxed(),
                fmt_btn("systemd", crate::state::RelayWizardFormat::Systemd),
                Space::new().width(8).boxed(),
                fmt_btn("Caddy", crate::state::RelayWizardFormat::Caddy),
            ]).boxed());
            let artifact = w.artifact();
            wizard_col = wizard_col
                .push(Space::new().height(10).boxed())
                .push(
                    text(crate::i18n::t("sync_wizard_files"))
                        .size(12)
                        .color(OryxisColors::t().text_secondary).boxed(),
                )
                .push(Space::new().height(4).boxed())
                .push(
                    container(
                        text(artifact.clone())
                            .size(10)
                            .font(iced::Font::MONOSPACE)
                            .color(OryxisColors::t().text_secondary),
                    )
                    .width(Length::Fill)
                    .padding(10)
                    .style(|_| container::Style {
                        background: Some(Background::Color(
                            OryxisColors::t().bg_surface,
                        )),
                        border: Border {
                            radius: Radius::from(6.0),
                            color: OryxisColors::t().border,
                            width: 1.0,
                        },
                        ..Default::default()
                    }).boxed(),
                )
                .push(Space::new().height(6).boxed())
                .push(self.settings_nav_slot(
                    crate::keynav::RowAction::activate(
                        Message::CopyToClipboard(artifact.clone()),
                    ),
                    6.0,
                    styled_button(
                        crate::i18n::t("terminal_copy"),
                        Message::CopyToClipboard(artifact),
                        OryxisColors::t().button_bg,
                    ),
                ))
                .push(Space::new().height(10).boxed())
                .push(
                    text(crate::i18n::t("sync_wizard_steps"))
                        .size(11)
                        .color(OryxisColors::t().text_muted).boxed(),
                )
                .push(Space::new().height(10).boxed());
            // Test button only fires with a domain typed and no
            // probe in flight; recorded only when enabled so
            // keyboard Enter can't double-fire a probe.
            let test_msg = (!w.testing && w.base_url().is_some())
                .then_some(Message::Sync(SyncMessage::WizardTest));
            let test_btn = styled_button_opt(
                crate::i18n::t("sync_wizard_test"),
                test_msg.clone(),
                OryxisColors::t().accent,
            );
            let test_btn: Element<'_, Message> = if let Some(m) = test_msg {
                self.settings_nav_slot(
                    crate::keynav::RowAction::activate(m),
                    6.0,
                    test_btn,
                )
            } else {
                test_btn
            };
            wizard_col = wizard_col.push(test_btn);
            // The verdict lands on its own (the probe answers up to
            // seconds later), so it fills a slot that is always there:
            // two children pushed only once it arrived shifted the
            // deploy block below and dropped its inputs' focus.
            let mut result_slot = iced::widget::Column::<iced::Element<'_, _>>::new();
            if let Some(result) = &w.result {
                let (txt, color) = match result {
                    Ok(()) => (
                        crate::i18n::t("sync_wizard_test_ok").to_string(),
                        OryxisColors::t().text_muted,
                    ),
                    Err(e) => (
                        format!(
                            "{}: {e}",
                            crate::i18n::t("sync_wizard_test_err"),
                        ),
                        OryxisColors::t().error,
                    ),
                };
                result_slot = result_slot
                    .push(Space::new().height(8).boxed())
                    .push(text(txt).size(11).color(color).boxed());
            }
            wizard_col = wizard_col.push(result_slot.boxed());
            // Level 2: the app installs the relay itself, on a vault
            // host, over SSH (E3). Below the manual path so the domain
            // and token typed above are what it deploys.
            wizard_col = wizard_col
                .push(Space::new().height(16).boxed())
                .push(self.sync_relay_deploy_block().boxed());
        }
        wizard_col
    }

    /// Advanced card (P2P only): the signaling URL / token, relay URL
    /// and listen-port inputs, followed by the relay wizard.
    fn sync_advanced_card(&self) -> Element<'_, Message> {
        // Advanced
        let signaling_input = self.settings_nav_slot_labeled(
            t("sync_signaling_url"),
            crate::keynav::RowAction::input(iced::widget::Id::new(
                "set-sync-signaling-url",
            )),
            10.0,
            text_input("https://...", &self.vaults.cur().sync.signaling_url).size(crate::widgets::FIELD_TEXT_SIZE)
                .id(iced::widget::Id::new("set-sync-signaling-url"))
                .on_input(|v| Message::Sync(SyncMessage::SignalingUrlChanged(v)))
                .padding(8)
                .width(300)
                .style(crate::widgets::rounded_input_style).align_x(dir_align_x())
                .boxed(),
        );
        // Keyboard rows (audit fix: this field recorded
        // nothing): the field, then its reveal eye.
        let signaling_token_idx = self
            .settings_nav_record_labeled(
                t("sync_signaling_token"),
                crate::keynav::RowAction::input(
                    iced::widget::Id::new("set-sync-signaling-token"),
                ),
            );
        let signaling_token_input = self.settings_nav_ring_at(
            signaling_token_idx,
            10.0,
            container(
                crate::widgets::password_input_with_eye_nav(
                    crate::i18n::t("sync_signaling_token_placeholder"),
                    &self.vaults.cur().sync.signaling_token,
                    |v| Message::Sync(SyncMessage::SignalingTokenChanged(v.into())),
                    None,
                    self.vaults.cur().revealed_secrets
                        .contains(&crate::state::SecretField::SyncSignalingToken),
                    Message::Settings(SettingsMessage::ToggleSecretVisibility(
                        crate::state::SecretField::SyncSignalingToken,
                    )),
                    8.0,
                    Some(iced::widget::Id::new("set-sync-signaling-token")),
                    |eye| self.settings_nav_slot(
                        crate::keynav::RowAction::activate(
                            Message::Settings(SettingsMessage::ToggleSecretVisibility(
                                crate::state::SecretField::SyncSignalingToken,
                            )),
                        ),
                        6.0,
                        eye,
                    ),
                ),
            )
            .width(300)
            .boxed(),
        );
        let relay_input = self.settings_nav_slot_labeled(
            t("sync_relay_url"),
            crate::keynav::RowAction::input(iced::widget::Id::new("set-sync-relay-url")),
            10.0,
            text_input(crate::i18n::t("sync_relay_optional"), &self.vaults.cur().sync.relay_url).size(crate::widgets::FIELD_TEXT_SIZE)
                .id(iced::widget::Id::new("set-sync-relay-url"))
                .on_input(|v| Message::Sync(SyncMessage::RelayUrlChanged(v)))
                .padding(8)
                .width(300)
                .style(crate::widgets::rounded_input_style).align_x(dir_align_x())
                .boxed(),
        );
        let port_input = self.settings_nav_slot_labeled(
            t("sync_listen_port"),
            crate::keynav::RowAction::input(iced::widget::Id::new(
                "set-sync-listen-port",
            )),
            10.0,
            text_input("0", &self.device_prefs.sync_listen_port).size(crate::widgets::FIELD_TEXT_SIZE)
                .id(iced::widget::Id::new("set-sync-listen-port"))
                .on_input(|v| Message::Sync(SyncMessage::ListenPortChanged(v)))
                .padding(8)
                .width(100)
                .style(crate::widgets::rounded_input_style).align_x(dir_align_x())
                .boxed(),
        );

        let advanced_col = column![
            text(crate::i18n::t("sync_signaling_url")).size(12).color(OryxisColors::t().text_muted),
            Space::new().height(4),
            signaling_input,
            Space::new().height(8),
            text(crate::i18n::t("sync_signaling_token")).size(12).color(OryxisColors::t().text_muted),
            Space::new().height(4),
            signaling_token_input,
            Space::new().height(8),
            text(crate::i18n::t("sync_relay_url")).size(12).color(OryxisColors::t().text_muted),
            Space::new().height(4),
            relay_input,
            Space::new().height(8),
            crate::widgets::setting_label(crate::i18n::t("sync_listen_port"), 12.0, OryxisColors::t().text_muted),
            Space::new().height(4),
            port_input,
            Space::new().height(4),
            text(crate::i18n::t("sync_listen_port_hint")).size(11).color(OryxisColors::t().text_muted),
        ];

        panel_section(
            advanced_col
                .push(Space::new().height(16).boxed())
                .push(self.sync_relay_wizard_card().boxed()),
        )
    }

    pub(crate) fn view_settings_sync(&self) -> Element<'_, Message> {
        // Keyboard rows are recorded in visual order. Recording happens
        // at construction, so every card below is built in its
        // on-screen position and the enabled-only cards are built
        // inside the `sync.enabled` branch. Do not reorder the card
        // calls.
        self.keynav_settings_reset();

        // The setup assistant, while it is up, IS the section.
        if let Some(setup) = self.sync_setup_shown() {
            return scrollable(
                container(self.sync_setup_view(&setup)).padding(Padding { top: 24.0, right: 24.0, bottom: 24.0, left: 24.0 }),
            )
            .id(iced::widget::Id::new("settings-sync-scroll"))
            .on_scroll(|s| Message::Settings(SettingsMessage::SectionScrolled(s.viewport.relative_offset().y)))
            .height(Length::Fill)
            .boxed();
        }

        let is_sftp = self.vaults.cur().sync.transport == "sftp";
        // Pairing, LAN discovery and the signaling / relay / port
        // fields are the P2P engine's own surface. Asking `!is_sftp`
        // put all of it in front of folder and Git users, who have no
        // engine to pair with.
        let is_p2p = self.sync_uses_p2p();

        let enable_card = self.sync_engine_state_card(is_p2p);

        // Plain-language primer: what sync is, that it's optional and
        // LAN-only by default (no Oryxis server), and what the user
        // must set up to sync across networks. Answers the recurring
        // "is sync required / where does my data go?" question.
        let how_section = panel_section(column![
            text(crate::i18n::t("sync_how_body"))
                .size(12)
                .color(OryxisColors::t().text_secondary),
        ]);

        // Sync is the VAULT's, not the app's: said under the switch, with
        // the vault's name, so a second vault is not read as synced too.
        let scope_line = text(t("sync_scope_vault").replace("{vault}", &self.vault_name(self.vaults.cur().id)))
            .size(11)
            .color(OryxisColors::t().text_muted);
        // "Set up again" beside it while sync is on: the assistant from
        // its first step.
        let mut scope_row: Vec<Element<'_, Message>> = vec![container(scope_line).width(Length::Fill).boxed()];
        if self.vaults.cur().sync.enabled {
            let again = Message::SyncSetup(crate::app::SyncSetupMessage::SetupAgain);
            scope_row.push(Space::new().width(8).boxed());
            scope_row.push(self.settings_nav_slot_labeled(
                t("sync_setup_again"),
                crate::keynav::RowAction::activate(again.clone()),
                8.0,
                crate::widgets::outlined_button_owned(t("sync_setup_again").to_string(), Some(again)),
            ));
        }
        let mut content_col: iced::widget::Column<iced::Element<'_, Message>> = column![
            enable_card,
            Space::new().height(6),
            container(dir_row(scope_row).align_y(iced::Alignment::Center))
                .padding(Padding { top: 0.0, right: 4.0, bottom: 0.0, left: 4.0 })
                .width(Length::Fill),
        ]
        .width(Length::Fill)
        .align_x(dir_align_x());

        content_col = content_col
            .push(Space::new().height(18).boxed())
            .push(crate::widgets::settings_group_header(crate::i18n::t("sync_how_title")))
            .push(Space::new().height(8).boxed())
            .push(how_section);

        if self.vaults.cur().sync.enabled {
            let transport_section = self.sync_transport_card(is_sftp);
            let options_section = self.sync_options_card(is_sftp, is_p2p);

            content_col = content_col
                .push(Space::new().height(18).boxed())
                .push(crate::widgets::settings_group_header(crate::i18n::t("sync_transport")))
                .push(Space::new().height(8).boxed())
                .push(transport_section)
                .push(Space::new().height(18).boxed())
                .push(crate::widgets::settings_group_header(crate::i18n::t("sync_options")))
                .push(Space::new().height(8).boxed())
                .push(options_section);

            if is_p2p {
                let devices_card = self.sync_devices_card();
                let advanced_card = self.sync_advanced_card();

                content_col = content_col
                    .push(Space::new().height(18).boxed())
                    .push(crate::widgets::settings_group_header(crate::i18n::t("sync_device")))
                    .push(Space::new().height(8).boxed())
                    .push(devices_card)
                    .push(Space::new().height(18).boxed())
                    .push(crate::widgets::settings_group_header(crate::i18n::t("sync_advanced")))
                    .push(Space::new().height(8).boxed())
                    .push(advanced_card);
            }
        }
        content_col = content_col.push(Space::new().height(24).boxed());

        scrollable(
            container(content_col)
                .padding(Padding { top: 24.0, right: 24.0, bottom: 24.0, left: 24.0 }),
        )
        // Stable id so the keyboard router can keep the selected row
        // in view.
        .id(iced::widget::Id::new("settings-sync-scroll"))
        .on_scroll(|s| Message::Settings(SettingsMessage::SectionScrolled(s.viewport.relative_offset().y)))
        .height(Length::Fill)
        .boxed()
    }
}

/// A transport card's row: token, name key, one-line key, mark.
type TransportCard = (&'static str, &'static str, &'static str, Mark);

/// What a transport card shows beside its name: a service's own mark
/// (`os_icon::service_icon`: Dropbox's and GitHub's guides allow theirs
/// to show an integration, unmodified), or a plain glyph. OneDrive takes
/// the plain cloud: Microsoft's trademark rules ask a license for its
/// product icons.
#[derive(Clone, Copy)]
enum Mark {
    Brand(&'static str),
    Glyph(Glyph),
}

#[derive(Clone, Copy)]
enum Glyph {
    Cloud,
    Server,
    Globe,
    Network,
    Folder,
}

impl Glyph {
    fn text(self) -> iced::widget::Text<'static> {
        match self {
            Glyph::Cloud => iced_fonts::lucide::cloud(),
            Glyph::Server => iced_fonts::lucide::server(),
            Glyph::Globe => iced_fonts::lucide::globe(),
            Glyph::Network => iced_fonts::lucide::network(),
            Glyph::Folder => iced_fonts::lucide::folder(),
        }
    }
}

/// Whether this WebDAV URL would send the account password in the
/// clear. `http://` to anywhere but the loopback address does; `https`,
/// an empty field and a still-being-typed prefix do not.
fn webdav_is_cleartext(url: &str) -> bool {
    let url = url.trim();
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    // Userinfo first: `http://me@nas.local/` must not read as host `me`.
    let hostport = authority.rsplit('@').next().unwrap_or("");
    // A bracketed IPv6 literal carries colons of its own, so the port
    // is only whatever follows the closing bracket.
    let host = match hostport.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or(""),
        None => hostport.split(':').next().unwrap_or(""),
    };
    !matches!(host, "localhost" | "127.0.0.1" | "::1")
}

#[cfg(test)]
mod webdav_url_tests {
    use super::webdav_is_cleartext;

    #[test]
    fn https_and_loopback_are_quiet() {
        assert!(!webdav_is_cleartext("https://cloud.example/dav/"));
        assert!(!webdav_is_cleartext("http://localhost:8080/dav/"));
        assert!(!webdav_is_cleartext("http://127.0.0.1:8088/oryxis/"));
        assert!(!webdav_is_cleartext("http://[::1]:8080/dav/"));
        // Nothing typed yet is not a warning either.
        assert!(!webdav_is_cleartext(""));
        assert!(!webdav_is_cleartext("http"));
    }

    #[test]
    fn plain_http_to_a_real_host_warns() {
        assert!(webdav_is_cleartext("http://nas.local/dav/"));
        assert!(webdav_is_cleartext("http://192.168.1.10:5005/dav/"));
        assert!(webdav_is_cleartext("  http://cloud.example/dav/  "));
        // Userinfo must not be mistaken for the host.
        assert!(webdav_is_cleartext("http://me@nas.local/dav/"));
    }
}
