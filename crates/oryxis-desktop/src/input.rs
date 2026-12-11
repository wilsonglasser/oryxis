//! What the user does, on its way to a session: keys by their PS/2
//! scancode (set 1, as RDP and QEMU's extended key event take them), the
//! mouse in desktop pixels, and the pane's requests (resize, clipboard).

/// One input event for the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopInput {
    /// A key went down: its scan code set 1 make code, whether it is an
    /// extended (E0-prefixed) key, and the X11 keysym of what it types on
    /// THIS machine's layout (0 when none is known). RDP sends the scan
    /// code and the server applies its layout; VNC sends the keysym (with
    /// the scan code too where the server takes QEMU's extended key event).
    KeyPressed { code: u8, extended: bool, keysym: u32 },
    KeyReleased { code: u8, extended: bool, keysym: u32 },
    /// The OS repeating a held key: sent as another press with no release
    /// between (a release would make a lone modifier a tap: the Start
    /// menu for Windows, the menu bar for Alt).
    KeyRepeated { code: u8, extended: bool, keysym: u32 },
    /// A character with no key behind it (an IME commit, a dead-key
    /// composition): sent as a Unicode keyboard event.
    UnicodePressed(char),
    UnicodeReleased(char),
    /// The pointer moved to this desktop pixel.
    MouseMove { x: u16, y: u16 },
    /// The pointing device moved by this much (raw units), for a desktop
    /// that asked for relative motion ([`crate::DesktopEvent::RelativePointer`]).
    MouseMotion { dx: i32, dy: i32 },
    MouseButton { button: MouseButton, pressed: bool },
    /// Wheel rotation, in RDP's units (120 = one notch; a session of
    /// another protocol converts). Positive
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
    /// `scale_percent` (the session's scale, 100 to 500): the
    /// session asks the server for it as its protocol can (the last size
    /// asked wins). Not an input event on the wire.
    Resize { width: u16, height: u16, scale_percent: u32 },
    /// The text on this machine's clipboard, handed in by the app when
    /// the desktop is about to get the keyboard: announced to the server
    /// unless it already has it. Not an input event on the wire.
    LocalClipboard(String),
    /// Ask the server to shut down, reboot or reset the machine whose
    /// desktop this is (VNC's xvp extension, once the server said it
    /// takes it: [`crate::DesktopEvent::PowerControl`]).
    Power(PowerAction),
}

/// What [`DesktopInput::Power`] asks of the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PowerAction {
    /// A clean shutdown: its programs are asked to close.
    Shutdown,
    /// A clean reboot.
    Reboot,
    /// An abrupt reset, as the machine's reset button.
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    Back,
    Forward,
}

/// Sends input to a running session. Cheap to clone; sends to a session
/// that ended go nowhere.
#[derive(Debug, Clone)]
pub struct InputSender(tokio::sync::mpsc::UnboundedSender<DesktopInput>);

impl InputSender {
    /// The sending half a session reads its input from.
    pub fn new(sender: tokio::sync::mpsc::UnboundedSender<DesktopInput>) -> Self {
        Self(sender)
    }

    pub fn send(&self, input: DesktopInput) {
        let _ = self.0.send(input);
    }

    /// A sender no session listens to: what a pane holds while its
    /// session is not up yet. Everything sent goes nowhere.
    pub fn detached() -> Self {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        Self(tx)
    }
}

