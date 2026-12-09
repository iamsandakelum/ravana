//! Ravana's keys for its panels and menu: F1 to F4, pressed in the game's
//! window, go to the listener the runtime sets and never reach the game;
//! a key held down counts once. Alt with F4 is a system key and still
//! closes the window. A pad's View and Menu pressed together count as F4.

use std::sync::OnceLock;

use windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN;

/// F1's virtual-key code; F2 to F4 follow it.
const F1: usize = 0x70;

/// The panel keys, from F1.
const KEYS: usize = 4;

/// A key message's flag of a key already down.
const REPEAT: isize = 1 << 30;

/// What is told of each press, once set.
static LISTENER: OnceLock<fn(u8)> = OnceLock::new();

/// Has `listener` told of each press of F1 to F4, by the key's number;
/// only the first listener counts.
pub fn on_panel_key(listener: fn(u8)) {
    let _ = LISTENER.set(listener);
}

/// Tells the listener of a press of the panel key `number`, as its key
/// would.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "the input's thread, which tests leave out, presses"
    )
)]
pub(crate) fn press(number: u8) {
    if let Some(listener) = LISTENER.get() {
        listener(number);
    }
}

/// The number of the panel key a message of `message` with `wparam` and
/// `lparam` presses, a key held down counting once; none for any other.
#[must_use]
pub fn pressed(message: u32, wparam: usize, lparam: isize) -> Option<u8> {
    if message != WM_KEYDOWN || lparam & REPEAT != 0 {
        return None;
    }
    let number = wparam.checked_sub(F1)? + 1;
    u8::try_from(number)
        .ok()
        .filter(|&number| usize::from(number) <= KEYS)
}

/// Handles a message of the game's window, on its thread: a press of F1
/// to F4 is told and goes no further, as does its repeat; the answer when
/// the message is handled here.
pub(crate) fn window_message(message: u32, wparam: usize, lparam: isize) -> Option<isize> {
    if message == WM_KEYDOWN && (F1..F1 + KEYS).contains(&wparam) {
        if let (Some(number), Some(listener)) = (pressed(message, wparam, lparam), LISTENER.get()) {
            listener(number);
        }
        return Some(0);
    }
    None
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{WM_KEYDOWN, WM_KEYUP};

    use super::pressed;

    /// F1 to F4 going down are the panel keys one to four; their repeats,
    /// their release, other keys and other messages are none.
    #[test]
    fn knows_panel_keys() {
        assert_eq!(pressed(WM_KEYDOWN, 0x70, 0), Some(1));
        assert_eq!(pressed(WM_KEYDOWN, 0x71, 0), Some(2));
        assert_eq!(pressed(WM_KEYDOWN, 0x72, 0), Some(3));
        assert_eq!(pressed(WM_KEYDOWN, 0x73, 0), Some(4));
        assert_eq!(pressed(WM_KEYDOWN, 0x71, 1 << 30), None);
        assert_eq!(pressed(WM_KEYDOWN, 0x74, 0), None);
        assert_eq!(pressed(WM_KEYDOWN, 0x6F, 0), None);
        assert_eq!(pressed(WM_KEYUP, 0x71, 0), None);
    }
}
