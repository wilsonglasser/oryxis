//! TightVNC 2.x's file transfer (TightVNC 2.8 for Windows): messages whose
//! 32-bit id starts with 0xFC, announced as capabilities of the Tight
//! security type (vendor `TGHT`), strictly one request then its reply (or
//! LAST_REQUEST_FAILED with the server's text). Paths are `/`-separated
//! from `/`, the list of drives (`/C:/Users/x`); strings are UTF-8 with a
//! u32 length that counts a final NUL the way TightVNC writes them; times
//! are milliseconds since the Unix epoch. Written from TightVNC 2.8.91's
//! source (GPL-2.0-or-later). Like TightVNC's own viewer this client never
//! asks for compression (the server's one deflate stream per connection
//! would have to be followed block by block), and a download learns its
//! end by asking once more after its last block. No cancel exists: a
//! cancelled download stops asking; an abandoned upload is removed.

use std::collections::VecDeque;
use std::time::{Duration, SystemTime};

use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::{Chunk, Download, FileError, Job, Listing, Part, RemoteEntry, Upload};

/// The first byte of every message of the protocol, both ways.
pub(crate) const PREFIX: u8 = 0xFC;

const FILE_LIST_REQUEST: u32 = 0xFC00_0102;
const FILE_LIST_REPLY: u32 = 0xFC00_0103;
const UPLOAD_START_REQUEST: u32 = 0xFC00_0106;
const UPLOAD_START_REPLY: u32 = 0xFC00_0107;
const UPLOAD_DATA_REQUEST: u32 = 0xFC00_0108;
const UPLOAD_DATA_REPLY: u32 = 0xFC00_0109;
const UPLOAD_END_REQUEST: u32 = 0xFC00_010A;
const UPLOAD_END_REPLY: u32 = 0xFC00_010B;
const DOWNLOAD_START_REQUEST: u32 = 0xFC00_010C;
const DOWNLOAD_START_REPLY: u32 = 0xFC00_010D;
const DOWNLOAD_DATA_REQUEST: u32 = 0xFC00_010E;
const DOWNLOAD_DATA_REPLY: u32 = 0xFC00_010F;
const DOWNLOAD_END_REPLY: u32 = 0xFC00_0110;
const MKDIR_REQUEST: u32 = 0xFC00_0111;
const MKDIR_REPLY: u32 = 0xFC00_0112;
const REMOVE_REQUEST: u32 = 0xFC00_0113;
const REMOVE_REPLY: u32 = 0xFC00_0114;
const RENAME_REQUEST: u32 = 0xFC00_0115;
const RENAME_REPLY: u32 = 0xFC00_0116;
const LAST_REQUEST_FAILED_REPLY: u32 = 0xFC00_0119;

/// What a server must announce for this client to use it (its server
/// messages, then its client messages): code, vendor, name.
pub(crate) const SERVER_CAPS: [(u32, &[u8; 4], &[u8; 8]); 11] = [
    (FILE_LIST_REPLY, b"TGHT", b"FTSFLRLY"),
    (UPLOAD_START_REPLY, b"TGHT", b"FTSFURLY"),
    (UPLOAD_DATA_REPLY, b"TGHT", b"FTSUDRLY"),
    (UPLOAD_END_REPLY, b"TGHT", b"FTSUERLY"),
    (DOWNLOAD_START_REPLY, b"TGHT", b"FTSFDRLY"),
    (DOWNLOAD_DATA_REPLY, b"TGHT", b"FTSDDRLY"),
    (DOWNLOAD_END_REPLY, b"TGHT", b"FTSDERLY"),
    (MKDIR_REPLY, b"TGHT", b"FTSMDRLY"),
    (REMOVE_REPLY, b"TGHT", b"FTSFTRLY"),
    (RENAME_REPLY, b"TGHT", b"FTSFMRLY"),
    (LAST_REQUEST_FAILED_REPLY, b"TGHT", b"FTLRFRLY"),
];
pub(crate) const CLIENT_CAPS: [(u32, &[u8; 4], &[u8; 8]); 9] = [
    (FILE_LIST_REQUEST, b"TGHT", b"FTCFLRST"),
    (UPLOAD_START_REQUEST, b"TGHT", b"FTCFURST"),
    (UPLOAD_DATA_REQUEST, b"TGHT", b"FTCUDRST"),
    (UPLOAD_END_REQUEST, b"TGHT", b"FTCUERST"),
    (DOWNLOAD_START_REQUEST, b"TGHT", b"FTCFDRST"),
    (DOWNLOAD_DATA_REQUEST, b"TGHT", b"FTCDDRST"),
    (MKDIR_REQUEST, b"TGHT", b"FTCMDRST"),
    (REMOVE_REQUEST, b"TGHT", b"FTCFRRST"),
    (RENAME_REQUEST, b"TGHT", b"FTCFMRST"),
];

