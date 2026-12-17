//! The non-SSH transports' own fields.
//!
//! Serial (baud, bits, parity, flow, line ending, local echo) and remote
//! desktop (protocol kind, gateway). Both appear only when the protocol
//! picker selects them, which is why they are not in `identity`.

use super::*;

impl Oryxis {
    pub(super) fn handle_editor_transports(&mut self, message: EditorMessage) -> Task<Message> {
        match message {
            EditorMessage::EditorSerialBaudChanged(v) => {
                self.vaults.cur_mut().editor_form.serial.get_or_insert_with(Default::default).baud = v;
            }
            EditorMessage::EditorSerialDataBitsChanged(v) => {
                self.vaults.cur_mut().editor_form.serial.get_or_insert_with(Default::default).data_bits = v;
            }
            EditorMessage::EditorSerialParityChanged(v) => {
                self.vaults.cur_mut().editor_form.serial.get_or_insert_with(Default::default).parity = v;
            }
            EditorMessage::EditorSerialStopBitsChanged(v) => {
                self.vaults.cur_mut().editor_form.serial.get_or_insert_with(Default::default).stop_bits = v;
            }
            EditorMessage::EditorSerialFlowChanged(v) => {
                self.vaults.cur_mut().editor_form.serial.get_or_insert_with(Default::default).flow_control = v;
            }
            EditorMessage::EditorSerialLineEndingChanged(v) => {
                self.vaults.cur_mut().editor_form.serial.get_or_insert_with(Default::default).line_ending = v;
            }
            EditorMessage::EditorSerialLocalEchoToggled => {
                let s = self.vaults.cur_mut().editor_form.serial.get_or_insert_with(Default::default);
                s.local_echo = !s.local_echo;
            }
            EditorMessage::EditorRdKindChanged(kind) => {
                // Retarget the port field when it still holds the other
                // kind's default, so a typed port survives the RDP<->VNC
                // switch (the endpoint port reuses the normal port field).
                let old_default = self.vaults.cur().editor_form.rd_kind.default_port().to_string();
                if self.vaults.cur().editor_form.port.trim() == old_default {
                    self.vaults.cur_mut().editor_form.port = kind.default_port().to_string();
                }
                self.vaults.cur_mut().editor_form.rd_kind = kind;
            }
            EditorMessage::EditorRdClientChanged(choice) => {
                self.vaults.cur_mut().editor_form.rd_options.set_client_override(choice);
            }
            EditorMessage::EditorRdGatewayChanged(id) => {
                self.vaults.cur_mut().editor_form.rd_gateway_id = id;
            }
            EditorMessage::EditorRdFolderPick => {
                return Task::perform(
                    tokio::task::spawn_blocking(|| {
                        rfd::FileDialog::new().set_title(crate::i18n::t("remote_desktop_folder_pick_title")).pick_folder()
                    }),
                    |res| Message::Editor(EditorMessage::EditorRdFolderPicked(res.ok().flatten())),
                );
            }
            EditorMessage::EditorRdFolderPicked(Some(folder)) => {
                let form = &mut self.vaults.cur_mut().editor_form;
                form.rd_folder = Some(folder.clone());
                if let Some(id) = form.editing_id {
                    self.set_rdp_folder(id, Some(&folder));
                }
            }
            EditorMessage::EditorRdFolderPicked(None) => {}
            EditorMessage::EditorRdFolderClear => {
                let form = &mut self.vaults.cur_mut().editor_form;
                form.rd_folder = None;
                if let Some(id) = form.editing_id {
                    self.set_rdp_folder(id, None);
                }
            }
            EditorMessage::EditorRdGatewayEndpointChanged(typed) => {
                self.vaults.cur_mut().editor_form.rd_options.set_rd_gateway(typed);
            }
            EditorMessage::EditorRdGatewayIdentityChanged(id) => {
                self.vaults.cur_mut().editor_form.rd_options.rd_gateway_identity = id;
            }
            EditorMessage::EditorRdLoginModeChanged(mode) => {
                self.vaults.cur_mut().editor_form.rd_options.set_login_mode(mode);
            }
            EditorMessage::EditorRdKdcChanged(typed) => {
                self.vaults.cur_mut().editor_form.rd_options.set_kdc(typed);
            }
            EditorMessage::EditorRdQualityChanged(quality) => {
                self.vaults.cur_mut().editor_form.rd_options.set_quality(quality);
            }
            EditorMessage::EditorToggleRdViewOnly => {
                let options = &mut self.vaults.cur_mut().editor_form.rd_options;
                let on = options.view_only();
                options.set_view_only(!on);
            }
            EditorMessage::EditorToggleRdShared => {
                let options = &mut self.vaults.cur_mut().editor_form.rd_options;
                let on = options.shared();
                options.set_shared(!on);
            }
            EditorMessage::EditorToggleRdAppleMode => {
                let options = &mut self.vaults.cur_mut().editor_form.rd_options;
                let on = options.apple_mode();
                options.set_apple_mode(!on);
            }
            EditorMessage::EditorRdXvpTargetChanged(typed) => {
                self.vaults.cur_mut().editor_form.rd_options.set_xvp_target(typed);
            }
            EditorMessage::EditorRdAudioChanged(mode) => {
                self.vaults.cur_mut().editor_form.rd_options.set_audio(mode);
            }
            EditorMessage::EditorToggleRdClipboard => {
                let options = &mut self.vaults.cur_mut().editor_form.rd_options;
                let on = options.clipboard_enabled();
                options.set_clipboard(!on);
            }
            // Routed here by the parent; anything else is a
            // grouping mistake, not a runtime case.
            m => return crate::dispatch::unrouted(m),
        }
        Task::none()
    }
}
