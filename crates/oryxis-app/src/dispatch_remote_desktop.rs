//! RDP/VNC-over-SSH launcher. A one-click card action that opens a `-L`
//! tunnel through the host's SSH connection to its RDP/VNC service and
//! spawns the OS-native client at the local end.
//!
//! The tunnel (`ForwardSession`) is a MANAGED forward stored on the app.
//! It is NOT tied to the client's process (`open rdp://`, single-instance
//! Remmina and mstsc can return immediately, so process-exit teardown
//! would kill the tunnel before the desktop connects). Instead it
//! self-closes once it has served a connection and then goes idle (the
//! desktop client disconnected): the engine's ephemeral forward runs an
//! idle watcher (`spawn_autoclose_local_forward_task`), and when it fires
//! the stream below emits `RemoteDesktopClientClosed` so the app drops its
//! bookkeeping entry. Vault lock / app close clear the map outright.
//!
//! First-time hosts prompt for host-key verification exactly like a normal
//! connect: the launch wires the same `SshHostKeyVerify` modal bridge the
//! terminal connect uses, so a host that isn't in `known_hosts` yet no
//! longer fails outright (the old behaviour, which forced you to open a
//! terminal to the host first to trust its key).
//!
//! The client spawn is a leaf with no automated coverage (no headless
//! RDP/VNC client exists); it needs manual QA. The command RESOLUTION
//! (`crate::remote_desktop::resolve_command`) is a pure, unit-tested
//! function, and so is the `.rdp` file it hands mstsc.
//!
//! The desktop login is RESOLVED here, in `update` (the folder's
//! username, the identity's password: the same answer the card shows),
//! and moved into the task that spawns; the password never rides a
//! `Message` (`RemoteDesktopLaunched` carries text about the hand-over,
//! not the secret).

#![allow(clippy::result_large_err)]

use std::sync::Arc;

use iced::Task;
use oryxis_core::models::Connection;

use crate::app::{RemoteDesktopMessage, Message, Oryxis};
use crate::remote_desktop::{Launched, program_on_path, resolve_command, spawn_client};

