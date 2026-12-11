//! RealVNC's RSA-AES security types (rfbproto 7.2.5): RA2 (5), RA2ne (6),
//! RA2r (13), RA2_256 (129), RA2ne_256 (130), RA2r_256 (133).
//!
//! The server sends its RSA public key (the caller decides on it, as on a
//! TLS certificate: a pin or the question); each side sends 16 random
//! bytes under the other's key (PKCS#1 v1.5); the session keys are a hash
//! of both randoms (SHA-1 cut to 16 bytes, or SHA-256); from then on every
//! message is AES-EAX with a 2-byte length as associated data and a 16-byte
//! little-endian message index as nonce. The hashes of both public keys
//! are exchanged and checked, then the login (a name and password, or a
//! password). RA2 and its 256 / two-step variants keep the whole session
//! encrypted (a layer under RFB, like TLS: [`Ra2Stream`]); the "ne" ones
//! encrypt only the handshake.

use std::pin::Pin;
use std::task::{Context, Poll};

use aes::cipher::{BlockCipherEncrypt as _, KeyInit as _};
use oryxis_desktop::{CertificateCheck, ServerCertificate};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf};

use crate::{VncConfig, VncError, VncStream, wire};

/// Which RSA-AES type, by its RFB number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Variant(pub u8);

impl Variant {
    pub(crate) const ALL: [u8; 6] = [5, 6, 13, 129, 130, 133];

    fn wide(self) -> bool {
        matches!(self.0, 129..=133)
    }

    fn encrypts_the_session(self) -> bool {
        !matches!(self.0, 6 | 130)
    }

    fn two_step(self) -> bool {
        matches!(self.0, 13 | 133)
    }

    fn hash(self, parts: &[&[u8]]) -> Vec<u8> {
        use sha1::Digest as _;
        if self.wide() {
            let mut hasher = sha2::Sha256::new();
            for part in parts {
                hasher.update(part);
            }
            hasher.finalize().to_vec()
        } else {
            let mut hasher = sha1::Sha1::new();
            for part in parts {
                hasher.update(part);
            }
            hasher.finalize().to_vec()
        }
    }

    /// The random each side sends, and the AES key: 16 bytes, or 32 for
    /// the 256 variants (rfbproto does not say; TigerVNC's server sends
    /// 32, measured).
    fn key_len(self) -> usize {
        if self.wide() { 32 } else { 16 }
    }

    /// A session key: the hash cut to the AES key size.
    fn key(self, first: &[u8], second: &[u8]) -> Vec<u8> {
        let mut key = self.hash(&[first, second]);
        key.truncate(self.key_len());
        key
    }
}

/// The key sizes taken from a server (CHOSEN: RFB says the client
/// disconnects on a key too small or too big; 1024 to 8192 bits).
const SERVER_KEY_BITS: std::ops::RangeInclusive<u32> = 1024..=8192;
/// This side's key: 2048 bits, made for each connection.
const CLIENT_KEY_BITS: usize = 2048;

fn invalid(what: impl Into<String>) -> VncError {
    VncError::Protocol(what.into())
}

fn io(error: std::io::Error) -> VncError {
    if crate::is_network_error(&error) {
        VncError::Transport(error.to_string())
    } else {
        VncError::Protocol(error.to_string())
    }
}

