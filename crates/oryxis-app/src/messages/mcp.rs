//! MCP server settings: enable, token, vault-password consent gate and config install, wrapped by [`crate::messages::Message::Mcp`]. Handled by `Oryxis::handle_mcp`.

#[derive(Debug, Clone)]
pub enum McpMessage {
    ToggleMcpServer,
    /// Flip the opt-in that lets the server add and edit hosts.
    ToggleMcpAllowWrites,
    /// Flip the opt-in that lets the server send local files to hosts.
    ToggleMcpAllowTransfers,
    /// Flip the opt-in that lets the server save host files on this
    /// computer (`sftp_download`).
    ToggleMcpAllowDownloads,
    /// Open / close the "Connect a client" dialog.
    OpenMcpConnect,
    CloseMcpConnect,
    /// Close the selected client's setup panel.
    HideMcpInfo,
    CopyMcpConfig,
    InstallMcpConfig,
    /// Copy / Install straight from a client's row on the "Connect a
    /// client" list: selects that client (without opening its setup)
    /// and runs the same action.
    CopyMcpConfigFor(crate::mcp_clients::McpClient),
    InstallMcpConfigFor(crate::mcp_clients::McpClient),
    InstallMcpConfigResult(Result<String, String>),
    /// Pick which client the snippet, Copy, and Install target: the
    /// native client (`false`) or one running inside WSL (`true`).
    /// Only the Windows build renders the toggle that emits this, so
    /// elsewhere the variant is constructed nowhere.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    SetMcpTarget(bool),
    /// Pick which AI client the snippet, path hint, Copy and Install
    /// are for, and open its setup (a client row on the list). The
    /// open client's own row closes it again.
    SetMcpClient(crate::mcp_clients::McpClient),
    /// The detection task's answer: which clients are installed for
    /// the target it was asked about (`wsl`), plus the distro's marker
    /// folders when it was the WSL one. An answer for a target no
    /// longer selected is dropped.
    McpClientsDetected {
        wsl: bool,
        found: Vec<crate::mcp_clients::McpClient>,
        /// The clients whose config already has the `oryxis` entry.
        installed: Vec<crate::mcp_clients::McpClient>,
        markers: Vec<String>,
    },
    /// Generate a fresh random MCP server token and persist it. Wipes
    /// the previous value, every existing MCP config will need to be
    /// reissued (re-copy / re-install) with the new token.
    RegenerateMcpToken,
    /// Show / hide the MCP token in plain text on the settings panel.
    /// Default masked.
    ToggleMcpTokenVisibility,
    /// Put the active MCP token on the clipboard. Logs nothing, the
    /// toast tells the user it was copied.
    CopyMcpToken,
    /// Open the master-password confirm row in the MCP setup panel
    /// (consent gate for embedding `ORYXIS_VAULT_PASSWORD` in the
    /// client config).
    McpVaultPwPromptOpen,
    /// Close the confirm row, discarding whatever was typed.
    McpVaultPwPromptCancel,
    /// Keystrokes into the master-password confirm input.
    McpVaultPwInput(String),
    /// Verify the typed master password; on success persist the
    /// consent flag so the snippet / Copy / Install embed the vault
    /// password from then on.
    McpVaultPwConfirm,
    /// Withdraw the consent: the snippet / Copy / Install stop
    /// embedding the vault password; the config(s) on disk are scrubbed
    /// in place in the background.
    McpVaultPwRemove,
    /// Outcome of that background scrub: `Ok(())` when every config that
    /// carried the password was rewritten without it, `Err(msg)` on a
    /// rewrite failure.
    McpVaultPwStripResult(Result<(), String>),
    /// The consent folder changed (`oryxis_vault::mcp_consent`): a
    /// request was posted, or a claim came or went. Claims what this
    /// instance can ask and drops the dialogs whose request was withdrawn.
    McpSudoScanned(oryxis_vault::mcp_consent::Scan),
    /// A request this instance claimed (with the bytes it was read from,
    /// which the answer's tag covers), delivered in the window the user
    /// works in so the dialog floats there.
    McpSudoClaimed(Box<oryxis_vault::mcp_consent::Claimed>),
    /// The person's answer to the dialog on screen.
    McpSudoAnswered(oryxis_vault::mcp_consent::Decision),
    /// The request with this id reached its deadline (armed at the
    /// claim, queued or not): refuse it.
    McpSudoExpired(String),
    /// The person clicked the OS notice about the request with this id:
    /// bring its window forward (nothing when the card is gone).
    McpSudoNoticeClicked(String),
}
