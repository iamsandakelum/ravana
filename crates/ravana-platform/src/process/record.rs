//! What the process knows of the title: where its images are mapped and
//! the files they came from, its record (id, store id, storage folder and
//! quota), the arguments its `main` sees, and the late loader the runtime
//! installs for DLLs the game loads while it runs.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

/// The title's identity and storage.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Record {
    /// The title id, such as `0x7952987A`; 0 until known.
    pub title_id: u32,
    /// The store id; empty until known.
    pub store_id: String,
    /// The persistent local storage folder.
    pub storage: PathBuf,
    /// The storage quota in bytes.
    pub quota: u64,
}

impl Record {
    /// The folder of the title's saves, beside its storage.
    pub fn saves(&self) -> PathBuf {
        self.storage
            .parent()
            .map_or_else(|| PathBuf::from("saves"), |root| root.join("saves"))
    }
}

/// The folder holding each title's storage and saves: `saves_switch`,
/// the value of `RAVANA_SAVES`, when set and not empty (test runs keep
/// the player's saves apart this way), else Ravana's data folder `data`.
pub fn data_root(saves_switch: Option<OsString>, data: &Path) -> PathBuf {
    saves_switch
        .filter(|folder| !folder.is_empty())
        .map_or_else(|| data.to_path_buf(), PathBuf::from)
}

/// The title's storage folder under `root`:
/// `<root>\<TITLEID as 8 upper-case hex digits>\storage`. Its saves go to
/// the sibling `saves`.
pub fn storage_folder(root: &Path, title_id: u32) -> PathBuf {
    root.join(format!("{title_id:08X}")).join("storage")
}

/// What a late load of a DLL came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LateLoad {
    /// It is a title DLL, mapped at this base.
    Mapped(usize),
    /// It is not one of the title's DLLs.
    NotTitle,
    /// It is, but could not be loaded: why.
    Failed(String),
}

/// The late loader: a DLL's file name to what loading it came to.
pub type LateLoader = fn(&str) -> LateLoad;

/// The main image's base; 0 until known.
static MAIN_BASE: AtomicUsize = AtomicUsize::new(0);

/// Each title image's base and the original file it was mapped from.
static IMAGES: Mutex<Vec<(usize, PathBuf)>> = Mutex::new(Vec::new());

/// The title record.
static RECORD: Mutex<Option<Record>> = Mutex::new(None);

/// The arguments the title's `main` sees after its program name.
static ARGUMENTS: OnceLock<Vec<String>> = OnceLock::new();

/// The late loader, once installed.
static LATE: OnceLock<LateLoader> = OnceLock::new();

/// Notes the main image's base and the original file it came from.
pub fn note_main_image(base: usize, path: &Path) {
    MAIN_BASE.store(base, Ordering::Release);
    set_image(base, path);
    crate::diag::image_watch::start(base);
}

/// The main image's base; 0 until known.
pub fn main_image() -> usize {
    MAIN_BASE.load(Ordering::Acquire)
}

/// Notes a title image's base and original file, replacing what was noted
/// for that base.
pub fn set_image(base: usize, path: &Path) {
    let mut images = IMAGES.lock().unwrap_or_else(PoisonError::into_inner);
    images.retain(|&(known, _)| known != base);
    images.push((base, path.to_path_buf()));
}

/// Forgets the title image at `base`.
pub fn remove_image(base: usize) {
    IMAGES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|&(known, _)| known != base);
}

/// The original file of the title image at `base`.
pub fn image_path(base: usize) -> Option<PathBuf> {
    IMAGES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|&&(known, _)| known == base)
        .map(|(_, path)| path.clone())
}

/// The base of the title image whose original file name is `file` (ASCII
/// case aside).
pub fn image_of_file(file: &str) -> Option<usize> {
    IMAGES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .find(|(_, path)| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(file))
        })
        .map(|&(base, _)| base)
}

/// Whether `base` is a title image's.
pub fn is_image(base: usize) -> bool {
    image_path(base).is_some()
}

/// Stores the title record.
pub fn set_record(record: Record) {
    *RECORD.lock().unwrap_or_else(PoisonError::into_inner) = Some(record);
}

/// A copy of the title record; the default until stored.
pub fn record() -> Record {
    RECORD
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_default()
}

/// Sets the arguments the title's `main` sees after its program name; only
/// the first call counts.
pub fn set_arguments(arguments: Vec<String>) {
    let _ = ARGUMENTS.set(arguments);
}

/// The arguments the title's `main` sees after its program name.
pub fn arguments() -> &'static [String] {
    ARGUMENTS.get().map_or(&[], Vec::as_slice)
}

/// Installs the late loader, once.
pub fn set_late_loader(loader: LateLoader) {
    let _ = LATE.set(loader);
}

/// Loads `file` late through the installed loader; not a title DLL when
/// none is installed.
pub fn load_late(file: &str) -> LateLoad {
    LATE.get().map_or(LateLoad::NotTitle, |loader| loader(file))
}
