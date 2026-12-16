//! Which function a game import binds to. Ravana's own table comes first:
//! sixteen modules in a fixed order, and a seventeenth for the console's
//! structure builder where ray tracing does not run in software, each
//! serving some DLL names and listing its exports by name (an export
//! imported by ordinal is listed as `#n`). What the table does not have may come from Windows itself,
//! but only for DLLs on the pass-through list; anything else is missing,
//! and the loader binds a stub that traps when called.

use std::sync::OnceLock;

use ravana_core::graphics::RayTracing;

use crate::host;

/// Where an import was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provenance {
    /// Ravana's own function.
    Ravana,
    /// Windows' function, from System32.
    Host,
    /// Nowhere.
    Missing,
}

/// One module of the table.
#[derive(Debug)]
pub struct Module {
    /// Its name, for logs.
    pub name: &'static str,
    /// The DLL names it serves, lowercase; a trailing `*` matches any rest.
    pub dlls: &'static [&'static str],
    /// Its exports: (name or `#n`, address).
    pub exports: Vec<(&'static str, usize)>,
}

impl Module {
    /// Whether the module serves `dll` (any case).
    pub fn serves(&self, dll: &str) -> bool {
        let dll = dll.to_ascii_lowercase();
        self.dlls.iter().any(|pattern| matches(pattern, &dll))
    }

    /// The address of export `symbol`, exactly as named.
    pub fn export(&self, symbol: &str) -> Option<usize> {
        self.exports
            .iter()
            .find(|&&(name, _)| name == symbol)
            .map(|&(_, address)| address)
    }

    /// The module's pseudo handle: the address of its entry in the table,
    /// never a real image.
    pub fn handle(&self) -> usize {
        std::ptr::from_ref(self).addr()
    }
}

/// Whether `dll` (lowercase) matches `pattern`: exactly, or by prefix for
/// a pattern ending in `*`.
fn matches(pattern: &str, dll: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => dll.starts_with(prefix),
        None => dll == pattern,
    }
}

/// The DLLs whose own functions a game import may bind to.
pub const PASS_THROUGH: [&str; 28] = [
    "api-ms-win-core-*",
    "api-ms-win-eventing-*",
    "api-ms-win-security-*",
    "api-ms-win-crt-*",
    "kernel32.dll",
    "kernelbase.dll",
    "ntdll.dll",
    "ucrtbase.dll",
    "vcruntime140*",
    "msvcp140*",
    "ws2_32.dll",
    "bcrypt.dll",
    "crypt32.dll",
    "ncrypt.dll",
    "winhttp.dll",
    "sspicli.dll",
    "cabinet.dll",
    "avrt.dll",
    "ext-ms-win-rtcore-ntuser-*",
    "api-ms-win-shcore-*",
    "msvcp_win.dll",
    "ole32.dll",
    "advapi32.dll",
    "iphlpapi.dll",
    "dbghelp.dll",
    "xaudio2_9.dll",
    "mfplat.dll",
    "mfreadwrite.dll",
];

/// Whether `dll` (any case) is on the pass-through list.
pub fn passes_through(dll: &str) -> bool {
    let dll = dll.to_ascii_lowercase();
    PASS_THROUGH.iter().any(|pattern| matches(pattern, &dll))
}

/// The name an import by ordinal `ordinal` is listed under.
pub fn ordinal_name(ordinal: u16) -> String {
    format!("#{ordinal}")
}

