use super::*;
use oryxis_core::models::{CustomField, CustomFieldKind, CustomFieldValue};

fn value(field: &CustomField, value: &str) -> CustomFieldValue {
    CustomFieldValue { field_id: field.id, value: value.into() }
}

/// A host with a plain field and a filled-in secret one.
fn host_with_fields(vault: &VaultStore) -> (Connection, CustomField, CustomField) {
    let mut dc = vault.new_custom_field("Datacenter", CustomFieldKind::List).unwrap();
    dc.options = vec!["GRU2".into(), "SP4".into()];
    let pin = vault.new_custom_field("Panel PIN", CustomFieldKind::Secret).unwrap();
    vault.save_custom_field(&dc).unwrap();
    vault.save_custom_field(&pin).unwrap();
    let mut conn = Connection::new("db", "10.0.0.7");
    conn.custom_fields = vec![value(&dc, "GRU2"), value(&pin, "")];
    vault.save_connection(&conn, None).unwrap();
    vault.set_custom_field_secret(&conn.id, &pin.id, Some("s3cret-pin")).unwrap();
    (conn, dc, pin)
}

#[test]
fn definitions_and_values_round_trip() {
    let vault = unlocked_vault();
    let (conn, dc, pin) = host_with_fields(&vault);
    let fields = vault.list_custom_fields().unwrap();
    assert_eq!(fields.len(), 2);
    let stored = fields.iter().find(|f| f.id == dc.id).unwrap();
    assert_eq!((stored.name.as_str(), &stored.kind, &stored.options), ("Datacenter", &dc.kind, &dc.options));
    assert_eq!(vault.list_connections().unwrap()[0].custom_fields, conn.custom_fields);
    assert_eq!(
        vault.get_custom_field_secret(&conn.id, &pin.id).unwrap().as_deref(),
        Some("s3cret-pin")
    );
    // A host that has no fields reads as having none, not as an error.
    vault.save_connection(&Connection::new("bare", "h"), None).unwrap();
    assert!(vault.list_connections().unwrap().iter().any(|c| c.custom_fields.is_empty()));
}

/// The secret is in its encrypted table and in no readable column.
#[test]
fn a_secret_field_is_never_stored_in_the_clear() {
    let vault = unlocked_vault();
    let (conn, _, pin) = host_with_fields(&vault);
    let listed: String = vault
        .db
        .query_row("SELECT custom_fields FROM connections WHERE id = ?1", params![conn.id.to_string()], |r| r.get(0))
        .unwrap();
    assert!(!listed.contains("s3cret-pin"));
    let sealed: Vec<u8> = vault
        .db
        .query_row("SELECT value FROM custom_field_secrets WHERE field_id = ?1", params![pin.id.to_string()], |r| r.get(0))
        .unwrap();
    assert!(!sealed.windows(6).any(|w| w == b"s3cret"));
}

#[test]
fn a_secret_field_survives_a_resave_and_leaves_with_its_field_or_host() {
    let vault = unlocked_vault();
    let (mut conn, dc, pin) = host_with_fields(&vault);
    conn.label = "renamed".into();
    vault.save_connection(&conn, None).unwrap();
    assert_eq!(vault.host_field_secrets(&conn.id).unwrap().len(), 1);

    // Taken off the host: nothing stays behind.
    conn.custom_fields = vec![value(&dc, "SP4")];
    vault.save_connection(&conn, None).unwrap();
    assert!(vault.host_field_secrets(&conn.id).unwrap().is_empty());

    conn.custom_fields.push(value(&pin, ""));
    vault.save_connection(&conn, None).unwrap();
    vault.set_custom_field_secret(&conn.id, &pin.id, Some("again")).unwrap();
    vault.delete_connection(&conn.id).unwrap();
    let left: i64 = vault.db.query_row("SELECT COUNT(*) FROM custom_field_secrets", [], |r| r.get(0)).unwrap();
    assert_eq!(left, 0);
}

