//! RDP/VNC-over-SSH launcher lifecycle, wrapped by [`crate::messages::Message::RemoteDesktop`]. Handled by `Oryxis::handle_remote_desktop`.

use uuid::Uuid;

#[derive(Debug, Clone)]
pub enum RemoteDesktopMessage {
    /// Tunnel + client-spawn result: `Ok((session, local_port))` keeps
    /// the managed forward alive; `Err` is a ready-to-toast message. The
    /// `u64` is the launch generation, so a stale result from a superseded
    /// launch can't clobber a newer tunnel for the same host.
    RemoteDesktopReady(
        Uuid,
        u64,
        Result<(std::sync::Arc<oryxis_ssh::ForwardSession>, u16), String>,
    ),
    /// The ephemeral RDP/VNC tunnel closed on its own (desktop client
    /// disconnected and it went idle). Carries the launch generation so
    /// only the matching map entry is dropped.
    RemoteDesktopClientClosed(Uuid, u64),
    /// A DIRECT launch (no SSH gateway) spawned its client, or failed
    /// to: `Ok` may carry why the stored password could not be handed
    /// over (the client asks for it instead) or that Windows' own saved
    /// credential was used; `Err` is a ready-to-toast message. The `u16`
    /// is the desktop port.
    RemoteDesktopLaunched(u16, Result<crate::remote_desktop::Launched, String>),
    /// Tear down the RDP/VNC tunnel for this host connection id.
    StopRemoteDesktop(Uuid),
    /// The embedded session of the pane with this id had news. (Only
    /// the harness opens one until the host editor does.)
    #[cfg_attr(not(feature = "harness"), allow(dead_code))]
    EmbeddedDesktopEvent(Uuid, oryxis_rdp::RdpEvent),
    /// The embedded session of the pane with this id ended: `Ok` says
    /// how, `Err` why it failed (it may never have come up).
    #[cfg_attr(not(feature = "harness"), allow(dead_code))]
    EmbeddedDesktopEnded(Uuid, Result<String, String>),
    /// Headless harness only (`pane rdp`): open an embedded session to the
    /// RDP test server (`ORYXIS_RDP_TEST_SERVER`), started by the app
    /// itself, beside the focused pane.
    #[cfg(feature = "harness")]
    HarnessEmbeddedDesktop,
}
