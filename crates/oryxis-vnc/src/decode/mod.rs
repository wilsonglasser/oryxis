//! The pixel format this client asks for and the encodings it reads.
//!
//! The format is 32 bits per pixel, depth 24, little-endian true colour
//! with red in the lowest byte: every pixel arrives as R, G, B, X bytes,
//! which is the surface's RGBA once the X is made opaque. A "compressed
//! pixel" (ZRLE, Tight) is then the three low bytes, R, G, B.



pub(crate) mod h264;
pub(crate) mod hextile;
pub(crate) mod inflate;
pub(crate) mod jpeg;
pub(crate) mod pointer;
pub(crate) mod rect;
pub(crate) mod rre;
pub mod tight;
pub(crate) mod trle;
pub(crate) mod ultra;
pub(crate) mod zlib;
pub(crate) mod zywrle;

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
pub const ZYWRLE: i32 = 17;
pub const ULTRA: i32 = 9;
pub const ULTRA2: i32 = 10;
pub const ULTRA_ZIP: i32 = 0xFFFF_0009_u32 as i32;
pub const TIGHT: i32 = 7;
pub const CORRE: i32 = 4;
pub const ZLIBHEX: i32 = 8;
pub const JPEG: i32 = 21;
pub const TIGHT_PNG: i32 = -260;
/// Announced only when this machine has an H.264 decoder.
pub const OPEN_H264: i32 = 50;
// Pseudo-encodings.
pub const CURSOR: i32 = -239;
pub const X_CURSOR: i32 = -240;
pub const CURSOR_WITH_ALPHA: i32 = -314;
pub const QEMU_LED_STATE: i32 = -261;
pub const EXTENDED_MOUSE_BUTTONS: i32 = -316;
pub const VMWARE_CURSOR: i32 = 0x574d_5664;
pub const VMWARE_CURSOR_STATE: i32 = 0x574d_5665;
pub const VMWARE_KEY_REPEAT: i32 = 0x574d_5667;
pub const VMWARE_LED_STATE: i32 = 0x574d_5668;
/// libvncserver's lock-key state: x holds its modifier mask (Caps Lock 2,
/// Num Lock 128, Scroll Lock 256).
pub const KEYBOARD_LED_STATE: i32 = 0xFFFE_0000_u32 as i32;
pub const VMWARE_VM_STATE: i32 = 0x574d_566a;
pub const DESKTOP_SIZE: i32 = -223;
pub const LAST_RECT: i32 = -224;
pub const QEMU_EXTENDED_KEY: i32 = -258;
/// QEMU Pointer Motion Change: a rectangle whose x says the machine takes
/// absolute positions (1) or relative motion (0, a mouse with no tablet):
/// then a PointerEvent's x and y are the motion plus 0x7FFF.
pub const QEMU_POINTER_TYPE_CHANGE: i32 = -257;
/// QEMU streams the machine's sound (announced only when it plays here).
pub const QEMU_AUDIO: i32 = -259;
pub const DESKTOP_NAME: i32 = -307;
/// libvncserver's ServerIdentity: a rectangle whose width is the length of
/// a NUL-ended text naming the server (`... (LibVNCServer x.y.z)`).
pub const SERVER_IDENTITY: i32 = 0xFFFE_0003_u32 as i32;
/// The xvp extension: shut down, reboot or reset the machine.
pub const XVP: i32 = -309;
/// The server may send the session to another host and port.
pub const CLIENT_REDIRECT: i32 = -311;
pub const EXTENDED_DESKTOP_SIZE: i32 = -308;
/// The server pushes updates of an area without a request for each
/// (EnableContinuousUpdates), and the fence that goes with it.
pub const CONTINUOUS_UPDATES: i32 = -313;
pub const FENCE: i32 = -312;
/// Tight's basic compression may come without zlib (a loopback server).
pub const TIGHT_WITHOUT_ZLIB: i32 = -317;
/// The server says whether it can exchange clipboard data now.
pub const CLIPBOARD_AVAILABILITY: i32 = -318;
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
    ZYWRLE,
    HEXTILE,
    ZLIBHEX,
    ZLIB,
    TRLE,
    JPEG,
    ULTRA,
    ULTRA2,
    ULTRA_ZIP,
    CORRE,
    RRE,
    RAW,
    // The pointer as its own picture, the richest form first.
    CURSOR_WITH_ALPHA,
    VMWARE_CURSOR,
    CURSOR,
    X_CURSOR,
    VMWARE_CURSOR_STATE,
    DESKTOP_SIZE,
    EXTENDED_DESKTOP_SIZE,
    LAST_RECT,
    QEMU_EXTENDED_KEY,
    QEMU_POINTER_TYPE_CHANGE,
    DESKTOP_NAME,
    XVP,
    CLIENT_REDIRECT,
    EXTENDED_CLIPBOARD,
    CONTINUOUS_UPDATES,
    FENCE,
    TIGHT_WITHOUT_ZLIB,
    CLIPBOARD_AVAILABILITY,
    EXTENDED_MOUSE_BUTTONS,
    QEMU_LED_STATE,
    VMWARE_LED_STATE,
    KEYBOARD_LED_STATE,
    VMWARE_KEY_REPEAT,
    VMWARE_VM_STATE,
    // Not announced: QEMU Pointer Motion Change (-257) and VMware Cursor
    // Position, which need the pane to move or grab the local pointer,
    // and VMware Display Mode Change, which changes the pixel format every
    // decoder here reads.
    // CHOSEN: TigerVNC's own defaults (quality 8, zlib level 2): JPEG only
    // where a server sees a photo-like area, text through palettes.
    jpeg_quality(8),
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