/// Run the handshake over `stream`. The stream after it: the encrypting
/// layer for the types that keep the session encrypted, the same stream
/// for the "ne" ones. The SecurityResult is the caller's to read from it.
pub(crate) async fn handshake(
    mut stream: Box<dyn VncStream>,
    variant: Variant,
    config: &VncConfig,
    check: CertificateCheck,
) -> Result<Box<dyn VncStream>, VncError> {
    // The server's key, decided on before anything of ours is sent.
    let bits = stream.read_u32().await.map_err(io)?;
    if !SERVER_KEY_BITS.contains(&bits) {
        return Err(invalid(format!("an RSA key of {bits} bits")));
    }
    let size = bits.div_ceil(8) as usize;
    let modulus = wire::bytes(&mut stream, size).await.map_err(io)?;
    let exponent = wire::bytes(&mut stream, size).await.map_err(io)?;
    let mut server_blob = bits.to_be_bytes().to_vec();
    server_blob.extend_from_slice(&modulus);
    server_blob.extend_from_slice(&exponent);
    let seen = ServerCertificate::from_der(&server_blob);
    if !check(&seen) {
        return Err(VncError::CertificateRefused(Box::new(seen)));
    }
    let server_key = rsa::PublicKey::new(
        rsa::BoxedUint::from_be_slice_vartime(&modulus),
        rsa::BoxedUint::from_be_slice_vartime(&exponent),
    )
    .map_err(|e| invalid(format!("the server's RSA key: {e}")))?;

    // Ours.
    let client_key = tokio::task::spawn_blocking(|| rsa::PrivateKey::new(&mut getrandom::SysRng, CLIENT_KEY_BITS))
        .await
        .map_err(|e| VncError::Session(e.to_string()))?
        .map_err(|e| VncError::Session(format!("an RSA key: {e}")))?;
    let client_blob = public_blob(&client_key.to_public_key());
    stream.write_all(&client_blob).await.map_err(io)?;

    // The randoms.
    let length = usize::from(stream.read_u16().await.map_err(io)?);
    if length != CLIENT_KEY_BITS / 8 {
        return Err(invalid(format!("an encrypted random of {length} bytes")));
    }
    let encrypted = wire::bytes(&mut stream, length).await.map_err(io)?;
    let server_random = client_key
        .decrypt(rsa::Pkcs1v15Encrypt, &encrypted)
        .map_err(|e| invalid(format!("the server's random: {e}")))?;
    if server_random.len() != variant.key_len() {
        return Err(invalid(format!("a server random of {} bytes", server_random.len())));
    }
    let client_random = random(variant.key_len())?;
    let sealed = server_key
        .encrypt(&mut getrandom::SysRng, rsa::Pkcs1v15Encrypt, &client_random)
        .map_err(|e| VncError::Session(format!("encrypting our random: {e}")))?;
    let mut message = (sealed.len() as u16).to_be_bytes().to_vec();
    message.extend_from_slice(&sealed);
    stream.write_all(&message).await.map_err(io)?;

    let mut channel = Channel::new(
        &variant.key(&server_random, &client_random),
        &variant.key(&client_random, &server_random),
    );

    // Both hashes of the keys, checked.
    let server_hash = channel.read(&mut stream).await?;
    if server_hash != variant.hash(&[&server_blob, &client_blob]) {
        return Err(invalid("the server's key hash does not match"));
    }
    channel.write(&mut stream, &variant.hash(&[&client_blob, &server_blob])).await?;

    // The login it asks for.
    let subtype = channel.read(&mut stream).await?;
    let want_user = match subtype.as_slice() {
        [1] => true,
        [2] => false,
        other => return Err(invalid(format!("RSA-AES subtype {other:?}"))),
    };
    if config.password.is_empty() {
        return Err(VncError::PasswordNeeded);
    }
    if want_user && config.username.is_empty() {
        return Err(VncError::UsernameNeeded);
    }
    let user = if want_user { config.username.as_bytes() } else { &[] };
    let password = config.password.expose_secret().as_bytes();
    if user.len() > 255 || password.len() > 255 {
        return Err(VncError::Unsupported("RSA-AES takes a login name and password of at most 255 bytes".into()));
    }
    let mut login = zeroize::Zeroizing::new(Vec::with_capacity(2 + user.len() + password.len()));
    login.push(user.len() as u8);
    login.extend_from_slice(user);
    login.push(password.len() as u8);
    login.extend_from_slice(password);
    channel.write(&mut stream, &login).await?;

    if variant.two_step() {
        // A second round, under the first keys: the server's new random,
        // then ours; new keys, the message index from zero.
        let server_random = channel.read(&mut stream).await?;
        if server_random.len() != variant.key_len() {
            return Err(invalid(format!("a second server random of {} bytes", server_random.len())));
        }
        let client_random = random(variant.key_len())?;
        channel.write(&mut stream, &client_random).await?;
        channel = Channel::new(
            &variant.key(&server_random, &client_random),
            &variant.key(&client_random, &server_random),
        );
    }

    if variant.encrypts_the_session() {
        Ok(Box::new(Ra2Stream::new(stream, channel)))
    } else {
        Ok(stream)
    }
}

