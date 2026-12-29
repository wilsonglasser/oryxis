//! Auto-update, queries GitHub releases on startup, prompts the user if a
//! newer version is available, downloads the platform artifact, and applies
//! it so the app can relaunch on the new version. Installed copies hand off
//! to the platform installer; copies nobody installed (the Windows portable
//! zip, a Linux AppImage, the nightly bare binary) swap themselves in place,
//! and so does the macOS app, on both channels (`crate::app_bundle`).
//!
//! Flow:
//!   1. `check_latest_release()`, async HTTP GET to GitHub releases/latest
//!   2. UI compares `tag_name` against `env!("CARGO_PKG_VERSION")`; if newer
//!      and not in `skipped_version`, shows a modal with 3 options:
//!        - **Skip this version** → persists tag into vault `settings` table
//!        - **Remind me later** → dismisses, asks next launch
//!        - **Update now** → triggers `download_installer` + `launch_installer_and_exit`
//!   3. During download, the UI shows a progress bar via streaming bytes.

use std::path::PathBuf;

use oryxis_plugin_protocol::release;

/// Hard-coded release repo, kept in one place so publishing the app to a
/// fork or mirror requires a single edit.
pub const RELEASE_REPO: &str = "wilsonglasser/oryxis";

/// The release stream the auto-updater follows. Persisted as the
/// `update_channel` setting (`"stable"` / `"nightly"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UpdateChannel {
    #[default]
    Stable,
    Nightly,
}

impl UpdateChannel {
    pub fn from_setting(s: &str) -> Self {
        match s {
            "nightly" => Self::Nightly,
            _ => Self::Stable,
        }
    }

    pub fn as_setting(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Nightly => "nightly",
        }
    }
}

/// Selectable channels for the settings picker, in display order.
pub const UPDATE_CHANNELS: [UpdateChannel; 2] = [UpdateChannel::Stable, UpdateChannel::Nightly];

// `pick_list` requires its option type to implement `Display` even when a
// mapper closure handles the visible label, so provide a plain fallback.
// The settings picker maps through i18n; this is only the default.
impl std::fmt::Display for UpdateChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Stable => "Stable",
            Self::Nightly => "Nightly",
        })
    }
}

/// Channel this binary was built for, baked in by `build.rs`. Stable for
/// tagged releases and local builds; nightly only for the rolling CI
/// build. Used so a user who flips back to the stable channel from a
/// nightly binary is offered a clean stable build instead of being
/// stranded (the nightly's `CARGO_PKG_VERSION` would read as "not newer").
pub fn build_channel() -> UpdateChannel {
    UpdateChannel::from_setting(env!("ORYXIS_CHANNEL"))
}

/// This build as it is quoted everywhere it shows (About, the status bar,
/// the update check): the version, and on the nightly channel the commit,
/// since every nightly between two releases carries the same version.
pub(crate) fn build_label() -> String {
    match build_channel() {
        UpdateChannel::Nightly => format!(
            "v{} nightly ({})",
            env!("CARGO_PKG_VERSION"),
            env!("ORYXIS_GIT_SHA").chars().take(7).collect::<String>(),
        ),
        UpdateChannel::Stable => format!("v{}", env!("CARGO_PKG_VERSION")),
    }
}

/// How an update is applied once downloaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateArtifact {
    /// A platform installer (NSIS / AppImage) handed off to the OS. The
    /// stable channel's mechanism for installed copies.
    Installer,
    /// The macOS `.dmg`, on either channel: the app in it replaces the
    /// `.app` this process runs from.
    MacApp,
    /// A bare executable that replaces the running binary in place. The
    /// nightly channel's mechanism, no installer is published for it.
    Binary,
    /// The Windows portable zip (`oryxis-windows-<arch>.zip`, a bare
    /// signed exe inside). Extracted, then the exe swaps the running
    /// binary through the same helper the nightly channel uses: handing
    /// a portable user the NSIS installer would lay down a SECOND,
    /// installed copy instead of updating the one they run (issue #180).
    /// On macOS, the tarball for a binary that runs outside an app.
    PortableArchive,
    /// A stable AppImage replacing the running image file in place. The
    /// swap target is `$APPIMAGE` (the image on disk), never
    /// `current_exe` (the read-only mounted squashfs).
    AppImage,
    /// A Debian package install served by the Oryxis apt repository:
    /// nothing is downloaded, the system's package manager installs the
    /// build, so the offer hands over the command ([`AptMove::command`]).
    Apt(AptMove),
}

/// What a Debian package install runs to reach the offered build. The
/// repository has two suites carrying the same `oryxis` package
/// (.github/scripts/build_apt_repo.sh): `stable`, enrolled by the .deb,
/// and `nightly`, enrolled by its own entry, whose versions sort above the
/// release they follow. Which command applies depends on the channel
/// wanted, the channel this build is, and which entries are present
/// ([`apt_move`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AptMove {
    /// The enrolled suites already carry the offered build.
    Upgrade,
    /// Onto the nightly channel: write the nightly entry, then upgrade
    /// (the nightly sorts above the stable build installed).
    JoinNightly,
    /// Back to the stable channel from a nightly: remove the nightly
    /// entry when it is there and take the stable suite's build, a
    /// DOWNGRADE to apt, which `--only-upgrade` would never do.
    LeaveNightly {
        /// Whether the nightly entry is on disk to be removed.
        enrolled: bool,
    },
}

/// The deb822 entry of the `nightly` suite, as served at
/// dl.oryxis.app/apt/oryxis-nightly.sources. Not owned by the package
/// (the .deb's conffile stays the stable entry, so no dpkg prompt): the
/// join writes it, the leave removes it.
pub const APT_NIGHTLY_SOURCES: &str = "/etc/apt/sources.list.d/oryxis-nightly.sources";
const APT_NIGHTLY_ENTRY: &str = include_str!("../../../resources/apt/oryxis-nightly.sources");

impl AptMove {
    /// The command line handed to the user (Copy in the update offer).
    pub fn command(self) -> String {
        const UPGRADE: &str = "sudo apt update && sudo apt install --only-upgrade oryxis";
        match self {
            Self::Upgrade => UPGRADE.to_string(),
            // Written with printf, not fetched: no curl on a stock Ubuntu
            // desktop, and the entry is visible in what the user pastes.
            // The keyring it names is the one the package installed.
            Self::JoinNightly => format!(
                "printf '{}' | sudo tee {APT_NIGHTLY_SOURCES} >/dev/null && {UPGRADE}",
                APT_NIGHTLY_ENTRY.replace('\n', "\\n"),
            ),
            Self::LeaveNightly { enrolled } => {
                let take = "sudo apt update && sudo apt install --allow-downgrades oryxis/stable";
                if enrolled {
                    format!("sudo rm {APT_NIGHTLY_SOURCES} && {take}")
                } else {
                    take.to_string()
                }
            }
        }
    }
}

/// Why an update check failed, kept separate from "no update available"
/// so the UI can report the truth instead of claiming up-to-date while
/// the network is down or firewalled (issue #38).
#[derive(Debug, Clone)]
pub enum UpdateError {
    /// DNS / connect / timeout / TLS failure, with a concise root cause.
    Network(String),
    /// Non-2xx HTTP status from the GitHub API.
    Http(u16),
    /// Payload didn't contain the expected fields.
    Parse,
    /// Offline mode is on (`crate::offline`): nothing was dialled. A
    /// variant of its own so Settings > About can say so in the active
    /// language instead of rendering a network failure.
    Offline,
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::Network(cause) => write!(f, "{cause}"),
            UpdateError::Http(status) => write!(f, "HTTP {status}"),
            UpdateError::Parse => write!(f, "unexpected API response"),
            UpdateError::Offline => write!(f, "offline mode"),
        }
    }
}

/// Settings > About status line for the manual update check. An enum
/// (not a pre-rendered string) so the view picks color + i18n at render
/// time and language switches don't strand a stale English string.
#[derive(Debug, Clone, PartialEq)]
pub enum UpdateStatus {
    Checking,
    UpToDate,
    Failed(String),
    /// A check was asked for while offline mode is on. Not a failure:
    /// the row points at the switch instead of offering a retry.
    Offline,
}

/// Boil a reqwest error chain down to its root cause, the part the user
/// can act on ("failed to lookup address", "connection refused", ...).
fn concise_cause(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return "timeout".to_string();
    }
    let mut src: &dyn std::error::Error = e;
    while let Some(inner) = src.source() {
        src = inner;
    }
    src.to_string()
}

/// Which build an offer is for, as the release listing put it. Nothing
/// signs that listing, so the downloaded file has to say the same
/// (`check_release`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offered {
    /// A tagged release, by version.
    Stable(String),
    /// A nightly build, by commit.
    Nightly(String),
}

/// Release metadata extracted from the GitHub API payload.
#[derive(Debug, Clone)]
pub struct UpdateInfo {
    /// Version without the leading `v` (e.g. `0.3.2`), or `nightly
    /// (<sha>)` for the nightly channel.
    pub version: String,
    /// What the download must be signed as.
    pub offered: Offered,
    /// HTML page for the release (for "What's new").
    pub html_url: String,
    /// Release notes body (markdown), preview shown in the modal.
    pub body: String,
    /// Download URL for the installer asset matching this platform.
    pub installer_url: Option<String>,
    /// Installer file name (used when saving to temp).
    pub installer_name: Option<String>,
    /// Whether to launch an installer or swap the binary in place.
    pub artifact: UpdateArtifact,
}