impl Oryxis {
    pub(crate) fn handle_remote_desktop(
        &mut self,
        message: RemoteDesktopMessage,
    ) -> Task<Message> {
        match message {
            RemoteDesktopMessage::RemoteDesktopReady(conn_id, seq, res) => {
                match res {
                    Ok((session, port)) => {
                        // Replace any prior tunnel for this host. The old
                        // entry holds the sole strong `Arc`, so dropping it
                        // here fires its cancellation (and its own stream
                        // emits a now-stale `ClientClosed` we ignore by seq).
                        self.vaults.cur_mut().remote_desktop_forwards
                            .insert(conn_id, (seq, session));
                        self.set_toast(
                            crate::i18n::t("remote_desktop_opening")
                                .replace("{port}", &port.to_string()),
                        );
                    }
                    Err(e) => self.set_toast(e),
                }
                Task::none()
            }
            RemoteDesktopMessage::RemoteDesktopClientClosed(conn_id, seq) => {
                // The tunnel closed on its own. Drop the entry only if it is
                // still the one this stream owns: a superseded launch (Stop +
                // relaunch) must not evict the newer tunnel.
                if self
                    .vaults.cur().remote_desktop_forwards
                    .get(&conn_id)
                    .is_some_and(|(s, _)| *s == seq)
                {
                    self.vaults.cur_mut().remote_desktop_forwards.remove(&conn_id);
                }
                Task::none()
            }
            RemoteDesktopMessage::RemoteDesktopLaunched(port, res) => {
                match res {
                    Ok(launched) => self.toast_launched(port, &launched),
                    Err(e) => self.set_toast(e),
                }
                Task::none()
            }
            RemoteDesktopMessage::EmbeddedDesktopStarted(pane_id, seq, slot) => {
                self.embedded_desktop_started(pane_id, seq, slot);
                Task::none()
            }
            RemoteDesktopMessage::EmbeddedDesktopEvent(pane_id, seq, event) => {
                self.embedded_desktop_event(pane_id, seq, event)
            }
            RemoteDesktopMessage::EmbeddedDesktopSigningIn(pane_id, seq, url) => self.embedded_desktop_signing_in(pane_id, seq, url),
            RemoteDesktopMessage::EmbeddedDesktopSignedIn(pane_id, seq) => {
                self.embedded_desktop_signed_in(pane_id, seq);
                Task::none()
            }
            RemoteDesktopMessage::EmbeddedDesktopClipboard(pane_id, seq, text) => {
                self.embedded_desktop_clipboard(pane_id, seq, text);
                Task::none()
            }
            RemoteDesktopMessage::EmbeddedDesktopEnded(pane_id, seq, end) => self.embedded_desktop_ended(pane_id, seq, end),
            RemoteDesktopMessage::RdpCertificateReject => self.answer_rdp_certificate(false, false),
            RemoteDesktopMessage::RdpCertificateOnce => self.answer_rdp_certificate(true, false),
            RemoteDesktopMessage::RdpCertificateTrust => self.answer_rdp_certificate(false, true),
            RemoteDesktopMessage::SendCtrlAltDel(pane_id) => {
                self.overlay = None;
                self.send_ctrl_alt_del(pane_id);
                Task::none()
            }
            RemoteDesktopMessage::DesktopPowerAsk(pane_id, action) => {
                self.overlay = None;
                self.ask_desktop_power(pane_id, action);
                Task::none()
            }
            RemoteDesktopMessage::DesktopPowerConfirm => {
                self.answer_desktop_power(true);
                Task::none()
            }
            RemoteDesktopMessage::DesktopPowerCancel => {
                self.answer_desktop_power(false);
                Task::none()
            }
            RemoteDesktopMessage::OpenDesktopFiles(pane_id) => {
                self.overlay = None;
                let found = self.pane_by_id(pane_id).and_then(|p| Some((p.label.clone(), p.desktop()?.files.clone()?)));
                let Some((label, files)) = found.filter(|(_, files)| files.protocol().is_some()) else {
                    self.set_toast(crate::i18n::t("sftp_vnc_unavailable").to_string());
                    return Task::none();
                };
                // A two-pane tab, the desktop's server on its right.
                self.open_new_sftp_tab();
                let remote = crate::state::VncRemote { files, desktop: pane_id };
                Task::done(Message::Sftp(crate::app::SftpMessage::VncMounted(
                    crate::state::SftpPaneSide::Right,
                    label,
                    remote,
                )))
            }
            RemoteDesktopMessage::GrabDesktopPointer(pane_id) => self.grab_desktop_pointer(pane_id),
            RemoteDesktopMessage::DesktopPointerGrabbed(pane_id, window, held) => {
                self.desktop_pointer_grabbed(pane_id, window, held)
            }
            RemoteDesktopMessage::OpenInSystemClient(pane_id) => {
                self.overlay = None;
                let conn = self
                    .pane_by_id(pane_id)
                    .and_then(|p| self.remote_desktop_conn_for(&p.origin));
                match conn {
                    Some(conn) => self.launch_remote_desktop(conn),
                    None => Task::none(),
                }
            }
            #[cfg(feature = "harness")]
            RemoteDesktopMessage::HarnessEmbeddedDesktop => self.harness_embedded_desktop(),
            #[cfg(feature = "harness")]
            RemoteDesktopMessage::HarnessRdpHost(label, password, via_ssh) => {
                self.harness_rdp_host(label, password.as_deref(), via_ssh.as_deref());
                Task::none()
            }
            #[cfg(feature = "harness")]
            RemoteDesktopMessage::HarnessVncHost(label, password, open, via_ssh, server) => {
                self.harness_vnc_host(label, password.as_deref(), open, via_ssh.as_deref(), server);
                Task::none()
            }
            RemoteDesktopMessage::StopRemoteDesktop(conn_id) => {
                if let Some((_, session)) = self.vaults.cur_mut().remote_desktop_forwards.remove(&conn_id) {
                    return Task::perform(
                        async move { session.cancel().await },
                        |_| Message::NoOp,
                    );
                }
                Task::none()
            }
        }
    }

    /// The toast for a client that is up: the port it was pointed at, or,
    /// when the stored password did not reach it, why (the one thing the
    /// user needs to hear): the store refused, or Windows' own saved
    /// credential for the host was used instead.
    fn toast_launched(&mut self, port: u16, launched: &Launched) {
        match launched_notice(launched) {
            Some(text) => self.set_toast(text),
            None => self.set_toast(
                crate::i18n::t("remote_desktop_opening").replace("{port}", &port.to_string()),
            ),
        }
    }

