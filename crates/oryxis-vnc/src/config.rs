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
    /// The machine an xvp proxy connects to (its security type 22);
    /// empty, none (that type is then not chosen).
    pub xvp_target: String,
    /// The password; empty when none is known yet (a server that asks for
    /// one ends the connect with [`crate::VncError::PasswordNeeded`]).
    pub password: Password,
    /// Let other viewers stay connected (RFB's shared flag). Off, the
    /// server may disconnect them.
    pub shared: bool,
    /// Speak macOS Screen Sharing's own profile (3.889: its SRP login,
    /// encrypted session and MVS) to a Mac that offers it, when a user and
    /// a password are known. Off, a Mac is spoken to as RFB 3.8 (Apple
    /// Remote Desktop's login, type 30).
    pub apple_profile: bool,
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
    /// What the server's picture is asked to be (the encodings announced,
    /// in order, and the JPEG quality).
    pub quality: Quality,
    /// Keys and the mouse are not sent (the clipboard follows its own
    /// switch, a power request is still sent when asked).
    pub view_only: bool,
    /// Play the machine's sound here when the server streams it (QEMU's
    /// audio).
    pub audio: bool,
    /// Keep the sound's samples here instead of playing them (tests).
    /// `None` in the app.
    pub audio_tap: Option<std::sync::Arc<std::sync::Mutex<Vec<u8>>>>,
    /// Count the rectangles read per encoding here (tests and
    /// diagnostics). `None` in the app.
    pub tally: Option<std::sync::Arc<crate::decode::Tally>>,
}

/// What the server's picture is asked to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Quality {
    /// Tight first, JPEG at quality 8 where the server sees a photo, H.264
    /// after Tight when this machine decodes it.
    #[default]
    Auto,
    /// Nothing lossy announced: no JPEG quality (so Tight stays lossless),
    /// no JPEG, Ultra2, ZYWRLE or H.264.
    Lossless,
    /// JPEG quality 3 and zlib level 9, for a slow link.
    Low,
    /// H.264 first where this machine decodes it, else automatic.
    Video,
}
