//! UltraVNC's file transfer (RFB message 7, `rfbFileTransferMsg`), as the
//! UltraVNC server and libvncserver (x11vnc's `-ultrafilexfer`) serve it.
//! A 12-byte header both ways (the content type; its parameter in a
//! Windows machine's byte order, little-endian, the way UltraVNC never
//! swapped it; a size and a payload length big-endian), then the payload.
//! Written from UltraVNC's viewer and server and libvncserver's server
//! (GPL-3.0-or-later and GPL-2.0-or-later); every difference between the
//! two servers that a client meets is handled here:
//!
//! - permission is asked with an AbortFileTransfer carrying parameter 3
//!   (UltraVNC's own way, kept for its oldest servers) and answered with
//!   FileTransferAccess; libvncserver closes the connection on ANY message
//!   7 when file transfer is off, so nothing is sent until the user asks;
//! - libvncserver sends a refused download's header without the 4 bytes of
//!   the size's high half that UltraVNC sends;
//! - libvncserver's listing times are Unix seconds where UltraVNC's are
//!   FILETIMEs; its uploads take packets of at most 8192 bytes, so every
//!   packet sent is raw and that size;
//! - FileChecksums are never sent (UltraVNC drops the connection, and
//!   libvncserver reads past them), nor the commands neither server serves.

use std::collections::VecDeque;
use std::io::Read as _;
use std::time::{Duration, SystemTime};

use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::{Chunk, Download, FileError, Job, Listing, Part, RemoteEntry, Upload};

/// The message type, both ways.
pub(crate) const MESSAGE: u8 = 7;

/// The pseudo-encoding that asks an UltraVNC server for its file
/// transfer protocol version (it then takes UTF-8 names everywhere).
pub(crate) const PROTOCOL_VERSION_ENCODING: i32 = 0xFFFF_8002_u32 as i32;

const DIR_CONTENT_REQUEST: u8 = 1;
const DIR_PACKET: u8 = 2;
const FILE_TRANSFER_REQUEST: u8 = 3;
const FILE_HEADER: u8 = 4;
const FILE_PACKET: u8 = 5;
const END_OF_FILE: u8 = 6;
const ABORT: u8 = 7;
const FILE_TRANSFER_OFFER: u8 = 8;
const FILE_ACCEPT_HEADER: u8 = 9;
const COMMAND: u8 = 10;
const COMMAND_RETURN: u8 = 11;
const FILE_CHECKSUMS: u8 = 12;
const FILE_TRANSFER_ACCESS: u8 = 14;
const SESSION_START: u8 = 15;
const PROTOCOL_VERSION: u8 = 17;

/// Directory request parameters, and the flag of UTF-16 entries.
const DIR_CONTENT: u16 = 1;
const DRIVES_LIST: u16 = 2;
const UNICODE: u16 = 0x8000;
/// DirPacket parameters (the flag masked off).
const LISTING_END: u16 = 0;
const DRIVES: u16 = 3;
const DIR_INACCESSIBLE: u16 = 18;
/// Commands, and their answers.
const DIR_CREATE: u16 = 1;
const FILE_DELETE: u16 = 4;
const FILE_RENAME: u16 = 5;
const DIR_CREATED: u16 = 4;
const FILE_DELETED: u16 = 7;
const FILE_RENAMED: u16 = 8;
/// The permission request's parameter: this client's protocol version.
const ASK_ACCESS: u16 = 3;

/// "Refused", "failed", "cannot": the size of every negative answer.
const REFUSED: u32 = 0xFFFF_FFFF;

