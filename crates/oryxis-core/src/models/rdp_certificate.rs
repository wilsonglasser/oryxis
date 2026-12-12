//! A remote-desktop server's TLS certificate, pinned trust-on-first-use.
//!
//! An RDP server presents a certificate during the TLS handshake. When it
//! chains to the platform roots there is nothing to remember; when it does
//! not (the self-signed certificate Windows Server makes for itself, which
//! is the common case), the person decides at a prompt, and that decision
//! is kept here exactly the way an SSH host key is kept in `KnownHost`:
//! the next connect to the same endpoint passes in silence while the
//! certificate is the same one, and asks again the moment it is not.
//!
//! The identity of a certificate is the SHA-256 of its DER encoding, hex
//! lowercase (`oryxis_rdp::ServerCertificate::sha256`). The identity of
//! the ENDPOINT is (hostname, port, gateway): the same `10.0.0.5:3389`
//! reached through two different SSH gateways is two different servers,
//! and keyed without the route they would read as one pin, turning a
//! perfectly stable server into a "certificate changed" prompt. A
//! Remote Desktop Gateway is a route the same way (`rd_gateway`); the
//! gateway's OWN certificate is pinned as a direct endpoint of its own
//! (its host and HTTPS port), since that is what it is.

use serde::{Deserialize, Deserializer, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RdpCertificate {
    pub id: Uuid,
    pub hostname: String,
    pub port: u16,
    /// The saved SSH host the desktop is reached through
    /// (`Connection.rd_gateway_id`). `None` = dialled directly.
    #[serde(default)]
    pub gateway_id: Option<Uuid>,
    /// The Remote Desktop Gateway the desktop is reached through
    /// (`RemoteDesktopOptions::rd_gateway`, as `rd_gateway_key` writes
    /// it). `None` = no RD Gateway; a blank one read from a peer or a
    /// file is `None` too ([`rd_gateway_route`]), so it can never stand
    /// beside the direct pin as a second one.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "deserialize_rd_gateway")]
    pub rd_gateway: Option<String>,
    /// SHA-256 of the certificate's DER encoding, hex lowercase.
    pub sha256: String,
    pub first_seen: chrono::DateTime<chrono::Utc>,
    pub last_seen: chrono::DateTime<chrono::Utc>,
    pub updated_at: chrono::DateTime<chrono::Utc>,
}

impl RdpCertificate {
    pub fn new(hostname: &str, port: u16, gateway_id: Option<Uuid>, sha256: &str) -> Self {
        let now = chrono::Utc::now();
        Self {
            id: Uuid::new_v4(),
            hostname: hostname.into(),
            port,
            gateway_id,
            rd_gateway: None,
            sha256: sha256.into(),
            first_seen: now,
            last_seen: now,
            updated_at: now,
        }
    }

    /// The same pin, for a desktop behind the Remote Desktop Gateway
    /// `rd_gateway` (already in its key form, [`rd_gateway_key`]).
    pub fn via_rd_gateway(mut self, rd_gateway: Option<String>) -> Self {
        self.rd_gateway = rd_gateway;
        self
    }

    /// Whether `other` pins the same endpoint: same host, same port,
    /// reached by the same route. The one definition the store, the sync
    /// apply rule and the portable import all match on.
    pub fn same_endpoint(&self, other: &RdpCertificate) -> bool {
        self.pins(&other.hostname, other.port, other.gateway_id, other.rd_gateway.as_deref())
    }

    /// Whether this pins the endpoint (hostname, port) reached by that
    /// route: what a dial and its certificate question look up.
    pub fn pins(&self, hostname: &str, port: u16, gateway_id: Option<Uuid>, rd_gateway: Option<&str>) -> bool {
        self.hostname == hostname
            && self.port == port
            && self.gateway_id == gateway_id
            && self.rd_gateway.as_deref() == rd_gateway
    }
}

/// A pin's RD Gateway route as it is matched and stored: a blank one is
/// no RD Gateway. The one rule the deserializer, the store and its reads
/// share, so an empty string can never name a route of its own.
pub fn rd_gateway_route(rd_gateway: Option<&str>) -> Option<&str> {
    rd_gateway.filter(|g| !g.trim().is_empty())
}

fn deserialize_rd_gateway<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let read = Option::<String>::deserialize(deserializer)?;
    Ok(rd_gateway_route(read.as_deref()).map(str::to_owned))
}

