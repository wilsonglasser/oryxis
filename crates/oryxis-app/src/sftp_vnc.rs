//! The two-pane browser's transfers over a VNC session's file transfer
//! (`oryxis_vnc::VncFiles`): the same queue items and conflict prompts as
//! SFTP's, one worker (the server serves one request at a time), every
//! item stopped by the transfer's cancel flag, a download written to a
//! `.oryxis-part` scratch and renamed whole, an abandoned upload left to
//! the server to drop (it never closes a file the end of which it was not
//! told).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::sftp_helpers::{
    TransferStepOutcome, is_safe_remote_entry_name, parent_path, remote_join, unique_name_in_local_dir, vnc_error_text,
};
use crate::state::{OverwriteAction, OverwriteDirection, OverwritePrompt, TransferItem};

/// A transfer's VNC side: the handle, and the flag a cancel raises.
#[derive(Clone)]
pub(crate) struct VncLink {
    pub files: oryxis_vnc::VncFiles,
    pub cancel: Arc<AtomicBool>,
}

impl VncLink {
    pub(crate) fn new(files: oryxis_vnc::VncFiles) -> Self {
        Self { files, cancel: Arc::new(AtomicBool::new(false)) }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
}

impl std::fmt::Debug for VncLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VncLink").field("cancelled", &self.cancelled()).finish()
    }
}

/// The bytes read from disk per send (CHOSEN: the session splits them in
/// its protocol's packets).
const READ_CHUNK: usize = 64 * 1024;

fn basename(path: &str) -> String {
    path.rsplit('/').find(|s| !s.is_empty()).unwrap_or(path).to_string()
}

/// The names in a remote folder.
async fn remote_names(link: &VncLink, dir: &str) -> Result<Vec<oryxis_vnc::RemoteEntry>, String> {
    link.files.list(dir).await.map(|l| l.entries).map_err(|e| vnc_error_text(&e))
}

/// A name not taken in the remote folder `dir`.
pub(crate) async fn unique_remote_name(link: &VncLink, dir: &str, base: &str) -> Result<String, String> {
    let names: std::collections::HashSet<String> = remote_names(link, dir).await?.into_iter().map(|e| e.name).collect();
    Ok(crate::sftp_helpers::unique_entry_name(base, |n| !names.contains(n)))
}

/// Walk a remote folder into the queue: its folders, then (as each is
/// reached) its files, every name checked as one plain component on this
/// machine before it is joined onto a local path.
pub(crate) fn walk_for_download<'a>(
    link: &'a VncLink,
    src: &'a str,
    dst: &'a std::path::Path,
    queue: &'a mut std::collections::VecDeque<TransferItem>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
    Box::pin(async move {
        for entry in remote_names(link, src).await? {
            if !is_safe_remote_entry_name(&entry.name) {
                return Err(format!("{} ({})", crate::i18n::t("sftp_unsafe_entry_name"), entry.name));
            }
            let child_src = remote_join(src, &entry.name);
            let child_dst = dst.join(&entry.name);
            if entry.is_dir {
                queue.push_back(TransferItem {
                    src: child_src.clone(),
                    dst: child_dst.to_string_lossy().into_owned(),
                    is_dir: true,
                    size: None,
                });
                walk_for_download(link, &child_src, &child_dst, queue).await?;
            } else {
                queue.push_back(TransferItem {
                    src: child_src,
                    dst: child_dst.to_string_lossy().into_owned(),
                    is_dir: false,
                    size: Some(entry.size),
                });
            }
        }
        Ok(())
    })
}

