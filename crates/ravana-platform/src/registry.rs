//! The registry as the title reads it. The console names its model in the
//! value `ConsoleMode` of
//! `HKLM\Software\Microsoft\Windows NT\CurrentVersion\OEM`, which the
//! title's own code turns into its device type; without that key it takes
//! the machine for a PC. Ravana answers that key for the console the title
//! is told it runs on; every other key is Windows' own.

use std::ffi::c_void;

use ravana_core::console::Console;
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, REG_SAM_FLAGS, REG_VALUE_TYPE, RegCloseKey, RegOpenKeyExW,
    RegOpenKeyW, RegQueryValueExW,
};
use windows::core::PCWSTR;

use crate::ffi::wide;

/// The key that holds the console's model, below the local machine.
const MODEL_KEY: &str = r"Software\Microsoft\Windows NT\CurrentVersion\OEM";

/// The value naming the model.
const MODEL_VALUE: &str = "ConsoleMode";

/// `ERROR_SUCCESS`.
const SUCCESS: u32 = 0;

/// `ERROR_FILE_NOT_FOUND`.
const FILE_NOT_FOUND: u32 = 2;

/// `ERROR_INVALID_PARAMETER`.
const INVALID_PARAMETER: u32 = 87;

/// `ERROR_MORE_DATA`.
const MORE_DATA: u32 = 234;

/// `REG_DWORD`.
const DWORD: u32 = 4;

/// The byte whose address is the model key's handle: inside Ravana, where
/// no Windows key handle can be.
static MODEL: u8 = 0;

/// The model key's handle.
fn model_key() -> *mut c_void {
    std::ptr::from_ref(&MODEL).cast_mut().cast()
}

/// What the model key holds in `ConsoleMode` for `console`.
const fn console_mode(console: Console) -> u32 {
    match console {
        Console::SeriesX => 0x64,
        Console::SeriesS => 0x60,
    }
}

/// The pointer, unless null.
fn given<T>(pointer: *mut T) -> Option<*mut T> {
    (!pointer.is_null()).then_some(pointer)
}

/// Whether the wide string at `text` is `expected`, whatever its case.
///
/// # Safety
///
/// `text` must be null or a NUL-terminated UTF-16 string.
unsafe fn named(text: *const u16, expected: &str) -> bool {
    unsafe { wide(text) }.is_some_and(|text| text.eq_ignore_ascii_case(expected))
}

/// Opens the model key when `root` and `path` name it: `None` when the
/// key is not Ravana's and Windows answers. The model key has no subkeys.
///
/// # Safety
///
/// `path` must be null or a NUL-terminated UTF-16 string; `out` null or
/// room for a handle.
unsafe fn open_model(root: *mut c_void, path: *const u16, out: *mut *mut c_void) -> Option<u32> {
    if root == model_key() {
        return Some(FILE_NOT_FOUND);
    }
    if root != HKEY_LOCAL_MACHINE.0 || !unsafe { named(path, MODEL_KEY) } || out.is_null() {
        return None;
    }
    unsafe { out.write_unaligned(model_key()) };
    Some(SUCCESS)
}

/// `RegOpenKeyW(root, path, key out)`.
///
/// # Safety
///
/// As Windows' own.
unsafe extern "system" fn open_key(
    root: *mut c_void,
    path: *const u16,
    out: *mut *mut c_void,
) -> u32 {
    if let Some(result) = unsafe { open_model(root, path, out) } {
        return result;
    }
    unsafe { RegOpenKeyW(HKEY(root), PCWSTR(path), out.cast::<HKEY>()) }.0
}

/// `RegOpenKeyExW(root, path, options, access, key out)`.
///
/// # Safety
///
/// As Windows' own.
unsafe extern "system" fn open_key_ex(
    root: *mut c_void,
    path: *const u16,
    options: u32,
    access: u32,
    out: *mut *mut c_void,
) -> u32 {
    if let Some(result) = unsafe { open_model(root, path, out) } {
        return result;
    }
    unsafe {
        RegOpenKeyExW(
            HKEY(root),
            PCWSTR(path),
            Some(options),
            REG_SAM_FLAGS(access),
            out.cast::<HKEY>(),
        )
    }
    .0
}

/// `RegQueryValueExW(key, name, reserved, type out, data, size in and
/// out)`: the model key holds one value, the console's model.
///
/// # Safety
///
/// As Windows' own.
unsafe extern "system" fn query_value(
    key: *mut c_void,
    name: *const u16,
    reserved: *mut u32,
    kind: *mut u32,
    data: *mut u8,
    size: *mut u32,
) -> u32 {
    if key != model_key() {
        let reserved = given(reserved).map(<*mut u32>::cast_const);
        let kind = given(kind.cast::<REG_VALUE_TYPE>());
        return unsafe {
            RegQueryValueExW(
                HKEY(key),
                PCWSTR(name),
                reserved,
                kind,
                given(data),
                given(size),
            )
        }
        .0;
    }
    if !unsafe { named(name, MODEL_VALUE) } {
        return FILE_NOT_FOUND;
    }
    if !data.is_null() && size.is_null() {
        return INVALID_PARAMETER;
    }
    if !kind.is_null() {
        unsafe { kind.write_unaligned(DWORD) };
    }
    if size.is_null() {
        return SUCCESS;
    }
    let room = unsafe { size.read_unaligned() };
    unsafe { size.write_unaligned(4) };
    if data.is_null() {
        return SUCCESS;
    }
    if room < 4 {
        return MORE_DATA;
    }
    let console = crate::xmem::budget::console();
    unsafe { data.cast::<u32>().write_unaligned(console_mode(console)) };
    tracing::info!(target: "system", console = ?console, "the title read its console model");
    SUCCESS
}

