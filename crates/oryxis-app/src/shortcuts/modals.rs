//! Which surface owns the keyboard right now.
//!
//! A blocking modal takes the keyboard entirely (only Esc passes), so
//! "is anything open" and "close the topmost thing" are what the key
//! router consults before it does anything else. That makes this the
//! gate in front of the two routers, not a detail of either.


use crate::app::Oryxis;

impl Oryxis {
    /// Whether the given blocking modal is currently open. The `show_*`
    /// flag / `Option<_>` data field on `Oryxis` is the source of truth;
    /// this exhaustive `match` is what makes `any_modal_blocks_input`
    /// compiler-complete (a new `Modal` variant cannot compile without an
    /// arm here).
    pub(crate) fn is_modal_open(&self, m: crate::state::Modal) -> bool {
        use crate::state::Modal;
        match m {
            Modal::NewTabPicker => self.vaults.cur().panels.new_tab_picker,
            Modal::TabJump => self.vaults.cur().panels.tab_jump,
            Modal::CommandPalette => self.palette.open,
            Modal::IconPicker => self.vaults.cur().panels.icon_picker,
            Modal::ThemePicker => self.vaults.cur().panels.theme_picker,
            Modal::ChainEditor => self.vaults.cur().panels.chain_editor,
            Modal::SessionGroupPanel => self.vaults.cur().panels.session_group_panel,
            Modal::FolderRename => self.vaults.cur().folder_rename.is_some(),
            Modal::SnippetGroupRename => self.vaults.cur().snippet_group_rename.is_some(),
            Modal::FolderDelete => self.vaults.cur().folder_delete.is_some(),
            Modal::TabRename => self.tab_rename.is_some(),
            Modal::CarefulPaste => self.pending_paste.is_some(),
            Modal::SnippetVars => self.pending_snippet_vars.is_some(),
            Modal::KbiPrompt => self.pending_kbi_prompt.is_some(),
            // Mirrors KbiPrompt: the flag alone is the source of truth. The
            // inline connect-progress host-key path (which renders inside
            // the progress screen and has no focused PTY behind it) is
            // gated separately by `connecting.is_none()` at the render site.
            Modal::HostKey => self.pending_host_key.is_some(),
            Modal::RdpCertificate => self.pending_rdp_certificate.is_some(),
            Modal::RemoteDesktopPower => self.pending_desktop_power.is_some(),
            // Same shape as HostKey, and gated the same way at the
            // render site: the flag alone decides, the connect-progress
            // screen is what decides where it is drawn.
            Modal::ProxyCommand => self.pending_proxy_command.is_some(),
            Modal::AgentConfirm => self.agent.pending_confirm.is_some(),
            Modal::McpSudoConfirm => self.mcp_sudo.pending.is_some(),
            Modal::TriggerConfirm => self.trigger_confirm.is_some(),
            Modal::TerminalLinkConfirm => self.link_confirm.is_some(),
            Modal::TerminalSaveOutput => self.save_output.is_some(),
            Modal::TerminalThemeGallery => self.vaults.cur().panels.terminal_theme_gallery,
            Modal::UiThemeGallery => self.vaults.cur().panels.ui_theme_gallery,
            Modal::ThemeEditor => self.vaults.cur().theme_ui.editor.is_some(),
            Modal::ThemeImport => self.vaults.cur().panels.theme_import,
            Modal::UiThemeEditor => self.vaults.cur().ui_theme_editor.is_some(),
            Modal::UiThemeImport => self.vaults.cur().panels.ui_theme_import,
            Modal::ShareDialog => self.vaults.cur().panels.share_dialog,
            Modal::CloudImportConfirm => self.vaults.cur().cloud_import_confirm_visible,
            Modal::ErrorDialog => self.error_dialog.is_some(),
            Modal::ClearHistoryConfirm => self.clear_history_confirm,
            Modal::SshImport => self.vaults.cur().panels.ssh_import_dialog,
            Modal::SftpRename => self.cur_sftp().rename.is_some(),
            Modal::SftpNewEntry => self.cur_sftp().new_entry.is_some(),
            Modal::SftpNewLink => self.cur_sftp().new_link.is_some(),
            Modal::SftpProperties => self.cur_sftp().properties.is_some(),
            Modal::SftpOverwrite => self.cur_sftp().overwrite_prompt.is_some(),
            // Any surface's watch: the dialog layers globally, so a save
            // waiting on a parked tab owns the keyboard just the same.
            Modal::SftpEditPrompt => self.pending_edit_save().is_some(),
            Modal::SftpEditReopen => self.sftp_edit_reopen.is_some(),
            Modal::SftpPicker => self.cur_sftp().picker_open,
            Modal::CertificateViewer => self.vaults.cur().cert_viewer.is_some(),
            Modal::MonitorKill => self.monitor.kill.is_some(),
            // Gated on the surface that owns the list being up, the same
            // predicate the render site uses, so the flag can never say
            // "open" over a screen that isn't showing it.
            Modal::HighlightRuleEditor => self.highlight_rule_editor_open(),
            Modal::LockVaultConfirm => self.vaults.cur().vault_ui.lock_confirm,
            // The render site's own predicate, so the keyboard layer
            // and the overlay can never disagree about whether it is up.
            Modal::UpdateOffer => self.update_modal_shown(),
            Modal::RelayDeployConfirm => self.vaults.cur().sync.relay_deploy.confirm_open,
            // Either picker: the same dialog, two owners, never both.
            Modal::SyncHostPicker => {
                self.vaults.cur().sync.sftp.picker_open || self.vaults.cur().sync.relay_deploy.picker_open
            }
            // The render site's predicate: the dialog draws on the
            // Settings page only.
            Modal::McpConnect => self.mcp_connect_shown(),
            Modal::AiProvider => self.ai_provider_shown(),
            Modal::CustomFields => self.custom_fields_shown(),
            Modal::VaultDialog => self.vault_dialog.is_some(),
            Modal::HostTransfer => self.host_transfer.is_some(),
            Modal::HostKeyForm => self.key_dialog_shown(),
        }
    }

