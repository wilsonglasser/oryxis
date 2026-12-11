//! Open H.264 (rfbproto 7.7.12): each rectangle is H.264 baseline frames
//! for a decoder CONTEXT kept per rectangle (its position and size), up to
//! 64 of them, the one unused the longest giving way to a new one. Flags
//! reset one context or all of them before the frames are decoded; a
//! rectangle with no data is only its flags.
//!
//! What the server sends never sizes an allocation past the desktop: each
//! SPS is read before the decoder sees it, and a picture larger than the
//! desktop (rounded up to whole macroblocks) is refused. The picture's
//! colour is the SPS's own (its VUI matrix and range), converted here from
//! the decoder's planes; a stream that does not say is read as BT.601
//! limited range (CHOSEN: what libavcodec's swscale, and so TigerVNC's
//! viewer, assumes). A frame that does not decode is logged and skipped,
//! as rfbproto recommends: the next good one repaints.

use std::sync::Arc;

use h264_reader::nal::sps::{FrameMbsFlags, SeqParameterSet};
use h264_reader::rbsp::{BitReader, decode_nal};
use oryxis_desktop::h264::{H264Decoder, H264Factory, Yuv420Frame};
use tokio::io::{AsyncRead, AsyncReadExt as _};

use super::rect::Rect;
use super::MAX_DESKTOP_SIDE;
use crate::wire;

/// The contexts a client keeps at once (rfbproto: at least 64).
pub(crate) const MAX_CONTEXTS: usize = 64;

const RESET_CONTEXT: u32 = 1;
const RESET_ALL_CONTEXTS: u32 = 2;

/// The decoders of one connection, by rectangle.
pub(crate) struct Contexts {
    factory: Option<H264Factory>,
    /// A decoder started before it was needed (while connecting), for the
    /// first context.
    spare: Option<Box<dyn H264Decoder>>,
    list: Vec<Context>,
    /// Counts rectangles: which context was used last.
    clock: u64,
}

struct Context {
    rect: (u16, u16, u16, u16),
    decoder: Box<dyn H264Decoder>,
    colour: Colour,
    used: u64,
}

impl Contexts {
    pub(crate) fn new(factory: Option<H264Factory>, spare: Option<Box<dyn H264Decoder>>) -> Self {
        Self { factory, spare, list: Vec::new(), clock: 0 }
    }

    /// Read one Open H.264 rectangle at `rect` of a `desktop`-sized
    /// framebuffer: the picture to paint at its top left (cropped to the
    /// rectangle), or nothing (flags only, or a frame that did not decode).
    /// Only the stream's own errors are errors.
    pub(crate) async fn read<R: AsyncRead + Unpin>(
        &mut self,
        reader: &mut R,
        rect: (u16, u16, u16, u16),
        desktop: (u16, u16),
    ) -> std::io::Result<Option<Rect>> {
        let length = reader.read_u32().await? as usize;
        let flags = reader.read_u32().await?;
        let (_, _, w, h) = rect;
        // CHOSEN: four bytes a pixel of the rectangle and 1 MiB, past any
        // frame an encoder makes of it (a raw picture is three).
        let cap = usize::from(w) * usize::from(h) * 4 + (1 << 20);
        if length > cap {
            tracing::warn!(length, cap, "vnc: an H.264 rectangle larger than it can be, skipped");
            wire::skip(reader, length).await?;
            return Ok(None);
        }
        let data = wire::bytes(reader, length).await?;
        if flags & RESET_ALL_CONTEXTS != 0 {
            self.list.clear();
        } else if flags & RESET_CONTEXT != 0 {
            self.list.retain(|context| context.rect != rect);
        }
        if data.is_empty() {
            return Ok(None);
        }
        Ok(self.decode(&data, rect, desktop).await)
    }

