//! Keys, mouse buttons and wheel notches, by where they sit rather than by
//! what the keyboard's layout prints on them: a key is its scan code, so
//! W A S D stay under the same fingers on every layout. Names are the US
//! keycaps' (`W`, `LShift`, `Num8`, `Grave`, `Mouse4`, `WheelDown`).

/// How many keys there are, mouse included: every [`Key`] indexes below.
pub const KEYS: usize = 0x10B;

/// Raw Input's flag of a key released.
const BREAK: u16 = 1;

/// Raw Input's flag of a key sent with the `E0` prefix.
const E0: u16 = 2;

/// Raw Input's flag of a key sent with the `E1` prefix.
const E1: u16 = 4;

/// The virtual-key code Windows gives keys it made up itself.
const MADE_UP: u16 = 0xFF;

/// Num Lock's scan code, sent with or without `E0` by different
/// keyboards; Pause, which shares it, comes with `E1`.
const NUM_LOCK: u8 = 0x45;

/// A key, a mouse button or a direction of the mouse wheel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key(u16);

impl Key {
    /// The key with scan code `code`, `E0`-prefixed when `extended`.
    #[must_use]
    pub const fn scan(code: u8, extended: bool) -> Self {
        Self((code as u16 & 0x7F) | if extended { 0x80 } else { 0 })
    }

    /// Pause, the one key sent with the `E1` prefix.
    pub const PAUSE: Self = Self(0x100);

    /// Mouse button `number`, 1 the primary to 5.
    #[must_use]
    pub const fn mouse(number: u8) -> Self {
        Self(0x100 + (number as u16).saturating_sub(1) % 5 + 1)
    }

    /// The wheel turned away from the player.
    pub const WHEEL_UP: Self = Self(0x106);

    /// The wheel turned towards the player.
    pub const WHEEL_DOWN: Self = Self(0x107);

    /// The wheel tilted left.
    pub const WHEEL_LEFT: Self = Self(0x108);

    /// The wheel tilted right.
    pub const WHEEL_RIGHT: Self = Self(0x109);

    /// The mouse's motion: never bound, it stands for the mouse where a
    /// prompt asks for the stick it moves.
    pub const MOTION: Self = Self(0x10A);

    /// Its place among [`KEYS`].
    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    /// The key at `index`, if any.
    #[must_use]
    pub fn from_index(index: usize) -> Option<Self> {
        (index < KEYS)
            .then(|| u16::try_from(index).ok().map(Self))
            .flatten()
    }

    /// The scan code of a keyboard key and whether it is sent with the
    /// `E0` prefix; none for Pause, a mouse button or the wheel.
    #[must_use]
    pub(crate) const fn scan_code(self) -> Option<(u8, bool)> {
        if self.0 >= 0x100 {
            return None;
        }
        Some(((self.0 & 0x7F) as u8, self.0 & 0x80 != 0))
    }

    /// Whether it is a direction of the wheel, which has no held state.
    #[must_use]
    pub const fn is_wheel(self) -> bool {
        self.0 >= 0x106 && self.0 <= 0x109
    }

    /// Whether it is a mouse button.
    #[must_use]
    pub const fn is_mouse_button(self) -> bool {
        self.0 >= 0x101 && self.0 <= 0x105
    }

    /// The number of the mouse button it is, 1 the primary to 5.
    #[must_use]
    pub fn mouse_number(self) -> Option<u8> {
        self.is_mouse_button()
            .then(|| u8::try_from(self.0 - 0x100).ok())
            .flatten()
    }

    /// Whether it is Alt, which presses nothing until held a moment, so
    /// that Alt+Tab and Alt+Enter never reach the game.
    #[must_use]
    pub fn is_alt(self) -> bool {
        self == LALT || self == RALT
    }

    /// Whether Ravana keeps it for itself: its own hotkeys, F5 while it
    /// switches the keys on foot in a seat, the Windows keys and Print
    /// Screen.
    #[must_use]
    pub fn is_reserved(self) -> bool {
        RESERVED.contains(&self) || (self == F5 && crate::afoot::wanted())
    }

