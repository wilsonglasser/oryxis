//! Sealing of a relay session's frames.
//!
//! Over QUIC a session is one TLS connection between the two devices. Over
//! the relay it is a series of messages a third party stores and hands on,
//! and that party can write its own. `SyncRecord.payload` is sealed with
//! the peers' secret, but what surrounds it is not: which record it is,
//! its timestamp, and the whole of a deletion, which has no payload. So
//! once the handshake has named both ends, every further frame is sealed.
//!
//! The keys come from the secret the two devices share since pairing and
//! from this handshake's two nonces, one key per direction. A frame's
//! number is its nonce, and each side only accepts the next number: a
//! frame the relay made up, changed, repeated, kept from an earlier
//! session or turned around does not open.

use chacha20poly1305::aead::Aead;
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::Sha256;

use crate::error::SyncError;
use crate::protocol::{decode_message, encode_message, SyncMessage};

/// Which end of the session this device is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum End {
    Client,
    Server,
}

struct Direction {
    cipher: XChaCha20Poly1305,
    next: u64,
}

impl Direction {
    fn nonce(&self) -> XNonce {
        let mut nonce = [0u8; 24];
        nonce[..8].copy_from_slice(&self.next.to_le_bytes());
        XNonce::from(nonce)
    }
}

/// The sealing state of one relay session, at one end.
pub struct RelaySeal {
    tx: Direction,
    rx: Direction,
}

impl RelaySeal {
    /// `transcript` is the handshake's (`crypto::relay_handshake_transcript`),
    /// with both devices' ids and fresh nonces in it.
    pub(crate) fn new(shared_secret: &[u8; 32], transcript: &[u8; 32], end: End) -> Self {
        let hk = Hkdf::<Sha256>::new(Some(transcript), shared_secret);
        let direction = |label: &[u8]| {
            let mut key = [0u8; 32];
            hk.expand(label, &mut key)
                .expect("HKDF-SHA256 expand for 32 bytes always fits within the per-call limit");
            Direction { cipher: XChaCha20Poly1305::new(&key.into()), next: 0 }
        };
        let from_client = direction(b"oryxis-sync relay frames v15 from client");
        let from_server = direction(b"oryxis-sync relay frames v15 from server");
        match end {
            End::Client => Self { tx: from_client, rx: from_server },
            End::Server => Self { tx: from_server, rx: from_client },
        }
    }

    /// Seal `msg` as the next frame to the other end.
    pub(crate) fn seal(&mut self, msg: &SyncMessage) -> Result<SyncMessage, SyncError> {
        let frame = encode_message(msg).map_err(|e| SyncError::Protocol(format!("Encode: {e}")))?;
        // `encode_message` puts a QUIC stream's length header in front.
        let sealed = self
            .tx
            .cipher
            .encrypt(&self.tx.nonce(), &frame[4..])
            .map_err(|e| SyncError::Crypto(format!("Encrypt: {e}")))?;
        self.tx.next += 1;
        Ok(SyncMessage::Sealed { sealed })
    }

    /// Open the next frame from the other end. `None` for anything that is
    /// not it, which leaves the session waiting for the one that is.
    pub(crate) fn open(&mut self, msg: SyncMessage) -> Option<SyncMessage> {
        let SyncMessage::Sealed { sealed } = msg else { return None };
        let plain = self.rx.cipher.decrypt(&self.rx.nonce(), sealed.as_slice()).ok()?;
        self.rx.next += 1;
        decode_message(&plain).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(secret: u8, transcript: u8) -> (RelaySeal, RelaySeal) {
        let new = |end| RelaySeal::new(&[secret; 32], &[transcript; 32], end);
        (new(End::Client), new(End::Server))
    }

    #[test]
    fn only_the_next_frame_of_this_session_and_direction_opens() {
        let (mut client, mut server) = session(1, 1);
        let first = client.seal(&SyncMessage::Ping).unwrap();
        let second = client.seal(&SyncMessage::ManifestRequest).unwrap();
        assert!(server.open(SyncMessage::Ping).is_none(), "not sealed");
        assert!(server.open(second.clone()).is_none(), "out of order");
        assert!(client.open(first.clone()).is_none(), "sent back to its sender");
        let SyncMessage::Sealed { mut sealed } = first.clone() else { panic!() };
        sealed[3] ^= 1;
        assert!(server.open(SyncMessage::Sealed { sealed }).is_none(), "changed");

        // None of that moved the session on.
        assert!(matches!(server.open(first.clone()), Some(SyncMessage::Ping)));
        assert!(server.open(first.clone()).is_none(), "repeated");
        assert!(matches!(server.open(second), Some(SyncMessage::ManifestRequest)));
        let back = server.seal(&SyncMessage::Pong).unwrap();
        assert!(matches!(client.open(back), Some(SyncMessage::Pong)));

        for (secret, transcript) in [(1, 2), (2, 1)] {
            assert!(session(secret, transcript).1.open(first.clone()).is_none(), "another session or pair");
        }
    }
}
