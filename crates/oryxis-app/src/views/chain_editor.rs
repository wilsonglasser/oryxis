//! Host-chaining editor. Centered modal opened from the "Host
//! Chaining" row in the host editor's Advanced section. Edits the
//! ordered `editor_form.jump_chain` (a `Vec<Uuid>`): the SSH session
//! tunnels through each hop in order before reaching the host being
//! edited.
//!
//! Two modes share one modal, switched by `chain_editor_adding`:
//!   - list mode: the current chain as ordered cards (reorder + remove)
//!     ending in the destination host, plus an "Add a Host" button;
//!   - add mode: a searchable host list whose selection appends a hop.
//!
//! Replaces the old single-host `jump_host_picker`: that picker and the
//! read-only "Host Chaining" row both edited the same field and only
//! ever exposed one hop, even though the model and SSH engine already
//! support arbitrary-length chains.

use iced::Widget as _;
use iced::border::Radius;
use iced::widget::button::Status as BtnStatus;
use iced::widget::{button, column, container, scrollable, text, text_input, Space};
use iced::{Background, Border, Color, Element, Length, Padding};

use oryxis_core::models::Connection;

use crate::app::{EditorMessage, Message, Oryxis};
use crate::i18n::t;
use crate::keynav::RowAction;
use crate::theme::OryxisColors;
use crate::widgets::{dir_align_x, dir_row, HostIconStyle};

/// The add-a-hop search field, focused when the picker opens.
pub(crate) const CHAIN_SEARCH_ID: &str = "chain-editor-search";

