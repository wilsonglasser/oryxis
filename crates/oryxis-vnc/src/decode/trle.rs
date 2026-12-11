//! TRLE (rfbproto 7.7.5, 16x16 tiles, uncompressed) and ZRLE (7.7.6, the
//! same tiles at 64x64 inside one zlib stream): each tile raw, solid,
//! packed-palette, or run-length coded, with compressed pixels.

use tokio::io::{AsyncRead, AsyncReadExt as _};

use super::inflate::Inflate;
use super::rect::{Rect, cpixel, invalid};

/// Which of the two tile streams this is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flavour {
    /// 16x16, and a tile may reuse the previous tile's palette (127, 129).
    Trle,
    /// 64x64, no palette reuse.
    Zrle,
}

pub(crate) async fn decode<R: AsyncRead + Unpin>(reader: &mut R, w: u16, h: u16, flavour: Flavour) -> std::io::Result<Rect> {
    decode_with(reader, w, h, flavour, 0).await
}

/// The tiles of a rectangle; with a ZYWRLE `level`, a raw tile holds a
/// whole tile of wavelet coefficients (any sub-encoding) to synthesize.
async fn decode_with<R: AsyncRead + Unpin>(reader: &mut R, w: u16, h: u16, flavour: Flavour, level: u8) -> std::io::Result<Rect> {
    let side = if flavour == Flavour::Trle { 16 } else { 64 };
    let mut rect = Rect::new(w, h);
    let mut palette: Vec<[u8; 3]> = Vec::new();
    for ty in (0..rect.h).step_by(side) {
        for tx in (0..rect.w).step_by(side) {
            let (tw, th) = ((rect.w - tx).min(side), (rect.h - ty).min(side));
            let kind = reader.read_u8().await?;
            if kind == 0 && level > 0 {
                let mut coefficients = Rect::new(tw as u16, th as u16);
                let inner = reader.read_u8().await?;
                tile(reader, &mut coefficients, (0, 0, tw, th), inner, flavour, &mut palette).await?;
                super::zywrle::synthesize(&mut coefficients.rgba, tw, th, level);
                for y in 0..th {
                    let from = y * tw * 4;
                    let to = ((ty + y) * rect.w + tx) * 4;
                    rect.rgba[to..to + tw * 4].copy_from_slice(&coefficients.rgba[from..from + tw * 4]);
                }
            } else {
                tile(reader, &mut rect, (tx, ty, tw, th), kind, flavour, &mut palette).await?;
            }
        }
    }
    Ok(rect)
}

/// One tile of sub-encoding `kind` into `rect` at its place.
async fn tile<R: AsyncRead + Unpin>(
    reader: &mut R,
    rect: &mut Rect,
    (tx, ty, tw, th): (usize, usize, usize, usize),
    kind: u8,
    flavour: Flavour,
    palette: &mut Vec<[u8; 3]>,
) -> std::io::Result<()> {
    match kind {
        0 => {
            for y in 0..th {
                for x in 0..tw {
                    let colour = cpixel(reader).await?;
                    rect.set(tx + x, ty + y, colour);
                }
            }
        }
        1 => {
            let colour = cpixel(reader).await?;
            rect.fill(tx, ty, tw, th, colour);
        }
        2..=16 => {
            *palette = read_palette(reader, usize::from(kind)).await?;
            packed(reader, rect, (tx, ty, tw, th), palette).await?;
        }
        127 if flavour == Flavour::Trle && !palette.is_empty() => {
            packed(reader, rect, (tx, ty, tw, th), palette).await?;
        }
        128 => {
            let mut done = 0;
            while done < tw * th {
                let colour = cpixel(reader).await?;
                let run = run_length(reader).await?;
                if done + run > tw * th {
                    return Err(invalid("a run longer than its tile"));
                }
                for i in done..done + run {
                    rect.set(tx + i % tw, ty + i / tw, colour);
                }
                done += run;
            }
        }
        129 if flavour == Flavour::Trle && !palette.is_empty() => {
            palette_rle(reader, rect, (tx, ty, tw, th), palette).await?;
        }
        130..=255 => {
            *palette = read_palette(reader, usize::from(kind - 128)).await?;
            palette_rle(reader, rect, (tx, ty, tw, th), palette).await?;
        }
        other => return Err(invalid(format!("tile sub-encoding {other}"))),
    }
    Ok(())
}

