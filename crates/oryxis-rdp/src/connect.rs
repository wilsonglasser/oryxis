//! Opening a session: X.224 negotiation, the TLS upgrade with the
//! caller's certificate decision, NLA (CredSSP over NTLM), and the
//! capability exchange, over any byte stream (a TCP socket, or an SSH
//! channel to the desktop behind a gateway: no local port either way).

use std::net::SocketAddr;

use ironrdp_connector::{ClientConnector, ConnectionOutcome, ConnectionResult, ServerName};
use ironrdp_pdu::rdp::session_info::ServerAutoReconnect;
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
    /// What the clipboard channel reports, when it was offered.
    pub(crate) clipboard: Option<std::sync::mpsc::Receiver<crate::clipboard::ClipNews>>,
    /// Why the shared folder could not be shared, when one was asked for.
    pub(crate) folder_problem: Option<String>,
    /// A folder is shared (its channel needs polling).
    pub(crate) drive: bool,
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
    connect_resuming(stream, client_addr, config, check, None).await
}

/// [`connect`], presenting the auto-reconnect cookie of the session this
/// one resumes ([MS-RDPBCGR] 1.3.1.5): the server reattaches it (its
/// programs still open) instead of starting another. A stale cookie is
/// not an error; the server logs on as usual.
pub(crate) async fn connect_resuming<S>(
    stream: S,
    client_addr: SocketAddr,
    config: &RdpConfig,
    check: CertificateCheck,
    cookie: Option<ServerAutoReconnect>,
) -> Result<Connected, RdpError>
where
    S: RdpStream,
{
    // The dynamic channels: Display Control, so the desktop follows the
    // pane's size ([MS-RDPEDISP]); the capabilities need no answer.
    let mut drdynvc = ironrdp_dvc::DrdynvcClient::new();
    if config.graphics_pipeline {
        drdynvc = drdynvc.with_dynamic_channel(crate::graphics::pipeline(config));
    }
    if config.display_control {
        drdynvc =
            drdynvc.with_dynamic_channel(ironrdp_displaycontrol::client::DisplayControlClient::new(|_| Ok(Vec::new())));
    }
    let mut connector = ClientConnector::new(config.connector_config(), client_addr).with_static_channel(drdynvc);
    // The desktop's sound, played on this machine's default output
    // through cpal (decoded in Rust; AAC by Media Foundation on Windows).
    // A device that cannot be opened is logged per attempt and the
    // session goes on silent.
    if config.audio == crate::RemoteAudio::Here {
        connector = connector.with_static_channel(ironrdp_rdpsnd::client::Rdpsnd::new(Box::new(
            ironrdp_rdpsnd_native::cpal::RdpsndBackend::new(),
        )));
    }
    // The shared folder. A folder that cannot be shared (gone, not a
    // folder) does not stop the session: it comes up without it and says
    // why.
    let mut folder_problem = None;
    let mut drive = false;
    if let Some(folder) = &config.shared_folder {
        match crate::drive::channel(folder, &config.client_name) {
            Ok(channel) => {
                connector = connector.with_static_channel(channel);
                drive = true;
                // Windows servers only talk on the drive channel when the
                // sound channel is there too: a silent one stands in.
                if config.audio != crate::RemoteAudio::Here {
                    connector = connector.with_static_channel(ironrdp_rdpsnd::client::Rdpsnd::new(Box::new(
                        ironrdp_rdpsnd::client::NoopRdpsndBackend,
                    )));
                }
            }
            Err(problem) => folder_problem = Some(problem),
        }
    }
    let mut clipboard = None;
    if config.clipboard {
        let (backend, news) = crate::clipboard::ClipBackend::new();
        connector = connector.with_static_channel(ironrdp_cliprdr::CliprdrClient::new(Box::new(backend)));
        clipboard = Some(news);
    }
    if let Some(cookie) = cookie {
        connector = connector.with_auto_reconnect_cookie(cookie);
    }
    // Microsoft Entra ID: RDS AAD instead of NLA. A token past its time
    // ends the session here, before anything is dialled.
    if let Some(login) = &config.entra {
        if login.is_expired() {
            return Err(RdpError::EntraExpired);
        }
        connector = connector.with_entra_auth();
    }
    let mut framed = ironrdp_tokio::TokioFramed::new(stream);
    let should_upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector)
        .await
        .map_err(|e| connector_error(Stage::BeforeCredentials, e))?;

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
                    None if is_network(&error) => RdpError::Transport(error.to_string()),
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
    if let Some(login) = &config.entra {
        crate::entra::exchange(&mut framed, &mut connector, login).await?;
    }
    // NTLM unless the host asks for Kerberos; then SPNEGO, which still
    // answers a server that picks NTLM.
    let kdc = match &config.kerberos {
        _ if config.entra.is_some() => None,
        None => None,
        Some(crate::Kerberos::Kdc(url)) => Some(url.clone()),
        Some(crate::Kerberos::FindKdc) => {
            match crate::kerberos::realm_of(&config.username, config.domain.as_deref()) {
                Some(realm) => {
                    let found = crate::kerberos::find_kdc(&realm).await;
                    if found.is_none() {
                        tracing::info!("rdp: no KDC found for {realm}; logging in with NTLM");
                    }
                    found
                }
                None => {
                    tracing::info!("rdp: the login names no Kerberos realm; logging in with NTLM");
                    None
                }
            }
        }
    };
    let kerberos_config = kdc
        .map(|url| {
            ironrdp_connector::credssp::KerberosConfig::new_with_kdc_url(Some(url), config.client_name.clone())
                .map_err(|e| RdpError::Connect(format!("the KDC address: {e}")))
        })
        .transpose()?;
    let mut kdc = crate::kerberos::KdcClient::new(config.kdc_tunnel.as_ref().map(|t| t.0.clone()));
    let outcome = ironrdp_tokio::connect_finalize(
        upgraded,
        connector,
        &mut framed,
        &mut kdc,
        ServerName::new(config.server_name.clone()),
        server_public_key,
        kerberos_config,
    )
    .await
    .map_err(|e| connector_error(Stage::Credentials, e))?;

    match outcome {
        ConnectionOutcome::Connected(result) => Ok(Connected { result, framed, clipboard, folder_problem, drive }),
        ConnectionOutcome::Redirected(_) => Err(RdpError::Redirected),
    }
}

