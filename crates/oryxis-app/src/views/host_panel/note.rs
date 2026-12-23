//! Host editor: the free-form note (issue #321).

use super::*;
use iced::widget::column;

/// Marks the whole section for the scroll `EditHostNote` does.
pub(crate) const HOST_NOTE_SECTION_ID: &str = "host-note-section";
/// The note box grows with its text up to this height, then scrolls.
const NOTE_MAX_HEIGHT: f32 = 260.0;
/// An empty note already reads as a multi-line field.
const NOTE_MIN_HEIGHT: f32 = 96.0;

impl Oryxis {
    /// The multi-line note. Enter writes a line here, so unlike the
    /// panel's single-line inputs it carries no submit.
    pub(super) fn hp_note_block(&self, is_ssh: bool) -> Element<'_, Message> {
        let id = iced::widget::Id::new("editor-note");
        let field = self.panel_nav_slot(
            crate::keynav::RowAction::input(id.clone()),
            crate::widgets::INPUT_RADIUS,
            container(
                text_editor(&self.vaults.cur().editor_note)
                    .id(id)
                    .placeholder(t("host_note_ph"))
                    .on_action(|a| Message::Editor(EditorMessage::EditorNoteChanged(a)))
                    .size(crate::widgets::FIELD_TEXT_SIZE)
                    .padding(10)
                    .height(Length::Shrink.min(NOTE_MIN_HEIGHT))
                    .style(crate::widgets::rounded_editor_style),
            )
            .height(Length::Shrink.max(NOTE_MAX_HEIGHT))
            .boxed(),
        );
        let mut col = column![field].width(Length::Fill).align_x(dir_align_x());
        // Said only where it is true: the MCP server is installed and
        // this host is exposed to it (SSH hosts only, see
        // `list_mcp_connections`).
        if is_ssh
            && self.vaults.cur().editor_form.mcp_enabled
            && self.cloud_provider_installed("mcp")
        {
            col = col.push(Space::new().height(6).boxed()).push(
                text(t("host_note_mcp_hint"))
                    .size(11)
                    .color(OryxisColors::t().text_muted)
                    .boxed(),
            );
        }
        col.boxed()
    }
}