/// An update whose artifact is downloaded and waiting to be applied.
///
/// Kept apart from the offer (`Oryxis::pending_update`) so declining
/// the restart keeps the download: the next "Update now" for the same
/// version installs it instead of fetching it again, and Settings >
/// About offers the restart while it waits.
#[derive(Debug, Clone)]
pub struct ReadyUpdate {
    pub info: UpdateInfo,
    pub path: std::path::PathBuf,
}

/// Query the GitHub API for an available update on the given channel.
/// `Ok(None)` means genuinely up to date; failures (network, HTTP,
/// parse) come back as `Err` so callers can distinguish. The silent
/// boot check logs and ignores errors; the manual check surfaces them.
pub async fn check_latest_release(
    channel: UpdateChannel,
) -> Result<Option<UpdateInfo>, UpdateError> {
    // The gate lives here, not at the three call sites (boot, manual,
    // channel switch): a fourth added later inherits it.
    if crate::offline::is_on() {
        return Err(UpdateError::Offline);
    }
    match channel {
        UpdateChannel::Stable => check_stable().await,
        UpdateChannel::Nightly => check_nightly().await,
    }
}

/// Fetch a release JSON payload from a `releases/...` API path.
async fn fetch_release(path: &str) -> Result<serde_json::Value, UpdateError> {
    let url = format!("https://api.github.com/repos/{RELEASE_REPO}/{path}");
    let client = reqwest::Client::builder()
        .user_agent(concat!("Oryxis/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(10))
        .https_only(true)
        .build()
        .map_err(|e| UpdateError::Network(concise_cause(&e)))?;
    // Mirror-aware: configured mirror first, direct as the fallback
    // (see `crate::net_mirror`); the Ed25519 gate in the download
    // path keeps any mirror untrusted.
    let mut last = UpdateError::Parse;
    for candidate in crate::net_mirror::candidates(&url) {
        match client.get(&candidate).send().await {
            Ok(resp) if resp.status().is_success() => {
                // A 200 with a bad or oversized body (a captive portal /
                // block page answering 200, or a hostile mirror serving a
                // giant payload to OOM us) must fall through to the next
                // candidate, not abort the whole check: that is exactly
                // the network the Auto fallback exists for.
                match read_capped_text(resp, MAX_RELEASE_JSON).await {
                    Ok(body) => match serde_json::from_str(&body) {
                        Ok(v) => return Ok(v),
                        Err(_) => last = UpdateError::Parse,
                    },
                    Err(e) => last = e,
                }
            }
            Ok(resp) => last = UpdateError::Http(resp.status().as_u16()),
            Err(e) => last = UpdateError::Network(concise_cause(&e)),
        }
    }
    Err(last)
}

/// Release JSON is a few KB; cap the read at 1 MiB so an untrusted
/// mirror can't stream an unbounded body as an OOM lever.
const MAX_RELEASE_JSON: usize = 1024 * 1024;

/// Read a response body to a `String` with a hard byte cap, streaming so
/// the cap bites before the whole payload is buffered. Over-cap or
/// non-UTF-8 is reported as `Parse` (the caller then tries the next
/// mirror candidate).
async fn read_capped_text(
    mut resp: reqwest::Response,
    cap: usize,
) -> Result<String, UpdateError> {
    let mut buf = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| UpdateError::Network(concise_cause(&e)))?
    {
        if buf.len() + chunk.len() > cap {
            return Err(UpdateError::Parse);
        }
        buf.extend_from_slice(&chunk);
    }
    String::from_utf8(buf).map_err(|_| UpdateError::Parse)
}

/// Stable channel: the newest tagged release. Normally only offered when
/// strictly newer than the running version, but a binary built on the
/// nightly channel always gets offered the latest stable so flipping the
/// channel toggle back actually lands the user on a stable build.
async fn check_stable() -> Result<Option<UpdateInfo>, UpdateError> {
    let json = fetch_release("releases/latest").await?;
    let tag = json
        .get("tag_name")
        .and_then(|v| v.as_str())
        .ok_or(UpdateError::Parse)?
        .trim_start_matches('v')
        .to_string();
    let running_nightly = build_channel() == UpdateChannel::Nightly;
    if !stable_is_wanted(&tag, env!("CARGO_PKG_VERSION"), running_nightly) {
        return Ok(None);
    }
    let html_url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .ok_or(UpdateError::Parse)?
        .to_string();
    let body = json.get("body").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let artifact = stable_artifact();
    let (installer_url, installer_name) = pick_asset(&json, artifact);
    Ok(Some(UpdateInfo {
        offered: Offered::Stable(tag.clone()),
        version: tag,
        html_url,
        body,
        installer_url,
        installer_name,
        artifact,
    }))
}

/// Whether release `tag` is an update for a build of version `current`.
///
/// The way back from a nightly may land on the version it was built from,
/// but never on an older release: the vault may have moved on, and an old
/// listing is all it would take to send someone back to a build with known
/// holes.
fn stable_is_wanted(tag: &str, current: &str, running_nightly: bool) -> bool {
    if running_nightly { !is_newer(current, tag) } else { is_newer(tag, current) }
}

/// How a stable update applies on this machine. Installer everywhere,
/// with the in-place exceptions: a Windows portable copy (no NSIS
/// uninstaller beside the exe) swaps its binary from the portable zip,
/// a Linux AppImage replaces the image file it was launched from, and
/// macOS, which has no installer, replaces the app (or the bare binary).
fn stable_artifact() -> UpdateArtifact {
    if mac_app().is_some() {
        UpdateArtifact::MacApp
    } else if cfg!(target_os = "macos") || is_portable_install() {
        UpdateArtifact::PortableArchive
    } else if appimage_path().is_some() {
        UpdateArtifact::AppImage
    } else if let Some(step) = apt_move(apt_install(), UpdateChannel::Stable, build_channel()) {
        UpdateArtifact::Apt(step)
    } else {
        UpdateArtifact::Installer
    }
}

/// How a nightly update applies: the bare binary swapped in place, except
/// on a Debian package install, whose `/usr/bin/oryxis` is dpkg's (and
/// root's: the swap could not even stage beside it), where apt installs
/// the `nightly` suite's package, and in a macOS app, which is replaced
/// whole.
fn nightly_artifact() -> UpdateArtifact {
    if mac_app().is_some() {
        return UpdateArtifact::MacApp;
    }
    match apt_move(apt_install(), UpdateChannel::Nightly, build_channel()) {
        Some(step) => UpdateArtifact::Apt(step),
        None => UpdateArtifact::Binary,
    }
}

/// The `.app` this process runs from.
#[cfg(target_os = "macos")]
fn mac_app() -> Option<PathBuf> {
    crate::app_bundle::enclosing_app(&std::env::current_exe().ok()?)
}

/// App bundles are a macOS concept.
#[cfg(not(target_os = "macos"))]
fn mac_app() -> Option<PathBuf> {
    None
}

/// A Debian package install: which of the repository's two entries are
/// on disk (resources/apt/oryxis.sources, owned by the package, and
/// [`APT_NIGHTLY_SOURCES`], written by the join).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AptInstall {
    pub stable: bool,
    pub nightly: bool,
}

/// What dpkg lists for the package, and the stable entry the .deb
/// installs.
#[cfg(target_os = "linux")]
const DPKG_LIST: &str = "/var/lib/dpkg/info/oryxis.list";
#[cfg(target_os = "linux")]
const APT_SOURCES: &str = "/etc/apt/sources.list.d/oryxis.sources";

/// This process as a Debian package install: `Some` when it is the binary
/// the `oryxis` package installed, with the repository entries present.
#[cfg(target_os = "linux")]
pub(crate) fn apt_install() -> Option<AptInstall> {
    use std::path::Path;
    let exe = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
    let listed = std::fs::read_to_string(DPKG_LIST).ok();
    apt_install_from(exe.as_deref(), listed.as_deref()).then(|| AptInstall {
        stable: Path::new(APT_SOURCES).is_file(),
        nightly: Path::new(APT_NIGHTLY_SOURCES).is_file(),
    })
}

/// Debian packages are a Linux concept.
#[cfg(not(target_os = "linux"))]
pub(crate) fn apt_install() -> Option<AptInstall> {
    None
}

/// Whether the running binary is the packaged `/usr/bin/oryxis` and dpkg
/// lists that file as the package's, so it can be tested.
#[cfg(any(target_os = "linux", test))]
fn apt_install_from(exe: Option<&std::path::Path>, dpkg_list: Option<&str>) -> bool {
    const EXE: &str = "/usr/bin/oryxis";
    exe.is_some_and(|exe| exe == std::path::Path::new(EXE))
        && dpkg_list.is_some_and(|list| list.lines().any(|line| line == EXE))
}

