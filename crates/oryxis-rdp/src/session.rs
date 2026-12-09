//! The active session: read what the server sends, decode it into the
//! framebuffer, copy the damage into the shared [`RdpSurface`], answer
//! what needs an answer. No input yet (phase 3 of the plan).

use std::sync::{Arc, Mutex};

use ironrdp_connector::connection_activation::{ConnectionActivationFactory, ConnectionActivationState};
use ironrdp_graphics::image_processing::PixelFormat;
use ironrdp_pdu::rdp::headers::{BasicSecurityHeader, BasicSecurityHeaderFlags};
use ironrdp_pdu::rdp::multitransport::MultitransportResponsePdu;
use ironrdp_tokio::FramedWrite as _;
use ironrdp_session::image::DecodedImage;
use ironrdp_session::{ActiveStage, ActiveStageBuilder, ActiveStageOutput, GracefulDisconnectReason};
use tokio::sync::mpsc::UnboundedSender;

use crate::connect::{Connected, Framed};
use crate::surface::{PointerShape, Region, RemotePointer};
use crate::{RdpError, RdpSurface};

/// What the session tells its owner, besides the pixels it puts in the
/// surface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RdpEvent {
    /// The surface changed (pixels, size or pointer). Sent at most once
    /// until the owner clears the flag it reads (see [`run`]), so a burst
    /// of updates wakes the UI once.
    Changed,
    /// The connection sequence finished: the session is up, at this size.
    Connected { width: u16, height: u16 },
    /// The logon finished on the server.
    LoggedOn,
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

/// Run an established session until it ends or `stop` fires (or its
/// sender is dropped).
///
/// The framebuffer lands in `surface` (resized to the granted desktop
/// first); `events` hears about changes. `wake_pending` is the
/// coalescing flag: the session sends [`RdpEvent::Changed`] only when it
/// flips the flag from false to true, and the owner clears it when it
/// reads the surface.
///
/// The future is not `Send` (IronRDP's framed reads are not provably so),
/// so it runs on a current-thread runtime; [`crate::start`] gives it a
/// thread of its own.
pub async fn run(
    connected: Connected,
    surface: Arc<Mutex<RdpSurface>>,
    events: UnboundedSender<RdpEvent>,
    wake_pending: Arc<std::sync::atomic::AtomicBool>,
    input: tokio::sync::mpsc::UnboundedReceiver<crate::RdpInput>,
    stop: tokio::sync::oneshot::Receiver<()>,
) -> Result<SessionEnd, RdpError> {
    run_session(connected, surface, events, wake_pending, input, stop).await
}

