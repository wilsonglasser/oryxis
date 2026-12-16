//! Dynamic group handlers, the live ECS-tasks (etc.) resolve, the
//! "edit dynamic group" right-panel form (open, field changes, save),
//! the delete + per-card overlay menu, and the resolved-result fan-out.

use std::sync::Arc;

use iced::Task;
use oryxis_cloud::CloudProviderRegistry;

use crate::app::{CloudMessage, Message, Oryxis};
use crate::state::{DynamicGroupState, OverlayContent, OverlayState};

impl Oryxis {
    /// `true` when a dynamic (cloud-query) group's resolved children are
    /// missing or stale (older than the cache TTL) and should be
    /// re-resolved. Manual groups and in-flight / failed resolves return
    /// `false`: don't restart an in-flight resolve, and let the user retry
    /// a failure explicitly. Shared by the dashboard `OpenGroup` path and
    /// the new-tab picker drill-in so both honour the same TTL.
    pub(crate) fn dynamic_group_needs_resolve(&self, gid: uuid::Uuid) -> bool {
        self.vaults.cur().groups
            .iter()
            .any(|g| g.id == gid && g.cloud_query.is_some())
            && match self.cloud_dynamic_group_state.get(&gid) {
                None => true,
                Some(DynamicGroupState::Loaded { fetched_at, .. }) => {
                    chrono::Utc::now().signed_duration_since(*fetched_at)
                        > chrono::Duration::seconds(
                            crate::dispatch::DYNAMIC_GROUP_CACHE_TTL_SECS,
                        )
                }
                Some(_) => false,
            }
    }

