// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.
//
//! macOS Screen Sharing's MVS encoding (1011), decoded.
//!
//! A Rust port of Remora's C decoder (`Vendor/apple-mvs/mvs.c`, MPL-2.0),
//! itself a port of noVNC-ARD's (https://github.com/peetinc/noVNC-ARD,
//! commit d699293635083c9e0c30c8f9480993865653772a, `ard/decoders/mvs*.js`,
//! MPL-2.0), which follows Screen Sharing's own decoder where the two
//! differ. The inverse DCT is derived from `jpeg_idct_islow`
//! (`jidctint.c`) of the Independent JPEG Group's software: this software
//! is based in part on the work of the Independent JPEG Group.
//!
//! Every arithmetic step keeps the C's: 32-bit wrapping in the transform,
//! 16- and 8-bit truncations where the JavaScript's typed arrays truncate,
//! floor divisions. The port is checked against the C decoder itself on a
//! corpus of its own test streams (`mvs_corpus.zz` beside this file): the same
//! result and the same pixels after every decode.
//!
//! Pixels are RGBA bytes (alpha 255), rows `width * 4` bytes apart.

/// Why a rectangle did not decode (the C's `mvs_error`, same numbers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MvsError {
    Argument = 1,
    Size = 3,
    Rect = 4,
    Empty = 5,
    UpdateType = 6,
    QuantLength = 7,
    Short = 8,
    BodyOffset = 9,
    Overrun = 10,
    Rice = 11,
    ZeroRun = 12,
    /// A partial update or copy reads pixels nothing initialized.
    Baseline = 13,
    HeaderMarker = 14,
    BodyMarker = 15,
}

pub(crate) const MAX_DIMENSION: u32 = 16384;
const CACHE_SLOTS: u32 = 65000;
const CACHE_ENTRY_BYTES: usize = 99;

const DEFAULT_LUMA_QUANT: [u8; 64] = [
    16, 11, 11, 14, 24, 22, 24, 33, 11, 12, 11, 11, 26, 18, 19, 23, 13, 13, 14, 24, 20, 21, 22, 28, 13, 17, 14, 21, 23, 25,
    34, 34, 17, 22, 18, 25, 31, 32, 34, 44, 24, 20, 17, 27, 35, 40, 44, 54, 30, 35, 28, 30, 34, 44, 54, 64, 35, 30, 33, 38,
    45, 55, 65, 75,
];

const DEFAULT_CHROMA_QUANT: [u8; 64] = [
    19, 19, 24, 47, 76, 99, 99, 99, 19, 21, 26, 66, 99, 99, 99, 99, 24, 26, 56, 99, 99, 99, 99, 99, 47, 66, 99, 99, 99, 99,
    99, 99, 76, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99, 99,
    99, 99, 99, 99,
];

/// K.5, AC luminance.
const AC_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 125];
const AC_VALUES: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32,
    0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16,
    0x17, 0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45,
    0x46, 0x47, 0x48, 0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69,
    0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x92, 0x93, 0x94,
    0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6,
    0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8,
    0xD9, 0xDA, 0xE1, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8,
    0xF9, 0xFA,
];

/// Coefficient buffer: Y 0..64, Cb 64..128, Cr 128..192, zigzag order.
const CB: usize = 64;
const CR: usize = 128;
const ENTRY_Y: usize = 64;
const ENTRY_CR: usize = 15;
const ENTRY_CB: usize = 20;

/// Coded (zigzag) position of each natural position.
const NATURAL: [usize; 64] = [
    0, 1, 5, 6, 14, 15, 27, 28, 2, 4, 7, 13, 16, 26, 29, 42, 3, 8, 12, 17, 25, 30, 41, 43, 9, 11, 18, 24, 31, 40, 44, 53,
    10, 19, 23, 32, 39, 45, 52, 54, 20, 22, 33, 38, 46, 51, 55, 60, 21, 34, 37, 47, 50, 56, 59, 61, 35, 36, 48, 49, 57, 58,
    62, 63,
];

fn wrap16(v: i64) -> i16 {
    v as i16
}

fn wrap8(v: i64) -> i8 {
    v as i8
}

fn wrap32(v: i64) -> i32 {
    v as i32
}

fn clamp255(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

/// libjpeg's colour conversion for 0..255 samples, its floor division
/// kept.
fn floor_shift16(v: i32) -> i32 {
    ((v.wrapping_add(1 << 24) as u32) >> 16) as i32 - 256
}

fn red(y: i32, cr: i32) -> u8 {
    clamp255(y + floor_shift16(91881 * (cr - 128) + 32768))
}

fn green(y: i32, cb: i32, cr: i32) -> u8 {
    clamp255(y + floor_shift16(-22554 * (cb - 128) - 46802 * (cr - 128) + 32768))
}

fn blue(y: i32, cb: i32) -> u8 {
    clamp255(y + floor_shift16(116130 * (cb - 128) + 32768))
}

/// Dropping the first `n < 64` bits of a window.
fn drop_bits(window: u64, n: u32) -> u64 {
    (window & (u64::MAX >> n)) << n
}

/// A bitstream: bits past its end read as zeros, and consuming one sets
/// the (sticky) error.
struct Bits<'a> {
    data: &'a [u8],
    position: usize,
}

impl Bits<'_> {
    fn peek(&self) -> u64 {
        let byte = self.position >> 3;
        let mut word = [0u8; 8];
        let left = self.data.len().saturating_sub(byte).min(8);
        word[..left].copy_from_slice(&self.data[byte..byte + left]);
        drop_bits(u64::from_be_bytes(word), (self.position & 7) as u32)
    }

    fn skip(&mut self, n: usize, error: &mut Option<MvsError>) {
        self.position += n;
        if self.position > self.data.len() * 8 {
            self.position = self.data.len() * 8;
            fail(error, MvsError::Overrun);
        }
    }

    /// 1 to 32 bits.
    fn read(&mut self, n: u32, error: &mut Option<MvsError>) -> u32 {
        let w = self.peek();
        self.skip(n as usize, error);
        (w >> (64 - n)) as u32
    }

    fn bit(&mut self, error: &mut Option<MvsError>) -> u32 {
        self.read(1, error)
    }
}

fn fail(error: &mut Option<MvsError>, e: MvsError) {
    if error.is_none() {
        *error = Some(e);
    }
}

/// The longest unary prefix Screen Sharing reads: a DC code's, an AC code's
/// at positions 1 to 5, an AC code's later.
const DC_ONES: u32 = 38;
const NEAR_DC_ONES: u32 = 32;
const AC_ONES: u32 = 18;

