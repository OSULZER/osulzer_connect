//! Keys by their place on the keyboard (egui's physical key) as PC scancodes (set 1), so the
//! server's keyboard layout decides the character, like mstsc does.

use egui::Key;
use ironrdp_input::Scancode;

/// The scancode of a key; None for names of characters (`Colon`, `Pipe`, …, which never come as
/// a physical key) and keys a PC keyboard has not.
pub fn scancode(k: Key) -> Option<Scancode> {
    let (ext, code): (bool, u8) = match k {
        Key::Escape => (false, 0x01),
        Key::Num1 => (false, 0x02),
        Key::Num2 => (false, 0x03),
        Key::Num3 => (false, 0x04),
        Key::Num4 => (false, 0x05),
        Key::Num5 => (false, 0x06),
        Key::Num6 => (false, 0x07),
        Key::Num7 => (false, 0x08),
        Key::Num8 => (false, 0x09),
        Key::Num9 => (false, 0x0A),
        Key::Num0 => (false, 0x0B),
        Key::Minus => (false, 0x0C),
        Key::Equals => (false, 0x0D),
        Key::Backspace => (false, 0x0E),
        Key::Tab => (false, 0x0F),
        Key::Q => (false, 0x10),
        Key::W => (false, 0x11),
        Key::E => (false, 0x12),
        Key::R => (false, 0x13),
        Key::T => (false, 0x14),
        Key::Y => (false, 0x15),
        Key::U => (false, 0x16),
        Key::I => (false, 0x17),
        Key::O => (false, 0x18),
        Key::P => (false, 0x19),
        Key::OpenBracket => (false, 0x1A),
        Key::CloseBracket => (false, 0x1B),
        Key::Enter => (false, 0x1C),
        Key::ControlLeft => (false, 0x1D),
        Key::A => (false, 0x1E),
        Key::S => (false, 0x1F),
        Key::D => (false, 0x20),
        Key::F => (false, 0x21),
        Key::G => (false, 0x22),
        Key::H => (false, 0x23),
        Key::J => (false, 0x24),
        Key::K => (false, 0x25),
        Key::L => (false, 0x26),
        Key::Semicolon => (false, 0x27),
        Key::Quote => (false, 0x28),
        Key::Backtick => (false, 0x29),
        Key::ShiftLeft => (false, 0x2A),
        Key::Backslash => (false, 0x2B),
        Key::Z => (false, 0x2C),
        Key::X => (false, 0x2D),
        Key::C => (false, 0x2E),
        Key::V => (false, 0x2F),
        Key::B => (false, 0x30),
        Key::N => (false, 0x31),
        Key::M => (false, 0x32),
        Key::Comma => (false, 0x33),
        Key::Period => (false, 0x34),
        Key::Slash => (false, 0x35),
        Key::ShiftRight => (false, 0x36),
        Key::AltLeft => (false, 0x38),
        Key::Space => (false, 0x39),
        Key::F1 => (false, 0x3B),
        Key::F2 => (false, 0x3C),
        Key::F3 => (false, 0x3D),
        Key::F4 => (false, 0x3E),
        Key::F5 => (false, 0x3F),
        Key::F6 => (false, 0x40),
        Key::F7 => (false, 0x41),
        Key::F8 => (false, 0x42),
        Key::F9 => (false, 0x43),
        Key::F10 => (false, 0x44),
        // keypad + (egui's only `Plus` that is a physical key)
        Key::Plus => (false, 0x4E),
        Key::IntlBackslash => (false, 0x56),
        Key::F11 => (false, 0x57),
        Key::F12 => (false, 0x58),
        Key::F13 => (false, 0x64),
        Key::F14 => (false, 0x65),
        Key::F15 => (false, 0x66),
        Key::F16 => (false, 0x67),
        Key::F17 => (false, 0x68),
        Key::F18 => (false, 0x69),
        Key::F19 => (false, 0x6A),
        Key::F20 => (false, 0x6B),
        Key::F21 => (false, 0x6C),
        Key::F22 => (false, 0x6D),
        Key::F23 => (false, 0x6E),
        Key::F24 => (false, 0x76),
        Key::ControlRight => (true, 0x1D),
        Key::AltRight => (true, 0x38),
        Key::Home => (true, 0x47),
        Key::ArrowUp => (true, 0x48),
        Key::PageUp => (true, 0x49),
        Key::ArrowLeft => (true, 0x4B),
        Key::ArrowRight => (true, 0x4D),
        Key::End => (true, 0x4F),
        Key::ArrowDown => (true, 0x50),
        Key::PageDown => (true, 0x51),
        Key::Insert => (true, 0x52),
        Key::Delete => (true, 0x53),
        Key::SuperLeft => (true, 0x5B),
        Key::SuperRight => (true, 0x5C),
        Key::BrowserBack => (true, 0x6A),
        _ => return None,
    };
    Some(Scancode::from_u8(ext, code))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sc(k: Key) -> Option<(bool, u8)> {
        scancode(k).map(|s| s.as_u8())
    }

    #[test]
    fn letters_and_digits_have_their_scancodes() {
        assert_eq!(sc(Key::A), Some((false, 0x1E)));
        assert_eq!(sc(Key::Z), Some((false, 0x2C)));
        assert_eq!(sc(Key::Y), Some((false, 0x15)));
        assert_eq!(sc(Key::Num1), Some((false, 0x02)));
        assert_eq!(sc(Key::Num0), Some((false, 0x0B)));
    }

    #[test]
    fn the_arrows_are_extended() {
        assert_eq!(sc(Key::ArrowLeft), Some((true, 0x4B)));
        assert_eq!(sc(Key::ArrowUp), Some((true, 0x48)));
    }

    #[test]
    fn function_keys_and_editing_keys() {
        assert_eq!(sc(Key::F1), Some((false, 0x3B)));
        assert_eq!(sc(Key::F12), Some((false, 0x58)));
        assert_eq!(sc(Key::Escape), Some((false, 0x01)));
        assert_eq!(sc(Key::Enter), Some((false, 0x1C)));
        assert_eq!(sc(Key::Backspace), Some((false, 0x0E)));
        assert_eq!(sc(Key::Tab), Some((false, 0x0F)));
        assert_eq!(sc(Key::Space), Some((false, 0x39)));
        assert_eq!(sc(Key::Delete), Some((true, 0x53)));
    }

    #[test]
    fn modifiers_and_altgr_are_keys_of_their_own() {
        assert_eq!(sc(Key::ShiftLeft), Some((false, 0x2A)));
        assert_eq!(sc(Key::ControlLeft), Some((false, 0x1D)));
        assert_eq!(sc(Key::AltLeft), Some((false, 0x38)));
        // AltGr on a German keyboard (@, \, €)
        assert_eq!(sc(Key::AltRight), Some((true, 0x38)));
        // the <>| key next to the left Shift
        assert_eq!(sc(Key::IntlBackslash), Some((false, 0x56)));
    }

    #[test]
    fn every_egui_key_but_a_few_has_a_scancode() {
        // only names for characters (never a physical key) and keys a PC keyboard does not have
        let none = [
            Key::Copy, Key::Cut, Key::Paste, Key::Colon, Key::Pipe, Key::Questionmark, Key::Exclamationmark, Key::OpenCurlyBracket, Key::CloseCurlyBracket,
            Key::F25, Key::F26, Key::F27, Key::F28, Key::F29, Key::F30, Key::F31, Key::F32, Key::F33, Key::F34, Key::F35,
        ];
        for k in Key::ALL {
            assert_eq!(scancode(*k).is_none(), none.contains(k), "{k:?}");
        }
    }
}
