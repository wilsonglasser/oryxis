//! `sftp_download`: a file on a host, saved over SFTP onto the machine the
//! server runs on, behind a switch of its own in Settings > MCP Server
//! (`mcp_server_allow_downloads`, off by default, read per call).
//!
//! Its own switch, not the upload's, because this tool WRITES the local
//! disk: a client with no file access of its own gains one through here,
//! and a file put where the user's shell or editor reads it (a
//! `~/.bashrc`, a script on the PATH) is code run locally. Turning on
//! uploads must not have turned that on too.
//!
//! The rules, for a caller that is not a person:
//!
//! - The remote path names one regular file (a link to one is followed);
//!   a directory is refused, never walked.
//! - The local path is absolute, on the SERVER's machine, read by the
//!   upload's own [`crate::transfer::local_path`] (a Windows server driven
//!   from WSL reads `/mnt/<drive>/...` as that drive and any other absolute
//!   path inside the distro). A path ending in a separator, or naming a
//!   directory, receives the file under the remote name, which has to be
//!   a plain file name. The directory has to exist: nothing is created.
//! - An existing local file is replaced only with `overwrite: true`.
//! - The bytes go to a scratch file beside the target
//!   (`<name>.oryxis-part`) renamed over it at the end, so a cancel, a
//!   stall or a dropped link leaves the target as it was; the scratch is
//!   removed.
//! - `timeout_secs` bounds a STALL, not the transfer. Progress goes out as
//!   `notifications/progress` when the call carries a token.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::watch;
use uuid::Uuid;

use oryxis_core::paths::WSL_DISTRO_ENV;
use oryxis_ssh::{SftpClient, SshError};
use oryxis_vault::VaultStore;

use crate::handlers::{resolve_dial_plan, PlanError};
use crate::pool::cancelled;
use crate::progress::Progress;
use crate::server::Server;
use crate::transfer::{local_path, str_param, DEFAULT_STALL_SECS, MAX_STALL_SECS, TICK};

/// The setting that unlocks the tool.
pub const ALLOW_DOWNLOADS_SETTING: &str = "mcp_server_allow_downloads";

/// Refuse unless the user switched downloads on. Read per call so the
/// toggle takes effect on the next request without a restart.
fn gate(vault: &VaultStore) -> Result<(), String> {
    let on = vault
        .get_setting(ALLOW_DOWNLOADS_SETTING)
        .ok()
        .flatten()
        .is_some_and(|v| v == "true");
    if on {
        Ok(())
    } else {
        Err("File downloads over MCP are off. Turn on \"Allow the MCP server to save files from hosts\" \
             in Oryxis Settings > MCP Server."
            .to_string())
    }
}

/// The last component of a remote path, if it can be a local file name:
/// not empty, not `.` or `..`, and no separator of either platform (a
/// host names its files, and a name carrying `..\` or `C:` must not steer
/// where the bytes land here).
pub fn remote_file_name(remote: &str) -> Result<String, String> {
    let name = remote.rsplit('/').find(|s| !s.is_empty()).unwrap_or("");
    let plain = !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['\\', '/', '\0'])
        && !(name.len() >= 2 && name.as_bytes()[1] == b':')
        // On Windows a device name (`CON`, `aux.txt`) or a trailing dot
        // or space would write somewhere other than the file named here.
        && oryxis_ssh::sftp::is_safe_entry_name_on(name, cfg!(windows));
    if plain {
        Ok(name.to_string())
    } else {
        Err(format!("{remote} does not end in a file name that can be saved here; pass a full local_path"))
    }
}

/// Whether the file is saved under the remote name: the raw local path
/// ends in a separator or names a directory.
fn takes_remote_name(raw: &str, is_dir: bool) -> bool {
    raw.trim_end().ends_with(['/', '\\']) || is_dir
}

/// Where the file lands: `local` itself, or `local/<name>` when the raw
/// path ends in a separator or `local` is a directory (`is_dir`).
pub fn local_target(local: &Path, raw: &str, name: &str, is_dir: bool) -> PathBuf {
    if takes_remote_name(raw, is_dir) {
        local.join(name)
    } else {
        local.to_path_buf()
    }
}

