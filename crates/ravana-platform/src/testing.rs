//! What the tests share: one lock for those that mount drives or change
//! the title record, which every file call sees, and strings in the forms
//! the game passes.

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Held by each test that mounts drives or changes the title record.
static SERIAL: Mutex<()> = Mutex::new(());

/// Runs the caller alone among the tests that mount drives or change the
/// title record, starting with no drive mounted.
pub(crate) fn serial() -> MutexGuard<'static, ()> {
    let guard = SERIAL.lock().unwrap_or_else(PoisonError::into_inner);
    crate::files::drives::unmount_all();
    guard
}

/// `text` as UTF-16 with a NUL.
pub(crate) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `text` as bytes with a NUL.
pub(crate) fn narrow(text: &str) -> Vec<u8> {
    text.bytes().chain(std::iter::once(0)).collect()
}

/// UTF-16 `units` as text, up to a NUL.
pub(crate) fn text(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}
