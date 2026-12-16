//! The sync setup assistant: Settings > Sync shown as five steps (what
//! sync is, first device or joining, where the copy lives, that
//! method's settings and first round, how it runs from then on) the
//! first time a vault's sync is opened, and again on "Set up again".
//!
//! It owns no sync logic: every step drives the page's own messages
//! and blocks (`SyncMessage::TransportChanged`, the transports' cards
//! and rounds, the pairing card), so a fix on the page is a fix here.
//! What it adds is the order, the words around each step, and one
//! gate: no timed round runs while a vault's setup is unfinished.

use iced::Task;

use crate::app::{Message, Oryxis, SyncSetupMessage};
use crate::state::{SyncSetup, SyncSetupRole, SyncSetupStep};

/// Finished or skipped (`true`); absent = the assistant comes up.
pub(crate) const SETUP_DONE_KEY: &str = "sync_setup_done";
/// The one-time pass that marks a vault which already synced before the
/// assistant existed as done, so an upgrade never shows it there.
pub(crate) const SETUP_MIGRATED_KEY: &str = "sync_setup_migrated";

/// The settings a vault that already syncs has written: any of them set
/// means its sync was set up before the assistant.
const CONFIGURED_KEYS: &[&str] = &[
    "sync_folder_path",
    "sync_git_remote",
    "sync_webdav_url",
    "sync_sftp_host_id",
    "sync_onedrive_account",
    "sync_dropbox_account",
    "sync_github_repo",
    "sync_signaling_url",
];

/// Whether a vault's settings say its sync was set up already: sync on,
/// or a target / relay written. `get` reads one setting.
pub(crate) fn already_set_up(get: impl Fn(&str) -> Option<String>) -> bool {
    get("sync_enabled").is_some_and(|v| v == "true")
        || CONFIGURED_KEYS.iter().any(|k| get(k).is_some_and(|v| !v.trim().is_empty()))
}

impl Oryxis {
    /// The assistant as the Sync page should show it now, `None` for the
    /// page. Up while sync is on and no settings search filters the page
    /// (a search or a revealed row is the page's), when opened, or by
    /// itself until the vault's setup is done.
    pub(crate) fn sync_setup_shown(&self) -> Option<SyncSetup> {
        let sync = &self.vaults.cur().sync;
        if !sync.enabled || !self.settings_search.trim().is_empty() {
            return None;
        }
        match &sync.setup {
            Some(setup) => Some(setup.clone()),
            None if !sync.setup_done && !sync.setup_hidden => Some(SyncSetup::default()),
            None => None,
        }
    }

    /// Whether the Connect step has what it needs to go on: a round that
    /// went through on a snapshot method, a paired device on P2P.
    pub(crate) fn sync_setup_connected(&self) -> bool {
        let sync = &self.vaults.cur().sync;
        if self.sync_uses_p2p() { !sync.peers.is_empty() } else { sync.last_pulled.is_some() }
    }

    fn sync_setup_mut(&mut self) -> &mut SyncSetup {
        self.vaults.cur_mut().sync.setup.get_or_insert_with(SyncSetup::default)
    }

    fn sync_setup_go(&mut self, step: SyncSetupStep) {
        if step == SyncSetupStep::Connect {
            // The first round is the one this step asks for: an earlier
            // one (another method) proves nothing here.
            self.vaults.cur_mut().sync.last_pulled = None;
        }
        self.sync_setup_mut().step = step;
        self.sync_setup_drop_ring();
    }

    /// Another step's rows replace this one's: the keyboard ring starts
    /// over, as on a change of section (a picker open on the old step
    /// unmounts without its `on_close`).
    fn sync_setup_drop_ring(&mut self) {
        self.keynav.pick_open = false;
        self.keynav.focus = None;
    }

    /// Leave the assistant for good in this vault (finished or skipped).
    fn sync_setup_close(&mut self) {
        let sync = &mut self.vaults.cur_mut().sync;
        sync.setup = None;
        sync.setup_done = true;
        if let Some(vault) = &self.vaults.cur().store {
            let _ = vault.set_setting(SETUP_DONE_KEY, "true");
        }
        self.sync_setup_drop_ring();
    }

    pub(crate) fn handle_sync_setup(&mut self, message: SyncSetupMessage) -> Task<Message> {
        match message {
            SyncSetupMessage::SetupAgain => {
                let sync = &mut self.vaults.cur_mut().sync;
                sync.setup = Some(SyncSetup::default());
                sync.setup_hidden = false;
                self.sync_setup_drop_ring();
            }
            SyncSetupMessage::SetupBegin => self.sync_setup_go(SyncSetupStep::Role),
            SyncSetupMessage::SetupRolePicked(role) => {
                self.sync_setup_mut().role = Some(role);
                self.sync_setup_go(SyncSetupStep::Method);
            }
            SyncSetupMessage::SetupStepBack => {
                let step = self.sync_setup_shown().map(|s| s.step).unwrap_or_default();
                self.sync_setup_go(step.back());
            }
            SyncSetupMessage::SetupStepNext => {
                let Some(setup) = self.sync_setup_shown() else { return Task::none() };
                let allowed = match setup.step {
                    SyncSetupStep::Intro | SyncSetupStep::Method => true,
                    SyncSetupStep::Role => setup.role.is_some(),
                    SyncSetupStep::Connect => self.sync_setup_connected(),
                    SyncSetupStep::Done => false,
                };
                if allowed {
                    self.sync_setup_go(setup.step.next());
                }
            }
            SyncSetupMessage::SkipSyncSetup | SyncSetupMessage::FinishSyncSetup => self.sync_setup_close(),
        }
        Task::none()
    }

    /// Joining, and the first round came back empty: nothing was found
    /// where this device looked (another account, folder, remote, or
    /// passphrase than the first device's).
    pub(crate) fn sync_setup_joined_nothing(&self) -> bool {
        let sync = &self.vaults.cur().sync;
        sync.setup.as_ref().is_some_and(|s| s.role == Some(SyncSetupRole::Join)) && sync.last_pulled == Some(0)
    }
}

#[cfg(test)]
mod tests {
    use super::already_set_up;
    use crate::state::SyncSetupStep;

    #[test]
    fn a_vault_that_already_syncs_is_set_up() {
        let none = |_: &str| None;
        assert!(!already_set_up(none));
        assert!(already_set_up(|k: &str| (k == "sync_enabled").then(|| "true".to_string())));
        assert!(!already_set_up(|k: &str| (k == "sync_enabled").then(|| "false".to_string())));
        assert!(already_set_up(|k: &str| (k == "sync_folder_path").then(|| "~/Sync".to_string())));
        assert!(!already_set_up(|k: &str| (k == "sync_git_remote").then(|| "  ".to_string())));
    }

    #[test]
    fn the_steps_go_in_order_and_stop_at_both_ends() {
        assert_eq!(SyncSetupStep::Intro.back(), SyncSetupStep::Intro);
        assert_eq!(SyncSetupStep::Intro.next(), SyncSetupStep::Role);
        assert_eq!(SyncSetupStep::Connect.next(), SyncSetupStep::Done);
        assert_eq!(SyncSetupStep::Done.next(), SyncSetupStep::Done);
        assert_eq!(SyncSetupStep::Done.back(), SyncSetupStep::Connect);
        assert_eq!(SyncSetupStep::Method.number(), 3);
    }
}
