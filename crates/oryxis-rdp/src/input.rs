//! What the user does, on its way to the server: keys by their PS/2
//! scancode (RDP speaks physical keys, not characters), the mouse in
//! desktop pixels.

use ironrdp_input::{Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp_pdu::input::fast_path::{FastPathInputEvent, KeyboardFlags};

/// One input event for the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RdpInput {
    /// A key went down: its scan code set 1 make code, and whether it is
    /// an extended (E0-prefixed) key.
    KeyPressed { code: u8, extended: bool },
    KeyReleased { code: u8, extended: bool },
    /// The OS repeating a held key: sent as another press with no release
    /// between (a release would make a lone modifier a tap: the Start
    /// menu for Windows, the menu bar for Alt).
    KeyRepeated { code: u8, extended: bool },
    /// A character with no key behind it (an IME commit, a dead-key
    /// composition): sent as a Unicode keyboard event.
    UnicodePressed(char),
    UnicodeReleased(char),
    /// The pointer moved to this desktop pixel.
    MouseMove { x: u16, y: u16 },
    MouseButton { button: RdpMouseButton, pressed: bool },
    /// Wheel rotation, in the protocol's units (120 = one notch). Positive
    /// is away from the user for the vertical wheel and to the right for
    /// the horizontal one (Windows' `WM_MOUSEWHEEL` / `WM_MOUSEHWHEEL`).
    Wheel { vertical: bool, units: i16 },
    /// Let go of every key and button held: the pane lost the keyboard,
    /// so no release will follow for what is down now.
    ReleaseAll,
    /// The lock keys' state on this machine, for the desktop to take
    /// (a Synchronize event): sent when the keyboard comes back to the
    /// pane, so a Caps Lock toggled elsewhere does not type the wrong case.
    SyncLocks { caps: bool, num: bool, scroll: bool },
    /// The pane shows the desktop at this size now, in physical pixels at
    /// `scale_percent` (see [`crate::RdpConfig::scale_percent`]): the
    /// session asks the server for it through Display Control once the
    /// channel is up, or by reconnecting when the server has none (the
    /// last size asked wins). Not an input event on the wire.
    Resize { width: u16, height: u16, scale_percent: u32 },
    /// The text on this machine's clipboard, handed in by the app when
    /// the desktop is about to get the keyboard: announced to the server
    /// unless it already has it. Not an input event on the wire.
    LocalClipboard(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RdpMouseButton {
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

/// The wire form of one rotation: 9-bit two's complement.
const WHEEL_STEP: i16 = 255;

/// The events a batch of input becomes, `db` tracking what is held.
/// Pointer moves with nothing between them collapse into the last one (a
/// slow link queues many); a wheel turn wider than the wire's range goes
/// as several.
pub(crate) fn input_events(db: &mut Database, batch: Vec<RdpInput>, width: u16, height: u16) -> Vec<FastPathInputEvent> {
    let mut events = Vec::new();
    let mut operations = Vec::new();
    let mut batch = batch.into_iter().peekable();
    while let Some(input) = batch.next() {
        match input {
            RdpInput::MouseMove { .. } if matches!(batch.peek(), Some(RdpInput::MouseMove { .. })) => {}
            RdpInput::KeyRepeated { code, extended } => {
                let scancode = Scancode::from_u8(extended, code);
                events.extend(db.apply(operations.drain(..)));
                if db.is_key_pressed(scancode) {
                    let flags = if extended { KeyboardFlags::EXTENDED } else { KeyboardFlags::empty() };
                    events.push(FastPathInputEvent::KeyboardEvent(flags, code));
                } else {
                    // A repeat with no press seen (the press went to
                    // something else): it starts here.
                    events.extend(db.apply([Operation::KeyPressed(scancode)]));
                }
            }
            RdpInput::Wheel { vertical, mut units } => {
                while units != 0 {
                    let step = units.clamp(-WHEEL_STEP, WHEEL_STEP);
                    operations.push(Operation::WheelRotations(WheelRotations { is_vertical: vertical, rotation_units: step }));
                    units -= step;
                }
            }
            RdpInput::ReleaseAll => {
                events.extend(db.apply(operations.drain(..)));
                events.extend(db.release_all());
            }
            RdpInput::SyncLocks { caps, num, scroll } => {
                events.extend(db.apply(operations.drain(..)));
                events.push(ironrdp_input::synchronize_event(scroll, num, caps, false));
            }
            other => operations.extend(other.operation(width, height)),
        }
    }
    events.extend(db.apply(operations));
    events
}

impl RdpInput {
    /// The IronRDP operation of a plain event; `None` for the ones
    /// [`input_events`] handles itself. Pointer positions are clamped to
    /// the desktop.
    fn operation(self, width: u16, height: u16) -> Option<Operation> {
        Some(match self {
            RdpInput::KeyPressed { code, extended } => Operation::KeyPressed(Scancode::from_u8(extended, code)),
            RdpInput::KeyReleased { code, extended } => Operation::KeyReleased(Scancode::from_u8(extended, code)),
            RdpInput::UnicodePressed(c) => Operation::UnicodeKeyPressed(c),
            RdpInput::UnicodeReleased(c) => Operation::UnicodeKeyReleased(c),
            RdpInput::MouseMove { x, y } => Operation::MouseMove(MousePosition {
                x: x.min(width.saturating_sub(1)),
                y: y.min(height.saturating_sub(1)),
            }),
            RdpInput::MouseButton { button, pressed } => {
                let button = match button {
                    RdpMouseButton::Left => MouseButton::Left,
                    RdpMouseButton::Middle => MouseButton::Middle,
                    RdpMouseButton::Right => MouseButton::Right,
                    RdpMouseButton::Back => MouseButton::X1,
                    RdpMouseButton::Forward => MouseButton::X2,
                };
                if pressed { Operation::MouseButtonPressed(button) } else { Operation::MouseButtonReleased(button) }
            }
            RdpInput::Wheel { .. }
            | RdpInput::KeyRepeated { .. }
            | RdpInput::ReleaseAll
            | RdpInput::SyncLocks { .. }
            | RdpInput::Resize { .. }
            | RdpInput::LocalClipboard(_) => {
                return None;
            }
        })
    }
}

/// Sends input to a running session. Cheap to clone; sends to a session
/// that ended go nowhere.
#[derive(Debug, Clone)]
pub struct RdpInputSender(pub(crate) tokio::sync::mpsc::UnboundedSender<RdpInput>);

impl RdpInputSender {
    pub fn send(&self, input: RdpInput) {
        let _ = self.0.send(input);
    }

    /// A sender no session listens to: what a pane holds while its
    /// session is not up yet. Everything sent goes nowhere.
    pub fn detached() -> Self {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        Self(tx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(events: &[FastPathInputEvent]) -> Vec<(bool, u8)> {
        events
            .iter()
            .filter_map(|e| match e {
                FastPathInputEvent::KeyboardEvent(flags, code) => Some((flags.contains(KeyboardFlags::RELEASE), *code)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_pointer_never_leaves_the_desktop() {
        let op = RdpInput::MouseMove { x: 5000, y: 3 }.operation(640, 480);
        assert!(matches!(op, Some(Operation::MouseMove(MousePosition { x: 639, y: 3 }))));
    }

    #[test]
    fn a_held_key_repeats_without_letting_go() {
        let mut db = Database::new();
        let win = |repeat| {
            if repeat {
                RdpInput::KeyRepeated { code: 0x5B, extended: true }
            } else {
                RdpInput::KeyPressed { code: 0x5B, extended: true }
            }
        };
        let events = input_events(&mut db, vec![win(false), win(true), win(true)], 640, 480);
        assert_eq!(keys(&events), vec![(false, 0x5B); 3]);
        // A repeat whose press was never seen presses once.
        let events = input_events(&mut db, vec![RdpInput::KeyRepeated { code: 0x1E, extended: false }], 640, 480);
        assert_eq!(keys(&events), vec![(false, 0x1E)]);
    }

    #[test]
    fn a_wide_wheel_turn_goes_as_several_within_the_wire_range() {
        let mut db = Database::new();
        let events = input_events(&mut db, vec![RdpInput::Wheel { vertical: true, units: -600 }], 640, 480);
        let units: Vec<i16> = events
            .iter()
            .filter_map(|e| match e {
                FastPathInputEvent::MouseEvent(pdu) => Some(pdu.number_of_wheel_rotation_units),
                _ => None,
            })
            .collect();
        assert_eq!(units, vec![-255, -255, -90]);
    }

    #[test]
    fn the_lock_keys_go_as_one_synchronize_event_and_a_resize_as_none() {
        use ironrdp_pdu::input::fast_path::SynchronizeFlags;
        let mut db = Database::new();
        let events = input_events(
            &mut db,
            vec![
                RdpInput::SyncLocks { caps: true, num: true, scroll: false },
                RdpInput::Resize { width: 800, height: 600, scale_percent: 100 },
            ],
            640,
            480,
        );
        assert_eq!(events.len(), 1, "{events:?}");
        let FastPathInputEvent::SyncEvent(flags) = &events[0] else {
            panic!("expected a synchronize event, got {events:?}");
        };
        assert_eq!(*flags, SynchronizeFlags::CAPS_LOCK | SynchronizeFlags::NUM_LOCK);
    }

    #[test]
    fn moves_with_nothing_between_collapse_into_the_last() {
        let mut db = Database::new();
        let at = |x| RdpInput::MouseMove { x, y: 1 };
        let press = RdpInput::MouseButton { button: RdpMouseButton::Left, pressed: true };
        let events = input_events(&mut db, vec![at(1), at(2), at(3), press, at(4), at(5)], 640, 480);
        let xs: Vec<u16> = events
            .iter()
            .filter_map(|e| match e {
                FastPathInputEvent::MouseEvent(pdu) if pdu.flags.contains(ironrdp_pdu::input::mouse::PointerFlags::MOVE) => {
                    Some(pdu.x_position)
                }
                _ => None,
            })
            .collect();
        assert_eq!(xs, vec![3, 5]);
    }
}
