//! Kerberos for the login (NLA through SPNEGO): the KDC requests sspi
//! makes while CredSSP runs, carried to the KDC.
//!
//! - TCP: straight from this machine, or through the caller's tunnel when
//!   the desktop is reached through an SSH gateway (the KDC usually sits
//!   on the same private network as the desktop).
//! - UDP: straight from this machine only (an SSH channel carries no
//!   datagrams).
//! - HTTPS: a KDC proxy ([MS-KKDCP]), the usual way to Kerberos from
//!   outside the company network.
//!
//! Without a Kerberos configuration the session logs in with NTLM, as
//! before (`RdpConfig::kerberos`).

use std::sync::Arc;

use ironrdp_connector::sspi::generator::NetworkRequest;
use ironrdp_connector::sspi::network_client::NetworkProtocol;
use ironrdp_connector::{ConnectorResult, custom_err, general_err};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::RdpStream;

/// Opens a TCP stream to `(host, port)` the way the desktop is reached
/// (an SSH channel through the gateway).
pub type TunnelOpener = Arc<
    dyn Fn(String, u16) -> std::pin::Pin<Box<dyn std::future::Future<Output = std::io::Result<Box<dyn RdpStream>>> + Send>>
        + Send
        + Sync,
>;

/// How the login finds its KDC.
#[derive(Clone)]
pub enum Kerberos {
    /// From the user's realm (`user@corp.example.com`, or a domain that
    /// is a DNS name) through the DNS SRV record; with no realm or no
    /// record the login is NTLM, as without Kerberos.
    FindKdc,
    /// This KDC: `tcp://kdc.corp.example:88`, `udp://…`, or a KDC proxy
    /// `https://gateway.corp.example/KdcProxy`.
    Kdc(String),
}

impl std::fmt::Debug for Kerberos {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::FindKdc => f.write_str("FindKdc"),
            Self::Kdc(url) => f.debug_tuple("Kdc").field(url).finish(),
        }
    }
}

/// The Kerberos realm of a login: the part after `@` of `user@realm`,
/// else a domain that is a DNS name (`corp.example.com`). A NetBIOS
/// domain (`CORP`) names no realm DNS can find.
pub(crate) fn realm_of(username: &str, domain: Option<&str>) -> Option<String> {
    let realm = match username.rsplit_once('@') {
        Some((_, realm)) => realm,
        None => domain?,
    };
    let realm = realm.trim().trim_end_matches('.');
    (realm.contains('.') && !realm.starts_with('.')).then(|| realm.to_ascii_lowercase())
}

/// How long the KDC's SRV lookup may take (CHOSEN).
const SRV_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// The realm's KDC from DNS (`_kerberos._tcp.<realm>`, RFC 4120 § 7.2.3):
/// the record of lowest priority, then highest weight. TCP only, so the
/// same answer serves a KDC reached through an SSH gateway. The lookup
/// runs HERE (the system's resolver); a KDC whose name only the private
/// network resolves is reached through the tunnel by that name.
pub(crate) async fn find_kdc(realm: &str) -> Option<String> {
    let resolver = match hickory_resolver::TokioResolver::builder_tokio().and_then(|b| b.build()) {
        Ok(resolver) => resolver,
        Err(error) => {
            tracing::warn!("rdp: no DNS resolver for the KDC lookup: {error}");
            return None;
        }
    };
    let name = format!("_kerberos._tcp.{realm}.");
    let lookup = resolver.lookup(name.as_str(), hickory_resolver::proto::rr::RecordType::SRV);
    let records = match tokio::time::timeout(SRV_TIMEOUT, lookup).await {
        Ok(Ok(records)) => records,
        Ok(Err(error)) => {
            tracing::info!("rdp: no KDC in DNS for {realm}: {error}");
            return None;
        }
        Err(_) => {
            tracing::info!("rdp: the KDC lookup for {realm} took too long");
            return None;
        }
    };
    let best = records
        .answers()
        .iter()
        .filter_map(|record| match &record.data {
            hickory_resolver::proto::rr::RData::SRV(srv) => Some(srv),
            _ => None,
        })
        .min_by_key(|srv| (srv.priority, std::cmp::Reverse(srv.weight)))?;
    let host = best.target.to_utf8();
    let host = host.trim_end_matches('.');
    // A target of "." says the realm has no KDC there (RFC 2782).
    (!host.is_empty()).then(|| format!("tcp://{host}:{}", best.port))
}

