//! Reading and writing what the game passes to the functions it imports:
//! its strings, its buffers and the last error it sees.

/// Windows' own function `$name` of `$dll` as `$type`, looked up in
/// System32 once; a missing one ends the process at its first call.
macro_rules! system {
    ($dll:expr, $name:expr, $type:ty) => {{
        static ADDRESS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let address = *ADDRESS.get_or_init(|| crate::host::procedure($dll, $name).unwrap_or(0));
        if address == 0 {
            crate::ffi::missing($dll, $name);
        }
        unsafe { std::mem::transmute::<usize, $type>(address) }
    }};
}

use std::ffi::{CStr, c_char};

use windows::Win32::Foundation::{GetLastError, SetLastError, WIN32_ERROR};

/// The longest string read from the game, in characters.
const LONGEST: usize = 32_768;

/// `ERROR_INSUFFICIENT_BUFFER`.
pub(crate) const INSUFFICIENT_BUFFER: u32 = 122;

/// `ERROR_MOD_NOT_FOUND`.
pub(crate) const MOD_NOT_FOUND: u32 = 126;

/// The UTF-16 units at `pointer`, up to its NUL; `None` for a null
/// pointer.
///
/// # Safety
///
/// `pointer` must be null or point at a NUL-terminated UTF-16 string.
pub(crate) unsafe fn wide_units(pointer: *const u16) -> Option<Vec<u16>> {
    if pointer.is_null() {
        return None;
    }
    let mut length = 0;
    while length < LONGEST && unsafe { pointer.wrapping_add(length).read() } != 0 {
        length += 1;
    }
    let units = unsafe { std::slice::from_raw_parts(pointer, length) };
    Some(units.to_vec())
}

/// The UTF-16 string at `pointer`, up to its NUL; `None` for a null
/// pointer.
///
/// # Safety
///
/// `pointer` must be null or point at a NUL-terminated UTF-16 string.
pub(crate) unsafe fn wide(pointer: *const u16) -> Option<String> {
    let units = unsafe { wide_units(pointer) }?;
    Some(String::from_utf16_lossy(&units))
}

/// The narrow string at `pointer`, up to its NUL, read as UTF-8 where it
/// is; `None` for a null pointer.
///
/// # Safety
///
/// `pointer` must be null or point at a NUL-terminated string.
pub(crate) unsafe fn narrow(pointer: *const c_char) -> Option<String> {
    if pointer.is_null() {
        return None;
    }
    let text = unsafe { CStr::from_ptr(pointer) };
    Some(text.to_string_lossy().into_owned())
}

/// The bytes of the narrow string at `pointer`, up to its NUL; `None` for
/// a null pointer.
///
/// # Safety
///
/// `pointer` must be null or point at a NUL-terminated string.
pub(crate) unsafe fn narrow_bytes(pointer: *const c_char) -> Option<Vec<u8>> {
    if pointer.is_null() {
        return None;
    }
    let text = unsafe { CStr::from_ptr(pointer) };
    Some(text.to_bytes().to_vec())
}

/// Sets the game thread's last error.
pub(crate) fn set_last_error(code: u32) {
    unsafe { SetLastError(WIN32_ERROR(code)) };
}

/// The calling thread's last error.
pub(crate) fn last_error() -> u32 {
    unsafe { GetLastError() }.0
}

/// Copies `units` into the game's buffer of `size` units at `buffer` as a
/// path call does: with no buffer or a size of 0, last error 122 and 0;
/// else at most `size - 1` units and a NUL, and when cut, last error 122
/// and `size`; else the length.
///
/// # Safety
///
/// `buffer` must be null or hold `size` units of `T`.
pub(crate) unsafe fn copy_out<T: Copy + Default>(buffer: *mut T, size: u32, units: &[T]) -> u32 {
    let room = usize::try_from(size).unwrap_or(0);
    if buffer.is_null() || room == 0 {
        set_last_error(INSUFFICIENT_BUFFER);
        return 0;
    }
    let copied = units.len().min(room - 1);
    let out = unsafe { std::slice::from_raw_parts_mut(buffer, room) };
    out[..copied].copy_from_slice(&units[..copied]);
    out[copied] = T::default();
    if copied < units.len() {
        set_last_error(INSUFFICIENT_BUFFER);
        return size;
    }
    u32::try_from(copied).unwrap_or(size)
}

/// The file part of a library name: what follows the last `\` or `/`,
/// with `.dll` added when it has no extension.
pub(crate) fn library_file(name: &str) -> String {
    let file = name.rsplit(['\\', '/']).next().unwrap_or(name);
    if file.contains('.') {
        file.to_owned()
    } else {
        format!("{file}.dll")
    }
}

/// The return addresses two frames above the caller, up to twelve, each
/// named `module+offset`, joined with ` < `.
pub(crate) fn callers() -> String {
    ravana_sys::process::return_addresses(2, 12)
        .into_iter()
        .map(|address| match ravana_sys::process::module_at(address) {
            Some((module, base)) => format!("{module}+{:#x}", address - base),
            None => format!("{address:#x}"),
        })
        .collect::<Vec<_>>()
        .join(" < ")
}

/// Ends the process: Windows lacks a function the game needs.
pub(crate) fn missing(dll: &str, name: &str) -> ! {
    tracing::error!(dll, name, "Windows lacks a function the game needs");
    std::process::abort()
}
