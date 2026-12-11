//! macOS Screen Sharing's record layer, after the SRP login, as Remora
//! (`Vendor/apple-mvs/records.c`, GPL-3.0-or-later) and noVNC-ARD read it:
//! every byte of RFB after activation goes in records of
//! `[BE16 ciphertext length][AES-128-CBC ciphertext]`, the plaintext
//! `[BE16 body length][body][zero filler][SHA-1 digest]` padded to whole
//! blocks, the digest over the direction's 32-bit sequence number (from
//! zero) and everything before it, the CBC chain carried from record to
//! record in each direction. The content key and IV arrive wrapped
//! (AES-128-ECB under the login's key) in a FramebufferUpdate rectangle of
//! encoding 1103 after this client asked for them.

use std::pin::Pin;
use std::task::{Context, Poll};

use aes::cipher::{BlockCipherDecrypt as _, BlockCipherEncrypt as _, KeyInit as _};
use sha1::Digest as _;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _, ReadBuf};

use crate::connect::{Stage, io_error};
use crate::{VncError, VncStream};

/// The longest ciphertext a record carries.
const MAX_CIPHER: usize = 65520;
const DIGEST: usize = 20;
/// The most body one record takes.
const MAX_BODY: usize = MAX_CIPHER - 2 - DIGEST;
/// The encryption pseudo-encoding: the key update's rectangle.
pub(crate) const ENCRYPTION: i32 = 1103;

/// A record's ciphertext length for a body of `n` bytes.
fn cipher_length(n: usize) -> usize {
    (2 + n + DIGEST + 15) & !15
}

/// One direction: its cipher, CBC chain and sequence number.
struct Direction {
    cipher: aes::Aes128,
    chain: [u8; 16],
    sequence: u32,
}

impl Direction {
    fn new(key: &[u8; 16], iv: &[u8; 16]) -> Self {
        Self { cipher: aes::Aes128::new(key.into()), chain: *iv, sequence: 0 }
    }

    fn digest(&mut self, plain: &[u8]) -> [u8; DIGEST] {
        let mut h = sha1::Sha1::new();
        h.update(self.sequence.to_be_bytes());
        h.update(plain);
        self.sequence = self.sequence.wrapping_add(1);
        h.finalize().into()
    }

    /// A record of `body` (at most `MAX_BODY`), with its length prefix.
    fn seal(&mut self, body: &[u8]) -> Vec<u8> {
        let length = cipher_length(body.len());
        let mut plain = vec![0u8; length];
        plain[..2].copy_from_slice(&(body.len() as u16).to_be_bytes());
        plain[2..2 + body.len()].copy_from_slice(body);
        let digest = self.digest(&plain[..length - DIGEST]);
        plain[length - DIGEST..].copy_from_slice(&digest);
        for block in plain.as_chunks_mut::<16>().0 {
            for (b, c) in block.iter_mut().zip(self.chain) {
                *b ^= c;
            }
            let mut array = (*block).into();
            self.cipher.encrypt_block(&mut array);
            *block = array.into();
            self.chain = *block;
        }
        let mut out = (length as u16).to_be_bytes().to_vec();
        out.extend_from_slice(&plain);
        out
    }

    /// A record's body, its ciphertext checked.
    fn open(&mut self, cipher: &[u8]) -> Result<Vec<u8>, VncError> {
        let invalid = || VncError::Protocol("an Apple record that does not check".into());
        if cipher.len() < 32 || cipher.len() > MAX_CIPHER || !cipher.len().is_multiple_of(16) {
            return Err(invalid());
        }
        let mut plain = cipher.to_vec();
        for block in plain.as_chunks_mut::<16>().0 {
            let encrypted = *block;
            let mut array = (*block).into();
            self.cipher.decrypt_block(&mut array);
            *block = array.into();
            for (b, c) in block.iter_mut().zip(self.chain) {
                *b ^= c;
            }
            self.chain = encrypted;
        }
        let length = plain.len();
        let expected = self.digest(&plain[..length - DIGEST]);
        let body = usize::from(u16::from_be_bytes([plain[0], plain[1]]));
        if !same(&expected, &plain[length - DIGEST..]) || cipher_length(body) != length {
            return Err(invalid());
        }
        Ok(plain[2..2 + body].to_vec())
    }
}

fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// What the server may send between this client's key request and the
/// key: nothing that needs this client to answer.
pub(crate) struct Waiting {
    /// The server announced a pasteboard change meanwhile.
    pub clipboard_changed: bool,
}