/// The longest payload taken (UltraVNC's viewer's bound).
const MAX_PAYLOAD: u32 = 100 * 1024 * 1024;
/// The bytes of one upload packet: what libvncserver inflates at most and
/// UltraVNC takes, raw.
const UPLOAD_PACKET: usize = 8192;
/// The largest a server's compressed packet may inflate to (its blocks
/// are 32768 at most; CHOSEN margin).
const MAX_INFLATED: u64 = 1024 * 1024;
/// How long a request may go unanswered (CHOSEN: a folder of thousands of
/// entries on a slow link answers well within it; a server that drops a
/// request it cannot serve answers never).
const ANSWER_WAIT: Duration = Duration::from_secs(30);
/// After this client cancels a download, packets already on the way are
/// dropped for this long (libvncserver says nothing more; UltraVNC
/// answers with an abort, which ends it earlier).
const CANCEL_DRAIN: Duration = Duration::from_secs(2);

/// Which server: the two differ where the wire cannot tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Server {
    /// Offered security type 17: UltraVNC itself.
    UltraVnc,
    /// Announced RFB 3.4 or 3.6, UltraVNC's old sign: libvncserver in
    /// practice (x11vnc's `-ultrafilexfer`).
    Other,
}

/// One message 7 from the server.
#[derive(Debug)]
pub(crate) struct Message {
    content: u8,
    param: u16,
    size: u32,
    payload: Vec<u8>,
    /// The high half of a file's size (FileHeader), when it came.
    size_high: Option<u32>,
}

/// Read a message 7 (its type byte already read).
pub(crate) async fn read<R: AsyncRead + Unpin>(reader: &mut R, server: Server) -> std::io::Result<Message> {
    let content = reader.read_u8().await?;
    let mut param = [0u8; 2];
    reader.read_exact(&mut param).await?;
    let param = u16::from_le_bytes(param);
    let size = reader.read_u32().await?;
    let length = reader.read_u32().await?;
    if length > MAX_PAYLOAD {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("a file transfer message of {length} bytes"),
        ));
    }
    let payload = crate::wire::bytes(reader, length as usize).await?;
    // The size's high half follows a FileHeader, but libvncserver leaves
    // it out of a refusal.
    let size_high = if content == FILE_HEADER && (size != REFUSED || server == Server::UltraVnc) {
        Some(reader.read_u32().await?)
    } else {
        None
    };
    Ok(Message { content, param, size, payload, size_high })
}

fn header(out: &mut Vec<u8>, content: u8, param: u16, size: u32, length: usize) {
    out.extend_from_slice(&[MESSAGE, content]);
    out.extend_from_slice(&param.to_le_bytes());
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(&(length as u32).to_be_bytes());
}

fn message(out: &mut Vec<u8>, content: u8, param: u16, size: u32, payload: &[u8]) {
    header(out, content, param, size, payload.len());
    out.extend_from_slice(payload);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    Unasked,
    Asked,
    Granted,
    Denied,
}

enum Running {
    Roots(oneshot::Sender<Result<Vec<String>, FileError>>),
    /// The folder's path once its first packet came.
    List { path: Option<String>, entries: Vec<RemoteEntry>, reply: oneshot::Sender<Result<Listing, FileError>> },
    Command { answer: u16, reply: oneshot::Sender<Result<(), FileError>> },
    Download(oneshot::Sender<Result<Download, FileError>>),
    Receiving(mpsc::UnboundedSender<Result<Chunk, FileError>>),
    Offered(oneshot::Sender<Result<Upload, FileError>>),
    Sending { data: mpsc::Receiver<Part>, done: oneshot::Sender<Result<(), FileError>> },
}

/// The file transfer of one connection.
pub(crate) struct Ultra {
    access: Access,
    /// The server's file transfer protocol version (2 until UltraVNC says
    /// otherwise).
    version: u16,
    waiting: VecDeque<Job>,
    running: Option<Running>,
    /// When the running request (or the permission) times out.
    deadline: Option<Instant>,
    /// Until then a cancelled download's packets are dropped.
    draining_until: Option<Instant>,
}

impl Ultra {
    pub(crate) fn new() -> Self {
        Self {
            access: Access::Unasked,
            version: 2,
            waiting: VecDeque::new(),
            running: None,
            deadline: None,
            draining_until: None,
        }
    }

