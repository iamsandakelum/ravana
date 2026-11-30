//! The game's own libraries beside its executable: video playback, ray
//! tracing structures, HTTP and the upscaler loader. The launcher prepares
//! each next to the prepared executable so that Windows maps and relocates
//! it but runs none of its code. Here each is bound like the game, the
//! libraries it needs first, then started in that order, and told of every
//! thread.

use std::collections::HashMap;
use std::ffi::c_void;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::OnceLock;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GetModuleFileNameW, LOAD_LIBRARY_FLAGS, LoadLibraryExW,
};
use windows::core::HSTRING;

use crate::bind;
use crate::image::LoadedImage;

/// `DLL_PROCESS_ATTACH`.
const PROCESS_ATTACH: u32 = 1;

/// A library's entry point or TLS callback.
type Entry = unsafe extern "system" fn(*mut c_void, u32, *mut c_void) -> i32;

/// The game's loaded libraries by lowercase file name, for binding.
pub(crate) type Modules = HashMap<String, HMODULE>;

/// A started library of the game's.
#[derive(Debug)]
struct Library {
    /// Its lowercase file name.
    name: String,
    /// Where it is mapped.
    base: usize,
    /// The addresses it spans.
    span: Range<usize>,
    /// Its entry point, if it has one.
    entry: Option<usize>,
    /// Its TLS callbacks.
    callbacks: Vec<usize>,
}

/// The libraries, in the order they were started.
static LIBRARIES: OnceLock<Vec<Library>> = OnceLock::new();

/// The folder of the prepared executable, where the prepared libraries are.
fn folder() -> Option<PathBuf> {
    let mut buffer = [0_u16; 1024];
    let length = unsafe { GetModuleFileNameW(None, &mut buffer) } as usize;
    let path = PathBuf::from(String::from_utf16_lossy(buffer.get(..length)?));
    path.parent().map(PathBuf::from)
}

/// The libraries being loaded, in the order to start them.
#[derive(Debug, Default)]
struct Loading {
    /// Loaded so far, by name.
    modules: Modules,
    /// Loaded so far, in start order.
    order: Vec<Library>,
}

impl Loading {
    /// Loads `name` and the game's libraries it imports, unless it is
    /// loaded already or is not one of the game's.
    ///
    /// # Errors
    ///
    /// Returns a message when a prepared library cannot be loaded or bound.
    fn load(&mut self, folder: &std::path::Path, name: &str) -> Result<(), String> {
        let path = folder.join(name);
        if self.modules.contains_key(name) || !path.is_file() {
            return Ok(());
        }
        let module = unsafe {
            LoadLibraryExW(
                &HSTRING::from(path.as_os_str()),
                None,
                LOAD_LIBRARY_FLAGS(0),
            )
        }
        .map_err(|error| format!("loading {name}: {error}"))?;
        self.modules.insert(name.to_owned(), module);
        let image = LoadedImage::new(module.0.cast::<u8>().cast_const());
        let boot = image.boot_record()?;
        for needed in bind::imported_libraries(image, boot.imports) {
            self.load(folder, &needed)?;
        }
        let report = bind::bind_imports(image, boot.imports, &self.modules)?;
        tracing::debug!(
            library = name,
            base = format_args!("{:#x}", image.base_address()),
            ravana = report.ravana,
            libraries = report.libraries,
            host = report.host,
            stubbed = report.stubbed,
            "the game's library is mapped and bound"
        );
        self.order.push(Library {
            name: name.to_owned(),
            base: image.base_address(),
            span: image.span(),
            entry: (boot.entry != 0).then(|| image.address(boot.entry)),
            callbacks: image.tls_callbacks(&boot)?,
        });
        Ok(())
    }
}

/// Loads and binds the game's libraries that the executable `image` imports
/// at `imports`, and the ones they import; returns them by name.
///
/// # Errors
///
/// Returns a message when a prepared library cannot be loaded or bound.
pub(crate) fn load(image: LoadedImage, imports: u32) -> Result<Modules, String> {
    let Some(folder) = folder() else {
        return Ok(Modules::new());
    };
    let mut loading = Loading::default();
    for name in bind::imported_libraries(image, imports) {
        loading.load(&folder, &name)?;
    }
    let modules = loading.modules.clone();
    let _ = LIBRARIES.set(loading.order);
    Ok(modules)
}

/// Calls `address` as an entry point or TLS callback of the library at
/// `base` with `reason`; whether it reported success.
///
/// # Safety
///
/// `address` is an entry point or TLS callback of that bound library.
fn call(address: usize, base: usize, reason: u32) -> bool {
    let entry: Entry = unsafe { std::mem::transmute::<usize, Entry>(address) };
    let module: *mut c_void = std::ptr::with_exposed_provenance_mut(base);
    let result = unsafe { entry(module, reason, std::ptr::null_mut()) };
    result != 0
}

/// Starts the libraries, the ones others need first: their TLS callbacks,
/// then their entry points.
pub(crate) fn start() {
    for library in LIBRARIES.get().into_iter().flatten() {
        for &callback in &library.callbacks {
            call(callback, library.base, PROCESS_ATTACH);
        }
        if let Some(entry) = library.entry
            && !call(entry, library.base, PROCESS_ATTACH)
        {
            tracing::warn!(
                library = library.name.as_str(),
                "the game's library refused to start"
            );
        }
    }
    let names: Vec<&str> = LIBRARIES
        .get()
        .into_iter()
        .flatten()
        .map(|library| library.name.as_str())
        .collect();
    tracing::info!(libraries = ?names, "the game's libraries started");
}

/// The addresses the started libraries span.
pub(crate) fn spans() -> impl Iterator<Item = Range<usize>> {
    LIBRARIES
        .get()
        .into_iter()
        .flatten()
        .map(|library| library.span.clone())
}

/// Tells every started library of a thread starting or ending.
pub(crate) fn thread_notice(reason: u32) {
    for library in LIBRARIES.get().into_iter().flatten() {
        for &callback in &library.callbacks {
            call(callback, library.base, reason);
        }
        if let Some(entry) = library.entry {
            call(entry, library.base, reason);
        }
    }
}
