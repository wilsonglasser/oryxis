//! Hosts moved or copied to another vault of this device (issue #304).
//!
//! The vault crate carries the data (`oryxis_vault::transfer_payload` /
//! `apply_transfer`: the hosts with everything they need, secrets read
//! with one master key and written with the other). This side picks the
//! target, asks its password when it is not unlocked here, and finishes
//! a move: what this device keeps per host (its chord, the folder a
//! remote desktop may write to) follows the host, then the host leaves
//! the source through the ordinary removal (`remove_hosts`: tombstones
//! for sync, its forwards, its chord and folder approval here).
//!
//! A target unlocked in this process is written through its own store
//! and its lists re-read at once. Any other target is opened as a second
//! handle on a worker (the password's key derivation takes a second),
//! written, closed, and announced (`change_notice`): it never becomes
//! "open" here, so unlocking it does not run its start (sync engine,
//! forwards, landing) behind the window the user is in. Its own unlock
//! later reads what was written.

use iced::Task;
use uuid::Uuid;

use crate::app::{Message, MultiVaultMessage, Oryxis};
use crate::state::{HostTransfer, HostTransferMode, HostTransferReport, VaultState};

/// The password field of the dialog (focused when it appears).
pub(crate) const HOST_TRANSFER_PASSWORD_INPUT: &str = "host-transfer-password";

/// What the dialog needs to know about a target before it writes.
enum TargetAccess {
    /// Unlocked in this process: written through its store.
    OpenHere,
    /// Must be opened on a worker; `true` = with its master password.
    Worker { password: bool },
    /// Never set up (no master key yet): nothing can be written.
    NotSetUp,
}

impl Oryxis {
    pub(crate) fn handle_host_transfer(&mut self, message: MultiVaultMessage) -> Task<Message> {
        match message {
            MultiVaultMessage::ShowHostTransfer(hosts, mode) => self.open_host_transfer(hosts, mode),
            MultiVaultMessage::ShowFolderTransfer(group, mode) => {
                let ov = self.vaults.cur();
                let folders = oryxis_core::models::Group::subtree_ids(&ov.groups, group);
                let hosts: Vec<Uuid> = ov
                    .connections
                    .iter()
                    .filter(|c| c.group_id.is_some_and(|g| folders.contains(&g)))
                    .map(|c| c.id)
                    .collect();
                self.open_host_transfer(hosts, mode)
            }
            MultiVaultMessage::HostTransferTargetPicked(target) => {
                let needs_password = matches!(self.transfer_target_access(target), TargetAccess::Worker { password: true });
                if let Some(form) = self.host_transfer.as_mut()
                    && !form.busy
                {
                    form.target = Some(target);
                    form.needs_password = needs_password;
                    form.password.clear();
                    form.error = None;
                }
                if needs_password {
                    return crate::widgets::focus_input(iced::widget::Id::new(HOST_TRANSFER_PASSWORD_INPUT));
                }
                Task::none()
            }
            MultiVaultMessage::HostTransferPasswordChanged(value) => {
                if let Some(form) = self.host_transfer.as_mut()
                    && !form.busy
                {
                    *form.password = value.into_inner();
                    form.error = None;
                }
                Task::none()
            }
            MultiVaultMessage::HostTransferPasswordToggle => {
                if let Some(form) = self.host_transfer.as_mut() {
                    form.password_visible = !form.password_visible;
                }
                Task::none()
            }
            MultiVaultMessage::HostTransferSubmit => self.submit_host_transfer(),
            MultiVaultMessage::HostTransferDone(Ok(report)) => self.finish_host_transfer(report),
            MultiVaultMessage::HostTransferDone(Err(error)) => {
                if let Some(form) = self.host_transfer.as_mut() {
                    form.busy = false;
                    form.error = Some(error.clone());
                    Task::none()
                } else {
                    // The dialog was closed while the worker ran.
                    self.show_toast(error)
                }
            }
            MultiVaultMessage::CancelHostTransfer => {
                // A worker already writing finishes by itself (its result
                // still completes a move); closing only drops the dialog.
                self.host_transfer = None;
                Task::none()
            }
            m => crate::dispatch::unrouted(Message::MultiVault(m)),
        }
    }

    fn open_host_transfer(&mut self, hosts: Vec<Uuid>, mode: HostTransferMode) -> Task<Message> {
        self.overlay = None;
        let source = self.vaults.cur().id;
        let hosts: Vec<Uuid> = hosts
            .into_iter()
            .filter(|id| self.vaults.cur().connections.iter().any(|c| c.id == *id))
            .collect();
        if hosts.is_empty() || self.vaults.cur().vault_ui.state != VaultState::Unlocked {
            return Task::none();
        }
        let target = self.transfer_targets(source).into_iter().next();
        let needs_password =
            target.is_some_and(|t| matches!(self.transfer_target_access(t), TargetAccess::Worker { password: true }));
        self.host_transfer = Some(HostTransfer {
            mode,
            source,
            hosts,
            target,
            password: zeroize::Zeroizing::new(String::new()),
            password_visible: false,
            needs_password,
            busy: false,
            error: None,
        });
        if needs_password {
            return crate::widgets::focus_input(iced::widget::Id::new(HOST_TRANSFER_PASSWORD_INPUT));
        }
        Task::none()
    }

