//! The Mac's pasteboard in the Apple profile: an archive of items, each a
//! big-endian u32 count of flavors, each flavor a counted UTI, flags, a
//! count of counted key / value tags and its counted data, sent zlib
//! compressed (0x1f) in both directions; the viewer asks for the whole
//! pasteboard (0x0b) with an id of its own after the Mac says it changed.
//! Text goes as the UTF-8 flavor. The layout is Remora's measurement
//! (`apple.c`, GPL-3.0-or-later; see `super`).

use flate2::{Compress, Compression, Decompress, FlushCompress, FlushDecompress, Status};

/// The UTF-8 plain text flavor.
pub(crate) const TEXT_UTI: &[u8] = b"public.utf8-plain-text";

/// The largest archive taken or sent, compressed or not (Remora's
/// CHOSEN 8 MiB; a larger one is drained and reported unavailable).
pub(crate) const ARCHIVE_LIMIT: u32 = 8 * 1024 * 1024;

/// Past this either size the Mac's message is not one (Apple's wire
/// limit, 100 MiB).
pub(crate) const WIRE_LIMIT: u32 = 100 * 1024 * 1024;

/// The request for the whole pasteboard, with this viewer's id.
pub(crate) fn request(out: &mut Vec<u8>, id: u32) {
    out.extend_from_slice(&[0x0b, 0, 0, 0]);
    out.extend_from_slice(&id.to_be_bytes());
}

/// One item holding `text` (an empty text: no flavor, which clears the
/// Mac's pasteboard), compressed with a sync flush as Screen Sharing
/// sends it. `None` when it would pass the archive limit.
pub(crate) fn item(out: &mut Vec<u8>, text: &str) -> Option<()> {
    let text = text.as_bytes();
    let mut archive = Vec::with_capacity(text.len() + 64);
    if text.is_empty() {
        archive.extend_from_slice(&0u32.to_be_bytes());
    } else {
        archive.extend_from_slice(&1u32.to_be_bytes());
        archive.extend_from_slice(&(TEXT_UTI.len() as u32).to_be_bytes());
        archive.extend_from_slice(TEXT_UTI);
        // No flags, no tags.
        archive.extend_from_slice(&[0; 8]);
        archive.extend_from_slice(&(text.len() as u32).to_be_bytes());
        archive.extend_from_slice(text);
    }
    if archive.len() > ARCHIVE_LIMIT as usize {
        return None;
    }
    let mut compressor = Compress::new(Compression::default(), true);
    let mut compressed = Vec::with_capacity(archive.len() / 2 + 64);
    loop {
        let consumed = compressor.total_in() as usize;
        compressed.reserve(archive.len() / 4 + 64);
        compressor.compress_vec(&archive[consumed..], &mut compressed, FlushCompress::Sync).ok()?;
        // Done when the input is in and the flush left room unused.
        if compressor.total_in() as usize == archive.len() && compressed.len() < compressed.capacity() {
            break;
        }
    }
    if compressed.len() > ARCHIVE_LIMIT as usize {
        return None;
    }
    out.push(0x1f);
    out.extend_from_slice(&[0; 7]);
    out.extend_from_slice(&(archive.len() as u32).to_be_bytes());
    out.extend_from_slice(&(compressed.len() as u32).to_be_bytes());
    out.extend_from_slice(&compressed);
    Some(())
}

/// The archive of `length` bytes from its compressed bytes: a finished
/// zlib stream or one sync-flushed at its end, exactly that long.
pub(crate) fn inflate(compressed: &[u8], length: u32) -> Option<Vec<u8>> {
    let mut decompressor = Decompress::new(true);
    // One byte of room past the length catches a longer stream.
    let mut archive = Vec::with_capacity(length as usize + 1);
    let status = decompressor.decompress_vec(compressed, &mut archive, FlushDecompress::Sync).ok()?;
    let whole = decompressor.total_in() as usize == compressed.len() && archive.len() == length as usize;
    let ended = matches!(status, Status::StreamEnd) || (matches!(status, Status::Ok) && compressed.len() > 2);
    (whole && ended).then_some(archive)
}

/// A cursor over the archive.
struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(head)
    }

    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32::from_be_bytes(b.try_into().expect("4 bytes")))
    }

    fn counted(&mut self) -> Option<&'a [u8]> {
        let n = self.u32()? as usize;
        self.take(n)
    }
}

