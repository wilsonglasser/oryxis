//! Settings -> MCP Server section view: the server toggles, a card
//! saying which AI clients already have Oryxis with the button that
//! opens the "Connect a client" dialog, and that dialog (the client
//! list with logos, installed first, and the selected client's setup by
//! hand: token, snippet, path, vault password).

use super::*;
use iced::widget::column;

use crate::mcp::{client_path_hint, client_path_hint_short, mcp_config_snippet_display, token_mask};
use crate::mcp_clients::McpClient;

impl Oryxis {
    /// Standalone MCP Server settings section: the server and its
    /// opt-ins, then the "Connect a client" card.
    pub(super) fn view_settings_mcp(&self) -> Element<'_, Message> {
        // Keyboard rows are recorded in visual order.
        self.keynav_settings_reset();
        // The MCP plugin is managed (installed / updated) from the
        // Plugins screen; the server's own on/off lives here.
        let mcp_col = column![
            self.nav_toggle_row(
                crate::i18n::t("mcp_server"),
                self.vaults.cur().mcp.server_enabled,
                Message::Mcp(McpMessage::ToggleMcpServer),
            ),
            text(crate::i18n::t("mcp_server_desc")).size(11).color(OryxisColors::t().text_muted),
            Space::new().height(12),
            // The write opt-in: the server reads the setting per call, so
            // flipping it needs no restart on either side.
            self.nav_toggle_row(
                crate::i18n::t("mcp_allow_writes"),
                self.vaults.cur().mcp.allow_writes,
                Message::Mcp(McpMessage::ToggleMcpAllowWrites),
            ),
            text(crate::i18n::t("mcp_allow_writes_desc")).size(11).color(OryxisColors::t().text_muted),
            Space::new().height(12),
            // The transfer opt-in, read per call like the write one: the
            // tool reads this computer's disk, which a chat client may have
            // no other way to do.
            self.nav_toggle_row(
                crate::i18n::t("mcp_allow_transfers"),
                self.vaults.cur().mcp.allow_transfers,
                Message::Mcp(McpMessage::ToggleMcpAllowTransfers),
            ),
            text(crate::i18n::t("mcp_allow_transfers_desc")).size(11).color(OryxisColors::t().text_muted),
            Space::new().height(12),
            // The download opt-in, its own because the tool WRITES this
            // computer's disk: a file saved where a shell reads it is code
            // run here, which uploads never could do.
            self.nav_toggle_row(
                crate::i18n::t("mcp_allow_downloads"),
                self.vaults.cur().mcp.allow_downloads,
                Message::Mcp(McpMessage::ToggleMcpAllowDownloads),
            ),
            text(crate::i18n::t("mcp_allow_downloads_desc")).size(11).color(OryxisColors::t().text_muted),
        ];

        let page = column![
            panel_section(mcp_col),
            Space::new().height(24),
            mcp_connect_card(self),
            Space::new().height(24),
        ]
        .width(Length::Fill)
        .align_x(dir_align_x());

        scrollable(
            container(page)
                .padding(Padding { top: 24.0, right: 24.0, bottom: 24.0, left: 24.0 }),
        )
        // Stable id so the keyboard router can keep the selected row
        // in view.
        .id(iced::widget::Id::new("settings-mcp-scroll"))
        .on_scroll(|s| Message::Settings(SettingsMessage::SectionScrolled(s.viewport.relative_offset().y)))
        .height(Length::Fill)
        .boxed()
    }
}

/// The client's logo: its brand mark where one is bundled, else the
/// closest generic glyph (Codex: OpenAI has no mark in Simple Icons).
pub(super) fn client_logo<'a>(client: McpClient, size: f32) -> Element<'a, Message> {
    if let Some((icon, color)) = crate::os_icon::ai_brand_icon(client.brand_key(), OryxisColors::t().text_primary) {
        return icon.view(size, color);
    }
    let glyph = match client {
        McpClient::Codex => iced_fonts::lucide::code_xml(),
        _ => iced_fonts::lucide::bot(),
    };
    glyph.size(size).color(OryxisColors::t().text_primary).boxed()
}

/// The logo in a fixed square, so names line up whatever the mark's
/// proportions.
fn logo_box<'a>(logo: Element<'a, Message>, side: f32) -> Element<'a, Message> {
    container(logo)
        .width(side)
        .height(side)
        .center_x(side)
        .center_y(side)
        .boxed()
}

