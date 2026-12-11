//! TightVNC 1.x's file transfer: plain RFB messages 130 to 136, announced
//! as capabilities of the Tight security type (vendor `TGHT`), as
//! libvncserver serves it (paths from `/` under its root) and TightVNC 1.3
//! for Windows (Windows paths, drives listed for an empty path). Written
//! from the wire description: libvncserver's implementation is
//! GPL-2.0-only and is not ported. No delete and no rename exist; a new
//! folder has no answer (it is checked by listing its parent); an upload
//! has none either unless it fails, and a download says its file's time
//! only at its end.
//!
//! Where the two servers differ on the wire: libvncserver follows a
//! FileDownloadFailed's reason with one byte more, reads an upload's final
//! time little-endian where TightVNC 1.3 reads it big-endian. libvncserver
//! answers the ServerIdentity pseudo-encoding; TightVNC 1.3 does not.

use std::collections::VecDeque;
use std::time::{Duration, SystemTime};

use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::{Chunk, Download, FileError, Job, Listing, Part, RemoteEntry, Upload};

/// Server messages.
pub(crate) const LIST_DATA: u8 = 130;
pub(crate) const DOWNLOAD_DATA: u8 = 131;
pub(crate) const UPLOAD_CANCEL: u8 = 132;
pub(crate) const DOWNLOAD_FAILED: u8 = 133;
/// Client messages.
const LIST_REQUEST: u8 = 130;
const DOWNLOAD_REQUEST: u8 = 131;
const UPLOAD_REQUEST: u8 = 132;
const UPLOAD_DATA: u8 = 133;
const DOWNLOAD_CANCEL: u8 = 134;
const UPLOAD_FAILED: u8 = 135;
const CREATE_DIR: u8 = 136;

/// The capabilities a server announces for it (server messages, then
/// client messages): code, vendor, name.
pub(crate) const SERVER_CAPS: [(u32, &[u8; 4], &[u8; 8]); 4] = [
    (130, b"TGHT", b"FTS_LSDT"),
    (131, b"TGHT", b"FTS_DNDT"),
    (132, b"TGHT", b"FTS_UPCN"),
    (133, b"TGHT", b"FTS_DNFL"),
];
pub(crate) const CLIENT_CAPS: [(u32, &[u8; 4], &[u8; 8]); 6] = [
    (130, b"TGHT", b"FTC_LSRQ"),
    (131, b"TGHT", b"FTC_DNRQ"),
    (132, b"TGHT", b"FTC_UPRQ"),
    (133, b"TGHT", b"FTC_UPDT"),
    (134, b"TGHT", b"FTC_DNCN"),
    (135, b"TGHT", b"FTC_UPFL"),
];

/// A list's "the folder cannot be read".
const LIST_FAILED: u8 = 0x80;
/// A list entry's size for a folder.
const DIRECTORY: u32 = 0xFFFF_FFFF;
/// One upload block (TightVNC 1.3's viewer's; the field allows 65535).
const UPLOAD_BLOCK: usize = 8192;
/// The longest path each server takes (libvncserver: under 4096, and a
/// folder's under 4095 or it closes the connection; TightVNC 1.3: 255).
const MAX_PATH_UNIX: usize = 4094;
const MAX_PATH_WINDOWS: usize = 255;
/// How long a request may go unanswered (CHOSEN, as UltraVNC's).
const ANSWER_WAIT: Duration = Duration::from_secs(30);
/// After a cancel, what is on the way is dropped for this long (neither
/// server answers a cancel).
const CANCEL_DRAIN: Duration = Duration::from_secs(2);

/// One server message of the protocol.
#[derive(Debug)]
pub(crate) enum Message {
    List { failed: bool, entries: Vec<RemoteEntry> },
    Data(Vec<u8>),
    /// The download's end, with its file's time (Unix seconds).
    DownloadEnd(u32),
    UploadCancel(String),
    DownloadFailed(String),
}

fn invalid(what: String) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, what)
}

