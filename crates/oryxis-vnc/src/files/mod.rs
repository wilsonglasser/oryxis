//! File transfer over a running VNC session: the servers' own protocols
//! (UltraVNC's message 7, as UltraVNC and libvncserver serve it; TightVNC
//! 1.x's messages 130 to 136, announced through the Tight security type's
//! capabilities, as libvncserver serves them), driven
//! through [`VncFiles`], a handle the owner keeps beside the session. The
//! requests travel to the session's loop, which writes them between the
//! desktop's messages and routes the server's answers back; a server
//! serves one request at a time and its answers carry no identifier, so
//! the loop runs them one after another.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::SystemTime;

use tokio::sync::{mpsc, oneshot};

pub(crate) mod tight1;
pub(crate) mod tight2;
pub(crate) mod ultra;

/// Which file transfer the server of the current connection speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileProtocol {
    /// UltraVNC's (message 7): UltraVNC itself, or libvncserver (x11vnc
    /// with `-ultrafilexfer`). Windows paths (`C:\dir\`).
    Ultra,
    /// TightVNC 1.x's, as libvncserver serves it: paths from `/` under the
    /// server's file transfer root. No delete, no rename.
    TightUnix,
    /// TightVNC 1.x's, as TightVNC 1.3 for Windows serves it: Windows
    /// paths. No delete, no rename.
    TightWindows,
    /// TightVNC 2.x's (TightVNC 2.8 for Windows): `/` lists the drives,
    /// `/C:/Users/x` a folder on one.
    Tight2,
}

impl FileProtocol {
    /// What joins a folder and a name.
    pub fn separator(self) -> char {
        match self {
            Self::Ultra | Self::TightWindows => '\\',
            Self::TightUnix | Self::Tight2 => '/',
        }
    }

    /// Whether the protocol has a delete and a rename.
    pub fn deletes_and_renames(self) -> bool {
        matches!(self, Self::Ultra | Self::Tight2)
    }

    /// `name` inside the folder `dir`.
    pub fn join(self, dir: &str, name: &str) -> String {
        let separator = self.separator();
        format!("{}{separator}{name}", dir.trim_end_matches(separator))
    }
}

/// One entry of a remote folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEntry {
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    /// The last write, when the server said it.
    pub modified: Option<SystemTime>,
}

/// A remote folder: its path as the server names it, and its entries
/// (`.` and `..` left out).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub path: String,
    pub entries: Vec<RemoteEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FileError {
    /// No connection is up, or its server has no file transfer this
    /// client speaks.
    #[error("the server offers no file transfer")]
    Unavailable,
    /// The server refused file transfer to this viewer (turned off, or
    /// the session is view-only there).
    #[error("the server does not allow file transfer")]
    Denied,
    /// The server refused this request.
    #[error("{0}")]
    Refused(String),
    /// The server did not answer in time.
    #[error("the server did not answer")]
    Timeout,
    /// The connection ended (or was replaced) before the request did.
    #[error("the connection ended")]
    Closed,
    /// The caller cancelled it.
    #[error("cancelled")]
    Cancelled,
    /// The protocol has no such request (TightVNC 1.x: delete, rename).
    #[error("the server's file transfer cannot do that")]
    Unsupported,
}

/// What a download delivers, in order: its bytes, then its end (with the
/// file's time where the protocol says it only then).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chunk {
    Data(Vec<u8>),
    End { modified: Option<SystemTime> },
}

/// A download that started: its size and time where the server said them
/// first (UltraVNC), then its [`Chunk`]s as they arrive; the last item is
/// [`Chunk::End`] when the file came whole, an `Err` when it did not (a
/// channel that closes before either: the connection ended). Dropping it
/// cancels.
pub struct Download {
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub chunks: mpsc::UnboundedReceiver<Result<Chunk, FileError>>,
}