/// The card on the MCP page: which clients already have Oryxis (their
/// logos and names) and the button that opens the dialog.
fn mcp_connect_card(app: &Oryxis) -> Element<'_, Message> {
    let mcp = &app.vaults.cur().mcp;
    let mut col = column![
        text(crate::i18n::t("mcp_connect_title")).size(15).color(OryxisColors::t().text_primary),
        Space::new().height(4),
        text(crate::i18n::t("mcp_connect_desc")).size(12).color(OryxisColors::t().text_secondary),
        Space::new().height(14),
    ]
    .width(Length::Fill)
    .align_x(dir_align_x());

    let status: Element<'_, Message> = if mcp.installed.is_empty() {
        text(if mcp.detecting {
            crate::i18n::t("mcp_client_detecting")
        } else {
            crate::i18n::t("mcp_installed_none")
        })
        .size(12)
        .color(OryxisColors::t().text_muted)
        .boxed()
    } else {
        let mut items: Vec<Element<'_, Message>> = vec![
            iced_fonts::lucide::circle_check().size(13).color(OryxisColors::t().success).boxed(),
            Space::new().width(6).boxed(),
            text(crate::i18n::t("mcp_installed_in")).size(12).color(OryxisColors::t().text_secondary).boxed(),
        ];
        // Same order as the dialog lists them.
        for c in McpClient::ALL.into_iter().filter(|c| mcp.installed.contains(c)) {
            items.push(Space::new().width(12).boxed());
            items.push(logo_box(client_logo(c, 14.0), 16.0));
            items.push(Space::new().width(5).boxed());
            items.push(text(c.name()).size(12).color(OryxisColors::t().text_primary).boxed());
        }
        dir_row(items).align_y(iced::Alignment::Center).wrap().boxed()
    };

    let open_btn = styled_button(
        crate::i18n::t("mcp_connect_open"),
        Message::Mcp(McpMessage::OpenMcpConnect),
        OryxisColors::t().accent,
    );
    col = col.push(
        dir_row(vec![
            container(status).width(Length::Fill).boxed(),
            Space::new().width(12).boxed(),
            app.settings_nav_slot_labeled(
                crate::i18n::t("mcp_connect_title"),
                crate::keynav::RowAction::activate(Message::Mcp(McpMessage::OpenMcpConnect)),
                6.0,
                open_btn,
            ),
        ])
        .align_y(iced::Alignment::Center)
        .boxed(),
    );
    panel_section(col)
}

/// A small outlined action button (Install / Copy on a client row).
fn row_action_btn<'a>(label: String, color: Color, msg: Option<Message>) -> Element<'a, Message> {
    button(
        container(text(label).size(12).color(color))
            .padding(Padding { top: 5.0, right: 14.0, bottom: 5.0, left: 14.0 }),
    )
    .on_press_maybe(msg)
    .style(move |_, status| {
        let bg = match status {
            BtnStatus::Hovered => Color { a: 0.12, ..color },
            BtnStatus::Pressed => Color { a: 0.2, ..color },
            _ => OryxisColors::t().bg_hover,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            border: Border { radius: Radius::from(6.0), color: OryxisColors::t().border, width: 1.0 },
            ..Default::default()
        }
    })
    .boxed()
}

/// Where a client stands for the current target, which decides its
/// group, its place in it and its action.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ClientState {
    /// Its config already carries the `oryxis` entry.
    Installed,
    /// Found on this computer, not set up yet.
    Detected,
    /// Not found here.
    Missing,
}

