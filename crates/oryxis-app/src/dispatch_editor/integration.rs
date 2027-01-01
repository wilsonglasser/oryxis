//! What else may reach into this host: MCP, the AI agent, the monitor,
//! agent and X11 forwarding, session logging, environment variables.

use super::*;

impl Oryxis {
    pub(super) fn handle_editor_integration(&mut self, message: EditorMessage) -> Task<Message> {
        match message {
            EditorMessage::EditorToggleMcpEnabled => {
                self.vaults.cur_mut().editor_form.mcp_enabled = !self.vaults.cur_mut().editor_form.mcp_enabled;
            }
            EditorMessage::EditorToggleMonitorEnabled => {
                self.vaults.cur_mut().editor_form.monitor_enabled = !self.vaults.cur_mut().editor_form.monitor_enabled;
            }
            EditorMessage::EditorMonitorDisksCustom(custom) => {
                self.vaults.cur_mut().editor_form.monitor_disks_custom = custom;
                // Custom starts with one empty row so the list is
                // editable on arrival instead of hiding behind a "+"
                // the user has to discover. Rows already typed survive
                // a trip through Auto.
                if custom && self.vaults.cur().editor_form.monitor_disks.is_empty() {
                    self.vaults.cur_mut().editor_form.monitor_disks.push(String::new());
                }
            }
            EditorMessage::EditorAddMonitorDisk => {
                self.vaults.cur_mut().editor_form.monitor_disks.push(String::new());
            }
            EditorMessage::EditorRemoveMonitorDisk(i) => {
                if i < self.vaults.cur().editor_form.monitor_disks.len() {
                    self.vaults.cur_mut().editor_form.monitor_disks.remove(i);
                }
            }
            EditorMessage::EditorMonitorDiskChanged(i, v) => {
                if let Some(m) = self.vaults.cur_mut().editor_form.monitor_disks.get_mut(i) {
                    *m = v;
                }
            }
            EditorMessage::EditorToggleAgentForwarding => {
                self.vaults.cur_mut().editor_form.agent_forwarding = !self.vaults.cur_mut().editor_form.agent_forwarding;
            }
            EditorMessage::EditorToggleX11Forwarding => {
                self.vaults.cur_mut().editor_form.x11_forwarding = !self.vaults.cur_mut().editor_form.x11_forwarding;
            }
            EditorMessage::EditorToggleZmodemDrops => {
                self.vaults.cur_mut().editor_form.zmodem_drops = !self.vaults.cur_mut().editor_form.zmodem_drops;
            }
            EditorMessage::EditorCycleSessionLogging => {
                self.vaults.cur_mut().editor_form.session_logging = match self.vaults.cur_mut().editor_form.session_logging {
                    None => Some(true),
                    Some(true) => Some(false),
                    Some(false) => None,
                };
            }
            EditorMessage::EditorAddEnvVar => {
                self.vaults.cur_mut().editor_form.env_vars.push(EnvVarForm::default());
            }
            EditorMessage::EditorRemoveEnvVar(i) => {
                if i < self.vaults.cur().editor_form.env_vars.len() {
                    self.vaults.cur_mut().editor_form.env_vars.remove(i);
                }
            }
            EditorMessage::EditorEnvVarKeyChanged(i, v) => {
                if let Some(e) = self.vaults.cur_mut().editor_form.env_vars.get_mut(i) {
                    e.key = v;
                }
            }
            EditorMessage::EditorEnvVarValueChanged(i, v) => {
                if let Some(e) = self.vaults.cur_mut().editor_form.env_vars.get_mut(i) {
                    e.value = v;
                }
            }
            EditorMessage::EditorCloudTransportChanged(t) => {
                self.vaults.cur_mut().editor_form.cloud_transport = Some(t);
                if t == oryxis_core::models::cloud::TransportKind::AzureBastion
                    && self.vaults.cur().editor_form.azure_bastion_options.is_empty()
                {
                    if let Some(vault) = &self.vaults.cur().store
                        && let Ok(Some(tokens_json)) = vault.get_azure_entra_tokens()
                    {
                        oryxis_cloud_azure::auth::seed_token_cache_json(&tokens_json);
                    }
                    let list = oryxis_cloud_azure::bastion::list_bastion_hosts();
                    self.vaults.cur_mut().editor_form.azure_bastion_options = list;
                }
            }
            EditorMessage::EditorCloudBastionHostChanged(choice) => {
                let auto_label = crate::i18n::t("auth_auto");
                self.vaults.cur_mut().editor_form.cloud_bastion_host =
                    if choice.is_empty() || choice == auto_label || choice == "Auto" {
                        None
                    } else {
                        Some(choice)
                    };
            }
            // Routed here by the parent; anything else is a
            // grouping mistake, not a runtime case.
            m => return crate::dispatch::unrouted(m),
        }
        Task::none()
    }
}