/// An upload the server took: its bytes go through [`Upload::send`], then
/// [`Upload::finish`]. Dropped unfinished, the transfer is abandoned
/// (UltraVNC deletes the partial file).
pub struct Upload {
    data: Option<mpsc::Sender<Vec<u8>>>,
    done: oneshot::Receiver<Result<(), FileError>>,
}

impl Upload {
    /// Hand the next bytes over (waits while the session is behind).
    pub async fn send(&mut self, bytes: Vec<u8>) -> Result<(), FileError> {
        let Some(data) = &self.data else {
            return Err(FileError::Closed);
        };
        data.send(bytes).await.map_err(|_| FileError::Closed)
    }

    /// Every byte was sent: the file is closed there.
    pub async fn finish(mut self) -> Result<(), FileError> {
        drop(self.data.take());
        (&mut self.done).await.unwrap_or(Err(FileError::Closed))
    }
}

/// What the session's loop is asked.
pub(crate) enum Job {
    Roots(oneshot::Sender<Result<Vec<String>, FileError>>),
    List(String, oneshot::Sender<Result<Listing, FileError>>),
    CreateDir(String, oneshot::Sender<Result<(), FileError>>),
    Delete(String, oneshot::Sender<Result<(), FileError>>),
    Rename(String, String, oneshot::Sender<Result<(), FileError>>),
    Download(String, oneshot::Sender<Result<Download, FileError>>),
    Upload {
        path: String,
        size: u64,
        modified: Option<SystemTime>,
        started: oneshot::Sender<Result<Upload, FileError>>,
    },
}

impl Job {
    /// Answer the job with `error`, whatever it asked.
    pub(crate) fn fail(self, error: FileError) {
        match self {
            Self::Roots(r) => drop(r.send(Err(error))),
            Self::List(_, r) => drop(r.send(Err(error))),
            Self::CreateDir(_, r) | Self::Delete(_, r) | Self::Rename(_, _, r) => drop(r.send(Err(error))),
            Self::Download(_, r) => drop(r.send(Err(error))),
            Self::Upload { started, .. } => drop(started.send(Err(error))),
        }
    }
}

/// The session's end of [`VncFiles`]: the requests, and where the
/// connection up says what it speaks.
pub(crate) struct Link {
    pub jobs: mpsc::UnboundedReceiver<Job>,
    protocol: Arc<AtomicU8>,
    /// Kept so `jobs` never reads as closed while the owner's handles are
    /// all dropped.
    _keep: mpsc::UnboundedSender<Job>,
}

impl Link {
    /// The owner's handle and the session's end.
    pub(crate) fn new() -> (VncFiles, Self) {
        let (tx, jobs) = mpsc::unbounded_channel();
        let protocol = Arc::new(AtomicU8::new(0));
        (VncFiles { jobs: tx.clone(), protocol: Arc::clone(&protocol) }, Self { jobs, protocol, _keep: tx })
    }

    /// Say what the connection up speaks, until the guard drops.
    pub(crate) fn publish(&self, protocol: Option<FileProtocol>) -> Published {
        self.protocol.store(encode_protocol(protocol), Ordering::Release);
        Published(Arc::clone(&self.protocol))
    }
}

/// While it lives, [`VncFiles::protocol`] says the connection's.
pub(crate) struct Published(Arc<AtomicU8>);

impl Published {
    /// The connection turned out to speak another dialect.
    pub(crate) fn set(&self, protocol: Option<FileProtocol>) {
        self.0.store(encode_protocol(protocol), Ordering::Release);
    }
}

impl Drop for Published {
    fn drop(&mut self) {
        self.0.store(0, Ordering::Release);
    }
}

/// The file transfer of a session: cheap to clone, usable from any
/// runtime. Every call fails with [`FileError::Unavailable`] while no
/// connection with a file transfer is up.
#[derive(Clone)]
pub struct VncFiles {
    jobs: mpsc::UnboundedSender<Job>,
    protocol: Arc<AtomicU8>,
}

impl VncFiles {
    /// The file transfer the connection up now speaks, if any.
    pub fn protocol(&self) -> Option<FileProtocol> {
        decode_protocol(self.protocol.load(Ordering::Acquire))
    }