    /// A request from the owner.
    pub(crate) fn job(&mut self, job: Job, out: &mut Vec<u8>) {
        if self.access == Access::Denied {
            job.fail(FileError::Denied);
            return;
        }
        self.waiting.push_back(job);
        self.next(out);
    }

    /// Start what waits, asking for permission first.
    fn next(&mut self, out: &mut Vec<u8>) {
        if self.running.is_some() || self.draining_until.is_some() {
            return;
        }
        match self.access {
            Access::Unasked if !self.waiting.is_empty() => {
                message(out, ABORT, ASK_ACCESS, 0, &[]);
                self.access = Access::Asked;
                self.deadline = Some(Instant::now() + ANSWER_WAIT);
            }
            Access::Granted => {
                // A job whose owner gave up is passed over.
                while let Some(job) = self.waiting.pop_front() {
                    if self.start(job, out) {
                        self.deadline = Some(Instant::now() + ANSWER_WAIT);
                        break;
                    }
                }
            }
            _ => {}
        }
    }

    /// Write a request; false when its owner is gone already.
    fn start(&mut self, job: Job, out: &mut Vec<u8>) -> bool {
        let running = match job {
            Job::Roots(reply) if !reply.is_closed() => {
                message(out, DIR_CONTENT_REQUEST, DRIVES_LIST, 0, &[]);
                Running::Roots(reply)
            }
            Job::List(mut path, reply) if !reply.is_closed() => {
                // A folder is asked for with its final backslash.
                if !path.ends_with('\\') {
                    path.push('\\');
                }
                let param = if self.version >= 4 { DIR_CONTENT | UNICODE } else { DIR_CONTENT };
                message(out, DIR_CONTENT_REQUEST, param, 0, path.as_bytes());
                Running::List { path: None, entries: Vec::new(), reply }
            }
            Job::CreateDir(path, reply) if !reply.is_closed() => {
                message(out, COMMAND, DIR_CREATE, 0, path.as_bytes());
                Running::Command { answer: DIR_CREATED, reply }
            }
            Job::Delete(path, reply) if !reply.is_closed() => {
                message(out, COMMAND, FILE_DELETE, 0, path.as_bytes());
                Running::Command { answer: FILE_DELETED, reply }
            }
            Job::Rename(from, to, reply) if !reply.is_closed() => {
                if from.contains('*') || to.contains('*') {
                    let _ = reply.send(Err(FileError::Refused("a name with * cannot be renamed here".into())));
                    return false;
                }
                message(out, COMMAND, FILE_RENAME, 0, format!("{from}*{to}").as_bytes());
                Running::Command { answer: FILE_RENAMED, reply }
            }
            // Compressed packets taken (size 1).
            Job::Download(path, reply) if !reply.is_closed() => {
                message(out, FILE_TRANSFER_REQUEST, 0, 1, path.as_bytes());
                Running::Download(reply)
            }
            Job::Upload { path, size, modified, started } if !started.is_closed() => {
                let stamp = super::stamp(modified.unwrap_or_else(SystemTime::now));
                let payload = format!("{path},{stamp}");
                header(out, FILE_TRANSFER_OFFER, 0, size as u32, payload.len());
                out.extend_from_slice(payload.as_bytes());
                out.extend_from_slice(&((size >> 32) as u32).to_be_bytes());
                Running::Offered(started)
            }
            _ => return false,
        };
        self.running = Some(running);
        true
    }

    /// The running request is over.
    fn done(&mut self, out: &mut Vec<u8>) {
        self.running = None;
        self.deadline = None;
        self.next(out);
    }