/// Ask for the session keys and activate (the last bytes in the clear),
/// read up to the key update, and run the stream through records from
/// there on.
pub(crate) async fn activate(
    mut stream: Box<dyn VncStream>,
    wrapping_key: &[u8; 16],
) -> Result<(Box<dyn VncStream>, Waiting), VncError> {
    let after = |e| io_error(Stage::AfterLogin, e);
    const CONTROLS: [u8; 20] = [
        0x12, 0, 0, 1, 0, 1, 0, 1, 0, 0, 0, 1, // request the AES session keys
        0x12, 0, 0, 2, 0, 1, 0, 0, // activate
    ];
    stream.write_all(&CONTROLS).await.map_err(after)?;
    let mut waiting = Waiting { clipboard_changed: false };
    let material = loop {
        match stream.read_u8().await.map_err(after)? {
            // Bell, ARDAck, NOP.
            2 | 4 | 7 => {}
            // StateChange: command 2 of kind 1 is a pasteboard change.
            0x14 => {
                let mut head = [0u8; 3];
                stream.read_exact(&mut head).await.map_err(after)?;
                let n = usize::from(u16::from_be_bytes([head[1], head[2]]));
                let body = crate::wire::bytes(&mut stream, n).await.map_err(after)?;
                if body.len() >= 4 && body[..4] == [0, 1, 0, 2] {
                    waiting.clipboard_changed = true;
                }
            }
            0 => {
                let mut head = [0u8; 3];
                stream.read_exact(&mut head).await.map_err(after)?;
                match u16::from_be_bytes([head[1], head[2]]) {
                    0 => {}
                    1 => {
                        let mut rect = [0u8; 16];
                        stream.read_exact(&mut rect).await.map_err(after)?;
                        let encoding = i32::from_be_bytes(rect[8..12].try_into().expect("4 bytes"));
                        let generation = u32::from_be_bytes(rect[12..16].try_into().expect("4 bytes"));
                        if encoding != ENCRYPTION || generation != 1 {
                            return Err(VncError::Protocol(format!("an update of encoding {encoding} before the session keys")));
                        }
                        let mut material = zeroize::Zeroizing::new([0u8; 32]);
                        stream.read_exact(&mut *material).await.map_err(after)?;
                        break material;
                    }
                    n => return Err(VncError::Protocol(format!("an update of {n} rectangles before the session keys"))),
                }
            }
            other => return Err(VncError::Protocol(format!("server message {other} before the session keys"))),
        }
    };
    // The two blocks, unwrapped: the content key and the initial IV.
    let unwrap = aes::Aes128::new(wrapping_key.into());
    let mut keys = zeroize::Zeroizing::new([0u8; 32]);
    for (out, block) in keys.as_chunks_mut::<16>().0.iter_mut().zip(material.as_chunks::<16>().0) {
        let mut array = (*block).into();
        unwrap.decrypt_block(&mut array);
        *out = array.into();
    }
    let (key, iv): (&[u8; 16], &[u8; 16]) = (keys[..16].try_into().expect("16"), keys[16..].try_into().expect("16"));
    let records = Records {
        inner: stream,
        receive: Direction::new(key, iv),
        send: Direction::new(key, iv),
        incoming: Vec::new(),
        plain: Vec::new(),
        plain_at: 0,
        outgoing: Vec::new(),
    };
    Ok((Box::new(records), waiting))
}

/// RFB over the records.
pub(crate) struct Records {
    inner: Box<dyn VncStream>,
    receive: Direction,
    send: Direction,
    incoming: Vec<u8>,
    plain: Vec<u8>,
    plain_at: usize,
    outgoing: Vec<u8>,
}

impl Records {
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

impl AsyncRead for Records {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let this = &mut *self;
        loop {
            if this.plain_at < this.plain.len() {
                let take = (this.plain.len() - this.plain_at).min(buf.remaining());
                buf.put_slice(&this.plain[this.plain_at..this.plain_at + take]);
                this.plain_at += take;
                return Poll::Ready(Ok(()));
            }
            if this.incoming.len() >= 2 {
                let length = usize::from(u16::from_be_bytes([this.incoming[0], this.incoming[1]]));
                if this.incoming.len() >= 2 + length {
                    let cipher: Vec<u8> = this.incoming[2..2 + length].to_vec();
                    this.incoming.drain(..2 + length);
                    this.plain = this
                        .receive
                        .open(&cipher)
                        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;
                    this.plain_at = 0;
                    continue;
                }
            }
            let mut chunk = [0u8; 16 * 1024];
            let mut read = ReadBuf::new(&mut chunk);
            match Pin::new(&mut this.inner).poll_read(cx, &mut read) {
                // An end between records is the server leaving; inside
                // one, a truncation.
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

impl AsyncWrite for Records {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<std::io::Result<usize>> {
        let this = &mut *self;
        if this.drain(cx)?.is_pending() {
            return Poll::Pending;
        }
        let take = buf.len().min(MAX_BODY);
        this.outgoing = this.send.seal(&buf[..take]);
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

    #[test]
    fn a_record_opens_on_the_other_side_in_sequence_and_a_changed_one_does_not() {
        let (key, iv) = ([7u8; 16], [9u8; 16]);
        let (mut send, mut receive) = (Direction::new(&key, &iv), Direction::new(&key, &iv));
        for body in [&b"first"[..], &[0u8; 300][..], &b""[..]] {
            let record = send.seal(body);
            let length = usize::from(u16::from_be_bytes([record[0], record[1]]));
            assert_eq!(length, cipher_length(body.len()));
            assert_eq!(receive.open(&record[2..]).unwrap(), body);
        }
        let mut changed = send.seal(b"tampered");
        changed[10] ^= 1;
        assert!(receive.open(&changed[2..]).is_err());
    }

    #[test]
    fn a_record_out_of_sequence_does_not_check() {
        let (key, iv) = ([1u8; 16], [2u8; 16]);
        let (mut send, mut receive) = (Direction::new(&key, &iv), Direction::new(&key, &iv));
        let _skipped = send.seal(b"one");
        let second = send.seal(b"two");
        assert!(receive.open(&second[2..]).is_err());
    }
}
