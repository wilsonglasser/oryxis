//! Background profile refresh, independent of the Discover panel:
//! the periodic tick, a single profile's sync, and the merge that
//! lands its result in the vault.
//!
//! The merge is the interesting half: cloud-owned fields follow the
//! provider, user-edited ones stick, and hosts that vanished from
//! the account are retired rather than deleted.

use super::*;

impl Oryxis {
    pub(super) fn handle_discover_profile_sync(
        &mut self,
        message: CloudMessage,
    ) -> Result<Task<Message>, CloudMessage> {
        match message {
            CloudMessage::CloudAutoRefreshTick => {
                // Fan out a sync for every configured profile. Each
                // sync is independent (own Task::perform), so a slow /
                // failing profile doesn't hold up the others. Empty
                // profile list short-circuits.
                let profile_ids: Vec<uuid::Uuid> =
                    self.vaults.cur().cloud_profiles.iter().map(|p| p.id).collect();
                let mut tasks: Vec<Task<Message>> = Vec::new();
                for pid in profile_ids {
                    tasks.push(self.handle_cloud(CloudMessage::CloudProfileSync(pid)));
                }
                return Ok(Task::batch(tasks));
            }
            CloudMessage::CloudProfileSyncNow(profile_id) => {
                // A person asked: everything that would stop the refresh
                // is said, and the outcome is told when it lands.
                self.overlay = None;
                let Some(profile) =
                    self.vaults.cur().cloud_profiles.iter().find(|p| p.id == profile_id)
                else {
                    return Ok(Task::none());
                };
                if self.cloud_provider_registry.get(&profile.provider).is_none() {
                    let text = crate::i18n::t("cloud_sync_plugin_missing")
                        .replace("{account}", &profile.label);
                    self.set_toast_secs(text, 6);
                    return Ok(Task::none());
                }
                if let Some(manual) = self.vaults.cur_mut().cloud_syncs.get_mut(&profile_id) {
                    // Already running (the auto-refresh got there first):
                    // this ask joins it and is told its outcome.
                    *manual = true;
                    return Ok(Task::none());
                }
                let task = self.start_cloud_profile_sync(profile_id);
                if let Some(manual) = self.vaults.cur_mut().cloud_syncs.get_mut(&profile_id) {
                    *manual = true;
                }
                return Ok(task);
            }
            CloudMessage::CloudProfileSync(profile_id) => {
                // The auto-refresh tick's ask: silent, and never a second
                // run beside one already on its way.
                if self.vaults.cur().cloud_syncs.contains_key(&profile_id) {
                    return Ok(Task::none());
                }
                return Ok(self.start_cloud_profile_sync(profile_id));
            }
            CloudMessage::CloudProfileSyncResult(profile_id, result) => {
                let manual = self
                    .vaults
                    .cur_mut()
                    .cloud_syncs
                    .remove(&profile_id)
                    .unwrap_or(false);
                let label = self
                    .vaults
                    .cur()
                    .cloud_profiles
                    .iter()
                    .find(|p| p.id == profile_id)
                    .map(|p| p.label.clone());
                let outcome = self.apply_cloud_profile_sync(profile_id, result);
                if manual && let Some(label) = label {
                    match outcome {
                        Ok(changed) => {
                            let text = crate::i18n::t("cloud_sync_done")
                                .replace("{account}", &label)
                                .replace("{n}", &changed.to_string());
                            self.set_toast_secs(text, 4);
                        }
                        Err(msg) => {
                            let text = crate::i18n::t("cloud_sync_failed")
                                .replace("{account}", &label)
                                .replace("{error}", &msg);
                            self.set_toast_secs(text, 8);
                        }
                    }
                }
            }
            // The parent routed us here, so a message that is not
            // in this family is a grouping mistake. Hand it back
            // rather than swallow it.
            m => return Err(m),
        }
        Ok(Task::none())
    }

    /// Run the provider's `discover` for one account and route the result
    /// to `CloudProfileSyncResult`, where the sticky-fields merge happens.
    /// Independent of the Discover panel. The account is marked as
    /// syncing (not asked by a person) only when the run starts.
    fn start_cloud_profile_sync(&mut self, profile_id: uuid::Uuid) -> Task<Message> {
        let Some(mut profile) = self
            .vaults.cur().cloud_profiles
            .iter()
            .find(|p| p.id == profile_id)
            .cloned()
        else {
            return Task::none();
        };
        let registry: Arc<CloudProviderRegistry> =
            self.cloud_provider_registry.clone();
        let Some(provider) = registry.get(&profile.provider) else {
            return Task::none();
        };
        if let Some(vault) = &self.vaults.cur().store {
            profile.secret =
                vault.get_cloud_profile_secret(&profile_id).ok().flatten();
        }
        self.vaults.cur_mut().cloud_syncs.insert(profile_id, false);
        Task::perform(
            async move { provider.discover(&profile).await },
            move |result| {
                Message::Cloud(CloudMessage::CloudProfileSyncResult(
                    profile_id,
                    result.map(Box::new).map_err(|e| e.to_string()),
                ))
            },
        )
    }

