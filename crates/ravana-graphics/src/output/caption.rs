//! The window's caption while frames are counted (spec 04 3.11.7): the
//! window's own text, read once without a message to its thread, then the
//! frame rate, the milliseconds a frame takes and the draws a frame. The
//! newest caption waits in one slot; a thread started once looks every
//! 100 ms and sets it, so a present never waits on the window's thread.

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

/// The newest caption not yet set, with its window.
static PENDING: Mutex<Option<(usize, String)>> = Mutex::new(None);

/// The newest window's own text, read once.
static OWN: Mutex<Option<(usize, String)>> = Mutex::new(None);

/// What sets the captions in place of `SetWindowTextW`, once one is given.
static SETTER: Mutex<Option<Setter>> = Mutex::new(None);

/// The caption of a window whose own text is `own`, at `fps` frames a
/// second, `milliseconds` a frame and `draws` draws a frame.
pub fn caption(own: &str, fps: f64, milliseconds: f64, draws: f64) -> String {
    format!("{own} | Ravana ({fps:.0} fps, {milliseconds:.1} ms/frame {draws:.0} draws/frame)")
}

/// Gives what sets the captions from the caption thread in place of
/// `SetWindowTextW`.
pub fn set_setter(setter: Setter) {
    *SETTER.lock().unwrap_or_else(PoisonError::into_inner) = Some(setter);
}

/// Parks the caption of `window`, an address, for the figures, in place of
/// any caption not yet set; the caption thread sets it.
pub fn park(window: usize, fps: f64, milliseconds: f64, draws: f64) {
    let text = caption(&own_text(window), fps, milliseconds, draws);
    *PENDING.lock().unwrap_or_else(PoisonError::into_inner) = Some((window, text));
    start();
}

/// The own text of `window`, read the first time it is asked for, before
/// any caption of ours replaces it.
fn own_text(window: usize) -> String {
    let mut own = OWN.lock().unwrap_or_else(PoisonError::into_inner);
    match &*own {
        Some((known, text)) if *known == window => text.clone(),
        _ => {
            let text = ravana_sys::window::text(window);
            *own = Some((window, text.clone()));
            text
        }
    }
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
