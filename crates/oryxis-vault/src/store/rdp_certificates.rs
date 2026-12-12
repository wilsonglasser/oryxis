use super::*;

use oryxis_core::models::rdp_certificate::{RdpCertificate, rd_gateway_route};

/// An RFC 3339 column, or now when it is missing or unreadable.
fn stamp(value: Option<String>) -> DateTime<Utc> {
    value
        .and_then(|s| DateTime::parse_from_rfc3339(&s).ok())
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(Utc::now)
}

impl VaultStore {
    // -----------------------------------------------------------------------
    // RDP certificate pins CRUD
    // -----------------------------------------------------------------------

    /// Pin `cert` for its endpoint (hostname, port, gateway, RD Gateway).
    ///
    /// One row per endpoint: accepting a changed certificate must replace
    /// the stale pin, not pile a second one beside it (which would keep
    /// re-triggering the "changed" prompt depending on row order). The
    /// table carries no UNIQUE over the endpoint because SQLite treats
    /// NULLs as distinct and a direct dial has a NULL gateway, so the rule
    /// lives here, matched with `IS` (NULL equals NULL). The stale ids get
    /// proper tombstones so sync peers drop them too.
    pub fn save_rdp_certificate(&self, cert: &RdpCertificate) -> Result<(), VaultError> {
        let gateway = cert.gateway_id.map(|g| g.to_string());
        // A blank RD Gateway is no RD Gateway: stored as NULL, so it is
        // the same endpoint as the direct pin, never a row beside it (and
        // a blank row an earlier build let in is swept as that pin's).
        let rd_gateway = rd_gateway_route(cert.rd_gateway.as_deref());
        let stale: Vec<String> = {
            let mut stmt = self.db.prepare(
                "SELECT id FROM rdp_certificates
                 WHERE hostname = ?1 AND port = ?2 AND gateway_id IS ?3
                   AND NULLIF(trim(rd_gateway), '') IS ?4 AND id <> ?5",
            )?;
            let rows = stmt.query_map(
                params![cert.hostname, cert.port, gateway, rd_gateway, cert.id.to_string()],
                |row| row.get::<_, String>(0),
            )?;
            rows.collect::<Result<Vec<_>, _>>()?
        };
        for id in stale {
            if let Ok(uuid) = Uuid::parse_str(&id) {
                self.delete_rdp_certificate(&uuid)?;
            }
        }
        self.db.execute(
            "INSERT OR REPLACE INTO rdp_certificates
             (id, hostname, port, gateway_id, rd_gateway, sha256, first_seen, last_seen, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                cert.id.to_string(), cert.hostname, cert.port, gateway, rd_gateway, cert.sha256,
                cert.first_seen.to_rfc3339(), cert.last_seen.to_rfc3339(),
                cert.updated_at.to_rfc3339(),
            ],
        )?;
        self.clear_tombstone("rdp_certificate", &cert.id)?;
        Ok(())
    }

    /// Every pinned certificate. A row whose gateway column does not read
    /// as an id is left out (and logged): read as "direct" it would lend
    /// its certificate to a different route, and a pin that is missing
    /// only means the next connect asks.
    pub fn list_rdp_certificates(&self) -> Result<Vec<RdpCertificate>, VaultError> {
        let mut stmt = self.db.prepare(
            "SELECT id, hostname, port, gateway_id, sha256, first_seen, last_seen, updated_at, rd_gateway
             FROM rdp_certificates ORDER BY hostname, port",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, u16>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, Option<String>>(8)?,
            ))
        })?;
        let mut certs = Vec::new();
        for row in rows {
            let (id, hostname, port, gateway, sha256, first_seen, last_seen, updated_at, rd_gateway) = row?;
            let gateway_id = match gateway {
                None => None,
                Some(g) => match Uuid::parse_str(&g) {
                    Ok(uuid) => Some(uuid),
                    Err(_) => {
                        tracing::warn!(
                            "rdp certificate {id} for {hostname}:{port} names an unreadable gateway; skipped"
                        );
                        continue;
                    }
                },
            };
            certs.push(RdpCertificate {
                id: Uuid::parse_str(&id).unwrap_or_default(),
                hostname,
                port,
                gateway_id,
                rd_gateway: rd_gateway_route(rd_gateway.as_deref()).map(str::to_owned),
                sha256,
                first_seen: stamp(first_seen),
                last_seen: stamp(last_seen),
                updated_at: stamp(updated_at),
            });
        }
        Ok(certs)
    }

    pub fn delete_rdp_certificate(&self, id: &Uuid) -> Result<(), VaultError> {
        self.db.execute("DELETE FROM rdp_certificates WHERE id = ?1", params![id.to_string()])?;
        self.record_tombstone("rdp_certificate", id)?;
        Ok(())
    }
}