impl Oryxis {
    pub(crate) fn view_chain_editor(&self) -> Element<'_, Message> {
        // Keyboard rows are recorded in visual order by the two mode
        // views below (list mode = row menu, add mode = search picker,
        // see `modal_nav_surface`); Up/Down move, Enter/Space activate.
        self.modal_nav_reset();
        let inner: Element<'_, Message> = if self.vaults.cur().chain_editor_adding {
            self.chain_editor_add_view()
        } else {
            self.chain_editor_list_view()
        };

        let body = container(inner)
            .padding(24)
            .width(Length::Fixed(640.0))
            .height(Length::Fixed(560.0))
            .style(|_| container::Style {
                background: Some(Background::Color(OryxisColors::t().bg_primary)),
                border: Border {
                    radius: Radius::from(12.0),
                    color: OryxisColors::t().border,
                    width: 1.0,
                },
                ..Default::default()
            });

        // Bare card; `widgets::modal_overlay` (the caller) owns centering,
        // the absorbing scrim, and the click-trap. The caller also picks the
        // context-dependent scrim dismiss (pop the add sub-view vs close).
        body.boxed()
    }

    /// List mode: the ordered chain, the destination host, and the
    /// "Add a Host" / "Done" actions.
    fn chain_editor_list_view(&self) -> Element<'_, Message> {
        let header = dir_row(vec![
            text(t("host_chaining"))
                .size(16)
                .color(OryxisColors::t().text_primary)
                .boxed(),
            Space::new().width(Length::Fill).boxed(),
            // The close X doubles as the "Done" action, so it is a
            // keyboard row too (Esc also closes, via close_topmost_modal).
            self.modal_nav_slot(
                RowAction::activate(Message::Editor(EditorMessage::CloseChainEditor)),
                6.0,
                false,
                chain_icon_button(iced_fonts::lucide::x(), Message::Editor(EditorMessage::CloseChainEditor), false),
            ),
        ])
        .align_y(iced::Alignment::Center);

        let desc = text(t("chain_editor_desc"))
            .size(12)
            .color(OryxisColors::t().text_muted);

        let mut items: Vec<Element<'_, Message>> = Vec::new();
        let total = self.vaults.cur().editor_form.jump_chain.len();

        if total == 0 {
            items.push(
                container(
                    text(t("chain_editor_empty"))
                        .size(13)
                        .color(OryxisColors::t().text_muted),
                )
                .padding(Padding {
                    top: 18.0,
                    right: 14.0,
                    bottom: 18.0,
                    left: 14.0,
                })
                .center_x(Length::Fill)
                .boxed(),
            );
        }

        for (idx, id) in self.vaults.cur().editor_form.jump_chain.iter().enumerate() {
            let conn = self.vaults.cur().connections.iter().find(|c| c.id == *id);
            let badge = self.chain_host_badge(conn);
            let (label, breadcrumb) = match conn {
                Some(c) => (c.label.clone(), self.breadcrumb_for(c)),
                None => (t("unknown").to_string(), t("chain_hop_missing").to_string()),
            };
            items.push(self.chain_hop_card(idx, total, badge, label, breadcrumb));
            items.push(chain_connector());
        }

        // Destination card: the host being edited, shown as the final
        // node so the user reads the chain end to end. Not removable.
        // Resolve its badge from the saved host (a brand-new host has no
        // id yet, so it falls back to the generic badge).
        let dest_conn = self
            .vaults.cur().editor_form
            .editing_id
            .and_then(|id| self.vaults.cur().connections.iter().find(|c| c.id == id));
        let dest_badge = self.chain_host_badge(dest_conn);
        let dest_label = if self.vaults.cur().editor_form.label.trim().is_empty() {
            t("new_host").to_string()
        } else {
            self.vaults.cur().editor_form.label.clone()
        };
        items.push(destination_card(dest_badge, dest_label));

        // Right padding keeps the cards (and their trash buttons) clear
        // of the scrollbar once the chain is long enough to scroll.
        let list = scrollable(
            container(column(items).spacing(0)).padding(Padding {
                top: 0.0,
                right: 10.0,
                bottom: 0.0,
                left: 0.0,
            }),
        )
        .height(Length::Fill);

        let add_btn = container(button(
            dir_row(vec![
                iced_fonts::lucide::plus()
                    .size(14)
                    .color(OryxisColors::t().accent)
                    .boxed(),
                Space::new().width(8).boxed(),
                text(t("add_a_host"))
                    .size(13)
                    .color(OryxisColors::t().accent)
                    .boxed(),
            ])
            .align_y(iced::Alignment::Center),
        )
        .on_press(Message::Editor(EditorMessage::ChainEditorStartAdd))
        .padding(Padding {
            top: 10.0,
            right: 14.0,
            bottom: 10.0,
            left: 14.0,
        })
        .width(Length::Fill)
        .style(|_, status| {
            let bg = match status {
                BtnStatus::Hovered => OryxisColors::t().bg_hover,
                _ => OryxisColors::t().bg_surface,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                border: Border {
                    radius: Radius::from(8.0),
                    color: OryxisColors::t().border,
                    width: 1.0,
                },
                ..Default::default()
            }
        }))
        .center_x(Length::Fill);

        // Keyboard row for "Add a Host". With an empty chain there is
        // no hop row to default to, so this button takes the ring.
        let add_action = RowAction::activate(Message::Editor(EditorMessage::ChainEditorStartAdd));
        let add_btn: Element<'_, Message> = if total == 0 {
            self.modal_nav_slot_default(add_action, 8.0, false, add_btn.boxed())
        } else {
            self.modal_nav_slot(add_action, 8.0, false, add_btn.boxed())
        };

        column![
            header,
            Space::new().height(8),
            desc,
            Space::new().height(16),
            list,
            Space::new().height(12),
            add_btn,
        ].boxed()
    }

    /// Add mode: searchable host list whose selection appends a hop.
    fn chain_editor_add_view(&self) -> Element<'_, Message> {
        let header = dir_row(vec![
            chain_icon_button(
                iced_fonts::lucide::arrow_left(),
                Message::Editor(EditorMessage::ChainEditorCancelAdd),
                false,
            ),
            Space::new().width(10).boxed(),
            text(t("add_a_host"))
                .size(16)
                .color(OryxisColors::t().text_primary)
                .boxed(),
        ])
        .align_y(iced::Alignment::Center);

        let search = text_input(t("search_hosts_or_tabs"), &self.vaults.cur().chain_editor_search)
            .id(iced::widget::Id::new(CHAIN_SEARCH_ID))
            .on_input(|v| Message::Editor(EditorMessage::ChainEditorSearchChanged(v)))
            .padding(Padding {
                top: 14.0,
                right: 14.0,
                bottom: 14.0,
                left: 14.0,
            })
            .size(14)
            .style(crate::widgets::rounded_input_style)
            .align_x(dir_align_x());

        let needle = self.vaults.cur().chain_editor_search.to_lowercase();
        let editing_id = self.vaults.cur().editor_form.editing_id;

        let mut idxs: Vec<usize> = (0..self.vaults.cur().connections.len())
            .filter(|&i| {
                let c = &self.vaults.cur().connections[i];
                // Exclude the host being edited (a self-hop is a loop)
                // and any host already in the chain (no duplicates).
                if Some(c.id) == editing_id {
                    return false;
                }
                if self.vaults.cur().editor_form.jump_chain.contains(&c.id) {
                    return false;
                }
                if needle.is_empty() {
                    return true;
                }
                let group = c
                    .group_id
                    .and_then(|gid| self.vaults.cur().groups.iter().find(|g| g.id == gid))
                    .map(|g| g.label.to_lowercase())
                    .unwrap_or_default();
                // The effective login, like the hosts search.
                let user = self.effective_username(c).unwrap_or_default().to_lowercase();
                c.label.to_lowercase().contains(&needle)
                    || c.hostname.to_lowercase().contains(&needle)
                    || user.contains(&needle)
                    || group.contains(&needle)
            })
            .collect();
        // Hosts other hosts already hop through come first, the most used
        // first, then by label (issue #293): a bastion is picked again and
        // again, and in a long list it sat wherever its name put it.
        let hop_uses = chain_hop_uses(&self.vaults.cur().connections);
        idxs.sort_by(|a, b| {
            let (ca, cb) = (&self.vaults.cur().connections[*a], &self.vaults.cur().connections[*b]);
            let (ua, ub) = (hop_uses.get(&ca.id).copied().unwrap_or(0), hop_uses.get(&cb.id).copied().unwrap_or(0));
            ub.cmp(&ua).then_with(|| ca.label.to_lowercase().cmp(&cb.label.to_lowercase()))
        });

        let mut rows: Vec<Element<'_, Message>> = Vec::new();
        for (pos, ci) in idxs.iter().enumerate() {
            let conn = &self.vaults.cur().connections[*ci];
            let group_name = conn
                .group_id
                .and_then(|gid| self.vaults.cur().groups.iter().find(|g| g.id == gid))
                .map(|g| g.label.clone());
            let breadcrumb = match group_name {
                Some(g) => format!("{} / {}", t("personal"), g),
                None => t("personal").to_string(),
            };
            let zebra_bg = if pos % 2 == 1 {
                OryxisColors::t().bg_hover
            } else {
                Color::TRANSPARENT
            };
            let badge = self.chain_host_badge(Some(conn));
            // Keyboard row: Enter appends the hop (with no selection it
            // takes the top match, picker-family fallback). The back
            // arrow in the header is deliberately NOT recorded so index
            // 0 is always the best match, not "go back" (Esc pops the
            // sub-view already).
            let msg = Message::Editor(EditorMessage::ChainEditorAddHop(conn.id));
            rows.push(self.modal_nav_slot(
                RowAction::activate(msg.clone()),
                6.0,
                false,
                pick_row(badge, &conn.label, breadcrumb, zebra_bg, msg),
            ));
        }

        if rows.is_empty() {
            rows.push(
                container(
                    text(t("no_matches"))
                        .size(13)
                        .color(OryxisColors::t().text_muted),
                )
                .padding(Padding {
                    top: 24.0,
                    right: 16.0,
                    bottom: 24.0,
                    left: 16.0,
                })
                .center_x(Length::Fill)
                .boxed(),
            );
        }

        let list = scrollable(
            container(column(rows)).padding(Padding {
                top: 0.0,
                right: 10.0,
                bottom: 0.0,
                left: 0.0,
            }),
        )
        .height(Length::Fill);

        column![header, Space::new().height(16), search, Space::new().height(12), list].boxed()
    }

    /// "Personal / Group" breadcrumb for a connection, or just
    /// "Personal" when it has no group.
    fn breadcrumb_for(&self, c: &Connection) -> String {
        match c
            .group_id
            .and_then(|gid| self.vaults.cur().groups.iter().find(|g| g.id == gid))
        {
            Some(g) => format!("{} / {}", t("personal"), g.label),
            None => t("personal").to_string(),
        }
    }

    /// Build the colored host badge (custom icon + color, falling back
    /// to the detected-OS glyph) shown on each chain node. Mirrors the
    /// resolution used in the tab bar and new-tab picker so a host looks
    /// the same everywhere. A `None` connection (a since-deleted hop)
    /// gets a neutral muted circle.
    fn chain_host_badge<'a>(&self, conn: Option<&Connection>) -> Element<'a, Message> {
        const SIZE: f32 = 26.0;
        match conn {
            Some(c) => {
                let fallback = OryxisColors::t().accent;
                let (glyph, badge_color) = if let Some(name) = c.custom_icon.as_deref() {
                    (
                        crate::os_icon::custom_icon_glyph(name),
                        c.custom_color
                            .as_deref()
                            .and_then(crate::widgets::parse_hex_color)
                            .unwrap_or(fallback),
                    )
                } else {
                    let (g, default_color) =
                        crate::os_icon::resolve_icon(c.detected_os.as_deref(), fallback);
                    let color = c
                        .custom_color
                        .as_deref()
                        .or(c.color.as_deref())
                        .and_then(crate::widgets::parse_hex_color)
                        .unwrap_or(default_color);
                    (g, color)
                };
                let style = crate::widgets::resolve_host_icon_style(
                    c.icon_style.as_deref(),
                    &self.vaults.cur().prefs.default_host_icon,
                );
                let glyph_el: Element<'a, Message> = glyph.view(13.0, Color::WHITE);
                crate::widgets::host_icon(style, badge_color, &c.label, Some(glyph_el), SIZE)
            }
            None => {
                let glyph_el: Element<'a, Message> = iced_fonts::lucide::server()
                    .size(13)
                    .color(Color::WHITE)
                    .boxed();
                crate::widgets::host_icon(
                    HostIconStyle::Circular,
                    OryxisColors::t().text_muted,
                    "",
                    Some(glyph_el),
                    SIZE,
                )
            }
        }
    }

    /// One hop card with reorder (up/down) and remove controls.
    fn chain_hop_card<'a>(
        &self,
        idx: usize,
        total: usize,
        badge: Element<'a, Message>,
        label: String,
        breadcrumb: String,
    ) -> Element<'a, Message> {
        let info = column![
            text(label)
                .size(13)
                .font(iced::Font {
                    weight: iced::font::Weight::Semibold,
                    ..iced::Font::new(crate::theme::SYSTEM_UI_FAMILY)
                })
                .color(OryxisColors::t().text_primary),
            text(breadcrumb).size(11).color(OryxisColors::t().text_muted),
        ]
        .spacing(2);

        let up_msg = (idx > 0).then_some(Message::Editor(EditorMessage::ChainEditorMoveHopUp(idx)));
        let down_msg = (idx + 1 < total).then_some(Message::Editor(EditorMessage::ChainEditorMoveHopDown(idx)));

        let controls = dir_row(vec![
            opt_icon_button(iced_fonts::lucide::chevron_up(), up_msg.clone()),
            Space::new().width(2).boxed(),
            opt_icon_button(iced_fonts::lucide::chevron_down(), down_msg.clone()),
            Space::new().width(2).boxed(),
            chain_icon_button(
                iced_fonts::lucide::trash(),
                Message::Editor(EditorMessage::ChainEditorRemoveHop(idx)),
                true,
            ),
        ])
        .align_y(iced::Alignment::Center);

        let row = dir_row(vec![
            badge,
            Space::new().width(12).boxed(),
            info.boxed(),
            Space::new().width(Length::Fill).boxed(),
            controls.boxed(),
        ])
        .align_y(iced::Alignment::Center);

        let card: Element<'a, Message> = container(row)
            .padding(Padding {
                top: 10.0,
                right: 12.0,
                bottom: 10.0,
                left: 12.0,
            })
            .width(Length::Fill)
            .style(|_| container::Style {
                background: Some(Background::Color(OryxisColors::t().bg_surface)),
                border: Border {
                    radius: Radius::from(8.0),
                    color: OryxisColors::t().border,
                    width: 1.0,
                },
                ..Default::default()
            })
            .boxed();

        // Keyboard row: the card itself is not clickable, so Enter and
        // Space fire the remove button (its primary action) and
        // Left/Right reuse the picker prev/next channel to fire the
        // reorder arrows, absent at the chain ends just like the
        // buttons. Note the ring stays put after a reorder (index-based
        // selection): step onto the moved hop to keep dragging it. The
        // first hop is the surface default when the chain is non-empty.
        let action = RowAction {
            activate: Some(Message::Editor(EditorMessage::ChainEditorRemoveHop(idx))),
            prev: up_msg,
            next: down_msg,
            focus: None,
        };
        if idx == 0 {
            self.modal_nav_slot_default(action, 8.0, false, card)
        } else {
            self.modal_nav_slot(action, 8.0, false, card)
        }
    }
}

