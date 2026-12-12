//! A session in macOS Screen Sharing's own profile, over the records
//! `connect` started: the pixel format and encodings Screen Sharing asks
//! for (MVS, Raw, the display descriptions, the session keys), no
//! incremental requests (the Mac pushes after AutoFBUpdate), a whole
//! screen asked for every second until every pixel has been drawn, and the
//! Mac's own messages (its pasteboard, state changes, displays). As
//! Remora's adapter (`apple.c`, GPL-3.0-or-later; see `super`).

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use oryxis_desktop::{DesktopEvent, DesktopInput, Region, Surface};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};
use tokio::sync::oneshot;

use super::mvs::{Mvs, MvsError, Picture};
use super::pasteboard;
use crate::input::{self, Caps, Held};
use crate::session::{Carry, Ended, Sink};
use crate::{VncError, wire};

/// 32-bit little-endian, blue in the low byte (red shifted 16): the format
/// Screen Sharing and Remora ask for, the only one measured.
const PIXEL_FORMAT: [u8; 16] = [32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0];

const RAW: i32 = 0;
const MVS: i32 = 1011;
/// DisplayInfo2: the Mac's displays and the one shown.
const DISPLAY_INFO: i32 = 1105;
/// DisplayInfo (the older form): read past.
const DISPLAY_LAYOUT: i32 = 1101;
/// The session keys: renewed keys are not taken.
const SESSION_KEYS: i32 = 1103;
const DESKTOP_SIZE: i32 = -223;
const EXTENDED_DESKTOP_SIZE: i32 = -308;

/// Screen Sharing's encodings, in its order.
const ENCODINGS: [i32; 6] = [MVS, RAW, DISPLAY_INFO, DESKTOP_SIZE, DISPLAY_LAYOUT, SESSION_KEYS];

/// How often a whole screen is asked for while some pixel was never drawn.
const BASELINE_RETRY: std::time::Duration = std::time::Duration::from_secs(1);

/// The largest MVS rectangle payload (Remora's bound).
const MAX_MVS: u32 = 64 * 1024 * 1024;

/// What the reading task tells the session loop.
#[derive(Debug)]
enum News {
    /// An update was read; whether anything was drawn, and whether every
    /// pixel has been drawn since the picture last started over.
    UpdateDone { drew: bool, baseline: bool },
    /// A partial update over pixels never drawn: the whole screen is
    /// asked for.
    FullRequest,
    /// The desktop is this size now (DesktopSize).
    Size { width: u16, height: u16 },
    /// The Mac described its displays: the first time, or again; the
    /// picture starts over, `resized` when its size changed.
    Display { first: bool, resized: bool, width: u16, height: u16 },
    Bell,
    /// The Mac's pasteboard changed.
    PasteboardChanged,
    /// A pasteboard sent: the request it answers, whether the Mac said it
    /// is not an answer, its text (`None`: none usable).
    Pasteboard { id: u32, not_an_answer: bool, text: Option<String> },
}

