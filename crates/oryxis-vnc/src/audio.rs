//! QEMU's audio (rfbproto 7.5.11 / 7.6.6): a server that announces the
//! QEMU Audio pseudo-encoding streams the machine's sound as raw samples
//! in the format the client set. The samples are played through the same
//! backend the RDP session's sound uses (IronRDP's cpal player: device
//! loss, latency and the ring buffer handled there), handed in as 16-bit
//! PCM blocks; the format asked of QEMU is the first 16-bit layout the
//! output device takes.

use std::borrow::Cow;
use std::sync::{Arc, Mutex};

use ironrdp_rdpsnd::client::RdpsndClientHandler as _;
use ironrdp_rdpsnd::pdu::{AudioFormat, WaveFormat};

/// QEMU's sample format for signed 16-bit samples.
pub(crate) const S16: u8 = 3;

/// Where the session's sound goes.
pub(crate) enum Player {
    /// This machine's output device.
    Device(Box<ironrdp_rdpsnd_native::cpal::RdpsndBackend>, AudioFormat),
    /// A test's buffer (`VncConfig::audio_tap`), with the format asked.
    Tap(Arc<Mutex<Vec<u8>>>, AudioFormat),
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Player::Device(..) => "Player::Device",
            Player::Tap(..) => "Player::Tap",
        })
    }
}

/// 16-bit PCM at `channels` and `rate`.
fn pcm(channels: u16, rate: u32) -> AudioFormat {
    AudioFormat {
        format: WaveFormat::PCM,
        n_channels: channels,
        n_samples_per_sec: rate,
        n_avg_bytes_per_sec: rate * u32::from(channels) * 2,
        n_block_align: channels * 2,
        bits_per_sample: 16,
        data: None,
    }
}

impl Player {
    /// A player for this machine's output device, in the first layout it
    /// takes (stereo before mono, 48 kHz before 44.1 kHz).
    pub(crate) fn device() -> Self {
        let backend = ironrdp_rdpsnd_native::cpal::RdpsndBackend::new();
        let candidates = [pcm(2, 48_000), pcm(2, 44_100), pcm(1, 48_000), pcm(1, 44_100)];
        let format = backend.choose_formats(&candidates).into_iter().next().unwrap_or_else(|| pcm(2, 48_000));
        Player::Device(Box::new(backend), format)
    }

    /// A player that keeps the samples in `tap`, asking for stereo 48 kHz.
    pub(crate) fn tap(tap: Arc<Mutex<Vec<u8>>>) -> Self {
        Player::Tap(tap, pcm(2, 48_000))
    }

    fn format(&self) -> &AudioFormat {
        match self {
            Player::Device(_, format) | Player::Tap(_, format) => format,
        }
    }

    /// The client messages that set the format and start the stream.
    pub(crate) fn start(&self, out: &mut Vec<u8>) {
        let format = self.format();
        // SetFormat (operation 2): signed 16-bit, the channels, the rate.
        out.extend_from_slice(&[255, 1, 0, 2, S16, format.n_channels as u8]);
        out.extend_from_slice(&format.n_samples_per_sec.to_be_bytes());
        // Enable (operation 0).
        out.extend_from_slice(&[255, 1, 0, 0]);
    }

    /// A block of samples (little-endian 16-bit, whole frames).
    pub(crate) fn play(&mut self, samples: &[u8]) {
        match self {
            Player::Device(backend, format) => backend.wave(format, 0, Cow::Borrowed(samples)),
            Player::Tap(tap, _) => {
                if let Ok(mut tap) = tap.lock() {
                    tap.extend_from_slice(samples);
                }
            }
        }
    }

    /// The stream ended: what is queued plays out, the device closes.
    pub(crate) fn end(&mut self) {
        if let Player::Device(backend, _) = self {
            backend.close();
        }
    }
}