fn random(len: usize) -> Result<Vec<u8>, VncError> {
    let mut random = vec![0u8; len];
    getrandom::fill(&mut random).map_err(|e| VncError::Session(format!("the random source: {e}")))?;
    Ok(random)
}

/// A public key as RSA-AES sends it: the bit length, then the modulus and
/// the exponent, each `ceil(bits / 8)` bytes, big-endian.
fn public_blob(key: &rsa::PublicKey) -> Vec<u8> {
    use rsa::traits::PublicKeyParts as _;
    let size = key.size();
    let bits = key.n().bit_width_vartime();
    let mut blob = bits.to_be_bytes().to_vec();
    for part in [key.n().to_be_bytes_trimmed_vartime(), key.e().to_be_bytes_trimmed_vartime()] {
        blob.extend(std::iter::repeat_n(0u8, size.saturating_sub(part.len())));
        blob.extend_from_slice(&part);
    }
    blob
}

/// AES with a 128- or 256-bit key.
enum Aes {
    A128(Box<aes::Aes128>),
    A256(Box<aes::Aes256>),
}

impl Aes {
    fn new(key: &[u8]) -> Self {
        match key.len() {
            16 => Self::A128(Box::new(aes::Aes128::new_from_slice(key).expect("a 16-byte key"))),
            _ => Self::A256(Box::new(aes::Aes256::new_from_slice(key).expect("a 32-byte key"))),
        }
    }

    fn encrypt(&self, block: &mut [u8; 16]) {
        let mut array = (*block).into();
        match self {
            Self::A128(cipher) => cipher.encrypt_block(&mut array),
            Self::A256(cipher) => cipher.encrypt_block(&mut array),
        }
        *block = array.into();
    }
}

/// AES-EAX (Bellare, Rogaway, Wagner): CTR for the data, OMAC (CMAC) for
/// the nonce, the header and the ciphertext, the tag their XOR.
pub(crate) struct Eax {
    aes: Aes,
    k1: [u8; 16],
    k2: [u8; 16],
}

impl Eax {
    pub(crate) fn new(key: &[u8]) -> Self {
        let aes = Aes::new(key);
        let double = |block: [u8; 16]| {
            let value = u128::from_be_bytes(block);
            let shifted = value << 1;
            (if value >> 127 == 1 { shifted ^ 0x87 } else { shifted }).to_be_bytes()
        };
        let mut l = [0u8; 16];
        aes.encrypt(&mut l);
        let k1 = double(l);
        let k2 = double(k1);
        Self { aes, k1, k2 }
    }

    /// CMAC of `[0; 15] || t || data` (OMAC with tweak `t`).
    fn omac(&self, t: u8, data: &[u8]) -> [u8; 16] {
        let mut prefix = [0u8; 16];
        prefix[15] = t;
        let mut state = prefix;
        if data.is_empty() {
            // The prefix is the last (whole) block.
            xor(&mut state, &self.k1);
            self.aes.encrypt(&mut state);
            return state;
        }
        self.aes.encrypt(&mut state);
        let blocks = data.len().div_ceil(16);
        for i in 0..blocks {
            let start = i * 16;
            let chunk = &data[start.min(data.len())..(start + 16).min(data.len())];
            let mut block = [0u8; 16];
            block[..chunk.len()].copy_from_slice(chunk);
            if i == blocks - 1 {
                if chunk.len() == 16 {
                    xor(&mut block, &self.k1);
                } else {
                    block[chunk.len()] = 0x80;
                    xor(&mut block, &self.k2);
                }
            }
            xor(&mut state, &block);
            self.aes.encrypt(&mut state);
        }
        state
    }

    fn ctr(&self, counter: [u8; 16], data: &mut [u8]) {
        let mut counter = u128::from_be_bytes(counter);
        for chunk in data.chunks_mut(16) {
            let mut stream = counter.to_be_bytes();
            self.aes.encrypt(&mut stream);
            for (byte, key) in chunk.iter_mut().zip(stream) {
                *byte ^= key;
            }
            counter = counter.wrapping_add(1);
        }
    }