async fn run_session(
    connected: Connected,
    surface: Arc<Mutex<RdpSurface>>,
    events: UnboundedSender<RdpEvent>,
    wake_pending: Arc<std::sync::atomic::AtomicBool>,
    mut input: tokio::sync::mpsc::UnboundedReceiver<crate::RdpInput>,
    mut stop: tokio::sync::oneshot::Receiver<()>,
) -> Result<SessionEnd, RdpError> {
    let Connected { result, mut framed } = connected;
    let mut keyboard_and_mouse = ironrdp_input::Database::new();
    let mut input_open = true;
    let (width, height) = (result.desktop_size.width, result.desktop_size.height);
    let mut image = DecodedImage::new(PixelFormat::RgbA32, width, height);
    if let Ok(mut s) = surface.lock() {
        s.resize(width, height);
    }
    let mut refresh_rect_support = result.refresh_rect_support;
    let mut suppress_output_support = result.suppress_output_support;
    let activation_factory = result.activation_factory;
    let mut stage = ActiveStageBuilder {
        static_channels: result.static_channels,
        user_channel_id: result.user_channel_id,
        io_channel_id: result.io_channel_id,
        message_channel_id: result.message_channel_id,
        share_id: result.share_id,
        compression_type: result.compression_type,
        enable_server_pointer: result.enable_server_pointer,
        pointer_software_rendering: result.pointer_software_rendering,
    }
    .build();
    let wake = Waker { events: &events, pending: &wake_pending };
    wake.changed();
    // The size the pane last asked for and the server has not been sent
    // yet: it waits for the Display Control channel to be ready.
    let mut wanted_size: Option<(u16, u16)> = None;

    loop {
        // Not biased: input pending on every turn (a pointer in motion)
        // must not starve the reading, nor a busy screen the input.
        // tokio picks among the ready branches at random; a stop already
        // asked for wins first.
        if !matches!(stop.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Empty)) {
            return Ok(SessionEnd::Stopped);
        }
        let step = tokio::select! {
            _ = &mut stop => return Ok(SessionEnd::Stopped),
            first = input.recv(), if input_open => match first {
                Some(first) => {
                    // Everything already queued goes in one transaction.
                    let mut batch = vec![first];
                    while let Ok(next) = input.try_recv() {
                        batch.push(next);
                    }
                    Step::Input(batch)
                }
                None => {
                    input_open = false;
                    continue;
                }
            },
            read = framed.read_pdu() => {
                let (action, payload) = read.map_err(|e| RdpError::Transport(e.to_string()))?;
                Step::Pdu(action, payload)
            }
        };
        let outputs = match step {
            Step::Pdu(action, payload) => {
                let mut outputs = stage
                    .process(&mut image, action, &payload, framed.last_read_at())
                    .map_err(|e| RdpError::Session(e.to_string()))?;
                if stage.take_bitmap_recovery_request() {
                    let frames = stage
                        .request_full_redraw(image.width(), image.height(), refresh_rect_support, suppress_output_support)
                        .map_err(|e| RdpError::Session(e.to_string()))?;
                    outputs.extend(frames.into_iter().map(ActiveStageOutput::ResponseFrame));
                }
                outputs
            }
            Step::Input(mut batch) => {
                // A resize is a request to the server, not an input event:
                // the last one asked wins.
                batch.retain(|input| match *input {
                    crate::RdpInput::Resize { width, height } => {
                        wanted_size = Some((width, height));
                        false
                    }
                    _ => true,
                });
                let events = crate::input::input_events(&mut keyboard_and_mouse, batch, image.width(), image.height());
                stage
                    .process_fastpath_input(&mut image, &events)
                    .map_err(|e| RdpError::Session(e.to_string()))?
            }
        };

        let damage = stage.take_damage_regions();
        let mut drew = false;
        if !damage.is_empty() {
            copy_damage(&surface, &image, damage.iter().map(region_of));
            drew = true;
        }

        for output in outputs {
            match output {
                ActiveStageOutput::ResponseFrame(frame) => write(&mut framed, &frame).await?,
                ActiveStageOutput::GraphicsUpdate(rect) => {
                    // The exact damage above already covers it; an update
                    // with none reported falls back to its bounding box.
                    if damage.is_empty() {
                        copy_damage(&surface, &image, std::iter::once(region_of(&rect)));
                        drew = true;
                    }
                }
                ActiveStageOutput::PointerDefault => set_pointer(&surface, PointerShape::Default, &mut drew),
                ActiveStageOutput::PointerHidden => set_pointer(&surface, PointerShape::Hidden, &mut drew),
                ActiveStageOutput::PointerPosition { x, y } => {
                    if let Ok(mut s) = surface.lock() {
                        s.set_pointer_position(x, y);
                    }
                    drew = true;
                }
                ActiveStageOutput::PointerBitmap(pointer) => {
                    let shape = PointerShape::Bitmap(Arc::new(RemotePointer {
                        width: pointer.width,
                        height: pointer.height,
                        hotspot_x: pointer.hotspot_x,
                        hotspot_y: pointer.hotspot_y,
                        rgba: pointer.bitmap_data.clone(),
                    }));
                    set_pointer(&surface, shape, &mut drew);
                }
                // One monitor, drawn in one pane.
                ActiveStageOutput::MonitorLayout(layout) => {
                    tracing::debug!(monitors = layout.len(), "rdp: server monitor layout ignored");
                }
                // RemoteApp is not negotiated (`remote_application_mode`
                // is off), so a server sending these is out of protocol.
                ActiveStageOutput::WindowingOrders(orders) => {
                    tracing::debug!(orders = orders.len(), "rdp: windowing orders ignored");
                }
                ActiveStageOutput::WindowSurfaceUpdates(updates) => {
                    tracing::debug!(updates = updates.len(), "rdp: window surface updates ignored");
                }
                // Lock-key state of the remote session: mirrored into the
                // local keyboard by the Synchronize work (plan phase C).
                ActiveStageOutput::KeyboardIndicators(indicators) => {
                    tracing::debug!(?indicators, "rdp: keyboard indicators");
                }
                // The remote IME composes on the server (as with mstsc).
                ActiveStageOutput::KeyboardImeStatus(status) => {
                    tracing::debug!(?status, "rdp: keyboard IME status");
                }
                ActiveStageOutput::PlaySound(sound) => {
                    tracing::debug!(?sound, "rdp: server beep ignored");
                }
                ActiveStageOutput::ServerStatus(code) => {
                    tracing::info!(
                        code = code.0,
                        what = code.description().unwrap_or("unknown"),
                        "rdp: server status"
                    );
                }
                ActiveStageOutput::Terminate(reason) => {
                    flush(&wake, drew);
                    return Ok(SessionEnd::Closed(describe(&reason)));
                }
                ActiveStageOutput::SaveSessionInfo { logon_complete } => {
                    if logon_complete {
                        // The desktop after logon is drawn anew; asking for
                        // it keeps a server that only sends changes from
                        // leaving the login screen's pixels behind.
                        let frames = stage
                            .request_full_redraw(
                                image.width(),
                                image.height(),
                                refresh_rect_support,
                                suppress_output_support,
                            )
                            .map_err(|e| RdpError::Session(e.to_string()))?;
                        for frame in frames {
                            write(&mut framed, &frame).await?;
                        }
                        let _ = events.send(RdpEvent::LoggedOn);
                    }
                }
                ActiveStageOutput::SessionId(id) => tracing::debug!(id, "rdp: remote session id"),
                ActiveStageOutput::DeactivateAll => {
                    let reactivated = reactivate(&mut framed, &activation_factory, &mut stage, &mut stop).await?;
                    image = DecodedImage::new(PixelFormat::RgbA32, reactivated.width, reactivated.height);
                    refresh_rect_support = reactivated.refresh_rect_support;
                    suppress_output_support = reactivated.suppress_output_support;
                    if let Ok(mut s) = surface.lock() {
                        s.resize(reactivated.width, reactivated.height);
                    }
                    drew = true;
                }
                // No multitransport was offered (`multitransport_flags` is
                // unset); a server asking anyway is told no, and the
                // session stays on TCP.
                ActiveStageOutput::MultitransportRequest(request) => {
                    let frame = stage
                        .encode_multitransport_response(&MultitransportResponsePdu {
                            security_header: BasicSecurityHeader { flags: BasicSecurityHeaderFlags::TRANSPORT_RSP },
                            request_id: request.request_id,
                            hr_response: MultitransportResponsePdu::E_ABORT,
                        })
                        .map_err(|e| RdpError::Session(e.to_string()))?;
                    write(&mut framed, &frame).await?;
                }
                ActiveStageOutput::AutoDetect(request) => tracing::trace!(?request, "rdp: auto-detect"),
                // Reconnect cookies and their failure belong to an
                // automatic reconnect, which phase 4 of the plan brings.
                ActiveStageOutput::AutoReconnectCookie(_) => tracing::debug!("rdp: auto-reconnect cookie received"),
                ActiveStageOutput::AutoReconnectFailed => tracing::debug!("rdp: auto-reconnect failed"),
                ActiveStageOutput::LogonErrors(errors) => tracing::debug!(?errors, "rdp: logon error notification"),
                ActiveStageOutput::ServerRedirection(_) => return Err(RdpError::Redirected),
            }
        }
        // Ask for the pane's size once the channel can carry it (its
        // capabilities arrive after activation). The server answers with a
        // deactivation and reactivation at the new size, handled above. A
        // server with no Display Control keeps its size; the pane scales.
        if let Some((width, height)) = wanted_size
            && stage.display_control_ready() == Some(true)
        {
            wanted_size = None;
            if (width, height) != (image.width(), image.height()) {
                match stage.encode_resize(u32::from(width), u32::from(height), None, None) {
                    Some(Ok(frame)) => write(&mut framed, &frame).await?,
                    Some(Err(error)) => tracing::warn!(%error, width, height, "rdp: the resize could not be encoded"),
                    None => tracing::debug!(width, height, "rdp: resize not available"),
                }
            }
        }
        flush(&wake, drew);
    }
}

