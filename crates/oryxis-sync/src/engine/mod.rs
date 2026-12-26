use std::collections::{HashMap, VecDeque};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use uuid::Uuid;

/// Hard cap on concurrent per-sender sessions tracked by the relay
/// inbox demux. A bearer-token holder cycling fresh `X-Sender-Id`
/// UUIDs would otherwise force the receiver to allocate an mpsc and
/// spawn a task per id without bound. 64 covers any realistic
/// fleet size and triggers FIFO eviction beyond that.
const MAX_RELAY_SESSIONS: usize = 64;

/// FIFO-evicting map from a peer's sender id to the mpsc channel
/// feeding its in-flight session. When the map reaches
/// [`MAX_RELAY_SESSIONS`], the oldest entry is dropped (its sender
/// closes, the spawned session task winds down on next `recv`)
/// before the new entry is inserted.
struct BoundedSessionMap {
    map: HashMap<Uuid, tokio::sync::mpsc::UnboundedSender<SyncMessage>>,
    fifo: VecDeque<Uuid>,
}

impl BoundedSessionMap {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            fifo: VecDeque::new(),
        }
    }

    fn get(&self, k: &Uuid) -> Option<&tokio::sync::mpsc::UnboundedSender<SyncMessage>> {
        self.map.get(k)
    }

    fn remove(&mut self, k: &Uuid) {
        if self.map.remove(k).is_some() {
            self.fifo.retain(|x| x != k);
        }
    }

    fn insert(&mut self, k: Uuid, tx: tokio::sync::mpsc::UnboundedSender<SyncMessage>) {
        if self.map.contains_key(&k) {
            // Re-insert wins; refresh FIFO position so the renewed
            // session isn't evicted before older idle peers.
            self.fifo.retain(|x| x != &k);
        } else if self.map.len() >= MAX_RELAY_SESSIONS {
            if let Some(evict) = self.fifo.pop_front() {
                self.map.remove(&evict);
                tracing::warn!(
                    "relay session map at cap ({}), evicting {evict}",
                    MAX_RELAY_SESSIONS
                );
            }
        }
        self.map.insert(k, tx);
        self.fifo.push_back(k);
    }
}

use oryxis_vault::VaultStore;

use crate::config::SyncConfig;
use crate::crypto::{self, DeviceIdentity};
use crate::discovery;
use crate::error::SyncError;
use crate::protocol::SyncMessage;
use crate::transport;

/// Events emitted by the sync engine for the UI.
#[derive(Debug, Clone)]
pub enum SyncEvent {
    PeerDiscovered {
        device_id: Uuid,
        device_name: String,
        /// The peer's listen address. For mDNS-discovered peers this
        /// is the actual `ip:port` advertised on the LAN, so the UI
        /// can pre-fill the pairing target with one click.
        addr: SocketAddr,
        via: discovery::DiscoveryMethod,
    },
    PairingCodeGenerated {
        code: String,
    },
    PairingCompleted {
        device_id: Uuid,
        device_name: String,
    },
    PairingFailed {
        reason: String,
    },
    SyncStarted {
        peer_id: Uuid,
    },
    SyncCompleted {
        peer_id: Uuid,
        pushed: usize,
        pulled: usize,
    },
    SyncFailed {
        peer_id: Uuid,
        error: String,
    },
    PeerOnline {
        device_id: Uuid,
    },
    PeerOffline {
        device_id: Uuid,
    },
    /// The signaling-server heartbeat just successfully POSTed our
    /// public address. Emitted on each *new* public IP (re-registers
    /// for the same IP are silent). Tells the user "remote pairing
    /// will find me at this address now".
    SignalingRegistered {
        ip: String,
        port: u16,
    },
    /// Either the STUN probe or the signaling POST failed; the
    /// heartbeat will retry on its next tick. Surfaced so the user
    /// knows cross-network pairing isn't currently reachable.
    SignalingFailed {
        reason: String,
    },
    /// A peer attempted to handshake with a protocol version this
    /// build doesn't speak. Surfaced so the UI can prompt the user
    /// to update (or update the peer). Fired from both sides:
    /// server when an incoming Hello mismatches, and client when an
    /// outgoing HelloAck does.
    VersionMismatch {
        peer_id: Uuid,
        peer_version: u32,
        local_version: u32,
    },
    /// A paired peer hasn't synced in long enough that the tombstone
    /// GC window (30 days, see [`TOMBSTONE_TTL_DAYS`]) is closing in
    /// on it. Fired at boot for every peer with
    /// `last_synced_at < now - 25 days` so the UI can nudge the user
    /// to bring the peer online before deletes silently resurrect.
    PeerStaleWarning {
        peer_id: Uuid,
        days_since_sync: i64,
    },
}

/// State for a device that is currently hosting a pairing code and
/// waiting for a peer to join. Lives behind a `Mutex` shared between
/// the engine, its `SyncHandle`s, and the QUIC accept loop. Visible
/// to the submodules so `pairing.rs` can validate against it.
pub(crate) struct HostingPairing {
    pub(crate) code: String,
    pub(crate) expires_at: Instant,
    /// Attempts taken on this code, per source. Key is a short label that
    /// identifies the joiner network identity:
    ///   `quic:<ip>` for direct LAN / cross-NAT QUIC dial
    ///   `relay:<device_id>` for relay-routed sessions
    /// See `pairing::reserve_attempt` for the two caps it feeds.
    pub(super) attempts_by_source: HashMap<String, u32>,
}

/// Max attempts a single joiner source can make against the hosted code
/// before that source is rejected. Conservative: the legitimate joiner
/// types the code once, so 3 tries is enough room for a typo and well
/// below the brute-force regime.
pub(super) const MAX_PAIRING_ATTEMPTS: u32 = 3;

/// Max attempts on one hosted code over every source together. With a
/// million codes, whoever cycles sources gets through with a chance of 1
/// in 33,000 before the user has to show a new code.
pub(super) const MAX_PAIRING_TOTAL_ATTEMPTS: u32 = 30;

