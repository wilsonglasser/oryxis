//! The active session: read what the server sends, decode it into the
//! framebuffer, copy the damage into the shared [`RdpSurface`], answer
//! what needs an answer. No input yet (phase 3 of the plan).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use ironrdp_connector::connection_activation::{ConnectionActivationFactory, ConnectionActivationState};
use ironrdp_graphics::image_processing::PixelFormat;
use ironrdp_pdu::rdp::headers::{BasicSecurityHeader, BasicSecurityHeaderFlags};
use ironrdp_pdu::rdp::multitransport::MultitransportResponsePdu;
use ironrdp_tokio::FramedWrite as _;
use ironrdp_session::image::DecodedImage;
use ironrdp_session::{ActiveStage, ActiveStageBuilder, ActiveStageOutput, GracefulDisconnectReason};
use tokio::sync::mpsc::UnboundedSender;

use ironrdp_pdu::rdp::session_info::ServerAutoReconnect;

use ironrdp_cliprdr::CliprdrClient;
use ironrdp_cliprdr::pdu::{ClipboardFormat, ClipboardFormatId, FormatDataResponse};

use crate::clipboard::ClipNews;
use crate::connect::{Connected, Framed};
use oryxis_desktop::{PointerShape, Region, RemotePointer};
use crate::{RdpError, RdpEvent, RdpSurface};

/// What one connection of a session hands the next one: the server's
/// latest auto-reconnect cookie, the size the pane asked for and the
/// server has not given yet, and the size it has.
#[derive(Default)]
pub(crate) struct Carry {
    pub cookie: Option<ServerAutoReconnect>,
    pub wanted: Option<Wanted>,
    pub current: Option<Wanted>,
    /// The local text last handed in (announced again on a new
    /// connection), and the desktop's last text (handed out, so this
    /// machine's clipboard holding it is not announced back: that would
    /// replace a richer copy on the server with its plain text).
    pub clip_local: Option<String>,
    pub clip_remote: Option<String>,
}

/// A desktop size, in physical pixels at a scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Wanted {
    pub width: u16,
    pub height: u16,
    pub scale_percent: u32,
}

/// How one connection of a session ended.
#[derive(Debug)]
pub(crate) enum Ended {
    Closed(String),
    Stopped,
    /// The pane wants another size and the server has no Display
    /// Control: the size comes by connecting again (`Carry::wanted`).
    Resize,
}

/// How long after the logon a server may still open its Display Control
/// channel before a resize reconnects instead (CHOSEN: the channel opens
/// within the logon's own exchange on every server measured; the margin
/// keeps a slow one from paying a reconnect it does not need).
/// How often a decoder's late pictures are collected while it holds some
/// (a frame at 60 Hz).
const GFX_POLL: std::time::Duration = std::time::Duration::from_millis(16);

/// How often a shared folder's late answers are collected (what
/// IronRDP's own client uses).
const DRIVE_POLL: std::time::Duration = std::time::Duration::from_millis(50);

const DISPLAY_CONTROL_GRACE: std::time::Duration = std::time::Duration::from_secs(5);

/// Sift what queued while a connection was being made: it is stale (a key
/// pressed during a reconnect lands nowhere sensible); only the last size
/// asked and the last local text still count, kept in `carry` for the
/// connection's [`run`]. Called before [`RdpEvent::Connected`] goes out,
/// so input sent once the owner hears of the connection reaches it.
pub(crate) fn drop_stale_input(input: &mut tokio::sync::mpsc::UnboundedReceiver<crate::RdpInput>, carry: &mut Carry) {
    while let Ok(queued) = input.try_recv() {
        match queued {
            crate::RdpInput::Resize { width, height, scale_percent } => {
                carry.wanted = Some(Wanted { width, height, scale_percent });
            }
            crate::RdpInput::LocalClipboard(text) => carry.clip_local = Some(text),
            _ => {}
        }
    }
}

