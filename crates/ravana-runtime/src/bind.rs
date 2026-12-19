//! Binding a title image's imports, the regular ones and the delay-loaded
//! ones alike (delay imports are bound at once, so the title's delay-load
//! helper never runs). Each import is looked up in the input layer's
//! ordinals, Ravana's table, Windows for the DLLs that may pass through,
//! then the title libraries' exports; what none of them has gets a
//! stand-in. From main's `bind.rs`.

use std::ffi::CString;

use ravana_platform::imports::{self, PassThrough, Provenance};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::GetProcAddress;
use windows::core::PCSTR;

use crate::image::LoadedImage;
use crate::stubs::{self, Policy};

/// `PAGE_READWRITE`.
const READ_WRITE: u32 = 0x04;

/// Bytes of a regular import descriptor.
const DESCRIPTOR: u32 = 20;

/// Bytes of a delay-import descriptor.
const DELAY_DESCRIPTOR: u32 = 32;

/// The most descriptors read from one table.
const MOST_DESCRIPTORS: u32 = 4096;

/// The most entries read from one lookup table.
const MOST_ENTRIES: u32 = 65_536;

/// How an import names what it wants.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Symbol {
    /// By name.
    Name(String),
    /// By ordinal.
    Ordinal(u16),
}

impl Symbol {
    /// The symbol as Ravana's table lists it: the name, or `#n`.
    pub(crate) fn text(&self) -> String {
        match self {
            Self::Name(name) => name.clone(),
            Self::Ordinal(ordinal) => imports::ordinal_name(*ordinal),
        }
    }
}

/// What binding one image found, by where each import came from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct BindReport {
    /// Ravana's own functions.
    pub(crate) ravana: usize,
    /// Windows' functions.
    pub(crate) host: usize,
    /// The title libraries' exports.
    pub(crate) game: usize,
    /// Imports no module provides, bound to stand-ins.
    pub(crate) missing: usize,
}

/// A title library whose exports may answer imports: its lowercase file
/// name and where it is mapped.
pub(crate) type Library = (String, usize);

/// One import to bind.
#[derive(Debug, Clone)]
pub(crate) struct Import {
    /// The RVA of its address slot.
    pub(crate) slot: u32,
    /// The DLL it names, lowercase.
    pub(crate) dll: String,
    /// What it names.
    pub(crate) symbol: Symbol,
    /// Whether it is a delay import.
    pub(crate) delayed: bool,
}

/// The symbol the lookup entry `entry` names.
fn symbol_of(image: LoadedImage, entry: u64) -> Symbol {
    if entry & (1 << 63) != 0 {
        Symbol::Ordinal(u16::try_from(entry & 0xFFFF).unwrap_or(0))
    } else {
        let hint = u32::try_from(entry & 0x7FFF_FFFF).unwrap_or(0);
        Symbol::Name(image.c_string(hint.saturating_add(2)))
    }
}

/// Appends the imports of `dll` whose lookup entries start at `lookup`
/// and whose slots start at `slots`.
fn table(
    image: LoadedImage,
    dll: &str,
    (lookup, slots): (u32, u32),
    delayed: bool,
    out: &mut Vec<Import>,
) {
    for index in 0..MOST_ENTRIES {
        let entry = image.u64_at(lookup.saturating_add(index * 8));
        if entry == 0 {
            break;
        }
        out.push(Import {
            slot: slots.saturating_add(index * 8),
            dll: dll.to_owned(),
            symbol: symbol_of(image, entry),
            delayed,
        });
    }
}

/// Every import of `image`: the regular descriptors at `directory` first,
/// then the delay-import descriptors.
pub(crate) fn imports_of(image: LoadedImage, directory: u32) -> Vec<Import> {
    let mut out = Vec::new();
    if directory != 0 {
        for descriptor in (0..MOST_DESCRIPTORS).map(|index| directory + index * DESCRIPTOR) {
            let name = image.u32_at(descriptor + 12);
            if name == 0 {
                break;
            }
            let dll = image.c_string(name).to_ascii_lowercase();
            let slots = image.u32_at(descriptor + 16);
            let lookup = match image.u32_at(descriptor) {
                0 => slots,
                lookup => lookup,
            };
            table(image, &dll, (lookup, slots), false, &mut out);
        }
    }
    let delayed = image.delay_imports();
    if delayed != 0 {
        for descriptor in (0..MOST_DESCRIPTORS).map(|index| delayed + index * DELAY_DESCRIPTOR) {
            let name = image.u32_at(descriptor + 4);
            if name == 0 {
                break;
            }
            let dll = image.c_string(name).to_ascii_lowercase();
            let slots = image.u32_at(descriptor + 12);
            let lookup = image.u32_at(descriptor + 16);
            table(image, &dll, (lookup, slots), true, &mut out);
        }
    }
    out
}

/// The lowercase names of the DLLs `image` imports from, the regular
/// imports' first, each once; with `delayed`, the delay imports' too.
pub(crate) fn imported_libraries(image: LoadedImage, directory: u32, delayed: bool) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for import in imports_of(image, directory) {
        if (delayed || !import.delayed) && !names.contains(&import.dll) {
            names.push(import.dll);
        }
    }
    names
}