/// Run one connection in the Apple profile until the owner stops it or it
/// fails.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run(
    connected: crate::Connected,
    profile: super::Profile,
    sink: Sink<'_>,
    input_rx: &mut UnboundedReceiver<DesktopInput>,
    stop: &mut oneshot::Receiver<()>,
    config: &crate::VncConfig,
    carry: &mut Carry,
) -> Result<Ended, VncError> {
    let clipboard = config.clipboard;
    let Sink { surface, events, wake } = sink;
    let crate::Connected { stream, width, height, .. } = connected;
    if let Ok(mut s) = surface.lock()
        && (s.width(), s.height()) != (width, height)
    {
        s.resize(width, height);
    }
    let (read_half, mut writer) = tokio::io::split(stream);
    let mut caps = Caps::new(width, height);
    caps.apple = true;
    let mut held = Held::default();
    let mut asked = Asked::default();

    let mut out = Vec::with_capacity(128);
    // A change announced while the keys were awaited, fetched first.
    if clipboard && profile.clipboard_changed {
        asked.ask(&mut out);
    }
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&PIXEL_FORMAT);
    out.extend_from_slice(&[2, 0]);
    out.extend_from_slice(&(ENCODINGS.len() as u16).to_be_bytes());
    for encoding in ENCODINGS {
        out.extend_from_slice(&encoding.to_be_bytes());
    }
    input::update_request(&mut out, false, width, height);
    subscribe(&mut out, width, height);
    // What this side held on the last connection, unless the Mac's own
    // change is being fetched (it is newer).
    if clipboard
        && !asked.pending
        && let Some(text) = &carry.clip_local
        && carry.clip_remote.as_ref() != Some(text)
    {
        send_text(&mut out, text);
    }
    send(&mut writer, &out).await?;

    let (news_tx, mut news_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut reader = AbortOnDrop(tokio::spawn(read_server(
        BufReader::with_capacity(64 * 1024, read_half),
        Arc::clone(surface),
        (width, height),
        news_tx,
    )));
    // Every pixel drawn since the picture last started over.
    let mut baseline = false;
    let mut retry = tokio::time::interval_at(tokio::time::Instant::now() + BASELINE_RETRY, BASELINE_RETRY);
    retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let mut out = Vec::new();
        tokio::select! {
            biased;
            _ = &mut *stop => return Ok(Ended::Stopped),
            news = news_rx.recv() => match news {
                Some(News::UpdateDone { drew, baseline: whole }) => {
                    baseline = whole;
                    if drew && !wake.swap(true, Ordering::AcqRel) {
                        let _ = events.send(DesktopEvent::Changed);
                    }
                }
                Some(News::FullRequest) => input::update_request(&mut out, false, caps.width, caps.height),
                Some(News::Size { width, height }) => {
                    caps.width = width;
                    caps.height = height;
                    baseline = false;
                    input::update_request(&mut out, false, width, height);
                    subscribe(&mut out, width, height);
                }
                Some(News::Display { first, resized, width, height }) => {
                    caps.width = width;
                    caps.height = height;
                    baseline = false;
                    // A display change can stop the pushed pixels until a
                    // whole screen is asked for; the subscription is
                    // renewed at the size shown.
                    if !first {
                        input::update_request(&mut out, false, width, height);
                    }
                    if !first || resized {
                        subscribe(&mut out, width, height);
                    }
                }
                Some(News::Bell) => {
                    let _ = events.send(DesktopEvent::Bell);
                }
                Some(News::PasteboardChanged) => {
                    if clipboard {
                        asked.ask(&mut out);
                    }
                }
                Some(News::Pasteboard { id, not_an_answer, text }) => {
                    // Only the answer to the last request counts.
                    if asked.pending && id == asked.id && !not_an_answer {
                        asked.pending = false;
                        if let Some(text) = text
                            && clipboard
                            && carry.clip_local.as_deref() != Some(text.as_str())
                        {
                            carry.clip_remote = Some(text.clone());
                            let _ = events.send(DesktopEvent::RemoteClipboard(text));
                        }
                    }
                }
                None => {
                    return Err(match (&mut reader.0).await {
                        Ok(Err(error)) => error,
                        Ok(Ok(())) => VncError::Transport("the Mac closed the connection".into()),
                        Err(join) => VncError::Session(format!("the reading task failed: {join}")),
                    });
                }
            },
            _ = retry.tick(), if !baseline => input::update_request(&mut out, false, caps.width, caps.height),
            input = input_rx.recv() => {
                let Some(first) = input else { return Ok(Ended::Stopped) };
                let mut batch = vec![first];
                while let Ok(more) = input_rx.try_recv() {
                    batch.push(more);
                }
                for input in batch {
                    match input {
                        // The profile has no client resize: the Mac's
                        // display decides the size.
                        DesktopInput::Resize { .. } => {}
                        DesktopInput::LocalClipboard(text) => {
                            let echo = carry.clip_remote.as_deref() == Some(text.as_str());
                            let same = carry.clip_local.as_deref() == Some(text.as_str());
                            if clipboard && !echo && !same && send_text(&mut out, &text) {
                                // It replaces the Mac's pasteboard: an answer
                                // still in flight is older.
                                asked.pending = false;
                            }
                            carry.clip_local = Some(text);
                        }
                        DesktopInput::KeyPressed { .. }
                        | DesktopInput::KeyReleased { .. }
                        | DesktopInput::KeyRepeated { .. }
                        | DesktopInput::UnicodePressed(_)
                        | DesktopInput::UnicodeReleased(_)
                        | DesktopInput::MouseMove { .. }
                        | DesktopInput::MouseButton { .. }
                        | DesktopInput::Wheel { .. }
                        | DesktopInput::SyncLocks { .. }
                        | DesktopInput::ReleaseAll
                            if config.view_only => {}
                        DesktopInput::Power(action) => {
                            tracing::warn!(?action, "vnc: a power request to a Mac, which takes none");
                        }
                        other => held.encode(other, &mut caps, &mut out),
                    }
                }
            }
        }
        if !out.is_empty() {
            send(&mut writer, &out).await?;
        }
    }
}

