//! The mouse kept to the game's window and hidden while the game has it:
//! in play and in menus, unless menus are set to free it; never while the
//! window is behind another, moved, sized, minimised or not answering, in
//! Ravana's own menu or while typing, and not on screens the game pauses
//! for that are not known menus. F9 frees it and takes it back; a click
//! in the window takes it back too, and that click never reaches the
//! game. On the world map it is kept to the window and hidden but not
//! taken, as the map's own cursor follows it, and in the game's menus kept
//! to the window and shown, as the item under it takes the focus. The clip
//! is set again only when the window moves or the display changes, from the
//! window's own thread.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};

use windows::Win32::Foundation::{HWND, POINT, RECT};
#[cfg(not(test))]
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::UI::WindowsAndMessaging::{
    ClipCursor, GetClientRect, HTCLIENT, IDC_ARROW, LoadCursorW, SIZE_MINIMIZED, SetCursor,
    WM_ACTIVATEAPP, WM_DISPLAYCHANGE, WM_ENTERSIZEMOVE, WM_EXITSIZEMOVE, WM_KEYDOWN, WM_KILLFOCUS,
    WM_MOVE, WM_SETCURSOR, WM_SHOWWINDOW, WM_SIZE,
};
#[cfg(not(test))]
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, IsHungAppWindow, IsIconic, PostMessageW, SetCursorPos, WM_MOUSEMOVE,
};

use crate::context::{Context, Micros};
use crate::layer::{Layer, Stack};
use crate::settings::MenuCursor;

/// Whether the player wants the mouse taken: F9 frees it.
static WANTED: AtomicBool = AtomicBool::new(true);

/// Whether the mouse is taken.
static CAPTURED: AtomicBool = AtomicBool::new(false);

/// How the mouse points while kept to the window but not taken, as
/// [`Pointing::code`] gives it.
static POINTING: AtomicU8 = AtomicU8::new(0);

/// How the mouse points while kept to the window but not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Pointing {
    /// It does not: it is taken, or free, as the situation says.
    #[default]
    No,
    /// Hidden, as on the world map, whose own cursor follows it.
    Hidden,
    /// Shown, as in the game's menus, whose item under it takes the focus.
    Shown,
}

impl Pointing {
    /// How the mouse points: hidden on the world map while its cursor
    /// follows the mouse, `map`; shown on a menu of the game whose items it
    /// focuses, `hovering`, unless menus free it, `menu`; else not.
    pub(crate) fn of(map: bool, hovering: bool, menu: MenuCursor) -> Self {
        if map {
            Self::Hidden
        } else if hovering && menu == MenuCursor::Hidden {
            Self::Shown
        } else {
            Self::No
        }
    }

    /// Its code, as [`POINTING`] keeps it.
    const fn code(self) -> u8 {
        match self {
            Self::No => 0,
            Self::Hidden => 1,
            Self::Shown => 2,
        }
    }

    /// How the mouse points now.
    fn now() -> Self {
        match POINTING.load(Ordering::Acquire) {
            1 => Self::Hidden,
            2 => Self::Shown,
            _ => Self::No,
        }
    }
}

/// Whether the window is being moved or sized.
static SIZING: AtomicBool = AtomicBool::new(false);

/// Whether the left button is ignored until it goes up: the click that
/// took the mouse.
static SWALLOW: AtomicBool = AtomicBool::new(false);

/// When the window came back to the front, in microseconds.
static FRONT_AT: AtomicU64 = AtomicU64::new(0);

/// How long after the window comes back clicks are ignored.
const MASK: Micros = 100_000;

/// F9.
const F9: usize = 0x78;

/// A key message's flag of a key already down.
const REPEAT: isize = 1 << 30;

/// Whether the mouse is taken now, given: the player `wants` it, the
/// window is in `front`, the situation `context` with menus' pointer
/// `menu`, the window is `sizing` or `minimised`, and its thread is
/// `responsive`.
#[must_use]
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "each a fact the rule weighs"
)]
pub fn should_capture(
    wants: bool,
    front: bool,
    context: Context,
    menu: MenuCursor,
    sizing: bool,
    minimised: bool,
    responsive: bool,
) -> bool {
    let takes = match context.stack {
        Stack::Exclusive(Layer::TextEntry | Layer::Overlay) => false,
        Stack::Exclusive(Layer::Menu) => menu == MenuCursor::Hidden,
        _ => !context.soft_menu,
    };
    wants && front && takes && !sizing && !minimised && responsive
}

