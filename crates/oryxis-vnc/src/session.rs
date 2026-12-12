//! A session past its handshake: one task reads the server (and paints
//! the surface as it reads), the session loop writes what the pane sends
//! and asks for the next update when one is done.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use oryxis_desktop::{DesktopEvent, DesktopInput, Surface};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;

use crate::decode::{self, BYTES_PER_PIXEL};
use crate::input::{self, Caps, Held};
use crate::{Connected, VncError, wire};

/// What one connection of a session hands the next one.
#[derive(Debug, Default)]
pub(crate) struct Carry {
    /// The size the pane asked for and the server has not taken yet.
    pub wanted: Option<(u16, u16)>,
    /// The local text last handed in (announced again on a new
    /// connection), and the desktop's last text (never announced back).
    pub clip_local: Option<String>,
    pub clip_remote: Option<String>,
}

/// How a connection's run ended without an error.
#[derive(Debug)]
pub(crate) enum Ended {
    Stopped,
    /// The server sent the session to this host and port (ClientRedirect).
    Redirect { host: String, port: u16 },
}

/// What the reading task tells the session loop.
#[derive(Debug)]
enum News {
    /// A framebuffer update was read and painted; `drew` when any pixel or
    /// the pointer changed.
    UpdateDone { drew: bool },
    /// The desktop is this size now (DesktopSize, ExtendedDesktopSize).
    Size { width: u16, height: u16 },
    /// ExtendedDesktopSize said the screen layout: the server takes
    /// SetDesktopSize; its first screen's id and flags.
    Screen(u32, u32),
    QemuKeys,
    Clipboard(String),
    /// An Extended Clipboard message (the server takes UTF-8 text).
    Extended(crate::clipboard::Message),
    /// EndOfContinuousUpdates: the server takes them (first time), or it
    /// stopped pushing.
    EndOfContinuousUpdates,
    /// A server fence: its flags and payload.
    Fence { flags: u32, payload: Vec<u8> },
    /// Whether the server can exchange clipboard data now.
    ClipboardAvailable(bool),
    /// The server takes extended PointerEvents.
    ExtendedButtons,
    /// The server rang its bell.
    Bell,
    /// The server sends the session elsewhere.
    Redirect { host: String, port: u16 },
    /// QEMU said it streams sound; then a stream began, a block of it,
    /// the stream ended.
    QemuAudio,
    AudioBegin,
    Audio(Vec<u8>),
    AudioEnd,
    /// xvp: the server takes power requests up to this version (INIT),
    /// or refused one (FAIL).
    XvpInit(u8),
    XvpFailed,
    /// A file transfer message (UltraVNC's 7).
    Files(crate::files::Message),
    /// Whether the server is libvncserver (it said its identity, or the
    /// first update came without it): TightVNC 1.x's dialect.
    Libvnc(bool),
    /// The machine wants the pointer's motion (QEMU with no tablet), or
    /// its position again.
    RelativePointer(bool),
    /// The server's lock keys: bit 0 Scroll, 1 Num, 2 Caps.
    Leds(u8),
    /// Who repeats a held key: this client (true) or the server.
    KeyRepeat { client: bool },
}

/// The H.264 decoders a connection may use: how to make one, and one
/// already starting.
pub(crate) struct H264Start {
    pub factory: Option<oryxis_desktop::h264::H264Factory>,
    pub warm: Option<tokio::task::JoinHandle<Option<Box<dyn oryxis_desktop::h264::H264Decoder>>>>,
}

impl H264Start {
    #[cfg(test)]
    pub(crate) fn none() -> Self {
        Self { factory: None, warm: None }
    }
}

/// How long a decoder may take to start before the connection goes on
/// without H.264 (past Media Foundation's own start limit, so it only
/// bounds a start that never returns).
const H264_START: std::time::Duration = std::time::Duration::from_secs(15);

/// The quiet after a bell that is told, during which more bells are not
/// (xterm's `bellSuppressTime` default): a Bell is one byte, and a
/// server ringing it in a loop must not turn into as many beeps.
pub(crate) const BELL_SUPPRESS: std::time::Duration = std::time::Duration::from_millis(200);

/// Which of the server's bells are told: the first, then none until
/// [`BELL_SUPPRESS`] has passed since the last one told.
#[derive(Default)]
pub(crate) struct BellGate {
    last: Option<std::time::Instant>,
}

impl BellGate {
    /// A bell rang now: whether to tell it.
    pub(crate) fn rings(&mut self) -> bool {
        let now = std::time::Instant::now();
        if self.last.is_some_and(|last| now.duration_since(last) < BELL_SUPPRESS) {
            return false;
        }
        self.last = Some(now);
        true
    }
}

/// Where a session's output goes: the surface it paints, the events it
/// sends, and the flag that keeps a burst of updates to one wake-up.
pub(crate) struct Sink<'a> {
    pub surface: &'a Arc<Mutex<Surface>>,
    pub events: &'a UnboundedSender<DesktopEvent>,
    pub wake: &'a Arc<AtomicBool>,
}

