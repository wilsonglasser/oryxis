//! When the tray housekeeping (`TrayMessage::Poll`) has something to do.
//!
//! A `Poll` is a message, and a message rebuilds and redraws every window,
//! so a plain timer made an idle app redraw twice a second for as long as
//! it was open. The timer lives in this stream instead, and wakes the app
//! only for a beat that can find something.

use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(target_os = "windows")]
use std::time::Duration;

use crate::app::{Message, TrayMessage};
use crate::tray_ipc::InstanceState;

/// 500 ms is plenty for the housekeeping: a menu rebuild, and the icon that
/// follows a window the OS minimize verb hid.
#[cfg(target_os = "windows")]
const BEAT: Duration = Duration::from_millis(500);

/// A message ran since the last `Poll`. What the menu and the JumpList show
/// only changes in a message, so without one there is nothing to rebuild.
static APP_CHANGED: AtomicBool = AtomicBool::new(true);

/// Called for every message the app is about to run.
pub(crate) fn note_message(message: &Message) {
    if !matches!(message, Message::Tray(TrayMessage::Poll)) {
        APP_CHANGED.store(true, Ordering::Relaxed);
    }
}

/// What one beat finds.
#[derive(Default)]
struct Beat {
    app_changed: bool,
    /// The OS hid the window, or the hook that tells us so is not in yet.
    window_pending: bool,
    /// Another process holds the tray: its commands, and its exit, are
    /// `Poll`'s to look for.
    is_child: bool,
    /// The other processes of this app, as their registry rows say.
    instances: Vec<InstanceState>,
}

impl Beat {
    #[cfg(target_os = "windows")]
    fn now() -> Self {
        Self {
            app_changed: APP_CHANGED.swap(false, Ordering::Relaxed),
            window_pending: crate::tray::native_hide_pending()
                || !crate::tray::minimize_hook_installed(),
            is_child: !crate::app::APP_IS_PRIMARY.load(Ordering::Relaxed),
            instances: crate::tray_ipc::Primary::list_instances(),
        }
    }

    fn is_due(&self, last: &Beat) -> bool {
        self.app_changed
            || self.window_pending
            || self.is_child
            || self.instances != last.instances
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn stream() -> impl iced::futures::Stream<Item = Message> {
    iced::futures::stream::unfold(Beat::default(), |mut last| async move {
        loop {
            tokio::time::sleep(BEAT).await;
            let beat = Beat::now();
            let is_due = beat.is_due(&last);
            last = beat;
            if is_due {
                return Some((Message::Tray(TrayMessage::Poll), last));
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idle_app_is_left_alone() {
        assert!(!Beat::default().is_due(&Beat::default()));
    }

    #[test]
    fn anything_to_do_is_due() {
        let other = InstanceState {
            pid: 1,
            title: "h".into(),
            tabs: Vec::new(),
            is_hidden: true,
        };
        for beat in [
            Beat { app_changed: true, ..Beat::default() },
            Beat { window_pending: true, ..Beat::default() },
            Beat { is_child: true, ..Beat::default() },
            Beat { instances: vec![other.clone()], ..Beat::default() },
        ] {
            assert!(beat.is_due(&Beat::default()));
        }
        // A process that left is news too, and one that stays as it is
        // is not.
        let with_other = || Beat { instances: vec![other.clone()], ..Beat::default() };
        assert!(Beat::default().is_due(&with_other()));
        assert!(!with_other().is_due(&with_other()));
    }

    #[test]
    fn the_housekeeping_does_not_wake_itself() {
        APP_CHANGED.store(false, Ordering::Relaxed);
        note_message(&Message::Tray(TrayMessage::Poll));
        assert!(!APP_CHANGED.load(Ordering::Relaxed));
        note_message(&Message::NoOp);
        assert!(APP_CHANGED.load(Ordering::Relaxed));
    }
}
