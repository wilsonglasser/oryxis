//! What a VNC session is opened with.

use oryxis_desktop::{Password, ReconnectPolicy};

#[derive(Debug, Clone)]
pub struct VncConfig {
    /// The server as the user named it (the TLS server name, when the
    /// security type has TLS).
    pub server_name: String,
    /// The login name, for the security types that take one (VeNCrypt
    /// Plain, Apple Remote Desktop). Empty: none.
    pub username: String,
    /// The password; empty when none is known yet (a server that asks for
    /// one ends the connect with [`crate::VncError::PasswordNeeded`]).
    pub password: Password,
    /// Let other viewers stay connected (RFB's shared flag). Off, the
    /// server may disconnect them.
    pub shared: bool,
    /// Share text on the clipboard with the desktop, both ways.
    pub clipboard: bool,
    /// How a session that was up dials again when the network drops it.
    pub reconnect: ReconnectPolicy,
    /// Announce only these encodings (pseudo-encodings included), in this
    /// order, instead of [`crate::decode::ENCODINGS`]: how a test makes a
    /// server use the one it checks. `None` in the app.
    pub encodings: Option<Vec<i32>>,
    /// Refuse a server that offers no TLS this client can use: the caller
    /// has pinned its certificate (it spoke TLS before), so its losing TLS
    /// is a downgrade, not a choice. [`crate::VncError::TlsGone`].
    pub require_tls: bool,
    /// Choose only among these security types, in this order (RFB
    /// numbers), instead of this client's own preference: how a test makes
    /// a server that offers several use the one it checks. `None` in the
    /// app.
    pub security: Option<Vec<u8>>,
    /// Cisco's OpenH264, for the Open H.264 encoding on Linux and macOS
    /// (the file the app downloaded on the user's request); `None`, no
    /// H.264 there. Windows decodes with Media Foundation regardless.
    pub openh264_library: Option<std::path::PathBuf>,
    /// Count the rectangles read per encoding here (tests and
    /// diagnostics). `None` in the app.
    pub tally: Option<std::sync::Arc<crate::decode::Tally>>,
}
