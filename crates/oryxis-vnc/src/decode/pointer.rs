//! The pointer shapes a server sends as pseudo-rectangles: Cursor
//! (RFC 6143 7.8.1), X Cursor (rfbproto 7.8.3), Cursor With Alpha
//! (rfbproto 7.8.24) and VMware's (rfbproto 7.8.30). Each becomes the
//! straight-alpha RGBA bitmap the pane draws at the local pointer; the
//! rectangle's x and y are the hot spot, its size the bitmap's.

use std::sync::Arc;

use oryxis_desktop::{PointerShape, RemotePointer};
use tokio::io::{AsyncRead, AsyncReadExt as _};

use super::rect::invalid;
use super::{BYTES_PER_PIXEL, CURSOR, CURSOR_WITH_ALPHA, MAX_CURSOR_SIDE, RAW, VMWARE_CURSOR, X_CURSOR};
use crate::wire;

/// Read one pointer pseudo-rectangle of `encoding` (one of the four
/// shapes) whose header said `hot_x`, `hot_y`, `w`, `h`.
pub(crate) async fn read<R: AsyncRead + Unpin>(
    reader: &mut R,
    encoding: i32,
    (hot_x, hot_y, w, h): (u16, u16, u16, u16),
) -> std::io::Result<PointerShape> {
    if w > MAX_CURSOR_SIDE || h > MAX_CURSOR_SIDE {
        return Err(invalid(format!("a {w}x{h} cursor")));
    }
    let pixels = usize::from(w) * usize::from(h);
    let mask_size = usize::from(w).div_ceil(8) * usize::from(h);
    match encoding {
        CURSOR => {
            let colours = wire::bytes(reader, pixels * BYTES_PER_PIXEL).await?;
            let mask = wire::bytes(reader, mask_size).await?;
            Ok(cursor(w, h, hot_x, hot_y, &colours, &mask))
        }
        X_CURSOR => {
            // No size, no data: the pointer is hidden.
            if w == 0 || h == 0 {
                return Ok(PointerShape::Hidden);
            }
            let mut colours = [0u8; 6];
            reader.read_exact(&mut colours).await?;
            let bitmap = wire::bytes(reader, mask_size).await?;
            let mask = wire::bytes(reader, mask_size).await?;
            Ok(x_cursor(w, h, hot_x, hot_y, colours, &bitmap, &mask))
        }
        CURSOR_WITH_ALPHA => {
            // The pixels' own encoding: only Raw carries the alpha whole
            // (every server measured sends Raw; a CPIXEL encoding would
            // drop it), so any other is refused rather than drawn opaque.
            let nested = reader.read_i32().await?;
            if nested != RAW {
                return Err(invalid(format!("a cursor with alpha in encoding {nested}, not Raw")));
            }
            let rgba = wire::bytes(reader, pixels * 4).await?;
            Ok(alpha_cursor(w, h, hot_x, hot_y, &rgba))
        }
        VMWARE_CURSOR => {
            let mut head = [0u8; 2];
            reader.read_exact(&mut head).await?;
            match head[0] {
                0 => {
                    let and = wire::bytes(reader, pixels * BYTES_PER_PIXEL).await?;
                    let xor = wire::bytes(reader, pixels * BYTES_PER_PIXEL).await?;
                    Ok(vmware_classic(w, h, hot_x, hot_y, &and, &xor))
                }
                1 => {
                    let rgba = wire::bytes(reader, pixels * 4).await?;
                    Ok(bitmap(w, h, hot_x, hot_y, rgba))
                }
                other => Err(invalid(format!("a VMware cursor of type {other}"))),
            }
        }
        other => Err(invalid(format!("encoding {other} is not a pointer shape"))),
    }
}

/// A bitmap pointer, or none for an empty one; the hot spot kept inside.
fn bitmap(width: u16, height: u16, hot_x: u16, hot_y: u16, rgba: Vec<u8>) -> PointerShape {
    if width == 0 || height == 0 {
        return PointerShape::Hidden;
    }
    PointerShape::Bitmap(Arc::new(RemotePointer {
        width,
        height,
        hotspot_x: hot_x.min(width - 1),
        hotspot_y: hot_y.min(height - 1),
        rgba,
    }))
}

