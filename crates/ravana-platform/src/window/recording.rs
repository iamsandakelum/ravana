//! The window of a run recording the book of pipelines
//! (`RAVANA_RECORD_BOOK=1`), which nobody plays: it never takes the front
//! from the window the player works in. The title's own showing of its
//! window shows it without making it the active window, and the title is
//! told once that it is the active one and never that it went to the back,
//! as it takes no press of the run's while it thinks another window is in
//! front.

use std::ffi::c_void;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, SHOW_WINDOW_CMD, SW_RESTORE, SW_SHOW, SW_SHOWDEFAULT, SW_SHOWMAXIMIZED,
    SW_SHOWNA, SW_SHOWNORMAL, ShowWindow, WA_ACTIVE, WA_INACTIVE, WM_ACTIVATE, WM_ACTIVATEAPP,
    WM_KILLFOCUS, WM_SETFOCUS,
};

/// Whether this run records the book of pipelines.
pub(super) fn on() -> bool {
    ravana_graphics::pipeline::book::recording()
}

/// The way to show the title's main window for `command` while
/// `recording`: a command that would make it the active window shows it
/// as it is instead; any other is left.
fn shown(command: i32, recording: bool) -> i32 {
    let activating = [
        SW_SHOWNORMAL,
        SW_SHOW,
        SW_SHOWDEFAULT,
        SW_RESTORE,
        SW_SHOWMAXIMIZED,
    ]
    .iter()
    .any(|show| show.0 == command);
    if recording && activating {
        SW_SHOWNA.0
    } else {
        command
    }
}

/// Whether `message`, with `wparam`, tells the title its window went to
/// the back or lost the keyboard: kept from it while recording.
pub(super) fn tells_away(message: u32, wparam: usize) -> bool {
    match message {
        WM_ACTIVATEAPP => wparam == 0,
        WM_ACTIVATE => wparam & 0xFFFF == WA_INACTIVE as usize,
        WM_KILLFOCUS => true,
        _ => false,
    }
}

/// Tells the title, through its window `window`'s messages, that it is
/// the active application and window and has the keyboard, as it would
/// hear on being brought to the front.
pub(super) fn tell_in_front(window: HWND) {
    let told = [
        (WM_ACTIVATEAPP, 1),
        (WM_ACTIVATE, WA_ACTIVE as usize),
        (WM_SETFOCUS, 0),
    ];
    for (message, wparam) in told {
        if let Err(error) =
            unsafe { PostMessageW(Some(window), message, WPARAM(wparam), LPARAM(0)) }
        {
            tracing::warn!(target: "window", %error, message, "the recording's window could not be told it is in front");
        }
    }
    tracing::info!(target: "window", "the recording's window is shown without taking the front; the game is told it is in front");
}

/// `ShowWindow(window, command)`: the title's main window, while
/// recording, is shown without being made the active window; every other
/// call as asked.
///
/// # Safety
///
/// As the host function.
pub(super) unsafe extern "system" fn show_window(window: *mut c_void, command: i32) -> i32 {
    let main = window.addr() == super::WINDOW.load(std::sync::atomic::Ordering::Acquire);
    let command = shown(command, main && on());
    i32::from(unsafe { ShowWindow(HWND(window), SHOW_WINDOW_CMD(command)) }.as_bool())
}

#[cfg(test)]
mod tests {
    use super::{shown, tells_away};
    use windows::Win32::UI::WindowsAndMessaging::{
        SW_HIDE, SW_MINIMIZE, SW_SHOW, SW_SHOWDEFAULT, SW_SHOWNA, SW_SHOWNORMAL, WA_ACTIVE,
        WA_CLICKACTIVE, WA_INACTIVE, WM_ACTIVATE, WM_ACTIVATEAPP, WM_KILLFOCUS, WM_SETFOCUS,
    };

    /// While recording, each command that would make the window the
    /// active one shows it as it is, and hiding or minimising stays; not
    /// recording, every command stays as asked.
    #[test]
    fn a_recording_shows_its_window_without_the_front() {
        for command in [SW_SHOWNORMAL, SW_SHOW, SW_SHOWDEFAULT] {
            assert_eq!(shown(command.0, true), SW_SHOWNA.0);
            assert_eq!(shown(command.0, false), command.0);
        }
        assert_eq!(shown(SW_HIDE.0, true), SW_HIDE.0);
        assert_eq!(shown(SW_MINIMIZE.0, true), SW_MINIMIZE.0);
    }

    /// Going to the back, being deactivated and losing the keyboard are
    /// kept from the title; coming to the front and getting the keyboard
    /// are not.
    #[test]
    fn only_going_away_is_kept_from_the_title() {
        assert!(tells_away(WM_ACTIVATEAPP, 0));
        assert!(!tells_away(WM_ACTIVATEAPP, 1));
        assert!(tells_away(WM_ACTIVATE, WA_INACTIVE as usize));
        assert!(tells_away(WM_ACTIVATE, 0x0001_0000 | WA_INACTIVE as usize));
        assert!(!tells_away(WM_ACTIVATE, WA_ACTIVE as usize));
        assert!(!tells_away(WM_ACTIVATE, WA_CLICKACTIVE as usize));
        assert!(tells_away(WM_KILLFOCUS, 0));
        assert!(!tells_away(WM_SETFOCUS, 0));
    }
}
