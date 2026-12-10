//! What a session is opened with, and the one place the IronRDP
//! connector configuration is built from it.

use ironrdp_connector::{AudioPlaybackMode, Credentials, DesktopSize};
use ironrdp_pdu::gcc::{ConnectionType, KeyboardType, RdpVersion};
use ironrdp_pdu::rdp::capability_sets::{MajorPlatformType, RailSupportLevel};
use ironrdp_pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};

/// A login password. Never printed: `Debug` says only whether one is
/// set, so a config logged by accident (or a `Debug` derive on a type
/// holding it) cannot carry it. Wiped when dropped: a session keeps its
/// config (the password a reconnect logs in with again) for as long as it
/// runs, and the memory goes back cleared when it ends.
#[derive(Clone, Default)]
pub struct Password(String);

impl Drop for Password {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.0);
    }
}

impl Password {
    pub fn new(password: impl Into<String>) -> Self {
        Self(password.into())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The secret, for the one place that has to send it.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_empty() { "Password(empty)" } else { "Password(<redacted>)" })
    }
}

/// How to open one session.
#[derive(Debug, Clone)]
pub struct RdpConfig {
    /// The server as the user named it: the TLS server name and the
    /// CredSSP target.
    pub server_name: String,
    pub username: String,
    pub password: Password,
    pub domain: Option<String>,
    /// The desktop asked for. The server may answer with another size;
    /// the session reports the one it got.
    pub desktop_width: u16,
    pub desktop_height: u16,
    /// What the server lists as the client's computer name.
    pub client_name: String,
    /// The keyboard layout the server types with for this session, as a
    /// Windows keyboard layout id (KLID: `0x00000409` US, `0x00010416`
    /// Portuguese (Brazil) ABNT2). The keys go as scan codes, so this is
    /// what makes them the right characters; 0 lets the server choose.
    pub keyboard_layout: u32,
    /// The scale this machine draws the desktop at, in percent (the
    /// window's scale factor: 100 none, 150 for 150 %). The desktop is
    /// asked for in PHYSICAL pixels, so the server is told to scale its
    /// own text and icons by this much (`desktop_scale_factor`), as it
    /// would on a monitor of that density. Clamped to what the protocol
    /// takes, 100 to 500.
    pub scale_percent: u32,
    /// Offer Display Control, the channel a desktop is resized through
    /// without reconnecting. On in the app; off, every resize reconnects,
    /// as it does with a server that never opens the channel.
    pub display_control: bool,
    /// How a session that was up dials again when the network drops it.
    pub reconnect: ReconnectPolicy,
    /// Share text on the clipboard with the desktop, both ways (see the
    /// `clipboard` module). Off, the channel is not offered at all.
    pub clipboard: bool,
    /// Where the desktop's sound plays.
    pub audio: RemoteAudio,
    /// A folder of this machine the desktop sees as a drive and may read
    /// and write (drive redirection). The caller's decision, made on this
    /// device: nothing that arrived from elsewhere may set it.
    pub shared_folder: Option<SharedFolder>,
    /// Offer the graphics pipeline (modern codecs, H.264 when a decoder
    /// is at hand). Off, the server sends bitmap updates.
    pub graphics_pipeline: bool,
    /// Cisco's OpenH264 library, downloaded by the app, for H.264 on
    /// Linux and macOS (Windows uses Media Foundation and ignores it).
    pub openh264_library: Option<std::path::PathBuf>,
    /// A Remote Desktop Gateway in front of the desktop: the session
    /// reaches the desktop through it instead of the caller's `open`.
    pub rd_gateway: Option<crate::RdGateway>,
    /// Log in with Kerberos (NTLM when the server picks it) instead of
    /// NTLM alone.
    pub kerberos: Option<crate::Kerberos>,
    /// How a KDC on the desktop's network is reached when the desktop is
    /// behind an SSH gateway (`None`: straight from this machine).
    pub kdc_tunnel: Option<KdcTunnel>,
    /// Log in with Microsoft Entra ID: the token the person signed in for
    /// (see [`crate::EntraSignIn`]) instead of a password. Kerberos and the
    /// password are not used then.
    pub entra: Option<std::sync::Arc<crate::EntraLogin>>,
}