    pub(super) fn handle_cloud_dynamic_group(
        &mut self,
        message: CloudMessage,
    ) -> Result<Task<Message>, CloudMessage> {
        match message {
            CloudMessage::DynamicGroupResolve(gid) => {
                let Some(group) = self.vaults.cur().groups.iter().find(|g| g.id == gid).cloned() else {
                    return Ok(Task::none());
                };
                let Some(query) = group.cloud_query.clone() else {
                    return Ok(Task::none());
                };
                let Some(profile) = self.resolve_cloud_profile(query.profile_id) else {
                    self.cloud_dynamic_group_state.insert(
                        gid,
                        DynamicGroupState::Failed(
                            "linked cloud profile no longer exists".into(),
                        ),
                    );
                    return Ok(Task::none());
                };
                let registry: Arc<CloudProviderRegistry> =
                    self.cloud_provider_registry.clone();
                let Some(provider) = registry.get(&profile.provider) else {
                    self.cloud_dynamic_group_state.insert(
                        gid,
                        DynamicGroupState::Failed(format!(
                            "provider \"{}\" not registered",
                            profile.provider
                        )),
                    );
                    return Ok(Task::none());
                };
                self.cloud_dynamic_group_state
                    .insert(gid, DynamicGroupState::Loading);
                return Ok(Task::perform(
                    async move { provider.resolve_query(&profile, &query).await },
                    move |result| {
                        Message::Cloud(CloudMessage::DynamicGroupResolved(gid, result.map_err(|e| e.to_string())))
                    },
                ));
            }
            CloudMessage::DynamicGroupResolved(gid, result) => {
                let next = match result {
                    Ok(hosts) => DynamicGroupState::Loaded {
                        hosts,
                        fetched_at: chrono::Utc::now(),
                    },
                    Err(msg) => DynamicGroupState::Failed(msg),
                };
                let loaded = matches!(next, DynamicGroupState::Loaded { .. });
                self.cloud_dynamic_group_state.insert(gid, next);
                // A deferred connect-to-current-task was waiting on this
                // resolve: replay it now that the listing is fresh. Only
                // on Loaded; a Failed resolve must not loop the resolve.
                if let Some(pending) = self
                    .pending_ecs_autoconnect
                    .take_if(|p| p.group_id == gid)
                {
                    if loaded {
                        return Ok(self.update(Message::Cloud(CloudMessage::EcsExecConnectFreshTask {
                            group_id: pending.group_id,
                            container: pending.container,
                            fallback_task_id: pending.fallback_task_id,
                        })));
                    }
                    self.show_error_dialog(
                        crate::i18n::t("ecs_exec_start_failed_title").to_string(),
                        crate::i18n::t("ecs_exec_no_running_tasks").to_string(),
                    );
                }
            }

            // ---- Edit dynamic group panel ----
            CloudMessage::EditDynamicGroup(gid) => {
                self.overlay = None;
                let Some(group) = self.vaults.cur().groups.iter().find(|g| g.id == gid).cloned() else {
                    return Ok(Task::none());
                };
                let Some(query) = group.cloud_query.clone() else {
                    return Ok(Task::none());
                };
                // Right-panel slot is mutually exclusive, close any
                // other panel that's currently open so the user
                // doesn't end up with two side-by-side editors.
                self.editor_flush_pending();
                self.vaults.cur_mut().panels.host_panel = false;
                // Drop what the host editor's eyes revealed.
                self.vaults.cur_mut().editor_form.sweep_secrets();
                self.vaults.cur_mut().cloud_form.visible = false;
                self.vaults.cur_mut().cloud_discover.visible = false;
                self.vaults.cur_mut().group_edit.visible = false;
                self.vaults.cur_mut().cloud_dynamic_form.visible = true;
                self.vaults.cur_mut().cloud_dynamic_form.group_id = Some(gid);
                self.vaults.cur_mut().cloud_dynamic_form.username =
                    query.template.username.clone().unwrap_or_default();
                self.vaults.cur_mut().cloud_dynamic_form.initial_command =
                    query.template.initial_command.clone().unwrap_or_default();
                self.vaults.cur_mut().cloud_dynamic_form.transport = query.template.transport;
                self.vaults.cur_mut().cloud_dynamic_form.selected_key = query.template.key_id.and_then(|kid| {
                    self.vaults.cur().keys.iter().find(|k| k.id == kid).map(|k| k.label.clone())
                });
                self.vaults.cur_mut().cloud_dynamic_form.selected_identity =
                    query.template.identity_id.and_then(|iid| {
                        self.vaults.cur().identities
                            .iter()
                            .find(|i| i.id == iid)
                            .map(|i| i.label.clone())
                    });
                self.vaults.cur_mut().cloud_dynamic_form.label = group.label.clone();
                self.vaults.cur_mut().cloud_dynamic_form.color = group.color.clone().unwrap_or_default();
                self.vaults.cur_mut().cloud_dynamic_form.icon = group.icon.clone().unwrap_or_default();
                // Full breadcrumb path, matching what the shared group
                // picker displays and what the save resolves first.
                self.vaults.cur_mut().cloud_dynamic_form.parent_label = group
                    .parent_id
                    .filter(|pid| self.vaults.cur().groups.iter().any(|g| g.id == *pid))
                    .map(|pid| oryxis_core::models::Group::path_of(&self.vaults.cur().groups, pid))
                    .unwrap_or_default();
                match &query.kind {
                    oryxis_core::models::cloud::CloudQueryKind::EcsTasks {
                        cluster,
                        service,
                        container,
                    } => {
                        self.vaults.cur_mut().cloud_dynamic_form.is_k8s = false;
                        self.vaults.cur_mut().cloud_dynamic_form.cluster = cluster.clone();
                        self.vaults.cur_mut().cloud_dynamic_form.service = service.clone();
                        self.vaults.cur_mut().cloud_dynamic_form.container = container.clone();
                        self.vaults.cur_mut().cloud_dynamic_form.k8s_context = String::new();
                        self.vaults.cur_mut().cloud_dynamic_form.namespace = String::new();
                        self.vaults.cur_mut().cloud_dynamic_form.k8s_selector_kind =
                            crate::state::K8sSelectorKind::Labels;
                        self.vaults.cur_mut().cloud_dynamic_form.k8s_selector_value = String::new();
                    }
                    oryxis_core::models::cloud::CloudQueryKind::K8sPods {
                        context,
                        namespace,
                        selector,
                    } => {
                        self.vaults.cur_mut().cloud_dynamic_form.is_k8s = true;
                        self.vaults.cur_mut().cloud_dynamic_form.k8s_context = context.clone();
                        self.vaults.cur_mut().cloud_dynamic_form.namespace = namespace.clone();
                        let (kind, value) = selector_to_form(selector);
                        self.vaults.cur_mut().cloud_dynamic_form.k8s_selector_kind = kind;
                        self.vaults.cur_mut().cloud_dynamic_form.k8s_selector_value = value;
                        self.vaults.cur_mut().cloud_dynamic_form.cluster = String::new();
                        self.vaults.cur_mut().cloud_dynamic_form.service = String::new();
                        self.vaults.cur_mut().cloud_dynamic_form.container = String::new();
                    }
                }
            }
            CloudMessage::HideDynamicGroupForm => {
                self.vaults.cur_mut().cloud_dynamic_form.visible = false;
                self.vaults.cur_mut().cloud_dynamic_form.group_id = None;
            }
            CloudMessage::DynamicGroupFormUsernameChanged(v) => {
                self.vaults.cur_mut().cloud_dynamic_form.username = v;
            }
            CloudMessage::DynamicGroupFormInitialCommandChanged(v) => {
                self.vaults.cur_mut().cloud_dynamic_form.initial_command = v;
            }
            CloudMessage::DynamicGroupFormTransportChanged(t) => {
                self.vaults.cur_mut().cloud_dynamic_form.transport = t;
            }
            CloudMessage::DynamicGroupFormKeyChanged(label) => {
                self.vaults.cur_mut().cloud_dynamic_form.selected_key = if label == "(none)" {
                    None
                } else {
                    Some(label)
                };
            }
            CloudMessage::DynamicGroupFormIdentityChanged(label) => {
                self.vaults.cur_mut().cloud_dynamic_form.selected_identity = if label == "(none)" {
                    None
                } else {
                    Some(label)
                };
            }
            CloudMessage::DynamicGroupFormLabelChanged(v) => {
                self.vaults.cur_mut().cloud_dynamic_form.label = v;
            }
            CloudMessage::DynamicGroupFormParentChanged(v) => {
                self.vaults.cur_mut().cloud_dynamic_form.parent_label = v;
            }
            CloudMessage::DynamicGroupFormClusterChanged(v) => {
                self.vaults.cur_mut().cloud_dynamic_form.cluster = v;
            }
            CloudMessage::DynamicGroupFormServiceChanged(v) => {
                self.vaults.cur_mut().cloud_dynamic_form.service = v;
            }
            CloudMessage::DynamicGroupFormContainerChanged(v) => {
                self.vaults.cur_mut().cloud_dynamic_form.container = v;
            }
            CloudMessage::DynamicGroupFormK8sContextChanged(v) => {
                self.vaults.cur_mut().cloud_dynamic_form.k8s_context = v;
            }
            CloudMessage::DynamicGroupFormNamespaceChanged(v) => {
                self.vaults.cur_mut().cloud_dynamic_form.namespace = v;
            }
            CloudMessage::DynamicGroupFormK8sSelectorKindChanged(k) => {
                self.vaults.cur_mut().cloud_dynamic_form.k8s_selector_kind = k;
            }
            CloudMessage::DynamicGroupFormK8sSelectorValueChanged(v) => {
                self.vaults.cur_mut().cloud_dynamic_form.k8s_selector_value = v;
            }
            CloudMessage::ShowIconPickerForDynamicGroupForm => {
                // Pre-fill the picker from the current form values so
                // re-opens preserve the user's in-flight selection.
                // Fallback to `server` so the preview always renders.
                let icon = if self.vaults.cur().cloud_dynamic_form.icon.trim().is_empty() {
                    "server".to_string()
                } else {
                    self.vaults.cur().cloud_dynamic_form.icon.trim().to_string()
                };
                self.vaults.cur_mut().icon_picker.icon = Some(icon);
                let color = self.vaults.cur().cloud_dynamic_form.color.trim().to_string();
                self.vaults.cur_mut().icon_picker.color = if color.is_empty() { None } else { Some(color.clone()) };
                self.vaults.cur_mut().icon_picker.hex_input = color;
                self.vaults.cur_mut().icon_picker.clear_targets();
                self.vaults.cur_mut().icon_picker.for_group_form = true;
                self.vaults.cur_mut().panels.icon_picker = true;
            }
            CloudMessage::SaveDynamicGroup => {
                let Some(gid) = self.vaults.cur().cloud_dynamic_form.group_id else {
                    return Ok(Task::none());
                };
                let Some(mut group) = self.vaults.cur().groups.iter().find(|g| g.id == gid).cloned()
                else {
                    return Ok(Task::none());
                };
                let Some(mut query) = group.cloud_query.clone() else {
                    return Ok(Task::none());
                };
                query.template.username =
                    if self.vaults.cur().cloud_dynamic_form.username.trim().is_empty() {
                        None
                    } else {
                        Some(self.vaults.cur().cloud_dynamic_form.username.trim().to_string())
                    };
                query.template.initial_command =
                    if self.vaults.cur().cloud_dynamic_form.initial_command.trim().is_empty() {
                        None
                    } else {
                        Some(self.vaults.cur().cloud_dynamic_form.initial_command.clone())
                    };
                query.template.transport = self.vaults.cur().cloud_dynamic_form.transport;
                query.template.key_id = self
                    .vaults.cur().cloud_dynamic_form.selected_key
                    .as_ref()
                    .and_then(|label| {
                        self.vaults.cur().keys.iter().find(|k| &k.label == label).map(|k| k.id)
                    });
                query.template.identity_id = self
                    .vaults.cur().cloud_dynamic_form.selected_identity
                    .as_ref()
                    .and_then(|label| {
                        self.vaults.cur().identities
                            .iter()
                            .find(|i| &i.label == label)
                            .map(|i| i.id)
                    });
                // ECS query fields: persist the user's edits so the
                // next resolve targets the new cluster/service/container
                // triple. Blank values are kept as-is (the user can
                // intentionally clear; AWS-side resolve will error
                // visibly).
                match &mut query.kind {
                    oryxis_core::models::cloud::CloudQueryKind::EcsTasks {
                        cluster,
                        service,
                        container,
                    } => {
                        *cluster = self.vaults.cur().cloud_dynamic_form.cluster.trim().to_string();
                        *service = self.vaults.cur().cloud_dynamic_form.service.trim().to_string();
                        *container = self.vaults.cur().cloud_dynamic_form.container.trim().to_string();
                    }
                    // K8s query fields: persist context / namespace and the
                    // parsed `k=v,k=v` label selector.
                    oryxis_core::models::cloud::CloudQueryKind::K8sPods {
                        context,
                        namespace,
                        selector,
                    } => {
                        *context = self.vaults.cur().cloud_dynamic_form.k8s_context.trim().to_string();
                        *namespace = self.vaults.cur().cloud_dynamic_form.namespace.trim().to_string();
                        *selector = form_to_selector(
                            self.vaults.cur().cloud_dynamic_form.k8s_selector_kind,
                            &self.vaults.cur().cloud_dynamic_form.k8s_selector_value,
                        );
                    }
                }
                group.cloud_query = Some(query);
                let new_label = self.vaults.cur().cloud_dynamic_form.label.trim();
                if !new_label.is_empty() {
                    group.label = new_label.to_string();
                }
                group.color = if self.vaults.cur().cloud_dynamic_form.color.trim().is_empty() {
                    None
                } else {
                    Some(self.vaults.cur().cloud_dynamic_form.color.trim().to_string())
                };
                group.icon = if self.vaults.cur().cloud_dynamic_form.icon.trim().is_empty() {
                    None
                } else {
                    Some(self.vaults.cur().cloud_dynamic_form.icon.trim().to_string())
                };
                // Parent picker resolution, shared with the host and
                // group editors: full breadcrumb path first (what the
                // picker fills in), bare label as the typed fallback.
                // Empty / unmatched = root. Only a manual folder
                // (`cloud_query.is_none()`) is a valid container, so
                // the match skips dynamic groups, otherwise a label
                // shared with a dynamic group (e.g. two "ECS Example"
                // rows, one folder + one cloud group) could re-home
                // this group under the dynamic one, where it never
                // renders again. Mirrors the import-side filter in
                // `dispatch_cloud/discovery.rs`.
                group.parent_id = oryxis_core::models::Group::resolve_path_or_label(
                    &self.vaults.cur().groups,
                    &self.vaults.cur().cloud_dynamic_form.parent_label,
                    &std::collections::HashSet::from([gid]),
                );
                group.updated_at = chrono::Utc::now();
                if let Some(vault) = &self.vaults.cur().store
                    && vault.save_group(&group).is_ok()
                {
                    self.vaults.cur_mut().cloud_dynamic_form.visible = false;
                    self.vaults.cur_mut().cloud_dynamic_form.group_id = None;
                    self.load_data_from_vault();
                }
            }
            CloudMessage::DeleteDynamicGroup(gid) => {
                self.overlay = None;
                if let Some(vault) = &self.vaults.cur().store {
                    let _ = vault.delete_group(&gid);
                    self.cloud_dynamic_group_state.remove(&gid);
                    // If the user was viewing this group, kick them
                    // back to root so they don't see a blank panel
                    // pointing at a deleted row.
                    if self.cur_nav().active_group == Some(gid) {
                        self.nav.active_group = None;
                    }
                    self.load_data_from_vault();
                }
            }
            CloudMessage::ShowDynamicGroupCardMenu(gid) => {
                let anchor = self.keynav_take_menu_anchor();
                self.overlay = Some(OverlayState {
                    content: OverlayContent::DynamicGroupActions(gid),
                    x: anchor.0,
                    y: anchor.1,
                });
            }
            CloudMessage::DynamicGroupCardHovered(gid) => {
                self.nav.hover.dynamic_group_card = Some(gid);
            }
            CloudMessage::DynamicGroupCardUnhovered(id) => {
                self.nav.hover.leave_dynamic_group_card(id);
            }
            m => return Err(m),
        }
        Ok(Task::none())
    }
}

