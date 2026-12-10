//! The game's first-person view, which none of the game's own controls
//! reach. F7 in the game's window switches it, `[controls] first_person`
//! sets it whenever that setting changes, and the runtime holds the game's
//! view mode to what is asked for.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN;

/// F7's virtual key.
const F7: usize = 0x76;

/// The bit of a key message's `lparam` set on a repeat.
const REPEAT: isize = 1 << 30;

/// Whether first person is asked for.
static ASKED: AtomicBool = AtomicBool::new(false);

/// The setting as last followed: 0 before the first read, 1 off, 2 on.
static SETTING: AtomicU8 = AtomicU8::new(0);

/// Whether first person is asked for now.
#[must_use]
pub fn first_person() -> bool {
    ASKED.load(Ordering::Acquire)
}

/// Follows `[controls] first_person`, `on`: the view becomes what it says
/// when it is first read and whenever it changes, and F7 switches it in
/// between.
pub(crate) fn follow(on: bool) {
    let code = if on { 2 } else { 1 };
    let before = SETTING.swap(code, Ordering::AcqRel);
    if before != code {
        ASKED.store(on, Ordering::Release);
        if before != 0 || on {
            tracing::info!(target: "input", on, "first person, as [controls] first_person says");
        }
    }
}

/// Handles a message of the game's window, on its thread: F7 going down
/// switches first person, and neither it nor its repeats go further; the
/// answer when the message is handled here.
pub(crate) fn window_message(message: u32, wparam: usize, lparam: isize) -> Option<isize> {
    if message != WM_KEYDOWN || wparam != F7 {
        return None;
    }
    if lparam & REPEAT == 0 {
        let on = !ASKED.fetch_xor(true, Ordering::AcqRel);
        tracing::info!(target: "input", on, "F7: first person");
    }
    Some(0)
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{WM_KEYDOWN, WM_KEYUP};

    use super::{first_person, follow, window_message};

    /// The setting sets the view when first read and when it changes; F7
    /// switches it in between, its repeats and other keys do nothing, and
    /// the setting read again unchanged leaves F7's choice.
    #[test]
    fn f7_and_the_setting_switch_first_person() {
        follow(false);
        assert!(!first_person());
        assert_eq!(window_message(WM_KEYDOWN, 0x76, 0), Some(0));
        assert!(first_person());
        assert_eq!(window_message(WM_KEYDOWN, 0x76, 1 << 30), Some(0));
        assert!(first_person());
        assert_eq!(window_message(WM_KEYUP, 0x76, 0), None);
        assert_eq!(window_message(WM_KEYDOWN, 0x75, 0), None);
        follow(false);
        assert!(first_person());
        follow(true);
        assert!(first_person());
        assert_eq!(window_message(WM_KEYDOWN, 0x76, 0), Some(0));
        assert!(!first_person());
    }
}