/// ZRLE: a `u32` length, then that much of the connection's zlib stream
/// holding the tiles.
pub(crate) async fn zrle<R: AsyncRead + Unpin>(reader: &mut R, w: u16, h: u16, stream: &mut Inflate) -> std::io::Result<Rect> {
    zrle_with(reader, w, h, stream, 0).await
}

/// ZYWRLE (rfbproto 7.7.7): ZRLE whose raw tiles carry wavelet
/// coefficients at `level` (from the JPEG quality the client announced),
/// through the ZRLE stream.
pub(crate) async fn zywrle<R: AsyncRead + Unpin>(reader: &mut R, w: u16, h: u16, stream: &mut Inflate, level: u8) -> std::io::Result<Rect> {
    zrle_with(reader, w, h, stream, level).await
}

async fn zrle_with<R: AsyncRead + Unpin>(reader: &mut R, w: u16, h: u16, stream: &mut Inflate, level: u8) -> std::io::Result<Rect> {
    // The most a 64x64-tiled rectangle can take: four bytes a pixel (a
    // run of one per pixel) and each tile's header and palette.
    let pixels = usize::from(w) * usize::from(h);
    // ZYWRLE adds a second header and palette inside each raw tile.
    let cap = pixels * 4 + pixels.div_ceil(64 * 64) * 2 * (1 + 127 * 3) + 1024;
    let length = reader.read_u32().await? as usize;
    if length > cap {
        return Err(invalid(format!("{length} bytes of ZRLE for a {w}x{h} rectangle")));
    }
    let compressed = crate::wire::bytes(reader, length).await?;
    let tiles = stream.chunk(&compressed, cap).map_err(invalid)?;
    let mut tiles = tiles.as_slice();
    decode_with(&mut tiles, w, h, Flavour::Zrle, level).await
}

async fn read_palette<R: AsyncRead + Unpin>(reader: &mut R, size: usize) -> std::io::Result<Vec<[u8; 3]>> {
    let mut palette = Vec::with_capacity(size);
    for _ in 0..size {
        palette.push(cpixel(reader).await?);
    }
    Ok(palette)
}

/// Indices packed into 1, 2 or 4 bits, most significant first, each row
/// starting on a byte.
async fn packed<R: AsyncRead + Unpin>(
    reader: &mut R,
    rect: &mut Rect,
    (tx, ty, tw, th): (usize, usize, usize, usize),
    palette: &[[u8; 3]],
) -> std::io::Result<()> {
    let bits = match palette.len() {
        2 => 1,
        3 | 4 => 2,
        _ => 4,
    };
    let row_bytes = (tw * bits).div_ceil(8);
    let mut row = vec![0u8; row_bytes];
    for y in 0..th {
        reader.read_exact(&mut row).await?;
        for x in 0..tw {
            let bit = x * bits;
            let index = usize::from((row[bit / 8] >> (8 - bits - bit % 8)) & ((1 << bits) - 1) as u8);
            let colour = *palette.get(index).ok_or_else(|| invalid("a palette index past the palette"))?;
            rect.set(tx + x, ty + y, colour);
        }
    }
    Ok(())
}

async fn palette_rle<R: AsyncRead + Unpin>(
    reader: &mut R,
    rect: &mut Rect,
    (tx, ty, tw, th): (usize, usize, usize, usize),
    palette: &[[u8; 3]],
) -> std::io::Result<()> {
    let mut done = 0;
    while done < tw * th {
        let byte = reader.read_u8().await?;
        let colour = *palette.get(usize::from(byte & 0x7f)).ok_or_else(|| invalid("a palette index past the palette"))?;
        let run = if byte & 0x80 != 0 { run_length(reader).await? } else { 1 };
        if done + run > tw * th {
            return Err(invalid("a run longer than its tile"));
        }
        for i in done..done + run {
            rect.set(tx + i % tw, ty + i / tw, colour);
        }
        done += run;
    }
    Ok(())
}

