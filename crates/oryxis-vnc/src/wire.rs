//! Reading what the server sends: RFB is big-endian throughout, and every
//! length it supplies is checked against a cap before anything is
//! allocated.

use tokio::io::{AsyncRead, AsyncReadExt as _};

/// The longest text a server may send in one piece: a reason string, a
/// desktop name. Past it the server is not speaking RFB.
pub(crate) const MAX_TEXT: u32 = 64 * 1024;

/// The largest clipboard text taken from the server (CHOSEN: the same
/// 16 MiB the RDP clipboard takes).
pub(crate) const MAX_CLIPBOARD: u32 = 16 * 1024 * 1024;

pub(crate) async fn bytes<R: AsyncRead + Unpin>(reader: &mut R, len: usize) -> std::io::Result<Vec<u8>> {
    let mut buffer = vec![0u8; len];
    reader.read_exact(&mut buffer).await?;
    Ok(buffer)
}

/// A `u32` length, then that many bytes, refused past `cap`.
pub(crate) async fn sized<R: AsyncRead + Unpin>(reader: &mut R, cap: u32) -> std::io::Result<Vec<u8>> {
    let len = reader.read_u32().await?;
    if len > cap {
        return Err(invalid(format!("a length of {len} bytes, past the {cap} this client takes")));
    }
    bytes(reader, len as usize).await
}

/// A `u32`-sized text (reason strings, the desktop name), decoded as UTF-8
/// where it is and Latin-1 where it is not.
pub(crate) async fn text<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<String> {
    Ok(latin1_or_utf8(&sized(reader, MAX_TEXT).await?))
}

pub(crate) fn latin1_or_utf8(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => bytes.iter().map(|b| char::from(*b)).collect(),
    }
}

/// Skip `len` bytes the client has no use for.
pub(crate) async fn skip<R: AsyncRead + Unpin>(reader: &mut R, mut len: usize) -> std::io::Result<()> {
    let mut sink = [0u8; 4096];
    while len > 0 {
        let take = len.min(sink.len());
        reader.read_exact(&mut sink[..take]).await?;
        len -= take;
    }
    Ok(())
}

pub(crate) fn invalid(what: impl Into<String>) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, what.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_length_past_the_cap_is_refused_before_anything_is_read() {
        let mut data: &[u8] = &[0xff, 0xff, 0xff, 0xff, 1, 2, 3];
        assert!(sized(&mut data, MAX_TEXT).await.is_err());
        let mut data: &[u8] = &[0, 0, 0, 2, b'h', b'i'];
        assert_eq!(text(&mut data).await.unwrap(), "hi");
    }

    #[test]
    fn a_name_that_is_not_utf8_reads_as_latin1() {
        assert_eq!(latin1_or_utf8(&[0x63, 0x61, 0x66, 0xe9]), "café");
        assert_eq!(latin1_or_utf8("café".as_bytes()), "café");
    }
}
