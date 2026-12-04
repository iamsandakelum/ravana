//! The game's window. The game makes an ordinary Windows window with the
//! default window procedure and pumps its messages itself. Ravana shows that
//! window full screen and borderless on its display, so frames can go to
//! the display without the desktop composing them, or fits it to the screen
//! at the game's shape with `RAVANA_WINDOWED=1`; Alt+Enter switches between
//! the two. It paints the window black until frames arrive, ends the game
//! properly when it is closed, keeps Alt and F10 from freezing the game in
//! the window menu's loop, turns the input method off, titles it as
//! Ravana's port, and hands the window to whoever presents the frames and
//! its messages to whoever wants them.

use std::ffi::{CString, c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, FillRect, GetMonitorInfoW, GetStockObject, HBRUSH, HDC, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::Ime::{HIMC, ImmAssociateContextEx};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CW_USEDEFAULT, CallWindowProcA, CallWindowProcW, CreateWindowExA,
    CreateWindowExW, GWL_STYLE, GWLP_WNDPROC, GetClientRect, GetWindowLongPtrW, GetWindowRect,
    HMENU, HWND_TOP, SC_KEYMENU, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOOWNERZORDER,
    SetWindowLongPtrA, SetWindowLongPtrW, SetWindowPos, SetWindowTextA, SetWindowTextW,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_ERASEBKGND, WM_SETTEXT, WM_SYSCHAR, WM_SYSCOMMAND,
    WM_SYSKEYDOWN, WNDPROC, WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCSTR, PCWSTR};

use crate::{TRUE, caption, lifecycle, vfs};

/// The game's window, once made, as an address.
static WINDOW: AtomicUsize = AtomicUsize::new(0);

/// The window procedure the window had before Ravana's, as an address.
static PREVIOUS: AtomicUsize = AtomicUsize::new(0);

/// Whether the window takes wide-character messages.
static WIDE: AtomicBool = AtomicBool::new(false);

/// Who is told of the window: whoever presents frames.
static LISTENER: OnceLock<fn(usize)> = OnceLock::new();

/// Who sees the window's messages first: the window, the message and its
/// parameters, answering when it handled the message.
type MessageListener = fn(usize, u32, usize, isize) -> Option<isize>;

/// Who sees the window's messages first.
static MESSAGES: OnceLock<MessageListener> = OnceLock::new();

/// The client size of a window made without one.
const DEFAULT_SIZE: (i32, i32) = (1920, 1080);

/// The Enter key, as `WM_SYSKEYDOWN` names it.
const ENTER: usize = 0x0D;

/// The bit of a key message's flags set while Alt is held.
const ALT_HELD: isize = 1 << 29;

/// The bit of a key message's flags set when the key was down already.
const REPEATED: isize = 1 << 30;

/// Whether the game's window fills its display.
static FULL_SCREEN: AtomicBool = AtomicBool::new(false);

/// The game's window as a window on the desktop: its style and place, to
/// go back to from full screen.
#[derive(Debug, Clone, Copy)]
struct Windowed {
    /// The style.
    style: isize,
    /// The place, frame included.
    place: RECT,
}

/// The game's window on the desktop, while it fills its display.
static WINDOWED: Mutex<Option<Windowed>> = Mutex::new(None);

/// A window procedure.
type Procedure = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

/// Ravana's replacement for the window function `name`, if any.
pub(crate) fn find(name: &str) -> Option<*const ()> {
    let function = match name {
        "CreateWindowExA" => create_window_narrow as *const (),
        "CreateWindowExW" => create_window_wide as *const (),
        "SetWindowTextA" => set_window_text_narrow as *const (),
        "SetWindowTextW" => set_window_text_wide as *const (),
        _ => return None,
    };
    Some(function)
}

/// Has `listener` told of the game's window, as an address, once it is
/// made: at once when it is made already. Only the first listener counts.
pub fn on_window(listener: fn(usize)) {
    if LISTENER.set(listener).is_ok() {
        let window = WINDOW.load(Ordering::Acquire);
        if window != 0 {
            listener(window);
        }
    }
}

/// Has `listener` see each of the window's messages before Ravana and the
/// game do; a message it answers goes no further. Only the first listener
/// counts.
pub fn on_window_message(listener: MessageListener) {
    let _ = MESSAGES.set(listener);
}

/// The pointer, unless null.
fn given<T>(pointer: *mut T) -> Option<*mut T> {
    (!pointer.is_null()).then_some(pointer)
}

