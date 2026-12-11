//! What every embedded remote desktop session (RDP in `oryxis-rdp`, VNC in
//! `oryxis-vnc`) shares with the pane that shows it: the tiled framebuffer
//! the session paints and the widget draws, the input the pane sends, the
//! events and the end it hears, the handles it keeps, the certificate
//! decision and the password type, and the H.264 decoder both protocols
//! use. No protocol here, and no iced.

mod certificate;
pub mod h264;
mod input;
mod password;
mod session;
mod surface;

pub use certificate::{CertificateCheck, SeenCertificate, ServerCertificate};
pub use input::{DesktopInput, InputSender, MouseButton, PowerAction};
pub use password::Password;
pub use session::{DesktopEvent, ReconnectPolicy, Session, SessionEnd, Stop};
pub use surface::{PointerShape, Region, RemotePointer, Surface, TILE};
