//! Remote-desktop kind (RDP vs VNC) for a `RemoteDesktop` connection.
//!
//! A remote-desktop host is a first-class `Connection` whose `protocol`
//! is `RemoteDesktop`: `hostname`/`port` are the desktop endpoint,
//! `username`/`password` its login, and `rd_gateway_id` optionally
//! routes it through an SSH host (an ephemeral `-L` tunnel). This enum
//! only picks which client family to launch and the conventional port.
//! `RemoteDesktopOptions` holds everything else a desktop session may be
//! told, and is built to grow without a sync protocol bump.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum RemoteDesktopKind {
    #[default]
    Rdp,
    Vnc,
}

impl RemoteDesktopKind {
    /// The service's conventional port, pre-filled when the kind is
    /// chosen and the port field is still at the other kind's default.
    pub fn default_port(self) -> u16 {
        match self {
            RemoteDesktopKind::Rdp => 3389,
            RemoteDesktopKind::Vnc => 5900,
        }
    }
}

impl std::fmt::Display for RemoteDesktopKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            RemoteDesktopKind::Rdp => "RDP",
            RemoteDesktopKind::Vnc => "VNC",
        })
    }
}

/// Which client opens a remote desktop: Oryxis's own (a tab) or this
/// device's native client (`mstsc` on Windows, `xfreerdp` / Remmina or
/// Screen Sharing / Windows App elsewhere).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RemoteDesktopClientMode {
    #[default]
    Embedded,
    System,
}

impl RemoteDesktopClientMode {
    pub const ALL: [Self; 2] = [Self::Embedded, Self::System];

    /// The word persisted as this device's default client.
    pub fn code(self) -> &'static str {
        match self {
            Self::Embedded => "embedded",
            Self::System => "system",
        }
    }

    /// The persisted word back; anything else is `None` (the default
    /// stays).
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.code() == code)
    }
}


/// Where a remote desktop's sound plays (`mstsc`'s three choices).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RemoteAudioMode {
    /// On this machine.
    #[default]
    Here,
    /// On the remote computer.
    OnServer,
    /// Nowhere.
    Off,
}

impl RemoteAudioMode {
    pub const ALL: [Self; 3] = [Self::Here, Self::OnServer, Self::Off];
}

/// How the desktop checks the login (CredSSP's security package).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RemoteLoginMode {
    /// NTLM: the password, checked by the server itself.
    #[default]
    Ntlm,
    /// Kerberos through the domain's KDC; NTLM still answers a server
    /// that picks it.
    Kerberos,
    /// Microsoft Entra ID: the person signs in in the browser and the
    /// desktop (Entra joined) takes the token instead of a password.
    Entra,
}

impl RemoteLoginMode {
    pub const ALL: [Self; 3] = [Self::Ntlm, Self::Kerberos, Self::Entra];
}

/// What a VNC session asks the server's picture to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RemoteQuality {
    /// Tight first, JPEG where the server sees a photo.
    #[default]
    Auto,
    /// Nothing lossy offered: no JPEG, no wavelets, no video.
    Lossless,
    /// Lower JPEG quality and the most compression, for a slow link.
    Low,
    /// H.264 first where this machine decodes it.
    Video,
}

impl RemoteQuality {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Lossless, Self::Low, Self::Video];
}

