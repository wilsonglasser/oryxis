//! The Windows self-replace helper (nightly and portable-zip updates).
//!
//! A running `oryxis.exe` cannot overwrite itself, so after staging the new
//! binary the app hands the swap to a helper that waits for it to exit,
//! puts the new binary in place and relaunches. The helper used to be a
//! `.cmd` script with the paths written into it, and `cmd.exe` reads a
//! batch file in the console's OEM code page: a path under `C:\Users\José`
//! (the failure marker lives in `%TEMP%`, under the profile) came out
//! mangled, every copy failed, and the same update was offered again on
//! the next start (issue #292). `%` and `!` in a path broke it the same
//! way, through variable and delayed expansion.
//!
//! The helper is now a copy of THIS executable in `%TEMP%`, run with
//! [`FLAG`] and the paths as arguments: they travel as UTF-16 on the
//! command line and nothing parses them. A copy of the running build (not
//! the downloaded one) so the helper always speaks this build's
//! arguments, whatever version the download is (the nightly channel is
//! offered an older stable). It cannot delete itself; the boot sweep
//! removes it with the other `oryxis-update-*.tmp.exe` leftovers.
//!
//! The swap itself is [`swap_into_place`], plain file operations tested on
//! every platform. Waiting for the parent and relaunching are Windows-only.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The first argument that turns a run of the binary into the helper.
pub(crate) const FLAG: &str = "--finish-update";

/// Attempts at each step before giving up, one [`RETRY_PAUSE`] apart: an
/// antivirus scanning the fresh binary holds it for a few seconds.
#[cfg(windows)]
const RETRIES: u32 = 15;
#[cfg(windows)]
const RETRY_PAUSE: Duration = Duration::from_secs(1);

/// How long the helper waits for the app to exit. A process still alive
/// after that keeps its window, so the helper gives up WITHOUT relaunching.
#[cfg(windows)]
const PARENT_EXIT_WAIT: Duration = Duration::from_secs(120);

/// What the helper is asked to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Swap {
    /// The app process to wait for.
    pub pid: u32,
    /// The staged new binary.
    pub src: PathBuf,
    /// The binary to replace and relaunch.
    pub dst: PathBuf,
    /// The failure marker the next start reads (`take_update_failure`).
    pub marker: PathBuf,
}

impl Swap {
    /// The helper's arguments, [`FLAG`] first.
    pub(crate) fn to_args(&self) -> Vec<OsString> {
        vec![
            OsString::from(FLAG),
            OsString::from(self.pid.to_string()),
            self.src.clone().into_os_string(),
            self.dst.clone().into_os_string(),
            self.marker.clone().into_os_string(),
        ]
    }

    /// Read the arguments [`Swap::to_args`] wrote (the program name
    /// already skipped). `None` unless they are exactly that shape.
    pub(crate) fn from_args(mut args: impl Iterator<Item = OsString>) -> Option<Self> {
        if args.next()? != FLAG {
            return None;
        }
        let pid = args.next()?.into_string().ok()?.parse().ok()?;
        let src = PathBuf::from(args.next()?);
        let dst = PathBuf::from(args.next()?);
        let marker = PathBuf::from(args.next()?);
        if args.next().is_some() {
            return None;
        }
        Some(Swap { pid, src, dst, marker })
    }
}

/// The same-volume sibling the new binary is copied to before the rename.
pub(crate) fn swap_sibling(dst: &Path) -> PathBuf {
    let mut s = dst.as_os_str().to_owned();
    s.push(".new");
    PathBuf::from(s)
}

