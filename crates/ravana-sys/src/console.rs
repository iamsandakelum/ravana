//! The console window.

use windows::Win32::System::Console::{
    CONSOLE_MODE, ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle,
    STD_ERROR_HANDLE, STD_HANDLE, STD_OUTPUT_HANDLE, SetConsoleCtrlHandler, SetConsoleMode,
};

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
