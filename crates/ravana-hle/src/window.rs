//! The game's window. The game makes an ordinary Windows window with the
//! default window procedure and pumps its messages itself. Ravana fits that
//! window to the screen at the game's shape, paints it black until frames
//! arrive, ends the game properly when it is closed, and hands the window to
//! whoever presents the frames.

use std::ffi::{c_char, c_void};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BLACK_BRUSH, FillRect, GetMonitorInfoW, GetStockObject, HBRUSH, HDC, MONITOR_DEFAULTTOPRIMARY,
    MONITORINFO, MonitorFromPoint,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CW_USEDEFAULT, CallWindowProcA, CallWindowProcW, CreateWindowExA,
    CreateWindowExW, GWLP_WNDPROC, GetClientRect, HMENU, SetWindowLongPtrA, SetWindowLongPtrW,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_ERASEBKGND, WNDPROC,
};
use windows::core::{PCSTR, PCWSTR};

use crate::lifecycle;

/// The game's window, once made, as an address.
static WINDOW: AtomicUsize = AtomicUsize::new(0);

/// The window procedure the window had before Ravana's, as an address.
static PREVIOUS: AtomicUsize = AtomicUsize::new(0);

/// Whether the window takes wide-character messages.
static WIDE: AtomicBool = AtomicBool::new(false);

/// Who is told of the window: whoever presents frames.
static LISTENER: OnceLock<fn(usize)> = OnceLock::new();

/// The client size of a window made without one.
const DEFAULT_SIZE: (i32, i32) = (1920, 1080);

/// A window procedure.
type Procedure = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

/// Ravana's replacement for the window function `name`, if any.
pub(crate) fn find(name: &str) -> Option<*const ()> {
    let function = match name {
        "CreateWindowExA" => create_window_narrow as *const (),
        "CreateWindowExW" => create_window_wide as *const (),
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

/// Takes the game's window over: Ravana's window procedure first, then the
/// listener told.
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
    let window = window.0.expose_provenance();
    WINDOW.store(window, Ordering::Release);
    if let Some(listener) = LISTENER.get() {
        listener(window);
    }
}

/// Whether a window with `parent` is the game's main window, still to be
/// made.
fn is_main(parent: *mut c_void) -> bool {
    parent.is_null() && WINDOW.load(Ordering::Acquire) == 0
}

/// `CreateWindowExA(...)`: the game's main window is fitted and taken over.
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
        unsafe { adopt(window, false) };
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
        unsafe { adopt(window, true) };
    }
    window.0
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

/// Ravana's window procedure: closing ends the game as on the console, and
/// the background is black; the rest goes to the game's procedure.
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
    match message {
        WM_CLOSE => {
            lifecycle::end("the game's window was closed");
            return LRESULT(0);
        }
        WM_ERASEBKGND => {
            unsafe { erase(window, HDC(std::ptr::with_exposed_provenance_mut(wparam.0))) };
            return LRESULT(1);
        }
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
    use super::shrink;

    /// A window larger than the room shrinks at its shape; a smaller one
    /// keeps its size.
    #[test]
    fn windows_fit() {
        assert_eq!(shrink(3840, 2160, (2540, 1500)), (2540, 1428));
        assert_eq!(shrink(3840, 2160, (1900, 1000)), (1777, 1000));
        assert_eq!(shrink(1280, 720, (2540, 1500)), (1280, 720));
    }
}
