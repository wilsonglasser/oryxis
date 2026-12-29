//! The settings that own a clock: auto-reconnect, the vault's idle
//! auto-lock, and the connect animation.
//!
//! Their ticks live with them, bar one: what a pane that lost its link
//! does about it is `crate::reconnect`'s, and only the slow sweep that
//! finds such panes (`AutoReconnectTick`) is here.

use super::*;

impl Oryxis {
    pub(super) fn handle_settings_timers(
        &mut self,
        message: SettingsMessage,
    ) -> Result<Task<Message>, SettingsMessage> {
        match message {
            SettingsMessage::SettingToggleAutoReconnect => {
                self.vaults.cur_mut().prefs.auto_reconnect = !self.vaults.cur_mut().prefs.auto_reconnect;
                self.persist_setting(
                    "auto_reconnect",
                    if self.vaults.cur().prefs.auto_reconnect { "true" } else { "false" },
                );
                if !self.vaults.cur().prefs.auto_reconnect {
                    self.drop_reconnect_countdowns();
                }
            }
            SettingsMessage::SettingMaxReconnectChanged(val) => {
                self.vaults.cur_mut().prefs.max_reconnect_attempts = sanitize_uint(&val, 100);
                self.persist_setting(
                    "max_reconnect_attempts",
                    &self.vaults.cur().prefs.max_reconnect_attempts,
                );
            }
            SettingsMessage::SettingAutoLockChanged(val) => {
                self.vaults.cur_mut().prefs.auto_lock_minutes = sanitize_uint(&val, 1440);
                self.persist_setting("auto_lock_minutes", &self.vaults.cur().prefs.auto_lock_minutes);
            }
            SettingsMessage::SettingManualLockActionChanged(val) => {
                // Sibling of the lock family above: what the Lock Vault
                // button does. The pick_list only offers the three known
                // tokens, but the guard keeps a corrupted row from
                // sticking as a phantom fourth state.
                let normalized = match val.as_str() {
                    "sleep" | "lock" => val.as_str(),
                    _ => "ask",
                };
                self.vaults.cur_mut().prefs.manual_lock_action = normalized.into();
                self.persist_setting("manual_lock_action", normalized);
            }
            SettingsMessage::AutoLockTick => {
                // Idle check, per open vault: each against its own
                // threshold and the input in ITS windows, so a vault
                // nobody is looking at locks on time while the user
                // works in another. Guarded on Unlocked so a tick racing
                // the lock is a no-op, and on a parseable non-zero
                // threshold (the subscription only mounts then, but the
                // setting can change between mount and fire).
                let idle: Vec<uuid::Uuid> = self
                    .vaults
                    .all()
                    .filter(|v| v.auto_lock_due())
                    .map(|v| v.id)
                    .collect();
                // Delivered in a window showing the vault when one does,
                // so the lock's sweep of that window's own surface (its
                // SFTP buffer, its floats) runs with that window in the
                // fields; a vault no window shows locks as the resident.
                let locks: Vec<Message> = idle
                    .into_iter()
                    .map(|vault| {
                        tracing::info!(%vault, "vault auto-lock after its idle threshold");
                        let lock = Message::ForVault(vault, Box::new(Message::Vault(VaultMessage::SoftLockVault)));
                        match self.window_on_vault(vault) {
                            Some(Some(window)) => Message::InWindow(window, Box::new(lock)),
                            _ => lock,
                        }
                    })
                    .collect();
                return Ok(Task::batch(locks.into_iter().map(Task::done)));
            }
            SettingsMessage::ConnectAnimTick => {
                self.connect_anim_tick = self.connect_anim_tick.wrapping_add(1);
            }
            SettingsMessage::AutoReconnectTick => {
                // Liveness sweep, independent of the auto-reconnect setting.
                // A pane whose SSH writer task has died reports
                // `is_alive() == false` while its reader may still be
                // draining output: the tab looks "connected" but silently
                // swallows every keystroke (the writer's `send` errors and
                // the input sites discard it). Nothing else checks
                // `is_alive`, so without this such a pane stays a dead
                // input sink forever. Surface it as a real disconnect so the
                // UI updates and, when enabled, reconnect kicks in. Panes
                // already torn down have `session == None` and are
                // skipped, so this can't loop.
                let dead: Vec<_> = self
                    .tabs
                    .iter()
                    .flat_map(|t| t.pane_grid.panes.values())
                    .filter(|p| p.term().is_some_and(|t| t.session.as_ref().is_some_and(|s| !s.is_alive())))
                    .map(|p| p.id)
                    .collect();
                if !dead.is_empty() {
                    // As the pane's own stream would say it: on the
                    // vault of its tab, in the window holding it.
                    return Ok(Task::batch(dead.into_iter().map(|id| {
                        Task::done(Message::ForPane(
                            id,
                            Box::new(Message::Ssh(SshMessage::SshDisconnected(id))),
                        ))
                    })));
                }
                self.notice_wake();
            }
            m => return Err(m),
        }
        Ok(Task::none())
    }
}