/// Whether the mouse is taken.
#[must_use]
pub fn captured() -> bool {
    CAPTURED.load(Ordering::Acquire)
}

/// The window's handle.
fn handle(window: usize) -> HWND {
    HWND(std::ptr::with_exposed_provenance_mut(window))
}

/// Takes the mouse into `window`, in `front` or not, given the situation
/// `context` with the menus' pointer `menu`, or frees it, at `now`;
/// whether it is taken. A left button `held` as it is taken is ignored
/// until it goes up. While the mouse is `pointing` it is not taken but kept
/// to the window: hidden on the world map, so only the map's cursor shows,
/// and shown in the game's menus, whose item under it takes the focus.
/// `RAVANA_NO_CAPTURE=1` never takes it.
#[cfg(not(test))]
pub(crate) fn follow(
    window: Option<usize>,
    front: bool,
    context: Context,
    menu: MenuCursor,
    held: bool,
    now: Micros,
    pointing: Pointing,
) -> bool {
    static NEVER: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let never = *NEVER
        .get_or_init(|| std::env::var_os("RAVANA_NO_CAPTURE").is_some_and(|value| value == "1"));
    let Some(window) = window else {
        return false;
    };
    let hwnd = handle(window);
    let wanted = !never
        && pointing == Pointing::No
        && should_capture(
            WANTED.load(Ordering::Acquire),
            front,
            context,
            menu,
            SIZING.load(Ordering::Acquire),
            unsafe { IsIconic(hwnd) }.as_bool(),
            !unsafe { IsHungAppWindow(hwnd) }.as_bool(),
        );
    if front {
        if FRONT_AT.load(Ordering::Acquire) == 0 {
            FRONT_AT.store(now.max(1), Ordering::Release);
        }
    } else {
        FRONT_AT.store(0, Ordering::Release);
    }
    let pointing = if front && !never {
        pointing
    } else {
        Pointing::No
    };
    let mut changed = false;
    if wanted != captured() {
        if wanted {
            clip(window);
            if held {
                SWALLOW.store(true, Ordering::Release);
            }
            CAPTURED.store(true, Ordering::Release);
            tracing::info!(target: "input", "cursor captured");
        } else {
            let _ = unsafe { ClipCursor(None) };
            CAPTURED.store(false, Ordering::Release);
            tracing::info!(target: "input", "cursor released");
        }
        changed = true;
    }
    if POINTING.swap(pointing.code(), Ordering::AcqRel) != pointing.code() {
        if pointing != Pointing::No {
            clip(window);
        } else if !captured() {
            let _ = unsafe { ClipCursor(None) };
        }
        changed = true;
    }
    if changed {
        refresh_cursor(window);
    }
    wanted
}

/// Has the window's thread set its cursor now rather than at the mouse's
/// next motion, so the pointer hides or shows as the mouse is taken or
/// let go.
#[cfg(not(test))]
fn refresh_cursor(window: usize) {
    let hit = isize::try_from(HTCLIENT | (WM_MOUSEMOVE << 16)).unwrap_or(1);
    let _ = unsafe {
        PostMessageW(
            Some(handle(window)),
            WM_SETCURSOR,
            WPARAM(window),
            LPARAM(hit),
        )
    };
}

/// Keeps the cursor to `window`'s client area, a pixel in from its edge.
fn clip(window: usize) {
    let hwnd = handle(window);
    let mut area = RECT::default();
    if unsafe { GetClientRect(hwnd, &raw mut area) }.is_err() {
        return;
    }
    let mut corners = [
        POINT {
            x: area.left,
            y: area.top,
        },
        POINT {
            x: area.right,
            y: area.bottom,
        },
    ];
    for corner in &mut corners {
        if !unsafe { ClientToScreen(hwnd, corner) }.as_bool() {
            return;
        }
    }
    let [top_left, bottom_right] = corners;
    let inset = i32::from(bottom_right.x - top_left.x > 4 && bottom_right.y - top_left.y > 4);
    let rectangle = RECT {
        left: top_left.x + inset,
        top: top_left.y + inset,
        right: bottom_right.x - inset,
        bottom: bottom_right.y - inset,
    };
    let _ = unsafe { ClipCursor(Some(&raw const rectangle)) };
}