    /// A message 7 from the server.
    pub(crate) fn message(&mut self, msg: Message, out: &mut Vec<u8>) {
        match msg.content {
            PROTOCOL_VERSION => self.version = msg.param,
            // Asked before every upload into a file left from an earlier
            // try; this client never sends the blocks to skip.
            FILE_CHECKSUMS => {}
            FILE_TRANSFER_ACCESS => {
                if self.access != Access::Asked {
                    return;
                }
                self.deadline = None;
                if msg.size == REFUSED {
                    self.deny(FileError::Denied);
                } else {
                    self.access = Access::Granted;
                    if self.version >= 3 {
                        message(out, SESSION_START, 0, 0, &[]);
                    }
                    self.next(out);
                }
            }
            ABORT => {
                if self.access == Access::Asked {
                    // The answer of an UltraVNC server from before 2006
                    // (its protocol 1, which this client does not speak).
                    self.deadline = None;
                    self.deny(FileError::Refused("the server's file transfer is too old for this client".into()));
                } else if self.draining_until.take().is_some() {
                    self.next(out);
                } else {
                    match self.running.take() {
                        Some(Running::Receiving(chunks)) => {
                            let _ = chunks.send(Err(FileError::Refused("the server stopped sending the file".into())));
                        }
                        Some(Running::Sending { done, .. }) => {
                            let _ = done.send(Err(FileError::Refused("the server stopped taking the file".into())));
                        }
                        other => self.running = other,
                    }
                    if self.running.is_none() {
                        self.done(out);
                    }
                }
            }
            DIR_PACKET => self.dir_packet(msg, out),
            FILE_HEADER => self.file_header(msg, out),
            FILE_PACKET => self.file_packet(msg, out),
            END_OF_FILE => {
                if self.draining_until.take().is_some() {
                    self.next(out);
                } else if let Some(Running::Receiving(chunks)) = &self.running {
                    let _ = chunks.send(Ok(Chunk::End { modified: None }));
                    self.done(out);
                }
            }
            FILE_ACCEPT_HEADER => {
                if let Some(Running::Offered(started)) = self.running.take() {
                    if msg.size != 0 {
                        let _ = started.send(Err(FileError::Refused("the server did not take the file".into())));
                        self.done(out);
                        return;
                    }
                    let (data_tx, data) = mpsc::channel(4);
                    let (done_tx, done) = oneshot::channel();
                    if started.send(Ok(Upload { data: Some(data_tx), done })).is_err() {
                        // Nobody to send the bytes: abandoned (UltraVNC
                        // removes what it opened).
                        message(out, ABORT, ASK_ACCESS, 0, &[]);
                        self.done(out);
                        return;
                    }
                    // The bytes come at the owner's pace.
                    self.deadline = None;
                    self.running = Some(Running::Sending { data, done: done_tx });
                }
            }
            COMMAND_RETURN => {
                if let Some(Running::Command { answer, .. }) = &self.running
                    && *answer == msg.param
                    && let Some(Running::Command { reply, .. }) = self.running.take()
                {
                    let _ = reply.send(if msg.size == 0 {
                        Ok(())
                    } else {
                        Err(FileError::Refused("the server could not do it".into()))
                    });
                    self.done(out);
                }
            }
            other => tracing::debug!(content = other, "vnc: an unexpected file transfer message"),
        }
    }

    /// Every request fails with `error`, and so does every later one.
    fn deny(&mut self, error: FileError) {
        self.access = Access::Denied;
        for job in self.waiting.drain(..) {
            job.fail(error.clone());
        }
    }