/// An RD Gateway endpoint as a pin's route names it: trimmed, lower case,
/// the default HTTPS port spelled out, so `GW.corp` and `gw.corp:443` are
/// one route. `None` for an empty one.
pub fn rd_gateway_key(endpoint: &str) -> Option<String> {
    let endpoint = endpoint.trim().to_ascii_lowercase();
    if endpoint.is_empty() {
        return None;
    }
    let has_port = match endpoint.rsplit_once(':') {
        // `[v6]:port` or `host:port`; a bare IPv6 literal is bracketed.
        Some((head, port)) => !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) && (!head.contains(':') || head.ends_with(']')),
        None => false,
    };
    Some(if has_port { endpoint } else { format!("{endpoint}:443") })
}

/// The host and port of an RD Gateway key ([`rd_gateway_key`]): where the
/// gateway's OWN certificate is pinned.
pub fn rd_gateway_host_port(key: &str) -> Option<(String, u16)> {
    let (host, port) = key.rsplit_once(':')?;
    let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    Some((host.to_owned(), port.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_route_is_part_of_the_endpoint() {
        let gw = Uuid::new_v4();
        let direct = RdpCertificate::new("10.0.0.5", 3389, None, "aa");
        let via = RdpCertificate::new("10.0.0.5", 3389, Some(gw), "aa");
        let via_again = RdpCertificate::new("10.0.0.5", 3389, Some(gw), "bb");
        let other_gw = RdpCertificate::new("10.0.0.5", 3389, Some(Uuid::new_v4()), "aa");
        assert!(!direct.same_endpoint(&via));
        assert!(via.same_endpoint(&via_again));
        assert!(!via.same_endpoint(&other_gw));
        assert!(!direct.same_endpoint(&RdpCertificate::new("10.0.0.5", 3390, None, "aa")));
    }

    #[test]
    fn an_rd_gateway_is_a_route_too() {
        let direct = RdpCertificate::new("desk.corp", 3389, None, "aa");
        let via = RdpCertificate::new("desk.corp", 3389, None, "aa").via_rd_gateway(rd_gateway_key("GW.corp"));
        let via_port = RdpCertificate::new("desk.corp", 3389, None, "bb").via_rd_gateway(rd_gateway_key("gw.corp:443"));
        let other = RdpCertificate::new("desk.corp", 3389, None, "aa").via_rd_gateway(rd_gateway_key("gw2.corp"));
        assert!(!direct.same_endpoint(&via));
        assert!(via.same_endpoint(&via_port));
        assert!(!via.same_endpoint(&other));
        assert_eq!(rd_gateway_key("  "), None);
        assert_eq!(rd_gateway_key("gw.corp:8443").as_deref(), Some("gw.corp:8443"));
        assert_eq!(rd_gateway_key("[fd00::1]").as_deref(), Some("[fd00::1]:443"));
        assert_eq!(rd_gateway_key("[fd00::1]:444").as_deref(), Some("[fd00::1]:444"));
        assert_eq!(rd_gateway_host_port("gw.corp:443"), Some(("gw.corp".to_owned(), 443)));
        assert_eq!(rd_gateway_host_port("[fd00::1]:444"), Some(("fd00::1".to_owned(), 444)));
    }

    #[test]
    fn a_payload_without_a_gateway_reads_as_direct() {
        let json = r#"{"id":"6f1c1c3e-1111-4222-8333-444455556666","hostname":"h","port":3389,
            "sha256":"ab","first_seen":"2026-12-01T00:00:00Z","last_seen":"2026-12-01T00:00:00Z",
            "updated_at":"2026-12-01T00:00:00Z"}"#;
        let cert: RdpCertificate = serde_json::from_str(json).unwrap();
        assert_eq!(cert.gateway_id, None);
        assert_eq!(cert.rd_gateway, None);
    }
}
