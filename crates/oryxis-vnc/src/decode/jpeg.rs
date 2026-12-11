//! The JPEG encoding (rfbproto 7.7.9): a rectangle is a JPEG image with
//! no length before it, read marker by marker up to its end. An image
//! without quantization (DQT) or Huffman (DHT) tables reuses the previous
//! image's, so the last ones seen are kept for the connection.

use tokio::io::{AsyncRead, AsyncReadExt as _};

use super::rect::{Rect, invalid};

/// The tables of the last image that carried them, whole segments.
#[derive(Default)]
pub(crate) struct Tables {
    quantization: Vec<Vec<u8>>,
    huffman: Vec<Vec<u8>>,
}

const SOI: u8 = 0xD8;
const EOI: u8 = 0xD9;
const SOS: u8 = 0xDA;
const DQT: u8 = 0xDB;
const DHT: u8 = 0xC4;

pub(crate) async fn decode<R: AsyncRead + Unpin>(reader: &mut R, w: u16, h: u16, tables: &mut Tables) -> std::io::Result<Rect> {
    let mut rect = Rect::new(w, h);
    // The most an image of this rectangle may take (CHOSEN: a JPEG of
    // noise at quality 100 stays under 1.5 bytes a pixel per channel).
    let cap = rect.w * rect.h * 6 + 64 * 1024;
    let mut image = Vec::with_capacity(4096);
    if reader.read_u8().await? != 0xFF || reader.read_u8().await? != SOI {
        return Err(invalid("a JPEG rectangle that does not start with SOI"));
    }
    image.extend_from_slice(&[0xFF, SOI]);
    let (mut quantization, mut huffman) = (Vec::new(), Vec::new());
    let mut pending: Option<u8> = None;
    loop {
        let marker = match pending.take() {
            Some(marker) => marker,
            None => next_marker(reader).await?,
        };
        match marker {
            EOI => {
                image.extend_from_slice(&[0xFF, EOI]);
                break;
            }
            // Markers with no length.
            0xD0..=0xD7 | 0x01 => image.extend_from_slice(&[0xFF, marker]),
            _ => {
                let length = usize::from(reader.read_u16().await?);
                if length < 2 {
                    return Err(invalid("a JPEG segment shorter than its length field"));
                }
                let body = crate::wire::bytes(reader, length - 2).await?;
                let mut segment = vec![0xFF, marker];
                segment.extend_from_slice(&(length as u16).to_be_bytes());
                segment.extend_from_slice(&body);
                match marker {
                    DQT => quantization.push(segment.clone()),
                    DHT => huffman.push(segment.clone()),
                    _ => {}
                }
                if marker == SOS {
                    // Tables this image left out: the last ones seen.
                    if quantization.is_empty() {
                        tables.quantization.iter().for_each(|t| image.extend_from_slice(t));
                    }
                    if huffman.is_empty() {
                        tables.huffman.iter().for_each(|t| image.extend_from_slice(t));
                    }
                    image.extend_from_slice(&segment);
                    pending = Some(entropy_coded(reader, &mut image, cap).await?);
                    continue;
                }
                image.extend_from_slice(&segment);
            }
        }
        if image.len() > cap {
            return Err(invalid("a JPEG larger than its rectangle could need"));
        }
    }
    if !quantization.is_empty() {
        tables.quantization = quantization;
    }
    if !huffman.is_empty() {
        tables.huffman = huffman;
    }
    let pixels = super::tight::jpeg_pixels(&image, rect.w, rect.h)?;
    for (i, p) in pixels.as_chunks::<3>().0.iter().enumerate() {
        rect.set(i % rect.w, i / rect.w, *p);
    }
    Ok(rect)
}

/// The next marker: 0xFF (fill bytes allowed), then its code.
async fn next_marker<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<u8> {
    if reader.read_u8().await? != 0xFF {
        return Err(invalid("a JPEG segment that does not start with a marker"));
    }
    loop {
        match reader.read_u8().await? {
            0xFF => continue,
            code => return Ok(code),
        }
    }
}

/// The entropy-coded data after a SOS, into `image`, up to the next marker
/// (a 0xFF not followed by a stuffed 0x00 or a restart); that marker.
async fn entropy_coded<R: AsyncRead + Unpin>(reader: &mut R, image: &mut Vec<u8>, cap: usize) -> std::io::Result<u8> {
    loop {
        let byte = reader.read_u8().await?;
        if byte != 0xFF {
            image.push(byte);
        } else {
            let mut next = reader.read_u8().await?;
            while next == 0xFF {
                next = reader.read_u8().await?;
            }
            match next {
                0x00 | 0xD0..=0xD7 => image.extend_from_slice(&[0xFF, next]),
                marker => return Ok(marker),
            }
        }
        if image.len() > cap {
            return Err(invalid("a JPEG larger than its rectangle could need"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A JPEG of `w` x `h` in one colour, made with the image crate.
    fn jpeg(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        let picture = image::RgbImage::from_pixel(w, h, image::Rgb(rgb));
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95).encode_image(&picture).unwrap();
        out
    }

    /// The same image without its DQT and DHT segments (what a server
    /// sends once the client has them).
    fn without_tables(jpeg: &[u8]) -> Vec<u8> {
        let mut out = vec![0xFF, SOI];
        let mut at = 2;
        loop {
            let marker = jpeg[at + 1];
            if marker == SOS {
                out.extend_from_slice(&jpeg[at..]);
                return out;
            }
            let length = usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
            if marker != DQT && marker != DHT {
                out.extend_from_slice(&jpeg[at..at + 2 + length]);
            }
            at += 2 + length;
        }
    }

    #[tokio::test]
    async fn an_image_is_read_to_its_end_and_a_later_one_reuses_its_tables() {
        let mut tables = Tables::default();
        let first = jpeg(16, 8, [200, 40, 40]);
        // A byte after the image: it belongs to whatever follows.
        let mut stream = first.clone();
        stream.push(0x42);
        let mut reader = stream.as_slice();
        let rect = decode(&mut reader, 16, 8, &mut tables).await.unwrap();
        assert_eq!(reader, [0x42], "read exactly to the end of the image");
        let close = |a: u8, b: u8| a.abs_diff(b) <= 6;
        assert!(close(rect.rgba[0], 200) && close(rect.rgba[1], 40) && close(rect.rgba[2], 40), "{:?}", &rect.rgba[..4]);
        // The same image with its tables left out decodes with the kept
        // ones.
        let second = without_tables(&jpeg(16, 8, [200, 40, 40]));
        let rect = decode(&mut second.as_slice(), 16, 8, &mut tables).await.unwrap();
        assert!(close(rect.rgba[0], 200), "{:?}", &rect.rgba[..4]);
    }
}
