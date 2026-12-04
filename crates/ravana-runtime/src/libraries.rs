//! The title's own libraries: DLLs of the game folder that neither
//! Ravana's table nor the pass-through list serves. Each is prepared like
//! the executable (mapped and relocated by Windows, none of its code run by
//! it) into the images folder beside the prepared executable, mapped, bound
//! like the title, the libraries it needs first, then attached in that
//! order. The ones the executable needs are mapped at start; the ones the
//! title loads itself later are mapped then, under Ravana's loader lock.
//! From main's `library.rs`.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock, PoisonError};

use ravana_platform::imports;
use ravana_platform::process::record::{self, LateLoad};
use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_FLAGS, LoadLibraryExW};
use windows::core::HSTRING;

use crate::bind::{self, Library};
use crate::image::LoadedImage;
use crate::lock::LoaderLock;
use crate::notices::{self, Attached};
use crate::stubs::Policy;

/// Where the title's libraries come from and go to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Places {
    /// The game folder, read only.
    pub(crate) game: PathBuf,
    /// The images folder, where prepared copies are mapped from.
    pub(crate) images: PathBuf,
    /// What a call of a missing import does.
    pub(crate) policy: Policy,
}

/// Ravana's loader lock.
static LOADER: LoaderLock = LoaderLock::new();

/// The mapped title libraries, in initialisation order.
static MAPPED: Mutex<Vec<Library>> = Mutex::new(Vec::new());

/// Where late loads look, once the hook is in place.
static PLACES: OnceLock<Places> = OnceLock::new();

/// The file in `folder` named `name` with ASCII case ignored: the exact
/// spelling first, else the first that matches; `folder/name` when the
/// folder cannot be listed and that is a file.
pub(crate) fn find(folder: &Path, name: &str) -> Option<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        let path = folder.join(name);
        return path.is_file().then_some(path);
    };
    let mut first = None;
    for entry in entries.flatten() {
        let file = entry.file_name();
        let Some(text) = file.to_str() else {
            continue;
        };
        if !text.eq_ignore_ascii_case(name) || !entry.path().is_file() {
            continue;
        }
        if text == name {
            return Some(entry.path());
        }
        first.get_or_insert(entry.path());
    }
    first
}

/// Whether the DLL `name` would be a title library: neither the
/// pass-through list nor Ravana's table serves it.
fn wanted(name: &str) -> bool {
    !imports::passes_through(name) && imports::module_serving(name).is_none()
}