/// Put `src` in place of `dst` without ever writing over `dst` directly:
/// copy into the sibling `dst.new` (a copy from TEMP may cross volumes,
/// and a cross-volume move degrades to copy + delete that truncates its
/// target mid-way), then rename it over `dst` (same volume, so it lands
/// whole or not at all). Each step is retried. On failure the sibling is
/// removed and `dst` is left as it was; the error names the step.
pub(crate) fn swap_into_place(
    src: &Path,
    dst: &Path,
    tries: u32,
    pause: Duration,
) -> Result<(), String> {
    let sibling = swap_sibling(dst);
    if let Err(e) = retry(tries, pause, || std::fs::copy(src, &sibling).map(|_| ())) {
        let _ = std::fs::remove_file(&sibling);
        return Err(format!("copy {} -> {}: {e}", src.display(), sibling.display()));
    }
    if let Err(e) = retry(tries, pause, || std::fs::rename(&sibling, dst)) {
        let _ = std::fs::remove_file(&sibling);
        return Err(format!("replace {}: {e}", dst.display()));
    }
    Ok(())
}

fn retry(tries: u32, pause: Duration, mut step: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    let mut left = tries.max(1);
    loop {
        match step() {
            Ok(()) => return Ok(()),
            Err(e) => {
                left -= 1;
                if left == 0 {
                    return Err(e);
                }
                std::thread::sleep(pause);
            }
        }
    }
}

/// Run as the helper and exit: wait for the app, swap, relaunch. Reached
/// from the very top of `main` when the first argument is [`FLAG`].
#[cfg(windows)]
pub(crate) fn run(swap: Swap) -> ! {
    if !wait_for_exit(swap.pid, PARENT_EXIT_WAIT) {
        let _ = std::fs::write(
            &swap.marker,
            format!("Oryxis process {} did not exit within {}s", swap.pid, PARENT_EXIT_WAIT.as_secs()),
        );
        let _ = std::fs::remove_file(&swap.src);
        std::process::exit(1);
    }
    let code = match swap_into_place(&swap.src, &swap.dst, RETRIES, RETRY_PAUSE) {
        Ok(()) => {
            let _ = std::fs::remove_file(&swap.src);
            let _ = std::fs::remove_file(&swap.marker);
            0
        }
        // The old binary is intact: relaunch it, keep the staged one for
        // the next attempt, and leave the reason for the next start.
        Err(e) => {
            let _ = std::fs::write(&swap.marker, e);
            1
        }
    };
    let _ = std::process::Command::new(&swap.dst).spawn();
    std::process::exit(code);
}

/// Whether process `pid` is gone within `limit`. A pid that cannot be
/// opened has already exited (or was never ours to wait on).
#[cfg(windows)]
fn wait_for_exit(pid: u32, limit: Duration) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};

    // SAFETY: plain Win32 calls on a handle this function owns and closes.
    unsafe {
        let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if handle.is_null() {
            return true;
        }
        let millis = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX);
        let done = WaitForSingleObject(handle, millis) == WAIT_OBJECT_0;
        CloseHandle(handle);
        done
    }
}

/// One command-line argument quoted for `CommandLineToArgvW` (what Rust's
/// own argument parsing follows), for the elevated launch, which hands
/// `ShellExecuteW` a single parameter string. Backslashes are literal
/// except before a quote, where they are doubled along with the quote's
/// own escape.
pub(crate) fn quote_arg(arg: &std::ffi::OsStr) -> Vec<u16> {
    use std::iter::once;
    let wide: Vec<u16> = encode_wide(arg);
    let quote = u16::from(b'"');
    let backslash = u16::from(b'\\');
    let needs = wide.is_empty() || wide.iter().any(|&c| c == u16::from(b' ') || c == u16::from(b'\t') || c == quote);
    if !needs {
        return wide;
    }
    let mut out: Vec<u16> = once(quote).collect();
    let mut slashes = 0usize;
    for &c in &wide {
        if c == backslash {
            slashes += 1;
            continue;
        }
        if c == quote {
            out.extend(std::iter::repeat_n(backslash, slashes * 2 + 1));
        } else {
            out.extend(std::iter::repeat_n(backslash, slashes));
        }
        slashes = 0;
        out.push(c);
    }
    out.extend(std::iter::repeat_n(backslash, slashes * 2));
    out.push(quote);
    out
}

#[cfg(windows)]
fn encode_wide(s: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().collect()
}