/// Settings key remembering the port an automatic bind landed on. It is
/// deliberately NOT `sync_listen_port` (which stays the user's own `0` =
/// "pick one for me") and it is device-local: `portable.rs` denies it,
/// and settings do not sync, so one machine's port can never become
/// another's.
const AUTO_PORT_SETTING: &str = "sync_listen_port_auto";

/// Whether a LAN sighting of `seen` is news for a peer whose recorded
/// endpoint is `stored`.
///
/// Pure so the rule is testable without a bus: mDNS republishes
/// constantly, so "the address we already hold" must not become a vault
/// write per announcement. A peer with NO endpoint (paired over the
/// relay, or the `0.0.0.0` sentinel the session code reads as "no direct
/// route") gains one here, which is exactly what a sighting on the same
/// network means.
pub(crate) fn lan_endpoint_is_news(
    stored_ip: Option<&str>,
    stored_port: Option<u16>,
    seen: SocketAddr,
) -> bool {
    if seen.port() == 0 {
        return false;
    }
    // A link-local v6 address is only meaningful with the interface it
    // was seen on, and the dial drops the scope, so recording one would
    // replace a working endpoint with an address that can never connect.
    // (`is_unicast_link_local` is still unstable, hence the prefix test.)
    if let std::net::IpAddr::V6(v6) = seen.ip() {
        if v6.segments()[0] & 0xffc0 == 0xfe80 {
            return false;
        }
    }
    match (stored_ip, stored_port) {
        (Some(ip), Some(port)) => ip != seen.ip().to_string() || port != seen.port(),
        _ => true,
    }
}

/// Record a LAN sighting as a known peer's endpoint.
///
/// Known peers only: a sighting never creates a row, so an unpaired
/// device announcing itself writes nothing. An impostor announcing a
/// PAIRED device's id can re-point the dial, and
/// `crypto::verify_session_handshake` refuses it on the far side, so
/// the whole cost of that lie is one 5s direct-tier timeout before the
/// relay fallback; it can never open a session.
pub(crate) fn remember_lan_endpoint(
    vault: &Arc<std::sync::Mutex<VaultStore>>,
    device_id: Uuid,
    addr: SocketAddr,
) {
    let Ok(vault) = vault.lock() else {
        return;
    };
    let Ok(peers) = vault.list_sync_peers() else {
        return;
    };
    let Some(peer) = peers.iter().find(|p| p.peer_id == device_id) else {
        return;
    };
    if !lan_endpoint_is_news(peer.last_known_ip.as_deref(), peer.last_known_port, addr) {
        return;
    }
    match vault.update_sync_peer_endpoint(&device_id, &addr.ip().to_string(), addr.port()) {
        Ok(()) => tracing::info!("sync: peer {device_id} is now at {addr} on this network"),
        Err(e) => tracing::warn!("sync: could not record {device_id}'s address: {e}"),
    }
}

/// Tombstones older than this drop on engine boot. Should outlive any
/// realistic offline gap between a paired peer's syncs; a peer that
/// reconnects after the window will silently miss the deletion (and
/// the table won't grow forever in exchange).
const TOMBSTONE_TTL_DAYS: u32 = 30;

/// Delay before the signaling heartbeat's next attempt after `n`
/// consecutive failures: 2min, 4min, 8min, ... capped at 30min. Keeps
/// an unreachable endpoint (blocked domain, dead server) from being
/// probed every 60s tick forever; a success resets the ladder.
fn heartbeat_backoff(consecutive_failures: u32) -> std::time::Duration {
    let base = 120u64;
    let cap = 1800u64;
    let exp = consecutive_failures.saturating_sub(1).min(6);
    std::time::Duration::from_secs((base << exp).min(cap))
}

mod listener;
mod manifest;
mod pairing;
mod relay_glue;
mod session;
mod snapshot;

pub use listener::SyncListener;
pub use pairing::{
    format_pairing_link, parse_pairing_link, sanitize_device_name, PeerGuard, DEVICE_NAME_MAX_CHARS,
};
pub use snapshot::{build_full_snapshot, merge_snapshot, vault_signature};

// Re-exported so `crate::engine::build_manifest` etc. still resolve
// for the in-crate integration tests after the manifest split.
#[allow(unused_imports)]
pub(crate) use manifest::{apply_records, build_manifest, collect_records};
use relay_glue::run_relay_inbound_session;
pub(crate) use session::derive_session_exporter;
use session::{handle_incoming, sync_all_peers, Route};

/// P2P sync engine.
pub struct SyncEngine {
    config: SyncConfig,
    identity: DeviceIdentity,
    /// `pub(crate)` so the in-crate integration tests can inspect the
    /// vault after a pairing / sync round-trip.
    pub(crate) vault: Arc<std::sync::Mutex<VaultStore>>,
    event_tx: mpsc::UnboundedSender<SyncEvent>,
    event_rx: Option<mpsc::UnboundedReceiver<SyncEvent>>,
    shutdown_tx: Option<tokio::sync::broadcast::Sender<()>>,
    /// Set while this device is hosting a pairing code (single-shot:
    /// cleared once a peer successfully pairs, or on expiry / cancel).
    /// `pub(crate)` so the per-source attempt-cap regression test in
    /// `tests.rs` can inspect that the hosted code survives a noisy
    /// joiner.
    pub(crate) hosting_pairing: Arc<std::sync::Mutex<Option<HostingPairing>>>,
    /// The QUIC port the server actually bound, known only after
    /// `start()`. Advertised to joiners in `PairingRequest` so the
    /// host can sync back to us.
    bound_port: u16,
    /// mDNS registration and browser handles. The `ServiceDaemon`
    /// drops would deregister the device from the LAN, so we have
    /// to keep them owned by the engine for as long as sync is up.
    /// Previously these were stack locals in `start()` and dropped
    /// the moment the function returned, silently disabling LAN
    /// discovery. Cleared in `stop()` to release the daemons.
    mdns_register: Option<mdns_sd::ServiceDaemon>,
    mdns_browse: Option<mdns_sd::ServiceDaemon>,
    /// The device's shared listener, when this engine is one of several
    /// (one per open vault): it attaches to it instead of binding a
    /// port of its own (`listener`). `None` = its own listener, as a
    /// lone engine (and every engine in the crate's tests) has.
    listener: Option<Arc<SyncListener>>,
    /// Refuses pairing an identity another local vault already paired.
    guard: PeerGuard,
}