async fn reason<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<String> {
    crate::wire::skip(reader, 1).await?;
    let length = reader.read_u16().await?;
    let bytes = crate::wire::bytes(reader, usize::from(length)).await?;
    Ok(crate::wire::latin1_or_utf8(&bytes))
}

/// Read a message of type `kind` (one of the four, already read);
/// `libvnc` when the server is libvncserver (its failed download carries
/// one more byte).
pub(crate) async fn read<R: AsyncRead + Unpin>(reader: &mut R, kind: u8, libvnc: bool) -> std::io::Result<Message> {
    match kind {
        LIST_DATA => {
            let flags = reader.read_u8().await?;
            let count = usize::from(reader.read_u16().await?);
            let names_size = usize::from(reader.read_u16().await?);
            let compressed = usize::from(reader.read_u16().await?);
            if compressed != names_size {
                return Err(invalid("a compressed file list, which no TightVNC server defines".into()));
            }
            let sizes = crate::wire::bytes(reader, count * 8).await?;
            let names = crate::wire::bytes(reader, names_size).await?;
            let failed = flags & LIST_FAILED != 0;
            let mut entries = Vec::with_capacity(count);
            let mut names = names.split(|b| *b == 0);
            for record in sizes.as_chunks::<8>().0 {
                let name = names.next().ok_or_else(|| invalid("a file list with fewer names than entries".into()))?;
                let size = u32::from_be_bytes(record[..4].try_into().expect("4 bytes"));
                let time = u32::from_be_bytes(record[4..].try_into().expect("4 bytes"));
                let name = crate::wire::latin1_or_utf8(name);
                if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
                    continue;
                }
                let is_dir = size == DIRECTORY;
                entries.push(RemoteEntry {
                    name,
                    is_dir,
                    size: if is_dir { 0 } else { u64::from(size) },
                    modified: (time != 0).then(|| super::unix_time(u64::from(time))),
                });
            }
            Ok(Message::List { failed, entries })
        }
        DOWNLOAD_DATA => {
            let level = reader.read_u8().await?;
            let real = reader.read_u16().await?;
            let compressed = reader.read_u16().await?;
            if real == 0 && compressed == 0 {
                // The time in the server's own byte order: little-endian on
                // every server there is.
                let mut time = [0u8; 4];
                reader.read_exact(&mut time).await?;
                return Ok(Message::DownloadEnd(u32::from_le_bytes(time)));
            }
            if level != 0 || real != compressed {
                return Err(invalid("a compressed download block, which no TightVNC 1.x server sends".into()));
            }
            Ok(Message::Data(crate::wire::bytes(reader, usize::from(compressed)).await?))
        }
        UPLOAD_CANCEL => Ok(Message::UploadCancel(reason(reader).await?)),
        DOWNLOAD_FAILED => {
            let why = reason(reader).await?;
            if libvnc {
                crate::wire::skip(reader, 1).await?;
            }
            Ok(Message::DownloadFailed(why))
        }
        other => Err(invalid(format!("TightVNC file transfer message {other}"))),
    }
}

fn request(out: &mut Vec<u8>, kind: u8, path: &[u8]) {
    out.extend_from_slice(&[kind, 0]);
    out.extend_from_slice(&(path.len() as u16).to_be_bytes());
    if kind == DOWNLOAD_REQUEST || kind == UPLOAD_REQUEST {
        // The position: from the start, the only one either server takes.
        out.extend_from_slice(&0u32.to_be_bytes());
    }
    out.extend_from_slice(path);
}

/// A cancel or failure with its reason (an empty one is ignored by
/// libvncserver).
fn with_reason(out: &mut Vec<u8>, kind: u8, why: &str) {
    out.extend_from_slice(&[kind, 0]);
    out.extend_from_slice(&(why.len() as u16).to_be_bytes());
    out.extend_from_slice(why.as_bytes());
}

enum Running {
    Roots(oneshot::Sender<Result<Vec<String>, FileError>>),
    List { path: String, reply: oneshot::Sender<Result<Listing, FileError>> },
    /// A folder was asked for and its parent listed: it is there or not.
    MadeDir { name: String, reply: oneshot::Sender<Result<(), FileError>> },
    Receiving(mpsc::UnboundedSender<Result<Chunk, FileError>>),
    Sending { data: mpsc::Receiver<Part>, done: oneshot::Sender<Result<(), FileError>> },
}

