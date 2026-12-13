//! A stamp of the vault rows a login is read from, so a reused
//! connection is never kept past a change to how it would log in.
//!
//! Two pools key on it: the app's F2 tab reuse and the MCP server's
//! per-host pool. One function, so the two cannot disagree on which
//! write re-keys a connection.

use uuid::Uuid;

/// The rows a login is read from, as the vault holds them.
pub struct CredentialRows<'a> {
    pub connections: &'a [crate::models::Connection],
    pub groups: &'a [crate::models::Group],
    pub identities: &'a [crate::models::Identity],
    pub keys: &'a [crate::models::SshKey],
    pub proxy_identities: &'a [crate::models::ProxyIdentity],
}

/// A stamp of everything a dial of `conn` authenticates with, folded
/// from the `updated_at` and the ids of the rows it is read from: the
/// host, every folder above it, the identity, the keys, the proxy
/// identities, and the same for every hop of its (expanded) jump
/// chain, each hop authenticating on its own.
///
/// Stamps, never secrets: the app's pool is consulted BEFORE any
/// credential is decrypted, and a reuse key must not carry a digest of
/// a password.
/// Every write of a credential stamps its row (the host editor, the
/// identity, key and proxy identity forms, a folder's defaults, moving
/// a host to another folder, imports, sync, the MCP server's writes),
/// so any of them re-keys the next dial that would reuse a connection,
/// whatever the path: a tab's (`ssh_reuse.rs` in the app) and the MCP
/// server's pool alike. A removal
/// stamps nothing (the vault NULLs the reference without touching the
/// referrer), so the ids are folded too and a row that is gone folds
/// differently from one that is there.
///
/// Folders are read whole, not resolved: a folder's default identity
/// or proxy identity counts whether or not a nearer scope overrides
/// it. That is a superset, so an edit that could not have changed the
/// login (a folder's colour) costs one handshake, and no edit that did
/// is missed. The dial resolves for real; this only has to move when
/// the resolution could.
///
/// Not seen: a private key file on DISK (`use_disk_key`) rewritten
/// outside the app, and the agent's keys. Neither is the vault's to
/// stamp.
pub fn credential_stamp(
    conn: &crate::models::Connection,
    rows: &CredentialRows<'_>,
) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    stamp_login(conn, rows, &mut h);
    for hop in &conn.jump_chain {
        hop.hash(&mut h);
        match rows.connections.iter().find(|c| c.id == *hop) {
            Some(row) => {
                1u8.hash(&mut h);
                stamp_login(row, rows, &mut h);
            }
            None => 0u8.hash(&mut h),
        }
    }
    h.finish()
}

fn stamp_login(
    conn: &crate::models::Connection,
    rows: &CredentialRows<'_>,
    h: &mut impl std::hash::Hasher,
) {
    use std::hash::Hash;
    conn.updated_at.hash(h);
    // The fields the login reads, beside the stamp that already
    // covers them: a resolved copy carries an INHERITED identity the
    // row does not, and a removal NULLs a reference without stamping.
    format!("{:?}", conn.auth_method).hash(h);
    conn.use_disk_key.hash(h);
    conn.identity_file.hash(h);
    stamp_identity(conn.identity_id, rows, h);
    stamp_key(conn.key_id, rows, h);
    stamp_proxy_identity(conn.proxy_identity_id, rows, h);
    conn.group_id.hash(h);
    if let Some(gid) = conn.group_id {
        for group in crate::models::Group::ancestry(rows.groups, gid).chain {
            group.id.hash(h);
            group.updated_at.hash(h);
            let defaults = group.defaults.as_ref();
            stamp_identity(defaults.and_then(|d| d.identity_id), rows, h);
            stamp_proxy_identity(defaults.and_then(|d| d.proxy_identity_id), rows, h);
        }
    }
}

fn stamp_identity(id: Option<Uuid>, rows: &CredentialRows<'_>, h: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    id.hash(h);
    let Some(id) = id else { return };
    match rows.identities.iter().find(|i| i.id == id) {
        Some(identity) => {
            1u8.hash(h);
            identity.updated_at.hash(h);
            stamp_key(identity.key_id, rows, h);
        }
        None => 0u8.hash(h),
    }
}

fn stamp_key(id: Option<Uuid>, rows: &CredentialRows<'_>, h: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    id.hash(h);
    let Some(id) = id else { return };
    match rows.keys.iter().find(|k| k.id == id) {
        Some(key) => {
            1u8.hash(h);
            key.updated_at.hash(h);
        }
        None => 0u8.hash(h),
    }
}

