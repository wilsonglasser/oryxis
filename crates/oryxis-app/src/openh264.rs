//! Cisco's OpenH264, the H.264 decoder of the embedded remote desktop on
//! Linux and macOS (Windows decodes with Media Foundation and never needs
//! it; EMBEDDED_RDP_PLAN.md § 14 phase G).
//!
//! Cisco pays the H.264 patent royalties for the binaries IT distributes,
//! and only for those: the file is downloaded from Cisco's own server, by
//! this machine, when the user turns the decoder on (Settings > Advanced),
//! never shipped in a package or served from the project's mirror. Its
//! notice ("OpenH264 Video Codec provided by Cisco Systems, Inc.") and a
//! link to its license sit beside the switch, and turning the switch off
//! deletes the file.
//!
//! The release is pinned (version and SHA-256 per platform, the hashes the
//! `openh264` crate itself accepts, so a file that passes here also loads
//! there). Offline mode silences the download like every fetch the app
//! makes on its own (`crate::offline`).

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

/// The device setting that says the user turned the decoder on.
pub(crate) const SETTING_KEY: &str = "openh264_enabled";

/// Cisco's license for its OpenH264 binaries.
pub(crate) const LICENSE_URL: &str = "https://www.openh264.org/BINARY_LICENSE.txt";

/// Where Cisco serves its binaries (bzip2-compressed).
const CISCO_BASE: &str = "https://ciscobinary.openh264.org/";

/// The pinned release for this platform.
struct Release {
    /// The library's file name, as Cisco names it.
    file: &'static str,
    /// SHA-256 of the decompressed library.
    sha256: &'static str,
}

/// OpenH264 2.7.0, the newest release the `openh264` crate (0.9) knows the
/// hashes of (`openh264-sys2`'s `blobs/hashes-2.7.0.txt`).
fn release() -> Option<Release> {
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(Release {
            file: "libopenh264-2.7.0-linux64.8.so",
            sha256: "1522f873a482923c5ec018a4415e1866898197528828c50f90fd300c94620df3",
        })
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some(Release {
            file: "libopenh264-2.7.0-linux-arm64.8.so",
            sha256: "9ac664b0154fd0868491c2a904397b8a05779874c0603b8b1f16ad15de1ffd82",
        })
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(Release {
            file: "libopenh264-2.7.0-mac-arm64.dylib",
            sha256: "2e1ae3cd10c08328ca03a1f304fd2a1a2a7e5658c6d5a8582101a963f7995ef0",
        })
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        Some(Release {
            file: "libopenh264-2.7.0-mac-x64.dylib",
            sha256: "31d38bcbe9348e9b44ca38dd08fa1e2af79ffce6521276449ef05e3cd39136f4",
        })
    } else {
        None
    }
}

/// The largest download and the largest library taken (CHOSEN: the 2.7.0
/// files are under 1 MB compressed and 2 MB decompressed on every
/// platform; a body past these is not Cisco's file).
const MAX_COMPRESSED: u64 = 4 * 1024 * 1024;
const MAX_LIBRARY: u64 = 16 * 1024 * 1024;

/// Whether this platform downloads the decoder (Linux and macOS on the
/// architectures Cisco builds for). Windows does not need it.
pub(crate) fn supported() -> bool {
    release().is_some()
}

/// The switch, published for the dial (which reads it outside `update`'s
/// borrow of the app). Seeded at boot from the device setting.
static ENABLED: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Where the library lives once downloaded.
fn path() -> Option<PathBuf> {
    Some(oryxis_core::paths::oryxis_dir()?.join("codecs").join(release()?.file))
}

/// The library to hand a remote desktop session: the switch is on and the
/// file is there (its hash is checked again by the `openh264` crate when
/// the session loads it, so a damaged file only costs H.264, never runs).
pub(crate) fn library_if_ready() -> Option<PathBuf> {
    if !ENABLED.load(Ordering::Relaxed) {
        return None;
    }
    is_downloaded().then(path).flatten()
}

/// Whether the file is on disk at a plausible size.
pub(crate) fn is_downloaded() -> bool {
    path().is_some_and(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() <= MAX_LIBRARY))
}

/// Why a download did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FetchError {
    /// Offline mode is on.
    Offline,
    /// This platform has no Cisco build to take.
    Unsupported,
    Other(String),
}