impl SyncEngine {
    /// Serve on the device's shared listener instead of a port of its
    /// own. Call before `start()`.
    pub fn with_listener(mut self, listener: Arc<SyncListener>) -> Self {
        self.listener = Some(listener);
        self
    }

    /// Refuse pairing an identity another local vault already paired
    /// (`PeerGuard`). Call before `start()`.
    pub fn with_peer_guard(mut self, guard: PeerGuard) -> Self {
        self.guard = guard;
        self
    }

    /// The route this engine serves incoming sessions as.
    fn route(&self) -> Route {
        Route {
            vault: self.vault.clone(),
            identity: self.identity.clone(),
            event_tx: self.event_tx.clone(),
            hosting_pairing: self.hosting_pairing.clone(),
            guard: self.guard.clone(),
        }
    }

    /// Create a new sync engine. Call `start()` to begin background tasks.
    pub fn new(
        config: SyncConfig,
        identity: DeviceIdentity,
        vault: Arc<std::sync::Mutex<VaultStore>>,
    ) -> Self {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        Self {
            config,
            identity,
            vault,
            event_tx,
            event_rx: Some(event_rx),
            shutdown_tx: None,
            hosting_pairing: Arc::new(std::sync::Mutex::new(None)),
            listener: None,
            guard: PeerGuard::default(),
            bound_port: 0,
            mdns_register: None,
            mdns_browse: None,
        }
    }

    /// Take the event receiver (can only be called once).
    pub fn take_events(&mut self) -> Option<mpsc::UnboundedReceiver<SyncEvent>> {
        self.event_rx.take()
    }