    /// Encrypt `data` in place; the tag.
    pub(crate) fn seal(&self, nonce: &[u8], header: &[u8], data: &mut [u8]) -> [u8; 16] {
        let n = self.omac(0, nonce);
        let h = self.omac(1, header);
        self.ctr(n, data);
        let mut tag = self.omac(2, data);
        xor(&mut tag, &n);
        xor(&mut tag, &h);
        tag
    }

    /// Check `tag` and decrypt `data` in place; false (and `data`
    /// untouched) when the tag does not match.
    pub(crate) fn open(&self, nonce: &[u8], header: &[u8], data: &mut [u8], tag: &[u8]) -> bool {
        let n = self.omac(0, nonce);
        let h = self.omac(1, header);
        let mut expected = self.omac(2, data);
        xor(&mut expected, &n);
        xor(&mut expected, &h);
        // Constant time: every byte compared.
        if expected.iter().zip(tag).fold(0u8, |acc, (a, b)| acc | (a ^ b)) != 0 || tag.len() != 16 {
            return false;
        }
        self.ctr(n, data);
        true
    }
}

/// XOR `other` into `block`.
fn xor(block: &mut [u8; 16], other: &[u8; 16]) {
    for (a, b) in block.iter_mut().zip(other) {
        *a ^= b;
    }
}

/// Both directions of an RSA-AES session: a key and a message index each.
pub(crate) struct Channel {
    send: Eax,
    receive: Eax,
    sent: u128,
    received: u128,
}

/// The longest message in one frame (the length is a `u16`).
const MAX_MESSAGE: usize = u16::MAX as usize;

impl Channel {
    fn new(client_key: &[u8], server_key: &[u8]) -> Self {
        Self { send: Eax::new(client_key), receive: Eax::new(server_key), sent: 0, received: 0 }
    }

    /// One framed message, encrypted.
    fn seal(&mut self, plain: &[u8]) -> Vec<u8> {
        let header = (plain.len() as u16).to_be_bytes();
        let mut frame = header.to_vec();
        let mut data = plain.to_vec();
        let tag = self.send.seal(&self.sent.to_le_bytes(), &header, &mut data);
        self.sent = self.sent.wrapping_add(1);
        frame.extend_from_slice(&data);
        frame.extend_from_slice(&tag);
        frame
    }

    /// Decrypt one frame's body (after its 2-byte length) and tag.
    fn open(&mut self, header: [u8; 2], mut data: Vec<u8>, tag: &[u8]) -> Result<Vec<u8>, VncError> {
        if !self.receive.open(&self.received.to_le_bytes(), &header, &mut data, tag) {
            return Err(invalid("an RSA-AES message whose tag does not match"));
        }
        self.received = self.received.wrapping_add(1);
        Ok(data)
    }

    async fn read(&mut self, stream: &mut Box<dyn VncStream>) -> Result<Vec<u8>, VncError> {
        let mut header = [0u8; 2];
        stream.read_exact(&mut header).await.map_err(io)?;
        let length = usize::from(u16::from_be_bytes(header));
        let data = wire::bytes(stream, length).await.map_err(io)?;
        let mut tag = [0u8; 16];
        stream.read_exact(&mut tag).await.map_err(io)?;
        self.open(header, data, &tag)
    }

    async fn write(&mut self, stream: &mut Box<dyn VncStream>, plain: &[u8]) -> Result<(), VncError> {
        let frame = self.seal(plain);
        stream.write_all(&frame).await.map_err(io)
    }
}

/// The RSA-AES layer between the connection and RFB: what is written goes
/// out in sealed messages, what is read comes from opened ones (one RFB
/// message may span several, and one may carry several).
pub(crate) struct Ra2Stream {
    inner: Box<dyn VncStream>,
    channel: Channel,
    /// Raw bytes read and not yet a whole frame.
    incoming: Vec<u8>,
    /// Plain bytes opened and not yet read.
    plain: Vec<u8>,
    plain_at: usize,
    /// Sealed bytes not yet written.
    outgoing: Vec<u8>,
}

impl Ra2Stream {
    fn new(inner: Box<dyn VncStream>, channel: Channel) -> Self {
        Self { inner, channel, incoming: Vec::new(), plain: Vec::new(), plain_at: 0, outgoing: Vec::new() }
    }

