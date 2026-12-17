//! Host editor: the SSH Integration rows (expose-to-MCP toggle,
//! remote-desktop block, environment variables, initial command).
use super::*;
use iced::widget::column;

impl Oryxis {
    pub(super) fn hp_row_mcp(&self, is_ssh: bool) -> Element<'_, Message> {
        // Expose to MCP / AI (SSH > Integration).
        let row_mcp: Element<'_, Message> = if is_ssh {
            self.panel_nav_slot(
            crate::keynav::RowAction::activate(Message::Editor(EditorMessage::EditorToggleMcpEnabled)),
            8.0,
            container(
                dir_row(vec![
                    iced_fonts::lucide::plug().size(14).color(OryxisColors::t().text_muted).boxed(),
                    Space::new().width(10).boxed(),
                    text(t("expose_to_mcp")).size(13).color(OryxisColors::t().text_secondary).boxed(),
                    Space::new().width(Length::Fill).boxed(),
                    {
                        let on = self.vaults.cur().editor_form.mcp_enabled;
                        let bg = if on { OryxisColors::t().success } else { OryxisColors::t().bg_hover };
                        let fg = crate::theme::contrast_text_for(bg);
                        button(text(if on { crate::i18n::t("toggle_on") } else { crate::i18n::t("toggle_off") }).size(12).color(fg))
                            .on_press(Message::Editor(EditorMessage::EditorToggleMcpEnabled))
                            .style(move |_theme, _status| button::Style {
                                background: Some(Background::Color(bg)),
                                border: Border { radius: Radius::from(4.0), ..Default::default() },
                                text_color: fg,
                                ..Default::default()
                            })
                            .boxed()
                    },
                ]).align_y(iced::Alignment::Center)
            )
            .padding(Padding { top: 8.0, right: 0.0, bottom: 8.0, left: 0.0 }).boxed(),
            )
        } else {
            empty()
        };
        row_mcp
    }

    /// Directory a fresh SFTP mount of this host lands in (SSH >
    /// Integration). Empty placeholder spells out the default (the login
    /// directory) so "inherit" is visible rather than implied; a path that
    /// no longer resolves falls back to it at mount time.
    pub(super) fn hp_row_sftp_initial_path(&self, is_ssh: bool) -> Element<'_, Message> {
        if !is_ssh {
            return empty();
        }
        // Stacked, unlike the sibling toggle rows: a remote path is long and
        // an inline field would squeeze the label into two lines and still
        // clip the value.
        container(
            column![
                dir_row(vec![
                    iced_fonts::lucide::folder_open()
                        .size(14)
                        .color(OryxisColors::t().text_muted)
                        .boxed(),
                    Space::new().width(10).boxed(),
                    text(t("host_sftp_initial_path"))
                        .size(13)
                        .color(OryxisColors::t().text_secondary)
                        .boxed(),
                ])
                .align_y(iced::Alignment::Center),
                Space::new().height(2),
                text(t("host_sftp_initial_path_desc"))
                    .size(11)
                    .color(OryxisColors::t().text_muted),
                Space::new().height(6),
                self.panel_nav_slot(
                    crate::keynav::RowAction::input(iced::widget::Id::new("editor-sftp-initial-path")),
                    10.0,
                    text_input(
                        t("host_sftp_initial_path_placeholder"),
                        &self.vaults.cur().editor_form.sftp_initial_path,
                    ).size(crate::widgets::FIELD_TEXT_SIZE)
                    .id(iced::widget::Id::new("editor-sftp-initial-path"))
                    .on_input(|v| {
                        Message::Editor(EditorMessage::EditorSftpInitialPathChanged(v))
                    })
                    .on_submit_maybe(self.hp_submit())
                    .padding(6)
                    .width(Length::Fill)
                    .style(crate::widgets::rounded_input_style)
                    .align_x(dir_align_x())
                    .boxed(),
                ),
            ]
            .width(Length::Fill),
        )
        .padding(Padding { top: 8.0, right: 0.0, bottom: 8.0, left: 0.0 })
        .boxed()
    }

    /// Per-host drop-transport flag (SSH > Integration): drag-and-drop
    /// uploads ride ZMODEM (`rz` typed into the shell) instead of SFTP,
    /// for hosts whose interactive shell runs inside a container. SFTP
    /// always reaches the host filesystem as sshd sees it; the `rz` the
    /// app types runs where the shell runs and lands in the container's
    /// own working directory. Off keeps the standard drop routing.
    ///
    /// Shaped like the mosh block (`panel_option_row` + the note under
    /// it) rather than the sibling one-liners: the note runs to several
    /// lines, and nesting it INSIDE the row centers the icon and the
    /// pill against the whole block, which leaves the icon beside the
    /// middle of the text with no label next to it.
    pub(super) fn hp_row_zmodem_drops(&self, is_ssh: bool) -> Element<'_, Message> {
        if !is_ssh {
            return empty();
        }
        let msg = Message::Editor(EditorMessage::EditorToggleZmodemDrops);
        let row = self.panel_nav_slot(
            crate::keynav::RowAction::activate(msg.clone()),
            8.0,
            panel_option_row(
                iced_fonts::lucide::upload(),
                t("host_zmodem_drops"),
                super::basics::hp_toggle_button(self.vaults.cur().editor_form.zmodem_drops, msg),
            ),
        );
        container(
            column![
                row,
                text(t("host_zmodem_drops_desc")).size(11).color(OryxisColors::t().text_muted),
            ]
            .width(Length::Fill),
        )
        // `panel_option_row` carries 4 of its own, so the row keeps the
        // 8px the sibling toggles sit on.
        .padding(Padding { top: 4.0, right: 0.0, bottom: 8.0, left: 0.0 })
        .boxed()
    }

    /// Per-host agentless monitoring opt-in (SSH > Integration, issue
    /// #83). Same shape as the MCP row: SSH-only, since the probe reads
    /// `/proc` over an exec channel.
    pub(super) fn hp_row_monitor(&self, is_ssh: bool) -> Element<'_, Message> {
        // The per-host opt-in only exists once the monitoring feature is
        // enabled in Features & Plugins.
        if !is_ssh || !self.vaults.cur().prefs.host_monitoring {
            return empty();
        }
        // "Enable for all hosts" forces this host on: the toggle renders
        // locked (no press, muted "On", no keyboard slot) with a hint that
        // it is controlled globally, so the state is honest but the user
        // isn't led to click a control that does nothing.
        let locked = self.vaults.cur().prefs.monitor_all_hosts;
        let on = locked || self.vaults.cur().editor_form.monitor_enabled;

        let toggle: Element<'_, Message> = {
            let bg = if on {
                OryxisColors::t().success
            } else {
                OryxisColors::t().bg_hover
            };
            let fg = crate::theme::contrast_text_for(bg);
            let label = text(if on {
                crate::i18n::t("toggle_on")
            } else {
                crate::i18n::t("toggle_off")
            })
            .size(12)
            .color(if locked { crate::theme::mix(fg, bg, 0.35) } else { fg });
            let mut btn = button(label)
                .style(move |_theme, _status| {
                    // A locked toggle desaturates toward the panel so it
                    // reads as "not editable here".
                    let shown = if locked { Color { a: 0.5, ..bg } } else { bg };
                    button::Style {
                        background: Some(Background::Color(shown)),
                        border: Border { radius: Radius::from(4.0), ..Default::default() },
                        text_color: fg,
                        ..Default::default()
                    }
                })
                .padding(Padding { top: 3.0, right: 10.0, bottom: 3.0, left: 10.0 });
            if !locked {
                btn = btn.on_press(Message::Editor(EditorMessage::EditorToggleMonitorEnabled));
            }
            btn.boxed()
        };

        let label_text = if locked {
            crate::i18n::t("monitor_enable_host_all")
        } else {
            crate::i18n::t("monitor_enable_host")
        };
        let row = container(
            dir_row(vec![
                iced_fonts::lucide::activity()
                    .size(14)
                    .color(OryxisColors::t().text_muted)
                    .boxed(),
                Space::new().width(10).boxed(),
                text(label_text)
                    .size(13)
                    .color(OryxisColors::t().text_secondary)
                    .boxed(),
                Space::new().width(Length::Fill).boxed(),
                toggle,
            ])
            .align_y(iced::Alignment::Center),
        )
        .padding(Padding { top: 8.0, right: 0.0, bottom: 8.0, left: 0.0 });

        // A locked row is not a keyboard stop (nothing to activate);
        // otherwise it records as usual.
        if locked {
            row.boxed()
        } else {
            self.panel_nav_slot(
                crate::keynav::RowAction::activate(Message::Editor(
                    EditorMessage::EditorToggleMonitorEnabled,
                )),
                8.0,
                row.boxed(),
            )
        }
    }

    /// Which mounts the monitor reports for this host (issue #135):
    /// Auto (the probe's own rules keep one row per storage device) or
    /// Custom, a list of mount patterns.
    ///
    /// Only rendered while this host is actually monitored, so a host
    /// with the feature off doesn't carry a setting that does nothing.
    /// The selection is still SAVED when the row is hidden (unlike the
    /// SSH-only clamps on `mcp_enabled` / `monitor_enabled`, which are
    /// live flags): it is stored configuration, and turning monitoring
    /// off and on again must bring back the list the user typed rather
    /// than silently resetting the host to Auto.
    pub(super) fn hp_row_monitor_disks(&self, is_ssh: bool) -> Element<'_, Message> {
        let monitored = self.vaults.cur().prefs.monitor_all_hosts || self.vaults.cur().editor_form.monitor_enabled;
        if !is_ssh || !self.vaults.cur().prefs.host_monitoring || !monitored {
            return empty();
        }
        let custom = self.vaults.cur().editor_form.monitor_disks_custom;
        let custom_label = t("monitor_disks_custom").to_string();
        let selected = if custom { custom_label.clone() } else { t("monitor_disks_auto").to_string() };
        let options =
            vec![t("monitor_disks_auto").to_string(), t("monitor_disks_custom").to_string()];
        // The picker carries the CHOICE, not the label: comparing the
        // selection against the Custom string happens here, where the
        // string was built, so the message stays a bool and a language
        // switch can't reach the dispatcher.
        let picker = self.panel_nav_slot(
            crate::keynav::RowAction::input(iced::widget::Id::new("editor-pick-monitor-disks")),
            crate::widgets::INPUT_RADIUS,
            pick_list(Some(selected), options, |s: &String| s.clone()).text_size(crate::widgets::FIELD_TEXT_SIZE)
                .on_select(move |v| {
                    Message::Editor(EditorMessage::EditorMonitorDisksCustom(v == custom_label))
                })
                .id(iced::widget::Id::new("editor-pick-monitor-disks"))
                .on_open(Message::Navigation(NavigationMessage::PickOpenChanged(true)))
                .on_close(Message::Navigation(NavigationMessage::PickOpenChanged(false)))
                .width(120)
                .padding(10)
                .style(crate::widgets::rounded_pick_list_style)
                .boxed(),
        );
        // The "+" only exists under Custom: adding a row while the host
        // is on Auto would build a list nothing reads.
        let add: Element<'_, Message> = if custom {
            dir_row(vec![
                Space::new().width(8).boxed(),
                self.panel_nav_slot(
                    crate::keynav::RowAction::activate(Message::Editor(
                        EditorMessage::EditorAddMonitorDisk,
                    )),
                    4.0,
                    button(text("+").size(14).color(OryxisColors::t().text_primary))
                        .on_press(Message::Editor(EditorMessage::EditorAddMonitorDisk))
                        .style(|_, status| button::Style {
                            background: Some(Background::Color(match status {
                                button::Status::Hovered | button::Status::Pressed => {
                                    OryxisColors::t().bg_selected
                                }
                                _ => OryxisColors::t().bg_hover,
                            })),
                            border: Border { radius: Radius::from(4.0), ..Default::default() },
                            text_color: OryxisColors::t().text_primary,
                            ..Default::default()
                        })
                        .padding(Padding { top: 2.0, right: 8.0, bottom: 2.0, left: 8.0 })
                        .boxed(),
                ),
            ])
            .boxed()
        } else {
            empty()
        };

        let mut block = column![
            dir_row(vec![
                iced_fonts::lucide::hard_drive()
                    .size(14)
                    .color(OryxisColors::t().text_muted)
                    .boxed(),
                Space::new().width(10).boxed(),
                column![
                    text(t("monitor_disks")).size(13).color(OryxisColors::t().text_secondary),
                    Space::new().height(2),
                    text(t("monitor_disks_desc")).size(11).color(OryxisColors::t().text_muted),
                ]
                .width(Length::Fill)
                .boxed(),
                Space::new().width(8).boxed(),
                picker,
                add,
            ])
            .align_y(iced::Alignment::Center),
        ];

        if custom {
            // Same static-id limitation as the env-var / port-forward
            // rows: the pattern inputs stay mouse-only and the remove
            // button is the row's keyboard stop.
            for (i, mount) in self.vaults.cur().editor_form.monitor_disks.iter().enumerate() {
                let idx = i;
                block = block.push(Space::new().height(8).boxed());
                block = block.push(
                    dir_row(vec![
                        text_input("/data", mount).size(crate::widgets::FIELD_TEXT_SIZE)
                            .on_input(move |v| {
                                Message::Editor(EditorMessage::EditorMonitorDiskChanged(idx, v))
                            })
                            .padding(6)
                            .width(Length::Fill)
                            .style(crate::widgets::rounded_input_style)
                            .align_x(dir_align_x())
                            .boxed(),
                        self.panel_nav_slot(
                            crate::keynav::RowAction::activate(Message::Editor(
                                EditorMessage::EditorRemoveMonitorDisk(idx),
                            )),
                            4.0,
                            button(text("\u{00D7}").size(11).color(OryxisColors::t().error))
                                .on_press(Message::Editor(EditorMessage::EditorRemoveMonitorDisk(
                                    idx,
                                )))
                                .style(|_, status| button::Style {
                                    background: match status {
                                        button::Status::Hovered | button::Status::Pressed => {
                                            Some(Background::Color(OryxisColors::t().bg_hover))
                                        }
                                        _ => None,
                                    },
                                    border: Border {
                                        radius: Radius::from(4.0),
                                        ..Default::default()
                                    },
                                    text_color: OryxisColors::t().error,
                                    ..Default::default()
                                })
                                .padding(Padding { top: 2.0, right: 4.0, bottom: 2.0, left: 4.0 })
                                .boxed(),
                        ),
                    ])
                    .align_y(iced::Alignment::Center)
                    .spacing(4).boxed(),
                );
            }
        }

        container(block)
            .padding(Padding { top: 8.0, right: 0.0, bottom: 8.0, left: 0.0 })
            .boxed()
    }

    pub(super) fn hp_rd_block(&self, is_rd: bool) -> Element<'_, Message> {
        use oryxis_core::models::connection::ConnectionProtocol as Proto;
        // Remote-desktop rows (RemoteDesktop hosts only): the kind picker
        // (RDP/VNC) and the SSH gateway to tunnel through (or Direct). The
        // endpoint (host/port) and login (username/password) reuse the
        // shared fields above.
        let rd_block: Element<'_, Message> = if is_rd {
            use oryxis_core::models::remote_desktop::{RemoteDesktopClientMode, RemoteDesktopKind};
            let client_label = |choice: &Option<RemoteDesktopClientMode>| {
                t(match choice {
                    None => "remote_desktop_client_default",
                    Some(mode) => crate::remote_desktop::client_mode_label_key(*mode),
                })
                .to_string()
            };
            let client_row = panel_option_row(
                iced_fonts::lucide::monitor(),
                t("remote_desktop_client"),
                self.panel_nav_slot(
                    crate::keynav::RowAction::input(iced::widget::Id::new("editor-pick-rd-client")),
                    crate::widgets::INPUT_RADIUS,
                    pick_list(
                        Some(self.vaults.cur().editor_form.rd_options.client_override()),
                        vec![
                            None,
                            Some(RemoteDesktopClientMode::Embedded),
                            Some(RemoteDesktopClientMode::System),
                        ],
                        client_label,
                    ).text_size(crate::widgets::FIELD_TEXT_SIZE)
                    .on_select(|v| Message::Editor(EditorMessage::EditorRdClientChanged(v)))
                    .id(iced::widget::Id::new("editor-pick-rd-client"))
                    .on_open(Message::Navigation(NavigationMessage::PickOpenChanged(true)))
                    .on_close(Message::Navigation(NavigationMessage::PickOpenChanged(false)))
                    .width(200)
                    .padding(10)
                    .style(crate::widgets::rounded_pick_list_style)
                    .boxed(),
                ),
            );
            let kind_row = panel_option_row(
                iced_fonts::lucide::monitor_smartphone(),
                t("remote_desktop_kind"),
                self.panel_nav_slot(
                    crate::keynav::RowAction::input(iced::widget::Id::new("editor-pick-rd-kind")),
                    crate::widgets::INPUT_RADIUS,
                    pick_list(
                        Some(self.vaults.cur().editor_form.rd_kind),
                        vec![RemoteDesktopKind::Rdp, RemoteDesktopKind::Vnc],
                        |k: &RemoteDesktopKind| k.to_string(),
                    ).text_size(crate::widgets::FIELD_TEXT_SIZE)
                    .on_select(|v| Message::Editor(EditorMessage::EditorRdKindChanged(v)))
                    .id(iced::widget::Id::new("editor-pick-rd-kind"))
                    .on_open(Message::Navigation(NavigationMessage::PickOpenChanged(true)))
                    .on_close(Message::Navigation(NavigationMessage::PickOpenChanged(false)))
                    .width(120)
                    .padding(10)
                    .style(crate::widgets::rounded_pick_list_style)
                    .boxed(),
                ),
            );
            // Gateway: `None` = Direct, else an SSH host to tunnel through.
            let gw_options: Vec<Option<uuid::Uuid>> = std::iter::once(None)
                .chain(
                    self.vaults.cur().connections
                        .iter()
                        .filter(|c| c.protocol == Proto::Ssh)
                        .map(|c| Some(c.id)),
                )
                .collect();
            let gw_labels: std::collections::HashMap<Option<uuid::Uuid>, String> =
                std::iter::once((None, t("remote_desktop_direct").to_string()))
                    .chain(
                        self.vaults.cur().connections
                            .iter()
                            .filter(|c| c.protocol == Proto::Ssh)
                            .map(|c| (Some(c.id), c.label.clone())),
                    )
                    .collect();
            let gw_row = panel_option_row(
                iced_fonts::lucide::route(),
                t("remote_desktop_gateway"),
                self.panel_nav_slot(
                    crate::keynav::RowAction::input(iced::widget::Id::new("editor-pick-rd-gateway")),
                    crate::widgets::INPUT_RADIUS,
                    pick_list(
                        Some(self.vaults.cur().editor_form.rd_gateway_id),
                        gw_options,
                        move |id: &Option<uuid::Uuid>| {
                            gw_labels.get(id).cloned().unwrap_or_default()
                        },
                    ).text_size(crate::widgets::FIELD_TEXT_SIZE)
                    .on_select(|v| Message::Editor(EditorMessage::EditorRdGatewayChanged(v)))
                    .id(iced::widget::Id::new("editor-pick-rd-gateway"))
                    .on_open(Message::Navigation(NavigationMessage::PickOpenChanged(true)))
                    .on_close(Message::Navigation(NavigationMessage::PickOpenChanged(false)))
                    .width(200)
                    .padding(10)
                    .style(crate::widgets::rounded_pick_list_style)
                    .boxed(),
                ),
            );
            // Wake-on-LAN MAC: waking the workstation before an RDP/VNC
            // connect is the classic use, so RD hosts get the row too
            // (built here so it keynav-records inside the RD block).
            let mac_row = self.hp_row_mac_address(true);
            // What the embedded client shares with the desktop: the
            // clipboard for both kinds, the rest RDP's alone.
            // A host pinned to the system client never opens the embedded
            // one, so its options would only mislead: hide them (the saved
            // values stay). A host that follows the device default keeps
            // them, since another device's default may be the embedded
            // client.
            let rdp = self.vaults.cur().editor_form.rd_kind == RemoteDesktopKind::Rdp;
            let options = if self.vaults.cur().editor_form.rd_options.client_override()
                == Some(RemoteDesktopClientMode::System)
            {
                empty()
            } else {
                self.hp_rdp_options(rdp)
            };
            column![
                client_row,
                text(t("remote_desktop_client_desc")).size(11).color(OryxisColors::t().text_muted),
                Space::new().height(ROW_GAP),
                kind_row,
                Space::new().height(ROW_GAP),
                gw_row,
                Space::new().height(ROW_GAP),
                mac_row,
                options
            ].boxed()
        } else {
            empty()
        };
        rd_block
    }

    /// The embedded client's per-host options: one row per thing shared
    /// with the desktop. The clipboard for both kinds; then, in one
    /// always-pushed slot, RDP's rows (sound, drive, enterprise login) or
    /// VNC's (picture, sound, view only, shared, xvp target).
    fn hp_rdp_options(&self, rdp: bool) -> Element<'_, Message> {
        let options = &self.vaults.cur().editor_form.rd_options;
        let msg = Message::Editor(EditorMessage::EditorToggleRdClipboard);
        let clipboard = self.panel_nav_slot(
            crate::keynav::RowAction::activate(msg.clone()),
            8.0,
            panel_option_row(
                iced_fonts::lucide::clipboard(),
                t("remote_desktop_share_clipboard"),
                super::basics::hp_toggle_button(options.clipboard_enabled(), msg),
            ),
        );
        use oryxis_core::models::remote_desktop::RemoteAudioMode;
        let audio_label = |mode: &RemoteAudioMode| {
            t(match mode {
                RemoteAudioMode::Here => "remote_desktop_audio_here",
                RemoteAudioMode::OnServer => "remote_desktop_audio_server",
                RemoteAudioMode::Off => "remote_desktop_audio_off",
            })
            .to_string()
        };
        let audio = panel_option_row(
            iced_fonts::lucide::volume_two(),
            t("remote_desktop_audio"),
            self.panel_nav_slot(
                crate::keynav::RowAction::input(iced::widget::Id::new("editor-pick-rd-audio")),
                crate::widgets::INPUT_RADIUS,
                pick_list(Some(options.audio()), RemoteAudioMode::ALL.to_vec(), audio_label).text_size(crate::widgets::FIELD_TEXT_SIZE)
                    .on_select(|v| Message::Editor(EditorMessage::EditorRdAudioChanged(v)))
                    .id(iced::widget::Id::new("editor-pick-rd-audio"))
                    .on_open(Message::Navigation(NavigationMessage::PickOpenChanged(true)))
                    .on_close(Message::Navigation(NavigationMessage::PickOpenChanged(false)))
                    .width(200)
                    .padding(10)
                    .style(crate::widgets::rounded_pick_list_style)
                    .boxed(),
            ),
        );
        let rdp_rows: Element<'_, Message> = if rdp {
            let folder = self.hp_rdp_folder_row();
            let login = self.hp_rdp_login_rows();
            column![Space::new().height(ROW_GAP), audio, Space::new().height(ROW_GAP), folder, Space::new().height(ROW_GAP), login]
                .boxed()
        } else {
            self.hp_vnc_rows(audio)
        };
        container(column![clipboard, rdp_rows].width(Length::Fill))
            .padding(Padding { top: 4.0, right: 0.0, bottom: 0.0, left: 0.0 })
            .boxed()
    }

    /// A VNC host's own rows: the picture asked for, the sound (QEMU
    /// streams it: here, or not taken), view only, a shared session, a
    /// Mac's own mode, and the machine behind an xvp proxy.
    fn hp_vnc_rows<'a>(&'a self, audio: Element<'a, Message>) -> Element<'a, Message> {
        use oryxis_core::models::remote_desktop::RemoteQuality;
        let c = OryxisColors::t();
        let options = &self.vaults.cur().editor_form.rd_options;
        let quality_label = |quality: &RemoteQuality| {
            t(match quality {
                RemoteQuality::Auto => "remote_desktop_quality_auto",
                RemoteQuality::Lossless => "remote_desktop_quality_lossless",
                RemoteQuality::Low => "remote_desktop_quality_low",
                RemoteQuality::Video => "remote_desktop_quality_video",
            })
            .to_string()
        };
        let quality = panel_option_row(
            iced_fonts::lucide::image(),
            t("remote_desktop_quality"),
            self.panel_nav_slot(
                crate::keynav::RowAction::input(iced::widget::Id::new("editor-pick-vnc-quality")),
                crate::widgets::INPUT_RADIUS,
                pick_list(Some(options.quality()), RemoteQuality::ALL.to_vec(), quality_label).text_size(crate::widgets::FIELD_TEXT_SIZE)
                    .on_select(|v| Message::Editor(EditorMessage::EditorRdQualityChanged(v)))
                    .id(iced::widget::Id::new("editor-pick-vnc-quality"))
                    .on_open(Message::Navigation(NavigationMessage::PickOpenChanged(true)))
                    .on_close(Message::Navigation(NavigationMessage::PickOpenChanged(false)))
                    .width(200)
                    .padding(10)
                    .style(crate::widgets::rounded_pick_list_style)
                    .boxed(),
            ),
        );
        let view_only_msg = Message::Editor(EditorMessage::EditorToggleRdViewOnly);
        let view_only = self.panel_nav_slot(
            crate::keynav::RowAction::activate(view_only_msg.clone()),
            8.0,
            panel_option_row(
                iced_fonts::lucide::eye(),
                t("remote_desktop_view_only"),
                super::basics::hp_toggle_button(options.view_only(), view_only_msg),
            ),
        );
        let shared_msg = Message::Editor(EditorMessage::EditorToggleRdShared);
        let shared = self.panel_nav_slot(
            crate::keynav::RowAction::activate(shared_msg.clone()),
            8.0,
            panel_option_row(
                iced_fonts::lucide::users(),
                t("remote_desktop_shared_session"),
                super::basics::hp_toggle_button(options.shared(), shared_msg),
            ),
        );
        let apple_msg = Message::Editor(EditorMessage::EditorToggleRdAppleMode);
        let apple_mode = column![
            self.panel_nav_slot(
                crate::keynav::RowAction::activate(apple_msg.clone()),
                8.0,
                panel_option_row(
                    iced_fonts::lucide::laptop(),
                    t("remote_desktop_apple_mode"),
                    super::basics::hp_toggle_button(options.apple_mode(), apple_msg),
                ),
            ),
            text(t("remote_desktop_apple_mode_desc")).size(11).color(c.text_muted),
        ]
        .spacing(2);
        let target_input = self.panel_nav_slot(
            crate::keynav::RowAction::input(iced::widget::Id::new("editor-vnc-xvp-target")),
            10.0,
            // An example name, not a translatable string (the MAC row's rule).
            text_input("vm-1", options.xvp_target.as_deref().unwrap_or_default()).size(crate::widgets::FIELD_TEXT_SIZE)
                .id(iced::widget::Id::new("editor-vnc-xvp-target"))
                .on_input(|v| Message::Editor(EditorMessage::EditorRdXvpTargetChanged(v)))
                .on_submit_maybe(self.hp_submit())
                .padding(6)
                .width(170)
                .style(crate::widgets::rounded_input_style)
                .align_x(dir_align_x())
                .boxed(),
        );
        let target = column![
            panel_option_row(iced_fonts::lucide::server(), t("remote_desktop_xvp_target"), target_input),
            text(t("remote_desktop_xvp_target_desc")).size(11).color(c.text_muted),
        ]
        .spacing(2);
        column![
            Space::new().height(ROW_GAP),
            quality,
            Space::new().height(ROW_GAP),
            audio,
            Space::new().height(ROW_GAP),
            view_only,
            Space::new().height(ROW_GAP),
            shared,
            Space::new().height(ROW_GAP),
            apple_mode,
            Space::new().height(ROW_GAP),
            target,
        ]
        .boxed()
    }

    /// How the desktop is reached and the login checked: the Remote
    /// Desktop Gateway and the login it takes, NTLM or Kerberos, and the
    /// KDC. The gateway's login picker and the KDC field come and go,
    /// each in an always-pushed slot (the tree keeps its shape), the KDC
    /// field last.
    fn hp_rdp_login_rows(&self) -> Element<'_, Message> {
        use oryxis_core::models::remote_desktop::RemoteLoginMode;
        let c = OryxisColors::t();
        let options = &self.vaults.cur().editor_form.rd_options;
        let pick = |id: &'static str, element: Element<'static, Message>| {
            self.panel_nav_slot(crate::keynav::RowAction::input(iced::widget::Id::new(id)), crate::widgets::INPUT_RADIUS, element)
        };
        let gateway_input = self.panel_nav_slot(
            crate::keynav::RowAction::input(iced::widget::Id::new("editor-rd-gateway-endpoint")),
            10.0,
            // Example addresses, not translatable strings (the MAC row's rule).
            text_input("gateway.example.com", options.rd_gateway.as_deref().unwrap_or_default()).size(crate::widgets::FIELD_TEXT_SIZE)
                .id(iced::widget::Id::new("editor-rd-gateway-endpoint"))
                .on_input(|v| Message::Editor(EditorMessage::EditorRdGatewayEndpointChanged(v)))
                .on_submit_maybe(self.hp_submit())
                .padding(6)
                .width(170)
                .style(crate::widgets::rounded_input_style)
                .align_x(dir_align_x())
                .boxed(),
        );
        let gateway = column![
            panel_option_row(iced_fonts::lucide::shield(), t("remote_desktop_rd_gateway"), gateway_input),
            text(t("remote_desktop_rd_gateway_desc")).size(11).color(c.text_muted),
        ]
        .spacing(2);
        // Whose login the gateway takes: the host's, or a saved identity.
        let gateway_login: Element<'_, Message> = if options.rd_gateway_endpoint().is_some() {
            let identities = &self.vaults.cur().identities;
            let choices: Vec<Option<uuid::Uuid>> =
                std::iter::once(None).chain(identities.iter().map(|i| Some(i.id))).collect();
            let labels: std::collections::HashMap<Option<uuid::Uuid>, String> =
                std::iter::once((None, t("remote_desktop_rd_gateway_same_login").to_string()))
                    .chain(identities.iter().map(|i| (Some(i.id), i.label.clone())))
                    .collect();
            // A dangling id shows as the host's login, which is what the
            // dial does with it.
            let current = options.rd_gateway_identity.filter(|id| identities.iter().any(|i| i.id == *id));
            column![
                Space::new().height(ROW_GAP),
                panel_option_row(
                    iced_fonts::lucide::user(),
                    t("remote_desktop_rd_gateway_login"),
                    pick(
                        "editor-pick-rd-gateway-login",
                        pick_list(Some(current), choices, move |id: &Option<uuid::Uuid>| labels.get(id).cloned().unwrap_or_default()).text_size(crate::widgets::FIELD_TEXT_SIZE)
                            .on_select(|v| Message::Editor(EditorMessage::EditorRdGatewayIdentityChanged(v)))
                            .id(iced::widget::Id::new("editor-pick-rd-gateway-login"))
                            .on_open(Message::Navigation(NavigationMessage::PickOpenChanged(true)))
                            .on_close(Message::Navigation(NavigationMessage::PickOpenChanged(false)))
                            .width(200)
                            .padding(10)
                            .style(crate::widgets::rounded_pick_list_style)
                            .boxed(),
                    ),
                ),
            ]
            .boxed()
        } else {
            empty()
        };
        let mode_label = |mode: &RemoteLoginMode| {
            t(match mode {
                RemoteLoginMode::Ntlm => "remote_desktop_login_ntlm",
                RemoteLoginMode::Kerberos => "remote_desktop_login_kerberos",
                RemoteLoginMode::Entra => "remote_desktop_login_entra",
            })
            .to_string()
        };
        let mode = panel_option_row(
            iced_fonts::lucide::key_round(),
            t("remote_desktop_login_mode"),
            pick(
                "editor-pick-rd-login",
                pick_list(Some(options.login_mode()), RemoteLoginMode::ALL.to_vec(), mode_label).text_size(crate::widgets::FIELD_TEXT_SIZE)
                    .on_select(|v| Message::Editor(EditorMessage::EditorRdLoginModeChanged(v)))
                    .id(iced::widget::Id::new("editor-pick-rd-login"))
                    .on_open(Message::Navigation(NavigationMessage::PickOpenChanged(true)))
                    .on_close(Message::Navigation(NavigationMessage::PickOpenChanged(false)))
                    .width(200)
                    .padding(10)
                    .style(crate::widgets::rounded_pick_list_style)
                    .boxed(),
            ),
        );
        let kdc: Element<'_, Message> = if options.login_mode() == RemoteLoginMode::Kerberos {
            let input = self.panel_nav_slot(
                crate::keynav::RowAction::input(iced::widget::Id::new("editor-rd-kdc")),
                10.0,
                text_input("kdc.example.com", options.kdc.as_deref().unwrap_or_default()).size(crate::widgets::FIELD_TEXT_SIZE)
                    .id(iced::widget::Id::new("editor-rd-kdc"))
                    .on_input(|v| Message::Editor(EditorMessage::EditorRdKdcChanged(v)))
                    .on_submit_maybe(self.hp_submit())
                    .padding(6)
                    .width(170)
                    .style(crate::widgets::rounded_input_style)
                    .align_x(dir_align_x())
                    .boxed(),
            );
            column![
                Space::new().height(ROW_GAP),
                panel_option_row(iced_fonts::lucide::server(), t("remote_desktop_kdc"), input),
                text(t("remote_desktop_kdc_desc")).size(11).color(c.text_muted),
            ]
            .spacing(2)
            .boxed()
        } else if options.login_mode() == RemoteLoginMode::Entra {
            // Same slot, no input: what an Entra login needs of the host.
            text(t("remote_desktop_entra_desc")).size(11).color(c.text_muted).boxed()
        } else {
            empty()
        };
        column![gateway, gateway_login, Space::new().height(ROW_GAP), mode, kdc].boxed()
    }

    /// The folder this device shares with the host (drive redirection):
    /// its name (or a dash), Choose… and a clear ×, built always (inert
    /// without a folder) so the row keeps its shape; the hint under it
    /// says the desktop can change what is in it and that the choice is
    /// this device's.
    fn hp_rdp_folder_row(&self) -> Element<'_, Message> {
        let c = OryxisColors::t();
        let form = &self.vaults.cur().editor_form;
        let shared = form.rd_folder.clone();
        // Always the same wrapper (the tree keeps its shape): the full
        // path, or what an empty value means, on hover.
        let (label, tip, color) = match &shared {
            Some(folder) => (crate::rdp_folders::folder_label(folder), folder.display().to_string(), c.text_primary),
            None => ("\u{2014}".to_owned(), t("remote_desktop_folder_none").to_string(), c.text_muted),
        };
        let current = crate::views::terminal::icon_tooltip_owned(text(label).size(12).color(color).boxed(), tip);
        let pick_msg = Message::Editor(EditorMessage::EditorRdFolderPick);
        let pick = button(
            container(text(t("remote_desktop_folder_choose")).size(11).color(c.text_primary))
                .padding(Padding { top: 4.0, right: 10.0, bottom: 4.0, left: 10.0 }),
        )
        .on_press(pick_msg.clone())
        .style(|_, status| button::Style {
            background: Some(Background::Color(match status {
                BtnStatus::Hovered | BtnStatus::Pressed => OryxisColors::t().bg_hover,
                _ => OryxisColors::t().bg_selected,
            })),
            border: Border { radius: Radius::from(6.0), ..Default::default() },
            ..Default::default()
        })
        .boxed();
        let pick = self.panel_nav_slot(crate::keynav::RowAction::activate(pick_msg), 6.0, pick);
        let has_folder = shared.is_some();
        let clear_msg = Message::Editor(EditorMessage::EditorRdFolderClear);
        let clear = button(
            container(iced_fonts::lucide::x().size(11).color(if has_folder { c.text_muted } else { Color::TRANSPARENT }))
                .padding(Padding { top: 5.0, right: 7.0, bottom: 5.0, left: 7.0 }),
        )
        .on_press_maybe(has_folder.then_some(clear_msg.clone()))
        .style(move |_, status| button::Style {
            background: Some(Background::Color(match status {
                BtnStatus::Hovered | BtnStatus::Pressed if has_folder => OryxisColors::t().bg_hover,
                _ => Color::TRANSPARENT,
            })),
            border: Border { radius: Radius::from(6.0), ..Default::default() },
            ..Default::default()
        })
        .boxed();
        let clear = if has_folder {
            self.panel_nav_slot(
                crate::keynav::RowAction::activate(clear_msg),
                6.0,
                crate::views::terminal::icon_tooltip(clear, t("remote_desktop_folder_clear")),
            )
        } else {
            crate::widgets::select_ring_opt(clear, 6.0, None)
        };
        let control: Element<'_, Message> =
            dir_row(vec![current, Space::new().width(10).boxed(), pick, Space::new().width(4).boxed(), clear])
                .align_y(iced::Alignment::Center)
                .boxed();
        column![
            panel_option_row(iced_fonts::lucide::folder_open(), t("remote_desktop_folder"), control),
            text(t("remote_desktop_folder_desc")).size(11).color(c.text_muted),
        ]
        .spacing(2)
        .boxed()
    }

    pub(super) fn hp_env_items(&self, is_ssh: bool) -> Element<'_, Message> {
        // ── Section: Environment Variables ──
        let env_items: Element<'_, Message> = if is_ssh {
        let mut env_items = column![
            dir_row(vec![
                iced_fonts::lucide::variable().size(14).color(OryxisColors::t().text_muted).boxed(),
                Space::new().width(10).boxed(),
                column![
                    text(t("env_vars")).size(13).color(OryxisColors::t().text_secondary),
                    Space::new().height(2),
                    text(t("env_vars_desc")).size(11).color(OryxisColors::t().text_muted),
                ].width(Length::Fill).boxed(),
                Space::new().width(8).boxed(),
                self.panel_nav_slot(
                    crate::keynav::RowAction::activate(Message::Editor(EditorMessage::EditorAddEnvVar)),
                    4.0,
                    button(text("+").size(14).color(OryxisColors::t().text_primary))
                        .on_press(Message::Editor(EditorMessage::EditorAddEnvVar))
                        .style(|_, _| button::Style {
                            background: Some(Background::Color(OryxisColors::t().bg_hover)),
                            border: Border { radius: Radius::from(4.0), ..Default::default() },
                            text_color: OryxisColors::t().text_primary,
                            ..Default::default()
                        })
                        .padding(Padding { top: 2.0, right: 8.0, bottom: 2.0, left: 8.0 })
                        .boxed(),
                ),
            ]).align_y(iced::Alignment::Center),
        ];

        for (i, e) in self.vaults.cur().editor_form.env_vars.iter().enumerate() {
            let idx = i;
            env_items = env_items.push(Space::new().height(8).boxed());
            // Same static-id limitation as the port-forward rows: the
            // key/value inputs stay mouse-only, the remove button is
            // the keyboard row.
            env_items = env_items.push(
                dir_row(vec![
                    text_input("LC_EXAMPLE", &e.key).size(crate::widgets::FIELD_TEXT_SIZE)
                        .on_input(move |v| Message::Editor(EditorMessage::EditorEnvVarKeyChanged(idx, v)))
                        .padding(6)
                        .width(Length::FillPortion(2))
                        .style(crate::widgets::rounded_input_style).align_x(dir_align_x())
                        .boxed(),
                    text("=").size(12).color(OryxisColors::t().text_muted).boxed(),
                    text_input(crate::i18n::t("env_value_placeholder"), &e.value).size(crate::widgets::FIELD_TEXT_SIZE)
                        .on_input(move |v| Message::Editor(EditorMessage::EditorEnvVarValueChanged(idx, v)))
                        .padding(6)
                        .width(Length::FillPortion(3))
                        .style(crate::widgets::rounded_input_style).align_x(dir_align_x())
                        .boxed(),
                    self.panel_nav_slot(
                        crate::keynav::RowAction::activate(Message::Editor(EditorMessage::EditorRemoveEnvVar(idx))),
                        4.0,
                        button(text("\u{00D7}").size(11).color(OryxisColors::t().error))
                            .on_press(Message::Editor(EditorMessage::EditorRemoveEnvVar(idx)))
                            .style(|_, _| button::Style {
                                background: None,
                                border: Border::default(),
                                text_color: OryxisColors::t().error,
                                ..Default::default()
                            })
                            .padding(Padding { top: 2.0, right: 4.0, bottom: 2.0, left: 4.0 })
                            .boxed(),
                    ),
                ]).align_y(iced::Alignment::Center).spacing(4).boxed(),
            );
        }
        env_items.boxed()
        } else {
            empty()
        };
        env_items
    }

    pub(super) fn hp_startup_block(&self, is_ssh: bool) -> Element<'_, Message> {
        // Initial command / snippet (Terminal), sent to the shell right
        // after the session opens. Universal (keystrokes), so it lives in
        // the universal Terminal section, not the SSH block.
        // Forced-selection searchable combo: the None / Custom sentinels
        // and snippet labels (options built once in
        // `rebuild_editor_combos`). Picking commits via
        // EditorStartupChoiceChanged; typing only filters (no on_input,
        // so there is no free-text path). The current choice's label
        // seeds the selection (and doubles as the focused placeholder).
        let startup_block: Element<'_, Message> = if is_ssh {
        let startup_selected = self.editor_startup_label();
        // Keyboard row: Left/Right cycle None / Custom / snippet labels.
        let (startup_prev, startup_next) = crate::keynav::slots::cycle_pair(
            self.vaults.cur().editor_startup_combo.options(),
            &startup_selected,
            |v| Message::Editor(EditorMessage::EditorStartupChoiceChanged(v)),
        );
        let startup_picker: Element<'_, Message> = self.panel_nav_slot(
            crate::keynav::RowAction::picker(startup_prev, startup_next),
            10.0,
            iced::widget::combo_box(
                &self.vaults.cur().editor_startup_combo,
                // Owned placeholder (frame-local String); see auth.rs.
                startup_selected.clone(),
                Some(&startup_selected),
                |v| Message::Editor(EditorMessage::EditorStartupChoiceChanged(v)),
            ).size(crate::widgets::FIELD_TEXT_SIZE)
            .on_open(Message::Editor(EditorMessage::EditorStartupComboOpened))
            // Restores the committed pick on blur; see auth.rs.
            .on_close(Message::NoOp)
            .padding(10)
            .input_style(crate::widgets::rounded_input_style)
            .menu_style(crate::widgets::combo_menu_style)
            .width(Length::Fill)
            .boxed(),
        );

        let mut startup_block = column![
            text(t("initial_command_label"))
                .size(12)
                .color(OryxisColors::t().text_muted),
            Space::new().height(8),
            startup_picker,
        ];
        if matches!(self.vaults.cur().editor_startup_choice, crate::state::StartupChoice::Custom) {
            startup_block = startup_block.push(Space::new().height(8).boxed()).push(
                // Multi-line, auto-grows with content; container caps the
                // height (~8 lines) and then it scrolls internally. Supports
                // multi-command scripts (one command per line).
                self.panel_nav_slot(
                    crate::keynav::RowAction::input(iced::widget::Id::new("editor-initial-command")),
                    10.0,
                    container(
                        text_editor(&self.vaults.cur().editor_initial_command)
                            .id(iced::widget::Id::new("editor-initial-command"))
                            .placeholder(t("initial_command_ph"))
                            .on_action(|v| Message::Editor(EditorMessage::EditorInitialCommandChanged(v)))
                            .padding(10)
                            .height(Length::Shrink)
                            .style(crate::widgets::rounded_editor_style),
                    )
                    .height(Length::Shrink.max(200.0))
                    .boxed(),
                ),
            );
        }
        startup_block.boxed()
        } else {
            empty()
        };
        startup_block
    }
}