    /// Start background sync tasks (QUIC listener, mDNS, signaling
    /// heartbeat, auto-sync timer). Not `async` (the body only spawns
    /// detached tasks, it never awaits) but it must be called from
    /// within a Tokio runtime context because of those `tokio::spawn`s.
    pub fn start(&mut self) -> Result<(), SyncError> {
        if !self.config.enabled {
            return Ok(());
        }

        // rustls 0.23 requires an explicit CryptoProvider, and reqwest
        // asks for the no-provider feature, so this line serves the
        // snapshot transports too. aws-lc-rs is the backend russh
        // already links, so the tree carries exactly one.
        // `install_default` errors if already installed, fine, treat as
        // idempotent.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();

        let (shutdown_tx, _) = tokio::sync::broadcast::channel(1);
        self.shutdown_tx = Some(shutdown_tx.clone());

        // Start QUIC server: the device's shared one when there is one
        // (the app's, one per device whatever the number of vaults), else
        // a port of its own with its own accept loop below.
        let own_endpoint = match &self.listener {
            Some(listener) => {
                listener.attach(self.route())?;
                None
            }
            None => Some(self.bind_server_endpoint()?),
        };

        let listen_port = match (&self.listener, &own_endpoint) {
            (Some(listener), _) => listener.port(),
            (None, Some(endpoint)) => endpoint.local_addr().map(|a| a.port()).unwrap_or(0),
            (None, None) => 0,
        };
        // Remember the actually-bound port so `SyncHandle` can advertise
        // it to pairing joiners (the configured port may have been 0),
        // and, when the port was automatic, keep it for the next start
        // (the shared listener's owner remembers its own).
        self.bound_port = listen_port;
        if self.config.listen_port == 0 && own_endpoint.is_some() {
            self.remember_auto_port(listen_port);
        }

        // Start mDNS registration and browsing. The `ServiceDaemon`s
        // have to stay alive for as long as sync is running, so we
        // hand them to the engine. Letting them drop here (the prior
        // behaviour) silently took LAN discovery offline the moment
        // `start()` returned.
        let (discovery_tx, mut discovery_rx) = mpsc::unbounded_channel();
        self.mdns_register =
            discovery::mdns::register(&self.identity.device_id, listen_port).ok();
        self.mdns_browse =
            discovery::mdns::browse(&self.identity.device_id, discovery_tx).ok();

        // Forward discovery events
        let event_tx = self.event_tx.clone();
        let discovery_vault = self.vault.clone();
        let mut shutdown_rx = shutdown_tx.subscribe();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    Some(peer) = discovery_rx.recv() => {
                        // A sighting on the LAN is the freshest address
                        // a paired peer has, and until now nothing wrote
                        // it down: the endpoint recorded AT PAIRING was
                        // the only one tier 1 ever dialled, so a peer
                        // that moved (DHCP, or an automatic listen port
                        // that used to move on every start) stayed
                        // unreachable until it was paired again (#219).
                        remember_lan_endpoint(
                            &discovery_vault,
                            peer.device_id,
                            peer.addr,
                        );
                        let _ = event_tx.send(SyncEvent::PeerDiscovered {
                            device_id: peer.device_id,
                            device_name: String::new(),
                            addr: peer.addr,
                            via: peer.method,
                        });
                    }
                    _ = shutdown_rx.recv() => break,
                }
            }
        });

        // QUIC server accept loop (a port of its own only; the shared
        // listener runs one for every vault).
        if let Some(endpoint) = own_endpoint {
            let route = self.route();
            let mut shutdown_rx = shutdown_tx.subscribe();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        incoming = endpoint.accept() => {
                            if let Some(incoming) = incoming {
                                let route = route.clone();
                                tokio::spawn(async move {
                                    if let Err(e) = handle_incoming(incoming, route).await {
                                        tracing::warn!("Incoming connection failed: {}", e);
                                    }
                                });
                            } else {
                                break;
                            }
                        }
                        _ = shutdown_rx.recv() => break,
                    }
                }
            });
        }

        // Signaling heartbeat. When a signaling URL is configured, ask
        // a STUN server for our public address once a minute and POST
        // it to the signaling server so peers behind a different NAT
        // can `lookup(device_id)` and reach us. No-op LAN-only when
        // `signaling_url` is `None`.
        if let Some(signaling_url) = self.config.signaling_url.clone() {
            let token = self.config.signaling_token.clone().unwrap_or_default();
            let identity = self.identity.clone();
            let bound_port = listen_port;
            let mut shutdown_rx = shutdown_tx.subscribe();
            let heartbeat_tx = self.event_tx.clone();
            tokio::spawn(async move {
                let client = match discovery::signaling::SignalingClient::new(&signaling_url, &token) {
                    Ok(client) => client,
                    Err(e) => {
                        let reason = e.to_string();
                        tracing::warn!("signaling: {reason}");
                        let _ = heartbeat_tx.send(SyncEvent::SignalingFailed { reason });
                        return;
                    }
                };
                let mut ticker =
                    tokio::time::interval(std::time::Duration::from_secs(60));
                let mut last_public_ip: Option<String> = None;
                // The Cloudflare Worker keeps registrations alive for
                // 5min; refresh every 3min to keep a safety margin
                // against the TTL even when our public IP is stable.
                let refresh_interval = std::time::Duration::from_secs(180);
                let mut last_register_at: Option<std::time::Instant> = None;
                // Failure backoff: consecutive STUN/register failures
                // stretch the next attempt (2min, 4min, ... capped at
                // 30min) instead of retrying every tick forever, an
                // unreachable endpoint (e.g. a blocked domain) would
                // otherwise be probed 1440x/day for nothing. Any
                // success resets the ladder.
                let mut consecutive_failures: u32 = 0;
                let mut next_attempt_at = std::time::Instant::now();
                loop {
                    tokio::select! {
                        _ = ticker.tick() => {
                            if std::time::Instant::now() < next_attempt_at {
                                continue;
                            }
                            // Fresh ephemeral UDP socket per probe; the STUN
                            // server's reply tells us the NAT mapping it sees.
                            let socket = match tokio::net::UdpSocket::bind("0.0.0.0:0").await {
                                Ok(s) => s,
                                Err(e) => {
                                    let reason = format!("STUN bind failed: {e}");
                                    tracing::warn!("signaling: {reason}");
                                    let _ = heartbeat_tx.send(SyncEvent::SignalingFailed { reason });
                                    consecutive_failures += 1;
                                    next_attempt_at = std::time::Instant::now()
                                        + heartbeat_backoff(consecutive_failures);
                                    continue;
                                }
                            };
                            let pub_addr = match discovery::stun::get_public_addr(&socket).await {
                                Ok(a) => a,
                                Err(e) => {
                                    let reason = format!("STUN failed: {e}");
                                    tracing::warn!("signaling: {reason}");
                                    let _ = heartbeat_tx.send(SyncEvent::SignalingFailed { reason });
                                    consecutive_failures += 1;
                                    next_attempt_at = std::time::Instant::now()
                                        + heartbeat_backoff(consecutive_failures);
                                    continue;
                                }
                            };
                            let ip = pub_addr.ip().to_string();
                            // Re-register when the public IP changes
                            // (Wi-Fi roam, cell handoff) OR when the
                            // last register is older than the refresh
                            // interval. The Worker's KV entry has a
                            // 5-min TTL, so refreshing every 3 min
                            // keeps the device discoverable.
                            let ip_changed = last_public_ip.as_deref() != Some(ip.as_str());
                            let needs_refresh = last_register_at
                                .is_none_or(|t| t.elapsed() >= refresh_interval);
                            if !ip_changed && !needs_refresh {
                                continue;
                            }
                            match client.register(&identity, &ip, bound_port).await {
                                Ok(()) => {
                                    tracing::info!(
                                        "signaling: registered {} -> {}:{}",
                                        identity.device_id, ip, bound_port
                                    );
                                    last_public_ip = Some(ip.clone());
                                    last_register_at = Some(std::time::Instant::now());
                                    consecutive_failures = 0;
                                    let _ = heartbeat_tx.send(SyncEvent::SignalingRegistered {
                                        ip,
                                        port: bound_port,
                                    });
                                }
                                Err(e) => {
                                    let reason = format!("register failed: {e}");
                                    tracing::warn!("signaling: {reason}");
                                    let _ = heartbeat_tx.send(SyncEvent::SignalingFailed { reason });
                                    consecutive_failures += 1;
                                    next_attempt_at = std::time::Instant::now()
                                        + heartbeat_backoff(consecutive_failures);
                                }
                            }
                        }
                        _ = shutdown_rx.recv() => {
                            // Best-effort unregister so the entry
                            // doesn't linger for the full 5 min TTL
                            // after the user turns sync off or quits.
                            // Only call if we have something to undo:
                            // a never-registered task has nothing to
                            // delete and we don't want a 404 in logs.
                            // Nested `if let` (not chained `&&`) since
                            // this crate is on edition 2021, where
                            // let-chains aren't stable.
                            if last_register_at.is_some() {
                                if let Err(e) = client.unregister(&identity).await {
                                    tracing::debug!("signaling: unregister on shutdown: {e}");
                                }
                            }
                            break;
                        }
                    }
                }
            });
        }

        // Auto-sync timer (if mode == Auto)
        if self.config.mode == crate::config::SyncMode::Auto {
            let interval = self.config.auto_interval_secs;
            let vault = self.vault.clone();
            let identity = self.identity.clone();
            let config = self.config.clone();
            let event_tx = self.event_tx.clone();
            let mut shutdown_rx = shutdown_tx.subscribe();
            tokio::spawn(async move {
                let mut ticker = tokio::time::interval(std::time::Duration::from_secs(interval));
                ticker.tick().await; // skip first immediate tick
                loop {
                    tokio::select! {
                        _ = ticker.tick() => {
                            let _ = sync_all_peers(&vault, &identity, &config, &event_tx).await;
                        }
                        _ = shutdown_rx.recv() => break,
                    }
                }
            });
        }

        // Garbage-collect tombstones older than 30 days at boot. The
        // tombstones in `sync_metadata` only need to outlive the gap
        // between a peer's syncs; anything older is dead weight. Cheap
        // single-statement DELETE, runs once per session.
        if let Ok(v) = self.vault.lock() {
            match v.vacuum_tombstones(TOMBSTONE_TTL_DAYS) {
                Ok(0) => {}
                Ok(n) => tracing::info!("sync: vacuumed {n} stale tombstones"),
                Err(e) => tracing::warn!("sync: tombstone vacuum failed: {e}"),
            }
            // Stale-peer warning: nudge the user when a paired peer
            // is approaching the tombstone GC cliff so they can bring
            // it online before deletes silently resurrect. Threshold
            // is 5 days inside the TTL so the user has time to act.
            let warn_after_days = TOMBSTONE_TTL_DAYS.saturating_sub(5) as i64;
            let now = chrono::Utc::now();
            if let Ok(peers) = v.list_sync_peers() {
                for peer in peers.iter().filter(|p| p.is_active) {
                    let Some(last) = peer.last_synced_at else { continue };
                    let days = (now - last).num_days();
                    if days >= warn_after_days {
                        let _ = self.event_tx.send(SyncEvent::PeerStaleWarning {
                            peer_id: peer.peer_id,
                            days_since_sync: days,
                        });
                    }
                }
            }
        }

        // Relay inbox listener. Long-polls the configured relay for
        // any frame addressed to us, demuxes by sender, and spawns a
        // handler task per session. Mirrors the QUIC accept loop but
        // over HTTP. When `signaling_url` isn't set there's no relay
        // to listen on, so this task is skipped entirely.
        if let Some(relay_url) = self.config.signaling_url.clone() {
            let token = self.config.signaling_token.clone().unwrap_or_default();
            let my_id = self.identity.device_id;
            let vault = self.vault.clone();
            let identity = self.identity.clone();
            let event_tx = self.event_tx.clone();
            let hosting_pairing = self.hosting_pairing.clone();
            let guard = self.guard.clone();
            let mut shutdown_rx = shutdown_tx.subscribe();
            // Cloned into the listener so every spawned session can
            // subscribe and die with the engine instead of lingering
            // until its transport errors out.
            let session_shutdown_tx = shutdown_tx.clone();
            tokio::spawn(async move {
                let client = match crate::relay::RelayClient::new(&relay_url, &token, my_id) {
                    Ok(client) => client,
                    Err(e) => {
                        let reason = e.to_string();
                        tracing::warn!("relay: {reason}");
                        let _ = event_tx.send(SyncEvent::SignalingFailed { reason });
                        return;
                    }
                };
                // device_id -> mpsc to its in-flight session. New
                // senders trigger a fresh server-side session.
                let sessions: Arc<std::sync::Mutex<BoundedSessionMap>> =
                    Arc::new(std::sync::Mutex::new(BoundedSessionMap::new()));
                // Transient-error backoff, doubling up to 5 minutes.
                // An unreachable relay (blocked endpoint, machine
                // offline, server gone) must not be hammered every
                // couple of seconds forever; a success resets it.
                let mut retry_delay = std::time::Duration::from_secs(2);
                const RETRY_DELAY_MAX: std::time::Duration =
                    std::time::Duration::from_secs(300);
                loop {
                    tokio::select! {
                        biased;
                        _ = shutdown_rx.recv() => break,
                        recvd = client.recv(my_id) => {
                            let (from, msg) = match recvd {
                                Ok(pair) => {
                                    retry_delay = std::time::Duration::from_secs(2);
                                    pair
                                }
                                Err(crate::SyncError::RelayUnavailable(detail)) => {
                                    // Permanent server-side condition
                                    // (404/410/501). Retrying just burns
                                    // network + battery; log loud once,
                                    // surface a SignalingFailed event
                                    // so the user sees why relay sync
                                    // went quiet, then exit the poll
                                    // task. Local mDNS + STUN paths
                                    // keep running because this loop
                                    // is the relay-specific path only.
                                    tracing::warn!(
                                        "relay inbox unavailable, giving up: {detail}"
                                    );
                                    let _ = event_tx.send(SyncEvent::SignalingFailed {
                                        reason: format!(
                                            "Relay inbox unavailable: {detail}"
                                        ),
                                    });
                                    break;
                                }
                                Err(e) => {
                                    tracing::debug!(
                                        "relay inbox: {e} (retrying in {}s)",
                                        retry_delay.as_secs()
                                    );
                                    // Exponential backoff between
                                    // retries: a one-off glitch retries
                                    // quickly, a dead/blocked endpoint
                                    // settles at one attempt per 5min
                                    // instead of hammering forever.
                                    // Still shutdown-responsive.
                                    tokio::select! {
                                        _ = shutdown_rx.recv() => break,
                                        _ = tokio::time::sleep(retry_delay) => {}
                                    }
                                    retry_delay =
                                        (retry_delay * 2).min(RETRY_DELAY_MAX);
                                    continue;
                                }
                            };
                            // Forward to an existing session if any.
                            // Mutex poison: recover the inner value
                            // (the map is just a routing table; a
                            // panicked holder doesn't corrupt the
                            // routing semantics) so a single bad
                            // session can't kill the whole relay
                            // demux. Same pattern relay/main.rs:117
                            // uses for its rate-limiter bucket.
                            {
                                let mut map = match sessions.lock() {
                                    Ok(g) => g,
                                    Err(p) => p.into_inner(),
                                };
                                if let Some(tx) = map.get(&from) {
                                    if tx.send(msg.clone()).is_ok() {
                                        continue;
                                    }
                                    map.remove(&from);
                                }
                            }
                            // No active session: spawn one. PairingHello
                            // and RelayHello are the only valid session
                            // openers; other messages are dropped.
                            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
                            match sessions.lock() {
                                Ok(mut g) => g.insert(from, tx.clone()),
                                Err(p) => p.into_inner().insert(from, tx.clone()),
                            }
                            let _ = tx.send(msg);
                            let session_client = client.clone();
                            let vault = vault.clone();
                            let identity = identity.clone();
                            let event_tx = event_tx.clone();
                            let hosting_pairing = hosting_pairing.clone();
                            let guard = guard.clone();
                            let sessions = sessions.clone();
                            let mut session_shutdown_rx =
                                session_shutdown_tx.subscribe();
                            tokio::spawn(async move {
                                // The per-recv idle timeout inside
                                // `SessionTransport::RelayServer` bounds a
                                // silent peer; this select makes `stop()`
                                // tear the session down immediately
                                // instead of waiting that timeout out.
                                tokio::select! {
                                    _ = run_relay_inbound_session(
                                        session_client,
                                        from,
                                        rx,
                                        Route { vault, identity, event_tx, hosting_pairing, guard },
                                    ) => {}
                                    _ = session_shutdown_rx.recv() => {
                                        tracing::debug!(
                                            "relay session with {from} aborted on engine stop"
                                        );
                                    }
                                }
                                match sessions.lock() {
                                    Ok(mut g) => g.remove(&from),
                                    Err(p) => p.into_inner().remove(&from),
                                };
                            });
                        }
                    }
                }
            });
        }

        tracing::info!("Sync engine started (port {})", listen_port);
        Ok(())
    }

    /// Stop all background tasks.
    pub fn stop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        // Off the shared listener: its next session for this vault's
        // peers finds no route (and the first remaining one says Bye).
        if let Some(listener) = &self.listener {
            listener.detach(&self.identity.device_id);
        }
        // Shut the mDNS daemons down so we deregister from the LAN as
        // soon as the user toggles sync off. Dropping the handle is NOT
        // enough: `ServiceDaemon` has no `Drop`, its daemon thread runs
        // until an explicit `Command::Exit`, and the struct holds its
        // own command-sender clone, so a bare drop leaked two OS threads
        // plus their multicast sockets per enable/disable cycle and kept
        // answering queries after sync was off. `shutdown()` sends that
        // exit (its cleanup path unregisters); best-effort, the socket
        // dies with the last handle regardless.
        if let Some(mdns) = self.mdns_register.take() {
            let _ = mdns.shutdown();
        }
        if let Some(mdns) = self.mdns_browse.take() {
            let _ = mdns.shutdown();
        }
    }

    /// Get a cheap, cloneable handle for triggering syncs and pairing
    /// without owning the engine. The engine stays put in app state
    /// while the handle can be moved into a background `Task`. Call
    /// after `start()` so `bound_port` is the real listener.
    pub fn handle(&self) -> SyncHandle {
        SyncHandle {
            config: self.config.clone(),
            identity: self.identity.clone(),
            vault: self.vault.clone(),
            event_tx: self.event_tx.clone(),
            hosting_pairing: self.hosting_pairing.clone(),
            guard: self.guard.clone(),
            listen_port: self.bound_port,
        }
    }

    /// Get the device identity.
    pub fn identity(&self) -> &DeviceIdentity {
        &self.identity
    }

    /// The QUIC port the server bound. Zero until `start()` has run.
    pub fn listen_port(&self) -> u16 {
        self.bound_port
    }

    /// Bind the QUIC server, keeping an AUTOMATIC port across restarts.
    ///
    /// `listen_port = 0` means "any free port", and it used to mean a
    /// different one on every start, which quietly expired every
    /// pairing: a peer dials the endpoint it recorded when it paired,
    /// so a port that moves under it makes the direct tier fail from
    /// the first restart onwards (#219). The port a first automatic
    /// bind lands on is therefore written down and asked for again.
    ///
    /// It stays a PREFERENCE, never a requirement: if something else
    /// holds it now, the bind falls back to an OS-assigned port and
    /// that one is remembered instead. Refusing to start sync over a
    /// port nobody chose would cost more than the address it protects,
    /// and the LAN sighting path above repairs the peers that cared.
    ///
    /// A configured (non-zero) port is untouched by all of this: the
    /// user named it, so failing to bind it stays an error.
    fn bind_server_endpoint(&self) -> Result<quinn::Endpoint, SyncError> {
        if self.config.listen_port != 0 {
            return transport::create_server_endpoint(
                &self.identity.device_id,
                self.config.listen_port,
            );
        }
        if let Some(port) = self.remembered_auto_port() {
            match transport::create_server_endpoint(&self.identity.device_id, port) {
                Ok(endpoint) => return Ok(endpoint),
                Err(e) => tracing::warn!(
                    "sync: the remembered listen port {port} is unavailable ({e}); \
                     taking a new one"
                ),
            }
        }
        transport::create_server_endpoint(&self.identity.device_id, 0)
    }

    /// The port a previous automatic bind landed on, if any.
    fn remembered_auto_port(&self) -> Option<u16> {
        let vault = self.vault.lock().ok()?;
        let raw = vault.get_setting(AUTO_PORT_SETTING).ok()??;
        raw.parse::<u16>().ok().filter(|p| *p != 0)
    }

    /// Write down the port an automatic bind landed on, so the next
    /// start asks for it. Silent on failure: this is an optimisation
    /// for the peers, never a condition for sync to run.
    fn remember_auto_port(&self, port: u16) {
        if port == 0 {
            return;
        }
        let Ok(vault) = self.vault.lock() else {
            return;
        };
        let stored = vault.get_setting(AUTO_PORT_SETTING).ok().flatten();
        if stored.as_deref() == Some(port.to_string().as_str()) {
            return;
        }
        if let Err(e) = vault.set_setting(AUTO_PORT_SETTING, &port.to_string()) {
            tracing::warn!("sync: could not remember the listen port: {e}");
        }
    }

    /// Get the config.
    pub fn config(&self) -> &SyncConfig {
        &self.config
    }
}

