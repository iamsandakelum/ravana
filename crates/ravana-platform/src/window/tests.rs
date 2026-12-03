use std::sync::{Mutex, PoisonError};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetPropW, GetWindowTextW, RegisterClassW,
    SC_KEYMENU, SC_MINIMIZE, SendMessageW, SetWindowTextW, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_SYSCOMMAND, WNDCLASSW,
};
use windows::core::{PCWSTR, w};

use super::{PROPERTY, hook, shrink};

/// The system commands the test window's own procedure received.
static COMMANDS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// The test window's own procedure: notes system commands and answers
/// them itself.
unsafe extern "system" fn own_procedure(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_SYSCOMMAND {
        COMMANDS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(wparam.0);
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

/// A hidden window of class `class`, made on this thread.
fn hidden(class: PCWSTR) -> HWND {
    let made = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("Before"),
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
    made.unwrap()
}

/// The text of `window`.
fn text(window: HWND) -> String {
    let mut units = [0_u16; 64];
    let length = unsafe { GetWindowTextW(window, &mut units) };
    String::from_utf16_lossy(&units[..usize::try_from(length).unwrap()])
}

/// A window larger than the room shrinks at its shape; a smaller one
/// keeps its size.
#[test]
fn windows_fit() {
    assert_eq!(shrink(3840, 2160, (2540, 1500)), (2540, 1428));
    assert_eq!(shrink(3840, 2160, (1900, 1000)), (1777, 1000));
    assert_eq!(shrink(1280, 720, (2540, 1500)), (1280, 720));
}

/// Case 8.7.5: a hooked window's own procedure still handles its
/// messages, setting and reading its text, and the window keeps that
/// procedure in its property.
#[test]
fn hooked_windows_keep_their_own_procedure() {
    let window = hidden(w!("STATIC"));
    unsafe { hook(window) };
    assert!(!unsafe { GetPropW(window, PROPERTY) }.is_invalid());
    assert_eq!(text(window), "Before");
    unsafe { SetWindowTextW(window, w!("After")) }.unwrap();
    assert_eq!(text(window), "After");
    unsafe { DestroyWindow(window) }.unwrap();
}

/// Case 8.7.6: the keyboard's window menu, with or without a key and with
/// Windows' low bits set, never reaches the title's procedure; minimising
/// does.
#[test]
fn the_keyboard_menu_never_reaches_the_title() {
    let class = w!("ravana test window");
    let description = WNDCLASSW {
        lpfnWndProc: Some(own_procedure),
        lpszClassName: class,
        ..WNDCLASSW::default()
    };
    assert_ne!(unsafe { RegisterClassW(&raw const description) }, 0);
    let window = hidden(class);
    unsafe { hook(window) };
    let keymenu = usize::try_from(SC_KEYMENU).unwrap();
    let minimize = usize::try_from(SC_MINIMIZE).unwrap();
    for (command, key) in [
        (keymenu, 0),
        (keymenu, 0x46),
        (keymenu | 3, 0),
        (minimize, 0),
    ] {
        let sent = unsafe {
            SendMessageW(
                window,
                WM_SYSCOMMAND,
                Some(WPARAM(command)),
                Some(LPARAM(key)),
            )
        };
        assert_eq!(sent, LRESULT(0));
    }
    let heard = COMMANDS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert_eq!(heard, [minimize]);
    unsafe { DestroyWindow(window) }.unwrap();
}
