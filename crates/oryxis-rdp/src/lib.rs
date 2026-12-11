//! Embedded RDP client (EMBEDDED_RDP_PLAN.md): a session over IronRDP
//! that draws into a shared framebuffer the app's pane renders, instead
//! of handing the host to the system's RDP client.
//!
//! - [`connect`] runs the connection sequence over any byte stream (a TCP
//!   socket, or an SSH channel to a desktop behind a gateway), with the
//!   certificate decision left to the caller ([`CertificateCheck`]).
//! - [`start`] connects (with `connect`'s sequence) and drives the
//!   session into an [`RdpSurface`] on a thread of its own (IronRDP's
//!   futures are not `Send`), dialling again when the network drops it;
//!   it is what the app calls.
//!
//! No iced here: the pane widget lives in the app, so a VNC session can
//! share it later.

mod clipboard;
mod config;
mod connect;
mod drive;
mod entra;
mod graphics;
mod kerberos;
mod rdg;
mod input;
mod session;
mod start;

// The pane-facing types live in `oryxis-desktop` (shared with VNC); this
// crate names them as it always has.
pub use oryxis_desktop::{
    CertificateCheck, DesktopEvent as RdpEvent, DesktopInput as RdpInput, InputSender as RdpInputSender,
    MouseButton as RdpMouseButton, Password, PointerShape, PowerAction, ReconnectPolicy, RemotePointer, SessionEnd, Stop as RdpStop,
    Surface as RdpSurface, ServerCertificate, TILE,
};
/// A running RDP session (see [`start`]).
pub type RdpSession = oryxis_desktop::Session<RdpError>;
pub use config::{KdcTunnel, RdpConfig, RemoteAudio, SharedFolder};
pub use entra::{EntraApp, EntraLogin, EntraSignIn, ORYXIS_ENTRA_CLIENT_ID, SIGN_IN_TIMEOUT, SignInPage};
pub use kerberos::{Kerberos, TunnelOpener};
pub use rdg::RdGateway;
pub use connect::{Connected, RdpStream, connect, is_network as is_network_error};
pub use start::start;

/// Why a session could not be opened or stopped running.
#[derive(Debug, thiserror::Error)]
pub enum RdpError {
    /// The server's certificate was not one the caller accepts. Carries
    /// the certificate so the caller can ask and connect again.
    #[error("the server certificate was refused (SHA-256 {})", .0.sha256)]
    CertificateRefused(Box<ServerCertificate>),
    #[error("TLS: {0}")]
    Tls(String),
    /// The connection sequence failed: negotiation, NLA (a refused login
    /// lands here), or the capability exchange.
    #[error("connection: {0}")]
    Connect(String),
    /// The Remote Desktop Gateway's certificate was not one the caller
    /// accepts. Carries the certificate so the caller can ask and connect
    /// again.
    #[error("the RD Gateway's certificate was refused (SHA-256 {})", .0.sha256)]
    GatewayCertificateRefused(Box<ServerCertificate>),
    /// The Remote Desktop Gateway refused (its login above all), or
    /// answered something this client does not take.
    #[error("{0}")]
    Gateway(String),
    /// The server redirected the connection (a connection broker), which
    /// is not supported.
    #[error("the server redirected the connection to another host, which is not supported")]
    Redirected,
    /// The network went away (before or after the session was up).
    #[error("connection lost: {0}")]
    Transport(String),
    /// The caller's `open` failed for a reason that is not the network's
    /// (a gateway that needs the person to log in to it again).
    #[error("{0}")]
    Open(String),
    #[error("session: {0}")]
    Session(String),
    /// The Microsoft Entra ID sign-in failed or Entra refused the token
    /// (its reason, an `AADSTS` code when it gave one).
    #[error("Microsoft Entra ID: {0}")]
    Entra(String),
    /// The Entra token the session signed in with has expired: the person
    /// signs in again (never retried by itself).
    #[error("the Microsoft Entra ID sign-in has expired")]
    EntraExpired,
    /// Its owner stopped it before it was up.
    #[error("stopped")]
    Stopped,
}

