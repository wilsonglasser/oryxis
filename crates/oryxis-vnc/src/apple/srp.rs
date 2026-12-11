//! Apple's SRP login, security type 36 (macOS Screen Sharing), as
//! Remora (`Vendor/apple-mvs/srp.c`, GPL-3.0-or-later) implements it from
//! what AppleVNCServer imports (corecrypto's `ccsrp`, the verifier name
//! `SRP-RFC5054-4096-SHA512-PBKDF2`): SRP-6a over the 4096-bit group of RFC
//! 5054 with generator 5 and SHA-512, every group element hashed at the
//! group's length, an EMPTY identity, and the password stretched by
//! PBKDF2-HMAC-SHA512 (the server's salt and rounds, 128 bytes) before it
//! enters x. The server's proof M2 is CHECKED before anything else goes:
//! only a server that holds the account's verifier can make it. The first
//! 16 bytes of SHA-256 of the session key wrap the record layer's keys.
//!
//! Every message is `[BE32 length][BE32 length - 4][fields]`; a number is a
//! BE16 length and big-endian bytes, an octet string a one-byte length, a
//! text a BE16 length and UTF-8.

use num_bigint::BigUint;
use sha2::Digest as _;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::connect::{Stage, io_error};
use crate::{VncConfig, VncError, VncStream};

/// The group's length, the hash's.
const GROUP: usize = 512;
const HASH: usize = 64;
/// The longest SRP message taken (Remora's bound; the probed Mac's is
/// 1163 bytes).
const MAX_MESSAGE: u32 = 4096;
/// The most PBKDF2 rounds a server may ask (the probed Mac asked 19417).
const MAX_ITERATIONS: u64 = 2_000_000;
/// The options this client selects; the server must list each.
const OPTIONS: &str = "mda=SHA-512,replay_detection,conf+int=ChaCha20-Poly1305,kdf=SALTED-SHA512-PBKDF2";

/// RFC 5054's 4096-bit prime (the RFC 3526 group 16 prime).
const MODULUS_HEX: [&str; 16] = [
    "ffffffffffffffffc90fdaa22168c234c4c6628b80dc1cd129024e088a67cc74",
    "020bbea63b139b22514a08798e3404ddef9519b3cd3a431b302b0a6df25f1437",
    "4fe1356d6d51c245e485b576625e7ec6f44c42e9a637ed6b0bff5cb6f406b7ed",
    "ee386bfb5a899fa5ae9f24117c4b1fe649286651ece45b3dc2007cb8a163bf05",
    "98da48361c55d39a69163fa8fd24cf5f83655d23dca3ad961c62f356208552bb",
    "9ed529077096966d670c354e4abc9804f1746c08ca18217c32905e462e36ce3b",
    "e39e772c180e86039b2783a2ec07a28fb5c55df06f4c52c9de2bcbf695581718",
    "3995497cea956ae515d2261898fa051015728e5a8aaac42dad33170d04507a33",
    "a85521abdf1cba64ecfb850458dbef0a8aea71575d060c7db3970f85a6e1e4c7",
    "abf5ae8cdb0933d71e8c94e04a25619dcee3d2261ad2ee6bf12ffa06d98a0864",
    "d87602733ec86a64521f2b18177b200cbbe117577a615d6c770988c0bad946e2",
    "08e24fa074e5ab3143db5bfce0fd108e4b82d120a92108011a723c12a787e6d7",
    "88719a10bdba5b2699c327186af4e23c1a946834b6150bda2583e9ca2ad44ce8",
    "dbbbc2db04de8ef92e8efc141fbecaa6287c59474e6bc05d99b2964fa090c3a2",
    "233ba186515be7ed1f612970cee2d7afb81bdd762170481cd0069127d5b05aa9",
    "93b4ea988d8fddc186ffb7dc90a6c08f4df435c934063199ffffffffffffffff",
];

fn modulus() -> [u8; GROUP] {
    let mut out = [0u8; GROUP];
    let hex: String = MODULUS_HEX.concat();
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex");
    }
    out
}