    async fn ask<T>(&self, job: impl FnOnce(oneshot::Sender<Result<T, FileError>>) -> Job) -> Result<T, FileError> {
        if self.protocol().is_none() {
            return Err(FileError::Unavailable);
        }
        let (tx, rx) = oneshot::channel();
        self.jobs.send(job(tx)).map_err(|_| FileError::Closed)?;
        rx.await.unwrap_or(Err(FileError::Closed))
    }

    /// Where the server's tree starts: its drives (`C:\\`) on Windows,
    /// `/` under libvncserver's root.
    pub async fn roots(&self) -> Result<Vec<String>, FileError> {
        self.ask(Job::Roots).await
    }

    /// A folder's entries, the path in the protocol's form
    /// ([`FileProtocol::separator`]).
    pub async fn list(&self, dir: &str) -> Result<Listing, FileError> {
        let dir = dir.to_owned();
        self.ask(|r| Job::List(dir, r)).await
    }

    pub async fn create_dir(&self, path: &str) -> Result<(), FileError> {
        let path = path.to_owned();
        self.ask(|r| Job::CreateDir(path, r)).await
    }

    /// A file, or a folder (UltraVNC removes it whole; libvncserver only
    /// an empty one). [`FileError::Unsupported`] on TightVNC 1.x.
    pub async fn delete(&self, path: &str) -> Result<(), FileError> {
        let path = path.to_owned();
        self.ask(|r| Job::Delete(path, r)).await
    }

    /// A folder and everything in it, children first (TightVNC 2 and
    /// libvncserver remove only an empty folder).
    pub async fn delete_tree(&self, dir: &str) -> Result<(), FileError> {
        let protocol = self.protocol().ok_or(FileError::Unavailable)?;
        if !protocol.deletes_and_renames() {
            return Err(FileError::Unsupported);
        }
        for entry in self.list(dir).await?.entries {
            let path = protocol.join(dir, &entry.name);
            if entry.is_dir {
                Box::pin(self.delete_tree(&path)).await?;
            } else {
                self.delete(&path).await?;
            }
        }
        self.delete(dir.trim_end_matches(protocol.separator())).await
    }

    pub async fn rename(&self, from: &str, to: &str) -> Result<(), FileError> {
        let (from, to) = (from.to_owned(), to.to_owned());
        self.ask(|r| Job::Rename(from, to, r)).await
    }

    pub async fn download(&self, path: &str) -> Result<Download, FileError> {
        let path = path.to_owned();
        self.ask(|r| Job::Download(path, r)).await
    }

    /// Offer a file of `size` bytes at `path`; the server's answer opens
    /// the [`Upload`].
    pub async fn upload(&self, path: &str, size: u64, modified: Option<SystemTime>) -> Result<Upload, FileError> {
        let path = path.to_owned();
        self.ask(|started| Job::Upload { path, size, modified, started }).await
    }
}

pub(crate) fn encode_protocol(protocol: Option<FileProtocol>) -> u8 {
    match protocol {
        None => 0,
        Some(FileProtocol::Ultra) => 1,
        Some(FileProtocol::TightUnix) => 2,
        Some(FileProtocol::TightWindows) => 3,
        Some(FileProtocol::Tight2) => 4,
    }
}

fn decode_protocol(value: u8) -> Option<FileProtocol> {
    match value {
        1 => Some(FileProtocol::Ultra),
        2 => Some(FileProtocol::TightUnix),
        3 => Some(FileProtocol::TightWindows),
        4 => Some(FileProtocol::Tight2),
        _ => None,
    }
}

/// A message of a server's file transfer.
#[derive(Debug)]
pub(crate) enum Message {
    Ultra(ultra::Message),
    Tight1(tight1::Message),
    Tight2(tight2::Message),
}

/// The file transfer of one connection, whichever protocol it speaks.
pub(crate) enum Transfer {
    Ultra(ultra::Ultra),
    Tight1(tight1::Tight1),
    Tight2(tight2::Tight2),
}

