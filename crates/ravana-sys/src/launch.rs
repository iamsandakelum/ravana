//! How this process was started: on a console of its own, as a double
//! click, a shortcut or the Run box starts it, whether Windows Terminal or
//! the classic console host shows it; or on one it shares with a shell, a
//! script or another program.

use std::io::IsTerminal as _;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Console::{
    CONSOLE_MODE, ENABLE_PROCESSED_INPUT, FlushConsoleInputBuffer, GetConsoleMode,
    GetConsoleProcessList, GetConsoleWindow, GetStdHandle, INPUT_RECORD, KEY_EVENT,
    ReadConsoleInputW, STD_INPUT_HANDLE, SetConsoleMode,
};

/// The keys a wait for a key passes over: Shift, Ctrl, Alt and the Windows
/// keys, either side, and the lock keys, so switching windows is no answer.
const PASSED_OVER: [u16; 14] = [
    0x10, 0x11, 0x12, 0x14, 0x5B, 0x5C, 0x90, 0x91, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5,
];

/// Whether this process has its console to itself: no other process is
/// attached to it, it has a window, and standard input, output and error
/// are all that console. A shell or script sharing the console, a console
/// without a window, or any redirected handle says no.
pub fn own_console() -> bool {
    let handles = std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
        && std::io::stderr().is_terminal();
    handles && !unsafe { GetConsoleWindow() }.is_invalid() && attached() == 1
}

/// How many processes are attached to this process's console; 0 without one.
fn attached() -> u32 {
    let mut processes = [0_u32; 4];
    unsafe { GetConsoleProcessList(&mut processes) }
}

/// Waits for a key on this console other than Shift, Ctrl, Alt, the Windows
/// keys and the lock keys, with keys pressed before it discarded and Ctrl+C
/// taken as a key; returns at once when standard input is not a console.
pub fn wait_for_key() {
    let Ok(input) = (unsafe { GetStdHandle(STD_INPUT_HANDLE) }) else {
        return;
    };
    let mut mode = CONSOLE_MODE(0);
    if unsafe { GetConsoleMode(input, &raw mut mode) }.is_err() {
        return;
    }
    let _ = unsafe { SetConsoleMode(input, mode & !ENABLE_PROCESSED_INPUT) };
    let _ = unsafe { FlushConsoleInputBuffer(input) };
    while !pressed(input) {}
    let _ = unsafe { SetConsoleMode(input, mode) };
}

/// Reads the next events on the console `input`: whether a key went down
/// that is not [`PASSED_OVER`], or the console could not be read.
fn pressed(input: HANDLE) -> bool {
    let mut events = [INPUT_RECORD::default(); 16];
    let mut read = 0_u32;
    if unsafe { ReadConsoleInputW(input, &mut events, &raw mut read) }.is_err() {
        return true;
    }
    events
        .iter()
        .take(usize::try_from(read).unwrap_or(0))
        .any(answers)
}

/// Whether `event` is a key going down that is not [`PASSED_OVER`].
fn answers(event: &INPUT_RECORD) -> bool {
    if u32::from(event.EventType) != KEY_EVENT {
        return false;
    }
    let key = unsafe { event.Event.KeyEvent };
    key.bKeyDown.as_bool() && !PASSED_OVER.contains(&key.wVirtualKeyCode)
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Console::{INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT_RECORD};
    use windows::core::BOOL;

    use super::{answers, own_console};

    /// A key event for the virtual key `key`, going down when `down`.
    fn key(key: u16, down: bool) -> INPUT_RECORD {
        INPUT_RECORD {
            EventType: 1,
            Event: INPUT_RECORD_0 {
                KeyEvent: KEY_EVENT_RECORD {
                    bKeyDown: BOOL::from(down),
                    wVirtualKeyCode: key,
                    ..KEY_EVENT_RECORD::default()
                },
            },
        }
    }

    /// A letter, Enter or Escape going down answers; going up, a modifier
    /// alone, or a mouse event does not.
    #[test]
    fn which_keys_answer() {
        assert!(answers(&key(0x41, true)));
        assert!(answers(&key(0x0D, true)));
        assert!(answers(&key(0x1B, true)));
        assert!(!answers(&key(0x41, false)));
        assert!(!answers(&key(0x12, true)));
        assert!(!answers(&key(0x5B, true)));
        let mouse = INPUT_RECORD {
            EventType: 2,
            ..INPUT_RECORD::default()
        };
        assert!(!answers(&mouse));
    }

    /// A test shares its console with cargo, or has none, as a script's
    /// program does: never a console of its own.
    #[test]
    fn tests_do_not_own_a_console() {
        assert!(!own_console());
    }
}