/// Run one connection until the owner stops it or it fails.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run(
    connected: Connected,
    sink: Sink<'_>,
    input_rx: &mut UnboundedReceiver<DesktopInput>,
    stop: &mut oneshot::Receiver<()>,
    config: &crate::VncConfig,
    carry: &mut Carry,
    h264: &mut H264Start,
    files: &mut crate::files::Link,
) -> Result<Ended, VncError> {
    let mut connected = connected;
    // macOS Screen Sharing's own profile has a session of its own.
    if let Some(profile) = connected.apple.take() {
        return crate::apple::session::run(connected, profile, sink, input_rx, stop, config, carry).await;
    }
    let clipboard = config.clipboard;
    let encodings = config.encodings.as_deref();
    let Sink { surface, events, wake } = sink;
    let Connected { stream, width, height, ultra_files, tight_files, .. } = connected;
    // The server's file transfer, said to the owner's handle while this
    // connection lives (before the surface shows the desktop).
    let _published = files.publish(if let Some(server) = ultra_files {
        Some(match server {
            crate::files::ultra::Server::UltraVnc => crate::files::FileProtocol::UltraVnc,
            crate::files::ultra::Server::Other => crate::files::FileProtocol::UltraLibvnc,
        })
    } else {
        match tight_files {
            Some(crate::connect::TightFiles::V1) => Some(crate::files::FileProtocol::TightUnix),
            Some(crate::connect::TightFiles::V2) => Some(crate::files::FileProtocol::Tight2),
            None => None,
        }
    });
    if let Ok(mut s) = surface.lock()
        && (s.width(), s.height()) != (width, height)
    {
        s.resize(width, height);
    }
    let (read_half, mut writer) = tokio::io::split(stream);
    let mut caps = Caps::new(width, height);
    let mut held = Held::default();

    // H.264 is offered only with a decoder in hand (waited for, not
    // blocking the session's thread).
    let spare = match h264.warm.take() {
        Some(warm) => tokio::select! {
            biased;
            _ = &mut *stop => return Ok(Ended::Stopped),
            started = tokio::time::timeout(H264_START, warm) => match started {
                Ok(Ok(decoder)) => decoder,
                Ok(Err(error)) => {
                    tracing::warn!(%error, "vnc: starting the H.264 decoder failed");
                    None
                }
                Err(_) => {
                    tracing::warn!("vnc: the H.264 decoder did not start in time");
                    None
                }
            },
        },
        None => None,
    };
    let contexts = decode::h264::Contexts::new(h264.factory.clone().filter(|_| spare.is_some()), spare);

    // Our pixel format, the encodings, and the whole screen.
    let mut out = Vec::with_capacity(64);
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&decode::PIXEL_FORMAT);
    let wants_audio = config.audio || config.audio_tap.is_some();
    let default_encodings;
    let encodings = match encodings {
        Some(encodings) => encodings,
        None => {
            let mut list = decode::default_encodings(contexts.can_decode(), config.quality);
            // QEMU's sound, only when it is to be played.
            if wants_audio {
                list.push(decode::QEMU_AUDIO);
            }
            // UltraVNC then says its file transfer version (UTF-8 names).
            if ultra_files == Some(crate::files::ultra::Server::UltraVnc) {
                list.push(crate::files::ultra::PROTOCOL_VERSION_ENCODING);
            }
            // TightVNC 1.x's two servers differ on the wire: libvncserver
            // says who it is.
            if tight_files == Some(crate::connect::TightFiles::V1) {
                list.push(decode::SERVER_IDENTITY);
            }
            default_encodings = list;
            &default_encodings
        }
    };
    out.extend_from_slice(&[2, 0]);
    out.extend_from_slice(&(encodings.len() as u16).to_be_bytes());
    for encoding in encodings {
        out.extend_from_slice(&encoding.to_be_bytes());
    }
    input::update_request(&mut out, false, width, height);
    if clipboard && let Some(text) = &carry.clip_local {
        input::cut_text(&mut out, text);
    }
    writer.write_all(&out).await.map_err(write_error)?;

    let (news_tx, mut news_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut reader = AbortOnDrop(tokio::spawn(read_server(
        BufReader::with_capacity(64 * 1024, read_half),
        Arc::clone(surface),
        (width, height),
        config.tally.clone(),
        contexts,
        decode::zywrle_level(encodings),
        (ultra_files, tight_files),
        news_tx,
    )));
    let mut transfer = if ultra_files.is_some() {
        Some(crate::files::Transfer::Ultra(crate::files::ultra::Ultra::new()))
    } else {
        match tight_files {
            Some(crate::connect::TightFiles::V1) => Some(crate::files::Transfer::Tight1(crate::files::tight1::Tight1::new())),
            Some(crate::connect::TightFiles::V2) => Some(crate::files::Transfer::Tight2(crate::files::tight2::Tight2::new())),
            None => None,
        }
    };
    // A full update is asked for after a size change; incremental ones
    // otherwise.
    let mut full_next = false;
    // The server's Extended Clipboard capabilities, once it said them.
    let mut extended: Option<u32> = None;
    // The server pushes updates (continuous updates): no request per
    // update then.
    let mut continuous = false;
    // The server said it cannot take clipboard data now: nothing is sent
    // until it says it can (then the text this side holds is announced).
    let mut clipboard_open = true;
    // The server takes xvp power requests (it said XVP_INIT).
    let mut xvp = false;
    // The sound's player, once QEMU said it streams it.
    let mut player: Option<crate::audio::Player> = None;
    loop {
        let mut out = Vec::new();
        let uploading = transfer.as_ref().is_some_and(crate::files::Transfer::sending);
        let files_deadline = transfer.as_ref().and_then(crate::files::Transfer::deadline);
        tokio::select! {
            biased;
            _ = &mut *stop => return Ok(Ended::Stopped),
            news = news_rx.recv() => match news {
                Some(News::Files(message)) => {
                    if let Some(transfer) = &mut transfer {
                        transfer.message(message, &mut out);
                    }
                }
                Some(News::Libvnc(libvnc)) => {
                    if let Some(crate::files::Transfer::Tight1(tight)) = &mut transfer {
                        tight.set_unix(libvnc);
                        _published.set(Some(if libvnc {
                            crate::files::FileProtocol::TightUnix
                        } else {
                            crate::files::FileProtocol::TightWindows
                        }));
                    }
                }
                Some(News::UpdateDone { drew }) => {
                    if drew && !wake.swap(true, Ordering::AcqRel) {
                        let _ = events.send(DesktopEvent::Changed);
                    }
                    if !continuous {
                        input::update_request(&mut out, !std::mem::take(&mut full_next), caps.width, caps.height);
                    } else if std::mem::take(&mut full_next) {
                        // A new size: the whole of it, then pushed again.
                        input::update_request(&mut out, false, caps.width, caps.height);
                        input::continuous_updates(&mut out, true, caps.width, caps.height);
                    }
                }
                Some(News::EndOfContinuousUpdates) => {
                    if continuous {
                        // The server stopped pushing: back to asking.
                        continuous = false;
                        input::update_request(&mut out, true, caps.width, caps.height);
                    } else {
                        continuous = true;
                        if let Some(tally) = &config.tally {
                            tally.count(decode::CONTINUOUS_UPDATES);
                        }
                        input::continuous_updates(&mut out, true, caps.width, caps.height);
                    }
                }
                Some(News::ExtendedButtons) => caps.extended_buttons = true,
                Some(News::Bell) => {
                    let _ = events.send(DesktopEvent::Bell);
                }
                Some(News::Redirect { host, port }) => return Ok(Ended::Redirect { host, port }),
                Some(News::QemuAudio) => {
                    if wants_audio && player.is_none() {
                        let started = match &config.audio_tap {
                            Some(tap) => crate::audio::Player::tap(Arc::clone(tap)),
                            None => crate::audio::Player::device(),
                        };
                        started.start(&mut out);
                        player = Some(started);
                    }
                }
                Some(News::AudioBegin) => tracing::debug!("vnc: the machine's sound begins"),
                Some(News::Audio(samples)) => {
                    if let Some(player) = &mut player {
                        player.play(&samples);
                    }
                }
                Some(News::AudioEnd) => {
                    if let Some(player) = &mut player {
                        player.end();
                    }
                }
                Some(News::XvpInit(version)) => {
                    if version >= 1 && !xvp {
                        xvp = true;
                        let _ = events.send(DesktopEvent::PowerControl);
                    }
                }
                Some(News::XvpFailed) => {
                    let _ = events.send(DesktopEvent::PowerRefused);
                }
                Some(News::Leds(leds)) => caps.leds = Some(leds),
                Some(News::RelativePointer(relative)) => {
                    if caps.relative != relative {
                        caps.relative = relative;
                        let _ = events.send(DesktopEvent::RelativePointer(relative));
                    }
                }
                Some(News::KeyRepeat { client }) => caps.server_repeats = !client,
                Some(News::ClipboardAvailable(open)) => {
                    let reopened = open && !clipboard_open;
                    clipboard_open = open;
                    // The text this side holds, unless it came from the
                    // desktop.
                    let held = carry.clip_local.clone().filter(|text| carry.clip_remote.as_ref() != Some(text));
                    if reopened && clipboard && let Some(text) = held {
                        match extended {
                            Some(flags) if flags & crate::clipboard::NOTIFY != 0 => crate::clipboard::notify(&mut out, true),
                            Some(_) => crate::clipboard::provide(&mut out, &text),
                            None => input::cut_text(&mut out, &text),
                        }
                    }
                }
                Some(News::Fence { flags, payload }) => {
                    // Only a request is answered.
                    if flags & 0x8000_0000 != 0 {
                        if let Some(tally) = &config.tally {
                            tally.count(decode::FENCE);
                        }
                        input::fence_answer(&mut out, flags, &payload);
                    }
                }
                Some(News::Size { width, height }) => {
                    caps.width = width;
                    caps.height = height;
                    full_next = true;
                    if carry.wanted == Some((width, height)) {
                        carry.wanted = None;
                    }
                }
                Some(News::Screen(id, flags)) => {
                    let first = caps.screen.is_none();
                    caps.screen = Some((id, flags));
                    // A size the pane asked for before the server said it
                    // could take one.
                    if first && let Some((w, h)) = carry.wanted.filter(|w| *w != (caps.width, caps.height)) {
                        input::set_desktop_size(&mut out, w, h, (id, flags));
                    }
                }
                Some(News::QemuKeys) => caps.qemu_keys = true,
                Some(News::Clipboard(text)) => {
                    if clipboard && carry.clip_local.as_deref() != Some(text.as_str()) {
                        carry.clip_remote = Some(text.clone());
                        let _ = events.send(DesktopEvent::RemoteClipboard(text));
                    }
                }
                Some(News::Extended(message)) => {
                    use crate::clipboard::Message;
                    match message {
                        Message::Caps(flags) => {
                            extended = Some(flags);
                            if clipboard {
                                crate::clipboard::caps(&mut out, wire::MAX_CLIPBOARD);
                                // What this side already holds, announced.
                                if carry.clip_local.is_some() && flags & crate::clipboard::NOTIFY != 0 {
                                    crate::clipboard::notify(&mut out, true);
                                }
                            }
                        }
                        Message::Notify { text: true } if clipboard => crate::clipboard::request(&mut out),
                        Message::Notify { .. } => {}
                        Message::Request { text: true } if clipboard => {
                            crate::clipboard::provide(&mut out, carry.clip_local.as_deref().unwrap_or_default());
                        }
                        Message::Request { .. } => {}
                        Message::Peek => crate::clipboard::notify(&mut out, clipboard && carry.clip_local.is_some()),
                        Message::Provide(Some(text)) => {
                            if clipboard && carry.clip_local.as_deref() != Some(text.as_str()) {
                                carry.clip_remote = Some(text.clone());
                                let _ = events.send(DesktopEvent::RemoteClipboard(text));
                            }
                        }
                        Message::Provide(None) => {}
                    }
                }
                None => {
                    return Err(match (&mut reader.0).await {
                        Ok(Err(error)) => error,
                        Ok(Ok(())) => VncError::Transport("the server closed the connection".into()),
                        Err(join) => VncError::Session(format!("the reading task failed: {join}")),
                    });
                }
            },
            Some(job) = files.jobs.recv() => match &mut transfer {
                Some(transfer) => transfer.job(job, &mut out),
                None => job.fail(crate::files::FileError::Unavailable),
            },
            bytes = next_upload_bytes(&mut transfer), if uploading => {
                if let Some(transfer) = &mut transfer {
                    transfer.bytes(bytes, &mut out);
                }
            }
            _ = tokio::time::sleep_until(files_deadline.unwrap_or_else(tokio::time::Instant::now)), if files_deadline.is_some() => {
                if let Some(transfer) = &mut transfer {
                    transfer.tick(&mut out);
                }
            }
            input = input_rx.recv() => {
                // The pane is gone.
                let Some(first) = input else { return Ok(Ended::Stopped) };
                let mut batch = vec![first];
                while let Ok(more) = input_rx.try_recv() {
                    batch.push(more);
                }
                for input in batch {
                    match input {
                        DesktopInput::Resize { width, height, .. } => {
                            carry.wanted = Some((width, height));
                            if let Some(screen) = caps.screen
                                && (width, height) != (caps.width, caps.height)
                            {
                                input::set_desktop_size(&mut out, width, height, screen);
                            }
                        }
                        DesktopInput::LocalClipboard(text) => {
                            let echo = carry.clip_remote.as_deref() == Some(text.as_str());
                            let same = carry.clip_local.as_deref() == Some(text.as_str());
                            if clipboard && clipboard_open && !echo && !same {
                                match extended {
                                    // Announced; the server asks for it.
                                    Some(flags) if flags & crate::clipboard::NOTIFY != 0 => {
                                        crate::clipboard::notify(&mut out, true)
                                    }
                                    // Handed over at once.
                                    Some(_) => crate::clipboard::provide(&mut out, &text),
                                    None => input::cut_text(&mut out, &text),
                                }
                            }
                            carry.clip_local = Some(text);
                        }
                        // View only: what the keyboard and mouse do stays
                        // here.
                        DesktopInput::KeyPressed { .. }
                        | DesktopInput::KeyReleased { .. }
                        | DesktopInput::KeyRepeated { .. }
                        | DesktopInput::UnicodePressed(_)
                        | DesktopInput::UnicodeReleased(_)
                        | DesktopInput::MouseMove { .. }
                        | DesktopInput::MouseMotion { .. }
                        | DesktopInput::MouseButton { .. }
                        | DesktopInput::Wheel { .. }
                        | DesktopInput::SyncLocks { .. }
                        | DesktopInput::ReleaseAll
                            if config.view_only => {}
                        DesktopInput::Power(action) => {
                            if xvp {
                                input::xvp(&mut out, action);
                            } else {
                                tracing::warn!(?action, "vnc: a power request to a server that takes none");
                            }
                        }
                        other => held.encode(other, &mut caps, &mut out),
                    }
                }
            }
        }
        if !out.is_empty() {
            writer.write_all(&out).await.map_err(write_error)?;
        }
    }
}

