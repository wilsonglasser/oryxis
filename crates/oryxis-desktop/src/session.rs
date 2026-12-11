//! What a running session tells its owner, how it ended, and the two
//! handles the owner keeps.

use tokio::sync::oneshot;

use crate::InputSender;

/// What the session tells its owner, besides the pixels it puts in the
/// surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopEvent {
    /// The surface changed (pixels, size or pointer). Sent at most once
    /// until the owner clears the wake flag it handed the session, so a
    /// burst of updates wakes the UI once.
    Changed,
    /// The connection sequence finished: the session is up, at this size.
    Connected { width: u16, height: u16 },
    /// The logon finished on the server.
    LoggedOn,
    /// Text the desktop put on its clipboard, for this machine's.
    RemoteClipboard(String),
    /// The folder asked to be shared could not be (the session is up
    /// without it), and why.
    SharedFolderUnavailable(String),
    /// The connection went away (or a resize needs a new one) and the
    /// session is dialling again, `attempt` of at most `of`; the picture
    /// stays as it was. [`DesktopEvent::Connected`] follows when it is back.
    Reconnecting { attempt: u32, of: u32 },
    /// The desktop rang its bell.
    Bell,
    /// The server can shut down, reboot and reset the machine
    /// ([`crate::DesktopInput::Power`]).
    PowerControl,
    /// The server could not do the power action it was asked.
    PowerRefused,
    /// The server sent the session to another endpoint (VNC's
    /// ClientRedirect); it is dialled there now, by the same route.
    Redirected { host: String, port: u16 },
    /// The desktop wants the pointer's MOVEMENT, not its position (a
    /// virtual machine whose mouse is relative: QEMU without a tablet), or
    /// its position again. While relative the pane holds the local cursor
    /// and sends [`crate::DesktopInput::MouseMotion`].
    RelativePointer(bool),
}

/// How a session that ran ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEnd {
    /// The server closed it in an orderly way (a logoff, an
    /// administrator's disconnect), with its reason.
    Closed(String),
    /// Its owner stopped it.
    Stopped,
}


/// A running session, in two halves that live in different places: the
/// owner of the pane keeps [`Stop`], whatever reports the end awaits
/// [`Session::finished`]. `E` is the session crate's error.
pub struct Session<E> {
    pub stop: Stop,
    pub input: InputSender,
    pub finished: std::pin::Pin<Box<dyn std::future::Future<Output = Result<SessionEnd, E>> + Send>>,
}

/// Stops the session when dropped (or [`Stop::stop`]ped): the connection
/// closes and the session thread ends.
pub struct Stop(oneshot::Sender<()>);

impl Stop {
    /// The handle for the stop signal a session thread waits on.
    pub fn new(signal: oneshot::Sender<()>) -> Self {
        Self(signal)
    }

    pub fn stop(self) {
        let _ = self.0.send(());
    }
}

impl std::fmt::Debug for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Stop")
    }
}

/// How a session that was up dials again when the network drops it. The
/// defaults are what the app uses; tests shorten them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectPolicy {
    /// Attempts in a row before the session ends (0: never reconnect).
    pub attempts: u32,
    /// The wait before each attempt of a row but the first, which goes at
    /// once.
    pub every: std::time::Duration,
    /// How long a connection has to stay up for the next drop to start a
    /// new row. A server that takes the login and drops the connection at
    /// once is not dialled forever: the row only grows.
    pub stable_after: std::time::Duration,
    /// How long one attempt (the stream opened, the connection sequence
    /// run) may take before it counts as the network's failure.
    pub attempt_timeout: std::time::Duration,
}

impl Default for ReconnectPolicy {
    /// CHOSEN: 20 attempts 5 s apart is about a minute and a half, enough
    /// for a Wi-Fi roam or a server reboot's network; a minute up makes a
    /// connection stable; 30 s per attempt (NLA and the capability
    /// exchange take well under a second on a LAN, a few on a slow link)
    /// keeps a server that took the TCP connection and never answers from
    /// holding the pane for good.
    fn default() -> Self {
        Self {
            attempts: 20,
            every: std::time::Duration::from_secs(5),
            stable_after: std::time::Duration::from_secs(60),
            attempt_timeout: std::time::Duration::from_secs(30),
        }
    }
}
