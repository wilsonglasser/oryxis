//! `impl Oryxis` for the SFTP sync transport: one reconcile round against
//! the shared snapshot file (download, LWW-merge into the vault, rebuild,
//! upload). The merge core lives in `oryxis-sync`
//! (`merge_snapshot` / `build_full_snapshot`); this glue resolves
//! credentials, opens the SFTP channel, and moves the bytes. See
//! `SFTP_SYNC_SPEC.md`.

use std::sync::{Arc, Mutex};

use iced::Task;

use oryxis_vault::VaultStore;

use crate::app::{SyncMessage, Message, Oryxis};
use crate::dispatch_sync::SyncRoundTrigger;
use crate::i18n::t;

/// Default snapshot filename appended when the user gives only a directory
/// (a remote path ending in `/`). Keeping it fixed means every device in a
/// group lands on the same file from the same directory.
const DEFAULT_SNAPSHOT_NAME: &str = "oryxis-sync.bin";

/// Split a remote path into `(parent_dir, basename)`. A path with no `/`
/// lives in the SFTP session's default directory, represented as `"."`
/// (every server resolves it to the login home). Used to probe existence
/// via a parent listing rather than a typed not-found error, which
/// russh-sftp collapses into an opaque string.
fn split_remote(remote: &str) -> (String, String) {
    match remote.rsplit_once('/') {
        Some((dir, base)) => {
            let dir = if dir.is_empty() { "/" } else { dir };
            (dir.to_string(), base.to_string())
        }
        None => (".".to_string(), remote.to_string()),
    }
}

