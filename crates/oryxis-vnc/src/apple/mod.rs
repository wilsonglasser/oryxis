//! macOS Screen Sharing's own profile (RFB 003.889): Apple's SRP login
//! (security type 36, `srp`), the encrypted records every byte goes in
//! after it (`records`), the session over them (`session`), its pasteboard
//! (`pasteboard`) and the MVS encoding (1011, `mvs`).
//!
//! `srp`, `records`, `session` and `pasteboard` follow Remora's adapter
//! (https://github.com/sadiksaifi/remora, `Vendor/apple-mvs`: `srp.c`,
//! `records.c`, `apple.c`; GPL-3.0-or-later, combined here with this
//! AGPL-3.0-or-later crate as GPLv3 section 13 permits), whose wire
//! definitions come from noVNC-ARD (peetinc/noVNC-ARD,
//! d699293635083c9e0c30c8f9480993865653772a, `ard/ard-patch.js`). `mvs` is
//! MPL-2.0, its notice in the file.

use tokio::io::AsyncWriteExt as _;

use crate::connect::{Stage, io_error};
use crate::{VncError, VncStream};

pub(crate) mod mvs;
pub(crate) mod pasteboard;
pub(crate) mod records;
pub(crate) mod session;
pub(crate) mod srp;

/// What a connection in the Apple profile carries into its session.
#[derive(Debug)]
pub(crate) struct Profile {
    /// The Mac announced a pasteboard change while the keys were awaited:
    /// fetched once the session runs.
    pub clipboard_changed: bool,
}

/// ViewerInfo (0x21), numeric, as Screen Sharing sends it and Remora
/// measured: the viewer's kind and version, then its command set.
const VIEWER_INFO: [u8; 66] = {
    let mut v = [0u8; 66];
    v[0] = 0x21;
    v[3] = 62;
    v[5] = 1;
    v[9] = 2;
    v[13] = 6;
    v[17] = 1;
    v[25] = 26;
    v[29] = 6;
    v[33] = 2;
    let commands = [0xb0, 0, 0x0c, 0x03, 0x90, 0, 0, 0, 0, 0, 0x40];
    let mut i = 0;
    while i < commands.len() {
        v[34 + i] = commands[i];
        i += 1;
    }
    v
};

/// SetMode (0x0a): control, not observe.
const SET_MODE_CONTROL: [u8; 4] = [0x0a, 0, 0, 1];

/// AutoPasteboard (0x15): the Mac says when its pasteboard changes.
const AUTO_PASTEBOARD: [u8; 8] = [0x15, 0, 0, 1, 0, 0, 0, 0];

/// How long the Mac may take to send the session keys (Remora's read
/// deadline, kept).
const KEYS_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// The profile's clear prelude after ServerInit (ViewerInfo, control mode,
/// pasteboard monitoring, in that order), then the records: the stream
/// every later byte goes through, and whether the pasteboard changed
/// meanwhile.
pub(crate) async fn start_records(
    mut stream: Box<dyn VncStream>,
    wrapping_key: &[u8; 16],
) -> Result<(Box<dyn VncStream>, bool), VncError> {
    let mut prelude = Vec::with_capacity(VIEWER_INFO.len() + SET_MODE_CONTROL.len() + AUTO_PASTEBOARD.len());
    prelude.extend_from_slice(&VIEWER_INFO);
    prelude.extend_from_slice(&SET_MODE_CONTROL);
    prelude.extend_from_slice(&AUTO_PASTEBOARD);
    stream.write_all(&prelude).await.map_err(|e| io_error(Stage::AfterLogin, e))?;
    let (records, waiting) = tokio::time::timeout(KEYS_WAIT, records::activate(stream, wrapping_key))
        .await
        .map_err(|_| VncError::Protocol(format!("the Mac sent no session keys within {} s", KEYS_WAIT.as_secs())))??;
    Ok((records, waiting.clipboard_changed))
}
