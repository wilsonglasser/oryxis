//! Settings screen, terminal, AI, theme, shortcuts, security, sync, about.

pub(crate) use iced::border::Radius;
pub(crate) use iced::widget::{button, checkbox, container, pick_list, scrollable, text, text_input, Space};
// `column` carries both a fn and a `column!` macro; re-exporting it through the
// `use super::*` glob makes the macro ambiguous in the section submodules, so it
// is imported directly here and in each section file instead.
use iced::Widget as _;
pub(crate) use iced::widget::button::Status as BtnStatus;
pub(crate) use iced::{Background, Border, Color, Element, Length, Padding};

pub(crate) use crate::app::{SettingsMessage, McpMessage, NavigationMessage, CommandHistoryMessage, UpdateMessage, ProxyIdentityMessage, AgentMessage, ZmodemMessage, Message, Oryxis, VaultMessage, AiMessage, ShareMessage, SyncMessage, NAV_RAIL_WIDTH_EXPANDED};
pub(crate) use crate::i18n::t;
pub(crate) use crate::state::SettingsSection;
pub(crate) use crate::theme::OryxisColors;
pub(crate) use crate::widgets::{
    dir_align_x, dir_row, panel_field, panel_section, settings_row,
    styled_button, styled_button_opt,
};

// Per-section view methods, split into sibling files.
mod about;
mod advanced;
mod agent;
mod ai;
mod connection;
mod custom_fields;
mod highlight_rule_modal;
mod highlight_rules;
mod host_picker;
mod interface;
mod local_terminals;
pub(crate) mod login_scripts;
mod mcp;
mod previews;
mod proxies;
mod relay_deploy;
mod security;
mod monitoring;
mod sftp;
mod shortcuts;
mod sync;
mod sync_cloud;
mod sync_setup;
mod terminal;
mod vaults;

// `host_badge` is shared with the section submodules through the
// `use super::*` glob (the Sync section renders it in its host picker
// trigger), so it is re-exported here.
pub(crate) use host_picker::host_badge;
use host_picker::sync_host_picker_modal;
pub(crate) use custom_fields::field_kind_icon;