    /// The name of the key, as `ravana.toml` writes it.
    #[must_use]
    pub fn name(self) -> &'static str {
        NAMES
            .iter()
            .find(|(key, _)| *key == self)
            .map_or("?", |(_, name)| name)
    }

    /// The key `name` names, any case, by its name or a common other name.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        let wanted = name.trim();
        NAMES
            .iter()
            .chain(ALIASES)
            .find(|(_, known)| known.eq_ignore_ascii_case(wanted))
            .map(|(key, _)| *key)
    }

    /// Every key that has a name, in the order `ravana controls` lists
    /// them.
    pub fn all() -> impl Iterator<Item = Self> {
        NAMES.iter().map(|(key, _)| *key)
    }
}

/// The left Alt key.
pub const LALT: Key = Key::scan(0x38, false);

/// The right Alt key.
pub const RALT: Key = Key::scan(0x38, true);

/// The left Ctrl key.
pub const LCTRL: Key = Key::scan(0x1D, false);

/// The left Shift key.
pub const LSHIFT: Key = Key::scan(0x2A, false);

/// The right Shift key.
pub const RSHIFT: Key = Key::scan(0x36, false);

/// The Enter key.
pub const ENTER: Key = Key::scan(0x1C, false);

/// The Esc key.
pub const ESC: Key = Key::scan(0x01, false);

/// The Tab key.
pub const TAB: Key = Key::scan(0x0F, false);

/// The space bar.
pub const SPACE: Key = Key::scan(0x39, false);

/// F4, Ravana's settings menu, which with Alt closes the window.
pub const F4: Key = Key::scan(0x3E, false);

/// F5, Ravana's switch for the keys on foot in a vehicle's seat.
const F5: Key = Key::scan(0x3F, false);

/// F9, Ravana's switch for the mouse's capture.
pub const F9: Key = Key::scan(0x43, false);

/// Keys Ravana keeps: F1 to F4 for its panels and menu, F7 for first
/// person, F9, the Windows keys and Print Screen.
const RESERVED: [Key; 9] = [
    Key::scan(0x3B, false),
    Key::scan(0x3C, false),
    Key::scan(0x3D, false),
    F4,
    Key::scan(0x41, false),
    F9,
    Key::scan(0x5B, true),
    Key::scan(0x5C, true),
    Key::scan(0x37, true),
];

/// What a key report from Raw Input says happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stroke {
    /// The key went down, or repeats while held.
    Down(Key),
    /// The key went up.
    Up(Key),
}

/// The stroke a Raw Input keyboard report gives: its scan code `code`,
/// its `flags` and its virtual-key code `virtual_key`. `None` for the keys
/// Windows makes up: the shifts it adds around navigation keys while Num
/// Lock is on, the second half of Pause, and reports of no key.
#[must_use]
pub fn stroke(code: u16, flags: u16, virtual_key: u16) -> Option<Stroke> {
    if virtual_key == MADE_UP || code == 0 || code > 0x7F {
        return None;
    }
    let code = u8::try_from(code).ok()?;
    let key = if flags & E1 != 0 {
        (code == 0x1D).then_some(Key::PAUSE)?
    } else if code == NUM_LOCK {
        Key::scan(NUM_LOCK, false)
    } else if flags & E0 != 0 {
        if code == 0x2A || code == 0x36 {
            return None;
        }
        Key::scan(code, true)
    } else {
        Key::scan(code, false)
    };
    Some(if flags & BREAK != 0 {
        Stroke::Up(key)
    } else {
        Stroke::Down(key)
    })
}

/// Drops from `strokes` the left Ctrl that the `AltGr` key of many
/// layouts sends just before the right Alt, so `AltGr` never crouches.
pub fn drop_altgr_ctrl(strokes: &mut Vec<Stroke>) {
    let mut index = 0;
    while index < strokes.len() {
        let fake = matches!(strokes[index], Stroke::Down(key) if key == LCTRL)
            && matches!(strokes.get(index + 1), Some(Stroke::Down(key)) if *key == RALT);
        if fake {
            strokes.remove(index);
        } else {
            index += 1;
        }
    }
}

