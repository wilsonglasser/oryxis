//! The anonymous TLS of VeNCrypt's TLSNone / TLSVnc / TLSPlain / TLSSASL
//! (the default of TigerVNC's server, and QEMU's `tls-creds-anon`): TLS 1.2
//! with `TLS_ECDH_anon_WITH_AES_128_CBC_SHA` (or its AES-256 form), what
//! Xvnc's GnuTLS negotiates (measured on Xvnc 1.13: its anonymous
//! finite-field DH is not enabled, its ECDH one is), or
//! `TLS_DH_anon_WITH_AES_128_CBC_SHA` / AES-256, what QEMU's takes (its
//! priority adds only `+ANON-DH`, measured on QEMU 8.2), over a group of
//! at least 2048 bits (CHOSEN, past Logjam). The hello offers RFC 7919's
//! named groups (ffdhe2048 to ffdhe8192) beside X25519: QEMU 10 gives its
//! anonymous credentials no group of their own, and GnuTLS then does DH
//! only over a named group the client offers (with none, it finds no
//! suite and closes); a server with a group of its own may still send it. rustls leaves anonymous suites
//! and CBC out on purpose, so this is a small client of our own on the
//! RustCrypto primitives the build already has: X25519 or the server's
//! finite-field group (`num-bigint`) for the key exchange, the TLS 1.2 PRF
//! (HMAC-SHA256) with the extended master secret, AES-CBC with explicit IVs
//! and HMAC-SHA1 per record.
//!
//! Anonymous TLS authenticates no server: it keeps a passive listener out,
//! not a man in the middle. VeNCrypt's X509 subtypes are chosen over it
//! whenever offered, and a pinned endpoint never accepts it.

use std::pin::Pin;
use std::task::{Context, Poll};

use aes::cipher::{BlockCipherDecrypt as _, BlockCipherEncrypt as _, KeyInit as _};
use hmac::Mac as _;
use sha2::Digest as _;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf};

use crate::{VncError, VncStream};

const TLS12: [u8; 2] = [3, 3];
const SUITE_AES128: u16 = 0xC018;
const SUITE_AES256: u16 = 0xC019;
const SUITE_DH_AES128: u16 = 0x0034;
const SUITE_DH_AES256: u16 = 0x003A;
/// The finite-field groups taken (bits of the prime).
const MIN_DH_BITS: u64 = 2048;
const MAX_DH_BITS: u64 = 8192;
const GROUP_X25519: u16 = 0x001D;
/// RFC 7919's finite-field groups, ffdhe2048 to ffdhe8192: every one
/// within [`MIN_DH_BITS`]..=[`MAX_DH_BITS`].
const GROUPS_FFDHE: [u16; 5] = [0x0100, 0x0101, 0x0102, 0x0103, 0x0104];

const CHANGE_CIPHER_SPEC: u8 = 20;
const ALERT: u8 = 21;
const HANDSHAKE: u8 = 22;
const APPLICATION_DATA: u8 = 23;

/// The largest plaintext in one record (RFC 5246 6.2.1).
const MAX_PLAINTEXT: usize = 16384;
/// The largest record body taken: the plaintext plus a MAC, padding and
/// an IV, with room to spare (RFC 5246 allows 2048 bytes of expansion).
const MAX_RECORD: usize = MAX_PLAINTEXT + 2048;

fn tls_error(what: impl Into<String>) -> VncError {
    VncError::Tls(what.into())
}

fn io(error: std::io::Error) -> VncError {
    if crate::is_network_error(&error) {
        VncError::Transport(error.to_string())
    } else {
        VncError::Tls(error.to_string())
    }
}

type HmacSha256 = hmac::Hmac<sha2::Sha256>;
type HmacSha1 = hmac::Hmac<sha1::Sha1>;

/// The TLS 1.2 PRF (RFC 5246 5): P_SHA256(secret, label || seed).
fn prf(secret: &[u8], label: &[u8], seed: &[u8], len: usize) -> Vec<u8> {
    let hmac = |data: &[&[u8]]| {
        let mut mac = HmacSha256::new_from_slice(secret).expect("HMAC takes any key");
        for part in data {
            mac.update(part);
        }
        mac.finalize().into_bytes().to_vec()
    };
    let mut out = Vec::with_capacity(len + 32);
    let mut a = hmac(&[label, seed]);
    while out.len() < len {
        out.extend_from_slice(&hmac(&[&a, label, seed]));
        a = hmac(&[&a]);
    }
    out.truncate(len);
    out
}

