//! The window's caption (spec 04 3.11.7): the title's name and Ravana's,
//! `Americas | Ravana`, as the window is given, then once frames are
//! counted the frame rate, the milliseconds a frame takes and the draws a
//! frame after them; the name is fixed, not
//! read from the window, whose own text is the title's. The newest caption
//! waits in one slot; a thread started once looks every 100 ms and sets
//! it, so a present never waits on the window's thread.

use std::sync::{Mutex, Once, PoisonError};
use std::time::Duration;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::SetWindowTextW;
use windows::core::PCWSTR;

/// How often the caption thread looks for a new caption.
const POLL: Duration = Duration::from_millis(100);

/// What sets a window's text from the caption thread, in place of
/// `SetWindowTextW`: the window, as an address, and the text; whether it
/// was set.
pub type Setter = fn(usize, &str) -> bool;

/// The caption's name: the title's and Ravana's.
const NAME: &str = "Americas | Ravana";

/// The newest caption not yet set, with its window.
static PENDING: Mutex<Option<(usize, String)>> = Mutex::new(None);

/// What sets the captions in place of `SetWindowTextW`, once one is given.
static SETTER: Mutex<Option<Setter>> = Mutex::new(None);

/// Held by a test while it parks captions one after another, so the
/// caption thread sets none of them before the last is parked.
#[cfg(test)]
pub(crate) static PARKING: Mutex<()> = Mutex::new(());

/// The caption at `fps` frames a second, `milliseconds` a frame and
/// `draws` draws a frame.
pub fn caption(fps: f64, milliseconds: f64, draws: f64) -> String {
    format!("{NAME} ({fps:.0} fps, {milliseconds:.1} ms/frame {draws:.0} draws/frame)")
}

/// Parks the caption's name alone for `window`, an address, as it is
/// given, before any frame is counted.
pub fn name(window: usize) {
    *PENDING.lock().unwrap_or_else(PoisonError::into_inner) = Some((window, NAME.to_owned()));
    start();
}

/// Gives what sets the captions from the caption thread in place of
/// `SetWindowTextW`.
pub fn set_setter(setter: Setter) {
    *SETTER.lock().unwrap_or_else(PoisonError::into_inner) = Some(setter);
}

/// Parks the caption of `window`, an address, for the figures, in place of
/// any caption not yet set; the caption thread sets it.
pub fn park(window: usize, fps: f64, milliseconds: f64, draws: f64) {
    let text = caption(fps, milliseconds, draws);
    *PENDING.lock().unwrap_or_else(PoisonError::into_inner) = Some((window, text));
    start();
}

/// Starts the caption thread, once.
fn start() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new()
            .name("ravana-caption".into())
            .spawn(run);
        if let Err(error) = spawned {
            tracing::warn!(target: "host", %error, "the caption thread did not start");
        }
    });
}

/// Sets the newest caption, every 100 ms, for ever.
fn run() {
    loop {
        std::thread::sleep(POLL);
        set_pending();
    }
}

/// Sets `window`'s text to `text` from this thread, the window's own
/// thread taking the message as it next reads its messages; whether it
/// was set.
fn set_window_text(window: usize, text: &str) -> bool {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    let handle = HWND(std::ptr::with_exposed_provenance_mut(window));
    unsafe { SetWindowTextW(handle, PCWSTR(wide.as_ptr())) }.is_ok()
}

/// Sets the caption waiting, if any, with the setter given, else through
/// the window's own text.
fn set_pending() {
    #[cfg(test)]
    let _parking = PARKING.lock().unwrap_or_else(PoisonError::into_inner);
    let setter = SETTER
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .unwrap_or(set_window_text);
    let pending = PENDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some((window, text)) = pending {
        let _ = setter(window, &text);
    }
}