#[cfg(not(windows))]
fn encode_wide(s: &std::ffi::OsStr) -> Vec<u16> {
    s.to_string_lossy().encode_utf16().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn swap() -> Swap {
        Swap {
            pid: 4242,
            src: PathBuf::from("C:\\Users\\José\\AppData\\Local\\Temp\\oryxis-update-4242.tmp.exe"),
            dst: PathBuf::from("D:\\Tools 100%!\\奥\\oryxis.exe"),
            marker: PathBuf::from("C:\\Users\\José\\AppData\\Local\\Temp\\oryxis-update-failed.log"),
        }
    }

    #[test]
    fn the_arguments_read_back_as_written() {
        let s = swap();
        let args = s.to_args();
        assert_eq!(Swap::from_args(args.into_iter()), Some(s));
    }

    #[test]
    fn anything_but_the_exact_shape_is_not_a_helper_run() {
        let mut args = swap().to_args();
        args.push(OsString::from("extra"));
        assert_eq!(Swap::from_args(args.into_iter()), None);
        let short = swap().to_args().into_iter().take(4);
        assert_eq!(Swap::from_args(short), None);
        let mut bad_pid = swap().to_args();
        bad_pid[1] = OsString::from("x");
        assert_eq!(Swap::from_args(bad_pid.into_iter()), None);
        assert_eq!(Swap::from_args([OsString::from("--connect")].into_iter()), None);
    }

    #[test]
    fn the_new_binary_replaces_the_old_through_its_sibling() {
        let dir = tempfile::tempdir().unwrap();
        // The paths the batch file could not carry.
        let sub = dir.path().join("José 100%! 奥");
        std::fs::create_dir(&sub).unwrap();
        let src = sub.join("staged.tmp.exe");
        let dst = sub.join("oryxis.exe");
        std::fs::write(&src, b"new").unwrap();
        std::fs::write(&dst, b"old").unwrap();
        swap_into_place(&src, &dst, 1, Duration::ZERO).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"new");
        assert!(!swap_sibling(&dst).exists());
    }

    #[test]
    fn a_failed_copy_leaves_the_old_binary_and_no_sibling() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("missing.tmp.exe");
        let dst = dir.path().join("oryxis.exe");
        std::fs::write(&dst, b"old").unwrap();
        let err = swap_into_place(&src, &dst, 2, Duration::ZERO).unwrap_err();
        assert!(err.starts_with("copy "), "{err}");
        assert_eq!(std::fs::read(&dst).unwrap(), b"old");
        assert!(!swap_sibling(&dst).exists());
    }

    #[test]
    fn a_failed_replace_leaves_the_old_binary_and_no_sibling() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("staged.tmp.exe");
        std::fs::write(&src, b"new").unwrap();
        // A directory where the binary should be: the rename over it fails.
        let dst = dir.path().join("oryxis.exe");
        std::fs::create_dir(&dst).unwrap();
        std::fs::write(dst.join("keep"), b"old").unwrap();
        let err = swap_into_place(&src, &dst, 2, Duration::ZERO).unwrap_err();
        assert!(err.starts_with("replace "), "{err}");
        assert!(dst.join("keep").exists());
        assert!(!swap_sibling(&dst).exists());
    }

    #[test]
    fn quoting_follows_the_command_line_rules() {
        let q = |s: &str| String::from_utf16(&quote_arg(std::ffi::OsStr::new(s))).unwrap();
        assert_eq!(q("C:\\plain\\oryxis.exe"), "C:\\plain\\oryxis.exe");
        assert_eq!(q("C:\\Users\\José Silva\\a.exe"), "\"C:\\Users\\José Silva\\a.exe\"");
        assert_eq!(q(""), "\"\"");
        // A trailing backslash inside quotes is doubled so it does not
        // escape the closing quote.
        assert_eq!(q("C:\\dir with space\\"), "\"C:\\dir with space\\\\\"");
        assert_eq!(q("a\"b"), "\"a\\\"b\"");
    }
}
