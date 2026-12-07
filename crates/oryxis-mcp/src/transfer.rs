//! `sftp_upload` and `sftp_download`: transfer a file of any size between
//! the machine the server runs on and a host over SFTP, behind a switch
//! the user turns on in Settings > MCP Server (`mcp_server_allow_transfers`,
//! off by default, read per call like the server switch itself).
//!
//! The switch is its own because these tools touch the local disk: a client
//! that has no file access of its own (a chat app) gains local read/write
//! through here, and bytes move to or from a host the agent names.
//! `ssh_execute` already writes on the host; what this adds is local disk
//! access, and a file of any size, which a command line cannot carry.
//!
//! Rules for `sftp_upload`, for a caller that is not a person:
//!
//! - The local path is absolute and names a regular file (a link to one
//!   is followed). It is a path on the SERVER's machine; a Windows server
//!   driven from WSL reads `/mnt/<drive>/…` as that drive and any other
//!   absolute path inside the distro named by `ORYXIS_WSL_DISTRO` (the
//!   app writes it into the WSL entry), see [`local_path`].
//! - A remote path ending in `/`, or naming a directory, receives the
//!   file under its own name.
//! - An existing remote file is replaced only with `overwrite: true`, and
//!   keeps its permission bits (its owner becomes the login's, unless it
//!   was written in place). A failure to READ whether it exists (a
//!   permission error) is a failure, never "absent": that reading would
//!   replace a file the call was not allowed to replace.
//! - The bytes go to a scratch name renamed into place at the end, so a
//!   cancel, a stall or a dropped link leaves the real name untouched and
//!   the scratch is removed. A directory that refuses a new file while
//!   the target itself is writable (a group-writable file in a directory
//!   owned by someone else) takes the bytes in place instead, and the
//!   answer says so (`in_place`).
//! - `timeout_secs` bounds a STALL, not the transfer: the call fails when
//!   no byte moved for that long. Progress goes out as
//!   `notifications/progress` when the call carries a token.
//!
//! Rules for `sftp_download`:
//!
//! - `remote_path` must name a regular file on the host (a symlink to one
//!   is followed); a directory, special file or missing path is an error.
//! - `local_path` is absolute on the SERVER's machine, resolved through the
//!   same [`local_path`] helper (including WSL paths). Naming an existing
//!   directory, or ending in `/` (or `\` on Windows), receives the file
//!   under the remote file's own name (see [`local_target`]).
//! - The local parent directory must already exist (never created). An
//!   existing local file is replaced only with `overwrite: true`; otherwise
//!   the call fails and touches nothing.
//! - The bytes stream into a scratch `.oryxis-part` file next to the target
//!   and rename into place only on completion, so a cancel, a stall or a
//!   dropped link leaves any existing local file untouched and removes the
//!   scratch file.
//! - `timeout_secs` bounds a STALL, and progress goes out as
//!   `notifications/progress`, the same as `sftp_upload`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio::sync::watch;
use uuid::Uuid;

use oryxis_ssh::{SftpClient, SshError, UploadOptions};
use oryxis_vault::VaultStore;

use crate::handlers::{resolve_dial_plan, PlanError};
use crate::pool::cancelled;
use crate::progress::Progress;
use crate::server::Server;

/// The setting that unlocks the tool.
pub const ALLOW_TRANSFERS_SETTING: &str = "mcp_server_allow_transfers";

use oryxis_core::paths::WSL_DISTRO_ENV;

/// Default and ceiling for `timeout_secs`, a stall bound.
pub const DEFAULT_STALL_SECS: u64 = 60;
pub const MAX_STALL_SECS: u64 = 600;

/// How often the transfer is looked at: progress out, stall checked.
const TICK: Duration = Duration::from_millis(500);

/// Refuse unless the user switched transfers on. Read per call so the
/// toggle takes effect on the next request without a restart.
fn gate(vault: &VaultStore) -> Result<(), String> {
    let on = vault
        .get_setting(ALLOW_TRANSFERS_SETTING)
        .ok()
        .flatten()
        .is_some_and(|v| v == "true");
    if on {
        Ok(())
    } else {
        Err("File transfers over MCP are off. Turn on \"Allow the MCP server to send files to hosts\" \
             in Oryxis Settings > MCP Server."
            .to_string())
    }
}

