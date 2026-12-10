//! Opening a saved Remote Desktop host (RDP) in a pane: the login, the
//! transport (a socket, or a channel through the host's SSH gateway), the
//! certificate this device trusts for it, and the session's news and end,
//! each about the pane, on the pane's dial generation.

use std::sync::Arc;

use iced::Task;
use oryxis_core::models::Connection;
use uuid::Uuid;

use crate::app::{Message, Oryxis, RemoteDesktopMessage};
use crate::state::{DesktopEnd, DesktopSessionSlot, Pane, PaneContent, PaneOrigin, RemoteDesktopPane, RemoteDesktopStatus};

/// The desktop size asked for when nothing on screen says better.
const FALLBACK_SIZE: (u16, u16) = (1280, 800);
/// Bounds of what a server is asked for (RDP allows up to 8192; below
/// 640x480 a Windows desktop is unusable).
const MIN_SIZE: (u16, u16) = (640, 480);
const MAX_SIDE: u16 = 8192;

/// A login as the user wrote it, split for CredSSP: `DOMAIN\user` gives
/// the domain apart; `user@domain` (a UPN) and a bare name go whole.
pub(crate) fn split_login(login: &str) -> (String, Option<String>) {
    let login = login.trim();
    match login.split_once('\\') {
        Some((domain, user)) if !domain.is_empty() && !user.is_empty() => (user.to_owned(), Some(domain.to_owned())),
        _ => (login.to_owned(), None),
    }
}

/// The size to ask the server for, from the logical size the pane will
/// show it at, within what a server accepts. The width is a multiple of 4:
/// Display Control only asks for an even one, but some servers encode
/// bitmaps in 4-pixel steps and drop the connection otherwise (IronRDP's
/// own server does); at most 3 pixels of the pane go unused.
pub(crate) fn request_size(width: f32, height: f32) -> (u16, u16) {
    if !(width.is_finite() && height.is_finite()) || width < 1.0 || height < 1.0 {
        return FALLBACK_SIZE;
    }
    let clamp = |v: f32, min: u16| (v.round() as u32).clamp(u32::from(min), u32::from(MAX_SIDE)) as u16;
    let w = clamp(width, MIN_SIZE.0) & !3;
    (w, clamp(height, MIN_SIZE.1))
}

/// What the server records as this machine's name: the OS host name when
/// it reads as one, else the app's.
fn client_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .map(|n| n.trim().to_owned())
        .filter(|n| !n.is_empty() && n.len() <= 15 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or_else(|| "oryxis".to_owned())
}

impl Oryxis {
    /// The saved (or quick-connect) host a remote desktop pane opens.
    pub(crate) fn remote_desktop_conn_for(&self, origin: &PaneOrigin) -> Option<Connection> {
        match origin {
            PaneOrigin::Host(id) => self.vaults.cur().connections.iter().find(|c| c.id == *id).cloned(),
            PaneOrigin::QuickHost(id) => self.vaults.cur().quick_connects.get(id).map(|q| q.conn.clone()),
            PaneOrigin::Local(_) | PaneOrigin::Ephemeral => None,
        }
    }

    /// Open a Remote Desktop host in a tab of its own.
    pub(crate) fn start_remote_desktop_tab(
        &mut self,
        conn: Connection,
        origin: crate::state::ProgressOrigin,
    ) -> Task<Message> {
        self.card_context_menu = None;
        self.overlay = None;
        // No connect-progress card: the pane says what the dial is doing,
        // and the prompts it raises render standalone, which they only do
        // while `connecting` is clear.
        self.connecting = None;
        let pane_origin = match origin {
            crate::state::ProgressOrigin::Saved(_) => PaneOrigin::Host(conn.id),
            crate::state::ProgressOrigin::Quick(id) => PaneOrigin::QuickHost(id),
        };
        let pane = Pane::remote_desktop(conn.label.clone(), pane_origin, RemoteDesktopPane::dialing());
        let pane_id = pane.id;
        let idx = self.tabs.len();
        self.tabs.push(crate::state::TerminalTab::adopting(pane));
        self.active_tab = Some(idx);
        self.remember_terminal_tab_focus(idx);
        self.active_view = crate::state::View::Terminal;
        Task::batch([self.dial_remote_desktop(pane_id, conn), self.tab_scroll_to_active()])
    }