impl Oryxis {
    pub(crate) fn view_settings(&self) -> Element<'_, Message> {
        // ── Settings sidebar ──
        let settings_sidebar = {
            // Order: most-touched at the top (visual + everyday
            // configuration), then per-feature toggles, then network
            // resources, then plugin / system / about. The previous
            // order was historical (followed the implementation
            // sequence) and didn't reflect how users actually move
            // through the panel.
            // Core sections, then the "feature plugin" sections (AI /
            // MCP / SFTP / Sync / SSH Agent / Cloud Sync) which only
            // appear once the feature is enabled on the Plugins screen,
            // then About. The
            // enable/disable toggles live on the Plugins screen, not here.
            // The list (with its feature gating) is shared with the
            // command palette's "Settings: X" rows via this helper.
            // Settings has no vault toolbar, so nothing re-records the
            // toolbar zone here: clear it so Tab can't land on ghost
            // buttons recorded by the previous vault view.
            self.keynav_toolbar_reset();
            let items = self.settings_section_items();
            // Sidebar search over the settings index (JetBrains model):
            // the section tree STAYS; a non-empty query dims sections
            // with no hits, badges the ones that match, auto-opens the
            // best (in the dispatch handler), and the open section's
            // content highlights every matching row in place.
            let results = self.settings_search_results(&self.settings_search);
            let searching = !self.settings_search.trim().is_empty();
            // Per-section hit counts drive the sidebar badges + dimming.
            let mut counts: std::collections::HashMap<SettingsSection, usize> =
                std::collections::HashMap::new();
            for (entry, _) in &results {
                *counts.entry(entry.section).or_insert(0) += 1;
            }
            // Hand the OPEN section's matching row labels to the content
            // render (which runs after this block) so its rows can
            // highlight. Value-compared, so `t(label_key)` must equal
            // the row's own `t(...)` label (true for every index key).
            *self.kn().settings_match_labels.borrow_mut() = results
                .iter()
                .filter(|(e, _)| e.section == self.settings_section)
                .map(|(e, _)| t(e.label_key))
                .collect();
            // Find-next cursor: the active match's label (accent ring +
            // scroll anchor) and the "n/total" counter come from the
            // document-ordered list.
            let ordered = self.settings_ordered_matches(&self.settings_search);
            self.kn()
                .settings_active_label
                .set(ordered.get(self.settings_active_match).map(|(_, l)| *l));
            // Record the section list for the keyboard router (SubNav
            // zone): dynamic set (feature toggles hide sections), so it
            // comes from this exact list, not the enum.
            *self.kn().subnav_items.borrow_mut() = items
                .iter()
                .map(|(_, s)| crate::keynav::NavItem::SettingsSection(*s))
                .collect();
            let kb_sel = match self.kn().selected_in(crate::keynav::FocusZone::SubNav) {
                Some(crate::keynav::NavItem::SettingsSection(s)) => Some(s),
                _ => None,
            };

            let search = text_input(t("settings_search_placeholder"), &self.settings_search)
                // Zone zero of the Settings view: Ctrl+F and the Tab
                // cycle land here via `active_view_search_id`.
                .id(iced::widget::Id::new("search-settings"))
                .on_input(|v| Message::Settings(SettingsMessage::SettingsSearchChanged(v)))
                .padding(Padding { top: 9.0, right: 12.0, bottom: 9.0, left: 12.0 })
                .size(13)
                .width(Length::Fill)
                .style(crate::widgets::rounded_input_style)
                .align_x(dir_align_x());

            let mut col = iced::widget::Column::<iced::Element<'_, _>>::new()
                .spacing(4)
                .padding(Padding { top: 8.0, right: 8.0, bottom: 8.0, left: 8.0 });
            col = col.push(
                container(search).padding(Padding { top: 0.0, right: 0.0, bottom: 2.0, left: 0.0 }).boxed(),
            );
            // Find-in-page counter + hint: which match Enter is on and
            // how many there are (Enter / Shift+Enter cycle them).
            if searching && !ordered.is_empty() {
                let pos = (self.settings_active_match % ordered.len()) + 1;
                col = col.push(
                    container(
                        text(format!(
                            "{pos}/{}  {}",
                            ordered.len(),
                            t("settings_search_nav_hint")
                        ))
                        .size(11)
                        .color(OryxisColors::t().text_muted),
                    )
                    .padding(Padding { top: 0.0, right: 16.0, bottom: 6.0, left: 4.0 }).boxed(),
                );
            }
            // Gibberish query: the tree gives no signal on its own, so
            // say it plainly.
            if searching && results.is_empty() {
                col = col.push(
                    container(
                        text(t("settings_search_no_results"))
                            .size(12)
                            .color(OryxisColors::t().text_muted),
                    )
                    .width(Length::Fill)
                    .align_x(dir_align_x())
                    .padding(Padding { top: 4.0, right: 16.0, bottom: 8.0, left: 16.0 }).boxed(),
                );
            }

            let mut prev_group: Option<u8> = None;
            for (label, section) in items {
                // Breathing room between groups (everyday, security,
                // features, system): the tree reads as a few short lists
                // instead of one long one, without headers to translate.
                let group = settings_section_group(section);
                if prev_group.is_some_and(|g| g != group) {
                    col = col.push(Space::new().height(10).boxed());
                }
                prev_group = Some(group);
                let is_active = self.settings_section == section;
                let kb_selected = kb_sel == Some(section);
                let hits = counts.get(&section).copied().unwrap_or(0);
                // Dim non-matching sections while searching so the
                // matches pop, JetBrains-style (the node stays clickable).
                let dimmed = searching && hits == 0;
                let bg = if is_active {
                    Color { a: 0.15, ..OryxisColors::t().accent }
                } else {
                    Color::TRANSPARENT
                };
                let fg = if is_active {
                    OryxisColors::t().accent
                } else if dimmed {
                    OryxisColors::t().text_muted
                } else {
                    OryxisColors::t().text_secondary
                };
                let mut row_items: Vec<Element<'_, Message>> = vec![
                    settings_section_icon(section).size(15).color(fg).boxed(),
                    Space::new().width(10).boxed(),
                    text(label).size(13).color(fg).boxed(),
                ];
                if searching && hits > 0 {
                    // Match-count badge: the tree's "this section
                    // contains matches" signal.
                    row_items.push(Space::new().width(Length::Fill).boxed());
                    row_items.push(
                        text(hits.to_string())
                            .size(11)
                            .color(OryxisColors::t().accent)
                            .boxed(),
                    );
                }
                let btn: Element<'_, Message> = button(
                    container(dir_row(row_items).align_y(iced::Alignment::Center))
                        .width(Length::Fill)
                        .align_x(crate::widgets::dir_align_x())
                        .padding(Padding { top: 10.0, right: 14.0, bottom: 10.0, left: 14.0 }),
                )
                .on_press(Message::Settings(SettingsMessage::ChangeSettingsSection(section)))
                // Zero the button's default padding so the container's
                // 16/12 is the exact content inset.
                .padding(0)
                .width(Length::Fill)
                .style(move |_, status| {
                    let hover_bg = match status {
                        BtnStatus::Hovered if !is_active => Color::from_rgba(1.0, 1.0, 1.0, 0.08),
                        BtnStatus::Pressed => Color { a: 0.25, ..OryxisColors::t().accent },
                        // Keyboard selection reads on active rows too
                        // (border alone vanishes on the accent tint).
                        _ if kb_selected && is_active => Color { a: 0.30, ..OryxisColors::t().accent },
                        _ if kb_selected => Color::from_rgba(1.0, 1.0, 1.0, 0.10),
                        _ => bg,
                    };
                    button::Style {
                        background: Some(Background::Color(hover_bg)),
                        border: Border {
                            radius: Radius::from(10.0),
                            color: if kb_selected {
                                OryxisColors::t().accent
                            } else {
                                Color::TRANSPARENT
                            },
                            width: if kb_selected { 2.0 } else { 0.0 },
                        },
                        ..Default::default()
                    }
                })
                .boxed();
                col = col.push(btn);
            }

            // Wrap the section list in a scrollable so a short window
            // doesn't clip the bottom entries (About / Plugins were
            // disappearing when the height dropped below ~520 px).
            // Width matches the main vertical nav rail; no side hairline
            // so it reads as the same sidebar surface.
            container(
                scrollable(col)
                    // Stable id so the keyboard router can keep the
                    // selected section in view on short windows.
                    .id(iced::widget::Id::new("settings-sidebar-scroll"))
                    .height(Length::Fill),
            )
            .width(NAV_RAIL_WIDTH_EXPANDED)
            .height(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(OryxisColors::t().bg_sidebar)),
                ..Default::default()
            })
        };

        // ── Settings content ──
        let settings_content: Element<'_, Message> = match self.settings_section {
            SettingsSection::Terminal => self.view_settings_terminal(),

            SettingsSection::Connection => self.view_settings_connection(),

            SettingsSection::Sftp => self.view_settings_sftp(),
            SettingsSection::Monitoring => self.view_settings_monitoring(),

            SettingsSection::AI => self.view_settings_ai(),

            SettingsSection::Interface => self.view_settings_interface(),

            SettingsSection::Shortcuts => self.view_settings_shortcuts(),

            SettingsSection::Security => self.view_settings_security(),
            SettingsSection::Vaults => self.view_settings_vaults(),

            SettingsSection::Sync => self.view_settings_sync(),

            SettingsSection::Agent => self.view_settings_agent(),

            SettingsSection::Advanced => self.view_settings_advanced(),
            SettingsSection::About => self.view_settings_about(),
            SettingsSection::Cloud => self.view_cloud_sync_settings(),
            SettingsSection::Plugins => self.view_plugins_panel(),
        };

        let layout = container::<_, iced::Theme>(crate::widgets::dir_row(vec![
            settings_sidebar.boxed(),
            container(settings_content)
                .width(Length::Fill)
                .height(Length::Fill)
                .boxed(),
        ]))
        .width(Length::Fill)
        .height(Length::Fill);

        // Overlay the Sync host picker modal across the whole page when
        // one of its two owners has it open (same scrim + centered
        // dialog pattern as the SFTP file browser's picker).
        let picker = if self.vaults.cur().sync.sftp.picker_open {
            Some(host_picker::HostPickerTarget::SftpSync)
        } else if self.vaults.cur().sync.relay_deploy.picker_open {
            Some(host_picker::HostPickerTarget::RelayDeploy)
        } else {
            None
        };
        // Always a Stack, the page at layer 0: wrapping it only while
        // the picker is up re-parented the whole page on every open and
        // close, which reset its scroll to the top behind the modal.
        let mut page = iced::widget::Stack::<iced::Element<'_, _>>::new()
            .push(layout.boxed())
            .width(Length::Fill)
            .height(Length::Fill);
        if let Some(target) = picker {
            page = page.push(sync_host_picker_modal(self, target));
        }
        // Settings > AI's two dialogs, same layer: "Connect a client"
        // (MCP) and "Set a provider", and Settings > Connection's "Custom
        // fields". One button opens each, so never two at once.
        if self.mcp_connect_shown() {
            page = page.push(mcp::mcp_connect_modal(self));
        }
        if self.ai_provider_shown() {
            page = page.push(ai::ai_provider_modal(self));
        }
        if self.custom_fields_shown() {
            page = page.push(custom_fields::custom_fields_modal(self));
        }
        page.boxed()
    }
}