/// The local file `raw` names, as this process opens it. `windows` is
/// whether the server runs on Windows, `wsl_distro` the distro a Linux
/// path belongs to there. Pure, so both platforms' readings are tested
/// on either.
pub fn local_path(raw: &str, windows: bool, wsl_distro: Option<&str>) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("local_path is empty".to_string());
    }
    if windows && raw.starts_with('/') {
        // `/mnt/<drive>` is WSL's mount of a Windows drive.
        let mut parts = raw.trim_start_matches('/').splitn(3, '/');
        let (root, drive) = (parts.next(), parts.next());
        if let (Some("mnt"), Some(drive)) = (root, drive) {
            if drive.len() == 1 && drive.chars().all(|c| c.is_ascii_alphabetic()) {
                let rest = parts.next().unwrap_or("").replace('/', "\\");
                return Ok(PathBuf::from(format!("{}:\\{rest}", drive.to_ascii_uppercase())));
            }
        }
        // Anything else lives inside the distro the client runs in.
        let Some(distro) = wsl_distro.map(str::trim).filter(|d| !d.is_empty()) else {
            return Err(format!(
                "{raw} is a path inside WSL, and this server does not know which distro: \
                 reinstall the Oryxis MCP entry from Oryxis Settings > MCP Server (it names the distro \
                 in {WSL_DISTRO_ENV}), or pass the file as /mnt/<drive>/... or <drive>:\\..."
            ));
        };
        let inside = raw.trim_start_matches('/').replace('/', "\\");
        return Ok(PathBuf::from(format!("\\\\wsl.localhost\\{distro}\\{inside}")));
    }
    let path = PathBuf::from(raw);
    let absolute = if windows {
        // `C:\...` or a UNC path; `\foo` is relative to a drive nobody named.
        raw.starts_with("\\\\") || (raw.len() >= 3 && raw.as_bytes()[1] == b':' && matches!(raw.as_bytes()[2], b'\\' | b'/'))
    } else {
        raw.starts_with('/')
    };
    if !absolute {
        return Err(format!(
            "local_path must be absolute ({raw}): this server's working directory is not the client's"
        ));
    }
    Ok(path)
}

/// Where the file lands: `remote` itself, or `remote/<name>` when it ends
/// in `/` or names a directory (`is_dir`).
fn remote_target(remote: &str, name: &str, is_dir: bool) -> String {
    if remote.ends_with('/') {
        format!("{remote}{name}")
    } else if is_dir {
        format!("{remote}/{name}")
    } else {
        remote.to_string()
    }
}

/// Whether `path` ends with a directory separator (`/` anywhere, or `\` on Windows).
fn has_trailing_sep(path: &std::path::Path, windows: bool) -> bool {
    let s = path.to_string_lossy();
    s.ends_with('/') || (windows && s.ends_with('\\'))
}

/// Last path component of a remote POSIX path, when it names a file
/// rather than a directory (`/`, trailing `/`, `.`, `..`).
fn remote_file_name(remote: &str) -> Option<&str> {
    let name = remote.rsplit('/').next()?;
    if name.is_empty() || name == "." || name == ".." {
        None
    } else {
        Some(name)
    }
}

/// Where a downloaded file lands: `local` itself, or `local/<name>` when
/// `local` ends in a separator (`/` or, on Windows, `\`) or names an
/// existing directory (`is_dir`). Pure, so both platforms' paths are
/// tested on either.
fn local_target(local: &std::path::Path, name: &str, is_dir: bool, windows: bool) -> PathBuf {
    let trailing = has_trailing_sep(local, windows);
    if !is_dir && !trailing {
        return local.to_path_buf();
    }
    if windows && !cfg!(windows) {
        let s = local.to_string_lossy();
        if trailing {
            PathBuf::from(format!("{s}{name}"))
        } else {
            PathBuf::from(format!("{s}\\{name}"))
        }
    } else {
        local.join(name)
    }
}

