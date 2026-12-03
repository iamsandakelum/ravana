//! The game's module handles, paths, procedures and library loads. A title
//! image (the executable and its DLLs) is found by its original file name,
//! and its path is the file in the game folder; a DLL the title loads late
//! is mapped and bound by Ravana; a console library Ravana stands in for
//! loads as a pseudo module whose functions are Ravana's; a Windows DLL on
//! the pass-through list goes to Windows; anything else is refused, which
//! keeps the game off paths the network guard does not see.

use std::collections::HashSet;
use std::ffi::{c_char, c_void};
use std::sync::{Mutex, PoisonError};

use windows::Win32::Foundation::{FreeLibrary, HANDLE, HMODULE};
use windows::Win32::System::LibraryLoader::{
    DisableThreadLibraryCalls, GetModuleFileNameA, GetModuleFileNameW, GetModuleHandleA,
    GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_FLAGS, LoadLibraryExA, LoadLibraryExW,
};
use windows::core::{PCSTR, PCWSTR};

use crate::ffi::{self, MOD_NOT_FOUND};
use crate::imports;
use crate::loader;
use crate::process::record::{self, LateLoad};

/// Load flags under which a `LoadLibraryEx` runs no code: no references
/// resolved, as a data file, as an image resource, as an exclusive data
/// file.
const NO_CODE: u32 = 0x1 | 0x2 | 0x20 | 0x40;

/// Lowercase names already logged as refused.
static REFUSED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// What a name of a module came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    /// A title image or a pseudo module, at this handle.
    Handle(usize),
    /// Windows' to answer.
    NotOurs,
    /// Refused, the last error set to 126.
    Refused,
}

/// Finds the module `name` names. With `load` (a `LoadLibrary` that runs
/// code), a title DLL not mapped yet is loaded late first.
pub fn find(name: &str, load: bool) -> Found {
    let file = ffi::library_file(name);
    if load {
        match record::load_late(&file) {
            LateLoad::Mapped(base) => return Found::Handle(base),
            LateLoad::Failed(error) => {
                tracing::error!(%error, file, "a title library could not be loaded");
                ffi::set_last_error(MOD_NOT_FOUND);
                return Found::Refused;
            }
            LateLoad::NotTitle => {}
        }
    }
    if let Some(base) = record::image_of_file(&file) {
        return Found::Handle(base);
    }
    if imports::passes_through(&file) {
        return Found::NotOurs;
    }
    if let Some(module) = imports::module_serving(&file) {
        if load {
            tracing::info!(file, "loaded as a pseudo module");
        }
        return Found::Handle(module.handle());
    }
    let lower = file.to_ascii_lowercase();
    let mut refused = REFUSED.lock().unwrap_or_else(PoisonError::into_inner);
    if refused.get_or_insert_with(HashSet::new).insert(lower) {
        tracing::warn!(file, "a library the game asked for is refused");
    }
    ffi::set_last_error(MOD_NOT_FOUND);
    Found::Refused
}

/// The handle `found` gives the game, or what Windows answers.
fn answer(found: Found, host: impl FnOnce() -> usize) -> usize {
    match found {
        Found::Handle(handle) => handle,
        Found::NotOurs => host(),
        Found::Refused => 0,
    }
}

/// `GetModuleHandleW`: a null name is the main image.
///
/// # Safety
///
/// `name` must be null or a NUL-terminated UTF-16 string.
pub unsafe extern "system" fn get_module_handle_w(name: *const u16) -> usize {
    let Some(text) = (unsafe { ffi::wide(name) }) else {
        return record::main_image();
    };
    answer(find(&text, false), || {
        unsafe { GetModuleHandleW(PCWSTR(name)) }.map_or(0, |module| module.0.addr())
    })
}

/// `GetModuleHandleA`, as [`get_module_handle_w`].
///
/// # Safety
///
/// `name` must be null or a NUL-terminated string.
pub unsafe extern "system" fn get_module_handle_a(name: *const c_char) -> usize {
    let Some(text) = (unsafe { ffi::narrow(name) }) else {
        return record::main_image();
    };
    answer(find(&text, false), || {
        unsafe { GetModuleHandleA(PCSTR(name.cast())) }.map_or(0, |module| module.0.addr())
    })
}

/// The module a handle means: null is the main image.
fn module_or_main(module: usize) -> usize {
    if module == 0 {
        record::main_image()
    } else {
        module
    }
}

/// `GetModuleFileNameW`: a title image's path is its original file.
///
/// # Safety
///
/// `buffer` must be null or hold `size` UTF-16 units.
pub unsafe extern "system" fn get_module_file_name_w(
    module: usize,
    buffer: *mut u16,
    size: u32,
) -> u32 {
    let base = module_or_main(module);
    if let Some(path) = record::image_path(base) {
        let units: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().collect();
        return unsafe { ffi::copy_out(buffer, size, &units) };
    }
    let room = usize::try_from(size).unwrap_or(0);
    if buffer.is_null() || room == 0 {
        ffi::set_last_error(ffi::INSUFFICIENT_BUFFER);
        return 0;
    }
    let out = unsafe { std::slice::from_raw_parts_mut(buffer, room) };
    let handle = HMODULE(std::ptr::with_exposed_provenance_mut::<c_void>(module));
    unsafe { GetModuleFileNameW(Some(handle), out) }
}

