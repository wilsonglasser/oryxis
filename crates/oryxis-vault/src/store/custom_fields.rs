use super::*;

use oryxis_core::models::{CustomField, CustomFieldKind, CustomFieldValue};

/// A secret's row key: one per host and field.
fn secret_row(conn_id: &Uuid, field_id: &Uuid) -> String {
    format!("{conn_id}/{field_id}")
}

impl VaultStore {
    // -----------------------------------------------------------------------
    // Custom host fields: definitions
    // -----------------------------------------------------------------------

    pub fn save_custom_field(&self, field: &CustomField) -> Result<(), VaultError> {
        self.db.execute(
            "INSERT OR REPLACE INTO custom_fields
             (id, name, kind, options, created_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6)",
            params![
                field.id.to_string(),
                field.name,
                field.kind.code(),
                serde_json::to_string(&field.options).unwrap_or_else(|_| "[]".into()),
                field.created_at.to_rfc3339(),
                field.updated_at.to_rfc3339(),
            ],
        )?;
        self.clear_tombstone("custom_field", &field.id)?;
        Ok(())
    }

    /// Every definition, oldest first: the order they were made in is the
    /// order a host shows them, and it is the same on every device.
    pub fn list_custom_fields(&self) -> Result<Vec<CustomField>, VaultError> {
        let mut stmt = self.db.prepare(
            "SELECT id, name, kind, options, created_at, updated_at
             FROM custom_fields ORDER BY created_at, name, id",
        )?;
        let stamp = |s: String| {
            DateTime::parse_from_rfc3339(&s)
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|_| Utc::now())
        };
        let fields = stmt
            .query_map([], |row| {
                Ok(CustomField {
                    id: Uuid::parse_str(&row.get::<_, String>(0)?).unwrap_or_default(),
                    name: row.get(1)?,
                    kind: CustomFieldKind::from(row.get::<_, String>(2)?),
                    options: serde_json::from_str(&row.get::<_, String>(3)?).unwrap_or_default(),
                    created_at: stamp(row.get(4)?),
                    updated_at: stamp(row.get(5)?),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(fields)
    }

    /// A definition ready to save: its shared id, or a random one when
    /// that id is taken (a field since renamed) or was deleted, whose
    /// values a peer may still hold.
    pub fn new_custom_field(
        &self,
        name: &str,
        kind: CustomFieldKind,
    ) -> Result<CustomField, VaultError> {
        let mut field = CustomField::new(name.trim(), kind);
        let taken = self.list_custom_fields()?.iter().any(|f| f.id == field.id)
            || self.deleted_custom_fields()?.contains(&field.id);
        if taken {
            field.id = Uuid::new_v4();
        }
        Ok(field)
    }

    /// Delete a field and its value on every host.
    ///
    /// The hosts' `updated_at` stays: every device clears its own values
    /// when the deletion reaches it, and marking the hosts as edited here
    /// would make this copy win over edits made elsewhere meanwhile.
    pub fn delete_custom_field(&self, id: &Uuid) -> Result<(), VaultError> {
        let holders: Vec<(String, String)> = {
            let mut stmt = self.db.prepare(
                "SELECT id, custom_fields FROM connections WHERE custom_fields IS NOT NULL",
            )?;
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        for (conn, json) in holders {
            let mut values: Vec<CustomFieldValue> = serde_json::from_str(&json).unwrap_or_default();
            let before = values.len();
            values.retain(|v| v.field_id != *id);
            if values.len() == before {
                continue;
            }
            let json = (!values.is_empty())
                .then(|| serde_json::to_string(&values).unwrap_or_default());
            self.db.execute(
                "UPDATE connections SET custom_fields = ?1 WHERE id = ?2",
                params![json, conn],
            )?;
        }
        self.db.execute(
            "DELETE FROM custom_field_secrets WHERE field_id = ?1",
            params![id.to_string()],
        )?;
        self.db.execute(
            "DELETE FROM custom_fields WHERE id = ?1",
            params![id.to_string()],
        )?;
        self.record_tombstone("custom_field", id)?;
        Ok(())
    }

    fn deleted_custom_fields(&self) -> Result<Vec<Uuid>, VaultError> {
        let mut stmt = self.db.prepare(
            "SELECT entity_id FROM sync_metadata
             WHERE entity_type = 'custom_field' AND is_deleted = 1",
        )?;
        let ids = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .filter_map(|r| r.ok())
            .filter_map(|s| Uuid::parse_str(&s).ok())
            .collect();
        Ok(ids)
    }

    // -----------------------------------------------------------------------
    // Custom host fields: values
    // -----------------------------------------------------------------------

    /// `values` without those of a field deleted on this device.
    pub(super) fn live_field_values(
        &self,
        values: &[CustomFieldValue],
    ) -> Result<Vec<CustomFieldValue>, VaultError> {
        if values.is_empty() {
            return Ok(Vec::new());
        }
        let deleted = self.deleted_custom_fields()?;
        Ok(values.iter().filter(|v| !deleted.contains(&v.field_id)).cloned().collect())
    }

    /// Drop the host's secrets whose field is not among `kept`: a field
    /// taken off the host leaves nothing behind.
    pub(super) fn drop_unlisted_field_secrets(
        &self,
        conn_id: &Uuid,
        kept: &[CustomFieldValue],
    ) -> Result<(), VaultError> {
        for field_id in self.host_secret_fields(conn_id)? {
            if !kept.iter().any(|v| v.field_id == field_id) {
                self.set_custom_field_secret(conn_id, &field_id, None)?;
            }
        }
        Ok(())
    }

    /// The fields whose secret this host has filled in.
    pub fn host_secret_fields(&self, conn_id: &Uuid) -> Result<Vec<Uuid>, VaultError> {
        let mut stmt = self
            .db
            .prepare("SELECT field_id FROM custom_field_secrets WHERE connection_id = ?1")?;
        let ids = stmt
            .query_map(params![conn_id.to_string()], |row| row.get::<_, String>(0))?
            .filter_map(|r| r.ok())
            .filter_map(|s| Uuid::parse_str(&s).ok())
            .collect();
        Ok(ids)
    }

    /// Set a secret field's value on a host. `None` or an empty string
    /// clears it.
    pub fn set_custom_field_secret(
        &self,
        conn_id: &Uuid,
        field_id: &Uuid,
        value: Option<&str>,
    ) -> Result<(), VaultError> {
        match value.filter(|v| !v.is_empty()) {
            Some(v) => {
                self.db.execute(
                    "INSERT OR REPLACE INTO custom_field_secrets
                     (id, connection_id, field_id, value) VALUES (?1,?2,?3,?4)",
                    params![
                        secret_row(conn_id, field_id),
                        conn_id.to_string(),
                        field_id.to_string(),
                        self.encrypt_field(v)?,
                    ],
                )?;
            }
            None => {
                self.db.execute(
                    "DELETE FROM custom_field_secrets WHERE id = ?1",
                    params![secret_row(conn_id, field_id)],
                )?;
            }
        }
        Ok(())
    }

    pub fn get_custom_field_secret(
        &self,
        conn_id: &Uuid,
        field_id: &Uuid,
    ) -> Result<Option<String>, VaultError> {
        self.require_unlocked()?;
        let sealed: Option<Vec<u8>> = self
            .db
            .query_row(
                "SELECT value FROM custom_field_secrets WHERE id = ?1",
                params![secret_row(conn_id, field_id)],
                |row| row.get(0),
            )
            .ok();
        sealed.map(|s| self.decrypt_field(&s)).transpose()
    }

    /// Every secret field value of a host, decrypted: what sync, export
    /// and a duplicated host carry.
    pub fn host_field_secrets(&self, conn_id: &Uuid) -> Result<Vec<CustomFieldValue>, VaultError> {
        let mut secrets = Vec::new();
        for field_id in self.host_secret_fields(conn_id)? {
            if let Some(value) = self.get_custom_field_secret(conn_id, &field_id)? {
                secrets.push(CustomFieldValue { field_id, value });
            }
        }
        Ok(secrets)
    }

    /// Replace every secret field value of a host. One the host does not
    /// list is left out, so a deleted field cannot come back this way.
    pub fn replace_host_field_secrets(
        &self,
        conn_id: &Uuid,
        secrets: &[CustomFieldValue],
    ) -> Result<(), VaultError> {
        let listed: Option<String> = self
            .db
            .query_row(
                "SELECT custom_fields FROM connections WHERE id = ?1",
                params![conn_id.to_string()],
                |row| row.get(0),
            )
            .map_err(|_| VaultError::NotFound(format!("Connection {conn_id}")))?;
        let listed: Vec<CustomFieldValue> =
            listed.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        self.db.execute(
            "DELETE FROM custom_field_secrets WHERE connection_id = ?1",
            params![conn_id.to_string()],
        )?;
        for s in secrets {
            if listed.iter().any(|v| v.field_id == s.field_id) {
                self.set_custom_field_secret(conn_id, &s.field_id, Some(&s.value))?;
            }
        }
        Ok(())
    }
}
