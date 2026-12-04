//! The console window.

use std::io::Write as _;

use windows::Win32::System::Console::{
    CONSOLE_FONT_INFOEX, CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, CTRL_BREAK_EVENT, CTRL_C_EVENT,
    ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetConsoleOutputCP,
    GetConsoleScreenBufferInfo, GetCurrentConsoleFontEx, GetStdHandle, STD_ERROR_HANDLE,
    STD_HANDLE, STD_OUTPUT_HANDLE, SetConsoleCtrlHandler, SetConsoleMode,
};
use windows::core::BOOL;

/// Code pages in which the console host draws box drawing two columns
/// wide: Japanese, Simplified Chinese, Korean and Traditional Chinese.
const WIDE_CODE_PAGES: [u32; 4] = [932, 936, 949, 950];

/// One of the standard streams a view is written to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    /// Standard output, where results go.
    Output,
    /// Standard error, where live panels and failures go.
    Error,
}

impl Stream {
    /// The stream's standard handle.
    const fn handle(self) -> STD_HANDLE {
        match self {
            Self::Output => STD_OUTPUT_HANDLE,
            Self::Error => STD_ERROR_HANDLE,
        }
    }
}

/// Leaves Ctrl+C to the processes this one has started: this one goes on
/// waiting for them. Processes started after this call inherit it, so call
/// it only once they run.
pub fn leave_interrupts() {
    let _ = unsafe { SetConsoleCtrlHandler(None, true) };
}

/// Keeps this process running when Ctrl+C or Ctrl+Break reaches its
/// console, as the processes it started end, so it can tell how they did;
/// closing the console still ends it.
pub fn hold_interrupts() {
    let _ = unsafe { SetConsoleCtrlHandler(Some(hold), true) };
}

/// The console control handler of [`hold_interrupts`]: takes Ctrl+C and
/// Ctrl+Break, and passes the rest on.
unsafe extern "system" fn hold(event: u32) -> BOOL {
    BOOL(i32::from(
        event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT,
    ))
}

/// Lets the console interpret colour codes on standard output and standard
/// error; whether standard error takes them. Handles that are not consoles
/// are left alone.
pub fn enable_colour() -> bool {
    enable_on(STD_OUTPUT_HANDLE);
    enable_on(STD_ERROR_HANDLE)
}

/// Lets the console interpret colour codes on `stream`; whether it takes
/// them, which a stream that is not a console never does.
pub fn takes_colour(stream: Stream) -> bool {
    enable_on(stream.handle())
}

/// Turns on virtual terminal processing for one standard handle, if it is a
/// console; whether it is on.
fn enable_on(which: STD_HANDLE) -> bool {
    let Ok(handle) = (unsafe { GetStdHandle(which) }) else {
        return false;
    };
    let mut mode = CONSOLE_MODE(0);
    if unsafe { GetConsoleMode(handle, &raw mut mode) }.is_err() {
        return false;
    }
    mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING == ENABLE_VIRTUAL_TERMINAL_PROCESSING
        || unsafe { SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) }.is_ok()
}

/// The window `stream`'s console shows, as left, top, right and bottom
/// cells; `None` when `stream` is not a console.
fn window(stream: Stream) -> Option<(i32, i32, i32, i32)> {
    let handle = unsafe { GetStdHandle(stream.handle()) }.ok()?;
    let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
    unsafe { GetConsoleScreenBufferInfo(handle, &raw mut info) }.ok()?;
    let window = info.srWindow;
    Some((
        i32::from(window.Left),
        i32::from(window.Top),
        i32::from(window.Right),
        i32::from(window.Bottom),
    ))
}

/// The width in columns of the console window `stream` shows in, or
/// `None` when `stream` is not a console.
pub fn width(stream: Stream) -> Option<u16> {
    let (left, _, right, _) = window(stream)?;
    u16::try_from(right - left + 1).ok()
}

/// The height in rows of the console window `stream` shows in, or `None`
/// when `stream` is not a console.
pub fn height(stream: Stream) -> Option<u16> {
    let (_, top, _, bottom) = window(stream)?;
    u16::try_from(bottom - top + 1).ok()
}

/// The name of the font the console host draws `stream`'s console in;
/// `None` when Windows does not say.
pub fn font(stream: Stream) -> Option<String> {
    let handle = unsafe { GetStdHandle(stream.handle()) }.ok()?;
    let mut info = CONSOLE_FONT_INFOEX {
        cbSize: u32::try_from(size_of::<CONSOLE_FONT_INFOEX>()).unwrap_or(0),
        ..CONSOLE_FONT_INFOEX::default()
    };
    unsafe { GetCurrentConsoleFontEx(handle, false, &raw mut info) }.ok()?;
    let length = info
        .FaceName
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(info.FaceName.len());
    Some(String::from_utf16_lossy(&info.FaceName[..length])).filter(|name| !name.is_empty())
}

/// Whether the console host draws text in a code page whose box drawing
/// takes two columns.
pub fn wide_code_page() -> bool {
    WIDE_CODE_PAGES.contains(&output_code_page())
}

/// The code page the console reads output in: 65001 for UTF-8, the OEM
/// code page such as 437 or 850 by default, 0 without a console.
pub fn output_code_page() -> u32 {
    unsafe { GetConsoleOutputCP() }
}

/// Shows the cursor and resets colours when Ctrl+C or closing the console
/// ends the process, for views that hide the cursor while they draw.
pub fn restore_on_interrupt() {
    let _ = unsafe { SetConsoleCtrlHandler(Some(restore), true) };
}

/// The console control handler of [`restore_on_interrupt`]: restores the
/// console and lets the next handler end the process.
unsafe extern "system" fn restore(_event: u32) -> BOOL {
    restore_now();
    BOOL(0)
}

/// Shows the cursor and resets colours on standard error at once.
pub fn restore_now() {
    let _ = std::io::stderr().write_all(b"\x1b[?25h\x1b[0m\n");
}
