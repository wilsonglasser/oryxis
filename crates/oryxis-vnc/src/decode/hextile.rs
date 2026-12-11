//! Hextile (RFC 6143 7.7.4): 16x16 tiles, each raw or a background with
//! sub-rectangles; the background and foreground carry over from tile to
//! tile within the rectangle. zlibhex (rfbproto 7.7.11) is Hextile whose
//! tiles may come through two zlib streams of the connection: a raw tile
//! through the first, any other tile's body through the second.

use tokio::io::{AsyncRead, AsyncReadExt as _};

use super::inflate::Inflate;
use super::rect::{Rect, fits, invalid, pixel};

const RAW: u8 = 1;
const BACKGROUND: u8 = 2;
const FOREGROUND: u8 = 4;
const ANY_SUBRECTS: u8 = 8;
const SUBRECTS_COLOURED: u8 = 16;
const ZLIB_RAW: u8 = 32;
const ZLIB: u8 = 64;

/// The two zlib streams of zlibhex.
#[derive(Default)]
pub(crate) struct ZlibHex {
    raw: Inflate,
    tiles: Inflate,
}

pub(crate) async fn decode<R: AsyncRead + Unpin>(reader: &mut R, w: u16, h: u16) -> std::io::Result<Rect> {
    decode_with(reader, w, h, None).await
}

pub(crate) async fn decode_zlibhex<R: AsyncRead + Unpin>(
    reader: &mut R,
    w: u16,
    h: u16,
    streams: &mut ZlibHex,
) -> std::io::Result<Rect> {
    decode_with(reader, w, h, Some(streams)).await
}

/// The colours a tile leaves for the next.
#[derive(Default, Clone, Copy)]
struct Carry {
    background: [u8; 3],
    foreground: [u8; 3],
}

async fn decode_with<R: AsyncRead + Unpin>(
    reader: &mut R,
    w: u16,
    h: u16,
    mut streams: Option<&mut ZlibHex>,
) -> std::io::Result<Rect> {
    let mut rect = Rect::new(w, h);
    let mut carry = Carry::default();
    for ty in (0..rect.h).step_by(16) {
        for tx in (0..rect.w).step_by(16) {
            let (tw, th) = ((rect.w - tx).min(16), (rect.h - ty).min(16));
            let kind = reader.read_u8().await?;
            match streams.as_deref_mut() {
                Some(streams) if kind & ZLIB_RAW != 0 => {
                    let compressed = compressed(reader).await?;
                    let raw = streams.raw.chunk(&compressed, tw * th * 4).map_err(invalid)?;
                    tile(&mut raw.as_slice(), &mut rect, (tx, ty, tw, th), RAW, &mut carry).await?;
                }
                Some(streams) if kind & ZLIB != 0 => {
                    // The tile's body: at most both colours, a count and
                    // 255 coloured sub-rectangles.
                    let compressed = compressed(reader).await?;
                    let body = streams.tiles.chunk(&compressed, 9 + 255 * 6).map_err(invalid)?;
                    tile(&mut body.as_slice(), &mut rect, (tx, ty, tw, th), kind & 0x1f, &mut carry).await?;
                }
                _ => tile(reader, &mut rect, (tx, ty, tw, th), kind, &mut carry).await?,
            }
        }
    }
    Ok(rect)
}

/// A zlibhex tile's compressed bytes (a `u16` length first).
async fn compressed<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<Vec<u8>> {
    let length = usize::from(reader.read_u16().await?);
    crate::wire::bytes(reader, length).await
}