/// The ZYWRLE level a server uses for these announced encodings: from the
/// JPEG quality level among them as libvncserver maps it (0 to 2: 3, 3 to
/// 5: 2, 6 to 9: 1), 1 with none.
pub(crate) fn zywrle_level(encodings: &[i32]) -> u8 {
    match encodings.iter().find(|e| (-32..=-23).contains(*e)).map(|e| e + 32) {
        Some(0..=2) => 3,
        Some(3..=5) => 2,
        _ => 1,
    }
}

/// Whether an encoding number carries pixels (a rectangle of the
/// framebuffer), not a pseudo-rectangle: the small non-negative numbers
/// (VMware's pseudo-encodings are positive too, `0x574d56xx`).
pub(crate) fn is_pixel_encoding(encoding: i32) -> bool {
    (0..=255).contains(&encoding)
}

/// The encodings announced by default for `quality`: [`ENCODINGS`], with
/// Open H.264 right after Tight and Tight PNG when this machine can decode
/// it (CHOSEN: a server that also does Tight keeps text lossless), first
/// for [`crate::Quality::Video`]; nothing lossy for
/// [`crate::Quality::Lossless`]; JPEG quality 3 and zlib level 9 for
/// [`crate::Quality::Low`].
pub(crate) fn default_encodings(h264: bool, quality: crate::Quality) -> Vec<i32> {
    use crate::Quality;
    let mut list = ENCODINGS.to_vec();
    match quality {
        Quality::Lossless => {
            list.retain(|&e| !matches!(e, JPEG | ULTRA2 | ZYWRLE) && !(-32..=-23).contains(&e));
            return list;
        }
        Quality::Low => {
            for e in &mut list {
                if (-32..=-23).contains(e) {
                    *e = jpeg_quality(3);
                } else if (-256..=-247).contains(e) {
                    *e = compression_level(9);
                }
            }
        }
        Quality::Auto | Quality::Video => {}
    }
    if h264 {
        if quality == Quality::Video {
            list.insert(0, OPEN_H264);
        } else if let Some(at) = list.iter().position(|&e| e == TIGHT_PNG) {
            list.insert(at + 1, OPEN_H264);
        }
    }
    list
}

/// Whether a rectangle lies whole inside a `width` x `height` framebuffer
/// (RFC 6143 7.6.1: a server never sends one that does not).
pub(crate) fn inside(x: u16, y: u16, w: u16, h: u16, width: u16, height: u16) -> bool {
    u32::from(x) + u32::from(w) <= u32::from(width) && u32::from(y) + u32::from(h) <= u32::from(height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quality_shapes_what_is_announced() {
        use crate::Quality;
        let auto = default_encodings(true, Quality::Auto);
        let at = |list: &[i32], e: i32| list.iter().position(|&x| x == e);
        assert_eq!(at(&auto, OPEN_H264), at(&auto, TIGHT_PNG).map(|i| i + 1));
        assert!(auto.contains(&jpeg_quality(8)));
        assert_eq!(default_encodings(false, Quality::Auto), ENCODINGS);
        let video = default_encodings(true, Quality::Video);
        assert_eq!(video[0], OPEN_H264);
        assert_eq!(default_encodings(false, Quality::Video), ENCODINGS, "no decoder: automatic");
        let lossless = default_encodings(true, Quality::Lossless);
        for lossy in [OPEN_H264, JPEG, ULTRA2, ZYWRLE, jpeg_quality(8)] {
            assert!(!lossless.contains(&lossy), "{lossy} announced for lossless");
        }
        assert!(lossless.contains(&TIGHT));
        let low = default_encodings(false, Quality::Low);
        assert!(low.contains(&jpeg_quality(3)) && low.contains(&compression_level(9)));
        assert!(!low.contains(&jpeg_quality(8)));
    }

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

}