/// The mapped title libraries, in initialisation order.
pub(crate) fn mapped() -> Vec<Library> {
    MAPPED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// The notice record of `image`, mapped as `name`.
///
/// # Errors
///
/// A message when its boot record or TLS callbacks cannot be read.
pub(crate) fn attachment(name: &str, image: LoadedImage) -> Result<Attached, String> {
    let boot = image.boot_record()?;
    Ok(Attached {
        name: name.to_owned(),
        base: image.base_address(),
        span: image.span(),
        dll: image.is_dll(),
        entry: (boot.entry != 0).then(|| image.address(boot.entry)),
        callbacks: image.tls_callbacks(&boot)?,
        static_tls: image.has_static_tls(),
        quiet: false,
    })
}

/// The original of the library `name` in the game folder, its prepared
/// copy made in the images folder when it is not there yet; `None` when
/// the game folder has no such file.
///
/// # Errors
///
/// A message when the original cannot be read or prepared, or the copy
/// written.
fn prepare(places: &Places, name: &str) -> Result<Option<PathBuf>, String> {
    let Some(original) = find(&places.game, name) else {
        return Ok(None);
    };
    if find(&places.images, name).is_some() {
        return Ok(Some(original));
    }
    let bytes = std::fs::read(&original)
        .map_err(|error| format!("{} cannot be read: {error}", original.display()))?;
    let (copy, _) = ravana_loader::prepare_library(&bytes)
        .map_err(|error| format!("{name} cannot be prepared: {error}"))?;
    let target = places.images.join(name);
    let staged = places
        .images
        .join(format!("{name}.{}.partial", std::process::id()));
    std::fs::write(&staged, copy)
        .map_err(|error| format!("{} cannot be written: {error}", staged.display()))?;
    std::fs::rename(&staged, &target).map_err(|error| {
        let _ = std::fs::remove_file(&staged);
        format!("{} cannot be put in place: {error}", target.display())
    })?;
    Ok(Some(original))
}

/// Maps the prepared copy of `name` and records the original's path for
/// its base.
///
/// # Errors
///
/// A message when there is no copy or Windows refuses to map it.
fn map(places: &Places, name: &str, original: &Path) -> Result<LoadedImage, String> {
    let path = find(&places.images, name).ok_or_else(|| format!("{name} is not prepared"))?;
    let module = unsafe {
        LoadLibraryExW(
            &HSTRING::from(path.as_os_str()),
            None,
            LOAD_LIBRARY_FLAGS(0),
        )
    }
    .map_err(|error| format!("{name} cannot be mapped: {error}"))?;
    let base = module.0.addr();
    record::set_image(base, original);
    Ok(LoadedImage::new(base))
}

/// Unmaps the title image at `base` and forgets its path.
fn unmap(base: usize) {
    record::remove_image(base);
    let module = HMODULE(std::ptr::with_exposed_provenance_mut(base));
    let _ = unsafe { FreeLibrary(module) };
}

/// Maps the title libraries `image` imports, regular and delay imports,
/// that are neither in `known` nor in `out` yet, each after the ones it
/// needs, appending them to `out`.
///
/// # Errors
///
/// A message when one cannot be prepared or mapped.
fn map_needed(
    places: &Places,
    image: LoadedImage,
    known: &[Library],
    out: &mut Vec<(Library, LoadedImage)>,
) -> Result<(), String> {
    let boot = image.boot_record()?;
    for name in bind::imported_libraries(image, boot.imports, true) {
        let seen = known
            .iter()
            .chain(out.iter().map(|(library, _)| library))
            .any(|(seen, _)| seen.eq_ignore_ascii_case(&name));
        if seen || !wanted(&name) {
            continue;
        }
        let Some(original) = prepare(places, &name)? else {
            continue;
        };
        let library = map(places, &name, &original)?;
        map_needed(places, library, known, out)?;
        out.push(((name, library.base_address()), library));
    }
    Ok(())
}

/// Binds `new`, the title libraries just mapped, against `known` and each
/// other, logging each one's report with `what`.
///
/// # Errors
///
/// A message when one cannot be bound.
fn bind_all(
    new: &[(Library, LoadedImage)],
    known: &[Library],
    policy: Policy,
    what: &str,
) -> Result<(), String> {
    let mut chain = known.to_vec();
    chain.extend(new.iter().map(|(library, _)| library.clone()));
    for ((name, base), image) in new {
        let boot = image.boot_record()?;
        let report = bind::bind(*image, boot.imports, &chain, policy)?;
        tracing::info!(target: "imports", library = name.as_str(), base = format_args!("{base:#x}"), ravana = report.ravana, pc = report.host, game = report.game, missing = report.missing, "{what}");
    }
    Ok(())
}

/// Maps and binds the title libraries the executable `image` needs, the
/// ones each needs first; their notice records, in initialisation order.
///
/// # Errors
///
/// A message when one cannot be prepared, mapped or bound.
pub(crate) fn load(places: &Places, image: LoadedImage) -> Result<Vec<Attached>, String> {
    let _held = LOADER.take();
    let mut new = Vec::new();
    map_needed(places, image, &[], &mut new)?;
    bind_all(
        &new,
        &[],
        places.policy,
        "a title library's imports are bound",
    )?;
    let records = new
        .iter()
        .map(|((name, _), library)| attachment(name, *library))
        .collect::<Result<Vec<_>, _>>()?;
    MAPPED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(new.into_iter().map(|(library, _)| library));
    Ok(records)
}

/// The DLLs the executable `image` imports (regular imports only) that
/// should have come from the game folder but are not mapped, each once.
pub(crate) fn missing(image: LoadedImage) -> Result<Vec<String>, String> {
    let boot = image.boot_record()?;
    let mapped = mapped();
    Ok(bind::imported_libraries(image, boot.imports, false)
        .into_iter()
        .filter(|name| wanted(name))
        .filter(|name| {
            !mapped
                .iter()
                .any(|(known, _)| known.eq_ignore_ascii_case(name))
        })
        .collect())
}

/// The title's late load of the DLL `file`: the base of a title library
/// already mapped under that name, else of the one mapped, bound and
/// attached now with the libraries it needs; not a title library when the
/// game folder has none of that name.
fn late_load(file: &str) -> LateLoad {
    let Some(places) = PLACES.get() else {
        return LateLoad::NotTitle;
    };
    load_late_from(places, file)
}

/// [`late_load`] with `places` given.
pub(crate) fn load_late_from(places: &Places, file: &str) -> LateLoad {
    let name = file.to_ascii_lowercase();
    let _held = LOADER.take();
    if let Some(&(_, base)) = mapped()
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(&name))
    {
        return LateLoad::Mapped(base);
    }
    if !wanted(&name) {
        return LateLoad::NotTitle;
    }
    let original = match prepare(places, &name) {
        Ok(Some(original)) => original,
        Ok(None) => return LateLoad::NotTitle,
        Err(why) => return LateLoad::Failed(why),
    };
    match map_late(places, &name, &original) {
        Ok(base) => LateLoad::Mapped(base),
        Err(why) => LateLoad::Failed(why),
    }
}

