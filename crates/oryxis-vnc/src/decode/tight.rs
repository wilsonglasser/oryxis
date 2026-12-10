//! Tight (rfbproto 7.7.7): per rectangle a fill colour, a JPEG, or pixels
//! through one of four zlib streams, after a copy, palette or gradient
//! filter. Its pixels ("TPIXEL") are three bytes, R, G, B, for the format
//! this client asks for.

use tokio::io::{AsyncRead, AsyncReadExt as _};

use super::inflate::Inflate;
use super::rect::{Rect, invalid};

/// What a Tight rectangle was, for the tally (`Tally` keys beside the
/// encoding numbers, out of their range).
pub const FILL: i32 = 0x7467_0001;
pub const JPEG: i32 = 0x7467_0002;
pub const COPY: i32 = 0x7467_0003;
pub const PALETTE: i32 = 0x7467_0004;
pub const GRADIENT: i32 = 0x7467_0005;

/// Below this many bytes a basic rectangle's data is sent as is, never
/// through zlib.
const MIN_TO_COMPRESS: usize = 12;

/// The four zlib streams of a connection.
#[derive(Default)]
pub(crate) struct Streams([Inflate; 4]);

/// A rectangle, and which kind of Tight rectangle it was.
pub(crate) async fn decode<R: AsyncRead + Unpin>(
    reader: &mut R,
    w: u16,
    h: u16,
    streams: &mut Streams,
) -> std::io::Result<(Rect, i32)> {
    let control = reader.read_u8().await?;
    // The low four bits reset streams before this rectangle's data.
    for (i, stream) in streams.0.iter_mut().enumerate() {
        if control & (1 << i) != 0 {
            *stream = Inflate::default();
        }
    }
    let mut rect = Rect::new(w, h);
    match control >> 4 {
        0x8 => {
            let colour = tpixel(reader).await?;
            rect.fill(0, 0, rect.w, rect.h, colour);
            Ok((rect, FILL))
        }
        0x9 => {
            let length = compact_length(reader).await?;
            let data = crate::wire::bytes(reader, length).await?;
            jpeg(&data, &mut rect)?;
            Ok((rect, JPEG))
        }
        kind if kind & 0x8 == 0 => {
            let stream = usize::from(kind & 0x3);
            let filter = if kind & 0x4 != 0 { reader.read_u8().await? } else { 0 };
            match filter {
                0 => {
                    let data = basic_data(reader, rect.w * rect.h * 3, &mut streams.0[stream]).await?;
                    for (i, p) in data.as_chunks::<3>().0.iter().enumerate() {
                        rect.set(i % rect.w, i / rect.w, *p);
                    }
                    Ok((rect, COPY))
                }
                1 => {
                    let size = usize::from(reader.read_u8().await?) + 1;
                    let mut palette = Vec::with_capacity(size);
                    for _ in 0..size {
                        palette.push(tpixel(reader).await?);
                    }
                    if size == 2 {
                        // One bit a pixel, rows padded to whole bytes.
                        let stride = rect.w.div_ceil(8);
                        let data = basic_data(reader, stride * rect.h, &mut streams.0[stream]).await?;
                        for y in 0..rect.h {
                            for x in 0..rect.w {
                                let bit = (data[y * stride + x / 8] >> (7 - x % 8)) & 1;
                                rect.set(x, y, palette[usize::from(bit)]);
                            }
                        }
                    } else {
                        let data = basic_data(reader, rect.w * rect.h, &mut streams.0[stream]).await?;
                        for (i, index) in data.iter().enumerate() {
                            let colour = *palette.get(usize::from(*index)).ok_or_else(|| invalid("a Tight palette index past the palette"))?;
                            rect.set(i % rect.w, i / rect.w, colour);
                        }
                    }
                    Ok((rect, PALETTE))
                }
                2 => {
                    let data = basic_data(reader, rect.w * rect.h * 3, &mut streams.0[stream]).await?;
                    gradient(&data, &mut rect);
                    Ok((rect, GRADIENT))
                }
                other => Err(invalid(format!("Tight filter {other}"))),
            }
        }
        other => Err(invalid(format!("Tight compression {other:#x}"))),
    }
}

async fn tpixel<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<[u8; 3]> {
    let mut p = [0u8; 3];
    reader.read_exact(&mut p).await?;
    Ok(p)
}

/// A length of 1 to 3 bytes, seven bits each, least significant first
/// (at most 4 MiB).
async fn compact_length<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<usize> {
    let mut length = 0usize;
    for shift in [0, 7, 14] {
        let byte = reader.read_u8().await?;
        if shift == 14 {
            length |= usize::from(byte) << 14;
            break;
        }
        length |= usize::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            break;
        }
    }
    Ok(length)
}