/// The file transfer of one connection.
pub(crate) struct Tight1 {
    /// libvncserver's dialect (Unix paths, its byte orders); TightVNC 1.3's
    /// otherwise.
    unix: bool,
    waiting: VecDeque<Job>,
    running: Option<Running>,
    deadline: Option<Instant>,
    draining_until: Option<Instant>,
}

impl Tight1 {
    pub(crate) fn new() -> Self {
        Self { unix: true, waiting: VecDeque::new(), running: None, deadline: None, draining_until: None }
    }

    /// The server turned out to be (or not to be) libvncserver.
    pub(crate) fn set_unix(&mut self, unix: bool) {
        self.unix = unix;
    }

    fn separator(&self) -> char {
        if self.unix { '/' } else { '\\' }
    }

    pub(crate) fn job(&mut self, job: Job, out: &mut Vec<u8>) {
        self.waiting.push_back(job);
        self.next(out);
    }

    fn next(&mut self, out: &mut Vec<u8>) {
        while self.running.is_none() && self.draining_until.is_none() {
            let Some(job) = self.waiting.pop_front() else { return };
            self.start(job, out);
        }
    }

    fn too_long(&self, path: &str) -> bool {
        path.is_empty() || path.len() > if self.unix { MAX_PATH_UNIX } else { MAX_PATH_WINDOWS }
    }

    fn start(&mut self, job: Job, out: &mut Vec<u8>) {
        let long = || FileError::Refused("the path is longer than the server takes".into());
        let running = match job {
            // libvncserver's tree starts at its root.
            Job::Roots(reply) if self.unix => {
                let _ = reply.send(Ok(vec!["/".into()]));
                return;
            }
            // TightVNC 1.3 lists its drives for an empty path.
            Job::Roots(reply) => {
                request(out, LIST_REQUEST, b"");
                Running::Roots(reply)
            }
            Job::List(path, reply) => {
                if self.too_long(&path) {
                    let _ = reply.send(Err(long()));
                    return;
                }
                request(out, LIST_REQUEST, path.as_bytes());
                Running::List { path, reply }
            }
            Job::CreateDir(path, reply) => {
                let separator = self.separator();
                let trimmed = path.trim_end_matches(separator);
                let Some((parent, name)) = trimmed.rsplit_once(separator).filter(|(_, name)| !name.is_empty()) else {
                    let _ = reply.send(Err(FileError::Refused("not a folder's path".into())));
                    return;
                };
                if self.too_long(trimmed) {
                    let _ = reply.send(Err(long()));
                    return;
                }
                let parent = if parent.is_empty() { separator.to_string() } else { parent.to_string() };
                with_reason(out, CREATE_DIR, trimmed);
                request(out, LIST_REQUEST, parent.as_bytes());
                Running::MadeDir { name: name.to_owned(), reply }
            }
            Job::Delete(_, reply) | Job::Rename(_, _, reply) => {
                let _ = reply.send(Err(FileError::Unsupported));
                return;
            }
            Job::Download(path, reply) => {
                if self.too_long(&path) {
                    let _ = reply.send(Err(long()));
                    return;
                }
                let (chunks_tx, chunks) = mpsc::unbounded_channel();
                if reply.send(Ok(Download { size: None, modified: None, chunks })).is_err() {
                    return;
                }
                request(out, DOWNLOAD_REQUEST, path.as_bytes());
                Running::Receiving(chunks_tx)
            }
            Job::Upload { path, started, .. } => {
                if self.too_long(&path) {
                    let _ = started.send(Err(long()));
                    return;
                }
                let (data_tx, data) = mpsc::channel(4);
                let (done_tx, done) = oneshot::channel();
                if started.send(Ok(Upload { data: Some(data_tx), done })).is_err() {
                    return;
                }
                // No answer unless the server cannot create it.
                request(out, UPLOAD_REQUEST, path.as_bytes());
                self.running = Some(Running::Sending { data, done: done_tx });
                return;
            }
        };
        self.running = Some(running);
        self.deadline = Some(Instant::now() + ANSWER_WAIT);
    }

