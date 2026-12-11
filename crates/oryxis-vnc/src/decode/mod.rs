//! The pixel format this client asks for and the encodings it reads.
//!
//! The format is 32 bits per pixel, depth 24, little-endian true colour
//! with red in the lowest byte: every pixel arrives as R, G, B, X bytes,
//! which is the surface's RGBA once the X is made opaque. A "compressed
//! pixel" (ZRLE, Tight) is then the three low bytes, R, G, B.

use std::sync::Arc;

use oryxis_desktop::{PointerShape, RemotePointer};

pub(crate) mod hextile;
pub(crate) mod inflate;
pub(crate) mod jpeg;
pub(crate) mod rect;
pub(crate) mod rre;
pub mod tight;
pub(crate) mod trle;
pub(crate) mod zlib;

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
pub const RAW: i32 = 0;
pub const COPY_RECT: i32 = 1;
pub const RRE: i32 = 2;
pub const HEXTILE: i32 = 5;
pub const ZLIB: i32 = 6;
pub const TRLE: i32 = 15;
pub const ZRLE: i32 = 16;
pub const TIGHT: i32 = 7;
pub const CORRE: i32 = 4;
pub const ZLIBHEX: i32 = 8;
pub const JPEG: i32 = 21;
pub const TIGHT_PNG: i32 = -260;
// Pseudo-encodings.
pub const CURSOR: i32 = -239;
pub const DESKTOP_SIZE: i32 = -223;
pub const LAST_RECT: i32 = -224;
pub const QEMU_EXTENDED_KEY: i32 = -258;
pub const DESKTOP_NAME: i32 = -307;
pub const EXTENDED_DESKTOP_SIZE: i32 = -308;
/// The server pushes updates of an area without a request for each
/// (EnableContinuousUpdates), and the fence that goes with it.
pub const CONTINUOUS_UPDATES: i32 = -313;
pub const FENCE: i32 = -312;
/// Tight's basic compression may come without zlib (a loopback server).
pub const TIGHT_WITHOUT_ZLIB: i32 = -317;
/// The server says whether it can exchange clipboard data now.
pub const CLIPBOARD_AVAILABILITY: i32 = -318;
/// JPEG quality 0 to 100 (`-512 + quality`).
pub const fn jpeg_fine_quality(quality: i32) -> i32 {
    -512 + quality
}
/// The Extended Clipboard (UTF-8 text, notify / request / provide).
pub const EXTENDED_CLIPBOARD: i32 = 0xC0A1_E5CE_u32 as i32;
/// Tight's JPEG quality, 0 to 9 (`-32 + level`), and zlib level (`-256 +
/// level`). A server sends JPEG only to a client that names a quality.
pub const fn jpeg_quality(level: i32) -> i32 {
    -32 + level
}
pub const fn compression_level(level: i32) -> i32 {
    -256 + level
}

/// What this client asks the server to use, best first.
pub const ENCODINGS: &[i32] = &[
    COPY_RECT,
    TIGHT,
    TIGHT_PNG,
    ZRLE,
    HEXTILE,
    ZLIBHEX,
    ZLIB,
    TRLE,
    JPEG,
    CORRE,
    RRE,
    RAW,
    CURSOR,
    DESKTOP_SIZE,
    EXTENDED_DESKTOP_SIZE,
    LAST_RECT,
    QEMU_EXTENDED_KEY,
    DESKTOP_NAME,
    EXTENDED_CLIPBOARD,
    CONTINUOUS_UPDATES,
    FENCE,
    TIGHT_WITHOUT_ZLIB,
    CLIPBOARD_AVAILABILITY,
    // CHOSEN: TigerVNC's own defaults (quality 8, zlib level 2): JPEG only
    // where a server sees a photo-like area, text through palettes.
    jpeg_quality(8),
    jpeg_fine_quality(80),
    compression_level(2),
];

/// How many rectangles of each encoding a session read: how a test knows
/// the decoder it checks is the one that ran.
#[derive(Debug, Default)]
pub struct Tally(std::sync::Mutex<std::collections::HashMap<i32, u64>>);

impl Tally {
    pub(crate) fn count(&self, encoding: i32) {
        if let Ok(mut counts) = self.0.lock() {
            *counts.entry(encoding).or_default() += 1;
        }
    }

    /// Rectangles of `encoding` read so far.
    pub fn get(&self, encoding: i32) -> u64 {
        self.0.lock().map(|c| c.get(&encoding).copied().unwrap_or(0)).unwrap_or(0)
    }
}

/// The largest desktop side this client takes (CHOSEN: 8192, the largest
/// RDP takes too). A server announcing more is refused: the surface is
/// allocated on its word.
pub const MAX_DESKTOP_SIDE: u16 = 8192;

/// The largest cursor side (CHOSEN: 512, a 256-pixel accessibility
/// cursor at twice the density).
pub(crate) const MAX_CURSOR_SIDE: u16 = 512;

/// Whether a desktop size is one this client takes.
pub(crate) fn desktop_size_ok(width: u16, height: u16) -> bool {
    (1..=MAX_DESKTOP_SIDE).contains(&width) && (1..=MAX_DESKTOP_SIDE).contains(&height)
}

/// Whether a rectangle lies whole inside a `width` x `height` framebuffer
/// (RFC 6143 7.6.1: a server never sends one that does not).
pub(crate) fn inside(x: u16, y: u16, w: u16, h: u16, width: u16, height: u16) -> bool {
    u32::from(x) + u32::from(w) <= u32::from(width) && u32::from(y) + u32::from(h) <= u32::from(height)
}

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
    fn sizes_and_rectangles_are_held_to_what_was_announced() {
        assert!(desktop_size_ok(1920, 1080));
        assert!(!desktop_size_ok(65535, 65535));
        assert!(!desktop_size_ok(0, 600));
        assert!(inside(0, 0, 640, 480, 640, 480));
        assert!(!inside(600, 0, 41, 10, 640, 480));
        // No overflow at the edge of u16.
        assert!(!inside(65535, 65535, 65535, 65535, 640, 480));
    }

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
