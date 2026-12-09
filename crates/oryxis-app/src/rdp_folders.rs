//! The folder of this device a remote desktop host may read and write
//! (drive redirection, EMBEDDED_RDP_PLAN.md § 14 phase F). An approval of
//! THIS device, kept on the vault's entry in the device registry
//! (`VaultEntry::rdp_folders`): the server writes into it, so it never
//! arrives by sync, an import or a folder default, and the vault file
//! carried to another machine does not carry it either.

use std::path::{Path, PathBuf};

use uuid::Uuid;

use crate::app::Oryxis;

impl Oryxis {
    /// The folder this device shares with host `host` of the acting vault.
    pub(crate) fn rdp_folder_of(&self, host: Uuid) -> Option<PathBuf> {
        oryxis_vault::device::installed()?.rdp_folder(self.vaults.current_id(), host)
    }

    /// Share (or, with `None`, stop sharing) a folder with host `host` of
    /// the acting vault. A failed write is said, never swallowed.
    pub(crate) fn set_rdp_folder(&mut self, host: Uuid, folder: Option<&Path>) {
        let vault = self.vaults.current_id();
        if let Some(device) = oryxis_vault::device::installed()
            && let Err(e) = device.set_rdp_folder(vault, host, folder)
        {
            tracing::warn!("could not save the host's shared folder: {e}");
            self.set_toast(format!("{}: {e}", crate::i18n::t("editor_autosave_failed")));
        }
    }

    /// Drop the shared folders of hosts that are gone.
    pub(crate) fn forget_rdp_folders(&mut self, hosts: &[Uuid]) {
        for host in hosts {
            if self.rdp_folder_of(*host).is_some() {
                self.set_rdp_folder(*host, None);
            }
        }
    }
}

/// What the desktop calls a shared folder: its own name, else the path.
pub(crate) fn folder_label(folder: &Path) -> String {
    folder
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| folder.display().to_string())
}
