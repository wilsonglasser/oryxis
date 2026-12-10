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

use crate::session::{Carry, Ended};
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
/// connect included.
///
/// Once the session has been up, a connection lost to the network is
/// dialled again with `open` and the same login (the config, its password
/// included, lives as long as the session and is wiped when it ends),
/// presenting the server's auto-reconnect cookie so the same desktop comes
/// back: [`RdpEvent::Reconnecting`] per attempt, as
/// [`crate::ReconnectPolicy`] says (a row of attempts that only starts
/// over after a connection stayed up). Only a failure the network
/// explains before the login left is tried again; a refused login (by an
/// answer or by a dropped connection), a changed certificate or an `open`
/// that fails for another reason ends the session at once, so a password
/// changed on the server is never sent twice. A resize the server can only
/// take by reconnecting goes at once and is not counted.
pub fn start<O, F, S>(
    mut open: O,
    mut config: RdpConfig,
    check: CertificateCheck,
    surface: Arc<Mutex<RdpSurface>>,
    events: UnboundedSender<RdpEvent>,
    wake_pending: Arc<AtomicBool>,
) -> Result<RdpSession, RdpError>
where
    O: FnMut() -> F + Send + 'static,
    F: std::future::Future<Output = std::io::Result<(S, SocketAddr)>>,
    S: RdpStream,
{
    let (done_tx, done) = oneshot::channel();
    let (stop_tx, mut stop) = oneshot::channel();
    let (input_tx, mut input_rx) = tokio::sync::mpsc::unbounded_channel();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| RdpError::Session(format!("starting the session runtime: {e}")))?;
    std::thread::Builder::new()
        .name("oryxis-rdp".into())
        .spawn(move || {
            let ended = runtime.block_on(async move {
                let policy = config.reconnect;
                let mut carry = Carry::default();
                // Attempts in the current row; a connection that stayed up
                // `stable_after` starts a new one.
                let mut row = 0u32;
                let mut ever_up = false;
                loop {
                    let connected = tokio::select! {
                        biased;
                        _ = &mut stop => return Err(RdpError::Stopped),
                        connected = tokio::time::timeout(policy.attempt_timeout, async {
                            // Through an RD Gateway the session makes the
                            // transport itself; otherwise the caller's.
                            let (stream, client_addr): (Box<dyn RdpStream>, SocketAddr) = match &config.rd_gateway {
                                Some(gateway) => {
                                    let (tunnel, addr) =
                                        crate::rdg::open(gateway, &config.server_name, &config.client_name).await?;
                                    (Box::new(tunnel), addr)
                                }
                                None => {
                                    let (stream, addr) = open().await.map_err(open_error)?;
                                    (Box::new(stream), addr)
                                }
                            };
                            crate::connect::connect_resuming(stream, client_addr, &config, check.clone(), carry.cookie.clone())
                                .await
                        }) => connected.unwrap_or_else(|_| {
                            Err(RdpError::Transport(format!("no answer within {} s", policy.attempt_timeout.as_secs())))
                        }),
                    };
                    let connected = match connected {
                        Ok(connected) => connected,
                        // The session's first connect is the user's: its
                        // failure is reported as it is, never retried.
                        Err(RdpError::Transport(reason)) if ever_up && row < policy.attempts => {
                            tracing::info!(attempt = row, %reason, "rdp: reconnect attempt failed");
                            row += 1;
                            let _ = events.send(RdpEvent::Reconnecting { attempt: row, of: policy.attempts });
                            if wait_or_stop(policy.every, &mut stop).await {
                                return Err(RdpError::Stopped);
                            }
                            continue;
                        }
                        Err(error) => return Err(error),
                    };
                    ever_up = true;
                    let (width, height) = connected.desktop_size();
                    let _ = events.send(RdpEvent::Connected { width, height });
                    let up_since = tokio::time::Instant::now();
                    let ended = crate::session::run(
                        connected,
                        &surface,
                        &events,
                        &wake_pending,
                        &mut input_rx,
                        &mut stop,
                        config.scale_percent,
                        &mut carry,
                    )
                    .await;
                    // The next connection asks for the size the pane wants
                    // now (the one a resize waits on, else the one it had).
                    let resize = matches!(ended, Ok(Ended::Resize));
                    match ended {
                        Ok(Ended::Closed(reason)) => return Ok(SessionEnd::Closed(reason)),
                        Ok(Ended::Stopped) => return Ok(SessionEnd::Stopped),
                        Ok(Ended::Resize) => {}
                        Err(RdpError::Transport(reason)) => {
                            tracing::info!(%reason, "rdp: connection lost");
                            if up_since.elapsed() >= policy.stable_after {
                                row = 0;
                            }
                            if row >= policy.attempts {
                                return Err(RdpError::Transport(reason));
                            }
                        }
                        Err(error) => return Err(error),
                    }
                    if let Some(size) = carry.wanted.take().or(carry.current) {
                        config.desktop_width = size.width;
                        config.desktop_height = size.height;
                        config.scale_percent = size.scale_percent;
                    }
                    if resize {
                        // Asked for by the user's pane: at once, not counted.
                        let _ = events.send(RdpEvent::Reconnecting { attempt: 1, of: policy.attempts });
                        continue;
                    }
                    row += 1;
                    let _ = events.send(RdpEvent::Reconnecting { attempt: row, of: policy.attempts });
                    // The first of a row goes at once; a connection that
                    // dropped again before it was stable waits its turn.
                    if row > 1 && wait_or_stop(policy.every, &mut stop).await {
                        return Err(RdpError::Stopped);
                    }
                }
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

/// Wait `every`, or less if the session is stopped meanwhile (true).
async fn wait_or_stop(every: std::time::Duration, stop: &mut oneshot::Receiver<()>) -> bool {
    tokio::select! {
        biased;
        _ = &mut *stop => true,
        _ = tokio::time::sleep(every) => false,
    }
}

/// An `open` that failed: the network going away may be tried again,
/// anything else (a gateway that needs the person to log in again) ends
/// the session with its reason.
fn open_error(error: std::io::Error) -> RdpError {
    if crate::connect::is_network(&error) {
        RdpError::Transport(error.to_string())
    } else {
        RdpError::Open(error.to_string())
    }
}