/// What a package install runs to reach a build of `want` while running
/// a build of `running`; `None` when apt cannot get there and the update
/// takes the platform's own path (no package install; a stable wanted
/// with the stable entry removed, which keeps the installer as before).
///
/// The nightly is reachable from any package install: its entry is
/// written by the join itself and names the keyring the package ships.
/// Stable with the nightly entry present, or from a nightly build, has to
/// LEAVE: with both suites enrolled apt takes the higher version, which
/// is the nightly.
pub(crate) fn apt_move(
    install: Option<AptInstall>,
    want: UpdateChannel,
    running: UpdateChannel,
) -> Option<AptMove> {
    let install = install?;
    match want {
        UpdateChannel::Nightly if install.nightly => Some(AptMove::Upgrade),
        UpdateChannel::Nightly => Some(AptMove::JoinNightly),
        UpdateChannel::Stable if !install.stable => None,
        UpdateChannel::Stable if install.nightly || running == UpdateChannel::Nightly => {
            Some(AptMove::LeaveNightly { enrolled: install.nightly })
        }
        UpdateChannel::Stable => Some(AptMove::Upgrade),
    }
}

/// Whether this Windows build runs as the portable zip: unpackaged (the
/// MSIX probe already refuses self-update elsewhere, but WindowsApps
/// also has no uninstaller, so it would read as portable here) and with
/// no NSIS uninstaller beside the exe. Both installers write
/// `uninstall.exe` into `$INSTDIR`, so its absence is a local,
/// path-independent signal that survives custom install directories.
#[cfg(target_os = "windows")]
pub(crate) fn is_portable_install() -> bool {
    if crate::packaged::is_packaged() {
        return false;
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| !dir.join("uninstall.exe").exists()))
        .unwrap_or(false)
}

/// Portable is a Windows-zip concept; every other platform's stable
/// artifact decision goes through the AppImage probe or the installer.
#[cfg(not(target_os = "windows"))]
pub(crate) fn is_portable_install() -> bool {
    false
}

/// The AppImage file this process was launched from, if any. The
/// AppImage runtime exports `APPIMAGE` with the absolute path of the
/// image on disk; `current_exe` inside the mounted squashfs is
/// read-only and useless as a swap target.
#[cfg(target_os = "linux")]
pub(crate) fn appimage_path() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("APPIMAGE")?);
    (p.is_absolute() && p.is_file()).then_some(p)
}

/// AppImage is Linux-only; elsewhere the probe never matches.
#[cfg(not(target_os = "linux"))]
pub(crate) fn appimage_path() -> Option<PathBuf> {
    None
}

/// Nightly channel: the rolling `nightly-latest` prerelease. Version
/// numbers don't move between nightlies, so "newer" means a different
/// target commit than the one baked into this binary. `/releases/latest`
/// skips prereleases, hence the explicit tag lookup.
///
/// The tag was `nightly` until 2026-07-16, when a release published
/// under GitHub's "release immutability" burned that name permanently
/// (a tag ever used by an immutable release can never be recreated).
/// Binaries older than the rename get a 404 here and fall back to the
/// mirror snapshot, which kept the `releases/nightly.json` path.
async fn check_nightly() -> Result<Option<UpdateInfo>, UpdateError> {
    let json = fetch_release("releases/tags/nightly-latest").await?;
    nightly_update(&json, env!("ORYXIS_GIT_SHA"), nightly_artifact())
}

/// What the published nightly offers a build of `local_sha`. A nightly
/// whose macOS jobs got no runner ships without this Mac's bare binary
/// (.github/scripts/nightly_macos.sh): the commit is newer, the build for
/// this platform is not, so there is nothing to offer. The `.dmg` a Mac
/// app installs does not tell: the previous nightly's stays published.
fn nightly_update(
    json: &serde_json::Value,
    local_sha: &str,
    artifact: UpdateArtifact,
) -> Result<Option<UpdateInfo>, UpdateError> {
    let remote_sha = nightly_commit(json).ok_or(UpdateError::Parse)?;
    // Dev build with no embedded SHA: can't compare, so never nag.
    if local_sha == "unknown" || commit_eq(&remote_sha, local_sha) {
        return Ok(None);
    }
    let html_url = json
        .get("html_url")
        .and_then(|v| v.as_str())
        .ok_or(UpdateError::Parse)?
        .to_string();
    let body = json.get("body").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let (installer_url, installer_name) = pick_asset(json, artifact);
    let applies = matches!(artifact, UpdateArtifact::Binary | UpdateArtifact::MacApp);
    let built = || pick_asset(json, UpdateArtifact::Binary).0.is_some();
    if applies && (installer_url.is_none() || !built()) {
        return Ok(None);
    }
    let short: String = remote_sha.chars().take(8).collect();
    Ok(Some(UpdateInfo {
        version: format!("nightly ({short})"),
        offered: Offered::Nightly(remote_sha),
        html_url,
        body,
        installer_url,
        installer_name,
        artifact,
    }))
}

/// Extract the commit the nightly release points at. The publish job
/// creates the tag with `--target <full-sha>`, so `target_commitish`
/// usually carries it; fall back to the short SHA in the release title
/// (`Nightly (abcdef12)`).
fn nightly_commit(json: &serde_json::Value) -> Option<String> {
    if let Some(tc) = json.get("target_commitish").and_then(|v| v.as_str())
        && tc.len() >= 7
        && tc.chars().all(|c| c.is_ascii_hexdigit())
    {
        return Some(tc.to_string());
    }
    let name = json.get("name").and_then(|v| v.as_str())?;
    let start = name.find('(')? + 1;
    let end = name[start..].find(')')? + start;
    let sha = &name[start..end];
    (sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit())).then(|| sha.to_string())
}

/// Compare two commit SHAs by their common-length prefix, so a short SHA
/// (8 hex from a title) matches the full 40-hex form.
fn commit_eq(a: &str, b: &str) -> bool {
    let n = a.len().min(b.len()).min(40);
    n >= 7 && a[..n].eq_ignore_ascii_case(&b[..n])
}

/// Strict "lhs > rhs" comparison over semantic-ish versions (major.minor.patch,
/// extra segments ignored). Returns false on parse failure so we never
/// prompt for a broken tag.
fn is_newer(lhs: &str, rhs: &str) -> bool {
    fn parse(s: &str) -> [u32; 3] {
        let mut out = [0u32; 3];
        for (i, seg) in s.split('.').take(3).enumerate() {
            let num: u32 = seg
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse()
                .unwrap_or(0);
            out[i] = num;
        }
        out
    }
    parse(lhs) > parse(rhs)
}

fn pick_asset(
    json: &serde_json::Value,
    artifact: UpdateArtifact,
) -> (Option<String>, Option<String>) {
    let assets = match json.get("assets").and_then(|v| v.as_array()) {
        Some(a) => a,
        None => return (None, None),
    };
    // Every asset ships with a detached signature and a checksum whose
    // names EXTEND the asset's own (`oryxis-setup-x86_64.exe.sig`), so
    // the substring match accepts them for both channels and only asset
    // ordering keeps the real installer winning. Exclude them
    // explicitly, everywhere: picking a sidecar downloads a base64
    // signature as the installer (verification then fails, so the cost
    // is a dead update, not code execution, but it is dead for every
    // user of that release).
    // The offline bundle (`oryxis-offline-<platform>-<arch>.tar.gz` /
    // `.zip`) satisfies the tarball and portable-zip fragments too, and
    // asset order alone would decide whether a portable user is handed a
    // 200 MB bundle as their update. It is never an update artifact: it
    // is a seed for a machine with no network (`crate::bundle`).
    let mut exclude = vec![".sig", ".sha256", "offline"];
    let want = match artifact {
        // apt fetches the package itself.
        UpdateArtifact::Apt(_) => return (None, None),
        // The AppImage IS this platform's stable asset, so both stable
        // shapes share the fragment table; what differs is only how the
        // download is applied.
        UpdateArtifact::Installer | UpdateArtifact::AppImage => {
            exclude.extend(platform_asset_exclude());
            platform_asset_fragment()
        }
        UpdateArtifact::MacApp => vec!["macos", std::env::consts::ARCH, ".dmg"],
        UpdateArtifact::PortableArchive => portable_archive_fragment(),
        UpdateArtifact::Binary => nightly_asset_fragment(),
    };
    for a in assets {
        let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let lname = name.to_lowercase();
        if !want.iter().all(|w| lname.contains(w)) {
            continue;
        }
        if exclude.iter().any(|w| lname.contains(w)) {
            continue;
        }
        let url = a.get("browser_download_url").and_then(|v| v.as_str()).map(|s| s.to_string());
        return (url, Some(name.to_string()));
    }
    (None, None)
}

/// On Windows we ship two installers: `oryxis-setup-x86_64.exe` (system,
/// `Program Files`, requires UAC) and `oryxis-user-setup-x86_64.exe`
/// (per-user, `%LOCALAPPDATA%`, no UAC). Pick the one matching the
/// running install so the auto-update preserves scope. On other
/// platforms the function returns `false` (no per-user concept).
#[cfg(target_os = "windows")]
pub(crate) fn is_per_user_install() -> bool {
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(_) => return false,
    };
    let local = match std::env::var_os("LOCALAPPDATA") {
        Some(v) => std::path::PathBuf::from(v),
        None => return false,
    };
    let exe_lc = exe.to_string_lossy().to_lowercase();
    let local_lc = local.to_string_lossy().to_lowercase();
    exe_lc.starts_with(&local_lc)
}

