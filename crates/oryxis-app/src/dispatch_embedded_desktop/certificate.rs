//! A remote desktop pane's session coming up and ending, and the question
//! a dial stops on when the server's certificate is not one this device
//! trusts for it (`Modal::RdpCertificate`): refuse, let it through once,
//! or pin it for the endpoint by its route, as SSH host keys are.

use iced::border::Radius;
use iced::widget::{button, column, container, text, Space};
use iced::{Background, Border, Element, Length, Padding, Task};
use iced::Widget as _;
use uuid::Uuid;

use crate::app::{Message, Oryxis, RemoteDesktopMessage};
use crate::i18n::t;
use crate::state::{DesktopEnd, DesktopSessionSlot, RdpCertificateQuestion, RemoteDesktopStatus};
use crate::theme::OryxisColors;
use crate::widgets::dir_row;

impl Oryxis {
    /// The pane's session is up: it takes the session's stop and input.
    /// For a pane that moved on (another generation, or gone), the slot
    /// drops untaken and the stop with it ends the session.
    pub(crate) fn embedded_desktop_started(&mut self, pane_id: Uuid, seq: u64, slot: DesktopSessionSlot) {
        let Some(desktop) = self.pane_by_id_mut(pane_id).and_then(|p| p.desktop_mut()) else {
            return;
        };
        if desktop.seq != seq {
            return;
        }
        if let Some((stop, input)) = slot.take() {
            desktop.attach(stop, input);
            // `pane pixel` reads the last desktop that came up.
            #[cfg(feature = "harness")]
            crate::harness::remember_rdp_test_surface(std::sync::Arc::clone(&desktop.surface));
        }
    }

    /// The dial waits on the browser's Entra sign-in: the pane says so,
    /// and the browser goes to the page. A closed browser tab is cured by
    /// the pane's Restart (a new sign-in), so the pane needs no control
    /// of its own.
    pub(crate) fn embedded_desktop_signing_in(&mut self, pane_id: Uuid, seq: u64, url: String) -> Task<Message> {
        let Some(desktop) = self.pane_by_id_mut(pane_id).and_then(|p| p.desktop_mut()) else {
            return Task::none();
        };
        if desktop.seq != seq {
            return Task::none();
        }
        desktop.status = RemoteDesktopStatus::SigningIn;
        Task::done(Message::OpenUrl(url))
    }

    /// The Entra sign-in finished: the pane is dialling again.
    pub(crate) fn embedded_desktop_signed_in(&mut self, pane_id: Uuid, seq: u64) {
        if let Some(desktop) = self.pane_by_id_mut(pane_id).and_then(|p| p.desktop_mut())
            && desktop.seq == seq
            && desktop.status == RemoteDesktopStatus::SigningIn
        {
            desktop.status = RemoteDesktopStatus::Connecting;
        }
    }

