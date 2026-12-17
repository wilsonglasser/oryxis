//! Files dropped onto the SFTP surface from the OS.
//!
//! The drop arrives one path per event, so the paths are buffered and
//! flushed on a debounce; hover state is tracked alongside so the pane
//! can show where the drop will land.

#![allow(clippy::result_large_err)]

use iced::Task;

use crate::app::{SftpMessage, Message, Oryxis};
use super::SftpSides;

impl Oryxis {
    pub(super) fn handle_sftp_drops(
        &mut self,
        message: SftpMessage,
        sides: SftpSides,
    ) -> Result<Task<Message>, SftpMessage> {
        let SftpSides { remote: remote_side, local: _local_side, owner } = sides;
        match message {
            SftpMessage::SftpFileHovered => {
                self.sftp.drop_active = true;
                // The window-wide mirror the sidebar Files hint reads
                // (issue #167); `drop_active` only reaches the SFTP
                // surface's own outline.
                self.os_drop_hover = true;
            }
            SftpMessage::SftpFilesHoveredLeft => {
                self.sftp.drop_active = false;
                self.os_drop_hover = false;
            }
            SftpMessage::SftpFileDropped(path) => {
                self.os_drop_hover = false;
                // OS drops only land in a remote folder when the
                // hovered row is on the remote pane AND a folder.
                let target_folder = self
                    .sftp
                    .hovered_row
                    .as_ref()
                    .filter(|(s, _, is_dir)| *s == remote_side && *is_dir)
                    .map(|(_, p, _)| p.clone());
                self.sftp.drop_active = false;
                // Deliberately NOT gated on `drop_active`: a FileDropped
                // only ever arrives from a genuine OS drop, and requiring
                // the hover flag broke real gestures twice over. A
                // multi-file drop delivers one FileDropped per file, so
                // the first file consumed the flag and the rest were
                // silently ignored; and a missed/late FileHovered
                // (observed on Windows after a previous drop) killed the
                // whole next gesture. The flag now only powers the drop
                // highlight.
                if !self.sftp_surface_visible() {
                    // Not an SFTP drop at all: an SFTP tab exists (the
                    // owner gate above passed) but a terminal is what's
                    // on screen. Hand the file to the terminal drop
                    // router (#106) instead of swallowing it.
                    return Ok(self.buffer_terminal_drop(path));
                }
                // A drop on the LOCAL pane has nothing to do (the file is
                // already on this machine), so that is the one place it is
                // declined. Anywhere else lands on the remote pane: over it,
                // and also outside the dual-pane band altogether, because
                // the drop carries no position and the cursor is only as
                // fresh as the last pointer event: a platform that reports
                // no move during the drag leaves it wherever the pointer
                // was before.
                let on_local_pane = target_folder.is_none()
                    && self.cursor_pane_side().is_some_and(|side| side != remote_side);
                if on_local_pane {
                    return Ok(Task::none());
                }
                let pane = self.cur_sftp().pane(remote_side);
                if pane.client.is_none() && pane.vnc.is_none() {
                    self.sftp.pane_mut(remote_side).error = Some(crate::i18n::t("sftp_not_connected").to_string());
                    return Ok(Task::none());
                }
                // A multi-select drop arrives as one FileDropped per
                // file. Collect the burst and flush once, so it becomes
                // a single batch transfer instead of N transfers racing
                // for the queue UI. The first file of the gesture pins
                // the destination (folder row vs pane dir) for them all.
                if self.cur_sftp().pending_drops.is_empty() {
                    self.sftp.upload_dest_override = target_folder;
                    self.sftp.pending_drops.push(path);
                    return Ok(Task::perform(
                        async {
                            tokio::time::sleep(std::time::Duration::from_millis(
                                150,
                            ))
                            .await;
                        },
                        |_| Message::Sftp(SftpMessage::SftpDropFlush),
                    ));
                }
                self.sftp.pending_drops.push(path);
            }
            SftpMessage::SftpDropFlush => {
                let paths = std::mem::take(&mut self.sftp.pending_drops);
                // The upload handlers below consume `upload_dest_override`
                // (set when the burst started) before falling back to the
                // pane's remote dir.
                return Ok(upload_paths(paths, Message::Sftp));
            }
            SftpMessage::SftpPasteFilesResolved(paths) => {
                if paths.is_empty() {
                    return Ok(Task::none());
                }
                let pane = self.cur_sftp().pane(remote_side);
                if pane.client.is_none() && pane.vnc.is_none() {
                    self.sftp.pane_mut(remote_side).error = Some(crate::i18n::t("sftp_not_connected").to_string());
                    return Ok(Task::none());
                }
                // A paste goes into the folder the pane shows, never a
                // row: a selected folder row is where the user is looking
                // from, not where a file manager would paste.
                self.sftp.upload_dest_override = None;
                // The clipboard answered after the key, so the upload is
                // pinned to the surface that asked, not the one in front.
                return Ok(upload_paths(paths, move |m| Message::sftp_owned(Some(owner), m)));
            }
            m => return Err(m),
        }
        Ok(Task::none())
    }
}

/// Upload local paths into the remote pane: a lone FOLDER keeps its own
/// arm, which picks a non-colliding name instead of merging into an
/// existing one; anything else rides the batch, files alone included
/// (`SftpUpload` creates no `TransferState`, so a lone file would move
/// with no progress strip and no cancel).
fn upload_paths(
    mut paths: Vec<std::path::PathBuf>,
    wrap: impl Fn(SftpMessage) -> Message,
) -> Task<Message> {
    match paths.len() {
        0 => Task::none(),
        1 if paths[0].is_dir() => Task::done(wrap(SftpMessage::SftpUploadFolder(paths.remove(0)))),
        _ => Task::done(wrap(SftpMessage::SftpUploadBatch(paths))),
    }
}
