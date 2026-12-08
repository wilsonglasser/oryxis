//! A session on a thread of its own.
//!
//! IronRDP's framed reads are not provably `Send`, so neither connect nor
//! the session can be a task on a multi-threaded runtime. Each session
//! gets an OS thread running a current-thread runtime; the owner keeps an
//! [`RdpSession`], hears [`RdpEvent`]s, and stops it by dropping the
//! handle (or awaiting [`RdpSession::finished`] and dropping that).

use std::net::SocketAddr;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

use crate::{CertificateCheck, RdpConfig, RdpError, RdpEvent, RdpStream, RdpSurface, SessionEnd};

/// A running session. Dropping it stops the session: the connection
/// closes and the thread ends.
pub struct RdpSession {
    done: oneshot::Receiver<Result<SessionEnd, RdpError>>,
    _stop: oneshot::Sender<()>,
}

impl RdpSession {
    /// How the session ended (or why it never came up). Dropping this
    /// future stops the session, like dropping the handle.
    pub async fn finished(self) -> Result<SessionEnd, RdpError> {
        let Self { done, _stop } = self;
        let ended = done.await;
        drop(_stop);
        ended.unwrap_or_else(|_| Err(RdpError::Session("the session thread ended without a result".into())))
    }
}

/// Connect over `stream` and run the session, on a thread of its own.
///
/// [`RdpEvent::Connected`] says the connection sequence finished; the
/// result of [`RdpSession::finished`] says how it ended, a failed connect
/// included. See [`crate::run`] for `surface`, `events` and `wake_pending`.
pub fn start<S>(
    stream: S,
    client_addr: SocketAddr,
    config: RdpConfig,
    check: CertificateCheck,
    surface: Arc<Mutex<RdpSurface>>,
    events: UnboundedSender<RdpEvent>,
    wake_pending: Arc<AtomicBool>,
) -> Result<RdpSession, RdpError>
where
    S: RdpStream,
{
    let (done_tx, done) = oneshot::channel();
    let (stop_tx, mut stop) = oneshot::channel();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| RdpError::Session(format!("starting the session runtime: {e}")))?;
    std::thread::Builder::new()
        .name("oryxis-rdp".into())
        .spawn(move || {
            let ended = runtime.block_on(async move {
                let connected = tokio::select! {
                    biased;
                    _ = &mut stop => return Err(RdpError::Stopped),
                    connected = crate::connect(stream, client_addr, &config, check) => connected?,
                };
                drop(config);
                let (width, height) = connected.desktop_size();
                let _ = events.send(RdpEvent::Connected { width, height });
                crate::run(connected, surface, events, wake_pending, stop).await
            });
            let _ = done_tx.send(ended);
        })
        .map_err(|e| RdpError::Session(format!("starting the session thread: {e}")))?;
    Ok(RdpSession { done, _stop: stop_tx })
}