/// Resolve the local destination for a remote file named `remote_name`,
/// verifying the parent directory already exists (never creating one) and
/// enforcing `overwrite`. Returns `(final_path, replacing)`.
fn prepare_local_target(
    local: &std::path::Path,
    remote_name: &str,
    overwrite: bool,
    windows: bool,
) -> Result<(PathBuf, bool), String> {
    let trailing = has_trailing_sep(local, windows);
    let local_meta = match std::fs::metadata(local) {
        Ok(m) => Some(m),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("cannot check {}: {e}", local.display())),
    };
    let is_dir = local_meta.as_ref().is_some_and(|m| m.is_dir());

    if (is_dir || trailing) && !oryxis_ssh::sftp::is_safe_entry_name_on(remote_name, windows) {
        return Err(format!(
            "remote file name {remote_name:?} cannot be used inside a local directory; pass an explicit local_path"
        ));
    }

    let target = local_target(local, remote_name, is_dir, windows);

    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| format!("{} has no parent directory", target.display()))?;
    match std::fs::metadata(parent) {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err(format!("{} is not a directory", parent.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!("local directory {} does not exist", parent.display()));
        }
        Err(e) => return Err(format!("cannot check local directory {}: {e}", parent.display())),
    }

    let target_meta = if target == local {
        local_meta
    } else {
        match std::fs::metadata(&target) {
            Ok(m) => Some(m),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(format!("cannot check {}: {e}", target.display())),
        }
    };
    let replacing = match target_meta {
        Some(m) if m.is_dir() => {
            return Err(format!("{} is a directory", target.display()));
        }
        Some(_) => {
            if !overwrite {
                return Err(format!(
                    "{} already exists; pass overwrite: true to replace it",
                    target.display()
                ));
            }
            true
        }
        None => match std::fs::symlink_metadata(&target) {
            Ok(_) => {
                if !overwrite {
                    return Err(format!(
                        "{} already exists; pass overwrite: true to replace it",
                        target.display()
                    ));
                }
                true
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(format!("cannot check {}: {e}", target.display())),
        },
    };

    Ok((target, replacing))
}

/// What a remote `stat` said about a path.
enum Remote {
    Absent,
    File { mode: Option<u32>, size: u64 },
    Dir,
    Other,
}

/// `stat` read for a transfer decision: "no such file" is absent, any other
/// failure is an error (never a reason to assume absence).
async fn look(client: &SftpClient, path: &str) -> Result<Remote, String> {
    match client.stat(path).await {
        Ok(st) => Ok(match st.permissions.map(|p| p & 0o170000) {
            Some(0o040000) => Remote::Dir,
            Some(ft) if ft != 0 && ft != 0o100000 => Remote::Other,
            _ => Remote::File {
                mode: st.permissions.map(|p| p & 0o7777),
                size: st.size,
            },
        }),
        Err(SshError::Channel(why)) if why.contains(": No such file") => Ok(Remote::Absent),
        Err(e) => Err(format!("could not check {path} on the host: {e}")),
    }
}

/// `mode` as given: octal digits as a string (`"664"`, `"0644"`).
fn mode_param(params: Option<&Value>) -> Result<Option<u32>, String> {
    match params.and_then(|p| p.get("mode")) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            let digits = s.trim().trim_start_matches("0o");
            u32::from_str_radix(digits, 8)
                .ok()
                .filter(|m| *m <= 0o7777 && !digits.is_empty())
                .map(Some)
                .ok_or_else(|| format!("mode must be octal permission digits like \"644\", not {s:?}"))
        }
        Some(_) => Err("mode must be a string of octal digits, like \"644\"".to_string()),
    }
}

fn str_param<'a>(params: Option<&'a Value>, name: &str) -> Result<&'a str, String> {
    params
        .and_then(|p| p.get(name))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("Missing required parameter: {name}"))
}

fn overwrite_param(params: Option<&Value>) -> Result<bool, String> {
    match params.and_then(|p| p.get("overwrite")) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err("overwrite must be a boolean".to_string()),
    }
}

fn stall_param(params: Option<&Value>) -> Duration {
    Duration::from_secs(
        params
            .and_then(|p| p.get("timeout_secs"))
            .and_then(Value::as_u64)
            .unwrap_or(DEFAULT_STALL_SECS)
            .clamp(1, MAX_STALL_SECS),
    )
}