/// The text an archive carries: the first item's UTF-8 flavor, else (an
/// item with no text, an image) the first text of a later item; an empty
/// archive is an empty pasteboard. `Err` for an archive that does not
/// parse whole; `Ok(None)` when it holds no text.
pub(crate) fn text_of(archive: &[u8]) -> Result<Option<String>, &'static str> {
    if archive.is_empty() {
        return Ok(Some(String::new()));
    }
    let mut cursor = Cursor(archive);
    let mut found: Option<String> = None;
    while !cursor.0.is_empty() {
        let flavors = cursor.u32().ok_or("an item count past the end")?;
        // Every flavor takes at least 16 bytes.
        if flavors as usize > cursor.0.len() / 16 {
            return Err("more flavors than the archive holds");
        }
        for _ in 0..flavors {
            let uti = cursor.counted().ok_or("a flavor type past the end")?;
            let _flags = cursor.u32().ok_or("flavor flags past the end")?;
            let tags = cursor.u32().ok_or("a tag count past the end")?;
            if tags as usize > cursor.0.len() / 8 {
                return Err("more tags than the archive holds");
            }
            for _ in 0..tags {
                cursor.counted().ok_or("a tag key past the end")?;
                cursor.counted().ok_or("a tag value past the end")?;
            }
            let data = cursor.counted().ok_or("flavor data past the end")?;
            if found.is_none()
                && uti == TEXT_UTI
                && let Ok(text) = std::str::from_utf8(data)
            {
                found = Some(text.to_owned());
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unpack(message: &[u8]) -> (u32, Vec<u8>) {
        assert_eq!(message[0], 0x1f);
        let length = u32::from_be_bytes(message[8..12].try_into().unwrap());
        let compressed = u32::from_be_bytes(message[12..16].try_into().unwrap()) as usize;
        assert_eq!(message.len(), 16 + compressed);
        (length, message[16..].to_vec())
    }

    #[test]
    fn a_text_goes_as_one_item_and_reads_back() {
        let mut out = Vec::new();
        item(&mut out, "olá\nMac").unwrap();
        let (length, compressed) = unpack(&out);
        let archive = inflate(&compressed, length).unwrap();
        assert_eq!(&archive[..4], &1u32.to_be_bytes());
        assert_eq!(text_of(&archive).unwrap().as_deref(), Some("olá\nMac"));
        // A sync flush, not a finished stream: what Screen Sharing sends.
        assert_eq!(&compressed[compressed.len() - 4..], &[0, 0, 0xff, 0xff]);
    }

    #[test]
    fn an_empty_text_clears_the_pasteboard() {
        let mut out = Vec::new();
        item(&mut out, "").unwrap();
        let (length, compressed) = unpack(&out);
        assert_eq!(inflate(&compressed, length).unwrap(), 0u32.to_be_bytes());
    }

    #[test]
    fn an_archive_of_another_length_is_refused() {
        let mut out = Vec::new();
        item(&mut out, "text").unwrap();
        let (length, compressed) = unpack(&out);
        assert!(inflate(&compressed, length + 1).is_none());
        assert!(inflate(&compressed, length - 1).is_none());
    }

    fn flavor(uti: &[u8], data: &[u8], tags: &[(&[u8], &[u8])]) -> Vec<u8> {
        let mut f = (uti.len() as u32).to_be_bytes().to_vec();
        f.extend_from_slice(uti);
        f.extend_from_slice(&0u32.to_be_bytes());
        f.extend_from_slice(&(tags.len() as u32).to_be_bytes());
        for (k, v) in tags {
            f.extend_from_slice(&(k.len() as u32).to_be_bytes());
            f.extend_from_slice(k);
            f.extend_from_slice(&(v.len() as u32).to_be_bytes());
            f.extend_from_slice(v);
        }
        f.extend_from_slice(&(data.len() as u32).to_be_bytes());
        f.extend_from_slice(data);
        f
    }

    #[test]
    fn the_text_of_an_image_item_comes_from_the_next_item() {
        // An image with its tags, then an item with RTF and text.
        let mut archive = 1u32.to_be_bytes().to_vec();
        archive.extend(flavor(b"public.png", &[0x89, b'P'], &[(b"MIME", b"image/png")]));
        let first_item = archive.len();
        archive.extend(2u32.to_be_bytes());
        archive.extend(flavor(b"public.rtf", b"{\\rtf1}", &[]));
        archive.extend(flavor(TEXT_UTI, b"caption", &[]));
        assert_eq!(text_of(&archive).unwrap().as_deref(), Some("caption"));
        // The first item alone is an archive with no text; cut anywhere
        // else, it does not parse.
        assert_eq!(text_of(&archive[..first_item]).unwrap(), None);
        for cut in (1..archive.len()).filter(|cut| *cut != first_item) {
            assert!(text_of(&archive[..cut]).is_err(), "cut at {cut}");
        }
    }

    #[test]
    fn invalid_utf8_is_no_text() {
        let mut archive = 1u32.to_be_bytes().to_vec();
        archive.extend(flavor(TEXT_UTI, &[0xc0, 0x80], &[]));
        assert_eq!(text_of(&archive).unwrap(), None);
    }
}
