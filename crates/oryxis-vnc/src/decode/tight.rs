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
pub const PNG: i32 = 0x7467_0006;
pub const UNCOMPRESSED: i32 = 0x7467_0007;

/// Tight, or Tight PNG (rfbproto 7.7.13: compression 1010 is a PNG there,
/// and plain basic compression is not allowed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Flavour {
    Tight,
    Png,
}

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
    flavour: Flavour,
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
        0xA if flavour == Flavour::Png => {
            let length = compact_length(reader).await?;
            let data = crate::wire::bytes(reader, length).await?;
            png(&data, &mut rect)?;
            Ok((rect, PNG))
        }
        // Basic compression without zlib (announced by -317): the data as
        // is, with or without a filter id.
        kind @ (0xA | 0xE) => {
            let filter = if kind == 0xE { reader.read_u8().await? } else { 0 };
            let (rect, _) = basic(reader, rect, filter, None).await?;
            Ok((rect, UNCOMPRESSED))
        }
        kind if kind & 0x8 == 0 && flavour == Flavour::Png => {
            Err(invalid(format!("Tight PNG with basic compression ({kind:#x}), which it does not allow")))
        }
        kind if kind & 0x8 == 0 => {
            let stream = usize::from(kind & 0x3);
            let filter = if kind & 0x4 != 0 { reader.read_u8().await? } else { 0 };
            basic(reader, rect, filter, Some(&mut streams.0[stream])).await
        }
        other => Err(invalid(format!("Tight compression {other:#x}"))),
    }
}

/// Basic compression after its control byte and filter id: the filter's
/// data through `stream`, or as is when there is none (BasicCompression
/// Without Zlib).
async fn basic<R: AsyncRead + Unpin>(
    reader: &mut R,
    mut rect: Rect,
    filter: u8,
    mut stream: Option<&mut Inflate>,
) -> std::io::Result<(Rect, i32)> {
    match filter {
        0 => {
            let data = data(reader, rect.w * rect.h * 3, stream.as_deref_mut()).await?;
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
                let data = data(reader, stride * rect.h, stream.as_deref_mut()).await?;
                for y in 0..rect.h {
                    for x in 0..rect.w {
                        let bit = (data[y * stride + x / 8] >> (7 - x % 8)) & 1;
                        rect.set(x, y, palette[usize::from(bit)]);
                    }
                }
            } else {
                let data = data(reader, rect.w * rect.h, stream.as_deref_mut()).await?;
                for (i, index) in data.iter().enumerate() {
                    let colour = *palette.get(usize::from(*index)).ok_or_else(|| invalid("a Tight palette index past the palette"))?;
                    rect.set(i % rect.w, i / rect.w, colour);
                }
            }
            Ok((rect, PALETTE))
        }
        2 => {
            let data = data(reader, rect.w * rect.h * 3, stream).await?;
            gradient(&data, &mut rect);
            Ok((rect, GRADIENT))
        }
        other => Err(invalid(format!("Tight filter {other}"))),
    }
}

/// A basic rectangle's `size` bytes through its stream, or as they are
/// with none.
async fn data<R: AsyncRead + Unpin>(reader: &mut R, size: usize, stream: Option<&mut Inflate>) -> std::io::Result<Vec<u8>> {
    match stream {
        Some(stream) => basic_data(reader, size, stream).await,
        None => crate::wire::bytes(reader, size).await,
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

/// A PNG the size of the rectangle (Tight PNG), decoded to RGB.
fn png(data: &[u8], rect: &mut Rect) -> std::io::Result<()> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| invalid(format!("PNG: {e}")))?;
    let size = reader.output_buffer_size().ok_or_else(|| invalid("PNG: an image too large"))?;
    if size > rect.w * rect.h * 4 + 1024 {
        return Err(invalid("PNG: larger than its rectangle"));
    }
    let mut pixels = vec![0u8; size];
    let info = reader.next_frame(&mut pixels).map_err(|e| invalid(format!("PNG: {e}")))?;
    if (info.width as usize, info.height as usize) != (rect.w, rect.h) {
        return Err(invalid(format!("a {}x{} PNG for a {}x{} rectangle", info.width, info.height, rect.w, rect.h)));
    }
    let channels = match info.color_type {
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Indexed => return Err(invalid("PNG: an indexed image not expanded")),
    };
    for y in 0..rect.h {
        for x in 0..rect.w {
            let at = y * info.line_size + x * channels;
            let colour = if channels >= 3 { [pixels[at], pixels[at + 1], pixels[at + 2]] } else { [pixels[at]; 3] };
            rect.set(x, y, colour);
        }
    }
    Ok(())
}