/// The pasteboard request in flight: Screen Sharing's ids, from 1.
#[derive(Debug, Default)]
struct Asked {
    id: u32,
    pending: bool,
}

impl Asked {
    fn ask(&mut self, out: &mut Vec<u8>) {
        self.id = if self.id == u32::MAX { 1 } else { self.id + 1 };
        self.pending = true;
        pasteboard::request(out, self.id);
    }
}

/// Write and push it through the records (a record may wait in the layer
/// until the stream is flushed).
async fn send<W: tokio::io::AsyncWrite + Unpin>(writer: &mut W, out: &[u8]) -> Result<(), VncError> {
    writer.write_all(out).await.map_err(write_error)?;
    writer.flush().await.map_err(write_error)
}

/// The pasteboard item holding `text`; whether it went (it fits).
fn send_text(out: &mut Vec<u8>, text: &str) -> bool {
    let sent = pasteboard::item(out, text).is_some();
    if !sent {
        tracing::info!(bytes = text.len(), "vnc: a text too large for the Mac's pasteboard was not sent");
    }
    sent
}

/// AutoFBUpdate (0x09): the whole screen pushed as it changes (interval
/// 0, flags 1).
fn subscribe(out: &mut Vec<u8>, width: u16, height: u16) {
    out.extend_from_slice(&[9, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
}

fn write_error(error: std::io::Error) -> VncError {
    if crate::is_network_error(&error) {
        VncError::Transport(error.to_string())
    } else {
        VncError::Session(format!("writing to the Mac: {error}"))
    }
}

fn read_error(error: std::io::Error) -> VncError {
    if crate::is_network_error(&error) {
        VncError::Transport(error.to_string())
    } else {
        VncError::Protocol(error.to_string())
    }
}

struct AbortOnDrop(tokio::task::JoinHandle<Result<(), VncError>>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What the reading task keeps: the picture MVS draws from (RGBA, the
/// desktop's size), its decoder, and whether the Mac described its
/// displays yet.
struct ReadState {
    size: (u16, u16),
    picture: Vec<u8>,
    mvs: Mvs,
    displays_seen: bool,
}

impl ReadState {
    /// A new size: a new picture, nothing of it drawn yet.
    fn resize(&mut self, surface: &Arc<Mutex<Surface>>, width: u16, height: u16) {
        self.size = (width, height);
        self.picture = vec![0; usize::from(width) * usize::from(height) * 4];
        self.mvs.reset_picture();
        if let Ok(mut s) = surface.lock() {
            s.resize(width, height);
        }
    }

    fn whole(&mut self) -> bool {
        let (w, h) = self.size;
        self.mvs.region_initialized(0, 0, u32::from(w), u32::from(h))
    }
}

async fn read_server<R: AsyncRead + Unpin>(
    mut reader: R,
    surface: Arc<Mutex<Surface>>,
    size: (u16, u16),
    news: UnboundedSender<News>,
) -> Result<(), VncError> {
    let mut state = ReadState {
        size,
        picture: vec![0; usize::from(size.0) * usize::from(size.1) * 4],
        mvs: Mvs::new(),
        displays_seen: false,
    };
    let mut bell = crate::session::BellGate::default();
    loop {
        let kind = reader.read_u8().await.map_err(read_error)?;
        let said = match kind {
            0 => Some(framebuffer_update(&mut reader, &surface, &mut state, &news).await?),
            2 => bell.rings().then_some(News::Bell),
            // A cut text in RFB's own form: the pasteboard goes as 0x1f.
            3 => {
                wire::skip(&mut reader, 3).await.map_err(read_error)?;
                let length = reader.read_i32().await.map_err(read_error)?.unsigned_abs();
                if length > 1024 * 1024 {
                    return Err(VncError::Protocol(format!("a Mac's cut text of {length} bytes")));
                }
                wire::skip(&mut reader, length as usize).await.map_err(read_error)?;
                None
            }
            // ARDAck, NOP.
            4 | 7 => None,
            // StateChange: its kind 1, command 2 is a pasteboard change.
            0x14 => {
                wire::skip(&mut reader, 1).await.map_err(read_error)?;
                let length = reader.read_u16().await.map_err(read_error)?;
                if length < 4 {
                    return Err(VncError::Protocol(format!("a Mac's state change of {length} bytes")));
                }
                let kind = reader.read_u16().await.map_err(read_error)?;
                let command = reader.read_u16().await.map_err(read_error)?;
                wire::skip(&mut reader, usize::from(length) - 4).await.map_err(read_error)?;
                ((kind, command) == (1, 2)).then_some(News::PasteboardChanged)
            }
            0x1f => Some(pasteboard_message(&mut reader).await?),
            0x51 => Some(display_info(&mut reader, &surface, &mut state).await?),
            other => return Err(VncError::Protocol(format!("a Mac's server message {other}"))),
        };
        if let Some(said) = said
            && news.send(said).is_err()
        {
            return Ok(());
        }
    }
}

/// A pasteboard message (0x1f): flags, the request it answers, the
/// archive's size, then the archive compressed. One past this client's
/// limit is drained and reported without text.
async fn pasteboard_message<R: AsyncRead + Unpin>(reader: &mut R) -> Result<News, VncError> {
    let mut head = [0u8; 15];
    reader.read_exact(&mut head).await.map_err(read_error)?;
    let not_an_answer = head[1] & 1 != 0;
    let id = u32::from_be_bytes(head[3..7].try_into().expect("4 bytes"));
    let length = u32::from_be_bytes(head[7..11].try_into().expect("4 bytes"));
    let compressed = u32::from_be_bytes(head[11..15].try_into().expect("4 bytes"));
    if length > pasteboard::WIRE_LIMIT || compressed == 0 || compressed > pasteboard::WIRE_LIMIT {
        return Err(VncError::Protocol(format!("a Mac's pasteboard of {length} bytes in {compressed}")));
    }
    if length > pasteboard::ARCHIVE_LIMIT || compressed > pasteboard::ARCHIVE_LIMIT {
        wire::skip(reader, compressed as usize).await.map_err(read_error)?;
        tracing::info!(length, "vnc: the Mac's pasteboard is past this client's limit; not taken");
        return Ok(News::Pasteboard { id, not_an_answer, text: None });
    }
    let bytes = wire::bytes(reader, compressed as usize).await.map_err(read_error)?;
    let text = match pasteboard::inflate(&bytes, length) {
        None => {
            tracing::info!("vnc: the Mac's pasteboard did not inflate to its size; not taken");
            None
        }
        Some(archive) => pasteboard::text_of(&archive).unwrap_or_else(|what| {
            tracing::info!("vnc: the Mac's pasteboard was not read: {what}");
            None
        }),
    };
    Ok(News::Pasteboard { id, not_an_answer, text })
}

/// DisplayInfo2 (as message 0x51 or rectangle 1105): the size shown, the
/// display shown, then 56 bytes per display. The picture starts over (a
/// new display is new pixels), at the new size when it changed.
async fn display_info<R: AsyncRead + Unpin>(
    reader: &mut R,
    surface: &Arc<Mutex<Surface>>,
    state: &mut ReadState,
) -> Result<News, VncError> {
    let length = usize::from(reader.read_u16().await.map_err(read_error)?);
    if !(20..=20 + 64 * 56).contains(&length) {
        return Err(VncError::Protocol(format!("a Mac's display description of {length} bytes")));
    }
    let body = wire::bytes(reader, length).await.map_err(read_error)?;
    let be16 = |at: usize| u16::from_be_bytes([body[at], body[at + 1]]);
    let be32 = |at: usize| u32::from_be_bytes(body[at..at + 4].try_into().expect("4 bytes"));
    let count = usize::from(be16(18));
    let (width, height) = (be16(6), be16(8));
    let bad = || VncError::Protocol("a Mac's display description that does not hold".into());
    if count == 0 || count > 64 || length != 20 + count * 56 || width == 0 || height == 0 {
        return Err(bad());
    }
    let mut ids = Vec::with_capacity(count);
    for i in 0..count {
        let at = 20 + i * 56;
        let id = be32(at + 16);
        let (top, left, bottom, right) =
            (be16(at + 28) as i16, be16(at + 30) as i16, be16(at + 32) as i16, be16(at + 34) as i16);
        let (w, h) = (i32::from(right) - i32::from(left), i32::from(bottom) - i32::from(top));
        if id == u32::MAX || w <= 0 || h <= 0 || ids.contains(&id) {
            return Err(bad());
        }
        tracing::debug!(id, w, h, main = be32(at + 36) & 1 != 0, "vnc: a Mac's display");
        ids.push(id);
    }
    let shown = be32(10);
    if shown != u32::MAX && !ids.contains(&shown) {
        return Err(bad());
    }
    if !crate::decode::desktop_size_ok(width, height) {
        return Err(VncError::Protocol(format!("a {width}x{height} display")));
    }
    let first = !std::mem::replace(&mut state.displays_seen, true);
    let resized = state.size != (width, height);
    if resized {
        state.resize(surface, width, height);
    } else {
        // Another display at the same size is new pixels all the same.
        state.mvs.reset_picture();
    }
    Ok(News::Display { first, resized, width, height })
}

/// One FramebufferUpdate: Raw and MVS painted into the picture and the
/// surface, the Mac's descriptions read (their news sent as they come);
/// what the update did.
async fn framebuffer_update<R: AsyncRead + Unpin>(
    reader: &mut R,
    surface: &Arc<Mutex<Surface>>,
    state: &mut ReadState,
    news: &UnboundedSender<News>,
) -> Result<News, VncError> {
    wire::skip(reader, 1).await.map_err(read_error)?;
    let count = reader.read_u16().await.map_err(read_error)?;
    let mut drew = false;
    for _ in 0..count {
        let x = reader.read_u16().await.map_err(read_error)?;
        let y = reader.read_u16().await.map_err(read_error)?;
        let w = reader.read_u16().await.map_err(read_error)?;
        let h = reader.read_u16().await.map_err(read_error)?;
        let encoding = reader.read_i32().await.map_err(read_error)?;
        let (fw, fh) = state.size;
        match encoding {
            SESSION_KEYS => {
                return Err(VncError::Protocol("the Mac renewed the session keys, which this client does not take".into()));
            }
            DISPLAY_INFO => {
                let said = display_info(reader, surface, state).await?;
                let _ = news.send(said);
            }
            DISPLAY_LAYOUT => {
                let mut head = [0u8; 8];
                reader.read_exact(&mut head).await.map_err(read_error)?;
                let displays = usize::from(u16::from_be_bytes([head[4], head[5]]));
                if displays > 64 {
                    return Err(VncError::Protocol(format!("a Mac's layout of {displays} displays")));
                }
                wire::skip(reader, displays * 28).await.map_err(read_error)?;
            }
            DESKTOP_SIZE | EXTENDED_DESKTOP_SIZE => {
                if encoding == EXTENDED_DESKTOP_SIZE {
                    let screens = reader.read_u8().await.map_err(read_error)?;
                    wire::skip(reader, 3 + usize::from(screens) * 16).await.map_err(read_error)?;
                }
                if !crate::decode::desktop_size_ok(w, h) {
                    return Err(VncError::Protocol(format!("a {w}x{h} desktop")));
                }
                if (w, h) != state.size {
                    state.resize(surface, w, h);
                    let _ = news.send(News::Size { width: w, height: h });
                }
            }
            RAW => {
                if !crate::decode::inside(x, y, w, h, fw, fh) {
                    return Err(VncError::Protocol(format!("a {w}x{h} rectangle at {x},{y} outside the {fw}x{fh} desktop")));
                }
                let mut rgba = wire::bytes(reader, usize::from(w) * usize::from(h) * 4).await.map_err(read_error)?;
                // Blue, green, red, unused: to RGBA.
                for pixel in rgba.as_chunks_mut::<4>().0 {
                    *pixel = [pixel[2], pixel[1], pixel[0], 0xff];
                }
                let stride = usize::from(fw) * 4;
                for row in 0..usize::from(h) {
                    let at = (usize::from(y) + row) * stride + usize::from(x) * 4;
                    let from = row * usize::from(w) * 4;
                    state.picture[at..at + usize::from(w) * 4].copy_from_slice(&rgba[from..from + usize::from(w) * 4]);
                }
                if w > 0 && h > 0 {
                    state
                        .mvs
                        .mark_raw(u32::from(fw), u32::from(fh), u32::from(x), u32::from(y), u32::from(w), u32::from(h))
                        .map_err(|e| VncError::Protocol(format!("a Raw rectangle the picture does not take ({e:?})")))?;
                }
                if let Ok(mut s) = surface.lock() {
                    s.write_rect(x, y, w, h, &rgba);
                }
                drew = true;
            }
            MVS => {
                let length = reader.read_u32().await.map_err(read_error)?;
                let limit = u64::from(w) * u64::from(h) * 4 + 65536;
                if length == 0 || length > MAX_MVS || u64::from(length) > limit {
                    return Err(VncError::Protocol(format!("an MVS rectangle of {length} bytes for {w}x{h}")));
                }
                let payload = wire::bytes(reader, length as usize).await.map_err(read_error)?;
                let quantizers = payload[0] == 2;
                // Whole tiles from the tile grid, or reaching the
                // desktop's edge.
                let (x32, y32, w32, h32) = (u32::from(x), u32::from(y), u32::from(w), u32::from(h));
                let aligned = w > 0
                    && h > 0
                    && x % 8 == 0
                    && y % 8 == 0
                    && crate::decode::inside(x, y, w, h, fw, fh)
                    && (w % 8 == 0 || x32 + w32 == u32::from(fw))
                    && (h % 8 == 0 || y32 + h32 == u32::from(fh));
                if !quantizers && !aligned {
                    return Err(VncError::Protocol(format!("an MVS rectangle {w}x{h} at {x},{y} off the tile grid")));
                }
                let mut written: Vec<(u32, u32, u32, u32)> = Vec::new();
                let mut picture = Picture { pixels: &mut state.picture, width: u32::from(fw), height: u32::from(fh) };
                let decoded = state.mvs.decode(&mut picture, (x32, y32, w32, h32), &payload, &mut |a, b, c, d| {
                    written.push((a, b, c, d));
                });
                if !written.is_empty() {
                    if let Ok(mut s) = surface.lock() {
                        for (a, b, c, d) in &written {
                            let region =
                                Region { left: *a as u16, top: *b as u16, right: (a + c - 1) as u16, bottom: (b + d - 1) as u16 };
                            s.copy_region(&state.picture, fw, region);
                        }
                    }
                    drew = true;
                }
                match decoded {
                    Ok(()) => {}
                    // Pixels the Mac never sent (at connect): the whole
                    // screen is asked for.
                    Err(MvsError::Baseline) => {
                        let _ = news.send(News::FullRequest);
                    }
                    Err(error) => return Err(VncError::Protocol(format!("an MVS rectangle that does not decode ({error:?})"))),
                }
            }
            other => return Err(VncError::Protocol(format!("a Mac's rectangle of encoding {other}"))),
        }
    }
    let baseline = state.whole();
    Ok(News::UpdateDone { drew, baseline })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_size_is_a_picture_not_drawn_yet() {
        let surface = Arc::new(Mutex::new(Surface::new(16, 8)));
        let mut state = ReadState { size: (16, 8), picture: vec![0; 16 * 8 * 4], mvs: Mvs::new(), displays_seen: true };
        state.mvs.mark_raw(16, 8, 0, 0, 16, 8).unwrap();
        assert!(state.whole());
        // Smaller: the old coverage does not answer for it.
        state.resize(&surface, 8, 8);
        assert!(!state.whole());
        state.mvs.mark_raw(8, 8, 0, 0, 8, 8).unwrap();
        assert!(state.whole());
        assert_eq!(surface.lock().map(|s| (s.width(), s.height())).unwrap(), (8, 8));
    }
}