/// One client on the "Connect a client" list: logo, name and where its
/// config lives, then its state and action. An installed client says so
/// and offers Reinstall (a new token or vault password needs a rewrite);
/// a detected one gets Install (it writes into the client's own file);
/// the rest say "Not found" and offer Copy. Clicking the row itself
/// opens the client's setup under the list.
fn client_row<'a>(app: &'a Oryxis, client: McpClient, state: ClientState) -> Element<'a, Message> {
    let mcp = &app.vaults.cur().mcp;
    let selected = mcp.show_info && mcp.client == client;
    let path = client_path_hint_short(client, mcp.target_wsl, &mcp.wsl_markers);
    let subtitle = if state == ClientState::Missing {
        crate::i18n::t_fill("mcp_row_copy_into", &[("path", &path)])
    } else {
        crate::i18n::t_fill("mcp_row_edits", &[("path", &path)])
    };
    let name_color = if selected { OryxisColors::t().accent } else { OryxisColors::t().text_primary };

    let info = dir_row(vec![
        logo_box(client_logo(client, 20.0), 28.0),
        Space::new().width(12).boxed(),
        column![
            text(client.name()).size(14).color(name_color),
            Space::new().height(2),
            text(subtitle).size(11).color(OryxisColors::t().text_muted),
        ]
        .width(Length::Fill)
        .align_x(dir_align_x())
        .boxed(),
    ])
    .align_y(iced::Alignment::Center);

    let select_msg = Message::Mcp(McpMessage::SetMcpClient(client));
    let select_btn: Element<'_, Message> = button(
        container(info)
            .width(Length::Fill)
            .padding(Padding { top: 10.0, right: 8.0, bottom: 10.0, left: 8.0 }),
    )
    .on_press(select_msg.clone())
    .padding(0)
    .width(Length::Fill)
    .style(move |_, status| {
        let bg = if selected {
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
    let select_slot = app.modal_nav_slot(crate::keynav::RowAction::activate(select_msg), 8.0, false, select_btn);

    // The verdict of the last Install / Copy belongs to the client it
    // was for, which is always the selected one (both select it).
    let this_client = mcp.client == client;
    let mut items: Vec<Element<'_, Message>> = vec![select_slot, Space::new().width(8).boxed()];
    match state {
        ClientState::Installed | ClientState::Detected => {
            if state == ClientState::Installed {
                items.push(iced_fonts::lucide::circle_check().size(13).color(OryxisColors::t().success).boxed());
                items.push(Space::new().width(5).boxed());
                items.push(
                    text(crate::i18n::t("mcp_status_installed"))
                        .size(12)
                        .color(OryxisColors::t().success)
                        .boxed(),
                );
                items.push(Space::new().width(10).boxed());
            }
            let install_msg = Message::Mcp(McpMessage::InstallMcpConfigFor(client));
            let idle = if state == ClientState::Installed {
                crate::i18n::t("mcp_reinstall")
            } else {
                crate::i18n::t("mcp_install")
            };
            let (label, color) = match &mcp.install_status {
                Some(Ok(_)) if this_client => (crate::i18n::t("mcp_installed").to_string(), OryxisColors::t().success),
                Some(Err(_)) if this_client => (crate::i18n::t("mcp_install_failed").to_string(), OryxisColors::t().error),
                _ => (idle.to_string(), OryxisColors::t().text_primary),
            };
            items.push(app.modal_nav_slot(
                crate::keynav::RowAction::activate(install_msg.clone()),
                6.0,
                false,
                row_action_btn(label, color, Some(install_msg)),
            ));
        }
        ClientState::Missing => {
            items.push(
                text(crate::i18n::t("mcp_not_found"))
                    .size(12)
                    .color(OryxisColors::t().text_muted)
                    .boxed(),
            );
            items.push(Space::new().width(10).boxed());
            let copy_msg = Message::Mcp(McpMessage::CopyMcpConfigFor(client));
            let (label, color) = if mcp.config_copied && this_client {
                (crate::i18n::t("mcp_copied").to_string(), OryxisColors::t().success)
            } else {
                (crate::i18n::t("mcp_token_copy").to_string(), OryxisColors::t().text_primary)
            };
            items.push(app.modal_nav_slot(
                crate::keynav::RowAction::activate(copy_msg.clone()),
                6.0,
                false,
                row_action_btn(label, color, Some(copy_msg)),
            ));
        }
    }
    dir_row(items).align_y(iced::Alignment::Center).boxed()
}

/// The client list: the ones on this computer (installed first, then
/// the ones found but not set up), then the rest.
fn client_list(app: &Oryxis) -> Element<'_, Message> {
    let mcp = &app.vaults.cur().mcp;
    let clients: Vec<McpClient> = if mcp.target_wsl {
        McpClient::available_in_wsl()
    } else {
        McpClient::available()
    };
    let state_of = |c: &McpClient| {
        if mcp.installed.contains(c) {
            ClientState::Installed
        } else if mcp.detected.contains(c) {
            ClientState::Detected
        } else {
            ClientState::Missing
        }
    };
    let mut here: Vec<(McpClient, ClientState)> = Vec::new();
    let mut other: Vec<McpClient> = Vec::new();
    for c in clients {
        match state_of(&c) {
            ClientState::Missing => other.push(c),
            s => here.push((c, s)),
        }
    }
    // Stable: within each state the table's own order stays.
    here.sort_by_key(|(_, s)| (*s != ClientState::Installed) as u8);

    let mut col = iced::widget::Column::<iced::Element<'_, _>>::new()
        .width(Length::Fill)
        .align_x(dir_align_x());
    if !here.is_empty() {
        col = col
            .push(group_heading(crate::i18n::t("mcp_on_this_computer")))
            .push(Space::new().height(4).boxed());
        for (c, s) in here {
            col = col.push(client_row(app, c, s)).push(Space::new().height(2).boxed());
        }
        col = col.push(Space::new().height(14).boxed());
    }
    if !other.is_empty() {
        col = col
            .push(group_heading(crate::i18n::t("mcp_other_clients")))
            .push(Space::new().height(4).boxed());
        for c in other {
            col = col.push(client_row(app, c, ClientState::Missing)).push(Space::new().height(2).boxed());
        }
    }
    col.padding(Padding { top: 0.0, right: 12.0, bottom: 0.0, left: 0.0 }).boxed()
}

/// A thin horizontal rule across the dialog.
fn hairline<'a>() -> Element<'a, Message> {
    container(Space::new().height(1))
        .width(Length::Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(OryxisColors::t().border)),
            ..Default::default()
        })
        .boxed()
}

