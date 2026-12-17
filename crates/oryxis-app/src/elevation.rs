//! Whether Windows refuses drags from Explorer into this process.
//!
//! An app started with "Run as administrator" under UAC runs at high
//! integrity while Explorer stays at medium, and User Interface Privilege
//! Isolation drops every drag-and-drop from the lower level into it. The
//! system offers no supported way across: lifting the message filter for
//! `WM_DROPFILES` would let any process of the user forge a drop (a path
//! typed into an administrator's shell, a file sent over SFTP), which is
//! why Windows Terminal and VS Code refuse it too. The clipboard is the
//! channel the system approves, so the app says so once per start and
//! takes a pasted file list wherever it takes a drop.
//!
//! Only `TokenElevationTypeFull` is that case: the elevated half of a
//! split token. UAC turned off and the built-in Administrator read
//! `TokenElevationTypeDefault`, Explorer runs at the same level there, and
//! drops work.

/// `true` when this process is the elevated half of a UAC split token, so
/// Explorer's drags never arrive. Always `false` off Windows.
pub(crate) fn drops_from_explorer_blocked() -> bool {
    imp()
}

#[cfg(windows)]
fn imp() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION_TYPE, TOKEN_QUERY, TokenElevationType,
        TokenElevationTypeFull,
    };
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    let mut token: HANDLE = std::ptr::null_mut();
    // SAFETY: the pseudo handle of the current process needs no closing,
    // and `token` is written only on success.
    if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
        return false;
    }
    let mut kind: TOKEN_ELEVATION_TYPE = 0;
    let mut written = 0u32;
    // SAFETY: the buffer is one `TOKEN_ELEVATION_TYPE`, the size the
    // class answers with, and `token` is open with TOKEN_QUERY.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevationType,
            (&raw mut kind).cast(),
            std::mem::size_of::<TOKEN_ELEVATION_TYPE>() as u32,
            &mut written,
        )
    };
    // SAFETY: `token` was opened above and is closed once.
    unsafe { CloseHandle(token) };
    ok != 0 && kind == TokenElevationTypeFull
}

#[cfg(not(windows))]
fn imp() -> bool {
    false
}
