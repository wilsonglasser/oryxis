//! A desktop that takes the pointer's MOVEMENT (a virtual machine with a
//! relative mouse: QEMU's Pointer Motion Change). A position means
//! nothing to it, so the local cursor is HELD (`window::grab_cursor` in
//! the iced fork: locked where the platform can, else confined and put
//! back) and the device's raw motion goes to the desktop. A click on the
//! desktop holds it; Ctrl+Alt+G (QEMU's own window's chord) lets it go,
//! and so does anything that takes the desktop out of the keyboard's
//! reach: another pane, tab or window, a menu or a dialog, the session
//! ending or the machine taking positions again
//! (`remote_desktop_pointer_housekeeping`).

use iced::Task;
use iced::window;
use uuid::Uuid;

use crate::app::{Message, Oryxis};
use crate::messages::RemoteDesktopMessage;
use crate::state::RemoteDesktopStatus;

/// Ctrl+Alt+G: lets the held pointer go (QEMU's own window has it). Read
/// through `chord_key` like every chord, so the key labelled G does it
/// under any layout.
pub(super) fn is_pointer_release_chord(
    key: &iced::keyboard::Key,
    physical_key: &iced::keyboard::key::Physical,
    modifiers: &iced::keyboard::Modifiers,
) -> bool {
    matches!(crate::hotkeys::chord_key(key, physical_key, modifiers), iced::keyboard::Key::Character(c) if c.eq_ignore_ascii_case("g"))
        && modifiers.control()
        && modifiers.alt()
        && !modifiers.shift()
        && !modifiers.logo()
}

impl Oryxis {
    /// Whether this desktop pane may hold the pointer: up, taking
    /// movement, and not view only.
    pub(super) fn desktop_takes_motion(&self, pane_id: Uuid) -> bool {
        self.pane_by_id(pane_id).and_then(|p| p.desktop()).is_some_and(|d| {
            d.relative_pointer && !d.view_only && matches!(d.status, RemoteDesktopStatus::Connected { .. })
        })
    }

    /// A click on a desktop that takes movement: ask its window to hold
    /// the cursor. The click also focuses the pane; whether the desktop
    /// then has the keyboard is judged once the hold is answered.
    pub(crate) fn grab_desktop_pointer(&mut self, pane_id: Uuid) -> Task<Message> {
        if self.pointer_grab.is_some() || !self.desktop_takes_motion(pane_id) {
            return Task::none();
        }
        let Some(window) = self.window_of_pane(pane_id) else {
            return Task::none();
        };
        window::grab_cursor(window, true).map(move |held| {
            Message::RemoteDesktop(RemoteDesktopMessage::DesktopPointerGrabbed(pane_id, window, held))
        })
    }

    /// The window answered: the pointer is the desktop's, unless the
    /// desktop lost its reach meanwhile (then it is let go at once).
    pub(crate) fn desktop_pointer_grabbed(&mut self, pane_id: Uuid, window: window::Id, held: bool) -> Task<Message> {
        if !held {
            // Said, or the plate's "click" would seem to do nothing.
            tracing::warn!(%pane_id, "remote desktop: the window could not hold the pointer");
            return self.show_toast_secs(crate::i18n::t("remote_desktop_pointer_refused").to_string(), 6);
        }
        if self.pointer_grab.is_some_and(|(p, w)| p != pane_id || w != window) {
            // Another hold won meanwhile: this one is let go.
            return window::grab_cursor(window, false).discard();
        }
        self.pointer_grab = Some((pane_id, window));
        tracing::debug!(%pane_id, "remote desktop: the pointer is held");
        self.remote_desktop_pointer_housekeeping()
    }

    /// Let the held pointer go, if any. The desktop is told to let go of
    /// whatever it holds: a button down when the hold ends (Ctrl+Alt+G
    /// mid-drag, a dialog arriving) would otherwise stay down there, and
    /// the next hold would start as a drag.
    pub(crate) fn release_desktop_pointer(&mut self) -> Task<Message> {
        match self.pointer_grab.take() {
            Some((pane_id, window)) => {
                tracing::debug!(%pane_id, "remote desktop: the pointer is let go");
                if let Some(desktop) = self.pane_by_id(pane_id).and_then(|p| p.desktop()) {
                    desktop.input.send(oryxis_rdp::RdpInput::ReleaseAll);
                }
                window::grab_cursor(window, false).discard()
            }
            None => Task::none(),
        }
    }

    /// Run after every message (per window): the held pointer stays held
    /// only while its desktop takes movement and has the keyboard in its
    /// window, the window having the focus. Checked from the window that
    /// holds it, where `remote_desktop_key_target` reads that window;
    /// from any other window only what can be told from outside (the pane
    /// gone, moved, or no longer taking movement).
    pub(crate) fn remote_desktop_pointer_housekeeping(&mut self) -> Task<Message> {
        let Some((pane_id, window)) = self.pointer_grab else {
            return Task::none();
        };
        let mut keep = self.desktop_takes_motion(pane_id) && self.window_of_pane(pane_id) == Some(window);
        // The window whose values are in the fields: an extra one by its
        // context, else the resident one (`cur_window` is `None` there).
        let here = self.cur_window().or_else(crate::app::resident_window_id);
        if keep && here == Some(window) {
            // The cursor's own position is not asked (the key target's
            // "pointer over the sidebar"): a confined cursor (X11) travels
            // before it is put back, and is the desktop's meanwhile.
            keep = self.cur_focused() && self.remote_desktop_key_target_where(false, false) == Some(pane_id);
        }
        if keep { Task::none() } else { self.release_desktop_pointer() }
    }

    /// Whether this pane holds the pointer now (drawn by its view).
    pub(crate) fn desktop_holds_pointer(&self, pane_id: Uuid) -> bool {
        self.pointer_grab.is_some_and(|(p, _)| p == pane_id)
    }
}

#[cfg(test)]
mod tests {
    use iced::keyboard::Key;
    use iced::keyboard::Modifiers;
    use iced::keyboard::key::{Code, Physical};

    #[test]
    fn ctrl_alt_g_alone_lets_the_pointer_go_under_any_layout() {
        let g = Physical::Code(Code::KeyG);
        let ctrl_alt = Modifiers::CTRL | Modifiers::ALT;
        assert!(super::is_pointer_release_chord(&Key::Character("g".into()), &g, &ctrl_alt));
        // The key in G's place under Russian types п: still the chord.
        assert!(super::is_pointer_release_chord(&Key::Character("п".into()), &g, &ctrl_alt));
        for mods in [
            Modifiers::CTRL,
            Modifiers::ALT,
            Modifiers::CTRL | Modifiers::ALT | Modifiers::SHIFT,
            Modifiers::CTRL | Modifiers::ALT | Modifiers::LOGO,
        ] {
            assert!(!super::is_pointer_release_chord(&Key::Character("g".into()), &g, &mods), "{mods:?}");
        }
        assert!(!super::is_pointer_release_chord(&Key::Character("h".into()), &Physical::Code(Code::KeyH), &ctrl_alt));
    }
}