/// Deleting a field clears it from the hosts without marking them as
/// edited, and a host arriving late cannot bring the value back.
#[test]
fn deleting_a_field_clears_it_everywhere() {
    let vault = unlocked_vault();
    let (conn, dc, pin) = host_with_fields(&vault);
    vault.delete_custom_field(&dc.id).unwrap();
    vault.delete_custom_field(&pin.id).unwrap();
    let stored = &vault.list_connections().unwrap()[0];
    assert!(stored.custom_fields.is_empty());
    assert_eq!(stored.updated_at.timestamp_millis(), conn.updated_at.timestamp_millis());
    assert!(vault.host_field_secrets(&conn.id).unwrap().is_empty());
    assert!(vault.list_tombstones().unwrap().iter().any(|t| t.entity_type == "custom_field" && t.entity_id == dc.id));

    vault.save_connection(&conn, None).unwrap();
    assert!(vault.list_connections().unwrap()[0].custom_fields.is_empty());
    vault
        .replace_host_field_secrets(&conn.id, &[value(&pin, "late")])
        .unwrap();
    assert!(vault.host_field_secrets(&conn.id).unwrap().is_empty());
}

/// The shared id is for a field nobody made yet: one taken by a renamed
/// field, or left by a deleted one, is not handed out again.
#[test]
fn a_taken_or_deleted_id_is_not_reused() {
    let vault = unlocked_vault();
    let mut first = vault.new_custom_field("Rack", CustomFieldKind::Text).unwrap();
    assert_eq!(first.id, CustomField::shared_id("rack", &CustomFieldKind::Text));
    first.name = "Row".into();
    vault.save_custom_field(&first).unwrap();
    let second = vault.new_custom_field("Rack", CustomFieldKind::Text).unwrap();
    assert_ne!(second.id, first.id);

    vault.delete_custom_field(&first.id).unwrap();
    assert_ne!(vault.new_custom_field("Rack", CustomFieldKind::Text).unwrap().id, first.id);
}

/// A new master password re-encrypts these too.
#[test]
fn a_secret_field_survives_a_password_change() {
    let mut vault = unlocked_vault();
    let (conn, _, pin) = host_with_fields(&vault);
    let password = Uuid::new_v4().to_string();
    vault.set_user_password(&password).unwrap();
    vault.lock();
    assert!(vault.get_custom_field_secret(&conn.id, &pin.id).is_err());
    vault.unlock(&password).unwrap();
    assert_eq!(
        vault.get_custom_field_secret(&conn.id, &pin.id).unwrap().as_deref(),
        Some("s3cret-pin")
    );
}

/// An export carries the fields its hosts use and the secrets, and lands
/// them even where the field had been deleted.
#[test]
fn fields_travel_with_an_exported_host() {
    use crate::portable::{export_vault, import_vault, ExportFilter, ExportOptions, ExportSelection};
    let vault = unlocked_vault();
    let (conn, dc, pin) = host_with_fields(&vault);
    let unused = vault.new_custom_field("Unused", CustomFieldKind::Text).unwrap();
    vault.save_custom_field(&unused).unwrap();
    let password = Uuid::new_v4().to_string();
    let data = export_vault(
        &vault,
        &password,
        ExportOptions {
            include_private_keys: false,
            filter: ExportFilter::Hosts(vec![conn.id]),
            selection: ExportSelection::all(),
        },
    )
    .unwrap();

    let target = unlocked_vault();
    target.save_custom_field(&dc).unwrap();
    target.delete_custom_field(&dc.id).unwrap();
    let result = import_vault(&target, &data, &password, &ExportSelection::all(), None).unwrap();
    assert_eq!(result.custom_fields_added, 2);
    let got = &target.list_connections().unwrap()[0];
    assert_eq!(got.custom_fields, conn.custom_fields);
    assert_eq!(
        target.get_custom_field_secret(&conn.id, &pin.id).unwrap().as_deref(),
        Some("s3cret-pin")
    );
}
