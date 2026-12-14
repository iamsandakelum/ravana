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

    /// The little-endian `u64` `offset` bytes into the image.
    fn u64_at(self, offset: usize) -> Option<u64> {
        self.bytes(offset).map(u64::from_le_bytes)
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

    /// The offset and length of the table data directory `index` names;
    /// none for a module without one or not PE32+.
    fn table(self, index: usize) -> Option<(usize, usize)> {
        let headers = self.u32_at(PE_OFFSET)?.checked_add(OPTIONAL_HEADER)?;
        if self.u16_at(headers)? != PE32_PLUS {
            return None;
        }
        let entry = headers
            .checked_add(EXPORT_ENTRY)?
            .checked_add(index.checked_mul(8)?)?;
        let table = self.u32_at(entry)?;
        let length = self.u32_at(entry.checked_add(4)?)?;
        (table != 0 && length != 0).then_some((table, length))
    }

    /// The export table's offset and length; none for a module without
    /// one or not PE32+.
    fn export_table(self) -> Option<(usize, usize)> {
        self.table(0)
    }

    /// Every function the module imports by name: its library's name, its
    /// own, and the address the loader bound it to.
    fn imports(self) -> Vec<(String, Vec<u8>, usize)> {
        let mut found = Vec::new();
        let Some((table, _)) = self.table(IMPORT_TABLE) else {
            return found;
        };
        for descriptor in (table..).step_by(IMPORT_DESCRIPTOR) {
            let Some(library) = self.u32_at(descriptor + 12).filter(|&name| name != 0) else {
                break;
            };
            let (Some(names), Some(bound)) =
                (self.u32_at(descriptor), self.u32_at(descriptor + 16))
            else {
                break;
            };
            let library = self
                .name_at(library)
                .map_or_else(String::new, |(name, used)| {
                    String::from_utf8_lossy(&name[..used]).into_owned()
                });
            for slot in (0..).map(|index: usize| index * 8) {
                let Some(entry) = self.u64_at(names + slot).filter(|&entry| entry != 0) else {
                    break;
                };
                let Some(address) = self.u64_at(bound + slot) else {
                    break;
                };
                if entry & BY_ORDINAL != 0 {
                    continue;
                }
                let Some((name, used)) = usize::try_from(entry & NAME_OFFSET)
                    .ok()
                    .and_then(|offset| self.name_at(offset + 2))
                else {
                    continue;
                };
                found.push((
                    library.clone(),
                    name[..used].to_vec(),
                    usize::try_from(address).unwrap_or(0),
                ));
            }
        }
        found
    }
}

/// The data directory of the import descriptors.
const IMPORT_TABLE: usize = 1;

/// The bytes of one import descriptor.
const IMPORT_DESCRIPTOR: usize = 20;

/// A PE32+ import entry's mark of an import by ordinal.
const BY_ORDINAL: u64 = 1 << 63;

/// The bits of a PE32+ import entry by name that hold its name's offset.
const NAME_OFFSET: u64 = 0x7FFF_FFFF;

/// `lea rdx, [rip + offset]`'s first bytes: a stub the compatibility layer
/// builds for a function it does not implement loads its own name so.
const LOAD_NAME: [u8; 3] = [0x48, 0x8D, 0x15];

/// The bytes a function's first instructions are read for.
const FIRST_CODE: usize = 24;

/// Whether `bytes`, read at an address, are the first of the NUL-ended
/// `name`.
fn names(bytes: &[u8], name: &[u8]) -> bool {
    bytes.len() > name.len() && bytes.starts_with(name) && bytes[name.len()] == 0
}

/// Whether the NUL-ended text at `address` of this process is `name`, read
/// through the kernel so a stray address cannot fault.
fn text_is(address: usize, name: &[u8]) -> bool {
    let mut read = vec![0_u8; name.len() + 1];
    crate::vm::read_own(address, &mut read) == read.len() && names(&read, name)
}

/// Whether the code `code`, read at `at`, is a stub that does not
/// implement the function `name`: one of the compatibility layer's that
/// loads the function's own name for its report, as its builder writes
/// one for each function a library lists but leaves unimplemented, or as
/// its loader writes one for a function a library lacks; and whether its
/// name is where the stub points, by `text_is`.
fn stub_shape(code: &[u8], at: usize, name: &[u8], text_is: impl Fn(usize, &[u8]) -> bool) -> bool {
    let loads_name = (0..code.len().saturating_sub(7)).any(|position| {
        code[position..].starts_with(&LOAD_NAME)
            && code
                .get(position + 3..position + 7)
                .and_then(|offset| offset.try_into().ok())
                .map(i32::from_le_bytes)
                .and_then(|offset| {
                    (at + position + 7).checked_add_signed(isize::try_from(offset).ok()?)
                })
                .is_some_and(|target| text_is(target, name))
    });
    let moved = |at: usize| {
        code.get(at..at + 8)
            .and_then(|bytes| bytes.try_into().ok())
            .map(u64::from_le_bytes)
            .and_then(|pointer| usize::try_from(pointer).ok())
            .is_some_and(|pointer| text_is(pointer, name))
    };
    let moves_name = code.len() >= 20
        && code[0] == 0x48
        && (0xB8..=0xBF).contains(&code[1])
        && code[10] == 0x48
        && (0xB8..=0xBF).contains(&code[11])
        && (moved(2) || moved(12));
    loads_name || moves_name
}

