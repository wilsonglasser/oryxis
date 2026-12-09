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
//! perfectly stable server into a "certificate changed" prompt.

use serde::{Deserialize, Serialize};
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
            sha256: sha256.into(),
            first_seen: now,
            last_seen: now,
            updated_at: now,
        }
    }

    /// Whether `other` pins the same endpoint: same host, same port,
    /// reached by the same route. The one definition the store, the sync
    /// apply rule and the portable import all match on.
    pub fn same_endpoint(&self, other: &RdpCertificate) -> bool {
        self.hostname == other.hostname
            && self.port == other.port
            && self.gateway_id == other.gateway_id
    }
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
    fn a_payload_without_a_gateway_reads_as_direct() {
        let json = r#"{"id":"6f1c1c3e-1111-4222-8333-444455556666","hostname":"h","port":3389,
            "sha256":"ab","first_seen":"2026-12-01T00:00:00Z","last_seen":"2026-12-01T00:00:00Z",
            "updated_at":"2026-12-01T00:00:00Z"}"#;
        let cert: RdpCertificate = serde_json::from_str(json).unwrap();
        assert_eq!(cert.gateway_id, None);
    }
}