    /// Open a Remote Desktop host in an existing pane (a split, a
    /// restart, a reconnect): whatever the pane held ends, and it becomes
    /// that host's desktop.
    pub(crate) fn remote_desktop_in_pane(&mut self, conn: Connection, origin: PaneOrigin, pane_id: Uuid) -> Task<Message> {
        let Some(pane) = self.pane_by_id_mut(pane_id) else {
            return Task::none();
        };
        match &mut pane.content {
            PaneContent::RemoteDesktop(desktop) => {
                desktop.redial();
            }
            _ => {
                pane.close_session();
                pane.content = PaneContent::RemoteDesktop(Box::new(RemoteDesktopPane::dialing()));
            }
        }
        pane.origin = origin;
        pane.label = conn.label.clone();
        self.dial_remote_desktop(pane_id, conn)
    }

    /// Dial the desktop of `conn` for the pane `pane_id` (already in
    /// `Connecting`, on the generation it holds).
    pub(crate) fn dial_remote_desktop(&mut self, pane_id: Uuid, mut conn: Connection) -> Task<Message> {
        // The login the desktop gets: the same resolution every dial site
        // and the card use (D4).
        self.apply_group_inheritance(&mut conn);
        let stored_password = self.resolve_credentials(&conn).0.filter(|p| !p.is_empty());
        let (username, domain) = split_login(conn.username.as_deref().unwrap_or_default());
        let gateway = self.remote_desktop_gateway(&conn);
        // A Remote Desktop Gateway is reached over HTTPS from here: it
        // cannot ride an SSH channel too (the gateway client opens its
        // own connections), so the two are refused together, said.
        let rd_gateway = super::certificate::remote_desktop_rd_gateway_key(&conn);
        if rd_gateway.is_some() && gateway.is_some() {
            if let Some(desktop) = self.pane_by_id_mut(pane_id).and_then(|p| p.desktop_mut()) {
                desktop.status = RemoteDesktopStatus::Ended(crate::i18n::t("remote_desktop_rd_gateway_and_ssh").to_string());
            }
            return Task::none();
        }
        let gateway_id = gateway.as_ref().map(|g| g.id);
        let pins_for = |hostname: &str, port: u16, gateway_id: Option<Uuid>, rd_gateway: Option<&str>| -> Vec<String> {
            self.vaults
                .cur()
                .rdp_certificates
                .iter()
                .filter(|pin| pin.pins(hostname, port, gateway_id, rd_gateway))
                .map(|pin| pin.sha256.clone())
                .collect()
        };
        let pins = pins_for(&conn.hostname, conn.port, gateway_id, rd_gateway.as_deref());
        // The gateway's own certificate, pinned as its own endpoint.
        let rd_gateway_pins: Vec<String> = rd_gateway
            .as_deref()
            .and_then(oryxis_core::models::rdp_certificate::rd_gateway_host_port)
            .map(|(host, port)| pins_for(&host, port, None, None))
            .unwrap_or_default();
        // The gateway's login: a saved identity, or the host's own.
        let rd_gateway_login = match conn.rd_options.rd_gateway_identity {
            Some(identity_id) if rd_gateway.is_some() => {
                let identity = self.vaults.cur().identities.iter().find(|i| i.id == identity_id);
                match identity {
                    Some(identity) => {
                        let password = self
                            .vaults
                            .cur()
                            .store
                            .as_ref()
                            .and_then(|v| v.get_identity_password(&identity_id).ok().flatten())
                            .filter(|p| !p.is_empty());
                        Some((identity.username.clone().unwrap_or_default(), password))
                    }
                    None => {
                        // A dangling id is the host's login, never an error
                        // (the proxy identity's rule).
                        tracing::warn!(%identity_id, "rdp: the RD Gateway's identity is gone; using the host's login");
                        None
                    }
                }
            }
            _ => None,
        };
        let (kerberos, entra_app) = match conn.rd_options.login_mode() {
            oryxis_core::models::remote_desktop::RemoteLoginMode::Ntlm => (None, None),
            oryxis_core::models::remote_desktop::RemoteLoginMode::Kerberos => (
                Some(match conn.rd_options.kdc_url() {
                    Some(url) => oryxis_rdp::Kerberos::Kdc(url),
                    None => oryxis_rdp::Kerberos::FindKdc,
                }),
                None,
            ),
            oryxis_core::models::remote_desktop::RemoteLoginMode::Entra => (None, Some(self.rdp_entra_app())),
        };
        let (width, height) = self.remote_desktop_request_size(pane_id);
        let scale_percent = crate::widgets::remote_desktop_scale_percent(self.cur_scale_factor());
        let clipboard = conn.rd_options.clipboard_enabled();
        // The folder THIS device shares with the host (device registry,
        // never a host field).
        let shared_folder = self.rdp_folder_of(conn.id).map(|path| oryxis_rdp::SharedFolder {
            name: crate::rdp_folders::folder_label(&path),
            path,
        });
        let audio = match conn.rd_options.audio() {
            oryxis_core::models::remote_desktop::RemoteAudioMode::Here => oryxis_rdp::RemoteAudio::Here,
            oryxis_core::models::remote_desktop::RemoteAudioMode::OnServer => oryxis_rdp::RemoteAudio::OnServer,
            oryxis_core::models::remote_desktop::RemoteAudioMode::Off => oryxis_rdp::RemoteAudio::Off,
        };
        // What the owner's QA on a scaled display needs to read back.
        tracing::info!(%pane_id, width, height, scale_percent, "rdp: dialling the desktop");
        let route = gateway.map(|gw| self.gateway_route(gw));
        let bridges = self.prompt_bridges();

        let Some(desktop) = self.pane_by_id_mut(pane_id).and_then(|p| p.desktop_mut()) else {
            return Task::none();
        };
        let seq = desktop.seq;
        desktop.status = RemoteDesktopStatus::Connecting;
        desktop.clipboard = clipboard;
        desktop.shared_folder = shared_folder.as_ref().map(|f| f.name.clone());
        desktop.folder_announced = false;
        let accept_once = Arc::new(desktop.accept_once.clone());
        let typed_password = Arc::clone(&desktop.typed_password);
        let typed_gateway_password = Arc::clone(&desktop.typed_gateway_password);
        let entra_login = Arc::clone(&desktop.entra_login);
        let surface = Arc::clone(&desktop.surface);
        let wake = Arc::clone(&desktop.wake);

        // The handshake asks synchronously, so it answers from what is
        // known now: the pins for this endpoint by this route, and a
        // certificate the user let through for this dial only.
        let check: oryxis_rdp::CertificateCheck = {
            let accept_once = Arc::clone(&accept_once);
            Arc::new(move |cert| pins.contains(&cert.sha256) || accept_once.contains(&cert.sha256))
        };
        let rd_gateway_check: oryxis_rdp::CertificateCheck =
            Arc::new(move |cert| rd_gateway_pins.contains(&cert.sha256) || accept_once.contains(&cert.sha256));
        let host = conn.hostname.clone();
        let port = conn.port;
        let prompt = format!(
            "{} {}@{}",
            crate::i18n::t("remote_desktop_password_for"),
            if username.is_empty() { "?" } else { username.as_str() },
            host
        );
        let base = oryxis_rdp::RdpConfig {
            server_name: host.clone(),
            username,
            password: oryxis_rdp::Password::default(),
            domain,
            desktop_width: width,
            desktop_height: height,
            client_name: client_name(),
            keyboard_layout: crate::remote_desktop_keys::local_keyboard_layout(),
            scale_percent,
            display_control: true,
            reconnect: oryxis_rdp::ReconnectPolicy::default(),
            clipboard,
            audio,
            shared_folder,
            graphics_pipeline: true,
            openh264_library: crate::openh264::library_if_ready(),
            rd_gateway: None,
            kerberos,
            kdc_tunnel: None,
            entra: None,
        };

        let stream = iced::stream::channel::<Message>(16, move |mut sender: iced::futures::channel::mpsc::Sender<Message>| async move {
            use iced::futures::SinkExt;
            let ended = |end| Message::RemoteDesktop(RemoteDesktopMessage::EmbeddedDesktopEnded(pane_id, seq, end));
            let (asks, _serving) = bridges.serve(sender.clone(), |m| m);

            // Microsoft Entra ID: the person signs in in the browser (once
            // per dial: the redial after a certificate question keeps it).
            let entra = match entra_app {
                None => None,
                Some(app) => {
                    let kept = entra_login.lock().ok().and_then(|l| l.clone()).filter(|l| !l.is_expired());
                    match kept {
                        Some(login) => Some(login),
                        None => {
                            let page = oryxis_rdp::SignInPage {
                                done: crate::i18n::t("remote_desktop_entra_page_done").to_string(),
                                failed: crate::i18n::t("remote_desktop_entra_page_failed").to_string(),
                            };
                            let sign_in = match oryxis_rdp::EntraSignIn::begin(&app, &host, page).await {
                                Ok(sign_in) => sign_in,
                                Err(error) => {
                                    let _ = sender.send(ended(DesktopEnd::Failed(describe(&error)))).await;
                                    return;
                                }
                            };
                            let _ = sender
                                .send(Message::RemoteDesktop(RemoteDesktopMessage::EmbeddedDesktopSigningIn(
                                    pane_id,
                                    seq,
                                    sign_in.url().to_owned(),
                                )))
                                .await;
                            let login = match sign_in.finish().await {
                                Ok(login) => Arc::new(login),
                                Err(error) => {
                                    let _ = sender.send(ended(DesktopEnd::Failed(describe(&error)))).await;
                                    return;
                                }
                            };
                            if let Ok(mut slot) = entra_login.lock() {
                                *slot = Some(Arc::clone(&login));
                            }
                            let _ = sender
                                .send(Message::RemoteDesktop(RemoteDesktopMessage::EmbeddedDesktopSignedIn(pane_id, seq)))
                                .await;
                            Some(login)
                        }
                    }
                }
            };
            // The password: stored, or typed earlier for this pane, or
            // asked now through the same modal the gateway's 2FA uses.
            // An Entra login sends none; it is still asked when an RD
            // Gateway takes the host's login.
            let needs_password = entra.is_none() || (rd_gateway.is_some() && rd_gateway_login.is_none());
            let typed = typed_password.lock().ok().and_then(|p| p.clone());
            let password = match (stored_password, typed) {
                _ if !needs_password => oryxis_rdp::Password::default(),
                (Some(stored), _) => oryxis_rdp::Password::new(stored),
                (None, Some(typed)) => typed,
                (None, None) => {
                    let (answer_tx, answer_rx) = tokio::sync::oneshot::channel();
                    let query = oryxis_ssh::KbiQuery {
                        name: crate::i18n::t("remote_desktop_login_title").to_string(),
                        instructions: String::new(),
                        prompts: vec![oryxis_ssh::KbiPromptField { prompt, echo: false }],
                    };
                    let answer = match asks.kbi_ask.send((query, answer_tx)).await {
                        Ok(()) => answer_rx.await.ok().flatten(),
                        Err(_) => None,
                    };
                    match answer.and_then(|a| a.into_iter().next()).filter(|p| !p.is_empty()) {
                        Some(typed) => {
                            let typed = oryxis_rdp::Password::new(typed);
                            if let Ok(mut slot) = typed_password.lock() {
                                *slot = Some(typed.clone());
                            }
                            typed
                        }
                        None => {
                            let _ = sender.send(ended(DesktopEnd::PasswordDeclined)).await;
                            return;
                        }
                    }
                }
            };
            // The RD Gateway's login: its identity's (asked when it keeps
            // no password), or the host's, the same password.
            let rd_gateway = match rd_gateway {
                None => None,
                Some(endpoint) => {
                    let (gw_username, gw_domain, gw_password) = match rd_gateway_login {
                        None => (base.username.clone(), base.domain.clone(), password.clone()),
                        Some((login, stored)) => {
                            let (gw_username, gw_domain) = split_login(&login);
                            let typed = typed_gateway_password.lock().ok().and_then(|p| p.clone());
                            let gw_password = match (stored, typed) {
                                (Some(stored), _) => oryxis_rdp::Password::new(stored),
                                (None, Some(typed)) => typed,
                                (None, None) => {
                                    let (answer_tx, answer_rx) = tokio::sync::oneshot::channel();
                                    let query = oryxis_ssh::KbiQuery {
                                        name: crate::i18n::t("remote_desktop_rd_gateway_login_title").to_string(),
                                        instructions: String::new(),
                                        prompts: vec![oryxis_ssh::KbiPromptField {
                                            prompt: format!(
                                                "{} {}@{}",
                                                crate::i18n::t("remote_desktop_password_for"),
                                                if gw_username.is_empty() { "?" } else { gw_username.as_str() },
                                                endpoint
                                            ),
                                            echo: false,
                                        }],
                                    };
                                    let answer = match asks.kbi_ask.send((query, answer_tx)).await {
                                        Ok(()) => answer_rx.await.ok().flatten(),
                                        Err(_) => None,
                                    };
                                    match answer.and_then(|a| a.into_iter().next()).filter(|p| !p.is_empty()) {
                                        Some(typed) => {
                                            let typed = oryxis_rdp::Password::new(typed);
                                            if let Ok(mut slot) = typed_gateway_password.lock() {
                                                *slot = Some(typed.clone());
                                            }
                                            typed
                                        }
                                        None => {
                                            let _ = sender.send(ended(DesktopEnd::PasswordDeclined)).await;
                                            return;
                                        }
                                    }
                                }
                            };
                            (gw_username, gw_domain, gw_password)
                        }
                    };
                    Some(oryxis_rdp::RdGateway {
                        endpoint,
                        username: gw_username,
                        password: gw_password,
                        domain: gw_domain,
                        server_port: port,
                        check: rd_gateway_check,
                    })
                }
            };
            let mut config = oryxis_rdp::RdpConfig { password, rd_gateway, entra, ..base };
            let (events_tx, mut events_rx) = tokio::sync::mpsc::unbounded_channel();

            let started = match route {
                Some(route) => {
                    // The user's dial of the gateway, with its prompts; the
                    // connection it makes carries the session's channel,
                    // and its reconnects' while it lives.
                    let engine = route.engine(&asks);
                    let opened = async {
                        let connection = engine
                            .connect_forward_conn(
                                &route.gw,
                                route.password.as_deref(),
                                route.key_material(),
                                route.resolver.as_ref(),
                            )
                            .await?;
                        let tunnel = connection.open_tunnel(&host, port).await?;
                        Ok::<_, oryxis_ssh::SshError>((connection, tunnel))
                    }
                    .await;
                    let (connection, tunnel) = match opened {
                        Ok(opened) => opened,
                        Err(error) => {
                            let text = format!("{}: {error}", crate::i18n::t("remote_desktop_tunnel_failed"));
                            let _ = sender.send(ended(DesktopEnd::Failed(text))).await;
                            return;
                        }
                    };
                    let reopen = super::gateway::GatewayReopen::new(route, connection, host.clone(), port);
                    // Kerberos asks the domain's KDC, which sits on the
                    // desktop's network: over a channel of the same SSH
                    // connection.
                    if config.kerberos.is_some() {
                        let reopen = reopen.clone();
                        config.kdc_tunnel = Some(oryxis_rdp::KdcTunnel(Arc::new(move |kdc_host: String, kdc_port: u16| {
                            let reopen = reopen.clone();
                            Box::pin(async move {
                                let stream = reopen.open_to(kdc_host, kdc_port).await?;
                                Ok(Box::new(stream) as Box<dyn oryxis_rdp::RdpStream>)
                            })
                        })));
                    }
                    let mut first = Some(tunnel);
                    // Through a tunnel the server sees no address of ours.
                    let unspecified = std::net::SocketAddr::from(([0, 0, 0, 0], 0));
                    oryxis_rdp::start(
                        move || {
                            let first = first.take();
                            let reopen = reopen.clone();
                            async move {
                                let tunnel = match first {
                                    Some(tunnel) => tunnel,
                                    None => reopen.open().await?,
                                };
                                Ok((tunnel, unspecified))
                            }
                        },
                        config,
                        check,
                        surface,
                        events_tx,
                        wake,
                    )
                }
                // The socket is made on the session's own runtime: a tokio
                // socket belongs to the reactor that made it.
                None => oryxis_rdp::start(
                    move || {
                        let host = host.clone();
                        async move {
                            let stream = tokio::net::TcpStream::connect((host.as_str(), port)).await?;
                            let local = stream.local_addr()?;
                            Ok((stream, local))
                        }
                    },
                    config,
                    check,
                    surface,
                    events_tx,
                    wake,
                ),
            };
            // The dial asks nothing more: the prompt bridges end.
            drop(asks);
            let session = match started {
                Ok(session) => session,
                Err(error) => {
                    let _ = sender.send(ended(DesktopEnd::Failed(describe(&error)))).await;
                    return;
                }
            };
            let oryxis_rdp::RdpSession { stop, input, mut finished } = session;
            let _ = sender
                .send(Message::RemoteDesktop(RemoteDesktopMessage::EmbeddedDesktopStarted(
                    pane_id,
                    seq,
                    DesktopSessionSlot::new(stop, input),
                )))
                .await;
            loop {
                tokio::select! {
                    event = events_rx.recv() => match event {
                        Some(event) => {
                            let _ = sender
                                .send(Message::RemoteDesktop(RemoteDesktopMessage::EmbeddedDesktopEvent(pane_id, seq, event)))
                                .await;
                        }
                        None => break,
                    },
                    end = &mut finished => {
                        let _ = sender.send(ended(end_of(end))).await;
                        return;
                    }
                }
            }
            let end = finished.await;
            let _ = sender.send(ended(end_of(end))).await;
        });

        // Every message of this dial is about the pane: it runs in the
        // window that shows the pane's tab, prompts included.
        let (dial, handle) = Task::stream(stream).map(move |m| Message::ForPane(pane_id, Box::new(m))).abortable();
        if let Some(desktop) = self.pane_by_id_mut(pane_id).and_then(|p| p.desktop_mut()) {
            desktop.dial_task = Some(handle);
        }
        dial
    }