/// Makes the process see the screen in real pixels, before any window.
fn see_real_pixels() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if let Err(error) =
            unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) }
        {
            tracing::debug!(target: "window", %error, "DPI awareness unchanged");
        }
    });
}

/// The primary monitor's work area.
fn work_area() -> RECT {
    let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(0),
        ..MONITORINFO::default()
    };
    if unsafe { GetMonitorInfoW(monitor, &raw mut info) }.as_bool() {
        info.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: DEFAULT_SIZE.0,
            bottom: DEFAULT_SIZE.1,
        }
    }
}

/// The client area of `width` by `height` shrunk to fit `room`, keeping its
/// shape and never growing.
fn shrink(width: i32, height: i32, room: (i32, i32)) -> (i32, i32) {
    let (width, height) = (i64::from(width.max(1)), i64::from(height.max(1)));
    let (room_width, room_height) = (i64::from(room.0.max(1)), i64::from(room.1.max(1)));
    let (fitted_width, fitted_height) = if width * room_height >= height * room_width {
        let fitted = width.min(room_width);
        (fitted, fitted * height / width)
    } else {
        let fitted = height.min(room_height);
        (fitted * width / height, fitted)
    };
    (
        i32::try_from(fitted_width).unwrap_or(DEFAULT_SIZE.0),
        i32::try_from(fitted_height).unwrap_or(DEFAULT_SIZE.1),
    )
}

/// The place and size of a window of `style` whose client area is
/// `width` by `height`: fitted to the work area at that shape, centred.
fn fit(style: u32, ex_style: u32, width: i32, height: i32) -> (i32, i32, i32, i32) {
    let (width, height) = if width <= 0 || height <= 0 || width == CW_USEDEFAULT {
        DEFAULT_SIZE
    } else {
        (width, height)
    };
    let work = work_area();
    let mut frame = RECT::default();
    let _ = unsafe {
        AdjustWindowRectEx(
            &raw mut frame,
            WINDOW_STYLE(style),
            false,
            WINDOW_EX_STYLE(ex_style),
        )
    };
    let frame_width = frame.right - frame.left;
    let frame_height = frame.bottom - frame.top;
    let (work_width, work_height) = (work.right - work.left, work.bottom - work.top);
    let client = shrink(
        width,
        height,
        (work_width - frame_width, work_height - frame_height),
    );
    let outer = (client.0 + frame_width, client.1 + frame_height);
    tracing::info!(target: "window", width = client.0, height = client.1, "the game's window");
    (
        work.left + (work_width - outer.0) / 2,
        work.top + (work_height - outer.1) / 2,
        outer.0,
        outer.1,
    )
}

/// Takes the game's window over: Ravana's window procedure first, then
/// Ravana's title, then the listener told. Called on the window's thread.
///
/// # Safety
///
/// `window` is the game's new top-level window.
unsafe fn adopt(window: HWND, wide: bool) {
    let procedure: Procedure = window_procedure;
    let address = isize::try_from(procedure as usize).unwrap_or(0);
    let previous = if wide {
        unsafe { SetWindowLongPtrW(window, GWLP_WNDPROC, address) }
    } else {
        unsafe { SetWindowLongPtrA(window, GWLP_WNDPROC, address) }
    };
    WIDE.store(wide, Ordering::Release);
    PREVIOUS.store(previous.cast_unsigned(), Ordering::Release);
    let _ = unsafe { ImmAssociateContextEx(window, HIMC::default(), 0) };
    let window = window.0.expose_provenance();
    WINDOW.store(window, Ordering::Release);
    caption::adopt(window);
    if let Some(listener) = LISTENER.get() {
        listener(window);
    }
}

/// Whether the game's window starts on the desktop: `RAVANA_WINDOWED=1`.
fn starts_windowed() -> bool {
    std::env::var_os("RAVANA_WINDOWED").is_some_and(|value| value == "1")
}

/// Whether the game's window fills its display.
pub fn full_screen() -> bool {
    FULL_SCREEN.load(Ordering::Acquire)
}

/// The whole of the display `window` is on.
fn display_of(window: HWND) -> Option<RECT> {
    let monitor = unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(0),
        ..MONITORINFO::default()
    };
    unsafe { GetMonitorInfoW(monitor, &raw mut info) }
        .as_bool()
        .then_some(info.rcMonitor)
}

/// The style bits of `style`, as a window long.
fn long(style: WINDOW_STYLE) -> isize {
    isize::try_from(style.0).unwrap_or(0)
}

