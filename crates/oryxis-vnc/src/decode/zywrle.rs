//! ZYWRLE's wavelet synthesis (rfbproto 7.7.7), ported from the reference
//! decoder in libvncserver (`src/common/zywrletemplate.c`), which carries
//! this notice:
//!
//! > THE 'ZYWRLE' VNC CODEC SOURCE CODE IS (C) COPYRIGHT 2006 BY Hitachi
//! > Systems & Services, Ltd. (Noriaki Yamazaki, Research & Development
//! > Center).
//! >
//! > Redistribution and use in source and binary forms, with or without
//! > modification, are permitted provided that the following conditions
//! > are met:
//! >
//! > - Redistributions of source code must retain the above copyright
//! >   notice, this list of conditions and the following disclaimer.
//! > - Redistributions in binary form must reproduce the above copyright
//! >   notice, this list of conditions and the following disclaimer in the
//! >   documentation and/or other materials provided with the distribution.
//! > - Neither the name of the Hitachi Systems & Services, Ltd. nor the
//! >   names of its contributors may be used to endorse or promote products
//! >   derived from this software without specific prior written
//! >   permission.
//! >
//! > THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
//! > "AS IS" AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
//! > LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
//! > A PARTICULAR PURPOSE ARE DISCLAIMED. IN NO EVENT SHALL THE FOUNDATION
//! > OR CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL,
//! > SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT
//! > LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE,
//! > DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY
//! > THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT
//! > (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
//! > OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
//!
//! A raw ZYWRLE tile is a tile of coefficients: a piecewise-linear Haar
//! transform (`level` passes, "interleave" layout) of a reversible colour
//! transform, its sub-bands written into the tile's pixels in raster order
//! (each level's Hxy, Hy, Hx, the last level's L too), the pixels past the
//! largest multiple of 2^level in either direction after them, untouched.
//! The bytes are taken by POSITION as the reference does for a 32-bit
//! little-endian format (byte 2 its "R", byte 0 its "B"): the server
//! transformed them the same way, so the colours come back in place.

/// One coefficient: the three colour bytes, signed.
type Coefficient = [i8; 3];

/// Synthesize, in place, the `width` x `height` tile of coefficients in
/// `rgba` (four bytes a pixel) made at `level` (1 to 3).
pub(crate) fn synthesize(rgba: &mut [u8], width: usize, height: usize, level: u8) {
    let mask = !((1usize << level) - 1);
    let (w, h) = (width & mask, height & mask);
    if w == 0 || h == 0 || rgba.len() < width * height * 4 {
        return;
    }
    // The pixels in the order the coefficients were written.
    let mut cursor = 0usize;
    let mut next = || {
        let at = cursor * 4;
        cursor += 1;
        [rgba[at], rgba[at + 1], rgba[at + 2]]
    };
    let mut buf: Vec<Coefficient> = vec![[0; 3]; w * h];
    for l in 0..level {
        let bands: &[usize] = if l + 1 == level { &[3, 2, 1, 0] } else { &[3, 2, 1] };
        for &band in bands {
            for index in band_indices(band, w, h, l) {
                buf[index] = next().map(|b| b as i8);
            }
        }
    }
    let leftovers: Vec<[u8; 3]> = (w * h..width * height).map(|_| next()).collect();
    inverse_wavelet(&mut buf, w, h, level);
    for y in 0..h {
        for x in 0..w {
            let [u, luma, v] = buf[y * w + x].map(i32::from);
            let (luma, u, v) = (luma + 128, u << 1, v << 1);
            let g = luma - ((u + v) >> 2);
            let (b, r) = (u + g, v + g);
            let at = (y * width + x) * 4;
            rgba[at] = b.clamp(0, 255) as u8;
            rgba[at + 1] = g.clamp(0, 255) as u8;
            rgba[at + 2] = r.clamp(0, 255) as u8;
        }
    }
    // The pixels past the aligned area: the right strip, the bottom strip,
    // then the corner.
    let right = (0..h).flat_map(|y| (w..width).map(move |x| (x, y)));
    let bottom = (h..height).flat_map(|y| (0..w).map(move |x| (x, y)));
    let corner = (h..height).flat_map(|y| (w..width).map(move |x| (x, y)));
    for ((x, y), pixel) in right.chain(bottom).chain(corner).zip(leftovers) {
        let at = (y * width + x) * 4;
        rgba[at..at + 3].copy_from_slice(&pixel);
    }
}