/// How the modules' export lists are made, in table order: each area of
/// the platform gives its own.
pub type Exports = fn() -> Vec<(&'static str, usize)>;

/// The table's modules: name, DLL names and where their exports come
/// from, in lookup order.
fn definitions() -> [(&'static str, &'static [&'static str], Exports); 16] {
    [
        (
            "kernel",
            &[
                "kernel32.dll",
                "kernelbase.dll",
                "api-ms-win-core-libraryloader-*",
                "api-ms-win-core-processthreads-*",
                "api-ms-win-core-processtopology-*",
                "api-ms-win-core-debug-*",
                "api-ms-win-core-errorhandling-*",
                "api-ms-win-core-synch-*",
                "api-ms-win-crt-runtime-*",
            ],
            crate::kernel::exports,
        ),
        (
            "xgameruntime",
            &["xgameruntime.dll"],
            crate::runtime::exports,
        ),
        ("gameinput", &["gameinput.dll"], none),
        ("d3d12x", &["d3d12_xs.dll"], crate::d3d12x::exports),
        ("audio", &["acphal.dll"], crate::audio::acphal),
        ("dsp", &["chad.dll"], crate::audio::chad),
        ("xg", &["xg_xs.dll"], crate::xg::exports),
        ("apu", &["xapu.dll"], crate::audio::xapu),
        ("media", &["mfplat.dll"], crate::media::exports),
        ("dstorage", &["xcrdapi.dll"], crate::dstorage::exports),
        (
            "files",
            &[
                "kernel32.dll",
                "kernelbase.dll",
                "api-ms-win-core-file-*",
                "api-ms-win-core-processenvironment-*",
                "ucrtbase.dll",
                "api-ms-win-crt-stdio-*",
                "api-ms-win-crt-filesystem-*",
                "api-ms-win-crt-time-*",
                "msvcp140.dll",
            ],
            crate::files::exports,
        ),
        (
            "lifecycle",
            &[
                "api-ms-win-core-psm-appnotify-*",
                "ext-ms-win-rtcore-ntuser-window-*",
            ],
            crate::lifecycle::exports,
        ),
        ("net", &["ws2_32.dll", "winhttp.dll"], crate::net::exports),
        ("rpcrt4", &["rpcrt4.dll"], crate::rpc::exports),
        (
            "xmem",
            &[
                "xmem.dll",
                "kernel32.dll",
                "kernelbase.dll",
                "api-ms-win-core-memory-*",
            ],
            crate::xmem::exports,
        ),
        (
            "xsystem",
            &["advapi32.dll", "api-ms-win-core-registry-*"],
            crate::registry::exports,
        ),
    ]
}

/// An area with no exports yet.
fn none() -> Vec<(&'static str, usize)> {
    Vec::new()
}

/// The DLL names of the console's structure builder.
const BUILDER: &[&str] = &["xboxbvhbuilder.dll"];

/// The module serving the console's structure builder in place of its
/// library where ray tracing runs as `rays` says, spec 15 3.1.3: off, or on
/// the card's own cores; in software the game's library maps.
fn builder(rays: RayTracing) -> Option<(&'static str, &'static [&'static str], Exports)> {
    match rays {
        RayTracing::Off | RayTracing::Hardware => Some(("bvh", BUILDER, crate::bvh::exports)),
        RayTracing::Software => None,
    }
}

/// The table's modules where ray tracing runs as `rays` says, in lookup
/// order.
fn modules(rays: RayTracing) -> Vec<Module> {
    definitions()
        .into_iter()
        .chain(builder(rays))
        .map(|(name, dlls, exports)| Module {
            name,
            dlls,
            exports: exports(),
        })
        .collect()
}

/// The table, made at first use and never changed.
static TABLE: OnceLock<Vec<Module>> = OnceLock::new();

/// The modules, in lookup order, for the ray tracing that runs, read
/// before the table is made.
pub fn table() -> &'static [Module] {
    TABLE.get_or_init(|| modules(ravana_graphics::effective::effective().ray_tracing.runs))
}

/// Ravana's function for `symbol` (a name, or `#n`) of `dll`: the first
/// module in order that serves the DLL and has exactly that export.
pub fn ravana(dll: &str, symbol: &str) -> Option<usize> {
    table()
        .iter()
        .filter(|module| module.serves(dll))
        .find_map(|module| module.export(symbol))
}

/// The module serving `dll`, for pseudo handles.
pub fn module_serving(dll: &str) -> Option<&'static Module> {
    table().iter().find(|module| module.serves(dll))
}

/// The module whose pseudo handle is `handle`.
pub fn pseudo(handle: usize) -> Option<&'static Module> {
    table().iter().find(|module| module.handle() == handle)
}

/// Which list of DLLs may pass through to Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PassThrough {
    /// The 28 patterns.
    Default,
    /// None at all, for the census.
    Strict,
}

/// Resolves `symbol` (a name, or `#n` for an ordinal) of `dll`: Ravana's
/// function, else Windows' own for a DLL the list lets through, else
/// missing.
pub fn resolve(dll: &str, symbol: &str, list: PassThrough) -> (Provenance, Option<usize>) {
    if let Some(address) = ravana(dll, symbol) {
        return (Provenance::Ravana, Some(address));
    }
    if list == PassThrough::Default && passes_through(dll) {
        let found = match symbol.strip_prefix('#').map(str::parse::<u16>) {
            Some(Ok(ordinal)) => host::procedure_ordinal(dll, ordinal),
            _ => host::procedure(dll, symbol),
        };
        if let Some(address) = found {
            return (Provenance::Host, Some(address));
        }
    }
    (Provenance::Missing, None)
}

/// Where `symbol` of `dll` would come from, without binding it.
pub fn classify(dll: &str, symbol: &str, list: PassThrough) -> Provenance {
    resolve(dll, symbol, list).0
}

#[cfg(test)]
mod tests;