/// The largest KDC reply taken (CHOSEN: Windows caps a Kerberos token at
/// 48 000 bytes by default, 64 KB at most; a reply past 1 MiB is not a
/// KDC's).
const MAX_REPLY: usize = 1024 * 1024;

/// How long one KDC exchange may take (CHOSEN; the connection's own
/// attempt timeout bounds the whole login above it).
const KDC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// The network side of the login: Kerberos requests to the KDC.
pub(crate) struct KdcClient {
    tunnel: Option<TunnelOpener>,
    http: Option<reqwest::Client>,
}

impl KdcClient {
    pub(crate) fn new(tunnel: Option<TunnelOpener>) -> Self {
        Self { tunnel, http: None }
    }

    async fn tcp(&self, host: &str, port: u16, data: &[u8]) -> Result<Vec<u8>, String> {
        let mut stream: Box<dyn RdpStream> = match &self.tunnel {
            Some(open) => open(host.to_owned(), port).await.map_err(|e| e.to_string())?,
            None => Box::new(tokio::net::TcpStream::connect((host, port)).await.map_err(|e| e.to_string())?),
        };
        // sspi hands the request already framed (a 4-byte big-endian
        // length first) and takes the reply framed the same way.
        stream.write_all(data).await.map_err(|e| e.to_string())?;
        let len = stream.read_u32().await.map_err(|e| e.to_string())?;
        let len = usize::try_from(len).map_err(|_| "reply length out of range".to_owned())?;
        if len > MAX_REPLY {
            return Err(format!("a {len}-byte reply is not a KDC's"));
        }
        let mut reply = Vec::with_capacity(len + 4);
        reply.extend_from_slice(&u32::try_from(len).unwrap_or(u32::MAX).to_be_bytes());
        reply.resize(len + 4, 0);
        stream.read_exact(&mut reply[4..]).await.map_err(|e| e.to_string())?;
        Ok(reply)
    }

    async fn udp(&self, host: &str, port: u16, data: &[u8]) -> Result<Vec<u8>, String> {
        if self.tunnel.is_some() {
            return Err("a KDC over UDP cannot be reached through an SSH gateway; name it as tcp://".to_owned());
        }
        let socket = tokio::net::UdpSocket::bind(("0.0.0.0", 0)).await.map_err(|e| e.to_string())?;
        socket.connect((host, port)).await.map_err(|e| e.to_string())?;
        socket.send(data).await.map_err(|e| e.to_string())?;
        let mut buf = vec![0u8; 0xFFFF];
        let n = socket.recv(&mut buf).await.map_err(|e| e.to_string())?;
        let mut reply = Vec::with_capacity(n + 4);
        reply.extend_from_slice(&u32::try_from(n).unwrap_or(u32::MAX).to_be_bytes());
        reply.extend_from_slice(&buf[..n]);
        Ok(reply)
    }

    async fn https(&mut self, url: &url::Url, data: &[u8]) -> Result<Vec<u8>, String> {
        if url.scheme() != "https" {
            return Err("a KDC proxy is reached over HTTPS only".to_owned());
        }
        let client = match &self.http {
            Some(client) => client.clone(),
            None => {
                let client = reqwest::Client::builder()
                    .https_only(true)
                    .connect_timeout(KDC_TIMEOUT)
                    .build()
                    .map_err(|e| e.to_string())?;
                self.http = Some(client.clone());
                client
            }
        };
        let response = client
            .post(url.clone())
            .header("Content-Type", "application/kerberos")
            .body(data.to_vec())
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .map_err(|e| e.to_string())?;
        let body = response.bytes().await.map_err(|e| e.to_string())?;
        if body.len() > MAX_REPLY {
            return Err(format!("a {}-byte reply is not a KDC proxy's", body.len()));
        }
        Ok(body.to_vec())
    }
}

