//! What the pane sends, as RFB client messages (RFC 6143 7.5): keys as
//! keysyms (QEMU's extended key event, with the scan code too, where the
//! server takes it), the pointer with its button mask, the wheel as button
//! clicks, and the requests for the screen.

use std::collections::HashMap;

use oryxis_desktop::{DesktopInput, MouseButton, PowerAction};

/// RDP's wheel unit: 120 per notch (what the pane sends).
const UNITS_PER_NOTCH: i32 = 120;

/// What the server announced it takes, as the session learns it.
#[derive(Debug, Clone, Default)]
pub(crate) struct Caps {
    /// The QEMU extended key event (the scan code beside the keysym).
    pub qemu_keys: bool,
    /// The first screen of the layout ExtendedDesktopSize reported (its
    /// id and flags): the server takes SetDesktopSize. `None` until it has.
    pub screen: Option<(u32, u32)>,
    pub width: u16,
    pub height: u16,
    /// The server takes extended PointerEvents (ExtendedMouseButtons).
    pub extended_buttons: bool,
    /// The server's lock keys as it last said (QEMU or VMware LED state):
    /// bit 0 Scroll Lock, 1 Num Lock, 2 Caps Lock. `None` until it has.
    pub leds: Option<u8>,
    /// The server repeats held keys itself (VMware Key Repeat): the OS's
    /// repeats are not sent.
    pub server_repeats: bool,
    /// The Apple profile (3.889): Option goes as Meta, the right and middle
    /// buttons trade bits, the wheel goes as Apple's scroll message.
    pub apple: bool,
    /// The machine takes the pointer's motion, not its position (QEMU's
    /// Pointer Motion Change): a PointerEvent carries the motion plus
    /// 0x7FFF, buttons and the wheel no motion at all.
    pub relative: bool,
}

impl Caps {
    pub(crate) fn new(width: u16, height: u16) -> Self {
        Self {
            qemu_keys: false,
            screen: None,
            width,
            height,
            extended_buttons: false,
            leds: None,
            server_repeats: false,
            apple: false,
            relative: false,
        }
    }
}

/// The lock keys as LED bits, keysyms and scan codes.
const LOCKS: [(u8, u32, u8); 3] = [(0b001, 0xff14, 0x46), (0b010, 0xff7f, 0x45), (0b100, 0xffe5, 0x3a)];

/// What is held down, so a release goes out as the press did and a lost
/// keyboard lets go of everything.
#[derive(Debug, Default)]
pub(crate) struct Held {
    /// Buttons 1 to 7 (left, middle, right, the wheel's four).
    buttons: u8,
    /// Back (bit 0) and forward (bit 1).
    side: u8,
    x: u16,
    y: u16,
    /// Scan code (with its extended flag) to the keysym its press sent.
    keys: HashMap<(u8, bool), u32>,
    /// Wheel units not yet a whole notch: vertical, horizontal.
    wheel: [i32; 2],
}

pub(crate) fn key_event(out: &mut Vec<u8>, down: bool, keysym: u32) {
    out.extend_from_slice(&[4, u8::from(down), 0, 0]);
    out.extend_from_slice(&keysym.to_be_bytes());
}

/// QEMU's extended key event: the keysym and the XT scan code, an
/// E0-prefixed key with the high bit of its code set (rfbproto 7.5.8.1).
fn qemu_key_event(out: &mut Vec<u8>, down: bool, keysym: u32, code: u8, extended: bool) {
    let keycode = u32::from(code & 0x7f) | if extended { 0x80 } else { 0 };
    out.extend_from_slice(&[255, 0]);
    out.extend_from_slice(&u16::from(down).to_be_bytes());
    out.extend_from_slice(&keysym.to_be_bytes());
    out.extend_from_slice(&keycode.to_be_bytes());
}