    fn done(&mut self, out: &mut Vec<u8>) {
        self.running = None;
        self.deadline = None;
        self.next(out);
    }

    pub(crate) fn message(&mut self, msg: Message, out: &mut Vec<u8>) {
        if self.draining_until.is_some() {
            // A cancelled download's end, or what was on the way.
            if matches!(msg, Message::DownloadEnd(_) | Message::DownloadFailed(_)) {
                self.draining_until = None;
                self.next(out);
            }
            return;
        }
        match (msg, self.running.take()) {
            (Message::List { failed, entries }, Some(Running::List { path, reply })) => {
                let _ = reply.send(if failed {
                    Err(FileError::Refused("the folder cannot be read".into()))
                } else {
                    Ok(Listing { path, entries })
                });
                self.done(out);
            }
            (Message::List { failed, entries }, Some(Running::Roots(reply))) => {
                let _ = reply.send(if failed {
                    Err(FileError::Refused("the server did not list its drives".into()))
                } else {
                    Ok(entries.into_iter().map(|e| format!("{}\\", e.name.trim_end_matches('\\'))).collect())
                });
                self.done(out);
            }
            (Message::List { failed, entries }, Some(Running::MadeDir { name, reply })) => {
                let made = !failed && entries.iter().any(|e| e.is_dir && e.name == name);
                let _ = reply.send(if made { Ok(()) } else { Err(FileError::Refused("the server did not make the folder".into())) });
                self.done(out);
            }
            (Message::Data(bytes), Some(Running::Receiving(chunks))) => {
                if chunks.send(Ok(Chunk::Data(bytes))).is_err() {
                    with_reason(out, DOWNLOAD_CANCEL, "cancelled");
                    self.deadline = None;
                    self.draining_until = Some(Instant::now() + CANCEL_DRAIN);
                } else {
                    self.running = Some(Running::Receiving(chunks));
                    self.deadline = Some(Instant::now() + ANSWER_WAIT);
                }
            }
            (Message::DownloadEnd(time), Some(Running::Receiving(chunks))) => {
                let modified = (time != 0).then(|| super::unix_time(u64::from(time)));
                let _ = chunks.send(Ok(Chunk::End { modified }));
                self.done(out);
            }
            (Message::DownloadFailed(why), Some(Running::Receiving(chunks))) => {
                let _ = chunks.send(Err(FileError::Refused(why)));
                self.done(out);
            }
            (Message::UploadCancel(why), Some(Running::Sending { done, .. })) => {
                // Every block after this one is refused again: none goes.
                let _ = done.send(Err(FileError::Refused(why)));
                self.draining_until = Some(Instant::now() + CANCEL_DRAIN);
                self.done(out);
            }
            (msg, running) => {
                tracing::debug!(?msg, "vnc: a TightVNC file transfer message nothing waits for");
                self.running = running;
            }
        }
    }

    pub(crate) fn sending(&self) -> bool {
        matches!(self.running, Some(Running::Sending { .. }))
    }

    pub(crate) async fn next_bytes(&mut self) -> Option<Part> {
        match &mut self.running {
            Some(Running::Sending { data, .. }) => data.recv().await,
            _ => std::future::pending().await,
        }
    }