pub async fn handle_sftp_upload(
    server: &Server,
    params: Option<&Value>,
    mut cancel: watch::Receiver<bool>,
    progress: &Progress,
) -> Result<Value, String> {
    let id = Uuid::parse_str(str_param(params, "id")?).map_err(|_| "Invalid UUID".to_string())?;
    let raw_local = str_param(params, "local_path")?;
    let remote = str_param(params, "remote_path")?.trim().to_string();
    let overwrite = overwrite_param(params)?;
    let mode = mode_param(params)?;
    let stall = stall_param(params);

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

    let wsl_distro = std::env::var(WSL_DISTRO_ENV).ok();
    let local = local_path(raw_local, cfg!(windows), wsl_distro.as_deref())?;
    let meta = std::fs::metadata(&local).map_err(|e| format!("cannot read {}: {e}", local.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", local.display()));
    }
    let size = meta.len();
    let name = local
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| format!("{} has no file name", local.display()))?;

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
                "sftp_upload failed"
            );
            return Err(crate::handlers::describe_pool_failure(served, &plan.endpoints, &e));
        }
    };
    let client = &sftp.client;

    let first = look(client, &remote).await?;
    let target = remote_target(&remote, &name, matches!(first, Remote::Dir));
    let existing = if target == remote { first } else { look(client, &target).await? };
    let keep_mode = match existing {
        Remote::Absent => None,
        Remote::Dir => return Err(format!("{target} is a directory on the host")),
        Remote::Other => return Err(format!("{target} is not a regular file on the host")),
        Remote::File { mode: old, .. } if overwrite => old,
        Remote::File { .. } => {
            return Err(format!("{target} already exists on the host; pass overwrite: true to replace it"))
        }
    };
    let replacing = !matches!(existing, Remote::Absent);

    // A scratch name needs a new file in the target's directory. Probed
    // with a name of our own, so the answer is the directory's and not a
    // guess from an upload error.
    let dir = target.rsplit_once('/').map(|(d, _)| if d.is_empty() { "/" } else { d }).unwrap_or(".");
    let probe = format!("{}/.oryxis-probe-{}", dir.trim_end_matches('/'), Uuid::new_v4().simple());
    // Only the directory's own refusal leads to the in-place write, the
    // one path that cannot be taken back: a probe that timed out or lost
    // its link says nothing about the directory.
    let in_place = match client.create_file_exclusive(&probe).await {
        Ok(()) => {
            let _ = client.remove_file(&probe).await;
            false
        }
        Err(SshError::Channel(why)) if replacing && why.contains(": Permission denied") => true,
        Err(e) => return Err(format!("cannot create a file in {dir} on the host: {e}")),
    };

    let done = Arc::new(AtomicU64::new(0));
    // Boxed so the stop below DROPS it (closing its remote handle) before
    // the scratch is removed, rather than at the end of the scope.
    let mut upload = Box::pin(client.upload_from_options(
        &local,
        &target,
        UploadOptions {
            progress: Some(Arc::clone(&done)),
            temp_name: !in_place,
            ..UploadOptions::default()
        },
    ));
    let mut ticker = tokio::time::interval(TICK);
    let (mut last, mut moved_at) = (0u64, Instant::now());
    progress.report(0, size, &format!("Uploading {name}"));
    let outcome: Result<(), String> = loop {
        tokio::select! {
            result = &mut upload => break result.map_err(|e| e.to_string()),
            () = cancelled(&mut cancel) => break Err("cancelled".to_string()),
            _ = ticker.tick() => {
                let now = done.load(Ordering::Relaxed);
                if now != last {
                    last = now;
                    moved_at = Instant::now();
                    progress.report(now.min(size), size, &format!("Uploading {name}"));
                } else if moved_at.elapsed() >= stall {
                    break Err(format!("no byte moved for {}s", stall.as_secs()));
                }
            }
        }
    };
    if let Err(why) = outcome {
        // The upload future is dropped here, which stops it; its scratch
        // file is what is left to remove. An in-place write cannot be
        // taken back, and the answer says the target is incomplete.
        drop(upload);
        if in_place {
            return Err(format!("upload of {target} stopped ({why}); the file there is incomplete"));
        }
        client.discard_upload_scratch(&target).await;
        tracing::info!(host = %sftp.label, target = %target, error = %why, "sftp_upload failed");
        return Err(format!("upload of {target} stopped ({why}); nothing was written under that name"));
    }

    // A replaced file keeps its bits: the scratch was created with the
    // server's defaults. Written in place it never lost them, and it may
    // belong to someone else, whose bits this login cannot set.
    let applied = mode.or(keep_mode.filter(|_| !in_place));
    if let Some(bits) = applied {
        if let Err(e) = client.chmod(&target, bits).await {
            return Err(format!("{target} was uploaded, but its mode could not be set to {bits:o}: {e}"));
        }
    }
    progress.report(size, size, &format!("Uploaded {name}"));
    tracing::info!(
        host = %sftp.label,
        endpoint = %sftp.endpoint,
        reused = sftp.reused,
        dial_ms = sftp.dial_ms,
        elapsed_ms = started.elapsed().as_millis(),
        bytes = size,
        target = %target,
        in_place,
        "sftp_upload done"
    );
    let mut answer = json!({
        "remote_path": target,
        "bytes": size,
        "replaced": replacing,
        "vault": served.slug,
    });
    if let Some(bits) = applied {
        answer["mode"] = json!(format!("{bits:o}"));
    }
    if in_place {
        answer["in_place"] = json!(true);
    }
    Ok(answer)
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
    let overwrite = overwrite_param(params)?;
    let stall = stall_param(params);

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

    let wsl_distro = std::env::var(WSL_DISTRO_ENV).ok();
    let local = local_path(raw_local, cfg!(windows), wsl_distro.as_deref())?;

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

    let size = match look(client, &remote).await? {
        Remote::File { size, .. } if !remote.ends_with('/') => size,
        Remote::Dir | Remote::File { .. } => {
            return Err(format!("{remote} is a directory on the host"));
        }
        Remote::Absent => return Err(format!("{remote} does not exist on the host")),
        Remote::Other => return Err(format!("{remote} is not a regular file on the host")),
    };
    let name = remote_file_name(&remote)
        .ok_or_else(|| format!("{remote} has no file name"))?;
    let (target, replacing) = prepare_local_target(&local, name, overwrite, cfg!(windows))?;

    let done = Arc::new(AtomicU64::new(0));
    // Boxed so the stop below DROPS it (closing its local and remote handles)
    // before the scratch is removed, rather than at the end of the scope.
    let mut download = Box::pin(client.download_to_progress(
        &remote,
        &target,
        Some(size),
        Some(Arc::clone(&done)),
    ));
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
        // The download future is dropped here, which stops it and closes
        // its handles; its scratch file is what is left to remove.
        drop(download);
        SftpClient::discard_download_scratch(&target).await;
        tracing::info!(
            host = %sftp.label,
            remote = %remote,
            target = %target.display(),
            error = %why,
            "sftp_download failed"
        );
        return Err(format!(
            "download of {remote} to {} stopped ({why}); nothing was written under that name",
            target.display()
        ));
    }

    let written = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(size);
    progress.report(written, written, &format!("Downloaded {name}"));
    tracing::info!(
        host = %sftp.label,
        endpoint = %sftp.endpoint,
        reused = sftp.reused,
        dial_ms = sftp.dial_ms,
        elapsed_ms = started.elapsed().as_millis(),
        bytes = written,
        remote = %remote,
        target = %target.display(),
        "sftp_download done"
    );
    Ok(json!({
        "local_path": target.to_string_lossy(),
        "bytes": written,
        "replaced": replacing,
        "vault": served.slug,
    }))
}

