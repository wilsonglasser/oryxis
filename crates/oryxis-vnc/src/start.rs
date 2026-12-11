//! A session on a thread of its own, as the RDP one runs: the owner keeps
//! the [`oryxis_desktop::Stop`], hears [`DesktopEvent`]s, and stops it by
//! dropping that.

use std::net::SocketAddr;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use oryxis_desktop::{CertificateCheck, DesktopEvent, InputSender, SessionEnd, Stop, Surface};
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;

use crate::session::{Carry, Ended};
use crate::{VncConfig, VncError, VncSession, VncStream};

/// Open the stream with `open`, connect over it and run the session, on a
/// thread of its own.
///
/// `open` runs on the session's runtime (a tokio socket belongs to the
/// reactor that made it) and answers the stream; the address is unused by
/// RFB and kept for the same shape as RDP's `open`. It is handed `None`
/// for the endpoint the session is for, or the host and port a server
/// REDIRECTED the session to (ClientRedirect), reached by the same route;
/// a certificate there reaches `check` with
/// [`oryxis_desktop::ServerCertificate::redirected_to`] set, and so does
/// one it refuses.
/// [`DesktopEvent::Connected`] says the handshake finished;
/// [`VncSession::finished`] says how it ended.
///
/// Once the session has been up, a connection lost to the network is
/// dialled again with `open` and the same login, as [`crate::ReconnectPolicy`]
/// says ([`DesktopEvent::Reconnecting`] per attempt). Only a failure the
/// network explains before the login left is tried again: a refused login,
/// a server that closed after the login was sent, or a changed certificate
/// ends the session at once, so a refused password is never sent twice.
pub fn start<O, F, S>(
    mut open: O,
    config: VncConfig,
    check: CertificateCheck,
    surface: Arc<Mutex<Surface>>,
    events: UnboundedSender<DesktopEvent>,
    wake_pending: Arc<AtomicBool>,
) -> Result<VncSession, VncError>
where
    O: FnMut(Option<(String, u16)>) -> F + Send + 'static,
    F: std::future::Future<Output = std::io::Result<(S, SocketAddr)>>,
    S: VncStream,
{
    let mut config = config;
    let (done_tx, done) = oneshot::channel();
    let (stop_tx, mut stop) = oneshot::channel();
    let (input_tx, mut input_rx) = tokio::sync::mpsc::unbounded_channel();
    let (files, mut files_link) = crate::files::Link::new();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| VncError::Session(format!("starting the session runtime: {e}")))?;
    std::thread::Builder::new()
        .name("oryxis-vnc".into())
        .spawn(move || {
            let ended = runtime.block_on(async move {
                let policy = config.reconnect;
                let mut carry = Carry::default();
                let mut row = 0u32;
                let mut ever_up = false;
                // What the server turned out not to do: the next connects
                // choose around it.
                let mut avoid = crate::connect::Avoid::default();
                // A Mac that withheld its ServerInit is dialled again once.
                let mut withheld_retried = false;
                let h264 = oryxis_desktop::h264::decoders(config.openh264_library.as_deref());
                // Where a server sent the session (ClientRedirect), and how
                // many times in a row.
                let mut target: Option<(String, u16)> = None;
                let mut redirects = 0u32;
                loop {
                    // A certificate seen at a redirect target is that
                    // endpoint's.
                    let check = match &target {
                        None => check.clone(),
                        Some(at) => {
                            let (check, at) = (check.clone(), at.clone());
                            Arc::new(move |cert: &oryxis_desktop::ServerCertificate| {
                                let mut cert = cert.clone();
                                cert.redirected_to = Some(at.clone());
                                check(&cert)
                            }) as CertificateCheck
                        }
                    };
                    // An H.264 decoder starts while the connection is made
                    // (Media Foundation may take a while), off this thread.
                    let mut warm = crate::session::H264Start {
                        factory: h264.clone(),
                        warm: h264.clone().map(|factory| tokio::task::spawn_blocking(move || factory())),
                    };
                    let connected = tokio::select! {
                        biased;
                        _ = &mut stop => return Err(VncError::Stopped),
                        connected = tokio::time::timeout(policy.attempt_timeout, async {
                            let (stream, _) = open(target.clone()).await.map_err(open_error)?;
                            crate::connect::connect_with(Box::new(stream), &config, check.clone(), avoid).await
                        }) => connected.unwrap_or_else(|_| {
                            Err(VncError::Transport(format!("no answer within {} s", policy.attempt_timeout.as_secs())))
                        }),
                    };
                    // A refused certificate is the redirect target's.
                    let connected = connected.map_err(|error| match (error, &target) {
                        (VncError::CertificateRefused(mut cert), Some(at)) => {
                            cert.redirected_to = Some(at.clone());
                            VncError::CertificateRefused(cert)
                        }
                        (error, _) => error,
                    });
                    let connected = match connected {
                        Ok(connected) => connected,
                        // Nothing sent yet but the choice of VeNCrypt: at
                        // once, choosing another security type.
                        Err(VncError::NoUsableTls(offered)) if !avoid.vencrypt => {
                            tracing::info!(%offered, "vnc: the server's VeNCrypt has no usable subtype; choosing another type");
                            avoid.vencrypt = true;
                            continue;
                        }
                        // As RFB 3.8 (no login of the profile was refused).
                        Err(VncError::AppleProfileUnavailable(why)) if !avoid.apple => {
                            tracing::info!(%why, "vnc: the Mac's own profile cannot be used; speaking RFB 3.8");
                            avoid.apple = true;
                            continue;
                        }
                        // The login was taken: the same one on a fresh
                        // connection, once (Remora's recovery of the Mac's
                        // lost wake-up).
                        Err(VncError::ServerInitWithheld) if !withheld_retried => {
                            tracing::info!("vnc: the Mac sent no ServerInit; dialling again once");
                            withheld_retried = true;
                            continue;
                        }
                        // The session's first connect is the user's: its
                        // failure is reported as it is, never retried.
                        Err(VncError::Transport(reason)) if ever_up && row < policy.attempts => {
                            tracing::info!(attempt = row, %reason, "vnc: reconnect attempt failed");
                            row += 1;
                            let _ = events.send(DesktopEvent::Reconnecting { attempt: row, of: policy.attempts });
                            if wait_or_stop(policy.every, &mut stop).await {
                                return Err(VncError::Stopped);
                            }
                            continue;
                        }
                        Err(error) => return Err(error),
                    };
                    ever_up = true;
                    // A later reconnect may meet the Mac's lost wake-up too.
                    withheld_retried = false;
                    let (width, height) = connected.desktop_size();
                    let _ = events.send(DesktopEvent::Connected { width, height });
                    let up_since = tokio::time::Instant::now();
                    let sink = crate::session::Sink { surface: &surface, events: &events, wake: &wake_pending };
                    let ended = crate::session::run(
                        connected,
                        sink,
                        &mut input_rx,
                        &mut stop,
                        &config,
                        &mut carry,
                        &mut warm,
                        &mut files_link,
                    )
                    .await;
                    match ended {
                        Ok(Ended::Stopped) => return Ok(SessionEnd::Stopped),
                        // Dialled there at once, by the same route (CHOSEN:
                        // at most 5 in a row, past which it is a loop).
                        Ok(Ended::Redirect { host, port }) => {
                            redirects += 1;
                            if redirects > 5 {
                                return Err(VncError::Protocol("the server redirected the session more than 5 times".into()));
                            }
                            tracing::info!(%host, port, "vnc: the server redirected the session");
                            let _ = events.send(DesktopEvent::Redirected { host: host.clone(), port });
                            config.server_name = host.clone();
                            target = Some((host, port));
                            continue;
                        }
                        Err(VncError::Transport(reason)) => {
                            tracing::info!(%reason, "vnc: connection lost");
                            if up_since.elapsed() >= policy.stable_after {
                                row = 0;
                            }
                            if row >= policy.attempts {
                                return Err(VncError::Transport(reason));
                            }
                        }
                        Err(error) => return Err(error),
                    }
                    row += 1;
                    let _ = events.send(DesktopEvent::Reconnecting { attempt: row, of: policy.attempts });
                    if row > 1 && wait_or_stop(policy.every, &mut stop).await {
                        return Err(VncError::Stopped);
                    }
                }
            });
            let _ = done_tx.send(ended);
        })
        .map_err(|e| VncError::Session(format!("starting the session thread: {e}")))?;
    let finished = Box::pin(async move {
        done.await
            .unwrap_or_else(|_| Err(VncError::Session("the session thread ended without a result".into())))
    });
    Ok(VncSession { stop: Stop::new(stop_tx), input: InputSender::new(input_tx), finished, files })
}

async fn wait_or_stop(every: std::time::Duration, stop: &mut oneshot::Receiver<()>) -> bool {
    tokio::select! {
        biased;
        _ = &mut *stop => true,
        _ = tokio::time::sleep(every) => false,
    }
}

fn open_error(error: std::io::Error) -> VncError {
    if crate::is_network_error(&error) {
        VncError::Transport(error.to_string())
    } else {
        VncError::Open(error.to_string())
    }
}