/// Whether bit `x` of row `y` is set in a 1-bit image whose rows are
/// padded to whole bytes, most significant bit leftmost.
fn bit(image: &[u8], stride: usize, x: usize, y: usize) -> bool {
    image.get(y * stride + x / 8).is_some_and(|byte| byte & (0x80 >> (x % 8)) != 0)
}

/// The Cursor payload: the pixels in the client's format, then a 1-bit
/// mask. Fully opaque where the mask is set, fully clear (and black)
/// where it is not.
pub(crate) fn cursor(width: u16, height: u16, hot_x: u16, hot_y: u16, pixels: &[u8], mask: &[u8]) -> PointerShape {
    let (w, h) = (usize::from(width), usize::from(height));
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            if bit(mask, w.div_ceil(8), x, y) {
                let at = (y * w + x) * 4;
                rgba[at..at + 3].copy_from_slice(&pixels[at..at + 3]);
                rgba[at + 3] = 0xff;
            }
        }
    }
    bitmap(width, height, hot_x, hot_y, rgba)
}

/// The X Cursor payload: a primary and a secondary colour, a 1-bit
/// bitmap choosing between them, a 1-bit mask of the pixels shown.
fn x_cursor(width: u16, height: u16, hot_x: u16, hot_y: u16, colours: [u8; 6], picture: &[u8], mask: &[u8]) -> PointerShape {
    let (w, h) = (usize::from(width), usize::from(height));
    let stride = w.div_ceil(8);
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            if bit(mask, stride, x, y) {
                let at = (y * w + x) * 4;
                let colour = if bit(picture, stride, x, y) { &colours[..3] } else { &colours[3..] };
                rgba[at..at + 3].copy_from_slice(colour);
                rgba[at + 3] = 0xff;
            }
        }
    }
    bitmap(width, height, hot_x, hot_y, rgba)
}

/// Cursor With Alpha: R, G, B, A with the alpha premultiplied, made
/// straight.
fn alpha_cursor(width: u16, height: u16, hot_x: u16, hot_y: u16, premultiplied: &[u8]) -> PointerShape {
    let mut rgba = premultiplied.to_vec();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        for channel in &mut pixel[..3] {
            *channel = (u32::from(*channel) * 255 + alpha / 2).checked_div(alpha).unwrap_or(0).min(255) as u8;
        }
    }
    bitmap(width, height, hot_x, hot_y, rgba)
}