/// `true` for the Windows path shapes `local_path` hands back.
#[cfg(test)]
fn is_windows_shape(p: &std::path::Path) -> bool {
    let s = p.to_string_lossy();
    s.starts_with("\\\\") || s.as_bytes().get(1) == Some(&b':')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wsl_mount_path_reads_as_its_drive_on_windows() {
        let p = local_path("/mnt/c/Users/wilso/Downloads/acf.zip", true, None).unwrap();
        assert_eq!(p, PathBuf::from("C:\\Users\\wilso\\Downloads\\acf.zip"));
        assert!(is_windows_shape(&p));
    }

    #[test]
    fn a_distro_path_reads_through_the_named_distro_on_windows() {
        let p = local_path("/home/wilson/acf.zip", true, Some("Ubuntu")).unwrap();
        assert_eq!(p, PathBuf::from("\\\\wsl.localhost\\Ubuntu\\home\\wilson\\acf.zip"));
    }

    #[test]
    fn a_distro_path_without_a_distro_is_refused_with_the_way_out() {
        let e = local_path("/home/wilson/acf.zip", true, None).unwrap_err();
        assert!(e.contains(WSL_DISTRO_ENV) && e.contains("/mnt/"), "{e}");
        // `/mnt` itself, or a longer first segment, is not a drive.
        assert!(local_path("/mnt/data/x", true, None).is_err());
    }

    #[test]
    fn windows_paths_pass_and_relative_ones_do_not() {
        assert!(local_path("C:\\Users\\x\\a.zip", true, None).is_ok());
        assert!(local_path("\\\\server\\share\\a.zip", true, None).is_ok());
        assert!(local_path("a.zip", true, None).is_err());
        assert!(local_path("\\a.zip", true, None).is_err());
    }

    #[test]
    fn unix_paths_are_taken_as_given_and_must_be_absolute() {
        assert_eq!(local_path("/mnt/c/x", false, None).unwrap(), PathBuf::from("/mnt/c/x"));
        assert_eq!(local_path(" /tmp/a ", false, None).unwrap(), PathBuf::from("/tmp/a"));
        assert!(local_path("tmp/a", false, None).is_err());
        assert!(local_path("", false, None).is_err());
    }

    #[test]
    fn a_folder_target_takes_the_file_under_its_own_name() {
        assert_eq!(remote_target("/srv/up/", "a.zip", false), "/srv/up/a.zip");
        assert_eq!(remote_target("/srv/up", "a.zip", true), "/srv/up/a.zip");
        assert_eq!(remote_target("/srv/up/b.zip", "a.zip", false), "/srv/up/b.zip");
    }

    #[test]
    fn mode_is_octal_digits_only() {
        let m = |v: Value| mode_param(Some(&json!({ "mode": v })));
        assert_eq!(m(json!("664")).unwrap(), Some(0o664));
        assert_eq!(m(json!("0644")).unwrap(), Some(0o644));
        assert_eq!(m(json!("0o755")).unwrap(), Some(0o755));
        assert!(m(json!("rw-r--r--")).is_err());
        assert!(m(json!("99")).is_err());
        assert!(m(json!(644)).is_err());
        assert!(m(json!("")).is_err());
    }

    #[test]
    fn a_local_folder_target_takes_the_remote_file_under_its_own_name() {
        use std::path::Path;
        // Unix: trailing `/` or existing directory joins the remote name;
        // a file path stays as given; `\` is not a separator on Unix.
        assert_eq!(local_target(Path::new("/tmp/dl/"), "a.zip", false, false), PathBuf::from("/tmp/dl/a.zip"));
        assert_eq!(local_target(Path::new("/tmp/dl"), "a.zip", true, false), PathBuf::from("/tmp/dl/a.zip"));
        assert_eq!(local_target(Path::new("/tmp/dl/b.zip"), "a.zip", false, false), PathBuf::from("/tmp/dl/b.zip"));
        assert_eq!(local_target(Path::new("/tmp/dl\\"), "a.zip", false, false), PathBuf::from("/tmp/dl\\"));

        // Windows: trailing `\` or `/`, or an existing directory, joins the remote name.
        assert_eq!(local_target(Path::new("C:\\dl\\"), "a.zip", false, true), PathBuf::from("C:\\dl\\a.zip"));
        assert_eq!(local_target(Path::new("C:/dl/"), "a.zip", false, true), PathBuf::from("C:/dl/a.zip"));
        assert_eq!(local_target(Path::new("C:\\dl"), "a.zip", true, true), PathBuf::from("C:\\dl\\a.zip"));
        assert_eq!(local_target(Path::new("C:\\dl\\b.zip"), "a.zip", false, true), PathBuf::from("C:\\dl\\b.zip"));

        // Relative local paths are refused by `local_path`.
        assert!(local_path("downloads/a.zip", false, None).is_err());
        assert!(local_path("downloads\\a.zip", true, None).is_err());
    }

    #[test]
    fn remote_file_name_extracts_plain_names_only() {
        assert_eq!(remote_file_name("/srv/logs/app.log"), Some("app.log"));
        assert_eq!(remote_file_name("app.log"), Some("app.log"));
        assert_eq!(remote_file_name("/srv/logs/"), None);
        assert_eq!(remote_file_name("/"), None);
        assert_eq!(remote_file_name("."), None);
        assert_eq!(remote_file_name(".."), None);
        assert_eq!(remote_file_name("/srv/.."), None);
        assert_eq!(remote_file_name(""), None);
    }

    #[test]
    fn prepare_local_target_enforces_parent_overwrite_and_directory_rules() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();

        // Existing directory (with or without trailing slash) takes the remote name.
        let (target, replacing) = prepare_local_target(base, "report.txt", false, cfg!(windows)).unwrap();
        assert_eq!(target, base.join("report.txt"));
        assert!(!replacing);

        let with_slash = PathBuf::from(format!("{}/", base.display()));
        let (target, replacing) = prepare_local_target(&with_slash, "report.txt", false, cfg!(windows)).unwrap();
        assert_eq!(target, base.join("report.txt"));
        assert!(!replacing);

        // Explicit new file in an existing parent directory succeeds.
        let explicit = base.join("saved.txt");
        let (target, replacing) = prepare_local_target(&explicit, "report.txt", false, cfg!(windows)).unwrap();
        assert_eq!(target, explicit);
        assert!(!replacing);

        // Existing file is refused without overwrite: true and untouched.
        std::fs::write(&explicit, b"original").unwrap();
        let err = prepare_local_target(&explicit, "report.txt", false, cfg!(windows)).unwrap_err();
        assert!(err.contains("overwrite: true"), "{err}");
        assert_eq!(std::fs::read(&explicit).unwrap(), b"original");

        // Same when resolved through a directory target.
        let in_dir = base.join("report.txt");
        std::fs::write(&in_dir, b"keep").unwrap();
        let err = prepare_local_target(base, "report.txt", false, cfg!(windows)).unwrap_err();
        assert!(err.contains("overwrite: true"), "{err}");
        assert_eq!(std::fs::read(&in_dir).unwrap(), b"keep");

        // overwrite: true allows replacement and reports replacing = true.
        let (target, replacing) = prepare_local_target(&explicit, "report.txt", true, cfg!(windows)).unwrap();
        assert_eq!(target, explicit);
        assert!(replacing);

        // Missing parent directory is refused and never created.
        let missing_dir = base.join("does-not-exist");
        let err = prepare_local_target(&missing_dir.join("out.txt"), "report.txt", false, cfg!(windows)).unwrap_err();
        assert!(err.contains("does not exist"), "{err}");
        assert!(!missing_dir.exists());

        let missing_dir_slash = PathBuf::from(format!("{}/", missing_dir.display()));
        let err = prepare_local_target(&missing_dir_slash, "report.txt", false, cfg!(windows)).unwrap_err();
        assert!(err.contains("does not exist"), "{err}");
        assert!(!missing_dir.exists());

        // A target that resolves to an existing directory is refused even with overwrite: true.
        let sub = base.join("sub");
        std::fs::create_dir(&sub).unwrap();
        let err = prepare_local_target(base, "sub", true, cfg!(windows)).unwrap_err();
        assert!(err.contains("is a directory"), "{err}");

        // Unsafe remote file names cannot be joined into a local directory.
        assert!(prepare_local_target(base, "../escape", false, cfg!(windows)).is_err());
        assert!(prepare_local_target(base, "a\\b", false, cfg!(windows)).is_err());
    }
}