/// A unary prefix of at most `most` ones and its closing zero; the window
/// after them. A longer prefix: `most + 1`, two bits past `most` consumed.
fn leading_ones(b: &mut Bits, most: u32, rest: &mut u64, error: &mut Option<MvsError>) -> u32 {
    let w = b.peek();
    let ones = if !w != 0 { (!w).leading_zeros() } else { 64 };
    if ones > most {
        b.skip((most + 2) as usize, error);
        *rest = 0;
        return most + 1;
    }
    b.skip((ones + 1) as usize, error);
    *rest = drop_bits(w, ones + 1);
    ones
}

/// The low bits of a magnitude from the window after its prefix, then a
/// sign unless the magnitude is zero.
fn magnitude(b: &mut Bits, w: u64, bits: u32, base: u32, error: &mut Option<MvsError>) -> i32 {
    let mag = base.wrapping_add((w >> (64 - bits)) as u32) as i32;
    b.skip((bits + u32::from(mag != 0)) as usize, error);
    if drop_bits(w, bits) >> 63 != 0 { -mag } else { mag }
}

/// `None` after a prefix longer than `DC_ONES`.
fn dc_rice(b: &mut Bits, error: &mut Option<MvsError>) -> Option<i32> {
    let mut w = 0;
    let n = leading_ones(b, DC_ONES, &mut w, error);
    if n > DC_ONES {
        return None;
    }
    let bits = if n < 3 { if n > 0 { n } else { 1 } } else { 3 };
    let base = if n < 3 { n * 2 } else { n * 8 - 16 };
    Some(magnitude(b, w, bits, base, error))
}