/// Puts `window` at `at` with style `style`.
fn put(window: HWND, style: isize, at: RECT) {
    unsafe { SetWindowLongPtrW(window, GWL_STYLE, style) };
    let moved = unsafe {
        SetWindowPos(
            window,
            Some(HWND_TOP),
            at.left,
            at.top,
            at.right - at.left,
            at.bottom - at.top,
            SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
        )
    };
    if let Err(error) = moved {
        tracing::warn!(target: "window", %error, "the game's window could not be moved");
    }
}

/// Makes `window` fill its display without a frame, keeping where it was
/// on the desktop.
fn enter_full_screen(window: HWND) {
    let Some(screen) = display_of(window) else {
        return;
    };
    let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) };
    let mut was = RECT::default();
    if unsafe { GetWindowRect(window, &raw mut was) }.is_err() {
        return;
    }
    *WINDOWED.lock().unwrap_or_else(PoisonError::into_inner) = Some(Windowed { style, place: was });
    put(window, long(WS_POPUP) | (style & long(WS_VISIBLE)), screen);
    FULL_SCREEN.store(true, Ordering::Release);
    tracing::info!(
        target: "window",
        width = screen.right - screen.left,
        height = screen.bottom - screen.top,
        "the game's window fills its display"
    );
}

/// Puts `window` back on the desktop where it was.
fn leave_full_screen(window: HWND) {
    let Some(windowed) = WINDOWED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    else {
        return;
    };
    let visible = unsafe { GetWindowLongPtrW(window, GWL_STYLE) } & long(WS_VISIBLE);
    put(
        window,
        (windowed.style & !long(WS_VISIBLE)) | visible,
        windowed.place,
    );
    FULL_SCREEN.store(false, Ordering::Release);
    tracing::info!(target: "window", "the game's window is on the desktop");
}

/// Switches `window` between filling its display and the desktop.
fn switch(window: HWND) {
    if full_screen() {
        leave_full_screen(window);
    } else {
        enter_full_screen(window);
    }
}

/// Whether a window with `parent` is the game's main window, still to be
/// made.
fn is_main(parent: *mut c_void) -> bool {
    parent.is_null() && WINDOW.load(Ordering::Acquire) == 0
}

/// `CreateWindowExA(...)`: the game's main window is fitted, titled and
/// taken over. Its title is given as it is made where it is plain ASCII,
/// and in full once made, before the game shows it.
///
/// # Safety
///
/// As the host function.
unsafe extern "system" fn create_window_narrow(
    ex_style: u32,
    class: *const c_char,
    name: *const c_char,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: *mut c_void,
    menu: *mut c_void,
    instance: *mut c_void,
    parameter: *const c_void,
) -> *mut c_void {
    let main = is_main(parent);
    if main {
        see_real_pixels();
    }
    let (x, y, width, height) = if main {
        fit(style, ex_style, width, height)
    } else {
        (x, y, width, height)
    };
    let title = main
        .then(caption::text)
        .filter(|title| title.is_ascii())
        .and_then(|title| CString::new(title).ok());
    let name = title.as_ref().map_or(name, |title| title.as_ptr());
    let made = unsafe {
        CreateWindowExA(
            WINDOW_EX_STYLE(ex_style),
            PCSTR(class.cast()),
            PCSTR(name.cast()),
            WINDOW_STYLE(style),
            x,
            y,
            width,
            height,
            given(parent).map(HWND),
            given(menu).map(HMENU),
            given(instance).map(HINSTANCE),
            (!parameter.is_null()).then_some(parameter),
        )
    };
    let Ok(window) = made else {
        return std::ptr::null_mut();
    };
    if main {
        unsafe { adopt(window, false) };
        if !starts_windowed() {
            enter_full_screen(window);
        }
    }
    window.0
}

/// `CreateWindowExW(...)`: as [`create_window_narrow`].
///
/// # Safety
///
/// As the host function.
unsafe extern "system" fn create_window_wide(
    ex_style: u32,
    class: *const u16,
    name: *const u16,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: *mut c_void,
    menu: *mut c_void,
    instance: *mut c_void,
    parameter: *const c_void,
) -> *mut c_void {
    let main = is_main(parent);
    if main {
        see_real_pixels();
    }
    let (x, y, width, height) = if main {
        fit(style, ex_style, width, height)
    } else {
        (x, y, width, height)
    };
    let title: Option<Vec<u16>> = main.then(|| caption::text().encode_utf16().chain([0]).collect());
    let name = title.as_ref().map_or(name, Vec::as_ptr);
    let made = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(ex_style),
            PCWSTR(class),
            PCWSTR(name),
            WINDOW_STYLE(style),
            x,
            y,
            width,
            height,
            given(parent).map(HWND),
            given(menu).map(HMENU),
            given(instance).map(HINSTANCE),
            (!parameter.is_null()).then_some(parameter),
        )
    };
    let Ok(window) = made else {
        return std::ptr::null_mut();
    };
    if main {
        unsafe { adopt(window, true) };
        if !starts_windowed() {
            enter_full_screen(window);
        }
    }
    window.0
}

