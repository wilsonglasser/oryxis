//! The physical key under the user's finger, as an RDP server wants it:
//! a PS/2 scan code set 1 make code, plus whether it is an extended
//! (E0-prefixed) key. RDP speaks keys, not characters: the server applies
//! ITS keyboard layout, which is how a remote Windows gets the same key
//! the user pressed whatever layout this machine types with.

use iced::keyboard::key::Code;

/// The lock keys of this machine, as a desktop is told them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LockKeys {
    pub caps: bool,
    pub num: bool,
    pub scroll: bool,
}

/// The lock keys' state here, where the OS says it: Windows. Elsewhere
/// `None` (winit reports no lock state), and the desktop keeps its own.
#[cfg(windows)]
pub(crate) fn local_lock_keys() -> Option<LockKeys> {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CAPITAL, VK_NUMLOCK, VK_SCROLL};
    // The low bit of `GetKeyState` is the toggle; it never fails.
    let toggled = |vk: u16| unsafe { GetKeyState(i32::from(vk)) } & 1 != 0;
    Some(LockKeys { caps: toggled(VK_CAPITAL), num: toggled(VK_NUMLOCK), scroll: toggled(VK_SCROLL) })
}

#[cfg(not(windows))]
pub(crate) fn local_lock_keys() -> Option<LockKeys> {
    None
}

/// The keyboard layout this machine types with, as the server is told it
/// (a KLID, `0x00010416` for ABNT2): the server then turns the scan codes
/// into the characters printed on the user's keys, as `mstsc` does. Where
/// the OS has no such id, 0 (the server's own default).
#[cfg(windows)]
pub(crate) fn local_keyboard_layout() -> u32 {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayoutNameW;
    // KL_NAMELENGTH: eight hex digits and the terminator.
    let mut name = [0u16; 9];
    if unsafe { GetKeyboardLayoutNameW(name.as_mut_ptr()) } == 0 {
        return 0;
    }
    parse_klid(&String::from_utf16_lossy(&name[..8])).unwrap_or(0)
}

#[cfg(not(windows))]
pub(crate) fn local_keyboard_layout() -> u32 {
    0
}

/// A KLID as Windows writes it: eight hex digits.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn parse_klid(text: &str) -> Option<u32> {
    if text.len() != 8 {
        return None;
    }
    u32::from_str_radix(text, 16).ok()
}