/// The "→ destination" node closing the chain (the host being edited).
/// Accent-tinted and non-interactive so it reads as the endpoint.
/// How many saved hosts use each host as a hop of their jump chain.
fn chain_hop_uses(connections: &[Connection]) -> std::collections::HashMap<uuid::Uuid, usize> {
    let mut uses = std::collections::HashMap::new();
    for c in connections {
        for hop in &c.jump_chain {
            *uses.entry(*hop).or_insert(0) += 1;
        }
    }
    uses
}

fn destination_card<'a>(badge: Element<'a, Message>, label: String) -> Element<'a, Message> {
    let row = dir_row(vec![
        badge,
        Space::new().width(12).boxed(),
        text(label)
            .size(13)
            .font(iced::Font {
                weight: iced::font::Weight::Semibold,
                ..iced::Font::new(crate::theme::SYSTEM_UI_FAMILY)
            })
            .color(OryxisColors::t().text_primary)
            .boxed(),
    ])
    .align_y(iced::Alignment::Center);

    container(row)
        .padding(Padding {
            top: 10.0,
            right: 12.0,
            bottom: 10.0,
            left: 12.0,
        })
        .width(Length::Fill)
        .style(|_| container::Style {
            background: Some(Background::Color(OryxisColors::t().bg_selected)),
            border: Border {
                radius: Radius::from(8.0),
                color: OryxisColors::t().accent,
                width: 1.0,
            },
            ..Default::default()
        })
        .boxed()
}