/// A PointerEvent with buttons 1 to 7 in `mask` and the side buttons in
/// `side`: extended (the marker bit and a byte of its own) once the server
/// takes it, every event then (a plain one would read as the side buttons
/// let go); else back is button 8 and forward has no place.
fn pointer_event(out: &mut Vec<u8>, caps: &Caps, mask: u8, side: u8, x: u16, y: u16) {
    // A relative machine reads any position as motion from 0x7FFF: none.
    let (x, y) = if caps.relative { (RELATIVE_ZERO, RELATIVE_ZERO) } else { (x, y) };
    pointer_event_at(out, caps, mask, side, x, y);
}

/// The no-motion point of a relative pointer's coordinates.
const RELATIVE_ZERO: u16 = 0x7FFF;

/// Motion for a relative machine, as positions around [`RELATIVE_ZERO`]
/// (a move past what one event holds goes as several).
fn relative_motion(out: &mut Vec<u8>, caps: &Caps, mask: u8, side: u8, mut dx: i32, mut dy: i32) {
    const MOST: i32 = i16::MAX as i32;
    while dx != 0 || dy != 0 {
        let (sx, sy) = (dx.clamp(-MOST, MOST), dy.clamp(-MOST, MOST));
        pointer_event_at(
            out,
            caps,
            mask,
            side,
            (i32::from(RELATIVE_ZERO) + sx) as u16,
            (i32::from(RELATIVE_ZERO) + sy) as u16,
        );
        dx -= sx;
        dy -= sy;
    }
}

fn pointer_event_at(out: &mut Vec<u8>, caps: &Caps, mask: u8, side: u8, x: u16, y: u16) {
    if caps.apple {
        apple_pointer_event(out, mask, x, y);
        return;
    }
    let mask = mask & 0x7f;
    if caps.extended_buttons {
        out.extend_from_slice(&[5, mask | 0x80]);
    } else {
        out.extend_from_slice(&[5, mask | if side & 1 != 0 { 0x80 } else { 0 }]);
    }
    out.extend_from_slice(&x.to_be_bytes());
    out.extend_from_slice(&y.to_be_bytes());
    if caps.extended_buttons {
        out.push(side);
    }
}

/// The Apple profile's pointer: the PointerEvent with the middle and right
/// bits traded and no wheel bit; a wheel bit goes as Apple's scroll
/// message (0x17, subtype 11: one line, in lines, 16.16 fixed point and
/// points, at the pointer), positive up and toward RFB's button 6 (left),
/// as ard-rs and Remora send it.
fn apple_pointer_event(out: &mut Vec<u8>, mask: u8, x: u16, y: u16) {
    let wire = (mask & 0x01) | ((mask & 0x04) >> 1) | ((mask & 0x02) << 1);
    out.extend_from_slice(&[5, wire]);
    out.extend_from_slice(&x.to_be_bytes());
    out.extend_from_slice(&y.to_be_bytes());
    let dx: i32 = if mask & 0x40 != 0 { -1 } else if mask & 0x20 != 0 { 1 } else { 0 };
    let dy: i32 = if mask & 0x08 != 0 { 1 } else if mask & 0x10 != 0 { -1 } else { 0 };
    if dx == 0 && dy == 0 {
        return;
    }
    let mut m = [0u8; 58];
    m[0] = 0x17;
    m[3] = 54;
    m[5] = 1;
    m[7] = 11;
    m[8..10].copy_from_slice(&(dx as u16).to_be_bytes());
    m[10..12].copy_from_slice(&(dy as u16).to_be_bytes());
    m[14..18].copy_from_slice(&((dx * 65536) as u32).to_be_bytes());
    m[18..22].copy_from_slice(&((dy * 65536) as u32).to_be_bytes());
    m[26..30].copy_from_slice(&(dx as u32).to_be_bytes());
    m[30..34].copy_from_slice(&(dy as u32).to_be_bytes());
    m[46..50].copy_from_slice(&1u32.to_be_bytes());
    m[54..56].copy_from_slice(&x.to_be_bytes());
    m[56..58].copy_from_slice(&y.to_be_bytes());
    out.extend_from_slice(&m);
}