/// One direction's record protection.
struct Direction {
    mac_key: Vec<u8>,
    cipher: Cipher,
    sequence: u64,
}

enum Cipher {
    A128(Box<aes::Aes128>),
    A256(Box<aes::Aes256>),
}

impl Cipher {
    fn new(key: &[u8]) -> Self {
        if key.len() == 16 {
            Self::A128(Box::new(aes::Aes128::new_from_slice(key).expect("16 bytes")))
        } else {
            Self::A256(Box::new(aes::Aes256::new_from_slice(key).expect("32 bytes")))
        }
    }

    fn encrypt(&self, block: &mut [u8; 16]) {
        let mut array = (*block).into();
        match self {
            Self::A128(c) => c.encrypt_block(&mut array),
            Self::A256(c) => c.encrypt_block(&mut array),
        }
        *block = array.into();
    }

    fn decrypt(&self, block: &mut [u8; 16]) {
        let mut array = (*block).into();
        match self {
            Self::A128(c) => c.decrypt_block(&mut array),
            Self::A256(c) => c.decrypt_block(&mut array),
        }
        *block = array.into();
    }
}

impl Direction {
    fn mac(&self, kind: u8, content: &[u8]) -> [u8; 20] {
        let mut mac = HmacSha1::new_from_slice(&self.mac_key).expect("HMAC takes any key");
        mac.update(&self.sequence.to_be_bytes());
        mac.update(&[kind]);
        mac.update(&TLS12);
        mac.update(&(content.len() as u16).to_be_bytes());
        mac.update(content);
        mac.finalize().into_bytes().into()
    }

    /// A protected record body: a random IV, then content, MAC and padding
    /// under AES-CBC.
    fn seal(&mut self, kind: u8, content: &[u8]) -> Result<Vec<u8>, VncError> {
        let mut data = content.to_vec();
        data.extend_from_slice(&self.mac(kind, content));
        let pad = 15 - (data.len() % 16);
        data.extend(std::iter::repeat_n(pad as u8, pad + 1));
        let mut iv = [0u8; 16];
        getrandom::fill(&mut iv).map_err(|e| VncError::Session(format!("the random source: {e}")))?;
        let mut body = iv.to_vec();
        let mut previous = iv;
        for chunk in data.as_chunks::<16>().0 {
            let mut block = *chunk;
            for (b, p) in block.iter_mut().zip(previous) {
                *b ^= p;
            }
            self.cipher.encrypt(&mut block);
            body.extend_from_slice(&block);
            previous = block;
        }
        self.sequence = self.sequence.wrapping_add(1);
        Ok(body)
    }

    /// The content of a protected record body; an error when its padding
    /// or MAC is not right.
    fn open(&mut self, kind: u8, body: &[u8]) -> Result<Vec<u8>, VncError> {
        if body.len() < 32 || !body.len().is_multiple_of(16) {
            return Err(tls_error("a record of the wrong size"));
        }
        let mut previous: [u8; 16] = body[..16].try_into().expect("16 bytes");
        let mut data = Vec::with_capacity(body.len() - 16);
        for chunk in body[16..].as_chunks::<16>().0 {
            let mut block = *chunk;
            self.cipher.decrypt(&mut block);
            for (b, p) in block.iter_mut().zip(previous) {
                *b ^= p;
            }
            data.extend_from_slice(&block);
            previous = *chunk;
        }
        let pad = usize::from(*data.last().expect("at least one block"));
        let padding_ok = pad + 1 + 20 <= data.len() && data[data.len() - pad - 1..].iter().all(|b| usize::from(*b) == pad);
        // The MAC is checked whatever the padding said (no early exit on
        // it), over the content as the padding gives it.
        let end = if padding_ok { data.len() - pad - 1 } else { data.len() };
        let content_len = end.saturating_sub(20);
        let expected = self.mac(kind, &data[..content_len]);
        let mac_ok = expected.iter().zip(&data[content_len..end]).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0;
        self.sequence = self.sequence.wrapping_add(1);
        if !(padding_ok && mac_ok) {
            return Err(tls_error("a record that does not authenticate"));
        }
        data.truncate(content_len);
        Ok(data)
    }
}