/// The scan code of a key, or `None` for a key the protocol has no code
/// for (the caller falls back to the character it typed, if any).
pub(crate) fn scancode(code: Code) -> Option<(u8, bool)> {
    let plain = |c: u8| Some((c, false));
    let extended = |c: u8| Some((c, true));
    match code {
        Code::Escape => plain(0x01),
        Code::Digit1 => plain(0x02),
        Code::Digit2 => plain(0x03),
        Code::Digit3 => plain(0x04),
        Code::Digit4 => plain(0x05),
        Code::Digit5 => plain(0x06),
        Code::Digit6 => plain(0x07),
        Code::Digit7 => plain(0x08),
        Code::Digit8 => plain(0x09),
        Code::Digit9 => plain(0x0A),
        Code::Digit0 => plain(0x0B),
        Code::Minus => plain(0x0C),
        Code::Equal => plain(0x0D),
        Code::Backspace => plain(0x0E),
        Code::Tab => plain(0x0F),
        Code::KeyQ => plain(0x10),
        Code::KeyW => plain(0x11),
        Code::KeyE => plain(0x12),
        Code::KeyR => plain(0x13),
        Code::KeyT => plain(0x14),
        Code::KeyY => plain(0x15),
        Code::KeyU => plain(0x16),
        Code::KeyI => plain(0x17),
        Code::KeyO => plain(0x18),
        Code::KeyP => plain(0x19),
        Code::BracketLeft => plain(0x1A),
        Code::BracketRight => plain(0x1B),
        Code::Enter => plain(0x1C),
        Code::ControlLeft => plain(0x1D),
        Code::KeyA => plain(0x1E),
        Code::KeyS => plain(0x1F),
        Code::KeyD => plain(0x20),
        Code::KeyF => plain(0x21),
        Code::KeyG => plain(0x22),
        Code::KeyH => plain(0x23),
        Code::KeyJ => plain(0x24),
        Code::KeyK => plain(0x25),
        Code::KeyL => plain(0x26),
        Code::Semicolon => plain(0x27),
        Code::Quote => plain(0x28),
        Code::Backquote => plain(0x29),
        Code::ShiftLeft => plain(0x2A),
        Code::Backslash => plain(0x2B),
        Code::KeyZ => plain(0x2C),
        Code::KeyX => plain(0x2D),
        Code::KeyC => plain(0x2E),
        Code::KeyV => plain(0x2F),
        Code::KeyB => plain(0x30),
        Code::KeyN => plain(0x31),
        Code::KeyM => plain(0x32),
        Code::Comma => plain(0x33),
        Code::Period => plain(0x34),
        Code::Slash => plain(0x35),
        Code::ShiftRight => plain(0x36),
        Code::NumpadMultiply | Code::NumpadStar => plain(0x37),
        Code::AltLeft => plain(0x38),
        Code::Space => plain(0x39),
        Code::CapsLock => plain(0x3A),
        Code::F1 => plain(0x3B),
        Code::F2 => plain(0x3C),
        Code::F3 => plain(0x3D),
        Code::F4 => plain(0x3E),
        Code::F5 => plain(0x3F),
        Code::F6 => plain(0x40),
        Code::F7 => plain(0x41),
        Code::F8 => plain(0x42),
        Code::F9 => plain(0x43),
        Code::F10 => plain(0x44),
        Code::NumLock => plain(0x45),
        Code::ScrollLock => plain(0x46),
        Code::Numpad7 => plain(0x47),
        Code::Numpad8 => plain(0x48),
        Code::Numpad9 => plain(0x49),
        Code::NumpadSubtract => plain(0x4A),
        Code::Numpad4 => plain(0x4B),
        Code::Numpad5 => plain(0x4C),
        Code::Numpad6 => plain(0x4D),
        Code::NumpadAdd => plain(0x4E),
        Code::Numpad1 => plain(0x4F),
        Code::Numpad2 => plain(0x50),
        Code::Numpad3 => plain(0x51),
        Code::Numpad0 => plain(0x52),
        Code::NumpadDecimal => plain(0x53),
        Code::IntlBackslash => plain(0x56),
        Code::F11 => plain(0x57),
        Code::F12 => plain(0x58),
        Code::NumpadEqual => plain(0x59),
        Code::F13 => plain(0x64),
        Code::F14 => plain(0x65),
        Code::F15 => plain(0x66),
        Code::F16 => plain(0x67),
        Code::F17 => plain(0x68),
        Code::F18 => plain(0x69),
        Code::F19 => plain(0x6A),
        Code::F20 => plain(0x6B),
        Code::F21 => plain(0x6C),
        Code::F22 => plain(0x6D),
        Code::F23 => plain(0x6E),
        Code::KanaMode => plain(0x70),
        Code::Lang2 => plain(0x71),
        Code::Lang1 => plain(0x72),
        Code::Lang4 => plain(0x77),
        Code::Lang3 => plain(0x78),
        Code::IntlRo => plain(0x73),
        Code::F24 => plain(0x76),
        Code::Convert => plain(0x79),
        Code::NonConvert => plain(0x7B),
        Code::IntlYen => plain(0x7D),
        Code::NumpadComma => plain(0x7E),
        Code::Undo => extended(0x08),
        Code::Paste => extended(0x0A),
        Code::MediaTrackPrevious => extended(0x10),
        Code::Cut => extended(0x17),
        Code::Copy => extended(0x18),
        Code::MediaTrackNext => extended(0x19),
        Code::NumpadEnter => extended(0x1C),
        Code::ControlRight => extended(0x1D),
        Code::AudioVolumeMute => extended(0x20),
        Code::LaunchApp2 => extended(0x21),
        Code::MediaPlayPause => extended(0x22),
        Code::MediaStop => extended(0x24),
        Code::Eject => extended(0x2C),
        Code::AudioVolumeDown => extended(0x2E),
        Code::AudioVolumeUp => extended(0x30),
        Code::BrowserHome => extended(0x32),
        Code::NumpadDivide => extended(0x35),
        Code::PrintScreen => extended(0x37),
        Code::AltRight => extended(0x38),
        Code::Help => extended(0x3B),
        Code::Home => extended(0x47),
        Code::ArrowUp => extended(0x48),
        Code::PageUp => extended(0x49),
        Code::ArrowLeft => extended(0x4B),
        Code::ArrowRight => extended(0x4D),
        Code::End => extended(0x4F),
        Code::ArrowDown => extended(0x50),
        Code::PageDown => extended(0x51),
        Code::Insert => extended(0x52),
        Code::Delete => extended(0x53),
        Code::SuperLeft | Code::Meta => extended(0x5B),
        Code::SuperRight => extended(0x5C),
        Code::ContextMenu => extended(0x5D),
        Code::Power => extended(0x5E),
        Code::Sleep => extended(0x5F),
        Code::WakeUp => extended(0x63),
        Code::BrowserSearch => extended(0x65),
        Code::BrowserFavorites => extended(0x66),
        Code::BrowserRefresh => extended(0x67),
        Code::BrowserStop => extended(0x68),
        Code::BrowserForward => extended(0x69),
        Code::BrowserBack => extended(0x6A),
        Code::LaunchApp1 => extended(0x6B),
        Code::LaunchMail => extended(0x6C),
        Code::MediaSelect => extended(0x6D),
        // Pause is E1 1D 45 on the wire of a keyboard, which a fast-path
        // event cannot carry: the caller sends it as Ctrl + NumLock, as
        // FreeRDP does. The rest have no scan code in set 1.
        _ => None,
    }
}

