//! The title of the game's window. It is given as the window is made and
//! stays, the game's own titles for its window answered and kept out, until
//! frames are counted: then the frame rate, the milliseconds a frame takes
//! and the draws a frame follow it, set by the window's own thread when a
//! posted message asks, as setting it from another thread waits for the
//! window's thread to draw its caption.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

/// The window's title: the game's name, then Ravana's.
const TITLE: &str = "Americas | Ravana";

/// The name of the message asking the window's thread to show the newest
/// title.
const MESSAGE_NAME: &str = "RavanaTitle";

/// The game's window, once made, as an address.
static WINDOW: AtomicUsize = AtomicUsize::new(0);

/// The newest title, for the window's thread to show; empty once shown.
static NEWEST: Mutex<String> = Mutex::new(String::new());

/// The message asking the window's thread to show the newest title; `None`
/// if Windows refuses it.
pub(crate) fn message() -> Option<u32> {
    static MESSAGE: OnceLock<Option<u32>> = OnceLock::new();
    *MESSAGE.get_or_init(|| ravana_sys::window::message(MESSAGE_NAME))
}

/// The title for the game's window as it is made.
pub(crate) const fn text() -> &'static str {
    TITLE
}

/// Takes `window`, the game's new window, and titles it, on its own
/// thread.
pub(crate) fn adopt(window: usize) {
    WINDOW.store(window, Ordering::Release);
    let _ = ravana_sys::window::set_text(window, TITLE);
    tracing::info!(target: "window", title = TITLE, "the game's window is titled");
}

/// Shows in the game's window title `rate` frames a second, the
/// milliseconds a frame takes at that rate and `draws` draws a frame, as
/// `Americas | Ravana (30 fps, 33.3 ms/frame 3408 draws/frame)`; nothing before
/// the window is made. The window's thread is asked with a posted message,
/// so the caller never waits for it.
pub fn show_rate(rate: f64, draws: f64) {
    let window = WINDOW.load(Ordering::Acquire);
    if window == 0 {
        return;
    }
    *NEWEST.lock().unwrap_or_else(PoisonError::into_inner) = rate_text(rate, draws);
    if let Some(message) = message() {
        let _ = ravana_sys::window::post(window, message);
    }
}

/// Shows the newest title on `window`, on the window's own thread.
pub(crate) fn show_newest(window: usize) {
    let text = std::mem::take(&mut *NEWEST.lock().unwrap_or_else(PoisonError::into_inner));
    if !text.is_empty() {
        let _ = ravana_sys::window::set_text(window, &text);
    }
}

/// The title showing `rate` frames a second and `draws` draws a frame.
fn rate_text(rate: f64, draws: f64) -> String {
    let ms = if rate > 0.0 { 1000.0 / rate } else { 0.0 };
    format!("{TITLE} ({rate:.0} fps, {ms:.1} ms/frame {draws:.0} draws/frame)")
}

/// Whether `window` is the game's window, whose title is Ravana's: the
/// game's own titles for it are answered and kept out.
pub(crate) fn answers(window: usize) -> bool {
    window != 0 && window == WINDOW.load(Ordering::Acquire)
}

/// Held by each test that makes a window the game's, one at a time, as the
/// game's window is one for the whole process.
#[cfg(test)]
pub(crate) static GAME: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
    };
    use windows::core::w;

    use std::sync::PoisonError;

    use super::{GAME, TITLE, adopt, answers, rate_text};

    /// A hidden window made on this thread, as an address.
    fn window() -> usize {
        let made = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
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
        made.unwrap().0.expose_provenance()
    }

    /// Closes the window at `address`.
    fn close(address: usize) {
        let window = HWND(std::ptr::with_exposed_provenance_mut(address));
        unsafe { DestroyWindow(window) }.unwrap();
    }

    /// The game's window is titled as it is taken; only it is answered
    /// for.
    #[test]
    fn titles_the_window_as_it_is_made() {
        let _game = GAME.lock().unwrap_or_else(PoisonError::into_inner);
        let game = window();
        let other = window();
        adopt(game);
        assert_eq!(ravana_sys::window::text(game), TITLE);
        assert_eq!(ravana_sys::window::text(other), "Before");
        assert!(answers(game));
        assert!(!answers(other));
        assert!(!answers(0));
        close(game);
        close(other);
    }

    /// The title while frames are counted names the game, the rate, the
    /// milliseconds a frame takes at it and the draws a frame, rounded as
    /// shown; no frames give no time.
    #[test]
    fn titles_the_frame_rate() {
        assert_eq!(
            rate_text(30.0, 3408.4),
            "Americas | Ravana (30 fps, 33.3 ms/frame 3408 draws/frame)"
        );
        assert_eq!(
            rate_text(0.0, 0.0),
            "Americas | Ravana (0 fps, 0.0 ms/frame 0 draws/frame)"
        );
    }
}