/// A record read straight off the stream: its type and body.
async fn read_record(stream: &mut Box<dyn VncStream>) -> Result<(u8, Vec<u8>), VncError> {
    let mut header = [0u8; 5];
    stream.read_exact(&mut header).await.map_err(io)?;
    let length = usize::from(u16::from_be_bytes([header[3], header[4]]));
    if length > MAX_RECORD {
        return Err(tls_error(format!("a record of {length} bytes")));
    }
    let body = crate::wire::bytes(stream, length).await.map_err(io)?;
    Ok((header[0], body))
}

fn record(kind: u8, version: [u8; 2], body: &[u8]) -> Vec<u8> {
    let mut out = vec![kind, version[0], version[1]];
    out.extend_from_slice(&(body.len() as u16).to_be_bytes());
    out.extend_from_slice(body);
    out
}

fn handshake_message(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![kind];
    out.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
    out.extend_from_slice(body);
    out
}

/// Handshake messages as they arrive, across records.
struct HandshakeReader {
    buffer: Vec<u8>,
}

impl HandshakeReader {
    /// The next handshake message (type, body, and its whole bytes for the
    /// transcript), reading records as needed. An alert ends the handshake
    /// with what it says.
    async fn next(&mut self, stream: &mut Box<dyn VncStream>) -> Result<(u8, Vec<u8>, Vec<u8>), VncError> {
        loop {
            if self.buffer.len() >= 4 {
                let length = u32::from_be_bytes([0, self.buffer[1], self.buffer[2], self.buffer[3]]) as usize;
                if length > MAX_RECORD * 4 {
                    return Err(tls_error(format!("a handshake message of {length} bytes")));
                }
                if self.buffer.len() >= 4 + length {
                    let whole: Vec<u8> = self.buffer.drain(..4 + length).collect();
                    return Ok((whole[0], whole[4..].to_vec(), whole));
                }
            }
            let (kind, body) = read_record(stream).await?;
            match kind {
                HANDSHAKE => self.buffer.extend_from_slice(&body),
                ALERT => return Err(tls_error(format!("the server refused the handshake (alert {:?})", body))),
                other => return Err(tls_error(format!("a record of type {other} during the handshake"))),
            }
        }
    }
}