/// A selectable chip (the AI provider picker, the MCP Native / WSL
/// target): filled with the accent while selected, hover feedback
/// otherwise.
// Only the Windows-only WSL target chips use it now.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn chip_btn<'a>(label: Element<'a, Message>, selected: bool, msg: Message) -> Element<'a, Message> {
    button(container(label).padding(Padding { top: 4.0, right: 14.0, bottom: 4.0, left: 14.0 }))
        .on_press(msg)
        .style(move |_, status| {
            let bg = if selected {
                OryxisColors::t().accent
            } else if matches!(status, BtnStatus::Hovered) {
                OryxisColors::t().bg_hover
            } else {
                Color::TRANSPARENT
            };
            button::Style {
                background: Some(Background::Color(bg)),
                border: Border { radius: Radius::from(6.0), color: OryxisColors::t().border, width: 1.0 },
                ..Default::default()
            }
        })
        .boxed()
}

/// Text colour on a chip: inverted on the accent fill.
// Only the Windows-only WSL target chips use it now.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn chip_text_color(selected: bool) -> Color {
    if selected {
        OryxisColors::t().bg_primary
    } else {
        OryxisColors::t().text_secondary
    }
}

/// A muted group heading over a block of rows, with the hairline under
/// it (the MCP client list's "On this computer" / "Other clients", the
/// AI provider groups).
pub(crate) fn group_heading<'a>(label: &'a str) -> Element<'a, Message> {
    iced::widget::column![
        container(text(label).size(12).color(OryxisColors::t().text_muted))
            .padding(Padding { top: 6.0, right: 4.0, bottom: 6.0, left: 4.0 }),
        container(Space::new().height(1))
            .width(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(OryxisColors::t().border)),
                ..Default::default()
            }),
    ]
    .width(Length::Fill)
    .align_x(dir_align_x())
    .boxed()
}

