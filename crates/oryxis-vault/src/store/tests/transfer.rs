//! Hosts carried between two vaults of this device (issue #304,
//! `portable/transfer.rs`).

use super::*;
use crate::portable::{apply_transfer, transfer_payload, TransferSummary};
use oryxis_core::models::identity::Identity;
use oryxis_core::models::port_forward_rule::{ForwardKind, PortForwardRule};
use oryxis_core::models::proxy_identity::ProxyIdentity;
use oryxis_core::models::snippet::SnippetStep;
use oryxis_core::models::telnet::TelnetOptions;

const PEM: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\nx\n-----END OPENSSH PRIVATE KEY-----";

/// A source vault: Root > Child, Root's defaults naming an identity (with
/// a key), a proxy identity and a startup snippet that runs another; a
/// host in Child with a password, a forward, a pinned host key and a
/// two-hop chain (the hop names a hop of its own); and things nobody
/// asked for.
struct Source {
    vault: VaultStore,
    host: Connection,
    hop: Connection,
    hop_of_hop: Connection,
    root: Group,
    child: Group,
}

fn source() -> Source {
    let vault = unlocked_vault();
    let key = SshKey::new("folder-key", KeyAlgorithm::Ed25519);
    vault.save_key(&key, Some(PEM)).unwrap();
    let mut identity = Identity::new("deploy");
    identity.key_id = Some(key.id);
    vault.save_identity(&identity, Some("identity-pw")).unwrap();
    let proxy = ProxyIdentity::new("corp proxy");
    vault.save_proxy_identity(&proxy, Some("proxy-pw")).unwrap();
    let inner = Snippet::new("inner", "uptime");
    vault.save_snippet(&inner).unwrap();
    let mut outer = Snippet::new("outer", "");
    outer.steps = vec![SnippetStep::RunSnippet { id: inner.id }];
    vault.save_snippet(&outer).unwrap();

    let mut root = Group::new("Clients");
    root.defaults = Some(GroupDefaults {
        identity_id: Some(identity.id),
        proxy_identity_id: Some(proxy.id),
        startup_snippet_id: Some(outer.id),
        ..Default::default()
    });
    vault.save_group(&root).unwrap();
    let mut child = Group::new("Acme");
    child.parent_id = Some(root.id);
    vault.save_group(&child).unwrap();

    let hop_of_hop = Connection::new("edge", "203.0.113.1");
    vault.save_connection(&hop_of_hop, None).unwrap();
    let mut hop = Connection::new("bastion", "10.0.0.1");
    hop.jump_chain = vec![hop_of_hop.id];
    vault.save_connection(&hop, None).unwrap();
    let mut host = Connection::new("acme-db", "10.0.0.9");
    host.group_id = Some(child.id);
    host.jump_chain = vec![hop.id];
    // A trust decision of this device (Telnet over TLS, verification off).
    host.telnet = Some(TelnetOptions { tls: true, tls_insecure: true });
    vault.save_connection(&host, Some("host-pw")).unwrap();

    let mut forward = PortForwardRule::new("db", ForwardKind::Local, host.id);
    forward.listen_port = 15432;
    vault.save_port_forward_rule(&forward).unwrap();
    vault.save_known_host(&KnownHost::new("10.0.0.9", 22, "ed25519", "SHA256:host")).unwrap();

    // Not asked for, not needed.
    let other = Connection::new("unrelated", "198.51.100.7");
    vault.save_connection(&other, Some("other-pw")).unwrap();
    vault.save_snippet(&Snippet::new("loose", "ls")).unwrap();
    vault.save_known_host(&KnownHost::new("198.51.100.7", 22, "ed25519", "SHA256:other")).unwrap();
    vault.save_group(&Group::new("Elsewhere")).unwrap();

    Source { vault, host, hop, hop_of_hop, root, child }
}