/// One local file to the remote path.
async fn upload_one(link: &VncLink, src: &std::path::Path, dst: &str, progress: Option<Arc<AtomicU64>>) -> Result<(), String> {
    let meta = tokio::fs::metadata(src).await.map_err(|e| format!("{}: {e}", src.display()))?;
    let mut file = tokio::fs::File::open(src).await.map_err(|e| format!("{}: {e}", src.display()))?;
    let mut upload = link.files.upload(dst, meta.len(), meta.modified().ok()).await.map_err(|e| vnc_error_text(&e))?;
    let mut buffer = vec![0u8; READ_CHUNK];
    loop {
        // Dropped unfinished: abandoned there, never closed as whole.
        if link.cancelled() {
            return Err(crate::i18n::t("sftp_vnc_cancelled").to_string());
        }
        let n = file.read(&mut buffer).await.map_err(|e| format!("{}: {e}", src.display()))?;
        if n == 0 {
            break;
        }
        upload.send(buffer[..n].to_vec()).await.map_err(|e| vnc_error_text(&e))?;
        if let Some(progress) = &progress {
            progress.fetch_add(n as u64, Ordering::Relaxed);
        }
    }
    upload.finish().await.map_err(|e| vnc_error_text(&e))
}

/// One remote file to the local path, through a scratch file renamed
/// whole (removed on any failure or cancel).
async fn download_one(link: &VncLink, src: &str, dst: &std::path::Path, progress: Option<Arc<AtomicU64>>) -> Result<(), String> {
    let mut scratch = dst.as_os_str().to_owned();
    scratch.push(".oryxis-part");
    let scratch = std::path::PathBuf::from(scratch);
    let result = async {
        let mut download = link.files.download(src).await.map_err(|e| vnc_error_text(&e))?;
        let mut file = tokio::fs::File::create(&scratch).await.map_err(|e| format!("{}: {e}", scratch.display()))?;
        let modified = loop {
            if link.cancelled() {
                return Err(crate::i18n::t("sftp_vnc_cancelled").to_string());
            }
            match download.chunks.recv().await {
                Some(Ok(oryxis_vnc::Chunk::Data(bytes))) => {
                    file.write_all(&bytes).await.map_err(|e| format!("{}: {e}", scratch.display()))?;
                    if let Some(progress) = &progress {
                        progress.fetch_add(bytes.len() as u64, Ordering::Relaxed);
                    }
                }
                Some(Ok(oryxis_vnc::Chunk::End { modified })) => break modified.or(download.modified),
                Some(Err(e)) => return Err(vnc_error_text(&e)),
                None => return Err(vnc_error_text(&oryxis_vnc::FileError::Closed)),
            }
        };
        file.flush().await.map_err(|e| format!("{}: {e}", scratch.display()))?;
        let file = file.into_std().await;
        if let Some(modified) = modified {
            let _ = file.set_modified(modified);
        }
        drop(file);
        tokio::fs::rename(&scratch, dst).await.map_err(|e| format!("{}: {e}", dst.display()))
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&scratch).await;
    }
    result
}

/// An upload item, its name checked against the remote folder first.
pub(crate) async fn do_upload_item(
    link: VncLink,
    item: TransferItem,
    overwrite_default: Option<OverwriteAction>,
    multi: bool,
    progress: Option<Arc<AtomicU64>>,
) -> Result<TransferStepOutcome, String> {
    if item.is_dir {
        // A folder already there is merged into.
        if let Err(e) = link.files.create_dir(&item.dst).await
            && link.files.list(&item.dst).await.is_err()
        {
            return Err(vnc_error_text(&e));
        }
        return Ok(TransferStepOutcome::Done);
    }
    let parent = parent_path(&item.dst);
    let name = basename(&item.dst);
    if let Some(existing) = remote_names(&link, &parent).await?.into_iter().find(|e| e.name == name) {
        if let Some(action) = overwrite_default {
            apply_upload_action(link, item, action, progress).await?;
            return Ok(TransferStepOutcome::Done);
        }
        let src_size = tokio::fs::metadata(&item.src).await.map(|m| m.len()).unwrap_or(0);
        let prompt = OverwritePrompt {
            dst_dir: parent,
            basename: name,
            src_size,
            dst_size: existing.size,
            direction: OverwriteDirection::Upload,
            multi,
            apply_to_all: false,
            owner: None,
            drop_upload_pane: None,
        };
        return Ok(TransferStepOutcome::Conflict { prompt, item });
    }
    upload_one(&link, std::path::Path::new(&item.src), &item.dst, progress).await?;
    Ok(TransferStepOutcome::Done)
}

