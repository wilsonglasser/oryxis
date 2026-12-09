//! The graphics pipeline ([MS-RDPEGFX]): the server sends the desktop as
//! surfaces in modern codecs (RemoteFX, ClearCodec, planar, H.264)
//! instead of bitmap updates. IronRDP's client decodes every codec but
//! H.264 itself and composites into the session's image; H.264 needs a
//! decoder this module picks:
//!
//! - Windows: the one Media Foundation ships (no download).
//! - Linux and macOS: Cisco's OpenH264 binary, which the app downloads on
//!   the user's request and hands in by path
//!   ([`crate::RdpConfig::openh264_library`]); the `openh264` crate loads
//!   only a file whose hash is one of Cisco's releases.
//!
//! Without a decoder the pipeline still runs, without the H.264 capability
//! sets (IronRDP leaves them out), so the server picks another codec.

use std::sync::mpsc;
use std::time::Duration;

use ironrdp_egfx::client::{GraphicsPipelineClient, GraphicsPipelineHandler};
use ironrdp_egfx::decode::{
    DecodeStatus, DecodedFrame, DecodedPicture, DecoderError, DecoderResult, H264Decoder, Yuv420Frame,
};

/// The handler: the compositor keeps the pixels and the session drains it,
/// so none of the per-command notices are needed.
struct Notices;

impl GraphicsPipelineHandler for Notices {}

/// How long a decoder started in the background may take before the
/// pipeline goes on without H.264 (longer than Media Foundation's own
/// start limit, so it only bounds a start that never returns).
const START_TIMEOUT: Duration = Duration::from_secs(15);

/// The pipeline for a session, with the H.264 decoder `config` allows.
pub(crate) fn pipeline(config: &crate::RdpConfig) -> GraphicsPipelineClient {
    let Some(factory) = decoder_factory(config) else {
        return GraphicsPipelineClient::new(Box::new(Notices), None);
    };
    // The first decoder starts while the connection is made; each later
    // surface takes its own.
    let first = start_in_background(factory.clone());
    GraphicsPipelineClient::new(Box::new(Notices), Some(first)).with_h264_decoder_factory(Box::new(move || factory()))
}

type Factory = std::sync::Arc<dyn Fn() -> Option<Box<dyn H264Decoder>> + Send + Sync>;

#[cfg(windows)]
fn decoder_factory(_config: &crate::RdpConfig) -> Option<Factory> {
    use ironrdp_egfx_native::{MediaFoundationH264Decoder, YuvMatrix};
    // The pipeline takes the YUV planes and converts them itself; the
    // matrix only serves a picture handed back as RGBA (what IronRDP's
    // client sets for Media Foundation).
    Some(std::sync::Arc::new(|| {
        match MediaFoundationH264Decoder::new(YuvMatrix::Bt601Limited) {
            Ok(decoder) => Some(Box::new(decoder) as Box<dyn H264Decoder>),
            Err(error) => {
                tracing::warn!(%error, "rdp: the Media Foundation H.264 decoder is not available");
                None
            }
        }
    }))
}

#[cfg(not(windows))]
fn decoder_factory(config: &crate::RdpConfig) -> Option<Factory> {
    use ironrdp_egfx::decode::{OpenH264Decoder, YuvMatrix};
    let library = config.openh264_library.clone()?;
    Some(std::sync::Arc::new(move || match OpenH264Decoder::from_library_path(&library) {
        Ok(decoder) => Some(Box::new(decoder.with_yuv_matrix(YuvMatrix::Bt601Limited)) as Box<dyn H264Decoder>),
        Err(error) => {
            tracing::warn!(%error, library = %library.display(), "rdp: the OpenH264 decoder could not be loaded");
            None
        }
    }))
}

/// A decoder another thread is creating; the pipeline waits for it when
/// the graphics channel opens (`wait_until_ready`), not while connecting.
fn start_in_background(factory: Factory) -> Box<dyn H264Decoder> {
    let (sender, receiver) = mpsc::sync_channel(1);
    let started = std::thread::Builder::new().name("oryxis-rdp-h264".into()).spawn(move || {
        let _ = sender.send(factory());
    });
    Box::new(Background {
        state: match started {
            Ok(_) => State::Starting(receiver),
            Err(error) => {
                tracing::warn!(%error, "rdp: the H.264 decoder could not be started");
                State::Unavailable
            }
        },
    })
}

struct Background {
    state: State,
}

enum State {
    Starting(mpsc::Receiver<Option<Box<dyn H264Decoder>>>),
    Ready(Box<dyn H264Decoder>),
    Unavailable,
}

impl Background {
    fn ready(&mut self) -> DecoderResult<&mut Box<dyn H264Decoder>> {
        match &mut self.state {
            State::Ready(decoder) => Ok(decoder),
            _ => Err(DecoderError::msg("the H.264 decoder is not ready")),
        }
    }
}

impl H264Decoder for Background {
    fn decode(&mut self, data: &[u8]) -> DecoderResult<DecodedFrame> {
        self.ready()?.decode(data)
    }

    fn submit(&mut self, data: &[u8]) -> DecoderResult<DecodeStatus> {
        self.ready()?.submit(data)
    }

    fn poll_decoded(&mut self) -> Option<DecoderResult<DecodedPicture>> {
        self.ready().ok()?.poll_decoded()
    }

    fn flush(&mut self) {
        if let Ok(decoder) = self.ready() {
            decoder.flush();
        }
    }

    fn decode_yuv420(&mut self, data: &[u8]) -> DecoderResult<Yuv420Frame> {
        self.ready()?.decode_yuv420(data)
    }

    fn decode_yuv420_into(&mut self, data: &[u8], out: &mut Yuv420Frame) -> DecoderResult<()> {
        self.ready()?.decode_yuv420_into(data, out)
    }

    fn supports_yuv420(&self) -> bool {
        matches!(&self.state, State::Ready(decoder) if decoder.supports_yuv420())
    }

    fn wait_until_ready(&mut self) -> bool {
        if let State::Starting(receiver) = &self.state {
            self.state = match receiver.recv_timeout(START_TIMEOUT) {
                Ok(Some(decoder)) => State::Ready(decoder),
                Ok(None) => State::Unavailable,
                Err(_) => {
                    tracing::warn!("rdp: the H.264 decoder did not start in time");
                    State::Unavailable
                }
            };
        }
        match &mut self.state {
            State::Ready(decoder) => decoder.wait_until_ready(),
            _ => false,
        }
    }

    fn reset(&mut self) {
        if let Ok(decoder) = self.ready() {
            decoder.reset();
        }
    }

    fn discard_pending(&mut self) {
        if let Ok(decoder) = self.ready() {
            decoder.discard_pending();
        }
    }
}