/// A cheap, cloneable handle for triggering syncs without owning the
/// `SyncEngine`. Every field is `Clone` (the vault is an `Arc`,
/// identity / config are owned `Clone` types, the event sender is an
/// mpsc clone), so a handle can be moved into a background `Task` while
/// the engine itself stays put in app state.
#[derive(Clone)]
pub struct SyncHandle {
    config: SyncConfig,
    identity: DeviceIdentity,
    vault: Arc<std::sync::Mutex<VaultStore>>,
    event_tx: mpsc::UnboundedSender<SyncEvent>,
    hosting_pairing: Arc<std::sync::Mutex<Option<HostingPairing>>>,
    guard: PeerGuard,
    listen_port: u16,
}

/// How long a hosted pairing code stays valid.
const PAIRING_CODE_TTL: Duration = Duration::from_secs(300);

impl SyncHandle {
    /// Sync with every active paired peer. Safe to call from a
    /// background task: it locks the vault only in short bursts, never
    /// across an `.await`.
    pub async fn sync_now(&self) -> Result<(), SyncError> {
        sync_all_peers(&self.vault, &self.identity, &self.config, &self.event_tx).await
    }

    /// Begin hosting a pairing code. Returns the 6-digit code to show
    /// the user; the matching `SyncEvent::PairingCodeGenerated` is also
    /// emitted so any subscriber sees it. The code is single-shot and
    /// expires after `PAIRING_CODE_TTL`.
    pub fn start_hosting_pairing(&self) -> String {
        let code = crypto::generate_pairing_code();
        if let Ok(mut state) = self.hosting_pairing.lock() {
            *state = Some(HostingPairing {
                code: code.clone(),
                expires_at: Instant::now() + PAIRING_CODE_TTL,
                attempts_by_source: HashMap::new(),
            });
        }
        let _ = self
            .event_tx
            .send(SyncEvent::PairingCodeGenerated { code: code.clone() });
        code
    }