    /// A dial or session of the pane ended. The certificate question is
    /// asked here; anything else is what the pane says.
    pub(crate) fn embedded_desktop_ended(&mut self, pane_id: Uuid, seq: u64, end: DesktopEnd) -> Task<Message> {
        let Some(pane) = self.pane_by_id(pane_id) else {
            return Task::none();
        };
        let origin = pane.origin.clone();
        let Some(desktop) = pane.desktop() else {
            return Task::none();
        };
        if desktop.seq != seq {
            return Task::none();
        }
        let question = match &end {
            DesktopEnd::CertificateRefused(cert) => self.remote_desktop_conn_for(&origin).map(|conn| {
                // The desktop's own certificate, pinned by its route.
                let rd_gateway = remote_desktop_rd_gateway_key(&conn);
                let gateway_id = if rd_gateway.is_some() { None } else { self.remote_desktop_gateway(&conn).map(|g| g.id) };
                let entra = conn.rd_kind == oryxis_core::models::remote_desktop::RemoteDesktopKind::Rdp
                    && conn.rd_options.login_mode() == oryxis_core::models::remote_desktop::RemoteLoginMode::Entra;
                // A VNC server's redirect target: that endpoint's, by the
                // same route.
                let (hostname, port) = cert.redirected_to.clone().unwrap_or((conn.hostname, conn.port));
                (hostname, port, gateway_id, rd_gateway, false, entra, cert.sha256.clone())
            }),
            DesktopEnd::GatewayCertificateRefused(cert) => self
                .remote_desktop_conn_for(&origin)
                .and_then(|conn| remote_desktop_rd_gateway_key(&conn))
                .and_then(|key| oryxis_core::models::rdp_certificate::rd_gateway_host_port(&key))
                // The gateway's own certificate: a direct endpoint.
                .map(|(host, port)| (host, port, None, None, true, false, cert.sha256.clone())),
            _ => None,
        };
        if let Some((hostname, port, gateway_id, rd_gateway, of_rd_gateway, entra, sha256)) = question {
            let pinned = self
                .vaults
                .cur()
                .rdp_certificates
                .iter()
                .find(|pin| pin.pins(&hostname, port, gateway_id, rd_gateway.as_deref()))
                .map(|pin| pin.sha256.clone())
                .filter(|pinned| *pinned != sha256);
            self.pending_rdp_certificate = Some(RdpCertificateQuestion {
                pane_id,
                seq,
                hostname,
                port,
                gateway_id,
                rd_gateway,
                of_rd_gateway,
                entra,
                sha256,
                pinned,
            });
            if let Some(desktop) = self.pane_by_id_mut(pane_id).and_then(|p| p.desktop_mut()) {
                desktop.status = RemoteDesktopStatus::Asking;
                desktop.dial_task = None;
            }
            return Task::none();
        }
        let said = match end {
            DesktopEnd::Closed(reason) if reason.is_empty() => t("remote_desktop_closed").to_string(),
            DesktopEnd::Closed(reason) => reason,
            DesktopEnd::Stopped => t("remote_desktop_stopped").to_string(),
            DesktopEnd::Failed(text) => text,
            DesktopEnd::PasswordDeclined => t("remote_desktop_no_password").to_string(),
            DesktopEnd::CertificateRefused(_) | DesktopEnd::GatewayCertificateRefused(_) => {
                t("remote_desktop_certificate_refused").to_string()
            }
        };
        if let Some(desktop) = self.pane_by_id_mut(pane_id).and_then(|p| p.desktop_mut()) {
            desktop.status = RemoteDesktopStatus::Ended(said);
            desktop.dial_task = None;
            // Over: a password typed for it is not kept. A refused one
            // is never sent again by itself; only the user's Restart
            // dials (and asks) anew.
            desktop.forget_typed_passwords();
        }
        Task::none()
    }

    /// Drop the certificate question once its pane is gone or no longer
    /// waits on it, whichever path got it there.
    pub(crate) fn rdp_certificate_housekeeping(&mut self) {
        let Some(question) = &self.pending_rdp_certificate else {
            return;
        };
        let waits = self
            .pane_by_id(question.pane_id)
            .and_then(|p| p.desktop())
            .is_some_and(|d| d.seq == question.seq && d.status == RemoteDesktopStatus::Asking);
        if !waits {
            self.pending_rdp_certificate = None;
        }
    }

    /// Answer the certificate question: `trust` pins it, `once` lets it
    /// through for the next dial only, neither refuses (the pane ends).
    pub(crate) fn answer_rdp_certificate(&mut self, once: bool, trust: bool) -> Task<Message> {
        let Some(question) = self.pending_rdp_certificate.take() else {
            return Task::none();
        };
        let current = self
            .pane_by_id(question.pane_id)
            .and_then(|p| p.desktop().map(|d| (d.seq, p.origin.clone())));
        let Some((seq, origin)) = current else {
            return Task::none();
        };
        if seq != question.seq {
            return Task::none();
        }
        if !(once || trust) {
            if let Some(desktop) = self.pane_by_id_mut(question.pane_id).and_then(|p| p.desktop_mut()) {
                desktop.status = RemoteDesktopStatus::Ended(t("remote_desktop_certificate_refused").to_string());
                desktop.forget_typed_passwords();
            }
            return Task::none();
        }
        if trust && let Some(store) = self.vaults.cur().store.as_ref() {
            let pin = oryxis_core::models::rdp_certificate::RdpCertificate::new(
                &question.hostname,
                question.port,
                question.gateway_id,
                &question.sha256,
            )
            .via_rd_gateway(question.rd_gateway.clone());
            match store.save_rdp_certificate(&pin).and_then(|()| store.list_rdp_certificates()) {
                Ok(pins) => self.vaults.cur_mut().rdp_certificates = pins,
                Err(error) => {
                    tracing::warn!("rdp: pinning the certificate failed: {error}");
                    self.set_toast(format!("{}: {error}", t("remote_desktop_pin_failed")));
                }
            }
        }
        let Some(conn) = self.remote_desktop_conn_for(&origin) else {
            return Task::none();
        };
        if let Some(desktop) = self.pane_by_id_mut(question.pane_id).and_then(|p| p.desktop_mut()) {
            // What earlier questions of this dial let through stays let
            // through (the gateway's, when the desktop's is asked next).
            let mut accepted = std::mem::take(&mut desktop.accept_once);
            desktop.redial();
            // A failed pin still lets this dial through: the user said yes.
            accepted.push(question.sha256);
            desktop.accept_once = accepted;
        }
        self.dial_remote_desktop(question.pane_id, conn)
    }

