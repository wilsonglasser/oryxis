//! Pairing-flow helpers extracted from `engine/mod.rs` to keep the
//! file under a sane size.
//!
//! The pairing flow is fundamentally orthogonal to the regular sync
//! session: it runs once per device pair, gates on a 6-digit
//! single-shot code (rather than a paired Ed25519 key), and bootstraps
//! the per-peer X25519 shared secret that every subsequent
//! `SyncRecord.payload` is sealed with. The code itself is proven with
//! SPAKE2 (`crate::pake`) and never sent. The functions here are the
//! transport-agnostic primitives (`run_pairing_as_joiner`,
//! `handle_pairing_hello`, `reject_pairing`); the SyncHandle and
//! relay glue in sibling modules drive them.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use uuid::Uuid;

use oryxis_vault::VaultStore;

use crate::crypto::{self, DeviceIdentity};
use crate::error::SyncError;
use crate::pake::{Exchange, Role};
use crate::protocol::{PairingIdentity, SyncMessage, PROTOCOL_VERSION};
use crate::transport;

use super::session::Route;
use super::{HostingPairing, MAX_PAIRING_ATTEMPTS, MAX_PAIRING_TOTAL_ATTEMPTS, SyncEvent};

/// Whether a remote identity is already paired with ANOTHER vault on
/// this device (the app answers, reading its other vaults). Every vault
/// has its own device identity, and one listener per device routes an
/// incoming session by the sender's identity to the vault that paired
/// it (`listener`), so a remote identity pairs with ONE local vault: a
/// second pairing would make that route ambiguous. Default: never.
#[derive(Clone, Default)]
pub struct PeerGuard(Option<Arc<PairedElsewhere>>);

/// The question a [`PeerGuard`] asks.
type PairedElsewhere = dyn Fn(&Uuid) -> bool + Send + Sync;

impl PeerGuard {
    /// A guard asking `paired_elsewhere`.
    pub fn new(paired_elsewhere: impl Fn(&Uuid) -> bool + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(paired_elsewhere)))
    }

    /// Whether `device_id` is paired with another vault here.
    pub(crate) fn paired_elsewhere(&self, device_id: &Uuid) -> bool {
        self.0.as_ref().is_some_and(|f| f(device_id))
    }
}

impl std::fmt::Debug for PeerGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.0.is_some() { "PeerGuard(set)" } else { "PeerGuard(none)" })
    }
}

/// The refusal both pairing sides give for [`PeerGuard`].
pub(super) const PAIRED_ELSEWHERE: &str = "This device is already paired with another vault here";

/// URL scheme + path prefix for shareable pairing links.
pub(super) const PAIRING_LINK_PREFIX: &str = "oryxis://pair/";

/// Build a shareable pairing link from a device id + code. Inverse of
/// [`parse_pairing_link`].
pub fn format_pairing_link(device_id: &Uuid, code: &str) -> String {
    format!("{}{}/{}", PAIRING_LINK_PREFIX, device_id, code)
}

/// Parse an `oryxis://pair/<device_id>/<code>` link. Returns `None` if
/// the prefix is wrong, the UUID is invalid, or the code is not a
/// 6-digit number. Whitespace around the link is trimmed; trailing
/// slashes / query strings are rejected to keep the format strict.
pub fn parse_pairing_link(link: &str) -> Option<(Uuid, String)> {
    let trimmed = link.trim();
    let rest = trimmed.strip_prefix(PAIRING_LINK_PREFIX)?;
    let (id_str, code) = rest.split_once('/')?;
    let device_id = Uuid::parse_str(id_str).ok()?;
    if code.len() != 6 || !code.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((device_id, code.to_string()))
}

/// How one pairing attempt reaches the other device.
pub(super) struct PairingChannel {
    /// What the exchange is bound to: the TLS exporter over QUIC,
    /// `pake::relay_channel` over the relay.
    pub(super) binding: [u8; 32],
    /// The other end's address, over QUIC only: a relay peer sits behind a
    /// NAT and is synced with over the relay.
    pub(super) addr: Option<SocketAddr>,
}

