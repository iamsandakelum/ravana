use std::sync::{Mutex, PoisonError};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetPropW, GetWindowTextW, RegisterClassW,
    SC_KEYMENU, SC_MINIMIZE, SendMessageW, SetWindowTextW, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_SYSCOMMAND, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};
use windows::core::{PCWSTR, w};

use super::{PROPERTY, WINDOW, frame_of, hook, placed, set_caption, shrink};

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

/// A 1920 by 1080 client fits, centred and at its shape, into the work
/// area of a monitor left of and above the main one, at negative places,
/// inside its frame as Windows makes it at 96, 144 and 168 dots an inch,
/// the frame larger at each larger scale; a smaller client keeps its size.
#[test]
fn windows_fit_another_monitor() {
    let work = RECT {
        left: -1920,
        top: -200,
        right: 0,
        bottom: 840,
    };
    let style = WS_OVERLAPPEDWINDOW.0;
    let mut smaller = (0, 0);
    for dpi in [96, 144, 168] {
        let frame = frame_of(style, 0, dpi);
        assert!(
            frame.0 > smaller.0 && frame.1 > smaller.1,
            "{dpi}: {frame:?}"
        );
        smaller = frame;
        let ((x, y, width, height), client) = placed((1920, 1080), work, frame);
        assert_eq!((width - frame.0, height - frame.1), client, "{dpi}");
        assert!(
            (client.0 * 1080 - client.1 * 1920).abs() < 1920,
            "{dpi}: {client:?}"
        );
        assert!(x >= work.left && x + width <= work.right, "{dpi}");
        assert!(y >= work.top && y + height <= work.bottom, "{dpi}");
        assert!(
            ((x - work.left) - (work.right - x - width)).abs() <= 1,
            "{dpi}"
        );
        assert!(
            ((y - work.top) - (work.bottom - y - height)).abs() <= 1,
            "{dpi}"
        );
    }
    let (_, client) = placed((1280, 720), work, frame_of(style, 0, 96));
    assert_eq!(client, (1280, 720));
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

/// Runs the messages waiting for this thread's windows.
fn pump() {
    use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW};
    let mut message = MSG::default();
    while unsafe { PeekMessageW(&raw mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
        unsafe { DispatchMessageW(&raw const message) };
    }
}

/// The title's window keeps Ravana's caption: set from any thread through
/// a posted message its own thread takes, while the title's own window
/// titles, set or sent, are kept out; another hooked window takes its
/// own as before.
#[test]
fn the_title_keeps_ravanas_caption() {
    let window = hidden(w!("STATIC"));
    unsafe { hook(window) };
    let other = hidden(w!("STATIC"));
    unsafe { hook(other) };
    let before = WINDOW.swap(window.0.addr(), std::sync::atomic::Ordering::AcqRel);
    assert!(set_caption(window.0.addr(), "Americas | Ravana"));
    pump();
    assert_eq!(text(window), "Americas | Ravana");
    unsafe { SetWindowTextW(window, w!("Own title")) }.unwrap();
    assert_eq!(text(window), "Americas | Ravana");
    let own = w!("Sent title");
    let _ = unsafe {
        SendMessageW(
            window,
            windows::Win32::UI::WindowsAndMessaging::WM_SETTEXT,
            None,
            Some(LPARAM(own.as_ptr().expose_provenance().cast_signed())),
        )
    };
    assert_eq!(text(window), "Americas | Ravana");
    assert!(set_caption(
        window.0.addr(),
        "Americas | Ravana (30 fps, 33.3 ms/frame 0 draws/frame)"
    ));
    pump();
    assert_eq!(
        text(window),
        "Americas | Ravana (30 fps, 33.3 ms/frame 0 draws/frame)"
    );
    unsafe { SetWindowTextW(other, w!("Other")) }.unwrap();
    assert_eq!(text(other), "Other");
    WINDOW.store(before, std::sync::atomic::Ordering::Release);
    unsafe { DestroyWindow(window) }.unwrap();
    unsafe { DestroyWindow(other) }.unwrap();
}