/// The owner's next bytes of the upload under way (pending without one).
async fn next_upload_bytes(transfer: &mut Option<crate::files::Transfer>) -> Option<crate::files::Part> {
    match transfer {
        Some(transfer) => transfer.next_bytes().await,
        None => std::future::pending().await,
    }
}

/// The reading task, aborted however the connection's run ends (a write
/// error included), so it never outlives the connection holding the old
/// stream and the surface.
struct AbortOnDrop(tokio::task::JoinHandle<Result<(), VncError>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn write_error(error: std::io::Error) -> VncError {
    if crate::is_network_error(&error) {
        VncError::Transport(error.to_string())
    } else {
        VncError::Session(error.to_string())
    }
}

fn read_error(error: std::io::Error) -> VncError {
    if crate::is_network_error(&error) {
        VncError::Transport(error.to_string())
    } else {
        VncError::Protocol(error.to_string())
    }
}

/// Read the server until the connection ends, painting the surface.
/// What the reading task keeps from rectangle to rectangle: the
/// connection's zlib streams, and the desktop's size.
struct ReadState {
    size: (u16, u16),
    zlib: decode::inflate::Inflate,
    zrle: decode::inflate::Inflate,
    tight: decode::tight::Streams,
    zlibhex: decode::hextile::ZlibHex,
    jpeg: decode::jpeg::Tables,
    h264: decode::h264::Contexts,
    zywrle_level: u8,
    /// The last pointer shape and whether the server shows it (VMware
    /// Cursor State hides and shows it again).
    pointer: oryxis_desktop::PointerShape,
    pointer_hidden: bool,
    tally: Option<Arc<decode::Tally>>,
    /// TightVNC 1.x's file transfer is on, and whether the server is
    /// libvncserver (`None` until it said so, or two updates came without
    /// its identity; libvncserver's dialect is assumed meanwhile).
    tight_files: bool,
    libvnc: Option<bool>,
    /// Updates read so far.
    updates: u32,
}

#[allow(clippy::too_many_arguments)]
async fn read_server<R: AsyncRead + Unpin>(
    mut reader: R,
    surface: Arc<Mutex<Surface>>,
    size: (u16, u16),
    tally: Option<Arc<decode::Tally>>,
    h264: decode::h264::Contexts,
    zywrle_level: u8,
    (ultra_files, tight_files): (Option<crate::files::ultra::Server>, Option<crate::connect::TightFiles>),
    news: UnboundedSender<News>,
) -> Result<(), VncError> {
    let mut state = ReadState {
        size,
        zlib: Default::default(),
        zrle: Default::default(),
        tight: Default::default(),
        zlibhex: Default::default(),
        jpeg: Default::default(),
        h264,
        zywrle_level,
        pointer: Default::default(),
        pointer_hidden: false,
        tally,
        tight_files: tight_files == Some(crate::connect::TightFiles::V1),
        libvnc: None,
        updates: 0,
    };
    let mut bell = BellGate::default();
    loop {
        let kind = reader.read_u8().await.map_err(read_error)?;
        match kind {
            0 => {
                let drew = framebuffer_update(&mut reader, &surface, &mut state, &news).await?;
                // libvncserver says who it is in the first update after our
                // encodings (one may come before them): two without it, and
                // it is TightVNC 1.3.
                state.updates = state.updates.saturating_add(1);
                if state.tight_files && state.libvnc.is_none() && state.updates >= 2 {
                    state.libvnc = Some(false);
                    let _ = news.send(News::Libvnc(false));
                }
                if news.send(News::UpdateDone { drew }).is_err() {
                    return Ok(());
                }
            }
            // SetColourMapEntries: the format asked for is true colour, so
            // nothing a server sends here is used.
            1 => {
                wire::skip(&mut reader, 3).await.map_err(read_error)?;
                let count = reader.read_u16().await.map_err(read_error)?;
                wire::skip(&mut reader, usize::from(count) * 6).await.map_err(read_error)?;
            }
            2 => {
                if bell.rings() {
                    let _ = news.send(News::Bell);
                }
            }
            // QEMU's server message: only its audio submessage exists.
            255 => {
                let submessage = reader.read_u8().await.map_err(read_error)?;
                if submessage != 1 {
                    return Err(VncError::Protocol(format!("a QEMU server message of kind {submessage}")));
                }
                let operation = reader.read_u16().await.map_err(read_error)?;
                let said = match operation {
                    0 => News::AudioEnd,
                    1 => News::AudioBegin,
                    2 => {
                        let length = reader.read_u32().await.map_err(read_error)?;
                        // CHOSEN: 4 MiB, over a second of 8 channels at
                        // 192 kHz in 16 bits.
                        if length > 4 << 20 {
                            return Err(VncError::Protocol(format!("{length} bytes of sound in one message")));
                        }
                        News::Audio(wire::bytes(&mut reader, length as usize).await.map_err(read_error)?)
                    }
                    other => return Err(VncError::Protocol(format!("QEMU audio operation {other}"))),
                };
                let _ = news.send(said);
            }
            // xvp: padding, its version, the code (0 FAIL, 1 INIT).
            250 => {
                let mut message = [0u8; 3];
                reader.read_exact(&mut message).await.map_err(read_error)?;
                let _ = news.send(match message[2] {
                    1 => News::XvpInit(message[1]),
                    _ => News::XvpFailed,
                });
            }
            // ServerCutText: Latin-1 text (a negative length is the
            // Extended Clipboard, not offered yet: skipped whole).
            // ServerCutText: Latin-1 text, or (a negative length) an
            // Extended Clipboard message.
            3 => {
                wire::skip(&mut reader, 3).await.map_err(read_error)?;
                let len = reader.read_i32().await.map_err(read_error)?;
                let size = len.unsigned_abs();
                if size > wire::MAX_CLIPBOARD {
                    return Err(VncError::Protocol(format!("clipboard text of {size} bytes")));
                }
                let bytes = wire::bytes(&mut reader, size as usize).await.map_err(read_error)?;
                if len >= 0 {
                    let text: String = bytes.iter().map(|b| char::from(*b)).collect();
                    let _ = news.send(News::Clipboard(text));
                } else {
                    match crate::clipboard::parse(&bytes, wire::MAX_CLIPBOARD as usize) {
                        Ok(message) => {
                            let _ = news.send(News::Extended(message));
                        }
                        Err(what) => tracing::info!("vnc: an extended clipboard message was not read: {what}"),
                    }
                }
            }
            // EndOfContinuousUpdates.
            150 => {
                let _ = news.send(News::EndOfContinuousUpdates);
            }
            // ServerFence: flags and a payload of at most 64 bytes.
            248 => {
                wire::skip(&mut reader, 3).await.map_err(read_error)?;
                let flags = reader.read_u32().await.map_err(read_error)?;
                let len = reader.read_u8().await.map_err(read_error)?;
                if len > 64 {
                    return Err(VncError::Protocol(format!("a fence payload of {len} bytes")));
                }
                let payload = wire::bytes(&mut reader, usize::from(len)).await.map_err(read_error)?;
                let _ = news.send(News::Fence { flags, payload });
            }
            crate::files::ultra::MESSAGE if let Some(server) = ultra_files => {
                let message = crate::files::ultra::read(&mut reader, server).await.map_err(read_error)?;
                let _ = news.send(News::Files(crate::files::Message::Ultra(message)));
            }
            crate::files::tight2::PREFIX if tight_files == Some(crate::connect::TightFiles::V2) => {
                let message = crate::files::tight2::read(&mut reader).await.map_err(read_error)?;
                let _ = news.send(News::Files(crate::files::Message::Tight2(message)));
            }
            crate::files::tight1::LIST_DATA..=crate::files::tight1::DOWNLOAD_FAILED
                if tight_files == Some(crate::connect::TightFiles::V1) =>
            {
                let libvnc = state.libvnc.unwrap_or(true);
                let message = crate::files::tight1::read(&mut reader, kind, libvnc).await.map_err(read_error)?;
                let _ = news.send(News::Files(crate::files::Message::Tight1(message)));
            }
            other => return Err(VncError::Protocol(format!("unknown server message {other}"))),
        }
    }
}

/// One FramebufferUpdate (RFC 6143 7.6.1): its rectangles, painted as
/// they arrive. Whether anything changed.
async fn framebuffer_update<R: AsyncRead + Unpin>(
    reader: &mut R,
    surface: &Arc<Mutex<Surface>>,
    state: &mut ReadState,
    news: &UnboundedSender<News>,
) -> Result<bool, VncError> {
    wire::skip(reader, 1).await.map_err(read_error)?;
    let count = reader.read_u16().await.map_err(read_error)?;
    let mut drew = false;
    for _ in 0..count {
        let x = reader.read_u16().await.map_err(read_error)?;
        let y = reader.read_u16().await.map_err(read_error)?;
        let w = reader.read_u16().await.map_err(read_error)?;
        let h = reader.read_u16().await.map_err(read_error)?;
        let encoding = reader.read_i32().await.map_err(read_error)?;
        let pixels = usize::from(w) * usize::from(h);
        let (fw, fh) = state.size;
        // A pixel rectangle lies whole inside the framebuffer: the
        // allocation for it is then bounded by the desktop's own size.
        let outside = || VncError::Protocol(format!("a {w}x{h} rectangle at {x},{y} outside the {fw}x{fh} desktop"));
        let pixel_rect = decode::is_pixel_encoding(encoding);
        if pixel_rect && !decode::inside(x, y, w, h, fw, fh) {
            return Err(outside());
        }
        if let Some(tally) = &state.tally {
            tally.count(encoding);
        }
        let decoded = match encoding {
            decode::RRE => Some(decode::rre::decode(reader, w, h).await),
            decode::HEXTILE => Some(decode::hextile::decode(reader, w, h).await),
            decode::ZLIB => Some(decode::zlib::decode(reader, w, h, &mut state.zlib).await),
            decode::TRLE => Some(decode::trle::decode(reader, w, h, decode::trle::Flavour::Trle).await),
            decode::ZRLE => Some(decode::trle::zrle(reader, w, h, &mut state.zrle).await),
            // The ZRLE stream, shared (rfbproto: ZYWRLE is ZRLE's).
            decode::ZYWRLE => Some(decode::trle::zywrle(reader, w, h, &mut state.zrle, state.zywrle_level).await),
            decode::CORRE => Some(decode::rre::decode_corre(reader, w, h).await),
            decode::ZLIBHEX => Some(decode::hextile::decode_zlibhex(reader, w, h, &mut state.zlibhex).await),
            decode::JPEG => Some(decode::jpeg::decode(reader, w, h, &mut state.jpeg).await),
            decode::TIGHT | decode::TIGHT_PNG => Some({
                let flavour = if encoding == decode::TIGHT_PNG { decode::tight::Flavour::Png } else { decode::tight::Flavour::Tight };
                decode::tight::decode(reader, w, h, &mut state.tight, flavour).await
            }.map(|(rect, kind)| {
                if let Some(tally) = &state.tally {
                    tally.count(kind);
                }
                rect
            })),
            _ => None,
        };
        if let Some(decoded) = decoded {
            let rect = decoded.map_err(read_error)?;
            paint(surface, |s| s.write_rect(x, y, w, h, &rect.rgba));
            drew = true;
            continue;
        }
        let size = &mut state.size;
        match encoding {
            decode::RAW => {
                let rgba = wire::bytes(reader, pixels * BYTES_PER_PIXEL).await.map_err(read_error)?;
                paint(surface, |s| s.write_rect(x, y, w, h, &rgba));
                drew = true;
            }
            decode::ULTRA => {
                if let Some(rect) = decode::ultra::ultra(reader, w, h).await.map_err(read_error)? {
                    paint(surface, |s| s.write_rect(x, y, w, h, &rect.rgba));
                    drew = true;
                }
            }
            decode::ULTRA2 => {
                let rect = decode::ultra::ultra2(reader, w, h).await.map_err(read_error)?;
                paint(surface, |s| s.write_rect(x, y, w, h, &rect.rgba));
                drew = true;
            }
            decode::ULTRA_ZIP => {
                for (sx, sy, rect) in decode::ultra::ultra_zip(reader, (x, y, w), (fw, fh)).await.map_err(read_error)? {
                    let (sw, sh) = (rect.w as u16, rect.h as u16);
                    paint(surface, |s| s.write_rect(sx, sy, sw, sh, &rect.rgba));
                    drew = true;
                }
            }
            decode::OPEN_H264 => {
                if let Some(picture) = state.h264.read(reader, (x, y, w, h), (fw, fh)).await.map_err(read_error)? {
                    let (pw, ph) = (picture.w as u16, picture.h as u16);
                    paint(surface, |s| s.write_rect(x, y, pw, ph, &picture.rgba));
                    drew = true;
                }
            }
            decode::COPY_RECT => {
                let src_x = reader.read_u16().await.map_err(read_error)?;
                let src_y = reader.read_u16().await.map_err(read_error)?;
                if !decode::inside(src_x, src_y, w, h, fw, fh) {
                    return Err(outside());
                }
                paint(surface, |s| s.copy_within(src_x, src_y, x, y, w, h));
                drew = true;
            }
            decode::CURSOR | decode::X_CURSOR | decode::CURSOR_WITH_ALPHA | decode::VMWARE_CURSOR => {
                let shape = decode::pointer::read(reader, encoding, (x, y, w, h)).await.map_err(read_error)?;
                state.pointer = shape.clone();
                if !state.pointer_hidden {
                    paint(surface, |s| s.set_pointer(shape));
                }
                drew = true;
            }
            decode::VMWARE_CURSOR_STATE => {
                let flags = reader.read_u16().await.map_err(read_error)?;
                state.pointer_hidden = flags & 1 == 0;
                let shape = if state.pointer_hidden { oryxis_desktop::PointerShape::Hidden } else { state.pointer.clone() };
                paint(surface, |s| s.set_pointer(shape));
                drew = true;
            }
            decode::EXTENDED_MOUSE_BUTTONS => {
                let _ = news.send(News::ExtendedButtons);
            }
            // The machine takes positions (x = 1) or motion (x = 0).
            decode::QEMU_POINTER_TYPE_CHANGE => {
                let _ = news.send(News::RelativePointer(x == 0));
            }
            decode::QEMU_LED_STATE => {
                let leds = reader.read_u8().await.map_err(read_error)?;
                let _ = news.send(News::Leds(leds & 0b111));
            }
            decode::VMWARE_LED_STATE => {
                let leds = reader.read_u32().await.map_err(read_error)?;
                let _ = news.send(News::Leds((leds & 0b111) as u8));
            }
            decode::KEYBOARD_LED_STATE => {
                // No payload: the header's x is the mask.
                let leds = u8::from(x & 256 != 0) | u8::from(x & 128 != 0) << 1 | u8::from(x & 2 != 0) << 2;
                let _ = news.send(News::Leds(leds));
            }
            decode::VMWARE_KEY_REPEAT => {
                let enabled = reader.read_u16().await.map_err(read_error)?;
                // Period and delay: the OS's own repeat stands for them.
                wire::skip(reader, 8).await.map_err(read_error)?;
                let _ = news.send(News::KeyRepeat { client: enabled == 1 });
            }
            decode::VMWARE_VM_STATE => {
                let flags = reader.read_u16().await.map_err(read_error)?;
                tracing::debug!(flags, "VMware virtual machine state");
            }
            decode::DESKTOP_SIZE => {
                if !decode::desktop_size_ok(w, h) {
                    return Err(VncError::Protocol(format!("a {w}x{h} desktop")));
                }
                *size = (w, h);
                resize(surface, w, h);
                let _ = news.send(News::Size { width: w, height: h });
                drew = true;
            }
            decode::EXTENDED_DESKTOP_SIZE => {
                // x is the reason, y the status; then the screens.
                let screens = reader.read_u8().await.map_err(read_error)?;
                wire::skip(reader, 3).await.map_err(read_error)?;
                // Id, position and size, flags.
                let mut first = None;
                for _ in 0..screens {
                    let id = reader.read_u32().await.map_err(read_error)?;
                    wire::skip(reader, 8).await.map_err(read_error)?;
                    let flags = reader.read_u32().await.map_err(read_error)?;
                    first.get_or_insert((id, flags));
                }
                if y == 0 {
                    if !decode::desktop_size_ok(w, h) {
                        return Err(VncError::Protocol(format!("a {w}x{h} desktop")));
                    }
                    if *size != (w, h) {
                        *size = (w, h);
                        resize(surface, w, h);
                        let _ = news.send(News::Size { width: w, height: h });
                        drew = true;
                    }
                }
                if let Some((id, flags)) = first {
                    let _ = news.send(News::Screen(id, flags));
                }
            }
            decode::LAST_RECT => break,
            decode::QEMU_EXTENDED_KEY => {
                let _ = news.send(News::QemuKeys);
            }
            decode::QEMU_AUDIO => {
                let _ = news.send(News::QemuAudio);
            }
            // TigerVNC's layout (its Java viewer, the reference): the port,
            // the host, and the X.509 subject the server expects there
            // (read, not used: the reference does not either; the new
            // endpoint's certificate is judged as its own). The rest of
            // this update is not read: the connection is over.
            decode::CLIENT_REDIRECT => {
                if (x, y, w, h) != (0, 0, 0, 0) {
                    return Err(VncError::Protocol("a ClientRedirect with a position or size".into()));
                }
                let port = reader.read_u16().await.map_err(read_error)?;
                let host = wire::sized(reader, 255).await.map_err(read_error)?;
                let _subject = wire::sized(reader, 4096).await.map_err(read_error)?;
                let host = String::from_utf8(host).map_err(|_| VncError::Protocol("a ClientRedirect host that is not UTF-8".into()))?;
                if host.trim().is_empty() || port == 0 {
                    return Err(VncError::Protocol("a ClientRedirect without a host or port".into()));
                }
                let _ = news.send(News::Redirect { host, port });
                // Nothing after it is read: the session ends this
                // connection and aborts this task.
                std::future::pending::<()>().await;
                return Ok(drew);
            }
            decode::CLIPBOARD_AVAILABILITY => {
                let available = reader.read_u8().await.map_err(read_error)?;
                if available <= 1 {
                    let _ = news.send(News::ClipboardAvailable(available == 1));
                }
            }
            decode::DESKTOP_NAME => {
                let _ = wire::text(reader).await.map_err(read_error)?;
            }
            // The text's length is the rectangle's width.
            decode::SERVER_IDENTITY => {
                let text = wire::bytes(reader, usize::from(w)).await.map_err(read_error)?;
                let libvnc = text.windows(12).any(|t| t == b"LibVNCServer");
                tracing::debug!(identity = %wire::latin1_or_utf8(&text), "vnc: the server's identity");
                if state.tight_files && state.libvnc != Some(libvnc) {
                    state.libvnc = Some(libvnc);
                    let _ = news.send(News::Libvnc(libvnc));
                }
            }
            other => return Err(VncError::Protocol(format!("an encoding that was not asked for ({other})"))),
        }
    }
    Ok(drew)
}

fn paint(surface: &Arc<Mutex<Surface>>, draw: impl FnOnce(&mut Surface)) {
    if let Ok(mut s) = surface.lock() {
        draw(&mut s);
    }
}

fn resize(surface: &Arc<Mutex<Surface>>, width: u16, height: u16) {
    paint(surface, |s| s.resize(width, height));
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::DuplexStream;

    use super::*;

    /// The client's messages, read by the test playing the server: the
    /// texts of its ClientCutText messages, every other message skipped.
    async fn next_cut_text(server: &mut DuplexStream) -> String {
        loop {
            match server.read_u8().await.unwrap() {
                3 => {
                    let mut rest = [0u8; 9];
                    server.read_exact(&mut rest).await.unwrap();
                }
                6 => {
                    let mut pad = [0u8; 3];
                    server.read_exact(&mut pad).await.unwrap();
                    let len = server.read_u32().await.unwrap() as usize;
                    let mut text = vec![0u8; len];
                    server.read_exact(&mut text).await.unwrap();
                    return String::from_utf8(text).unwrap();
                }
                other => panic!("a client message of type {other} in this test"),
            }
        }
    }

    /// A FramebufferUpdate holding one ClipboardAvailability rectangle.
    async fn availability(server: &mut DuplexStream, available: bool) {
        let mut update = vec![0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0];
        update.extend_from_slice(&decode::CLIPBOARD_AVAILABILITY.to_be_bytes());
        update.push(u8::from(available));
        server.write_all(&update).await.unwrap();
    }

    /// The session against a test playing the server, past its opening
    /// messages (pixel format, encodings, the first request).
    async fn session() -> (DuplexStream, UnboundedSender<DesktopInput>, oneshot::Sender<()>) {
        let started = session_with((64, 32), H264Start::none()).await;
        (started.server, started.input, started.stop)
    }

    /// A session against a test playing the server, past its opening
    /// messages; what it announced, and the surface it paints.
    struct Started {
        server: DuplexStream,
        input: UnboundedSender<DesktopInput>,
        stop: oneshot::Sender<()>,
        surface: Arc<Mutex<Surface>>,
        encodings: Vec<i32>,
        events: tokio::sync::mpsc::UnboundedReceiver<DesktopEvent>,
    }

    async fn session_with(size: (u16, u16), h264: H264Start) -> Started {
        session_configured(size, h264, |_| {}).await
    }

    async fn session_configured(
        (width, height): (u16, u16),
        mut h264: H264Start,
        configure: impl FnOnce(&mut crate::VncConfig) + Send + 'static,
    ) -> Started {
        let (client, mut server) = tokio::io::duplex(1 << 16);
        let connected = Connected { stream: Box::new(client), width, height, name: String::new(), apple: None, ultra_files: None, tight_files: None };
        let (input_tx, mut input_rx) = tokio::sync::mpsc::unbounded_channel();
        let (stop_tx, mut stop_rx) = oneshot::channel();
        let surface = Arc::new(Mutex::new(Surface::new(width, height)));
        let painted = Arc::clone(&surface);
        let (events, events_rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            let wake = Arc::new(AtomicBool::new(false));
            let mut config = crate::VncConfig {
                server_name: String::new(),
                username: String::new(),
                xvp_target: String::new(),
                password: oryxis_desktop::Password::new(""),
                shared: true,
                apple_profile: true,
                clipboard: true,
                reconnect: oryxis_desktop::ReconnectPolicy::default(),
                encodings: None,
                security: None,
                require_tls: false,
                openh264_library: None,
                quality: Default::default(),
                view_only: false,
                audio: false,
                audio_tap: None,
                tally: None,
            };
            configure(&mut config);
            let mut carry = Carry::default();
            let sink = Sink { surface: &painted, events: &events, wake: &wake };
            let (_files, mut link) = crate::files::Link::new();
            let _ = run(connected, sink, &mut input_rx, &mut stop_rx, &config, &mut carry, &mut h264, &mut link).await;
        });
        // SetPixelFormat (20), SetEncodings (4 + 4 each), the request (10).
        let mut head = [0u8; 24];
        server.read_exact(&mut head).await.unwrap();
        let count = usize::from(u16::from_be_bytes([head[22], head[23]]));
        let mut rest = vec![0u8; count * 4 + 10];
        server.read_exact(&mut rest).await.unwrap();
        let encodings = rest[..count * 4].chunks(4).map(|e| i32::from_be_bytes([e[0], e[1], e[2], e[3]])).collect();
        Started { server, input: input_tx, stop: stop_tx, surface, encodings, events: events_rx }
    }

    /// Nothing from the client for a while (a text held back).
    async fn silent(server: &mut DuplexStream) {
        // The update's answer (a request) comes first; anything after it
        // within the wait is a message the test did not expect.
        let mut request = [0u8; 10];
        server.read_exact(&mut request).await.unwrap();
        assert_eq!(request[0], 3);
        let mut byte = [0u8; 1];
        let read = tokio::time::timeout(Duration::from_millis(300), server.read(&mut byte)).await;
        assert!(read.is_err(), "the client sent {byte:?} while it should hold its text");
    }

    #[tokio::test]
    async fn a_text_waits_while_the_server_cannot_take_it_and_goes_when_it_can() {
        let (mut server, input, _stop) = session().await;
        availability(&mut server, false).await;
        let mut request = [0u8; 10];
        server.read_exact(&mut request).await.unwrap();
        input.send(DesktopInput::LocalClipboard("held here".into())).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut byte = [0u8; 1];
        assert!(tokio::time::timeout(Duration::from_millis(200), server.read(&mut byte)).await.is_err());
        availability(&mut server, true).await;
        assert_eq!(next_cut_text(&mut server).await, "held here");
    }

    #[tokio::test]
    async fn a_text_from_the_desktop_is_not_announced_back_when_the_clipboard_opens() {
        let (mut server, input, _stop) = session().await;
        // ServerCutText "remote", then closed.
        let mut cut = vec![3, 0, 0, 0];
        cut.extend_from_slice(&6u32.to_be_bytes());
        cut.extend_from_slice(b"remote");
        server.write_all(&cut).await.unwrap();
        availability(&mut server, false).await;
        let mut request = [0u8; 10];
        server.read_exact(&mut request).await.unwrap();
        // The app wrote it locally and hands it back in.
        input.send(DesktopInput::LocalClipboard("remote".into())).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        availability(&mut server, true).await;
        silent(&mut server).await;
    }

    /// Open H.264 through Cisco's real decoder, on frames x264 made
    /// (`tests/assets`): a 64x48 picture of four 32x24 blocks in MID tones
    /// (saturated primaries clip to themselves under any matrix, so they
    /// prove nothing), its YUV planes computed exactly (BT.709 full range,
    /// and BT.601 limited) and encoded baseline at QP 2 with
    ///
    /// ```text
    /// ffmpeg -f rawvideo -pix_fmt yuv420p -s 64x48 -i q709full.yuv \
    ///   -c:v libx264 -profile:v baseline -preset veryslow -qp 2 \
    ///   -x264-params scenecut=0 -g 50 \
    ///   -colorspace bt709 -color_range pc -color_primaries bt709 -color_trc bt709 \
    ///   -bsf:v h264_metadata=aud=remove q709full.h264
    /// ```
    ///
    /// `q601limited.h264` the same tagged `bt470bg` / `tv` / `bt470bg` /
    /// `smpte170m`; `two709full.h264` a flat grey frame then the blocks as
    /// a P frame, glued in one message. Read in the wrong matrix the first
    /// block is (200, 64, 33), not (200, 80, 40): the tolerance of 4 tells.
    #[tokio::test]
    #[ignore = "needs Cisco's OpenH264: ORYXIS_OPENH264_LIBRARY"]
    async fn open_h264_pictures_decode_in_their_own_colour_cropped_to_their_rectangle() {
        let library = std::path::PathBuf::from(std::env::var_os("ORYXIS_OPENH264_LIBRARY").expect("the OpenH264 library"));
        let factory = oryxis_desktop::h264::decoders(Some(&library)).expect("a decoder factory");
        let warm = {
            let factory = Arc::clone(&factory);
            tokio::task::spawn_blocking(move || factory())
        };
        let mut started = session_with((200, 64), H264Start { factory: Some(factory), warm: Some(warm) }).await;
        // Announced right after Tight and Tight PNG.
        let at = started.encodings.iter().position(|&e| e == decode::OPEN_H264).expect("H.264 announced");
        assert_eq!(started.encodings[at - 1], decode::TIGHT_PNG);

        let rect = |x: u16, w: u16, h: u16, data: &[u8]| {
            let mut out = Vec::new();
            for v in [x, 0, w, h] {
                out.extend_from_slice(&v.to_be_bytes());
            }
            out.extend_from_slice(&decode::OPEN_H264.to_be_bytes());
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(&0u32.to_be_bytes());
            out.extend_from_slice(data);
            out
        };
        let mut update = vec![0, 0, 0, 3];
        update.extend(rect(0, 64, 48, include_bytes!("../tests/assets/q709full.h264")));
        update.extend(rect(64, 64, 48, include_bytes!("../tests/assets/q601limited.h264")));
        // The two frames in one message, into a 40x30 rectangle: the P
        // frame's picture, its top left only.
        update.extend(rect(128, 40, 30, include_bytes!("../tests/assets/two709full.h264")));
        started.server.write_all(&update).await.unwrap();
        let mut request = [0u8; 10];
        started.server.read_exact(&mut request).await.unwrap();

        let surface = started.surface.lock().unwrap();
        let near = |at: (u16, u16), want: [u8; 3]| {
            let got = surface.pixel(at.0, at.1);
            let close = (0..3).all(|i| got[i].abs_diff(want[i]) <= 4);
            assert!(close, "at {at:?}: {got:?}, not near {want:?}");
        };
        for x in [0, 64] {
            near((x + 16, 12), [200, 80, 40]);
            near((x + 48, 12), [40, 160, 90]);
            near((x + 16, 36), [60, 70, 180]);
            near((x + 48, 36), [180, 180, 60]);
        }
        near((128 + 16, 12), [200, 80, 40]);
        near((128 + 36, 12), [40, 160, 90]);
        // Past the rectangle: untouched.
        assert_eq!(surface.pixel(128 + 45, 12), Surface::new(1, 1).pixel(0, 0));
        assert_eq!(surface.pixel(128 + 16, 40), Surface::new(1, 1).pixel(0, 0));
        drop(surface);
        let _ = started.stop.send(());
    }

    #[tokio::test]
    async fn libvncservers_lock_state_drives_the_lock_sync() {
        let mut started = session_with((64, 32), H264Start::none()).await;
        // Its KeyboardLedState: Caps Lock (mask 2) on, the rest off.
        let mut update = vec![0, 0, 0, 1, 0, 2, 0, 0, 0, 0, 0, 0];
        update.extend_from_slice(&decode::KEYBOARD_LED_STATE.to_be_bytes());
        started.server.write_all(&update).await.unwrap();
        let mut request = [0u8; 10];
        started.server.read_exact(&mut request).await.unwrap();
        // Here Caps Lock is off: one press and release of it.
        started.input.send(DesktopInput::SyncLocks { caps: false, num: false, scroll: false }).unwrap();
        let mut keys = [0u8; 16];
        started.server.read_exact(&mut keys).await.unwrap();
        assert_eq!(keys, [4, 1, 0, 0, 0, 0, 0xff, 0xe5, 4, 0, 0, 0, 0, 0, 0xff, 0xe5]);
        let _ = started.stop.send(());
    }

    #[tokio::test]
    async fn the_servers_bell_is_told_to_the_pane() {
        let mut started = session_with((64, 32), H264Start::none()).await;
        started.server.write_all(&[2]).await.unwrap();
        let heard = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match started.events.recv().await {
                    Some(DesktopEvent::Bell) => return true,
                    Some(_) => {}
                    None => return false,
                }
            }
        })
        .await;
        assert_eq!(heard, Ok(true));
        let _ = started.stop.send(());
    }

    #[tokio::test]
    async fn a_server_ringing_in_a_loop_is_told_once_per_quiet() {
        let mut started = session_with((64, 32), H264Start::none()).await;
        // A thousand bells at once, then a framebuffer update with no
        // rectangle so the session has read past them all.
        let mut burst = vec![2u8; 1000];
        burst.extend_from_slice(&[0, 0, 0, 0]);
        started.server.write_all(&burst).await.unwrap();
        let mut request = [0u8; 10];
        started.server.read_exact(&mut request).await.unwrap();
        let mut bells = 0;
        while let Ok(Some(event)) = tokio::time::timeout(Duration::from_millis(100), started.events.recv()).await {
            if event == DesktopEvent::Bell {
                bells += 1;
            }
        }
        assert_eq!(bells, 1);
        // Past the quiet, the next bell is told again.
        tokio::time::sleep(BELL_SUPPRESS).await;
        started.server.write_all(&[2]).await.unwrap();
        let heard = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match started.events.recv().await {
                    Some(DesktopEvent::Bell) => return true,
                    Some(_) => {}
                    None => return false,
                }
            }
        })
        .await;
        assert_eq!(heard, Ok(true));
        let _ = started.stop.send(());
    }

    #[tokio::test]
    async fn xvp_power_requests_go_once_the_server_takes_them() {
        let mut started = session_with((64, 32), H264Start::none()).await;
        assert!(started.encodings.contains(&decode::XVP));
        // Asked before the server said it takes them: nothing sent.
        started.input.send(DesktopInput::Power(oryxis_desktop::PowerAction::Reboot)).unwrap();
        let mut byte = [0u8; 1];
        assert!(tokio::time::timeout(Duration::from_millis(200), started.server.read(&mut byte)).await.is_err());
        // XVP_INIT, version 1: the pane hears it can ask.
        started.server.write_all(&[250, 0, 1, 1]).await.unwrap();
        let mut heard = false;
        while let Ok(Some(event)) = tokio::time::timeout(Duration::from_secs(5), started.events.recv()).await {
            if event == DesktopEvent::PowerControl {
                heard = true;
                break;
            }
        }
        assert!(heard);
        started.input.send(DesktopInput::Power(oryxis_desktop::PowerAction::Reset)).unwrap();
        let mut request = [0u8; 4];
        started.server.read_exact(&mut request).await.unwrap();
        assert_eq!(request, [250, 0, 1, 4]);
        // XVP_FAIL: told to the pane.
        started.server.write_all(&[250, 0, 1, 0]).await.unwrap();
        let mut refused = false;
        while let Ok(Some(event)) = tokio::time::timeout(Duration::from_secs(5), started.events.recv()).await {
            if event == DesktopEvent::PowerRefused {
                refused = true;
                break;
            }
        }
        assert!(refused);
        let _ = started.stop.send(());
    }

    #[tokio::test]
    async fn qemus_pointer_news_turns_positions_into_motion_and_back() {
        let mut started = session_with((64, 32), H264Start::none()).await;
        assert!(started.encodings.contains(&decode::QEMU_POINTER_TYPE_CHANGE));
        // QEMU's rectangle, as it sends it: x says absolute (1) or not
        // (0), the size is the desktop's (one past its edge at x = 1).
        let news = |absolute: u16| {
            let mut update = vec![0, 0, 0, 1];
            for v in [absolute, 0, 64, 32] {
                update.extend_from_slice(&v.to_be_bytes());
            }
            update.extend_from_slice(&decode::QEMU_POINTER_TYPE_CHANGE.to_be_bytes());
            update
        };
        let heard = |events: &mut tokio::sync::mpsc::UnboundedReceiver<DesktopEvent>| {
            let mut seen = None;
            while let Ok(event) = events.try_recv() {
                if let DesktopEvent::RelativePointer(relative) = event {
                    seen = Some(relative);
                }
            }
            seen
        };
        // Relative: a position is never sent, motion goes around 0x7FFF.
        started.server.write_all(&news(0)).await.unwrap();
        let mut request = [0u8; 10];
        started.server.read_exact(&mut request).await.unwrap();
        assert_eq!(request[0], 3);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(heard(&mut started.events), Some(true));
        started.input.send(DesktopInput::MouseMove { x: 3, y: 3 }).unwrap();
        started.input.send(DesktopInput::MouseMotion { dx: 2, dy: 1 }).unwrap();
        let mut event = [0u8; 6];
        started.server.read_exact(&mut event).await.unwrap();
        assert_eq!(event, [5, 0, 0x80, 0x01, 0x80, 0x00]);
        // Absolute again (the edge-overhanging rectangle does not end the
        // session): positions go, motion does not.
        started.server.write_all(&news(1)).await.unwrap();
        started.server.read_exact(&mut request).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(heard(&mut started.events), Some(false));
        started.input.send(DesktopInput::MouseMotion { dx: 2, dy: 1 }).unwrap();
        started.input.send(DesktopInput::MouseMove { x: 3, y: 4 }).unwrap();
        started.server.read_exact(&mut event).await.unwrap();
        assert_eq!(event, [5, 0, 0, 3, 0, 4]);
        // The same news twice is said once.
        started.server.write_all(&news(1)).await.unwrap();
        started.server.read_exact(&mut request).await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(heard(&mut started.events), None);
        let _ = started.stop.send(());
    }

    #[tokio::test]
    async fn view_only_keeps_the_keyboard_and_mouse_here() {
        let mut started = session_configured((64, 32), H264Start::none(), |c| c.view_only = true).await;
        started.input.send(DesktopInput::KeyPressed { code: 0x1e, extended: false, keysym: 0x61 }).unwrap();
        started.input.send(DesktopInput::MouseMove { x: 3, y: 3 }).unwrap();
        started.input.send(DesktopInput::MouseButton { button: oryxis_desktop::MouseButton::Left, pressed: true }).unwrap();
        // The clipboard still goes (its own switch).
        started.input.send(DesktopInput::LocalClipboard("here".into())).unwrap();
        let mut first = [0u8; 1];
        started.server.read_exact(&mut first).await.unwrap();
        assert_eq!(first[0], 6, "the first message is the clipboard's, no key or pointer before it");
        let _ = started.stop.send(());
    }

    #[tokio::test]
    async fn qemus_sound_is_asked_in_the_players_format_and_played() {
        let tap = Arc::new(Mutex::new(Vec::new()));
        let played = Arc::clone(&tap);
        let mut started = session_configured((64, 32), H264Start::none(), move |c| c.audio_tap = Some(played)).await;
        assert!(started.encodings.contains(&decode::QEMU_AUDIO));
        // QEMU's announce rectangle.
        let mut update = vec![0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0];
        update.extend_from_slice(&decode::QEMU_AUDIO.to_be_bytes());
        started.server.write_all(&update).await.unwrap();
        // SetFormat (S16, stereo, 48 kHz) and Enable, as the rectangle is
        // read; then the update's request.
        let mut asked = [0u8; 14];
        started.server.read_exact(&mut asked).await.unwrap();
        assert_eq!(asked, [255, 1, 0, 2, 3, 2, 0, 0, 0xbb, 0x80, 255, 1, 0, 0]);
        let mut request = [0u8; 10];
        started.server.read_exact(&mut request).await.unwrap();
        assert_eq!(request[0], 3);
        // A stream: begin, a block, end.
        let mut stream = vec![255, 1, 0, 1, 255, 1, 0, 2, 0, 0, 0, 4, 1, 2, 3, 4, 255, 1, 0, 0];
        stream.extend_from_slice(&[2]);
        started.server.write_all(&stream).await.unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tap.lock().unwrap().len() < 4 {
            assert!(tokio::time::Instant::now() < deadline, "the block was not played");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(*tap.lock().unwrap(), [1, 2, 3, 4]);
        let _ = started.stop.send(());
    }
}
