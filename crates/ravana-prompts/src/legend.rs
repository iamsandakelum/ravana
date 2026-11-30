//! What a key's cap shows, the way a keyboard prints it: letters and digits
//! as they are, Shift as a hollow up arrow, Enter as an arrow down and
//! left, Backspace as a long left arrow, Tab as the two arrows to their
//! stops, Caps Lock as a hollow arrow over a bar, the arrow keys as heavy
//! arrows, short words for the keys that print words, and the mouse
//! drawn with what is pressed on it.

use ravana_input::key::Key;

/// The cap height of a single character on a full-size cap, in units:
/// the height of the game's own button letters.
pub const SINGLE: f64 = 25.5;

/// One line of a word legend and its cap height on a full-size cap.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row {
    /// The text, in capitals.
    pub text: &'static str,
    /// Its cap height in units.
    pub cap: f64,
}

/// A sign drawn as geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Symbol {
    /// The up arrow key.
    Up,
    /// The down arrow key.
    Down,
    /// The left arrow key.
    Left,
    /// The right arrow key.
    Right,
    /// Enter: down, then left.
    Enter,
    /// Shift: a hollow up arrow.
    Shift,
    /// Backspace: a long left arrow.
    Backspace,
    /// Tab: an arrow left to a stop over an arrow right to a stop.
    Tab,
    /// Caps Lock: a hollow up arrow over a bar.
    CapsLock,
}

/// What is shown pressed on a mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mouse {
    /// A button, 1 the primary to 5.
    Button(u8),
    /// The wheel turned away.
    WheelUp,
    /// The wheel turned back.
    WheelDown,
    /// The wheel tilted left.
    WheelLeft,
    /// The wheel tilted right.
    WheelRight,
    /// The mouse moved.
    Motion,
}

/// What a cap shows.
#[derive(Debug, Clone, PartialEq)]
pub enum Legend {
    /// One or two lines of text.
    Text(Vec<Row>),
    /// A sign.
    Symbol(Symbol),
    /// The mouse.
    Mouse(Mouse),
}

/// The cap height of a one-line legend of `text` on a full-size cap.
fn cap_for(text: &str) -> f64 {
    match text.chars().count() {
        1 => SINGLE,
        2 => 21.0,
        3 => 19.0,
        _ => 17.0,
    }
}

/// One line of `text`.
fn line(text: &'static str) -> Legend {
    Legend::Text(vec![Row {
        text,
        cap: cap_for(text),
    }])
}

/// Two lines of equal size.
fn lines(top: &'static str, bottom: &'static str) -> Legend {
    Legend::Text(vec![
        Row {
            text: top,
            cap: 13.0,
        },
        Row {
            text: bottom,
            cap: 13.0,
        },
    ])
}

/// A number pad key: a small `NUM` over its sign.
fn numpad(sign: &'static str) -> Legend {
    Legend::Text(vec![
        Row {
            text: "NUM",
            cap: 9.5,
        },
        Row {
            text: sign,
            cap: 20.0,
        },
    ])
}

/// What `key`'s cap shows; `None` for a key without one.
#[must_use]
pub fn legend(key: Key) -> Option<Legend> {
    if key == Key::MOTION {
        return Some(Legend::Mouse(Mouse::Motion));
    }
    if let Some(number) = key.mouse_number() {
        return Some(Legend::Mouse(Mouse::Button(number)));
    }
    let name = key.name();
    let symbol = |symbol| Some(Legend::Symbol(symbol));
    match name {
        "Up" => symbol(Symbol::Up),
        "Down" => symbol(Symbol::Down),
        "Left" => symbol(Symbol::Left),
        "Right" => symbol(Symbol::Right),
        "Enter" | "NumEnter" => symbol(Symbol::Enter),
        "LShift" | "RShift" => symbol(Symbol::Shift),
        "Backspace" => symbol(Symbol::Backspace),
        "Tab" => symbol(Symbol::Tab),
        "CapsLock" => symbol(Symbol::CapsLock),
        "WheelUp" => Some(Legend::Mouse(Mouse::WheelUp)),
        "WheelDown" => Some(Legend::Mouse(Mouse::WheelDown)),
        "WheelLeft" => Some(Legend::Mouse(Mouse::WheelLeft)),
        "WheelRight" => Some(Legend::Mouse(Mouse::WheelRight)),
        "Esc" => Some(line("ESC")),
        "Grave" => Some(line("`")),
        "Minus" => Some(line("-")),
        "Equals" => Some(line("=")),
        "LBracket" => Some(line("[")),
        "RBracket" => Some(line("]")),
        "Backslash" | "IntlBackslash" => Some(line("\\")),
        "Semicolon" => Some(line(";")),
        "Apostrophe" => Some(line("'")),
        "Comma" => Some(line(",")),
        "Period" => Some(line(".")),
        "Slash" => Some(line("/")),
        "LCtrl" | "RCtrl" => Some(line("CTRL")),
        "LAlt" | "RAlt" => Some(line("ALT")),
        "LWin" | "RWin" => Some(line("WIN")),
        "Space" => Some(line("SPACE")),
        "Apps" => Some(line("MENU")),
        "Pause" => Some(line("PAUSE")),
        "Insert" => Some(line("INS")),
        "Delete" => Some(line("DEL")),
        "Home" => Some(line("HOME")),
        "End" => Some(line("END")),
        "PageUp" => Some(lines("PG", "UP")),
        "PageDown" => Some(lines("PG", "DN")),
        "PrintScreen" => Some(lines("PRT", "SC")),
        "ScrollLock" => Some(lines("SCR", "LK")),
        "NumLock" => Some(lines("NUM", "LK")),
        "NumDivide" => Some(numpad("/")),
        "NumMultiply" => Some(numpad("*")),
        "NumMinus" => Some(numpad("-")),
        "NumPlus" => Some(numpad("+")),
        "NumPeriod" => Some(numpad(".")),
        _ => {
            if let Some(digit) = name.strip_prefix("Num").filter(|rest| rest.len() == 1) {
                return Some(numpad(digit));
            }
            let plain = name.len() == 1 || (name.starts_with('F') && name.len() <= 3);
            plain.then(|| line(name))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Legend, Mouse, Symbol, legend};
    use ravana_input::key::Key;

    /// Every named key has a legend, the way its cap prints it.
    #[test]
    fn every_key_shows_something() {
        for key in Key::all() {
            assert!(legend(key).is_some(), "{}", key.name());
        }
        let named = |name| legend(Key::named(name).unwrap()).unwrap();
        assert_eq!(named("Enter"), Legend::Symbol(Symbol::Enter));
        assert_eq!(named("LShift"), Legend::Symbol(Symbol::Shift));
        assert_eq!(named("Mouse2"), Legend::Mouse(Mouse::Button(2)));
        assert_eq!(legend(Key::MOTION), Some(Legend::Mouse(Mouse::Motion)));
        let Legend::Text(rows) = named("Num8") else {
            panic!("Num8");
        };
        assert_eq!(rows[1].text, "8");
        let Legend::Text(rows) = named("F11") else {
            panic!("F11");
        };
        assert_eq!(rows[0].text, "F11");
    }
}