    /// Land one account's refresh in the vault. Answers how many hosts
    /// it changed, or the provider's error.
    fn apply_cloud_profile_sync(
        &mut self,
        profile_id: uuid::Uuid,
        result: Result<Box<oryxis_cloud::DiscoveryResult>, String>,
    ) -> Result<usize, String> {
        if self.vaults.cur().store.is_none() {
            return Ok(0);
        }
        match result {
            Ok(discovery) => {
                let now = chrono::Utc::now();
                // Index AWS-side EC2 results by instance id so
                // the merge below is O(N+M) instead of O(N*M).
                let by_id: std::collections::HashMap<
                    String,
                    &oryxis_cloud::DiscoveredEc2,
                > = discovery
                    .ec2
                    .iter()
                    .map(|e| (e.instance_id.clone(), e))
                    .collect();
                // Compute merge first so the vault save loop
                // doesn't have to fight a mutable borrow of
                // `self.vaults.cur().connections` during the diff.
                let mut updated: Vec<Connection> = Vec::new();
                let provider = crate::cloud_vm::provider_of(
                    &self.vaults.cur().cloud_profiles,
                    profile_id,
                );
                for conn in &self.vaults.cur().connections {
                    let Some(cref) = conn.cloud_ref.as_ref() else {
                        continue;
                    };
                    if cref.profile_id != profile_id {
                        continue;
                    }
                    if cref.resource_type != CloudResourceType::Ec2 {
                        continue;
                    }
                    let mut next = conn.clone();
                    let mut changed = false;
                    if let Some(found) = by_id.get(&cref.resource_id) {
                        if cref.orphaned_at.is_some()
                            && let Some(cr) = next.cloud_ref.as_mut()
                        {
                            cr.orphaned_at = None;
                            changed = true;
                        }
                        // Field-by-field merge: AWS wins unless
                        // the user flagged the field as
                        // customized post-import.
                        if !next
                            .customized_fields
                            .iter()
                            .any(|s| s == "label")
                        {
                            let new_label = found
                                .name
                                .clone()
                                .unwrap_or_else(|| found.instance_id.clone());
                            if next.label != new_label {
                                next.label = new_label;
                                changed = true;
                            }
                        }
                        if !next
                            .customized_fields
                            .iter()
                            .any(|s| s == "hostname")
                        {
                            let new_hostname = found
                                .public_dns
                                .clone()
                                .or_else(|| found.public_ip.clone())
                                .or_else(|| found.private_dns.clone())
                                .or_else(|| found.private_ip.clone())
                                .unwrap_or_default();
                            if !new_hostname.is_empty()
                                && next.hostname != new_hostname
                            {
                                next.hostname = new_hostname;
                                changed = true;
                            }
                        }
                        if !next
                            .customized_fields
                            .iter()
                            .any(|s| s == "username")
                        {
                            let new_username = crate::cloud_vm::username(
                                provider,
                                found.default_username.as_deref(),
                                next.username.as_deref(),
                            );
                            if next.username != new_username {
                                next.username = new_username;
                                changed = true;
                            }
                        }
                    } else {
                        // Resource absent upstream, mark orphan
                        // on first miss (preserve the
                        // timestamp on subsequent syncs so the
                        // "orphaned for N days" math stays
                        // stable).
                        if cref.orphaned_at.is_none()
                            && let Some(cr) = next.cloud_ref.as_mut()
                        {
                            cr.orphaned_at = Some(now);
                            changed = true;
                        }
                    }
                    if changed {
                        next.updated_at = now;
                        updated.push(next);
                    }
                }
                let cp_to_save = self
                    .vaults.cur().cloud_profiles
                    .iter()
                    .find(|p| p.id == profile_id)
                    .cloned()
                    .map(|mut cp| {
                        cp.last_discovered = Some(now);
                        cp
                    });
                if let Some(vault) = &self.vaults.cur().store {
                    // One transaction for the whole refresh batch
                    // (a save per row used to mean a commit per
                    // row), and patch the in-memory lists instead
                    // of re-reading the entire vault.
                    let _ = vault.begin_batch();
                    for conn in &updated {
                        let _ = vault.save_connection(conn, None);
                    }
                    if let Some(cp) = &cp_to_save {
                        let _ = vault.save_cloud_profile(cp, None);
                    }
                    if vault.commit_batch().is_err() {
                        vault.rollback_batch();
                    }
                }
                let changed_count = updated.len();
                for conn in updated {
                    if let Some(slot) =
                        self.vaults.cur_mut().connections.iter_mut().find(|c| c.id == conn.id)
                    {
                        *slot = conn;
                    } else {
                        self.vaults.cur_mut().connections.push(conn);
                    }
                }
                if let Some(cp) = cp_to_save
                    && let Some(slot) =
                        self.vaults.cur_mut().cloud_profiles.iter_mut().find(|p| p.id == cp.id)
                {
                    *slot = cp;
                }
                Ok(changed_count)
            }
            Err(msg) => {
                tracing::error!(
                    target = "oryxis::dispatch_cloud",
                    "cloud profile sync failed: {msg}"
                );
                Err(msg)
            }
        }
    }
}