    fn dir_packet(&mut self, msg: Message, out: &mut Vec<u8>) {
        let kind = msg.param & !UNICODE;
        match &mut self.running {
            Some(Running::Roots(_)) => {
                let Some(Running::Roots(reply)) = self.running.take() else { unreachable!() };
                let drives = if kind == DRIVES {
                    Ok(msg
                        .payload
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .filter(|d| d[0].is_ascii_alphabetic() && d[1] == b':')
                        .map(|d| format!("{}:\\", char::from(d[0])))
                        .collect())
                } else {
                    Err(FileError::Refused("the server did not list its drives".into()))
                };
                let _ = reply.send(drives);
                self.done(out);
            }
            Some(Running::List { path, entries, .. }) => {
                if path.is_none() {
                    // The first packet names the folder; an empty one, or
                    // UltraVNC's "inaccessible", says it cannot be read.
                    if msg.payload.is_empty() || kind == DIR_INACCESSIBLE {
                        let Some(Running::List { reply, .. }) = self.running.take() else { unreachable!() };
                        let _ = reply.send(Err(FileError::Refused("the folder cannot be read".into())));
                        self.done(out);
                    } else {
                        *path = Some(text(&msg.payload, msg.param & UNICODE != 0));
                    }
                } else if kind == LISTING_END && msg.payload.is_empty() {
                    let Some(Running::List { path, entries, reply }) = self.running.take() else { unreachable!() };
                    let _ = reply.send(Ok(Listing { path: path.unwrap_or_default(), entries }));
                    self.done(out);
                } else if let Some(entry) = entry(&msg.payload, msg.param & UNICODE != 0) {
                    entries.push(entry);
                }
                if self.running.is_some() {
                    self.deadline = Some(Instant::now() + ANSWER_WAIT);
                }
            }
            _ => {}
        }
    }

    fn file_header(&mut self, msg: Message, out: &mut Vec<u8>) {
        let Some(Running::Download(reply)) = self.running.take() else {
            return;
        };
        if msg.size == REFUSED && msg.size_high.is_none_or(|high| high == REFUSED) {
            let _ = reply.send(Err(FileError::Refused("the server cannot send that file".into())));
            self.done(out);
            return;
        }
        let size = u64::from(msg.size_high.unwrap_or(0)) << 32 | u64::from(msg.size);
        // "<name>,MM/DD/YYYY HH:MM", the time in UTC.
        let modified = msg
            .payload
            .iter()
            .rposition(|b| *b == b',')
            .and_then(|at| std::str::from_utf8(&msg.payload[at + 1..]).ok())
            .and_then(super::parse_stamp);
        let (chunks_tx, chunks) = mpsc::unbounded_channel();
        if reply.send(Ok(Download { size: Some(size), modified, chunks })).is_err() {
            message(out, FILE_HEADER, 0, REFUSED, &[]);
            self.done(out);
            return;
        }
        // Go on: the size echoed, as UltraVNC's viewer does.
        message(out, FILE_HEADER, 0, msg.size, &[]);
        self.running = Some(Running::Receiving(chunks_tx));
        self.deadline = Some(Instant::now() + ANSWER_WAIT);
    }

    fn file_packet(&mut self, msg: Message, out: &mut Vec<u8>) {
        let Some(Running::Receiving(chunks)) = &self.running else {
            return;
        };
        let data = match msg.size {
            0 => Ok(msg.payload),
            // Skipped blocks only ever follow checksums this client
            // never sends.
            2 => Err(FileError::Refused("the server skipped blocks this client never offered".into())),
            // One zlib stream per packet.
            _ => {
                let mut inflated = Vec::new();
                match flate2::read::ZlibDecoder::new(&msg.payload[..]).take(MAX_INFLATED).read_to_end(&mut inflated) {
                    Ok(_) => Ok(inflated),
                    Err(e) => Err(FileError::Refused(format!("a packet that does not inflate ({e})"))),
                }
            }
        };
        let failed = data.is_err();
        let gone = chunks.send(data.map(Chunk::Data)).is_err();
        if failed || gone {
            // Cancelled here: told, and what is already on the way dropped.
            message(out, ABORT, ASK_ACCESS, 0, &[]);
            self.running = None;
            self.deadline = None;
            self.draining_until = Some(Instant::now() + CANCEL_DRAIN);
        } else {
            self.deadline = Some(Instant::now() + ANSWER_WAIT);
        }
    }

    /// Whether an upload waits for the owner's bytes.
    pub(crate) fn sending(&self) -> bool {
        matches!(self.running, Some(Running::Sending { .. }))
    }

    /// The owner's next bytes (`None`: no more), while [`Self::sending`].
    pub(crate) async fn next_bytes(&mut self) -> Option<Part> {
        match &mut self.running {
            Some(Running::Sending { data, .. }) => data.recv().await,
            _ => std::future::pending().await,
        }
    }