pub(crate) fn update_request(out: &mut Vec<u8>, incremental: bool, width: u16, height: u16) {
    out.extend_from_slice(&[3, u8::from(incremental), 0, 0, 0, 0]);
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
}

/// EnableContinuousUpdates (rfbproto 7.5.9) for the whole desktop, or
/// off.
pub(crate) fn continuous_updates(out: &mut Vec<u8>, enable: bool, width: u16, height: u16) {
    out.extend_from_slice(&[150, u8::from(enable), 0, 0, 0, 0]);
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
}

/// ClientFence (rfbproto 7.5.12): the answer to a server's fence request,
/// its payload echoed and only the flags this client honours (it handles
/// every message in order, so BlockBefore, BlockAfter and SyncNext hold).
pub(crate) fn fence_answer(out: &mut Vec<u8>, flags: u32, payload: &[u8]) {
    const HONOURED: u32 = 0b111;
    out.extend_from_slice(&[248, 0, 0, 0]);
    out.extend_from_slice(&(flags & HONOURED).to_be_bytes());
    out.push(payload.len() as u8);
    out.extend_from_slice(payload);
}

/// An xvp request (rfbproto, xvp Client Message): version
/// 1, the action's code.
pub(crate) fn xvp(out: &mut Vec<u8>, action: PowerAction) {
    let code = match action {
        PowerAction::Shutdown => 2,
        PowerAction::Reboot => 3,
        PowerAction::Reset => 4,
    };
    out.extend_from_slice(&[250, 0, 1, code]);
}

/// SetDesktopSize (rfbproto 7.5.10) with one screen covering it: the
/// server's first screen (its id and flags kept), the others given up, as
/// TigerVNC's viewer does for a window (a pane shows one picture).
pub(crate) fn set_desktop_size(out: &mut Vec<u8>, width: u16, height: u16, (screen_id, flags): (u32, u32)) {
    out.extend_from_slice(&[251, 0]);
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&[1, 0]);
    out.extend_from_slice(&screen_id.to_be_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&flags.to_be_bytes());
}

/// ClientCutText (RFC 6143 7.5.6): Latin-1 with LF line ends; a character
/// Latin-1 cannot hold goes as '?'.
pub(crate) fn cut_text(out: &mut Vec<u8>, text: &str) {
    let bytes: Vec<u8> = text
        .replace("\r\n", "\n")
        .chars()
        .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
        .collect();
    out.extend_from_slice(&[6, 0, 0, 0]);
    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    out.extend_from_slice(&bytes);
}

/// The keysym of a character typed with no key behind it.
fn char_keysym(c: char) -> u32 {
    match u32::from(c) {
        code @ (0x20..=0x7e | 0xa0..=0xff) => code,
        code => 0x0100_0000 + code,
    }
}