fn generator() -> [u8; GROUP] {
    let mut g = [0u8; GROUP];
    g[GROUP - 1] = 5;
    g
}

fn hash(parts: &[&[u8]]) -> [u8; HASH] {
    let mut h = sha2::Sha512::new();
    for part in parts {
        h.update(part);
    }
    h.finalize().into()
}

fn padded(n: &BigUint) -> [u8; GROUP] {
    let bytes = n.to_bytes_be();
    let mut out = [0u8; GROUP];
    out[GROUP - bytes.len()..].copy_from_slice(&bytes);
    out
}

/// What the client computes from the server's challenge.
pub(crate) struct Proof {
    pub a_public: [u8; GROUP],
    pub m1: [u8; HASH],
    pub m2: [u8; HASH],
    /// The record layer's wrapping key.
    pub key: zeroize::Zeroizing<[u8; 16]>,
}

/// The client's side of SRP-6a with secret `a` (corecrypto's default
/// variant, as Remora computes it).
pub(crate) fn prove(password: &[u8], salt: &[u8], iterations: u32, b_public: &[u8; GROUP], a: &BigUint) -> Option<Proof> {
    let modulus = modulus();
    let generator = generator();
    let n = BigUint::from_bytes_be(&modulus);
    let g = BigUint::from(5u8);
    let b = BigUint::from_bytes_be(b_public);
    let a_public = padded(&g.modpow(a, &n));
    // x = H(salt | H(":" | PBKDF2(password)))
    let mut stretched = zeroize::Zeroizing::new([0u8; 128]);
    pbkdf2::pbkdf2_hmac::<sha2::Sha512>(password, salt, iterations, &mut *stretched);
    let inner = hash(&[b":", &*stretched]);
    let x = BigUint::from_bytes_be(&hash(&[salt, &inner]));
    // k = H(N | g), u = H(A | B)
    let k = BigUint::from_bytes_be(&hash(&[&modulus, &generator]));
    let u = BigUint::from_bytes_be(&hash(&[&a_public, b_public]));
    if u == BigUint::ZERO {
        return None;
    }
    // S = (B - k g^x)^(a + u x), K = H(S)
    let kgx = (&k * g.modpow(&x, &n)) % &n;
    let base = ((&b + &n) - kgx) % &n;
    let s = base.modpow(&(a + &u * &x), &n);
    let session = hash(&[&padded(&s)]);
    // M1 = H(H(N) xor H(g) | H(identity) | salt | A | B | K)
    let mut mask = hash(&[&modulus]);
    for (m, h) in mask.iter_mut().zip(hash(&[&generator])) {
        *m ^= h;
    }
    let m1 = hash(&[&mask, &hash(&[b""]), salt, &a_public, b_public, &session]);
    // M2 = H(A | M1 | K); the wrapping key = SHA-256(K)[..16].
    let m2 = hash(&[&a_public, &m1, &session]);
    let mut key = zeroize::Zeroizing::new([0u8; 16]);
    key.copy_from_slice(&sha2::Sha256::digest(session)[..16]);
    Some(Proof { a_public, m1, m2, key })
}

fn frame(fields: &[u8]) -> Vec<u8> {
    let mut out = ((fields.len() + 4) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&(fields.len() as u32).to_be_bytes());
    out.extend_from_slice(fields);
    out
}

fn put(out: &mut Vec<u8>, prefix: usize, bytes: &[u8]) {
    if prefix == 2 {
        out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
    } else {
        out.push(bytes.len() as u8);
    }
    out.extend_from_slice(bytes);
}

/// A cursor over a received message.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn field(&mut self, prefix: usize) -> Option<&'a [u8]> {
        let length = self.take(prefix)?;
        let n = if prefix == 1 { usize::from(length[0]) } else { usize::from(u16::from_be_bytes([length[0], length[1]])) };
        self.take(n)
    }

    fn number(&mut self) -> Option<[u8; GROUP]> {
        let bytes = self.field(2)?;
        if bytes.len() > GROUP {
            return None;
        }
        let mut out = [0u8; GROUP];
        out[GROUP - bytes.len()..].copy_from_slice(bytes);
        Some(out)
    }
}

