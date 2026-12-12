//! ControlMaster-style connection reuse (F2): a second tab to a host
//! that is already open rides the connection the first one holds.
//!
//! The pool stores `Weak` references only. It must never be the reason
//! a connection stays alive: the sessions own the transport, and when
//! the last one closes the link goes with it and the pool entry becomes
//! a dead weight that the next lookup prunes. A pool of `Arc`s would
//! keep every host ever opened connected until the app exits.
//!
//! Every failure here is silent and falls through to a fresh dial. A
//! reused connection is an optimisation; a user who cannot open a tab
//! because the optimisation broke would rightly call that a bug.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use uuid::Uuid;

use crate::app::Oryxis;

/// What makes two tabs eligible to share one connection.
///
/// The vault row alone is not enough: the host editor can change the
/// endpoint or the user between two opens, and the second tab must not
/// land on the first one's connection to a different machine. The
/// endpoint alone is not enough either: two `Connection`s to the same
/// box can differ in jump chain, proxy, algorithms or keepalive, none
/// of which are visible in host:port, so they get separate links.
///
/// Nor is the route: a reused connection never authenticates again,
/// so a host whose password, key, identity or proxy login changed
/// since the link was opened must dial with the new ones, and a key
/// deleted from the vault must stop opening tabs through the link it
/// opened. That is `credentials`, a stamp of every row the login is
/// made of (see [`credential_stamp`]).
///
/// The result is deliberately conservative. A miss costs one handshake;
/// a false match costs the user a tab on the wrong machine, or a tab
/// opened by a credential the user has since replaced.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ReuseKey {
    /// The vault row (or the quick-connect entry) this tab came from.
    /// Quick-connect ids are `Uuid`s from a different store, so they
    /// can never collide with a saved host's.
    pub origin: Uuid,
    pub host: String,
    pub port: u16,
    /// Resolved at connect time, so a host inheriting its user from a
    /// group keys on what it actually authenticates as.
    pub username: String,
    /// Everything else that decides WHERE the link lands and what it
    /// negotiates: jump chain, effective proxy, algorithm overrides,
    /// address family. host:port alone cannot see any of it, and with
    /// bastion-relative addressing (one private name reachable through
    /// two different bastions) an edited route IS a different machine,
    /// with no host-key prompt possible on a reused channel. See
    /// [`route_digest`].
    pub route: u64,
    /// What the login was made of: [`credential_stamp`] over the
    /// vault's rows when the key was minted.
    pub credentials: u64,
}

impl ReuseKey {
    /// A key for `conn` (RESOLVED: group inheritance applied, the jump
    /// chain expanded) whose login is stamped `credentials`. The app
    /// mints keys through [`Oryxis::reuse_key`], which reads the stamp
    /// from the vault's rows.
    fn new(origin: Uuid, conn: &oryxis_core::models::Connection, credentials: u64) -> Self {
        Self {
            origin,
            host: conn.hostname.clone(),
            port: conn.port,
            username: conn.username.clone().unwrap_or_default(),
            route: route_digest(conn),
            credentials,
        }
    }
}

/// The rows a login is read from, as the vault in front holds them.
pub(crate) struct CredentialRows<'a> {
    pub connections: &'a [oryxis_core::models::Connection],
    pub groups: &'a [oryxis_core::models::Group],
    pub identities: &'a [oryxis_core::models::Identity],
    pub keys: &'a [oryxis_core::models::SshKey],
    pub proxy_identities: &'a [oryxis_core::models::ProxyIdentity],
}

