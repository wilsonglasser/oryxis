//! Hosts carried from one vault of this device to another (issue #304).
//!
//! A transfer is an export that is never sealed into a file and an
//! import of what it collected, on the same machine: the same payload,
//! the same merge rules (`apply_payload`), a wider closure. The host
//! share sends a host with what it names; a transfer sends a host with
//! everything it needs to work the same in the other vault:
//!
//! - its jump chain, every hop's own chain included (the dial expands
//!   them, `oryxis_core::jump_route`);
//! - its folder AND every folder above it, since a host inherits the
//!   login, proxy and startup snippet of its whole ancestry, and what
//!   those folders default to (identity, its key, proxy identity,
//!   startup snippet);
//! - the snippets it starts, and the ones those run (`RunSnippet`);
//! - its port forwards;
//! - the host keys and remote-desktop certificates pinned for its
//!   endpoints, so the other vault does not ask again what this one
//!   already accepted;
//! - its trust decisions of THIS device (`Connection::strip_local_trust`
//!   is what a file that travels needs; a transfer stays here).
//!
//! What stays: session logs and command history (the record of what
//! happened in this vault), the command-proxy approvals (`trusted_proxy_commands`,
//! asked again in the other vault like after any import) and every
//! device-local map keyed by host id, which the app carries itself.
//! Both stores must be unlocked: the secrets are read with one master key
//! and written with the other.

use std::collections::BTreeSet;

use oryxis_core::models::{
    Connection, Group, Identity, KnownHost, PortForwardRule, RdpCertificate, Snippet, SnippetStep,
};
use uuid::Uuid;

use super::{apply_payload, collect_payload, ExportFilter, ExportOptions, ExportPayload, ExportSelection, ImportResult, Origin};
use crate::store::{VaultError, VaultStore};

/// The asked hosts and every hop their chains reach, transitively,
/// each once, in the order first met. Ids this vault does not hold are
/// left out (a dangling hop is a hop the source could not dial either).
pub(super) fn hosts_with_hops<'a>(all: &'a [Connection], ids: &[Uuid]) -> Vec<&'a Connection> {
    let mut out: Vec<&Connection> = Vec::new();
    let mut queue: Vec<Uuid> = ids.to_vec();
    let mut i = 0;
    while i < queue.len() {
        let id = queue[i];
        i += 1;
        if out.iter().any(|c| c.id == id) {
            continue;
        }
        if let Some(conn) = all.iter().find(|c| c.id == id) {
            out.push(conn);
            queue.extend(conn.jump_chain.iter().copied());
        }
    }
    out
}

/// What a transfer adds to the host share's closure.
#[derive(Debug, Default)]
pub(super) struct TransferExtra {
    pub groups: BTreeSet<Uuid>,
    pub identities: BTreeSet<Uuid>,
    pub proxy_identities: BTreeSet<Uuid>,
    pub keys: BTreeSet<Uuid>,
    pub snippets: BTreeSet<Uuid>,
    pub forwards: BTreeSet<Uuid>,
    pub known_hosts: BTreeSet<Uuid>,
    pub rdp_certificates: BTreeSet<Uuid>,
}

