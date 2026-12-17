//! The title's window. The title makes an ordinary Windows window and pumps
//! its messages itself. Ravana sees the screen in real pixels, makes the
//! title's main window on the monitor `RAVANA_MONITOR` names (Windows' main
//! display without one, or for one not there) and shows it full screen and
//! borderless on its display, at the mode `RAVANA_RESOLUTION` and
//! `RAVANA_REFRESH` ask of that monitor while the game is in front, or
//! fitted to the screen at the title's shape, or the size asked, with
//! `RAVANA_WINDOWED=1`; switches between the two on Alt+Enter, fills its
//! display again as displays change, paints it black until frames arrive
//! and turns the input method off. Its own window procedure goes first:
//! closing the window ends the title as the console would, the keyboard
//! never opens the window menu (whose modal loop would freeze the title),
//! and the system and display stay awake while the title runs. Whoever
//! presents frames is told of the window, and whoever reads input sees its
//! messages first. A run recording the book of pipelines shows its window
//! without ever taking the front (`recording`).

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
    AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::Ime::{HIMC, ImmAssociateContextEx};
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CallWindowProcW, CreateWindowExA, CreateWindowExW, DefWindowProcW, GWL_STYLE,
    GWLP_WNDPROC, GetClientRect, GetPropW, GetWindowLongPtrW, GetWindowRect, HMENU, HWND_TOP,
    KillTimer, RemovePropW, SC_CLOSE, SC_KEYMENU, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOOWNERZORDER, SetPropW, SetTimer, SetWindowLongPtrW, SetWindowPos, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_ACTIVATEAPP, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ERASEBKGND, WM_NCDESTROY,
    WM_SETTEXT, WM_SYSCHAR, WM_SYSCOMMAND, WM_SYSKEYDOWN, WM_TIMER, WNDPROC, WS_POPUP, WS_VISIBLE,
};
use windows::core::{PCSTR, PCWSTR, w};

mod mode;
mod monitor;
mod recording;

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

/// Whether the game is in front, as the window was last activated or not.
static IN_FRONT: AtomicBool = AtomicBool::new(true);

/// Whether a mode asked of the monitor shows before the window fills it,
/// else once the game has presented filling it: the order the laptop's
/// switch of its panel to the card needs.
const MODE_BEFORE_FILL: bool = true;

/// The timer that shows the mode asked once the game presented filling
/// its display, when [`MODE_BEFORE_FILL`] is false.
const MODE_TIMER: usize = 0x5241;

/// How often that timer looks, in milliseconds.
const MODE_TIMER_MS: u32 = 50;

/// The game's presents when the window filled its display, for that timer.
static PRESENTS_AT_FILL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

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
        ("ShowWindow", recording::show_window as *const () as usize),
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

/// The monitor the game goes on, as Windows places it now; none when no
/// monitor is chosen or it is not on the desktop.
fn chosen_screen() -> Option<monitor::Screen> {
    monitor::chosen().and_then(|chosen| monitor::screen(&chosen.monitor.device))
}