/// A file list entry's "folder" flag.
const DIRECTORY: u16 = 0x1;
/// UPLOAD_START's "overwrite" flag.
const OVERWRITE: u8 = 0x1;
/// The bytes asked per download request and sent per upload block
/// (CHOSEN: inside the official viewer's 20000 to 400000).
const BLOCK: usize = 128 * 1024;
/// The longest string or block taken from the server (CHOSEN).
const MAX_STRING: u32 = 64 * 1024;
const MAX_BLOCK: u32 = 4 * 1024 * 1024;
/// How long a request may go unanswered (CHOSEN, as the others').
const ANSWER_WAIT: Duration = Duration::from_secs(30);

/// One server message of the protocol.
#[derive(Debug)]
pub(crate) enum Message {
    /// A reply with no body (which one).
    Empty(u32),
    List(Vec<RemoteEntry>),
    Data(Vec<u8>),
    /// The download's end: the file's time in milliseconds.
    End(u64),
    Failed(String),
}

fn invalid(what: String) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, what)
}

/// A StringUTF8: its length, then UTF-8 (one final NUL dropped).
async fn string<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<String> {
    let mut bytes = crate::wire::sized(reader, MAX_STRING).await?;
    if bytes.last() == Some(&0) {
        bytes.pop();
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// A CompressedBlock of level 0 (this client asks for no other).
async fn block<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<Vec<u8>> {
    let level = reader.read_u8().await?;
    let compressed = reader.read_u32().await?;
    let uncompressed = reader.read_u32().await?;
    if level != 0 || compressed != uncompressed || compressed > MAX_BLOCK {
        return Err(invalid(format!("a TightVNC block of level {level}, {compressed} / {uncompressed} bytes")));
    }
    crate::wire::bytes(reader, compressed as usize).await
}

/// Read a message (its first byte, 0xFC, already read).
pub(crate) async fn read<R: AsyncRead + Unpin>(reader: &mut R) -> std::io::Result<Message> {
    let mut rest = [0u8; 3];
    reader.read_exact(&mut rest).await?;
    let id = u32::from_be_bytes([PREFIX, rest[0], rest[1], rest[2]]);
    Ok(match id {
        FILE_LIST_REPLY => {
            let content = block(reader).await?;
            Message::List(entries(&content).ok_or_else(|| invalid("a TightVNC file list that does not hold".into()))?)
        }
        DOWNLOAD_DATA_REPLY => Message::Data(block(reader).await?),
        DOWNLOAD_END_REPLY => {
            let _flags = reader.read_u8().await?;
            Message::End(reader.read_u64().await?)
        }
        LAST_REQUEST_FAILED_REPLY => Message::Failed(string(reader).await?),
        UPLOAD_START_REPLY | UPLOAD_DATA_REPLY | UPLOAD_END_REPLY | DOWNLOAD_START_REPLY | MKDIR_REPLY | REMOVE_REPLY
        | RENAME_REPLY => Message::Empty(id),
        other => return Err(invalid(format!("TightVNC message {other:#010x}, which this client never asked for"))),
    })
}

/// A file list's content: a count, then per entry a u64 size, a u64 time,
/// u16 flags and its name.
fn entries(content: &[u8]) -> Option<Vec<RemoteEntry>> {
    let mut at = 0usize;
    let mut take = |n: usize| {
        let slice = content.get(at..at + n)?;
        at += n;
        Some(slice)
    };
    let count = u32::from_be_bytes(take(4)?.try_into().ok()?) as usize;
    // At least 22 bytes per entry (TightVNC's own viewer's check).
    if count > content.len() / 22 {
        return None;
    }
    let mut entries = Vec::with_capacity(count);
    for _ in 0..count {
        let size = u64::from_be_bytes(take(8)?.try_into().ok()?);
        let time = u64::from_be_bytes(take(8)?.try_into().ok()?);
        let flags = u16::from_be_bytes(take(2)?.try_into().ok()?);
        let length = u32::from_be_bytes(take(4)?.try_into().ok()?) as usize;
        let mut name = take(length)?;
        if name.last() == Some(&0) {
            name = &name[..name.len() - 1];
        }
        let name = String::from_utf8_lossy(name).into_owned();
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\']) {
            continue;
        }
        let is_dir = flags & DIRECTORY != 0;
        entries.push(RemoteEntry {
            name,
            is_dir,
            size: if is_dir { 0 } else { size },
            modified: (time != 0).then(|| SystemTime::UNIX_EPOCH + Duration::from_millis(time)),
        });
    }
    Some(entries)
}

fn id(out: &mut Vec<u8>, id: u32) {
    out.extend_from_slice(&id.to_be_bytes());
}

/// A StringUTF8 as TightVNC writes it: the final NUL counted.
fn put_string(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&(text.len() as u32 + 1).to_be_bytes());
    out.extend_from_slice(text.as_bytes());
    out.push(0);
}