impl Held {
    /// Write what one input becomes. Resize and the clipboard are the
    /// session's, not wire input, and write nothing here.
    pub(crate) fn encode(&mut self, input: DesktopInput, caps: &mut Caps, out: &mut Vec<u8>) {
        match input {
            // The server repeats a held key itself.
            DesktopInput::KeyRepeated { .. } if caps.server_repeats => {}
            DesktopInput::KeyPressed { code, extended, keysym } | DesktopInput::KeyRepeated { code, extended, keysym } => {
                // A key that types nothing a keysym names (a dead key: its
                // composition arrives as the NEXT key's keysym, á for ´ then
                // a) is not sent at all; its scan code alone would type the
                // key's own character on the server's layout.
                if keysym == 0 && !self.keys.contains_key(&(code, extended)) {
                    return;
                }
                // A repeat sends the keysym its press did.
                let keysym = *self.keys.entry((code, extended)).or_insert(keysym);
                self.key(out, caps, true, keysym, code, extended);
            }
            DesktopInput::KeyReleased { code, extended, keysym } => {
                // Only what was pressed is let go of.
                let Some(keysym) = self.keys.remove(&(code, extended)).or((keysym != 0).then_some(keysym)) else {
                    return;
                };
                self.key(out, caps, false, keysym, code, extended);
            }
            DesktopInput::UnicodePressed(c) => key_event(out, true, char_keysym(c)),
            DesktopInput::UnicodeReleased(c) => key_event(out, false, char_keysym(c)),
            DesktopInput::MouseMove { x, y } => {
                self.x = x.min(caps.width.saturating_sub(1));
                self.y = y.min(caps.height.saturating_sub(1));
                // A relative machine would read a position as a jump.
                if !caps.relative {
                    pointer_event(out, caps, self.buttons, self.side, self.x, self.y);
                }
            }
            // Only a relative machine reads motion.
            DesktopInput::MouseMotion { dx, dy } => {
                if caps.relative {
                    relative_motion(out, caps, self.buttons, self.side, dx, dy);
                }
            }
            DesktopInput::MouseButton { button, pressed } => {
                let (field, bit) = match button {
                    MouseButton::Left => (&mut self.buttons, 0x01),
                    MouseButton::Middle => (&mut self.buttons, 0x02),
                    MouseButton::Right => (&mut self.buttons, 0x04),
                    MouseButton::Back => (&mut self.side, 0x01),
                    MouseButton::Forward => (&mut self.side, 0x02),
                };
                if pressed {
                    *field |= bit;
                } else {
                    *field &= !bit;
                }
                // Forward has no place in a plain PointerEvent.
                if button == MouseButton::Forward && !caps.extended_buttons {
                    return;
                }
                pointer_event(out, caps, self.buttons, self.side, self.x, self.y);
            }
            DesktopInput::Wheel { vertical, units } => {
                let axis = usize::from(!vertical);
                self.wheel[axis] += i32::from(units);
                while self.wheel[axis].abs() >= UNITS_PER_NOTCH {
                    let away = self.wheel[axis] > 0;
                    // Buttons 4 / 5 scroll up / down, 6 / 7 left / right.
                    let bit = match (vertical, away) {
                        (true, true) => 0x08,
                        (true, false) => 0x10,
                        (false, false) => 0x20,
                        (false, true) => 0x40,
                    };
                    pointer_event(out, caps, self.buttons | bit, self.side, self.x, self.y);
                    pointer_event(out, caps, self.buttons, self.side, self.x, self.y);
                    self.wheel[axis] -= UNITS_PER_NOTCH * if away { 1 } else { -1 };
                }
            }
            DesktopInput::ReleaseAll => {
                let held: Vec<((u8, bool), u32)> = self.keys.drain().collect();
                for ((code, extended), keysym) in held {
                    self.key(out, caps, false, keysym, code, extended);
                }
                if self.buttons != 0 || self.side != 0 {
                    self.buttons = 0;
                    self.side = 0;
                    pointer_event(out, caps, 0, 0, self.x, self.y);
                }
                self.wheel = [0, 0];
            }
            DesktopInput::SyncLocks { caps: caps_lock, num, scroll } => {
                // Only against a state the server said: each lock that
                // differs from this machine's is pressed and let go of
                // once, and taken as matching until the server says
                // otherwise (a second sync must not toggle it back).
                let Some(leds) = caps.leds else {
                    return;
                };
                let local = u8::from(scroll) | u8::from(num) << 1 | u8::from(caps_lock) << 2;
                for (bit, keysym, code) in LOCKS {
                    if (leds ^ local) & bit != 0 {
                        self.key(out, caps, true, keysym, code, false);
                        self.key(out, caps, false, keysym, code, false);
                    }
                }
                caps.leds = Some(local);
            }
            // The session's, not wire input from here.
            DesktopInput::Resize { .. } | DesktopInput::LocalClipboard(_) | DesktopInput::Power(_) => {}
        }
    }

    fn key(&mut self, out: &mut Vec<u8>, caps: &Caps, down: bool, keysym: u32, code: u8, extended: bool) {
        if caps.apple {
            // A Mac takes Option as Meta (Screen Sharing's mapping).
            let keysym = match keysym {
                0xffe9 => 0xffe7,
                0xffea => 0xffe8,
                other => other,
            };
            if keysym != 0 {
                key_event(out, down, keysym);
            }
        } else if caps.qemu_keys {
            qemu_key_event(out, down, keysym, code, extended);
        } else if keysym != 0 {
            key_event(out, down, keysym);
        }
    }
}