/// Run the anonymous TLS handshake over `stream`; the encrypted stream.
pub(crate) async fn upgrade(mut stream: Box<dyn VncStream>) -> Result<Box<dyn VncStream>, VncError> {
    let mut client_random = [0u8; 32];
    getrandom::fill(&mut client_random).map_err(|e| VncError::Session(format!("the random source: {e}")))?;
    let mut secret = zeroize::Zeroizing::new([0u8; 32]);
    getrandom::fill(&mut *secret).map_err(|e| VncError::Session(format!("the random source: {e}")))?;
    let public = x25519_dalek::x25519(*secret, x25519_dalek::X25519_BASEPOINT_BYTES);

    // ClientHello.
    let mut hello = TLS12.to_vec();
    hello.extend_from_slice(&client_random);
    hello.push(0); // no session id
    hello.extend_from_slice(&8u16.to_be_bytes());
    for suite in [SUITE_AES128, SUITE_AES256, SUITE_DH_AES128, SUITE_DH_AES256] {
        hello.extend_from_slice(&suite.to_be_bytes());
    }
    hello.extend_from_slice(&[1, 0]); // compression: null
    let mut extensions = Vec::new();
    let mut extension = |kind: u16, data: &[u8]| {
        extensions.extend_from_slice(&kind.to_be_bytes());
        extensions.extend_from_slice(&(data.len() as u16).to_be_bytes());
        extensions.extend_from_slice(data);
    };
    let offered: Vec<u16> = std::iter::once(GROUP_X25519).chain(GROUPS_FFDHE).collect();
    let mut groups = ((offered.len() * 2) as u16).to_be_bytes().to_vec();
    for group in offered {
        groups.extend_from_slice(&group.to_be_bytes());
    }
    extension(10, &groups); // supported_groups
    extension(11, &[1, 0]); // ec_point_formats: uncompressed
    extension(23, &[]); // extended_master_secret
    extension(0xff01, &[0]); // renegotiation_info: initial
    hello.extend_from_slice(&(extensions.len() as u16).to_be_bytes());
    hello.extend_from_slice(&extensions);
    let hello = handshake_message(1, &hello);
    let mut transcript = hello.clone();
    stream.write_all(&record(HANDSHAKE, [3, 1], &hello)).await.map_err(io)?;

    // ServerHello, ServerKeyExchange, ServerHelloDone.
    let mut reader = HandshakeReader { buffer: Vec::new() };
    let (kind, body, whole) = reader.next(&mut stream).await?;
    if kind != 2 {
        return Err(tls_error(format!("handshake message {kind} where the ServerHello belongs")));
    }
    transcript.extend_from_slice(&whole);
    let short = || tls_error("a ServerHello too short");
    if body.get(..2) != Some(&TLS12[..]) {
        return Err(tls_error("the server did not take TLS 1.2"));
    }
    let server_random: [u8; 32] = body.get(2..34).ok_or_else(short)?.try_into().expect("32 bytes");
    let session_len = usize::from(*body.get(34).ok_or_else(short)?);
    let at = 35 + session_len;
    let suite = u16::from_be_bytes(body.get(at..at + 2).ok_or_else(short)?.try_into().expect("2 bytes"));
    let (key_len, finite_field) = match suite {
        SUITE_AES128 => (16, false),
        SUITE_AES256 => (32, false),
        SUITE_DH_AES128 => (16, true),
        SUITE_DH_AES256 => (32, true),
        other => return Err(tls_error(format!("cipher suite {other:#06x}, which this client did not offer"))),
    };
    // The extensions it answered: the extended master secret above all.
    let mut extended_master_secret = false;
    let mut ext_at = at + 3;
    if body.len() >= ext_at + 2 {
        let total = usize::from(u16::from_be_bytes([body[ext_at], body[ext_at + 1]]));
        ext_at += 2;
        let end = (ext_at + total).min(body.len());
        while ext_at + 4 <= end {
            let kind = u16::from_be_bytes([body[ext_at], body[ext_at + 1]]);
            let len = usize::from(u16::from_be_bytes([body[ext_at + 2], body[ext_at + 3]]));
            extended_master_secret |= kind == 23;
            ext_at += 4 + len;
        }
    }

    let (kind, body, whole) = reader.next(&mut stream).await?;
    if kind != 12 {
        return Err(tls_error(format!("handshake message {kind} where the ServerKeyExchange belongs")));
    }
    transcript.extend_from_slice(&whole);
    let agreement = if finite_field { dh_agreement(&body)? } else { ecdh_agreement(&body, &secret, &public)? };
    let (kind, _, whole) = reader.next(&mut stream).await?;
    if kind != 14 {
        return Err(tls_error(format!("handshake message {kind} where the ServerHelloDone belongs")));
    }
    transcript.extend_from_slice(&whole);

    // ClientKeyExchange, the keys, ChangeCipherSpec and Finished.
    let (exchange, premaster) = agreement;
    let exchange = handshake_message(16, &exchange);
    transcript.extend_from_slice(&exchange);
    let master = zeroize::Zeroizing::new(if extended_master_secret {
        prf(&premaster, b"extended master secret", &sha2::Sha256::digest(&transcript), 48)
    } else {
        let mut seed = client_random.to_vec();
        seed.extend_from_slice(&server_random);
        prf(&premaster, b"master secret", &seed, 48)
    });
    let mut seed = server_random.to_vec();
    seed.extend_from_slice(&client_random);
    let block = zeroize::Zeroizing::new(prf(&master, b"key expansion", &seed, 2 * 20 + 2 * key_len));
    let mut send = Direction { mac_key: block[..20].to_vec(), cipher: Cipher::new(&block[40..40 + key_len]), sequence: 0 };
    let mut receive = Direction {
        mac_key: block[20..40].to_vec(),
        cipher: Cipher::new(&block[40 + key_len..40 + 2 * key_len]),
        sequence: 0,
    };

    let verify = prf(&master, b"client finished", &sha2::Sha256::digest(&transcript), 12);
    let finished = handshake_message(20, &verify);
    let mut out = record(HANDSHAKE, TLS12, &exchange);
    out.extend_from_slice(&record(CHANGE_CIPHER_SPEC, TLS12, &[1]));
    out.extend_from_slice(&record(HANDSHAKE, TLS12, &send.seal(HANDSHAKE, &finished)?));
    stream.write_all(&out).await.map_err(io)?;
    transcript.extend_from_slice(&finished);

    // The server's ChangeCipherSpec and Finished, checked.
    let (kind, body) = read_record(&mut stream).await?;
    match kind {
        CHANGE_CIPHER_SPEC if body == [1] => {}
        ALERT => return Err(tls_error(format!("the server refused the handshake (alert {body:?})"))),
        other => return Err(tls_error(format!("a record of type {other} where the ChangeCipherSpec belongs"))),
    }
    let (kind, body) = read_record(&mut stream).await?;
    if kind != HANDSHAKE {
        return Err(tls_error(format!("a record of type {kind} where the Finished belongs")));
    }
    let server_finished = receive.open(HANDSHAKE, &body)?;
    let expected = handshake_message(20, &prf(&master, b"server finished", &sha2::Sha256::digest(&transcript), 12));
    if server_finished != expected {
        return Err(tls_error("the server's Finished does not match"));
    }
    Ok(Box::new(AnonTlsStream { inner: stream, send, receive, incoming: Vec::new(), plain: Vec::new(), plain_at: 0, outgoing: Vec::new(), closed: false }))
}