    /// The Entra app a desktop signs in as: Oryxis's own unless Settings >
    /// Advanced names another (and its tenant).
    pub(crate) fn rdp_entra_app(&self) -> oryxis_rdp::EntraApp {
        let prefs = &self.vaults.cur().prefs;
        let client_id = prefs.rdp_entra_client_id.trim();
        oryxis_rdp::EntraApp {
            client_id: if client_id.is_empty() { oryxis_rdp::ORYXIS_ENTRA_CLIENT_ID.to_owned() } else { client_id.to_owned() },
            tenant: Some(prefs.rdp_entra_tenant.trim().to_owned()).filter(|t| !t.is_empty()),
        }
    }

    /// The size to ask for, in physical pixels at the window's scale: the
    /// pane's own last drawn size, else the focused pane's of the tab in
    /// front (where the new tab will be), else a fixed one.
    fn remote_desktop_request_size(&self, pane_id: Uuid) -> (u16, u16) {
        let drawn = |pane: &Pane| {
            let bounds = pane.bounds.get();
            (bounds.width >= 1.0 && bounds.height >= 1.0).then_some((bounds.width, bounds.height))
        };
        let size = self
            .pane_by_id(pane_id)
            .and_then(drawn)
            .or_else(|| {
                self.cur_active_tab()
                    .and_then(|idx| self.tabs.get(idx))
                    .and_then(|tab| drawn(tab.active()))
            });
        let density = self.cur_scale_factor();
        match size {
            Some((w, h)) => request_size(w * density, h * density),
            None => FALLBACK_SIZE,
        }
    }
}