    /// What [`Self::next_bytes`] answered: packets, or the end.
    pub(crate) fn bytes(&mut self, bytes: Option<Part>, out: &mut Vec<u8>) {
        let Some(Running::Sending { done, .. }) = &self.running else {
            return;
        };
        match bytes {
            Some(Part::Bytes(bytes)) if !done.is_closed() => {
                for packet in bytes.chunks(UPLOAD_PACKET) {
                    message(out, FILE_PACKET, 0, 0, packet);
                }
            }
            // Every byte sent: the file is closed there (no answer comes).
            Some(Part::End) if !done.is_closed() => {
                message(out, END_OF_FILE, 0, 0, &[]);
                if let Some(Running::Sending { done, .. }) = self.running.take() {
                    let _ = done.send(Ok(()));
                }
                self.done(out);
            }
            // Abandoned: UltraVNC removes the partial file.
            _ => {
                message(out, ABORT, ASK_ACCESS, 0, &[]);
                self.done(out);
            }
        }
    }

    /// When the loop should call [`Self::tick`].
    pub(crate) fn deadline(&self) -> Option<Instant> {
        match (self.deadline, self.draining_until) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub(crate) fn tick(&mut self, out: &mut Vec<u8>) {
        let now = Instant::now();
        if self.draining_until.is_some_and(|until| until <= now) {
            self.draining_until = None;
            self.next(out);
        }
        if !self.deadline.is_some_and(|at| at <= now) {
            return;
        }
        self.deadline = None;
        if self.access == Access::Asked {
            // No answer to the permission: asked again with the next
            // request.
            self.access = Access::Unasked;
            for job in self.waiting.drain(..) {
                job.fail(FileError::Timeout);
            }
            return;
        }
        match self.running.take() {
            Some(Running::Roots(r)) => drop(r.send(Err(FileError::Timeout))),
            Some(Running::List { reply, .. }) => drop(reply.send(Err(FileError::Timeout))),
            Some(Running::Command { reply, .. }) => drop(reply.send(Err(FileError::Timeout))),
            Some(Running::Download(r)) => drop(r.send(Err(FileError::Timeout))),
            Some(Running::Receiving(chunks)) => drop(chunks.send(Err(FileError::Timeout))),
            Some(Running::Offered(r)) => drop(r.send(Err(FileError::Timeout))),
            sending @ Some(Running::Sending { .. }) => self.running = sending,
            None => {}
        }
        if self.running.is_none() {
            self.next(out);
        }
    }
}

/// A name as the server sent it: UTF-16LE in UltraVNC's wide form, else
/// UTF-8 where it is (libvncserver passes Linux names through) and Latin-1
/// where it is not; up to the first NUL.
fn text(bytes: &[u8], wide: bool) -> String {
    if wide {
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|u| u16::from_le_bytes(*u)).take_while(|u| *u != 0).collect();
        String::from_utf16_lossy(&units)
    } else {
        let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
        crate::wire::latin1_or_utf8(&bytes[..end])
    }
}

/// Seconds between 1601-01-01 and 1970-01-01.
const FILETIME_EPOCH: u64 = 11_644_473_600;

/// One directory entry: a prefix of Windows' WIN32_FIND_DATA, little-
/// endian, the name from byte 44. `None` for `.`, `..`, and anything that
/// is not a plain name.
fn entry(payload: &[u8], wide: bool) -> Option<RemoteEntry> {
    if payload.len() < 45 || payload.len() > if wide { 592 } else { 324 } {
        return None;
    }
    let le = |at: usize| u32::from_le_bytes(payload[at..at + 4].try_into().expect("4 bytes"));
    let attributes = le(0);
    let (write_low, write_high) = (le(20), le(24));
    let size = u64::from(le(28)) << 32 | u64::from(le(32));
    let name = text(&payload[44..], wide);
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
        return None;
    }
    // libvncserver puts Unix seconds in the low half; a FILETIME later
    // than 1601 has a high half.
    let modified = match (write_high, write_low) {
        (0, 0) => None,
        (0, seconds) => Some(super::unix_time(u64::from(seconds))),
        (high, low) => {
            let seconds = (u64::from(high) << 32 | u64::from(low)) / 10_000_000;
            seconds.checked_sub(FILETIME_EPOCH).map(super::unix_time)
        }
    };
    Some(RemoteEntry { name, is_dir: attributes & 0x10 != 0, size, modified })
}

