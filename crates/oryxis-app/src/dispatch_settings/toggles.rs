//! One-field settings with no machinery: performance mode, tray
//! behaviour, SFTP limits, cloud refresh, keepalive.
//!
//! Grouped by having nothing to say for themselves. Each writes a field
//! and persists it; anything that needed more than that is in one of the
//! other modules.

use super::*;

impl Oryxis {
    pub(super) fn handle_settings_toggles(
        &mut self,
        message: SettingsMessage,
    ) -> Result<Task<Message>, SettingsMessage> {
        match message {
            SettingsMessage::SettingTogglePerformanceMode => {
                self.vaults.cur_mut().prefs.performance_mode = !self.vaults.cur_mut().prefs.performance_mode;
                self.persist_setting(
                    "performance_mode",
                    if self.vaults.cur().prefs.performance_mode { "true" } else { "false" },
                );
            }
            SettingsMessage::SettingToggleOpenH264 => {
                let on = !self.device_prefs.openh264_enabled && crate::openh264::supported();
                self.device_prefs.openh264_enabled = on;
                crate::openh264::set_enabled(on);
                self.persist_setting(crate::openh264::SETTING_KEY, if on { "true" } else { "false" });
                if on {
                    if !crate::openh264::is_downloaded() {
                        return Ok(self.openh264_fetch_task());
                    }
                } else {
                    // Off is gone from this machine, as Cisco's terms let a
                    // user decide: the file is deleted.
                    self.openh264_status = crate::state::OpenH264Status::Idle;
                    crate::openh264::remove();
                }
            }
            SettingsMessage::OpenH264Fetched(result) => {
                self.openh264_status = match result {
                    Ok(()) => crate::state::OpenH264Status::Idle,
                    Err(crate::openh264::FetchError::Offline) => crate::state::OpenH264Status::Offline,
                    Err(crate::openh264::FetchError::Unsupported) => crate::state::OpenH264Status::Idle,
                    Err(crate::openh264::FetchError::Other(e)) => crate::state::OpenH264Status::Failed(e),
                };
                // Turned off while it downloaded: what landed goes.
                if !self.device_prefs.openh264_enabled {
                    crate::openh264::remove();
                }
            }
            SettingsMessage::SettingTogglePerfOverlay => {
                self.device_prefs.perf_overlay = !self.device_prefs.perf_overlay;
                self.persist_setting(
                    "perf_overlay",
                    if self.device_prefs.perf_overlay { "true" } else { "false" },
                );
            }
            SettingsMessage::SettingToggleNetworkTools => {
                self.vaults.cur_mut().prefs.network_tools = !self.vaults.cur_mut().prefs.network_tools;
                self.persist_setting(
                    "network_tools_enabled",
                    if self.vaults.cur().prefs.network_tools { "true" } else { "false" },
                );
                if !self.vaults.cur().prefs.network_tools {
                    // Switching the feature off has to take the panel's
                    // tab with it: a chip that reopens a surface the
                    // user can no longer reach is the optional-features
                    // rule broken in the one state nobody tests.
                    return Ok(self.close_panel_tab(crate::state::PanelKind::NetTools));
                }
            }
            SettingsMessage::SettingToggleOfflineMode => {
                self.device_prefs.offline_mode = !self.device_prefs.offline_mode;
                crate::offline::set(self.device_prefs.offline_mode);
                self.persist_setting(
                    crate::offline::SETTING_KEY,
                    if self.device_prefs.offline_mode { "true" } else { "false" },
                );
                if self.device_prefs.offline_mode {
                    // A status line left over from a check that ran
                    // online would contradict the row now above it.
                    self.update_check_status = None;
                    return Ok(Task::none());
                }
                // Off restores every feature NOW, not at the next boot:
                // the same fetches boot would have made, each still
                // behind its own gate (auto-check, cache, guards).
                let mut tasks = self.boot_fetch_tasks();
                tasks.extend(self.unlock_fetch_tasks());
                return Ok(Task::batch(tasks));
            }
            SettingsMessage::RemoteDesktopDefaultClientChanged(mode) => {
                self.device_prefs.remote_desktop_default_client = mode;
                self.persist_setting("remote_desktop_default_client", mode.code());
            }
            SettingsMessage::SettingToggleRemoteDesktop => {
                self.vaults.cur_mut().remote_desktop_enabled = !self.vaults.cur_mut().remote_desktop_enabled;
                self.persist_setting(
                    "remote_desktop_enabled",
                    if self.vaults.cur().remote_desktop_enabled { "true" } else { "false" },
                );
            }
            SettingsMessage::SettingToggleCloseToTray => {
                self.device_prefs.close_to_tray = !self.device_prefs.close_to_tray;
                self.persist_setting(
                    "close_to_tray",
                    if self.device_prefs.close_to_tray { "true" } else { "false" },
                );
            }
            SettingsMessage::SettingToggleMinimizeToTray => {
                self.device_prefs.minimize_to_tray = !self.device_prefs.minimize_to_tray;
                // The Win32 subclass that intercepts the OS minimize
                // verbs can't read app state, so the toggle has to be
                // mirrored down to it or it keeps acting on the value
                // this process booted with.
                crate::tray::set_minimize_to_tray(self.device_prefs.minimize_to_tray);
                self.persist_setting(
                    "minimize_to_tray",
                    if self.device_prefs.minimize_to_tray { "true" } else { "false" },
                );
            }
            SettingsMessage::SettingToggleSftpEnabled => {
                self.vaults.cur_mut().sftp_enabled = !self.vaults.cur_mut().sftp_enabled;
                self.persist_setting(
                    "sftp_enabled",
                    if self.vaults.cur().sftp_enabled { "true" } else { "false" },
                );
            }
            SettingsMessage::SettingKeepaliveChanged(val) => {
                // Accept only digits; cap at 86_400 (1 day) so users can't
                // accidentally type a runaway value.
                self.vaults.cur_mut().prefs.keepalive_interval = sanitize_uint(&val, 86_400);
                self.persist_setting("keepalive_interval", &self.vaults.cur().prefs.keepalive_interval);
            }
            SettingsMessage::SettingSshSessionTimeoutChanged(val) => {
                self.vaults.cur_mut().prefs.ssh_session_timeout = sanitize_uint(&val, 600);
                if self.vaults.cur().prefs.ssh_session_timeout == "0" {
                    self.vaults.cur_mut().prefs.ssh_session_timeout = "1".into();
                }
                self.persist_setting("ssh_session_timeout", &self.vaults.cur().prefs.ssh_session_timeout);
            }
            SettingsMessage::SettingCloudAutoRefreshToggle => {
                self.vaults.cur_mut().prefs.cloud_auto_refresh_enabled =
                    !self.vaults.cur().prefs.cloud_auto_refresh_enabled;
                self.persist_setting(
                    "cloud_auto_refresh_enabled",
                    if self.vaults.cur().prefs.cloud_auto_refresh_enabled { "true" } else { "false" },
                );
            }
            SettingsMessage::SettingCloudAutoRefreshIntervalChanged(val) => {
                // Floor of 1 minute, ceiling of 1 day. AWS rate limits
                // are well above a per-minute pace for the discovery
                // calls we make, but the ceiling is just a sanity cap.
                self.vaults.cur_mut().prefs.cloud_auto_refresh_interval_minutes =
                    sanitize_uint(&val, 1_440);
                if self.vaults.cur().prefs.cloud_auto_refresh_interval_minutes == "0" {
                    self.vaults.cur_mut().prefs.cloud_auto_refresh_interval_minutes = "1".into();
                }
                self.persist_setting(
                    "cloud_auto_refresh_interval_minutes",
                    &self.vaults.cur().prefs.cloud_auto_refresh_interval_minutes,
                );
            }
            SettingsMessage::SettingCloudAutoArchiveToggle => {
                self.vaults.cur_mut().prefs.cloud_auto_archive_orphans =
                    !self.vaults.cur().prefs.cloud_auto_archive_orphans;
                self.persist_setting(
                    "cloud_auto_archive_orphans",
                    if self.vaults.cur().prefs.cloud_auto_archive_orphans { "true" } else { "false" },
                );
            }
            SettingsMessage::SettingCloudOrphanArchiveDaysChanged(val) => {
                // Floor of 1 day (an orphan needs at least one full day
                // to "settle" so a transient AWS API hiccup doesn't
                // wipe legitimate hosts). Ceiling of one year.
                self.vaults.cur_mut().prefs.cloud_orphan_archive_days = sanitize_uint(&val, 365);
                if self.vaults.cur().prefs.cloud_orphan_archive_days == "0" {
                    self.vaults.cur_mut().prefs.cloud_orphan_archive_days = "1".into();
                }
                self.persist_setting(
                    "cloud_orphan_archive_days",
                    &self.vaults.cur().prefs.cloud_orphan_archive_days,
                );
            }
            SettingsMessage::SettingSftpConcurrencyChanged(val) => {
                // Cap at 8, beyond that the SSH channel multiplexer
                // overhead outweighs the throughput gain on most links.
                self.vaults.cur_mut().prefs.sftp_concurrency = sanitize_uint(&val, 8);
                if self.vaults.cur().prefs.sftp_concurrency == "0" {
                    self.vaults.cur_mut().prefs.sftp_concurrency = "1".into();
                }
                self.persist_setting("sftp_concurrency", &self.vaults.cur().prefs.sftp_concurrency);
            }
            SettingsMessage::SettingSftpConnectTimeoutChanged(val) => {
                self.vaults.cur_mut().prefs.sftp_connect_timeout = sanitize_uint(&val, 600);
                if self.vaults.cur().prefs.sftp_connect_timeout == "0" {
                    self.vaults.cur_mut().prefs.sftp_connect_timeout = "1".into();
                }
                self.persist_setting(
                    "sftp_connect_timeout",
                    &self.vaults.cur().prefs.sftp_connect_timeout,
                );
            }
            SettingsMessage::SettingSftpAuthTimeoutChanged(val) => {
                self.vaults.cur_mut().prefs.sftp_auth_timeout = sanitize_uint(&val, 600);
                if self.vaults.cur().prefs.sftp_auth_timeout == "0" {
                    self.vaults.cur_mut().prefs.sftp_auth_timeout = "1".into();
                }
                self.persist_setting("sftp_auth_timeout", &self.vaults.cur().prefs.sftp_auth_timeout);
            }
            SettingsMessage::SettingSftpSessionTimeoutChanged(val) => {
                self.vaults.cur_mut().prefs.sftp_session_timeout = sanitize_uint(&val, 600);
                if self.vaults.cur().prefs.sftp_session_timeout == "0" {
                    self.vaults.cur_mut().prefs.sftp_session_timeout = "1".into();
                }
                self.persist_setting(
                    "sftp_session_timeout",
                    &self.vaults.cur().prefs.sftp_session_timeout,
                );
            }
            SettingsMessage::SettingSftpOpTimeoutChanged(val) => {
                self.vaults.cur_mut().prefs.sftp_op_timeout = sanitize_uint(&val, 600);
                if self.vaults.cur().prefs.sftp_op_timeout == "0" {
                    self.vaults.cur_mut().prefs.sftp_op_timeout = "1".into();
                }
                // Apply live to both panes' active SFTP clients so the
                // user doesn't have to reconnect to feel the change.
                let to = self.sftp_op_timeout();
                if let Some(client) = &self.cur_sftp().left.client {
                    client.set_op_timeout(to);
                }
                if let Some(client) = &self.cur_sftp().right.client {
                    client.set_op_timeout(to);
                }
                self.persist_setting("sftp_op_timeout", &self.vaults.cur().prefs.sftp_op_timeout);
            }
            m => return Err(m),
        }
        Ok(Task::none())
    }
}