/// How a session ended, as the pane tells it.
pub(crate) fn end_of(end: Result<oryxis_rdp::SessionEnd, oryxis_rdp::RdpError>) -> DesktopEnd {
    match end {
        Ok(oryxis_rdp::SessionEnd::Closed(reason)) => DesktopEnd::Closed(reason),
        Ok(oryxis_rdp::SessionEnd::Stopped) | Err(oryxis_rdp::RdpError::Stopped) => DesktopEnd::Stopped,
        Err(oryxis_rdp::RdpError::CertificateRefused(cert)) => DesktopEnd::CertificateRefused(cert),
        Err(oryxis_rdp::RdpError::GatewayCertificateRefused(cert)) => DesktopEnd::GatewayCertificateRefused(cert),
        Err(error) => DesktopEnd::Failed(describe(&error)),
    }
}

/// What to say about a failed dial or session: what kind of failure, in
/// the user's language, then the detail as the library gave it.
pub(crate) fn describe(error: &oryxis_rdp::RdpError) -> String {
    use oryxis_rdp::RdpError as E;
    let t = crate::i18n::t;
    match error {
        E::Tls(detail) => format!("{}: {detail}", t("remote_desktop_error_tls")),
        // NLA refusing the login lands here too, so the line names it.
        E::Connect(detail) => format!("{}: {detail}", t("remote_desktop_error_connect")),
        E::Redirected => t("remote_desktop_error_redirected").to_string(),
        E::Transport(detail) => format!("{}: {detail}", t("remote_desktop_error_transport")),
        E::Session(detail) => format!("{}: {detail}", t("remote_desktop_error_session")),
        E::CertificateRefused(_) | E::GatewayCertificateRefused(_) => t("remote_desktop_certificate_refused").to_string(),
        // The RD Gateway refused (its login above all) or answered what
        // this client does not take.
        E::Gateway(detail) => format!("{}: {detail}", t("remote_desktop_error_rd_gateway")),
        E::Stopped => t("remote_desktop_stopped").to_string(),
        // Already said in the user's language by whoever opened it.
        E::Open(detail) => detail.clone(),
        // The browser sign-in failed or Entra refused (an AADSTS code,
        // e.g. the tenant's consent missing).
        E::Entra(detail) => format!("{}: {detail}", t("remote_desktop_error_entra")),
        E::EntraExpired => t("remote_desktop_entra_expired").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_domain_login_is_split_and_a_upn_goes_whole() {
        assert_eq!(split_login("CORP\\ana"), ("ana".into(), Some("CORP".into())));
        assert_eq!(split_login("ana@corp.example"), ("ana@corp.example".into(), None));
        assert_eq!(split_login("  ana "), ("ana".into(), None));
        // A stray separator is not a domain.
        assert_eq!(split_login("\\ana"), ("\\ana".into(), None));
        assert_eq!(split_login("CORP\\"), ("CORP\\".into(), None));
    }

    #[test]
    fn the_requested_size_is_in_four_pixel_steps_and_within_what_servers_take() {
        assert_eq!(request_size(1023.4, 700.0), (1020, 700));
        assert_eq!(request_size(1198.0, 683.0), (1196, 683));
        assert_eq!(request_size(100.0, 100.0), (640, 480));
        assert_eq!(request_size(20000.0, 20000.0), (8192, 8192));
        assert_eq!(request_size(0.0, 0.0), FALLBACK_SIZE);
        assert_eq!(request_size(f32::NAN, 600.0), FALLBACK_SIZE);
    }
}
