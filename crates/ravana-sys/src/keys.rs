//! Keys pressed on this process's console, read one at a time with a
//! wait: the arrows, the keys that move by pages and to the ends, Enter,
//! Escape, Tab and the keys that type a character; and the console
//! changing size.

use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Console::{
    CONSOLE_MODE, ENABLE_MOUSE_INPUT, ENABLE_WINDOW_INPUT, FlushConsoleInputBuffer, GetConsoleMode,
    GetStdHandle, INPUT_RECORD, KEY_EVENT, ReadConsoleInputW, SHIFT_PRESSED, STD_INPUT_HANDLE,
    SetConsoleMode, WINDOW_BUFFER_SIZE_EVENT,
};
use windows::Win32::System::Threading::WaitForSingleObject;

/// A key pressed, or the console changing size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// The up arrow.
    Up,
    /// The down arrow.
    Down,
    /// The left arrow.
    Left,
    /// The right arrow.
    Right,
    /// Home.
    Home,
    /// End.
    End,
    /// Page Up.
    PageUp,
    /// Page Down.
    PageDown,
    /// Enter.
    Enter,
    /// Escape.
    Escape,
    /// Tab.
    Tab,
    /// Shift and Tab.
    BackTab,
    /// A key that types this character.
    Char(char),
    /// The console's window or buffer changed size.
    Resized,
}

/// Virtual-key codes and the keys they are.
const NAMED: [(u16, Key); 11] = [
    (0x26, Key::Up),
    (0x28, Key::Down),
    (0x25, Key::Left),
    (0x27, Key::Right),
    (0x24, Key::Home),
    (0x23, Key::End),
    (0x21, Key::PageUp),
    (0x22, Key::PageDown),
    (0x0D, Key::Enter),
    (0x1B, Key::Escape),
    (0x09, Key::Tab),
];

/// The virtual-key code of Tab.
const TAB_CODE: u16 = 0x09;

/// This console's input, read key by key; its mode is put back when it is
/// dropped.
#[derive(Debug)]
pub struct Keys {
    /// The console's input.
    input: HANDLE,
    /// Its mode before.
    mode: CONSOLE_MODE,
}

impl Keys {
    /// The console's input, with keys pressed before discarded and size
    /// changes reported; `None` when standard input is not a console.
    pub fn open() -> Option<Self> {
        let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) }.ok()?;
        let mut mode = CONSOLE_MODE(0);
        unsafe { GetConsoleMode(input, &raw mut mode) }.ok()?;
        let wanted = (mode | ENABLE_WINDOW_INPUT) & !ENABLE_MOUSE_INPUT;
        let _ = unsafe { SetConsoleMode(input, wanted) };
        let _ = unsafe { FlushConsoleInputBuffer(input) };
        Some(Self { input, mode })
    }

    /// The next key pressed within `wait`; `None` when none was, or the
    /// console could not be read.
    pub fn next(&self, wait: Duration) -> Option<Key> {
        let deadline = Instant::now() + wait;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let milliseconds = u32::try_from(left.as_millis()).unwrap_or(u32::MAX);
            if unsafe { WaitForSingleObject(self.input, milliseconds) } != WAIT_OBJECT_0 {
                return None;
            }
            let mut events = [INPUT_RECORD::default(); 1];
            let mut read = 0_u32;
            if unsafe { ReadConsoleInputW(self.input, &mut events, &raw mut read) }.is_err()
                || read == 0
            {
                return None;
            }
            if let Some(key) = events.first().and_then(key_of) {
                return Some(key);
            }
        }
    }
}

impl Drop for Keys {
    /// Puts the console's input mode back as it was.
    fn drop(&mut self) {
        let _ = unsafe { SetConsoleMode(self.input, self.mode) };
    }
}

/// The key `event` is when it is a key going down, or a size change.
fn key_of(event: &INPUT_RECORD) -> Option<Key> {
    let kind = u32::from(event.EventType);
    if kind == WINDOW_BUFFER_SIZE_EVENT {
        return Some(Key::Resized);
    }
    if kind != KEY_EVENT {
        return None;
    }
    let key = unsafe { event.Event.KeyEvent };
    if !key.bKeyDown.as_bool() {
        return None;
    }
    let code = key.wVirtualKeyCode;
    if code == TAB_CODE && key.dwControlKeyState & SHIFT_PRESSED != 0 {
        return Some(Key::BackTab);
    }
    if let Some(&(_, named)) = NAMED.iter().find(|&&(at, _)| at == code) {
        return Some(named);
    }
    let unit = unsafe { key.uChar.UnicodeChar };
    char::from_u32(u32::from(unit))
        .filter(|typed| !typed.is_control())
        .map(Key::Char)
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Console::{
        INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT_RECORD, KEY_EVENT_RECORD_0, SHIFT_PRESSED,
    };
    use windows::core::BOOL;

    use super::{Key, key_of};

    /// A key event for the virtual key `code` typing `typed`, going down
    /// when `down`, with the control keys `state`.
    fn key(code: u16, typed: u16, down: bool, state: u32) -> INPUT_RECORD {
        INPUT_RECORD {
            EventType: 1,
            Event: INPUT_RECORD_0 {
                KeyEvent: KEY_EVENT_RECORD {
                    bKeyDown: BOOL::from(down),
                    wVirtualKeyCode: code,
                    uChar: KEY_EVENT_RECORD_0 { UnicodeChar: typed },
                    dwControlKeyState: state,
                    ..KEY_EVENT_RECORD::default()
                },
            },
        }
    }

    /// Arrows, Enter, Escape and Tab are named, Shift and Tab goes back,
    /// letters type themselves, and keys going up, modifiers alone and
    /// mouse events are no key; a size change is reported.
    #[test]
    fn reads_keys() {
        assert_eq!(key_of(&key(0x26, 0, true, 0)), Some(Key::Up));
        assert_eq!(key_of(&key(0x27, 0, true, 0)), Some(Key::Right));
        assert_eq!(key_of(&key(0x0D, 13, true, 0)), Some(Key::Enter));
        assert_eq!(key_of(&key(0x1B, 27, true, 0)), Some(Key::Escape));
        assert_eq!(key_of(&key(0x09, 9, true, 0)), Some(Key::Tab));
        assert_eq!(
            key_of(&key(0x09, 9, true, SHIFT_PRESSED)),
            Some(Key::BackTab)
        );
        assert_eq!(
            key_of(&key(0x53, u16::from(b's'), true, 0)),
            Some(Key::Char('s'))
        );
        assert_eq!(key_of(&key(0x26, 0, false, 0)), None);
        assert_eq!(key_of(&key(0x10, 0, true, 0)), None);
        let mouse = INPUT_RECORD {
            EventType: 2,
            ..INPUT_RECORD::default()
        };
        assert_eq!(key_of(&mouse), None);
        let resized = INPUT_RECORD {
            EventType: 4,
            ..INPUT_RECORD::default()
        };
        assert_eq!(key_of(&resized), Some(Key::Resized));
    }
}