/// Whether the function at `function`, imported as `name`, is a stub of
/// the compatibility layer's that ends the process when called, where the
/// layer leaves it unimplemented or lacks it.
pub fn unimplemented(function: usize, name: &[u8]) -> bool {
    let mut code = [0_u8; FIRST_CODE];
    function != 0
        && crate::vm::read_own(function, &mut code) == code.len()
        && stub_shape(&code, function, name, text_is)
}

/// Whether the function `name` that the module holding this code imports
/// by name is bound to a stub of the compatibility layer's that ends the
/// process when called; none where the module imports no function of that
/// name.
pub(crate) fn own_import_unimplemented(name: &[u8]) -> Option<bool> {
    let (_, module) = crate::process::module_at(own_import_unimplemented as *const () as usize)?;
    Image::of(module)?
        .imports()
        .into_iter()
        .find(|(_, imported, _)| imported == name)
        .map(|(_, _, address)| unimplemented(address, name))
}

/// The functions the module at `module` imports that are bound to stubs
/// of the compatibility layer's that end the process when called, each as
/// `library!function`; none on Windows.
pub fn unimplemented_imports(module: usize) -> Vec<String> {
    let Some(image) = Image::of(module) else {
        return Vec::new();
    };
    image
        .imports()
        .into_iter()
        .filter(|(_, name, address)| unimplemented(*address, name))
        .map(|(library, name, _)| format!("{library}!{}", String::from_utf8_lossy(&name)))
        .collect()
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
        export_where, file_name, image_span, load_from, load_system32, loaded, names, procedure,
        procedure_ordinal, stub_shape, unimplemented_imports,
    };

    /// Both of the layer's stub shapes are told by the name they load, the
    /// spec stub's `lea` and the loader's moves, the name in either; code
    /// that loads another name, or none, is no stub.
    #[test]
    fn tells_stubs_by_their_name() {
        let named =
            |want: usize| move |address: usize, name: &[u8]| address == want && name == b"Gone";
        let mut spec = vec![0x48, 0x83, 0xEC, 0x28, 0x48, 0x8D, 0x15];
        spec.extend_from_slice(&0x100_i32.to_le_bytes());
        spec.extend_from_slice(&[0x48, 0x8D, 0x0D, 0, 0, 0, 0, 0xE8, 0, 0, 0, 0, 0xCC]);
        assert!(stub_shape(
            &spec,
            0x1000,
            b"Gone",
            named(0x1000 + 4 + 7 + 0x100)
        ));
        assert!(!stub_shape(&spec, 0x1000, b"Gone", named(0x5000)));
        let mut moves = vec![0x48, 0xBF];
        moves.extend_from_slice(&0x7000_u64.to_le_bytes());
        moves.extend_from_slice(&[0x48, 0xBE]);
        moves.extend_from_slice(&0x8000_u64.to_le_bytes());
        moves.extend_from_slice(&[0xFF, 0xE0, 0, 0]);
        assert!(stub_shape(&moves, 0x2000, b"Gone", named(0x8000)));
        assert!(stub_shape(&moves, 0x2000, b"Gone", named(0x7000)));
        assert!(!stub_shape(&moves, 0x2000, b"Gone", named(0x9000)));
        let plain = [
            0x48, 0x8D, 0x41, 0x01, 0xC3, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        assert!(!stub_shape(&plain, 0x3000, b"Gone", |_, _| true));
        assert!(names(b"Gone\0x", b"Gone"));
        assert!(!names(b"Gonex", b"Gone"));
        assert!(!names(b"Gon", b"Gone"));
    }

    /// No import of this test program is a stub on Windows; under the
    /// layer, run by the test lane, the CPU sets of the process, which the
    /// lane's layer lacks, are bound to its loader's stub and found.
    #[test]
    fn finds_unimplemented_imports() {
        let program = crate::process::module_at(tells_stubs_by_their_name as *const () as usize)
            .map(|(_, base)| base)
            .unwrap();
        let stubs = unimplemented_imports(program);
        if std::env::var_os("RAVANA_LANE").is_some() {
            assert!(
                stubs
                    .iter()
                    .any(|stub| stub.ends_with("!GetProcessDefaultCpuSets")),
                "{stubs:?}"
            );
        } else if !crate::layer::layered() {
            assert_eq!(stubs, Vec::<String>::new());
        }
    }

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
