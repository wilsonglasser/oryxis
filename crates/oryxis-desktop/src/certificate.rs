//! The server certificate decision, which belongs to the caller.
//!
//! A remote desktop server presents a TLS certificate that is usually
//! self-signed (RDP, VNC over VeNCrypt), so the platform roots almost never
//! vouch for it. A session never decides on its own: its connect takes a
//! [`CertificateCheck`] with no default, and the caller answers from what
//! it knows (a pinned fingerprint, a test's known certificate). A
//! certificate the platform roots DO accept for the name is accepted
//! without asking.

use std::sync::{Arc, Mutex};

/// A certificate the platform roots did not accept for the server name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerCertificate {
    /// DER of the leaf certificate.
    pub der: Vec<u8>,
    /// SHA-256 of `der`, lowercase hex: the fingerprint a pin compares.
    pub sha256: String,
    /// The endpoint (host, port) the server REDIRECTED the session to, when
    /// this certificate is that one's (VNC's ClientRedirect); `None` for
    /// the endpoint the session was opened for. A pin and a question are
    /// about that endpoint.
    pub redirected_to: Option<(String, u16)>,
}

impl ServerCertificate {
    pub fn from_der(der: &[u8]) -> Self {
        use sha2::Digest as _;
        let digest = sha2::Sha256::digest(der);
        let sha256 = digest.iter().map(|b| format!("{b:02x}")).collect();
        Self { der: der.to_vec(), sha256, redirected_to: None }
    }
}

/// Whether to go on with a certificate the platform roots refused.
/// Called on the TLS handshake, synchronously: it must answer from what
/// is already known, never by asking the user mid-handshake. A refusal
/// ends the connect with the session crate's certificate-refused error,
/// which carries the certificate so the caller can ask and connect again.
pub type CertificateCheck = Arc<dyn Fn(&ServerCertificate) -> bool + Send + Sync>;

/// The certificate the last check saw, for the refusal to report.
#[derive(Debug, Clone, Default)]
pub struct SeenCertificate(Arc<Mutex<Option<ServerCertificate>>>);

impl SeenCertificate {
    pub fn record(&self, cert: ServerCertificate) {
        if let Ok(mut slot) = self.0.lock() {
            *slot = Some(cert);
        }
    }

    pub fn take(&self) -> Option<ServerCertificate> {
        self.0.lock().ok().and_then(|mut slot| slot.take())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fingerprint_is_the_sha256_of_the_der() {
        let cert = ServerCertificate::from_der(b"abc");
        assert_eq!(cert.sha256, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
}