/// Run one connection of a session until it ends, `stop` fires, or the
/// connection is lost (`RdpError::Transport`, which the caller may answer
/// by connecting again).
///
/// The framebuffer lands in `surface` (resized to the granted desktop
/// first); `events` hears about changes. `wake_pending` is the
/// coalescing flag: the session sends [`RdpEvent::Changed`] only when it
/// flips the flag from false to true, and the owner clears it when it
/// reads the surface. `scale_percent` is the scale the connection was
/// opened at.
///
/// The future is not `Send` (IronRDP's framed reads are not provably so),
/// so it runs on a current-thread runtime; [`crate::start`] gives it a
/// thread of its own.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run(
    connected: Connected,
    surface: &Arc<Mutex<RdpSurface>>,
    events: &UnboundedSender<RdpEvent>,
    wake_pending: &Arc<std::sync::atomic::AtomicBool>,
    input: &mut tokio::sync::mpsc::UnboundedReceiver<crate::RdpInput>,
    stop: &mut tokio::sync::oneshot::Receiver<()>,
    scale_percent: u32,
    carry: &mut Carry,
) -> Result<Ended, RdpError> {
    let Connected { result, mut framed, clipboard, folder_problem, drive } = connected;
    // A shared folder's backend finishes some requests later (a change
    // notification, a Windows operation that waits): its answers are
    // collected on a tick, as IronRDP's own client does.
    let mut drive_tick = drive.then(|| {
        let mut tick = tokio::time::interval(DRIVE_POLL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        tick
    });
    if let Some(problem) = folder_problem {
        let _ = events.send(RdpEvent::SharedFolderUnavailable(problem));
    }
    let mut keyboard_and_mouse = ironrdp_input::Database::new();
    let mut input_open = true;
    // A new connection's server knows nothing of this side's clipboard:
    // what was announced is announced again once its channel is ready.
    // (What queued while it was being made was already sifted by
    // `drop_stale_input`, before the connection was announced.)
    let mut local_pending = carry.clip_local.take();
    let mut scale_now = scale_percent;
    let mut logged_on_at: Option<tokio::time::Instant> = None;
    let (width, height) = (result.desktop_size.width, result.desktop_size.height);
    carry.current = Some(Wanted { width, height, scale_percent: scale_now });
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
    let wake = Waker { events, pending: wake_pending };
    wake.changed();
    // The graphics pipeline's clock: IronRDP's framed reader stamps each
    // read on a monotonic clock of its own (private), and the pipeline
    // compares against it; "now" is the last read's stamp plus the time
    // since that read.
    let mut clock: Option<(ironrdp_core::MonotonicInstant, std::time::Instant)> = None;
    // What arrived on the channels during a reactivation, read before
    // anything newer.
    let mut held: VecDeque<Pdu> = VecDeque::new();

    loop {
        // Not biased: input pending on every turn (a pointer in motion)
        // must not starve the reading, nor a busy screen the input.
        // tokio picks among the ready branches at random; a stop already
        // asked for wins first.
        if !matches!(stop.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Empty)) {
            return Ok(Ended::Stopped);
        }
        // A size waiting on a Display Control channel that may still open
        // is looked at again when its grace runs out, screen quiet or not.
        let grace_ends = logged_on_at.map(|at| at + DISPLAY_CONTROL_GRACE);
        // A decoder that returns pictures later (Media Foundation) is
        // asked for them on a short tick while it holds some.
        let gfx_pending = stage
            .get_dvc::<ironrdp_egfx::client::GraphicsPipelineClient>()
            .is_some_and(|gfx| gfx.processor().has_pending_decodes());
        let waiting_on_grace = carry.wanted.is_some()
            && stage.display_control_ready() == Some(false)
            && grace_ends.is_some_and(|end| tokio::time::Instant::now() < end);
        let step = tokio::select! {
            _ = &mut *stop => return Ok(Ended::Stopped),
            _ = tokio::time::sleep_until(grace_ends.unwrap_or_else(tokio::time::Instant::now)), if waiting_on_grace => {
                Step::Tick
            }
            _ = async {
                match drive_tick.as_mut() {
                    Some(tick) => {
                        tick.tick().await;
                    }
                    None => std::future::pending().await,
                }
            }, if drive_tick.is_some() => Step::Tick,
            _ = tokio::time::sleep(GFX_POLL), if gfx_pending => Step::Graphics,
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
            read = next_pdu(&mut framed, &mut held) => {
                let (action, payload) = read.map_err(read_error)?;
                Step::Pdu(action, payload)
            }
        };
        let outputs = match step {
            Step::Pdu(action, payload) => {
                if let Some(at) = framed.last_read_at() {
                    clock = Some((at, std::time::Instant::now()));
                }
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
            Step::Tick => Vec::new(),
            Step::Graphics => match clock {
                Some((at, then)) => stage
                    .poll_graphics_pipeline(&mut image, at.saturating_add(then.elapsed()))
                    .map_err(|e| RdpError::Session(e.to_string()))?,
                None => Vec::new(),
            },
            Step::Input(mut batch) => {
                // A resize and the local clipboard are requests to the
                // server, not input events: the last one asked wins.
                batch.retain_mut(|input| match input {
                    crate::RdpInput::Resize { width, height, scale_percent } => {
                        carry.wanted =
                            Some(Wanted { width: *width, height: *height, scale_percent: *scale_percent });
                        false
                    }
                    crate::RdpInput::LocalClipboard(text) => {
                        local_pending = Some(std::mem::take(text));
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

        // The graphics pipeline may have reset the output to another size
        // (its own resize, after a reactivation): the surface follows the
        // image before any damage is copied.
        if let Ok(mut s) = surface.lock()
            && (s.width(), s.height()) != (image.width(), image.height())
        {
            s.resize(image.width(), image.height());
            carry.current = Some(Wanted { width: image.width(), height: image.height(), scale_percent: scale_now });
        }
        let damage = stage.take_damage_regions();
        let mut drew = false;
        if !damage.is_empty() {
            copy_damage(surface, &image, damage.iter().map(region_of));
            drew = true;
        }

        for output in outputs {
            match output {
                ActiveStageOutput::ResponseFrame(frame) => write(&mut framed, &frame).await?,
                ActiveStageOutput::GraphicsUpdate(rect) => {
                    // The exact damage above already covers it; an update
                    // with none reported falls back to its bounding box.
                    if damage.is_empty() {
                        copy_damage(surface, &image, std::iter::once(region_of(&rect)));
                        drew = true;
                    }
                }
                ActiveStageOutput::PointerDefault => set_pointer(surface, PointerShape::Default, &mut drew),
                ActiveStageOutput::PointerHidden => set_pointer(surface, PointerShape::Hidden, &mut drew),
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
                    set_pointer(surface, shape, &mut drew);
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
                    return Ok(Ended::Closed(describe(&reason)));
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
                        logged_on_at.get_or_insert_with(tokio::time::Instant::now);
                        let _ = events.send(RdpEvent::LoggedOn);
                    }
                }
                ActiveStageOutput::SessionId(id) => tracing::debug!(id, "rdp: remote session id"),
                ActiveStageOutput::DeactivateAll => {
                    let reactivated = reactivate(&mut framed, &activation_factory, &mut stage, &mut held, stop).await?;
                    image = DecodedImage::new(PixelFormat::RgbA32, reactivated.width, reactivated.height);
                    refresh_rect_support = reactivated.refresh_rect_support;
                    suppress_output_support = reactivated.suppress_output_support;
                    if let Ok(mut s) = surface.lock() {
                        s.resize(reactivated.width, reactivated.height);
                    }
                    carry.current =
                        Some(Wanted { width: reactivated.width, height: reactivated.height, scale_percent: scale_now });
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
                // The cookie a reconnect presents to get this session back
                // (the server renews it at every connect and hourly: the
                // latest wins).
                ActiveStageOutput::AutoReconnectCookie(cookie) => {
                    tracing::debug!("rdp: auto-reconnect cookie received");
                    carry.cookie = Some(cookie);
                }
                // The server would not take the cookie back; the logon went
                // on with the credentials. A stale cookie is not presented
                // again.
                ActiveStageOutput::AutoReconnectFailed => {
                    tracing::info!("rdp: the server did not take the auto-reconnect cookie");
                    carry.cookie = None;
                }
                ActiveStageOutput::LogonErrors(errors) => tracing::debug!(?errors, "rdp: logon error notification"),
                ActiveStageOutput::ServerRedirection(_) => return Err(RdpError::Redirected),
            }
        }
        // The shared folder's late answers.
        if drive {
            let messages = match stage.get_svc_processor_mut::<ironrdp_rdpdr::Rdpdr>() {
                Some(rdpdr) => rdpdr.poll_deferred_messages().map_err(|e| RdpError::Session(format!("drive: {e}")))?,
                None => Vec::new(),
            };
            if !messages.is_empty() {
                let frame = stage
                    .process_svc_messages_by_name(&ironrdp_rdpdr::Rdpdr::NAME, messages)
                    .map_err(|e| RdpError::Session(e.to_string()))?;
                write(&mut framed, &frame).await?;
            }
        }
        // The clipboard: what the channel reported, then the local text
        // handed in, once the channel is ready for it.
        if let Some(news) = &clipboard {
            while let Ok(news) = news.try_recv() {
                clip_news(news, &mut stage, &mut framed, carry, &mut local_pending, events).await?;
            }
            if clip_ready(&mut stage)
                && let Some(text) = local_pending.take()
            {
                clip_offer(text, &mut stage, &mut framed, carry).await?;
            }
        }
        // Ask for the pane's size once the channel can carry it (its
        // capabilities arrive after activation). The server answers with a
        // deactivation and reactivation at the new size, handled above. A
        // server with no Display Control gets the size by a reconnect,
        // once its grace after the logon has run out.
        if let Some(wanted) = carry.wanted {
            let current = Wanted { width: image.width(), height: image.height(), scale_percent: scale_now };
            if wanted == current {
                carry.wanted = None;
            } else {
                match stage.display_control_ready() {
                    Some(true) => {
                        carry.wanted = None;
                        let (width, height) = (wanted.width, wanted.height);
                        let scale = crate::config::desktop_scale(wanted.scale_percent);
                        match stage.encode_resize(u32::from(width), u32::from(height), Some(scale), None) {
                            Some(Ok(frame)) => {
                                write(&mut framed, &frame).await?;
                                scale_now = wanted.scale_percent;
                            }
                            Some(Err(error)) => {
                                tracing::warn!(%error, width, height, "rdp: the resize could not be encoded")
                            }
                            None => tracing::debug!(width, height, "rdp: resize not available"),
                        }
                    }
                    Some(false) if !grace_ends.is_some_and(|end| tokio::time::Instant::now() >= end) => {}
                    Some(false) | None => {
                        flush(&wake, drew);
                        tracing::info!(?wanted, "rdp: no Display Control; reconnecting at the new size");
                        return Ok(Ended::Resize);
                    }
                }
            }
        }
        flush(&wake, drew);
    }
}

/// One PDU, whole.
type Pdu = (ironrdp_pdu::Action, ironrdp_tokio::bytes::BytesMut);

/// The next PDU to process: one held during a reactivation, else one off
/// the wire. Taking a held one is done in a single poll, so a `select!`
/// that drops this future loses nothing.
async fn next_pdu(framed: &mut Framed, held: &mut VecDeque<Pdu>) -> std::io::Result<Pdu> {
    match held.pop_front() {
        Some(pdu) => Ok(pdu),
        None => framed.read_pdu().await,
    }
}

/// What woke the loop.
enum Step {
    Pdu(ironrdp_pdu::Action, ironrdp_tokio::bytes::BytesMut),
    Input(Vec<crate::RdpInput>),
    /// A deadline passed (the Display Control grace, the drive's poll).
    Tick,
    /// Time to collect the graphics pipeline's late pictures.
    Graphics,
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
/// The other channels (sound, clipboard, graphics) stay open meanwhile and
/// may speak at any point of it: the sequence only reads the I/O channel,
/// so what they send goes to `held`, for the session to read afterwards.
async fn reactivate(
    framed: &mut Framed,
    factory: &ConnectionActivationFactory,
    stage: &mut ActiveStage,
    held: &mut VecDeque<Pdu>,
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
            let (action, pdu) = tokio::select! {
                biased;
                _ = &mut *stop => return Err(RdpError::Stopped),
                read = framed.read_pdu() => read.map_err(read_error)?,
            };
            let expected = sequence
                .next_pdu_hint()
                .is_some_and(|hint| matches!(hint.find_size(&pdu), Ok(Some((true, _)))));
            if !expected {
                tracing::debug!("rdp: dropped an unexpected PDU during reactivation");
                continue;
            }
            if is_for_another_channel(&pdu, sequence.io_channel_id()) {
                held.push_back((action, pdu));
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

/// Whether a slow-path PDU carries data for a channel other than the I/O
/// one, where the activation's own messages travel.
fn is_for_another_channel(pdu: &[u8], io_channel_id: u16) -> bool {
    ironrdp_pdu::mcs::decode_send_data_indication(pdu).is_ok_and(|data| data.channel_id != io_channel_id)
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
    framed.write_all(frame).await.map_err(read_error)
}

/// A failed read or write: the network going away is
/// [`RdpError::Transport`] (a reconnect may cure it), bytes that do not
/// make a PDU are the session's fault.
fn read_error(error: std::io::Error) -> RdpError {
    if crate::connect::is_network(&error) {
        RdpError::Transport(error.to_string())
    } else {
        RdpError::Session(error.to_string())
    }
}

fn describe(reason: &GracefulDisconnectReason) -> String {
    reason.description()
}


/// Whether the clipboard channel is up and has said what it can do.
fn clip_ready(stage: &mut ActiveStage) -> bool {
    stage.get_svc_processor_mut::<CliprdrClient>().is_some_and(|c| c.is_ready())
}

/// Act on what the clipboard channel reported.
async fn clip_news(
    news: ClipNews,
    stage: &mut ActiveStage,
    framed: &mut Framed,
    carry: &mut Carry,
    local_pending: &mut Option<String>,
    events: &UnboundedSender<RdpEvent>,
) -> Result<(), RdpError> {
    match news {
        // The channel came up, or the server asks for this side's
        // formats: the text it should have, else an empty list (the
        // protocol wants one either way).
        ClipNews::AnnounceWanted => {
            let text = local_pending.take().or_else(|| carry.clip_local.clone());
            match text {
                Some(text) => {
                    carry.clip_local = None;
                    clip_offer(text, stage, framed, carry).await?;
                }
                None => clip_send(stage, framed, false, |c| c.initiate_copy(&[])).await?,
            }
        }
        // The server's clipboard is its own now: this side's text is no
        // longer there (the next hand-in announces it again), and text it
        // offers is fetched.
        ClipNews::RemoteCopied(text) => {
            carry.clip_local = None;
            if text {
                clip_send(stage, framed, true, |c| c.initiate_paste(ClipboardFormatId::CF_UNICODETEXT)).await?;
            }
        }
        ClipNews::DataRequested(format) => {
            let response = match (&carry.clip_local, format == ClipboardFormatId::CF_UNICODETEXT) {
                (Some(text), true) => FormatDataResponse::new_unicode_string(&to_wire(text)),
                _ => FormatDataResponse::new_error(),
            };
            clip_send(stage, framed, true, move |c| c.submit_format_data(response)).await?;
        }
        ClipNews::RemoteText(Some(text)) => {
            let text = from_wire(&text);
            if text.len() <= crate::clipboard::MAX_TEXT_BYTES {
                carry.clip_remote = Some(text.clone());
                let _ = events.send(RdpEvent::RemoteClipboard(text));
            }
        }
        ClipNews::RemoteText(None) => tracing::debug!("rdp: the desktop had no text to give"),
    }
    Ok(())
}

/// Announce `text` as this side's clipboard, unless the server has it
/// already (it announced it, or it came from the server).
async fn clip_offer(text: String, stage: &mut ActiveStage, framed: &mut Framed, carry: &mut Carry) -> Result<(), RdpError> {
    if text.len() > crate::clipboard::MAX_TEXT_BYTES
        || carry.clip_remote.as_deref() == Some(text.as_str())
        || carry.clip_local.as_deref() == Some(text.as_str())
    {
        return Ok(());
    }
    carry.clip_local = Some(text);
    carry.clip_remote = None;
    let formats = [ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)];
    clip_send(stage, framed, false, |c| c.initiate_copy(&formats)).await
}

/// Run one clipboard request and send what it encodes. `needs_ready`:
/// anything but a Format List (an announce) waits for the channel.
async fn clip_send(
    stage: &mut ActiveStage,
    framed: &mut Framed,
    needs_ready: bool,
    request: impl FnOnce(
        &mut CliprdrClient,
    ) -> ironrdp_pdu::PduResult<ironrdp_cliprdr::CliprdrSvcMessages<ironrdp_cliprdr::Client>>,
) -> Result<(), RdpError> {
    let Some(cliprdr) = stage.get_svc_processor_mut::<CliprdrClient>() else {
        return Ok(());
    };
    // The first Format List is what makes the channel ready (it goes
    // with the capabilities); everything else waits for that.
    if needs_ready && !cliprdr.is_ready() {
        return Ok(());
    }
    let messages = request(cliprdr).map_err(|e| RdpError::Session(format!("clipboard: {e}")))?;
    let frame = stage.process_svc_processor_messages(messages).map_err(|e| RdpError::Session(e.to_string()))?;
    write(framed, &frame).await
}

/// Text as the desktop's clipboard holds it: CRLF line ends.
fn to_wire(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

/// Text from the desktop as this machine's clipboard should hold it:
/// Windows keeps CRLF, the others take LF.
fn from_wire(text: &str) -> String {
    if cfg!(windows) { text.to_owned() } else { text.replace("\r\n", "\n") }
}

#[cfg(test)]
mod reactivation_tests {
    use ironrdp_pdu::mcs::{McsMessage, SendDataIndication};
    use ironrdp_pdu::x224::X224;

    fn data_on(channel_id: u16) -> Vec<u8> {
        let data = SendDataIndication { initiator_id: 1002, channel_id, user_data: vec![7, 0, 0, 0].into() };
        ironrdp_core::encode_vec(&X224(McsMessage::SendDataIndication(data))).unwrap()
    }

    #[test]
    fn only_what_another_channel_carries_is_held() {
        assert!(super::is_for_another_channel(&data_on(1004), 1003));
        assert!(!super::is_for_another_channel(&data_on(1003), 1003));
        // Not channel data at all: left to the sequence, which reports it.
        assert!(!super::is_for_another_channel(&[3, 0, 0, 4], 1003));
    }

    #[tokio::test]
    async fn a_held_pdu_is_read_before_the_wire() {
        use tokio::io::AsyncWriteExt as _;
        let (ours, mut theirs) = tokio::io::duplex(1024);
        let mut framed = crate::connect::Framed::new(Box::new(ours) as Box<_>);
        theirs.write_all(&data_on(1003)).await.unwrap();
        let mut held = [(ironrdp_pdu::Action::X224, data_on(1004).as_slice().into())].into();
        let mut channels = Vec::new();
        for _ in 0..2 {
            let (_, pdu) = super::next_pdu(&mut framed, &mut held).await.unwrap();
            channels.push(ironrdp_pdu::mcs::decode_send_data_indication(&pdu).unwrap().channel_id);
        }
        assert_eq!(channels, [1004, 1003]);
    }
}

#[cfg(test)]
mod clip_tests {
    #[test]
    fn line_ends_cross_as_each_side_writes_them() {
        assert_eq!(super::to_wire("a\nb\r\nc"), "a\r\nb\r\nc");
        if !cfg!(windows) {
            assert_eq!(super::from_wire("a\r\nb"), "a\nb");
        }
    }
}
