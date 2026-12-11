//! UltraVNC's encodings in rfbproto's registry, as UltraVNC's viewer and
//! libvncclient read them (rfbproto names them without describing them):
//!
//! - Ultra (9): a `u32` length, then the rectangle's raw pixels as one
//!   LZO1X block.
//! - Ultra2 (10): a `u32` length, then the rectangle as one JPEG.
//! - UltraZip (`0xFFFF0009`): a pseudo-rectangle whose x is a count of
//!   sub-rectangles and whose y + w * 65535 is the size of one LZO1X block
//!   holding them, each a rectangle header (12 bytes) and, for Raw, its
//!   pixels. UltraVNC's own viewer takes only Raw ones: any other ends the
//!   list.
//!
//! LZO is bounded on the way in (no block larger than LZO's worst-case
//! growth of what it can hold) and on the way out (decompressed into a
//! buffer of exactly the size the rectangle needs).

use tokio::io::{AsyncRead, AsyncReadExt as _};

use super::rect::{Rect, invalid};
use super::{BYTES_PER_PIXEL, RAW};
use crate::wire;

/// The most LZO1X can make of `size` bytes (its documented worst case).
fn lzo_bound(size: usize) -> usize {
    size + size / 16 + 64 + 3
}

/// Ultra: the rectangle, or nothing for an empty block.
pub(crate) async fn ultra<R: AsyncRead + Unpin>(reader: &mut R, w: u16, h: u16) -> std::io::Result<Option<Rect>> {
    let raw = usize::from(w) * usize::from(h) * BYTES_PER_PIXEL;
    let length = reader.read_u32().await? as usize;
    if length == 0 {
        return Ok(None);
    }
    if length > lzo_bound(raw) {
        return Err(invalid(format!("{length} bytes of Ultra for a {w}x{h} rectangle")));
    }
    let compressed = wire::bytes(reader, length).await?;
    let mut pixels = vec![0u8; raw];
    let written = lzo::decompress_into(&compressed, &mut pixels).map_err(|e| invalid(format!("Ultra: {e:?}")))?;
    if written != raw {
        return Err(invalid(format!("Ultra: {written} bytes for a {w}x{h} rectangle")));
    }
    Ok(Some(from_pixels(&pixels, w, h)))
}

/// Ultra2: the rectangle as a JPEG.
pub(crate) async fn ultra2<R: AsyncRead + Unpin>(reader: &mut R, w: u16, h: u16) -> std::io::Result<Rect> {
    let length = reader.read_u32().await? as usize;
    // The same bound as the JPEG encoding's.
    let cap = usize::from(w) * usize::from(h) * 6 + 64 * 1024;
    if length > cap {
        return Err(invalid(format!("{length} bytes of Ultra2 for a {w}x{h} rectangle")));
    }
    let jpeg = wire::bytes(reader, length).await?;
    let pixels = super::tight::jpeg_pixels(&jpeg, usize::from(w), usize::from(h))?;
    let mut rect = Rect::new(w, h);
    for (i, p) in pixels.as_chunks::<3>().0.iter().enumerate() {
        rect.set(i % rect.w, i / rect.w, *p);
    }
    Ok(rect)
}

/// UltraZip: its sub-rectangles, each at its place, every one inside the
/// `desktop`-sized framebuffer.
pub(crate) async fn ultra_zip<R: AsyncRead + Unpin>(
    reader: &mut R,
    (count, low, high): (u16, u16, u16),
    desktop: (u16, u16),
) -> std::io::Result<Vec<(u16, u16, Rect)>> {
    let size = usize::from(low) + usize::from(high) * 65535;
    let length = reader.read_u32().await? as usize;
    // Every sub-rectangle's header and at most the whole desktop's pixels
    // once per sub-rectangle could be named; CHOSEN: the headers and four
    // desktops' worth, past which a block is refused unread.
    let most = usize::from(count) * 12 + usize::from(desktop.0) * usize::from(desktop.1) * BYTES_PER_PIXEL * 4;
    if size > most || length > lzo_bound(size) {
        return Err(invalid(format!("an UltraZip block of {length} bytes holding {size} for {count} rectangles")));
    }
    if length == 0 {
        return Ok(Vec::new());
    }
    let compressed = wire::bytes(reader, length).await?;
    let mut block = vec![0u8; size];
    let written = lzo::decompress_into(&compressed, &mut block).map_err(|e| invalid(format!("UltraZip: {e:?}")))?;
    let mut block = &block[..written];
    let mut out = Vec::new();
    for _ in 0..count {
        let Some((header, rest)) = block.split_at_checked(12) else {
            return Err(invalid("UltraZip: a sub-rectangle header past the block"));
        };
        let field = |at: usize| u16::from_be_bytes([header[at], header[at + 1]]);
        let (x, y, w, h) = (field(0), field(2), field(4), field(6));
        let encoding = i32::from_be_bytes([header[8], header[9], header[10], header[11]]);
        if encoding != RAW {
            tracing::debug!(encoding, "vnc: an UltraZip sub-rectangle that is not Raw ends its list");
            break;
        }
        if !super::inside(x, y, w, h, desktop.0, desktop.1) {
            return Err(invalid(format!("UltraZip: a {w}x{h} sub-rectangle at {x},{y} outside the desktop")));
        }
        let bytes = usize::from(w) * usize::from(h) * BYTES_PER_PIXEL;
        let Some((pixels, rest)) = rest.split_at_checked(bytes) else {
            return Err(invalid("UltraZip: sub-rectangle pixels past the block"));
        };
        out.push((x, y, from_pixels(pixels, w, h)));
        block = rest;
    }
    Ok(out)
}