/// The virtual key of the numeric keypad's number or point a key of scan
/// code `code`, `E0`-prefixed when `extended`, is with Num Lock on: Windows
/// names the key by its arrow or other key, as with Num Lock off.
#[must_use]
pub(crate) const fn keypad_number(code: u8, extended: bool) -> Option<u32> {
    if extended {
        return None;
    }
    let number = match code {
        0x52 => 0x60,
        0x4F => 0x61,
        0x50 => 0x62,
        0x51 => 0x63,
        0x4B => 0x64,
        0x4C => 0x65,
        0x4D => 0x66,
        0x47 => 0x67,
        0x48 => 0x68,
        0x49 => 0x69,
        0x53 => 0x6E,
        _ => return None,
    };
    Some(number)
}

/// Every named key and its US keycap name.
const NAMES: &[(Key, &str)] = &[
    (Key::scan(0x01, false), "Esc"),
    (Key::scan(0x3B, false), "F1"),
    (Key::scan(0x3C, false), "F2"),
    (Key::scan(0x3D, false), "F3"),
    (Key::scan(0x3E, false), "F4"),
    (Key::scan(0x3F, false), "F5"),
    (Key::scan(0x40, false), "F6"),
    (Key::scan(0x41, false), "F7"),
    (Key::scan(0x42, false), "F8"),
    (Key::scan(0x43, false), "F9"),
    (Key::scan(0x44, false), "F10"),
    (Key::scan(0x57, false), "F11"),
    (Key::scan(0x58, false), "F12"),
    (Key::scan(0x29, false), "Grave"),
    (Key::scan(0x02, false), "1"),
    (Key::scan(0x03, false), "2"),
    (Key::scan(0x04, false), "3"),
    (Key::scan(0x05, false), "4"),
    (Key::scan(0x06, false), "5"),
    (Key::scan(0x07, false), "6"),
    (Key::scan(0x08, false), "7"),
    (Key::scan(0x09, false), "8"),
    (Key::scan(0x0A, false), "9"),
    (Key::scan(0x0B, false), "0"),
    (Key::scan(0x0C, false), "Minus"),
    (Key::scan(0x0D, false), "Equals"),
    (Key::scan(0x0E, false), "Backspace"),
    (Key::scan(0x0F, false), "Tab"),
    (Key::scan(0x10, false), "Q"),
    (Key::scan(0x11, false), "W"),
    (Key::scan(0x12, false), "E"),
    (Key::scan(0x13, false), "R"),
    (Key::scan(0x14, false), "T"),
    (Key::scan(0x15, false), "Y"),
    (Key::scan(0x16, false), "U"),
    (Key::scan(0x17, false), "I"),
    (Key::scan(0x18, false), "O"),
    (Key::scan(0x19, false), "P"),
    (Key::scan(0x1A, false), "LBracket"),
    (Key::scan(0x1B, false), "RBracket"),
    (Key::scan(0x2B, false), "Backslash"),
    (Key::scan(0x3A, false), "CapsLock"),
    (Key::scan(0x1E, false), "A"),
    (Key::scan(0x1F, false), "S"),
    (Key::scan(0x20, false), "D"),
    (Key::scan(0x21, false), "F"),
    (Key::scan(0x22, false), "G"),
    (Key::scan(0x23, false), "H"),
    (Key::scan(0x24, false), "J"),
    (Key::scan(0x25, false), "K"),
    (Key::scan(0x26, false), "L"),
    (Key::scan(0x27, false), "Semicolon"),
    (Key::scan(0x28, false), "Apostrophe"),
    (Key::scan(0x1C, false), "Enter"),
    (Key::scan(0x2A, false), "LShift"),
    (Key::scan(0x56, false), "IntlBackslash"),
    (Key::scan(0x2C, false), "Z"),
    (Key::scan(0x2D, false), "X"),
    (Key::scan(0x2E, false), "C"),
    (Key::scan(0x2F, false), "V"),
    (Key::scan(0x30, false), "B"),
    (Key::scan(0x31, false), "N"),
    (Key::scan(0x32, false), "M"),
    (Key::scan(0x33, false), "Comma"),
    (Key::scan(0x34, false), "Period"),
    (Key::scan(0x35, false), "Slash"),
    (Key::scan(0x36, false), "RShift"),
    (Key::scan(0x1D, false), "LCtrl"),
    (Key::scan(0x5B, true), "LWin"),
    (Key::scan(0x38, false), "LAlt"),
    (Key::scan(0x39, false), "Space"),
    (Key::scan(0x38, true), "RAlt"),
    (Key::scan(0x5C, true), "RWin"),
    (Key::scan(0x5D, true), "Apps"),
    (Key::scan(0x1D, true), "RCtrl"),
    (Key::scan(0x37, true), "PrintScreen"),
    (Key::scan(0x46, false), "ScrollLock"),
    (Key::PAUSE, "Pause"),
    (Key::scan(0x52, true), "Insert"),
    (Key::scan(0x47, true), "Home"),
    (Key::scan(0x49, true), "PageUp"),
    (Key::scan(0x53, true), "Delete"),
    (Key::scan(0x4F, true), "End"),
    (Key::scan(0x51, true), "PageDown"),
    (Key::scan(0x48, true), "Up"),
    (Key::scan(0x4B, true), "Left"),
    (Key::scan(0x50, true), "Down"),
    (Key::scan(0x4D, true), "Right"),
    (Key::scan(0x45, false), "NumLock"),
    (Key::scan(0x35, true), "NumDivide"),
    (Key::scan(0x37, false), "NumMultiply"),
    (Key::scan(0x4A, false), "NumMinus"),
    (Key::scan(0x47, false), "Num7"),
    (Key::scan(0x48, false), "Num8"),
    (Key::scan(0x49, false), "Num9"),
    (Key::scan(0x4E, false), "NumPlus"),
    (Key::scan(0x4B, false), "Num4"),
    (Key::scan(0x4C, false), "Num5"),
    (Key::scan(0x4D, false), "Num6"),
    (Key::scan(0x4F, false), "Num1"),
    (Key::scan(0x50, false), "Num2"),
    (Key::scan(0x51, false), "Num3"),
    (Key::scan(0x1C, true), "NumEnter"),
    (Key::scan(0x52, false), "Num0"),
    (Key::scan(0x53, false), "NumPeriod"),
    (Key::mouse(1), "Mouse1"),
    (Key::mouse(2), "Mouse2"),
    (Key::mouse(3), "Mouse3"),
    (Key::mouse(4), "Mouse4"),
    (Key::mouse(5), "Mouse5"),
    (Key::WHEEL_UP, "WheelUp"),
    (Key::WHEEL_DOWN, "WheelDown"),
    (Key::WHEEL_LEFT, "WheelLeft"),
    (Key::WHEEL_RIGHT, "WheelRight"),
];