impl Held {
    #[cfg(test)]
    fn held(&self) -> usize {
        self.keys.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caps(qemu: bool) -> Caps {
        Caps { qemu_keys: qemu, ..Caps::new(800, 600) }
    }

    #[test]
    fn a_release_lets_go_of_the_keysym_its_press_sent() {
        let mut held = Held::default();
        let mut out = Vec::new();
        // Shift+2 pressed as '@', released after Shift as '2': the server
        // must see '@' go up, or it holds it forever.
        held.encode(DesktopInput::KeyPressed { code: 0x03, extended: false, keysym: 0x40 }, &mut caps(false), &mut out);
        held.encode(DesktopInput::KeyReleased { code: 0x03, extended: false, keysym: 0x32 }, &mut caps(false), &mut out);
        assert_eq!(out, [4, 1, 0, 0, 0, 0, 0, 0x40, 4, 0, 0, 0, 0, 0, 0, 0x40]);
    }

    #[test]
    fn a_dead_key_sends_nothing_and_its_composition_goes_with_the_next() {
        let mut held = Held::default();
        let mut out = Vec::new();
        // ´ (ABNT2, scan code 0x1A, no keysym), then a typing á.
        held.encode(DesktopInput::KeyPressed { code: 0x1a, extended: false, keysym: 0 }, &mut caps(true), &mut out);
        held.encode(DesktopInput::KeyReleased { code: 0x1a, extended: false, keysym: 0 }, &mut caps(true), &mut out);
        assert!(out.is_empty(), "the dead key itself goes nowhere");
        held.encode(DesktopInput::KeyPressed { code: 0x1e, extended: false, keysym: 0xe1 }, &mut caps(true), &mut out);
        held.encode(DesktopInput::KeyReleased { code: 0x1e, extended: false, keysym: 0x61 }, &mut caps(true), &mut out);
        // Pressed and let go of as á (with a's scan code beside it).
        assert_eq!(&out[4..8], &[0, 0, 0, 0xe1], "pressed as á");
        assert_eq!(&out[16..20], &[0, 0, 0, 0xe1], "and let go of as á");
        assert_eq!(held.held(), 0);
    }

    #[test]
    fn qemu_keys_carry_the_scan_code_with_the_extended_bit() {
        let mut held = Held::default();
        let mut out = Vec::new();
        // Right Ctrl: E0 1D.
        held.encode(DesktopInput::KeyPressed { code: 0x1d, extended: true, keysym: 0xffe4 }, &mut caps(true), &mut out);
        assert_eq!(out, [255, 0, 0, 1, 0, 0, 0xff, 0xe4, 0, 0, 0, 0x9d]);
    }

    #[test]
    fn the_wheel_clicks_once_per_notch_and_keeps_the_rest() {
        let mut held = Held::default();
        let mut out = Vec::new();
        held.encode(DesktopInput::Wheel { vertical: true, units: 60 }, &mut caps(false), &mut out);
        assert!(out.is_empty(), "half a notch sends nothing yet");
        held.encode(DesktopInput::Wheel { vertical: true, units: 60 }, &mut caps(false), &mut out);
        assert_eq!(out, [5, 0x08, 0, 0, 0, 0, 5, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn a_lost_keyboard_lets_go_of_everything() {
        let mut held = Held::default();
        let mut out = Vec::new();
        held.encode(DesktopInput::KeyPressed { code: 0x1e, extended: false, keysym: 0x61 }, &mut caps(false), &mut out);
        held.encode(DesktopInput::MouseButton { button: MouseButton::Left, pressed: true }, &mut caps(false), &mut out);
        out.clear();
        held.encode(DesktopInput::ReleaseAll, &mut caps(false), &mut out);
        assert_eq!(out, [4, 0, 0, 0, 0, 0, 0, 0x61, 5, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn side_buttons_go_as_button_8_then_in_the_extended_event() {
        let mut held = Held::default();
        let mut out = Vec::new();
        let mut plain = caps(false);
        // Without the extension: back is button 8, forward goes nowhere.
        held.encode(DesktopInput::MouseButton { button: MouseButton::Back, pressed: true }, &mut plain, &mut out);
        assert_eq!(out, [5, 0x80, 0, 0, 0, 0]);
        out.clear();
        held.encode(DesktopInput::MouseButton { button: MouseButton::Forward, pressed: true }, &mut plain, &mut out);
        assert!(out.is_empty());
        // The server took the extension: every event extended, the side
        // buttons in their own byte (back and forward both held now).
        let mut extended = Caps { extended_buttons: true, ..caps(false) };
        held.encode(DesktopInput::MouseButton { button: MouseButton::Left, pressed: true }, &mut extended, &mut out);
        assert_eq!(out, [5, 0x81, 0, 0, 0, 0, 0b11]);
        out.clear();
        held.encode(DesktopInput::MouseMove { x: 3, y: 4 }, &mut extended, &mut out);
        assert_eq!(out, [5, 0x81, 0, 3, 0, 4, 0b11]);
        out.clear();
        // A lost keyboard lets go of the side buttons too.
        held.encode(DesktopInput::ReleaseAll, &mut extended, &mut out);
        assert_eq!(out, [5, 0x80, 0, 3, 0, 4, 0]);
    }

    #[test]
    fn a_lock_sync_toggles_only_what_differs_from_the_server_and_only_once() {
        let mut held = Held::default();
        let mut out = Vec::new();
        let mut caps = caps(false);
        // The server has not said its locks: nothing.
        held.encode(DesktopInput::SyncLocks { caps: true, num: false, scroll: false }, &mut caps, &mut out);
        assert!(out.is_empty());
        // It has Num Lock on; here Caps Lock is on and Num Lock off.
        caps.leds = Some(0b010);
        held.encode(DesktopInput::SyncLocks { caps: true, num: false, scroll: false }, &mut caps, &mut out);
        let num: &[u8] = &[4, 1, 0, 0, 0, 0, 0xff, 0x7f, 4, 0, 0, 0, 0, 0, 0xff, 0x7f];
        let caps_lock: &[u8] = &[4, 1, 0, 0, 0, 0, 0xff, 0xe5, 4, 0, 0, 0, 0, 0, 0xff, 0xe5];
        assert_eq!(out, [num, caps_lock].concat());
        out.clear();
        // The same sync again before the server answers: nothing more.
        held.encode(DesktopInput::SyncLocks { caps: true, num: false, scroll: false }, &mut caps, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn os_repeats_stay_home_while_the_server_repeats_keys_itself() {
        let mut held = Held::default();
        let mut out = Vec::new();
        let mut caps = Caps { server_repeats: true, ..caps(false) };
        held.encode(DesktopInput::KeyPressed { code: 0x1e, extended: false, keysym: 0x61 }, &mut caps, &mut out);
        let pressed = out.len();
        held.encode(DesktopInput::KeyRepeated { code: 0x1e, extended: false, keysym: 0x61 }, &mut caps, &mut out);
        assert_eq!(out.len(), pressed);
    }

    #[test]
    fn a_mac_gets_option_as_meta_its_own_button_bits_and_scroll_messages() {
        let mut caps = caps(false);
        caps.apple = true;
        let mut held = Held::default();
        let mut out = Vec::new();
        held.encode(DesktopInput::KeyPressed { code: 0x38, extended: false, keysym: 0xffe9 }, &mut caps, &mut out);
        held.encode(DesktopInput::KeyReleased { code: 0x38, extended: false, keysym: 0xffe9 }, &mut caps, &mut out);
        assert_eq!(out, [[4, 1, 0, 0, 0, 0, 0xff, 0xe7], [4, 0, 0, 0, 0, 0, 0xff, 0xe7]].concat());
        // Right goes as RFB's middle bit, middle as its right bit.
        out.clear();
        held.encode(DesktopInput::MouseMove { x: 7, y: 9 }, &mut caps, &mut out);
        held.encode(DesktopInput::MouseButton { button: MouseButton::Right, pressed: true }, &mut caps, &mut out);
        held.encode(DesktopInput::MouseButton { button: MouseButton::Middle, pressed: true }, &mut caps, &mut out);
        assert_eq!(out, [[5, 0, 0, 7, 0, 9], [5, 2, 0, 7, 0, 9], [5, 6, 0, 7, 0, 9]].concat());
        // A notch up: the buttons held, then the scroll message at the
        // pointer, then the buttons again (no wheel bit ever on the wire).
        out.clear();
        held.encode(DesktopInput::Wheel { vertical: true, units: 120 }, &mut caps, &mut out);
        assert_eq!(&out[..6], &[5, 6, 0, 7, 0, 9]);
        let scroll = &out[6..64];
        assert_eq!(&scroll[..8], &[0x17, 0, 0, 54, 0, 1, 0, 11]);
        assert_eq!(&scroll[8..12], &[0, 0, 0, 1], "dx 0, dy +1");
        assert_eq!(&scroll[18..22], &65536u32.to_be_bytes());
        assert_eq!(&scroll[30..34], &1u32.to_be_bytes());
        assert_eq!(&scroll[46..50], &1u32.to_be_bytes());
        assert_eq!(&scroll[54..58], &[0, 7, 0, 9]);
        assert_eq!(&out[64..], &[5, 6, 0, 7, 0, 9]);
        // Right on the horizontal wheel is negative.
        out.clear();
        held.encode(DesktopInput::Wheel { vertical: false, units: 120 }, &mut caps, &mut out);
        assert_eq!(&out[6 + 8..6 + 12], &[0xff, 0xff, 0, 0]);
    }

    #[test]
    fn a_relative_machine_gets_motion_around_0x7fff_and_never_a_position() {
        let mut caps = caps(false);
        caps.relative = true;
        let mut held = Held::default();
        let mut out = Vec::new();
        // A position is a jump to such a machine: not sent.
        held.encode(DesktopInput::MouseMove { x: 10, y: 10 }, &mut caps, &mut out);
        assert!(out.is_empty());
        held.encode(DesktopInput::MouseMotion { dx: 5, dy: -3 }, &mut caps, &mut out);
        assert_eq!(out, [5, 0, 0x80, 0x04, 0x7f, 0xfc]);
        // Buttons move nothing.
        out.clear();
        held.encode(DesktopInput::MouseButton { button: MouseButton::Left, pressed: true }, &mut caps, &mut out);
        assert_eq!(out, [5, 1, 0x7f, 0xff, 0x7f, 0xff]);
        // A move larger than one event holds goes as several.
        out.clear();
        held.encode(DesktopInput::MouseMotion { dx: 40_000, dy: 0 }, &mut caps, &mut out);
        assert_eq!(out.len(), 12);
        assert_eq!(&out[2..4], &0xFFFEu16.to_be_bytes());
        assert_eq!(&out[8..10], &(0x7FFFu16 + (40_000 - 32_767) as u16).to_be_bytes());
        // The hold let go mid-drag: everything released, still at 0x7FFF.
        out.clear();
        held.encode(DesktopInput::ReleaseAll, &mut caps, &mut out);
        assert_eq!(out, [5, 0, 0x7f, 0xff, 0x7f, 0xff]);
        // Back to positions: motion is not sent.
        caps.relative = false;
        out.clear();
        held.encode(DesktopInput::MouseMotion { dx: 5, dy: 5 }, &mut caps, &mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn clipboard_text_goes_as_latin1_with_lf() {
        let mut out = Vec::new();
        cut_text(&mut out, "café\r\nок");
        assert_eq!(out, [6, 0, 0, 0, 0, 0, 0, 7, b'c', b'a', b'f', 0xe9, b'\n', b'?', b'?']);
    }
}
