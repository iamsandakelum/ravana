//! The console window.

use std::io::Write as _;
use std::time::Duration;

use windows::Win32::Foundation::WAIT_OBJECT_0;
use windows::Win32::System::Console::{
    CONSOLE_FONT_INFOEX, CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, CTRL_BREAK_EVENT, CTRL_C_EVENT,
    ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetConsoleOutputCP,
    GetConsoleScreenBufferInfo, GetCurrentConsoleFontEx, GetStdHandle, INPUT_RECORD, KEY_EVENT,
    ReadConsoleInputW, STD_ERROR_HANDLE, STD_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    SetConsoleCtrlHandler, SetConsoleMode,
};
use windows::Win32::System::Threading::WaitForSingleObject;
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

/// The characters of the keys pressed on standard input's console within
/// `wait`, read as they go down and never echoed; Ctrl+C keeps its meaning,
/// as the console takes it before any read. `None` when standard input is
/// not a console or cannot be read.
pub fn typed(wait: Duration) -> Option<Vec<char>> {
    let input = unsafe { GetStdHandle(STD_INPUT_HANDLE) }.ok()?;
    let mut mode = CONSOLE_MODE(0);
    unsafe { GetConsoleMode(input, &raw mut mode) }.ok()?;
    let millis = u32::try_from(wait.as_millis()).unwrap_or(u32::MAX);
    if unsafe { WaitForSingleObject(input, millis) } != WAIT_OBJECT_0 {
        return Some(Vec::new());
    }
    let mut events = [INPUT_RECORD::default(); 16];
    let mut read = 0_u32;
    unsafe { ReadConsoleInputW(input, &mut events, &raw mut read) }.ok()?;
    Some(
        events
            .iter()
            .take(usize::try_from(read).unwrap_or(0))
            .filter_map(typed_char)
            .collect(),
    )
}

/// The character `event` types, when it is a key going down that types
/// one.
fn typed_char(event: &INPUT_RECORD) -> Option<char> {
    if u32::from(event.EventType) != KEY_EVENT {
        return None;
    }
    let key = unsafe { event.Event.KeyEvent };
    if !key.bKeyDown.as_bool() {
        return None;
    }
    let unit = unsafe { key.uChar.UnicodeChar };
    char::from_u32(u32::from(unit)).filter(|glyph| !glyph.is_control())
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Console::{
        INPUT_RECORD, INPUT_RECORD_0, KEY_EVENT_RECORD, KEY_EVENT_RECORD_0,
    };
    use windows::core::BOOL;

    use super::typed_char;

    /// A key event typing `unit`, going down when `down`.
    fn key(unit: u16, down: bool) -> INPUT_RECORD {
        INPUT_RECORD {
            EventType: 1,
            Event: INPUT_RECORD_0 {
                KeyEvent: KEY_EVENT_RECORD {
                    bKeyDown: BOOL::from(down),
                    uChar: KEY_EVENT_RECORD_0 { UnicodeChar: unit },
                    ..KEY_EVENT_RECORD::default()
                },
            },
        }
    }

    /// A key going down types its character, either case; going up, a
    /// control character or a mouse event types none.
    #[test]
    fn keys_type_their_characters() {
        assert_eq!(typed_char(&key(u16::from(b'l'), true)), Some('l'));
        assert_eq!(typed_char(&key(u16::from(b'L'), true)), Some('L'));
        assert_eq!(typed_char(&key(u16::from(b'l'), false)), None);
        assert_eq!(typed_char(&key(3, true)), None);
        let mouse = INPUT_RECORD {
            EventType: 2,
            ..INPUT_RECORD::default()
        };
        assert_eq!(typed_char(&mouse), None);
    }
}
