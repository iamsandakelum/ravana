//! The title's window. The title makes an ordinary Windows window and pumps
//! its messages itself. Ravana sees the screen in real pixels, shows the
//! title's main window full screen and borderless on its display (or
//! fitted to the screen at the title's shape with `RAVANA_WINDOWED=1`),
//! switches between the two on Alt+Enter, paints it black until frames
//! arrive and turns the input method off. Its own window procedure goes
//! first: closing the window ends the title as the console would, the
//! keyboard never opens the window menu (whose modal loop would freeze the
//! title), and the system and display stay awake while the title runs.
//! Whoever presents frames is told of the window, and whoever reads input
//! sees its messages first.

use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::Win32::Foundation::{HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, FillRect, GetMonitorInfoW, GetStockObject, HBRUSH, HDC, MONITOR_DEFAULTTONEAREST,
    MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Power::{
    ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::Ime::{HIMC, ImmAssociateContextEx};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CW_USEDEFAULT, CallWindowProcW, CreateWindowExA, CreateWindowExW,
    DefWindowProcW, GWL_STYLE, GWLP_WNDPROC, GetClientRect, GetPropW, GetWindowLongPtrW,
    GetWindowRect, HMENU, HWND_TOP, RemovePropW, SC_CLOSE, SC_KEYMENU, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOOWNERZORDER, SetPropW, SetWindowLongPtrW, SetWindowPos, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_ERASEBKGND, WM_NCDESTROY, WM_SETTEXT, WM_SYSCHAR, WM_SYSCOMMAND,
    WM_SYSKEYDOWN, WNDPROC, WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCSTR, PCWSTR, w};

/// The caption Ravana last asked for, set by the window's own thread when
/// the message asking it to arrives.
static CAPTION: Mutex<Option<String>> = Mutex::new(None);

/// Whether the title's own window titles kept out were said.
static KEPT_OUT_SAID: AtomicBool = AtomicBool::new(false);

/// The name of the message asking the window's thread to set Ravana's
/// caption.
const CAPTION_MESSAGE: &str = "RavanaCaption";

/// The message asking the window's thread to set Ravana's caption; none
/// when Windows refuses it.
fn caption_message() -> Option<u32> {
    static MESSAGE: OnceLock<Option<u32>> = OnceLock::new();
    *MESSAGE.get_or_init(|| ravana_sys::window::message(CAPTION_MESSAGE))
}

/// Asks the thread of `window`, an address, to give it the caption `text`,
/// without waiting for it: posted, and set there through the default
/// window procedure, past the title's own, which never sees it. Whether
/// it was asked.
pub fn set_caption(window: usize, text: &str) -> bool {
    *CAPTION.lock().unwrap_or_else(PoisonError::into_inner) = Some(text.to_owned());
    caption_message().is_some_and(|message| ravana_sys::window::post(window, message))
}

/// The title's main window, once made, as an address.
static WINDOW: AtomicUsize = AtomicUsize::new(0);

/// Who is told of the window: whoever presents frames.
static LISTENER: OnceLock<fn(usize)> = OnceLock::new();

/// Who sees the window's messages first: the window, the message and its
/// parameters, answering when it handled the message.
pub type MessageListener = fn(usize, u32, usize, isize) -> Option<isize>;

/// Who sees the window's messages first.
static MESSAGES: OnceLock<MessageListener> = OnceLock::new();

/// The window property holding the title's own window procedure.
const PROPERTY: PCWSTR = w!("ravana.wndproc");

/// The client size of a window made without one.
const DEFAULT_SIZE: (i32, i32) = (1920, 1080);

/// The Enter key, as `WM_SYSKEYDOWN` names it.
const ENTER: usize = 0x0D;

/// The bit of a key message's flags set while Alt is held.
const ALT_HELD: isize = 1 << 29;

/// The bit of a key message's flags set when the key was down already.
const REPEATED: isize = 1 << 30;

/// The bits of a system command that name it; the rest are Windows' own.
const COMMAND: usize = 0xFFF0;

/// Whether the title's window fills its display.
static FULL_SCREEN: AtomicBool = AtomicBool::new(false);

/// The title's window as a window on the desktop: its style and place, to
/// go back to from full screen.
#[derive(Debug, Clone, Copy)]
struct Windowed {
    /// The style.
    style: isize,
    /// The place, frame included.
    place: RECT,
}

/// The title's window on the desktop, while it fills its display.
static WINDOWED: Mutex<Option<Windowed>> = Mutex::new(None);

/// A window procedure.
type Procedure = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

/// The window's exports.
pub(crate) fn exports() -> Vec<(&'static str, usize)> {
    vec![
        (
            "CreateWindowExA",
            create_window_narrow as *const () as usize,
        ),
        ("CreateWindowExW", create_window_wide as *const () as usize),
    ]
}

/// Has `listener` told of the title's window, as an address, once it is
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
/// title do; a message it answers goes no further. Only the first
/// listener counts.
pub fn on_window_message(listener: MessageListener) {
    let _ = MESSAGES.set(listener);
}

/// Whether the title's window fills its display.
pub fn full_screen() -> bool {
    FULL_SCREEN.load(Ordering::Acquire)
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

/// Keeps the system and the display awake while the calling thread, the
/// one making the title's window, lives: a pad alone does not reset
/// Windows' idle timer. `RAVANA_KEEP_AWAKE=0` leaves them to sleep.
fn keep_awake() {
    if std::env::var_os("RAVANA_KEEP_AWAKE").is_some_and(|value| value == "0") {
        return;
    }
    let state = ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED;
    if unsafe { SetThreadExecutionState(state) }.0 == 0 {
        tracing::warn!(target: "window", "the display may sleep while the title runs");
    }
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

/// The client area of `width` by `height` shrunk to fit `room`, keeping
/// its shape and never growing.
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
    tracing::info!(target: "window", width = client.0, height = client.1, "the title's window");
    (
        work.left + (work_width - outer.0) / 2,
        work.top + (work_height - outer.1) / 2,
        outer.0,
        outer.1,
    )
}

/// Puts Ravana's window procedure in front of `window`'s own, which is
/// kept in the window's [`PROPERTY`].
///
/// # Safety
///
/// `window` must be a window of this process.
pub(crate) unsafe fn hook(window: HWND) {
    let procedure: Procedure = window_procedure;
    let address = procedure as usize;
    let own = unsafe { SetWindowLongPtrW(window, GWLP_WNDPROC, address.cast_signed()) };
    let kept = HANDLE(std::ptr::with_exposed_provenance_mut(own.cast_unsigned()));
    if let Err(error) = unsafe { SetPropW(window, PROPERTY, Some(kept)) } {
        tracing::warn!(target: "window", %error, "the title's window procedure could not be kept");
    }
}

/// Takes the title's main window over on its own thread: Ravana's window
/// procedure first, the input method off, Ravana's icon, the system kept
/// awake, then the listener told.
///
/// # Safety
///
/// `window` must be the title's new top-level window, made on this thread.
unsafe fn adopt(window: HWND) {
    unsafe { hook(window) };
    let _ = unsafe { ImmAssociateContextEx(window, HIMC::default(), 0) };
    let address = window.0.expose_provenance();
    if !ravana_sys::window::set_icon(address, ravana_loader::ICON_GROUP) {
        tracing::debug!(target: "window", "the window kept its own icon: the executable has no icon group");
    }
    keep_awake();
    WINDOW.store(address, Ordering::Release);
    if let Some(listener) = LISTENER.get() {
        listener(address);
    }
}

/// Whether the title's window starts on the desktop: `RAVANA_WINDOWED=1`.
fn starts_windowed() -> bool {
    std::env::var_os("RAVANA_WINDOWED").is_some_and(|value| value == "1")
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
        tracing::warn!(target: "window", %error, "the title's window could not be moved");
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
        "the title's window fills its display"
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
    tracing::info!(target: "window", "the title's window is on the desktop");
}

/// Switches `window` between filling its display and the desktop.
fn switch(window: HWND) {
    if full_screen() {
        leave_full_screen(window);
    } else {
        enter_full_screen(window);
    }
}

/// Whether a window with `parent` is the title's main window, still to be
/// made.
fn is_main(parent: *mut c_void) -> bool {
    parent.is_null() && WINDOW.load(Ordering::Acquire) == 0
}

/// Finishes the title's main window once Windows made it: taken over and,
/// unless it starts on the desktop, made to fill its display.
///
/// # Safety
///
/// `window` must be the title's new main window, made on this thread.
unsafe fn made_main(window: HWND) {
    unsafe { adopt(window) };
    if !starts_windowed() {
        enter_full_screen(window);
    }
}

/// `CreateWindowExA(...)`: the title's main window is fitted and taken
/// over.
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
        unsafe { made_main(window) };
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
        unsafe { made_main(window) };
    }
    window.0
}

