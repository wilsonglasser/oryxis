//! The Extended Clipboard (rfbproto 7.7.27, pseudo-encoding 0xC0A1E5CE):
//! UTF-8 text in place of Latin-1, announced (notify), asked for (request)
//! and handed over (provide, through a zlib stream of its own each time).
//! A cut-text message with a NEGATIVE length carries it, both ways.

use flate2::{Compress, Compression, FlushCompress};

pub(crate) const TEXT: u32 = 1;
pub(crate) const CAPS: u32 = 1 << 24;
pub(crate) const REQUEST: u32 = 1 << 25;
pub(crate) const PEEK: u32 = 1 << 26;
pub(crate) const NOTIFY: u32 = 1 << 27;
pub(crate) const PROVIDE: u32 = 1 << 28;

/// What a server's extended message says.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Message {
    /// Its capabilities: the actions it takes.
    Caps(u32),
    /// It has text on its clipboard.
    Notify { text: bool },
    /// It wants this side's text.
    Request { text: bool },
    /// It asks what this side has.
    Peek,
    /// Its text (UTF-8, CRLF line ends, NUL ended), `None` when it
    /// provided none.
    Provide(Option<String>),
}

/// Read an extended message's payload (the bytes after the negative
/// length), inflating a provide with no more than `cap` bytes out.
pub(crate) fn parse(payload: &[u8], cap: usize) -> Result<Message, String> {
    let flags = u32::from_be_bytes(payload.get(..4).ok_or("an extended clipboard message too short")?.try_into().unwrap());
    let text = flags & TEXT != 0;
    if flags & CAPS != 0 {
        return Ok(Message::Caps(flags));
    }
    if flags & PROVIDE != 0 {
        if !text {
            return Ok(Message::Provide(None));
        }
        // A zlib stream of its own: for each format, in bit order, a u32
        // size then that many bytes. Text is the first format.
        let mut inflate = crate::decode::inflate::Inflate::default();
        let data = inflate.chunk(&payload[4..], cap.saturating_add(4))?;
        let size = u32::from_be_bytes(data.get(..4).ok_or("an extended clipboard provide too short")?.try_into().unwrap()) as usize;
        let bytes = data.get(4..4 + size).ok_or("an extended clipboard provide shorter than it says")?;
        let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
        return Ok(Message::Provide(Some(String::from_utf8_lossy(bytes).replace("\r\n", "\n"))));
    }
    if flags & REQUEST != 0 {
        return Ok(Message::Request { text });
    }
    if flags & PEEK != 0 {
        return Ok(Message::Peek);
    }
    if flags & NOTIFY != 0 {
        return Ok(Message::Notify { text });
    }
    Err(format!("an extended clipboard message with flags {flags:#x}"))
}

/// A ClientCutText carrying an extended payload (negative length).
fn message(out: &mut Vec<u8>, payload: &[u8]) {
    out.extend_from_slice(&[6, 0, 0, 0]);
    out.extend_from_slice(&(-(payload.len() as i32)).to_be_bytes());
    out.extend_from_slice(payload);
}

/// This side's capabilities: text, up to `max` bytes, and every action.
pub(crate) fn caps(out: &mut Vec<u8>, max: u32) {
    let mut payload = (CAPS | REQUEST | PEEK | NOTIFY | PROVIDE | TEXT).to_be_bytes().to_vec();
    payload.extend_from_slice(&max.to_be_bytes());
    message(out, &payload);
}

/// "This side has text" (or nothing).
pub(crate) fn notify(out: &mut Vec<u8>, have_text: bool) {
    message(out, &(NOTIFY | if have_text { TEXT } else { 0 }).to_be_bytes());
}

/// "Send your text."
pub(crate) fn request(out: &mut Vec<u8>) {
    message(out, &(REQUEST | TEXT).to_be_bytes());
}

/// This side's text, in a zlib stream of its own: UTF-8 with CRLF line
/// ends and a NUL at the end.
pub(crate) fn provide(out: &mut Vec<u8>, text: &str) {
    let mut bytes = text.replace("\r\n", "\n").replace('\n', "\r\n").into_bytes();
    bytes.push(0);
    let mut raw = (bytes.len() as u32).to_be_bytes().to_vec();
    raw.extend_from_slice(&bytes);
    let mut compressor = Compress::new(Compression::default(), true);
    let mut compressed = Vec::with_capacity(raw.len() / 2 + 64);
    loop {
        compressed.reserve(raw.len() + 64);
        let before = compressor.total_in() as usize;
        let status = compressor
            .compress_vec(&raw[before..], &mut compressed, FlushCompress::Finish)
            .expect("deflate into a growing buffer");
        if status == flate2::Status::StreamEnd {
            break;
        }
    }
    let mut payload = (PROVIDE | TEXT).to_be_bytes().to_vec();
    payload.extend_from_slice(&compressed);
    message(out, &payload);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The payload of a message this side wrote (after type, padding and
    /// the negative length).
    fn payload(out: &[u8]) -> &[u8] {
        let len = i32::from_be_bytes(out[4..8].try_into().unwrap());
        assert!(len < 0, "an extended message has a negative length");
        &out[8..8 + len.unsigned_abs() as usize]
    }

    #[test]
    fn a_provide_carries_utf8_with_crlf_and_reads_back() {
        let mut out = Vec::new();
        provide(&mut out, "olá\nмир");
        // A server reads it as this side reads one.
        assert_eq!(parse(payload(&out), 1024).unwrap(), Message::Provide(Some("olá\nмир".into())));
    }

    #[test]
    fn the_actions_are_told_apart() {
        let mut out = Vec::new();
        notify(&mut out, true);
        assert_eq!(parse(payload(&out), 64).unwrap(), Message::Notify { text: true });
        out.clear();
        request(&mut out);
        assert_eq!(parse(payload(&out), 64).unwrap(), Message::Request { text: true });
        out.clear();
        caps(&mut out, 1000);
        assert!(matches!(parse(payload(&out), 64).unwrap(), Message::Caps(flags) if flags & PROVIDE != 0));
    }

    #[test]
    fn a_provide_past_the_cap_is_refused() {
        let mut out = Vec::new();
        provide(&mut out, &"x".repeat(10_000));
        assert!(parse(payload(&out), 1_000).is_err());
    }
}
