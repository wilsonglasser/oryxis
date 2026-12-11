//! RRE (RFC 6143 7.7.3) and CoRRE (rfbproto 7.7.5): a background colour
//! and solid sub-rectangles, CoRRE's positions and sizes one byte each.

use tokio::io::{AsyncRead, AsyncReadExt as _};

use super::rect::{Rect, fits, invalid, pixel};

pub(crate) async fn decode<R: AsyncRead + Unpin>(reader: &mut R, w: u16, h: u16) -> std::io::Result<Rect> {
    decode_with(reader, w, h, false).await
}

/// CoRRE: RRE with one-byte positions and sizes.
pub(crate) async fn decode_corre<R: AsyncRead + Unpin>(reader: &mut R, w: u16, h: u16) -> std::io::Result<Rect> {
    decode_with(reader, w, h, true).await
}

async fn decode_with<R: AsyncRead + Unpin>(reader: &mut R, w: u16, h: u16, compact: bool) -> std::io::Result<Rect> {
    let mut rect = Rect::new(w, h);
    let count = reader.read_u32().await? as usize;
    if count > rect.w * rect.h {
        return Err(invalid(format!("{count} sub-rectangles in a {w}x{h} rectangle")));
    }
    let background = pixel(reader).await?;
    rect.fill(0, 0, rect.w, rect.h, background);
    for _ in 0..count {
        let colour = pixel(reader).await?;
        let (x, y, sw, sh) = if compact {
            let mut b = [0u8; 4];
            reader.read_exact(&mut b).await?;
            (usize::from(b[0]), usize::from(b[1]), usize::from(b[2]), usize::from(b[3]))
        } else {
            (
                usize::from(reader.read_u16().await?),
                usize::from(reader.read_u16().await?),
                usize::from(reader.read_u16().await?),
                usize::from(reader.read_u16().await?),
            )
        };
        if !fits(x, y, sw, sh, rect.w, rect.h) {
            return Err(invalid("an RRE sub-rectangle outside its rectangle"));
        }
        rect.fill(x, y, sw, sh, colour);
    }
    Ok(rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_background_and_its_sub_rectangles() {
        // 4x2: blue, with a red 2x1 at (1, 1).
        let mut data = vec![0, 0, 0, 1, 0, 0, 255, 0, 255, 0, 0, 0];
        data.extend_from_slice(&[0, 1, 0, 1, 0, 2, 0, 1]);
        let rect = decode(&mut data.as_slice(), 4, 2).await.unwrap();
        assert_eq!(&rect.rgba[0..4], &[0, 0, 255, 255]);
        assert_eq!(&rect.rgba[(4 + 1) * 4..(4 + 1) * 4 + 4], &[255, 0, 0, 255]);
        assert_eq!(&rect.rgba[(4 + 3) * 4..(4 + 3) * 4 + 4], &[0, 0, 255, 255]);
        // A sub-rectangle reaching outside is refused, never painted.
        let mut bad = vec![0, 0, 0, 1, 0, 0, 0, 0, 9, 9, 9, 0, 0, 3, 0, 0, 0, 2, 0, 1];
        assert!(decode(&mut bad.as_slice(), 4, 2).await.is_err());
        bad.clear();
        // CoRRE: the same with one-byte fields.
        let mut data = vec![0, 0, 0, 1, 0, 0, 255, 0, 255, 0, 0, 0, 1, 1, 2, 1];
        let rect = decode_corre(&mut data.as_slice(), 4, 2).await.unwrap();
        assert_eq!(&rect.rgba[(4 + 2) * 4..(4 + 2) * 4 + 4], &[255, 0, 0, 255]);
        data.clear();
    }
}
