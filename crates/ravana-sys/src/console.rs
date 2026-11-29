//! The console window.

use std::io::Write as _;

use windows::Win32::System::Console::{
    CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode,
    GetConsoleScreenBufferInfo, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE, STD_OUTPUT_HANDLE,
    SetConsoleCtrlHandler, SetConsoleMode,
};
use windows::core::BOOL;

/// Leaves Ctrl+C to the processes this one has started: this one goes on
/// waiting for them. Processes started after this call inherit it, so call
/// it only once they run.
pub fn leave_interrupts() {
    let _ = unsafe { SetConsoleCtrlHandler(None, true) };
}

/// Lets the console interpret colour codes on standard output and standard
/// error. Handles that are not consoles are left alone.
pub fn enable_colour() {
    enable_on(STD_OUTPUT_HANDLE);
    enable_on(STD_ERROR_HANDLE);
}

/// Turns on virtual terminal processing for one standard handle, if it is a
/// console.
fn enable_on(which: STD_HANDLE) {
    let Ok(handle) = (unsafe { GetStdHandle(which) }) else {
        return;
    };
    let mut mode = CONSOLE_MODE(0);
    if unsafe { GetConsoleMode(handle, &raw mut mode) }.is_ok() {
        let _ = unsafe { SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) };
    }
}

/// The width in columns of the console window standard error shows in, or
/// `None` when standard error is not a console.
pub fn width() -> Option<u16> {
    let handle = unsafe { GetStdHandle(STD_ERROR_HANDLE) }.ok()?;
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    unsafe { GetConsoleScreenBufferInfo(handle, &raw mut info) }.ok()?;
    u16::try_from(i32::from(info.srWindow.Right) - i32::from(info.srWindow.Left) + 1).ok()
}

/// Shows the cursor and resets colours when Ctrl+C or closing the console
/// ends the process, for views that hide the cursor while they draw.
pub fn restore_on_interrupt() {
    let _ = unsafe { SetConsoleCtrlHandler(Some(restore), true) };
}

/// The console control handler of [`restore_on_interrupt`]: restores the
/// console and lets the next handler end the process.
unsafe extern "system" fn restore(_event: u32) -> BOOL {
    let _ = std::io::stderr().write_all(b"\x1b[?25h\x1b[0m\n");
    BOOL(0)
}