impl Oryxis {
    /// Whether the "Connect a client" dialog is on screen: open, and the
    /// page that draws it is the one showing.
    pub(crate) fn mcp_connect_shown(&self) -> bool {
        self.vaults.cur().mcp.connect_open
            && self.cur_view() == crate::state::View::Settings
            && self.settings_section == SettingsSection::Mcp
    }
}

/// The "Connect a client" dialog, over the whole Settings page: the
/// client list on top, the selected client's setup under it, Done.
pub(super) fn mcp_connect_modal(app: &Oryxis) -> Element<'_, Message> {
    app.modal_nav_reset();
    let mcp = &app.vaults.cur().mcp;

    let mut header = column![
        text(crate::i18n::t("mcp_connect_title")).size(18).color(OryxisColors::t().text_primary),
        Space::new().height(6),
        text(crate::i18n::t("mcp_connect_desc")).size(12).color(OryxisColors::t().text_secondary),
    ]
    .width(Length::Fill)
    .align_x(dir_align_x());

    // Target toggle (Native / WSL): only relevant on Windows, where the
    // binary is an `.exe` a WSL-resident client reaches via `/mnt/c`.
    // On other platforms there is a single target, so the toggle is
    // omitted and `target_wsl` stays false.
    #[cfg(target_os = "windows")]
    {
        let target_wsl = mcp.target_wsl;
        fn target_btn<'a>(label: &'a str, selected: bool, msg: Message) -> Element<'a, Message> {
            chip_btn(
                text(label).size(11).color(chip_text_color(selected)).boxed(),
                selected,
                msg,
            )
        }
        let target_row = crate::widgets::dir_row(vec![
            text(crate::i18n::t("mcp_target_label"))
                .size(11)
                .color(OryxisColors::t().text_muted)
                .boxed(),
            Space::new().width(8).boxed(),
            app.modal_nav_slot(
                crate::keynav::RowAction::activate(Message::Mcp(McpMessage::SetMcpTarget(false))),
                6.0,
                false,
                target_btn(crate::i18n::t("mcp_target_native"), !target_wsl, Message::Mcp(McpMessage::SetMcpTarget(false))),
            ),
            Space::new().width(6).boxed(),
            app.modal_nav_slot(
                crate::keynav::RowAction::activate(Message::Mcp(McpMessage::SetMcpTarget(true))),
                6.0,
                false,
                target_btn(crate::i18n::t("mcp_target_wsl"), target_wsl, Message::Mcp(McpMessage::SetMcpTarget(true))),
            ),
        ])
        .align_y(iced::Alignment::Center);
        header = header.push(Space::new().height(12).boxed()).push(target_row.boxed());
    }
    if mcp.detecting {
        header = header.push(Space::new().height(8).boxed()).push(
            text(crate::i18n::t("mcp_client_detecting"))
                .size(11)
                .color(OryxisColors::t().text_muted)
                .boxed(),
        );
    }

    // The selected client's setup, or the line saying a row opens it.
    let detail: Element<'_, Message> = if mcp.show_info {
        scrollable(container(mcp_info_panel(app)).padding(Padding { top: 0.0, right: 12.0, bottom: 0.0, left: 0.0 }))
            .id(iced::widget::Id::new("mcp-connect-detail-scroll"))
            .height(Length::FillPortion(6))
            .boxed()
    } else {
        container(
            text(crate::i18n::t("mcp_select_client_hint"))
                .size(13)
                .color(OryxisColors::t().text_muted),
        )
        .width(Length::Fill)
        .height(Length::Fixed(72.0))
        .center_x(Length::Fill)
        .center_y(Length::Fixed(72.0))
        .boxed()
    };

    let done_btn = app.modal_nav_slot(
        crate::keynav::RowAction::activate(Message::Mcp(McpMessage::CloseMcpConnect)),
        6.0,
        true,
        styled_button(crate::i18n::t("done"), Message::Mcp(McpMessage::CloseMcpConnect), OryxisColors::t().accent),
    );

    let dialog = container(
        column![
            container(header).padding(Padding { top: 24.0, right: 24.0, bottom: 16.0, left: 24.0 }),
            hairline(),
            container(
                scrollable(client_list(app))
                    .id(iced::widget::Id::new("mcp-connect-list-scroll"))
                    .height(Length::Fill),
            )
            .height(Length::FillPortion(5))
            .padding(Padding { top: 12.0, right: 12.0, bottom: 8.0, left: 24.0 }),
            hairline(),
            container(detail)
                .height(if mcp.show_info { Length::FillPortion(6) } else { Length::Shrink })
                .padding(Padding { top: 16.0, right: 12.0, bottom: 8.0, left: 24.0 }),
            hairline(),
            container(dir_row(vec![Space::new().width(Length::Fill).boxed(), done_btn]))
                .padding(Padding { top: 12.0, right: 24.0, bottom: 16.0, left: 24.0 }),
        ]
        .width(Length::Fill)
        .height(Length::Fill),
    )
    .width(Length::Fixed(720.0))
    // As tall as the window allows, up to 720 px (the centring container
    // pads 32 px on each side).
    .height(Length::Fixed((app.cur_window_size().height - 64.0).clamp(360.0, 720.0)))
    .style(|_: &iced::Theme| container::Style {
        background: Some(Background::Color(OryxisColors::t().bg_surface)),
        border: Border {
            radius: Radius::from(14.0),
            color: OryxisColors::t().border,
            width: 1.0,
        },
        ..Default::default()
    });

    let scrim: Element<'_, Message> = iced::widget::opaque(
        iced::widget::MouseArea::new(
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(|_| container::Style {
                    background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.5))),
                    ..Default::default()
                }),
        )
        .on_press(Message::Mcp(McpMessage::CloseMcpConnect)),
    )
    .boxed();

    let centered = container::<_, iced::Theme>(iced::widget::MouseArea::new(dialog).on_press(Message::NoOp))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(32)
        .center_x(Length::Fill)
        .center_y(Length::Fill);

    iced::widget::Stack::<iced::Element<'_, _>>::new()
        .push(scrim)
        .push(iced::widget::opaque(centered).boxed())
        .width(Length::Fill)
        .height(Length::Fill)
        .boxed()
}

