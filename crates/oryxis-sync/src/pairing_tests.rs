//! Pairing against someone who sits between the two devices, or who is
//! not the device it says it is. The two-engine happy paths are in
//! `tests`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use oryxis_vault::VaultStore;
use uuid::Uuid;

use crate::config::{SyncConfig, SyncMode};
use crate::crypto::DeviceIdentity;
use crate::engine::{SyncEngine, SyncListener};
use crate::pake::{Exchange, Role};
use crate::protocol::{SyncMessage, PROTOCOL_VERSION};
use crate::transport::{create_client_endpoint, create_server_endpoint, recv_message, send_message};

fn engine(name: &str, listener: Option<Arc<SyncListener>>) -> (SyncEngine, std::net::SocketAddr) {
    let dir = tempfile::tempdir().unwrap().keep();
    let mut vault = VaultStore::open(dir.join("vault.db")).unwrap();
    vault.set_master_password("test").unwrap();
    let config = SyncConfig { enabled: true, mode: SyncMode::Manual, ..SyncConfig::default() };
    let mut engine = SyncEngine::new(config, DeviceIdentity::generate(name), Arc::new(Mutex::new(vault)));
    if let Some(listener) = listener {
        engine = engine.with_listener(listener);
    }
    engine.start().unwrap();
    let port = engine.listen_port();
    (engine, format!("127.0.0.1:{port}").parse().unwrap())
}

fn peers(e: &SyncEngine) -> Vec<Uuid> {
    e.vault.lock().unwrap().list_sync_peers().unwrap().into_iter().map(|p| p.peer_id).collect()
}

/// A code that is not the hosted one.
fn other_than(code: &str) -> String {
    if code == "000000" { "000001".into() } else { "000000".into() }
}

async fn dial(addr: std::net::SocketAddr) -> (quinn::Connection, quinn::SendStream, quinn::RecvStream) {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let conn = create_client_endpoint().unwrap().connect(addr, "oryxis-sync").unwrap().await.unwrap();
    let (send, recv) = conn.open_bi().await.unwrap();
    (conn, send, recv)
}

/// Send `msg` as a stranger and return the host's answer.
async fn ask(addr: std::net::SocketAddr, msg: SyncMessage) -> SyncMessage {
    let (_conn, mut send, mut recv) = dial(addr).await;
    send_message(&mut send, &msg).await.unwrap();
    recv_message(&mut recv).await.unwrap()
}

/// The device in the middle passes every message on untouched, over its
/// own two connections. Before v15 this is where it read the code.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_middleman_who_forwards_everything_pairs_no_one_and_reads_no_code() {
    let (host, host_addr) = engine("host", None);
    let (joiner, _) = engine("joiner", None);
    let code = host.handle().start_hosting_pairing();

    let middle = create_server_endpoint(&Uuid::new_v4(), 0).unwrap();
    let middle_addr = format!("127.0.0.1:{}", middle.local_addr().unwrap().port()).parse().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let forwarding = tokio::spawn(async move {
        let from_joiner = middle.accept().await.unwrap().await.unwrap();
        let (mut to_joiner, mut joiner_rx) = from_joiner.accept_bi().await.unwrap();
        let (_conn, mut to_host, mut host_rx) = dial(host_addr).await;
        loop {
            let Ok(msg) = recv_message(&mut joiner_rx).await else { break };
            log.lock().unwrap().extend(crate::protocol::encode_message(&msg).unwrap());
            if send_message(&mut to_host, &msg).await.is_err() {
                break;
            }
            let Ok(msg) = recv_message(&mut host_rx).await else { break };
            log.lock().unwrap().extend(crate::protocol::encode_message(&msg).unwrap());
            if send_message(&mut to_joiner, &msg).await.is_err() {
                break;
            }
        }
    });

    let refused = joiner.handle().join_pairing(middle_addr, code.clone()).await;
    assert!(refused.is_err(), "{refused:?}");
    let _ = tokio::time::timeout(Duration::from_secs(5), forwarding).await;
    assert!(peers(&host).is_empty() && peers(&joiner).is_empty());
    let seen = seen.lock().unwrap();
    assert!(seen.len() > 100, "the exchange went through the middle");
    assert!(!seen.windows(6).any(|w| w == code.as_bytes()), "the code was on the wire");
}