/// Substrings we expect inside the asset filename for the current
/// platform's INSTALLED stable artifact (portable Windows copies match
/// the zip via [`portable_archive_fragment`] instead, and macOS has no
/// installer). The release pipeline emits, per architecture:
///   • Windows x64:    `oryxis-setup-x86_64.exe` (NSIS, system / UAC)
///                     `oryxis-user-setup-x86_64.exe` (NSIS, per-user)
///   • Windows arm64:  `oryxis-setup-aarch64.exe` (NSIS, system / UAC)
///                     `oryxis-user-setup-aarch64.exe` (NSIS, per-user)
///                     `oryxis-windows-aarch64.zip` (portable fallback)
///   • Linux x64:      `oryxis-linux-x86_64.AppImage`
///   • Linux arm64:    `oryxis-linux-aarch64.AppImage`
///
/// We match by the most discriminating combination per platform, so a
/// future asset rename in only one of those slots doesn't silently
/// break the rest. Returns the empty list for platforms we don't ship
/// a per-arch installer for, the caller surfaces "no installer
/// asset for this platform" so the user falls back to manual install.
fn platform_asset_fragment() -> Vec<&'static str> {
    if cfg!(target_os = "windows") {
        if cfg!(target_arch = "x86_64") {
            #[cfg(target_os = "windows")]
            {
                if is_per_user_install() {
                    return vec!["user-setup", "x86_64", ".exe"];
                }
            }
            vec!["setup", "x86_64", ".exe"]
        } else if cfg!(target_arch = "aarch64") {
            #[cfg(target_os = "windows")]
            {
                if is_per_user_install() {
                    return vec!["user-setup", "aarch64", ".exe"];
                }
            }
            vec!["setup", "aarch64", ".exe"]
        } else {
            vec![]
        }
    } else if cfg!(target_os = "linux") {
        if cfg!(target_arch = "x86_64") {
            vec!["linux", "x86_64", ".appimage"]
        } else if cfg!(target_arch = "aarch64") {
            vec!["linux", "aarch64", ".appimage"]
        } else {
            vec![]
        }
    } else {
        vec![]
    }
}

/// Substrings that disqualify an otherwise matching asset. Used to keep
/// the Windows system fragment (`["setup", "<arch>", ".exe"]`) from
/// accidentally picking up `oryxis-user-setup-<arch>.exe`, which
/// satisfies all three substrings. Only the system path needs an
/// exclude rule, `user-setup` is already specific enough on its own.
fn platform_asset_exclude() -> Vec<&'static str> {
    if cfg!(target_os = "windows") {
        #[cfg(target_os = "windows")]
        {
            if is_per_user_install() {
                return vec![];
            }
        }
        return vec!["user-setup"];
    }
    vec![]
}

/// Substrings identifying the archive with the bare binary for this arch:
/// the Windows portable zip (`oryxis-windows-<arch>.zip`, the signed exe
/// plus docs), or `oryxis-macos-<arch>.tar.gz` for a Mac that runs the
/// binary outside an app.
fn portable_archive_fragment() -> Vec<&'static str> {
    if cfg!(target_os = "macos") {
        vec!["macos", std::env::consts::ARCH, ".tar.gz"]
    } else if cfg!(target_arch = "x86_64") {
        vec!["windows", "x86_64", ".zip"]
    } else if cfg!(target_arch = "aarch64") {
        vec!["windows", "aarch64", ".zip"]
    } else {
        vec![]
    }
}

/// Substrings identifying this platform's bare-binary nightly asset. The
/// nightly workflow publishes, per platform:
///   • Linux:    `oryxis-nightly-linux-<arch>.bin`
///   • macOS:    `oryxis-nightly-macos-aarch64.bin`, `-x86_64.bin`
///   • Windows:  `oryxis-nightly-windows-<arch>.exe`
/// The `.bin` / `.exe` suffix keeps the matcher from grabbing the
/// `.tar.gz` / `.zip` archives published under the same name stem.
fn nightly_asset_fragment() -> Vec<&'static str> {
    if cfg!(target_os = "windows") {
        if cfg!(target_arch = "x86_64") {
            vec!["nightly", "windows", "x86_64", ".exe"]
        } else if cfg!(target_arch = "aarch64") {
            vec!["nightly", "windows", "aarch64", ".exe"]
        } else {
            vec![]
        }
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            vec!["nightly", "macos", "aarch64", ".bin"]
        } else if cfg!(target_arch = "x86_64") {
            // Cross-compiled on the Apple Silicon runner (issue #283).
            vec!["nightly", "macos", "x86_64", ".bin"]
        } else {
            vec![]
        }
    } else if cfg!(target_os = "linux") {
        if cfg!(target_arch = "x86_64") {
            vec!["nightly", "linux", "x86_64", ".bin"]
        } else if cfg!(target_arch = "aarch64") {
            vec!["nightly", "linux", "aarch64", ".bin"]
        } else {
            vec![]
        }
    } else {
        vec![]
    }
}

/// The folder a download waits in between its signature check and the
/// moment it is applied. The app's own and closed to other accounts: in a
/// shared `/tmp`, under the asset's public name, another local user could
/// own the file first and swap it after the check.
fn download_dir_in(root: &std::path::Path) -> std::io::Result<PathBuf> {
    let dir = root.join("updates");
    std::fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

/// Download the installer to [`download_dir_in`], streaming chunks straight to
/// disk (an ~80 MB body no longer sits in RAM during the transfer) and
/// reporting real progress through the closure.
///
/// The artifact's release signature (the sibling `<asset>.release.sig`,
/// published by the release/nightly workflows) is then checked against the
/// same trust anchors the plugin pipeline uses, and against what was
/// offered ([`check_release`]). A missing or invalid one deletes the
/// download and aborts the update: TLS alone is not the trust boundary for
/// code we are about to execute.
pub async fn download_installer(
    url: &str,
    file_name: &str,
    offered: &Offered,
    mut progress: impl FnMut(f32) + Send,
) -> Result<PathBuf, String> {
    use tokio::io::AsyncWriteExt as _;

    // An offer that was on screen when the switch flipped must not
    // download on "Update now": the modal keeps its offer, the click
    // reports the mode.
    if crate::offline::is_on() {
        return Err(crate::i18n::t("update_check_offline").to_string());
    }
    let client = reqwest::Client::builder()
        .user_agent(concat!("Oryxis/", env!("CARGO_PKG_VERSION")))
        .timeout(std::time::Duration::from_secs(600))
        .https_only(true)
        .build()
        .map_err(|e| e.to_string())?;

    progress(0.0);
    // Mirror-aware: configured mirror first, direct fallback; the
    // Ed25519 check below keeps any mirror untrusted.
    let mut resp = None;
    let mut last = String::new();
    for candidate in crate::net_mirror::candidates(url) {
        match client.get(&candidate).send().await {
            Ok(r) if r.status().is_success() => {
                resp = Some(r);
                break;
            }
            Ok(r) => last = format!("HTTP {}", r.status()),
            Err(e) => last = e.to_string(),
        }
    }
    let mut resp = resp.ok_or(last)?;
    let total = resp.content_length().unwrap_or(0);
    // The asset name comes from unsigned release metadata (a hostile or
    // untrusted mirror can pick it), so it must never steer the write out
    // of the folder. Collapse to a bare file name and confirm the joined
    // path stays inside it before creating/truncating anything.
    let dir = oryxis_core::paths::oryxis_dir()
        .ok_or_else(|| "no home directory".to_string())
        .and_then(|root| download_dir_in(&root).map_err(|e| format!("update folder: {e}")))?;
    let base = std::path::Path::new(file_name)
        .file_name()
        .ok_or_else(|| format!("invalid update asset name: {file_name}"))?;
    let dest = dir.join(base);
    if dest.parent() != Some(dir.as_path()) {
        return Err(format!("invalid update asset name: {file_name}"));
    }
    let mut file = tokio::fs::File::create(&dest)
        .await
        .map_err(|e| e.to_string())?;
    let mut downloaded: u64 = 0;
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        file.write_all(&chunk).await.map_err(|e| e.to_string())?;
        downloaded += chunk.len() as u64;
        if total > 0 {
            progress((downloaded as f32 / total as f32).min(0.99));
        }
    }
    file.flush().await.map_err(|e| e.to_string())?;
    drop(file);

    let sig_url = format!("{url}.release.sig");
    let mut sig_resp = None;
    let mut sig_last = String::new();
    for candidate in crate::net_mirror::candidates(&sig_url) {
        match client.get(&candidate).send().await {
            Ok(r) if r.status().is_success() => {
                sig_resp = Some(r);
                break;
            }
            Ok(r) => sig_last = format!("HTTP {}", r.status()),
            Err(e) => sig_last = e.to_string(),
        }
    }
    let Some(sig_resp) = sig_resp else {
        let _ = tokio::fs::remove_file(&dest).await;
        return Err(format!(
            "update signature missing ({sig_last} on {file_name}.release.sig)"
        ));
    };
    let sidecar = sig_resp.text().await.map_err(|e| e.to_string())?;
    let bytes = tokio::fs::read(&dest).await.map_err(|e| e.to_string())?;
    let built = env!("ORYXIS_COMMIT_TIME").parse().unwrap_or(0);
    if let Err(e) = check_release(&bytes, &base.to_string_lossy(), &sidecar, offered, built) {
        let _ = tokio::fs::remove_file(&dest).await;
        return Err(format!("update signature verification failed: {e}"));
    }

    progress(1.0);
    Ok(dest)
}

