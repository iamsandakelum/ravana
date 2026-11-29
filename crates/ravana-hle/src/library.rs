//! The game's library loading. A console system library that the PC also
//! has under the same name, the game runtime, must never be the PC's own:
//! loading one gives a pseudo module whose functions are Ravana's.
//! Everything else goes to Windows.

use std::ffi::{CStr, c_char, c_void};

use windows::Win32::Foundation::{FARPROC, FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleA, GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_FLAGS, LoadLibraryExA,
    LoadLibraryExW,
};
use windows::core::{PCSTR, PCWSTR};

use crate::{TRUE, runtime, vfs};

/// A console library Ravana stands in for: its file name and how its
/// exports are found.
#[derive(Debug)]
struct Pseudo {
    /// The lowercase file name.
    name: &'static str,
    /// Ravana's function for an export name.
    find: fn(&str) -> Option<*const ()>,
}

/// The libraries Ravana stands in for.
static PSEUDO: [Pseudo; 1] = [Pseudo {
    name: "xgameruntime.dll",
    find: runtime::find_export,
}];

/// One byte per pseudo module, whose addresses are their handles: inside
/// Ravana, where no real module starts.
static HANDLES: [u8; 1] = [0];

/// Ravana's replacement for the host library function `name`, if any.
pub(crate) fn find(name: &str) -> Option<*const ()> {
    let function = match name {
        "LoadLibraryA" => load_narrow as *const (),
        "LoadLibraryW" => load_wide as *const (),
        "LoadLibraryExA" => load_narrow_ex as *const (),
        "LoadLibraryExW" => load_wide_ex as *const (),
        "GetModuleHandleA" => module_narrow as *const (),
        "GetModuleHandleW" => module_wide as *const (),
        "GetProcAddress" => proc_address as *const (),
        "FreeLibrary" => free_library as *const (),
        _ => return None,
    };
    Some(function)
}

/// The pseudo module a library name means, by its file name whatever the
/// path, case or missing extension.
fn pseudo_index(name: &str) -> Option<usize> {
    let file = name
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(name)
        .to_ascii_lowercase();
    let file = if file.contains('.') {
        file
    } else {
        format!("{file}.dll")
    };
    PSEUDO.iter().position(|pseudo| pseudo.name == file)
}

/// The handle of pseudo module `index`.
fn handle(index: usize) -> *mut c_void {
    HANDLES.get(index).map_or(std::ptr::null_mut(), |byte| {
        std::ptr::from_ref(byte).cast_mut().cast()
    })
}

/// The pseudo module `module` is, if it is one.
fn pseudo_of(module: *mut c_void) -> Option<&'static Pseudo> {
    (0..PSEUDO.len())
        .find(|&index| handle(index) == module)
        .and_then(|index| PSEUDO.get(index))
}

/// A NUL-terminated narrow string, if any.
///
/// # Safety
///
/// `text` is null or a NUL-terminated string.
unsafe fn narrow(text: *const c_char) -> Option<String> {
    (!text.is_null()).then(|| {
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    })
}

/// A NUL-terminated wide string, if any.
///
/// # Safety
///
/// `text` is null or a NUL-terminated UTF-16 string.
unsafe fn wide(text: *const u16) -> Option<String> {
    unsafe { vfs::wide_units(text) }.map(|units| String::from_utf16_lossy(&units))
}

/// The pseudo module for `name`, logged the first time it is loaded.
fn pseudo_load(name: &str) -> Option<*mut c_void> {
    let index = pseudo_index(name)?;
    tracing::debug!(target: "runtime", library = name, "the game loaded a console library Ravana stands in for");
    Some(handle(index))
}

/// `LoadLibraryExA(name, file, flags)`.
///
/// # Safety
///
/// `name` is null or a NUL-terminated string.
unsafe extern "system" fn load_narrow_ex(
    name: *const c_char,
    file: *mut c_void,
    flags: u32,
) -> *mut c_void {
    if let Some(module) = unsafe { narrow(name) }.as_deref().and_then(pseudo_load) {
        return module;
    }
    let file = (!file.is_null()).then_some(windows::Win32::Foundation::HANDLE(file));
    unsafe { LoadLibraryExA(PCSTR(name.cast()), file, LOAD_LIBRARY_FLAGS(flags)) }
        .map_or(std::ptr::null_mut(), |module| module.0)
}