/// The sidebar icon of a settings section (lucide, like the main nav rail).
pub(crate) fn settings_section_icon(section: SettingsSection) -> iced::widget::Text<'static> {
    use iced_fonts::lucide;
    match section {
        SettingsSection::Interface => lucide::palette(),
        SettingsSection::Terminal => lucide::square_terminal(),
        SettingsSection::Connection => lucide::cable(),
        SettingsSection::Shortcuts => lucide::keyboard(),
        SettingsSection::Security => lucide::shield(),
        SettingsSection::Vaults => lucide::database(),
        SettingsSection::Plugins => lucide::puzzle(),
        SettingsSection::AI => lucide::sparkles(),
        SettingsSection::Sftp => lucide::folder_sync(),
        SettingsSection::Monitoring => lucide::activity(),
        SettingsSection::Sync => lucide::refresh_cw(),
        SettingsSection::Agent => lucide::key_round(),
        SettingsSection::Cloud => lucide::cloud(),
        SettingsSection::Advanced => lucide::wrench(),
        SettingsSection::About => lucide::info(),
    }
}

/// Which visual group a section sits in on the settings sidebar: the
/// everyday configuration, security and vaults, the feature sections,
/// then the system ones. `settings_section_items` already lists them in
/// this order; the sidebar only adds a gap where the group changes.
pub(crate) fn settings_section_group(section: SettingsSection) -> u8 {
    match section {
        SettingsSection::Interface
        | SettingsSection::Terminal
        | SettingsSection::Connection
        | SettingsSection::Shortcuts => 0,
        SettingsSection::Security | SettingsSection::Vaults => 1,
        SettingsSection::Plugins
        | SettingsSection::AI
        | SettingsSection::Sftp
        | SettingsSection::Monitoring
        | SettingsSection::Sync
        | SettingsSection::Agent
        | SettingsSection::Cloud => 2,
        SettingsSection::Advanced | SettingsSection::About => 3,
    }
}

