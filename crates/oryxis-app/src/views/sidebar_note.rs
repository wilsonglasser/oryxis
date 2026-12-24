//! Note sidebar tab: the focused host's note (issue #321), rendered as
//! Markdown beside the live terminal, with a button into the editor, and
//! under it the host's custom fields, each with a Copy button.

use iced::Widget as _;
use iced::widget::{column, container, scrollable, text, Space};
use iced::{Element, Length, Padding};

use super::terminal::{chat_header_btn, icon_tooltip};
use crate::app::{EditorMessage, Message, Oryxis};
use crate::i18n::t;
use crate::state::{PaneOrigin, SidebarNote, TerminalSidebarTab, TerminalTab};
use crate::theme::OryxisColors;
use crate::widgets::{dir_align_x, dir_row};
use oryxis_core::models::{Connection, CustomField, CustomFieldKind};

const STAB: TerminalSidebarTab = TerminalSidebarTab::Note;

impl Oryxis {
    /// The saved host behind a tab's focused pane; `None` for a local
    /// shell or a quick connection.
    fn note_host(&self, tab: &TerminalTab) -> Option<&Connection> {
        let PaneOrigin::Host(id) = &tab.active().origin else {
            return None;
        };
        self.vaults.cur().connections.iter().find(|c| c.id == *id)
    }

    /// Parse the note on screen when it changed since the last message:
    /// another pane focused, the editor saved, a sync applied, Privacy
    /// Mode flipped. Costs one comparison while nothing did, and nothing
    /// at all while the tab is not showing.
    ///
    /// Also what hides a revealed secret field: it stays only while its
    /// host's note is the one showing.
    pub(crate) fn refresh_sidebar_note(&mut self) {
        let shown = self.sidebar_tab_shown(STAB);
        let host = self
            .cur_active_tab()
            .filter(|_| shown)
            .and_then(|i| self.tabs.get(i))
            .and_then(|tab| self.note_host(tab));
        if self.sidebar_field_secret.is_some()
            && self.sidebar_field_secret.as_ref().map(|(id, ..)| *id) != host.map(|c| c.id)
        {
            self.sidebar_field_secret = None;
        }
        let Some(conn) = self
            .cur_active_tab()
            .filter(|_| shown)
            .and_then(|i| self.tabs.get(i))
            .and_then(|tab| self.note_host(tab))
        else {
            return;
        };
        let (id, private) = (conn.id, self.privacy_active(conn));
        let Some(source) = conn.notes.clone() else {
            self.sidebar_notes.remove(&id);
            return;
        };
        if self.sidebar_notes.get(&id).is_some_and(|n| n.source == source && n.redacted == private) {
            return;
        }
        let items = if private {
            let shown = crate::widgets::redact_for_display(
                &source,
                &self.privacy_terms(),
                self.privacy_classes(),
            );
            iced::widget::markdown::parse(&shown).collect()
        } else {
            iced::widget::markdown::parse(&source).collect()
        };
        self.sidebar_notes.insert(id, SidebarNote { source, redacted: private, items });
    }

    pub(crate) fn note_tab_content<'a>(&'a self, tab: &'a TerminalTab) -> Element<'a, Message> {
        let c = OryxisColors::t();
        let placeholder = |label: &'static str| -> Element<'a, Message> {
            text(label).size(12).color(OryxisColors::t().text_muted).boxed()
        };
        let Some(conn) = self.note_host(tab) else {
            return container(placeholder(t("host_note_unavailable")))
                .center_x(Length::Fill)
                .padding(Padding { top: 40.0, right: 12.0, bottom: 0.0, left: 12.0 })
                .boxed();
        };

        let edit = Message::Editor(EditorMessage::EditHostNote(conn.id));
        let fields: Vec<(&CustomField, &str)> = self
            .vaults
            .cur()
            .custom_fields
            .iter()
            .filter_map(|def| {
                let value = conn.custom_fields.iter().find(|v| v.field_id == def.id)?;
                Some((def, value.value.as_str()))
            })
            .collect();
        if conn.notes.is_none() && fields.is_empty() {
            let add = self.sidebar_nav_slot(
                crate::keynav::SidebarRow::button(edit.clone()),
                STAB,
                6.0,
                crate::widgets::outlined_button_owned(t("host_note_edit").to_string(), Some(edit)),
            );
            return container(
                column![placeholder(t("host_note_empty")), Space::new().height(12), add]
                    .align_x(iced::Alignment::Center),
            )
            .center_x(Length::Fill)
            .padding(Padding { top: 40.0, right: 12.0, bottom: 0.0, left: 12.0 })
            .boxed();
        }

        let title = if conn.notes.is_some() { t("host_note") } else { t("host_fields") };
        let header = dir_row(vec![
            text(title).size(13).color(c.text_primary).boxed(),
            Space::new().width(Length::Fill).boxed(),
            self.sidebar_nav_slot(
                crate::keynav::SidebarRow::button(edit.clone()),
                STAB,
                6.0,
                icon_tooltip(chat_header_btn(iced_fonts::lucide::pencil(), edit), t("host_note_edit")),
            ),
        ])
        .align_y(iced::Alignment::Center);
        let mut body = column![header, Space::new().height(8)]
            .width(Length::Fill)
            .align_x(dir_align_x());

        if let Some(source) = conn.notes.as_deref() {
            // A note this window has not parsed yet (another window
            // changed it) waits for the next message rather than drawing
            // the old text, or the unredacted one.
            if let Some(note) = self.sidebar_notes.get(&conn.id)
                && note.source == source
                && note.redacted == self.privacy_active(conn)
            {
                body = body.push(
                    iced::widget::markdown::view_with(
                        &note.items,
                        self.chat_markdown_settings(),
                        &NoteMdViewer { theme: self.theme() },
                    )
                    .boxed(),
                );
            }
            if !fields.is_empty() {
                body = body
                    .push(Space::new().height(14).boxed())
                    .push(
                        container(Space::new().height(1))
                            .width(Length::Fill)
                            .style(|_| container::Style {
                                background: Some(iced::Background::Color(OryxisColors::t().border)),
                                ..Default::default()
                            })
                            .boxed(),
                    )
                    .push(Space::new().height(12).boxed())
                    .push(text(t("host_fields")).size(13).color(c.text_primary).boxed())
                    .push(Space::new().height(8).boxed());
            }
        }
        for (def, value) in fields {
            body = body.push(self.sidebar_field(conn, def, value)).push(Space::new().height(10).boxed());
        }

        scrollable(
            container(body)
            .style(|_| container::Style {
                text_color: Some(OryxisColors::t().text_primary),
                ..Default::default()
            })
            .padding(Padding { top: 12.0, right: 14.0, bottom: 12.0, left: 14.0 }),
        )
        .id(crate::keynav::sidebar_scroll_id(STAB))
        .width(Length::Fill)
        .height(Length::Fill)
        .boxed()
    }