/// The X11 keysym of a key as THIS machine's layout types it, for a VNC
/// desktop (RDP ignores it): a named key by its keysym (the left or right
/// modifier, the keypad's own keys by `location`); a character by the text
/// the press produced when it is one printable character (a dead key's
/// composition, ´ then a = á on ABNT2, arrives only there), else by the
/// character `modified_key` gives (Shift and AltGr applied, Ctrl not, which
/// is what an X server expects alongside the modifier's own press);
/// Latin-1 as itself and anything else as `0x0100_0000 + code point`. 0
/// when the key types nothing a keysym names (a dead key itself).
pub(crate) fn keysym(
    key: &iced::keyboard::Key,
    modified_key: &iced::keyboard::Key,
    text: Option<&str>,
    location: iced::keyboard::Location,
) -> u32 {
    use iced::keyboard::{Key, Location, key::Named};
    let right = location == Location::Right;
    let pad = location == Location::Numpad;
    let mut typed = text.unwrap_or_default().chars();
    if let (Some(c), None) = (typed.next(), typed.next())
        && !c.is_control()
        && !matches!(modified_key, Key::Named(_))
    {
        return character_keysym(c, pad);
    }
    match modified_key {
        Key::Named(named) => match named {
            Named::Enter if pad => 0xff8d,
            Named::Enter => 0xff0d,
            Named::Tab => 0xff09,
            Named::Backspace => 0xff08,
            Named::Escape => 0xff1b,
            Named::Delete if pad => 0xff9f,
            Named::Delete => 0xffff,
            Named::Insert if pad => 0xff9e,
            Named::Insert => 0xff63,
            Named::Home if pad => 0xff95,
            Named::Home => 0xff50,
            Named::End if pad => 0xff9c,
            Named::End => 0xff57,
            Named::PageUp if pad => 0xff9a,
            Named::PageUp => 0xff55,
            Named::PageDown if pad => 0xff9b,
            Named::PageDown => 0xff56,
            Named::ArrowLeft if pad => 0xff96,
            Named::ArrowLeft => 0xff51,
            Named::ArrowUp if pad => 0xff97,
            Named::ArrowUp => 0xff52,
            Named::ArrowRight if pad => 0xff98,
            Named::ArrowRight => 0xff53,
            Named::ArrowDown if pad => 0xff99,
            Named::ArrowDown => 0xff54,
            Named::Clear => 0xff0b,
            Named::Space => 0x20,
            Named::Shift if right => 0xffe2,
            Named::Shift => 0xffe1,
            Named::Control if right => 0xffe4,
            Named::Control => 0xffe3,
            Named::Alt if right => 0xffea,
            Named::Alt => 0xffe9,
            // ISO_Level3_Shift: what AltGr is to an X server.
            Named::AltGraph => 0xfe03,
            Named::Super | Named::Meta | Named::Hyper if right => 0xffec,
            Named::Super | Named::Meta | Named::Hyper => 0xffeb,
            Named::CapsLock => 0xffe5,
            Named::NumLock => 0xff7f,
            Named::ScrollLock => 0xff14,
            Named::PrintScreen => 0xff61,
            Named::Pause => 0xff13,
            Named::ContextMenu => 0xff67,
            named => function_key(named).unwrap_or(0),
        },
        Key::Character(text) => {
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                // A character the modifiers turned into a control code
                // (or nothing printable): the key's own character instead.
                (Some(c), None) if !c.is_control() => character_keysym(c, pad),
                _ => match key {
                    Key::Character(own) => own.chars().next().filter(|c| !c.is_control()).map_or(0, |c| character_keysym(c, pad)),
                    _ => 0,
                },
            }
        }
        Key::Unidentified => 0,
    }
}