/// i18n key for an export/import category's checkbox label.
pub(crate) fn category_label_key(c: oryxis_vault::ExportCategory) -> &'static str {
    use oryxis_vault::ExportCategory as C;
    match c {
        C::Connections => "cat_connections",
        C::Groups => "cat_groups",
        C::Keys => "cat_keys",
        C::Identities => "cat_identities",
        C::ProxyIdentities => "cat_proxies",
        C::CloudProfiles => "cat_cloud_profiles",
        C::Snippets => "cat_snippets",
        C::KnownHosts => "cat_known_hosts",
        C::PortForwardRules => "cat_port_forwards",
        C::SessionGroups => "cat_session_layouts",
        C::Settings => "cat_settings",
    }
}

/// A thin horizontal rule across a dialog.
pub(super) fn hairline<'a>() -> Element<'a, Message> {
    container(Space::new().height(1))
        .width(Length::Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(OryxisColors::t().border)),
            ..Default::default()
        })
        .boxed()
}

/// The footer every Settings dialog ends with: Done on the trailing
/// edge, the last stop of the keyboard ring.
pub(super) fn dialog_done_footer<'a>(app: &Oryxis, done: Message) -> Element<'a, Message> {
    let done_btn = app.modal_nav_slot(
        crate::keynav::RowAction::activate(done.clone()),
        6.0,
        true,
        styled_button(t("done"), done, OryxisColors::t().accent),
    );
    container(dir_row(vec![Space::new().width(Length::Fill).boxed(), done_btn]))
        .padding(Padding { top: 12.0, right: 24.0, bottom: 16.0, left: 24.0 })
        .boxed()
}

/// A Settings dialog's frame over the whole page: `body` in a rounded
/// card `width` wide and as tall as the window allows (up to 720 px),
/// centred on a scrim whose click sends `close`.
pub(super) fn settings_dialog<'a>(
    app: &Oryxis,
    body: Element<'a, Message>,
    width: f32,
    close: Message,
) -> Element<'a, Message> {
    let dialog = container(body)
        .width(Length::Fixed(width))
        // The centring container pads 32 px on each side.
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

    let scrim: Element<'a, Message> = iced::widget::opaque(
        iced::widget::MouseArea::new(
            container(Space::new())
                .width(Length::Fill)
                .height(Length::Fill)
                .style(|_| container::Style {
                    background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.5))),
                    ..Default::default()
                }),
        )
        .on_press(close),
    )
    .boxed();

    let centered = container::<_, iced::Theme>(iced::widget::MouseArea::new(dialog).on_press(Message::NoOp))
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(32)
        .center_x(Length::Fill)
        .center_y(Length::Fill);

    iced::widget::Stack::<iced::Element<'a, _>>::new()
        .push(scrim)
        .push(iced::widget::opaque(centered).boxed())
        .width(Length::Fill)
        .height(Length::Fill)
        .boxed()
}