/// Per-host options of a remote-desktop session (`Connection.rd_options`).
///
/// The remote-desktop phases add their typed fields here
/// (clipboard, audio, RD Gateway, Kerberos, ...), and the point
/// of the shape is what happens between builds: every key this build does
/// not know lands in `extra` and is written back verbatim, to the vault,
/// to a sync peer and to an export. So a newer build's field survives a
/// round trip through an older one instead of being dropped on its next
/// save (which LWW would then carry to every peer), and a new field here
/// costs no `PROTOCOL_VERSION` bump. A new field must be `#[serde(default)]`
/// so a payload without it still reads.
///
/// Because an older build carries an unknown key without understanding
/// it, it cannot strip it either: nothing that is a LOCAL trust decision
/// (accept a certificate, skip a verification) may ever live here. Those
/// belong to this device (`RdpCertificate`, or a column that never
/// travels), the same rule `Connection::strip_local_trust` enforces for
/// Telnet over TLS.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RemoteDesktopOptions {
    /// Which client opens the desktop, as a word (`embedded` or
    /// `system`); `None` = follow this device's default client. A word
    /// this build does not know reads as following the default and is
    /// kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    /// Text on the clipboard crosses to and from the desktop. `None` is
    /// the default, on (as `mstsc` has it); only an off is stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipboard: Option<bool>,
    /// Where the desktop's sound plays, as a word (`here`, `server`,
    /// `off`) rather than an enum, so a value a later build adds reads
    /// here as the default and is written back untouched. `None` = here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<String>,
    /// A Remote Desktop Gateway (`host` or `host:port`, HTTPS) in front
    /// of the desktop, as typed. `None` = none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rd_gateway: Option<String>,
    /// The saved identity whose login the RD Gateway takes. `None` = the
    /// host's own login (the usual case: one domain account for both).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rd_gateway_identity: Option<uuid::Uuid>,
    /// How the login is checked, as a word (`kerberos`, `entra`); `None`
    /// = NTLM.
    /// A word this build does not know reads as NTLM and is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login: Option<String>,
    /// The KDC Kerberos asks, as typed: `kdc.corp`, `tcp://kdc.corp:88`,
    /// or a KDC proxy `https://gw.corp/KdcProxy`. `None` = found from the
    /// login's realm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdc: Option<String>,
    /// VNC: the picture asked for, as a word (`lossless`, `low`, `video`);
    /// `None` = automatic. A word this build does not know reads as
    /// automatic and is kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quality: Option<String>,
    /// VNC: keys and the mouse stay here (`Some(true)`); only on is stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_only: Option<bool>,
    /// VNC: other viewers stay connected (RFB's shared flag). `None` is
    /// the default, on; only an off is stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared: Option<bool>,
    /// VNC: a Mac is spoken to in Screen Sharing's own profile (its SRP
    /// login, encrypted session and picture encoding) when it offers it.
    /// `None` is the default, on; only an off is stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apple_mode: Option<bool>,
    /// VNC: the machine an xvp proxy connects to, as typed. `None` = none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xvp_target: Option<String>,
    /// Every key this build has no typed field for, kept as it arrived.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

impl RemoteDesktopOptions {
    /// Whether this carries anything worth storing. The vault writes an
    /// all-default value as NULL, so a host that never set an option keeps
    /// an empty column.
    pub fn is_default(&self) -> bool {
        self == &RemoteDesktopOptions::default()
    }

    /// This host's client override; `None` follows the device default. A
    /// word this build does not know also reads as following it.
    pub fn client_override(&self) -> Option<RemoteDesktopClientMode> {
        self.client.as_deref().and_then(RemoteDesktopClientMode::from_code)
    }

    /// Override this host's client; following the device default is
    /// stored as nothing.
    pub fn set_client_override(&mut self, mode: Option<RemoteDesktopClientMode>) {
        self.client = mode.map(|mode| mode.code().to_owned());
    }

    /// Which client actually opens this host, given this device's default.
    pub fn resolved_client_mode(
        &self,
        device_default: RemoteDesktopClientMode,
    ) -> RemoteDesktopClientMode {
        self.client_override().unwrap_or(device_default)
    }

    /// Where the desktop's sound plays; a word this build does not know
    /// reads as the default.
    pub fn audio(&self) -> RemoteAudioMode {
        match self.audio.as_deref() {
            Some("server") => RemoteAudioMode::OnServer,
            Some("off") => RemoteAudioMode::Off,
            _ => RemoteAudioMode::Here,
        }
    }

    /// Choose where the sound plays; here (the default) is stored as
    /// nothing.
    pub fn set_audio(&mut self, mode: RemoteAudioMode) {
        self.audio = match mode {
            RemoteAudioMode::Here => None,
            RemoteAudioMode::OnServer => Some("server".to_owned()),
            RemoteAudioMode::Off => Some("off".to_owned()),
        };
    }

