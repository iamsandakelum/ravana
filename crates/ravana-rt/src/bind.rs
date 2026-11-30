//! Binding of the game's original imports: Ravana's own implementations
//! first, then the game's own libraries, then host functions where the PC
//! has them, stubs everywhere else for now.

use std::collections::HashMap;
use std::ffi::{CString, c_void};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::System::Memory::{PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualProtect};
use windows::core::{HSTRING, PCSTR};

use crate::image::LoadedImage;
use crate::library::Modules;
use crate::stubs;

/// Console libraries the PC does not have.
const CONSOLE_ONLY: &[&str] = &[
    "acphal.dll",
    "chad.dll",
    "d3d12_xs.dll",
    "gameinput.dll",
    "xapu.dll",
    "xcrdapi.dll",
    "xg_xs.dll",
    "xmem.dll",
];

/// How an import is named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Symbol {
    /// By name.
    Name(String),
    /// By ordinal.
    Ordinal(u16),
}

/// What binding did.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct BindReport {
    /// Imports bound to Ravana's own implementation.
    pub(crate) ravana: usize,
    /// Imports bound to one of the game's own libraries.
    pub(crate) libraries: usize,
    /// Imports bound to a host function.
    pub(crate) host: usize,
    /// Imports bound to a stub.
    pub(crate) stubbed: usize,
}

/// Binds every import of the descriptors at `directory`, the game's own
/// `libraries` answering for their names.
///
/// # Errors
///
/// Returns a message when an import slot cannot be written or a stub cannot
/// be made.
pub(crate) fn bind_imports(
    image: LoadedImage,
    directory: u32,
    libraries: &Modules,
) -> Result<BindReport, String> {
    let mut report = BindReport::default();
    let mut hosts: HashMap<String, Option<HMODULE>> = HashMap::new();
    for descriptor in (0_u32..).map(|index| directory + index * 20) {
        let name_rva = image.u32_at(descriptor + 12);
        if name_rva == 0 {
            break;
        }
        let dll = image.c_string(name_rva).to_ascii_lowercase();
        let iat = image.u32_at(descriptor + 16);
        let table = match image.u32_at(descriptor) {
            0 => iat,
            lookup => lookup,
        };
        let game = libraries.get(&dll).copied();
        let library = *hosts.entry(dll.clone()).or_insert_with(|| {
            if game.is_some() {
                None
            } else {
                host_library(&dll)
            }
        });
        for index in 0_u32.. {
            let entry = image.u64_at(table + index * 8);
            if entry == 0 {
                break;
            }
            let symbol = symbol_of(image, entry);
            let address = if let Some(address) = ravana_function(&dll, &symbol) {
                report.ravana += 1;
                address
            } else if let Some(address) = game.and_then(|module| host_function(module, &symbol)) {
                report.libraries += 1;
                address
            } else if let Some(address) = library.and_then(|module| host_function(module, &symbol))
            {
                report.host += 1;
                address
            } else {
                report.stubbed += 1;
                stubs::make(&dll, &symbol)?
            };
            write_slot(image.address(iat + index * 8), address)?;
        }
    }
    Ok(report)
}

/// The lowercase names of the libraries the descriptors at `directory`
/// import from.
pub(crate) fn imported_libraries(image: LoadedImage, directory: u32) -> Vec<String> {
    (0_u32..4096)
        .map(|index| image.u32_at(directory + index * 20 + 12))
        .take_while(|&name| name != 0)
        .map(|name| image.c_string(name).to_ascii_lowercase())
        .collect()
}

/// The symbol an import lookup entry names.
fn symbol_of(image: LoadedImage, entry: u64) -> Symbol {
    if entry & (1 << 63) != 0 {
        Symbol::Ordinal(u16::try_from(entry & 0xFFFF).unwrap_or(0))
    } else {
        Symbol::Name(image.c_string(u32::try_from(entry & 0x7FFF_FFFF).unwrap_or(0) + 2))
    }
}

/// Ravana's own implementation of `symbol` from `dll`, if it has one.
fn ravana_function(dll: &str, symbol: &Symbol) -> Option<usize> {
    match symbol {
        Symbol::Name(name) => ravana_hle::find(dll, name)
            .or_else(|| ravana_gpu::find(dll, name))
            .or_else(|| ravana_audio::find(dll, name)),
        Symbol::Ordinal(ordinal) => ravana_hle::find_ordinal(dll, *ordinal)
            .or_else(|| ravana_input::find_ordinal(dll, *ordinal)),
    }
}

/// The host's own copy of `dll` from System32, or `None` for console-only
/// libraries and libraries the host does not have.
fn host_library(dll: &str) -> Option<HMODULE> {
    if CONSOLE_ONLY.contains(&dll) {
        return None;
    }
    unsafe { LoadLibraryExW(&HSTRING::from(dll), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.ok()
}

/// The address of `symbol` in the host library `module`.
fn host_function(module: HMODULE, symbol: &Symbol) -> Option<usize> {
    let found = match symbol {
        Symbol::Name(name) => {
            let name = CString::new(name.as_str()).ok()?;
            unsafe { GetProcAddress(module, PCSTR(name.as_ptr().cast())) }
        }
        Symbol::Ordinal(ordinal) => {
            let pointer = usize::from(*ordinal) as *const u8;
            unsafe { GetProcAddress(module, PCSTR(pointer)) }
        }
    };
    found.map(|function| function as usize)
}

/// Writes `value` into the import slot at `address`.
///
/// # Errors
///
/// Returns a message when the slot's protection cannot be changed.
///
/// # Safety
///
/// `address` is an import slot of the mapped game image.
fn write_slot(address: usize, value: usize) -> Result<(), String> {
    let slot = address as *mut c_void;
    let mut previous = PAGE_PROTECTION_FLAGS(0);
    unsafe { VirtualProtect(slot, 8, PAGE_READWRITE, &raw mut previous) }
        .map_err(|error| format!("unprotecting an import slot: {error}"))?;
    unsafe { slot.cast::<usize>().write_unaligned(value) };
    let mut ignored = PAGE_PROTECTION_FLAGS(0);
    unsafe { VirtualProtect(slot, 8, previous, &raw mut ignored) }
        .map_err(|error| format!("restoring an import slot: {error}"))
}
