//! Cloud-provider plugin subsystem.
//!
//! Cloud providers (`aws`, future `gcp` / `azure` / `k8s`) ship as
//! standalone binaries the app downloads on demand and spawns as
//! subprocesses, speaking line-delimited JSON-RPC 2.0 over stdio (the
//! contract lives in `oryxis-plugin-protocol`).
//!
//! Module map:
//!
//! - [`host`]: `PluginHost`, spawn, JSON-RPC multiplexer, lifecycle
//!   (idle teardown, restart on crash).
//! - [`manifest`]: parse the hosted manifest JSON, filter by
//!   protocol + `min_app`, pick the best version.
//! - [`verify`]: Ed25519 verify-only over downloaded binaries.
//! - [`download`]: reqwest GET, SHA-256 + signature gate, atomic
//!   write into the version cache.
//! - [`cache`]: on-disk layout under `~/.oryxis/plugins/`, keep the
//!   last two versions per provider.
//!
//! This whole subsystem is inert until the cloud dispatch path is
//! rewired onto it (`PluginProvider`, a later PR). It compiles and is
//! unit-tested here but nothing calls it yet.

pub mod cache;
pub mod download;
pub mod host;
pub mod manifest;
pub mod provider;
pub mod seed;
pub mod verify;

/// True when a freshly-built plugin binary sits next to the app
/// executable, which the dev loop treats as installed so a
/// `cargo build` + restart picks up plugin edits without going
/// through the cache.
///
/// The single authority for that question. `detect_status` (does the
/// UI call it installed) and `resolve_binary` (what gets spawned) both
/// ask here rather than probing separately: two answers to one
/// question means a provider the panel calls a DevBuild while the host
/// spawns something else.
///
/// A harness run never sees a dev binary. The sandbox exists so a run
/// starts from first-run state whatever the machine looks like, and
/// `target/debug` is machine state that the `$HOME` redirect cannot
/// reach: with the cloud plugins built, `cloud-open-plugins.ice` fails
/// on a developer's box and passes in CI, which is the least useful
/// shape a test can have.
pub fn dev_binary_present(provider_id: &str) -> bool {
    #[cfg(debug_assertions)]
    {
        #[cfg(feature = "harness")]
        if crate::harness::is_sandboxed() {
            return false;
        }
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            return dir.join(cache::binary_name(provider_id)).exists();
        }
    }
    let _ = provider_id;
    false
}

/// Whether `binary` is the one [`dev_binary_present`] speaks of: beside the
/// app executable, not in the cache.
pub(crate) fn is_dev_binary(binary: &std::path::Path) -> bool {
    std::env::current_exe().is_ok_and(|exe| exe.parent() == binary.parent())
}

pub use host::PluginHost;
pub use manifest::{ManifestEntry, PlatformBinary, PluginManifest};
pub use provider::PluginProvider;

use std::path::PathBuf;

use oryxis_cloud::CloudError;

/// GitHub repo where plugin release artifacts and their `*.json`
/// manifests are published. `fetch_manifest` lists releases here,
/// filters by `<provider>-v*` tags, and downloads the highest
/// version's manifest from its release assets, no separate manifest
/// host involved.
pub const RELEASE_REPO: &str = "wilsonglasser/oryxis";

/// Unified error for every step of the plugin lifecycle, spawn,
/// JSON-RPC, manifest parsing, download, integrity. Kept as one enum
/// (rather than one per submodule) so call sites, and the eventual
/// `PluginProvider`, match on a single type.
#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    /// The plugin binary isn't present at the expected cache path.
    #[error("plugin binary not found: {0}")]
    BinaryNotFound(PathBuf),

    /// `Command::spawn` itself failed (missing exec bit, bad
    /// architecture, ENOEXEC, ...).
    #[error("failed to spawn plugin process: {0}")]
    Spawn(String),

    /// The plugin process exited or its stdout closed while a call
    /// was in flight. The host tears the connection down; the next
    /// call respawns.
    #[error("plugin process exited unexpectedly")]
    ProcessGone,

    /// A call didn't get a response within the call timeout.
    #[error("plugin call timed out after {0:?}")]
    Timeout(std::time::Duration),

    /// Malformed JSON-RPC, an unparseable params/result payload, or
    /// a failed `initialize` handshake.
    #[error("protocol error: {0}")]
    Protocol(String),

    /// Host and plugin share no common protocol version. The UI
    /// should tell the user to update one side or the other.
    #[error("no common protocol version (host {host:?}, plugin {plugin:?})")]
    VersionMismatch { host: Vec<u32>, plugin: Vec<u32> },

    /// The call reached the provider and the provider returned a
    /// `CloudError`. Carried through verbatim from the wire.
    #[error("provider error: {0}")]
    Provider(#[from] CloudError),

    /// The manifest JSON was missing, unreachable, or malformed, or
    /// carried no version compatible with this app build.
    #[error("manifest error: {0}")]
    Manifest(String),

    /// The binary download failed (HTTP error, connection dropped).
    #[error("download failed: {0}")]
    Download(String),

    /// SHA-256 mismatch or Ed25519 signature rejection on a
    /// downloaded binary.
    #[error("integrity check failed: {0}")]
    Integrity(String),

    /// Filesystem error working with the cache directory.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    /// Offline mode is on (`crate::offline`): nothing was dialled.
    /// Distinct from `Download` so the panel and the install modal can
    /// point at the switch instead of at a firewall.
    #[error("offline mode is on; plugin downloads are paused")]
    Offline,
}

impl PluginError {
    /// Stable i18n key for showing this error in the UI. The raw
    /// `Display` text is detailed (file paths, byte counts, HTTP
    /// codes, signature bytes) and goes through `tracing` for the
    /// log file; what the user sees is a short translated phrase
    /// per variant. Keep these aligned with the keys defined in
    /// `crate::i18n` for every language.
    pub fn i18n_key(&self) -> &'static str {
        match self {
            Self::BinaryNotFound(_) => "plugin_err_binary_not_found",
            Self::Spawn(_) => "plugin_err_spawn",
            Self::ProcessGone => "plugin_err_process_gone",
            Self::Timeout(_) => "plugin_err_timeout",
            Self::Protocol(_) => "plugin_err_protocol",
            Self::VersionMismatch { .. } => "plugin_err_version_mismatch",
            Self::Provider(_) => "plugin_err_provider",
            Self::Manifest(_) => "plugin_err_manifest",
            Self::Download(_) => "plugin_err_download",
            Self::Integrity(_) => "plugin_err_integrity",
            Self::Io(_) => "plugin_err_io",
            Self::Offline => "plugin_err_offline",
        }
    }
}