/// What woke the loop.
enum Step {
    Pdu(ironrdp_pdu::Action, ironrdp_tokio::bytes::BytesMut),
    Input(Vec<crate::RdpInput>),
}

/// What a reactivation settled on.
struct Reactivated {
    width: u16,
    height: u16,
    refresh_rect_support: bool,
    suppress_output_support: bool,
}

/// The Deactivation-Reactivation sequence ([MS-RDPBCGR] 1.3.1.3): the
/// server tears the session's activation down (a resolution change, a
/// reconnect to an existing session) and capabilities are exchanged again.
async fn reactivate(
    framed: &mut Framed,
    factory: &ConnectionActivationFactory,
    stage: &mut ActiveStage,
    stop: &mut tokio::sync::oneshot::Receiver<()>,
) -> Result<Reactivated, RdpError> {
    use ironrdp_connector::Sequence as _;
    let mut sequence = factory.create();
    let mut buf = ironrdp_core::WriteBuf::new();
    loop {
        // What `ironrdp_tokio::single_sequence_step_read` does, without
        // holding the sequence's `&dyn PduHint` across the read: that
        // borrow keeps the session future from being provably `Send`. A
        // PDU is read whole, then matched against the hint; one the step
        // does not expect is dropped, as `read_by_hint` drops it.
        buf.clear();
        let written = if sequence.next_pdu_hint().is_none() {
            sequence.step_no_input(&mut buf)
        } else {
            let (_, pdu) = tokio::select! {
                biased;
                _ = &mut *stop => return Err(RdpError::Stopped),
                read = framed.read_pdu() => read.map_err(|e| RdpError::Transport(e.to_string()))?,
            };
            let expected = sequence
                .next_pdu_hint()
                .is_some_and(|hint| matches!(hint.find_size(&pdu), Ok(Some((true, _)))));
            if !expected {
                tracing::debug!("rdp: dropped an unexpected PDU during reactivation");
                continue;
            }
            sequence.step(&pdu, framed.last_read_at(), &mut buf)
        }
        .map_err(|e| RdpError::Session(e.to_string()))?;
        if written.size().is_some() {
            write(framed, buf.filled()).await?;
        }
        match sequence.connection_activation_state() {
            ConnectionActivationState::Finalized {
                desktop_size,
                share_id,
                enable_server_pointer,
                pointer_software_rendering,
                static_channel_chunk_size,
                refresh_rect_support,
                suppress_output_support,
                window_support_level,
                input_flags: _,
                rail_support_level: _,
            } => {
                if !stage.reactivate(
                    sequence.io_channel_id(),
                    sequence.user_channel_id(),
                    share_id,
                    enable_server_pointer,
                    pointer_software_rendering,
                    static_channel_chunk_size,
                ) {
                    return Err(RdpError::Session("invalid static channel chunk size on reactivation".into()));
                }
                stage.set_window_support_level(window_support_level);
                return Ok(Reactivated {
                    width: desktop_size.width,
                    height: desktop_size.height,
                    refresh_rect_support,
                    suppress_output_support,
                });
            }
            ConnectionActivationState::Redirected { .. } => return Err(RdpError::Redirected),
            ConnectionActivationState::Consumed
            | ConnectionActivationState::CapabilitiesExchange
            | ConnectionActivationState::ConnectionFinalization { .. } => {}
        }
    }
}