/// An ECDH ServerKeyExchange (a named curve, X25519 only, and the server's
/// point): this side's ClientKeyExchange body and the premaster secret.
fn ecdh_agreement(body: &[u8], secret: &[u8; 32], public: &[u8; 32]) -> Result<(Vec<u8>, zeroize::Zeroizing<Vec<u8>>), VncError> {
    if body.first() != Some(&3) {
        return Err(tls_error("a key exchange that is not on a named curve"));
    }
    let group = u16::from_be_bytes(body.get(1..3).ok_or_else(|| tls_error("a key exchange too short"))?.try_into().expect("2 bytes"));
    if group != GROUP_X25519 {
        return Err(tls_error(format!("curve {group:#06x}, which this client did not offer")));
    }
    let point_len = usize::from(*body.get(3).ok_or_else(|| tls_error("a key exchange too short"))?);
    let server_point: [u8; 32] = body
        .get(4..4 + point_len)
        .filter(|p| p.len() == 32)
        .ok_or_else(|| tls_error("an X25519 point that is not 32 bytes"))?
        .try_into()
        .expect("32 bytes");
    let premaster = zeroize::Zeroizing::new(x25519_dalek::x25519(*secret, server_point).to_vec());
    if premaster.iter().all(|b| *b == 0) {
        return Err(tls_error("the server's point gives no shared secret"));
    }
    let mut exchange = vec![32u8];
    exchange.extend_from_slice(public);
    Ok((exchange, premaster))
}