/// Paints the window's client area black.
///
/// # Safety
///
/// `context` must be the window's device context for painting.
unsafe fn erase(window: HWND, context: HDC) {
    let mut area = RECT::default();
    if unsafe { GetClientRect(window, &raw mut area) }.is_ok() {
        let black = HBRUSH(unsafe { GetStockObject(BLACK_BRUSH) }.0);
        let _ = unsafe { FillRect(context, &raw const area, black) };
    }
}

/// What Ravana does with a message before the title sees it: `Some` with
/// the answer when it goes no further.
///
/// # Safety
///
/// Called by Windows for a hooked window.
unsafe fn ravana_first(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<isize> {
    if let Some(listener) = MESSAGES.get()
        && let Some(answer) = listener(window.0.addr(), message, wparam.0, lparam.0)
    {
        return Some(answer);
    }
    let title = window.0.addr() == WINDOW.load(Ordering::Acquire);
    if title && Some(message) == caption_message() {
        let caption = CAPTION
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(caption) = caption {
            let _ = ravana_sys::window::set_text(window.0.addr(), &caption);
        }
        return Some(0);
    }
    if title && message == WM_SETTEXT {
        if !KEPT_OUT_SAID.swap(true, Ordering::Relaxed) {
            tracing::info!(target: "window", "the title's own window titles are kept out: Ravana's caption stays");
        }
        return Some(1);
    }
    let command = wparam.0 & COMMAND;
    match message {
        WM_SYSCOMMAND if command == usize::try_from(SC_CLOSE).unwrap_or(0) => {
            crate::lifecycle::end("window closed", None);
            Some(0)
        }
        WM_SYSCOMMAND if command == usize::try_from(SC_KEYMENU).unwrap_or(0) => Some(0),
        WM_ERASEBKGND => {
            unsafe { erase(window, HDC(std::ptr::with_exposed_provenance_mut(wparam.0))) };
            Some(1)
        }
        WM_SYSKEYDOWN if wparam.0 == ENTER && lparam.0 & ALT_HELD != 0 => {
            if lparam.0 & REPEATED == 0 {
                switch(window);
            }
            Some(0)
        }
        WM_SYSCHAR if wparam.0 == ENTER && lparam.0 & ALT_HELD != 0 => Some(0),
        _ => None,
    }
}

/// Ravana's window procedure: Ravana's own handling first, then the
/// title's procedure kept in the window's [`PROPERTY`], which goes as the
/// window is destroyed.
///
/// # Safety
///
/// Called by Windows for a hooked window.
unsafe extern "system" fn window_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if let Some(answer) = unsafe { ravana_first(window, message, wparam, lparam) } {
        return LRESULT(answer);
    }
    let own = if message == WM_NCDESTROY {
        unsafe { RemovePropW(window, PROPERTY) }.unwrap_or_default()
    } else {
        unsafe { GetPropW(window, PROPERTY) }
    };
    let own = unsafe { std::mem::transmute::<usize, WNDPROC>(own.0.addr()) };
    if own.is_none() {
        return unsafe { DefWindowProcW(window, message, wparam, lparam) };
    }
    unsafe { CallWindowProcW(own, window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests;
