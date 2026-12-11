//! Opening a saved VNC host in a pane: the same pane, transport and
//! certificate pins as RDP (`dial.rs`), the VNC session behind them. The
//! password is the host's (stored or typed); a server that asks for one
//! when none is known gets it asked here, once, and the dial goes on.

use std::sync::Arc;

use iced::Task;
use oryxis_core::models::Connection;
use uuid::Uuid;

use crate::app::{Message, Oryxis, RemoteDesktopMessage};
use crate::state::{DesktopEnd, DesktopSessionSlot, RemoteDesktopStatus};

impl Oryxis {
    /// Dial the VNC desktop of `conn` for the pane `pane_id` (already in
    /// `Connecting`, on the generation it holds).
    pub(crate) fn dial_vnc(&mut self, pane_id: Uuid, mut conn: Connection) -> Task<Message> {
        // The login name is the HOST's own: it picks the security type (a
        // Mac's account login, VeNCrypt's Plain), so a name a folder hands
        // down for SSH must not turn a VNC password into an account login.
        let username = conn.username.clone().unwrap_or_default().trim().to_owned();
        self.apply_group_inheritance(&mut conn);
        let stored_password = self.resolve_credentials(&conn).0.filter(|p| !p.is_empty());
        let gateway = self.remote_desktop_gateway(&conn);
        let gateway_id = gateway.as_ref().map(|g| g.id);
        // A VeNCrypt certificate, pinned for this endpoint by its route.
        // A pinned certificate means this endpoint spoke TLS before: a
        // server that stops offering it is refused, not logged into in the
        // clear.
        let pinned = self
            .vaults
            .cur()
            .rdp_certificates
            .iter()
            .any(|pin| pin.pins(&conn.hostname, conn.port, gateway_id, None));
        // Every pin of this route, by endpoint: a server may redirect the
        // session (ClientRedirect), and the certificate there is that
        // endpoint's.
        let pins: Vec<oryxis_core::models::RdpCertificate> = self
            .vaults
            .cur()
            .rdp_certificates
            .iter()
            .filter(|pin| pin.gateway_id == gateway_id && pin.rd_gateway.is_none())
            .cloned()
            .collect();
        let (pin_host, pin_port) = (conn.hostname.clone(), conn.port);
        let clipboard = conn.rd_options.clipboard_enabled();
        let xvp_target = conn.rd_options.xvp_target().unwrap_or_default().to_owned();
        let shared = conn.rd_options.shared();
        let apple_profile = conn.rd_options.apple_mode();
        let view_only = conn.rd_options.view_only();
        // The machine's sound plays here (QEMU streams it) unless the host
        // says it plays there or nowhere.
        let audio = conn.rd_options.audio() == oryxis_core::models::remote_desktop::RemoteAudioMode::Here;
        let quality = match conn.rd_options.quality() {
            oryxis_core::models::remote_desktop::RemoteQuality::Auto => oryxis_vnc::Quality::Auto,
            oryxis_core::models::remote_desktop::RemoteQuality::Lossless => oryxis_vnc::Quality::Lossless,
            oryxis_core::models::remote_desktop::RemoteQuality::Low => oryxis_vnc::Quality::Low,
            oryxis_core::models::remote_desktop::RemoteQuality::Video => oryxis_vnc::Quality::Video,
        };
        tracing::info!(%pane_id, ?quality, view_only, shared, "vnc: dialling the desktop");
        let route = gateway.map(|gw| self.gateway_route(gw));
        let bridges = self.prompt_bridges();

        let Some(desktop) = self.pane_by_id_mut(pane_id).and_then(|p| p.desktop_mut()) else {
            return Task::none();
        };
        let seq = desktop.seq;
        desktop.status = RemoteDesktopStatus::Connecting;
        desktop.clipboard = clipboard;
        desktop.view_only = view_only;
        // Said again by the server on each connection that takes it.
        desktop.power = false;
        desktop.relative_pointer = false;
        desktop.shared_folder = None;
        desktop.folder_announced = false;
        let accept_once = Arc::new(desktop.accept_once.clone());
        let typed_password = Arc::clone(&desktop.typed_password);
        let surface = Arc::clone(&desktop.surface);
        let wake = Arc::clone(&desktop.wake);
        let check: oryxis_vnc::CertificateCheck = Arc::new(move |cert| {
            let (host, port) = cert.redirected_to.clone().unwrap_or((pin_host.clone(), pin_port));
            accept_once.contains(&cert.sha256)
                || pins.iter().any(|pin| pin.pins(&host, port, gateway_id, None) && pin.sha256 == cert.sha256)
        });
        let host = conn.hostname.clone();
        let port = conn.port;

        let stream = iced::stream::channel::<Message>(16, move |mut sender: iced::futures::channel::mpsc::Sender<Message>| async move {
            use iced::futures::SinkExt;
            let ended = |end| Message::RemoteDesktop(RemoteDesktopMessage::EmbeddedDesktopEnded(pane_id, seq, end));
            let (asks, _serving) = bridges.serve(sender.clone(), |m| m);
            let opener = match super::transport::Opener::dial(route, &asks, &host, port).await {
                Ok(opener) => opener,
                Err(text) => {
                    let _ = sender.send(ended(DesktopEnd::Failed(text))).await;
                    return;
                }
            };
            // The prompts this dial may still raise: the password, until
            // the session has been up once.
            let mut asks = Some(asks);
            let typed = typed_password.lock().ok().and_then(|p| p.clone());
            let mut password = match (stored_password, typed) {
                (Some(stored), _) => oryxis_vnc::Password::new(stored),
                (None, Some(typed)) => typed,
                (None, None) => oryxis_vnc::Password::default(),
            };
            loop {
                let config = oryxis_vnc::VncConfig {
                    server_name: host.clone(),
                    username: username.clone(),
                    xvp_target: xvp_target.clone(),
                    password: password.clone(),
                    shared,
                    apple_profile,
                    clipboard,
                    reconnect: oryxis_vnc::ReconnectPolicy::default(),
                    encodings: None,
                    security: None,
                    require_tls: pinned,
                    // The same decoder the RDP graphics pipeline takes.
                    openh264_library: crate::openh264::library_if_ready(),
                    quality,
                    view_only,
                    audio,
                    audio_tap: None,
                    tally: None,
                };
                let (events_tx, mut events_rx) = tokio::sync::mpsc::unbounded_channel();
                let opener = opener.clone();
                let started = oryxis_vnc::start(
                    move |target| opener.open_at(target),
                    config,
                    check.clone(),
                    Arc::clone(&surface),
                    events_tx,
                    Arc::clone(&wake),
                );
                let oryxis_vnc::VncSession { stop, input, mut finished, files } = match started {
                    Ok(session) => session,
                    Err(error) => {
                        let _ = sender.send(ended(end_of(Err(error)))).await;
                        return;
                    }
                };
                let _ = sender
                    .send(Message::RemoteDesktop(RemoteDesktopMessage::EmbeddedDesktopStarted(
                        pane_id,
                        seq,
                        DesktopSessionSlot::vnc(stop, input, files),
                    )))
                    .await;
                let end = loop {
                    tokio::select! {
                        event = events_rx.recv() => match event {
                            Some(event) => {
                                if matches!(event, oryxis_vnc::DesktopEvent::Connected { .. }) {
                                    // Up: nothing more is asked by this dial.
                                    asks = None;
                                }
                                let _ = sender
                                    .send(Message::RemoteDesktop(RemoteDesktopMessage::EmbeddedDesktopEvent(pane_id, seq, event)))
                                    .await;
                            }
                            None => break finished.await,
                        },
                        end = &mut finished => break end,
                    }
                };
                match (end, asks.take()) {
                    // The server wants a password and none was known: asked
                    // once, through the same modal the gateway's 2FA uses
                    // (the prompts end with that question).
                    (Err(oryxis_vnc::VncError::PasswordNeeded), Some(asks)) => {
                        let (answer_tx, answer_rx) = tokio::sync::oneshot::channel();
                        let query = oryxis_ssh::KbiQuery {
                            name: crate::i18n::t("remote_desktop_login_title").to_string(),
                            instructions: String::new(),
                            prompts: vec![oryxis_ssh::KbiPromptField {
                                prompt: format!("{} {host}", crate::i18n::t("remote_desktop_password_for")),
                                echo: false,
                            }],
                        };
                        let answer = match asks.kbi_ask.send((query, answer_tx)).await {
                            Ok(()) => answer_rx.await.ok().flatten(),
                            Err(_) => None,
                        };
                        match answer.and_then(|a| a.into_iter().next()).filter(|p| !p.is_empty()) {
                            Some(typed) => {
                                password = oryxis_vnc::Password::new(typed);
                                if let Ok(mut slot) = typed_password.lock() {
                                    *slot = Some(password.clone());
                                }
                            }
                            None => {
                                let _ = sender.send(ended(DesktopEnd::PasswordDeclined)).await;
                                return;
                            }
                        }
                    }
                    (end, _) => {
                        let _ = sender.send(ended(end_of(end))).await;
                        return;
                    }
                }
            }
        });

        let (dial, handle) = Task::stream(stream).map(move |m| Message::ForPane(pane_id, Box::new(m))).abortable();
        if let Some(desktop) = self.pane_by_id_mut(pane_id).and_then(|p| p.desktop_mut()) {
            desktop.dial_task = Some(handle);
        }
        dial
    }
}

