//! The H.264 decoder a session may use, the same for RDP's graphics
//! pipeline and VNC's Open H.264 encoding:
//!
//! - Windows: the one Media Foundation ships (no download).
//! - Linux and macOS: Cisco's OpenH264 binary, which the app downloads on
//!   the user's request and hands in by path; the `openh264` crate loads
//!   only a file whose hash is one of Cisco's releases.
//!
//! `None` from [`decoders`] means no H.264 here: the session leaves it out
//! of what it offers the server.

use std::path::Path;
use std::sync::Arc;

pub use ironrdp_egfx::decode::{DecodeStatus, DecodedFrame, DecodedPicture, DecoderError, DecoderResult, H264Decoder, Yuv420Frame};

/// Makes a decoder; `None` when this one could not start (logged).
pub type H264Factory = Arc<dyn Fn() -> Option<Box<dyn H264Decoder>> + Send + Sync>;

/// The decoders this machine has: Media Foundation on Windows, Cisco's
/// library at `openh264_library` elsewhere (none without it).
#[cfg(windows)]
pub fn decoders(_openh264_library: Option<&Path>) -> Option<H264Factory> {
    use ironrdp_egfx_native::{MediaFoundationH264Decoder, YuvMatrix};
    // A caller that takes the YUV planes converts them itself; the matrix
    // only serves a picture handed back as RGBA (what IronRDP's client
    // sets for Media Foundation).
    Some(Arc::new(|| match MediaFoundationH264Decoder::new(YuvMatrix::Bt601Limited) {
        Ok(decoder) => Some(Box::new(decoder) as Box<dyn H264Decoder>),
        Err(error) => {
            tracing::warn!(%error, "h264: the Media Foundation decoder is not available");
            None
        }
    }))
}

/// The decoders this machine has: Media Foundation on Windows, Cisco's
/// library at `openh264_library` elsewhere (none without it).
#[cfg(not(windows))]
pub fn decoders(openh264_library: Option<&Path>) -> Option<H264Factory> {
    use ironrdp_egfx::decode::{OpenH264Decoder, YuvMatrix};
    let library = openh264_library?.to_path_buf();
    Some(Arc::new(move || match OpenH264Decoder::from_library_path(&library) {
        Ok(decoder) => Some(Box::new(decoder.with_yuv_matrix(YuvMatrix::Bt601Limited)) as Box<dyn H264Decoder>),
        Err(error) => {
            tracing::warn!(%error, library = %library.display(), "h264: the OpenH264 decoder could not be loaded");
            None
        }
    }))
}