/// The downward arrow drawn between chain nodes.
fn chain_connector<'a>() -> Element<'a, Message> {
    container(
        iced_fonts::lucide::arrow_down()
            .size(14)
            .color(OryxisColors::t().text_muted),
    )
    .padding(Padding {
        top: 4.0,
        right: 0.0,
        bottom: 4.0,
        left: 0.0,
    })
    .center_x(Length::Fill)
    .boxed()
}

/// Selectable host row used by the add-a-hop list.
fn pick_row<'a>(
    badge: Element<'a, Message>,
    label: &'a str,
    breadcrumb: String,
    zebra_bg: Color,
    on_press: Message,
) -> Element<'a, Message> {
    let inner = dir_row(vec![
        badge,
        Space::new().width(12).boxed(),
        text(label.to_string())
            .size(13)
            .font(iced::Font {
                weight: iced::font::Weight::Semibold,
                ..iced::Font::new(crate::theme::SYSTEM_UI_FAMILY)
            })
            .color(OryxisColors::t().text_primary)
            .boxed(),
        Space::new().width(Length::Fill).boxed(),
        text(breadcrumb)
            .size(12)
            .color(OryxisColors::t().accent)
            .boxed(),
    ])
    .align_y(iced::Alignment::Center);

    button(
        container(inner)
            .padding(Padding {
                top: 8.0,
                right: 12.0,
                bottom: 8.0,
                left: 12.0,
            })
            .width(Length::Fill),
    )
    .on_press(on_press)
    .width(Length::Fill)
    .style(move |_, status| {
        let bg = match status {
            BtnStatus::Hovered => OryxisColors::t().bg_hover,
            _ => zebra_bg,
        };
        button::Style {
            background: Some(Background::Color(bg)),
            border: Border {
                radius: Radius::from(6.0),
                ..Default::default()
            },
            ..Default::default()
        }
    })
    .boxed()
}

/// Small square icon button. `danger` tints the glyph in the error
/// color (used for remove).
fn chain_icon_button<'a>(
    icon: iced::widget::Text<'a>,
    on_press: Message,
    danger: bool,
) -> Element<'a, Message> {
    let color = if danger {
        OryxisColors::t().error
    } else {
        OryxisColors::t().text_muted
    };
    button(icon.size(14).color(color))
        .on_press(on_press)
        .padding(6)
        .style(|_, status| {
            let bg = match status {
                BtnStatus::Hovered => OryxisColors::t().bg_hover,
                _ => Color::TRANSPARENT,
            };
            button::Style {
                background: Some(Background::Color(bg)),
                border: Border {
                    radius: Radius::from(6.0),
                    ..Default::default()
                },
                ..Default::default()
            }
        })
        .boxed()
}

/// Reorder arrow button: interactive when `on_press` is `Some`,
/// otherwise a dimmed non-interactive glyph (at the chain ends).
fn opt_icon_button<'a>(
    icon: iced::widget::Text<'a>,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    match on_press {
        Some(msg) => chain_icon_button(icon, msg, false),
        None => container(icon.size(14).color(OryxisColors::t().border))
            .padding(6)
            .boxed(),
    }
}