    /// Close a specific modal: clear its `show_*` flag / `Option<_>` field
    /// plus any companion state, mirroring each modal's own Cancel handler
    /// so Esc leaves nothing stale. The exhaustive `match` is what makes
    /// `close_topmost_modal` compiler-complete. (The chain editor's
    /// two-stage Esc is handled by the caller before this is reached.)
    pub(crate) fn close_modal(&mut self, m: crate::state::Modal) {
        use crate::state::Modal;
        match m {
            Modal::NewTabPicker => {
                // Mirror HideNewTabPicker: abandoning the picker also
                // abandons any pending split-fill intent, so a later
                // unrelated open can't inherit it.
                self.vaults.cur_mut().panels.new_tab_picker = false;
                self.pending_pane_split = None;
                self.new_tab_picker_group = None;
            }
            Modal::TabJump => self.vaults.cur_mut().panels.tab_jump = false,
            Modal::CommandPalette => {
                self.palette.open = false;
                self.palette.query.clear();
            }
            Modal::IconPicker => {
                self.vaults.cur_mut().panels.icon_picker = false;
                self.vaults.cur_mut().icon_picker.clear_targets();
            }
            Modal::ThemePicker => self.vaults.cur_mut().panels.theme_picker = false,
            Modal::ChainEditor => self.vaults.cur_mut().panels.chain_editor = false,
            Modal::SessionGroupPanel => {
                self.vaults.cur_mut().panels.session_group_panel = false;
                self.vaults.cur_mut().session_group_panel_error = None;
            }
            Modal::FolderRename => self.vaults.cur_mut().folder_rename = None,
            Modal::SnippetGroupRename => self.vaults.cur_mut().snippet_group_rename = None,
            Modal::FolderDelete => self.vaults.cur_mut().folder_delete = None,
            Modal::TabRename => self.tab_rename = None,
            Modal::CarefulPaste => self.pending_paste = None,
            Modal::SnippetVars => self.pending_snippet_vars = None,
            // Full mirror of SshKbiCancel: the engine must receive the
            // cancel (`None`) or the in-flight auth stays parked forever.
            Modal::KbiPrompt => {
                self.pending_kbi_prompt = None;
                self.pending_kbi_quick = None;
                self.kbi_inputs.clear();
                if let Some(ref tx) = self.kbi_response_tx {
                    let _ = tx.try_send(None);
                }
            }
            // Esc rejects the host key: a security prompt's safe default is
            // never to accept an unknown / changed key. Full mirror of
            // SshHostKeyReject: the engine's verifier must receive `false`
            // or the in-flight connect stays parked forever.
            Modal::HostKey => {
                self.pending_host_key = None;
                if let Some(tx) = self.active_host_key_tx.take() {
                    let _ = tx.try_send(false);
                }
            }
            // Esc refuses the desktop's certificate (safe default): the
            // pane ends saying so, nothing is pinned.
            Modal::RdpCertificate => {
                let _ = self.answer_rdp_certificate(false, false);
            }
            // Esc leaves the machine running.
            Modal::RemoteDesktopPower => self.pending_desktop_power = None,
            // Esc refuses to spawn the command proxy, the only safe
            // default when the answer runs a local process. Full mirror
            // of SshProxyCommandReject: the parked dial must receive the
            // `false` or it waits forever.
            Modal::ProxyCommand => {
                self.pending_proxy_command = None;
                if let Some(tx) = self.active_proxy_command_tx.take() {
                    let _ = tx.try_send(false);
                }
            }
            // Esc denies the signature (safe default), firing the
            // responder so the waiting sign task gets its answer. The
            // caller then promotes any queued prompt via
            // `advance_confirm_queue`.
            Modal::AgentConfirm => {
                if let Some(card) = self.agent.pending_confirm.take() {
                    card.respond(false);
                }
            }
            // Esc refuses, and the refusal is written for the waiting
            // server; the next queued question takes the screen.
            Modal::McpSudoConfirm => {
                if let Some(card) = self.mcp_sudo.take_pending() {
                    self.mcp_sudo_answer(
                        &card,
                        oryxis_vault::mcp_consent::Decision::Deny,
                        Some(oryxis_vault::mcp_consent::DenyReason::Person),
                    );
                }
            }
            // Esc refuses, and the refusal is remembered for the
            // session: a rule that could re-ask on the next matching
            // line would be a way to wear the user down.
            // A refusal starts nothing, so there is no task to keep.
            Modal::TriggerConfirm => drop(self.resolve_trigger_confirm(false)),
            // Esc opens nothing. No state to remember either way: the
            // next click on the link asks again, which is right for a
            // question about one specific target.
            Modal::TerminalLinkConfirm => self.link_confirm = None,
            // Esc saves nothing and drops the parked buffer.
            Modal::TerminalSaveOutput => self.save_output = None,
            Modal::ThemeEditor => {
                self.vaults.cur_mut().theme_ui.editor = None;
                self.vaults.cur_mut().theme_ui.color_popover = None;
            }
            Modal::TerminalThemeGallery => self.vaults.cur_mut().panels.terminal_theme_gallery = false,
            Modal::UiThemeGallery => self.vaults.cur_mut().panels.ui_theme_gallery = false,
            Modal::ThemeImport => self.vaults.cur_mut().panels.theme_import = false,
            Modal::UiThemeEditor => {
                self.vaults.cur_mut().ui_theme_editor = None;
                self.ui_color_popover = None;
            }
            Modal::UiThemeImport => self.vaults.cur_mut().panels.ui_theme_import = false,
            Modal::ShareDialog => {
                self.vaults.cur_mut().panels.share_dialog = false;
                self.vaults.cur_mut().share.filter = None;
                self.vaults.cur_mut().share.status = None;
                self.vaults.cur_mut().share.suggested_name = None;
            }
            Modal::CloudImportConfirm => {
                self.vaults.cur_mut().cloud_import_confirm_visible = false;
                self.vaults.cur_mut().cloud_discover.default_group_picker_open = false;
            }
            // Esc on the error dialog is always Dismiss, never the
            // dialog's action (mirrors ErrorDialogDismiss).
            Modal::ErrorDialog => self.error_dialog = None,
            // Mirrors CancelClearHistory.
            Modal::ClearHistoryConfirm => self.clear_history_confirm = false,
            // Mirrors SshImportDismiss, companion state included.
            Modal::SshImport => self.close_ssh_import(),
            Modal::SftpRename => self.sftp.rename = None,
            Modal::SftpNewEntry => self.sftp.new_entry = None,
            Modal::SftpNewLink => self.sftp.new_link = None,
            Modal::SftpProperties => self.sftp.properties = None,
            // Raw dismissal only: dropping the prompt without an answer
            // leaves a queue-raised conflict parked (paused, item taken).
            // Esc never lands here; `close_topmost_modal` routes it to
            // `SftpResolveOverwrite(Cancel)` instead.
            Modal::SftpOverwrite => self.sftp.overwrite_prompt = None,
            // Closing the save prompt without a button press means "skip
            // this save" (the safe default): re-arm so the next save
            // prompts again, never upload by accident.
            Modal::SftpEditPrompt => self.skip_pending_edit_save(),
            // Esc on the reopen dialog = do nothing at all, the safest of
            // its three answers (neither branch runs).
            Modal::SftpEditReopen => self.sftp_edit_reopen = None,
            Modal::SftpPicker => self.sftp.picker_open = false,
            Modal::CertificateViewer => self.vaults.cur_mut().cert_viewer = None,
            // Esc abandons the working copy, exactly like the Cancel
            // button; the list's own state (the scope it addresses, a
            // pending delete confirmation) is left alone because those
            // rows render in the list behind the modal, not in it.
            Modal::HighlightRuleEditor => self.close_highlight_rule_editor(),
            // Esc while a kill run is in flight only drops the DIALOG;
            // the exec channel is already on its way and its result is
            // reported as a toast instead (`KillFinished`). Nothing is
            // re-sent, so there is no window where Esc doubles a signal.
            Modal::MonitorKill => self.monitor.kill = None,
            // Esc mirrors CancelLockVaultConfirm: don't lock.
            Modal::LockVaultConfirm => self.vaults.cur_mut().vault_ui.lock_confirm = false,
            // Esc is "Later": the offer goes down and a downloaded
            // artifact stays where it is. Not while the download runs:
            // with the modal down a completion under live sessions
            // raises nothing (`offer_update_install`), and the progress
            // bar is the only sign of a download that ends by asking.
            Modal::UpdateOffer => {
                if !self.update_downloading {
                    self.pending_update = None;
                }
            }
            // Esc mirrors DeployConfirmCancel: the plan and the parked
            // session stay, so Review can reopen it; nothing has run.
            Modal::RelayDeployConfirm => self.vaults.cur_mut().sync.relay_deploy.confirm_open = false,
            // Mirrors SftpHostPickerClose / DeployHostPickerClose.
            Modal::SyncHostPicker => {
                self.vaults.cur_mut().sync.sftp.picker_open = false;
                self.vaults.cur_mut().sync.sftp.picker_search.clear();
                self.vaults.cur_mut().sync.relay_deploy.picker_open = false;
                self.vaults.cur_mut().sync.relay_deploy.picker_search.clear();
            }
            // Mirrors CloseMcpConnect.
            Modal::McpConnect => self.mcp_close_connect(),
            // Mirrors CloseAiProvider.
            Modal::AiProvider => self.ai_close_provider(),
            // Mirrors CustomFieldsMessage::CloseDialog.
            Modal::CustomFields => self.vaults.cur_mut().custom_fields_ui = Default::default(),
            // Mirrors CancelVaultDialog: nothing was made.
            Modal::VaultDialog => self.vault_dialog = None,
            // Mirrors CancelHostTransfer: a worker already writing still
            // finishes the move by its own result.
            Modal::HostTransfer => self.host_transfer = None,
            // Mirrors HideKeyPanel.
            Modal::HostKeyForm => self.close_key_form(),
        }
    }