    /// The RD Gateway endpoint, trimmed; `None` when there is none.
    pub fn rd_gateway_endpoint(&self) -> Option<&str> {
        self.rd_gateway.as_deref().map(str::trim).filter(|g| !g.is_empty())
    }

    /// Set the RD Gateway as typed; an empty field is stored as nothing.
    pub fn set_rd_gateway(&mut self, typed: String) {
        self.rd_gateway = (!typed.trim().is_empty()).then_some(typed);
    }

    /// How the login is checked; a word this build does not know reads
    /// as NTLM.
    pub fn login_mode(&self) -> RemoteLoginMode {
        match self.login.as_deref() {
            Some("kerberos") => RemoteLoginMode::Kerberos,
            Some("entra") => RemoteLoginMode::Entra,
            _ => RemoteLoginMode::Ntlm,
        }
    }

    /// Choose how the login is checked; NTLM (the default) is stored as
    /// nothing.
    pub fn set_login_mode(&mut self, mode: RemoteLoginMode) {
        self.login = match mode {
            RemoteLoginMode::Ntlm => None,
            RemoteLoginMode::Kerberos => Some("kerberos".to_owned()),
            RemoteLoginMode::Entra => Some("entra".to_owned()),
        };
    }

    /// Set the KDC as typed; an empty field is stored as nothing.
    pub fn set_kdc(&mut self, typed: String) {
        self.kdc = (!typed.trim().is_empty()).then_some(typed);
    }

    /// The KDC as an address Kerberos can dial: a bare `host[:port]` is
    /// TCP (the transport an SSH tunnel carries), a scheme is kept as
    /// written. `None` = find it from the realm.
    pub fn kdc_url(&self) -> Option<String> {
        let kdc = self.kdc.as_deref().map(str::trim).filter(|k| !k.is_empty())?;
        Some(if kdc.contains("://") { kdc.to_owned() } else { format!("tcp://{kdc}") })
    }

    /// The VNC picture asked for; a word this build does not know reads
    /// as automatic.
    pub fn quality(&self) -> RemoteQuality {
        match self.quality.as_deref() {
            Some("lossless") => RemoteQuality::Lossless,
            Some("low") => RemoteQuality::Low,
            Some("video") => RemoteQuality::Video,
            _ => RemoteQuality::Auto,
        }
    }

    /// Choose the VNC picture; automatic (the default) is stored as
    /// nothing.
    pub fn set_quality(&mut self, quality: RemoteQuality) {
        self.quality = match quality {
            RemoteQuality::Auto => None,
            RemoteQuality::Lossless => Some("lossless".to_owned()),
            RemoteQuality::Low => Some("low".to_owned()),
            RemoteQuality::Video => Some("video".to_owned()),
        };
    }

    /// Whether keys and the mouse stay here (VNC).
    pub fn view_only(&self) -> bool {
        self.view_only.unwrap_or(false)
    }

    /// View only or not; off is the default and is stored as nothing.
    pub fn set_view_only(&mut self, on: bool) {
        self.view_only = on.then_some(true);
    }

    /// Whether other viewers stay connected (VNC).
    pub fn shared(&self) -> bool {
        self.shared.unwrap_or(true)
    }

    /// Share the session or take it alone; shared is the default and is
    /// stored as nothing.
    pub fn set_shared(&mut self, on: bool) {
        self.shared = (!on).then_some(false);
    }

    /// Whether a Mac is spoken to in Screen Sharing's own profile (VNC).
    pub fn apple_mode(&self) -> bool {
        self.apple_mode.unwrap_or(true)
    }

    /// On (the default, stored as nothing) or off.
    pub fn set_apple_mode(&mut self, on: bool) {
        self.apple_mode = (!on).then_some(false);
    }

    /// The xvp target, trimmed; `None` when there is none.
    pub fn xvp_target(&self) -> Option<&str> {
        self.xvp_target.as_deref().map(str::trim).filter(|t| !t.is_empty())
    }

    /// Set the xvp target as typed; an empty field is stored as nothing.
    pub fn set_xvp_target(&mut self, typed: String) {
        self.xvp_target = (!typed.trim().is_empty()).then_some(typed);
    }