/// Check a downloaded artifact against its `<asset>.release.sig`, one line
/// with the version it was published as and the signature that vouches for
/// that version, this file name and these bytes.
///
/// The version then has to be the one on offer. For a nightly it also has
/// to be from no earlier commit than this build (`built`, its commit time):
/// every nightly is a new commit, so nothing else tells an old one apart.
fn check_release(
    bytes: &[u8],
    file_name: &str,
    sidecar: &str,
    offered: &Offered,
    built: u64,
) -> Result<(), String> {
    use sha2::Digest as _;
    let (version, signature) =
        sidecar.trim().split_once(' ').ok_or("malformed release signature")?;
    let sha256 = crate::plugins::download::to_hex(&sha2::Sha256::digest(bytes));
    let product = match offered {
        Offered::Stable(_) => release::PRODUCT_APP,
        Offered::Nightly(_) => release::PRODUCT_APP_NIGHTLY,
    };
    let claim = release::ReleaseClaim { product, version, target: file_name, sha256: &sha256 };
    crate::plugins::verify::verify_release(&claim, signature).map_err(|e| e.to_string())?;
    let matches = match offered {
        Offered::Stable(want) => version == want,
        Offered::Nightly(commit) => version.split_once('.').is_some_and(|(time, sha)| {
            commit_eq(sha, commit) && time.parse::<u64>().is_ok_and(|t| t >= built)
        }),
    };
    if !matches {
        return Err(format!("offered {offered:?}, but the file was published as {version}"));
    }
    Ok(())
}

/// Launch the platform installer and spawn-detach so it keeps running
/// after we exit. On Windows we go through `ShellExecuteW` so the
/// installer's manifest controls elevation: the system NSIS asks for
/// UAC, the per-user one runs as the current user without a prompt.
/// On Linux we open the file manager so the user can run it. macOS has
/// no installer to launch ([`UpdateArtifact::MacApp`]).
pub fn launch_installer(path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

        let mut file: Vec<u16> = path.as_os_str().encode_wide().collect();
        file.push(0);

        let hinst = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                std::ptr::null(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        // ShellExecuteW returns an HINSTANCE-shaped sentinel: values > 32
        // mean success, anything else is one of the documented error
        // codes (SE_ERR_ACCESSDENIED = 5 when the user declines UAC, etc).
        if (hinst as isize) <= 32 {
            return Err(format!("Failed to launch installer (ShellExecute={})", hinst as isize));
        }
    }
    #[cfg(unix)]
    {
        // Linux, best-effort: xdg-open file manager. install.sh expects the
        // user to run it manually.
        let _ = std::process::Command::new("xdg-open")
            .arg(path.parent().unwrap_or_else(|| std::path::Path::new("/tmp")))
            .spawn();
    }
    Ok(())
}

/// Apply a downloaded bare binary (a nightly, or the exe extracted from
/// the stable portable zip): replace the running executable and
/// relaunch. Neither ships an installer, so there's nothing to hand
/// off, we swap in place. Returns once the new process is spawned; the
/// caller then closes the window so the old process exits and releases
/// the file.
pub fn apply_binary_update(downloaded: &std::path::Path) -> Result<(), String> {
    let current = std::env::current_exe().map_err(|e| format!("locate current exe: {e}"))?;

    #[cfg(unix)]
    swap_unix_binary(downloaded, &current)?;

    #[cfg(windows)]
    {
        // The helper waits for THIS pid and then replaces the exe, but a
        // second Oryxis process running the same file (a second launch,
        // one hidden in the tray by close-to-tray) holds it, and Windows
        // refuses to delete/replace a running image. The move would burn
        // its whole retry budget against the sibling's lock and relaunch
        // the old build, an admin token included (the lock is not a
        // permission problem). Refuse up front, while the modal is still
        // on screen to explain what to do. Asked of the process table,
        // not the tray registry: a process missing from the registry
        // still holds the file.
        if crate::tray_ipc::other_processes_on_own_image() > 0 {
            return Err(crate::i18n::t("update_quit_other_instances").to_string());
        }
        // A running .exe can't be overwritten in place, and on a
        // protected install dir (Program Files) it can't even be renamed
        // aside (the old code's `rename` failed with ERROR_ACCESS_DENIED
        // / os error 5). Hand the swap to a detached helper script that
        // waits for us to exit, then moves the new binary in and
        // relaunches. The helper only runs elevated when the install dir
        // isn't writable, so the common user-writable case never prompts.
        windows_self_replace(&current, downloaded)?;
    }

    Ok(())
}

/// Replace `target` with `downloaded` and relaunch it: stage beside the
/// target so the rename is same-filesystem and atomic, set the exec
/// bit, swap, spawn. Overwriting a running binary's path is fine on
/// Unix, the old inode stays alive for the still-running process.
#[cfg(unix)]
fn swap_unix_binary(
    downloaded: &std::path::Path,
    target: &std::path::Path,
) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    // Append rather than `with_extension`: an AppImage target would
    // otherwise stage as `Oryxis-x86_64.new`, shadowing nothing but
    // reading like a different artifact in a directory listing.
    let mut staged = target.as_os_str().to_os_string();
    staged.push(".new");
    let staged = PathBuf::from(staged);
    std::fs::copy(downloaded, &staged).map_err(|e| format!("stage binary: {e}"))?;
    std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("set exec bit: {e}"))?;
    std::fs::rename(&staged, target).map_err(|e| format!("swap binary: {e}"))?;
    std::process::Command::new(target)
        .spawn()
        .map_err(|e| format!("relaunch: {e}"))?;
    Ok(())
}

/// Apply a downloaded stable AppImage: replace the image file this
/// process was launched from (`$APPIMAGE`) and relaunch it. Compiled
/// everywhere so the dispatch match stays cfg-free; only Linux ever
/// selects the artifact.
pub fn apply_appimage_update(downloaded: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "linux")]
    {
        let target = appimage_path()
            .ok_or_else(|| "not running from an AppImage".to_string())?;
        swap_unix_binary(downloaded, &target)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = downloaded;
        Err("AppImage update outside Linux".to_string())
    }
}

/// Get a verified download ready to be applied, off the UI thread: the app
/// is copied out of a macOS disk image here, so applying it is a rename.
pub fn unpack_update(download: PathBuf, artifact: UpdateArtifact) -> Result<PathBuf, String> {
    match artifact {
        #[cfg(target_os = "macos")]
        UpdateArtifact::MacApp => {
            crate::app_bundle::unpack(&download).map_err(|e| format!("unpack update: {e}"))
        }
        _ => Ok(download),
    }
}