    /// Launch the remote desktop for a `RemoteDesktop` host: tunnel to the
    /// desktop endpoint (`conn.hostname:conn.port`) through its gateway SSH
    /// host when `rd_gateway_id` is set (prompting for the gateway's host
    /// key if unknown), or connect directly when it isn't, then spawn the
    /// OS-native client. The desktop login (the host's effective username
    /// and its password) goes to the client; it is NOT the gateway's SSH
    /// credential.
    pub(crate) fn launch_remote_desktop(&mut self, mut conn: Connection) -> Task<Message> {
        self.card_context_menu = None;
        self.overlay = None;
        // A remote-desktop launch never shows the connect-progress screen,
        // so clear it: the gateway's host-key modal only renders while
        // `connecting.is_none()`, and a lingering flag from elsewhere would
        // hide the prompt and hang the bridge waiting for an answer.
        self.connecting = None;
        use oryxis_core::models::connection::ConnectionProtocol;
        if conn.protocol != ConnectionProtocol::RemoteDesktop {
            return Task::none();
        }

        let kind = conn.rd_kind;
        let desktop_host = conn.hostname.clone();
        let desktop_port = conn.port;
        // The desktop login the client gets: the same resolution every
        // dial site and the card use (D4: the host's username, else the
        // folder's, else the identity's; the password from the identity
        // or the host's own column). Empty -> the client prompts for it.
        self.apply_group_inheritance(&mut conn);
        let rd_username = conn.username.clone().filter(|u| !u.trim().is_empty());
        let rd_password = self.resolve_credentials(&conn).0.filter(|p| !p.is_empty());

        // The gateway SSH host to tunnel through (a missing / non-SSH id
        // degrades to a direct connection, logged).
        let gateway = self.remote_desktop_gateway(&conn);

        // Direct connection (no SSH gateway): point the client straight at
        // the desktop endpoint, no tunnel, no managed forward. Off the UI
        // thread: the spawn writes the connection file and protects the
        // password first.
        let Some(gw) = gateway else {
            return Task::perform(
                async move {
                    tokio::task::spawn_blocking(move || {
                        resolve_and_spawn(
                            kind,
                            &desktop_host,
                            desktop_port,
                            rd_username.as_deref(),
                            rd_password.as_deref(),
                        )
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("remote desktop launch: {e}")))
                },
                move |res| {
                    Message::RemoteDesktop(RemoteDesktopMessage::RemoteDesktopLaunched(desktop_port, res))
                },
            );
        };

        // Gateway path: the GATEWAY's own dial (distinct from the desktop
        // login above), its prompts bridged into the shared modals.
        let route = self.gateway_route(gw);
        let bridges = self.prompt_bridges();
        let username = rd_username;
        let password_for_desktop = rd_password;
        let conn_id = conn.id;
        let target_host = desktop_host;
        let target_port = desktop_port;

        // Launch generation, so a stale result / self-close from a
        // superseded launch can't clobber a newer tunnel for this host.
        self.remote_desktop_seq += 1;
        let seq = self.remote_desktop_seq;

        let stream = iced::stream::channel::<Message>(
            8,
            move |mut sender: iced::futures::channel::mpsc::Sender<Message>| async move {
                use iced::futures::SinkExt;

                let (asks, _serving) = bridges.serve(sender.clone(), |m| m);
                let engine = route.engine(&asks);
                drop(asks);

                let outcome: Result<(Arc<oryxis_ssh::ForwardSession>, u16, Launched), String> = async {
                    let (session, port) = engine
                        .connect_local_forward_ephemeral(
                            &route.gw,
                            route.password.as_deref(),
                            route.key_material(),
                            &target_host,
                            target_port,
                            route.resolver.as_ref(),
                        )
                        .await
                        .map_err(|e| {
                            format!("{}: {e}", crate::i18n::t("remote_desktop_tunnel_failed"))
                        })?;

                    // The tunnel is up; point a client at its local end.
                    let spawned = tokio::task::spawn_blocking(move || {
                        resolve_and_spawn(
                            kind,
                            "127.0.0.1",
                            port,
                            username.as_deref(),
                            password_for_desktop.as_deref(),
                        )
                    })
                    .await
                    .unwrap_or_else(|e| Err(format!("remote desktop launch: {e}")));
                    match spawned {
                        Ok(launched) => Ok((Arc::new(session), port, launched)),
                        Err(e) => {
                            // No client, or one that failed to launch: drop
                            // the tunnel so it doesn't linger unusable.
                            session.cancel().await;
                            Err(e)
                        }
                    }
                }
                .await;

                match outcome {
                    Ok((session, port, launched)) => {
                        // Watch for the tunnel closing (idle auto-close, owner
                        // Stop, or drop) BEFORE handing the sole `Arc` to the
                        // app, so we can tell it to drop the entry. The watch
                        // receiver does not keep the `ForwardSession` alive.
                        let mut closed = session.subscribe_cancel();
                        let _ = sender
                            .send(Message::RemoteDesktop(RemoteDesktopMessage::RemoteDesktopReady(conn_id, seq, Ok((session, port)))))
                            .await;
                        // After `Ready`'s own toast, so the one the user
                        // needs (the stored password did not reach the
                        // client, and why) is the one that stays.
                        if let Some(text) = launched_notice(&launched) {
                            let _ = sender.send(Message::ToastShow(text)).await;
                        }
                        let _ = closed.wait_for(|&c| c).await;
                        let _ = sender
                            .send(Message::RemoteDesktop(RemoteDesktopMessage::RemoteDesktopClientClosed(conn_id, seq)))
                            .await;
                    }
                    Err(msg) => {
                        let _ = sender
                            .send(Message::RemoteDesktop(RemoteDesktopMessage::RemoteDesktopReady(conn_id, seq, Err(msg))))
                            .await;
                    }
                }
            },
        );

        Task::stream(stream)
    }
}