    /// Stop hosting a pairing code (user cancelled, or the modal closed).
    pub fn cancel_hosting_pairing(&self) {
        if let Ok(mut state) = self.hosting_pairing.lock() {
            *state = None;
        }
    }

    /// Build the shareable pairing link for the current device + code.
    /// Format: `oryxis://pair/<device-uuid>/<6-digit-code>`. The joiner
    /// pastes this, the link is parsed back into `(device_id, code)`,
    /// and `join_pairing_remote` looks the device up on the signaling
    /// server before running the handshake.
    pub fn pairing_link(&self, code: &str) -> String {
        format_pairing_link(&self.identity.device_id, code)
    }

    /// Join a peer using a pairing link (`oryxis://pair/<device_id>/<code>`).
    /// Requires the signaling URL to be configured, since the device
    /// id has to be resolved to a public `ip:port` before the QUIC
    /// handshake can run. Emits `PairingCompleted` / `PairingFailed`.
    pub async fn join_pairing_remote(&self, link: &str) -> Result<(), SyncError> {
        let (device_id, code) = match parse_pairing_link(link) {
            Some(pair) => pair,
            None => {
                let reason = "Pairing link is not a valid oryxis://pair/... URL".to_string();
                let _ = self
                    .event_tx
                    .send(SyncEvent::PairingFailed { reason: reason.clone() });
                return Err(SyncError::PairingFailed(reason));
            }
        };
        // The link names the host: refused here, before the host stores
        // a pairing this side would refuse after (`PeerGuard`), when it
        // is another local vault's peer already.
        if self.guard.paired_elsewhere(&device_id) {
            let reason = pairing::PAIRED_ELSEWHERE.to_string();
            let _ = self
                .event_tx
                .send(SyncEvent::PairingFailed { reason: reason.clone() });
            return Err(SyncError::PairingFailed(reason));
        }
        let Some(signaling_url) = self.config.signaling_url.clone() else {
            let reason =
                "Signaling URL is not configured; set one in Settings > Sync > Advanced"
                    .to_string();
            let _ = self
                .event_tx
                .send(SyncEvent::PairingFailed { reason: reason.clone() });
            return Err(SyncError::PairingFailed(reason));
        };
        let token = self.config.signaling_token.clone().unwrap_or_default();
        let lookup = match discovery::signaling::SignalingClient::new(&signaling_url, &token)
            .map_err(|e| e.to_string())
        {
            Ok(client) => client.lookup(&device_id).await.map_err(|e| e.to_string()),
            Err(e) => Err(e),
        };
        let lookup = match lookup {
            Ok(l) => l,
            Err(e) => {
                let reason = format!("Signaling lookup failed: {e}");
                let _ = self
                    .event_tx
                    .send(SyncEvent::PairingFailed { reason: reason.clone() });
                return Err(SyncError::PairingFailed(reason));
            }
        };
        let addr: SocketAddr = match format!("{}:{}", lookup.ip, lookup.port).parse() {
            Ok(a) => a,
            Err(e) => {
                let reason = format!("Signaling returned invalid address: {e}");
                let _ = self
                    .event_tx
                    .send(SyncEvent::PairingFailed { reason: reason.clone() });
                return Err(SyncError::PairingFailed(reason));
            }
        };

        // Tier 1: direct QUIC. Bounded at 8s so we don't make the user
        // wait the full 30s pairing budget on every blocked-NAT case.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let direct = tokio::time::timeout(
            std::time::Duration::from_secs(8),
            self.join_pairing_inner(addr, &code, Some(device_id)),
        )
        .await;
        match direct {
            Ok(Ok((device_id, device_name))) => {
                let _ = self.event_tx.send(SyncEvent::PairingCompleted {
                    device_id,
                    device_name,
                });
                return Ok(());
            }
            Ok(Err(e)) => {
                tracing::info!(
                    "direct pairing to {addr} failed ({e}); attempting relay fallback"
                );
            }
            Err(_) => {
                tracing::info!(
                    "direct pairing to {addr} timed out after 8s; attempting relay fallback"
                );
            }
        }