/// Whether the server's comma-separated option list holds every option
/// this client selects.
fn selectable(list: &[u8]) -> bool {
    let offered: Vec<&[u8]> = list.split(|b| *b == b',').collect();
    OPTIONS.split(',').all(|want| offered.contains(&want.as_bytes()))
}

async fn read_message(stream: &mut Box<dyn VncStream>, stage: Stage) -> Result<Vec<u8>, VncError> {
    let length = stream.read_u32().await.map_err(|e| io_error(stage, e))?;
    if !(4..=MAX_MESSAGE).contains(&length) {
        return Err(VncError::Protocol(format!("an Apple SRP message of {length} bytes")));
    }
    let message = crate::wire::bytes(stream, length as usize).await.map_err(|e| io_error(stage, e))?;
    if u32::from_be_bytes(message[..4].try_into().expect("4 bytes")) != length - 4 {
        return Err(VncError::Protocol("an Apple SRP message whose two lengths disagree".into()));
    }
    Ok(message[4..].to_vec())
}

/// The login, from the choice of the security type (written here, with
/// the first message) up to (not including) the SecurityResult; the
/// record layer's wrapping key.
pub(crate) async fn login(stream: &mut Box<dyn VncStream>, config: &VncConfig) -> Result<zeroize::Zeroizing<[u8; 16]>, VncError> {
    let user = config.username.as_bytes();
    if user.is_empty() {
        return Err(VncError::UsernameNeeded);
    }
    if user.len() > 255 {
        return Err(VncError::Unsupported("a login name longer than 255 bytes".into()));
    }
    if config.password.is_empty() {
        return Err(VncError::PasswordNeeded);
    }
    // The type, then an empty text, the account name, an empty text, an
    // empty octet string: macOS reads them from one delivery (it closes
    // the connection when the type comes alone).
    let mut first = Vec::new();
    put(&mut first, 2, b"");
    put(&mut first, 2, user);
    put(&mut first, 2, b"");
    put(&mut first, 1, b"");
    let mut delivery = vec![crate::connect::SECURITY_APPLE_SRP];
    delivery.extend_from_slice(&frame(&first));
    stream.write_all(&delivery).await.map_err(|e| io_error(Stage::BeforeLogin, e))?;

    // The challenge: a zero byte, N, g, the salt, B, the rounds, the options.
    let challenge = read_message(stream, Stage::BeforeLogin).await?;
    let mut r = Reader(&challenge);
    let bad = || VncError::Protocol("an Apple SRP challenge this client does not take".into());
    if r.take(1) != Some(&[0][..]) || r.number() != Some(modulus()) || r.number() != Some(generator()) {
        return Err(bad());
    }
    let salt = r.field(1).ok_or_else(bad)?.to_vec();
    let b_public = r.number().ok_or_else(bad)?;
    let n = BigUint::from_bytes_be(&modulus());
    let b = BigUint::from_bytes_be(&b_public);
    if b == BigUint::ZERO || b >= n {
        return Err(bad());
    }
    let iterations = u64::from_be_bytes(r.take(8).ok_or_else(bad)?.try_into().expect("8 bytes"));
    if iterations == 0 || iterations > MAX_ITERATIONS || !selectable(r.field(2).ok_or_else(bad)?) || !r.0.is_empty() {
        return Err(bad());
    }

    let mut secret = zeroize::Zeroizing::new([0u8; 64]);
    getrandom::fill(&mut *secret).map_err(|e| VncError::Session(format!("random bytes: {e}")))?;
    let a = BigUint::from_bytes_be(&*secret);
    let password = config.password.expose_secret().as_bytes();
    let proof = prove(password, &salt, iterations as u32, &b_public, &a).ok_or_else(bad)?;
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|e| VncError::Session(format!("random bytes: {e}")))?;

    // A without leading zeros, M1, the selected options, a nonce.
    let first_nonzero = proof.a_public.iter().position(|b| *b != 0).unwrap_or(GROUP - 1);
    let mut answer = Vec::new();
    put(&mut answer, 2, &proof.a_public[first_nonzero..]);
    put(&mut answer, 1, &proof.m1);
    put(&mut answer, 2, OPTIONS.as_bytes());
    put(&mut answer, 1, &nonce);
    stream.write_all(&frame(&answer)).await.map_err(|e| io_error(Stage::AfterLogin, e))?;

    // A wrong proof gets a bare SecurityResult (1); a right one M2, the
    // server's IV, a session id and a TTL, then the SecurityResult.
    let head = stream.read_u32().await.map_err(|e| io_error(Stage::AfterLogin, e))?;
    if head == 1 || head == 2 {
        return Err(VncError::AuthFailed(String::new()));
    }
    if !(4..=MAX_MESSAGE).contains(&head) {
        return Err(VncError::Protocol(format!("an Apple SRP message of {head} bytes")));
    }
    let message = crate::wire::bytes(stream, head as usize).await.map_err(|e| io_error(Stage::AfterLogin, e))?;
    let mut r = Reader(&message);
    let identity = || VncError::AuthFailed("the Mac did not prove it holds the account (SRP)".into());
    if r.take(4).map(|l| u32::from_be_bytes(l.try_into().expect("4 bytes"))) != Some(head - 4) {
        return Err(identity());
    }
    let m2 = r.field(1).ok_or_else(identity)?;
    if m2.len() != HASH || !same(m2, &proof.m2) {
        return Err(identity());
    }
    if r.field(1).is_none() || r.field(2).is_none() || r.take(4).is_none() || !r.0.is_empty() {
        return Err(identity());
    }
    Ok(proof.key)
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn the_group_is_rfc_5054s() {
        // SHA-256 of the padded modulus, as Remora's peer checks it.
        let digest = sha2::Sha256::digest(modulus());
        assert_eq!(digest.iter().map(|b| format!("{b:02x}")).collect::<String>(), "4ee95187682bcb230ad26a95205f6920e84708f6251b3894329b09ec23919e33");
    }

    /// A vector from the server side of Remora's Python peer
    /// (`ard_peer.py`, independent of this port): password "s3cret", the
    /// salt 0..32, 2048 rounds, the secrets SHA-512("client secret") and
    /// SHA-512("server secret").
    #[test]
    fn the_proof_matches_an_independent_servers() {
        let a = BigUint::from_bytes_be(&hex("42ebd50f8420774e7d51a75f4506be3669a5a6b0429ebe0528b7bd588d62d830e54d9bfa40bfff36b0ef480634e1be104b732f8268c13b097ce8815c20692bb5"));
        let b: [u8; GROUP] = hex(include_str!("srp_vector_b.txt").trim()).try_into().unwrap();
        let salt: Vec<u8> = (0..32).collect();
        let proof = prove(b"s3cret", &salt, 2048, &b, &a).unwrap();
        assert_eq!(proof.m1.to_vec(), hex("706ebb02c1b9ad7c5358cbffae6e94995f94c37f3ba386726a8ec538a90e6eda2332295caa888cd1392ab33e925482b076ae10659eba806ad568b34f95947548"));
        assert_eq!(proof.m2.to_vec(), hex("829a24b07cd8eb596e9ce4bb7cc89c6b165e6266f8edfa54d9a4f4d884d4e6032170b4da19fe8c2cadb83c78a7732219e404520c7d7cca989d2ab9686daeceab"));
        assert_eq!(proof.key.to_vec(), hex("319e3e41272ffe3dd5be0af76f2a62d6"));
    }

    #[test]
    fn the_server_must_offer_every_option_selected() {
        assert!(selectable(OPTIONS.as_bytes()));
        assert!(selectable(b"replay_detection,mda=SHA-512,conf+int=ChaCha20-Poly1305,kdf=SALTED-SHA512-PBKDF2,extra"));
        assert!(!selectable(b"mda=SHA-512,replay_detection,conf+int=ChaCha20-Poly1305,kdf=SALTED-SHA512"));
    }
}