/// The client size asked for a window started on the desktop: the size
/// asked of the monitor the game goes on, with `RAVANA_WINDOWED=1`.
fn windowed_size() -> Option<(i32, i32)> {
    if !starts_windowed() {
        return None;
    }
    let (width, height) = monitor::chosen()?.asked.size?;
    Some((i32::try_from(width).ok()?, i32::try_from(height).ok()?))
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

/// The width and height a window of `style` and `ex_style` adds around
/// its client area at the scale `dpi`.
fn frame_of(style: u32, ex_style: u32, dpi: u32) -> (i32, i32) {
    let mut frame = RECT::default();
    let _ = unsafe {
        AdjustWindowRectExForDpi(
            &raw mut frame,
            WINDOW_STYLE(style),
            false,
            WINDOW_EX_STYLE(ex_style),
            dpi,
        )
    };
    (frame.right - frame.left, frame.bottom - frame.top)
}

/// The place and size of a window adding `frame` around a client area of
/// `client`: the client shrunk at its shape to what `work` leaves inside
/// the frame, centred in `work`; and that client area.
fn placed(client: (i32, i32), work: RECT, frame: (i32, i32)) -> ((i32, i32, i32, i32), (i32, i32)) {
    let (work_width, work_height) = (work.right - work.left, work.bottom - work.top);
    let client = shrink(
        client.0,
        client.1,
        (work_width - frame.0, work_height - frame.1),
    );
    let outer = (client.0 + frame.0, client.1 + frame.1);
    (
        (
            work.left + (work_width - outer.0) / 2,
            work.top + (work_height - outer.1) / 2,
            outer.0,
            outer.1,
        ),
        client,
    )
}

/// The place and size of a window of `style` whose client area is
/// `width` by `height`, or the size asked of the monitor the game goes on
/// for a window started on the desktop: fitted at that shape to the work
/// area of that monitor, else of the primary one, with that monitor's
/// frame at its scale, centred.
fn fit(style: u32, ex_style: u32, width: i32, height: i32) -> (i32, i32, i32, i32) {
    let (width, height) = if width <= 0 || height <= 0 || width == CW_USEDEFAULT {
        DEFAULT_SIZE
    } else {
        (width, height)
    };
    let client = windowed_size().unwrap_or((width, height));
    let screen = chosen_screen();
    let work = screen.map_or_else(work_area, |screen| screen.work);
    let dpi = screen.map_or_else(system_dpi, |screen| screen.dpi);
    let (place, client) = placed(client, work, frame_of(style, ex_style, dpi));
    tracing::info!(target: "window", width = client.0, height = client.1, "the title's window");
    place
}

/// The scale Windows gives the system, in dots an inch.
fn system_dpi() -> u32 {
    let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForSystem() };
    if dpi == 0 { monitor::PLAIN_DPI } else { dpi }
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

/// The part of the desktop a window on the display Windows calls `here`
/// fills: that display's as it lies now, found by its name, as a mode
/// shown on it moves it; else that of the display `window` is on.
fn filled_by(window: HWND, here: Option<&str>) -> Option<RECT> {
    here.and_then(monitor::screen)
        .map(|screen| screen.whole)
        .or_else(|| display_of(window))
}

/// Makes `window` fill its display without a frame, keeping where it was
/// on the desktop: on the monitor the game goes on, the mode asked of it
/// shown first, a mode shown on another display given back.
fn enter_full_screen(window: HWND) {
    let style = unsafe { GetWindowLongPtrW(window, GWL_STYLE) };
    let mut was = RECT::default();
    if unsafe { GetWindowRect(window, &raw mut was) }.is_err() {
        return;
    }
    let here = monitor::device_of(window);
    if MODE_BEFORE_FILL
        && IN_FRONT.load(Ordering::Acquire)
        && let Some(here) = &here
    {
        mode::at_fill(here);
    }
    let Some(screen) = filled_by(window, here.as_deref()) else {
        return;
    };
    *WINDOWED.lock().unwrap_or_else(PoisonError::into_inner) = Some(Windowed { style, place: was });
    put(window, long(WS_POPUP) | (style & long(WS_VISIBLE)), screen);
    FULL_SCREEN.store(true, Ordering::Release);
    tracing::info!(
        target: "window",
        width = screen.right - screen.left,
        height = screen.bottom - screen.top,
        "the title's window fills its display"
    );
    if !MODE_BEFORE_FILL && here.as_deref().is_some_and(mode::wants) {
        PRESENTS_AT_FILL.store(ravana_graphics::queue::presents(), Ordering::Release);
        let _ = unsafe { SetTimer(Some(window), MODE_TIMER, MODE_TIMER_MS, None) };
    }
}

/// Fills again, in full screen, the display `window` is on now: its modes
/// given as they should be while the game is in front, a mode shown on a
/// display no longer on the desktop forgotten.
fn fill_again(window: HWND) {
    if !full_screen() {
        return;
    }
    mode::forget_gone();
    let here = monitor::device_of(window);
    if IN_FRONT.load(Ordering::Acquire)
        && let Some(here) = &here
    {
        mode::at_fill(here);
    }
    put_again(window, here.as_deref());
}

/// Puts `window`, in full screen, over the display Windows calls `here`
/// as it lies now, keeping its style; nothing where it lies there already.
fn put_again(window: HWND, here: Option<&str>) {
    let Some(screen) = filled_by(window, here) else {
        return;
    };
    let mut now = RECT::default();
    if unsafe { GetWindowRect(window, &raw mut now) }.is_ok() && now == screen {
        return;
    }
    put(
        window,
        unsafe { GetWindowLongPtrW(window, GWL_STYLE) },
        screen,
    );
}

/// The game coming to the front of `window`, when `front`, or going to the
/// back: in full screen, the mode asked shown again or the desktop's given
/// back, and the window put over its display as it then lies.
fn activated(window: HWND, front: bool) {
    IN_FRONT.store(front, Ordering::Release);
    if !full_screen() {
        return;
    }
    let here = monitor::device_of(window);
    let changed = if front {
        here.as_deref().is_some_and(mode::at_wake)
    } else {
        mode::at_rest()
    };
    if changed {
        put_again(window, here.as_deref());
    }
}

/// The size of the monitor the game goes on, as `auto` output follows
/// it: the size its full screen shows, the mode asked of it included, or
/// for a start in a window its desktop's; none when Windows lists no
/// display.
pub fn chosen_size() -> Option<(u32, u32)> {
    if starts_windowed() {
        let chosen = monitor::chosen()?;
        return Some(mode::desktop_size(
            &chosen.monitor.device,
            chosen.monitor.size,
        ));
    }
    mode::full_screen_size()
}

/// Gives the desktops their modes back as the game ends.
pub(crate) fn give_back_modes() {
    mode::at_leave();
}

/// The desktop's mode of the display the title's window is on, whatever
/// full screen shows on it: its width and height and its refresh rate,
/// exact where the display shows that rate now; none before the window is
/// made or where Windows does not say.
pub fn shown_display() -> Option<((u32, u32), Option<f64>)> {
    let window = WINDOW.load(Ordering::Acquire);
    if window == 0 {
        return None;
    }
    let device = monitor::device_of(HWND(std::ptr::with_exposed_provenance_mut(window)))?;
    let desktop = ravana_sys::display::change::desktop_mode(&device)?;
    let exact = ravana_sys::display::target(&device, "")
        .and_then(|target| target.hertz())
        .filter(|&hertz| (hertz - f64::from(desktop.hertz)).abs() < 1.0);
    let hertz = exact.or_else(|| (desktop.hertz > 1).then(|| f64::from(desktop.hertz)));
    Some(((desktop.width, desktop.height), hertz))
}

/// Puts `window` back on the desktop where it was, the desktop's mode given
/// back first.
fn leave_full_screen(window: HWND) {
    let Some(windowed) = WINDOWED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    else {
        return;
    };
    let _ = unsafe { KillTimer(Some(window), MODE_TIMER) };
    mode::at_leave();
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
/// unless it starts on the desktop, made to fill its display; in a run
/// recording the book, the title told it is in front.
///
/// # Safety
///
/// `window` must be the title's new main window, made on this thread.
unsafe fn made_main(window: HWND) {
    unsafe { adopt(window) };
    if !starts_windowed() {
        enter_full_screen(window);
    }
    if recording::on() {
        recording::tell_in_front(window);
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
    if title && recording::on() && recording::tells_away(message, wparam.0) {
        if message == WM_ACTIVATEAPP {
            activated(window, false);
        }
        return Some(0);
    }
    if title {
        match unsafe { displays_changed(window, message, wparam) } {
            Some(Handled::Answered(answer)) => return Some(answer),
            Some(Handled::Passed) => return None,
            None => {}
        }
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

/// What Ravana did with a message before the title sees it.
enum Handled {
    /// It goes on to the title.
    Passed,
    /// It goes no further, answered so.
    Answered(isize),
}

/// What Ravana does with a message about the game going to the front or
/// the back, the displays changing or the mode timer, before the title sees
/// it; none for any other message.
///
/// # Safety
///
/// Called by Windows for the title's window.
unsafe fn displays_changed(window: HWND, message: u32, wparam: WPARAM) -> Option<Handled> {
    match message {
        WM_ACTIVATEAPP => {
            activated(window, wparam.0 != 0);
            Some(Handled::Passed)
        }
        WM_DISPLAYCHANGE => {
            fill_again(window);
            Some(Handled::Passed)
        }
        WM_DPICHANGED if full_screen() => {
            fill_again(window);
            Some(Handled::Answered(0))
        }
        WM_TIMER if wparam.0 == MODE_TIMER => {
            if ravana_graphics::queue::presents() > PRESENTS_AT_FILL.load(Ordering::Acquire) {
                let _ = unsafe { KillTimer(Some(window), MODE_TIMER) };
                fill_again(window);
            }
            Some(Handled::Answered(0))
        }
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