/// A stamp of everything a dial of `conn` authenticates with, folded
/// from the `updated_at` and the ids of the rows it is read from: the
/// host, every folder above it, the identity, the keys, the proxy
/// identities, and the same for every hop of its (expanded) jump
/// chain, each hop authenticating on its own.
///
/// Stamps, never secrets: the pool is consulted BEFORE any credential
/// is decrypted, and a key must not carry a digest of a password.
/// Every write of a credential stamps its row (the host editor, the
/// identity, key and proxy identity forms, a folder's defaults, moving
/// a host to another folder, imports, sync, the MCP server's writes),
/// so any of them re-keys the next tab, whatever the path. A removal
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
pub(crate) fn credential_stamp(
    conn: &oryxis_core::models::Connection,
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
    conn: &oryxis_core::models::Connection,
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
        for group in oryxis_core::models::Group::ancestry(rows.groups, gid).chain {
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

/// Fold the route-shaping fields of a RESOLVED connection into one
/// value. Hashed rather than stored so the key stays cheap to clone
/// and compare; in-memory only, so the hasher needs no cross-run
/// stability. The proxy PASSWORD is deliberately excluded: it changes
/// how a dial authenticates, never where it lands, and including it
/// would make a saved-password edit look like a different route (it
/// re-keys through [`credential_stamp`] instead).
fn route_digest(conn: &oryxis_core::models::Connection) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    conn.jump_chain.hash(&mut h);
    match &conn.proxy {
        Some(p) => {
            1u8.hash(&mut h);
            // `ProxyType` carries data (`Command(cmd)`), so Debug is
            // the cheapest faithful encoding of the whole variant.
            format!("{:?}", p.proxy_type).hash(&mut h);
            p.host.hash(&mut h);
            p.port.hash(&mut h);
            p.username.hash(&mut h);
        }
        None => 0u8.hash(&mut h),
    }
    conn.ciphers.hash(&mut h);
    conn.kex.hash(&mut h);
    conn.macs.hash(&mut h);
    conn.host_key_algorithms.hash(&mut h);
    format!("{:?}", conn.address_family).hash(&mut h);
    h.finish()
}

impl Oryxis {
    /// The reuse key of a dial of `conn` (RESOLVED: group inheritance
    /// applied and the jump chain expanded, as the dial itself sees it)
    /// from `origin`, its login stamped from the vault in front. The
    /// ONE way a key is minted: the two connect switches and the
    /// failed-reuse fallback all come through here, so they cannot key
    /// the same dial differently.
    pub(crate) fn reuse_key(&self, origin: Uuid, conn: &oryxis_core::models::Connection) -> ReuseKey {
        let ov = self.vaults.cur();
        let rows = CredentialRows {
            connections: &ov.connections,
            groups: &ov.groups,
            identities: &ov.identities,
            keys: &ov.keys,
            proxy_identities: &ov.proxy_identities,
        };
        ReuseKey::new(origin, conn, credential_stamp(conn, &rows))
    }

    /// A live connection for this key, or `None` to dial fresh.
    ///
    /// Prunes as it goes: an entry whose transport is gone, or whose
    /// link has stopped answering, is removed rather than left to be
    /// retried on every open.
    pub(crate) fn pooled_transport(
        &mut self,
        key: &ReuseKey,
    ) -> Option<Arc<oryxis_ssh::SshTransport>> {
        if !self.vaults.cur().prefs.ssh_connection_reuse {
            return None;
        }
        let entry = self.ssh_transport_pool.get(key)?;
        let Some(transport) = entry.upgrade() else {
            self.ssh_transport_pool.remove(key);
            return None;
        };
        // `looks_healthy` is a cheap "probably fine" read of the probe
        // window, not a round trip: reuse must not add latency to the
        // very thing it exists to speed up. A connection that lies here
        // fails at channel-open instead, which also falls back.
        if !transport.looks_healthy() {
            self.ssh_transport_pool.remove(key);
            return None;
        }
        Some(transport)
    }

    /// Remember a freshly dialled connection so the next tab to the
    /// same host can ride it.
    pub(crate) fn remember_transport(&mut self, key: ReuseKey, session: &oryxis_ssh::SshSession) {
        if !self.vaults.cur().prefs.ssh_connection_reuse {
            return;
        }
        self.ssh_transport_pool
            .insert(key, Arc::downgrade(session.transport()));
    }

    /// Drop entries whose transport is gone. Called on disconnect, so
    /// the map does not grow one dead `Weak` per host per app run.
    /// Sweeps the pending dial-time keys the same way: an entry whose
    /// pane no longer exists belongs to a dial that will never report
    /// `SshConnected`.
    pub(crate) fn prune_transport_pool(&mut self) {
        self.ssh_transport_pool
            .retain(|_, weak| weak.strong_count() > 0);
        let live: std::collections::HashSet<Uuid> = self
            .tabs
            .iter()
            .flat_map(|t| t.pane_grid.panes.values().map(|p| p.id))
            .collect();
        self.pending_reuse_keys.retain(|id, _| live.contains(id));
    }

    /// The reuse key for a pane recomputed from the CURRENT row: the
    /// removal fallback when a failed reuse finds no pending dial-time
    /// key. Registration never uses this (an edit while a dial is in
    /// flight would re-key the old transport under the new row); it
    /// consumes the key minted at dial time from `pending_reuse_keys`.
    ///
    /// The connection is RESOLVED first, exactly as the connect path
    /// resolves it (inheritance, then the nested hops expanded), so the
    /// recompute matches what the dial keyed on whenever the rows have
    /// not changed in between.
    ///
    /// Local, serial and ephemeral panes have nothing to key on.
    pub(crate) fn reuse_key_for_pane(&self, pane_id: Uuid) -> Option<ReuseKey> {
        let pane = self
            .tabs
            .iter()
            .find_map(|tab| tab.pane_by_id(pane_id))?;
        let origin = match pane.origin {
            crate::state::PaneOrigin::Host(id) => id,
            crate::state::PaneOrigin::QuickHost(id) => id,
            _ => return None,
        };
        let mut conn = self.pane_origin_connection(pane_id)?.clone();
        self.apply_group_inheritance(&mut conn);
        self.expand_jump_chain(&mut conn);
        Some(self.reuse_key(origin, &conn))
    }

    /// Whether the focused pane's connection carries more than one
    /// session, i.e. closing this tab will NOT close the link and a
    /// drop WILL take the others with it. The UI says so, because a
    /// shared connection is a user-visible fact: when it dies, every
    /// tab on it dies at the same moment, and without a word from the
    /// app that reads as several tabs breaking at once for no reason.
    pub(crate) fn pane_shares_connection(&self, pane: &crate::state::TerminalPane) -> bool {
        pane.session
            .as_ref()
            .and_then(|t| t.ssh())
            .is_some_and(|s| s.transport_owners() > 1)
    }
}

/// The pool's storage type, kept here next to the semantics it obeys.
pub(crate) type TransportPool = HashMap<ReuseKey, Weak<oryxis_ssh::SshTransport>>;

#[cfg(test)]
mod tests {
    use super::*;
    use oryxis_core::models::Connection;

    /// A key with no credential stamp: these tests are about the
    /// endpoint and the route.
    fn key(origin: Uuid, conn: &Connection) -> ReuseKey {
        ReuseKey::new(origin, conn, 0)
    }

    fn conn(host: &str, port: u16, user: Option<&str>) -> Connection {
        let mut c = Connection::new("label", host);
        c.port = port;
        c.username = user.map(|u| u.to_string());
        c
    }

    #[test]
    fn the_same_row_and_endpoint_is_the_same_key() {
        let id = Uuid::new_v4();
        assert_eq!(
            key(id, &conn("example.com", 22, Some("deploy"))),
            key(id, &conn("example.com", 22, Some("deploy")))
        );
    }

    /// The editor can change a host's endpoint or user between two
    /// opens. Keying on the vault row alone would put the second tab on
    /// the first one's connection to somewhere else entirely.
    #[test]
    fn an_edited_endpoint_or_user_is_a_different_key() {
        let id = Uuid::new_v4();
        let base = key(id, &conn("example.com", 22, Some("deploy")));
        assert_ne!(base, key(id, &conn("example.com", 2222, Some("deploy"))));
        assert_ne!(base, key(id, &conn("other.example", 22, Some("deploy"))));
        assert_ne!(base, key(id, &conn("example.com", 22, Some("root"))));
        assert_ne!(base, key(id, &conn("example.com", 22, None)));
    }

    /// Two vault rows can point at one machine and still differ in jump
    /// chain, proxy or algorithms, none of which show up in host:port.
    /// They get separate connections.
    #[test]
    fn two_rows_to_one_box_do_not_share() {
        let a = key(Uuid::new_v4(), &conn("example.com", 22, Some("deploy")));
        let b = key(Uuid::new_v4(), &conn("example.com", 22, Some("deploy")));
        assert_ne!(a, b);
    }

    /// Editing the ROUTE of one row between two opens is a different
    /// key too: with bastion-relative addressing the same private name
    /// through another jump chain or proxy is a different machine, and
    /// a reused channel can never raise a host-key prompt to say so.
    #[test]
    fn an_edited_route_is_a_different_key() {
        let id = Uuid::new_v4();
        let base = key(id, &conn("10.0.0.5", 22, Some("deploy")));

        let mut jumped = conn("10.0.0.5", 22, Some("deploy"));
        jumped.jump_chain = vec![Uuid::new_v4()];
        assert_ne!(base, key(id, &jumped));

        let mut proxied = conn("10.0.0.5", 22, Some("deploy"));
        proxied.proxy = Some(oryxis_core::models::connection::ProxyConfig {
            proxy_type: oryxis_core::models::connection::ProxyType::Socks5,
            host: "bastion-b".into(),
            port: 1080,
            username: None,
            password: None,
        });
        assert_ne!(base, key(id, &proxied));

        let mut pinned = conn("10.0.0.5", 22, Some("deploy"));
        pinned.kex = Some(vec!["diffie-hellman-group14-sha1".into()]);
        assert_ne!(base, key(id, &pinned));
    }

    /// The proxy PASSWORD is not part of the ROUTE: it changes how a
    /// dial authenticates, never where it lands. Saving one re-keys
    /// through the credential stamp (its row is stamped), not here.
    #[test]
    fn a_proxy_password_change_keeps_the_key() {
        let id = Uuid::new_v4();
        let with_pw = |pw: Option<&str>| {
            let mut c = conn("10.0.0.5", 22, Some("deploy"));
            c.proxy = Some(oryxis_core::models::connection::ProxyConfig {
                proxy_type: oryxis_core::models::connection::ProxyType::Socks5,
                host: "bastion-a".into(),
                port: 1080,
                username: Some("proxyuser".into()),
                password: pw.map(|s| s.to_string()),
            });
            c
        };
        assert_eq!(
            key(id, &with_pw(None)),
            key(id, &with_pw(Some("s3cret")))
        );
    }

    /// The rows of one vault, built by hand: a host, the identity it
    /// logs in with and that identity's key, a folder above it whose
    /// defaults name a proxy identity, a bastion it jumps through with
    /// a key of its own, and a second host nobody here opens.
    #[derive(Clone)]
    struct Rows {
        connections: Vec<Connection>,
        groups: Vec<oryxis_core::models::Group>,
        identities: Vec<oryxis_core::models::Identity>,
        keys: Vec<oryxis_core::models::SshKey>,
        proxy_identities: Vec<oryxis_core::models::ProxyIdentity>,
    }

    impl Rows {
        fn new() -> Self {
            let key = oryxis_core::models::SshKey::new("id", oryxis_core::models::KeyAlgorithm::Ed25519);
            let bastion_key = oryxis_core::models::SshKey::new("bastion", oryxis_core::models::KeyAlgorithm::Ed25519);
            let mut identity = oryxis_core::models::Identity::new("deploy");
            identity.key_id = Some(key.id);
            let proxy = oryxis_core::models::ProxyIdentity::new("corp proxy");
            let mut folder = oryxis_core::models::Group::new("prod");
            folder.defaults = Some(oryxis_core::models::GroupDefaults {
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
        let other = oryxis_core::models::Identity::new("ops");
        rows.identities.push(other.clone());
        let base = rows.stamp();
        let mut edited = rows.clone();
        edited.groups[0].defaults.as_mut().unwrap().identity_id = Some(other.id);
        assert_ne!(base, edited.stamp());
    }
}