    /// `true` when a global picker / modal overlay is open and should
    /// swallow keyboard input instead of letting it fall through to the
    /// PTY underneath. Mirrors the set checked by `close_topmost_modal`
    /// (minus the burger menu, which carries no text field). Used by the
    /// keyboard router in `dispatch_terminal.rs` so typing in a picker's
    /// search field doesn't also leak into the terminal behind it.
    /// True when a blocking modal owns the keyboard, so the global key
    /// subscription must NOT route the press to the active PTY.
    ///
    /// INVARIANT: every modal that contains a text field MUST appear here.
    /// The terminal input arrives via a global subscription
    /// (`subscription.rs`) that bypasses the widget tree, so a modal's own
    /// focused `text_input` does not stop the same press from also reaching
    /// the PTY, only this predicate does. Every modal here MUST also be a
    /// full-window overlay (so a set flag always means a visible, input-
    /// owning modal) and SHOULD appear in `close_topmost_modal` so Esc
    /// dismisses it. The SFTP modals now layer at the app root via
    /// `layer_sftp_modals`, so they satisfy that invariant too.
    pub(crate) fn any_modal_blocks_input(&self) -> bool {
        // Exhaustive over every modal via `is_modal_open` (compiler-checked
        // match) + `Modal::ALL`: a new modal variant can't be added without
        // an `is_modal_open` arm, so it can never silently leak keystrokes
        // into the PTY behind it. The keyboard-interactive (2FA / OTP)
        // prompt is included here (its text fields own the keyboard); the
        // inline connect-progress path is gated separately by
        // `connecting.is_none()`.
        // A modal is drawn in one window (`floats_here`), and that is the
        // only window whose typing it owns.
        self.floats_here()
            && crate::state::Modal::ALL
                .iter()
                .any(|&m| m.blocks_input() && self.is_modal_open(m))
    }

