//! How a desktop's connection is opened, shared by the RDP and the VNC
//! dial: straight to the host (the socket made on the session's own
//! runtime: a tokio socket belongs to the reactor that made it), or as a
//! channel through the host's SSH gateway, dialled once by the user's dial
//! and opened again on that connection (or a fresh, unattended one) for
//! every reconnect.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncRead, AsyncWrite};

use super::gateway::{DialAsks, GatewayReopen, GatewayRoute};

/// The byte stream either session runs over.
pub(crate) trait DesktopIo: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static {}

impl<T> DesktopIo for T where T: AsyncRead + AsyncWrite + Unpin + Send + Sync + 'static {}

pub(crate) type DesktopStream = Box<dyn DesktopIo>;

/// Opens the desktop's connection, as often as the session asks.
#[derive(Clone)]
pub(crate) enum Opener {
    Direct {
        host: String,
        port: u16,
    },
    Gateway {
        reopen: GatewayReopen,
        /// The channel the user's dial opened, handed to the first open.
        first: Arc<Mutex<Option<oryxis_ssh::TunnelStream>>>,
    },
}

impl Opener {
    /// Get the route ready: nothing to do for a direct host; through a
    /// gateway, the user's dial of it (with its prompts) and the first
    /// channel. The error is what the pane says.
    pub(crate) async fn dial(route: Option<GatewayRoute>, asks: &DialAsks, host: &str, port: u16) -> Result<Self, String> {
        let Some(route) = route else {
            return Ok(Self::Direct { host: host.to_owned(), port });
        };
        let engine = route.engine(asks);
        let opened = async {
            let connection = engine
                .connect_forward_conn(&route.gw, route.password.as_deref(), route.key_material(), route.resolver.as_ref())
                .await?;
            let tunnel = connection.open_tunnel(host, port).await?;
            Ok::<_, oryxis_ssh::SshError>((connection, tunnel))
        }
        .await;
        match opened {
            Ok((connection, tunnel)) => Ok(Self::Gateway {
                reopen: GatewayReopen::new(route, connection, host.to_owned(), port),
                first: Arc::new(Mutex::new(Some(tunnel))),
            }),
            Err(error) => Err(format!("{}: {error}", crate::i18n::t("remote_desktop_tunnel_failed"))),
        }
    }

    /// The gateway the connection rides, when it rides one (Kerberos asks
    /// the domain's KDC through it).
    pub(crate) fn gateway(&self) -> Option<&GatewayReopen> {
        match self {
            Self::Direct { .. } => None,
            Self::Gateway { reopen, .. } => Some(reopen),
        }
    }

    /// One connection to the desktop, and the address the server should
    /// record for this client: the socket's own, or the unspecified
    /// address through a tunnel (the server sees no address of ours).
    pub(crate) fn open(&self) -> impl Future<Output = std::io::Result<(DesktopStream, SocketAddr)>> + Send + use<> {
        self.open_at(None)
    }

    /// [`Self::open`], or a connection to `target` by the same route: a VNC
    /// server's ClientRedirect sends the session to another host and port
    /// (on the gateway's side of the route when there is one).
    pub(crate) fn open_at(
        &self,
        target: Option<(String, u16)>,
    ) -> impl Future<Output = std::io::Result<(DesktopStream, SocketAddr)>> + Send + use<> {
        let this = self.clone();
        async move {
            match (this, target) {
                (Self::Direct { host, port }, target) => {
                    let (host, port) = target.unwrap_or((host, port));
                    let stream = tokio::net::TcpStream::connect((host.as_str(), port)).await?;
                    let local = stream.local_addr()?;
                    Ok((Box::new(stream) as DesktopStream, local))
                }
                (Self::Gateway { reopen, .. }, Some((host, port))) => {
                    let tunnel = reopen.open_to(host, port).await?;
                    Ok((Box::new(tunnel) as DesktopStream, SocketAddr::from(([0, 0, 0, 0], 0))))
                }
                (Self::Gateway { reopen, first }, None) => {
                    let first = first.lock().ok().and_then(|mut f| f.take());
                    let tunnel = match first {
                        Some(tunnel) => tunnel,
                        None => reopen.open().await?,
                    };
                    Ok((Box::new(tunnel) as DesktopStream, SocketAddr::from(([0, 0, 0, 0], 0))))
                }
            }
        }
    }
}
