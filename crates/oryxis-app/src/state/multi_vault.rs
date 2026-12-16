//! State of the vault doors: the vault dialog (create, rename, delete)
//! and its picks.

use uuid::Uuid;

/// What the vault dialog does on submit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum VaultDialogMode {
    /// "New vault…": a name and the vault whose settings it starts with.
    #[default]
    Create,
    /// Settings > Vaults "Rename": the name only.
    Rename(Uuid),
    /// Settings > Vaults "Delete…": the vault's name typed back. Offered
    /// only for a vault open and unlocked (or without a master password):
    /// the unlock already proved it is the user's.
    Delete(Uuid),
}

/// The vault dialog (`Oryxis::vault_dialog`, `Modal::VaultDialog`).
#[derive(Debug, Clone, Default)]
pub(crate) struct VaultDialog {
    pub(crate) mode: VaultDialogMode,
    /// The name: what the new vault is called, the new name, or the name
    /// typed back to confirm a delete.
    pub(crate) name: String,
    /// Create: the vault whose settings the new one starts with, copied
    /// once (never a live link); `None` = the factory settings.
    pub(crate) copy_from: Option<Uuid>,
    /// Why the last submit did not go through.
    pub(crate) error: Option<String>,
}

impl VaultDialog {
    pub(crate) fn create() -> Self {
        Self::default()
    }

    pub(crate) fn rename(id: Uuid, current: String) -> Self {
        Self { mode: VaultDialogMode::Rename(id), name: current, ..Self::default() }
    }

    pub(crate) fn delete(id: Uuid) -> Self {
        Self { mode: VaultDialogMode::Delete(id), ..Self::default() }
    }
}

/// One choice of the dialog's "Start with settings from" picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CopySettingsChoice {
    pub(crate) vault: Option<Uuid>,
    pub(crate) label: String,
}

impl std::fmt::Display for CopySettingsChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label)
    }
}

/// Whether hosts carried to another vault leave this one (issue #304).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostTransferMode {
    /// Removed here once the other vault holds them.
    Move,
    /// Kept here too.
    Copy,
}

/// The "Move / Copy to vault" dialog (`Oryxis::host_transfer`,
/// `Modal::HostTransfer`). The hosts and the vault they come from are
/// fixed when it opens; the target and, for a target that is locked
/// here, its password are what the dialog asks.
pub(crate) struct HostTransfer {
    pub(crate) mode: HostTransferMode,
    /// The vault the hosts are in: the one the window that opened the
    /// dialog works on.
    pub(crate) source: Uuid,
    pub(crate) hosts: Vec<Uuid>,
    pub(crate) target: Option<Uuid>,
    /// The target's master password, asked only when the target is not
    /// unlocked in this process (`needs_password`).
    pub(crate) password: zeroize::Zeroizing<String>,
    pub(crate) password_visible: bool,
    pub(crate) needs_password: bool,
    /// The target is being unlocked and written on a worker.
    pub(crate) busy: bool,
    /// Why the last submit did not go through.
    pub(crate) error: Option<String>,
}

impl std::fmt::Debug for HostTransfer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostTransfer")
            .field("mode", &self.mode)
            .field("source", &self.source)
            .field("hosts", &self.hosts)
            .field("target", &self.target)
            .field("password", &"<redacted>")
            .field("busy", &self.busy)
            .field("error", &self.error)
            .finish()
    }
}

/// What a finished transfer reports back, the secrets left behind: enough
/// to finish a move without the dialog (Esc may have closed it while the
/// worker ran).
#[derive(Debug, Clone)]
pub(crate) struct HostTransferReport {
    pub(crate) mode: HostTransferMode,
    pub(crate) source: Uuid,
    pub(crate) target: Uuid,
    /// The asked hosts the source held (a hop is carried, never removed).
    pub(crate) hosts: Vec<Uuid>,
    /// The target is unlocked in this process: its lists are re-read.
    pub(crate) target_open_here: bool,
}