struct Waker<'a> {
    events: &'a UnboundedSender<RdpEvent>,
    pending: &'a std::sync::atomic::AtomicBool,
}

impl Waker<'_> {
    fn changed(&self) {
        if !self.pending.swap(true, std::sync::atomic::Ordering::AcqRel) {
            let _ = self.events.send(RdpEvent::Changed);
        }
    }
}

fn flush(wake: &Waker<'_>, drew: bool) {
    if drew {
        wake.changed();
    }
}

fn set_pointer(surface: &Mutex<RdpSurface>, shape: PointerShape, drew: &mut bool) {
    if let Ok(mut s) = surface.lock() {
        s.set_pointer(shape);
    }
    *drew = true;
}

fn copy_damage(surface: &Mutex<RdpSurface>, image: &DecodedImage, regions: impl Iterator<Item = Region>) {
    if let Ok(mut s) = surface.lock() {
        for region in regions {
            s.copy_region(image.data(), image.width(), region);
        }
    }
}

fn region_of(rect: &ironrdp_pdu::geometry::InclusiveRectangle) -> Region {
    Region { left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom }
}

async fn write(framed: &mut Framed, frame: &[u8]) -> Result<(), RdpError> {
    framed.write_all(frame).await.map_err(|e| RdpError::Transport(e.to_string()))
}

fn describe(reason: &GracefulDisconnectReason) -> String {
    reason.description()
}

