//! Sync over a relay that is not on our side: it reads, stores, drops,
//! changes and writes messages as it likes.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use oryxis_core::models::connection::Connection;
use oryxis_core::models::known_host::KnownHost;
use oryxis_vault::VaultStore;
use uuid::Uuid;

use crate::config::{SyncConfig, SyncMode};
use crate::crypto::DeviceIdentity;
use crate::engine::SyncEngine;
use crate::protocol::{decode_message, encode_message, EntityType, ManifestEntry, SyncMessage, SyncRecord};

/// What the relay hands on in place of one message.
type Tamper = dyn Fn(SyncMessage) -> Vec<SyncMessage> + Send + Sync;

/// Messages waiting for one device, with who sent them.
type Inbox = VecDeque<(Uuid, Vec<u8>)>;

/// The relay's HTTP API (`oryxis-relay`), reduced to the inboxes.
struct Relay {
    inboxes: Mutex<HashMap<Uuid, Inbox>>,
    tamper: Box<Tamper>,
}

async fn relay(tamper: impl Fn(SyncMessage) -> Vec<SyncMessage> + Send + Sync + 'static) -> String {
    let state = Arc::new(Relay { inboxes: Mutex::default(), tamper: Box::new(tamper) });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = axum::Router::new().fallback(move |method: Method, uri: Uri, headers: HeaderMap, body: Bytes| {
        let state = state.clone();
        async move { state.serve(method, uri, headers, body).await }
    });
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    url
}

impl Relay {
    async fn serve(&self, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
        let inbox = uri.path().strip_prefix("/relay/").and_then(|p| p.strip_suffix("/inbox"));
        let Some(inbox) = inbox.and_then(|id| Uuid::parse_str(id).ok()) else {
            return StatusCode::NO_CONTENT.into_response();
        };
        if method == Method::POST {
            let from = Uuid::parse_str(headers["X-Sender-Id"].to_str().unwrap()).unwrap();
            for msg in (self.tamper)(decode_message(&body).unwrap()) {
                let frame = encode_message(&msg).unwrap()[4..].to_vec();
                self.inboxes.lock().unwrap().entry(inbox).or_default().push_back((from, frame));
            }
            return StatusCode::NO_CONTENT.into_response();
        }
        for _ in 0..100 {
            let next = self.inboxes.lock().unwrap().entry(inbox).or_default().pop_front();
            if let Some((from, frame)) = next {
                return ([("X-Sender-Id", from.to_string())], frame).into_response();
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        StatusCode::NO_CONTENT.into_response()
    }
}

fn device(name: &str, relay: &str) -> SyncEngine {
    let dir = tempfile::tempdir().unwrap().keep();
    let mut vault = VaultStore::open(dir.join("vault.db")).unwrap();
    vault.set_master_password("test").unwrap();
    let config = SyncConfig {
        enabled: true,
        mode: SyncMode::Manual,
        signaling_url: Some(relay.into()),
        signaling_token: Some("t".into()),
        ..SyncConfig::default()
    };
    SyncEngine::new(config, DeviceIdentity::generate(name), Arc::new(Mutex::new(vault)))
}

/// Two devices as an earlier version left them paired: rows in each
/// vault, and no address, so they only meet over the relay. The second
/// one listens.
fn paired(relay: &str) -> (SyncEngine, SyncEngine) {
    let (a, mut b) = (device("laptop", relay), device("desktop", relay));
    for (me, peer) in [(&a, &b), (&b, &a)] {
        let id = peer.identity();
        let vault = me.vault.lock().unwrap();
        vault
            .save_sync_peer(&id.device_id, &id.device_name, &id.public_key_bytes(), Some(&[7; 32]), &Utc::now())
            .unwrap();
    }
    b.start().unwrap();
    (a, b)
}

fn labels(e: &SyncEngine) -> Vec<String> {
    let mut l: Vec<_> =
        e.vault.lock().unwrap().list_connections().unwrap().into_iter().map(|c| c.label).collect();
    l.sort();
    l
}

/// One sync round from `a`. Whether it completed.
async fn sync(a: &mut SyncEngine) -> bool {
    let mut events = a.take_events().unwrap();
    let handle = a.handle();
    let round = tokio::spawn(async move { handle.sync_now().await });
    tokio::time::timeout(Duration::from_secs(8), async {
        loop {
            match events.recv().await.unwrap() {
                crate::SyncEvent::SyncCompleted { .. } => return true,
                crate::SyncEvent::SyncFailed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
    })
    .await
    .unwrap_or_else(|_| {
        round.abort();
        false
    })
}

/// Devices that were paired before the frames were sealed keep syncing
/// both ways, with nobody pairing again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_existing_pairing_syncs_both_ways_and_the_relay_reads_nothing() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let url = relay(move |msg| {
        log.lock().unwrap().push(msg.clone());
        vec![msg]
    })
    .await;
    let (mut a, b) = paired(&url);
    a.vault.lock().unwrap().save_connection(&Connection::new("from-a", "10.0.0.1"), None).unwrap();
    b.vault.lock().unwrap().save_connection(&Connection::new("from-b", "10.0.0.2"), None).unwrap();
    assert!(sync(&mut a).await);
    assert_eq!(labels(&a), ["from-a", "from-b"]);
    assert_eq!(labels(&b), ["from-a", "from-b"]);

    let seen = seen.lock().unwrap();
    for msg in seen.iter().skip(3) {
        assert!(!format!("{msg:?}").contains("Manifest") && !format!("{msg:?}").contains("Delta"), "{msg:?}");
    }
}

/// The relay adds deletions of a host and of a pinned host key to what it
/// carries, in the clear and in place of what was sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_relay_cannot_delete_anything() {
    let victim = Connection::new("victim", "10.0.0.1");
    let pin = KnownHost::new("10.0.0.1", 22, "ssh-ed25519", "SHA256:real");
    let targets = [(EntityType::Connection, victim.id), (EntityType::KnownHost, pin.id)];
    let later = Utc::now() + chrono::Duration::days(365);
    let entries = move || targets.map(|(entity_type, entity_id)| ManifestEntry {
        entity_type, entity_id, updated_at: later, is_deleted: true,
    });
    let records = move || targets.map(|(entity_type, entity_id)| SyncRecord {
        entity_type, entity_id, updated_at: later, is_deleted: true, payload: vec![],
    }).to_vec();
    let url = relay(move |msg| match msg {
        // In the open: rewritten on the way through.
        SyncMessage::Manifest { entries: mut real } => {
            real.retain(|e| !targets.contains(&(e.entity_type, e.entity_id)));
            real.extend(entries());
            vec![SyncMessage::Manifest { entries: real }]
        }
        SyncMessage::DeltaResponse { .. } => vec![SyncMessage::DeltaResponse { records: records() }],
        // Not readable: its own messages first, whichever is awaited.
        SyncMessage::Sealed { .. } => vec![
            SyncMessage::Manifest { entries: entries().to_vec() },
            SyncMessage::DeltaResponse { records: records() },
            SyncMessage::DeltaPush { records: records() },
            msg,
        ],
        other => vec![other],
    })
    .await;
    let (mut a, b) = paired(&url);
    for e in [&a, &b] {
        let vault = e.vault.lock().unwrap();
        vault.save_connection(&victim, None).unwrap();
        vault.save_known_host(&pin).unwrap();
    }
    b.vault.lock().unwrap().save_connection(&Connection::new("new", "10.0.0.3"), None).unwrap();
    let completed = sync(&mut a).await;
    for e in [&a, &b] {
        assert!(labels(e).contains(&"victim".to_string()), "the relay deleted a host");
        assert_eq!(e.vault.lock().unwrap().list_known_hosts().unwrap().len(), 1, "the relay deleted a pin");
    }
    assert!(completed && labels(&a).contains(&"new".to_string()), "the real messages still get through");
}

