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

/// Per-host options of a remote-desktop session (`Connection.rd_options`).
///
/// The remote-desktop phases add their typed fields here
/// (clipboard, audio, drive redirection, gateway, KDC, ...), and the point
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
    /// Text on the clipboard crosses to and from the desktop. `None` is
    /// the default, on (as `mstsc` has it); only an off is stored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clipboard: Option<bool>,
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
    fn the_clipboard_is_on_unless_turned_off() {
        let mut opts = RemoteDesktopOptions::default();
        assert!(opts.clipboard_enabled());
        opts.set_clipboard(false);
        assert_eq!(serde_json::to_string(&opts).unwrap(), r#"{"clipboard":false}"#);
        opts.set_clipboard(true);
        assert!(opts.is_default(), "on is stored as nothing");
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
            audio: Option<String>,
            #[serde(flatten)]
            extra: serde_json::Map<String, serde_json::Value>,
        }
        let mut later_extra = serde_json::Map::new();
        later_extra.insert("kdc".into(), serde_json::json!("kdc.corp:88"));
        let written = Later { audio: Some("local".into()), extra: later_extra };

        let json = serde_json::to_string(&written).unwrap();
        let today: RemoteDesktopOptions = serde_json::from_str(&json).unwrap();
        assert_eq!(today.extra.get("audio"), Some(&serde_json::json!("local")));
        let rewritten = serde_json::to_string(&today).unwrap();
        let read_back: Later = serde_json::from_str(&rewritten).unwrap();
        assert_eq!(read_back, written);
    }
}
