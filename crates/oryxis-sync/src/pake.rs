//! The pairing key exchange: SPAKE2 over the 6-digit code.
//!
//! The code is short enough to try in full, so it must never leave the
//! device, not even hashed: anyone holding a value derived from it would
//! run through the million codes offline. SPAKE2 gives both sides a
//! strong key when they typed the same code, and gives whoever sits
//! between them one guess per attempt, which the host counts.
//!
//! The keys also cover the channel the exchange ran on (the TLS exporter
//! over QUIC, the two inbox ids over the relay), so relaying a genuine
//! exchange across two connections leaves the two ends with different
//! keys and neither accepts the other.

use hkdf::Hkdf;
use sha2::{Digest, Sha256};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use uuid::Uuid;

use crate::crypto::{self, DeviceIdentity, PayloadCipher};
use crate::error::SyncError;
use crate::protocol::{self, PairingIdentity, PROTOCOL_VERSION};

/// Domain separation for everything derived here.
const LABEL: &[u8] = b"oryxis-sync pairing v15";

/// Which end of the pairing a message comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Joiner,
    Host,
}

impl Role {
    fn label(self) -> &'static [u8] {
        match self {
            Role::Joiner => b"joiner",
            Role::Host => b"host",
        }
    }
}

/// Channel binding for a pairing over the relay, which has no TLS session
/// between the two devices: the inbox each of them reads from.
pub(crate) fn relay_channel(joiner: &Uuid, host: &Uuid) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(LABEL);
    h.update(b" relay channel");
    h.update(joiner.as_bytes());
    h.update(host.as_bytes());
    h.finalize().into()
}

/// One end's half of the exchange, waiting for the other's element.
pub(crate) struct Exchange {
    role: Role,
    spake: Spake2<Ed25519Group>,
    sent: Vec<u8>,
}

impl Exchange {
    /// Start as `role` with the code the user read or typed. The returned
    /// element is what goes on the wire.
    pub(crate) fn start(role: Role, code: &str) -> (Self, Vec<u8>) {
        let password = Password::new(code.as_bytes());
        let (a, b) = (Identity::new(Role::Joiner.label()), Identity::new(Role::Host.label()));
        let (spake, sent) = match role {
            Role::Joiner => Spake2::<Ed25519Group>::start_a(&password, &a, &b),
            Role::Host => Spake2::<Ed25519Group>::start_b(&password, &a, &b),
        };
        (Self { role, spake, sent: sent.clone() }, sent)
    }

    /// Combine with the other end's element. This succeeds with a wrong
    /// code too, only with keys the other end does not have.
    pub(crate) fn finish(self, received: &[u8], channel: &[u8; 32]) -> Result<Keys, SyncError> {
        let secret = self
            .spake
            .finish(received)
            .map_err(|e| SyncError::Protocol(format!("Pairing element: {e}")))?;
        let (joiner, host) = match self.role {
            Role::Joiner => (self.sent.as_slice(), received),
            Role::Host => (received, self.sent.as_slice()),
        };
        // `finish` accepted `received`, so both elements have the one
        // length SPAKE2 allows and the concatenation is unambiguous.
        let mut h = Sha256::new();
        h.update(LABEL);
        h.update(PROTOCOL_VERSION.to_le_bytes());
        h.update(channel);
        h.update(joiner);
        h.update(host);
        let transcript: [u8; 32] = h.finalize().into();
        let hk = Hkdf::<Sha256>::new(Some(&transcript), &secret);
        let cipher = |role: Role| {
            let mut key = [0u8; 32];
            hk.expand(role.label(), &mut key)
                .expect("HKDF-SHA256 expand for 32 bytes always fits within the per-call limit");
            PayloadCipher::new(&key)
        };
        Ok(Keys { transcript, joiner: cipher(Role::Joiner)?, host: cipher(Role::Host)? })
    }
}

/// What both ends share after the exchange, if the codes matched.
pub(crate) struct Keys {
    transcript: [u8; 32],
    joiner: PayloadCipher,
    host: PayloadCipher,
}

impl Keys {
    fn cipher(&self, role: Role) -> &PayloadCipher {
        match role {
            Role::Joiner => &self.joiner,
            Role::Host => &self.host,
        }
    }

