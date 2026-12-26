pub mod cloud;
pub mod config;
pub mod conflict;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod pairing_tests;
#[cfg(test)]
mod relay_tests;
#[cfg(test)]
mod wire_golden;
pub mod crypto;
pub mod discovery;
pub mod engine;
pub mod error;
mod pake;
pub mod peer;
pub mod protocol;
pub mod relay;
mod relay_seal;
pub mod transport;

pub use config::{SyncConfig, SyncMode, SyncTransport};
pub use engine::{
    build_full_snapshot, format_pairing_link, merge_snapshot, parse_pairing_link, vault_signature,
    PeerGuard, SyncEngine,
    SyncEvent, SyncHandle, SyncListener,
};
pub use error::SyncError;
pub use crypto::DeviceIdentity;
pub use peer::{PeerInfo, PeerStatus, SyncPeer};