    /// The certificate question's card; `widgets::modal_overlay` (the
    /// caller) centers and scrims it.
    pub(crate) fn view_rdp_certificate_modal(&self) -> Element<'_, Message> {
        let Some(question) = self.pending_rdp_certificate.as_ref() else {
            return Space::new().boxed();
        };
        let colors = OryxisColors::t();
        let changed = question.pinned.is_some();
        let (title, title_color) = if changed {
            (t("remote_desktop_cert_changed_title"), colors.error)
        } else {
            (t("remote_desktop_cert_unknown_title"), colors.warning)
        };
        let mut body = column![text(title).size(16).color(title_color), Space::new().height(10)];
        if let Some(pinned) = &question.pinned {
            body = body
                .push(text(t("remote_desktop_cert_changed_desc")).size(13).color(colors.error).boxed())
                .push(Space::new().height(8).boxed())
                .push(
                    text(format!("{} {}", t("remote_desktop_cert_pinned"), fingerprint(pinned)))
                        .size(12)
                        .color(colors.text_muted)
                        .font(iced::Font::MONOSPACE)
                        .boxed(),
                )
                .push(Space::new().height(8).boxed());
        } else {
            body = body
                .push(text(t("remote_desktop_cert_unknown_desc")).size(13).color(colors.text_secondary).boxed())
                .push(Space::new().height(8).boxed());
        }
        // Always pushed (the tree keeps its shape): which server's
        // certificate this is, when it is the RD Gateway's.
        let whose: Element<'_, Message> = if question.of_rd_gateway {
            column![
                text(t("remote_desktop_cert_of_rd_gateway")).size(13).color(colors.text_secondary),
                Space::new().height(4),
            ]
            .boxed()
        } else {
            Space::new().boxed()
        };
        // Always pushed: what a wrong certificate costs on an Entra login
        // (the token is not bound to it, so whoever presented it gets the
        // sign-in).
        let entra: Element<'_, Message> = if question.entra {
            column![
                text(t("remote_desktop_cert_entra_warning")).size(13).color(colors.error),
                Space::new().height(8),
            ]
            .boxed()
        } else {
            Space::new().boxed()
        };
        body = body
            .push(entra)
            .push(whose)
            .push(
                text(oryxis_core::net::host_port(&question.hostname, question.port))
                    .size(13)
                    .color(colors.text_secondary)
                    .boxed(),
            )
            .push(Space::new().height(8).boxed())
            .push(text("SHA-256:").size(12).color(colors.text_secondary).boxed())
            .push(Space::new().height(4).boxed())
            .push(
                text(fingerprint(&question.sha256))
                    .size(13)
                    .color(colors.text_primary)
                    .font(iced::Font::MONOSPACE)
                    .boxed(),
            )
            .push(Space::new().height(18).boxed());

        container(column![body, self.rdp_certificate_buttons()].width(Length::Fill))
            .width(Length::Fixed(520.0))
            .padding(24)
            .style(|_| container::Style {
                background: Some(Background::Color(OryxisColors::t().bg_sidebar)),
                border: Border { color: OryxisColors::t().border, width: 1.0, radius: Radius::from(12.0) },
                ..Default::default()
            })
            .boxed()
    }

    /// Refuse / connect once / trust and connect, the modal's keynav rows
    /// (`SurfaceFamily::Confirm`) with REFUSE the default row: a stray
    /// Enter must never trust a certificate.
    fn rdp_certificate_buttons(&self) -> Element<'_, Message> {
        use crate::keynav::RowAction;
        self.modal_nav_reset();
        let plain = |label: &'static str, msg: Message, outlined: bool| {
            button(
                container(text(label).size(13).color(OryxisColors::t().text_primary))
                    .padding(Padding { top: 10.0, right: 20.0, bottom: 10.0, left: 20.0 }),
            )
            .on_press(msg)
            .style(move |_, status| button::Style {
                background: Some(Background::Color(match status {
                    button::Status::Hovered | button::Status::Pressed => OryxisColors::t().bg_hover,
                    _ => OryxisColors::t().bg_surface,
                })),
                border: Border {
                    radius: Radius::from(8.0),
                    color: OryxisColors::t().border,
                    width: if outlined { 1.0 } else { 0.0 },
                },
                ..Default::default()
            })
        };
        let reject = Message::RemoteDesktop(RemoteDesktopMessage::RdpCertificateReject);
        let once = Message::RemoteDesktop(RemoteDesktopMessage::RdpCertificateOnce);
        let trust = Message::RemoteDesktop(RemoteDesktopMessage::RdpCertificateTrust);
        let accept_fg = crate::theme::contrast_text_for(OryxisColors::t().success);
        let trust_btn = button(
            container(
                text(t("remote_desktop_cert_trust"))
                    .size(13)
                    .font(iced::Font {
                        weight: iced::font::Weight::Semibold,
                        ..iced::Font::new(crate::theme::SYSTEM_UI_FAMILY)
                    })
                    .color(accept_fg),
            )
            .padding(Padding { top: 10.0, right: 20.0, bottom: 10.0, left: 20.0 }),
        )
        .on_press(trust.clone())
        .style(|_, status| button::Style {
            background: Some(Background::Color(match status {
                button::Status::Hovered | button::Status::Pressed => {
                    crate::theme::mix(OryxisColors::t().success, OryxisColors::t().text_primary, 0.15)
                }
                _ => OryxisColors::t().success,
            })),
            border: Border { radius: Radius::from(8.0), ..Default::default() },
            ..Default::default()
        });
        dir_row(vec![
            self.modal_nav_slot_default(
                RowAction::activate(reject.clone()),
                8.0,
                false,
                plain(t("remote_desktop_cert_refuse"), reject, false).boxed(),
            ),
            Space::new().width(8).boxed(),
            self.modal_nav_slot(
                RowAction::activate(once.clone()),
                8.0,
                false,
                plain(t("remote_desktop_cert_once"), once, true).boxed(),
            ),
            Space::new().width(Length::Fill).boxed(),
            self.modal_nav_slot(RowAction::activate(trust), 8.0, true, trust_btn.boxed()),
        ])
        .align_y(iced::Alignment::Center)
        .boxed()
    }
}

/// A SHA-256 fingerprint in byte pairs, a line of 16 bytes at a time, the
/// way `mstsc` and certificate viewers show it.
fn fingerprint(hex: &str) -> String {
    let pairs: Vec<&str> = hex
        .as_bytes()
        .chunks(2)
        .map(|pair| std::str::from_utf8(pair).unwrap_or_default())
        .collect();
    pairs
        .chunks(16)
        .map(|line| line.join(":").to_uppercase())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The RD Gateway of a host in its pin-key form, when the host has one.
pub(crate) fn remote_desktop_rd_gateway_key(conn: &oryxis_core::models::Connection) -> Option<String> {
    // RDP's alone: a host switched to VNC with the field still set is
    // reached without it (and pinned so).
    if conn.rd_kind == oryxis_core::models::remote_desktop::RemoteDesktopKind::Vnc {
        return None;
    }
    conn.rd_options
        .rd_gateway_endpoint()
        .and_then(oryxis_core::models::rdp_certificate::rd_gateway_key)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_fingerprint_reads_in_pairs_sixteen_to_a_line() {
        let hex = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
        assert_eq!(
            super::fingerprint(hex),
            "00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF\n00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF"
        );
    }
}
