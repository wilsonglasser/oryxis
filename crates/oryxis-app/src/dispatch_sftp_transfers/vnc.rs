//! Starting a transfer whose remote side is a VNC session's file transfer:
//! the same queue as SFTP's (`TransferState` over a `VncLink`), built with
//! the VNC listing, run by one worker.

use iced::Task;

use crate::app::{Message, Oryxis, SftpMessage};
use crate::sftp_helpers::{
    ensure_local_space, is_safe_remote_entry_name, remote_join, unique_name_in_local_dir, walk_local_for_upload,
};
use crate::sftp_vnc::{VncLink, unique_remote_name, walk_for_download};
use crate::state::{SftpPaneSide, TransferItem, TransferKind, TransferState};

/// How deep a remote path is in the one path model.
fn depth(path: &str) -> usize {
    path.split('/').filter(|p| !p.is_empty()).count()
}

impl Oryxis {
    /// Local files and folders up into `remote_dir`; `unique_root` gives a
    /// single folder a free name there (Upload Folder), else each item's
    /// name conflict is asked as it comes.
    pub(super) fn vnc_upload(
        &mut self,
        files: oryxis_vnc::VncFiles,
        remote_dir: String,
        paths: Vec<std::path::PathBuf>,
        unique_root: bool,
        (owner, remote_side): (uuid::Uuid, SftpPaneSide),
    ) -> Task<Message> {
        Task::perform(
            async move {
                let link = VncLink::new(files);
                let mut queue = std::collections::VecDeque::new();
                for path in &paths {
                    let name = path.file_name().and_then(|s| s.to_str()).ok_or_else(|| crate::i18n::t("transfer_invalid_name").to_string())?.to_string();
                    let name = if unique_root && path.is_dir() {
                        unique_remote_name(&link, &remote_dir, &name).await?
                    } else {
                        name
                    };
                    let target = remote_join(&remote_dir, &name);
                    if path.is_dir() {
                        queue.push_back(TransferItem {
                            src: path.to_string_lossy().into_owned(),
                            dst: target.clone(),
                            is_dir: true,
                            size: None,
                        });
                        walk_local_for_upload(path, &target, &mut queue)?;
                    } else {
                        queue.push_back(TransferItem {
                            src: path.to_string_lossy().into_owned(),
                            dst: target,
                            is_dir: false,
                            size: path.metadata().map(|m| m.len()).ok(),
                        });
                    }
                }
                let label = match paths.as_slice() {
                    [one] => one.file_name().map_or_else(|| one.display().to_string(), |s| s.to_string_lossy().into_owned()),
                    many => crate::i18n::t("transfer_n_items").replace("{n}", &many.len().to_string()),
                };
                Ok::<TransferState, String>(
                    TransferState::new(TransferKind::Upload, label, queue, Vec::new(), None, None, 1).over_vnc(link),
                )
            },
            move |result| match result {
                Ok(state) => Message::Sftp(SftpMessage::SftpTransferQueueReady(owner, state)),
                Err(e) => Message::Sftp(SftpMessage::SftpOpResult(remote_side, e, true)),
            },
        )
    }

    /// Remote files and folders down into `local_dir`; `unique_root` gives
    /// a single folder a free local name (Download Folder). A drive itself,
    /// or `/`, is never taken whole.
    pub(super) fn vnc_download(
        &mut self,
        files: oryxis_vnc::VncFiles,
        local_dir: std::path::PathBuf,
        items: Vec<(String, bool)>,
        unique_root: bool,
        (owner, remote_side): (uuid::Uuid, SftpPaneSide),
    ) -> Task<Message> {
        Task::perform(
            async move {
                let drives = files.protocol().is_some_and(oryxis_vnc::FileProtocol::has_drives);
                let link = VncLink::new(files);
                let mut queue = std::collections::VecDeque::new();
                for (remote_path, is_dir) in &items {
                    if depth(remote_path) < if drives { 2 } else { 1 } {
                        return Err(crate::i18n::t("sftp_vnc_not_in_tree").to_string());
                    }
                    let name = remote_path.rsplit('/').find(|s| !s.is_empty()).unwrap_or(remote_path).to_string();
                    if !is_safe_remote_entry_name(&name) {
                        return Err(format!("{} ({name})", crate::i18n::t("sftp_unsafe_entry_name")));
                    }
                    let name = if unique_root && *is_dir { unique_name_in_local_dir(&local_dir, &name) } else { name };
                    let target = local_dir.join(&name);
                    if *is_dir {
                        queue.push_back(TransferItem {
                            src: remote_path.clone(),
                            dst: target.to_string_lossy().into_owned(),
                            is_dir: true,
                            size: None,
                        });
                        walk_for_download(&link, remote_path, &target, &mut queue).await?;
                    } else {
                        // The listing's size (a 32-bit one on some servers:
                        // a measure for the bar, never a check).
                        let parent = crate::sftp_helpers::parent_path(remote_path);
                        let size = link
                            .files
                            .list(&parent)
                            .await
                            .ok()
                            .and_then(|l| l.entries.into_iter().find(|e| e.name == name).map(|e| e.size));
                        queue.push_back(TransferItem {
                            src: remote_path.clone(),
                            dst: target.to_string_lossy().into_owned(),
                            is_dir: false,
                            size,
                        });
                    }
                }
                ensure_local_space(&local_dir, queue.iter().filter_map(|i| i.size).sum::<u64>())?;
                let label = match items.as_slice() {
                    [(one, _)] => one.rsplit('/').find(|s| !s.is_empty()).unwrap_or(one).to_string(),
                    many => crate::i18n::t("transfer_n_items").replace("{n}", &many.len().to_string()),
                };
                Ok::<TransferState, String>(
                    TransferState::new(TransferKind::Download, label, queue, Vec::new(), None, None, 1).over_vnc(link),
                )
            },
            move |result| match result {
                Ok(state) => Message::Sftp(SftpMessage::SftpTransferQueueReady(owner, state)),
                Err(e) => Message::Sftp(SftpMessage::SftpOpResult(remote_side, e, true)),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_paths_depth_counts_its_components() {
        assert_eq!(super::depth("/"), 0);
        assert_eq!(super::depth("/C:"), 1);
        assert_eq!(super::depth("/C:/Users/"), 2);
    }
}