    /// What `role` signs to prove it holds the identity key it announces.
    fn proof(&self, role: Role, id: &PairingIdentity) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(LABEL);
        h.update(b" identity ");
        h.update(role.label());
        h.update(self.transcript);
        h.update(id.device_id.as_bytes());
        h.update(id.x25519_pub);
        h.finalize().into()
    }

    /// Seal `role`'s identity for the other end.
    pub(crate) fn seal(
        &self,
        role: Role,
        identity: &DeviceIdentity,
        device_name: String,
        listen_port: u16,
        x25519_pub: [u8; 32],
    ) -> Result<Vec<u8>, SyncError> {
        let mut id = PairingIdentity {
            device_id: identity.device_id,
            device_name,
            public_key: identity.public_key_bytes(),
            listen_port,
            x25519_pub,
            signature: Vec::new(),
        };
        id.signature = crypto::sign_ed25519_32(&identity.signing_key, &self.proof(role, &id)).to_vec();
        self.cipher(role).encrypt(&protocol::encode_pairing_identity(&id)?)
    }

    /// Open what `role` sealed. `Ok(None)` when it was not sealed with
    /// this code on this channel: a wrong code, or someone in between.
    pub(crate) fn open(&self, role: Role, sealed: &[u8]) -> Result<Option<PairingIdentity>, SyncError> {
        let Ok(plain) = self.cipher(role).decrypt(sealed) else { return Ok(None) };
        let id = protocol::decode_pairing_identity(&plain)?;
        crypto::verify_ed25519_32(&id.public_key, &self.proof(role, &id), &id.signature)?;
        Ok(Some(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(joiner_code: &str, host_code: &str, channels: [[u8; 32]; 2]) -> (Keys, Keys) {
        let (j, to_host) = Exchange::start(Role::Joiner, joiner_code);
        let (h, to_joiner) = Exchange::start(Role::Host, host_code);
        (j.finish(&to_joiner, &channels[0]).unwrap(), h.finish(&to_host, &channels[1]).unwrap())
    }

    #[test]
    fn only_the_same_code_on_the_same_channel_opens() {
        let id = DeviceIdentity::generate("laptop");
        let seal = |k: &Keys| k.seal(Role::Joiner, &id, "laptop".into(), 9, [7; 32]).unwrap();
        let (one, two) = ([1u8; 32], [2u8; 32]);

        let (j, h) = pair("123456", "123456", [one, one]);
        let got = h.open(Role::Joiner, &seal(&j)).unwrap().expect("same code, same channel");
        assert_eq!((got.device_id, got.listen_port, got.x25519_pub), (id.device_id, 9, [7; 32]));
        // A message is not good for the other direction.
        assert!(j.open(Role::Host, &seal(&j)).unwrap().is_none());

        let (j, h) = pair("123456", "123457", [one, one]);
        assert!(h.open(Role::Joiner, &seal(&j)).unwrap().is_none(), "one digit off");
        let (j, h) = pair("123456", "123456", [one, two]);
        assert!(h.open(Role::Joiner, &seal(&j)).unwrap().is_none(), "two connections");
    }

    #[test]
    fn an_identity_is_only_accepted_from_the_holder_of_its_key() {
        let (j, h) = pair("123456", "123456", [[1; 32]; 2]);
        let mut id = DeviceIdentity::generate("mallory");
        let mallory = id.clone();
        let sealed = j.seal(Role::Joiner, &id, "m".into(), 0, [0; 32]).unwrap();
        assert!(h.open(Role::Joiner, &sealed).unwrap().is_some());
        // Knows the code, claims someone else's public key.
        let victim = DeviceIdentity::generate("victim");
        id.signing_key = victim.signing_key;
        let mut claimed = PairingIdentity {
            device_id: id.device_id,
            device_name: "v".into(),
            public_key: id.public_key_bytes(),
            listen_port: 0,
            x25519_pub: [0; 32],
            signature: Vec::new(),
        };
        claimed.signature =
            crypto::sign_ed25519_32(&mallory.signing_key, &j.proof(Role::Joiner, &claimed)).to_vec();
        let forged = j.joiner.encrypt(&protocol::encode_pairing_identity(&claimed).unwrap()).unwrap();
        assert!(h.open(Role::Joiner, &forged).is_err());
    }

    #[test]
    fn a_malformed_element_is_refused() {
        for bad in [&b""[..], &[0x41; 33], &[0xff; 200]] {
            let (joiner, _) = Exchange::start(Role::Joiner, "123456");
            assert!(joiner.finish(bad, &[0; 32]).is_err());
        }
    }
}
