//! Windows' own libraries: loaded from System32 only, their functions found
//! by name or ordinal, and their files named.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, GetModuleHandleA, GetProcAddress, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExA, LoadLibraryExW,
};
use windows::Win32::System::ProcessStatus::{GetModuleInformation, MODULEINFO};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::{PCSTR, PCWSTR};

/// The module handle of the address `module`.
fn handle(module: usize) -> HMODULE {
    HMODULE(std::ptr::with_exposed_provenance_mut::<c_void>(module))
}

/// Loads DLL `name` from System32 and no other folder; its handle, or
/// `None` when it cannot be loaded.
pub fn load_system32(name: &str) -> Option<usize> {
    let mut text = name.as_bytes().to_vec();
    text.push(0);
    let module =
        unsafe { LoadLibraryExA(PCSTR(text.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()?;
    Some(module.0.expose_provenance())
}

/// Loads the DLL at the full `path`, what it needs looked for in its own
/// folder and System32 only; its handle, or `None` when it cannot be
/// loaded.
pub fn load_from(path: &Path) -> Option<usize> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
    let module = unsafe { LoadLibraryExW(PCWSTR(wide.as_ptr()), None, flags) }.ok()?;
    Some(module.0.expose_provenance())
}

/// Loads a player's mod at the full `path`, what it needs looked for in its
/// own folder, the program's folder, System32 and the folders added for
/// the process; its handle.
///
/// # Errors
///
/// The Windows error code that refused it.
pub fn load_mod(path: &Path) -> Result<usize, u32> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS;
    match unsafe { LoadLibraryExW(PCWSTR(wide.as_ptr()), None, flags) } {
        Ok(module) => Ok(module.0.expose_provenance()),
        Err(error) => Err(win32_code(error.code().0)),
    }
}

/// The Windows error code an `HRESULT` from a failed call carries.
const fn win32_code(result: i32) -> u32 {
    result.cast_unsigned() & 0xFFFF
}

/// The handle of DLL `name` where the process has it loaded already,
/// never loading it; `None` where it is not loaded.
pub fn loaded(name: &str) -> Option<usize> {
    let mut text = name.as_bytes().to_vec();
    text.push(0);
    let module = unsafe { GetModuleHandleA(PCSTR(text.as_ptr())) }.ok()?;
    Some(module.0.expose_provenance())
}

/// The span the module at `module` takes in the process's memory, from its
/// first byte to past its last; `None` when Windows does not say.
pub fn image_span(module: usize) -> Option<(usize, usize)> {
    let mut information = MODULEINFO::default();
    let size = u32::try_from(size_of::<MODULEINFO>()).ok()?;
    let process = unsafe { GetCurrentProcess() };
    unsafe { GetModuleInformation(process, handle(module), &raw mut information, size) }.ok()?;
    let start = information.lpBaseOfDll.expose_provenance();
    let length = usize::try_from(information.SizeOfImage).ok()?;
    Some((start, start.checked_add(length)?))
}

/// The function `name` the module at `module` exports.
pub fn procedure(module: usize, name: &str) -> Option<usize> {
    let mut text = name.as_bytes().to_vec();
    text.push(0);
    let function = unsafe { GetProcAddress(handle(module), PCSTR(text.as_ptr())) }?;
    Some(function as usize)
}

/// The function the module at `module` exports as ordinal `ordinal`.
pub fn procedure_ordinal(module: usize, ordinal: u16) -> Option<usize> {
    let pointer = std::ptr::without_provenance::<u8>(usize::from(ordinal));
    let function = unsafe { GetProcAddress(handle(module), PCSTR(pointer)) }?;
    Some(function as usize)
}

/// The path of the file the module at `module` was loaded from.
pub fn file_name(module: usize) -> Option<String> {
    let mut name = [0_u16; 260];
    let length = unsafe { GetModuleFileNameW(Some(handle(module)), &mut name) };
    let length = usize::try_from(length).ok().filter(|&length| length > 0)?;
    Some(String::from_utf16_lossy(&name[..length]))
}

#[cfg(test)]
mod tests {
    use super::{
        file_name, image_span, load_from, load_system32, loaded, procedure, procedure_ordinal,
    };

    /// A DLL the process has loaded is found without loading it, and one
    /// it has not, as the AMD driver's library on another card, is not; a
    /// loaded one's span holds its own exports.
    #[test]
    fn finds_loaded_libraries() {
        let kernel = loaded("kernel32.dll").unwrap();
        assert!(loaded("no-such-library-anywhere.dll").is_none());
        let (start, end) = image_span(kernel).unwrap();
        let tick = procedure(kernel, "GetTickCount").unwrap();
        assert!(
            (start..end).contains(&tick),
            "{start:#x}..{end:#x} {tick:#x}"
        );
    }

    /// System32's `kernel32.dll` loads, exports `GetTickCount` and names its
    /// own file; a DLL that is not there does not load.
    #[test]
    fn loads_from_system32() {
        let kernel = load_system32("kernel32.dll").unwrap();
        assert!(procedure(kernel, "GetTickCount").is_some());
        assert!(procedure(kernel, "NoSuchFunctionAnywhere").is_none());
        let path = file_name(kernel).unwrap().to_ascii_lowercase();
        assert!(path.ends_with("kernel32.dll"), "{path}");
        let sockets = load_system32("ws2_32.dll").unwrap();
        assert!(procedure_ordinal(sockets, 4).is_some());
        assert!(load_system32("no-such-library-anywhere.dll").is_none());
        let system = std::env::var_os("SystemRoot").unwrap();
        let user = std::path::Path::new(&system)
            .join("System32")
            .join("user32.dll");
        let module = load_from(&user).unwrap();
        assert!(procedure(module, "GetSystemMetrics").is_some());
        assert!(load_from(std::path::Path::new("C:/no/such/library.dll")).is_none());
    }
}