/// `RegCloseKey(key)`.
///
/// # Safety
///
/// As Windows' own.
unsafe extern "system" fn close_key(key: *mut c_void) -> u32 {
    if key == model_key() {
        return SUCCESS;
    }
    unsafe { RegCloseKey(HKEY(key)) }.0
}

/// The registry's exports.
pub fn exports() -> Vec<(&'static str, usize)> {
    [
        ("RegOpenKeyW", open_key as *const ()),
        ("RegOpenKeyExW", open_key_ex as *const ()),
        ("RegQueryValueExW", query_value as *const ()),
        ("RegCloseKey", close_key as *const ()),
    ]
    .into_iter()
    .map(|(name, function)| (name, function as usize))
    .collect()
}

#[cfg(test)]
mod tests {
    use ravana_core::console::Console;
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    use super::{
        DWORD, FILE_NOT_FOUND, INVALID_PARAMETER, MODEL_KEY, MORE_DATA, SUCCESS, close_key,
        console_mode, model_key, open_key, open_key_ex, query_value,
    };

    /// `text` as a NUL-terminated wide string.
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// Case 8.6.8: opening the model key below the local machine, in any
    /// case, gives Ravana's key, whose `ConsoleMode` is the chosen
    /// model's; it has no other value and no subkeys; the same path below
    /// another root is Windows'.
    #[test]
    fn the_model_key() {
        let null = std::ptr::null_mut();
        let mut key = null;
        let path = wide(&MODEL_KEY.to_ascii_lowercase());
        assert_eq!(
            unsafe { open_key(HKEY_LOCAL_MACHINE.0, path.as_ptr(), &raw mut key) },
            SUCCESS
        );
        assert_eq!(key, model_key());
        let name = wide("consolemode");
        let (mut kind, mut value, mut size) = (0_u32, 0_u32, 4_u32);
        let data = (&raw mut value).cast();
        let read = unsafe {
            query_value(
                key,
                name.as_ptr(),
                null.cast(),
                &raw mut kind,
                data,
                &raw mut size,
            )
        };
        assert_eq!(read, SUCCESS);
        assert_eq!(
            (kind, size, value),
            (DWORD, 4, console_mode(crate::xmem::budget::console()))
        );
        let mut small = 2_u32;
        let short = unsafe {
            query_value(
                key,
                name.as_ptr(),
                null.cast(),
                null.cast(),
                data,
                &raw mut small,
            )
        };
        assert_eq!((short, small), (MORE_DATA, 4));
        let no_size = unsafe {
            query_value(
                key,
                name.as_ptr(),
                null.cast(),
                null.cast(),
                data,
                null.cast(),
            )
        };
        assert_eq!(no_size, INVALID_PARAMETER);
        let other = wide("Other");
        let missing = unsafe {
            query_value(
                key,
                other.as_ptr(),
                null.cast(),
                null.cast(),
                data,
                &raw mut size,
            )
        };
        assert_eq!(missing, FILE_NOT_FOUND);
        let mut sub = null;
        let empty = wide("");
        for asked in [other.as_ptr(), empty.as_ptr()] {
            assert_eq!(
                unsafe { open_key_ex(key, asked, 0, 1, &raw mut sub) },
                FILE_NOT_FOUND
            );
        }
        assert_eq!(unsafe { close_key(key) }, SUCCESS);
        let mut elsewhere = null;
        let opened =
            unsafe { open_key_ex(HKEY_CURRENT_USER.0, path.as_ptr(), 0, 1, &raw mut elsewhere) };
        if opened == SUCCESS {
            assert_ne!(elsewhere, model_key());
            assert_eq!(unsafe { close_key(elsewhere) }, SUCCESS);
        }
        assert_eq!(console_mode(Console::SeriesX), 0x64);
        assert_eq!(console_mode(Console::SeriesS), 0x60);
    }

    /// Every other key is Windows'.
    #[test]
    fn other_keys() {
        let null = std::ptr::null_mut();
        let mut key = null;
        let path = wide(r"Software\Microsoft\Windows NT\CurrentVersion");
        assert_eq!(
            unsafe { open_key(HKEY_LOCAL_MACHINE.0, path.as_ptr(), &raw mut key) },
            SUCCESS
        );
        assert_ne!(key, model_key());
        let name = wide("ProductName");
        let mut size = 0_u32;
        let read = unsafe {
            query_value(
                key,
                name.as_ptr(),
                null.cast(),
                null.cast(),
                null.cast(),
                &raw mut size,
            )
        };
        assert_eq!(read, SUCCESS);
        assert!(size > 0);
        assert_eq!(unsafe { close_key(key) }, SUCCESS);
    }
}
