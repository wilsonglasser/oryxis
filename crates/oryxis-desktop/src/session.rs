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