    /// Whether the clipboard is shared with the desktop.
    pub fn clipboard_enabled(&self) -> bool {
        self.clipboard.unwrap_or(true)
    }

    /// Share the clipboard or not; on is the default and is stored as
    /// nothing.
    pub fn set_clipboard(&mut self, on: bool) {
        self.clipboard = (!on).then_some(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_key_survives_a_round_trip() {
        let json = r#"{"clipboard":true,"drive":{"path":"C:\\share","name":"s"}}"#;
        let opts: RemoteDesktopOptions = serde_json::from_str(json).unwrap();
        assert!(!opts.is_default());
        let back: serde_json::Value = serde_json::to_value(&opts).unwrap();
        let original: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(back, original);
    }

    #[test]
    fn the_vnc_options_store_only_what_differs_from_the_default() {
        let mut opts = RemoteDesktopOptions::default();
        assert_eq!((opts.quality(), opts.view_only(), opts.shared(), opts.xvp_target()), (RemoteQuality::Auto, false, true, None));
        assert!(opts.apple_mode());
        opts.set_quality(RemoteQuality::Video);
        opts.set_view_only(true);
        opts.set_shared(false);
        opts.set_apple_mode(false);
        opts.set_xvp_target(" vm-7 ".into());
        assert_eq!(opts.xvp_target(), Some("vm-7"));
        assert_eq!(
            serde_json::to_string(&opts).unwrap(),
            r#"{"quality":"video","view_only":true,"shared":false,"apple_mode":false,"xvp_target":" vm-7 "}"#
        );
        opts.set_quality(RemoteQuality::Auto);
        opts.set_view_only(false);
        opts.set_shared(true);
        opts.set_apple_mode(true);
        opts.set_xvp_target("  ".into());
        assert!(opts.is_default());
        // A word a later build knows reads as automatic, and is kept.
        let later: RemoteDesktopOptions = serde_json::from_str(r#"{"quality":"hdr"}"#).unwrap();
        assert_eq!(later.quality(), RemoteQuality::Auto);
        assert_eq!(serde_json::to_string(&later).unwrap(), r#"{"quality":"hdr"}"#);
    }

    #[test]
    fn the_client_choice_follows_the_device_default_unless_overridden() {
        let mut opts = RemoteDesktopOptions::default();
        assert_eq!(opts.client_override(), None);
        assert_eq!(
            opts.resolved_client_mode(RemoteDesktopClientMode::System),
            RemoteDesktopClientMode::System
        );
        assert_eq!(
            opts.resolved_client_mode(RemoteDesktopClientMode::Embedded),
            RemoteDesktopClientMode::Embedded
        );
        opts.set_client_override(Some(RemoteDesktopClientMode::System));
        assert_eq!(serde_json::to_string(&opts).unwrap(), r#"{"client":"system"}"#);
        opts.set_client_override(Some(RemoteDesktopClientMode::Embedded));
        assert_eq!(serde_json::to_string(&opts).unwrap(), r#"{"client":"embedded"}"#);
        assert_eq!(
            opts.resolved_client_mode(RemoteDesktopClientMode::System),
            RemoteDesktopClientMode::Embedded
        );
        opts.set_client_override(None);
        assert!(opts.is_default(), "follow device default is stored as nothing");
        let later: RemoteDesktopOptions = serde_json::from_str(r#"{"client":"browser"}"#).unwrap();
        assert_eq!(later.client_override(), None);
        assert_eq!(serde_json::to_string(&later).unwrap(), r#"{"client":"browser"}"#);
        for mode in RemoteDesktopClientMode::ALL {
            assert_eq!(RemoteDesktopClientMode::from_code(mode.code()), Some(mode));
        }
        assert_eq!(RemoteDesktopClientMode::from_code("browser"), None);
    }

    #[test]
    fn the_clipboard_is_on_unless_turned_off() {
        let mut opts = RemoteDesktopOptions::default();
        assert!(opts.clipboard_enabled());
        opts.set_clipboard(false);
        assert_eq!(serde_json::to_string(&opts).unwrap(), r#"{"clipboard":false}"#);
        opts.set_clipboard(true);
        assert!(opts.is_default(), "on is stored as nothing");
    }

    #[test]
    fn the_sound_plays_here_unless_said_otherwise() {
        let mut opts = RemoteDesktopOptions::default();
        assert_eq!(opts.audio(), RemoteAudioMode::Here);
        opts.set_audio(RemoteAudioMode::Off);
        assert_eq!(serde_json::to_string(&opts).unwrap(), r#"{"audio":"off"}"#);
        // A word a later build knows reads as the default here, and is
        // kept as it was.
        let later: RemoteDesktopOptions = serde_json::from_str(r#"{"audio":"bluetooth"}"#).unwrap();
        assert_eq!(later.audio(), RemoteAudioMode::Here);
        assert_eq!(serde_json::to_string(&later).unwrap(), r#"{"audio":"bluetooth"}"#);
        opts.set_audio(RemoteAudioMode::Here);
        assert!(opts.is_default());
    }

    #[test]
    fn the_login_is_ntlm_unless_kerberos_is_asked() {
        let mut opts = RemoteDesktopOptions::default();
        assert_eq!(opts.login_mode(), RemoteLoginMode::Ntlm);
        opts.set_login_mode(RemoteLoginMode::Kerberos);
        assert_eq!(serde_json::to_string(&opts).unwrap(), r#"{"login":"kerberos"}"#);
        opts.set_login_mode(RemoteLoginMode::Entra);
        assert_eq!(serde_json::to_string(&opts).unwrap(), r#"{"login":"entra"}"#);
        assert_eq!(opts.login_mode(), RemoteLoginMode::Entra);
        let later: RemoteDesktopOptions = serde_json::from_str(r#"{"login":"smartcard"}"#).unwrap();
        assert_eq!(later.login_mode(), RemoteLoginMode::Ntlm);
        assert_eq!(serde_json::to_string(&later).unwrap(), r#"{"login":"smartcard"}"#);
        opts.set_login_mode(RemoteLoginMode::Ntlm);
        assert!(opts.is_default());
    }

    #[test]
    fn the_kdc_and_the_gateway_are_read_as_typed() {
        let mut opts = RemoteDesktopOptions::default();
        assert_eq!(opts.kdc_url(), None);
        opts.set_kdc("kdc.corp".into());
        assert_eq!(opts.kdc_url().as_deref(), Some("tcp://kdc.corp"));
        opts.set_kdc(" https://gw.corp/KdcProxy ".into());
        assert_eq!(opts.kdc_url().as_deref(), Some("https://gw.corp/KdcProxy"));
        opts.set_kdc("  ".into());
        assert_eq!(opts.kdc, None);
        opts.set_rd_gateway(" gw.corp ".into());
        assert_eq!(opts.rd_gateway_endpoint(), Some("gw.corp"));
        opts.set_rd_gateway(String::new());
        assert!(opts.is_default());
    }

    #[test]
    fn an_empty_object_is_the_default() {
        let opts: RemoteDesktopOptions = serde_json::from_str("{}").unwrap();
        assert!(opts.is_default());
        assert_eq!(serde_json::to_string(&opts).unwrap(), "{}");
    }

    /// What a later build will look like: a typed field beside the same
    /// `extra`. Its value goes through today's shape and comes back
    /// whole, which is the promise that lets later fields skip a bump.
    #[test]
    fn a_later_typed_field_survives_this_build() {
        #[derive(Debug, PartialEq, Serialize, Deserialize)]
        struct Later {
            #[serde(default)]
            printers: Option<String>,
            #[serde(flatten)]
            extra: serde_json::Map<String, serde_json::Value>,
        }
        let mut later_extra = serde_json::Map::new();
        later_extra.insert("smartcard".into(), serde_json::json!("reader-1"));
        let written = Later { printers: Some("all".into()), extra: later_extra };

        let json = serde_json::to_string(&written).unwrap();
        let today: RemoteDesktopOptions = serde_json::from_str(&json).unwrap();
        assert_eq!(today.extra.get("printers"), Some(&serde_json::json!("all")));
        let rewritten = serde_json::to_string(&today).unwrap();
        let read_back: Later = serde_json::from_str(&rewritten).unwrap();
        assert_eq!(read_back, written);
    }
}