impl Transfer {
    pub(crate) fn job(&mut self, job: Job, out: &mut Vec<u8>) {
        match self {
            Self::Ultra(t) => t.job(job, out),
            Self::Tight1(t) => t.job(job, out),
            Self::Tight2(t) => t.job(job, out),
        }
    }

    pub(crate) fn message(&mut self, message: Message, out: &mut Vec<u8>) {
        match (self, message) {
            (Self::Ultra(t), Message::Ultra(m)) => t.message(m, out),
            (Self::Tight1(t), Message::Tight1(m)) => t.message(m, out),
            (Self::Tight2(t), Message::Tight2(m)) => t.message(m, out),
            _ => {}
        }
    }

    pub(crate) fn sending(&self) -> bool {
        match self {
            Self::Ultra(t) => t.sending(),
            Self::Tight1(t) => t.sending(),
            Self::Tight2(t) => t.sending(),
        }
    }

    pub(crate) async fn next_bytes(&mut self) -> Option<Vec<u8>> {
        match self {
            Self::Ultra(t) => t.next_bytes().await,
            Self::Tight1(t) => t.next_bytes().await,
            Self::Tight2(t) => t.next_bytes().await,
        }
    }

    pub(crate) fn bytes(&mut self, bytes: Option<Vec<u8>>, out: &mut Vec<u8>) {
        match self {
            Self::Ultra(t) => t.bytes(bytes, out),
            Self::Tight1(t) => t.bytes(bytes, out),
            Self::Tight2(t) => t.bytes(bytes, out),
        }
    }

    pub(crate) fn deadline(&self) -> Option<tokio::time::Instant> {
        match self {
            Self::Ultra(t) => t.deadline(),
            Self::Tight1(t) => t.deadline(),
            Self::Tight2(t) => t.deadline(),
        }
    }

    pub(crate) fn tick(&mut self, out: &mut Vec<u8>) {
        match self {
            Self::Ultra(t) => t.tick(out),
            Self::Tight1(t) => t.tick(out),
            Self::Tight2(t) => t.tick(out),
        }
    }
}

/// Seconds since the Unix epoch as a time.
pub(crate) fn unix_time(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds)
}

/// Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (i64::from(month) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day count since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// `MM/DD/YYYY HH:MM` in UTC: UltraVNC's file time.
pub(crate) fn stamp(time: SystemTime) -> String {
    let seconds = time.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    format!("{month:02}/{day:02}/{year:04} {:02}:{:02}", rest / 3600, rest % 3600 / 60)
}

/// The time of a `MM/DD/YYYY HH:MM` (UTC).
pub(crate) fn parse_stamp(text: &str) -> Option<SystemTime> {
    let b = text.as_bytes();
    if b.len() != 16 || b[2] != b'/' || b[5] != b'/' || b[10] != b' ' || b[13] != b':' {
        return None;
    }
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<u32>().ok();
    let (month, day, year, hour, minute) = (number(0..2)?, number(3..5)?, number(6..10)?, number(11..13)?, number(14..16)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 {
        return None;
    }
    let seconds = days_from_civil(i64::from(year), month, day) * 86_400 + i64::from(hour * 3600 + minute * 60);
    u64::try_from(seconds).ok().map(unix_time)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ultravnc_times_round_trip_in_utc() {
        let t = unix_time(1_700_000_000);
        assert_eq!(stamp(t), "11/14/2023 22:13");
        assert_eq!(parse_stamp("11/14/2023 22:13"), Some(unix_time(1_700_000_000 - 20)));
        assert_eq!(stamp(unix_time(951_782_400)), "02/29/2000 00:00");
        assert_eq!(parse_stamp("02/29/2000 00:00"), Some(unix_time(951_782_400)));
        for bad in ["13/01/2020 00:00", "1/1/2020 00:00", "01/01/2020 24:00", "01/01/2020"] {
            assert_eq!(parse_stamp(bad), None, "{bad}");
        }
    }
}
