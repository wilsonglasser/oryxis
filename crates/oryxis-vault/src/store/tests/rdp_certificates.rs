use super::*;
use oryxis_core::models::rdp_certificate::RdpCertificate;

fn pins(vault: &VaultStore) -> Vec<RdpCertificate> {
    vault.list_rdp_certificates().unwrap()
}

fn tombstoned(vault: &VaultStore, id: Uuid) -> bool {
    vault
        .list_tombstones()
        .unwrap()
        .iter()
        .any(|t| t.entity_type == "rdp_certificate" && t.entity_id == id)
}

#[test]
fn save_and_list_rdp_certificates() {
    let vault = unlocked_vault();
    let gw = Uuid::new_v4();
    let direct = RdpCertificate::new("desk.corp", 3389, None, "aa11");
    let via = RdpCertificate::new("10.0.0.5", 3390, Some(gw), "bb22");
    vault.save_rdp_certificate(&direct).unwrap();
    vault.save_rdp_certificate(&via).unwrap();

    let listed = pins(&vault);
    assert_eq!(listed.len(), 2);
    let d = listed.iter().find(|c| c.id == direct.id).unwrap();
    assert_eq!((d.hostname.as_str(), d.port, d.gateway_id, d.sha256.as_str()), ("desk.corp", 3389, None, "aa11"));
    let v = listed.iter().find(|c| c.id == via.id).unwrap();
    assert_eq!((v.hostname.as_str(), v.port, v.gateway_id, v.sha256.as_str()), ("10.0.0.5", 3390, Some(gw), "bb22"));
    assert_eq!(v.first_seen.timestamp(), via.first_seen.timestamp());
    assert_eq!(v.updated_at.timestamp(), via.updated_at.timestamp());
}

#[test]
fn delete_rdp_certificate_leaves_a_tombstone() {
    let vault = unlocked_vault();
    let cert = RdpCertificate::new("desk.corp", 3389, None, "aa11");
    vault.save_rdp_certificate(&cert).unwrap();
    vault.delete_rdp_certificate(&cert.id).unwrap();
    assert!(pins(&vault).is_empty());
    assert!(tombstoned(&vault, cert.id));
}

/// Re-saving a deleted pin (accepted again, or back from a peer) clears
/// its tombstone, so the delete does not keep propagating.
#[test]
fn re_saving_a_pin_clears_its_tombstone() {
    let vault = unlocked_vault();
    let cert = RdpCertificate::new("desk.corp", 3389, None, "aa11");
    vault.save_rdp_certificate(&cert).unwrap();
    vault.delete_rdp_certificate(&cert.id).unwrap();
    vault.save_rdp_certificate(&cert).unwrap();
    assert_eq!(pins(&vault).len(), 1);
    assert!(!tombstoned(&vault, cert.id));
}

/// A direct dial has a NULL gateway, and SQLite's UNIQUE treats NULLs as
/// distinct, so the one-row-per-endpoint rule is the store's: accepting a
/// changed certificate replaces the stale pin and tombstones its id.
#[test]
fn one_pin_per_direct_endpoint_with_the_stale_id_tombstoned() {
    let vault = unlocked_vault();
    let old = RdpCertificate::new("desk.corp", 3389, None, "old");
    vault.save_rdp_certificate(&old).unwrap();
    let new = RdpCertificate::new("desk.corp", 3389, None, "new");
    vault.save_rdp_certificate(&new).unwrap();

    let listed = pins(&vault);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, new.id);
    assert_eq!(listed[0].sha256, "new");
    assert!(tombstoned(&vault, old.id), "the replaced pin must tombstone for sync peers");
    assert!(!tombstoned(&vault, new.id));
}

#[test]
fn one_pin_per_endpoint_behind_a_gateway_with_the_stale_id_tombstoned() {
    let vault = unlocked_vault();
    let gw = Uuid::new_v4();
    let old = RdpCertificate::new("10.0.0.5", 3389, Some(gw), "old");
    vault.save_rdp_certificate(&old).unwrap();
    let new = RdpCertificate::new("10.0.0.5", 3389, Some(gw), "new");
    vault.save_rdp_certificate(&new).unwrap();

    let listed = pins(&vault);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, new.id);
    assert!(tombstoned(&vault, old.id));
}

/// The same address behind two gateways, and dialled directly, is three
/// servers: three pins, none replacing another.
#[test]
fn the_same_address_under_two_gateways_keeps_two_pins() {
    let vault = unlocked_vault();
    let (gw_a, gw_b) = (Uuid::new_v4(), Uuid::new_v4());
    let a = RdpCertificate::new("10.0.0.5", 3389, Some(gw_a), "aaaa");
    let b = RdpCertificate::new("10.0.0.5", 3389, Some(gw_b), "bbbb");
    let direct = RdpCertificate::new("10.0.0.5", 3389, None, "cccc");
    for c in [&a, &b, &direct] {
        vault.save_rdp_certificate(c).unwrap();
    }
    let listed = pins(&vault);
    assert_eq!(listed.len(), 3);
    for c in [&a, &b, &direct] {
        let got = listed.iter().find(|p| p.id == c.id).expect("every route keeps its pin");
        assert_eq!(got.sha256, c.sha256);
        assert_eq!(got.gateway_id, c.gateway_id);
    }
    assert!(vault.list_tombstones().unwrap().is_empty());
}

