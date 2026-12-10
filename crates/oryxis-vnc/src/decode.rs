//! The pixel format this client asks for and the encodings it reads.
//!
//! The format is 32 bits per pixel, depth 24, little-endian true colour
//! with red in the lowest byte: every pixel arrives as R, G, B, X bytes,
//! which is the surface's RGBA once the X is made opaque. A "compressed
//! pixel" (ZRLE, Tight) is then the three low bytes, R, G, B.

use std::sync::Arc;

use oryxis_desktop::{PointerShape, RemotePointer};

/// SetPixelFormat's 16 bytes (RFC 6143 7.4).
pub(crate) const PIXEL_FORMAT: [u8; 16] = [
    32, // bits per pixel
    24, // depth
    0,  // little-endian
    1,  // true colour
    0, 255, 0, 255, 0, 255, // red, green, blue max
    0, 8, 16, // red, green, blue shift
    0, 0, 0, // padding
];

pub(crate) const BYTES_PER_PIXEL: usize = 4;

// Encodings (RFC 6143 7.7, rfbproto).
pub(crate) const RAW: i32 = 0;
pub(crate) const COPY_RECT: i32 = 1;
// Pseudo-encodings.
pub(crate) const CURSOR: i32 = -239;
pub(crate) const DESKTOP_SIZE: i32 = -223;
pub(crate) const LAST_RECT: i32 = -224;
pub(crate) const QEMU_EXTENDED_KEY: i32 = -258;
pub(crate) const DESKTOP_NAME: i32 = -307;
pub(crate) const EXTENDED_DESKTOP_SIZE: i32 = -308;

/// What this client asks the server to use, best first.
pub(crate) const ENCODINGS: &[i32] =
    &[COPY_RECT, RAW, CURSOR, DESKTOP_SIZE, EXTENDED_DESKTOP_SIZE, LAST_RECT, QEMU_EXTENDED_KEY, DESKTOP_NAME];

/// The largest rectangle a server may send in one piece, in pixels
/// (CHOSEN: 8192 x 8192, the largest desktop RDP takes too).
pub(crate) const MAX_RECT_PIXELS: usize = 8192 * 8192;

/// The Cursor pseudo-encoding's payload (rfbproto 7.8.1): the pixels in
/// the client's format, then a 1-bit mask, rows padded to whole bytes.
/// Straight RGBA, fully opaque where the mask is set and fully clear (and
/// black) where it is not.
pub(crate) fn cursor(width: u16, height: u16, hot_x: u16, hot_y: u16, pixels: &[u8], mask: &[u8]) -> PointerShape {
    if width == 0 || height == 0 {
        return PointerShape::Hidden;
    }
    let (w, h) = (usize::from(width), usize::from(height));
    let mask_stride = w.div_ceil(8);
    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let shown = mask.get(y * mask_stride + x / 8).is_some_and(|byte| byte & (0x80 >> (x % 8)) != 0);
            if shown {
                let at = (y * w + x) * 4;
                rgba[at..at + 3].copy_from_slice(&pixels[at..at + 3]);
                rgba[at + 3] = 0xff;
            }
        }
    }
    PointerShape::Bitmap(Arc::new(RemotePointer {
        width,
        height,
        hotspot_x: hot_x.min(width - 1),
        hotspot_y: hot_y.min(height - 1),
        rgba,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cursor_is_opaque_where_the_mask_says_and_clear_elsewhere() {
        // 2 x 1: the first pixel shown (red), the second masked out.
        let pixels = [255, 0, 0, 0, 0, 255, 0, 0];
        let PointerShape::Bitmap(pointer) = cursor(2, 1, 5, 5, &pixels, &[0b1000_0000]) else {
            panic!("a bitmap");
        };
        assert_eq!(pointer.rgba, [255, 0, 0, 255, 0, 0, 0, 0]);
        // The hot spot is kept inside the picture.
        assert_eq!((pointer.hotspot_x, pointer.hotspot_y), (1, 0));
        assert_eq!(cursor(0, 0, 0, 0, &[], &[]), PointerShape::Hidden);
    }
}