/// Where sub-band `band` (bit 0: x high, bit 1: y high) of level `l` lies
/// in the `w` x `h` coefficient buffer, in the order it was written.
fn band_indices(band: usize, w: usize, h: usize, l: u8) -> Vec<usize> {
    let step = 2usize << l;
    let mut start = 0;
    if band & 1 != 0 {
        start += step >> 1;
    }
    if band & 2 != 0 {
        start += (step >> 1) * w;
    }
    let mut out = Vec::with_capacity((w / step) * (h / step));
    let mut row = start;
    while row < start + h * w && row < w * h {
        let line_end = row - row % w + w;
        let mut at = row;
        while at < line_end {
            out.push(at);
            at += step;
        }
        row += step * w;
    }
    out
}

/// The piecewise-linear Haar step (PLHarr), its own inverse.
fn harr(x0: &mut i8, x1: &mut i8) {
    let (mut a, mut b) = (i32::from(*x0), i32::from(*x1));
    let (original_a, original_b) = (a, b);
    if (a ^ b) & 0x80 != 0 {
        // Signs differ.
        b += a;
        if (b ^ original_b) & 0x80 == 0 {
            a -= b;
        }
    } else {
        a -= b;
        if (a ^ original_a) & 0x80 == 0 {
            b += a;
        }
    }
    *x0 = b as i8;
    *x1 = a as i8;
}

/// One level of the transform along a line of `size` coefficients from
/// `start`, `skip` apart.
fn wavelet_level(buf: &mut [Coefficient], start: usize, size: usize, l: u8, skip: usize) {
    let step = (2usize << l) * skip;
    let offset = (1usize << l) * skip;
    for pair in 0..size >> (l + 1) {
        let first = start + pair * step;
        let second = first + offset;
        if second >= buf.len() {
            return;
        }
        let (head, tail) = buf.split_at_mut(second);
        for c in 0..3 {
            harr(&mut head[first][c], &mut tail[0][c]);
        }
    }
}

fn inverse_wavelet(buf: &mut [Coefficient], w: usize, h: usize, level: u8) {
    for l in (0..level).rev() {
        for column in (0..w).step_by(1 << l) {
            wavelet_level(buf, column, h, l, w);
        }
        for row in (0..h * w).step_by(w << l) {
            wavelet_level(buf, row, w, l, 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Over the range the encoder keeps coefficients in (-127 to 127: it
    /// moves -128 away, the reference says why).
    #[test]
    fn the_haar_step_undoes_itself() {
        for a in -127..=i8::MAX {
            for b in -127..=i8::MAX {
                let (mut x, mut y) = (a, b);
                harr(&mut x, &mut y);
                harr(&mut x, &mut y);
                assert_eq!((x, y), (a, b));
            }
        }
    }

    #[test]
    fn a_tile_smaller_than_the_level_is_its_own_pixels() {
        let mut tile = vec![9, 8, 7, 255, 6, 5, 4, 255, 3, 2, 1, 255];
        let before = tile.clone();
        // 3 x 1 at level 1: no row pairs.
        synthesize(&mut tile, 3, 1, 1);
        assert_eq!(tile, before);
    }

    #[test]
    fn the_bands_cover_the_buffer_once() {
        for level in 1..=3u8 {
            let (w, h) = (16, 8);
            let mut seen = vec![0; w * h];
            for l in 0..level {
                let bands: &[usize] = if l + 1 == level { &[3, 2, 1, 0] } else { &[3, 2, 1] };
                for &band in bands {
                    for i in band_indices(band, w, h, l) {
                        seen[i] += 1;
                    }
                }
            }
            // Every coefficient of the levels' grids once: the L band of a
            // level is the next level's grid.
            assert_eq!(seen.iter().filter(|&&n| n > 1).count(), 0, "level {level}");
            assert_eq!(seen.iter().filter(|&&n| n == 1).count(), w * h, "level {level}");
        }
    }
}
