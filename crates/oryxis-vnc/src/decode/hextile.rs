//! Hextile (RFC 6143 7.7.4): 16x16 tiles, each raw or a background with
//! sub-rectangles; the background and foreground carry over from tile to
//! tile within the rectangle.

use tokio::io::{AsyncRead, AsyncReadExt as _};

use super::rect::{Rect, fits, invalid, pixel};

const RAW: u8 = 1;
const BACKGROUND: u8 = 2;
const FOREGROUND: u8 = 4;
const ANY_SUBRECTS: u8 = 8;
const SUBRECTS_COLOURED: u8 = 16;

pub(crate) async fn decode<R: AsyncRead + Unpin>(reader: &mut R, w: u16, h: u16) -> std::io::Result<Rect> {
    let mut rect = Rect::new(w, h);
    let (mut background, mut foreground) = ([0u8; 3], [0u8; 3]);
    for ty in (0..rect.h).step_by(16) {
        for tx in (0..rect.w).step_by(16) {
            let (tw, th) = ((rect.w - tx).min(16), (rect.h - ty).min(16));
            let kind = reader.read_u8().await?;
            if kind & RAW != 0 {
                for y in 0..th {
                    for x in 0..tw {
                        let colour = pixel(reader).await?;
                        rect.set(tx + x, ty + y, colour);
                    }
                }
                continue;
            }
            if kind & BACKGROUND != 0 {
                background = pixel(reader).await?;
            }
            rect.fill(tx, ty, tw, th, background);
            if kind & FOREGROUND != 0 {
                foreground = pixel(reader).await?;
            }
            if kind & ANY_SUBRECTS != 0 {
                let count = reader.read_u8().await?;
                for _ in 0..count {
                    let colour = if kind & SUBRECTS_COLOURED != 0 { pixel(reader).await? } else { foreground };
                    let xy = reader.read_u8().await?;
                    let wh = reader.read_u8().await?;
                    let (sx, sy) = (usize::from(xy >> 4), usize::from(xy & 0x0f));
                    let (sw, sh) = (usize::from(wh >> 4) + 1, usize::from(wh & 0x0f) + 1);
                    if !fits(sx, sy, sw, sh, tw, th) {
                        return Err(invalid("a Hextile sub-rectangle outside its tile"));
                    }
                    rect.fill(tx + sx, ty + sy, sw, sh, colour);
                }
            }
        }
    }
    Ok(rect)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tiles_carry_the_background_and_paint_their_sub_rectangles() {
        // 32x16: two tiles. The first sets a grey background and one
        // white sub-rectangle at (2, 3) of 4x2 in the foreground colour;
        // the second sets nothing, so it is the same grey.
        let mut data = vec![BACKGROUND | FOREGROUND | ANY_SUBRECTS, 9, 9, 9, 0, 255, 255, 255, 0, 1, 0x23, 0x31];
        data.push(0);
        let rect = decode(&mut data.as_slice(), 32, 16).await.unwrap();
        let at = |x: usize, y: usize| &rect.rgba[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
        assert_eq!(at(0, 0), &[9, 9, 9, 255]);
        assert_eq!(at(2, 3), &[255, 255, 255, 255]);
        assert_eq!(at(5, 4), &[255, 255, 255, 255]);
        assert_eq!(at(6, 4), &[9, 9, 9, 255]);
        assert_eq!(at(20, 10), &[9, 9, 9, 255]);
    }
}