/// Replace the app this process runs from with the one [`unpack_update`]
/// copied out, and open it. Compiled everywhere for the same reason as
/// [`apply_appimage_update`]; only macOS ever selects the artifact.
pub fn apply_mac_app_update(new: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use crate::app_bundle::{ReplaceError, open, replace};
        let installed = mac_app().ok_or("not running from an app")?;
        replace(new, &installed).map_err(|e| {
            let (cause, shown) = match e {
                ReplaceError::Locked(e) => (e, crate::i18n::t("update_app_folder_locked").to_string()),
                ReplaceError::Failed(e) => {
                    let shown = format!("replace app: {e}");
                    (e, shown)
                }
            };
            tracing::warn!(target = "oryxis::update", app = %installed.display(), error = %cause, "replace app failed");
            shown
        })?;
        open(&installed).map_err(|e| format!("relaunch: {e}"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = new;
        Err("app update outside macOS".to_string())
    }
}

/// Apply a verified portable archive: its binary replaces the running one.
pub fn apply_portable_update(archive: &std::path::Path) -> Result<(), String> {
    let exe = extract_portable_exe(archive)?;
    let applied = apply_binary_update(&exe);
    // On Windows the helper still has to copy the exe out of the folder,
    // and the next start sweeps it ([`sweep_stale_binary`]).
    if cfg!(unix)
        && let Some(dir) = exe.parent()
    {
        let _ = std::fs::remove_dir_all(dir);
    }
    applied
}

/// Pull the bare binary out of a verified portable archive into a
/// fresh temp directory and hand back its path, ready for
/// [`apply_binary_update`]. The archive's other contents (README, logo)
/// are extracted alongside and go with the directory. Compiled
/// everywhere for the same cfg-free-dispatch reason as
/// [`apply_appimage_update`]; only Windows and macOS select the artifact.
fn extract_portable_exe(archive: &std::path::Path) -> Result<PathBuf, String> {
    use oryxis_archive::names::ArchiveKind;
    let (kind, exe) = if cfg!(target_os = "macos") {
        (ArchiveKind::TarGz, "oryxis")
    } else {
        (ArchiveKind::Zip, "oryxis.exe")
    };
    let dest = std::env::temp_dir().join(format!(
        "oryxis-portable-update-{}",
        std::process::id()
    ));
    // A leftover from a previous attempt in this same process must not
    // shadow the fresh copy with a stale exe.
    let _ = std::fs::remove_dir_all(&dest);
    oryxis_archive::local::extract_archive(kind, archive, &dest)
        .map_err(|e| format!("unpack update: {e}"))?;
    let path = dest.join(exe);
    if !path.is_file() {
        return Err(format!("update archive does not contain {exe}"));
    }
    Ok(path)
}

/// Windows in-place self-replace (nightly and portable-zip updates) via
/// a detached helper (`update_helper`). The running process can't
/// replace its own `.exe`, so we stage the new binary and start a copy
/// of ourselves that waits for our PID to exit, moves the staged file
/// over the (now-unlocked) target with a short retry for antivirus
/// holds, and relaunches. The leftovers (the staged binary on failure,
/// the helper copy always) are swept on the next boot by
/// [`sweep_stale_binary`].
#[cfg(windows)]
fn windows_self_replace(
    current: &std::path::Path,
    downloaded: &std::path::Path,
) -> Result<(), String> {
    use std::os::windows::process::CommandExt;

    // CREATE_NO_WINDOW: the helper is the app's own GUI binary, so it
    // opens no console anyway; the flag keeps it that way should the
    // subsystem ever change. The child outlives us on its own;
    // DETACHED_PROCESS is mutually exclusive with CREATE_NO_WINDOW, so we
    // don't combine them.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    // A function item (not a closure) so it stays Copy and can be both
    // passed to `ok_or_else` and called directly afterwards.
    fn fail() -> String {
        crate::i18n::t("update_replace_failed").to_string()
    }
    let pid = std::process::id();
    let dir = current.parent().ok_or_else(fail)?;

    // Stage beside the target with a unique name so a leftover from a
    // previous attempt can't block us and a half-copy can't shadow the
    // live exe. If the install dir isn't writable, ERROR_ACCESS_DENIED
    // tells us elevation is needed: stage in TEMP and run the helper
    // elevated to move it into the protected dir.
    let staged_in_dir = dir.join(format!("oryxis-update-{pid}.tmp.exe"));
    let (staged, elevated) = match std::fs::copy(downloaded, &staged_in_dir) {
        Ok(_) => (staged_in_dir, false),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            tracing::info!(target = "oryxis::update", "install dir not writable, elevating self-replace");
            let temp = std::env::temp_dir().join(format!("oryxis-update-{pid}.tmp.exe"));
            std::fs::copy(downloaded, &temp).map_err(|e| {
                tracing::warn!(target = "oryxis::update", error = %e, "stage to temp failed");
                fail()
            })?;
            (temp, true)
        }
        Err(e) => {
            tracing::warn!(target = "oryxis::update", error = %e, "stage binary failed");
            return Err(fail());
        }
    };

    // `copy` (CopyFileEx) preserves the SOURCE mtime, so the staged file
    // inherits the download's timestamp, which can already be well past
    // the boot sweep's staleness threshold. Stamp it to now so its age
    // reflects staging time and a live helper's staged binary isn't swept
    // out from under it right after staging.
    if let Ok(f) = std::fs::File::options().write(true).open(&staged) {
        let _ = f.set_modified(std::time::SystemTime::now());
    }

    // Failure contract: the helper runs after this process has exited,
    // so there is no UI left to report to. We drop a marker file before
    // handing off; every `move` attempt overwrites it with the real
    // error text, the success path deletes it, and the failure path
    // leaves the last error behind after relaunching the old binary.
    // If the marker still exists on the next boot the swap did not
    // land, whatever the failure shape (helper never ran, move kept
    // failing), and `take_update_failure` surfaces it (a QA'd loop:
    // the elevated swap once failed silently and the app just kept
    // re-offering the same nightly with no hint why).
    let marker = update_failure_marker();
    let _ = std::fs::write(&marker, "update helper did not run");

    // The swap itself (copy into a same-volume `{dst}.new`, rename it over
    // `{dst}`, each step retried for antivirus holds, `{dst}` never
    // written mid-way) and the wait for this process to exit run in a
    // helper: a copy of THIS executable in TEMP, started with the paths
    // as arguments (`update_helper`). It used to be a `.cmd` with the
    // paths written in, which `cmd.exe` reads in the OEM code page, so a
    // profile like `C:\Users\José` (TEMP holds the marker) broke every
    // update (issue #292).
    let swap = crate::update_helper::Swap {
        pid,
        src: staged.clone(),
        dst: current.to_path_buf(),
        marker: marker.clone(),
    };

    // Everything from here until the helper is running still executes
    // inside the live app, so failures are reported inline in the modal;
    // consume the marker on those paths or the next boot would re-report
    // an error the user already saw.
    let handoff = (|| -> Result<(), String> {
        let helper = std::env::temp_dir().join(format!("oryxis-update-helper-{pid}.tmp.exe"));
        std::fs::copy(current, &helper).map_err(|e| {
            tracing::warn!(target = "oryxis::update", error = %e, "stage update helper failed");
            fail()
        })?;
        // Same reason as the staged binary: its age has to say when it
        // was staged, or the boot sweep could take it from a live run.
        if let Ok(f) = std::fs::File::options().write(true).open(&helper) {
            let _ = f.set_modified(std::time::SystemTime::now());
        }

        if elevated {
            // Protected dir: run the helper via ShellExecuteW "runas" so the
            // OS shows one UAC prompt (mirroring the system installer). The
            // relaunched app inherits the elevated token in this rare path;
            // the next manual launch returns to normal privileges.
            run_elevated_helper(&helper, &swap)?;
        } else {
            std::process::Command::new(&helper)
                .args(swap.to_args())
                .creation_flags(CREATE_NO_WINDOW)
                .spawn()
                .map_err(|e| {
                    tracing::warn!(target = "oryxis::update", error = %e, "spawn helper failed");
                    fail()
                })?;
        }
        Ok(())
    })();
    if handoff.is_err() {
        let _ = std::fs::remove_file(&marker);
    }
    handoff
}

/// Path of the marker file the self-replace helper uses to report a
/// post-exit failure (see the contract note in [`windows_self_replace`]).
/// Lives in TEMP under a name the leftover sweep won't touch (it only
/// removes `.tmp.exe` / `.cmd`), so it survives until consumed.
#[cfg(windows)]
fn update_failure_marker() -> PathBuf {
    std::env::temp_dir().join("oryxis-update-failed.log")
}

/// Check-and-consume the failure marker a previous run's self-replace
/// left behind. Returns the helper's captured error text (e.g.
/// "Access is denied.") for logging; the caller shows the generic
/// localized message. Always `None` outside Windows, the Unix swap is
/// synchronous and reports its errors inline.
pub fn take_update_failure() -> Option<String> {
    #[cfg(windows)]
    {
        let marker = update_failure_marker();
        let detail = std::fs::read_to_string(&marker).ok()?;
        let _ = std::fs::remove_file(&marker);
        Some(detail.trim().to_string())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Run the update helper elevated through `ShellExecuteW`'s "runas"
/// verb. Used only when the install dir needs admin rights to write.
/// `ShellExecuteW` takes one parameter string, so each argument is quoted
/// the way the helper's own argument parsing reads it back.
#[cfg(windows)]
fn run_elevated_helper(
    helper: &std::path::Path,
    swap: &crate::update_helper::Swap,
) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let verb: Vec<u16> = "runas\0".encode_utf16().collect();
    let mut file: Vec<u16> = helper.as_os_str().encode_wide().collect();
    file.push(0);
    let mut params: Vec<u16> = Vec::new();
    for (i, arg) in swap.to_args().iter().enumerate() {
        if i > 0 {
            params.push(u16::from(b' '));
        }
        params.extend(crate::update_helper::quote_arg(arg));
    }
    params.push(0);

    let hinst = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            params.as_ptr(),
            std::ptr::null(),
            SW_HIDE,
        )
    };
    // > 32 means success; SE_ERR_ACCESSDENIED (5) lands here when the
    // user declines the UAC prompt.
    if (hinst as isize) <= 32 {
        tracing::warn!(target = "oryxis::update", code = hinst as isize, "elevated self-replace declined or failed");
        return Err(crate::i18n::t("update_replace_failed").to_string());
    }
    Ok(())
}

/// Clean up the leftovers a Windows in-place self-update (nightly or
/// portable zip) can leave behind: the legacy `.old.exe` (older
/// renaming scheme), the aborted `oryxis.exe.new` swap sibling, plus
/// the `oryxis-update-*` staged binary / helper copy (and the `.cmd`
/// helper of builds before issue #292) and the
/// `oryxis-portable-update-*` extraction dir the current scheme stages
/// beside the exe and in TEMP. All are consumed on a successful update; this sweeps the
/// remains of a failed or declined one. Best-effort and a no-op
/// everywhere else, called once on boot.
pub fn sweep_stale_binary() {
    #[cfg(windows)]
    {
        if let Ok(current) = std::env::current_exe() {
            let _ = std::fs::remove_file(current.with_extension("old.exe"));
            // The swap sibling from the volume-safe helper. Only touch it
            // when it's clearly stale, so a helper still mid-swap after a
            // manual relaunch isn't robbed of its new binary.
            let mut swap = current.clone().into_os_string();
            swap.push(".new");
            remove_if_stale(std::path::Path::new(&swap));
            if let Some(dir) = current.parent() {
                sweep_update_leftovers(dir);
            }
        }
        sweep_update_leftovers(&std::env::temp_dir());
    }
}

/// A helper that is still alive after this app relaunched can be in its
/// (max ~30s) wait/retry loop; a leftover from a genuinely dead run is
/// minutes old. Only sweep files older than this so a live self-replace
/// isn't robbed of its staged binary or script out from under it.
#[cfg(windows)]
const UPDATE_LEFTOVER_MIN_AGE: std::time::Duration = std::time::Duration::from_secs(300);