        // Tier 2: relay. The link already carries the host's device id
        // (decoded above) so we don't need any further signaling.
        let inner = self.join_pairing_via_relay(device_id, &code);
        let result =
            tokio::time::timeout(std::time::Duration::from_secs(30), inner).await;
        match result {
            Ok(Ok((dev_id, device_name))) => {
                let _ = self.event_tx.send(SyncEvent::PairingCompleted {
                    device_id: dev_id,
                    device_name,
                });
                Ok(())
            }
            Ok(Err(e)) => {
                let reason = format!("Relay pairing failed: {e}");
                let _ = self
                    .event_tx
                    .send(SyncEvent::PairingFailed { reason: reason.clone() });
                Err(SyncError::PairingFailed(reason))
            }
            Err(_) => {
                let reason =
                    "Relay pairing timed out after 30s. The other device may be offline or need an Oryxis update.".to_string();
                let _ = self
                    .event_tx
                    .send(SyncEvent::PairingFailed { reason: reason.clone() });
                Err(SyncError::PairingFailed(reason))
            }
        }
    }

    /// Join a peer that is hosting a pairing code: connect to `addr`,
    /// run the challenge/response handshake, and on success persist the
    /// host as a peer. Emits `PairingCompleted` / `PairingFailed`.
    pub async fn join_pairing(&self, addr: SocketAddr, code: String) -> Result<(), SyncError> {
        // 30s cap on the whole pairing handshake (QUIC connect +
        // challenge round + accepted). Long enough for slow networks,
        // short enough that the UI doesn't hang forever when the
        // host's QUIC port is firewalled / NAT-blocked.
        let inner = self.join_pairing_inner(addr, &code, None);
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            inner,
        )
        .await;
        match result {
            Ok(Ok((device_id, device_name))) => {
                let _ = self.event_tx.send(SyncEvent::PairingCompleted {
                    device_id,
                    device_name,
                });
                Ok(())
            }
            Ok(Err(e)) => {
                let _ = self.event_tx.send(SyncEvent::PairingFailed {
                    reason: e.to_string(),
                });
                Err(e)
            }
            Err(_) => {
                let reason = format!(
                    "Handshake timed out after 30s; {addr} is unreachable (NAT / firewall?)"
                );
                let _ = self
                    .event_tx
                    .send(SyncEvent::PairingFailed { reason: reason.clone() });
                Err(SyncError::PairingFailed(reason))
            }
        }
    }

    pub(crate) async fn join_pairing_inner(
        &self,
        addr: SocketAddr,
        code: &str,
        // The device a pairing link names; a typed code names none.
        expected_host: Option<Uuid>,
    ) -> Result<(Uuid, String), SyncError> {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let client = transport::create_client_endpoint()?;
        let connection = client
            .connect(addr, "oryxis-sync")
            .map_err(|e| SyncError::Transport(format!("Connect: {}", e)))?
            .await
            .map_err(|e| SyncError::Transport(format!("Handshake: {}", e)))?;
        let (send, recv) = connection
            .open_bi()
            .await
            .map_err(|e| SyncError::Transport(format!("Open stream: {}", e)))?;

        let binding = derive_session_exporter(&connection)?;
        let mut transport = transport::SessionTransport::Quic { send, recv };
        pairing::run_pairing_as_joiner(
            &mut transport,
            &self.identity,
            &self.vault,
            &self.guard,
            self.listen_port,
            code,
            expected_host,
            pairing::PairingChannel { binding, addr: Some(addr) },
        )
        .await
    }

    /// Run a pairing handshake over the relay instead of QUIC. Used
    /// when the joiner can't reach the host's QUIC port (typical for
    /// NAT-blocked / WSL / carrier-grade setups). `host_device_id`
    /// comes from the `oryxis://pair/<host>/<code>` link.
    pub(crate) async fn join_pairing_via_relay(
        &self,
        host_device_id: Uuid,
        code: &str,
    ) -> Result<(Uuid, String), SyncError> {
        let signaling_url = self
            .config
            .signaling_url
            .clone()
            .ok_or_else(|| SyncError::PairingFailed(
                "Relay not configured (Settings > Sync > Advanced > Signaling Server)".into(),
            ))?;
        let token = self.config.signaling_token.clone().unwrap_or_default();
        let client = crate::relay::RelayClient::new(
            &signaling_url,
            &token,
            self.identity.device_id,
        )
        .map_err(|e| SyncError::PairingFailed(e.to_string()))?;
        let mut transport = transport::SessionTransport::RelayClient {
            client,
            peer_id: host_device_id,
            my_id: self.identity.device_id,
            // The pairing exchange seals what it says by itself.
            seal: None,
        };
        pairing::run_pairing_as_joiner(
            &mut transport,
            &self.identity,
            &self.vault,
            &self.guard,
            self.listen_port,
            code,
            Some(host_device_id),
            pairing::PairingChannel {
                binding: crate::pake::relay_channel(&self.identity.device_id, &host_device_id),
                addr: None,
            },
        )
        .await
    }
}