    async fn decode(&mut self, data: &[u8], rect: (u16, u16, u16, u16), desktop: (u16, u16)) -> Option<Rect> {
        // Every SPS first: its picture size is what the decoder will
        // allocate, and it says the colour.
        let mut colour = None;
        for nal in nal_units(data) {
            if nal.first().map(|header| header & 0x1f) == Some(7) {
                match sps(nal, desktop) {
                    Ok(said) => colour = Some(said),
                    Err(reason) => {
                        tracing::warn!(%reason, "vnc: an H.264 rectangle refused");
                        return None;
                    }
                }
            }
        }
        self.clock += 1;
        let clock = self.clock;
        let found = self.list.iter().position(|context| context.rect == rect);
        let at = match found {
            Some(at) => at,
            None => {
                let decoder = self.new_decoder().await?;
                if self.list.len() >= MAX_CONTEXTS
                    && let Some(oldest) = self.list.iter().enumerate().min_by_key(|(_, c)| c.used).map(|(i, _)| i)
                {
                    self.list.swap_remove(oldest);
                }
                self.list.push(Context { rect, decoder, colour: Colour::default(), used: clock });
                self.list.len() - 1
            }
        };
        let context = &mut self.list[at];
        context.used = clock;
        if let Some(colour) = colour {
            context.colour = colour;
        }
        // Every frame of the message, the last picture shown.
        let mut picture = None;
        for unit in access_units(data) {
            let decoded = if context.decoder.supports_yuv420() {
                context.decoder.decode_yuv420(unit).map(|frame| context.colour.to_rect(&frame, rect))
            } else {
                context.decoder.decode(unit).map(|frame| rgba_rect(frame.data(), frame.width(), frame.height(), rect))
            };
            match decoded {
                Ok(rect) => picture = Some(rect),
                Err(error) => tracing::debug!(%error, "vnc: an H.264 frame did not decode"),
            }
        }
        picture
    }

    async fn new_decoder(&mut self) -> Option<Box<dyn H264Decoder>> {
        if let Some(decoder) = self.spare.take() {
            return Some(decoder);
        }
        let factory = Arc::clone(self.factory.as_ref()?);
        // A decoder may take a while to start (Media Foundation): off the
        // session's thread.
        match tokio::task::spawn_blocking(move || factory()).await {
            Ok(decoder) => decoder,
            Err(error) => {
                tracing::warn!(%error, "vnc: starting an H.264 decoder failed");
                None
            }
        }
    }

    /// Whether a decoder can be had (H.264 may be announced).
    pub(crate) fn can_decode(&self) -> bool {
        self.factory.is_some() || self.spare.is_some()
    }

    #[cfg(test)]
    fn rects(&self) -> Vec<(u16, u16, u16, u16)> {
        self.list.iter().map(|context| context.rect).collect()
    }
}

/// An SPS NAL (header byte first): refused when its picture is larger
/// than the desktop in whole macroblocks; its colour.
fn sps(nal: &[u8], desktop: (u16, u16)) -> Result<Colour, String> {
    let rbsp = decode_nal(nal).map_err(|e| format!("an SPS: {e}"))?;
    let sps = SeqParameterSet::from_bits(BitReader::new(&rbsp[..])).map_err(|e| format!("an SPS: {e:?}"))?;
    let rows = match sps.frame_mbs_flags {
        FrameMbsFlags::Frames => 1,
        FrameMbsFlags::Fields { .. } => 2,
    };
    let width = u64::from(sps.pic_width_in_mbs_minus1) + 1;
    let height = (u64::from(sps.pic_height_in_map_units_minus1) + 1) * rows;
    let most = |side: u16| u64::from(side.min(MAX_DESKTOP_SIDE).div_ceil(16));
    if width > most(desktop.0) || height > most(desktop.1) {
        return Err(format!("a {}x{} picture for a {}x{} desktop", width * 16, height * 16, desktop.0, desktop.1));
    }
    let signal = sps.vui_parameters.as_ref().and_then(|vui| vui.video_signal_type.as_ref());
    Ok(match signal {
        Some(signal) => Colour::new(
            signal.colour_description.as_ref().map_or(2, |description| description.matrix_coefficients),
            signal.video_full_range_flag,
        ),
        None => Colour::default(),
    })
}

/// The NAL units of an Annex B stream (each without its start code).
fn nal_units(data: &[u8]) -> Vec<&[u8]> {
    let starts = start_codes(data);
    starts
        .iter()
        .enumerate()
        .map(|(i, &(_, payload))| {
            let end = starts.get(i + 1).map_or(data.len(), |&(next, _)| next);
            trim_zeros(&data[payload..end])
        })
        .filter(|nal| !nal.is_empty())
        .collect()
}