/// A basic rectangle's `size` bytes: as they are when short, else a
/// compact length and that much of the stream.
async fn basic_data<R: AsyncRead + Unpin>(reader: &mut R, size: usize, stream: &mut Inflate) -> std::io::Result<Vec<u8>> {
    if size < MIN_TO_COMPRESS {
        return crate::wire::bytes(reader, size).await;
    }
    let length = compact_length(reader).await?;
    let compressed = crate::wire::bytes(reader, length).await?;
    let data = stream.chunk(&compressed, size).map_err(invalid)?;
    if data.len() != size {
        return Err(invalid(format!("Tight gave {} bytes where {size} were due", data.len())));
    }
    Ok(data)
}

/// The gradient filter: each component is its prediction from the left,
/// the one above and the one above-left (left + up - upper-left, held to
/// 0..=255), plus what the data says, modulo 256.
fn gradient(data: &[u8], rect: &mut Rect) {
    let (w, h) = (rect.w, rect.h);
    let mut previous_row = vec![[0i32; 3]; w];
    let mut row = vec![[0i32; 3]; w];
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                let left = if x > 0 { row[x - 1][c] } else { 0 };
                let up = previous_row[x][c];
                let up_left = if x > 0 { previous_row[x - 1][c] } else { 0 };
                let predicted = (left + up - up_left).clamp(0, 255);
                row[x][c] = (predicted + i32::from(data[(y * w + x) * 3 + c])) & 0xff;
            }
            rect.set(x, y, [row[x][0] as u8, row[x][1] as u8, row[x][2] as u8]);
        }
        std::mem::swap(&mut previous_row, &mut row);
    }
}

/// A JPEG the size of the rectangle, decoded to RGB.
fn jpeg(data: &[u8], rect: &mut Rect) -> std::io::Result<()> {
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let options = DecoderOptions::default()
        .jpeg_set_out_colorspace(ColorSpace::RGB)
        .set_max_width(rect.w)
        .set_max_height(rect.h);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(std::io::Cursor::new(data), options);
    let pixels = decoder.decode().map_err(|e| invalid(format!("JPEG: {e:?}")))?;
    let info = decoder.info().ok_or_else(|| invalid("JPEG: no image"))?;
    if (usize::from(info.width), usize::from(info.height)) != (rect.w, rect.h) || pixels.len() != rect.w * rect.h * 3 {
        return Err(invalid(format!("a {}x{} JPEG for a {}x{} rectangle", info.width, info.height, rect.w, rect.h)));
    }
    for (i, p) in pixels.as_chunks::<3>().0.iter().enumerate() {
        rect.set(i % rect.w, i / rect.w, *p);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn compact_lengths_read_seven_bits_at_a_time() {
        assert_eq!(compact_length(&mut [0x05u8].as_slice()).await.unwrap(), 5);
        assert_eq!(compact_length(&mut [0x90u8, 0x4e].as_slice()).await.unwrap(), 10000);
        assert_eq!(compact_length(&mut [0xff, 0xff, 0xff].as_slice()).await.unwrap(), 0x3f_ffff);
    }

    #[tokio::test]
    async fn fill_and_a_two_colour_palette_read() {
        let mut streams = Streams::default();
        let (rect, kind) = decode(&mut [0x80u8, 9, 8, 7].as_slice(), 3, 2, &mut streams).await.unwrap();
        assert_eq!((kind, &rect.rgba[20..24]), (FILL, &[9, 8, 7, 255][..]));
        // Basic, stream 0, with a filter: palette of two, 4x2, short data
        // (two bytes) sent as is: rows 1001 and 0110.
        let data = [0x40u8, 1, 1, 0, 0, 0, 0, 0, 255, 0b1001_0000, 0b0110_0000];
        let (rect, kind) = decode(&mut data.as_slice(), 4, 2, &mut streams).await.unwrap();
        assert_eq!(kind, PALETTE);
        assert_eq!(&rect.rgba[0..4], &[0, 0, 255, 255]);
        assert_eq!(&rect.rgba[4..8], &[0, 0, 0, 255]);
        assert_eq!(&rect.rgba[(4 + 1) * 4..(4 + 1) * 4 + 4], &[0, 0, 255, 255]);
    }

    #[test]
    fn the_gradient_filter_undoes_its_prediction() {
        // A 2x2 horizontal ramp 10, 20 / 10, 20 for every component:
        // differences 10, 10 / 0, 0 after prediction.
        let mut data = Vec::new();
        for d in [10u8, 10, 0, 0] {
            data.extend_from_slice(&[d, d, d]);
        }
        let mut rect = Rect::new(2, 2);
        gradient(&data, &mut rect);
        assert_eq!(&rect.rgba[0..4], &[10, 10, 10, 255]);
        assert_eq!(&rect.rgba[4..8], &[20, 20, 20, 255]);
        assert_eq!(&rect.rgba[8..12], &[10, 10, 10, 255]);
        assert_eq!(&rect.rgba[12..16], &[20, 20, 20, 255]);
    }
}
