//! Telnet connect paths (full tab + split pane), the transport twin of
//! the SSH flows in `dispatch_ssh.rs`. Deliberately thin: no host keys,
//! no keyboard-interactive, no jump chains, no port forwards, Telnet
//! is a raw TCP dial plus option negotiation, and the engine crate
//! (`oryxis-telnet`) owns all of that. Both paths reuse the SSH
//! lifecycle messages (`SshConnected` / `PtyOutput` / `SshError` /
//! `SshDisconnected` / `PaneConnectError`), so everything downstream
//! (recording, reconnect, history, the tab strip) rides unchanged.

use iced::Task;
use iced::futures::SinkExt;

use std::sync::{Arc, Mutex};
use uuid::Uuid;

use oryxis_telnet::{TelnetConfig, TelnetMode, TelnetSession};
use oryxis_terminal::widget::TerminalState;

use crate::app::{TerminalMessage, SshMessage, DEFAULT_TERM_COLS, DEFAULT_TERM_ROWS, Message, Oryxis};
use crate::state::{ConnectionProgress, ConnectionStep, TerminalTab, TerminalTransport};

impl Oryxis {
    /// Build the engine config for one Telnet dial: credentials resolved
    /// with the same identity-over-inline precedence as SSH (a synced
    /// host may carry an identity even though the reduced editor hides
    /// it), quick-connect secrets overlaid for ad-hoc hosts.
    ///
    /// The folder's defaults are collapsed onto the dial copy first
    /// (`apply_group_inheritance`, the one collapse every dial site
    /// runs), so a Telnet host that names no user answers the login
    /// prompt as its folder says, which is also what its card shows
    /// (`effective_login`). It lives HERE, in the one function both
    /// Telnet dial sites call, so neither can be written without it.
    fn telnet_config(
        &self,
        conn: &mut oryxis_core::models::Connection,
        quick_id: Option<Uuid>,
    ) -> TelnetConfig {
        self.apply_group_inheritance(conn);
        let (username, mut password) = if let Some(iid) = conn.identity_id {
            let identity = self.vaults.cur().identities.iter().find(|i| i.id == iid);
            (
                conn.username
                    .clone()
                    .or_else(|| identity.and_then(|i| i.username.clone())),
                self.vaults.cur().store
                    .as_ref()
                    .and_then(|v| v.get_identity_password(&iid).ok().flatten()),
            )
        } else {
            (
                conn.username.clone(),
                self.vaults.cur().store
                    .as_ref()
                    .and_then(|v| v.get_connection_password(&conn.id).ok().flatten()),
            )
        };
        if let Some(id) = quick_id {
            // TOTP has no Telnet counterpart; scratch var keeps the
            // shared overlay signature.
            let mut unused_totp = None;
            self.apply_quick_entry_secrets(id, conn, &mut password, &mut unused_totp);
        }
        // Raw is a bare socket: no options, no NVT rules, and no
        // credentials of its own (the editor hides those fields, and
        // the engine drops any that arrive anyway, so a host converted
        // from Telnet cannot type an old password at a device).
        let raw = conn.protocol == oryxis_core::models::connection::ConnectionProtocol::Raw;
        let tls = conn
            .telnet
            .filter(|_| !raw)
            .filter(|t| t.tls)
            .map(|t| oryxis_telnet::TelnetTls { insecure: t.tls_insecure });
        TelnetConfig {
            host: conn.hostname.clone(),
            port: conn.port,
            username: username.filter(|u| !u.trim().is_empty()),
            password: password.filter(|p| !p.is_empty()),
            term: conn
                .terminal_type
                .clone()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| "xterm-256color".to_string()),
            encoding: conn.encoding.clone(),
            address_family: conn.address_family,
            mode: if raw { TelnetMode::Raw } else { TelnetMode::Nvt },
            tls,
            ..TelnetConfig::default()
        }
    }

    /// How a dial over this transport is named in the progress panel and
    /// the connection log. One helper so the tab path and the pane path
    /// cannot describe the same session differently.
    fn telnet_dial_name(conn: &oryxis_core::models::Connection) -> &'static str {
        use oryxis_core::models::connection::ConnectionProtocol;
        match (conn.protocol, conn.telnet.map(|t| t.tls).unwrap_or(false)) {
            (ConnectionProtocol::Raw, _) => "Raw",
            (_, true) => "Telnet (TLS)",
            (_, false) => "Telnet",
        }
    }

    /// Open a new tab connected to a Telnet host. The counterpart of
    /// `start_ssh_tab`, reached from the same entry points whenever
    /// `conn.protocol == Telnet`.
    pub(crate) fn start_telnet_tab(
        &mut self,
        mut conn: oryxis_core::models::Connection,
        origin: crate::state::ProgressOrigin,
    ) -> Task<Message> {
        let quick_id = match origin {
            crate::state::ProgressOrigin::Quick(id) => Some(id),
            crate::state::ProgressOrigin::Saved(_) => None,
        };
        let config = self.telnet_config(&mut conn, quick_id);

        let Ok(mut state) =
            TerminalState::new_no_pty(DEFAULT_TERM_COLS as u16, DEFAULT_TERM_ROWS as u16)
        else {
            tracing::error!("Failed to create terminal state for Telnet tab");
            return Task::none();
        };
        state.palette = self.resolve_terminal_palette_for_connection(&conn);
        let label = conn.label.clone();
        let dial_name = Self::telnet_dial_name(&conn);
        let hostname = format!("{dial_name} {}:{}", conn.hostname, conn.port);
        let terminal = Arc::new(Mutex::new(state));
        let tab_idx = self.tabs.len();

        // Session recording rides the shared PtyOutput path, so a Telnet
        // session records exactly like an SSH one.
        let session_log_id = if self.should_record_session(Some(&conn)) {
            let ov = self.vaults.cur_mut();
            ov.store.as_ref().map(|vault| {
                let log_id = Uuid::new_v4();
                if let Err(e) = vault.create_session_log(&log_id, &conn.id, &conn.label) {
                    tracing::warn!("session log create failed: {e}");
                }
                ov.session_logs_total += 1;
                log_id
            })
        } else {
            None
        };

        let mut new_tab = TerminalTab::new_single(label.clone(), Arc::clone(&terminal));
        if let Some(term) = new_tab.active_term_mut() {
            term.session_log_id = session_log_id;
        }
        new_tab.active_mut().origin = match origin {
            crate::state::ProgressOrigin::Saved(_) => crate::state::PaneOrigin::Host(conn.id),
            crate::state::ProgressOrigin::Quick(id) => crate::state::PaneOrigin::QuickHost(id),
        };
        // C5: Telnet hosts get the same per-host quirks as SSH (this is
        // exactly their audience: appliances / serial consoles).
        let resolved_quirks = self.resolve_quirks(&conn);
        if let Some(term) = new_tab.active_term_mut() {
            term.quirks = resolved_quirks;
        }
        if let Some(term_pane) = new_tab.active_term()
            && let Ok(term) = term_pane.terminal.lock()
        {
            let (w, r) = resolved_quirks.osc52.map(|o| o.overrides()).unwrap_or((None, None));
            term.set_osc52_override(w, r);
        }
        if let crate::state::ProgressOrigin::Quick(id) = origin
            && let Some(entry) = self.vaults.cur().quick_connects.get(&id)
            && let Some(term) = new_tab.active_term_mut()
        {
            term.relaunch = Some(Box::new(Message::Ssh(SshMessage::QuickConnect(Box::new(entry.clone())))));
        }
        let pane_id = new_tab.active().id;
        self.tabs.push(new_tab);

        self.connecting = Some(ConnectionProgress {
            label: label.clone(),
            hostname: hostname.clone(),
            step: ConnectionStep::Starting,
            logs: vec![(
                ConnectionStep::Starting,
                format!(
                    "Starting a new {dial_name} connection to \"{}\" port {}",
                    conn.hostname, conn.port
                ),
            )],
            failed: false,
            origin,
            tab_idx,
            pane_id,
            banner: None,
            proxy_output: Vec::new(),
            dial_task: None,
        });
        self.active_tab = Some(tab_idx);
        self.remember_terminal_tab_focus(tab_idx);

        let conn_host = conn.hostname.clone();
        let conn_port = conn.port;
        let stream = iced::stream::channel::<Message>(
            128,
            move |mut sender: iced::futures::channel::mpsc::Sender<Message>| async move {
                match TelnetSession::connect(config).await {
                    Ok((session, mut rx)) => {
                        let transport = TerminalTransport::Telnet(Arc::new(session));
                        let _ = sender.send(Message::Ssh(SshMessage::SshConnected(pane_id, transport))).await;
                        while let Some(data) = rx.recv().await {
                            if sender.send(Message::Terminal(TerminalMessage::PtyOutput(pane_id, data))).await.is_err() {
                                break;
                            }
                        }
                        let _ = sender.send(Message::Ssh(SshMessage::SshDisconnected(pane_id))).await;
                    }
                    Err(e) => {
                        let _ = sender
                            .send(Message::Ssh(SshMessage::SshError(
                                pane_id,
                                format!(
                                    "Connection to {}:{} failed: {}",
                                    conn_host, conn_port, e
                                ),
                            )))
                            .await;
                    }
                }
            },
        );

        // The stream is about `pane_id`: it runs in the window that shows
        // the pane's tab when it arrives (`Message::ForPane`).
        Task::batch(vec![
            self.tab_scroll_to_active(),
            Task::stream(stream).map(move |m| Message::ForPane(pane_id, Box::new(m))),
        ])
    }

    /// Connect a Telnet host into an existing split pane (or an in-place
    /// reconnect). The counterpart of `spawn_ssh_for_pane_conn`, reached
    /// from the same wrappers whenever `conn.protocol == Telnet`.
    pub(crate) fn spawn_telnet_for_pane_conn(
        &mut self,
        mut conn: oryxis_core::models::Connection,
        quick_id: Option<Uuid>,
        tab_idx: usize,
        pane_id: Uuid,
    ) -> Task<Message> {
        let config = self.telnet_config(&mut conn, quick_id);

        let session_log_id = if self.should_record_session(Some(&conn)) {
            self.vaults.cur().store.as_ref().map(|v| {
                let id = Uuid::new_v4();
                if let Err(e) = v.create_session_log(&id, &conn.id, &conn.label) {
                    tracing::warn!("session log create failed: {e}");
                }
                id
            })
        } else {
            None
        };
        if session_log_id.is_some() {
            self.vaults.cur_mut().session_logs_total += 1;
        }
        if let Some(log_id) = session_log_id
            && let Some(pane) = self.tabs[tab_idx].term_by_id_mut(pane_id)
        {
            pane.start_session_log(log_id);
        }

        let stream = iced::stream::channel::<Message>(
            128,
            move |mut sender: iced::futures::channel::mpsc::Sender<Message>| async move {
                match TelnetSession::connect(config).await {
                    Ok((session, mut rx)) => {
                        let transport = TerminalTransport::Telnet(Arc::new(session));
                        let _ = sender.send(Message::Ssh(SshMessage::SshConnected(pane_id, transport))).await;
                        while let Some(data) = rx.recv().await {
                            if sender.send(Message::Terminal(TerminalMessage::PtyOutput(pane_id, data))).await.is_err() {
                                break;
                            }
                        }
                        let _ = sender.send(Message::Ssh(SshMessage::SshDisconnected(pane_id))).await;
                    }
                    Err(e) => {
                        let _ = sender
                            .send(Message::Ssh(SshMessage::PaneConnectError(pane_id, e.to_string())))
                            .await;
                    }
                }
            },
        );

        Task::stream(stream).map(move |m| Message::ForPane(pane_id, Box::new(m)))
    }
}