/// Monospaced code block widget.
fn code_block<'a>(content: &str) -> Element<'a, Message> {
    container(
        // `selectable(true)` lets the user drag-highlight the snippet
        // and copy it with Ctrl+C, instead of being forced through the
        // Copy button.
        text(content.to_owned()).size(12).selectable(true).color(OryxisColors::t().text_primary),
    )
    .padding(12)
    .width(Length::Fill)
    .style(|_| container::Style {
        background: Some(Background::Color(OryxisColors::t().bg_primary)),
        border: Border { radius: Radius::from(6.0), color: OryxisColors::t().border, width: 1.0 },
        ..Default::default()
    })
    .boxed()
}

/// The selected client's setup by hand, under the dialog's client
/// list: token, snippet, config path, vault password, and Install /
/// Copy / Close.
/// Takes the app so every interactive control can record a settings
/// keynav slot, which also means construction below strictly follows
/// visual order.
fn mcp_info_panel(app: &crate::app::Oryxis) -> Element<'_, Message> {
    let copied = app.vaults.cur().mcp.config_copied;
    let install_status = &app.vaults.cur().mcp.install_status;
    let token: &str = &app.vaults.cur().mcp.server_token;
    let token_visible = app.vaults.cur().mcp.token_visible;
    let target_wsl = app.vaults.cur().mcp.target_wsl;
    let client = app.vaults.cur().mcp.client;
    let client_detected = app.vaults.cur().mcp.detected.contains(&client);
    let vault_pw = app.mcp_vault_pw();

    // `target_wsl` switches the snippet (and the Copy / Install button
    // targets, handled in dispatch) between the native client and a
    // Claude Code / Cursor running inside WSL. The toggle that flips it
    // is Windows-only, so on other platforms this stays false.
    // The snippet obeys the SAME visibility the token row does: it
    // spells out the token and, when embedded, the vault password, so
    // revealing one and hiding the other would be a mask in name only.
    // Copy / Install rebuild the JSON from state and always carry the
    // real values.
    let json_text = mcp_config_snippet_display(client, &app.mcp_secrets(), target_wsl, token_visible);
    let path_hint = client_path_hint(client, target_wsl, &app.vaults.cur().mcp.wsl_markers);

    // "Copy", not "Copy JSON": the snippet is TOML for Codex.
    let copy_label = if copied {
        crate::i18n::t("mcp_copied")
    } else {
        crate::i18n::t("mcp_token_copy")
    };
    let copy_color = if copied { OryxisColors::t().success } else { OryxisColors::t().accent };

    let copy_btn = button(
        container(text(copy_label).size(12).color(copy_color))
            .padding(Padding { top: 6.0, right: 16.0, bottom: 6.0, left: 16.0 }),
    )
    .on_press(Message::Mcp(McpMessage::CopyMcpConfig))
    .style(move |_, status| {
        let bg = match status {
            BtnStatus::Hovered => Color { a: 0.1, ..copy_color },
            _ => Color::TRANSPARENT,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            border: Border { radius: Radius::from(6.0), color: copy_color, width: 1.0 },
            ..Default::default()
        }
    });

    // Install writes into the client's own folder, so it is only
    // offered once that folder was seen: an undetected client keeps
    // Copy, and the note under the chips says why.
    let (install_label, install_color) = match install_status {
        Some(Ok(_)) => (crate::i18n::t("mcp_installed").to_string(), OryxisColors::t().success),
        Some(Err(_)) => (crate::i18n::t("mcp_install_failed").to_string(), OryxisColors::t().error),
        None if client_detected => (
            crate::i18n::t("mcp_install_to").replace("{client}", client.name()),
            OryxisColors::t().success,
        ),
        None => (
            crate::i18n::t("mcp_install_to").replace("{client}", client.name()),
            OryxisColors::t().text_muted,
        ),
    };
    let install_btn = button(
        container(text(install_label).size(12).color(install_color))
            .padding(Padding { top: 6.0, right: 16.0, bottom: 6.0, left: 16.0 }),
    )
    .on_press_maybe(client_detected.then_some(Message::Mcp(McpMessage::InstallMcpConfig)))
    .style(move |_, status| {
        let bg = match status {
            BtnStatus::Hovered => Color { a: 0.1, ..install_color },
            _ => Color::TRANSPARENT,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            border: Border { radius: Radius::from(6.0), color: install_color, width: 1.0 },
            ..Default::default()
        }
    });

    let close_btn = button(
        container(text(crate::i18n::t("mcp_info_close")).size(12).color(OryxisColors::t().text_muted))
            .padding(Padding { top: 6.0, right: 16.0, bottom: 6.0, left: 16.0 }),
    )
    .on_press(Message::Mcp(McpMessage::HideMcpInfo))
    .style(|_, status| {
        let bg = match status {
            BtnStatus::Hovered => OryxisColors::t().bg_hover,
            _ => Color::TRANSPARENT,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            border: Border { radius: Radius::from(6.0), color: OryxisColors::t().border, width: 1.0 },
            ..Default::default()
        }
    });

    // Token row: shows the active MCP token (masked by default), with
    // show/hide, copy, and regenerate affordances. Show/Hide governs
    // every secret on the panel, this row and the snippet below, which
    // is where the token and the opt-in vault password are spelled out
    // again.
    let token_display: String = if token.is_empty() {
        crate::i18n::t("mcp_token_unset").to_string()
    } else if token_visible {
        token.to_string()
    } else {
        token_mask(token)
    };
    let token_color = if token.is_empty() {
        OryxisColors::t().warning
    } else {
        OryxisColors::t().text_primary
    };
    let toggle_label = if token_visible {
        crate::i18n::t("mcp_token_hide")
    } else {
        crate::i18n::t("mcp_token_show")
    };

    fn token_action_btn<'a>(
        label: &'a str,
        color: Color,
        msg: Message,
    ) -> Element<'a, Message> {
        button(
            container(text(label).size(11).color(color))
                .padding(Padding { top: 4.0, right: 10.0, bottom: 4.0, left: 10.0 }),
        )
        .on_press(msg)
        .style(move |_, status| {
            let bg = match status {
                BtnStatus::Hovered => Color { a: 0.12, ..color },
                _ => Color::TRANSPARENT,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                border: Border { radius: Radius::from(6.0), color, width: 1.0 },
                ..Default::default()
            }
        })
        .boxed()
    }

    // Header: the selected client, with the line from the detection
    // when it was not found (Install is unavailable for it).
    let mut info_col = column![
        dir_row(vec![
            logo_box(client_logo(client, 18.0), 22.0),
            Space::new().width(8).boxed(),
            text(client.name()).size(14).color(OryxisColors::t().text_primary).boxed(),
        ])
        .align_y(iced::Alignment::Center),
    ];
    if !client_detected && !app.vaults.cur().mcp.detecting {
        info_col = info_col.push(Space::new().height(6).boxed()).push(
            text(crate::i18n::t("mcp_client_not_detected").replace("{client}", client.name()))
                .size(11)
                .color(OryxisColors::t().warning)
                .boxed(),
        );
    }

    // Token row, built after the target row so the keynav slots the
    // action buttons record land in visual order.
    let mut token_items: Vec<Element<'_, Message>> = vec![
        text(crate::i18n::t("mcp_token_label"))
            .size(11)
            .color(OryxisColors::t().text_muted)
            .boxed(),
        Space::new().width(8).boxed(),
        container(
            text(token_display)
                .size(11)
                .selectable(true)
                .font(iced::Font::MONOSPACE)
                .color(token_color),
        )
        .padding(Padding { top: 4.0, right: 8.0, bottom: 4.0, left: 8.0 })
        .style(|_| container::Style {
            background: Some(Background::Color(OryxisColors::t().bg_primary)),
            border: Border { radius: Radius::from(4.0), ..Default::default() },
            ..Default::default()
        })
        .boxed(),
    ];
    // The reveal is offered whenever the panel holds a secret at all: a
    // vault whose auth token is unset can still carry an embedded master
    // password in the snippet, and a masked value with no way back would
    // be worse than showing it.
    if !token.is_empty() || vault_pw.is_some() {
        token_items.push(Space::new().width(8).boxed());
        token_items.push(app.modal_nav_slot(
            crate::keynav::RowAction::activate(Message::Mcp(McpMessage::ToggleMcpTokenVisibility)),
            6.0,
            false,
            token_action_btn(
                toggle_label,
                OryxisColors::t().text_secondary,
                Message::Mcp(McpMessage::ToggleMcpTokenVisibility),
            ),
        ));
    }
    if !token.is_empty() {
        token_items.push(Space::new().width(6).boxed());
        token_items.push(app.modal_nav_slot(
            crate::keynav::RowAction::activate(Message::Mcp(McpMessage::CopyMcpToken)),
            6.0,
            false,
            token_action_btn(
                crate::i18n::t("mcp_token_copy"),
                OryxisColors::t().accent,
                Message::Mcp(McpMessage::CopyMcpToken),
            ),
        ));
    }
    token_items.push(Space::new().width(6).boxed());
    token_items.push(app.modal_nav_slot(
        crate::keynav::RowAction::activate(Message::Mcp(McpMessage::RegenerateMcpToken)),
        6.0,
        false,
        token_action_btn(
            crate::i18n::t("mcp_token_regenerate"),
            OryxisColors::t().warning,
            Message::Mcp(McpMessage::RegenerateMcpToken),
        ),
    ));
    let token_row = crate::widgets::dir_row(token_items)
        .align_y(iced::Alignment::Center);

    info_col = info_col
        .push(Space::new().height(12).boxed())
        .push(token_row.boxed())
        .push(Space::new().height(4).boxed())
        .push(
            text(crate::i18n::t("mcp_token_desc"))
                .size(10)
                .color(OryxisColors::t().text_muted).boxed(),
        )
        .push(Space::new().height(12).boxed())
        .push(code_block(&json_text))
        .push(Space::new().height(8).boxed())
        .push(
            text(format!("{} {}", crate::i18n::t("mcp_info_path_label"), path_hint))
                .size(11)
                .color(OryxisColors::t().text_muted).boxed(),
        );

    // Explain that the WSL snippet targets a client living inside the
    // distro, shown only while that target is selected.
    #[cfg(target_os = "windows")]
    if target_wsl {
        info_col = info_col
            .push(Space::new().height(8).boxed())
            .push(
                text(crate::i18n::t("mcp_info_note_wsl"))
                    .size(11)
                    .color(OryxisColors::t().warning).boxed(),
            );
    }

    // The install verdict arrives on its own, so it fills a slot that
    // is always there: pushed only once it landed, it shifted the vault
    // password block below and dropped the focus of its typed
    // confirmation.
    let mut install_slot = iced::widget::Column::<iced::Element<'_, _>>::new();
    if let Some(Err(e)) = install_status {
        install_slot = install_slot
            .push(Space::new().height(4).boxed())
            .push(text(e.clone()).size(11).color(OryxisColors::t().error).boxed());
    } else if let Some(Ok(path)) = install_status {
        install_slot = install_slot
            .push(Space::new().height(4).boxed())
            .push(text(format!("{} {path}", crate::i18n::t("mcp_installed_to"))).size(11).color(OryxisColors::t().success).boxed());
    }
    info_col = info_col.push(install_slot.boxed());

    // ── Vault password (ORYXIS_VAULT_PASSWORD) ──
    // A password-protected vault makes the MCP server exit at startup
    // unless the client passes the master password, which MCP clients
    // report as a failed connection (issue #72). Surface that here and
    // offer to embed the password after an explicit typed confirmation;
    // without a master password the static note still explains the
    // variable for users who add one later.
    info_col = info_col.push(Space::new().height(8).boxed());
    if !app.vaults.cur().vault_ui.has_user_password {
        info_col = info_col.push(
            text(crate::i18n::t("mcp_info_vault_password_note").replacen("{var}", &app.mcp_secrets().names.password, 1))
                .size(11)
                .color(OryxisColors::t().text_muted).boxed(),
        );
    } else if app.vaults.cur().mcp.include_vault_password {
        info_col = info_col
            .push(
                crate::widgets::dir_row(vec![
                    text(crate::i18n::t("mcp_vault_pw_included"))
                        .size(11)
                        .color(OryxisColors::t().success)
                        .boxed(),
                    Space::new().width(8).boxed(),
                    app.modal_nav_slot(
                        crate::keynav::RowAction::activate(Message::Mcp(McpMessage::McpVaultPwRemove)),
                        6.0,
                        false,
                        token_action_btn(
                            crate::i18n::t("remove"),
                            OryxisColors::t().warning,
                            Message::Mcp(McpMessage::McpVaultPwRemove),
                        ),
                    ),
                ])
                .align_y(iced::Alignment::Center).boxed(),
            )
            .push(Space::new().height(4).boxed())
            .push(
                text(crate::i18n::t("mcp_vault_pw_plaintext_warning"))
                    .size(10)
                    .color(OryxisColors::t().warning).boxed(),
            );
    } else if let Some(typed) = &app.vaults.cur().mcp.vault_pw_prompt {
        // Typed confirmation: embedding only happens after the user
        // proves they know the master password, so an unattended
        // unlocked app can't be used to exfiltrate it into a file.
        let input_id = iced::widget::Id::new("mcp-vault-pw");
        let pw_input = app.modal_nav_slot(
            crate::keynav::RowAction::input(input_id.clone()),
            6.0,
            false,
            iced::widget::text_input(crate::i18n::t("mcp_vault_pw_placeholder"), typed)
                .id(input_id)
                .secure(true)
                .on_input(|v| Message::Mcp(McpMessage::McpVaultPwInput(v)))
                .on_submit(Message::Mcp(McpMessage::McpVaultPwConfirm))
                .padding(8)
                .size(12)
                .width(240)
                .style(crate::widgets::rounded_input_style)
                .boxed(),
        );
        info_col = info_col
            .push(
                text(crate::i18n::t("mcp_vault_pw_confirm_prompt"))
                    .size(11)
                    .color(OryxisColors::t().text_secondary).boxed(),
            )
            .push(Space::new().height(6).boxed())
            .push(
                crate::widgets::dir_row(vec![
                    pw_input,
                    Space::new().width(6).boxed(),
                    app.modal_nav_slot(
                        crate::keynav::RowAction::activate(Message::Mcp(McpMessage::McpVaultPwConfirm)),
                        6.0,
                        false,
                        token_action_btn(
                            crate::i18n::t("mcp_vault_pw_confirm"),
                            OryxisColors::t().success,
                            Message::Mcp(McpMessage::McpVaultPwConfirm),
                        ),
                    ),
                    Space::new().width(6).boxed(),
                    app.modal_nav_slot(
                        crate::keynav::RowAction::activate(Message::Mcp(McpMessage::McpVaultPwPromptCancel)),
                        6.0,
                        false,
                        token_action_btn(
                            crate::i18n::t("cancel"),
                            OryxisColors::t().text_secondary,
                            Message::Mcp(McpMessage::McpVaultPwPromptCancel),
                        ),
                    ),
                ])
                .align_y(iced::Alignment::Center).boxed(),
            );
        if app.vaults.cur().mcp.vault_pw_error {
            info_col = info_col.push(Space::new().height(4).boxed()).push(
                text(crate::i18n::t("mcp_vault_pw_wrong"))
                    .size(11)
                    .color(OryxisColors::t().error).boxed(),
            );
        }
        info_col = info_col.push(Space::new().height(4).boxed()).push(
            text(crate::i18n::t("mcp_vault_pw_plaintext_warning"))
                .size(10)
                .color(OryxisColors::t().text_muted).boxed(),
        );
    } else {
        info_col = info_col
            .push(
                text(crate::i18n::t("mcp_vault_pw_note").replacen("{var}", &app.mcp_secrets().names.password, 1))
                    .size(11)
                    .color(OryxisColors::t().warning).boxed(),
            )
            .push(Space::new().height(6).boxed())
            .push(app.modal_nav_slot(
                crate::keynav::RowAction::activate(Message::Mcp(McpMessage::McpVaultPwPromptOpen)),
                6.0,
                false,
                token_action_btn(
                    crate::i18n::t("mcp_vault_pw_include"),
                    OryxisColors::t().accent,
                    Message::Mcp(McpMessage::McpVaultPwPromptOpen),
                ),
            ));
        // Outcome of the last Remove: confirm the scrub, or surface a
        // failure so the user is never told the credential is gone while
        // it lingers on disk.
        match &app.vaults.cur().mcp.vault_pw_strip_status {
            Some(Ok(())) => {
                info_col = info_col.push(Space::new().height(6).boxed()).push(
                    text(crate::i18n::t("mcp_vault_pw_removed"))
                        .size(10)
                        .color(OryxisColors::t().text_muted).boxed(),
                );
            }
            Some(Err(e)) => {
                info_col = info_col.push(Space::new().height(6).boxed()).push(
                    text(format!(
                        "{} {e}",
                        crate::i18n::t("mcp_vault_pw_remove_failed")
                    ))
                    .size(10)
                    .color(OryxisColors::t().error).boxed(),
                );
            }
            None => {}
        }
    }

    info_col = info_col
        .push(Space::new().height(12).boxed())
        .push(crate::widgets::dir_row(vec![
            app.modal_nav_slot(
                crate::keynav::RowAction::activate(Message::Mcp(McpMessage::InstallMcpConfig)),
                6.0,
                false,
                install_btn.boxed(),
            ),
            Space::new().width(8).boxed(),
            app.modal_nav_slot(
                crate::keynav::RowAction::activate(Message::Mcp(McpMessage::CopyMcpConfig)),
                6.0,
                false,
                copy_btn.boxed(),
            ),
            Space::new().width(8).boxed(),
            app.modal_nav_slot(
                crate::keynav::RowAction::activate(Message::Mcp(McpMessage::HideMcpInfo)),
                6.0,
                false,
                close_btn.boxed(),
            ),
        ]).boxed());

    container(info_col).width(Length::Fill).boxed()
}