/// A JPEG the size of the rectangle, decoded to RGB.
fn jpeg(data: &[u8], rect: &mut Rect) -> std::io::Result<()> {
    let pixels = jpeg_pixels(data, rect.w, rect.h)?;
    for (i, p) in pixels.as_chunks::<3>().0.iter().enumerate() {
        rect.set(i % rect.w, i / rect.w, *p);
    }
    Ok(())
}

/// A `w` x `h` JPEG's RGB pixels.
pub(crate) fn jpeg_pixels(data: &[u8], w: usize, h: usize) -> std::io::Result<Vec<u8>> {
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB).set_max_width(w).set_max_height(h);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(std::io::Cursor::new(data), options);
    let pixels = decoder.decode().map_err(|e| invalid(format!("JPEG: {e:?}")))?;
    let info = decoder.info().ok_or_else(|| invalid("JPEG: no image"))?;
    if (usize::from(info.width), usize::from(info.height)) != (w, h) || pixels.len() != w * h * 3 {
        return Err(invalid(format!("a {}x{} JPEG for a {w}x{h} rectangle", info.width, info.height)));
    }
    Ok(pixels)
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
        let (rect, kind) = decode(&mut [0x80u8, 9, 8, 7].as_slice(), 3, 2, &mut streams, Flavour::Tight).await.unwrap();
        assert_eq!((kind, &rect.rgba[20..24]), (FILL, &[9, 8, 7, 255][..]));
        // Basic, stream 0, with a filter: palette of two, 4x2, short data
        // (two bytes) sent as is: rows 1001 and 0110.
        let data = [0x40u8, 1, 1, 0, 0, 0, 0, 0, 255, 0b1001_0000, 0b0110_0000];
        let (rect, kind) = decode(&mut data.as_slice(), 4, 2, &mut streams, Flavour::Tight).await.unwrap();
        assert_eq!(kind, PALETTE);
        assert_eq!(&rect.rgba[0..4], &[0, 0, 255, 255]);
        assert_eq!(&rect.rgba[4..8], &[0, 0, 0, 255]);
        assert_eq!(&rect.rgba[(4 + 1) * 4..(4 + 1) * 4 + 4], &[0, 0, 255, 255]);
    }

    #[tokio::test]
    async fn a_tight_png_rectangle_is_its_png_and_basic_without_zlib_reads_as_is() {
        let mut png_bytes = Vec::new();
        let picture = image::RgbImage::from_fn(5, 3, |x, y| image::Rgb([x as u8 * 40, y as u8 * 80, 7]));
        picture.write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png).unwrap();
        let mut data = vec![0xA0u8];
        // A compact length: the PNG's size.
        let len = png_bytes.len();
        if len < 0x80 {
            data.push(len as u8);
        } else {
            data.push((len & 0x7f) as u8 | 0x80);
            data.push((len >> 7) as u8);
        }
        data.extend_from_slice(&png_bytes);
        let mut streams = Streams::default();
        let (rect, kind) = decode(&mut data.as_slice(), 5, 3, &mut streams, Flavour::Png).await.unwrap();
        assert_eq!(kind, PNG);
        assert_eq!(&rect.rgba[(2 * 5 + 4) * 4..(2 * 5 + 4) * 4 + 4], &[160, 160, 7, 255]);
        // The same control byte in Tight is basic compression without
        // zlib: three raw TPIXELs for a 3x1 rectangle.
        let raw = [0xA0u8, 1, 2, 3, 4, 5, 6, 7, 8, 9];
        let (rect, kind) = decode(&mut raw.as_slice(), 3, 1, &mut streams, Flavour::Tight).await.unwrap();
        assert_eq!((kind, &rect.rgba[8..12]), (UNCOMPRESSED, &[7, 8, 9, 255][..]));
        // Tight PNG refuses plain basic compression.
        assert!(decode(&mut [0x00u8].as_slice(), 1, 1, &mut streams, Flavour::Png).await.is_err());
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