/// Turn a `PodSelector` into the editor's `(kind, value)` pair. For
/// `Labels` the value is the `k=v,k=v` string; for the name-based kinds
/// it's the resource name.
fn selector_to_form(
    selector: &oryxis_core::models::cloud::PodSelector,
) -> (crate::state::K8sSelectorKind, String) {
    use crate::state::K8sSelectorKind as K;
    use oryxis_core::models::cloud::PodSelector;
    match selector {
        PodSelector::Labels(m) => (
            K::Labels,
            m.iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(","),
        ),
        PodSelector::Deployment(name) => (K::Deployment, name.clone()),
        PodSelector::StatefulSet(name) => (K::StatefulSet, name.clone()),
        PodSelector::Name(name) => (K::Name, name.clone()),
    }
}

/// Build a `PodSelector` from the editor's `(kind, value)`. `Labels` parses
/// the `k=v,k=v` string (blank / malformed pairs dropped); the name-based
/// kinds take the trimmed value as the resource name.
fn form_to_selector(
    kind: crate::state::K8sSelectorKind,
    value: &str,
) -> oryxis_core::models::cloud::PodSelector {
    use crate::state::K8sSelectorKind as K;
    use oryxis_core::models::cloud::PodSelector;
    match kind {
        K::Labels => {
            let map: std::collections::BTreeMap<String, String> = value
                .split(',')
                .filter_map(|pair| {
                    let (k, v) = pair.split_once('=')?;
                    let (k, v) = (k.trim(), v.trim());
                    (!k.is_empty()).then(|| (k.to_string(), v.to_string()))
                })
                .collect();
            PodSelector::Labels(map)
        }
        K::Deployment => PodSelector::Deployment(value.trim().to_string()),
        K::StatefulSet => PodSelector::StatefulSet(value.trim().to_string()),
        K::Name => PodSelector::Name(value.trim().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::K8sSelectorKind as K;
    use oryxis_core::models::cloud::PodSelector;

    #[test]
    fn labels_round_trip_through_form() {
        let (kind, value) = selector_to_form(&form_to_selector(K::Labels, "app=nginx, tier=frontend"));
        assert_eq!(kind, K::Labels);
        // Whitespace trimmed; BTreeMap sorts keys.
        assert_eq!(value, "app=nginx,tier=frontend");
    }

    #[test]
    fn malformed_label_pairs_are_dropped() {
        match form_to_selector(K::Labels, "garbage,app=nginx,=novalue") {
            PodSelector::Labels(m) => {
                assert_eq!(m.len(), 1);
                assert_eq!(m.get("app").map(String::as_str), Some("nginx"));
            }
            _ => panic!("expected Labels"),
        }
    }

    #[test]
    fn name_kinds_round_trip_without_flattening() {
        for (kind, ctor) in [
            (K::Deployment, PodSelector::Deployment("web".into())),
            (K::StatefulSet, PodSelector::StatefulSet("db".into())),
            (K::Name, PodSelector::Name("pod-xyz".into())),
        ] {
            let (k, v) = selector_to_form(&ctor);
            assert_eq!(k, kind);
            // Re-building from the form yields the same selector, no flatten.
            assert_eq!(form_to_selector(k, &v), ctor);
        }
    }
}