/// A gateway column that does not read as an id is left out rather than
/// read as "direct", which would lend its certificate to another route.
#[test]
fn an_unreadable_gateway_is_left_out_not_read_as_direct() {
    let vault = unlocked_vault();
    let cert = RdpCertificate::new("10.0.0.5", 3389, Some(Uuid::new_v4()), "aaaa");
    vault.save_rdp_certificate(&cert).unwrap();
    vault
        .db
        .execute(
            "UPDATE rdp_certificates SET gateway_id = 'not-a-uuid' WHERE id = ?1",
            params![cert.id.to_string()],
        )
        .unwrap();
    assert!(pins(&vault).is_empty());
}

/// The sync manifest reads the table through the stamp whitelist.
#[test]
fn rdp_certificates_have_entity_stamps() {
    let vault = unlocked_vault();
    let cert = RdpCertificate::new("desk.corp", 3389, None, "aa11");
    vault.save_rdp_certificate(&cert).unwrap();
    let stamps = vault.list_entity_stamps("rdp_certificates").unwrap();
    assert_eq!(stamps.len(), 1);
    assert_eq!(stamps[0].0, cert.id);
    assert_eq!(stamps[0].1.timestamp(), cert.updated_at.timestamp());
}

/// A vault reset must not leave a pin behind.
#[test]
fn destroy_and_recreate_wipes_rdp_certificates() {
    let mut vault = unlocked_vault();
    vault
        .save_rdp_certificate(&RdpCertificate::new("desk.corp", 3389, None, "aa11"))
        .unwrap();
    vault.destroy_and_recreate().unwrap();
    let rows: i64 = vault
        .db
        .query_row("SELECT COUNT(*) FROM rdp_certificates", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0, "an RDP pin survived a vault destroy");
}

#[test]
fn the_rebuild_report_counts_rdp_pins_as_known_hosts() {
    use crate::store::rebuild::DataKind;
    assert_eq!(DataKind::of_table("rdp_certificates"), (DataKind::KnownHosts, true));
}

/// A desktop behind a Remote Desktop Gateway is an endpoint of its own:
/// its pin keeps the route, and a direct pin of the same address is not
/// replaced by it (nor the other way around), while a changed certificate
/// by the same route replaces the stale pin.
#[test]
fn an_rd_gateway_pin_is_its_own_endpoint() {
    use oryxis_core::models::rdp_certificate::rd_gateway_key;
    let vault = unlocked_vault();
    let direct = RdpCertificate::new("desk.corp", 3389, None, "aa11");
    let via = RdpCertificate::new("desk.corp", 3389, None, "bb22").via_rd_gateway(rd_gateway_key("gw.corp"));
    vault.save_rdp_certificate(&direct).unwrap();
    vault.save_rdp_certificate(&via).unwrap();
    assert_eq!(pins(&vault).len(), 2);
    let listed = pins(&vault);
    let v = listed.iter().find(|c| c.id == via.id).unwrap();
    assert_eq!(v.rd_gateway.as_deref(), Some("gw.corp:443"));
    let d = listed.iter().find(|c| c.id == direct.id).unwrap();
    assert_eq!(d.rd_gateway, None);

    let changed = RdpCertificate::new("desk.corp", 3389, None, "cc33").via_rd_gateway(rd_gateway_key("GW.corp:443"));
    vault.save_rdp_certificate(&changed).unwrap();
    let listed = pins(&vault);
    assert_eq!(listed.len(), 2);
    assert!(listed.iter().any(|c| c.id == direct.id));
    assert!(listed.iter().any(|c| c.id == changed.id && c.sha256 == "cc33"));
    assert!(tombstoned(&vault, via.id));
}

/// A blank RD Gateway is no RD Gateway: saved over a direct pin it
/// replaces that pin, never lands beside it as a second direct one.
#[test]
fn a_blank_rd_gateway_is_the_direct_endpoint() {
    let vault = unlocked_vault();
    let direct = RdpCertificate::new("desk.corp", 3389, None, "real");
    vault.save_rdp_certificate(&direct).unwrap();
    let blank = RdpCertificate::new("desk.corp", 3389, None, "next").via_rd_gateway(Some(String::new()));
    vault.save_rdp_certificate(&blank).unwrap();

    let listed = pins(&vault);
    assert_eq!(listed.len(), 1, "one row per endpoint");
    assert_eq!((listed[0].id, listed[0].rd_gateway.as_deref()), (blank.id, None));
    assert!(tombstoned(&vault, direct.id));
}