/// Joiner side of the pairing flow. Runs over either a QUIC bi-stream
/// or a relay session; the transport abstraction in
/// [`crate::transport::SessionTransport`] hides the difference.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_pairing_as_joiner(
    transport: &mut transport::SessionTransport,
    identity: &DeviceIdentity,
    vault: &Arc<std::sync::Mutex<VaultStore>>,
    guard: &PeerGuard,
    listen_port: u16,
    code: &str,
    // The device the pairing link names; a typed code names none.
    expected_host: Option<Uuid>,
    channel: PairingChannel,
) -> Result<(Uuid, String), SyncError> {
    let (exchange, element) = Exchange::start(Role::Joiner, code);
    transport.send(&SyncMessage::PairingHello {
        protocol_version: PROTOCOL_VERSION,
        host_device_id: expected_host,
        pake: element,
    }).await?;
    let host_element = match transport.recv_preauth().await {
        Ok(SyncMessage::PairingPake { pake }) => pake,
        Ok(SyncMessage::PairingRejected { reason }) => return Err(rejected(transport, reason).await),
        Ok(_) => return Err(SyncError::Protocol("Expected PairingPake".into())),
        // A host before v15 cannot decode `PairingHello` and hangs up.
        Err(e) => return Err(SyncError::PairingFailed(format!(
            "The other device did not answer ({e}). Oryxis has to be up to date on both devices"
        ))),
    };
    let keys = exchange.finish(&host_element, &channel.binding)?;

    // Fresh X25519 keypair for the pairing-time DH. We hold the secret
    // until the host's half arrives, then consume it in `x25519_dh` so
    // the ephemeral private key is forgotten.
    let (x25519_secret, x25519_pub) = crypto::x25519_keypair();
    // Read the name off the vault rather than off the cached identity:
    // the identity is a snapshot taken when the engine started, and the
    // user may well have filled in Device Name since (or ever).
    let device_name = {
        let v = vault.lock().map_err(|_| SyncError::Vault("Lock".into()))?;
        crypto::advertised_device_name(&v, identity)
    };
    transport.send(&SyncMessage::PairingJoin {
        sealed: keys.seal(Role::Joiner, identity, device_name, listen_port, x25519_pub)?,
    }).await?;

    let host = match transport.recv_preauth().await? {
        SyncMessage::PairingWelcome { sealed } => keys.open(Role::Host, &sealed)?,
        SyncMessage::PairingRejected { reason } => return Err(rejected(transport, reason).await),
        _ => return Err(SyncError::Protocol("Expected PairingWelcome".into())),
    };
    let refused = match &host {
        None => Some("The other device did not prove it shows this pairing code"),
        Some(h) if expected_host.is_some_and(|id| id != h.device_id) => {
            Some("The device that answered is not the one the pairing link names")
        }
        // The host is another vault's peer here already: stored here too,
        // its sessions would have two vaults to go to.
        Some(h) if guard.paired_elsewhere(&h.device_id) => Some(PAIRED_ELSEWHERE),
        Some(_) => None,
    };
    let (Some(host), None) = (host, refused) else {
        let _ = transport.send(&SyncMessage::Bye).await;
        return Err(SyncError::PairingFailed(refused.unwrap_or_default().into()));
    };

    let device_name = store_peer(vault, &host, x25519_secret, channel.addr.map(|a| (a.ip(), a.port())))?;

    // Delivery barrier: tells the host we read PairingWelcome so the
    // host can drop its connection without losing the buffered final
    // frame. Same trick the sync session uses.
    let _ = transport.send(&SyncMessage::Bye).await;
    Ok((host.device_id, device_name))
}

/// The error for a host's `PairingRejected`, after telling the host it was
/// read. Over the relay the host holds this session open until then, and
/// would take the next try's `PairingHello` for the answer it waits for.
async fn rejected(transport: &mut transport::SessionTransport, reason: String) -> SyncError {
    let _ = transport.send(&SyncMessage::Bye).await;
    SyncError::PairingFailed(reason)
}

/// Persist the device at the other end of a proven pairing, and return
/// the name it is stored under. Both sides DH to the same 32-byte secret,
/// which seals every later `SyncRecord.payload` between them.
fn store_peer(
    vault: &Arc<std::sync::Mutex<VaultStore>>,
    peer: &PairingIdentity,
    x25519_secret: x25519_dalek::EphemeralSecret,
    endpoint: Option<(std::net::IpAddr, u16)>,
) -> Result<String, SyncError> {
    let device_name = sanitize_device_name(&peer.device_name, &peer.device_id);
    let shared_secret = crypto::x25519_dh(x25519_secret, &peer.x25519_pub);
    let v = vault.lock().map_err(|_| SyncError::Vault("Lock".into()))?;
    v.save_sync_peer(
        &peer.device_id,
        &device_name,
        &peer.public_key,
        Some(&shared_secret),
        &chrono::Utc::now(),
    )?;
    if let Some((ip, port)) = endpoint {
        v.update_sync_peer_endpoint(&peer.device_id, &ip.to_string(), port)?;
    }
    Ok(device_name)
}