/// Where each start code begins (its leading zero byte included) and where
/// its NAL unit does.
fn start_codes(data: &[u8]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            let begin = if i > 0 && data[i - 1] == 0 { i - 1 } else { i };
            found.push((begin, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    found
}

fn trim_zeros(nal: &[u8]) -> &[u8] {
    let end = nal.iter().rposition(|&b| b != 0).map_or(0, |last| last + 1);
    &nal[..end]
}

/// The access units of an Annex B stream, each a run of whole NAL units
/// with their start codes: a picture starts at a slice whose first
/// macroblock is 0, or at an SPS, PPS, SEI or delimiter, once the unit
/// so far holds a slice. Data with no start code is one unit (the decoder
/// reads the length-prefixed form too).
fn access_units(data: &[u8]) -> Vec<&[u8]> {
    let starts = start_codes(data);
    if starts.is_empty() {
        return vec![data];
    }
    let mut units = Vec::new();
    let mut unit_start = starts[0].0;
    let mut has_slice = false;
    for &(begin, payload) in &starts {
        let Some(&header) = data.get(payload) else { continue };
        let kind = header & 0x1f;
        let slice = matches!(kind, 1 | 5);
        // first_mb_in_slice is ue(v): 0 is the single bit 1.
        let first_slice = slice && data.get(payload + 1).is_some_and(|b| b & 0x80 != 0);
        let opens = matches!(kind, 6..=9 | 14..=18);
        if has_slice && (first_slice || opens) {
            units.push(&data[unit_start..begin]);
            unit_start = begin;
            has_slice = false;
        }
        has_slice |= slice;
    }
    units.push(&data[unit_start..]);
    units
}

/// How a stream's YUV becomes RGB: its matrix and range.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Colour {
    matrix: Matrix,
    full_range: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Matrix {
    /// Y is green, Cb blue, Cr red (matrix_coefficients 0).
    Identity,
    /// Luma weights of red and blue.
    YCbCr { kr: f32, kb: f32 },
    YCgCo,
}

impl Default for Colour {
    fn default() -> Self {
        Self::new(2, false)
    }
}

impl Colour {
    /// H.264's matrix_coefficients (Table E-5); unspecified and anything
    /// unknown read as BT.601.
    fn new(matrix_coefficients: u8, full_range: bool) -> Self {
        const BT601: Matrix = Matrix::YCbCr { kr: 0.299, kb: 0.114 };
        let matrix = match matrix_coefficients {
            0 => Matrix::Identity,
            1 => Matrix::YCbCr { kr: 0.2126, kb: 0.0722 },
            4 => Matrix::YCbCr { kr: 0.30, kb: 0.11 },
            7 => Matrix::YCbCr { kr: 0.212, kb: 0.087 },
            8 => Matrix::YCgCo,
            9 | 10 => Matrix::YCbCr { kr: 0.2627, kb: 0.0593 },
            _ => BT601,
        };
        Self { matrix, full_range }
    }

    /// The picture's top left, as much of `rect` as it covers, in RGB.
    fn to_rect(self, frame: &Yuv420Frame, rect: (u16, u16, u16, u16)) -> Rect {
        let (_, _, rw, rh) = rect;
        let (w, h) = (rw.min(frame.width()), rh.min(frame.height()));
        let mut out = Rect::new(w, h);
        // Normalised: luma 0..1, chroma -0.5..0.5.
        let (luma, chroma) = if self.full_range { (255.0, 255.0) } else { (219.0, 224.0) };
        let offset = if self.full_range { 0.0 } else { 16.0 };
        for y in 0..usize::from(h) {
            let (Some(luma_row), Some(u_row), Some(v_row)) = (frame.luma_row(y), frame.u_row(y / 2), frame.v_row(y / 2)) else {
                break;
            };
            for x in 0..usize::from(w) {
                let yy = (f32::from(luma_row[x]) - offset) / luma;
                let cb = (f32::from(u_row[x / 2]) - 128.0) / chroma;
                let cr = (f32::from(v_row[x / 2]) - 128.0) / chroma;
                let (r, g, b) = match self.matrix {
                    Matrix::Identity => {
                        // Every plane a colour at luma's range.
                        let (cb, cr) = ((cb * chroma + 128.0 - offset) / luma, (cr * chroma + 128.0 - offset) / luma);
                        (cr, yy, cb)
                    }
                    Matrix::YCbCr { kr, kb } => {
                        let kg = 1.0 - kr - kb;
                        let r = yy + 2.0 * (1.0 - kr) * cr;
                        let b = yy + 2.0 * (1.0 - kb) * cb;
                        (r, (yy - kr * r - kb * b) / kg, b)
                    }
                    Matrix::YCgCo => {
                        let (cg, co) = (cb, cr);
                        let t = yy - cg;
                        (t + co, yy + cg, t - co)
                    }
                };
                let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
                out.set(x, y, [byte(r), byte(g), byte(b)]);
            }
        }
        out
    }
}

/// An RGBA picture's top left, as much of `rect` as it covers (a decoder
/// that hands back no planes).
fn rgba_rect(rgba: &[u8], width: u32, height: u32, rect: (u16, u16, u16, u16)) -> Rect {
    let (_, _, rw, rh) = rect;
    let w = rw.min(u16::try_from(width).unwrap_or(u16::MAX));
    let h = rh.min(u16::try_from(height).unwrap_or(u16::MAX));
    let mut out = Rect::new(w, h);
    for y in 0..usize::from(h) {
        for x in 0..usize::from(w) {
            let at = (y * width as usize + x) * 4;
            if let Some(p) = rgba.get(at..at + 3) {
                out.set(x, y, [p[0], p[1], p[2]]);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use oryxis_desktop::h264::{DecodedFrame, DecoderResult};

    use super::*;

    /// What each fake decoder was handed: its id and the unit.
    type Handed = Arc<Mutex<Vec<(u8, Vec<u8>)>>>;

    /// A decoder that answers every unit with a one-colour 4:2:0 picture
    /// and counts the units it was handed; tells the contexts apart by id.
    struct Fake {
        id: u8,
        units: Handed,
    }

    impl H264Decoder for Fake {
        fn decode(&mut self, _data: &[u8]) -> DecoderResult<DecodedFrame> {
            unreachable!("the planes are asked for")
        }

        fn decode_yuv420(&mut self, data: &[u8]) -> DecoderResult<Yuv420Frame> {
            self.units.lock().unwrap().push((self.id, data.to_vec()));
            // 4x2, Y = the decoder's id.
            Yuv420Frame::new(4, 2, vec![self.id; 8], 4, vec![128; 2], vec![128; 2], 2)
        }

        fn supports_yuv420(&self) -> bool {
            true
        }
    }

    fn fakes() -> (Contexts, Handed) {
        let units = Arc::new(Mutex::new(Vec::new()));
        let made = Arc::new(Mutex::new(0u8));
        let (units_in, made_in) = (Arc::clone(&units), Arc::clone(&made));
        let factory: H264Factory = Arc::new(move || {
            let mut made = made_in.lock().unwrap();
            *made += 1;
            Some(Box::new(Fake { id: 16 + *made, units: Arc::clone(&units_in) }) as Box<dyn H264Decoder>)
        });
        (Contexts::new(Some(factory), None), units)
    }

    /// One rectangle on the wire: length, flags, data, and a byte after.
    fn message(flags: u32, data: &[u8]) -> Vec<u8> {
        let mut out = (data.len() as u32).to_be_bytes().to_vec();
        out.extend_from_slice(&flags.to_be_bytes());
        out.extend_from_slice(data);
        out.push(0x42);
        out
    }

    /// A slice NAL with first_mb_in_slice 0 (a new picture).
    const SLICE: &[u8] = &[0, 0, 0, 1, 0x65, 0x88, 0x84];

    async fn send(contexts: &mut Contexts, flags: u32, data: &[u8], rect: (u16, u16, u16, u16)) -> Option<Rect> {
        let wire = message(flags, data);
        let mut reader = wire.as_slice();
        let picture = contexts.read(&mut reader, rect, (640, 480)).await.unwrap();
        assert_eq!(reader, [0x42], "read past the rectangle");
        picture
    }

    #[tokio::test]
    async fn a_context_per_rectangle_reset_by_its_flags_and_the_oldest_gives_way() {
        let (mut contexts, units) = fakes();
        let a = (0, 0, 4, 2);
        let b = (4, 0, 4, 2);
        assert!(send(&mut contexts, 0, SLICE, a).await.is_some());
        assert!(send(&mut contexts, 0, SLICE, b).await.is_some());
        send(&mut contexts, 0, SLICE, a).await;
        // The same rectangle keeps its decoder; another has its own.
        let ids: Vec<u8> = units.lock().unwrap().iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, [17, 18, 17]);
        // Flags only: nothing decoded, nothing painted.
        assert!(send(&mut contexts, RESET_CONTEXT, &[], a).await.is_none());
        assert_eq!(contexts.rects(), [b]);
        send(&mut contexts, 0, SLICE, a).await;
        assert_eq!(units.lock().unwrap().last().unwrap().0, 19, "a new decoder after the reset");
        send(&mut contexts, RESET_ALL_CONTEXTS, &[], a).await;
        assert!(contexts.rects().is_empty());
        // 64 contexts, then a 65th: the one unused longest goes.
        for i in 0..MAX_CONTEXTS as u16 {
            send(&mut contexts, 0, SLICE, (i, 0, 4, 2)).await;
        }
        send(&mut contexts, 0, SLICE, (0, 0, 4, 2)).await;
        send(&mut contexts, 0, SLICE, (100, 0, 4, 2)).await;
        let rects = contexts.rects();
        assert_eq!(rects.len(), MAX_CONTEXTS);
        assert!(!rects.contains(&(1, 0, 4, 2)) && rects.contains(&(0, 0, 4, 2)) && rects.contains(&(100, 0, 4, 2)));
    }

    #[tokio::test]
    async fn every_picture_of_a_message_is_decoded_and_the_last_is_shown_cropped() {
        let (mut contexts, units) = fakes();
        // Two pictures in one message: an SPS-less IDR and a P slice, each
        // starting at macroblock 0.
        let mut data = SLICE.to_vec();
        data.extend_from_slice(&[0, 0, 1, 0x41, 0x9a, 0x01]);
        let picture = send(&mut contexts, 0, &data, (0, 0, 3, 8)).await.unwrap();
        let units = units.lock().unwrap();
        assert_eq!(units.len(), 2);
        assert_eq!(units[0].1, SLICE);
        assert_eq!(units[1].1, [0, 0, 1, 0x41, 0x9a, 0x01]);
        // A 4x2 picture for a 3x8 rectangle: its 3x2 top left.
        assert_eq!((picture.w, picture.h), (3, 2));
    }

    #[test]
    fn a_slice_that_continues_a_picture_stays_in_its_unit() {
        // Two slices of one picture (the second's first macroblock is not
        // 0), then a delimiter opening the next.
        let data = [0, 0, 0, 1, 0x65, 0x88, 0, 0, 1, 0x65, 0x40, 0, 0, 1, 0x09, 0xf0, 0, 0, 1, 0x41, 0x80];
        let units = access_units(&data);
        assert_eq!(units, [&data[..11], &data[11..]]);
    }

    #[tokio::test]
    async fn an_oversized_rectangle_is_skipped_whole() {
        let (mut contexts, _) = fakes();
        let mut wire = (u32::MAX / 2).to_be_bytes().to_vec();
        wire.extend_from_slice(&[0; 4]);
        // Far less than announced: the skip fails on the stream's end,
        // nothing is allocated for the length.
        assert!(contexts.read(&mut wire.as_slice(), (0, 0, 4, 4), (640, 480)).await.is_err());
    }

    #[test]
    fn colour_follows_the_streams_matrix_and_range() {
        // Pure red in BT.709 full range vs BT.601 limited.
        let red = |colour: Colour, y: u8, cb: u8, cr: u8| {
            let frame = Yuv420Frame::new(2, 2, vec![y; 4], 2, vec![cb], vec![cr], 1).unwrap();
            let rect = colour.to_rect(&frame, (0, 0, 2, 2));
            [rect.rgba[0], rect.rgba[1], rect.rgba[2]]
        };
        // Within the rounding of 8-bit YUV.
        let is_red = |rgb: [u8; 3]| rgb[0] >= 252 && rgb[1] <= 3 && rgb[2] <= 3;
        assert!(is_red(red(Colour::new(1, true), 54, 99, 255)), "{:?}", red(Colour::new(1, true), 54, 99, 255));
        assert!(is_red(red(Colour::new(6, false), 81, 90, 240)));
        assert!(is_red(red(Colour::default(), 81, 90, 240)), "unspecified reads as BT.601 limited");
        // The other matrix's red is not red.
        assert!(!is_red(red(Colour::new(1, false), 81, 90, 240)), "{:?}", red(Colour::new(1, false), 81, 90, 240));
    }
}