/// A finite-field DH ServerKeyExchange (the prime, the generator and the
/// server's value, each with a 2-byte length): this side's
/// ClientKeyExchange body and the premaster secret, its leading zeros
/// stripped (RFC 5246 8.1.2).
fn dh_agreement(body: &[u8]) -> Result<(Vec<u8>, zeroize::Zeroizing<Vec<u8>>), VncError> {
    use num_bigint::BigUint;
    let mut at = 0;
    let mut take = || -> Result<BigUint, VncError> {
        let len = usize::from(u16::from_be_bytes(
            body.get(at..at + 2).ok_or_else(|| tls_error("a key exchange too short"))?.try_into().expect("2 bytes"),
        ));
        let value = body.get(at + 2..at + 2 + len).ok_or_else(|| tls_error("a key exchange too short"))?;
        at += 2 + len;
        Ok(BigUint::from_bytes_be(value))
    };
    let (p, g, ys) = (take()?, take()?, take()?);
    if !(MIN_DH_BITS..=MAX_DH_BITS).contains(&p.bits()) {
        return Err(tls_error(format!("a {}-bit DH group (this client takes {MIN_DH_BITS} to {MAX_DH_BITS})", p.bits())));
    }
    let one = BigUint::from(1u8);
    let top = &p - &one;
    if g <= one || g >= top || ys <= one || ys >= top {
        return Err(tls_error("DH values out of range"));
    }
    // A 512-bit exponent: past twice the strength of any group taken.
    let mut random = zeroize::Zeroizing::new([0u8; 64]);
    getrandom::fill(&mut *random).map_err(|e| VncError::Session(format!("the random source: {e}")))?;
    let x = BigUint::from_bytes_be(&*random);
    let yc = g.modpow(&x, &p).to_bytes_be();
    let z = ys.modpow(&x, &p);
    if z <= one || z >= top {
        return Err(tls_error("the server's DH value gives no usable shared secret"));
    }
    let mut exchange = (yc.len() as u16).to_be_bytes().to_vec();
    exchange.extend_from_slice(&yc);
    Ok((exchange, zeroize::Zeroizing::new(z.to_bytes_be())))
}

/// Application data over the anonymous TLS session.
struct AnonTlsStream {
    inner: Box<dyn VncStream>,
    send: Direction,
    receive: Direction,
    incoming: Vec<u8>,
    plain: Vec<u8>,
    plain_at: usize,
    outgoing: Vec<u8>,
    /// The server said close_notify: the stream has ended.
    closed: bool,
}

impl AnonTlsStream {
    fn drain(&mut self, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        while !self.outgoing.is_empty() {
            match Pin::new(&mut self.inner).poll_write(cx, &self.outgoing) {
                Poll::Ready(Ok(0)) => return Poll::Ready(Err(std::io::ErrorKind::WriteZero.into())),
                Poll::Ready(Ok(n)) => {
                    self.outgoing.drain(..n);
                }
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => return Poll::Pending,
            }
        }
        Poll::Ready(Ok(()))
    }
}

fn invalid_data(error: VncError) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, error.to_string())
}