fn full_dc_rice(b: &mut Bits, error: &mut Option<MvsError>) -> i32 {
    match dc_rice(b, error) {
        Some(v) => v,
        None => {
            fail(error, MvsError::Rice);
            0
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct ShortCode {
    value: i8,
    length: u8,
}

/// `[below threshold][threshold under 15][baseline not zero][next byte]`.
type LumaCodes = [[[[ShortCode; 256]; 2]; 2]; 2];

fn build_luma_codes() -> Box<LumaCodes> {
    let mut codes = Box::new([[[[ShortCode::default(); 256]; 2]; 2]; 2]);
    for (fine, by_fine) in codes.iter_mut().enumerate() {
        for (coarse, by_coarse) in by_fine.iter_mut().enumerate() {
            let growth_bits = if fine == 1 { if coarse == 1 { 3 } else { 1 } } else if coarse == 1 { 4 } else { 3 };
            let [from_zero, from_baseline] = by_coarse;
            for byte in 0..256usize {
                let data = [byte as u8];
                let mut error = None;
                let mut b = Bits { data: &data, position: 0 };
                let whole = if fine == 1 && coarse == 0 {
                    if b.bit(&mut error) != 0 {
                        if b.bit(&mut error) != 0 { -1 } else { 1 }
                    } else {
                        0
                    }
                } else {
                    dc_rice(&mut b, &mut error).unwrap_or(0)
                };
                from_zero[byte] =
                    if error.is_some() { ShortCode::default() } else { ShortCode { value: whole as i8, length: b.position as u8 } };
                from_baseline[byte] = ShortCode { value: (byte >> (8 - growth_bits)) as i8, length: growth_bits as u8 };
            }
        }
    }
    codes
}

fn quant_step(pos: u32, threshold: u32) -> i32 {
    if pos <= 5 {
        if threshold > 14 {
            return 2;
        }
        return if pos < threshold { 8 } else { 16 };
    }
    if threshold > 14 && pos < threshold {
        return 2;
    }
    if threshold > 14 {
        return 8;
    }
    if pos < threshold { 8 } else { 16 }
}

struct AcResult {
    value: i32,
    skip: u32,
    abandoned: bool,
}

fn ac_coefficient(b: &mut Bits, pos: u32, threshold: u32, error: &mut Option<MvsError>) -> AcResult {
    let mut r = AcResult { value: 0, skip: 0, abandoned: false };
    if b.bit(error) != 0 {
        let near_dc = pos <= 5;
        let mut w = 0;
        let n = leading_ones(b, if near_dc { NEAR_DC_ONES } else { AC_ONES }, &mut w, error);
        let mut raw = 0;
        if near_dc && n > NEAR_DC_ONES {
            fail(error, MvsError::Rice);
        } else if near_dc {
            raw = magnitude(b, w, if n <= 3 { 2 } else { 3 }, if n <= 3 { n * 4 + 2 } else { n * 8 - 14 }, error);
        } else if n > AC_ONES {
            r.abandoned = true;
        } else {
            raw = magnitude(b, w, if n < 2 { n + 1 } else { 3 }, if n < 2 { n * 2 + 2 } else { n * 8 - 8 }, error);
        }
        r.value = raw.wrapping_mul(quant_step(pos, threshold));
        return r;
    }
    match b.read(2, error) {
        0 => {}
        1 => {
            if b.bit(error) == 0 {
                r.skip = 64; // end of block
            } else {
                r.skip = b.read(2, error) + 3;
                if r.skip >= 6 {
                    loop {
                        let chunk = b.read(3, error);
                        r.skip += chunk;
                        if !(chunk == 7 && pos + r.skip < 64) {
                            break;
                        }
                    }
                    if pos + r.skip >= 64 {
                        fail(error, MvsError::ZeroRun);
                    }
                }
            }
        }
        2 => r.value = quant_step(pos, threshold),
        _ => r.value = -quant_step(pos, threshold),
    }
    r
}

struct Huffman {
    max_code: [i32; 17],
    min_code: [i32; 17],
    val_ptr: [i32; 17],
}

fn build_huffman() -> Huffman {
    let mut t = Huffman { max_code: [0; 17], min_code: [0; 17], val_ptr: [0; 17] };
    let (mut code, mut index) = (0i32, 0i32);
    for len in 1..=16 {
        let count = i32::from(AC_BITS[len - 1]);
        t.max_code[len] = -1;
        if count == 0 {
            code <<= 1;
            continue;
        }
        t.min_code[len] = code;
        t.val_ptr[len] = index;
        index += count;
        t.max_code[len] = code + count - 1;
        code = (code + count) << 1;
    }
    t
}

fn huffman_symbol(b: &mut Bits, t: &Huffman, error: &mut Option<MvsError>) -> u8 {
    let w = b.peek();
    for len in 1..=16usize {
        let code = (w >> (64 - len)) as i32;
        if t.max_code[len] < 0 || code > t.max_code[len] {
            continue;
        }
        b.skip(len, error);
        return AC_VALUES[(t.val_ptr[len] + (code - t.min_code[len])) as usize];
    }
    // Sixteen ones are no code: Screen Sharing reads one more bit and ends
    // the block.
    b.skip(17, error);
    0
}

fn huffman_ac(b: &mut Bits, t: &Huffman, coeffs: &mut [i16; 192], offset: usize, limit: u32, error: &mut Option<MvsError>) {
    let mut k = 0u32;
    while k < limit && error.is_none() {
        let symbol = huffman_symbol(b, t, error);
        let (run, value_bits) = (u32::from(symbol >> 4), u32::from(symbol & 0x0f));
        if value_bits == 0 {
            if run != 15 {
                break;
            }
            k += 16;
            continue;
        }
        k += run;
        let raw = b.read(value_bits, error) as i32;
        let value = if raw < (1 << (value_bits - 1)) { raw - (1 << value_bits) + 1 } else { raw };
        coeffs[offset + (k + 1).min(63) as usize] = wrap16(i64::from(value));
        k += 1;
    }
}

// ---- Inverse DCT (libjpeg's jpeg_idct_islow, 32-bit wrapping) ----

const CONST_BITS: u32 = 13;
const PASS1_BITS: u32 = 2;
const FIX_0_298631336: u32 = 2446;
const FIX_0_390180644: u32 = 3196;
const FIX_0_541196100: u32 = 4433;
const FIX_0_765366865: u32 = 6270;
const FIX_0_899976223: u32 = 7373;
const FIX_1_175875602: u32 = 9633;
const FIX_1_501321110: u32 = 12299;
const FIX_1_847759065: u32 = 15137;
const FIX_1_961570560: u32 = 16069;
const FIX_2_053119869: u32 = 16819;
const FIX_2_562915447: u32 = 20995;
const FIX_3_072711026: u32 = 25172;

/// libjpeg's range limit of a value's low ten bits.
fn range_limit(m: u32) -> u8 {
    let t = (m + 128) & 0x3ff;
    if t < 256 { t as u8 } else if t < 640 { 255 } else { 0 }
}

/// The transform of a block with no AC coefficient.
pub(crate) fn idct_flat(dc: i32) -> u8 {
    let v = (i64::from(dc) * (1 << PASS1_BITS) + (1 << (PASS1_BITS + 2))) >> (PASS1_BITS + 3);
    range_limit((v as u32) & 0x3ff)
}

/// One dimension before its descale: `x[k]` is frequency k.
fn idct_1d(x: [u32; 8]) -> [u32; 8] {
    let (z2, z3) = (x[2], x[6]);
    let z1 = z2.wrapping_add(z3).wrapping_mul(FIX_0_541196100);
    let tmp2 = z1.wrapping_sub(z3.wrapping_mul(FIX_1_847759065));
    let tmp3 = z1.wrapping_add(z2.wrapping_mul(FIX_0_765366865));
    let tmp0 = x[0].wrapping_add(x[4]).wrapping_mul(1 << CONST_BITS);
    let tmp1 = x[0].wrapping_sub(x[4]).wrapping_mul(1 << CONST_BITS);
    let (tmp10, tmp13) = (tmp0.wrapping_add(tmp3), tmp0.wrapping_sub(tmp3));
    let (tmp11, tmp12) = (tmp1.wrapping_add(tmp2), tmp1.wrapping_sub(tmp2));
    let (mut t0, mut t1, mut t2, mut t3) = (x[7], x[5], x[3], x[1]);
    let mut z1 = t0.wrapping_add(t3);
    let mut z2 = t1.wrapping_add(t2);
    let mut z3 = t0.wrapping_add(t2);
    let mut z4 = t1.wrapping_add(t3);
    let z5 = z3.wrapping_add(z4).wrapping_mul(FIX_1_175875602);
    t0 = t0.wrapping_mul(FIX_0_298631336);
    t1 = t1.wrapping_mul(FIX_2_053119869);
    t2 = t2.wrapping_mul(FIX_3_072711026);
    t3 = t3.wrapping_mul(FIX_1_501321110);
    z1 = z1.wrapping_mul(FIX_0_899976223);
    z2 = z2.wrapping_mul(FIX_2_562915447);
    z3 = z5.wrapping_sub(z3.wrapping_mul(FIX_1_961570560));
    z4 = z5.wrapping_sub(z4.wrapping_mul(FIX_0_390180644));
    t0 = t0.wrapping_add(z3.wrapping_sub(z1));
    t1 = t1.wrapping_add(z4.wrapping_sub(z2));
    t2 = t2.wrapping_add(z3.wrapping_sub(z2));
    t3 = t3.wrapping_add(z4.wrapping_sub(z1));
    [
        tmp10.wrapping_add(t3),
        tmp11.wrapping_add(t2),
        tmp12.wrapping_add(t1),
        tmp13.wrapping_add(t0),
        tmp13.wrapping_sub(t0),
        tmp12.wrapping_sub(t1),
        tmp11.wrapping_sub(t2),
        tmp10.wrapping_sub(t3),
    ]
}

/// Rounded floor division of the signed value a lane holds.
fn descale(v: u32, shift: u32) -> u32 {
    ((v.wrapping_add(1 << (shift - 1)) as i32) >> shift) as u32
}

/// The transform of 64 natural-order coefficients under their
/// quantization table.
pub(crate) fn idct8x8(coefficients: &[i16; 64], quant: &[u8; 64]) -> [u8; 64] {
    // Down each column.
    let mut workspace = [[0u32; 8]; 8]; // [row][column]
    for column in 0..8 {
        let mut x = [0u32; 8];
        let mut ac = false;
        for k in 0..8 {
            let c = coefficients[k * 8 + column];
            x[k] = (i32::from(c) * i32::from(quant[k * 8 + column])) as u32;
            ac |= k > 0 && c != 0;
        }
        let y = idct_1d(x);
        for k in 0..8 {
            // libjpeg scales a column with no AC coefficient directly.
            workspace[k][column] =
                if ac { descale(y[k], CONST_BITS - PASS1_BITS) } else { x[0].wrapping_mul(1 << PASS1_BITS) };
        }
    }
    // Along each row.
    let mut out = [0u8; 64];
    for (row, values) in workspace.iter().enumerate() {
        let y = idct_1d(*values);
        for (column, v) in y.iter().enumerate() {
            out[row * 8 + column] = range_limit(descale(*v, CONST_BITS + PASS1_BITS + 3) & 0x3ff);
        }
    }
    out
}

/// Per screen tile: the baseline partial updates are coded against.
#[derive(Debug, Clone, Copy)]
struct TileDesc {
    y: [i8; 64],
    /// One bit per pixel.
    initialized: u64,
    frame_seq: u32,
    ref_index: i32,
    match_x: i32,
    match_y: i32,
    threshold: u8,
    cb_valid: u8,
    cr_valid: u8,
    cb_dc: i8,
    cr_dc: i8,
}

impl Default for TileDesc {
    fn default() -> Self {
        Self {
            y: [0; 64],
            initialized: 0,
            frame_seq: 0,
            ref_index: -1,
            match_x: 0,
            match_y: 0,
            threshold: 0,
            cb_valid: 0,
            cr_valid: 0,
            cb_dc: 0,
            cr_dc: 0,
        }
    }
}

/// A framebuffer the decoder draws into: RGBA rows.
pub(crate) struct Picture<'a> {
    pub pixels: &'a mut [u8],
    pub width: u32,
    pub height: u32,
}

/// The decoder of one connection.
pub(crate) struct Mvs {
    luma_quant: [u8; 64],
    chroma_quant: [u8; 64],
    coeffs: [i16; 192],
    dpcm: [i16; 192],
    solid: [u8; 3],
    two_a: [u8; 3],
    two_b: [u8; 3],
    tile: [[u8; 4]; 64],
    cache: Vec<i8>,
    cache_write: u32,
    cache_last: u32,
    cache_count: u32,
    desc: Vec<TileDesc>,
    covered: bool,
    fb_width: u32,
    fb_height: u32,
    tiles_x: u32,
    frame_seq: u32,
    huffman: Huffman,
    luma_codes: Box<LumaCodes>,
    error: Option<MvsError>,
}

impl Mvs {
    pub(crate) fn new() -> Self {
        Self {
            luma_quant: DEFAULT_LUMA_QUANT,
            chroma_quant: DEFAULT_CHROMA_QUANT,
            coeffs: [0; 192],
            dpcm: [0; 192],
            solid: [0; 3],
            two_a: [0; 3],
            two_b: [0; 3],
            tile: [[0; 4]; 64],
            cache: vec![0; (CACHE_SLOTS as usize + 1) * CACHE_ENTRY_BYTES],
            cache_write: 0,
            cache_last: 0,
            cache_count: 0,
            desc: Vec::new(),
            covered: false,
            fb_width: 0,
            fb_height: 0,
            tiles_x: 0,
            frame_seq: 0,
            huffman: build_huffman(),
            luma_codes: build_luma_codes(),
            error: None,
        }
    }

    /// Keep the cache and quantizers; drop the picture's baselines (a
    /// display change).
    pub(crate) fn reset_picture(&mut self) {
        self.desc = Vec::new();
        self.covered = false;
        self.fb_width = 0;
        self.fb_height = 0;
        self.tiles_x = 0;
    }

    fn ensure_screen(&mut self, width: u32, height: u32) -> Result<(), MvsError> {
        if width == self.fb_width && height == self.fb_height && !self.desc.is_empty() {
            return Ok(());
        }
        if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(MvsError::Size);
        }
        let tiles = (width.div_ceil(8) as usize) * (height.div_ceil(8) as usize);
        self.desc = vec![TileDesc::default(); tiles];
        self.covered = false;
        self.fb_width = width;
        self.fb_height = height;
        self.tiles_x = width.div_ceil(8);
        Ok(())
    }

    /// Mark (or check) every pixel of a region as initialized.
    fn coverage(&mut self, x: u32, y: u32, w: u32, h: u32, mark: bool) -> bool {
        if self.desc.is_empty()
            || w == 0
            || h == 0
            || u64::from(x) + u64::from(w) > u64::from(self.fb_width)
            || u64::from(y) + u64::from(h) > u64::from(self.fb_height)
        {
            return false;
        }
        for ty in y / 8..=(y + h - 1) / 8 {
            for tx in x / 8..=(x + w - 1) / 8 {
                let left = x.saturating_sub(tx * 8);
                let right = if x + w < tx * 8 + 8 { x + w - tx * 8 } else { 8 };
                let top = y.saturating_sub(ty * 8);
                let bottom = if y + h < ty * 8 + 8 { y + h - ty * 8 } else { 8 };
                let row = ((1u64 << (right - left)) - 1) << left;
                let mask = row.wrapping_mul(0x0101_0101_0101_0101) & ((u64::MAX >> (64 - 8 * (bottom - top))) << (8 * top));
                let t = &mut self.desc[(ty * self.tiles_x + tx) as usize];
                if mark {
                    t.initialized |= mask;
                } else if t.initialized & mask != mask {
                    return false;
                }
            }
        }
        true
    }

    /// Whether every pixel of a region has been drawn.
    pub(crate) fn region_initialized(&mut self, x: u32, y: u32, w: u32, h: u32) -> bool {
        if self.covered {
            return !self.desc.is_empty()
                && u64::from(x) + u64::from(w) <= u64::from(self.fb_width)
                && u64::from(y) + u64::from(h) <= u64::from(self.fb_height)
                && w != 0
                && h != 0;
        }
        let covered = self.coverage(x, y, w, h, false);
        if covered && x == 0 && y == 0 && w == self.fb_width && h == self.fb_height {
            self.covered = true;
        }
        covered
    }

    /// A Raw rectangle drew these pixels.
    pub(crate) fn mark_raw(&mut self, width: u32, height: u32, x: u32, y: u32, w: u32, h: u32) -> Result<(), MvsError> {
        self.ensure_screen(width, height)?;
        if self.coverage(x, y, w, h, true) { Ok(()) } else { Err(MvsError::Rect) }
    }

    fn put_tile(&mut self, picture: &mut Picture, tx: u32, ty: u32, tw: u32, th: u32, written: &mut dyn FnMut(u32, u32, u32, u32)) {
        let stride = picture.width as usize * 4;
        for row in 0..th as usize {
            let at = (ty as usize + row) * stride + tx as usize * 4;
            for col in 0..tw as usize {
                picture.pixels[at + col * 4..at + col * 4 + 4].copy_from_slice(&self.tile[row * 8 + col]);
            }
        }
        self.coverage(tx, ty, tw, th, true);
        written(tx, ty, tw, th);
    }

    #[allow(clippy::too_many_arguments)]
    fn copy_tile(
        &mut self,
        picture: &mut Picture,
        sx: i64,
        sy: i64,
        dx: u32,
        dy: u32,
        tw: u32,
        th: u32,
        written: &mut dyn FnMut(u32, u32, u32, u32),
    ) {
        let above = if sy < 0 { (-sy) as u32 } else { 0 };
        if sx < 0 || sx >= i64::from(self.fb_width) || sy >= i64::from(self.fb_height) || above >= th {
            return;
        }
        let (x, y) = (sx as u32, (sy + i64::from(above)) as u32);
        let dy = dy + above;
        let th = th - above;
        let cols = tw.min(self.fb_width - x);
        let rows = th.min(self.fb_height - y);
        if !self.coverage(x, y, cols, rows, false) {
            fail(&mut self.error, MvsError::Baseline);
            return;
        }
        let stride = picture.width as usize * 4;
        for row in 0..rows as usize {
            let from = (y as usize + row) * stride + x as usize * 4;
            let to = (dy as usize + row) * stride + dx as usize * 4;
            picture.pixels.copy_within(from..from + cols as usize * 4, to);
        }
        self.coverage(dx, dy, cols, rows, true);
        written(dx, dy, cols, rows);
    }

    /// One plane: its pixels, or `Some(flat value)` when it has no AC.
    fn transform_plane(&self, plane: usize, chroma: bool) -> Result<u8, [u8; 64]> {
        let c = &self.coeffs[plane..plane + 64];
        let quant = if chroma { &self.chroma_quant } else { &self.luma_quant };
        if c[1..].iter().all(|v| *v == 0) {
            return Ok(idct_flat(i32::from(c[0]) * i32::from(quant[0])));
        }
        let mut natural = [0i16; 64];
        for (i, n) in natural.iter_mut().enumerate() {
            *n = c[NATURAL[i]];
        }
        Err(idct8x8(&natural, quant))
    }

    fn dequant_and_render(&mut self) {
        let ys = match self.transform_plane(0, false) {
            Ok(flat) => [flat; 64],
            Err(pixels) => pixels,
        };
        let cbs = match self.transform_plane(CB, true) {
            Ok(flat) => [flat; 64],
            Err(pixels) => pixels,
        };
        let crs = match self.transform_plane(CR, true) {
            Ok(flat) => [flat; 64],
            Err(pixels) => pixels,
        };
        for i in 0..64 {
            let (y, cb, cr) = (i32::from(ys[i]), i32::from(cbs[i]), i32::from(crs[i]));
            self.tile[i] = [red(y, cr), green(y, cb, cr), blue(y, cb), 0xff];
        }
    }

    fn fill_tile(&mut self, rgb: [u8; 3]) {
        self.tile = [[rgb[0], rgb[1], rgb[2], 0xff]; 64];
    }

    /// Render a slot, or `false` for one Screen Sharing does not draw.
    fn load_cache(&mut self, idx: u32) -> bool {
        if idx == 0 || idx > CACHE_SLOTS || idx > self.cache_count {
            return false;
        }
        let at = idx as usize * CACHE_ENTRY_BYTES;
        self.coeffs = [0; 192];
        for i in 0..ENTRY_Y {
            self.coeffs[i] = i16::from(self.cache[at + i]);
        }
        for i in 0..ENTRY_CR {
            self.coeffs[CR + i] = i16::from(self.cache[at + ENTRY_Y + i]);
        }
        for i in 0..ENTRY_CB {
            self.coeffs[CB + i] = i16::from(self.cache[at + ENTRY_Y + ENTRY_CR + i]);
        }
        self.dequant_and_render();
        self.cache_last = idx;
        true
    }

    fn read_ycbcr20(b: &mut Bits, error: &mut Option<MvsError>) -> [u8; 3] {
        let y = b.read(8, error) as i32;
        let cb = (b.read(6, error) << 2) as i32;
        let cr = (b.read(6, error) << 2) as i32;
        [red(y, cr), green(y, cb, cr), blue(y, cb)]
    }

    fn two_color_bitmap(&mut self, b: &mut Bits, a: [u8; 3], c: [u8; 3]) {
        let (pa, pc) = ([a[0], a[1], a[2], 0xff], [c[0], c[1], c[2], 0xff]);
        let selector = b.read(8, &mut self.error);
        for row in 0..8 {
            let bits = if (selector >> (7 - row)) & 1 != 0 { 0xff } else { b.read(8, &mut self.error) };
            for col in 0..8 {
                self.tile[row * 8 + col] = if (bits >> (7 - col)) & 1 != 0 { pa } else { pc };
            }
        }
    }

    fn solid_or_two_color(&mut self, b: &mut Bits) {
        let two = b.bit(&mut self.error);
        let reuse = b.bit(&mut self.error);
        if two == 0 {
            if reuse == 0 {
                self.solid = Self::read_ycbcr20(b, &mut self.error);
            }
            self.fill_tile(self.solid);
        } else {
            if reuse == 0 {
                self.two_a = Self::read_ycbcr20(b, &mut self.error);
                self.two_b = Self::read_ycbcr20(b, &mut self.error);
            }
            let (a, c) = (self.two_a, self.two_b);
            self.two_color_bitmap(b, a, c);
        }
    }

    fn full_dct(&mut self, b: &mut Bits, t1: u32, t2: u32, screen: usize, prev: Option<usize>) {
        let state = self.dpcm;
        self.coeffs = [0; 192];
        if b.bit(&mut self.error) != 0 {
            // A repeat with no DCT tile before it in the update is a tile of
            // zeros, its descriptor kept.
            if let Some(prev) = prev {
                let initialized = self.desc[screen].initialized;
                self.coeffs[..64].copy_from_slice(&state[..64]);
                self.coeffs[CB] = state[CB];
                self.coeffs[CR] = state[CR];
                self.desc[screen] = self.desc[prev];
                self.desc[screen].initialized = initialized;
            }
        } else {
            let dc_mode = b.bit(&mut self.error);
            let threshold = if b.bit(&mut self.error) != 0 { t2 } else { t1 };
            if dc_mode == 0 {
                let cb_rice = full_dc_rice(b, &mut self.error);
                self.coeffs[CB] = wrap16((i64::from(state[CB]) / 2 - i64::from(cb_rice)) * 2);
                let cr_rice = full_dc_rice(b, &mut self.error);
                self.coeffs[CR] = wrap16((i64::from(state[CR]) / 2 - i64::from(cr_rice)) * 2);
            } else {
                self.coeffs[CB] = state[CB];
                self.coeffs[CR] = state[CR];
            }
            self.coeffs[0] = wrap16(i64::from(state[0]) - i64::from(full_dc_rice(b, &mut self.error)));
            let mut abandoned = false;
            let mut pos = 1u32;
            while pos < 64 && !abandoned && self.error.is_none() {
                let r = ac_coefficient(b, pos, threshold, &mut self.error);
                abandoned = r.abandoned;
                if r.skip > 0 {
                    pos += r.skip;
                } else {
                    self.coeffs[pos as usize] = wrap16(i64::from(r.value));
                    pos += 1;
                }
            }
            // An abandoned block is drawn from what was read; its
            // descriptor stays.
            if !abandoned {
                let t = &mut self.desc[screen];
                t.threshold = threshold as u8;
                for i in 0..64 {
                    t.y[i] = wrap8(i64::from(self.coeffs[i]));
                }
                t.cb_valid = 1;
                t.cb_dc = wrap8(i64::from(self.coeffs[CB]));
                t.cr_valid = 1;
                t.cr_dc = wrap8(i64::from(self.coeffs[CR]));
            }
        }
        self.dpcm = self.coeffs;
        self.dequant_and_render();
    }

    #[allow(clippy::too_many_arguments)]
    fn full_update(
        &mut self,
        picture: &mut Picture,
        (x, y, w, h): (u32, u32, u32, u32),
        data: &[u8],
        written: &mut dyn FnMut(u32, u32, u32, u32),
    ) {
        if data.len() < 6 {
            fail(&mut self.error, MvsError::Short);
            return;
        }
        let (t1, t2) = (u32::from(data[1]), u32::from(data[2]));
        let tiles_x = w.div_ceil(8);
        let total = tiles_x as usize * h.div_ceil(8) as usize;
        let body_offset = (usize::from(data[3]) << 16) | (usize::from(data[4]) << 8) | usize::from(data[5]);
        if body_offset > data.len() {
            fail(&mut self.error, MvsError::BodyOffset);
            return;
        }
        let mut header = Bits { data: &data[6..], position: 0 };
        let mut body = Bits { data: &data[body_offset..], position: 0 };
        header.bit(&mut self.error);
        self.frame_seq = self.frame_seq.wrapping_add(1);
        self.dpcm = [0; 192];
        self.solid = [0; 3];
        self.two_a = [255; 3];
        self.two_b = [181, 213, 254];

        let mut prev_dct: Option<usize> = None;
        let (mut prev_x, mut prev_y) = (x, y);
        let mut index = 0usize;
        while index < total && self.error.is_none() {
            let kind = header.read(3, &mut self.error);
            let mut count: u64 = 1;
            if header.bit(&mut self.error) != 0 {
                let v4 = header.read(4, &mut self.error);
                if v4 < 15 {
                    count = u64::from(v4) + 2;
                } else {
                    let b1 = header.read(8, &mut self.error);
                    let varint = if b1 & 0x80 == 0 {
                        b1
                    } else {
                        let b2 = header.read(8, &mut self.error);
                        if b2 & 0x80 == 0 {
                            (b2 << 7) | (b1 & 0x7f)
                        } else {
                            (header.read(8, &mut self.error) << 14) | ((b2 & 0x7f) << 7) | (b1 & 0x7f)
                        }
                    };
                    count = u64::from(varint) + 17;
                }
            }
            while count > 0 && index < total && self.error.is_none() {
                let col = (index % tiles_x as usize) as u32;
                let row = (index / tiles_x as usize) as u32;
                let (tx, ty) = (x + col * 8, y + row * 8);
                let (tw, th) = ((x + w - tx).min(8), (y + h - ty).min(8));
                let screen = (ty >> 3) as usize * self.tiles_x as usize + (tx >> 3) as usize;
                self.desc[screen].frame_seq = self.frame_seq;
                self.desc[screen].ref_index = -1;
                let mut rendered = true;
                match kind {
                    0 => self.fill_tile([255, 255, 255]),
                    1 => {
                        self.desc[screen].ref_index = wrap32(screen as i64 - 1);
                        self.desc[screen].match_x = prev_x as i32;
                        self.desc[screen].match_y = prev_y as i32;
                        self.copy_tile(picture, i64::from(prev_x), i64::from(prev_y), tx, ty, tw, th, written);
                        rendered = false;
                    }
                    2 => {
                        self.desc[screen].ref_index = wrap32(screen as i64 - i64::from(self.tiles_x));
                        self.desc[screen].match_x = tx as i32;
                        self.desc[screen].match_y = ty as i32 - 8;
                        self.copy_tile(picture, i64::from(tx), i64::from(ty) - 8, tx, ty, tw, th, written);
                        rendered = false;
                    }
                    3 => self.two_color_bitmap(&mut body, [255, 255, 255], [0, 0, 0]),
                    4 => self.solid_or_two_color(&mut body),
                    5 => {
                        self.full_dct(&mut body, t1, t2, screen, prev_dct);
                        prev_dct = Some(screen);
                    }
                    6 => {
                        let idx = body.read(16, &mut self.error);
                        rendered = self.error.is_none() && self.load_cache(idx);
                    }
                    _ => rendered = self.load_cache((self.cache_last + 1) & 0xffff),
                }
                if self.error.is_some() {
                    return;
                }
                if rendered {
                    self.put_tile(picture, tx, ty, tw, th, written);
                }
                prev_x = tx;
                prev_y = ty;
                count -= 1;
                index += 1;
            }
        }
        if self.error.is_some() {
            return;
        }
        if header.read(8, &mut self.error) != 0x6d {
            fail(&mut self.error, MvsError::HeaderMarker);
            return;
        }
        if body.read(8, &mut self.error) != 0x6d {
            fail(&mut self.error, MvsError::BodyMarker);
        }
    }

    fn chroma_dc_delta(b: &mut Bits, baseline: i8, error: &mut Option<MvsError>) -> i8 {
        let bit = b.bit(error) as i32;
        if baseline != 0 {
            let base = i32::from(baseline);
            return wrap8(i64::from(if base >= 0 { base + bit } else { base - bit }));
        }
        if bit != 0 {
            return if b.bit(error) != 0 { -1 } else { 1 };
        }
        0
    }

    fn partial_luma(&mut self, b: &mut Bits, t: &TileDesc, entry: &mut [i8; CACHE_ENTRY_BYTES]) {
        let threshold = u32::from(t.threshold);
        let shifted = u32::from(threshold == 0);
        let count = b.read(6, &mut self.error) + shifted;
        let mut w = 0u64;
        let mut used = 0usize;
        let mut room = 0u32;
        let mut i = 1u32;
        while i <= count {
            if room == 0 {
                b.skip(used, &mut self.error);
                w = b.peek();
                used = 0;
                room = 7;
            }
            let pos = i - shifted;
            let prev = if i < 64 { i32::from(t.y[i as usize]) } else { i32::from(t.cr_valid) };
            let code = self.luma_codes[usize::from(pos < threshold)][usize::from(threshold < 15)][usize::from(prev != 0)]
                [(w >> 56) as usize];
            let value;
            if code.length != 0 {
                value = if prev >= 0 { prev + i32::from(code.value) } else { prev - i32::from(code.value) };
                w = drop_bits(w, u32::from(code.length));
                used += usize::from(code.length);
            } else {
                b.skip(used, &mut self.error);
                used = 0;
                value = dc_rice(b, &mut self.error).unwrap_or(0);
                room = 1;
            }
            let v = wrap8(i64::from(value));
            entry[i as usize] = v;
            self.coeffs[pos as usize] = i16::from(v);
            i += 1;
            room -= 1;
        }
        b.skip(used, &mut self.error);
    }

    fn partial_dct(&mut self, b: &mut Bits, screen: usize, cr_limit: u32, cb_limit: u32) {
        let t = self.desc[screen];
        if t.cr_valid == 0 || t.cb_valid == 0 {
            fail(&mut self.error, MvsError::Baseline);
            return;
        }
        let mut entry = [0i8; CACHE_ENTRY_BYTES];
        self.coeffs = [0; 192];
        self.coeffs[0] = i16::from(t.y[0]);
        entry[0] = t.y[0];
        self.partial_luma(b, &t, &mut entry);
        self.coeffs[CR] = i16::from(Self::chroma_dc_delta(b, t.cr_dc, &mut self.error));
        huffman_ac(b, &self.huffman, &mut self.coeffs, CR, cr_limit, &mut self.error);
        for i in 0..ENTRY_CR {
            entry[ENTRY_Y + i] = wrap8(i64::from(self.coeffs[CR + i]));
        }
        self.coeffs[CB] = i16::from(Self::chroma_dc_delta(b, t.cb_dc, &mut self.error));
        huffman_ac(b, &self.huffman, &mut self.coeffs, CB, cb_limit, &mut self.error);
        for i in 0..ENTRY_CB {
            entry[ENTRY_Y + ENTRY_CR + i] = wrap8(i64::from(self.coeffs[CB + i]));
        }
        if self.error.is_some() {
            return;
        }
        self.dequant_and_render();
        self.cache_write += 1;
        if self.cache_write == CACHE_SLOTS {
            self.cache_write = 1;
        }
        self.cache_count = self.cache_count.wrapping_add(1);
        let at = self.cache_write as usize * CACHE_ENTRY_BYTES;
        self.cache[at..at + CACHE_ENTRY_BYTES].copy_from_slice(&entry);
    }

    fn partial_update(
        &mut self,
        picture: &mut Picture,
        (x, y, w, h): (u32, u32, u32, u32),
        data: &[u8],
        written: &mut dyn FnMut(u32, u32, u32, u32),
    ) {
        if data.len() < 3 {
            fail(&mut self.error, MvsError::Short);
            return;
        }
        let (cr_limit, cb_limit) = (u32::from(data[1]).min(64), u32::from(data[2]).min(64));
        let mut b = Bits { data: &data[3..], position: 0 };
        let mut ty = y;
        while ty < y + h {
            let mut tx = x;
            while tx < x + w && self.error.is_none() {
                let (tw, th) = ((x + w - tx).min(8), (y + h - ty).min(8));
                let screen = (ty >> 3) as usize * self.tiles_x as usize + (tx >> 3) as usize;
                match b.read(2, &mut self.error) {
                    0 => {}
                    1 => {
                        self.partial_dct(&mut b, screen, cr_limit, cb_limit);
                        if self.error.is_none() {
                            self.put_tile(picture, tx, ty, tw, th, written);
                        }
                    }
                    2 => {
                        let t = self.desc[screen];
                        let r = i64::from(t.ref_index);
                        if r >= 0 && (r as usize) < self.desc.len() && t.frame_seq == self.desc[r as usize].frame_seq {
                            self.copy_tile(picture, i64::from(t.match_x), i64::from(t.match_y), tx, ty, tw, th, written);
                        }
                    }
                    _ => {
                        let idx = if b.bit(&mut self.error) != 0 { (self.cache_last + 1) & 0xffff } else { b.read(16, &mut self.error) };
                        if self.error.is_none() && self.load_cache(idx) {
                            self.put_tile(picture, tx, ty, tw, th, written);
                        }
                    }
                }
                tx += 8;
            }
            ty += 8;
        }
    }

    /// Decode one rectangle's payload (after its u32 length) into
    /// `picture`, telling `written` each region drawn (as it is, also
    /// before a failure). `Baseline` is pixels the Mac never sent, the
    /// regions before them drawn: the caller asks for the whole screen and
    /// goes on. Any other failure is a stream this decoder cannot follow:
    /// the caller ends the connection.
    pub(crate) fn decode(
        &mut self,
        picture: &mut Picture,
        (x, y, w, h): (u32, u32, u32, u32),
        payload: &[u8],
        written: &mut dyn FnMut(u32, u32, u32, u32),
    ) -> Result<(), MvsError> {
        if picture.pixels.len() < picture.width as usize * picture.height as usize * 4 {
            return Err(MvsError::Argument);
        }
        self.error = None;
        self.ensure_screen(picture.width, picture.height)?;
        let Some(&kind) = payload.first() else {
            return Err(MvsError::Empty);
        };
        if kind > 2 {
            return Err(MvsError::UpdateType);
        }
        if kind == 2 {
            if payload.len() != 129 {
                return Err(MvsError::QuantLength);
            }
            self.luma_quant.copy_from_slice(&payload[1..65]);
            self.chroma_quant.copy_from_slice(&payload[65..129]);
            return Ok(());
        }
        if u64::from(x) + u64::from(w) > u64::from(picture.width) || u64::from(y) + u64::from(h) > u64::from(picture.height) {
            return Err(MvsError::Rect);
        }
        if kind == 0 {
            self.full_update(picture, (x, y, w, h), payload, written);
        } else {
            if !self.coverage(x, y, w, h, false) {
                return Err(MvsError::Baseline);
            }
            self.partial_update(picture, (x, y, w, h), payload, written);
        }
        match self.error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flat_block_is_its_dc() {
        // 128 + dc / 8, the level shift and libjpeg's scale.
        assert_eq!(idct_flat(0), 128);
        assert_eq!(idct_flat(80), 138);
        assert_eq!(idct_flat(-2000), 0);
    }

    /// FNV-1a, 64 bits, as the recorder hashes.
    fn fnv(mut h: u64, bytes: &[u8]) -> u64 {
        for b in bytes {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x100_0000_01b3);
        }
        h
    }
    const FNV_START: u64 = 0xcbf2_9ce4_8422_2325;

    struct Corpus {
        data: Vec<u8>,
        at: usize,
    }

    impl Corpus {
        fn u8(&mut self) -> u8 {
            self.at += 1;
            self.data[self.at - 1]
        }
        fn u32(&mut self) -> u32 {
            self.at += 4;
            u32::from_le_bytes(self.data[self.at - 4..self.at].try_into().unwrap())
        }
        fn u64(&mut self) -> u64 {
            self.at += 8;
            u64::from_le_bytes(self.data[self.at - 8..self.at].try_into().unwrap())
        }
        fn bytes(&mut self, n: usize) -> &[u8] {
            self.at += n;
            &self.data[self.at - n..self.at]
        }
    }

    /// The C's pixel words as RGBA, and back: the shifts name the bytes.
    fn to_rgba(words: &[u8], shifts: [u8; 3]) -> Vec<u8> {
        let alpha = 48 - u32::from(shifts[0]) - u32::from(shifts[1]) - u32::from(shifts[2]);
        let mut out = Vec::with_capacity(words.len());
        for w in words.as_chunks::<4>().0 {
            let v = u32::from_le_bytes(*w);
            out.extend(shifts.iter().map(|s| (v >> s) as u8));
            out.push((v >> alpha) as u8);
        }
        out
    }

    fn to_words(rgba: &[u8], shifts: [u8; 3]) -> Vec<u8> {
        let alpha = 48 - u32::from(shifts[0]) - u32::from(shifts[1]) - u32::from(shifts[2]);
        let mut out = Vec::with_capacity(rgba.len());
        for p in rgba.as_chunks::<4>().0 {
            let v = (u32::from(p[0]) << shifts[0])
                | (u32::from(p[1]) << shifts[1])
                | (u32::from(p[2]) << shifts[2])
                | (u32::from(p[3]) << alpha);
            out.extend(v.to_le_bytes());
        }
        out
    }

    /// Remora's C decoder, run on its own test suite with every call
    /// recorded (`mvs_corpus.zz`: the decodes with the picture before
    /// and the result, written regions and picture after; one transform
    /// call in 200): this port answers every call the same, pixel for
    /// pixel.
    #[test]
    fn the_port_answers_as_the_c_decoder_on_its_own_tests() {
        use std::io::Read as _;
        let mut data = Vec::new();
        flate2::read::ZlibDecoder::new(&include_bytes!("mvs_corpus.zz")[..]).read_to_end(&mut data).unwrap();
        let mut c = Corpus { data, at: 0 };
        let mut decoders: std::collections::HashMap<u32, (Mvs, Vec<u8>)> = std::collections::HashMap::new();
        let (mut decodes, mut failures) = (0, 0);
        while c.at < c.data.len() {
            match c.u8() {
                b'C' => {
                    decoders.insert(c.u32(), (Mvs::new(), Vec::new()));
                }
                b'X' => {
                    decoders.remove(&c.u32());
                }
                b'R' => decoders.get_mut(&c.u32()).unwrap().0.reset_picture(),
                b'M' => {
                    let id = c.u32();
                    let [w_, h_, x, y, w, h] = std::array::from_fn(|_| c.u32());
                    let expected = c.u32();
                    let got = decoders.get_mut(&id).unwrap().0.mark_raw(w_, h_, x, y, w, h);
                    assert_eq!(got.err().map_or(0, |e| e as u32), expected, "mark_raw at record {}", c.at);
                }
                b'I' => {
                    let id = c.u32();
                    let [x, y, w, h] = std::array::from_fn(|_| c.u32());
                    let expected = c.u32();
                    let got = decoders.get_mut(&id).unwrap().0.region_initialized(x, y, w, h);
                    assert_eq!(u32::from(got), expected, "region_initialized at record {}", c.at);
                }
                b'F' => {
                    let dc = c.u32() as i32;
                    assert_eq!(idct_flat(dc), c.u8(), "idct_flat({dc})");
                }
                b'T' => {
                    let coefficients: [i16; 64] =
                        std::array::from_fn(|i| i16::from_le_bytes([c.data[c.at + 2 * i], c.data[c.at + 2 * i + 1]]));
                    c.at += 128;
                    let quant: [u8; 64] = c.bytes(64).try_into().unwrap();
                    let expected: [u8; 64] = c.bytes(64).try_into().unwrap();
                    assert_eq!(idct8x8(&coefficients, &quant), expected, "idct8x8({coefficients:?}, {quant:?})");
                }
                b'D' => {
                    let id = c.u32();
                    let [width, height, x, y, w, h] = std::array::from_fn(|_| c.u32());
                    let shifts = [c.u8(), c.u8(), c.u8()];
                    let length = c.u32() as usize;
                    let payload = c.bytes(length).to_vec();
                    let (decoder, words) = decoders.get_mut(&id).unwrap();
                    match c.u8() {
                        0 => {}
                        1 => *words = c.bytes(width as usize * height as usize * 4).to_vec(),
                        3 => *words = vec![0; width as usize * height as usize * 4],
                        _ => {
                            let [rx, ry, rw, rh] = std::array::from_fn(|_| c.u32() as usize);
                            for row in 0..rh {
                                let at = ((ry + row) * width as usize + rx) * 4;
                                let source = c.bytes(rw * 4).to_vec();
                                words[at..at + rw * 4].copy_from_slice(&source);
                            }
                        }
                    }
                    let expected_error = c.u32();
                    let expected_written = c.u64();
                    let expected_picture = c.u64();
                    let mut rgba = to_rgba(words, shifts);
                    let mut written = FNV_START;
                    let mut picture = Picture { pixels: &mut rgba, width, height };
                    let got = decoder.decode(&mut picture, (x, y, w, h), &payload, &mut |a, b, cw, ch| {
                        let mut bytes = [0u8; 16];
                        for (i, v) in [a, b, cw, ch].into_iter().enumerate() {
                            bytes[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
                        }
                        written = fnv(written, &bytes);
                    });
                    *words = to_words(&rgba, shifts);
                    decodes += 1;
                    let got_error = got.err().map_or(0, |e| e as u32);
                    // A size refused draws nothing on either side; the C
                    // test's oversize surface has a 16x8 buffer behind it, so
                    // its picture hash read memory that is not the picture.
                    let picture_differs =
                        expected_error != MvsError::Size as u32 && fnv(FNV_START, words) != expected_picture;
                    if got_error != expected_error || written != expected_written || picture_differs {
                        failures += 1;
                        if failures <= 5 {
                            eprintln!(
                                "decode {decodes} ({width}x{height}, rect {x},{y} {w}x{h}, type {:?}): error {got_error} want {expected_error}, written {}, picture {}",
                                payload.first(),
                                written == expected_written,
                                fnv(FNV_START, words) == expected_picture,
                            );
                        }
                    }
                }
                other => panic!("corpus tag {other} at {}", c.at),
            }
        }
        assert!(decodes > 10_000, "{decodes} decodes");
        assert_eq!(failures, 0, "{failures} of {decodes} decodes differ from the C");
    }

    #[test]
    fn the_transform_of_a_dc_alone_is_flat() {
        let mut c = [0i16; 64];
        c[0] = 10;
        let out = idct8x8(&c, &[1; 64]);
        assert!(out.iter().all(|p| *p == out[0]), "{out:?}");
    }
}