pub async fn handle_sftp_download(
    server: &Server,
    params: Option<&Value>,
    mut cancel: watch::Receiver<bool>,
    progress: &Progress,
) -> Result<Value, String> {
    let id = Uuid::parse_str(str_param(params, "id")?).map_err(|_| "Invalid UUID".to_string())?;
    let remote = str_param(params, "remote_path")?.trim().to_string();
    let raw_local = str_param(params, "local_path")?;
    let overwrite = match params.and_then(|p| p.get("overwrite")) {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err("overwrite must be a boolean".to_string()),
    };
    let stall = Duration::from_secs(
        params
            .and_then(|p| p.get("timeout_secs"))
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_STALL_SECS)
            .clamp(1, MAX_STALL_SECS),
    );

    let served = match server.holding_host(params, id) {
        Ok(served) => served,
        Err(e) => {
            for v in server.served() {
                v.pool.forget(id);
            }
            return Err(e);
        }
    };
    gate(&served.vault())?;
    let plan = match resolve_dial_plan(&served.vault(), id, Arc::clone(&served.refusals)) {
        Ok(plan) => plan,
        Err(PlanError::NotFound) => {
            served.pool.forget(id);
            return Err(PlanError::NotFound.into());
        }
        Err(e) => return Err(e.into()),
    };

    // Everything about the local side is settled before a byte is asked
    // for: a refusal here costs the host nothing.
    let wsl_distro = std::env::var(WSL_DISTRO_ENV).ok();
    let local = local_path(raw_local, cfg!(windows), wsl_distro.as_deref())?;
    // The remote name has to be one this machine can save only when the
    // file is saved under it; a full local_path names the file itself.
    let into_folder = takes_remote_name(raw_local, local.is_dir());
    let name = match remote_file_name(&remote) {
        Ok(name) => name,
        Err(e) if into_folder => return Err(e),
        Err(_) => local.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
    };
    let target = local_target(&local, raw_local, &name, local.is_dir());
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| format!("{} has no directory to save into", target.display()))?;
    if !parent.is_dir() {
        return Err(format!("{} is not a directory here (nothing is created)", parent.display()));
    }
    // `symlink_metadata`: a link at the target, even a dangling one, is
    // something already there, and the rename would replace it.
    let replacing = match std::fs::symlink_metadata(&target) {
        Ok(m) if m.is_dir() => return Err(format!("{} is a directory here", target.display())),
        Ok(_) if overwrite => true,
        Ok(_) => {
            return Err(format!(
                "{} already exists here; pass overwrite: true to replace it",
                target.display()
            ))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(format!("could not check {}: {e}", target.display())),
    };

    let started = Instant::now();
    served.refusals.clear_endpoints(&plan.endpoints);
    let sftp = match served.pool.sftp(&plan, cancel.clone()).await {
        Ok(sftp) => sftp,
        Err(e) => {
            tracing::info!(
                host = %e.label,
                endpoint = %e.endpoint,
                stage = e.stage,
                error = %e.error,
                "sftp_download failed"
            );
            return Err(crate::handlers::describe_pool_failure(served, &plan.endpoints, &e));
        }
    };
    let client = &sftp.client;

    let size = match client.stat(&remote).await {
        Ok(st) => match st.permissions.map(|p| p & 0o170000) {
            Some(0o040000) => {
                return Err(format!("{remote} is a directory on the host; sftp_download takes one file"))
            }
            Some(0o100000) | None => st.size,
            Some(_) => return Err(format!("{remote} is not a regular file on the host")),
        },
        Err(SshError::Channel(why)) if why.contains(": No such file") => {
            return Err(format!("{remote} does not exist on the host"))
        }
        Err(e) => return Err(format!("could not read {remote} on the host: {e}")),
    };

    let done = Arc::new(AtomicU64::new(0));
    // Boxed so the stop below DROPS it (closing its remote handle and the
    // scratch file) before the scratch is removed.
    let mut download = Box::pin(client.download_to_progress(&remote, &target, Some(size), Some(Arc::clone(&done))));
    let mut ticker = tokio::time::interval(TICK);
    let (mut last, mut moved_at) = (0u64, Instant::now());
    progress.report(0, size, &format!("Downloading {name}"));
    let outcome: Result<(), String> = loop {
        tokio::select! {
            result = &mut download => break result.map_err(|e| e.to_string()),
            () = cancelled(&mut cancel) => break Err("cancelled".to_string()),
            _ = ticker.tick() => {
                let now = done.load(Ordering::Relaxed);
                if now != last {
                    last = now;
                    moved_at = Instant::now();
                    progress.report(now.min(size), size, &format!("Downloading {name}"));
                } else if moved_at.elapsed() >= stall {
                    break Err(format!("no byte moved for {}s", stall.as_secs()));
                }
            }
        }
    };
    if let Err(why) = outcome {
        drop(download);
        SftpClient::discard_download_scratch(&target).await;
        tracing::info!(host = %sftp.label, remote = %remote, error = %why, "sftp_download failed");
        return Err(format!(
            "download of {remote} stopped ({why}); nothing was written to {}",
            target.display()
        ));
    }

    let bytes = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(size);
    progress.report(bytes, bytes, &format!("Downloaded {name}"));
    tracing::info!(
        host = %sftp.label,
        endpoint = %sftp.endpoint,
        reused = sftp.reused,
        dial_ms = sftp.dial_ms,
        elapsed_ms = started.elapsed().as_millis(),
        bytes,
        "sftp_download done"
    );
    Ok(json!({
        "local_path": target.to_string_lossy(),
        "bytes": bytes,
        "replaced": replacing,
        "vault": served.slug,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_remote_name_is_a_plain_file_name_or_refused() {
        assert_eq!(remote_file_name("/var/log/syslog").unwrap(), "syslog");
        assert_eq!(remote_file_name("backup.tar.gz").unwrap(), "backup.tar.gz");
        assert_eq!(remote_file_name("/srv/dir/").unwrap(), "dir");
        for bad in ["/", "", "/srv/..", "/srv/.", "/x/a\\..\\evil", "/x/C:evil"] {
            assert!(remote_file_name(bad).is_err(), "{bad:?}");
        }
        // A Windows device name or a trailing dot / space would land
        // somewhere else there; on unix they are ordinary names.
        for windows_only in ["/srv/CON", "/srv/aux.txt", "/srv/notes.", "/srv/notes "] {
            assert_eq!(remote_file_name(windows_only).is_err(), cfg!(windows), "{windows_only:?}");
        }
    }

    #[test]
    fn a_folder_destination_takes_the_remote_name() {
        let d = Path::new("/tmp/in");
        assert_eq!(local_target(d, "/tmp/in/", "a.log", false), PathBuf::from("/tmp/in/a.log"));
        assert_eq!(local_target(d, "/tmp/in", "a.log", true), PathBuf::from("/tmp/in/a.log"));
        assert_eq!(local_target(Path::new("/tmp/b.log"), "/tmp/b.log", "a.log", false), PathBuf::from("/tmp/b.log"));
        assert_eq!(
            local_target(Path::new("C:\\in"), "C:\\in\\", "a.log", false),
            Path::new("C:\\in").join("a.log")
        );
    }
}