/// `SetWindowTextA(window, text)`: the game's own title for its window is
/// answered and kept out, so Ravana's stays; other windows take theirs.
///
/// # Safety
///
/// As the host function.
unsafe extern "system" fn set_window_text_narrow(window: *mut c_void, text: *const c_char) -> i32 {
    if caption::answers(window.expose_provenance()) {
        kept_out(unsafe { vfs::narrow_to_wide(text) }.unwrap_or_default());
        return TRUE;
    }
    i32::from(unsafe { SetWindowTextA(HWND(window), PCSTR(text.cast())) }.is_ok())
}

/// `SetWindowTextW(window, text)`: as [`set_window_text_narrow`].
///
/// # Safety
///
/// As the host function.
unsafe extern "system" fn set_window_text_wide(window: *mut c_void, text: *const u16) -> i32 {
    if caption::answers(window.expose_provenance()) {
        kept_out(unsafe { vfs::wide_units(text) }.unwrap_or_default());
        return TRUE;
    }
    i32::from(unsafe { SetWindowTextW(HWND(window), PCWSTR(text)) }.is_ok())
}

/// Notes the game's own title `theirs`, in UTF-16, kept out of its window,
/// when it differs from the one before.
fn kept_out(theirs: Vec<u16>) {
    static LAST: Mutex<Vec<u16>> = Mutex::new(Vec::new());
    let mut last = LAST.lock().unwrap_or_else(PoisonError::into_inner);
    if *last != theirs {
        tracing::debug!(
            target: "window",
            theirs = %String::from_utf16_lossy(&theirs),
            "the game's own title for its window is kept out"
        );
        *last = theirs;
    }
}

/// Paints the window's client area black.
///
/// # Safety
///
/// `context` is the window's device context for painting.
unsafe fn erase(window: HWND, context: HDC) {
    let mut area = RECT::default();
    if unsafe { GetClientRect(window, &raw mut area) }.is_ok() {
        let black = HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0);
        let _ = unsafe { FillRect(context, &raw const area, black) };
    }
}