    pub(crate) fn bytes(&mut self, bytes: Option<Part>, out: &mut Vec<u8>) {
        let Some(Running::Sending { done, .. }) = &self.running else {
            return;
        };
        match bytes {
            Some(Part::Bytes(bytes)) if !done.is_closed() => {
                for block in bytes.chunks(UPLOAD_BLOCK) {
                    out.extend_from_slice(&[UPLOAD_DATA, 0]);
                    out.extend_from_slice(&(block.len() as u16).to_be_bytes());
                    out.extend_from_slice(&(block.len() as u16).to_be_bytes());
                    out.extend_from_slice(block);
                }
            }
            Some(Part::End) if !done.is_closed() => {
                // The end, and the file's time: libvncserver reads it
                // little-endian, TightVNC 1.3 big-endian.
                let time = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map(|d| d.as_secs() as u32)
                    .unwrap_or(0);
                out.extend_from_slice(&[UPLOAD_DATA, 0, 0, 0, 0, 0]);
                out.extend_from_slice(&if self.unix { time.to_le_bytes() } else { time.to_be_bytes() });
                if let Some(Running::Sending { done, .. }) = self.running.take() {
                    let _ = done.send(Ok(()));
                }
                self.done(out);
            }
            // Abandoned: the partial file is removed there.
            _ => {
                with_reason(out, UPLOAD_FAILED, "cancelled");
                self.done(out);
            }
        }
    }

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
        }
        if self.deadline.is_some_and(|at| at <= now) {
            self.deadline = None;
            match self.running.take() {
                Some(Running::Roots(r)) => drop(r.send(Err(FileError::Timeout))),
                Some(Running::List { reply, .. }) => drop(reply.send(Err(FileError::Timeout))),
                Some(Running::MadeDir { reply, .. }) => drop(reply.send(Err(FileError::Timeout))),
                Some(Running::Receiving(chunks)) => drop(chunks.send(Err(FileError::Timeout))),
                sending @ Some(Running::Sending { .. }) => self.running = sending,
                None => {}
            }
        }
        self.next(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_reads_its_sizes_times_and_names() {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
            let names = b"a.txt\0sub\0..\0";
            let mut wire = vec![0, 0, 3];
            wire.extend_from_slice(&(names.len() as u16).to_be_bytes());
            wire.extend_from_slice(&(names.len() as u16).to_be_bytes());
            for (size, time) in [(5u32, 1_700_000_000u32), (DIRECTORY, 0), (DIRECTORY, 0)] {
                wire.extend_from_slice(&size.to_be_bytes());
                wire.extend_from_slice(&time.to_be_bytes());
            }
            wire.extend_from_slice(names);
            let Message::List { failed, entries } = read(&mut &wire[..], LIST_DATA, true).await.unwrap() else { panic!() };
            assert!(!failed);
            assert_eq!(entries.len(), 2);
            assert_eq!((entries[0].name.as_str(), entries[0].size, entries[0].is_dir), ("a.txt", 5, false));
            assert_eq!(entries[0].modified, Some(super::super::unix_time(1_700_000_000)));
            assert!(entries[1].is_dir && entries[1].modified.is_none());
        });
    }

    #[test]
    fn libvncservers_failed_download_has_one_byte_more() {
        tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(async {
            let wire = [0, 0, 2, b'n', b'o', 0, 77];
            let mut r = &wire[..];
            assert!(matches!(read(&mut r, DOWNLOAD_FAILED, true).await.unwrap(), Message::DownloadFailed(w) if w == "no"));
            assert_eq!(r, [77]);
            let mut r = &wire[..6];
            assert!(matches!(read(&mut r, DOWNLOAD_FAILED, false).await.unwrap(), Message::DownloadFailed(_)));
            assert_eq!(r, [0]);
        });
    }

    #[test]
    fn a_new_folder_is_asked_then_checked_in_its_parent() {
        let mut tight = Tight1::new();
        let mut out = Vec::new();
        let (tx, mut rx) = oneshot::channel();
        tight.job(Job::CreateDir("/home/u/made".into(), tx), &mut out);
        let mut want = vec![CREATE_DIR, 0, 0, 12];
        want.extend_from_slice(b"/home/u/made");
        want.extend_from_slice(&[LIST_REQUEST, 0, 0, 7]);
        want.extend_from_slice(b"/home/u");
        assert_eq!(out, want);
        let entry = RemoteEntry { name: "made".into(), is_dir: true, size: 0, modified: None };
        tight.message(Message::List { failed: false, entries: vec![entry] }, &mut out);
        assert_eq!(rx.try_recv().unwrap(), Ok(()));
        let (tx, mut rx) = oneshot::channel();
        tight.job(Job::Delete("/x".into(), tx), &mut out);
        assert_eq!(rx.try_recv().unwrap(), Err(FileError::Unsupported));
    }
}
