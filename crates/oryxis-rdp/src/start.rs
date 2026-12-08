//! A session on a thread of its own.
//!
//! IronRDP's framed reads are not provably `Send`, so neither connect nor
//! the session can be a task on a multi-threaded runtime. Each session
//! gets an OS thread running a current-thread runtime; the owner keeps an
//! [`RdpStop`], hears [`RdpEvent`]s, and stops it by dropping that.

use std::net::SocketAddr;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

use crate::{CertificateCheck, RdpConfig, RdpError, RdpEvent, RdpStream, RdpSurface, SessionEnd};

/// A running session, in two halves that live in different places: the
/// owner of the pane keeps [`RdpStop`], whatever reports the end awaits
/// [`RdpSession::finished`].
pub struct RdpSession {
    pub stop: RdpStop,
    pub input: crate::RdpInputSender,
    pub finished: std::pin::Pin<Box<dyn std::future::Future<Output = Result<SessionEnd, RdpError>> + Send>>,
}

/// Stops the session when dropped (or [`RdpStop::stop`]ped): the
/// connection closes and the session thread ends.
pub struct RdpStop(oneshot::Sender<()>);

impl RdpStop {
    pub fn stop(self) {
        let _ = self.0.send(());
    }
}

impl std::fmt::Debug for RdpStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RdpStop")
    }
}

/// Open the stream with `open`, connect over it and run the session, on a
/// thread of its own.
///
/// `open` runs on the session's runtime, so a socket it makes belongs to
/// that runtime's reactor (a tokio `TcpStream` cannot cross runtimes); it
/// answers the stream and the address the server should record for the
/// client (the socket's local address, or the unspecified address through
/// a tunnel). [`RdpEvent::Connected`] says the connection sequence
/// finished; [`RdpSession::finished`] says how it ended, a failed open or
/// connect included. See [`crate::run`] for `surface`, `events` and
/// `wake_pending`.
pub fn start<O, F, S>(
    open: O,
    config: RdpConfig,
    check: CertificateCheck,
    surface: Arc<Mutex<RdpSurface>>,
    events: UnboundedSender<RdpEvent>,
    wake_pending: Arc<AtomicBool>,
) -> Result<RdpSession, RdpError>
where
    O: FnOnce() -> F + Send + 'static,
    F: std::future::Future<Output = std::io::Result<(S, SocketAddr)>>,
    S: RdpStream,
{
    let (done_tx, done) = oneshot::channel();
    let (stop_tx, mut stop) = oneshot::channel();
    let (input_tx, input_rx) = tokio::sync::mpsc::unbounded_channel();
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
                    connected = async {
                        let (stream, client_addr) = open().await.map_err(|e| RdpError::Transport(e.to_string()))?;
                        crate::connect(stream, client_addr, &config, check).await
                    } => connected?,
                };
                drop(config);
                let (width, height) = connected.desktop_size();
                let _ = events.send(RdpEvent::Connected { width, height });
                crate::run(connected, surface, events, wake_pending, input_rx, stop).await
            });
            let _ = done_tx.send(ended);
        })
        .map_err(|e| RdpError::Session(format!("starting the session thread: {e}")))?;
    let finished = Box::pin(async move {
        done.await
            .unwrap_or_else(|_| Err(RdpError::Session("the session thread ended without a result".into())))
    });
    Ok(RdpSession { stop: RdpStop(stop_tx), input: crate::RdpInputSender(input_tx), finished })
}