impl AsyncRead for AnonTlsStream {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let this = &mut *self;
        loop {
            if this.plain_at < this.plain.len() {
                let take = (this.plain.len() - this.plain_at).min(buf.remaining());
                buf.put_slice(&this.plain[this.plain_at..this.plain_at + take]);
                this.plain_at += take;
                return Poll::Ready(Ok(()));
            }
            if this.closed {
                return Poll::Ready(Ok(()));
            }
            if this.incoming.len() >= 5 {
                let length = usize::from(u16::from_be_bytes([this.incoming[3], this.incoming[4]]));
                if length > MAX_RECORD {
                    return Poll::Ready(Err(invalid_data(tls_error(format!("a record of {length} bytes")))));
                }
                if this.incoming.len() >= 5 + length {
                    let kind = this.incoming[0];
                    let body: Vec<u8> = this.incoming[5..5 + length].to_vec();
                    this.incoming.drain(..5 + length);
                    let content = this.receive.open(kind, &body).map_err(invalid_data)?;
                    match kind {
                        APPLICATION_DATA => {
                            this.plain = content;
                            this.plain_at = 0;
                        }
                        // close_notify ends the stream; any other alert is
                        // an error.
                        ALERT if content.get(1) == Some(&0) => this.closed = true,
                        ALERT => {
                            return Poll::Ready(Err(invalid_data(tls_error(format!("the server sent alert {content:?}")))));
                        }
                        other => {
                            return Poll::Ready(Err(invalid_data(tls_error(format!("a record of type {other}")))));
                        }
                    }
                    continue;
                }
            }
            let mut chunk = [0u8; 16 * 1024];
            let mut read = ReadBuf::new(&mut chunk);
            match Pin::new(&mut this.inner).poll_read(cx, &mut read) {
                Poll::Ready(Ok(())) if read.filled().is_empty() => {
                    return Poll::Ready(if this.incoming.is_empty() {
                        Ok(())
                    } else {
                        Err(std::io::ErrorKind::UnexpectedEof.into())
                    });
                }
                Poll::Ready(Ok(())) => this.incoming.extend_from_slice(read.filled()),
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

impl AsyncWrite for AnonTlsStream {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        let this = &mut *self;
        if this.drain(cx)?.is_pending() {
            return Poll::Pending;
        }
        let take = buf.len().min(MAX_PLAINTEXT);
        let body = this.send.seal(APPLICATION_DATA, &buf[..take]).map_err(invalid_data)?;
        this.outgoing = record(APPLICATION_DATA, TLS12, &body);
        let _ = this.drain(cx)?;
        Poll::Ready(Ok(take))
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let this = &mut *self;
        if this.drain(cx)?.is_pending() {
            return Poll::Pending;
        }
        Pin::new(&mut this.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        let this = &mut *self;
        if this.drain(cx)?.is_pending() {
            return Poll::Pending;
        }
        Pin::new(&mut this.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    #[test]
    fn the_prf_matches_the_tls12_test_vector() {
        // The widely used TLS 1.2 PRF (SHA-256) vector (IETF TLS list,
        // "TLS 1.2 PRF test vectors"): 100 bytes.
        let out = prf(
            &hex("9bbe436ba940f017b17652849a71db35"),
            b"test label",
            &hex("a0ba9f936cda311827a6f796ffd5198c"),
            100,
        );
        assert_eq!(
            out,
            hex(
                "e3f229ba727be17b8d122620557cd453c2aab21d07c3d495329b52d4e61edb5a6b301791e90d35c9c9a46b4e14baf9af0fa022f7077def17abfd3797c0564bab4fbc91666e9def9b97fce34f796789baa48082d122ee42c5a72e5a5110fff70187347b66"
            )
        );
    }

    #[test]
    fn a_record_opens_on_the_other_side_and_a_changed_one_does_not() {
        let mut ours = Direction { mac_key: vec![1; 20], cipher: Cipher::new(&[2; 16]), sequence: 0 };
        let mut theirs = Direction { mac_key: vec![1; 20], cipher: Cipher::new(&[2; 16]), sequence: 0 };
        for text in [&b""[..], b"x", b"exactly sixteen!", &[7u8; 100][..]] {
            let body = ours.seal(APPLICATION_DATA, text).unwrap();
            assert_eq!(theirs.open(APPLICATION_DATA, &body).unwrap(), text);
        }
        let mut body = ours.seal(APPLICATION_DATA, b"hello").unwrap();
        let last = body.len() - 1;
        body[last] ^= 1;
        assert!(theirs.open(APPLICATION_DATA, &body).is_err());
    }

    /// A GnuTLS anonymous server set up as QEMU 10's `tls-creds-anon` is
    /// (`ORYXIS_VNC_ANON_DH_SERVER`: anonymous credentials with NO
    /// finite-field group of their own, priority `NORMAL:+ANON-DH`; QEMU
    /// 10 no longer generates DH parameters). GnuTLS then does anonymous
    /// DH only over a named group the client offers (RFC 7919): the
    /// handshake goes through, and a line comes back from its echo.
    #[tokio::test]
    #[ignore = "needs a GnuTLS anonymous server: ORYXIS_VNC_ANON_DH_SERVER"]
    async fn an_anonymous_server_without_its_own_group_takes_a_named_one() {
        let server = std::env::var_os("ORYXIS_VNC_ANON_DH_SERVER").expect("ORYXIS_VNC_ANON_DH_SERVER names the server");
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let mut child = tokio::process::Command::new(server)
            .arg(port.to_string())
            .stdout(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("the server starts");
        let mut stream = None;
        for _ in 0..100 {
            if let Ok(s) = tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
                stream = Some(s);
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let stream = stream.expect("gnutls-serv listens");
        let mut tls = tokio::time::timeout(std::time::Duration::from_secs(10), upgrade(Box::new(stream)))
            .await
            .expect("the handshake ends")
            .expect("the handshake goes through");
        tls.write_all(b"hello over anonymous DH\n").await.unwrap();
        let mut echo = vec![0u8; 24];
        tokio::time::timeout(std::time::Duration::from_secs(5), tls.read_exact(&mut echo)).await.unwrap().unwrap();
        assert_eq!(echo, b"hello over anonymous DH\n");
        let _ = child.kill().await;
    }
}