/// Whether a press of the mouse's button `number` at `now`, the pointer
/// `over` the window or not, is ignored: a click in the window after F9
/// let the mouse go takes it back and goes no further, as does the click
/// that took it, until it goes up, and any click just as the window came
/// back.
pub(crate) fn masked(number: u8, over: bool, now: Micros) -> bool {
    if number == 1 && over && !captured() && !WANTED.load(Ordering::Acquire) {
        WANTED.store(true, Ordering::Release);
        SWALLOW.store(true, Ordering::Release);
        return true;
    }
    if number == 1 && SWALLOW.load(Ordering::Acquire) {
        return true;
    }
    let front = FRONT_AT.load(Ordering::Acquire);
    front != 0 && now.saturating_sub(front) < MASK
}

/// The mouse's button `number` went up: the left one is no longer
/// ignored.
pub(crate) fn released(number: u8) {
    if number == 1 {
        SWALLOW.store(false, Ordering::Release);
    }
}

/// The motion an absolute report means while the mouse is taken: how far
/// the pointer is from the middle of `window`, which it is put back to.
#[cfg(not(test))]
pub(crate) fn from_middle(window: usize) -> (i32, i32) {
    let hwnd = handle(window);
    let mut area = RECT::default();
    let mut pointer = POINT::default();
    if unsafe { GetClientRect(hwnd, &raw mut area) }.is_err()
        || unsafe { GetCursorPos(&raw mut pointer) }.is_err()
    {
        return (0, 0);
    }
    let mut middle = POINT {
        x: (area.right - area.left) / 2,
        y: (area.bottom - area.top) / 2,
    };
    if !unsafe { ClientToScreen(hwnd, &raw mut middle) }.as_bool() {
        return (0, 0);
    }
    let _ = unsafe { SetCursorPos(middle.x, middle.y) };
    (pointer.x - middle.x, pointer.y - middle.y)
}

/// Lets the mouse go wherever it is, as when the process ends.
pub fn release() {
    let _ = unsafe { ClipCursor(None) };
    CAPTURED.store(false, Ordering::Release);
    POINTING.store(Pointing::No.code(), Ordering::Release);
}

