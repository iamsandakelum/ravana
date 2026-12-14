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

/// The offset of the PE headers' offset in a module's first bytes.
const PE_OFFSET: usize = 0x3C;

/// The offset of a PE32+ image's optional header from its PE signature.
const OPTIONAL_HEADER: usize = 24;

/// The optional header's mark of a PE32+ image.
const PE32_PLUS: u16 = 0x20B;

/// The offset of the export table's entry among a PE32+ image's data
/// directories, from its optional header.
const EXPORT_ENTRY: usize = 112;

/// The longest export name read; a longer one matches nothing.
const LONGEST_NAME: usize = 256;

/// A module the process has loaded, read by offset within its image.
#[derive(Debug, Clone, Copy)]
struct Image {
    /// Its first byte.
    base: usize,
    /// The bytes its image spans.
    size: usize,
}

impl Image {
    /// The image of the module at `module`, as Windows spans it.
    fn of(module: usize) -> Option<Self> {
        let (base, end) = image_span(module)?;
        Some(Self {
            base,
            size: end.checked_sub(base)?,
        })
    }

    /// The `N` bytes `offset` bytes into the image; none past its end.
    fn bytes<const N: usize>(self, offset: usize) -> Option<[u8; N]> {
        if offset.checked_add(N)? > self.size {
            return None;
        }
        let mut bytes = [0_u8; N];
        unsafe { copy_from(self.base + offset, &mut bytes) };
        Some(bytes)
    }

    /// The little-endian `u16` `offset` bytes into the image.
    fn u16_at(self, offset: usize) -> Option<u16> {
        self.bytes(offset).map(u16::from_le_bytes)
    }

    /// The little-endian `u32` `offset` bytes into the image, widened.
    fn u32_at(self, offset: usize) -> Option<usize> {
        self.bytes(offset)
            .map(u32::from_le_bytes)
            .and_then(|value| usize::try_from(value).ok())
    }

    /// The name `offset` bytes into the image, up to its NUL; none when it
    /// runs past the image or past [`LONGEST_NAME`] bytes.
    fn name_at(self, offset: usize) -> Option<([u8; LONGEST_NAME], usize)> {
        let mut name = [0_u8; LONGEST_NAME];
        for (index, slot) in name.iter_mut().enumerate() {
            let [byte] = self.bytes::<1>(offset.checked_add(index)?)?;
            if byte == 0 {
                return Some((name, index));
            }
            *slot = byte;
        }
        None
    }

    /// The export table's offset and length; none for a module without
    /// one or not PE32+.
    fn export_table(self) -> Option<(usize, usize)> {
        let headers = self.u32_at(PE_OFFSET)?.checked_add(OPTIONAL_HEADER)?;
        if self.u16_at(headers)? != PE32_PLUS {
            return None;
        }
        let entry = headers.checked_add(EXPORT_ENTRY)?;
        let table = self.u32_at(entry)?;
        let length = self.u32_at(entry.checked_add(4)?)?;
        (table != 0 && length != 0).then_some((table, length))
    }
}

/// Copies `bytes.len()` bytes from `address` into `bytes`.
///
/// # Safety
///
/// `[address, address + bytes.len())` lies in the image of a module the
/// process keeps loaded while the copy runs.
unsafe fn copy_from(address: usize, bytes: &mut [u8]) {
    let at = std::ptr::with_exposed_provenance::<u8>(address);
    unsafe { std::ptr::copy_nonoverlapping(at, bytes.as_mut_ptr(), bytes.len()) };
}

/// The function the module at `module` exports under the first name
/// `wanted` takes, read from the module's own export table rather than
/// asked of the loader, which may hide a name it holds; none when no name
/// is taken, or when the one taken forwards to another module.
pub(crate) fn export_where(module: usize, wanted: impl Fn(&[u8]) -> bool) -> Option<usize> {
    let image = Image::of(module)?;
    let (table, length) = image.export_table()?;
    let count = image.u32_at(table.checked_add(24)?)?;
    let functions = image.u32_at(table.checked_add(28)?)?;
    let names = image.u32_at(table.checked_add(32)?)?;
    let ordinals = image.u32_at(table.checked_add(36)?)?;
    let index = (0..count).find(|&index| {
        index
            .checked_mul(4)
            .and_then(|at| image.u32_at(names.checked_add(at)?))
            .and_then(|name| image.name_at(name))
            .is_some_and(|(name, used)| wanted(&name[..used]))
    })?;
    let ordinal = usize::from(image.u16_at(ordinals.checked_add(index.checked_mul(2)?)?)?);
    let function = image.u32_at(functions.checked_add(ordinal.checked_mul(4)?)?)?;
    let forwarded = (table..table.checked_add(length)?).contains(&function);
    (function != 0 && !forwarded).then(|| image.base + function)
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
        export_where, file_name, image_span, load_from, load_system32, loaded, procedure,
        procedure_ordinal,
    };

    /// A name in a module's export table gives the address the loader
    /// gives for it; a forwarded name, which the loader follows into
    /// another module, and a name not held give none.
    #[test]
    fn reads_export_tables() {
        let kernel = loaded("kernel32.dll").unwrap();
        let read = export_where(kernel, |name| name == b"GetTickCount").unwrap();
        assert_eq!(Some(read), procedure(kernel, "GetTickCount"));
        assert!(export_where(kernel, |name| name == b"NoSuchFunctionAnywhere").is_none());
        let forwarded = export_where(kernel, |name| name == b"HeapAlloc");
        assert!(forwarded.is_none(), "{forwarded:?}");
        let ntdll = loaded("ntdll.dll").unwrap();
        let read = export_where(ntdll, |name| name == b"NtClose").unwrap();
        assert_eq!(Some(read), procedure(ntdll, "NtClose"));
    }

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