/// Other names people write for keys.
const ALIASES: &[(Key, &str)] = &[
    (Key::scan(0x01, false), "Escape"),
    (Key::scan(0x1C, false), "Return"),
    (Key::scan(0x29, false), "Backtick"),
    (Key::scan(0x29, false), "Tilde"),
    (Key::scan(0x1D, false), "LControl"),
    (Key::scan(0x1D, true), "RControl"),
    (Key::scan(0x52, true), "Ins"),
    (Key::scan(0x53, true), "Del"),
    (Key::scan(0x49, true), "PgUp"),
    (Key::scan(0x51, true), "PgDn"),
    (Key::scan(0x5D, true), "Menu"),
    (Key::mouse(1), "MouseLeft"),
    (Key::mouse(2), "MouseRight"),
    (Key::mouse(3), "MouseMiddle"),
    (Key::mouse(4), "MouseBack"),
    (Key::mouse(5), "MouseForward"),
];

#[cfg(test)]
mod tests {
    use super::{
        ENTER, KEYS, Key, LALT, LCTRL, RALT, Stroke, drop_altgr_ctrl, keypad_number, stroke,
    };

    /// The keypad's keys have their numbers' virtual keys, its point too,
    /// and the arrows and the other keys apart from the keypad none.
    #[test]
    fn keypad_numbers() {
        assert_eq!(keypad_number(0x52, false), Some(0x60));
        assert_eq!(keypad_number(0x48, false), Some(0x68));
        assert_eq!(keypad_number(0x4B, false), Some(0x64));
        assert_eq!(keypad_number(0x53, false), Some(0x6E));
        assert_eq!(keypad_number(0x48, true), None);
        assert_eq!(keypad_number(0x1E, false), None);
    }