    /// Closes the topmost open modal / overlay if any, and returns
    /// `Some(task)` when something was closed (`None` lets the Esc
    /// handler in `dispatch_terminal.rs` forward the byte to the
    /// active PTY). Most closes return an inert task; the answer-
    /// bearing modals route their safe default through the real
    /// handler instead, which is why this returns a task at all.
    /// Priority follows visual stacking order: pickers on top of
    /// the chrome are checked before background panels.
    pub(crate) fn close_topmost_modal(&mut self) -> Option<iced::Task<crate::app::Message>> {
        // Open dropdown / popover overlay (sort menu, kebab menus, the
        // floating toolbar search + overflow). Esc dismisses it first,
        // matching the click-outside backdrop. Lightweight, so it takes
        // priority over the heavier modals below.
        if self.overlay.is_some() {
            self.overlay = None;
            return Some(iced::Task::none());
        }
        // The SFTP right-click row menu is the same weight as an overlay
        // dropdown; Esc dismisses it like its click-outside backdrop.
        if self.cur_sftp().row_menu.is_some() {
            self.sftp.row_menu = None;
            return Some(iced::Task::none());
        }
        // The SFTP path-history dropdown (issue #85) is the same weight;
        // Esc mirrors its scrim click.
        if self.cur_sftp().left.path_history_open || self.cur_sftp().right.path_history_open {
            self.sftp.left.path_history_open = false;
            self.sftp.right.path_history_open = false;
            return Some(iced::Task::none());
        }
        // Walk the Esc-close priority order and dismiss the first open
        // modal. `close_modal` is a compiler-checked exhaustive match, so a
        // new modal can't be added without deciding its cleanup; adding it
        // to `ESC_ORDER` then makes Esc dismiss it.
        //
        // A modal is drawn in ONE window (`floats_here`), so only an Esc
        // typed into that window may answer it: the same key in another
        // window belongs to what that window shows (vim, less, a search
        // field). Without the gate, a host-key prompt waiting in window A
        // was refused by an Esc meant for window B's shell, and the byte
        // never reached B's PTY.
        for &m in crate::state::Modal::ESC_ORDER {
            if self.floats_here() && self.is_modal_open(m) {
                // The chain editor's Esc is two-stage: in "add a hop" mode
                // the first Esc pops back to the chain list, only a second
                // closes the whole editor.
                if m == crate::state::Modal::ChainEditor && self.vaults.cur().chain_editor_adding {
                    self.vaults.cur_mut().chain_editor_adding = false;
                    self.vaults.cur_mut().chain_editor_search.clear();
                    return Some(iced::Task::none());
                }
                // Same two-stage rule for the new-tab picker drilled
                // into a group: first Esc backs out to the top level
                // (mirrors the Back header), second Esc closes.
                if m == crate::state::Modal::NewTabPicker
                    && self.new_tab_picker_group.is_some()
                {
                    self.new_tab_picker_group = None;
                    self.new_tab_picker_search.clear();
                    return Some(iced::Task::none());
                }
                // Esc on the overwrite conflict is the Cancel BUTTON,
                // not a dismissal: the conflict arm already parked the
                // item and paused the queue, so the answer must reach
                // the transfer that asked or it stays paused forever.
                // Same rule as KbiPrompt / HostKey: route the safe
                // default through the real handler.
                if m == crate::state::Modal::SftpOverwrite {
                    return Some(self.update(crate::app::Message::Sftp(
                        crate::app::SftpMessage::SftpResolveOverwrite(
                            crate::state::OverwriteAction::Cancel,
                        ),
                    )));
                }
                self.close_modal(m);
                // Closing an agent-confirm prompt promotes the next
                // queued one (no-op for every other modal).
                return Some(self.advance_confirm_queue());
            }
        }
        // Burger menu last; it's a dropdown rather than a modal but
        // Esc still feels right for it.
        if self.vaults.cur().panels.burger_menu {
            self.vaults.cur_mut().panels.burger_menu = false;
            return Some(iced::Task::none());
        }
        None
    }
}
