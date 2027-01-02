//! Cloud Accounts wizard handlers, the form open/close, every field
//! change, the live "Test credentials" round-trip, and the Save /
//! Delete actions plus the per-card overlay menu / hover state.

use std::sync::Arc;

use iced::Task;
use oryxis_cloud::CloudProviderRegistry;
use oryxis_core::models::cloud_profile::CloudProfile;

use crate::app::{CloudMessage, Message, Oryxis};
use crate::state::{
    CloudAuthChoice, CloudProviderChoice, CloudTestState, OverlayContent, OverlayState,
};

/// Best-effort AWS default region lookup. Checks env vars first
/// (AWS_REGION / AWS_DEFAULT_REGION are what `aws` CLI honours), then
/// falls back to parsing the `[default]` profile's `region` line in
/// `~/.aws/config`. Trims whitespace and skips empty values. Returns
/// `None` when no source resolves so the wizard can keep its empty-
/// chip default for users without any local AWS setup.
fn detect_default_aws_region() -> Option<String> {
    for var in ["AWS_REGION", "AWS_DEFAULT_REGION"] {
        if let Ok(v) = std::env::var(var) {
            let trimmed = v.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    let home = dirs::home_dir()?;
    let content = std::fs::read_to_string(home.join(".aws/config")).ok()?;
    let mut in_default = false;
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_default = line == "[default]";
            continue;
        }
        if in_default
            && let Some(rest) = line.strip_prefix("region")
        {
            let val = rest.trim_start_matches('=').trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

impl Oryxis {
    pub(super) fn handle_cloud_form(
        &mut self,
        message: CloudMessage,
    ) -> Result<Task<Message>, CloudMessage> {
        match message {
            CloudMessage::ShowCloudForm(maybe_id) => {
                // Close any open context menu (this message is fired
                // both from the "+ Account" toolbar button and from
                // the per-card "Edit" item). Without this the kebab
                // menu stays floating on top of the editor.
                self.overlay = None;
                // Close any other right-panel (mutually exclusive slot).
                self.editor_flush_pending();
                self.vaults.cur_mut().panels.host_panel = false;
                // Drop what the host editor's eyes revealed.
                self.vaults.cur_mut().editor_form.sweep_secrets();
                self.vaults.cur_mut().cloud_dynamic_form.visible = false;
                self.vaults.cur_mut().cloud_discover.visible = false;
                self.vaults.cur_mut().group_edit.visible = false;
                self.vaults.cur_mut().cloud_form.visible = true;
                self.vaults.cur_mut().cloud_form.error = None;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;

                let ov = self.vaults.cur_mut();
                if let Some(id) = maybe_id
                    && let Some(cp) = ov.cloud_profiles.iter().find(|p| p.id == id)
                {
                    ov.cloud_form.editing_id = Some(id);
                    ov.cloud_form.label = cp.label.clone();
                    ov.cloud_form.provider = CloudProviderChoice::from_id(&cp.provider);
                    ov.cloud_form.auth_kind = CloudAuthChoice::from_id(&cp.auth_kind);
                    let cfg: serde_json::Value =
                        serde_json::from_str(&cp.config).unwrap_or(serde_json::Value::Null);
                    let str_field = |key: &str| {
                        cfg.get(key)
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string()
                    };
                    ov.cloud_form.aws_profile_name = str_field("profile_name");
                    // Multi-region: prefer the `regions` array; fall
                    // back to the single `region` for profiles written
                    // by older builds so they round-trip without losing
                    // the value.
                    let regions_array: Vec<String> = cfg
                        .get("regions")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|v| v.as_str().map(str::to_string))
                                .collect()
                        })
                        .unwrap_or_default();
                    let single = str_field("region");
                    ov.cloud_form.aws_regions = if !regions_array.is_empty() {
                        regions_array
                    } else if !single.is_empty() {
                        vec![single]
                    } else {
                        Vec::new()
                    };
                    ov.cloud_form.aws_region_draft = String::new();
                    ov.cloud_form.aws_access_key_id = str_field("access_key_id");
                    ov.cloud_form.aws_access_key_session_token =
                        str_field("access_key_session_token");
                    ov.cloud_form.aws_sso_start_url = str_field("sso_start_url");
                    ov.cloud_form.aws_sso_region = str_field("sso_region");
                    ov.cloud_form.aws_sso_account_id = str_field("sso_account_id");
                    ov.cloud_form.aws_sso_role_name = str_field("sso_role_name");
                    ov.cloud_form.kubeconfig_path = str_field("kubeconfig");
                    ov.cloud_form.context = str_field("context");
                    ov.cloud_form.gcp_project = str_field("project");
                    ov.cloud_form.azure_subscription = str_field("subscription");
                    ov.cloud_form.cli_profile = str_field("profile");
                    ov.cloud_form.cli_region = str_field("region");
                    // Never pre-fill the secret. Same convention as
                    // identity / proxy passwords, we just flag that
                    // one exists so the user knows leaving the field
                    // blank preserves it.
                    ov.cloud_form.aws_access_key_secret = String::new();
                    ov.cloud_form.aws_access_key_secret_touched = false;
                    ov.cloud_form.aws_has_existing_secret = ov
                        .store
                        .as_ref()
                        .and_then(|v| v.get_cloud_profile_secret(&id).ok().flatten())
                        .is_some();
                } else {
                    ov.cloud_form.editing_id = None;
                    ov.cloud_form.label = String::new();
                    ov.cloud_form.provider = CloudProviderChoice::Aws;
                    ov.cloud_form.auth_kind = CloudAuthChoice::Profile;
                    ov.cloud_form.aws_profile_name = String::new();
                    // Prefill regions from the user's existing AWS
                    // config so the wizard isn't blank for the
                    // common case (single-region developer with a
                    // [default] profile in ~/.aws/config or an
                    // AWS_REGION env var). User can still add/edit.
                    ov.cloud_form.aws_regions = detect_default_aws_region()
                        .into_iter()
                        .collect();
                    ov.cloud_form.aws_region_draft = String::new();
                    ov.cloud_form.aws_access_key_id = String::new();
                    ov.cloud_form.aws_access_key_secret = String::new();
                    ov.cloud_form.aws_access_key_secret_touched = false;
                    ov.cloud_form.aws_access_key_session_token = String::new();
                    ov.cloud_form.aws_has_existing_secret = false;
                    ov.cloud_form.aws_sso_start_url = String::new();
                    ov.cloud_form.aws_sso_region = String::new();
                    ov.cloud_form.aws_sso_account_id = String::new();
                    ov.cloud_form.aws_sso_role_name = String::new();
                    ov.cloud_form.kubeconfig_path = String::new();
                    ov.cloud_form.context = String::new();
                    ov.cloud_form.gcp_project = String::new();
                    ov.cloud_form.azure_subscription = String::new();
                    ov.cloud_form.cli_profile = String::new();
                    ov.cloud_form.cli_region = String::new();
                }
                self.vaults.cur_mut().cloud_form.aws_access_key_secret_visible = false;
            }
            CloudMessage::HideCloudForm => {
                self.vaults.cur_mut().cloud_form.visible = false;
                self.vaults.cur_mut().cloud_form.error = None;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormLabelChanged(v) => {
                self.vaults.cur_mut().cloud_form.label = v;
            }
            CloudMessage::CloudFormProviderChanged(p) => {
                self.vaults.cur_mut().cloud_form.provider = p;
                // Reset auth choice when provider switches, Profile is
                // AWS-only, Kubeconfig is K8s-only. Keep them coherent
                // so the user doesn't see a stale auth kind on switch.
                self.vaults.cur_mut().cloud_form.auth_kind = match p {
                    CloudProviderChoice::Aws => CloudAuthChoice::Profile,
                    CloudProviderChoice::K8s => CloudAuthChoice::Kubeconfig,
                    CloudProviderChoice::Gcp => CloudAuthChoice::GcloudCli,
                    CloudProviderChoice::Azure => CloudAuthChoice::EntraId,
                    CloudProviderChoice::Aliyun => CloudAuthChoice::AliyunCli,
                    CloudProviderChoice::Tencent => CloudAuthChoice::TccliCli,
                };
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormAuthKindChanged(a) => {
                self.vaults.cur_mut().cloud_form.auth_kind = a;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormKubeconfigPathChanged(v) => {
                self.vaults.cur_mut().cloud_form.kubeconfig_path = v;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormGcpProjectChanged(v) => {
                self.vaults.cur_mut().cloud_form.gcp_project = v;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormAzureSubscriptionChanged(v) => {
                self.vaults.cur_mut().cloud_form.azure_subscription = v;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormCliProfileChanged(v) => {
                self.vaults.cur_mut().cloud_form.cli_profile = v;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormCliRegionChanged(v) => {
                self.vaults.cur_mut().cloud_form.cli_region = v;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormContextChanged(v) => {
                self.vaults.cur_mut().cloud_form.context = v;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormAwsProfileNameChanged(v) => {
                self.vaults.cur_mut().cloud_form.aws_profile_name = v;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormAwsRegionDraftChanged(v) => {
                self.vaults.cur_mut().cloud_form.aws_region_draft = v;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormAwsRegionAdd => {
                self.vaults.cur_mut().cloud_form.commit_region_draft();
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormAwsRegionRemove(idx) => {
                if idx < self.vaults.cur().cloud_form.aws_regions.len() {
                    self.vaults.cur_mut().cloud_form.aws_regions.remove(idx);
                }
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormAwsAccessKeyIdChanged(v) => {
                self.vaults.cur_mut().cloud_form.aws_access_key_id = v;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormAwsAccessKeySecretChanged(v) => {
                self.vaults.cur_mut().cloud_form.aws_access_key_secret = v.into_inner();
                self.vaults.cur_mut().cloud_form.aws_access_key_secret_touched = true;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormAwsAccessKeySessionTokenChanged(v) => {
                self.vaults.cur_mut().cloud_form.aws_access_key_session_token = v.into_inner();
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormAwsAccessKeySecretToggleVisibility => {
                self.vaults.cur_mut().cloud_form.aws_access_key_secret_visible =
                    !self.vaults.cur().cloud_form.aws_access_key_secret_visible;
            }
            CloudMessage::CloudFormAwsSsoStartUrlChanged(v) => {
                self.vaults.cur_mut().cloud_form.aws_sso_start_url = v;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormAwsSsoRegionChanged(v) => {
                self.vaults.cur_mut().cloud_form.aws_sso_region = v;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormAwsSsoAccountIdChanged(v) => {
                self.vaults.cur_mut().cloud_form.aws_sso_account_id = v;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormAwsSsoRoleNameChanged(v) => {
                self.vaults.cur_mut().cloud_form.aws_sso_role_name = v;
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Idle;
            }
            CloudMessage::CloudFormTestCredentials => {
                // A region typed without Enter is tested too.
                self.vaults.cur_mut().cloud_form.commit_region_draft();
                let provider_id = self.vaults.cur().cloud_form.provider.id();
                let registry: Arc<CloudProviderRegistry> =
                    self.cloud_provider_registry.clone();
                let Some(provider) = registry.get(provider_id) else {
                    self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Failed(
                        format!("provider \"{provider_id}\" not registered"),
                    );
                    return Ok(Task::none());
                };
                let Some(profile) = self.build_cloud_profile_for_test() else {
                    self.vaults.cur_mut().cloud_form.test_state =
                        CloudTestState::Failed(crate::i18n::t("cloud_err_label_required").into());
                    return Ok(Task::none());
                };
                self.vaults.cur_mut().cloud_form.test_state = CloudTestState::Running;
                return Ok(Task::perform(
                    async move { provider.test_credentials(&profile).await },
                    |result| {
                        Message::Cloud(CloudMessage::CloudFormTestResult(result.map_err(|e| e.to_string())))
                    },
                ));
            }
            CloudMessage::CloudFormTestResult(result) => {
                self.vaults.cur_mut().cloud_form.test_state = match result {
                    Ok(()) => CloudTestState::Ok,
                    Err(msg) => CloudTestState::Failed(msg),
                };
            }
            CloudMessage::SaveCloudProfile => {
                // A region typed without Enter is saved, never dropped.
                self.vaults.cur_mut().cloud_form.commit_region_draft();
                let label = self.vaults.cur().cloud_form.label.trim().to_string();
                if label.is_empty() {
                    self.vaults.cur_mut().cloud_form.error =
                        Some(crate::i18n::t("cloud_err_label_required").into());
                    return Ok(Task::none());
                }

                let now = chrono::Utc::now();
                // Capture the previous label *before* we mutate the
                // profile so we can rename the matching provider folder
                // (linked by label until v0.7 adds a stable cloud
                // profile id column to groups).
                let old_label = self.vaults.cur().cloud_form.editing_id.and_then(|id| {
                    self.vaults.cur().cloud_profiles
                        .iter()
                        .find(|p| p.id == id)
                        .map(|p| p.label.clone())
                });
                let mut profile = if let Some(id) = self.vaults.cur().cloud_form.editing_id {
                    self.vaults.cur().cloud_profiles
                        .iter()
                        .find(|p| p.id == id)
                        .cloned()
                        .unwrap_or_else(|| {
                            CloudProfile::new(label.clone(), self.vaults.cur().cloud_form.provider.id())
                        })
                } else {
                    CloudProfile::new(label.clone(), self.vaults.cur().cloud_form.provider.id())
                };
                profile.label = label.clone();
                profile.provider = self.vaults.cur().cloud_form.provider.id().to_string();
                profile.auth_kind = self.vaults.cur().cloud_form.auth_kind.id().to_string();
                profile.config = self.serialize_cloud_form_config();
                profile.updated_at = now;

                if let Some(vault) = &self.vaults.cur().store {
                    // Tri-state secret: only override the encrypted
                    // column when the user actually typed in the
                    // field. Empty + touched = explicit clear.
                    // Touched + value = set. Untouched = preserve.
                    let secret_arg: Option<&str> = if self
                        .vaults.cur().cloud_form.aws_access_key_secret_touched
                    {
                        if self.vaults.cur().cloud_form.aws_access_key_secret.is_empty() {
                            Some("")
                        } else {
                            Some(self.vaults.cur().cloud_form.aws_access_key_secret.as_str())
                        }
                    } else {
                        None
                    };
                    match vault.save_cloud_profile(&profile, secret_arg) {
                        Ok(()) => {
                            // Rename the matching provider folder when
                            // the profile label changed. Match is by
                            // old label + no cloud_query (provider
                            // folders never carry one) to avoid
                            // touching dynamic groups that share names.
                            if let Some(old) = old_label
                                && old != label
                            {
                                let to_rename: Vec<_> = self
                                    .vaults.cur().groups
                                    .iter()
                                    .filter(|g| g.label == old && g.cloud_query.is_none())
                                    .map(|g| g.id)
                                    .collect();
                                for gid in to_rename {
                                    if let Some(g) =
                                        self.vaults.cur().groups.iter().find(|g| g.id == gid).cloned()
                                    {
                                        let mut renamed = g;
                                        renamed.label = label.clone();
                                        renamed.updated_at = chrono::Utc::now();
                                        let _ = vault.save_group(&renamed);
                                    }
                                }
                            }
                            self.vaults.cur_mut().cloud_form.visible = false;
                            self.vaults.cur_mut().cloud_form.error = None;
                            self.load_data_from_vault();
                        }
                        Err(e) => {
                            self.vaults.cur_mut().cloud_form.error = Some(e.to_string());
                        }
                    }
                }
            }
            CloudMessage::DeleteCloudProfile(id) => {
                self.overlay = None;
                // A Kubernetes account minted from an ACK / TKE cluster owns
                // the kubeconfig file it points at, and that file holds a
                // credential: it goes with the account. Only paths under
                // the app's own kubeconfig directory qualify; a file the
                // user typed in by hand is theirs.
                let owned_kubeconfig = self
                    .vaults.cur().cloud_profiles
                    .iter()
                    .find(|p| p.id == id && p.provider == "k8s")
                    .and_then(|p| serde_json::from_str::<serde_json::Value>(&p.config).ok())
                    .and_then(|v| v.get("kubeconfig")?.as_str().map(str::to_string))
                    .and_then(|path| crate::kubeconfig_file::managed_file(&path));
                if let Some(vault) = &self.vaults.cur().store {
                    let _ = vault.delete_cloud_profile(&id);
                    self.load_data_from_vault();
                }
                if let Some(path) = owned_kubeconfig {
                    let _ = std::fs::remove_file(path);
                }
            }
            CloudMessage::ShowCloudCardMenu(id) => {
                let anchor = self.keynav_take_menu_anchor();
                self.overlay = Some(OverlayState {
                    content: OverlayContent::CloudProfileActions(id),
                    x: anchor.0,
                    y: anchor.1,
                });
            }
            CloudMessage::CloudCardHovered(id) => {
                self.nav.hover.cloud_card = Some(id);
            }
            CloudMessage::CloudCardUnhovered(id) => {
                self.nav.hover.leave_cloud_card(id);
            }
            CloudMessage::CloudSearchChanged(v) => self.nav.cloud_search = v,
            CloudMessage::ShowCloudProviderPicker => {
                // Anchor below the "+ Host [▾]" split button, on its
                // real drawn bounds (2 px gap, trailing edges aligned;
                // the earlier constant estimate broke in the vertical
                // rail layout and its 150 width disagreed with the
                // render clamp's 210, pushing the menu past the button).
                // The panel width only feeds the pre-first-draw fallback.
                let panel_width = if self.vaults.cur().cloud_discover.visible || self.vaults.cur().panels.host_panel {
                    self.vaults.cur().panel_width
                } else {
                    0.0
                };
                // Must match `overlay_menu_width` for CloudProviderPicker.
                let menu_width = 210.0;
                let (x, y) = self.toolbar_menu_anchor(
                    &self.toolbar_split_btn_bounds,
                    menu_width,
                    panel_width,
                );
                self.overlay = Some(OverlayState {
                    content: OverlayContent::CloudProviderPicker,
                    x,
                    y,
                });
            }
            m => return Err(m),
        }
        Ok(Task::none())
    }
}
