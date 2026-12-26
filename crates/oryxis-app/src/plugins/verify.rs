//! Ed25519 signature verification for downloaded plugin binaries.
//!
//! Verify-only: this module never holds a private key. Release
//! binaries are signed by `oryxis-plugin-signer` (CI workflow
//! `.github/workflows/release-aws.yml`); the public key is baked in
//! here as a `const` so a tampered binary can't slip a matching key
//! alongside it.
//!
//! A download is checked against its RELEASE signature
//! ([`verify_release`]), which also names the product, version and target
//! it was published as. The signature over the bytes alone stays beside a
//! cached binary, and is what [`verify_cached`] checks before it runs.
//!
//! Two trust anchors:
//!
//! - [`PROD_PUBKEY`], the production key. Default value is checked
//!   in (`PROD_PUBKEY_FALLBACK`); CI overrides via
//!   `ORYXIS_PROD_PUBKEY_HEX` at build time when rotating. The only
//!   key release builds trust.
//! - The dev key, derived at runtime from `DEV_SEED`
//!   (`oryxis_plugin_protocol::DEV_PLUGIN_SIGNING_SEED`). Trusted
//!   *only* in `debug_assertions` builds so the plugin pipeline can
//!   be exercised locally without leaking trust into release.

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use ed25519_dalek::{Signature, SigningKey, VerifyingKey};

use oryxis_plugin_protocol::ReleaseClaim;

use super::PluginError;

/// Production plugin-signing public key. The matching private half
/// lives in the `ORYXIS_SIGNING_KEY` repository secret;
/// `oryxis-plugin-signer` (invoked by `.github/workflows/release-aws.yml`)
/// reads it from there to sign every released plugin binary.
///
/// Compile-time override: setting `ORYXIS_PROD_PUBKEY_HEX` at build
/// time (64 lowercase hex chars) replaces this constant via
/// `prod_pubkey_from_env`. Lets CI rotate the key per channel without
/// editing source, while the literal here stays the production
/// default for `cargo build` outside CI.
pub const PROD_PUBKEY: [u8; 32] = prod_pubkey_from_env();

const PROD_PUBKEY_FALLBACK: [u8; 32] = [
    0x19, 0x33, 0x99, 0xc1, 0xad, 0x91, 0x4b, 0x07, 0xa1, 0x4b, 0xe8, 0xee, 0x7a, 0xec, 0x94,
    0x31, 0xa9, 0x7e, 0x1d, 0xc0, 0xa6, 0x78, 0xdb, 0x38, 0x54, 0xc4, 0x5c, 0x2e, 0xaa, 0xe2,
    0xcd, 0x25,
];

/// Resolve the production pubkey at build time: `ORYXIS_PROD_PUBKEY_HEX`
/// wins if set + valid (64 lowercase hex chars), otherwise fall back
/// to the committed default. Panics at compile time if the env var is
/// present but malformed so an accidentally-broken CI secret can't
/// silently ship a binary that trusts the default key.
const fn prod_pubkey_from_env() -> [u8; 32] {
    match option_env!("ORYXIS_PROD_PUBKEY_HEX") {
        Some(hex) => hex_to_32(hex),
        None => PROD_PUBKEY_FALLBACK,
    }
}

const fn hex_to_32(hex: &str) -> [u8; 32] {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        panic!("ORYXIS_PROD_PUBKEY_HEX must be 64 hex chars");
    }
    let mut out = [0u8; 32];
    let mut i = 0;
    while i < 32 {
        let hi = hex_nibble(bytes[i * 2]);
        let lo = hex_nibble(bytes[i * 2 + 1]);
        out[i] = (hi << 4) | lo;
        i += 1;
    }
    out
}

const fn hex_nibble(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        b'A'..=b'F' => c - b'A' + 10,
        _ => panic!("ORYXIS_PROD_PUBKEY_HEX must be lowercase hex"),
    }
}

/// Seed for the development signing keypair. Re-exported from the
/// protocol crate (where the signer also reads it) so the dev sign
/// + verify halves are mathematically guaranteed to match.
pub(crate) const DEV_SEED: [u8; 32] =
    oryxis_plugin_protocol::DEV_PLUGIN_SIGNING_SEED;

/// Public half of the dev signing keypair, derived from [`DEV_SEED`]
/// at runtime. Avoids the chicken-and-egg of baking a const that
/// can only be computed at runtime; the seed is statically known
/// and ed25519's keygen is fast enough that the once-per-call
/// derivation is invisible.
fn dev_pubkey() -> [u8; 32] {
    SigningKey::from_bytes(&DEV_SEED).verifying_key().to_bytes()
}

/// The trust anchors active for *this* build: prod always, dev only
/// in debug builds. The retain filter keeps an explicit defense
/// against an all-zero pubkey ever sneaking in (e.g. a
/// `ORYXIS_PROD_PUBKEY_HEX="0000...0000"` build override that the
/// hex parser accepts at compile time). A build with no trusted
/// keys rejects every binary, which is the correct inert state.
fn active_pubkeys() -> Vec<[u8; 32]> {
    let mut keys = vec![PROD_PUBKEY];
    if cfg!(debug_assertions) {
        keys.push(dev_pubkey());
    }
    keys.retain(|k| k != &[0u8; 32]);
    keys
}

/// Verify a binary's detached signature against this build's trust
/// anchors. `signature_b64` is the base64 Ed25519 signature straight
/// from the manifest's `signature` field.
///
/// Succeeds if *any* active key validates the signature; fails when
/// none do (or when no keys are provisioned).
pub fn verify(data: &[u8], signature_b64: &str) -> Result<(), PluginError> {
    verify_with_keys(data, signature_b64, &active_pubkeys())
}