    /// The vaults hosts of `source` can go to: every other registered
    /// vault whose file is there, in the registry's order.
    pub(crate) fn transfer_targets(&self, source: Uuid) -> Vec<Uuid> {
        self.registered_vaults()
            .into_iter()
            .map(|e| e.id)
            .filter(|id| *id != source && self.vault_available(*id))
            .collect()
    }

    fn transfer_target_access(&self, target: Uuid) -> TargetAccess {
        if let Some(open) = self.vaults.all().find(|v| v.id == target) {
            return match open.vault_ui.state {
                VaultState::Unlocked if open.store.as_ref().is_some_and(|s| !s.is_locked()) => TargetAccess::OpenHere,
                VaultState::NeedSetup => TargetAccess::NotSetUp,
                _ => TargetAccess::Worker { password: open.vault_ui.has_user_password },
            };
        }
        // Not open here: ask its file (no key derivation, a quick read).
        let Some(entry) = self.vault_entry(target) else {
            return TargetAccess::NotSetUp;
        };
        let Some(device) = oryxis_vault::device::installed() else {
            return TargetAccess::NotSetUp;
        };
        match oryxis_vault::VaultStore::open(device.resolve(&entry)) {
            Ok(store) => match (store.has_master_password(), store.has_user_password()) {
                (Ok(false), _) => TargetAccess::NotSetUp,
                (Ok(true), Ok(password)) => TargetAccess::Worker { password },
                // Unreadable: ask, and let the worker say what is wrong.
                _ => TargetAccess::Worker { password: true },
            },
            Err(_) => TargetAccess::Worker { password: true },
        }
    }

    /// The labels of `hosts` that have a tab open in vault `source`, the
    /// tabs a move would leave pointing at a host its vault no longer
    /// has.
    fn hosts_with_open_tabs(&self, source: Uuid, hosts: &[Uuid]) -> Vec<String> {
        let window = self.vaults.window_id();
        let mut labels: Vec<String> = Vec::new();
        for conn in self.vaults.cur().connections.iter().filter(|c| hosts.contains(&c.id)) {
            let in_terminal = self.tabs.iter().filter(|t| t.vault_or(window) == source).any(|t| {
                t.pane_grid.panes.values().any(|p| matches!(p.origin, crate::state::PaneOrigin::Host(id) if id == conn.id))
            });
            let in_files = self
                .sftp_tabs
                .iter()
                .filter(|t| t.vault.unwrap_or(window) == source)
                .any(|t| t.label == conn.label);
            if in_terminal || in_files {
                labels.push(conn.label.clone());
            }
        }
        labels
    }