/// Handles a message of the game's window, on its thread: the cursor
/// hidden while taken or on the map and the arrow otherwise, F9, the clip set again
/// when the window moves or the display changes, and a loss of the
/// keyboard and mouse, the window deactivated, losing the focus,
/// minimised or hidden, told to the input thread at once. The answer when
/// the message is handled here.
pub fn window_message(window: usize, message: u32, wparam: usize, lparam: isize) -> Option<isize> {
    match message {
        WM_SETCURSOR if lparam & 0xFFFF == isize::try_from(HTCLIENT).unwrap_or(1) => {
            let cursor = if captured() || Pointing::now() == Pointing::Hidden {
                None
            } else {
                unsafe { LoadCursorW(None, IDC_ARROW) }.ok()
            };
            let _ = unsafe { SetCursor(cursor) };
            Some(1)
        }
        WM_KEYDOWN if wparam == F9 && lparam & REPEAT == 0 => {
            let wants = !WANTED.load(Ordering::Acquire);
            WANTED.store(wants, Ordering::Release);
            tracing::info!(target: "input", wants, "F9: the mouse");
            Some(0)
        }
        WM_KILLFOCUS => {
            crate::focus::lost();
            release();
            None
        }
        WM_ACTIVATEAPP if wparam == 0 => {
            crate::focus::lost();
            release();
            None
        }
        WM_SIZE if wparam == usize::try_from(SIZE_MINIMIZED).unwrap_or(1) => {
            crate::focus::lost();
            release();
            None
        }
        WM_SHOWWINDOW if wparam == 0 => {
            crate::focus::lost();
            None
        }
        WM_ENTERSIZEMOVE => {
            SIZING.store(true, Ordering::Release);
            release();
            None
        }
        WM_EXITSIZEMOVE => {
            SIZING.store(false, Ordering::Release);
            None
        }
        WM_MOVE | WM_SIZE | WM_DISPLAYCHANGE if captured() || Pointing::now() != Pointing::No => {
            clip(window);
            None
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::{FRONT_AT, Pointing, WANTED, masked, released, should_capture};
    use crate::context::Context;
    use crate::layer::{Layer, Stack};
    use crate::settings::MenuCursor;

    /// A situation with `stack`, soft or not.
    fn situation(stack: Stack, soft_menu: bool) -> Context {
        Context { stack, soft_menu }
    }

    /// In play and in menus the mouse is taken; never with the window
    /// behind, sized, minimised or hung, freed by F9, while typing, in
    /// Ravana's menu, on screens not known to be menus, or in menus set
    /// free.
    #[test]
    fn capture_rules() {
        let play = situation(Stack::Base(Layer::OnFoot, None), false);
        let menu = situation(Stack::Exclusive(Layer::Menu), false);
        let hidden = MenuCursor::Hidden;
        assert!(should_capture(true, true, play, hidden, false, false, true));
        assert!(should_capture(true, true, menu, hidden, false, false, true));
        assert!(!should_capture(
            true,
            true,
            menu,
            MenuCursor::Free,
            false,
            false,
            true
        ));
        assert!(should_capture(
            true,
            true,
            situation(Stack::Exclusive(Layer::Map), false),
            MenuCursor::Free,
            false,
            false,
            true
        ));
        assert!(!should_capture(
            false, true, play, hidden, false, false, true
        ));
        assert!(!should_capture(
            true, false, play, hidden, false, false, true
        ));
        assert!(!should_capture(true, true, play, hidden, true, false, true));
        assert!(!should_capture(true, true, play, hidden, false, true, true));
        assert!(!should_capture(
            true, true, play, hidden, false, false, false
        ));
        for stack in [
            Stack::Exclusive(Layer::TextEntry),
            Stack::Exclusive(Layer::Overlay),
        ] {
            assert!(!should_capture(
                true,
                true,
                situation(stack, false),
                hidden,
                false,
                false,
                true
            ));
        }
        let soft = situation(Stack::Base(Layer::OnFoot, None), true);
        assert!(!should_capture(
            true, true, soft, hidden, false, false, true
        ));
        let wheel = situation(Stack::Base(Layer::Driving, Some(Layer::Wheel)), false);
        assert!(should_capture(
            true, true, wheel, hidden, false, false, true
        ));
    }

    /// The pointer hides on the map, whose cursor follows it, shows on a
    /// menu whose items it focuses unless menus free it, and is neither
    /// elsewhere.
    #[test]
    fn the_pointer_shows_on_menus_it_works() {
        let (hidden, free) = (MenuCursor::Hidden, MenuCursor::Free);
        assert_eq!(Pointing::of(true, false, hidden), Pointing::Hidden);
        assert_eq!(Pointing::of(false, true, hidden), Pointing::Shown);
        assert_eq!(Pointing::of(false, true, free), Pointing::No);
        assert_eq!(Pointing::of(false, false, hidden), Pointing::No);
        assert_eq!(Pointing::of(true, true, hidden), Pointing::Hidden);
    }

    /// The click that takes the mouse back after F9 goes no further, nor
    /// does the left button until it goes up; any click just as the
    /// window comes back is dropped too.
    #[test]
    fn masks_clicks() {
        WANTED.store(false, Ordering::Release);
        assert!(masked(1, true, 1_000_000));
        assert!(WANTED.load(Ordering::Acquire));
        assert!(masked(1, true, 1_100_000));
        assert!(!masked(2, true, 1_100_000));
        released(1);
        assert!(!masked(1, true, 1_200_000));
        FRONT_AT.store(2_000_000, Ordering::Release);
        assert!(masked(2, true, 2_050_000));
        assert!(!masked(2, true, 2_150_000));
        FRONT_AT.store(0, Ordering::Release);
    }
}