/// The export `symbol` of the module mapped at `base`.
fn export(base: usize, symbol: &Symbol) -> Option<usize> {
    let module = HMODULE(std::ptr::with_exposed_provenance_mut(base));
    let found = match symbol {
        Symbol::Name(name) => {
            let name = CString::new(name.as_str()).ok()?;
            unsafe { GetProcAddress(module, PCSTR(name.as_ptr().cast())) }
        }
        Symbol::Ordinal(ordinal) => {
            let ordinal = std::ptr::without_provenance::<u8>(usize::from(*ordinal));
            unsafe { GetProcAddress(module, PCSTR(ordinal)) }
        }
    };
    found.map(|function| function as usize)
}

/// Where an import was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// Ravana's function.
    Ravana,
    /// Windows' function.
    Host,
    /// A title library's export.
    Game,
}

/// What `symbol` of `dll` binds to: the input layer's ordinal, Ravana's
/// table, Windows for a DLL that may pass through, then the first of
/// `libraries` of that name that exports it, or Ravana's function in its
/// place where the upscalers or the intro's skip take it; `None` for
/// nothing.
fn resolve(dll: &str, symbol: &Symbol, libraries: &[Library]) -> Option<(Source, usize)> {
    if let Symbol::Ordinal(ordinal) = symbol
        && let Some(address) = ravana_input::find_ordinal(dll, *ordinal)
    {
        return Some((Source::Ravana, address));
    }
    match imports::resolve(dll, &symbol.text(), PassThrough::Default) {
        (Provenance::Ravana, Some(address)) => return Some((Source::Ravana, address)),
        (Provenance::Host, Some(address)) => return Some((Source::Host, address)),
        _ => {}
    }
    let (base, found) = libraries
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case(dll))
        .find_map(|&(_, base)| export(base, symbol).map(|found| (base, found)))?;
    if let Symbol::Name(name) = symbol {
        let other = |other: &str| export(base, &Symbol::Name(other.to_owned()));
        let ours = ravana_graphics::upscale::interposed(dll, name, found)
            .or_else(|| crate::intro::interposed(dll, name, found, &other));
        if let Some(ours) = ours {
            return Some((Source::Ravana, ours));
        }
    }
    Some((Source::Game, found))
}

/// Writes `value` into the address slot at `address`, its page opened
/// for the store and closed again.
///
/// # Errors
///
/// A message naming the slot's RVA when its protection cannot be changed.
fn write_slot(address: usize, value: usize, rva: u32) -> Result<(), String> {
    let previous = unsafe { ravana_sys::vm::protect(address, 8, READ_WRITE) }
        .map_err(|error| format!("the import slot at {rva:#x} cannot be written: {error}"))?;
    let slot = std::ptr::with_exposed_provenance_mut::<usize>(address);
    unsafe { slot.write_volatile(value) };
    let _ = unsafe { ravana_sys::vm::protect(address, 8, previous) };
    Ok(())
}

/// Binds every import of `image` (the regular descriptors at `directory`
/// and the delay-import ones), the title `libraries` answering for their
/// own names in order; what nothing provides gets a stand-in with
/// `policy`. Under the compatibility layer the Windows functions it
/// leaves unimplemented are named in the log.
///
/// # Errors
///
/// A message when a slot cannot be written or the stand-ins cannot be
/// made.
pub(crate) fn bind(
    image: LoadedImage,
    directory: u32,
    libraries: &[Library],
    policy: Policy,
) -> Result<BindReport, String> {
    let mut report = BindReport::default();
    let mut found = Vec::new();
    let mut missing = Vec::new();
    let mut unimplemented = Vec::new();
    let layered = ravana_sys::layer::layered();
    for import in imports_of(image, directory) {
        let Some((source, address)) = resolve(&import.dll, &import.symbol, libraries) else {
            tracing::warn!(target: "imports", dll = import.dll.as_str(), symbol = %import.symbol.text(), "no module provides this import");
            missing.push(import);
            continue;
        };
        match source {
            Source::Ravana => report.ravana += 1,
            Source::Host => report.host += 1,
            Source::Game => report.game += 1,
        }
        if layered
            && source == Source::Host
            && let Symbol::Name(name) = &import.symbol
            && ravana_sys::library::unimplemented(address, name.as_bytes())
        {
            unimplemented.push(format!("{}!{name}", import.dll));
        }
        found.push((import.slot, address));
    }
    if !unimplemented.is_empty() {
        tracing::warn!(target: "imports", functions = ?unimplemented, "the game imports functions the compatibility layer leaves unimplemented; a call of one ends the game");
    }
    let names: Vec<String> = missing
        .iter()
        .map(|import| format!("{}!{}", import.dll, import.symbol.text()))
        .collect();
    let stand_ins = stubs::make(&names, policy)?;
    report.missing = missing.len();
    found.extend(missing.iter().map(|import| import.slot).zip(stand_ins));
    for (slot, address) in found {
        write_slot(image.address(slot), address, slot)?;
    }
    Ok(report)
}