    fn submit_host_transfer(&mut self) -> Task<Message> {
        let Some(form) = self.host_transfer.as_ref() else {
            return Task::none();
        };
        if form.busy {
            return Task::none();
        }
        let (mode, source, hosts) = (form.mode, form.source, form.hosts.clone());
        let Some(target) = form.target else {
            return Task::none();
        };
        let fail = |app: &mut Self, error: String| {
            if let Some(form) = app.host_transfer.as_mut() {
                form.error = Some(error);
            }
            Task::none()
        };
        // The dialog's window may have moved to another vault meanwhile.
        if self.vaults.cur().id != source {
            return fail(self, crate::i18n::t("host_transfer_source_changed").to_string());
        }
        if mode == HostTransferMode::Move {
            let open = self.hosts_with_open_tabs(source, &hosts);
            if !open.is_empty() {
                return fail(self, crate::i18n::t("host_transfer_close_tabs").replacen("{hosts}", &open.join(", "), 1));
            }
        }
        let access = self.transfer_target_access(target);
        if matches!(access, TargetAccess::NotSetUp) {
            return fail(self, crate::i18n::t("host_transfer_not_set_up").to_string());
        }
        if matches!(access, TargetAccess::Worker { password: true }) && form.password.is_empty() {
            return crate::widgets::focus_input(iced::widget::Id::new(HOST_TRANSFER_PASSWORD_INPUT));
        }
        let payload = match self.vaults.cur().store.as_ref().map(|s| oryxis_vault::transfer_payload(s, &hosts)) {
            Some(Ok(payload)) => payload,
            Some(Err(e)) => return fail(self, e.to_string()),
            None => return Task::none(),
        };
        let carried = payload.host_ids();
        if carried.is_empty() {
            return fail(self, crate::i18n::t("host_transfer_nothing").to_string());
        }
        let report = |target_open_here: bool| HostTransferReport {
            mode,
            source,
            target,
            hosts: carried.clone(),
            target_open_here,
        };
        match access {
            TargetAccess::OpenHere => {
                let written = self
                    .vaults
                    .all()
                    .find(|v| v.id == target)
                    .and_then(|v| v.store.as_ref())
                    .map(|store| oryxis_vault::apply_transfer(store, payload));
                match written {
                    Some(Ok(_)) => self.finish_host_transfer(report(true)),
                    Some(Err(e)) => fail(self, e.to_string()),
                    None => fail(self, crate::i18n::t("host_transfer_not_set_up").to_string()),
                }
            }
            TargetAccess::Worker { password } => {
                let Some(path) = self
                    .vault_entry(target)
                    .and_then(|entry| oryxis_vault::device::installed().map(|d| d.resolve(&entry)))
                else {
                    return fail(self, crate::i18n::t("vault_status_missing").to_string());
                };
                let secret = password.then(|| self.host_transfer.as_ref().map(|f| f.password.clone())).flatten();
                if let Some(form) = self.host_transfer.as_mut() {
                    form.busy = true;
                    form.error = None;
                }
                let report = report(false);
                Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || write_on_worker(&path, secret, payload))
                            .await
                            .unwrap_or_else(|e| Err(e.to_string()))
                    },
                    move |result| {
                        Message::MultiVault(MultiVaultMessage::HostTransferDone(result.map(|()| report.clone())))
                    },
                )
            }
            TargetAccess::NotSetUp => Task::none(),
        }
    }

    /// The target holds the hosts: a move takes them out of the source.
    /// Runs on the source vault (the follow-up of its own submit).
    fn finish_host_transfer(&mut self, report: HostTransferReport) -> Task<Message> {
        self.host_transfer = None;
        if report.target_open_here {
            let previous = self.vaults.act_on(report.target);
            self.reload_after_external_write();
            self.vaults.act_back(previous);
        }
        if report.mode == HostTransferMode::Move {
            if self.vaults.cur().id == report.source {
                self.carry_device_host_state(&report);
                self.remove_hosts(&report.hosts);
            } else {
                tracing::warn!("host transfer: the source vault is not the acting one, hosts left in place");
            }
        }
        let key = match report.mode {
            HostTransferMode::Move => "host_transfer_moved",
            HostTransferMode::Copy => "host_transfer_copied",
        };
        let text = crate::i18n::t(key)
            .replacen("{n}", &report.hosts.len().to_string(), 1)
            .replacen("{vault}", &self.vault_name(report.target), 1);
        self.show_toast(text)
    }

    /// What this device keeps per host follows a moved host: its chord
    /// and the folder its remote desktop may write to (the registry's,
    /// keyed by vault). A copy leaves them: one chord opens one host.
    fn carry_device_host_state(&mut self, report: &HostTransferReport) {
        let Some(device) = oryxis_vault::device::installed() else {
            return;
        };
        let source = device.entry(report.source);
        for host in &report.hosts {
            if let Some(chord) = source.as_ref().and_then(|e| e.host_hotkeys.get(host))
                && let Err(e) = device.set_host_hotkey(report.target, *host, Some(chord))
            {
                tracing::warn!("host transfer: chord of {host} not carried: {e}");
            }
            if let Some(folder) = device.rdp_folder(report.source, *host)
                && let Err(e) = device.set_rdp_folder(report.target, *host, Some(&folder))
            {
                tracing::warn!("host transfer: shared folder of {host} not carried: {e}");
            }
        }
    }
}

/// Open the target's file as a second handle, unlock it, write, close,
/// and tell every running app its rows changed. Off the UI thread: the
/// master password's key derivation is deliberately slow.
fn write_on_worker(
    path: &std::path::Path,
    password: Option<zeroize::Zeroizing<String>>,
    payload: oryxis_vault::TransferPayload,
) -> Result<(), String> {
    let mut store = oryxis_vault::VaultStore::open(path).map_err(|e| e.to_string())?;
    if !store.has_master_password().map_err(|e| e.to_string())? {
        return Err(crate::i18n::t("host_transfer_not_set_up").to_string());
    }
    match password {
        Some(password) => store.unlock(&password).map_err(|e| match e {
            oryxis_vault::VaultError::InvalidPassword => crate::i18n::t("host_transfer_wrong_password").to_string(),
            e => e.to_string(),
        })?,
        None => store.open_without_password().map_err(|e| e.to_string())?,
    }
    oryxis_vault::apply_transfer(&store, payload).map_err(|e| e.to_string())?;
    store.lock();
    if let Err(e) = oryxis_vault::change_notice::announce("oryxis") {
        tracing::warn!("host transfer: change notice not written: {e}");
    }
    Ok(())
}