    /// Every name reads back to its key, any case, and names are unique;
    /// aliases read too.
    #[test]
    fn names_round_trip() {
        let mut seen = std::collections::HashSet::new();
        for key in Key::all() {
            assert!(key.index() < KEYS);
            assert!(seen.insert(key), "{} twice", key.name());
            assert_eq!(Key::named(key.name()), Some(key));
            assert_eq!(Key::named(&key.name().to_ascii_lowercase()), Some(key));
        }
        assert_eq!(Key::named("escape"), Key::named("Esc"));
        assert_eq!(Key::named("MouseLeft"), Some(Key::mouse(1)));
        assert_eq!(Key::named(" PgDn "), Key::named("PageDown"));
        assert_eq!(Key::named("Ctrl"), None);
        assert_eq!(Key::MOTION.name(), "?");
    }

    /// Plain, `E0` and `E1` reports give their keys, down and up.
    #[test]
    fn reads_reports() {
        assert_eq!(
            stroke(0x11, 0, 0x57),
            Some(Stroke::Down(Key::named("W").unwrap()))
        );
        assert_eq!(
            stroke(0x11, 1, 0x57),
            Some(Stroke::Up(Key::named("W").unwrap()))
        );
        assert_eq!(
            stroke(0x48, 2, 0x26),
            Some(Stroke::Down(Key::named("Up").unwrap()))
        );
        assert_eq!(
            stroke(0x48, 0, 0x68),
            Some(Stroke::Down(Key::named("Num8").unwrap()))
        );
        assert_eq!(stroke(0x1D, 4, 0x13), Some(Stroke::Down(Key::PAUSE)));
        assert_eq!(
            stroke(0x1C, 2, 0x0D),
            Some(Stroke::Down(Key::named("NumEnter").unwrap()))
        );
        assert_eq!(stroke(0x1C, 0, 0x0D), Some(Stroke::Down(ENTER)));
        let num_lock = Key::named("NumLock").unwrap();
        assert_eq!(stroke(0x45, 0, 0x90), Some(Stroke::Down(num_lock)));
        assert_eq!(stroke(0x45, 3, 0x90), Some(Stroke::Up(num_lock)));
    }

    /// The keys Windows makes up are dropped: Num Lock's extra shifts,
    /// reports marked as made up, out-of-range codes and empty reports.
    #[test]
    fn drops_made_up_keys() {
        assert_eq!(stroke(0x2A, 2, 0x10), None);
        assert_eq!(stroke(0x36, 3, 0x10), None);
        assert_eq!(stroke(0x45, 0, 0xFF), None);
        assert_eq!(stroke(0x21D, 0, 0x11), None);
        assert_eq!(stroke(0, 0, 0x41), None);
        assert_eq!(stroke(0x45, 4, 0x13), None);
    }

    /// The made-up left Ctrl of `AltGr` goes; a real one, or one not
    /// followed by the right Alt, stays.
    #[test]
    fn drops_altgr_ctrl() {
        let mut strokes = vec![
            Stroke::Down(LCTRL),
            Stroke::Down(RALT),
            Stroke::Up(LCTRL),
            Stroke::Up(RALT),
        ];
        drop_altgr_ctrl(&mut strokes);
        assert_eq!(
            strokes,
            vec![Stroke::Down(RALT), Stroke::Up(LCTRL), Stroke::Up(RALT)]
        );
        let mut real = vec![Stroke::Down(LCTRL), Stroke::Down(LALT)];
        drop_altgr_ctrl(&mut real);
        assert_eq!(real.len(), 2);
    }

    /// Mouse buttons and wheel directions are keys of their own; the
    /// reserved keys are Ravana's.
    #[test]
    fn mouse_and_reserved() {
        assert!(Key::mouse(1).is_mouse_button() && Key::mouse(5).is_mouse_button());
        assert!(!Key::WHEEL_UP.is_mouse_button() && Key::WHEEL_UP.is_wheel());
        assert_ne!(Key::mouse(1), Key::mouse(2));
        assert!(Key::named("F1").unwrap().is_reserved());
        assert!(Key::named("F4").unwrap().is_reserved());
        assert!(Key::named("F7").unwrap().is_reserved());
        assert!(Key::named("F9").unwrap().is_reserved());
        assert!(Key::named("LWin").unwrap().is_reserved());
        assert!(Key::named("F5").unwrap().is_reserved());
        assert!(!Key::named("F8").unwrap().is_reserved());
        assert!(LALT.is_alt() && RALT.is_alt() && !LCTRL.is_alt());
    }
}
