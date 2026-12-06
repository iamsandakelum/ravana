//! Windows of other threads: messages that wait for the window's thread only
//! briefly, window text set in UTF-16 even where the window's procedure
//! takes ANSI text, the executable's icon given to a window, and the scale
//! a window's display draws at.

use std::time::Duration;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, ICON_BIG, ICON_SMALL, IMAGE_ICON, InternalGetWindowText, IsWindow,
    LR_DEFAULTCOLOR, LoadImageW, PostMessageW, RegisterWindowMessageW, SM_CXICON, SM_CXSMICON,
    SMTO_ABORTIFHUNG, SMTO_BLOCK, SendMessageTimeoutW, SendMessageW, USER_DEFAULT_SCREEN_DPI,
    WM_SETICON, WM_SETTEXT,
};
use windows::core::PCWSTR;

use crate::wide::{from_wide, to_wide};

/// The most characters of a window's text read.
const TEXT_LIMIT: usize = 512;

/// The window at `address`.
fn handle(address: usize) -> HWND {
    HWND(std::ptr::with_exposed_provenance_mut(address))
}

/// The message every program knows as `name`; `None` if Windows refuses it.
pub fn message(name: &str) -> Option<u32> {
    let name = to_wide(name);
    let id = unsafe { RegisterWindowMessageW(PCWSTR(name.as_ptr())) };
    (id != 0).then_some(id)
}

/// Whether `window`, an address, is a window.
pub fn exists(window: usize) -> bool {
    unsafe { IsWindow(Some(handle(window))) }.as_bool()
}

/// Sends `message` without parameters to `window`, an address, waiting at
/// most `timeout` for the window's thread to handle it and not at all while
/// that thread has stopped answering; whether it was handled.
pub fn send(window: usize, message: u32, timeout: Duration) -> bool {
    let milliseconds = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
    let answer = unsafe {
        SendMessageTimeoutW(
            handle(window),
            message,
            WPARAM(0),
            LPARAM(0),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            milliseconds,
            None,
        )
    };
    answer.0 != 0
}

/// Posts `message` without parameters to `window`, an address, for its
/// thread to take when it next reads its messages, without waiting; whether
/// it was posted.
pub fn post(window: usize, message: u32) -> bool {
    unsafe { PostMessageW(Some(handle(window)), message, WPARAM(0), LPARAM(0)) }.is_ok()
}

/// Sets the text of `window`, an address, to `text` as the default window
/// procedure does, in UTF-16 whatever text the window's own procedure
/// takes; whether it was set. Called on the window's thread.
pub fn set_text(window: usize, text: &str) -> bool {
    let wide = to_wide(text);
    let address = wide.as_ptr().expose_provenance().cast_signed();
    let set = unsafe { DefWindowProcW(handle(window), WM_SETTEXT, WPARAM(0), LPARAM(address)) };
    set.0 != 0
}

/// The dots per inch of the display `window`, an address, is on, 96 at the
/// system's plain scale; `None` for a window Windows does not know.
pub fn dpi(window: usize) -> Option<u32> {
    match unsafe { GetDpiForWindow(handle(window)) } {
        0 => None,
        dpi => Some(dpi),
    }
}

/// Gives `window`, an address, the icon group `group` of the process's
/// executable: the large picture the taskbar and the task switcher show and
/// the small one of its title bar, each at the size Windows draws at the
/// window's scale; whether either was found. Called on the window's thread,
/// where the message is a plain call.
pub fn set_icon(window: usize, group: u16) -> bool {
    let Ok(module) = (unsafe { GetModuleHandleW(None) }) else {
        return false;
    };
    let window = handle(window);
    let dpi = match unsafe { GetDpiForWindow(window) } {
        0 => USER_DEFAULT_SCREEN_DPI,
        dpi => dpi,
    };
    let name = PCWSTR(std::ptr::without_provenance(usize::from(group)));
    let mut set = false;
    for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
        let pixels = unsafe { GetSystemMetricsForDpi(metric, dpi) };
        let loaded = unsafe {
            LoadImageW(
                Some(HINSTANCE(module.0)),
                name,
                IMAGE_ICON,
                pixels,
                pixels,
                LR_DEFAULTCOLOR,
            )
        };
        let Ok(icon) = loaded else {
            continue;
        };
        let which = WPARAM(usize::try_from(kind).unwrap_or_default());
        let picture = LPARAM(icon.0.expose_provenance().cast_signed());
        let _ = unsafe { SendMessageW(window, WM_SETICON, Some(which), Some(picture)) };
        set = true;
    }
    set
}

/// The text of `window`, an address, read without a message to its thread.
pub fn text(window: usize) -> String {
    let mut buffer = vec![0_u16; TEXT_LIMIT];
    let length = unsafe { InternalGetWindowText(handle(window), &mut buffer) };
    buffer.truncate(usize::try_from(length).unwrap_or(0));
    from_wide(&buffer)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExA, DestroyWindow, IsWindowUnicode, WINDOW_EX_STYLE, WINDOW_STYLE,
    };
    use windows::core::s;

    use super::{exists, message, send, set_icon, set_text, text};

    /// A hidden window taking ANSI text, made on this thread, as an address.
    fn ansi_window() -> usize {
        let made = unsafe {
            CreateWindowExA(
                WINDOW_EX_STYLE(0),
                s!("STATIC"),
                s!("before"),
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
        made.unwrap().0.expose_provenance()
    }

    /// Closes the window at `address`.
    fn close(address: usize) {
        let window = HWND(std::ptr::with_exposed_provenance_mut(address));
        unsafe { DestroyWindow(window) }.unwrap();
    }

    /// Text outside the ANSI code page survives on a window taking ANSI
    /// text.
    #[test]
    fn sets_unicode_text_on_ansi_windows() {
        let window = ansi_window();
        let handle = HWND(std::ptr::with_exposed_provenance_mut(window));
        assert!(!unsafe { IsWindowUnicode(handle) }.as_bool());
        assert_eq!(text(window), "before");
        assert!(set_text(window, "Ωmega ✓ 日本 - 2560x1600 @ 59.94 Hz"));
        assert_eq!(text(window), "Ωmega ✓ 日本 - 2560x1600 @ 59.94 Hz");
        close(window);
        assert!(!exists(window));
    }

    /// No icon is given where the executable files none under the group.
    #[test]
    fn gives_no_icon_the_executable_lacks() {
        let window = ansi_window();
        assert!(!set_icon(window, 0x7FFF));
        close(window);
    }

    /// A message reaches a window of this thread at once, and gives up on a
    /// window whose thread does not pump in time.
    #[test]
    fn sends_without_waiting_long() {
        let id = message("RavanaTest").unwrap();
        assert_eq!(message("RavanaTest"), Some(id));
        let own = ansi_window();
        assert!(send(own, id, Duration::from_millis(50)));
        close(own);
        let (made, window) = mpsc::channel();
        let (finish, finished) = mpsc::channel::<()>();
        let busy = std::thread::spawn(move || {
            let window = ansi_window();
            made.send(window).unwrap();
            finished.recv().unwrap();
            close(window);
        });
        let window = window.recv().unwrap();
        let started = Instant::now();
        assert!(!send(window, id, Duration::from_millis(50)));
        assert!(started.elapsed() < Duration::from_secs(2));
        finish.send(()).unwrap();
        busy.join().unwrap();
    }
}