#[test]
fn a_transfer_carries_what_the_host_needs_and_nothing_else() {
    let src = source();
    let payload = transfer_payload(&src.vault, &[src.host.id]).unwrap();
    assert_eq!(
        payload.summary(),
        TransferSummary { hosts: 1, hops: 2, folders: 2, keys: 1, identities: 2, forwards: 1, snippets: 2 }
    );
    assert_eq!(payload.host_ids(), vec![src.host.id], "a move removes the asked host, never a hop");

    let target = unlocked_vault();
    apply_transfer(&target, payload).unwrap();

    let conns = target.list_connections().unwrap();
    let ids: Vec<_> = conns.iter().map(|c| c.id).collect();
    for id in [src.host.id, src.hop.id, src.hop_of_hop.id] {
        assert!(ids.contains(&id), "host and both hops arrive under their own ids");
    }
    assert_eq!(conns.len(), 3, "the unrelated host stays behind");
    assert_eq!(target.get_connection_password(&src.host.id).unwrap().as_deref(), Some("host-pw"));
    let moved = conns.iter().find(|c| c.id == src.host.id).unwrap();
    assert_eq!(moved.group_id, Some(src.child.id));
    assert!(moved.telnet.is_some_and(|t| t.tls_insecure), "this device's trust stays on the host");

    // The folder keeps its place under the folder whose defaults it inherits.
    let groups = target.list_groups().unwrap();
    assert_eq!(groups.len(), 2);
    let child = groups.iter().find(|g| g.id == src.child.id).unwrap();
    assert_eq!(child.parent_id, Some(src.root.id));
    assert!(groups.iter().any(|g| g.id == src.root.id && g.defaults.is_some()));

    // What the folder defaults to, secrets re-encrypted for this vault.
    let identity = &target.list_identities().unwrap()[0];
    assert_eq!(target.get_identity_password(&identity.id).unwrap().as_deref(), Some("identity-pw"));
    let key = identity.key_id.unwrap();
    assert_eq!(target.get_key_private(&key).unwrap().as_deref(), Some(PEM));
    let proxy = &target.list_proxy_identities().unwrap()[0];
    assert_eq!(target.get_proxy_identity_password(&proxy.id).unwrap().as_deref(), Some("proxy-pw"));

    let snippets: Vec<String> = target.list_snippets().unwrap().into_iter().map(|s| s.label).collect();
    assert_eq!(snippets.len(), 2);
    assert!(snippets.contains(&"outer".to_string()) && snippets.contains(&"inner".to_string()));
    assert_eq!(target.list_port_forward_rules().unwrap().len(), 1);
    let known = target.list_known_hosts().unwrap();
    assert_eq!(known.len(), 1);
    assert_eq!(known[0].hostname, "10.0.0.9");
}

#[test]
fn a_second_transfer_of_the_same_hosts_adds_nothing() {
    let src = source();
    let target = unlocked_vault();
    apply_transfer(&target, transfer_payload(&src.vault, &[src.host.id]).unwrap()).unwrap();
    apply_transfer(&target, transfer_payload(&src.vault, &[src.host.id]).unwrap()).unwrap();
    assert_eq!(target.list_connections().unwrap().len(), 3);
    assert_eq!(target.list_groups().unwrap().len(), 2);
    assert_eq!(target.list_port_forward_rules().unwrap().len(), 1);
    assert_eq!(target.list_known_hosts().unwrap().len(), 1);
}

#[test]
fn a_locked_vault_is_never_read_nor_written_by_a_transfer() {
    let mut src = source();
    let target = unlocked_vault();
    let payload = transfer_payload(&src.vault, &[src.host.id]).unwrap();
    let mut locked_target = unlocked_vault();
    locked_target.lock();
    assert!(matches!(apply_transfer(&locked_target, payload), Err(VaultError::Locked)));
    src.vault.lock();
    assert!(matches!(transfer_payload(&src.vault, &[src.host.id]), Err(VaultError::Locked)));
    assert!(target.list_connections().unwrap().is_empty());
}

#[test]
fn a_host_this_vault_does_not_hold_carries_nothing() {
    let src = source();
    let payload = transfer_payload(&src.vault, &[uuid::Uuid::new_v4()]).unwrap();
    assert_eq!(payload.summary(), TransferSummary::default());
    assert!(payload.host_ids().is_empty());
}