#[cfg(test)]
mod bounded_session_tests {
    use super::*;

    #[test]
    fn evicts_oldest_at_cap() {
        let mut map = BoundedSessionMap::new();
        let mut ids = Vec::new();
        // Fill to cap + 1: the very first insertion must be evicted.
        for _ in 0..(MAX_RELAY_SESSIONS + 1) {
            let id = Uuid::new_v4();
            ids.push(id);
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            map.insert(id, tx);
        }
        assert_eq!(map.map.len(), MAX_RELAY_SESSIONS);
        assert!(
            map.get(&ids[0]).is_none(),
            "oldest entry should have been evicted"
        );
        for id in &ids[1..] {
            assert!(map.get(id).is_some(), "{id} should still be present");
        }
    }

    #[test]
    fn re_insert_refreshes_fifo_position() {
        let mut map = BoundedSessionMap::new();
        let mut ids = Vec::new();
        for _ in 0..MAX_RELAY_SESSIONS {
            let id = Uuid::new_v4();
            ids.push(id);
            let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
            map.insert(id, tx);
        }
        // Touch the oldest: it should now be the freshest, so the
        // NEXT new insertion evicts the *second* original, not the
        // refreshed one.
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        map.insert(ids[0], tx);
        let new_id = Uuid::new_v4();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        map.insert(new_id, tx);
        assert!(map.get(&ids[0]).is_some(), "refreshed entry must survive");
        assert!(
            map.get(&ids[1]).is_none(),
            "second-oldest must be the eviction target"
        );
    }
}


