//! Opening a session: X.224 negotiation, the TLS upgrade with the
//! caller's certificate decision, NLA (CredSSP over NTLM), and the
//! capability exchange, over any byte stream (a TCP socket, or an SSH
//! channel to the desktop behind a gateway: no local port either way).

use std::net::SocketAddr;

use ironrdp_connector::sspi::generator::NetworkRequest;
use ironrdp_connector::{ClientConnector, ConnectionOutcome, ConnectionResult, ConnectorResult, ServerName};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::certificate::{CertificateCheck, SeenCertificate, ServerCertificate};
use crate::{RdpConfig, RdpError};

/// A byte stream a session runs over.
pub trait RdpStream: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static {}

impl<T> RdpStream for T where T: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static {}

/// The framed, TLS-upgraded stream an established session reads and
/// writes.
pub(crate) type Framed = ironrdp_tokio::TokioFramed<Box<dyn RdpStream>>;

/// A session past its connection sequence, ready for [`crate::run`].
pub struct Connected {
    pub(crate) result: ConnectionResult,
    pub(crate) framed: Framed,
}

impl Connected {
    /// The desktop size the server granted.
    pub fn desktop_size(&self) -> (u16, u16) {
        (self.result.desktop_size.width, self.result.desktop_size.height)
    }
}

impl std::fmt::Debug for Connected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connected").field("desktop_size", &self.desktop_size()).finish_non_exhaustive()
    }
}

/// Run the connection sequence over `stream`.
///
/// `client_addr` is what the server records as the client's address: the
/// socket's local address on a direct connection, the unspecified address
/// through a tunnel. `check` decides on a certificate the platform roots
/// do not vouch for (see [`CertificateCheck`]); a refusal comes back as
/// [`RdpError::CertificateRefused`] with the certificate.
pub async fn connect<S>(
    stream: S,
    client_addr: SocketAddr,
    config: &RdpConfig,
    check: CertificateCheck,
) -> Result<Connected, RdpError>
where
    S: RdpStream,
{
    // The dynamic channels: Display Control, so the desktop follows the
    // pane's size ([MS-RDPEDISP]); the capabilities need no answer.
    let drdynvc = ironrdp_dvc::DrdynvcClient::new()
        .with_dynamic_channel(ironrdp_displaycontrol::client::DisplayControlClient::new(|_| Ok(Vec::new())));
    let mut connector = ClientConnector::new(config.connector_config(), client_addr).with_static_channel(drdynvc);
    let mut framed = ironrdp_tokio::TokioFramed::new(stream);
    let should_upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector)
        .await
        .map_err(|e| RdpError::Connect(e.to_string()))?;

    let (initial, leftover) = framed.into_inner();
    let seen = SeenCertificate::default();
    let callback: ironrdp_tls::CertificateValidationCallback = {
        let seen = seen.clone();
        std::sync::Arc::new(move |der: &[u8], _problem: &str, _endpoint: &str| {
            let cert = ServerCertificate::from_der(der);
            let accepted = check(&cert);
            if !accepted {
                seen.record(cert);
            }
            accepted
        })
    };
    let (tls, tls_cert) =
        match ironrdp_tls::upgrade_with_certificate_validation_callback(initial, &config.server_name, callback)
            .await
        {
            Ok(upgraded) => upgraded,
            Err(error) => {
                return Err(match seen.take() {
                    Some(cert) => RdpError::CertificateRefused(Box::new(cert)),
                    None => RdpError::Tls(error.to_string()),
                });
            }
        };
    let server_public_key = ironrdp_tls::extract_tls_server_public_key(&tls_cert)
        .ok_or_else(|| RdpError::Tls("the server certificate carries no usable public key".into()))?
        .to_owned();
    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);

    let erased: Box<dyn RdpStream> = Box::new(tls);
    let mut framed = ironrdp_tokio::TokioFramed::new_with_leftover(erased, leftover);
    let outcome = ironrdp_tokio::connect_finalize(
        upgraded,
        connector,
        &mut framed,
        &mut NoKerberos,
        ServerName::new(config.server_name.clone()),
        server_public_key,
        None,
    )
    .await
    .map_err(|e| RdpError::Connect(e.to_string()))?;

    match outcome {
        ConnectionOutcome::Connected(result) => Ok(Connected { result, framed }),
        ConnectionOutcome::Redirected(_) => Err(RdpError::Redirected),
    }
}

/// NLA here is NTLM, which never leaves the connection. Kerberos would
/// have to reach a KDC, through the gateway when there is one: not
/// supported, and said so rather than tried.
struct NoKerberos;

impl ironrdp_tokio::NetworkClient for NoKerberos {
    async fn send(&mut self, _request: &NetworkRequest) -> ConnectorResult<Vec<u8>> {
        Err(ironrdp_connector::general_err!("Kerberos is not supported; the session authenticates with NTLM"))
    }
}