impl Oryxis {
    /// Run one SFTP-sync round. Validates config from state, resolves
    /// credentials on the main thread, then performs connect + transfer +
    /// merge off-thread. Returns `Task::none()` (with an inline status) on
    /// any precondition failure, so the caller can fire it blindly.
    pub(crate) fn run_sftp_sync_round(&mut self, trigger: SyncRoundTrigger) -> Task<Message> {
        if self.vaults.cur().sync.sftp.in_progress {
            return Task::none();
        }
        // A locked vault has no master key to decrypt with; the
        // manual buttons must not rely on the lock screen hiding them.
        if !self.sync_round_allowed() {
            return Task::none();
        }
        // Another vault syncing with the same target would merge into
        // this one (`sync_targets`).
        if let Some(other) = self.sync_target_taken_by() {
            self.vaults.cur_mut().sync.sftp.status = Some(Err(Self::sync_target_taken_text(&other)));
            return Task::none();
        }

        let Some(host_id) = self.vaults.cur().sync.sftp.host_id else {
            self.vaults.cur_mut().sync.sftp.status = Some(Err(t("sftp_sync_no_host").to_string()));
            return Task::none();
        };
        let Some(mut conn) = self.vaults.cur().connections.iter().find(|c| c.id == host_id).cloned() else {
            self.vaults.cur_mut().sync.sftp.status = Some(Err(t("sftp_sync_no_host").to_string()));
            return Task::none();
        };
        // Same working copy every connect path dials: group inheritance
        // (D4) and the effective proxy, so the sync host authenticates
        // exactly like a terminal tab to it would.
        self.apply_group_inheritance(&mut conn);
        let remote_input = self.vaults.cur().sync.sftp.remote_path.trim();
        if remote_input.is_empty() {
            self.vaults.cur_mut().sync.sftp.status = Some(Err(t("sftp_sync_no_path").to_string()));
            return Task::none();
        }
        // Resolve the snapshot FILE path. The user may give just a
        // directory (the common case, ending in `/`): append the default
        // filename so we never read/write the directory itself. A path
        // that already names a file is used as-is (custom filename).
        let remote = if remote_input.ends_with('/') {
            format!("{remote_input}{DEFAULT_SNAPSHOT_NAME}")
        } else {
            remote_input.to_string()
        };
        let Some(vault) = &self.vaults.cur().store else {
            return Task::none();
        };
        // Group key: the typed buffer for a manual round, else the
        // stored value.
        let Some(key) = self.sync_round_passphrase(trigger) else {
            self.vaults.cur_mut().sync.sftp.status = Some(Err(t("sftp_sync_no_passphrase").to_string()));
            return Task::none();
        };

        // Round-scoped dedicated vault handle: the snapshot fns need an
        // `Arc<Mutex<VaultStore>>` but the app holds a plain handle. Same
        // pattern as `sync_runtime`; opened inside the task on the same
        // SQLite file (WAL makes concurrent handles safe).
        let db_path = vault.db_path().to_path_buf();
        let master_password = self.vaults.cur().master_password.clone();

        // Per-device temp-file tag. The upload writes a temp then renames
        // it over the shared snapshot; if two devices used the SAME temp
        // name their concurrent writes would interleave into one corrupt
        // blob, and every device would then fail to merge it and wedge the
        // sync permanently. A device-unique tag makes each rename install a
        // complete valid snapshot instead (last writer wins, missing edits
        // self-heal next round). The tag is generated once and kept local:
        // it is NOT a synced entity and NOT in the portable-settings
        // whitelist, so it can't collide via a connection that was synced
        // earlier over P2P.
        let device_tag = match vault
            .get_setting("sftp_sync_device_tag")
            .ok()
            .flatten()
            .filter(|s| !s.is_empty())
        {
            Some(tag) => tag,
            None => {
                let tag = uuid::Uuid::new_v4().to_string();
                let _ = vault.set_setting("sftp_sync_device_tag", &tag);
                tag
            }
        };

        // Connect parameters, resolved while we hold `&self`: strict
        // host key + approvals snapshot, because a sync round dials on
        // a timer with nobody watching to answer a prompt.
        let dial = self.prepare_unattended_dial(conn.clone());
        let op_to = self.sftp_op_timeout();

        // Reuse a live session if a terminal tab already points at this
        // host (skips a second auth + host-key dance). Mirrors the SFTP
        // backup path.
        let existing = self.tabs.iter().find_map(|tb| {
            let base = tb.label.trim_end_matches(" (disconnected)");
            if base == conn.label {
                // SSH handles only: a Telnet tab can't carry SFTP.
                tb.active_term().and_then(|p| p.session.as_ref()).and_then(|s| s.ssh()).cloned()
            } else {
                None
            }
        });

        self.vaults.cur_mut().sync.sftp.in_progress = true;
        self.vaults.cur_mut().sync.sftp.status = Some(Ok(t("sftp_sync_running").to_string()));
        // Remember what seals this snapshot, so the commit at the end
        // writes that key and not whatever the field holds by then.
        let passphrase = self.arm_round_passphrase(key);

        Task::perform(
            async move {
                // The group-secret derivation first: Argon2id, off the
                // UI thread (it used to run synchronously in the
                // handler, freezing the app for every round).
                let secret = tokio::task::spawn_blocking(move || {
                    oryxis_vault::derive_sync_secret(&passphrase).map_err(|e| e.to_string())
                })
                .await
                .unwrap_or_else(|e| Err(format!("join: {e}")))?;
                // 1. Obtain an SFTP client: reuse an open session, else a
                //    fresh SFTP-only connect with a STRICT host-key check
                //    (no ask channel -> the engine rejects unknown/changed
                //    keys instead of prompting in a background flow).
                //    Either way the client owns the connection: the round
                //    outlives a tab closed halfway through it.
                let client = if let Some(session) = existing {
                    session.open_sftp_owned().await.map_err(|e| e.to_string())?
                } else {
                    dial.open_sftp().await?
                };
                // Apply the user's configured per-op timeout so a slow
                // listing/transfer follows the same budget as the SFTP
                // browser (the client otherwise defaults to 30s).
                client.set_op_timeout(op_to);

                // 2. Distinguish "file absent" (first run) from a real
                //    error. A successful parent listing proves the link
                //    works; if the basename isn't there, the snapshot is
                //    genuinely absent. A listing error aborts the round so
                //    we never overwrite the remote on a transient failure.
                let (parent, base) = split_remote(&remote);
                let listing = client.list_dir(&parent).await.map_err(|e| e.to_string())?;
                let exists = listing.iter().any(|e| e.name == base);

                // 3. Round-scoped vault handle.
                let mut v = VaultStore::open(&db_path).map_err(|e| e.to_string())?;
                match master_password.as_deref() {
                    Some(pw) => v.unlock(pw).map_err(|e| e.to_string())?,
                    None => v.open_without_password().map_err(|e| e.to_string())?,
                }
                let v = Arc::new(Mutex::new(v));

                // 4. Merge the remote snapshot (if any) into the vault.
                let mut pulled = 0usize;
                if exists {
                    let blob = client.read_file(&remote).await.map_err(|e| e.to_string())?;
                    pulled = oryxis_sync::merge_snapshot(&v, &blob, &secret)
                        .map_err(|e| e.to_string())?;
                }

                // 5. Rebuild the full snapshot from the merged vault and
                //    upload it atomically: write a temp, then replace the
                //    target in one step. Prefer the posix-rename extension
                //    (atomic overwrite). If the server lacks it, fall back
                //    to remove + plain rename; the brief gap falls under
                //    the same read-modify-write self-heal as any sync race
                //    (delay, not loss).
                let snapshot = oryxis_sync::build_full_snapshot(&v, &secret)
                    .map_err(|e| e.to_string())?;
                let tmp = format!("{remote}.tmp.{device_tag}");
                client
                    .write_file(&tmp, &snapshot)
                    .await
                    .map_err(|e| e.to_string())?;
                if client.posix_rename(&tmp, &remote).await.is_err() {
                    let _ = client.remove_file(&remote).await;
                    client
                        .rename(&tmp, &remote)
                        .await
                        .map_err(|e| e.to_string())?;
                }

                Ok::<usize, String>(pulled)
            },
            |res| match res {
                Ok(pulled) => Message::Sync(SyncMessage::SftpDone(Ok(pulled))),
                Err(e) => Message::Sync(SyncMessage::SftpDone(Err(e))),
            },
        )
    }
}