/// Whatever the relay does to a sealed frame, the session does not take it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_changed_or_repeated_frame_is_not_taken() {
    // Repeating every frame is harmless: each opens once.
    let url = relay(|msg| match msg {
        SyncMessage::Sealed { .. } => vec![msg.clone(), msg],
        other => vec![other],
    })
    .await;
    let (mut a, b) = paired(&url);
    b.vault.lock().unwrap().save_connection(&Connection::new("from-b", "10.0.0.2"), None).unwrap();
    assert!(sync(&mut a).await);
    assert_eq!(labels(&a), ["from-b"]);

    let url = relay(|msg| match msg {
        SyncMessage::Sealed { mut sealed } => {
            sealed[0] ^= 1;
            vec![SyncMessage::Sealed { sealed }]
        }
        other => vec![other],
    })
    .await;
    let (mut a, b) = paired(&url);
    b.vault.lock().unwrap().save_connection(&Connection::new("from-b", "10.0.0.2"), None).unwrap();
    assert!(!sync(&mut a).await);
    assert!(labels(&a).is_empty());
}

/// Pairing itself over the relay, with and without the right code.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pairing_over_the_relay_takes_the_code() {
    let url = relay(|msg| vec![msg]).await;
    let (a, mut b) = (device("laptop", &url), device("desktop", &url));
    b.start().unwrap();
    let b_id = b.identity().device_id;
    let code = b.handle().start_hosting_pairing();
    let wrong = if code == "000000" { "000001" } else { "000000" };
    assert!(a.handle().join_pairing_via_relay(b_id, wrong).await.is_err());
    assert_eq!(a.handle().join_pairing_via_relay(b_id, &code).await.unwrap().0, b_id);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let peers = |e: &SyncEngine| -> Vec<Uuid> {
        e.vault.lock().unwrap().list_sync_peers().unwrap().into_iter().map(|p| p.peer_id).collect()
    };
    assert_eq!(peers(&a), [b_id]);
    assert_eq!(peers(&b), [a.identity().device_id]);
    let secret = |e: &SyncEngine, id| e.vault.lock().unwrap().get_sync_peer_shared_secret(&id).unwrap().unwrap();
    assert_eq!(secret(&a, b_id).as_slice(), secret(&b, a.identity().device_id).as_slice());
}
