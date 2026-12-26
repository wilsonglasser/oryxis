//! Hands the memory a closed session freed back to the system.
//!
//! glibc keeps what a program frees in its own pools, one per thread, for
//! the next allocation. After a session that printed a lot that is most of
//! what the app holds, and it stays there long after the tab is gone. The
//! other allocators we ship on (Windows, macOS, musl) return it themselves.

use iced::Task;

use crate::app::Message;

/// Frees come from several threads (the emulator, the PTY reader, the SSH
/// session), and the last of them stop a moment after the tab closes.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const SETTLE: std::time::Duration = std::time::Duration::from_secs(1);

/// Returns the freed memory to the system once a session that just closed
/// is done, off the UI thread.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub(crate) fn release_soon() -> Task<Message> {
    use std::sync::atomic::{AtomicBool, Ordering};

    // Closing many tabs at once is one release.
    static IS_WAITING: AtomicBool = AtomicBool::new(false);
    if IS_WAITING.swap(true, Ordering::Relaxed) {
        return Task::none();
    }
    Task::future(async {
        tokio::time::sleep(SETTLE).await;
        IS_WAITING.store(false, Ordering::Relaxed);
        // SAFETY: `malloc_trim` takes no pointer and locks each pool itself.
        let _ = tokio::task::spawn_blocking(|| unsafe { libc::malloc_trim(0) }).await;
    })
    .discard()
}

#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub(crate) fn release_soon() -> Task<Message> {
    Task::none()
}
