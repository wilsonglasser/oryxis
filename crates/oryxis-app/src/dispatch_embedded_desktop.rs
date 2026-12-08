//! Embedded remote desktop panes (EMBEDDED_RDP_PLAN.md): the session's
//! news and end, and the harness's door to one. The session itself runs
//! on a thread of its own (`oryxis_rdp::start`); what reaches the app is
//! `ForPane` messages about the pane it draws into.

use iced::Task;
use uuid::Uuid;

use crate::app::{Message, Oryxis, RemoteDesktopMessage};
use crate::state::RemoteDesktopStatus;

impl Oryxis {
    /// The messages that report a session's news and end, each about
    /// `pane_id`, so they run in the window that shows the pane's tab.
    #[cfg_attr(not(feature = "harness"), allow(dead_code))]
    pub(crate) fn embedded_desktop_tasks(
        pane_id: Uuid,
        events: tokio::sync::mpsc::UnboundedReceiver<oryxis_rdp::RdpEvent>,
        finished: std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<oryxis_rdp::SessionEnd, oryxis_rdp::RdpError>> + Send>,
        >,
    ) -> Task<Message> {
        let news = Task::stream(tokio_stream::wrappers::UnboundedReceiverStream::new(events)).map(move |event| {
            Message::ForPane(
                pane_id,
                Box::new(Message::RemoteDesktop(RemoteDesktopMessage::EmbeddedDesktopEvent(pane_id, event))),
            )
        });
        let end = Task::perform(
            async move {
                match finished.await {
                    Ok(oryxis_rdp::SessionEnd::Closed(reason)) => Ok(reason),
                    Ok(oryxis_rdp::SessionEnd::Stopped) => Ok(String::new()),
                    Err(error) => Err(error.to_string()),
                }
            },
            move |ended| {
                Message::ForPane(
                    pane_id,
                    Box::new(Message::RemoteDesktop(RemoteDesktopMessage::EmbeddedDesktopEnded(pane_id, ended))),
                )
            },
        );
        Task::batch([news, end])
    }

    pub(crate) fn embedded_desktop_event(&mut self, pane_id: Uuid, event: oryxis_rdp::RdpEvent) {
        let Some(desktop) = self.pane_by_id_mut(pane_id).and_then(|p| p.desktop_mut()) else {
            return;
        };
        match event {
            oryxis_rdp::RdpEvent::Connected { width, height } => {
                desktop.status = RemoteDesktopStatus::Connected { width, height };
            }
            // The surface changed: the update this message is ends in a
            // redraw, which is all a change needs.
            oryxis_rdp::RdpEvent::Changed => {}
            oryxis_rdp::RdpEvent::LoggedOn => tracing::debug!(%pane_id, "rdp: logged on"),
        }
    }

    pub(crate) fn embedded_desktop_ended(&mut self, pane_id: Uuid, ended: Result<String, String>) {
        let Some(desktop) = self.pane_by_id_mut(pane_id).and_then(|p| p.desktop_mut()) else {
            return;
        };
        desktop.status = RemoteDesktopStatus::Ended(match ended {
            Ok(reason) => reason,
            Err(error) => error,
        });
    }

    /// `pane rdp`: an embedded session to the RDP test server, which the
    /// app starts itself from `ORYXIS_RDP_TEST_SERVER` (the binary built
    /// from crates/oryxis-rdp/test-server) and stops when it exits.
    #[cfg(feature = "harness")]
    pub(crate) fn harness_embedded_desktop(&mut self) -> Task<Message> {
        use std::sync::atomic::AtomicBool;
        use std::sync::{Arc, Mutex};

        let server = match crate::harness::rdp_test_server() {
            Ok(server) => server,
            Err(error) => {
                tracing::error!("pane rdp: {error}");
                self.set_toast(error);
                return Task::none();
            }
        };
        let surface = Arc::new(Mutex::new(oryxis_rdp::RdpSurface::new(1, 1)));
        let wake = Arc::new(AtomicBool::new(false));
        let (events, heard) = tokio::sync::mpsc::unbounded_channel();
        let port = server.port;
        let open = move || async move {
            let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
            let local = stream.local_addr()?;
            Ok((stream, local))
        };
        let fingerprint = server.fingerprint.clone();
        let check: oryxis_rdp::CertificateCheck = Arc::new(move |cert| cert.sha256 == fingerprint);
        let config = oryxis_rdp::RdpConfig {
            server_name: "localhost".into(),
            username: crate::harness::RDP_TEST_USER.into(),
            password: oryxis_rdp::Password::new(crate::harness::RDP_TEST_PASSWORD),
            domain: None,
            desktop_width: 640,
            desktop_height: 480,
            client_name: "oryxis".into(),
        };
        let session = match oryxis_rdp::start(open, config, check, Arc::clone(&surface), events, Arc::clone(&wake)) {
            Ok(session) => session,
            Err(error) => {
                self.set_toast(error.to_string());
                return Task::none();
            }
        };
        let desktop = crate::state::RemoteDesktopPane::new(surface, wake, session.stop);
        let pane = crate::state::Pane::remote_desktop("RDP test desktop".to_string(), desktop);
        let pane_id = pane.id;
        let opened = self.harness_place_pane(pane);
        Task::batch([opened, Self::embedded_desktop_tasks(pane_id, heard, session.finished)])
    }
}

/// The SSH gateway's transport is a direct-tcpip channel's stream: it has
/// to be a stream a session can run over.
#[cfg(test)]
#[allow(dead_code)]
fn an_ssh_channel_stream_is_an_rdp_stream(stream: russh::ChannelStream<russh::client::Msg>) {
    fn runs_over<S: oryxis_rdp::RdpStream>(_: S) {}
    runs_over(stream);
}