/// `LoadLibraryExW(name, file, flags)`.
///
/// # Safety
///
/// `name` is null or a NUL-terminated UTF-16 string.
unsafe extern "system" fn load_wide_ex(
    name: *const u16,
    file: *mut c_void,
    flags: u32,
) -> *mut c_void {
    if let Some(module) = unsafe { wide(name) }.as_deref().and_then(pseudo_load) {
        return module;
    }
    let file = (!file.is_null()).then_some(windows::Win32::Foundation::HANDLE(file));
    unsafe { LoadLibraryExW(PCWSTR(name), file, LOAD_LIBRARY_FLAGS(flags)) }
        .map_or(std::ptr::null_mut(), |module| module.0)
}

/// `LoadLibraryA(name)`.
///
/// # Safety
///
/// `name` is null or a NUL-terminated string.
unsafe extern "system" fn load_narrow(name: *const c_char) -> *mut c_void {
    unsafe { load_narrow_ex(name, std::ptr::null_mut(), 0) }
}

/// `LoadLibraryW(name)`.
///
/// # Safety
///
/// `name` is null or a NUL-terminated UTF-16 string.
unsafe extern "system" fn load_wide(name: *const u16) -> *mut c_void {
    unsafe { load_wide_ex(name, std::ptr::null_mut(), 0) }
}

/// `GetModuleHandleA(name)`.
///
/// # Safety
///
/// `name` is null or a NUL-terminated string.
unsafe extern "system" fn module_narrow(name: *const c_char) -> *mut c_void {
    if let Some(index) = unsafe { narrow(name) }.as_deref().and_then(pseudo_index) {
        return handle(index);
    }
    unsafe { GetModuleHandleA(PCSTR(name.cast())) }.map_or(std::ptr::null_mut(), |module| module.0)
}

/// `GetModuleHandleW(name)`.
///
/// # Safety
///
/// `name` is null or a NUL-terminated UTF-16 string.
unsafe extern "system" fn module_wide(name: *const u16) -> *mut c_void {
    if let Some(index) = unsafe { wide(name) }.as_deref().and_then(pseudo_index) {
        return handle(index);
    }
    unsafe { GetModuleHandleW(PCWSTR(name)) }.map_or(std::ptr::null_mut(), |module| module.0)
}

/// `GetProcAddress(module, name or ordinal)`: Ravana's function for a pseudo
/// module, else the host's answer.
///
/// # Safety
///
/// `name` is an ordinal below 64 Ki or a NUL-terminated string.
unsafe extern "system" fn proc_address(module: *mut c_void, name: *const c_char) -> FARPROC {
    if let Some(pseudo) = pseudo_of(module) {
        let by_name = name.addr() > 0xFFFF;
        let found = if by_name {
            let text = unsafe { CStr::from_ptr(name) }.to_string_lossy();
            let found = (pseudo.find)(&text);
            if found.is_none() {
                tracing::warn!(target: "runtime", library = pseudo.name, function = %text, "the game looked for a function Ravana does not have");
            }
            found
        } else {
            None
        };
        return found.map(|function| unsafe {
            std::mem::transmute::<*const (), unsafe extern "system" fn() -> isize>(function)
        });
    }
    unsafe { GetProcAddress(HMODULE(module), PCSTR(name.cast())) }
}

/// `FreeLibrary(module)`: pseudo modules stay.
///
/// # Safety
///
/// `module` is a module the game loaded.
unsafe extern "system" fn free_library(module: *mut c_void) -> i32 {
    if pseudo_of(module).is_some() {
        return TRUE;
    }
    i32::from(unsafe { FreeLibrary(HMODULE(module)) }.is_ok())
}

#[cfg(test)]
mod tests {
    use super::{handle, load_wide, module_narrow, pseudo_index, pseudo_of};

    /// The game runtime is a pseudo module by any spelling; other libraries
    /// are the host's.
    #[test]
    fn pseudo_modules() {
        assert_eq!(pseudo_index("xgameruntime.dll"), Some(0));
        assert_eq!(pseudo_index("XGameRuntime"), Some(0));
        assert_eq!(
            pseudo_index("C:\\Windows\\System32\\XGAMERUNTIME.DLL"),
            Some(0)
        );
        assert_eq!(pseudo_index("kernel32.dll"), None);
        let name: Vec<u16> = "xgameruntime.dll\0".encode_utf16().collect();
        let module = unsafe { load_wide(name.as_ptr()) };
        assert_eq!(module, handle(0));
        assert!(pseudo_of(module).is_some());
        let host = unsafe { module_narrow(c"kernel32.dll".as_ptr()) };
        assert!(!host.is_null() && pseudo_of(host).is_none());
    }
}