/// Where in the connection sequence a failure happened, which is what
/// decides whether trying again is safe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The X.224 negotiation (and the TLS upgrade): nothing of the login
    /// has left yet.
    BeforeCredentials,
    /// NLA, or the client info under plain TLS, and what follows: the
    /// login may have reached the server.
    Credentials,
}

/// A connector failure as the caller has to tell it apart. The network
/// going away (an I/O error anywhere in the chain) BEFORE the login left
/// is [`RdpError::Transport`], which a reconnect may cure. From the
/// credentials on, every failure is [`RdpError::Connect`], network or
/// not: some servers refuse a login (a locked or expired account, an old
/// CredSSP) by dropping the connection rather than answering, and a
/// reconnect that treated that as the network would send the refused
/// password again, which is how a domain account gets locked.
fn connector_error(stage: Stage, error: ironrdp_connector::ConnectorError) -> RdpError {
    if stage == Stage::BeforeCredentials && chain_is_network(&error) {
        RdpError::Transport(error.to_string())
    } else {
        RdpError::Connect(error.to_string())
    }
}

/// Whether the first I/O error in `error`'s chain is the network's.
pub(crate) fn chain_is_network(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut cause = Some(error);
    while let Some(current) = cause {
        if let Some(io) = current.downcast_ref::<std::io::Error>() {
            return is_network(io);
        }
        cause = current.source();
    }
    false
}

/// An I/O error that says the network or the peer went away, as opposed
/// to one about what the bytes said (a TLS alert, a bad certificate).
pub fn is_network(error: &std::io::Error) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;
    use ironrdp_connector::ConnectorErrorExt as _;

    fn reset() -> ironrdp_connector::ConnectorError {
        ironrdp_connector::ConnectorError::custom(
            "read frame by hint",
            std::io::Error::from(std::io::ErrorKind::ConnectionReset),
        )
    }

    #[test]
    fn a_connection_lost_before_the_login_left_may_be_tried_again() {
        assert!(matches!(connector_error(Stage::BeforeCredentials, reset()), RdpError::Transport(_)));
    }

    #[test]
    fn a_connection_lost_once_the_login_may_have_left_is_never_tried_again() {
        // A server that refuses NLA by dropping the socket looks exactly
        // like this: retrying it would send the refused password again.
        assert!(matches!(connector_error(Stage::Credentials, reset()), RdpError::Connect(_)));
    }

    #[test]
    fn a_failure_that_is_not_the_networks_is_never_tried_again() {
        let refused = ironrdp_connector::ConnectorError::general("access denied");
        assert!(matches!(connector_error(Stage::BeforeCredentials, refused), RdpError::Connect(_)));
        let garbled = ironrdp_connector::ConnectorError::custom(
            "read frame by hint",
            std::io::Error::from(std::io::ErrorKind::InvalidData),
        );
        assert!(matches!(connector_error(Stage::BeforeCredentials, garbled), RdpError::Connect(_)));
    }
}