/// The tunnel opener a KDC is reached through (see
/// [`RdpConfig::kdc_tunnel`]).
#[derive(Clone)]
pub struct KdcTunnel(pub crate::kerberos::TunnelOpener);

impl std::fmt::Debug for KdcTunnel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KdcTunnel")
    }
}

/// A folder of this machine shared with the desktop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedFolder {
    /// Absolute. The server's paths are resolved beneath it and never
    /// follow a link out of it.
    pub path: std::path::PathBuf,
    /// What the desktop calls it ("<name> on <this computer>").
    pub name: String,
}

/// Where a remote desktop's sound plays (`mstsc`'s three choices).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RemoteAudio {
    /// On this machine's default output device.
    #[default]
    Here,
    /// On the remote computer itself.
    OnServer,
    /// Nowhere.
    Off,
}

/// How a session that was up dials again when the network drops it (see
/// [`crate::start`]). The defaults are what the app uses; tests shorten
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectPolicy {
    /// Attempts in a row before the session ends (0: never reconnect).
    pub attempts: u32,
    /// The wait before each attempt of a row but the first, which goes at
    /// once.
    pub every: std::time::Duration,
    /// How long a connection has to stay up for the next drop to start a
    /// new row. A server that takes the login and drops the connection at
    /// once is not dialled forever: the row only grows.
    pub stable_after: std::time::Duration,
    /// How long one attempt (the stream opened, the connection sequence
    /// run) may take before it counts as the network's failure.
    pub attempt_timeout: std::time::Duration,
}

impl Default for ReconnectPolicy {
    /// CHOSEN: 20 attempts 5 s apart is about a minute and a half, enough
    /// for a Wi-Fi roam or a server reboot's network; a minute up makes a
    /// connection stable; 30 s per attempt (NLA and the capability
    /// exchange take well under a second on a LAN, a few on a slow link)
    /// keeps a server that took the TCP connection and never answers from
    /// holding the pane for good.
    fn default() -> Self {
        Self {
            attempts: 20,
            every: std::time::Duration::from_secs(5),
            stable_after: std::time::Duration::from_secs(60),
            attempt_timeout: std::time::Duration::from_secs(30),
        }
    }
}

/// What the protocol takes as a desktop scale factor ([MS-RDPBCGR]
/// 2.2.1.3.2: 100 to 500 percent).
pub(crate) fn desktop_scale(scale_percent: u32) -> u32 {
    scale_percent.clamp(100, 500)
}

/// The device scale factor that goes with a desktop scale factor (100,
/// 140 or 180: the plateau it reaches, as IronRDP's Display Control
/// derives it).
pub(crate) fn device_scale(scale_percent: u32) -> u32 {
    ironrdp_displaycontrol::pdu::DeviceScaleFactor::from_desktop_scale_factor(desktop_scale(scale_percent)).value()
}

