//! Remote desktops: the embedded RDP pane's dial and session, its
//! certificate question, and the external launcher (VNC, and the system
//! client) with its tunnel lifecycle, wrapped by [`crate::messages::Message::RemoteDesktop`]. Handled by `Oryxis::handle_remote_desktop`.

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
    /// The dial of the pane with this id (on its generation) started its
    /// session: the handles go into the pane.
    EmbeddedDesktopStarted(Uuid, u64, crate::state::DesktopSessionSlot),
    /// The embedded session of the pane with this id (on its generation)
    /// had news.
    EmbeddedDesktopEvent(Uuid, u64, oryxis_rdp::RdpEvent),
    /// The dial of the pane (on its generation) waits on the person to
    /// sign in with Microsoft Entra ID at this address: the pane says so
    /// and the browser opens it.
    EmbeddedDesktopSigningIn(Uuid, u64, String),
    /// That sign-in finished; the dial goes on.
    EmbeddedDesktopSignedIn(Uuid, u64),
    /// This machine's clipboard text, read for the desktop of the pane
    /// (of that generation) about to get the keyboard.
    EmbeddedDesktopClipboard(Uuid, u64, Option<String>),
    /// The dial or the session of the pane with this id (on its
    /// generation) ended, and how.
    EmbeddedDesktopEnded(Uuid, u64, crate::state::DesktopEnd),
    /// The answers to the certificate question (`pending_rdp_certificate`):
    /// refuse it (the default, and Esc), let it through for this dial
    /// only, or pin it for the host and dial.
    RdpCertificateReject,
    RdpCertificateOnce,
    RdpCertificateTrust,
    /// Send Ctrl+Alt+Del to the desktop of this pane (the local OS keeps
    /// the real chord for itself).
    SendCtrlAltDel(Uuid),
    /// Ask to shut down, reboot or reset the machine of this desktop pane
    /// (VNC's xvp): raises its confirm.
    DesktopPowerAsk(Uuid, oryxis_rdp::PowerAction),
    /// The confirm's answers: send the request, or leave the machine be
    /// (the default, Esc and the backdrop).
    DesktopPowerConfirm,
    DesktopPowerCancel,
    /// Open the host of this desktop pane in the system's own client (the
    /// launcher), for what the embedded client cannot do yet.
    OpenInSystemClient(Uuid),
    /// The desktop's files (its server's file transfer) in a two-pane tab.
    OpenDesktopFiles(Uuid),
    /// A click on a desktop that takes the pointer's movement: hold the
    /// local cursor for it.
    GrabDesktopPointer(Uuid),
    /// The window answered the hold (whether the cursor is held now).
    DesktopPointerGrabbed(Uuid, iced::window::Id, bool),
    /// Headless harness only (`pane rdp`): open an embedded session to the
    /// RDP test server (`ORYXIS_RDP_TEST_SERVER`), started by the app
    /// itself, beside the focused pane.
    #[cfg(feature = "harness")]
    HarnessEmbeddedDesktop,
    /// Headless harness only (`pane rdp host "Label"`): start the RDP test
    /// server and save a Remote Desktop host pointing at it, with its
    /// login and the password given (`None`: none stored), reached through
    /// an SSH host saved from `user@host:port` when one is given, for a
    /// test to open the way a user does.
    #[cfg(feature = "harness")]
    HarnessRdpHost(String, Option<String>, Option<String>),
    /// Headless harness only (`pane vnc host "Label"`): start a VNC test
    /// server (`ORYXIS_VNC_TEST_XVNC`) and save a VNC host pointing at it:
    /// the password given stored (`None`: none, the dial asks), the server
    /// asking for its password unless `open` (the `bool`: no security),
    /// reached through an SSH host saved from `user@host:port` when one is
    /// given.
    #[cfg(feature = "harness")]
    HarnessVncHost(String, Option<String>, bool, Option<String>, crate::harness::VncTestServer),
}