#[cfg(test)]
mod tests {
    use super::*;

    type DrivesReply = oneshot::Receiver<Result<Vec<String>, FileError>>;

    fn granted() -> (Ultra, Vec<u8>, DrivesReply) {
        let mut ultra = Ultra::new();
        let (tx, rx) = oneshot::channel();
        let mut out = Vec::new();
        ultra.job(Job::Roots(tx), &mut out);
        // The permission asked first: AbortFileTransfer, parameter 3 LE.
        assert_eq!(out, [7, 7, 3, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.clear();
        ultra.message(Message { content: FILE_TRANSFER_ACCESS, param: 0, size: 1, payload: vec![], size_high: None }, &mut out);
        (ultra, out, rx)
    }

    fn find_data(name: &str, attributes: u32, size: u64, write: (u32, u32)) -> Vec<u8> {
        let mut p = vec![0u8; 44];
        p[..4].copy_from_slice(&attributes.to_le_bytes());
        p[20..24].copy_from_slice(&write.0.to_le_bytes());
        p[24..28].copy_from_slice(&write.1.to_le_bytes());
        p[28..32].copy_from_slice(&((size >> 32) as u32).to_le_bytes());
        p[32..36].copy_from_slice(&(size as u32).to_le_bytes());
        p.extend_from_slice(name.as_bytes());
        p.extend_from_slice(&[0, 0]);
        p
    }

    #[test]
    fn entries_read_both_servers_times_and_skip_what_is_not_a_name() {
        // libvncserver: Unix seconds in the low half.
        let e = entry(&find_data("notes.txt", 0x80, 5, (1_700_000_000, 0)), false).unwrap();
        assert_eq!(e, RemoteEntry { name: "notes.txt".into(), is_dir: false, size: 5, modified: Some(super::super::unix_time(1_700_000_000)) });
        // UltraVNC: a FILETIME (2023-11-14 22:13:20 UTC) and 64-bit size.
        let filetime = (1_700_000_000 + FILETIME_EPOCH) * 10_000_000;
        let e = entry(&find_data("big", 0x10, 5 << 32, (filetime as u32, (filetime >> 32) as u32)), false).unwrap();
        assert!(e.is_dir);
        assert_eq!(e.size, 5 << 32);
        assert_eq!(e.modified, Some(super::super::unix_time(1_700_000_000)));
        for name in ["..", ".", "a\\b", "a/b"] {
            assert!(entry(&find_data(name, 0x10, 0, (0, 0)), false).is_none(), "{name}");
        }
        // The wide form.
        let mut wide = vec![0u8; 44];
        wide[0] = 0x20;
        for unit in "çã".encode_utf16().chain([0]) {
            wide.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(entry(&wide, true).unwrap().name, "çã");
    }

    #[test]
    fn a_listing_is_its_header_its_entries_and_an_empty_end() {
        let (mut ultra, mut out, mut drives) = granted();
        // The drives job ran right after the grant.
        assert_eq!(out, [7, 1, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        out.clear();
        ultra.message(Message { content: DIR_PACKET, param: DRIVES, size: 0, payload: b"C:l\0\0".to_vec(), size_high: None }, &mut out);
        assert_eq!(drives.try_recv().unwrap().unwrap(), ["C:\\"]);
        let (tx, mut rx) = oneshot::channel();
        ultra.job(Job::List("C:\\home\\".into(), tx), &mut out);
        assert_eq!(&out[..12], &[7, 1, 1, 0, 0, 0, 0, 0, 0, 0, 0, 8]);
        assert_eq!(&out[12..], b"C:\\home\\");
        out.clear();
        for (param, payload) in [
            (1, b"C:\\home\\".to_vec()),
            (1, find_data("..", 0x10, 0, (0, 0))),
            (1, find_data("u", 0x10, 0, (1, 0))),
            (0, vec![]),
        ] {
            ultra.message(Message { content: DIR_PACKET, param, size: 0, payload, size_high: None }, &mut out);
        }
        let listing = rx.try_recv().unwrap().unwrap();
        assert_eq!(listing.path, "C:\\home\\");
        assert_eq!(listing.entries.len(), 1);
        assert_eq!(listing.entries[0].name, "u");
    }

    #[test]
    fn a_refused_download_reads_without_the_high_half_from_libvncserver() {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
            let mut wire = vec![FILE_HEADER, 0, 0];
            wire.extend_from_slice(&REFUSED.to_be_bytes());
            wire.extend_from_slice(&3u32.to_be_bytes());
            wire.extend_from_slice(b"C:x");
            wire.push(99);
            let mut r = &wire[..];
            let msg = read(&mut r, Server::Other).await.unwrap();
            assert_eq!(msg.size_high, None);
            assert_eq!(r, [99]);
            let mut wire_ultra = wire[..wire.len() - 1].to_vec();
            wire_ultra.extend_from_slice(&REFUSED.to_be_bytes());
            let msg = read(&mut &wire_ultra[..], Server::UltraVnc).await.unwrap();
            assert_eq!(msg.size_high, Some(REFUSED));
        });
    }

    #[test]
    fn an_upload_is_offered_with_its_utc_time_and_sent_in_packets_of_8192() {
        let (mut ultra, mut out, _drives) = granted();
        ultra.message(Message { content: DIR_PACKET, param: DRIVES, size: 0, payload: vec![], size_high: None }, &mut out);
        out.clear();
        let (tx, mut rx) = oneshot::channel();
        let when = super::super::unix_time(1_700_000_000);
        ultra.job(Job::Upload { path: "C:\\tmp\\f".into(), size: 10_000, modified: Some(when), started: tx }, &mut out);
        let offer = b"C:\\tmp\\f,11/14/2023 22:13";
        assert_eq!(&out[..12], &[7, 8, 0, 0, 0, 0, 0x27, 0x10, 0, 0, 0, offer.len() as u8]);
        assert_eq!(&out[12..12 + offer.len()], offer);
        assert_eq!(&out[12 + offer.len()..], &[0, 0, 0, 0]);
        out.clear();
        ultra.message(Message { content: FILE_ACCEPT_HEADER, param: 0, size: 0, payload: vec![], size_high: None }, &mut out);
        let upload = rx.try_recv().unwrap().unwrap();
        assert!(ultra.sending());
        ultra.bytes(Some(Part::Bytes(vec![1; 10_000])), &mut out);
        assert_eq!(out.len(), 12 + 8192 + 12 + (10_000 - 8192));
        assert_eq!(&out[8..12], &8192u32.to_be_bytes());
        out.clear();
        let done = upload.done;
        ultra.bytes(Some(Part::End), &mut out);
        assert_eq!(out, [7, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        drop(done);
        drop(upload.data);
    }

    #[test]
    fn a_server_that_refuses_file_transfer_fails_every_request() {
        let mut ultra = Ultra::new();
        let mut out = Vec::new();
        let (tx, mut rx) = oneshot::channel();
        ultra.job(Job::Roots(tx), &mut out);
        ultra.message(Message { content: FILE_TRANSFER_ACCESS, param: 0, size: REFUSED, payload: vec![], size_high: None }, &mut out);
        assert_eq!(rx.try_recv().unwrap(), Err(FileError::Denied));
        let (tx, mut rx) = oneshot::channel();
        out.clear();
        ultra.job(Job::Roots(tx), &mut out);
        assert!(out.is_empty());
        assert_eq!(rx.try_recv().unwrap(), Err(FileError::Denied));
    }
}