    /// One field: its name, its value, and Copy. A link also opens, and a
    /// secret shows only behind its eye.
    fn sidebar_field<'a>(
        &'a self,
        conn: &Connection,
        def: &'a CustomField,
        value: &'a str,
    ) -> Element<'a, Message> {
        let c = OryxisColors::t();
        let action = |icon: iced::widget::Text<'a>, tip: &'static str, press: Message| {
            self.sidebar_nav_slot(
                crate::keynav::SidebarRow::button(press.clone()),
                STAB,
                6.0,
                icon_tooltip(chat_header_btn(icon, press), tip),
            )
        };
        let mut ink = c.text_primary;
        let mut actions: Vec<Element<'a, Message>> = Vec::new();
        let (shown, copy) = if def.is_secret() {
            let toggle = Message::Editor(EditorMessage::ToggleHostSecret(conn.id, def.id));
            let revealed = self
                .sidebar_field_secret
                .as_ref()
                .filter(|(host, field, _)| (*host, *field) == (conn.id, def.id));
            let (icon, tip) = if revealed.is_some() {
                (iced_fonts::lucide::eye_off(), t("privacy_hide"))
            } else {
                (iced_fonts::lucide::eye(), t("privacy_reveal"))
            };
            actions.push(action(icon, tip, toggle));
            (
                revealed.map_or_else(|| "••••••••".to_string(), |(.., s)| s.to_string()),
                Message::Editor(EditorMessage::CopyHostSecret(conn.id, def.id)),
            )
        } else {
            if def.kind == CustomFieldKind::Link {
                ink = c.accent;
                let open = Message::OpenUrl(value.trim().to_string());
                actions.push(action(iced_fonts::lucide::external_link(), t("host_field_open"), open));
            }
            let shown = if self.privacy_active(conn) {
                crate::widgets::redact_for_display(value, &self.privacy_terms(), self.privacy_classes())
            } else {
                value.to_string()
            };
            (shown, Message::CopyToClipboard(value.to_string()))
        };
        actions.push(action(iced_fonts::lucide::copy(), t("terminal_copy"), copy));

        let mut row: Vec<Element<'a, Message>> = vec![
            container(text(shown).size(13).color(ink).wrapping(text::Wrapping::WordOrGlyph))
                .width(Length::Fill)
                .align_x(dir_align_x())
                .boxed(),
        ];
        row.extend(actions);
        column![
            text(def.name.as_str()).size(12).color(c.text_muted),
            dir_row(row).align_y(iced::Alignment::Center),
        ]
        .width(Length::Fill)
        .align_x(dir_align_x())
        .boxed()
    }
}

/// The note's Markdown: links open in the browser, and a code block has
/// a Copy button.
struct NoteMdViewer {
    theme: iced::Theme,
}

impl<'a> iced::widget::markdown::Viewer<'a, Message, iced::Theme, iced::Renderer> for NoteMdViewer {
    fn theme(&self) -> &iced::Theme {
        &self.theme
    }

    fn highlighter(&self) -> &dyn iced::widget::markdown::Highlighter<iced::Code, iced::Theme> {
        iced::widget::markdown::Catalog::highlighter(&self.theme)
    }

    fn on_link_click(url: iced::widget::markdown::Uri) -> Message {
        // `open_in_browser` refuses anything but a web or mail link, so a
        // note that came by import or sync cannot start another program.
        Message::OpenUrl(url)
    }

    fn code_block(
        &self,
        settings: iced::widget::markdown::Settings,
        _language: Option<&'a str>,
        code: &'a str,
        lines: &'a [iced::widget::markdown::Text],
    ) -> impl iced::advanced::Widget<Message, iced::Theme, iced::Renderer> + 'a {
        let body: Element<'a, Message> =
            iced::widget::markdown::code_block(self, settings, lines, Self::on_link_click).boxed();
        let copy = container(super::sidebar_chat::code_copy_button(code))
            .width(Length::Fill)
            .align_x(iced::alignment::Horizontal::Right)
            .padding(Padding { top: 4.0, right: 4.0, bottom: 0.0, left: 0.0 });
        iced::widget::Stack::<Element<'_, _>>::new().push(body).push(copy.boxed()).boxed()
    }
}
