//! Text on the clipboard, both ways ([MS-RDPECLIP]), without touching the
//! system clipboard here: the app reads and writes it through iced's
//! runtime (the hard rule: no clipboard API outside that funnel), and this
//! module only speaks the channel.
//!
//! - This machine to the desktop: the app hands the local text in
//!   ([`crate::RdpInput::LocalClipboard`]) when the desktop is about to get
//!   the keyboard; the session announces it (a Format List with Unicode
//!   text) and answers the server's request for the data from what it was
//!   handed.
//! - The desktop to this machine: a Format List from the server that
//!   offers text is fetched at once and handed out as
//!   [`crate::RdpEvent::RemoteClipboard`] for the app to write locally.
//!   Other formats (pictures, files) are not taken.
//!
//! The backend runs inside IronRDP's channel processor, which it cannot
//! call back into, so it only reports what happened ([`ClipNews`]); the
//! session loop acts on the news with the channel in hand.

use std::sync::mpsc;

use ironrdp_cliprdr::backend::CliprdrBackend;
use ironrdp_cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest, FileContentsResponse,
    FormatDataRequest, FormatDataResponse, LockDataId,
};

/// The largest text taken from or given to the desktop, in bytes of UTF-8
/// (CHOSEN: a copied log of several megabytes passes; a runaway clipboard
/// does not become an allocation the size of the server's mistake).
pub(crate) const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;

/// What the channel reported, for the session loop to act on.
#[derive(Debug)]
pub(crate) enum ClipNews {
    /// The server asks for this side's formats (the channel coming up, or
    /// a reconnect): the local text, if one was handed in, is announced.
    AnnounceWanted,
    /// The server's clipboard changed; `true` when it offers text.
    RemoteCopied(bool),
    /// The server wants this side's data in `format`.
    DataRequested(ClipboardFormatId),
    /// The server's text, as asked for (`None`: it had none to give).
    RemoteText(Option<String>),
}

/// The channel's backend: reports, never acts.
#[derive(Debug)]
pub(crate) struct ClipBackend {
    news: mpsc::Sender<ClipNews>,
}

impl ClipBackend {
    pub(crate) fn new() -> (Self, mpsc::Receiver<ClipNews>) {
        let (news, heard) = mpsc::channel();
        (Self { news }, heard)
    }

    fn say(&self, news: ClipNews) {
        let _ = self.news.send(news);
    }
}

ironrdp_core::impl_as_any!(ClipBackend);

impl CliprdrBackend for ClipBackend {
    fn temporary_directory(&self) -> &str {
        // No files cross this channel.
        ""
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        // Text only: no file streams, no clipboard locks.
        ClipboardGeneralCapabilityFlags::empty()
    }

    // Ready follows this side's first Format List, which the server's
    // request (`on_request_format_list`) already asked for: announcing
    // again here would send the server every copy twice.
    fn on_ready(&mut self) {}

    fn on_request_format_list(&mut self) {
        self.say(ClipNews::AnnounceWanted);
    }

    fn on_process_negotiated_capabilities(&mut self, _capabilities: ClipboardGeneralCapabilityFlags) {}

    fn on_remote_copy(&mut self, available_formats: &[ClipboardFormat]) {
        let text = available_formats.iter().any(|f| f.id == ClipboardFormatId::CF_UNICODETEXT);
        self.say(ClipNews::RemoteCopied(text));
    }

    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        self.say(ClipNews::DataRequested(request.format));
    }

    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        let text = if response.is_error() || response.data().len() > MAX_TEXT_BYTES * 2 {
            None
        } else {
            response.to_unicode_string().ok()
        };
        self.say(ClipNews::RemoteText(text));
    }

    fn on_file_contents_request(&mut self, _request: FileContentsRequest) {
        // Never offered: no file list is announced from this side.
    }

    fn on_file_contents_response(&mut self, _response: FileContentsResponse<'_>) {}

    fn on_lock(&mut self, _data_id: LockDataId) {}

    fn on_unlock(&mut self, _data_id: LockDataId) {}
}
