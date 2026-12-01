//! The title of the game's window. It is given as the window is made and
//! stays: the game's own titles for its window are answered and kept out.

use std::sync::atomic::{AtomicUsize, Ordering};

/// The window's title.
const TITLE: &str = "Americas (Ported by the Ravana Project)";

/// The game's window, once made, as an address.
static WINDOW: AtomicUsize = AtomicUsize::new(0);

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

/// Whether `window` is the game's window, whose title is Ravana's: the
/// game's own titles for it are answered and kept out.
pub(crate) fn answers(window: usize) -> bool {
    window != 0 && window == WINDOW.load(Ordering::Acquire)
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
    };
    use windows::core::w;

    use super::{TITLE, adopt, answers};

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
}