/// Check a cached binary against the signature saved beside it, the gate in
/// front of everything that runs or copies one. No signature is a refusal,
/// not a pass: whoever can swap the binary can delete the file next to it.
pub fn verify_cached(binary: &std::path::Path) -> Result<(), PluginError> {
    let signature = std::fs::read_to_string(binary.with_extension("sig")).map_err(|e| {
        PluginError::Integrity(format!("no usable signature beside {}: {e}", binary.display()))
    })?;
    verify(&std::fs::read(binary)?, &signature)
}

/// Check a published binary's release signature: that `claim`, the
/// product, version, target and hash the caller expects, is what was
/// signed. See `oryxis_plugin_protocol::release`.
pub fn verify_release(claim: &ReleaseClaim, signature_b64: &str) -> Result<(), PluginError> {
    let signed = claim
        .signed_bytes()
        .ok_or_else(|| PluginError::Integrity(format!("malformed release: {claim:?}")))?;
    verify(&signed, signature_b64).map_err(|_| {
        PluginError::Integrity(format!(
            "not signed as {} {} for {}",
            claim.product, claim.version, claim.target
        ))
    })
}

/// Core verification against an explicit key set. Split out from
/// [`verify`] so tests can supply a generated key without touching
/// the baked-in trust anchors.
pub fn verify_with_keys(
    data: &[u8],
    signature_b64: &str,
    pubkeys: &[[u8; 32]],
) -> Result<(), PluginError> {
    let sig_bytes = STANDARD
        .decode(signature_b64.trim())
        .map_err(|e| PluginError::Integrity(format!("signature is not valid base64: {e}")))?;
    let signature = Signature::from_slice(&sig_bytes)
        .map_err(|e| PluginError::Integrity(format!("malformed Ed25519 signature: {e}")))?;

    for key_bytes in pubkeys {
        // `verify_strict` rejects low-order keys / malleable
        // signatures, the right choice for a security gate.
        if let Ok(vk) = VerifyingKey::from_bytes(key_bytes)
            && vk.verify_strict(data, &signature).is_ok()
        {
            return Ok(());
        }
    }
    Err(PluginError::Integrity(
        "Ed25519 signature did not match any trusted plugin signing key".into(),
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_cached_binary_without_its_signature_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("oryxis-mcp");
        std::fs::write(&bin, b"anything").unwrap();
        for sig in [None, Some(""), Some("not base64!"), Some("AAAA")] {
            if let Some(sig) = sig {
                std::fs::write(bin.with_extension("sig"), sig).unwrap();
            }
            assert!(
                matches!(super::verify_cached(&bin), Err(super::PluginError::Integrity(_))),
                "{sig:?}"
            );
        }
    }

    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    /// Build a deterministic keypair from a fixed seed, no RNG
    /// dependency needed for the test.
    fn keypair(seed: u8) -> (SigningKey, [u8; 32]) {
        let sk = SigningKey::from_bytes(&[seed; 32]);
        let pk = sk.verifying_key().to_bytes();
        (sk, pk)
    }

    #[test]
    fn valid_signature_passes() {
        let (sk, pk) = keypair(7);
        let data = b"plugin binary contents";
        let sig = STANDARD.encode(sk.sign(data).to_bytes());
        assert!(verify_with_keys(data, &sig, &[pk]).is_ok());
    }

    #[test]
    fn tampered_data_fails() {
        let (sk, pk) = keypair(7);
        let sig = STANDARD.encode(sk.sign(b"original").to_bytes());
        assert!(verify_with_keys(b"tampered", &sig, &[pk]).is_err());
    }

    #[test]
    fn wrong_key_fails() {
        let (sk, _) = keypair(7);
        let (_, other_pk) = keypair(9);
        let data = b"plugin binary contents";
        let sig = STANDARD.encode(sk.sign(data).to_bytes());
        assert!(verify_with_keys(data, &sig, &[other_pk]).is_err());
    }

    #[test]
    fn any_matching_key_in_set_passes() {
        let (sk, pk) = keypair(7);
        let (_, decoy) = keypair(9);
        let data = b"plugin binary contents";
        let sig = STANDARD.encode(sk.sign(data).to_bytes());
        // Order shouldn't matter, decoy first then the real key.
        assert!(verify_with_keys(data, &sig, &[decoy, pk]).is_ok());
    }

    #[test]
    fn malformed_signature_is_integrity_error() {
        let err = verify_with_keys(b"data", "not%%base64", &[[1u8; 32]]).unwrap_err();
        assert!(matches!(err, PluginError::Integrity(_)));
    }

    #[test]
    fn active_pubkeys_match_build_profile() {
        let keys = active_pubkeys();
        // The prod key is real now; both build profiles trust it.
        assert!(keys.contains(&PROD_PUBKEY), "prod pubkey must be active");
        if cfg!(debug_assertions) {
            // Debug additionally trusts the dev seed for local signing.
            assert_eq!(keys.len(), 2);
            assert!(keys.contains(&dev_pubkey()));
        } else {
            // Release trusts only the prod key.
            assert_eq!(keys.len(), 1);
        }
    }

    /// End-to-end check: a signature made with the dev seed must
    /// pass the real `verify` path in debug builds.
    #[test]
    fn dev_seed_signature_passes_real_verify() {
        if !cfg!(debug_assertions) {
            return;
        }
        let sk = SigningKey::from_bytes(&DEV_SEED);
        let data = b"plugin binary contents";
        let sig = STANDARD.encode(sk.sign(data).to_bytes());
        assert!(verify(data, &sig).is_ok(), "dev-seed sig should verify");
    }
}