/// How a VNC session ended, as the pane tells it.
fn end_of(end: Result<oryxis_vnc::SessionEnd, oryxis_vnc::VncError>) -> DesktopEnd {
    match end {
        Ok(oryxis_vnc::SessionEnd::Closed(reason)) => DesktopEnd::Closed(reason),
        Ok(oryxis_vnc::SessionEnd::Stopped) | Err(oryxis_vnc::VncError::Stopped) => DesktopEnd::Stopped,
        Err(oryxis_vnc::VncError::CertificateRefused(cert)) => DesktopEnd::CertificateRefused(cert),
        Err(error) => DesktopEnd::Failed(describe(&error)),
    }
}

/// What to say about a failed VNC dial or session, in the user's
/// language, then the detail as the library gave it.
fn describe(error: &oryxis_vnc::VncError) -> String {
    use oryxis_vnc::VncError as E;
    let t = crate::i18n::t;
    let with = |key: &str, detail: &str| {
        if detail.is_empty() { t(key).to_string() } else { format!("{}: {detail}", t(key)) }
    };
    match error {
        E::Tls(detail) => with("remote_desktop_error_tls", detail),
        E::PasswordNeeded => t("remote_desktop_no_password").to_string(),
        E::UsernameNeeded => t("remote_desktop_username_needed").to_string(),
        E::TargetNeeded => t("remote_desktop_xvp_target_needed").to_string(),
        E::AuthFailed(detail) => with("remote_desktop_error_login_refused", detail),
        E::Refused(detail) => with("remote_desktop_error_server_refused", detail),
        E::Unsupported(detail) => with("remote_desktop_error_unsupported", detail),
        // Only when the server's other types are none either (the session
        // chooses another type by itself first).
        E::NoUsableTls(detail) => with("remote_desktop_error_unsupported", detail),
        // Only when the RFB 3.8 dial after it found nothing either.
        E::AppleProfileUnavailable(detail) => with("remote_desktop_error_unsupported", detail),
        // Only when the Mac withheld it again on the dial after.
        E::ServerInitWithheld => with("remote_desktop_error_transport", &error.to_string()),
        E::TlsGone => t("remote_desktop_error_tls_gone").to_string(),
        E::Protocol(detail) => with("remote_desktop_error_protocol", detail),
        E::Transport(detail) => with("remote_desktop_error_transport", detail),
        E::Session(detail) => with("remote_desktop_error_session", detail),
        E::CertificateRefused(_) => t("remote_desktop_certificate_refused").to_string(),
        E::Stopped => t("remote_desktop_stopped").to_string(),
        E::Open(detail) => detail.clone(),
    }
}