/// Answering in the host's place takes the code. A guess is worth one try.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_impostor_host_without_the_code_is_refused() {
    let (joiner, _) = engine("joiner", None);
    let fake = create_server_endpoint(&Uuid::new_v4(), 0).unwrap();
    let addr = format!("127.0.0.1:{}", fake.local_addr().unwrap().port()).parse().unwrap();
    let impostor = tokio::spawn(async move {
        let conn = fake.accept().await.unwrap().await.unwrap();
        let (mut send, mut recv) = conn.accept_bi().await.unwrap();
        let SyncMessage::PairingHello { pake, .. } = recv_message(&mut recv).await.unwrap() else { panic!() };
        let (exchange, element) = Exchange::start(Role::Host, "111111");
        send_message(&mut send, &SyncMessage::PairingPake { pake: element }).await.unwrap();
        let binding = crate::engine::derive_session_exporter(&conn).unwrap();
        let keys = exchange.finish(&pake, &binding).unwrap();
        let SyncMessage::PairingJoin { sealed } = recv_message(&mut recv).await.unwrap() else { panic!() };
        assert!(keys.open(Role::Joiner, &sealed).unwrap().is_none(), "the joiner's identity stays closed");
        let me = DeviceIdentity::generate("impostor");
        let sealed = keys.seal(Role::Host, &me, "host".into(), 0, [1; 32]).unwrap();
        send_message(&mut send, &SyncMessage::PairingWelcome { sealed }).await.unwrap();
        let _ = recv_message(&mut recv).await;
    });
    let refused = joiner.handle().join_pairing(addr, "222222".into()).await;
    assert!(refused.is_err());
    impostor.await.unwrap();
    assert!(peers(&joiner).is_empty());
}

/// Attempts opened side by side share the source's cap.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn parallel_attempts_do_not_get_past_the_cap() {
    let (host, addr) = engine("host", None);
    let _code = host.handle().start_hosting_pairing();
    let mut open = Vec::new();
    let mut answered = 0;
    for _ in 0..8 {
        let (conn, mut send, mut recv) = dial(addr).await;
        let (_, pake) = Exchange::start(Role::Joiner, "333333");
        let hello = SyncMessage::PairingHello { protocol_version: PROTOCOL_VERSION, host_device_id: None, pake };
        send_message(&mut send, &hello).await.unwrap();
        answered += matches!(recv_message(&mut recv).await.unwrap(), SyncMessage::PairingPake { .. }) as u32;
        open.push((conn, send, recv));
    }
    assert_eq!(answered, crate::engine::MAX_PAIRING_ATTEMPTS);
}

/// A device before v15 is told what to do, and the code it sent in clear
/// stops working.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_device_is_told_to_update_and_its_code_is_retired() {
    let (host, addr) = engine("host", None);
    let (joiner, _) = engine("joiner", None);
    let code = host.handle().start_hosting_pairing();
    let old_request = |code: String| SyncMessage::PairingRequest {
        device_id: Uuid::new_v4(),
        device_name: "old".into(),
        public_key: vec![1; 32],
        pairing_code: code,
        listen_port: 1,
        x25519_pub: vec![2; 32],
    };
    let answer = ask(addr, old_request(other_than(&code))).await;
    assert!(matches!(&answer, SyncMessage::PairingRejected { reason } if reason.contains("Update both")), "{answer:?}");
    assert!(host.hosting_pairing.lock().unwrap().is_some(), "a wrong code retires nothing");
    let answer = ask(addr, old_request(code.clone())).await;
    assert!(matches!(answer, SyncMessage::PairingRejected { .. }));
    assert!(joiner.handle().join_pairing(addr, code).await.is_err());
    assert!(peers(&host).is_empty());

    let answer = ask(addr, SyncMessage::PairingHello { protocol_version: 99, host_device_id: None, pake: vec![] }).await;
    assert!(matches!(&answer, SyncMessage::PairingRejected { reason } if reason.contains("Update both")), "{answer:?}");
}

/// Two vaults behind one port showing a code each: a link reaches the one
/// it names, a typed code the one that showed its code last.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pairing_reaches_the_vault_it_is_meant_for() {
    let listener = SyncListener::bind(0, None).unwrap();
    let (work, addr) = engine("work", Some(listener.clone()));
    let (home, _) = engine("home", Some(listener.clone()));
    let (x, _) = engine("laptop", None);
    let (y, _) = engine("tablet", None);
    let work_code = work.handle().start_hosting_pairing();
    let home_code = home.handle().start_hosting_pairing();

    y.handle().join_pairing(addr, home_code).await.unwrap();
    x.handle().join_pairing_inner(addr, &work_code, Some(work.identity().device_id)).await.unwrap();
    assert_eq!(peers(&x), vec![work.identity().device_id]);
    assert_eq!(peers(&y), vec![home.identity().device_id]);

    // The older of two codes is reached through its link.
    let work_code = work.handle().start_hosting_pairing();
    let _home_code = home.handle().start_hosting_pairing();
    let (z, _) = engine("phone", None);
    assert!(z.handle().join_pairing(addr, work_code.clone()).await.is_err());
    z.handle().join_pairing_inner(addr, &work_code, Some(work.identity().device_id)).await.unwrap();
    assert_eq!(peers(&z), vec![work.identity().device_id]);
}

/// The right code from a device other than the one the link names.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_link_is_only_answered_by_the_device_it_names() {
    let (host, addr) = engine("host", None);
    let (joiner, _) = engine("joiner", None);
    let code = host.handle().start_hosting_pairing();
    let refused = joiner.handle().join_pairing_inner(addr, &code, Some(Uuid::new_v4())).await;
    assert!(refused.is_err());
    assert!(peers(&joiner).is_empty());
}