/// The user's answer to an upload's name conflict.
pub(crate) async fn apply_upload_action(
    link: VncLink,
    item: TransferItem,
    action: OverwriteAction,
    progress: Option<Arc<AtomicU64>>,
) -> Result<(), String> {
    match action {
        OverwriteAction::Cancel => Ok(()),
        OverwriteAction::Replace => upload_one(&link, std::path::Path::new(&item.src), &item.dst, progress).await,
        // No offset exists in these protocols' uploads.
        OverwriteAction::Resume => Err(crate::i18n::t("sftp_vnc_unsupported").to_string()),
        OverwriteAction::ReplaceIfDifferent => {
            let local = tokio::fs::metadata(&item.src).await.map(|m| m.len()).unwrap_or(0);
            let parent = parent_path(&item.dst);
            let name = basename(&item.dst);
            let remote = remote_names(&link, &parent).await?.into_iter().find(|e| e.name == name).map(|e| e.size);
            if remote == Some(local) {
                return Ok(());
            }
            upload_one(&link, std::path::Path::new(&item.src), &item.dst, progress).await
        }
        OverwriteAction::Duplicate => {
            let parent = parent_path(&item.dst);
            let unique = unique_remote_name(&link, &parent, &basename(&item.dst)).await?;
            upload_one(&link, std::path::Path::new(&item.src), &remote_join(&parent, &unique), progress).await
        }
    }
}

/// A download item, the local name checked first.
pub(crate) async fn do_download_item(
    link: VncLink,
    item: TransferItem,
    overwrite_default: Option<OverwriteAction>,
    multi: bool,
    progress: Option<Arc<AtomicU64>>,
) -> Result<TransferStepOutcome, String> {
    if item.is_dir {
        tokio::fs::create_dir_all(&item.dst).await.map_err(|e| format!("mkdir {}: {e}", item.dst))?;
        return Ok(TransferStepOutcome::Done);
    }
    let dst = std::path::PathBuf::from(&item.dst);
    if let Ok(existing) = tokio::fs::metadata(&dst).await {
        if let Some(action) = overwrite_default {
            apply_download_action(link, item, action, progress).await?;
            return Ok(TransferStepOutcome::Done);
        }
        let prompt = OverwritePrompt {
            dst_dir: dst.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
            basename: dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| item.dst.clone()),
            src_size: item.size.unwrap_or(0),
            dst_size: existing.len(),
            direction: OverwriteDirection::Download,
            multi,
            apply_to_all: false,
            owner: None,
            drop_upload_pane: None,
        };
        return Ok(TransferStepOutcome::Conflict { prompt, item });
    }
    download_one(&link, &item.src, &dst, progress).await?;
    Ok(TransferStepOutcome::Done)
}

/// The user's answer to a download's name conflict.
pub(crate) async fn apply_download_action(
    link: VncLink,
    item: TransferItem,
    action: OverwriteAction,
    progress: Option<Arc<AtomicU64>>,
) -> Result<(), String> {
    let dst = std::path::PathBuf::from(&item.dst);
    match action {
        OverwriteAction::Cancel => Ok(()),
        OverwriteAction::Resume => Err(crate::i18n::t("resume_not_for_downloads").to_string()),
        OverwriteAction::Replace => download_one(&link, &item.src, &dst, progress).await,
        OverwriteAction::ReplaceIfDifferent => {
            let local = tokio::fs::metadata(&dst).await.map(|m| m.len()).unwrap_or(0);
            if item.size == Some(local) {
                return Ok(());
            }
            download_one(&link, &item.src, &dst, progress).await
        }
        OverwriteAction::Duplicate => {
            let parent = dst.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| std::path::PathBuf::from("."));
            let name = dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| item.dst.clone());
            let target = parent.join(unique_name_in_local_dir(&parent, &name));
            download_one(&link, &item.src, &target, progress).await
        }
    }
}
