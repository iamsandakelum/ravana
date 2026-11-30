//! The Sticky Keys shortcut, which pops a dialog over the game after five
//! presses of Shift: turned off for a run, not saved by Windows, with its
//! setting kept in a small file so it is put back when the game ends,
//! after a crash, or at the next run if one was cut short.

use std::path::Path;

use windows::Win32::UI::Accessibility::{SKF_HOTKEYACTIVE, SKF_STICKYKEYSON, STICKYKEYS};
use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETSTICKYKEYS, SPI_SETSTICKYKEYS, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    SystemParametersInfoW,
};

/// The key of the setting in the file.
const KEY: &str = "sticky_keys";

/// Sticky Keys' settings now.
fn read() -> Option<STICKYKEYS> {
    let mut keys = STICKYKEYS {
        cbSize: u32::try_from(size_of::<STICKYKEYS>()).unwrap_or(8),
        ..STICKYKEYS::default()
    };
    unsafe {
        SystemParametersInfoW(
            SPI_GETSTICKYKEYS,
            keys.cbSize,
            Some((&raw mut keys).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .ok()?;
    Some(keys)
}

/// Sets Sticky Keys' settings to `keys`, for this session only.
fn write(mut keys: STICKYKEYS) -> bool {
    unsafe {
        SystemParametersInfoW(
            SPI_SETSTICKYKEYS,
            keys.cbSize,
            Some((&raw mut keys).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok()
}

/// Turns the Sticky Keys shortcut off unless Sticky Keys is on, keeping
/// its setting in `record`; true when it was turned off. A record left
/// from a run cut short is put back first.
pub fn shortcut_off(record: &Path) -> bool {
    restore(record);
    let Some(keys) = read() else {
        return false;
    };
    let flags = keys.dwFlags;
    if flags.0 & SKF_HOTKEYACTIVE.0 == 0 || flags.0 & SKF_STICKYKEYSON.0 != 0 {
        return false;
    }
    if std::fs::write(record, format!("{KEY} = {}\n", flags.0)).is_err() {
        return false;
    }
    let mut off = keys;
    off.dwFlags.0 &= !SKF_HOTKEYACTIVE.0;
    write(off)
}

/// Puts back the Sticky Keys setting `record` keeps, if any, and removes
/// the record; true when it did.
pub fn restore(record: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(record) else {
        return false;
    };
    let saved = text
        .lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == KEY)
        .and_then(|(_, value)| value.trim().parse::<u32>().ok());
    let restored = match (saved, read()) {
        (Some(flags), Some(mut keys)) => {
            keys.dwFlags.0 = flags;
            write(keys)
        }
        _ => false,
    };
    let _ = std::fs::remove_file(record);
    restored
}