/// One tile's body, after its sub-encoding byte.
async fn tile<R: AsyncRead + Unpin>(
    reader: &mut R,
    rect: &mut Rect,
    (tx, ty, tw, th): (usize, usize, usize, usize),
    kind: u8,
    carry: &mut Carry,
) -> std::io::Result<()> {
    if kind & RAW != 0 {
        for y in 0..th {
            for x in 0..tw {
                let colour = pixel(reader).await?;
                rect.set(tx + x, ty + y, colour);
            }
        }
        return Ok(());
    }
    if kind & BACKGROUND != 0 {
        carry.background = pixel(reader).await?;
    }
    rect.fill(tx, ty, tw, th, carry.background);
    if kind & FOREGROUND != 0 {
        carry.foreground = pixel(reader).await?;
    }
    if kind & ANY_SUBRECTS != 0 {
        let count = reader.read_u8().await?;
        for _ in 0..count {
            let colour = if kind & SUBRECTS_COLOURED != 0 { pixel(reader).await? } else { carry.foreground };
            let xy = reader.read_u8().await?;
            let wh = reader.read_u8().await?;
            let (sx, sy) = (usize::from(xy >> 4), usize::from(xy & 0x0f));
            let (sw, sh) = (usize::from(wh >> 4) + 1, usize::from(wh & 0x0f) + 1);
            if !fits(sx, sy, sw, sh, tw, th) {
                return Err(invalid("a Hextile sub-rectangle outside its tile"));
            }
            rect.fill(tx + sx, ty + sy, sw, sh, colour);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tiles_carry_the_background_and_paint_their_sub_rectangles() {
        // 32x16: two tiles. The first sets a grey background and one
        // white sub-rectangle at (2, 3) of 4x2 in the foreground colour;
        // the second sets nothing, so it is the same grey.
        let mut data = vec![BACKGROUND | FOREGROUND | ANY_SUBRECTS, 9, 9, 9, 0, 255, 255, 255, 0, 1, 0x23, 0x31];
        data.push(0);
        let rect = decode(&mut data.as_slice(), 32, 16).await.unwrap();
        let at = |x: usize, y: usize| &rect.rgba[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
        assert_eq!(at(0, 0), &[9, 9, 9, 255]);
        assert_eq!(at(2, 3), &[255, 255, 255, 255]);
        assert_eq!(at(5, 4), &[255, 255, 255, 255]);
        assert_eq!(at(6, 4), &[9, 9, 9, 255]);
        assert_eq!(at(20, 10), &[9, 9, 9, 255]);
    }

    #[tokio::test]
    async fn zlibhex_tiles_come_through_their_two_streams() {
        use flate2::{Compress, Compression, FlushCompress};
        let piece = |compressor: &mut Compress, data: &[u8]| {
            let mut out = Vec::with_capacity(data.len() + 64);
            compressor.compress_vec(data, &mut out, FlushCompress::Sync).unwrap();
            out
        };
        let (mut raw_stream, mut tile_stream) =
            (Compress::new(Compression::default(), true), Compress::new(Compression::default(), true));
        // 32x16: a raw tile through the first stream (all blue), then a
        // background-and-sub-rectangle tile through the second.
        let raw: Vec<u8> = [0u8, 0, 255, 0].repeat(16 * 16);
        let raw = piece(&mut raw_stream, &raw);
        let body = piece(&mut tile_stream, &[9, 9, 9, 0, 255, 255, 255, 0, 1, 0x23, 0x31]);
        let mut data = vec![ZLIB_RAW];
        data.extend_from_slice(&(raw.len() as u16).to_be_bytes());
        data.extend_from_slice(&raw);
        data.push(ZLIB | BACKGROUND | FOREGROUND | ANY_SUBRECTS);
        data.extend_from_slice(&(body.len() as u16).to_be_bytes());
        data.extend_from_slice(&body);
        let mut streams = ZlibHex::default();
        let rect = decode_zlibhex(&mut data.as_slice(), 32, 16, &mut streams).await.unwrap();
        let at = |x: usize, y: usize| &rect.rgba[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
        assert_eq!(at(5, 5), &[0, 0, 255, 255]);
        assert_eq!(at(16, 0), &[9, 9, 9, 255]);
        assert_eq!(at(18, 3), &[255, 255, 255, 255]);
    }
}
