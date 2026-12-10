//! Reaching the desktop through a Remote Desktop Gateway ([MS-TSGU]):
//! HTTPS (WebSocket or RDG-over-HTTP, whichever the gateway answers) to
//! the gateway, which carries the RDP connection to the desktop behind
//! it. IronRDP's `GwClient` speaks the protocol; this module gives it the
//! login and the certificate decision, and says what a failure means.

use std::net::SocketAddr;

use ironrdp_mstsgu::{GwClient, GwConnectTarget, GwErrorKind};

use oryxis_desktop::{CertificateCheck, SeenCertificate, ServerCertificate};
use crate::{Password, RdpError};

/// A Remote Desktop Gateway and the login it takes.
#[derive(Clone)]
pub struct RdGateway {
    /// `host` or `host:port` (443 when omitted).
    pub endpoint: String,
    pub username: String,
    pub password: Password,
    pub domain: Option<String>,
    /// The port of the desktop behind the gateway.
    pub server_port: u16,
    /// Decides on the gateway's certificate when the platform roots do
    /// not vouch for it (a company CA a non-domain machine does not
    /// trust); a refusal ends the dial with
    /// [`RdpError::GatewayCertificateRefused`].
    pub check: CertificateCheck,
}

impl std::fmt::Debug for RdGateway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RdGateway")
            .field("endpoint", &self.endpoint)
            .field("username", &self.username)
            .field("password", &self.password)
            .field("domain", &self.domain)
            .field("server_port", &self.server_port)
            .finish_non_exhaustive()
    }
}

impl RdGateway {
    /// The login as the gateway's HTTP authentication takes it.
    fn user(&self) -> String {
        match &self.domain {
            Some(domain) if !domain.is_empty() => format!("{domain}\\{}", self.username),
            _ => self.username.clone(),
        }
    }
}

/// Connect to `server` through the gateway; answers the tunnel (a byte
/// stream to the desktop) and the address the server should record for
/// the client.
pub(crate) async fn open(gateway: &RdGateway, server: &str, client_name: &str) -> Result<(GwClient, SocketAddr), RdpError> {
    let target = GwConnectTarget {
        gw_endpoint: gateway.endpoint.clone(),
        gw_user: gateway.user(),
        gw_pass: gateway.password.expose_secret().to_owned(),
        smart_card: None,
        server: server.to_owned(),
    };
    let seen = SeenCertificate::default();
    let callback: ironrdp_tls::CertificateValidationCallback = {
        let seen = seen.clone();
        let check = gateway.check.clone();
        std::sync::Arc::new(move |der: &[u8], _problem: &str, _endpoint: &str| {
            let cert = ServerCertificate::from_der(der);
            let accepted = check(&cert);
            if !accepted {
                seen.record(cert);
            }
            accepted
        })
    };
    let opened = GwClient::connect_with_port_and_certificate_validation(
        &target,
        client_name,
        gateway.server_port,
        ironrdp_tls::CertificateValidation::default(),
        Some(callback),
    )
    .await;
    drop(target);
    opened.map_err(|error| match seen.take() {
        Some(cert) => RdpError::GatewayCertificateRefused(Box::new(cert)),
        None => gateway_error(&error),
    })
}

/// The stages of a gateway dial that run before the login leaves
/// (`GwClient` names them in the error's context): the TCP connection,
/// to the gateway or to a proxy in front of it, and the TLS handshake.
const BEFORE_THE_LOGIN: [&str; 3] = ["tcp connect", "proxy tcp connect", "tls connect"];

/// The stage a gateway error names. `ironrdp_error::Error` keeps its
/// context private and writes it first in `Display` (`[context] …` or
/// `[context @ file:line] …`); `the_stage_is_read_from_a_gateway_error`
/// pins that shape.
fn stage(error: &ironrdp_error::Error<GwErrorKind>) -> Option<String> {
    let shown = error.to_string();
    let inner = shown.strip_prefix('[')?;
    let end = inner.find(" @ ").into_iter().chain(inner.find(']')).min()?;
    Some(inner[..end].to_owned())
}

/// A gateway failure as the session has to tell it apart, by STAGE like
/// the desktop's own (`connect::connector_error`): a network I/O error
/// before the login left (TCP, TLS) may be retried; from the HTTP
/// authentication on, every failure ends the session, because a gateway
/// may refuse a login by dropping the connection and a retry would send
/// the refused password again (an account lockout in a domain).
fn gateway_error(error: &ironrdp_error::Error<GwErrorKind>) -> RdpError {
    let text = format!("RD Gateway: {error}");
    let before_the_login = stage(error).is_some_and(|stage| BEFORE_THE_LOGIN.contains(&stage.as_str()));
    let mut network = false;
    if before_the_login {
        let mut cause: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(error);
        while let Some(current) = cause {
            if let Some(io) = current.downcast_ref::<std::io::Error>() {
                network = crate::connect::is_network(io);
                break;
            }
            cause = current.source();
        }
    }
    if network { RdpError::Transport(text) } else { RdpError::Gateway(text) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error as IoError, ErrorKind};

    fn failed(context: &'static str, kind: GwErrorKind, io: Option<ErrorKind>) -> ironrdp_error::Error<GwErrorKind> {
        let error = ironrdp_error::Error::new(context, kind);
        match io {
            Some(io) => error.with_source(IoError::from(io)),
            None => error,
        }
    }

    #[test]
    fn the_stage_is_read_from_a_gateway_error() {
        let error = failed("tls connect", GwErrorKind::Custom, Some(ErrorKind::ConnectionReset));
        assert_eq!(stage(&error).as_deref(), Some("tls connect"));
    }

    #[test]
    fn a_network_failure_before_the_login_is_retried() {
        for context in BEFORE_THE_LOGIN {
            let error = failed(context, GwErrorKind::Custom, Some(ErrorKind::ConnectionRefused));
            assert!(matches!(gateway_error(&error), RdpError::Transport(_)), "{context}");
        }
    }

    #[test]
    fn a_failure_once_the_login_left_ends_the_session() {
        // The gateway drops the connection after the HTTP authentication:
        // never retried, whatever the I/O error says.
        for (context, kind) in [
            ("websocket read", GwErrorKind::Custom),
            ("http/1 out handshake", GwErrorKind::Custom),
            ("rdg out data", GwErrorKind::HttpStatus(401)),
            ("dual-http in stream closed", GwErrorKind::Connect),
            ("gateway", GwErrorKind::PacketEof),
        ] {
            let error = failed(context, kind, Some(ErrorKind::ConnectionReset));
            assert!(matches!(gateway_error(&error), RdpError::Gateway(_)), "{context}");
        }
        // Before the login, an error that is not the network's is final too.
        let error = failed("tcp connect", GwErrorKind::Custom, Some(ErrorKind::InvalidData));
        assert!(matches!(gateway_error(&error), RdpError::Gateway(_)));
    }
}