impl ironrdp_tokio::NetworkClient for KdcClient {
    async fn send(&mut self, request: &NetworkRequest) -> ConnectorResult<Vec<u8>> {
        let url = &request.url;
        let host = url.host_str().ok_or_else(|| general_err!("the KDC address names no host"))?.to_owned();
        let port = url.port().unwrap_or(88);
        let exchange = async {
            match request.protocol {
                NetworkProtocol::Tcp => self.tcp(&host, port, &request.data).await,
                NetworkProtocol::Udp => self.udp(&host, port, &request.data).await,
                NetworkProtocol::Http | NetworkProtocol::Https => self.https(url, &request.data).await,
            }
        };
        match tokio::time::timeout(KDC_TIMEOUT, exchange).await {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(reason)) => Err(custom_err!("KDC", std::io::Error::other(format!("{host}:{port}: {reason}")))),
            Err(_) => Err(custom_err!("KDC", std::io::Error::other(format!("{host}:{port}: no answer")))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironrdp_tokio::NetworkClient as _;

    /// A KDC that answers any framed request with a framed reply.
    async fn fake_kdc(reply: Vec<u8>) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let len = socket.read_u32().await.unwrap();
            let mut request = vec![0; len as usize];
            socket.read_exact(&mut request).await.unwrap();
            socket.write_u32(reply.len() as u32).await.unwrap();
            socket.write_all(&reply).await.unwrap();
        });
        port
    }

    fn request(protocol: NetworkProtocol, url: &str) -> NetworkRequest {
        NetworkRequest { protocol, url: url::Url::parse(url).unwrap(), data: vec![0, 0, 0, 3, 1, 2, 3] }
    }

    #[test]
    fn the_realm_comes_from_the_login() {
        assert_eq!(realm_of("ana@Corp.Example.com", None).as_deref(), Some("corp.example.com"));
        assert_eq!(realm_of("ana", Some("corp.example.com")).as_deref(), Some("corp.example.com"));
        // The `@` part wins over the domain field.
        assert_eq!(realm_of("ana@corp.example.com", Some("OTHER")).as_deref(), Some("corp.example.com"));
        // A NetBIOS domain names no realm DNS can find.
        assert_eq!(realm_of("ana", Some("CORP")), None);
        assert_eq!(realm_of("ana", None), None);
    }

    #[tokio::test]
    async fn a_tcp_kdc_reply_comes_back_framed() {
        let port = fake_kdc(b"ticket".to_vec()).await;
        let mut client = KdcClient::new(None);
        let reply = client.send(&request(NetworkProtocol::Tcp, &format!("tcp://127.0.0.1:{port}"))).await.unwrap();
        assert_eq!(reply, [&[0, 0, 0, 6][..], b"ticket"].concat());
    }

    #[tokio::test]
    async fn through_a_tunnel_the_kdc_is_reached_by_the_opener() {
        let port = fake_kdc(b"via".to_vec()).await;
        let asked = Arc::new(std::sync::Mutex::new(None));
        let seen = Arc::clone(&asked);
        let opener: TunnelOpener = Arc::new(move |host: String, wanted: u16| {
            *seen.lock().unwrap() = Some((host, wanted));
            Box::pin(async move {
                let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
                Ok(Box::new(stream) as Box<dyn RdpStream>)
            })
        });
        let mut client = KdcClient::new(Some(opener));
        let reply = client.send(&request(NetworkProtocol::Tcp, "tcp://kdc.corp.example:88")).await.unwrap();
        assert_eq!(&reply[4..], b"via");
        assert_eq!(*asked.lock().unwrap(), Some(("kdc.corp.example".to_owned(), 88)));
        // No datagrams through SSH.
        let refused = client.send(&request(NetworkProtocol::Udp, "udp://kdc.corp.example:88")).await;
        assert!(refused.is_err());
    }

    #[tokio::test]
    async fn a_kdc_proxy_is_https_only() {
        let mut client = KdcClient::new(None);
        assert!(client.send(&request(NetworkProtocol::Http, "http://kdc.example/KdcProxy")).await.is_err());
    }
}