/// What the user has to hear about a launch whose stored password did
/// not reach the client, `None` when it did (or there was none).
fn launched_notice(launched: &Launched) -> Option<String> {
    if let Some(e) = launched.password_handoff_error.as_deref() {
        return Some(crate::i18n::t("remote_desktop_password_handoff_failed").replace("{error}", e));
    }
    launched
        .credential_kept_for
        .as_deref()
        .map(|host| crate::i18n::t("remote_desktop_windows_credential_kept").replace("{host}", host))
}

/// The spawn leaf both launch paths share: pick the client installed
/// here, hand it the login, spawn. Blocking; runs under `spawn_blocking`.
fn resolve_and_spawn(
    kind: oryxis_core::models::remote_desktop::RemoteDesktopKind,
    host: &str,
    port: u16,
    username: Option<&str>,
    password: Option<&str>,
) -> Result<Launched, String> {
    let cmd = resolve_command(
        kind,
        std::env::consts::OS,
        host,
        port,
        username,
        password,
        &program_on_path,
    )
    .map_err(|no| {
        format!(
            "{} ({})",
            crate::i18n::t("remote_desktop_no_client"),
            no.looked_for.join(", ")
        )
    })?;
    spawn_client(cmd)
}

/// Resolve a remote-desktop gateway id to the SSH host it names. A missing
/// id, or one that names a non-existent or non-SSH host, resolves to `None`
/// (a direct connection) rather than an error, so deleting the gateway host
/// silently degrades to direct instead of breaking the desktop host. Pure
/// so the dangling-gateway fallback is unit-tested without a live client.
pub(crate) fn resolve_rd_gateway(
    gateway_id: Option<uuid::Uuid>,
    connections: &[Connection],
) -> Option<&Connection> {
    let gid = gateway_id?;
    connections.iter().find(|c| {
        c.id == gid
            && c.protocol == oryxis_core::models::connection::ConnectionProtocol::Ssh
    })
}

#[cfg(test)]
mod tests {
    use super::resolve_rd_gateway;
    use oryxis_core::models::connection::ConnectionProtocol;
    use oryxis_core::models::Connection;

    #[test]
    fn none_id_is_direct() {
        let conns = vec![Connection::new("a", "h")];
        assert!(resolve_rd_gateway(None, &conns).is_none());
    }

    #[test]
    fn resolves_an_ssh_host() {
        let gw = Connection::new("gw", "bastion");
        let id = gw.id;
        let conns = vec![gw];
        assert_eq!(resolve_rd_gateway(Some(id), &conns).map(|c| c.id), Some(id));
    }

    #[test]
    fn dangling_id_degrades_to_direct() {
        let conns = vec![Connection::new("a", "h")];
        assert!(resolve_rd_gateway(Some(uuid::Uuid::new_v4()), &conns).is_none());
    }

    #[test]
    fn non_ssh_gateway_is_rejected() {
        // A gateway that is itself Telnet/Serial/RemoteDesktop can't tunnel;
        // it must degrade to direct, not be dialled as an SSH host.
        let mut gw = Connection::new("gw", "bastion");
        gw.protocol = ConnectionProtocol::Telnet;
        let id = gw.id;
        let conns = vec![gw];
        assert!(resolve_rd_gateway(Some(id), &conns).is_none());
    }
}