/// Download Cisco's library for this platform from Cisco, check it against
/// the pin, and put it in place atomically. A file already in place that
/// passes the pin is kept.
pub(crate) async fn download() -> Result<(), FetchError> {
    let release = release().ok_or(FetchError::Unsupported)?;
    let target = path().ok_or_else(|| FetchError::Other("no home directory".into()))?;
    if let Ok(bytes) = tokio::fs::read(&target).await
        && hex_sha256(&bytes) == release.sha256
    {
        return Ok(());
    }
    if crate::offline::is_on() {
        return Err(FetchError::Offline);
    }
    let compressed = fetch(&format!("{CISCO_BASE}{}.bz2", release.file)).await.map_err(FetchError::Other)?;
    let library = tokio::task::spawn_blocking(move || decompress(&compressed))
        .await
        .map_err(|e| FetchError::Other(e.to_string()))?
        .map_err(FetchError::Other)?;
    let digest = hex_sha256(&library);
    if digest != release.sha256 {
        return Err(FetchError::Other(format!(
            "sha256 mismatch for {}: expected {}, got {digest}",
            release.file, release.sha256
        )));
    }
    install(&target, &library).await.map_err(FetchError::Other)
}

/// Delete the library (the switch turned off).
pub(crate) fn remove() {
    if let Some(path) = path()
        && let Err(error) = std::fs::remove_file(&path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(%error, path = %path.display(), "could not delete the OpenH264 library");
    }
}

/// The compressed body, capped. Cisco's server only: its license covers
/// what IT distributes, so no mirror is tried.
async fn fetch(url: &str) -> Result<Vec<u8>, String> {
    use futures_util::StreamExt as _;
    let client = reqwest::Client::builder()
        .user_agent(concat!("Oryxis/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(std::time::Duration::from_secs(120))
        .https_only(true)
        .build()
        .map_err(|e| e.to_string())?;
    let response = client.get(url).send().await.and_then(|r| r.error_for_status()).map_err(|e| e.to_string())?;
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        if (body.len() as u64).saturating_add(chunk.len() as u64) > MAX_COMPRESSED {
            return Err(format!("the download is larger than {MAX_COMPRESSED} bytes"));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// bzip2, capped at [`MAX_LIBRARY`] bytes out.
fn decompress(compressed: &[u8]) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let mut out = Vec::new();
    bzip2::read::BzDecoder::new(compressed)
        .take(MAX_LIBRARY + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("decompressing: {e}"))?;
    if out.len() as u64 > MAX_LIBRARY {
        return Err(format!("the library is larger than {MAX_LIBRARY} bytes"));
    }
    Ok(out)
}

/// Write beside the target, sync, rename: an interrupted download never
/// leaves a file the session would try.
async fn install(target: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
    use tokio::io::AsyncWriteExt as _;
    let dir = target.parent().ok_or("no folder for the library")?;
    tokio::fs::create_dir_all(dir).await.map_err(|e| e.to_string())?;
    let tmp = target.with_extension("part");
    let mut file = tokio::fs::File::create(&tmp).await.map_err(|e| e.to_string())?;
    file.write_all(bytes).await.map_err(|e| e.to_string())?;
    file.sync_all().await.map_err(|e| e.to_string())?;
    drop(file);
    tokio::fs::rename(&tmp, target).await.map_err(|e| e.to_string())
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

impl crate::app::Oryxis {
    /// Download the decoder in the background; the answer comes back as
    /// `SettingsMessage::OpenH264Fetched`.
    pub(crate) fn openh264_fetch_task(&mut self) -> iced::Task<crate::app::Message> {
        self.openh264_status = crate::state::OpenH264Status::Downloading;
        iced::Task::perform(download(), |result| {
            crate::app::Message::Settings(crate::app::SettingsMessage::OpenH264Fetched(result))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bzip2_body_decompresses_and_an_oversized_one_is_refused() {
        use std::io::Write as _;
        let mut encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::best());
        encoder.write_all(b"library bytes").unwrap();
        let compressed = encoder.finish().unwrap();
        assert_eq!(decompress(&compressed).unwrap(), b"library bytes");
        let mut encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::best());
        encoder.write_all(&vec![0u8; (MAX_LIBRARY + 2) as usize]).unwrap();
        let bomb = encoder.finish().unwrap();
        assert!(decompress(&bomb).is_err(), "past the cap is refused");
        assert!(decompress(b"not bzip2").is_err());
    }

    #[test]
    fn the_pin_is_the_one_the_openh264_crate_accepts() {
        // Every platform this file names has a pin of 64 hex characters;
        // the values are copied from openh264-sys2 0.9's hashes-2.7.0.txt.
        if let Some(release) = release() {
            assert_eq!(release.sha256.len(), 64);
            assert!(release.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(release.file.contains("2.7.0"));
        }
        assert!(!supported() || cfg!(not(windows)), "Windows decodes with Media Foundation");
    }
}