impl RdpConfig {
    /// The IronRDP connector configuration. Built here and nowhere else:
    /// it holds the password as a plain `String` (IronRDP's `Credentials`
    /// redacts it in `Debug`, the value itself is an ordinary allocation),
    /// so it is made right before the connector takes it and never logged
    /// or stored.
    #[expect(
        deprecated,
        reason = "`enable_audio_playback` still has to be named in the literal; `audio_playback_mode` decides"
    )]
    pub(crate) fn connector_config(&self) -> ironrdp_connector::Config {
        ironrdp_connector::Config {
            desktop_size: DesktopSize { width: self.desktop_width, height: self.desktop_height },
            monitor_layout: None,
            desktop_scale_factor: desktop_scale(self.scale_percent),
            desktop_physical_size: None,
            desktop_orientation: None,
            device_scale_factor: Some(device_scale(self.scale_percent)),
            monitor_extended_layout: None,
            relative_mouse_input: false,
            // TLS and NLA (CredSSP); RDP's own legacy encryption is never
            // offered.
            enable_tls: true,
            enable_credssp: true,
            enable_standard_rdp_security: false,
            credentials: Credentials::UsernamePassword {
                username: self.username.clone(),
                password: self.password.0.clone(),
            },
            domain: self.domain.clone(),
            client_build: 0,
            client_name: self.client_name.clone(),
            keyboard_type: KeyboardType::IBM_ENHANCED,
            keyboard_subtype: 0,
            keyboard_functional_keys_count: 12,
            keyboard_layout: self.keyboard_layout,
            connection_type: ConnectionType::Lan,
            ime_file_name: String::new(),
            // The server's default bitmap codecs; the graphics pipeline
            // (H.264) is the fourth phase of the plan.
            bitmap: None,
            dig_product_id: String::new(),
            client_dir: String::new(),
            alternate_shell: String::new(),
            work_dir: String::new(),
            remote_application_mode: false,
            rail_support_level: RailSupportLevel::empty(),
            platform: platform(),
            hardware_id: None,
            request_data: None,
            autologon: false,
            enable_audio_playback: self.audio == RemoteAudio::Here,
            // Here: the audio channel is registered (`connect`) and the
            // server sends the sound; on the server it stays there; off,
            // the server is told to play nothing.
            audio_playback_mode: Some(match self.audio {
                RemoteAudio::Here => AudioPlaybackMode::Client,
                RemoteAudio::OnServer => AudioPlaybackMode::Server,
                RemoteAudio::Off => AudioPlaybackMode::Disabled,
            }),
            enable_audio_capture: false,
            performance_flags: PerformanceFlags::default(),
            license_cache: None,
            timezone_info: TimezoneInfo::default(),
            compression_type: None,
            // The pointer arrives as its own bitmap (straight-alpha RGBA,
            // `PointerShape::Bitmap`) and the pane draws it over the
            // picture at the local pointer: no tile changes as it moves.
            // IronRDP's software mode would draw it into the picture, and
            // its premultiply there is `c * c >> 8` where `c * alpha / 255`
            // belongs (ironrdp-graphics 0.11, pointer.rs).
            enable_server_pointer: true,
            pointer_software_rendering: false,
            multitransport_flags: None,
            support_dyn_vc_gfx_protocol: self.graphics_pipeline,
            // What IronRDP announced before the field existed.
            rdp_version: RdpVersion::V5_PLUS,
        }
    }
}

fn platform() -> MajorPlatformType {
    if cfg!(windows) {
        MajorPlatformType::WINDOWS
    } else if cfg!(target_os = "macos") {
        MajorPlatformType::MACINTOSH
    } else {
        MajorPlatformType::UNIX
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_config_never_prints_its_password() {
        let config = RdpConfig {
            server_name: "desk".into(),
            username: "alice".into(),
            password: Password::new("hunter2"),
            domain: None,
            desktop_width: 1280,
            desktop_height: 720,
            client_name: "oryxis".into(),
            keyboard_layout: 0,
            scale_percent: 100,
            display_control: true,
            reconnect: ReconnectPolicy::default(),
            clipboard: true,
            audio: RemoteAudio::Here,
            shared_folder: None,
            graphics_pipeline: true,
            openh264_library: None,
            rd_gateway: None,
            kerberos: None,
            kdc_tunnel: None,
            entra: None,
        };
        let shown = format!("{config:?}");
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(shown.contains("Password(<redacted>)"));
        assert_eq!(format!("{:?}", Password::default()), "Password(empty)");
    }

    #[test]
    fn the_scale_goes_as_the_protocol_takes_it() {
        assert_eq!((desktop_scale(100), device_scale(100)), (100, 100));
        assert_eq!((desktop_scale(125), device_scale(125)), (125, 100));
        assert_eq!((desktop_scale(150), device_scale(150)), (150, 140));
        assert_eq!((desktop_scale(200), device_scale(200)), (200, 180));
        // Below none and past the top are clamped, never sent as given.
        assert_eq!((desktop_scale(50), device_scale(50)), (100, 100));
        assert_eq!((desktop_scale(900), device_scale(900)), (500, 180));
    }
}