pub(super) fn extra_for(
    hosts: &[&Connection],
    groups: &[Group],
    identities: &[Identity],
    snippets: &[Snippet],
    forwards: &[PortForwardRule],
    known_hosts: &[KnownHost],
    rdp_certificates: &[RdpCertificate],
) -> TransferExtra {
    let mut extra = TransferExtra::default();
    let mut startup: Vec<Uuid> = Vec::new();
    for host in hosts {
        if let Some(gid) = host.group_id {
            // Cycle-safe walk up to the root (`Group::ancestry`).
            for group in Group::ancestry(groups, gid).chain {
                if !extra.groups.insert(group.id) {
                    continue;
                }
                if let Some(defaults) = &group.defaults {
                    extra.identities.extend(defaults.identity_id);
                    extra.proxy_identities.extend(defaults.proxy_identity_id);
                    startup.extend(defaults.startup_snippet_id);
                }
            }
        }
        startup.extend(host.startup_snippet_id);
    }
    // A folder default's identity signs with its own key.
    for id in &extra.identities {
        if let Some(key) = identities.iter().find(|i| i.id == *id).and_then(|i| i.key_id) {
            extra.keys.insert(key);
        }
    }
    // Snippets, and the ones they run, transitively (a cycle is refused
    // when a snippet is saved, the set stops one anyway).
    while let Some(id) = startup.pop() {
        if !extra.snippets.insert(id) {
            continue;
        }
        if let Some(snippet) = snippets.iter().find(|s| s.id == id) {
            for step in &snippet.steps {
                if let SnippetStep::RunSnippet { id } = step {
                    startup.push(*id);
                }
            }
        }
    }
    let host_ids: BTreeSet<Uuid> = hosts.iter().map(|h| h.id).collect();
    extra.forwards = forwards.iter().filter(|r| host_ids.contains(&r.host_id)).map(|r| r.id).collect();
    let endpoint = |hostname: &str, port: u16| hosts.iter().any(|h| h.hostname == hostname && h.port == port);
    extra.known_hosts = known_hosts.iter().filter(|k| endpoint(&k.hostname, k.port)).map(|k| k.id).collect();
    extra.rdp_certificates =
        rdp_certificates.iter().filter(|c| endpoint(&c.hostname, c.port)).map(|c| c.id).collect();
    extra
}

/// What a transfer collected, held between the read of the source and
/// the write of the target (which may wait for the target's password).
/// Opaque: secrets decrypted with the source's key ride in it.
pub struct TransferPayload {
    payload: ExportPayload,
    asked: Vec<Uuid>,
}

/// How much a transfer carries, for the confirm and the report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TransferSummary {
    /// The hosts asked for that this vault holds.
    pub hosts: usize,
    /// Hosts carried because a chain names them as a hop.
    pub hops: usize,
    pub folders: usize,
    pub keys: usize,
    pub identities: usize,
    pub forwards: usize,
    pub snippets: usize,
}

impl TransferPayload {
    pub fn summary(&self) -> TransferSummary {
        let p = &self.payload;
        let hosts = p.connections.iter().filter(|c| self.asked.contains(&c.connection.id)).count();
        TransferSummary {
            hosts,
            hops: p.connections.len() - hosts,
            folders: p.groups.len(),
            keys: p.keys.len(),
            identities: p.identities.len() + p.proxy_identities.len(),
            forwards: p.port_forward_rules.len(),
            snippets: p.snippets.len(),
        }
    }

    /// The asked hosts this vault holds (what a MOVE removes here once
    /// the other vault took them; a hop stays, other hosts may use it).
    pub fn host_ids(&self) -> Vec<Uuid> {
        let p = &self.payload;
        self.asked.iter().copied().filter(|id| p.connections.iter().any(|c| c.connection.id == *id)).collect()
    }
}

/// The selection of a transfer: every family a host can need, never the
/// vault-wide ones (settings, session groups).
fn transfer_selection() -> ExportSelection {
    let mut selection = ExportSelection::all();
    selection.settings = false;
    selection.session_groups = false;
    selection
}

/// Read hosts `ids` out of `source` with everything they need (module
/// docs). `source` must be unlocked.
pub fn transfer_payload(source: &VaultStore, ids: &[Uuid]) -> Result<TransferPayload, VaultError> {
    let options = ExportOptions {
        include_private_keys: true,
        filter: ExportFilter::Transfer(ids.to_vec()),
        selection: transfer_selection(),
    };
    Ok(TransferPayload { payload: collect_payload(source, &options)?, asked: ids.to_vec() })
}

/// Write a transfer into `target` (unlocked), by the import's rules: a
/// row the target already holds is kept or replaced by last writer wins,
/// a folder keeps its place in the tree.
pub fn apply_transfer(target: &VaultStore, transfer: TransferPayload) -> Result<ImportResult, VaultError> {
    apply_payload(target, transfer.payload, &transfer_selection(), None, Origin::ThisDevice)
}
