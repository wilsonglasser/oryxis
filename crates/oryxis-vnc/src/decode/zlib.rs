//! Zlib (rfbproto 7.7.2): raw pixels through the connection's zlib stream.

use tokio::io::{AsyncRead, AsyncReadExt as _};

use super::inflate::Inflate;
use super::rect::{Rect, invalid};

pub(crate) async fn decode<R: AsyncRead + Unpin>(reader: &mut R, w: u16, h: u16, stream: &mut Inflate) -> std::io::Result<Rect> {
    let mut rect = Rect::new(w, h);
    let expected = rect.rgba.len();
    let length = reader.read_u32().await? as usize;
    // Deflate never grows data past a few bytes per 16 KiB block.
    if length > expected + expected / 1000 + 1024 {
        return Err(invalid(format!("{length} bytes of Zlib for a {w}x{h} rectangle")));
    }
    let compressed = crate::wire::bytes(reader, length).await?;
    let pixels = stream.chunk(&compressed, expected).map_err(invalid)?;
    if pixels.len() != expected {
        return Err(invalid(format!("Zlib gave {} bytes for a {w}x{h} rectangle", pixels.len())));
    }
    rect.rgba = pixels;
    Ok(rect)
}
