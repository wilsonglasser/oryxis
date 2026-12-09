//! What a session is opened with, and the one place the IronRDP
//! connector configuration is built from it.

use ironrdp_connector::{AudioPlaybackMode, Credentials, DesktopSize};
use ironrdp_pdu::gcc::{ConnectionType, KeyboardType, RdpVersion};
use ironrdp_pdu::rdp::capability_sets::{MajorPlatformType, RailSupportLevel};
use ironrdp_pdu::rdp::client_info::{PerformanceFlags, TimezoneInfo};

/// A login password. Never printed: `Debug` says only whether one is
/// set, so a config logged by accident (or a `Debug` derive on a type
/// holding it) cannot carry it.
#[derive(Clone, Default)]
pub struct Password(String);

impl Password {
    pub fn new(password: impl Into<String>) -> Self {
        Self(password.into())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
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
            desktop_scale_factor: 0,
            desktop_physical_size: None,
            desktop_orientation: None,
            device_scale_factor: None,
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
            enable_audio_playback: false,
            // No audio channel is registered yet: the server is told to
            // play nothing rather than to send sound nobody plays.
            audio_playback_mode: Some(AudioPlaybackMode::Disabled),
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
            support_dyn_vc_gfx_protocol: false,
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
        };
        let shown = format!("{config:?}");
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(shown.contains("Password(<redacted>)"));
        assert_eq!(format!("{:?}", Password::default()), "Password(empty)");
    }
}