    /// Write what is sealed and waiting; Ready when all of it went.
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

impl AsyncRead for Ra2Stream {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let this = &mut *self;
        loop {
            if this.plain_at < this.plain.len() {
                let take = (this.plain.len() - this.plain_at).min(buf.remaining());
                buf.put_slice(&this.plain[this.plain_at..this.plain_at + take]);
                this.plain_at += take;
                return Poll::Ready(Ok(()));
            }
            // A whole frame in hand: opened.
            if this.incoming.len() >= 2 {
                let length = usize::from(u16::from_be_bytes([this.incoming[0], this.incoming[1]]));
                if this.incoming.len() >= 2 + length + 16 {
                    let header = [this.incoming[0], this.incoming[1]];
                    let data = this.incoming[2..2 + length].to_vec();
                    let tag = this.incoming[2 + length..2 + length + 16].to_vec();
                    this.incoming.drain(..2 + length + 16);
                    let plain = this
                        .channel
                        .open(header, data, &tag)
                        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
                    this.plain = plain;
                    this.plain_at = 0;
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

impl AsyncWrite for Ra2Stream {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        let this = &mut *self;
        // What was sealed before goes first, so messages keep their order.
        if this.drain(cx)?.is_pending() {
            return Poll::Pending;
        }
        let take = buf.len().min(MAX_MESSAGE);
        let frame = this.channel.seal(&buf[..take]);
        this.outgoing = frame;
        // Taken whatever the socket does now: the rest goes on the next
        // write or flush.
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
    fn eax_matches_its_papers_test_vectors() {
        // Bellare, Rogaway, Wagner, "The EAX Mode of Operation", appendix:
        // the first two AES-128 vectors.
        let eax = Eax::new(&hex("233952DEE4D5ED5F9B9C6D6FF80FF478"));
        let mut data = Vec::new();
        let tag = eax.seal(&hex("62EC67F9C3A4A407FCB2A8C49031A8B3"), &hex("6BFB914FD07EAE6B"), &mut data);
        assert_eq!(tag.to_vec(), hex("E037830E8389F27B025A2D6527E79D01"));

        let eax = Eax::new(&hex("91945D3F4DCBEE0BF45EF52255F095A4"));
        let mut data = hex("F7FB");
        let tag = eax.seal(&hex("BECAF043B0A23D843194BA972C66DEBD"), &hex("FA3BFD4806EB53FA"), &mut data);
        assert_eq!(data, hex("19DD"));
        assert_eq!(tag.to_vec(), hex("5C4C9331049D0BDAB0277408F67967E5"));
        // And opens back, refusing a changed tag.
        let mut back = data.clone();
        assert!(eax.open(&hex("BECAF043B0A23D843194BA972C66DEBD"), &hex("FA3BFD4806EB53FA"), &mut back, &tag));
        assert_eq!(back, hex("F7FB"));
        let mut tampered = data.clone();
        let mut bad = tag;
        bad[0] ^= 1;
        assert!(!eax.open(&hex("BECAF043B0A23D843194BA972C66DEBD"), &hex("FA3BFD4806EB53FA"), &mut tampered, &bad));
        assert_eq!(tampered, data, "nothing decrypted under a bad tag");
    }

    #[test]
    fn the_keys_are_the_hash_of_both_randoms_in_each_order() {
        let sha1 = Variant(5);
        let sha256 = Variant(129);
        let (a, b) = ([1u8; 16], [2u8; 16]);
        assert_eq!(sha1.key(&a, &b).len(), 16);
        assert_eq!(sha256.key(&a, &b).len(), 32);
        assert_ne!(sha1.key(&a, &b), sha1.key(&b, &a));
        assert!(!Variant(6).encrypts_the_session() && Variant(5).encrypts_the_session());
        assert!(Variant(133).two_step() && Variant(133).wide());
    }

    /// The server's half of RA2r (the two-step type), as rfbproto 7.2.5
    /// describes it, against the client's.
    #[tokio::test]
    async fn the_two_step_type_renews_its_keys_after_the_login() {
        use rsa::traits::PublicKeyParts as _;
        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        let config = VncConfig {
            server_name: "test".into(),
            username: String::new(),
            xvp_target: String::new(),
            password: oryxis_desktop::Password::new("s3cret"),
            shared: true,
            apple_profile: true,
            clipboard: true,
            reconnect: Default::default(),
            encodings: None,
            security: None,
            require_tls: false,
            openh264_library: None,
            quality: Default::default(),
            view_only: false,
            audio: false,
            audio_tap: None,
            tally: None,
        };
        let variant = Variant(13);
        let server = tokio::spawn(async move {
            let mut io: Box<dyn VncStream> = Box::new(server_io);
            let key = rsa::PrivateKey::new(&mut getrandom::SysRng, 2048).unwrap();
            let server_blob = public_blob(&key.to_public_key());
            io.write_all(&server_blob).await.unwrap();
            // The client's key.
            let bits = io.read_u32().await.unwrap();
            let size = bits.div_ceil(8) as usize;
            let n = wire::bytes(&mut io, size).await.unwrap();
            let e = wire::bytes(&mut io, size).await.unwrap();
            let mut client_blob = bits.to_be_bytes().to_vec();
            client_blob.extend_from_slice(&n);
            client_blob.extend_from_slice(&e);
            let client_key =
                rsa::PublicKey::new(rsa::BoxedUint::from_be_slice_vartime(&n), rsa::BoxedUint::from_be_slice_vartime(&e))
                    .unwrap();
            let server_random = [3u8; 16];
            let sealed = client_key.encrypt(&mut getrandom::SysRng, rsa::Pkcs1v15Encrypt, &server_random).unwrap();
            io.write_all(&(sealed.len() as u16).to_be_bytes()).await.unwrap();
            io.write_all(&sealed).await.unwrap();
            let length = usize::from(io.read_u16().await.unwrap());
            assert_eq!(length, key.size());
            let client_random = key.decrypt(rsa::Pkcs1v15Encrypt, &wire::bytes(&mut io, length).await.unwrap()).unwrap();
            // The server's direction: its keys are the client's the other
            // way round.
            let mut channel =
                Channel::new(&variant.key(&client_random, &server_random), &variant.key(&server_random, &client_random));
            channel.write(&mut io, &variant.hash(&[&server_blob, &client_blob])).await.unwrap();
            assert_eq!(channel.read(&mut io).await.unwrap(), variant.hash(&[&client_blob, &server_blob]));
            channel.write(&mut io, &[2]).await.unwrap();
            assert_eq!(channel.read(&mut io).await.unwrap(), b"\x00\x06s3cret");
            // The second round.
            let renewed_server = [5u8; 16];
            channel.write(&mut io, &renewed_server).await.unwrap();
            let renewed_client = channel.read(&mut io).await.unwrap();
            let mut channel = Channel::new(
                &variant.key(&renewed_client, &renewed_server),
                &variant.key(&renewed_server, &renewed_client),
            );
            // The result, under the new keys from index zero.
            channel.write(&mut io, &0u32.to_be_bytes()).await.unwrap();
        });
        let stream = handshake(Box::new(client_io), variant, &config, std::sync::Arc::new(|_| true)).await.unwrap();
        let mut stream = stream;
        assert_eq!(stream.read_u32().await.unwrap(), 0, "the result, read through the renewed keys");
        server.await.unwrap();
    }

    #[tokio::test]
    async fn the_layer_carries_bytes_across_frames_both_ways() {
        let (client, server) = tokio::io::duplex(1 << 16);
        let key_c = [7u8; 16];
        let key_s = [9u8; 16];
        let mut ours = Ra2Stream::new(Box::new(client), Channel::new(&key_c, &key_s));
        // The far side's channel: the keys the other way round.
        let mut theirs = Channel::new(&key_s, &key_c);
        let mut server: Box<dyn VncStream> = Box::new(server);
        // One RFB message split across two frames, and two in one.
        let first = theirs.seal(b"hello ");
        let second = theirs.seal(b"world!");
        server.write_all(&first).await.unwrap();
        server.write_all(&second).await.unwrap();
        let mut got = [0u8; 12];
        ours.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"hello world!");
        ours.write_all(b"ping").await.unwrap();
        ours.flush().await.unwrap();
        assert_eq!(theirs.read(&mut server).await.unwrap(), b"ping");
    }
}