/// F1 to F24: `0xffbe` up.
fn function_key(named: &iced::keyboard::key::Named) -> Option<u32> {
    use iced::keyboard::key::Named::*;
    let index = [
        F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20, F21, F22, F23, F24,
    ]
    .iter()
    .position(|f| f == named)?;
    Some(0xffbe + index as u32)
}

fn character_keysym(c: char, pad: bool) -> u32 {
    if pad {
        // The keypad's own keysyms, so a server tells them from the main
        // block's (a game, a calculator, NumLock-aware programs).
        match c {
            '0'..='9' => return 0xffb0 + (c as u32 - '0' as u32),
            '*' => return 0xffaa,
            '+' => return 0xffab,
            '-' => return 0xffad,
            '.' | ',' => return 0xffae,
            '/' => return 0xffaf,
            _ => {}
        }
    }
    match c as u32 {
        code @ (0x20..=0x7e | 0xa0..=0xff) => code,
        code => 0x0100_0000 + code,
    }
}

#[cfg(test)]
mod tests {
    use super::{keysym, scancode};

    #[test]
    fn a_klid_reads_as_the_layout_id() {
        assert_eq!(super::parse_klid("00010416"), Some(0x0001_0416));
        assert_eq!(super::parse_klid("00000409"), Some(0x0000_0409));
        assert_eq!(super::parse_klid("0409"), None);
        assert_eq!(super::parse_klid("0001041G"), None);
    }
    use iced::keyboard::key::Code;

    #[test]
    fn keys_map_to_their_set_1_codes() {
        assert_eq!(scancode(Code::KeyA), Some((0x1E, false)));
        assert_eq!(scancode(Code::Enter), Some((0x1C, false)));
        assert_eq!(scancode(Code::NumpadEnter), Some((0x1C, true)));
        assert_eq!(scancode(Code::ControlRight), Some((0x1D, true)));
        assert_eq!(scancode(Code::ArrowLeft), Some((0x4B, true)));
        assert_eq!(scancode(Code::Delete), Some((0x53, true)));
        assert_eq!(scancode(Code::SuperLeft), Some((0x5B, true)));
        assert_eq!(scancode(Code::F12), Some((0x58, false)));
        assert_eq!(scancode(Code::NumLock), Some((0x45, false)));
        assert_eq!(scancode(Code::PrintScreen), Some((0x37, true)));
        assert_eq!(scancode(Code::Lang1), Some((0x72, false)));
        assert_eq!(scancode(Code::Pause), None);
    }

    #[test]
    fn the_keysym_is_what_this_layout_types() {
        use iced::keyboard::{Key, Location, key::Named};
        let ch = |c: &str| Key::Character(c.into());
        // Shift applied: the shifted character (ABNT2's Shift+6 is the
        // diaeresis, a Latin-1 keysym; a US Shift+2 is '@').
        assert_eq!(keysym(&ch("2"), &ch("@"), None, Location::Standard), 0x40);
        assert_eq!(keysym(&ch("6"), &ch("\u{a8}"), None, Location::Standard), 0xa8);
        // Outside Latin-1: the Unicode keysym.
        assert_eq!(keysym(&ch("с"), &ch("с"), Some("с"), Location::Standard), 0x0100_0441);
        // A dead key's composition arrives in the text: á, not a.
        assert_eq!(keysym(&ch("a"), &ch("a"), Some("á"), Location::Standard), 0xe1);
        // The dead key itself types nothing a keysym names.
        assert_eq!(keysym(&Key::Unidentified, &Key::Unidentified, None, Location::Standard), 0);
        // Left and right modifiers, the keypad apart from the main block.
        assert_eq!(keysym(&Key::Named(Named::Shift), &Key::Named(Named::Shift), None, Location::Right), 0xffe2);
        assert_eq!(keysym(&ch("7"), &ch("7"), Some("7"), Location::Numpad), 0xffb7);
        assert_eq!(keysym(&Key::Named(Named::Enter), &Key::Named(Named::Enter), Some("\r"), Location::Numpad), 0xff8d);
        assert_eq!(keysym(&Key::Named(Named::F12), &Key::Named(Named::F12), None, Location::Standard), 0xffc9);
        // A control code from the modifiers (Ctrl+A's text) falls back to
        // the key itself.
        assert_eq!(keysym(&ch("a"), &ch("a"), Some("\u{1}"), Location::Standard), 0x61);
        assert_eq!(keysym(&ch("a"), &ch("\u{1}"), None, Location::Standard), 0x61);
        // Space is a named key whose text is " ": still the space keysym.
        assert_eq!(keysym(&Key::Named(Named::Space), &Key::Named(Named::Space), Some(" "), Location::Standard), 0x20);
    }
}