/// Maps, binds and attaches `name` and the libraries it needs; the base of
/// `name`. When one does not start, all of them are detached in reverse
/// and unmapped.
///
/// # Errors
///
/// A message when one cannot be mapped, bound or started.
fn map_late(places: &Places, name: &str, original: &Path) -> Result<usize, String> {
    let earlier = mapped();
    let library = map(places, name, original)?;
    let mut new = Vec::new();
    if let Err(why) = map_needed(places, library, &earlier, &mut new) {
        for ((_, base), _) in &new {
            unmap(*base);
        }
        unmap(library.base_address());
        return Err(why);
    }
    new.push(((name.to_owned(), library.base_address()), library));
    let bases: Vec<usize> = new.iter().map(|((_, base), _)| *base).collect();
    let undo = |started: &[Attached]| {
        let mut list = MAPPED.lock().unwrap_or_else(PoisonError::into_inner);
        list.retain(|(_, base)| !bases.contains(base));
        drop(list);
        for record in started.iter().rev() {
            notices::forget(record.base);
            notices::process_detach(record, 0);
        }
        for &base in &bases {
            unmap(base);
        }
    };
    if let Err(why) = bind_all(
        &new,
        &earlier,
        places.policy,
        "the title loaded a library of its own",
    ) {
        undo(&[]);
        return Err(why);
    }
    MAPPED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(new.iter().map(|(library, _)| library.clone()));
    let mut started = Vec::new();
    for ((library_name, _), image) in &new {
        let record = match attachment(library_name, *image) {
            Ok(record) => record,
            Err(why) => {
                undo(&started);
                return Err(why);
            }
        };
        let agreed = notices::process_attach(&record);
        started.push(record.clone());
        if !agreed {
            undo(&started);
            return Err(format!("{library_name} refused to start"));
        }
        notices::attached(record);
    }
    Ok(library.base_address())
}

/// Puts the late-load hook in place, looking in `places`.
pub(crate) fn hook_late_loads(places: Places) {
    let _ = PLACES.set(places);
    record::set_late_loader(late_load);
}