fn stamp_proxy_identity(
    id: Option<Uuid>,
    rows: &CredentialRows<'_>,
    h: &mut impl std::hash::Hasher,
) {
    use std::hash::Hash;
    id.hash(h);
    let Some(id) = id else { return };
    match rows.proxy_identities.iter().find(|p| p.id == id) {
        Some(proxy) => {
            1u8.hash(h);
            proxy.updated_at.hash(h);
        }
        None => 0u8.hash(h),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Connection;

    fn conn(host: &str, port: u16, user: Option<&str>) -> Connection {
        let mut c = Connection::new("label", host);
        c.port = port;
        c.username = user.map(|u| u.to_string());
        c
    }

    /// The rows of one vault, built by hand: a host, the identity it
    /// logs in with and that identity's key, a folder above it whose
    /// defaults name a proxy identity, a bastion it jumps through with
    /// a key of its own, and a second host nobody here opens.
    #[derive(Clone)]
    struct Rows {
        connections: Vec<Connection>,
        groups: Vec<crate::models::Group>,
        identities: Vec<crate::models::Identity>,
        keys: Vec<crate::models::SshKey>,
        proxy_identities: Vec<crate::models::ProxyIdentity>,
    }

    impl Rows {
        fn new() -> Self {
            let key = crate::models::SshKey::new("id", crate::models::KeyAlgorithm::Ed25519);
            let bastion_key = crate::models::SshKey::new("bastion", crate::models::KeyAlgorithm::Ed25519);
            let mut identity = crate::models::Identity::new("deploy");
            identity.key_id = Some(key.id);
            let proxy = crate::models::ProxyIdentity::new("corp proxy");
            let mut folder = crate::models::Group::new("prod");
            folder.defaults = Some(crate::models::GroupDefaults {
                proxy_identity_id: Some(proxy.id),
                ..Default::default()
            });
            let mut bastion = conn("bastion.example", 22, Some("jump"));
            bastion.key_id = Some(bastion_key.id);
            let mut host = conn("10.0.0.5", 22, Some("deploy"));
            host.identity_id = Some(identity.id);
            host.group_id = Some(folder.id);
            host.jump_chain = vec![bastion.id];
            let other = conn("other.example", 22, Some("deploy"));
            Self {
                connections: vec![host, bastion, other],
                groups: vec![folder],
                identities: vec![identity],
                keys: vec![key, bastion_key],
                proxy_identities: vec![proxy],
            }
        }

        fn stamp(&self) -> u64 {
            credential_stamp(
                &self.connections[0],
                &CredentialRows {
                    connections: &self.connections,
                    groups: &self.groups,
                    identities: &self.identities,
                    keys: &self.keys,
                    proxy_identities: &self.proxy_identities,
                },
            )
        }
    }

    /// One write to the rows, named by the case that applies it.
    type Change = fn(&mut Rows);

    fn later(at: chrono::DateTime<chrono::Utc>) -> chrono::DateTime<chrono::Utc> {
        at + chrono::Duration::seconds(1)
    }

    /// Nothing written between two opens: the second tab rides the
    /// first one's connection, and an edit to a host it has nothing to
    /// do with does not stop it.
    #[test]
    fn untouched_rows_stamp_the_same() {
        let mut rows = Rows::new();
        let before = rows.stamp();
        assert_eq!(before, rows.stamp());
        rows.connections[2].updated_at = later(rows.connections[2].updated_at);
        assert_eq!(before, rows.stamp(), "another host's edit re-keyed this one");
    }

    /// Every row the login is made of re-keys the next tab when it is
    /// written: the host (its password, its auth method), its identity,
    /// that identity's key, the folder above (its defaults), the proxy
    /// identity the folder names, and a hop's own key.
    #[test]
    fn a_write_to_any_row_of_the_login_re_keys() {
        let rows = Rows::new();
        let base = rows.stamp();
        let edits: [(&str, Change); 6] = [
            ("host", |r| r.connections[0].updated_at = later(r.connections[0].updated_at)),
            ("identity", |r| r.identities[0].updated_at = later(r.identities[0].updated_at)),
            ("identity's key", |r| r.keys[0].updated_at = later(r.keys[0].updated_at)),
            ("folder", |r| r.groups[0].updated_at = later(r.groups[0].updated_at)),
            ("folder's proxy identity", |r| {
                r.proxy_identities[0].updated_at = later(r.proxy_identities[0].updated_at)
            }),
            ("hop's key", |r| r.keys[1].updated_at = later(r.keys[1].updated_at)),
        ];
        for (what, edit) in edits {
            let mut edited = rows.clone();
            edit(&mut edited);
            assert_ne!(base, edited.stamp(), "a write to the {what} kept the key");
        }
    }

    /// A removal stamps nothing: the vault deletes the row and NULLs
    /// the references to it without touching the rows that held them.
    /// A key gone, an identity gone with the host's reference cleared,
    /// a hop gone: each still re-keys.
    #[test]
    fn a_removal_re_keys_though_it_stamps_nothing() {
        let rows = Rows::new();
        let base = rows.stamp();
        let removals: [(&str, Change); 4] = [
            ("identity's key", |r| {
                r.keys.remove(0);
            }),
            ("identity, reference cleared", |r| {
                r.identities.clear();
                r.connections[0].identity_id = None;
            }),
            ("folder's proxy identity", |r| r.proxy_identities.clear()),
            ("hop", |r| {
                r.connections.remove(1);
            }),
        ];
        for (what, remove) in removals {
            let mut removed = rows.clone();
            remove(&mut removed);
            assert_ne!(base, removed.stamp(), "removing the {what} kept the key");
        }
    }

    /// A folder's default identity reaches the host only through the
    /// resolution, which the stamp does not repeat: pointing the folder
    /// at another identity re-keys even if its own stamp were somehow
    /// kept, because the identity it names is folded in.
    #[test]
    fn a_folder_naming_another_identity_re_keys() {
        let mut rows = Rows::new();
        rows.connections[0].identity_id = None;
        let other = crate::models::Identity::new("ops");
        rows.identities.push(other.clone());
        let base = rows.stamp();
        let mut edited = rows.clone();
        edited.groups[0].defaults.as_mut().unwrap().identity_id = Some(other.id);
        assert_ne!(base, edited.stamp());
    }
}