/// A run length: one plus the sum of bytes up to the first that is not 255.
async fn run_length<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<usize> {
    let mut run = 1usize;
    loop {
        let byte = reader.read_u8().await?;
        run += usize::from(byte);
        if byte != 255 {
            return Ok(run);
        }
        if run > 64 * 64 {
            return Err(invalid("a run longer than any tile"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(rect: &Rect, x: usize, y: usize) -> [u8; 4] {
        let i = (y * rect.w + x) * 4;
        rect.rgba[i..i + 4].try_into().unwrap()
    }

    #[tokio::test]
    async fn every_tile_kind_reads() {
        // A 4x2 TRLE rectangle (one tile) of each kind.
        let red = [255, 0, 0];
        let blue = [0, 0, 255];
        // Solid.
        let rect = decode(&mut [1u8, 255, 0, 0].as_slice(), 4, 2, Flavour::Trle).await.unwrap();
        assert_eq!(at(&rect, 3, 1), [255, 0, 0, 255]);
        // Packed, two colours, one bit: rows 1010 and 0101.
        let mut data = vec![2u8];
        data.extend_from_slice(&red);
        data.extend_from_slice(&blue);
        data.extend_from_slice(&[0b1010_0000, 0b0101_0000]);
        let rect = decode(&mut data.as_slice(), 4, 2, Flavour::Trle).await.unwrap();
        assert_eq!((at(&rect, 0, 0), at(&rect, 1, 0)), ([0, 0, 255, 255], [255, 0, 0, 255]));
        assert_eq!(at(&rect, 3, 1), [0, 0, 255, 255]);
        // Plain RLE: red 3, blue 5.
        let mut data = vec![128u8];
        data.extend_from_slice(&red);
        data.push(2);
        data.extend_from_slice(&blue);
        data.push(4);
        let rect = decode(&mut data.as_slice(), 4, 2, Flavour::Trle).await.unwrap();
        assert_eq!((at(&rect, 2, 0), at(&rect, 3, 0)), ([255, 0, 0, 255], [0, 0, 255, 255]));
        // Palette RLE: index 1 for 7, then index 0 once.
        let mut data = vec![130u8];
        data.extend_from_slice(&red);
        data.extend_from_slice(&blue);
        data.extend_from_slice(&[0x81, 6, 0x00]);
        let rect = decode(&mut data.as_slice(), 4, 2, Flavour::Trle).await.unwrap();
        assert_eq!((at(&rect, 2, 1), at(&rect, 3, 1)), ([0, 0, 255, 255], [255, 0, 0, 255]));
        // A run past the tile is refused.
        let mut data = vec![128u8];
        data.extend_from_slice(&red);
        data.push(20);
        assert!(decode(&mut data.as_slice(), 4, 2, Flavour::Trle).await.is_err());
        // ZRLE has no palette reuse.
        assert!(decode(&mut [127u8].as_slice(), 4, 2, Flavour::Zrle).await.is_err());
        // TRLE's does: the second 16x16 tile packs with the first's
        // palette (127), the third runs with it (129).
        let mut data = vec![2u8];
        data.extend_from_slice(&red);
        data.extend_from_slice(&blue);
        data.extend_from_slice(&[0xff, 0xff]);
        data.extend_from_slice(&[0, 0]);
        let rect = decode(&mut data.as_slice(), 16, 1, Flavour::Trle).await.unwrap();
        assert_eq!(at(&rect, 15, 0), [0, 0, 255, 255]);
        let mut data = vec![2u8];
        data.extend_from_slice(&red);
        data.extend_from_slice(&blue);
        data.extend_from_slice(&[0x00, 0x00]);
        data.extend_from_slice(&[127, 0xff, 0xff]);
        data.extend_from_slice(&[129, 0x81, 15]);
        let rect = decode(&mut data.as_slice(), 48, 1, Flavour::Trle).await.unwrap();
        assert_eq!((at(&rect, 0, 0), at(&rect, 16, 0), at(&rect, 47, 0)), ([255, 0, 0, 255], [0, 0, 255, 255], [0, 0, 255, 255]));
        // Reuse with no palette yet is refused.
        assert!(decode(&mut [127u8, 0, 0].as_slice(), 4, 2, Flavour::Trle).await.is_err());
    }
}