/// Longest device name kept, in characters. Enforced where a name
/// ARRIVES from a peer (it is free text its owner typed, and the peer
/// list renders it) and on the local Settings field.
pub const DEVICE_NAME_MAX_CHARS: usize = 64;

/// The form of a peer's advertised name that is stored and shown: control
/// and bidirectional-override characters removed (a name must not be
/// able to reorder the text around it in the peer list), whitespace
/// trimmed, capped at [`DEVICE_NAME_MAX_CHARS`]. A name left empty reads
/// as the start of the device id, which is what the user can match
/// against the other screen.
pub fn sanitize_device_name(raw: &str, device_id: &Uuid) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !is_bidi_format(*c))
        .collect();
    let capped: String = cleaned.trim().chars().take(DEVICE_NAME_MAX_CHARS).collect();
    let capped = capped.trim_end().to_string();
    if capped.is_empty() {
        device_id.to_string().chars().take(8).collect()
    } else {
        capped
    }
}

/// Unicode's explicit directional formatting characters (UAX #9): the
/// marks, embeddings, overrides and isolates.
fn is_bidi_format(c: char) -> bool {
    matches!(
        c,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

/// How long the host waits for the joiner to prove the code. The joiner
/// answers by machine; a reserved attempt must not stay taken by someone
/// who opened the exchange and went quiet.
const PAIRING_ANSWER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

const NOT_HOSTING: &str = "Not hosting pairing (or code expired)";
const RATE_LIMITED: &str = "Rate limited";

/// Host side of the pairing flow: answer the joiner's element, check that
/// it holds the code and its own identity key, persist it as a peer.
pub(super) async fn handle_pairing_hello(
    transport: &mut transport::SessionTransport,
    route: &Route,
    protocol_version: u32,
    joiner_element: &[u8],
    // Whose attempts these are: `source_key_for_quic` / `_for_relay`.
    source: &str,
    channel: PairingChannel,
) -> Result<(), SyncError> {
    let Route { vault, identity, event_tx, hosting_pairing, guard } = route;
    if protocol_version != PROTOCOL_VERSION {
        return reject_pairing(transport, UPDATE_BOTH).await;
    }
    // Counted before the exchange, not after a wrong code: attempts opened
    // side by side would otherwise all pass the cap and each get a guess.
    let code = match reserve_attempt(hosting_pairing, source) {
        Ok(code) => code,
        Err(reason) => return reject_pairing(transport, reason).await,
    };
    let (exchange, element) = Exchange::start(Role::Host, &code);
    let keys = match exchange.finish(joiner_element, &channel.binding) {
        Ok(keys) => keys,
        Err(e) => return reject_pairing(transport, &e.to_string()).await,
    };
    let answer = async {
        transport.send(&SyncMessage::PairingPake { pake: element }).await?;
        match tokio::time::timeout(PAIRING_ANSWER_TIMEOUT, transport.recv_preauth()).await {
            Ok(Ok(SyncMessage::PairingJoin { sealed })) => Ok(sealed),
            Ok(Ok(_)) => Err(SyncError::Protocol("Expected PairingJoin".into())),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(SyncError::Timeout),
        }
    }
    .await;
    let sealed = match answer {
        Ok(sealed) => sealed,
        // Nothing was tried against the code: a dropped connection does
        // not use up one of the user's attempts.
        Err(e) => {
            release_attempt(hosting_pairing, source);
            return Err(e);
        }
    };
    let joiner = match keys.open(Role::Joiner, &sealed) {
        Ok(Some(joiner)) => joiner,
        Ok(None) => {
            let reason = if at_source_cap(hosting_pairing, source) { RATE_LIMITED } else { "Wrong pairing code" };
            return reject_pairing(transport, reason).await;
        }
        Err(e) => {
            tracing::warn!("pairing: identity from {source} refused: {e}");
            return reject_pairing(transport, "Bad identity proof").await;
        }
    };

    // The joiner is another vault's peer here already (see `PeerGuard`).
    // Refused without consuming the code: the user picked the wrong
    // vault to pair into, and may host again from the right one.
    if guard.paired_elsewhere(&joiner.device_id) {
        release_attempt(hosting_pairing, source);
        return reject_pairing(transport, PAIRED_ELSEWHERE).await;
    }
    // Single-shot: taken by the first joiner to get here, and only if it
    // is still the code the exchange ran with.
    if !take_code(hosting_pairing, &code) {
        return reject_pairing(transport, NOT_HOSTING).await;
    }

    let (x25519_secret, x25519_pub) = crypto::x25519_keypair();
    let endpoint = channel.addr.map(|a| (a.ip(), joiner.listen_port));
    let device_name = store_peer(vault, &joiner, x25519_secret, endpoint)?;
    // The name we send back is read here, not taken from the engine-start
    // snapshot in `identity`.
    let our_name = {
        let v = vault.lock().map_err(|_| SyncError::Vault("Lock".into()))?;
        crypto::advertised_device_name(&v, identity)
    };
    transport.send(&SyncMessage::PairingWelcome {
        sealed: keys.seal(Role::Host, identity, our_name, 0, x25519_pub)?,
    }).await?;
    // Delivery barrier: wait for the joiner's `Bye` so we don't drop
    // the connection (and the still-buffered `PairingWelcome` frame)
    // before the joiner has read it. On relay the barrier just times
    // out and we move on (next-frame poll is fine).
    let _ = transport.recv().await;

    let _ = event_tx.send(SyncEvent::PairingCompleted {
        device_id: joiner.device_id,
        device_name,
    });
    Ok(())
}

/// The answer to a device on another version of the pairing exchange.
const UPDATE_BOTH: &str = "These devices run different versions of Oryxis. Update both, then pair again";

/// Answer a `PairingRequest`, which only a device before v15 sends. It
/// put the code on the wire in clear, so a code it got right is over:
/// whoever saw it pass could still use it.
pub(super) async fn refuse_old_pairing(
    transport: &mut transport::SessionTransport,
    route: &Route,
    pairing_code: &str,
) -> Result<(), SyncError> {
    take_code(&route.hosting_pairing, pairing_code);
    reject_pairing(transport, UPDATE_BOTH).await
}

/// Build a stable source key for the per-source attempt counter.
/// QUIC paths surface the joiner's IP (we trust the QUIC source
/// address because the handshake completed against it); relay paths
/// use the joiner's device_id (the `X-Sender-Id` header on the
/// inbox POST). Keeping the two namespaces distinct prevents an
/// attacker on relay from poisoning the QUIC bucket for a
/// legitimate peer that happens to share device_id with someone
/// else's IP, or vice-versa.
pub(super) fn source_key_for_quic(addr: &SocketAddr) -> String {
    format!("quic:{}", addr.ip())
}
pub(super) fn source_key_for_relay(joiner_device_id: &Uuid) -> String {
    format!("relay:{joiner_device_id}")
}

/// Take one attempt on the live code for `source` and return the code, or
/// the reason there is none to take.
///
/// Two caps: a source that used up its own is refused while the code
/// stays alive for everyone else, so one noisy machine cannot deny
/// pairing to the legitimate user on another network; and the code as a
/// whole takes only [`MAX_PAIRING_TOTAL_ATTEMPTS`], because a source is
/// cheap to change (a relay sender id is self-declared) and a 6-digit
/// code is only as strong as the number of guesses it allows.
fn reserve_attempt(
    hosting_pairing: &Arc<std::sync::Mutex<Option<HostingPairing>>>,
    source: &str,
) -> Result<String, &'static str> {
    let mut state = hosting_pairing.lock().map_err(|_| NOT_HOSTING)?;
    let Some(s) = state.as_mut().filter(|s| s.expires_at > Instant::now()) else {
        return Err(NOT_HOSTING);
    };
    let total: u32 = s.attempts_by_source.values().sum();
    let own = s.attempts_by_source.get(source).copied().unwrap_or(0);
    if own >= MAX_PAIRING_ATTEMPTS || total >= MAX_PAIRING_TOTAL_ATTEMPTS {
        tracing::warn!(%source, own, total, "pairing: attempt cap reached");
        return Err(RATE_LIMITED);
    }
    s.attempts_by_source.insert(source.to_string(), own + 1);
    Ok(s.code.clone())
}

/// Give back an attempt that tested nothing against the code.
fn release_attempt(hosting_pairing: &Arc<std::sync::Mutex<Option<HostingPairing>>>, source: &str) {
    let Ok(mut state) = hosting_pairing.lock() else { return };
    if let Some(n) = state.as_mut().and_then(|s| s.attempts_by_source.get_mut(source)) {
        *n = n.saturating_sub(1);
    }
}

/// Whether `source` has no attempt left on the live code.
fn at_source_cap(hosting_pairing: &Arc<std::sync::Mutex<Option<HostingPairing>>>, source: &str) -> bool {
    hosting_pairing.lock().ok().is_some_and(|state| {
        state
            .as_ref()
            .and_then(|s| s.attempts_by_source.get(source))
            .is_some_and(|n| *n >= MAX_PAIRING_ATTEMPTS)
    })
}

/// End hosting if `code` is the live code. Whether it was.
fn take_code(hosting_pairing: &Arc<std::sync::Mutex<Option<HostingPairing>>>, code: &str) -> bool {
    let Ok(mut state) = hosting_pairing.lock() else { return false };
    state
        .take_if(|s| {
            s.expires_at > Instant::now()
                && crypto::constant_time_eq(s.code.as_bytes(), code.as_bytes())
        })
        .is_some()
}

/// Send a `PairingRejected` and hold the connection open until the
/// joiner has read it: without the barrier `recv`, returning here
/// would drop the connection before the still-buffered rejection
/// frame is delivered, and the joiner would see a bare "connection
/// lost" instead of the reason.
pub(super) async fn reject_pairing(
    transport: &mut transport::SessionTransport,
    reason: &str,
) -> Result<(), SyncError> {
    transport.send(&SyncMessage::PairingRejected {
        reason: reason.to_string(),
    }).await?;
    let _ = transport.recv().await;
    Ok(())
}

#[cfg(test)]
mod name_tests {
    use super::*;

    #[test]
    fn device_name_is_cleaned_capped_and_never_empty() {
        let id = Uuid::parse_str("12345678-9abc-def0-1234-56789abcdef0").unwrap();
        assert_eq!(sanitize_device_name("  work-laptop  ", &id), "work-laptop");
        // Controls and a right-to-left override are dropped.
        assert_eq!(sanitize_device_name("a\u{202E}b\nc\u{1b}[31m", &id), "abc[31m");
        let long = "x".repeat(500);
        assert_eq!(sanitize_device_name(&long, &id).chars().count(), DEVICE_NAME_MAX_CHARS);
        // Counted in characters, never cut inside one.
        let wide = "é".repeat(100);
        assert_eq!(sanitize_device_name(&wide, &id), "é".repeat(DEVICE_NAME_MAX_CHARS));
        assert_eq!(sanitize_device_name("\u{200F}\t ", &id), "12345678");
    }
}

#[cfg(test)]
mod attempt_tests {
    use super::*;

    fn hosting() -> Arc<std::sync::Mutex<Option<HostingPairing>>> {
        Arc::new(std::sync::Mutex::new(Some(HostingPairing {
            code: "123456".into(),
            expires_at: Instant::now() + std::time::Duration::from_secs(60),
            attempts_by_source: Default::default(),
        })))
    }

    #[test]
    fn a_source_runs_out_and_then_the_code_does() {
        let h = hosting();
        for _ in 0..MAX_PAIRING_ATTEMPTS {
            assert_eq!(reserve_attempt(&h, "a").unwrap(), "123456");
        }
        assert_eq!(reserve_attempt(&h, "a"), Err(RATE_LIMITED));
        // Another network is not affected by the noisy one.
        assert!(reserve_attempt(&h, "b").is_ok());
        // Someone who changes source for every guess is stopped too.
        let granted = (0..10_000).filter(|n| reserve_attempt(&h, &format!("s{n}")).is_ok()).count();
        assert_eq!(granted as u32, MAX_PAIRING_TOTAL_ATTEMPTS - MAX_PAIRING_ATTEMPTS - 1);
    }

    #[test]
    fn an_attempt_that_tested_nothing_is_given_back() {
        let h = hosting();
        for _ in 0..50 {
            reserve_attempt(&h, "a").unwrap();
            release_attempt(&h, "a");
        }
        assert!(reserve_attempt(&h, "a").is_ok());
    }

    #[test]
    fn a_code_is_taken_once_and_only_while_it_lives() {
        let h = hosting();
        assert!(!take_code(&h, "123457"));
        assert!(take_code(&h, "123456"));
        assert!(!take_code(&h, "123456"));
        assert_eq!(reserve_attempt(&h, "a"), Err(NOT_HOSTING));

        let h = hosting();
        h.lock().unwrap().as_mut().unwrap().expires_at = Instant::now();
        assert_eq!(reserve_attempt(&h, "a"), Err(NOT_HOSTING));
        assert!(!take_code(&h, "123456"));
    }
}
