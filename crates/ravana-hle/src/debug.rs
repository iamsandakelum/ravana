//! The game's debugging calls. Its debug messages go to Ravana's log, so a
//! failed check that explains itself is seen; it never runs under a
//! debugger as far as it knows.

use std::ffi::{CStr, c_char};

use crate::vfs;

/// Ravana's replacement for the host debugging function `name`, if any.
pub(crate) fn find(name: &str) -> Option<*const ()> {
    let function = match name {
        "OutputDebugStringA" => output_narrow as *const (),
        "OutputDebugStringW" => output_wide as *const (),
        "IsDebuggerPresent" => debugger_present as *const (),
        _ => return None,
    };
    Some(function)
}

/// Logs one of the game's messages.
fn log(message: &str) {
    let message = message.trim_end_matches(['\r', '\n']);
    if !message.is_empty() {
        tracing::info!(target: "game", "{message}");
    }
}

/// The game's `OutputDebugStringA`.
///
/// # Safety
///
/// `text` is null or a NUL-terminated string.
unsafe extern "system" fn output_narrow(text: *const c_char) {
    if text.is_null() {
        return;
    }
    let bytes = unsafe { CStr::from_ptr(text) };
    log(&bytes.to_string_lossy());
}

/// The game's `OutputDebugStringW`.
///
/// # Safety
///
/// `text` is null or a NUL-terminated UTF-16 string.
unsafe extern "system" fn output_wide(text: *const u16) {
    if let Some(units) = unsafe { vfs::wide_units(text) } {
        log(&String::from_utf16_lossy(&units));
    }
}

/// The game's `IsDebuggerPresent`: never.
extern "system" fn debugger_present() -> i32 {
    crate::FALSE
}

#[cfg(test)]
mod tests {
    use super::{debugger_present, find};

    /// The debugging calls resolve and report no debugger.
    #[test]
    fn debugging() {
        assert!(find("OutputDebugStringA").is_some());
        assert!(find("DebugBreak").is_none());
        assert_eq!(debugger_present(), 0);
    }
}