#[cfg(windows)]
fn remove_if_stale(path: &std::path::Path) {
    let stale = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map(|age| age >= UPDATE_LEFTOVER_MIN_AGE)
        // No mtime / clock skew: leave it rather than risk killing a live one.
        .unwrap_or(false);
    if stale {
        let _ = std::fs::remove_file(path);
    }
}

/// Remove `oryxis-update-*.tmp.exe` / `oryxis-update-*.cmd` files and
/// `oryxis-portable-update-*` extraction dirs a stalled self-replace
/// left in `dir`, but only ones old enough to be from a dead run (see
/// [`remove_if_stale`]).
#[cfg(windows)]
fn sweep_update_leftovers(dir: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("oryxis-update-")
            && (name.ends_with(".tmp.exe") || name.ends_with(".cmd"))
        {
            remove_if_stale(&entry.path());
        } else if name.starts_with("oryxis-portable-update-") {
            // The portable zip's extraction dir. Same staleness rule so a
            // live helper still copying out of it isn't swept mid-swap.
            let path = entry.path();
            let stale = std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .map(|age| age >= UPDATE_LEFTOVER_MIN_AGE)
                .unwrap_or(false);
            if stale {
                let _ = std::fs::remove_dir_all(&path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn the_download_folder_is_closed_to_other_accounts() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = tempfile::tempdir().unwrap();
        let mode = |dir: &std::path::Path| dir.metadata().unwrap().permissions().mode() & 0o777;
        let dir = download_dir_in(root.path()).unwrap();
        assert_eq!((dir.parent(), mode(&dir)), (Some(root.path()), 0o700));
        // One that was left open is closed again.
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(mode(&download_dir_in(root.path()).unwrap()), 0o700);
    }

    #[test]
    fn an_apt_install_is_the_binary_dpkg_installed() {
        use std::path::Path;
        let exe = Some(Path::new("/usr/bin/oryxis"));
        let list = Some("/.\n/usr\n/usr/bin\n/usr/bin/oryxis\n/etc/apt/sources.list.d/oryxis.sources\n");
        assert!(apt_install_from(exe, list));
        // Not a package install, or a binary run from elsewhere.
        assert!(!apt_install_from(exe, None));
        assert!(!apt_install_from(Some(Path::new("/opt/oryxis/oryxis")), list));
        assert!(!apt_install_from(None, list));
        // dpkg must list the binary itself, not merely a path containing it.
        assert!(!apt_install_from(exe, Some("/usr/bin/oryxis-old\n")));
    }

    #[test]
    fn an_apt_update_downloads_nothing() {
        assert_eq!(pick_asset(&stable_assets(), UpdateArtifact::Apt(AptMove::Upgrade)), (None, None));
    }

    #[test]
    fn each_channel_move_is_the_apt_command_that_reaches_it() {
        use UpdateChannel::{Nightly, Stable};
        let stable_only = Some(AptInstall { stable: true, nightly: false });
        let both = Some(AptInstall { stable: true, nightly: true });
        let nightly_only = Some(AptInstall { stable: false, nightly: true });
        let neither = Some(AptInstall { stable: false, nightly: false });

        // Not a package install: the platform's own path.
        assert_eq!(apt_move(None, Stable, Stable), None);
        assert_eq!(apt_move(None, Nightly, Nightly), None);

        // Staying on a channel.
        assert_eq!(apt_move(stable_only, Stable, Stable), Some(AptMove::Upgrade));
        assert_eq!(apt_move(both, Nightly, Nightly), Some(AptMove::Upgrade));
        assert_eq!(apt_move(nightly_only, Nightly, Nightly), Some(AptMove::Upgrade));

        // Joining, from any package install, the stable entry or not.
        assert_eq!(apt_move(stable_only, Nightly, Stable), Some(AptMove::JoinNightly));
        assert_eq!(apt_move(neither, Nightly, Stable), Some(AptMove::JoinNightly));
        // A nightly .deb installed by hand, its entry never written.
        assert_eq!(apt_move(stable_only, Nightly, Nightly), Some(AptMove::JoinNightly));

        // Leaving: with the nightly entry apt keeps taking the nightly,
        // and from a nightly build the stable one is a downgrade.
        assert_eq!(apt_move(both, Stable, Nightly), Some(AptMove::LeaveNightly { enrolled: true }));
        assert_eq!(apt_move(both, Stable, Stable), Some(AptMove::LeaveNightly { enrolled: true }));
        assert_eq!(apt_move(stable_only, Stable, Nightly), Some(AptMove::LeaveNightly { enrolled: false }));

        // Stable without its entry: apt cannot reach it, the installer can.
        assert_eq!(apt_move(nightly_only, Stable, Nightly), None);
        assert_eq!(apt_move(neither, Stable, Stable), None);
    }

    #[test]
    fn the_apt_commands_are_the_ones_measured_against_apt() {
        let upgrade = "sudo apt update && sudo apt install --only-upgrade oryxis";
        assert_eq!(AptMove::Upgrade.command(), upgrade);
        assert_eq!(
            AptMove::LeaveNightly { enrolled: true }.command(),
            "sudo rm /etc/apt/sources.list.d/oryxis-nightly.sources \
             && sudo apt update && sudo apt install --allow-downgrades oryxis/stable",
        );
        assert_eq!(
            AptMove::LeaveNightly { enrolled: false }.command(),
            "sudo apt update && sudo apt install --allow-downgrades oryxis/stable",
        );
        let join = AptMove::JoinNightly.command();
        assert!(join.ends_with(&format!(" | sudo tee {APT_NIGHTLY_SOURCES} >/dev/null && {upgrade}")));
    }

    /// The join writes the very entry the repository serves, through a
    /// printf format: nothing in it may be a quote, a `%` or a backslash
    /// that the shell or printf would read as something else.
    #[test]
    fn the_join_writes_the_served_nightly_entry() {
        assert!(APT_NIGHTLY_ENTRY.contains("Suites: nightly\n"));
        assert!(APT_NIGHTLY_ENTRY.contains("Signed-By: /usr/share/keyrings/oryxis-archive-keyring.gpg\n"));
        assert!(!APT_NIGHTLY_ENTRY.contains(['\'', '%', '\\', '\r']));
        let join = AptMove::JoinNightly.command();
        let format = join.strip_prefix("printf '").and_then(|rest| rest.split_once('\'')).map(|(f, _)| f);
        assert_eq!(format.map(|f| f.replace("\\n", "\n")).as_deref(), Some(APT_NIGHTLY_ENTRY));
    }

    #[test]
    fn a_release_older_than_this_build_is_never_an_update() {
        for (tag, nightly, wanted) in [
            ("0.25.0", false, true),
            ("0.24.1", false, false),
            ("0.24.0", false, false),
            ("0.25.0", true, true),
            // Back to the release the nightly came from.
            ("0.24.1", true, true),
            ("0.24.0", true, false),
        ] {
            assert_eq!(stable_is_wanted(tag, "0.24.1", nightly), wanted, "{tag} nightly={nightly}");
        }
    }

    /// Everything a hostile mirror can hand over is something we really
    /// signed: an old build, another package, a nightly for a release.
    #[test]
    fn a_download_is_only_taken_as_what_it_was_published_as() {
        use base64::Engine as _;
        use ed25519_dalek::Signer as _;
        use sha2::Digest as _;
        // The dev key is an anchor in debug builds only.
        if !cfg!(debug_assertions) {
            return;
        }
        let key = ed25519_dalek::SigningKey::from_bytes(&crate::plugins::verify::DEV_SEED);
        let publish = |product, version: &str, file: &str, bytes: &[u8]| {
            let sha256 = crate::plugins::download::to_hex(&sha2::Sha256::digest(bytes));
            let claim = release::ReleaseClaim { product, version, target: file, sha256: &sha256 };
            let signature = key.sign(&claim.signed_bytes().unwrap()).to_bytes();
            format!("{version} {}\n", base64::engine::general_purpose::STANDARD.encode(signature))
        };
        let exe = "oryxis-setup-x86_64.exe";
        let new = Offered::Stable("0.25.0".into());
        let good = publish(release::PRODUCT_APP, "0.25.0", exe, b"new");
        assert_eq!(check_release(b"new", exe, &good, &new, 0), Ok(()));

        // The old build with its own signature, under the new number.
        let old = publish(release::PRODUCT_APP, "0.20.0", exe, b"old");
        assert!(check_release(b"old", exe, &old, &new, 0).is_err());
        assert!(check_release(b"old", exe, &old.replace("0.20.0", "0.25.0"), &new, 0).is_err());
        assert!(check_release(b"old", exe, &good, &new, 0).is_err());
        // Another package of the same release, and a plugin.
        assert!(check_release(b"new", "oryxis-setup-aarch64.exe", &good, &new, 0).is_err());
        assert!(check_release(b"new", exe, &publish("mcp", "0.25.0", exe, b"new"), &new, 0).is_err());
        for bad in ["", "0.25.0", "0.25.0 AAAA"] {
            assert!(check_release(b"new", exe, bad, &new, 0).is_err(), "{bad:?}");
        }

        let (file, sha) = ("oryxis-nightly-linux-x86_64.bin", "a".repeat(40));
        let nightly = |time: u64| publish(release::PRODUCT_APP_NIGHTLY, &format!("{time}.{sha}"), file, b"n");
        let offered = Offered::Nightly(sha.clone());
        assert_eq!(check_release(b"n", file, &nightly(2_000), &offered, 1_000), Ok(()));
        assert!(check_release(b"n", file, &nightly(999), &offered, 1_000).is_err(), "an older nightly");
        let other = Offered::Nightly("b".repeat(40));
        assert!(check_release(b"n", file, &nightly(2_000), &other, 1_000).is_err(), "another commit");
        assert!(check_release(b"n", file, &nightly(2_000), &Offered::Stable("0.25.0".into()), 0).is_err());
    }

    #[test]
    fn commit_eq_matches_full_and_short_prefixes() {
        let full = "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678";
        // Identical full SHAs.
        assert!(commit_eq(full, full));
        // Short (8-hex title form) vs full: compare on the common prefix.
        assert!(commit_eq("a1b2c3d4", full));
        assert!(commit_eq(full, "A1B2C3D4")); // case-insensitive
        // Different commits.
        assert!(!commit_eq("a1b2c3d4", "ffffffff0000"));
        // Too short to trust (< 7 hex) never matches, guards against
        // accidental "everything is up to date" on a garbage value.
        assert!(!commit_eq("a1b", "a1b2c3d4"));
        assert!(!commit_eq("", full));
    }

    #[test]
    fn nightly_commit_prefers_hex_target_commitish() {
        let json = serde_json::json!({
            "target_commitish": "a1b2c3d4e5f60718293a4b5c6d7e8f9012345678",
            "name": "Nightly (deadbeef)",
        });
        // A real hex commitish wins over the title.
        assert_eq!(
            nightly_commit(&json).as_deref(),
            Some("a1b2c3d4e5f60718293a4b5c6d7e8f9012345678"),
        );
    }

    #[test]
    fn nightly_commit_falls_back_to_title_when_commitish_is_a_branch() {
        // GitHub often returns the branch name, not a SHA, in
        // target_commitish; parse the short SHA out of the title instead.
        let json = serde_json::json!({
            "target_commitish": "main",
            "name": "Nightly (deadbeef)",
        });
        assert_eq!(nightly_commit(&json).as_deref(), Some("deadbeef"));
    }

    /// A release asset list shaped like a real stable release: both
    /// portable zips, their sidecars first (so ordering alone can't
    /// save the matcher), and the installers.
    fn stable_assets() -> serde_json::Value {
        serde_json::json!({
            "assets": [
                // The offline bundles lead the list: they satisfy the
                // tarball and portable-zip fragments and only the
                // explicit exclude keeps them out of an update.
                {"name": "oryxis-offline-windows-x86_64.zip",
                 "browser_download_url": "https://example.com/oryxis-offline-windows-x86_64.zip"},
                {"name": "oryxis-offline-windows-aarch64.zip",
                 "browser_download_url": "https://example.com/oryxis-offline-windows-aarch64.zip"},
                {"name": "oryxis-offline-macos-aarch64.tar.gz",
                 "browser_download_url": "https://example.com/oryxis-offline-macos-aarch64.tar.gz"},
                {"name": "oryxis-offline-linux-x86_64.tar.gz",
                 "browser_download_url": "https://example.com/oryxis-offline-linux-x86_64.tar.gz"},
                {"name": "oryxis-macos-aarch64.dmg.release.sig",
                 "browser_download_url": "https://example.com/oryxis-macos-aarch64.dmg.release.sig"},
                {"name": "oryxis-macos-aarch64.dmg",
                 "browser_download_url": "https://example.com/oryxis-macos-aarch64.dmg"},
                {"name": "oryxis-macos-aarch64.tar.gz",
                 "browser_download_url": "https://example.com/oryxis-macos-aarch64.tar.gz"},
                {"name": "oryxis-macos-x86_64.dmg",
                 "browser_download_url": "https://example.com/oryxis-macos-x86_64.dmg"},
                {"name": "oryxis-macos-x86_64.tar.gz",
                 "browser_download_url": "https://example.com/oryxis-macos-x86_64.tar.gz"},
                {"name": "oryxis-windows-x86_64.zip.sig",
                 "browser_download_url": "https://example.com/oryxis-windows-x86_64.zip.sig"},
                {"name": "oryxis-windows-x86_64.zip",
                 "browser_download_url": "https://example.com/oryxis-windows-x86_64.zip"},
                {"name": "oryxis-windows-aarch64.zip",
                 "browser_download_url": "https://example.com/oryxis-windows-aarch64.zip"},
                {"name": "oryxis-setup-x86_64.exe",
                 "browser_download_url": "https://example.com/oryxis-setup-x86_64.exe"},
                {"name": "oryxis-user-setup-x86_64.exe",
                 "browser_download_url": "https://example.com/oryxis-user-setup-x86_64.exe"},
                {"name": "oryxis-linux-x86_64.AppImage",
                 "browser_download_url": "https://example.com/oryxis-linux-x86_64.AppImage"},
            ]
        })
    }

    #[test]
    fn pick_asset_portable_archive_selects_this_arch_never_a_sidecar() {
        let (url, name) = pick_asset(&stable_assets(), UpdateArtifact::PortableArchive);
        let arch = std::env::consts::ARCH;
        let expect = if cfg!(target_os = "macos") {
            format!("oryxis-macos-{arch}.tar.gz")
        } else {
            format!("oryxis-windows-{arch}.zip")
        };
        assert_eq!(name.as_deref(), Some(expect.as_str()));
        assert_eq!(url.as_deref(), Some(format!("https://example.com/{expect}").as_str()));
    }

    #[test]
    fn a_mac_app_updates_from_the_disk_image_on_both_channels() {
        let arch = std::env::consts::ARCH;
        let (_, name) = pick_asset(&stable_assets(), UpdateArtifact::MacApp);
        assert_eq!(name, Some(format!("oryxis-macos-{arch}.dmg")));

        let dmg = format!("oryxis-nightly-macos-{arch}.dmg");
        let nightly = nightly_release(&[&format!("{dmg}.sig"), &dmg]);
        assert_eq!(pick_asset(&nightly, UpdateArtifact::MacApp).1, Some(dmg));
    }

    #[test]
    fn pick_asset_appimage_shares_the_stable_fragment_table() {
        // Only meaningful where the stable asset IS the AppImage.
        if !cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            return;
        }
        let (_, name) = pick_asset(&stable_assets(), UpdateArtifact::AppImage);
        assert_eq!(name.as_deref(), Some("oryxis-linux-x86_64.AppImage"));
    }

    /// The bundle is a seed for a machine with no network, never an
    /// update artifact: on every platform whose stable asset is an
    /// archive the fragments alone would accept it.
    #[test]
    fn pick_asset_never_selects_the_offline_bundle() {
        for artifact in [
            UpdateArtifact::Installer,
            UpdateArtifact::MacApp,
            UpdateArtifact::AppImage,
            UpdateArtifact::PortableArchive,
        ] {
            let (_, name) = pick_asset(&stable_assets(), artifact);
            if let Some(name) = name {
                assert!(!name.contains("offline"), "{artifact:?} picked {name}");
            }
        }
    }

    fn nightly_release(assets: &[&str]) -> serde_json::Value {
        let assets: Vec<_> = assets
            .iter()
            .map(|n| serde_json::json!({ "name": n, "browser_download_url": format!("https://x/{n}") }))
            .collect();
        serde_json::json!({
            "target_commitish": "b".repeat(40),
            "html_url": "https://x/nightly-latest",
            "assets": assets,
        })
    }

    #[test]
    fn a_nightly_is_offered_only_with_a_build_for_this_platform() {
        let old = "a".repeat(40);
        let fragment = nightly_asset_fragment();
        let (suffix, stem) = fragment.split_last().unwrap();
        let stem = format!("oryxis-{}", stem.join("-"));
        let binary = format!("{stem}{suffix}");
        let packages = [format!("{stem}.dmg"), format!("{stem}.tar.gz")];

        let full = nightly_release(&[&packages[0], &binary, &format!("{binary}.sig")]);
        let offer = nightly_update(&full, &old, UpdateArtifact::Binary)
            .unwrap()
            .unwrap();
        assert_eq!(offer.installer_name.as_deref(), Some(binary.as_str()));

        // Only the previous nightly's packages: a newer commit, no newer build.
        let kept = nightly_release(&[&packages[0], &packages[1]]);
        let offer = nightly_update(&kept, &old, UpdateArtifact::Binary).unwrap();
        assert!(offer.is_none());
        // A Mac app updates from the .dmg, and the one published is old.
        let old_dmg = nightly_release(&[&format!("oryxis-nightly-macos-{}.dmg", std::env::consts::ARCH)]);
        assert!(nightly_update(&old_dmg, &old, UpdateArtifact::MacApp).unwrap().is_none());

        // An apt install never downloads an asset, so it is still offered.
        let apt = UpdateArtifact::Apt(AptMove::Upgrade);
        assert!(nightly_update(&kept, &old, apt).unwrap().is_some());
    }

    #[test]
    fn nightly_commit_none_when_unparseable() {
        let json = serde_json::json!({
            "target_commitish": "main",
            "name": "Nightly build",
        });
        assert!(nightly_commit(&json).is_none());
    }
}
