//! Note sidebar tab: the focused host's note (issue #321), rendered as
//! Markdown beside the live terminal, with a button into the editor.

use iced::Widget as _;
use iced::widget::{column, container, scrollable, text, Space};
use iced::{Element, Length, Padding};

use super::terminal::{chat_header_btn, icon_tooltip};
use crate::app::{EditorMessage, Message, Oryxis};
use crate::i18n::t;
use crate::state::{PaneOrigin, SidebarNote, TerminalSidebarTab, TerminalTab};
use crate::theme::OryxisColors;
use crate::widgets::{dir_align_x, dir_row};

const STAB: TerminalSidebarTab = TerminalSidebarTab::Note;

impl Oryxis {
    /// The saved host behind a tab's focused pane; `None` for a local
    /// shell or a quick connection.
    fn note_host(&self, tab: &TerminalTab) -> Option<&oryxis_core::models::Connection> {
        let PaneOrigin::Host(id) = &tab.active().origin else {
            return None;
        };
        self.vaults.cur().connections.iter().find(|c| c.id == *id)
    }

    /// Parse the note on screen when it changed since the last message:
    /// another pane focused, the editor saved, a sync applied, Privacy
    /// Mode flipped. Costs one comparison while nothing did, and nothing
    /// at all while the tab is not showing.
    pub(crate) fn refresh_sidebar_note(&mut self) {
        if !self.sidebar_tab_shown(STAB) {
            return;
        }
        let Some(conn) = self
            .cur_active_tab()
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
        let Some(source) = conn.notes.as_deref() else {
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
        };

        let header = dir_row(vec![
            text(t("host_note")).size(13).color(c.text_primary).boxed(),
            Space::new().width(Length::Fill).boxed(),
            self.sidebar_nav_slot(
                crate::keynav::SidebarRow::button(edit.clone()),
                STAB,
                6.0,
                icon_tooltip(chat_header_btn(iced_fonts::lucide::pencil(), edit), t("host_note_edit")),
            ),
        ])
        .align_y(iced::Alignment::Center);

        // A note this window has not parsed yet (another window changed
        // it) waits for the next message rather than drawing the old
        // text, or the unredacted one.
        let body: Element<'a, Message> = match self.sidebar_notes.get(&conn.id) {
            Some(note) if note.source == source && note.redacted == self.privacy_active(conn) => {
                iced::widget::markdown::view_with(
                    &note.items,
                    self.chat_markdown_settings(),
                    &NoteMdViewer { theme: self.theme() },
                )
                .boxed()
            }
            _ => Space::new().boxed(),
        };

        scrollable(
            container(
                column![header, Space::new().height(8), body]
                    .width(Length::Fill)
                    .align_x(dir_align_x()),
            )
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
