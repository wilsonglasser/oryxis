//! A rectangle being decoded: its own RGBA buffer, written to the surface
//! whole once it is complete, and the pixel readers every encoding shares.

use tokio::io::{AsyncRead, AsyncReadExt as _};

use crate::wire;

pub(crate) struct Rect {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

impl Rect {
    pub(crate) fn new(w: u16, h: u16) -> Self {
        let (w, h) = (usize::from(w), usize::from(h));
        Self { w, h, rgba: vec![0; w * h * 4] }
    }

    /// Paint `w` x `h` at `x`, `y` one colour; the caller has checked it
    /// lies inside.
    pub(crate) fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, rgb: [u8; 3]) {
        let pixel = [rgb[0], rgb[1], rgb[2], 0xff];
        for row in y..y + h {
            let start = (row * self.w + x) * 4;
            for chunk in self.rgba[start..start + w * 4].as_chunks_mut::<4>().0 {
                *chunk = pixel;
            }
        }
    }

    pub(crate) fn set(&mut self, x: usize, y: usize, rgb: [u8; 3]) {
        let at = (y * self.w + x) * 4;
        self.rgba[at..at + 3].copy_from_slice(&rgb);
        self.rgba[at + 3] = 0xff;
    }
}

/// Whether `x`, `y`, `w`, `h` lies whole inside a `width` x `height` area.
pub(crate) fn fits(x: usize, y: usize, w: usize, h: usize, width: usize, height: usize) -> bool {
    x + w <= width && y + h <= height
}

/// A pixel in the format this client asked for: R, G, B, X.
pub(crate) async fn pixel<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<[u8; 3]> {
    let mut p = [0u8; 4];
    reader.read_exact(&mut p).await?;
    Ok([p[0], p[1], p[2]])
}

/// A compressed pixel (ZRLE, TRLE, Tight): the three bytes that carry the
/// colour in this format, R, G, B.
pub(crate) async fn cpixel<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<[u8; 3]> {
    let mut p = [0u8; 3];
    reader.read_exact(&mut p).await?;
    Ok(p)
}

pub(crate) fn invalid(what: impl Into<String>) -> std::io::Error {
    wire::invalid(what)
}
