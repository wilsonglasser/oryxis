//! Embedded RDP client (EMBEDDED_RDP_PLAN.md): a session over IronRDP
//! that draws into a shared framebuffer the app's pane renders, instead
//! of handing the host to the system's RDP client.
//!
//! - [`connect`] runs the connection sequence over any byte stream (a TCP
//!   socket, or an SSH channel to a desktop behind a gateway), with the
//!   certificate decision left to the caller ([`CertificateCheck`]).
//! - [`run`] drives the established session into an [`RdpSurface`].
//! - [`start`] does both on a thread of its own (IronRDP's futures are
//!   not `Send`), and is what the app calls.
//!
//! No iced here: the pane widget lives in the app, so a VNC session can
//! share it later.

mod certificate;
mod config;
mod connect;
mod input;
mod session;
mod start;
mod surface;

pub use certificate::{CertificateCheck, ServerCertificate};
pub use config::{Password, RdpConfig};
pub use connect::{Connected, RdpStream, connect};
pub use input::{RdpInput, RdpInputSender, RdpMouseButton};
pub use session::{RdpEvent, SessionEnd, run};
pub use start::{RdpSession, RdpStop, start};
pub use surface::{PointerShape, RdpSurface, RemotePointer, TILE};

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
    /// The server redirected the connection (a connection broker), which
    /// is not supported.
    #[error("the server redirected the connection to another host, which is not supported")]
    Redirected,
    #[error("connection lost: {0}")]
    Transport(String),
    #[error("session: {0}")]
    Session(String),
    /// Its owner stopped it before it was up.
    #[error("stopped")]
    Stopped,
}