/// Ravana's window procedure: the message listener first; closing ends
/// the game as on the console, the background is black, Alt+Enter switches
/// between full screen and the desktop, the window menu never opens from
/// the keyboard, and the title stays Ravana's, shown anew when Ravana's
/// title thread asks; the rest goes to the game's procedure.
///
/// # Safety
///
/// Called by Windows for the game's window.
unsafe extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if let Some(listener) = MESSAGES.get()
        && let Some(answer) = listener(window.0.addr(), message, wparam.0, lparam.0)
    {
        return LRESULT(answer);
    }
    if caption::message() == Some(message) {
        caption::show_newest(window.0.expose_provenance());
        return LRESULT(0);
    }
    match message {
        WM_SYSCOMMAND if wparam.0 & 0xFFF0 == usize::try_from(SC_KEYMENU).unwrap_or(0) => {
            return LRESULT(0);
        }
        WM_CLOSE => {
            lifecycle::end("the game's window was closed");
            return LRESULT(0);
        }
        WM_ERASEBKGND => {
            unsafe { erase(window, HDC(std::ptr::with_exposed_provenance_mut(wparam.0))) };
            return LRESULT(1);
        }
        WM_SYSKEYDOWN if wparam.0 == ENTER && lparam.0 & ALT_HELD != 0 => {
            if lparam.0 & REPEATED == 0 {
                switch(window);
            }
            return LRESULT(0);
        }
        WM_SYSCHAR if wparam.0 == ENTER && lparam.0 & ALT_HELD != 0 => return LRESULT(0),
        WM_SETTEXT => return LRESULT(1),
        _ => {}
    }
    let previous =
        unsafe { std::mem::transmute::<usize, WNDPROC>(PREVIOUS.load(Ordering::Acquire)) };
    if WIDE.load(Ordering::Acquire) {
        unsafe { CallWindowProcW(previous, window, message, wparam, lparam) }
    } else {
        unsafe { CallWindowProcA(previous, window, message, wparam, lparam) }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;
    use std::sync::{Mutex, PoisonError};

    use windows::Win32::Foundation::{HWND, LPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExA, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
        SendMessageW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_SETTEXT,
    };
    use windows::core::{s, w};

    use super::{adopt, set_window_text_narrow, set_window_text_wide, shrink};
    use crate::{TRUE, caption};

    /// Held by each test that makes a window the game's, one at a time.
    static GAME: Mutex<()> = Mutex::new(());

    /// A hidden window taking ANSI text as the game's does, made on this
    /// thread.
    fn hidden() -> *mut c_void {
        let made = unsafe {
            CreateWindowExA(
                WINDOW_EX_STYLE(0),
                s!("STATIC"),
                s!("Before"),
                WINDOW_STYLE(0),
                0,
                0,
                16,
                16,
                None,
                None,
                None,
                None,
            )
        };
        made.unwrap().0
    }

    /// The text of `window`.
    fn text(window: *mut c_void) -> String {
        ravana_sys::window::text(window.expose_provenance())
    }

    /// A window larger than the room shrinks at its shape; a smaller one
    /// keeps its size.
    #[test]
    fn windows_fit() {
        assert_eq!(shrink(3840, 2160, (2540, 1500)), (2540, 1428));
        assert_eq!(shrink(3840, 2160, (1900, 1000)), (1777, 1000));
        assert_eq!(shrink(1280, 720, (2540, 1500)), (1280, 720));
    }

    /// The game's own titles for its window are answered and kept out, so
    /// Ravana's stays; other windows take theirs.
    #[test]
    fn keeps_the_games_titles_out() {
        let _game = GAME.lock().unwrap_or_else(PoisonError::into_inner);
        let (game, other) = (hidden(), hidden());
        caption::adopt(game.expose_provenance());
        let ours = text(game);
        assert_eq!(ours, caption::text());
        let (wide, narrow) = (w!("Theirs"), s!("Theirs"));
        assert_eq!(unsafe { set_window_text_wide(game, wide.as_ptr()) }, TRUE);
        assert_eq!(
            unsafe { set_window_text_narrow(game, narrow.as_ptr().cast()) },
            TRUE
        );
        assert_eq!(text(game), ours);
        let (wide, narrow) = (w!("Example"), s!("Other"));
        assert_eq!(unsafe { set_window_text_wide(other, wide.as_ptr()) }, TRUE);
        assert_eq!(text(other), "Example");
        assert_eq!(
            unsafe { set_window_text_narrow(other, narrow.as_ptr().cast()) },
            TRUE
        );
        assert_eq!(text(other), "Other");
        for window in [game, other] {
            unsafe { DestroyWindow(HWND(window)) }.unwrap();
        }
    }

    /// The frame rate reaches the title by a message the window's own
    /// thread takes, not from the thread that counts the frames.
    #[test]
    fn shows_the_frame_rate_on_the_windows_thread() {
        let _game = GAME.lock().unwrap_or_else(PoisonError::into_inner);
        let game = hidden();
        unsafe { adopt(HWND(game), false) };
        caption::show_rate(30.0, 3408.4);
        assert_eq!(text(game), caption::text());
        let mut message = MSG::default();
        while unsafe { PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            let _ = unsafe { DispatchMessageW(&raw const message) };
        }
        assert_eq!(
            text(game),
            "Americas | Ravana (30 fps, 33.3 ms/frame 3408 draws/frame)"
        );
        unsafe { DestroyWindow(HWND(game)) }.unwrap();
    }

    /// Ravana's window procedure keeps the title when the game's window is
    /// sent another.
    #[test]
    fn window_procedure_keeps_the_title() {
        let _game = GAME.lock().unwrap_or_else(PoisonError::into_inner);
        let game = hidden();
        unsafe { adopt(HWND(game), false) };
        let ours = text(game);
        assert_eq!(ours, caption::text());
        let theirs = w!("Theirs").as_ptr().expose_provenance().cast_signed();
        let answer = unsafe { SendMessageW(HWND(game), WM_SETTEXT, None, Some(LPARAM(theirs))) };
        assert_eq!(answer.0, 1);
        assert_eq!(text(game), ours);
        unsafe { DestroyWindow(HWND(game)) }.unwrap();
    }
}