/// VMware's classic cursor: an AND mask and an XOR mask, both in the
/// client's pixel format, drawn as `(screen & and) ^ xor`. A pixel whose
/// AND is clear is the XOR colour; one whose AND is set and XOR clear
/// leaves the screen as it is (clear); one that inverts the screen has no
/// straight-alpha form and is drawn opaque black (CHOSEN, as noVNC does).
fn vmware_classic(width: u16, height: u16, hot_x: u16, hot_y: u16, and: &[u8], xor: &[u8]) -> PointerShape {
    let mut rgba = vec![0u8; usize::from(width) * usize::from(height) * 4];
    let pixels = and.as_chunks::<4>().0.iter().zip(xor.as_chunks::<4>().0);
    for (out, (and, xor)) in rgba.as_chunks_mut::<4>().0.iter_mut().zip(pixels) {
        *out = match (and[..3] == [0; 3], xor[..3] == [0; 3]) {
            (true, _) => [xor[0], xor[1], xor[2], 0xff],
            (false, true) => [0; 4],
            (false, false) => [0, 0, 0, 0xff],
        };
    }
    bitmap(width, height, hot_x, hot_y, rgba)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(pointer: PointerShape) -> Arc<RemotePointer> {
        match pointer {
            PointerShape::Bitmap(pointer) => pointer,
            other => panic!("a bitmap, not {other:?}"),
        }
    }

    #[test]
    fn the_cursor_is_opaque_where_the_mask_says_and_clear_elsewhere() {
        // 2 x 1: the first pixel shown (red), the second masked out.
        let pixels = [255, 0, 0, 0, 0, 255, 0, 0];
        let pointer = shape(cursor(2, 1, 5, 5, &pixels, &[0b1000_0000]));
        assert_eq!(pointer.rgba, [255, 0, 0, 255, 0, 0, 0, 0]);
        // The hot spot is kept inside the picture.
        assert_eq!((pointer.hotspot_x, pointer.hotspot_y), (1, 0));
        assert_eq!(cursor(0, 0, 0, 0, &[], &[]), PointerShape::Hidden);
    }

    /// Every shape read from a stream with a byte after it: the reader
    /// stops exactly at the end of its rectangle.
    async fn read_whole(encoding: i32, header: (u16, u16, u16, u16), mut data: Vec<u8>) -> PointerShape {
        data.push(0x42);
        let mut reader = data.as_slice();
        let shape = read(&mut reader, encoding, header).await.unwrap();
        assert_eq!(reader, [0x42], "encoding {encoding:#x} read past its rectangle");
        shape
    }

    #[tokio::test]
    async fn an_x_cursor_picks_its_colours_by_bitmap_and_mask() {
        // 9 x 1 (two bytes a row): pixel 0 primary, pixel 1 secondary,
        // pixel 8 primary, the rest masked out.
        let mut data = vec![10, 20, 30, 200, 210, 220];
        data.extend_from_slice(&[0b1000_0000, 0b1000_0000]);
        data.extend_from_slice(&[0b1100_0000, 0b1000_0000]);
        let pointer = shape(read_whole(X_CURSOR, (0, 0, 9, 1), data).await);
        assert_eq!(&pointer.rgba[..8], &[10, 20, 30, 255, 200, 210, 220, 255]);
        assert_eq!(&pointer.rgba[8..12], &[0, 0, 0, 0]);
        assert_eq!(&pointer.rgba[32..36], &[10, 20, 30, 255]);
        // No size: hidden, nothing to read.
        assert_eq!(read_whole(X_CURSOR, (0, 0, 0, 0), vec![]).await, PointerShape::Hidden);
    }

    #[tokio::test]
    async fn a_cursor_with_alpha_is_made_straight_and_only_raw_is_taken() {
        let mut data = RAW.to_be_bytes().to_vec();
        // Half-transparent white, premultiplied; then a clear pixel.
        data.extend_from_slice(&[128, 128, 128, 128, 0, 0, 0, 0]);
        let pointer = shape(read_whole(CURSOR_WITH_ALPHA, (1, 0, 2, 1), data).await);
        assert_eq!(pointer.rgba, [255, 255, 255, 128, 0, 0, 0, 0]);
        assert_eq!(pointer.hotspot_x, 1);
        let mut zrle = 16i32.to_be_bytes().to_vec();
        zrle.extend_from_slice(&[0; 8]);
        assert!(read(&mut zrle.as_slice(), CURSOR_WITH_ALPHA, (0, 0, 2, 1)).await.is_err());
    }

    #[tokio::test]
    async fn vmware_cursors_classic_and_alpha() {
        // Classic, 3 x 1: AND clear (the XOR colour), AND set with XOR
        // clear (the screen: clear), AND and XOR set (inverts: black).
        let mut data = vec![0, 0];
        data.extend_from_slice(&[0, 0, 0, 0, 255, 255, 255, 0, 255, 255, 255, 0]);
        data.extend_from_slice(&[9, 8, 7, 0, 0, 0, 0, 0, 255, 255, 255, 0]);
        let pointer = shape(read_whole(VMWARE_CURSOR, (0, 0, 3, 1), data).await);
        assert_eq!(pointer.rgba, [9, 8, 7, 255, 0, 0, 0, 0, 0, 0, 0, 255]);
        // Alpha: RGBA as it is.
        let mut data = vec![1, 0];
        data.extend_from_slice(&[1, 2, 3, 4]);
        assert_eq!(shape(read_whole(VMWARE_CURSOR, (0, 0, 1, 1), data).await).rgba, [1, 2, 3, 4]);
        assert!(read(&mut [7u8, 0].as_slice(), VMWARE_CURSOR, (0, 0, 1, 1)).await.is_err());
    }

    #[tokio::test]
    async fn a_cursor_larger_than_the_cap_is_refused_before_anything_is_read() {
        assert!(read(&mut [].as_slice(), CURSOR, (0, 0, MAX_CURSOR_SIDE + 1, 1)).await.is_err());
    }
}
