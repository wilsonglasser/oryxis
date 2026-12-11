//! The TLS of VeNCrypt's X509 subtypes: the platform's roots first (a
//! server with a certificate a CA issued for its name is taken as is),
//! then the caller's decision on the certificate (a pin, a test's known
//! one), as an RDP server's is decided. The handshake's signatures are
//! verified either way; only the chain's trust is the caller's.

use std::sync::Arc;

use oryxis_desktop::{CertificateCheck, SeenCertificate, ServerCertificate};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};

use crate::{VncError, VncStream};

#[derive(Debug)]
struct Verifier {
    platform: rustls_platform_verifier::Verifier,
    check: Decision,
    seen: SeenCertificate,
}

/// The caller's check, kept apart so the verifier can be `Debug`.
struct Decision(CertificateCheck);

impl std::fmt::Debug for Decision {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CertificateCheck")
    }
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        match self.platform.verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now) {
            Ok(verified) => Ok(verified),
            Err(error) => {
                let cert = ServerCertificate::from_der(end_entity);
                if (self.check.0)(&cert) {
                    Ok(ServerCertVerified::assertion())
                } else {
                    self.seen.record(cert);
                    Err(error)
                }
            }
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.platform.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.platform.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.platform.supported_verify_schemes()
    }
}

/// Run the TLS handshake over `stream` for `server_name`. A certificate
/// neither the platform nor `check` accepts ends it with
/// [`VncError::CertificateRefused`], carrying it.
pub(crate) async fn upgrade(
    stream: Box<dyn VncStream>,
    server_name: &str,
    check: CertificateCheck,
) -> Result<Box<dyn VncStream>, VncError> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let platform = rustls_platform_verifier::Verifier::new(Arc::clone(&provider))
        .map_err(|e| VncError::Tls(format!("the platform's certificate store: {e}")))?;
    let seen = SeenCertificate::default();
    let verifier = Arc::new(Verifier { platform, check: Decision(check), seen: seen.clone() });
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| VncError::Tls(e.to_string()))?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    let name = ServerName::try_from(server_name.to_owned())
        .map_err(|_| VncError::Tls(format!("{server_name} is not a name a certificate can be checked against")))?;
    match tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, stream).await {
        Ok(tls) => Ok(Box::new(tls)),
        Err(error) => Err(match seen.take() {
            Some(cert) => VncError::CertificateRefused(Box::new(cert)),
            None if crate::is_network_error(&error) => VncError::Transport(error.to_string()),
            None => VncError::Tls(error.to_string()),
        }),
    }
}