/// Pixels in the format asked for (R, G, B, X) as a rectangle.
fn from_pixels(pixels: &[u8], w: u16, h: u16) -> Rect {
    let mut rect = Rect::new(w, h);
    for (i, p) in pixels.as_chunks::<4>().0.iter().enumerate() {
        rect.set(i % rect.w, i / rect.w, [p[0], p[1], p[2]]);
    }
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An LZO1X block of literals only (a first byte of 17 + n, then n
    /// bytes, then the end marker): what a test can make without an LZO
    /// compressor.
    fn lzo_literals(data: &[u8]) -> Vec<u8> {
        assert!(data.len() <= 238);
        let mut out = vec![17 + data.len() as u8];
        out.extend_from_slice(data);
        out.extend_from_slice(&[0x11, 0, 0]);
        out
    }

    #[tokio::test]
    async fn an_ultra_rectangle_is_its_pixels_and_the_reader_stops_at_its_end() {
        let pixels = [1, 2, 3, 0, 4, 5, 6, 0];
        let block = lzo_literals(&pixels);
        let mut wire = (block.len() as u32).to_be_bytes().to_vec();
        wire.extend_from_slice(&block);
        wire.push(0x42);
        let mut reader = wire.as_slice();
        let rect = ultra(&mut reader, 2, 1).await.unwrap().unwrap();
        assert_eq!(rect.rgba, [1, 2, 3, 255, 4, 5, 6, 255]);
        assert_eq!(reader, [0x42]);
        // A block that makes the wrong amount is refused.
        let mut short = (block.len() as u32).to_be_bytes().to_vec();
        short.extend_from_slice(&block);
        assert!(ultra(&mut short.as_slice(), 3, 1).await.is_err());
    }

    #[tokio::test]
    async fn ultra_zip_paints_its_raw_sub_rectangles_inside_the_desktop() {
        let mut inner = Vec::new();
        for (x, y) in [(5u16, 6u16), (100, 0)] {
            for v in [x, y, 1, 1] {
                inner.extend_from_slice(&v.to_be_bytes());
            }
            inner.extend_from_slice(&RAW.to_be_bytes());
            inner.extend_from_slice(&[9, 8, 7, 0]);
        }
        let block = lzo_literals(&inner);
        let mut wire = (block.len() as u32).to_be_bytes().to_vec();
        wire.extend_from_slice(&block);
        let size = inner.len() as u16;
        let painted = ultra_zip(&mut wire.as_slice(), (2, size, 0), (640, 480)).await.unwrap();
        assert_eq!(painted.len(), 2);
        assert_eq!((painted[1].0, painted[1].1, &painted[1].2.rgba[..]), (100, 0, &[9, 8, 7, 255][..]));
        // A sub-rectangle outside the desktop is refused.
        assert!(ultra_zip(&mut wire.as_slice(), (2, size, 0), (50, 50)).await.is_err());
    }

    #[tokio::test]
    async fn an_ultra2_rectangle_is_its_jpeg() {
        let mut jpeg = Vec::new();
        let picture = image::RgbImage::from_pixel(8, 8, image::Rgb([200, 100, 50]));
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 95).encode_image(&picture).unwrap();
        let mut wire = (jpeg.len() as u32).to_be_bytes().to_vec();
        wire.extend_from_slice(&jpeg);
        let rect = ultra2(&mut wire.as_slice(), 8, 8).await.unwrap();
        assert!(rect.rgba[0].abs_diff(200) <= 4 && rect.rgba[1].abs_diff(100) <= 4 && rect.rgba[2].abs_diff(50) <= 4);
    }
}