/// `GetModuleFileNameA`: a title image's path as UTF-8 bytes.
///
/// # Safety
///
/// `buffer` must be null or hold `size` bytes.
pub unsafe extern "system" fn get_module_file_name_a(
    module: usize,
    buffer: *mut u8,
    size: u32,
) -> u32 {
    let base = module_or_main(module);
    if let Some(path) = record::image_path(base) {
        let bytes = path.as_os_str().to_string_lossy().into_owned().into_bytes();
        return unsafe { ffi::copy_out(buffer, size, &bytes) };
    }
    let room = usize::try_from(size).unwrap_or(0);
    if buffer.is_null() || room == 0 {
        ffi::set_last_error(ffi::INSUFFICIENT_BUFFER);
        return 0;
    }
    let out = unsafe { std::slice::from_raw_parts_mut(buffer, room) };
    let handle = HMODULE(std::ptr::with_exposed_provenance_mut::<c_void>(module));
    unsafe { GetModuleFileNameA(Some(handle), out) }
}

/// `LoadLibraryExW`: a load that runs code may map a title DLL late.
///
/// # Safety
///
/// `name` must be null or a NUL-terminated UTF-16 string.
pub unsafe extern "system" fn load_library_ex_w(
    name: *const u16,
    file: HANDLE,
    flags: u32,
) -> usize {
    let host = || {
        unsafe { LoadLibraryExW(PCWSTR(name), Some(file), LOAD_LIBRARY_FLAGS(flags)) }
            .map_or(0, |module| module.0.addr())
    };
    match unsafe { ffi::wide(name) } {
        Some(text) => answer(find(&text, flags & NO_CODE == 0), host),
        None => host(),
    }
}

/// `LoadLibraryExA`, as [`load_library_ex_w`].
///
/// # Safety
///
/// `name` must be null or a NUL-terminated string.
pub unsafe extern "system" fn load_library_ex_a(
    name: *const c_char,
    file: HANDLE,
    flags: u32,
) -> usize {
    let host = || {
        unsafe { LoadLibraryExA(PCSTR(name.cast()), Some(file), LOAD_LIBRARY_FLAGS(flags)) }
            .map_or(0, |module| module.0.addr())
    };
    match unsafe { ffi::narrow(name) } {
        Some(text) => answer(find(&text, flags & NO_CODE == 0), host),
        None => host(),
    }
}

/// `LoadLibraryW`: `LoadLibraryExW(name, null, 0)`.
///
/// # Safety
///
/// `name` must be null or a NUL-terminated UTF-16 string.
pub unsafe extern "system" fn load_library_w(name: *const u16) -> usize {
    unsafe { load_library_ex_w(name, HANDLE::default(), 0) }
}

/// `LoadLibraryA`: `LoadLibraryExA(name, null, 0)`.
///
/// # Safety
///
/// `name` must be null or a NUL-terminated string.
pub unsafe extern "system" fn load_library_a(name: *const c_char) -> usize {
    unsafe { load_library_ex_a(name, HANDLE::default(), 0) }
}

/// The symbol text `GetProcAddress` is asked for: the name, or `#n` for
/// an ordinal (a pointer value below 0x10000).
///
/// # Safety
///
/// `name` must be an ordinal or a NUL-terminated string.
unsafe fn symbol(name: *const c_char) -> Option<String> {
    let value = name.addr();
    if value < 0x1_0000 {
        return Some(imports::ordinal_name(u16::try_from(value).unwrap_or(0)));
    }
    unsafe { ffi::narrow(name) }
}

/// `GetProcAddress`: a pseudo module answers with Ravana's functions; a
/// Windows DLL Ravana overrides answers with the override, so a title
/// that looks a function up by name cannot get past it.
///
/// # Safety
///
/// `name` must be an ordinal or a NUL-terminated string.
pub unsafe extern "system" fn get_proc_address(module: usize, name: *const c_char) -> usize {
    let module = module_or_main(module);
    let Some(text) = (unsafe { symbol(name) }) else {
        return 0;
    };
    if let Some(pseudo) = imports::pseudo(module) {
        if text.starts_with('#') {
            tracing::warn!(module = pseudo.name, symbol = %text, "a pseudo module asked for by ordinal");
            return 0;
        }
        return pseudo.export(&text).unwrap_or_else(|| {
            tracing::warn!(module = pseudo.name, symbol = %text, "not implemented");
            0
        });
    }
    if !record::is_image(module)
        && let Some(file) = ravana_sys::library::file_name(module)
        && let Some(address) = imports::ravana(&ffi::library_file(&file), &text)
    {
        return address;
    }
    let handle = HMODULE(std::ptr::with_exposed_provenance_mut::<c_void>(module));
    unsafe { GetProcAddress(handle, PCSTR(name.cast())) }.map_or(0, |function| function as usize)
}

/// `FreeLibrary`: pseudo modules and title images took no reference.
///
/// # Safety
///
/// `module` must be a handle the game holds.
pub unsafe extern "system" fn free_library(module: usize) -> i32 {
    if imports::pseudo(module).is_some() || record::is_image(module) {
        return 1;
    }
    let handle = HMODULE(std::ptr::with_exposed_provenance_mut::<c_void>(module));
    i32::from(unsafe { FreeLibrary(handle) }.is_ok())
}

/// `DisableThreadLibraryCalls`: a title image's thread notices are
/// Ravana's to deliver, so the loader answers for it.
///
/// # Safety
///
/// `module` must be a handle the game holds.
pub unsafe extern "system" fn disable_thread_library_calls(module: usize) -> i32 {
    if record::is_image(module) {
        return i32::from(loader::stop_thread_notices(module));
    }
    let handle = HMODULE(std::ptr::with_exposed_provenance_mut::<c_void>(module));
    i32::from(unsafe { DisableThreadLibraryCalls(handle) }.is_ok())
}
