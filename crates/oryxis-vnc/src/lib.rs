//! Embedded VNC client (RFB, RFC 6143 and the community extensions of
//! `rfbproto`): a session over any byte stream that paints the same tiled
//! surface an RDP session does (`oryxis-desktop`), so the app's pane shows
//! either.
//!
//! - [`connect`] runs the handshake over a stream: the protocol version,
//!   the security type THIS client prefers among the server's, the login,
//!   and the server's description of its desktop.
//! - [`start`] connects (dialling again when the network drops a session
//!   that was up) and runs the session on a thread of its own.
//!
//! No iced here, and no system clipboard: the app hands text in and takes
//! the desktop's out.

mod anon_tls;
mod apple;
mod audio;
mod clipboard;
mod config;
mod files;
mod connect;
pub mod decode;
mod input;
mod ra2;
mod sasl;
mod session;
mod start;
mod tls;
mod wire;

pub use config::{Quality, VncConfig};
pub use connect::{Connected, VncStream, connect};
pub use oryxis_desktop::{
    CertificateCheck, DesktopEvent, DesktopInput, InputSender, MouseButton, Password, PointerShape, PowerAction,
    ReconnectPolicy, RemotePointer, ServerCertificate, SessionEnd, Stop, Surface,
};
pub use start::start;

pub use files::{Chunk, Download, FileError, FileProtocol, Listing, RemoteEntry, Upload, VncFiles};

/// A running VNC session (see [`start`]): RDP's handles, and its file
/// transfer.
pub struct VncSession {
    pub stop: oryxis_desktop::Stop,
    pub input: oryxis_desktop::InputSender,
    pub finished: std::pin::Pin<Box<dyn std::future::Future<Output = Result<SessionEnd, VncError>> + Send>>,
    pub files: VncFiles,
}

/// Why a session could not be opened or stopped running.
#[derive(Debug, thiserror::Error)]
pub enum VncError {
    /// The server's TLS certificate (VeNCrypt) was not one the caller
    /// accepts. Carries it so the caller can ask and connect again.
    #[error("the server certificate was refused (SHA-256 {})", .0.sha256)]
    CertificateRefused(Box<ServerCertificate>),
    #[error("TLS: {0}")]
    Tls(String),
    /// The server asks for a password and none was given: the caller asks
    /// the person and dials again. Nothing was sent.
    #[error("the server asks for a password")]
    PasswordNeeded,
    /// The server refused the connection before any login (too many
    /// failed attempts from this address, a server that takes no more
    /// viewers), with its reason.
    #[error("the server refused the connection: {0}")]
    Refused(String),
    /// The server's VeNCrypt offers only what this client does not do (TLS
    /// with no certificate, which rustls has no cipher for; Plain outside
    /// TLS, which would send the password in the clear). [`start`] dials
    /// again choosing another security type when the server has one.
    #[error("the server's VeNCrypt offers only {0}, which this client does not use")]
    NoUsableTls(String),
    /// A Mac's own profile (3.889) cannot be spoken: no SRP login among
    /// its security types (nothing sent past the version), or, after the
    /// login was taken, a ServerInit this client cannot follow. Said why.
    /// [`start`] dials again speaking RFB 3.8.
    #[error("the Mac's own profile cannot be used: {0}")]
    AppleProfileUnavailable(String),
    /// A Mac took the login and the ClientInit and sent no ServerInit
    /// (macOS 26.6.2 can lose the wake-up that serves it). [`start`] dials
    /// again once, at once.
    #[error("the Mac sent no description of its screen after the login")]
    ServerInitWithheld,
    /// The host's certificate is pinned (it spoke TLS before) and the
    /// server no longer offers TLS this client can use: refused, nothing
    /// sent.
    #[error("this server spoke TLS before and no longer offers it")]
    TlsGone,
    /// The server asks for a login name (Apple Remote Desktop logs in as a
    /// macOS account) and the host has none.
    #[error("the server asks for a login name")]
    UsernameNeeded,
    /// The server is an xvp proxy, which asks which machine to connect
    /// to, and the host names none.
    #[error("the server asks which machine to connect to (an xvp target)")]
    TargetNeeded,
    /// The server refused the login (its reason, when it gave one).
    #[error("the server refused the login: {0}")]
    AuthFailed(String),
    /// The server offers nothing this client can do (a protocol version, or
    /// only security types it does not implement), named.
    #[error("{0}")]
    Unsupported(String),
    /// The server sent something this client cannot read.
    #[error("protocol: {0}")]
    Protocol(String),
    /// The network went away (before the login left, or once the session
    /// was up).
    #[error("connection lost: {0}")]
    Transport(String),
    /// The caller's `open` failed for a reason that is not the network's.
    #[error("{0}")]
    Open(String),
    #[error("session: {0}")]
    Session(String),
    /// Its owner stopped it before it was up.
    #[error("stopped")]
    Stopped,
}

/// An I/O error that says the network or the peer went away, as opposed to
/// one about what the bytes said.
pub fn is_network_error(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::*;
    matches!(
        error.kind(),
        ConnectionRefused
            | ConnectionReset
            | ConnectionAborted
            | NotConnected
            | BrokenPipe
            | UnexpectedEof
            | TimedOut
            | HostUnreachable
            | NetworkUnreachable
            | NetworkDown
            | AddrNotAvailable
    )
}