fn millis(time: SystemTime) -> u64 {
    time.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

struct Sending {
    path: String,
    data: mpsc::Receiver<Part>,
    done: oneshot::Sender<Result<(), FileError>>,
    modified: Option<SystemTime>,
    /// The owner went without saying the end: the file is removed.
    abandoned: bool,
    /// Blocks waiting their turn.
    queue: VecDeque<Vec<u8>>,
    /// A block's reply is awaited.
    awaiting: bool,
    /// Every byte was handed over.
    finishing: bool,
}

enum Running {
    List { path: String, reply: oneshot::Sender<Result<Listing, FileError>> },
    /// MKDIR, REMOVE, RENAME: their reply, or a failure.
    Simple { reply: oneshot::Sender<Result<(), FileError>> },
    DownloadStart(oneshot::Sender<Result<Download, FileError>>),
    Downloading(mpsc::UnboundedSender<Result<Chunk, FileError>>),
    /// Cancelled with a request out: its reply is dropped.
    Dropping,
    UploadStart { path: String, modified: Option<SystemTime>, started: oneshot::Sender<Result<Upload, FileError>> },
    Uploading(Box<Sending>),
    UploadEnd(oneshot::Sender<Result<(), FileError>>),
}

/// The file transfer of one connection.
pub(crate) struct Tight2 {
    waiting: VecDeque<Job>,
    running: Option<Running>,
    deadline: Option<Instant>,
}

impl Tight2 {
    pub(crate) fn new() -> Self {
        Self { waiting: VecDeque::new(), running: None, deadline: None }
    }

    pub(crate) fn job(&mut self, job: Job, out: &mut Vec<u8>) {
        self.waiting.push_back(job);
        self.next(out);
    }

    fn next(&mut self, out: &mut Vec<u8>) {
        while self.running.is_none() {
            let Some(job) = self.waiting.pop_front() else { return };
            self.start(job, out);
        }
    }

    fn ask(&mut self, running: Running) {
        self.running = Some(running);
        self.deadline = Some(Instant::now() + ANSWER_WAIT);
    }

    fn start(&mut self, job: Job, out: &mut Vec<u8>) {
        match job {
            Job::Roots(reply) => drop(reply.send(Ok(vec!["/".into()]))),
            Job::List(path, reply) if !reply.is_closed() => {
                id(out, FILE_LIST_REQUEST);
                out.push(0);
                put_string(out, &path);
                self.ask(Running::List { path, reply });
            }
            Job::CreateDir(path, reply) if !reply.is_closed() => {
                id(out, MKDIR_REQUEST);
                put_string(out, &path);
                self.ask(Running::Simple { reply });
            }
            Job::Delete(path, reply) if !reply.is_closed() => {
                id(out, REMOVE_REQUEST);
                put_string(out, &path);
                self.ask(Running::Simple { reply });
            }
            Job::Rename(from, to, reply) if !reply.is_closed() => {
                id(out, RENAME_REQUEST);
                put_string(out, &from);
                put_string(out, &to);
                self.ask(Running::Simple { reply });
            }
            Job::Download(path, reply) if !reply.is_closed() => {
                id(out, DOWNLOAD_START_REQUEST);
                put_string(out, &path);
                out.extend_from_slice(&0u64.to_be_bytes());
                self.ask(Running::DownloadStart(reply));
            }
            Job::Upload { path, modified, started, .. } if !started.is_closed() => {
                id(out, UPLOAD_START_REQUEST);
                put_string(out, &path);
                out.push(OVERWRITE);
                out.extend_from_slice(&0u64.to_be_bytes());
                self.ask(Running::UploadStart { path, modified, started });
            }
            _ => {}
        }
    }

    fn done(&mut self, out: &mut Vec<u8>) {
        self.running = None;
        self.deadline = None;
        self.next(out);
    }

    fn ask_data(&mut self, chunks: mpsc::UnboundedSender<Result<Chunk, FileError>>, out: &mut Vec<u8>) {
        id(out, DOWNLOAD_DATA_REQUEST);
        out.push(0);
        out.extend_from_slice(&(BLOCK as u32).to_be_bytes());
        self.ask(Running::Downloading(chunks));
    }

    pub(crate) fn message(&mut self, msg: Message, out: &mut Vec<u8>) {
        let Some(running) = self.running.take() else {
            tracing::debug!(?msg, "vnc: a TightVNC reply nothing waits for");
            return;
        };
        let failed = |why: &str| FileError::Refused(why.to_owned());
        match (msg, running) {
            (Message::List(entries), Running::List { path, reply }) => {
                let _ = reply.send(Ok(Listing { path, entries }));
                self.done(out);
            }
            (Message::Empty(MKDIR_REPLY | REMOVE_REPLY | RENAME_REPLY), Running::Simple { reply }) => {
                let _ = reply.send(Ok(()));
                self.done(out);
            }
            (Message::Empty(DOWNLOAD_START_REPLY), Running::DownloadStart(reply)) => {
                let (chunks_tx, chunks) = mpsc::unbounded_channel();
                if reply.send(Ok(Download { size: None, modified: None, chunks })).is_err() {
                    self.done(out);
                } else {
                    self.ask_data(chunks_tx, out);
                }
            }
            (Message::Data(bytes), Running::Downloading(chunks)) => {
                if bytes.is_empty() || chunks.send(Ok(Chunk::Data(bytes))).is_err() {
                    // Cancelled (or a server that sends nothing): no more is
                    // asked; the file closes at the next download.
                    self.done(out);
                } else {
                    self.ask_data(chunks, out);
                }
            }
            (Message::End(time), Running::Downloading(chunks)) => {
                let modified = (time != 0).then(|| SystemTime::UNIX_EPOCH + Duration::from_millis(time));
                let _ = chunks.send(Ok(Chunk::End { modified }));
                self.done(out);
            }
            (Message::Empty(UPLOAD_START_REPLY), Running::UploadStart { path, modified, started }) => {
                let (data_tx, data) = mpsc::channel(4);
                let (done_tx, done) = oneshot::channel();
                if started.send(Ok(Upload { data: Some(data_tx), done })).is_err() {
                    // Nobody sends the bytes: the empty file goes.
                    id(out, REMOVE_REQUEST);
                    put_string(out, &path);
                    self.ask(Running::Dropping);
                    return;
                }
                self.running = Some(Running::Uploading(Box::new(Sending {
                    path,
                    data,
                    done: done_tx,
                    modified,
                    queue: VecDeque::new(),
                    awaiting: false,
                    finishing: false,
                    abandoned: false,
                })));
                self.deadline = None;
            }
            (Message::Empty(UPLOAD_DATA_REPLY), Running::Uploading(mut sending)) => {
                sending.awaiting = false;
                self.deadline = None;
                self.pump(sending, out);
            }
            (Message::Empty(UPLOAD_END_REPLY), Running::UploadEnd(done)) => {
                let _ = done.send(Ok(()));
                self.done(out);
            }
            (Message::Failed(why), running) => {
                match running {
                    Running::List { reply, .. } => drop(reply.send(Err(failed(&why)))),
                    Running::Simple { reply } => drop(reply.send(Err(failed(&why)))),
                    Running::DownloadStart(reply) => drop(reply.send(Err(failed(&why)))),
                    Running::Downloading(chunks) => drop(chunks.send(Err(failed(&why)))),
                    Running::UploadStart { started, .. } => drop(started.send(Err(failed(&why)))),
                    Running::Uploading(sending) => drop(sending.done.send(Err(failed(&why)))),
                    Running::UploadEnd(done) => drop(done.send(Err(failed(&why)))),
                    Running::Dropping => {}
                }
                self.done(out);
            }
            (_, Running::Dropping) => self.done(out),
            (msg, running) => {
                tracing::debug!(?msg, "vnc: a TightVNC reply out of order");
                self.running = Some(running);
            }
        }
    }

    /// Send the next block, or the end, while no reply is awaited; an
    /// abandoned upload is removed.
    fn pump(&mut self, mut sending: Box<Sending>, out: &mut Vec<u8>) {
        if sending.awaiting {
            self.running = Some(Running::Uploading(sending));
            return;
        }
        if sending.abandoned || sending.done.is_closed() {
            id(out, REMOVE_REQUEST);
            put_string(out, &sending.path);
            self.ask(Running::Dropping);
            return;
        }
        if let Some(block) = sending.queue.pop_front() {
            id(out, UPLOAD_DATA_REQUEST);
            out.push(0);
            out.extend_from_slice(&(block.len() as u32).to_be_bytes());
            out.extend_from_slice(&(block.len() as u32).to_be_bytes());
            out.extend_from_slice(&block);
            sending.awaiting = true;
            self.running = Some(Running::Uploading(sending));
            self.deadline = Some(Instant::now() + ANSWER_WAIT);
        } else if sending.finishing {
            id(out, UPLOAD_END_REQUEST);
            out.extend_from_slice(&0u16.to_be_bytes());
            out.extend_from_slice(&millis(sending.modified.unwrap_or_else(SystemTime::now)).to_be_bytes());
            self.ask(Running::UploadEnd(sending.done));
        } else {
            self.running = Some(Running::Uploading(sending));
        }
    }

    /// Whether the owner's next bytes are wanted now.
    pub(crate) fn sending(&self) -> bool {
        matches!(&self.running, Some(Running::Uploading(s)) if !s.awaiting && s.queue.is_empty() && !s.finishing)
    }

    pub(crate) async fn next_bytes(&mut self) -> Option<Part> {
        match &mut self.running {
            Some(Running::Uploading(s)) => s.data.recv().await,
            _ => std::future::pending().await,
        }
    }

    pub(crate) fn bytes(&mut self, bytes: Option<Part>, out: &mut Vec<u8>) {
        let Some(Running::Uploading(mut sending)) = self.running.take() else {
            return;
        };
        match bytes {
            Some(Part::Bytes(bytes)) => sending.queue.extend(bytes.chunks(BLOCK).map(<[u8]>::to_vec)),
            Some(Part::End) => sending.finishing = true,
            None => sending.abandoned = true,
        }
        self.pump(sending, out);
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub(crate) fn tick(&mut self, out: &mut Vec<u8>) {
        if !self.deadline.is_some_and(|at| at <= Instant::now()) {
            return;
        }
        self.deadline = None;
        match self.running.take() {
            Some(Running::List { reply, .. }) => drop(reply.send(Err(FileError::Timeout))),
            Some(Running::Simple { reply }) => drop(reply.send(Err(FileError::Timeout))),
            Some(Running::DownloadStart(reply)) => drop(reply.send(Err(FileError::Timeout))),
            Some(Running::Downloading(chunks)) => drop(chunks.send(Err(FileError::Timeout))),
            Some(Running::UploadStart { started, .. }) => drop(started.send(Err(FileError::Timeout))),
            Some(Running::Uploading(sending)) => drop(sending.done.send(Err(FileError::Timeout))),
            Some(Running::UploadEnd(done)) => drop(done.send(Err(FileError::Timeout))),
            Some(Running::Dropping) | None => {}
        }
        self.next(out);
    }
}
