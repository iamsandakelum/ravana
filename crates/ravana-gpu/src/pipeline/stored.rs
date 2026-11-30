//! PC pipelines the driver was slow to build, kept across runs in a
//! Direct3D 12 pipeline library, so that a later run loads them at once
//! even when the driver's own cache has let them go. Each is named by a
//! hash of everything the PC pipeline is made of: its programs' code,
//! Ravana's root signature and the fixed-function state.
//!
//! The library is kept as numbered files, and the newest is loaded at
//! start through a read-only mapping the library holds for its life. A save
//! writes the next number, so a file a run has mapped is never replaced
//! under it; older ones go at the next start. The driver refuses a library
//! of another card or driver, and an entry whose description differs, so
//! neither is ever used.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_sys::file::MappedFile;
use ravana_sys::vm::Placement;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_PIPELINE_STATE_STREAM_DESC, ID3D12Device1,
    ID3D12PipelineLibrary1, ID3D12PipelineState,
};
use windows::core::{HSTRING, Interface, PCWSTR};

/// Where the library's view may go: above anything the game reserves.
const VIEW_PLACEMENT: Placement = Placement {
    lowest: 1 << 42,
    highest: 0,
    alignment: 0,
    top_down: false,
};

/// How long the driver must have taken to build a pipeline for it to be
/// kept, in milliseconds (`RAVANA_LIBRARY_KEEP_MS`): quicker ones come from
/// the driver's own cache.
const KEEP_MS: u64 = 100;

/// How large the library may grow, in mebibytes (`RAVANA_LIBRARY_MIB`).
const MOST_MIB: u64 = 512;

/// The shortest time between two saves.
const SAVE_EVERY: Duration = Duration::from_secs(60);

/// Pipelines loaded from the library this run.
static LOADED: AtomicU64 = AtomicU64::new(0);

/// Pipelines added to the library this run.
static ADDED: AtomicU64 = AtomicU64::new(0);

/// The size of the library file loaded or last saved, in bytes.
static BYTES: AtomicU64 = AtomicU64::new(0);

/// What the library did this run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    /// Pipelines loaded from it.
    pub(crate) loaded: u64,
    /// Pipelines added to it.
    pub(crate) added: u64,
    /// The size of its file, in bytes.
    pub(crate) bytes: u64,
}

/// What the run has saved.
#[derive(Debug)]
struct Saved {
    /// When it last saved.
    at: Instant,
    /// Pipelines added when it last saved.
    added: u64,
    /// The newest file's number.
    number: u64,
    /// The number of the file it saved last, if any.
    ours: Option<u64>,
}

/// The library, with the file it was made from.
struct Library {
    /// The driver's library.
    driver: ID3D12PipelineLibrary1,
    /// The file it was made from, mapped for as long as it lives.
    _blob: Option<MappedFile>,
    /// The folder of its files.
    folder: PathBuf,
    /// What the run has saved.
    saved: Mutex<Saved>,
}

/// A setting from the environment, or `default`.
fn setting(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(default)
}

/// The library once opened; `None` inside without a device or a cache to
/// keep it in.
static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();

/// Whether this process keeps no library: one building pipelines ahead of
/// play, beside others that do too.
static OFF: AtomicBool = AtomicBool::new(false);

/// Keeps this process from using the library.
pub(crate) fn turn_off() {
    OFF.store(true, Ordering::Relaxed);
}

/// The library, opened the first time.
fn library() -> Option<&'static Library> {
    if OFF.load(Ordering::Relaxed) {
        return None;
    }
    LIBRARY.get_or_init(open).as_ref()
}

/// The numbered files in `folder`, newest first.
fn numbered(folder: &Path) -> Vec<(u64, PathBuf)> {
    let mut files: Vec<(u64, PathBuf)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().is_none_or(|extension| extension != "bin") {
                return None;
            }
            let number = path.file_stem()?.to_str()?.parse().ok()?;
            Some((number, path))
        })
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.0));
    files
}

/// The driver's library made from `bytes`, which must outlive it; an
/// empty one is asked for with no blob at all.
fn make(device: &ID3D12Device1, bytes: &[u8]) -> windows::core::Result<ID3D12PipelineLibrary1> {
    let pointer: *const c_void = if bytes.is_empty() {
        std::ptr::null()
    } else {
        bytes.as_ptr().cast()
    };
    let mut library: Option<ID3D12PipelineLibrary1> = None;
    let iid = ID3D12PipelineLibrary1::IID;
    unsafe {
        (Interface::vtable(device).CreatePipelineLibrary)(
            Interface::as_raw(device),
            pointer,
            bytes.len(),
            &raw const iid,
            (&raw mut library).cast(),
        )
    }
    .ok()?;
    library.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))
}

/// Opens the newest library kept, or an empty one when there is none or
/// the driver refuses it; older files and unfinished saves are removed.
fn open() -> Option<Library> {
    let device: ID3D12Device1 = crate::host::host()?.device().cast().ok()?;
    let (_, root) = super::cache::root()?;
    let folder = root.join("pipelines").join("library");
    std::fs::create_dir_all(&folder).ok()?;
    for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
        if entry
            .path()
            .extension()
            .is_some_and(|extension| extension == "partial")
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    let files = numbered(&folder);
    for (_, path) in files.iter().skip(1) {
        let _ = std::fs::remove_file(path);
    }
    let number = files.first().map_or(0, |&(number, _)| number);
    let saved = Saved {
        at: Instant::now(),
        added: 0,
        number,
        ours: None,
    };
    let mapped = files.first().and_then(|(_, path)| {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        MappedFile::open(&wide, VIEW_PLACEMENT).ok()
    });
    if let Some(blob) = mapped {
        match make(&device, blob.bytes()) {
            Ok(driver) => {
                let bytes = blob.bytes().len() as u64;
                BYTES.store(bytes, Ordering::Relaxed);
                tracing::info!(target: "pipelines", mib = bytes >> 20, "the pipeline library kept is loaded");
                return Some(Library {
                    driver,
                    _blob: Some(blob),
                    folder,
                    saved: Mutex::new(saved),
                });
            }
            Err(error) => {
                tracing::info!(target: "pipelines", %error, "the driver refuses the pipeline library kept, made by another card or driver; starting an empty one");
            }
        }
    }
    let driver = make(&device, &[])
        .inspect_err(|error| tracing::warn!(target: "pipelines", %error, "no pipeline library"))
        .ok()?;
    Some(Library {
        driver,
        _blob: None,
        folder,
        saved: Mutex::new(saved),
    })
}

/// The name of the PC pipeline made of `parts`.
pub(crate) fn name(parts: &[&[u8]]) -> HSTRING {
    let mut hasher = blake3::Hasher::new();
    for part in parts {
        hasher.update(&(part.len() as u64).to_le_bytes());
        hasher.update(part);
    }
    HSTRING::from(&hasher.finalize().to_hex()[..32])
}

/// The graphics pipeline `name` from the library, as `desc` describes it.
pub(crate) fn load_graphics(
    name: &HSTRING,
    desc: &D3D12_PIPELINE_STATE_STREAM_DESC,
) -> Option<ID3D12PipelineState> {
    let library = library()?;
    let loaded: ID3D12PipelineState =
        unsafe { library.driver.LoadPipeline(PCWSTR(name.as_ptr()), desc) }.ok()?;
    LOADED.fetch_add(1, Ordering::Relaxed);
    Some(loaded)
}

/// The compute pipeline `name` from the library, as `desc` describes it.
pub(crate) fn load_compute(
    name: &HSTRING,
    desc: &D3D12_COMPUTE_PIPELINE_STATE_DESC,
) -> Option<ID3D12PipelineState> {
    let library = library()?;
    let loaded: ID3D12PipelineState = unsafe {
        library
            .driver
            .LoadComputePipeline(PCWSTR(name.as_ptr()), desc)
    }
    .ok()?;
    LOADED.fetch_add(1, Ordering::Relaxed);
    Some(loaded)
}

/// Keeps `pipeline` as `name` when the driver took `took` to build it,
/// long enough to be worth keeping, and the library has room.
pub(crate) fn keep(name: &HSTRING, pipeline: &ID3D12PipelineState, took: Duration) {
    static LEAST: OnceLock<Duration> = OnceLock::new();
    static MOST: OnceLock<u64> = OnceLock::new();
    let least =
        *LEAST.get_or_init(|| Duration::from_millis(setting("RAVANA_LIBRARY_KEEP_MS", KEEP_MS)));
    if took < least {
        return;
    }
    let Some(library) = library() else {
        return;
    };
    let most = *MOST.get_or_init(|| setting("RAVANA_LIBRARY_MIB", MOST_MIB) << 20);
    let size = unsafe { library.driver.GetSerializedSize() } as u64;
    if size >= most {
        return;
    }
    if unsafe {
        library
            .driver
            .StorePipeline(PCWSTR(name.as_ptr()), pipeline)
    }
    .is_ok()
    {
        ADDED.fetch_add(1, Ordering::Relaxed);
    }
}

/// Saves the library when pipelines were added since the last save, at
/// most every [`SAVE_EVERY`]: as the next numbered file, the one this run
/// saved before then removed.
pub(crate) fn save() {
    let Some(library) = LIBRARY.get().and_then(Option::as_ref) else {
        return;
    };
    let added = ADDED.load(Ordering::Relaxed);
    let mut saved = library.saved.lock().unwrap_or_else(PoisonError::into_inner);
    if saved.added == added || saved.at.elapsed() < SAVE_EVERY {
        return;
    }
    let started = Instant::now();
    saved.at = started;
    saved.added = added;
    let size = unsafe { library.driver.GetSerializedSize() };
    let mut bytes: Vec<u8> = Vec::new();
    if bytes.try_reserve_exact(size).is_err() {
        tracing::info!(target: "pipelines", mib = size >> 20, "the pipeline library is not saved: too little memory now");
        return;
    }
    bytes.resize(size, 0);
    if let Err(error) = unsafe { library.driver.Serialize(&mut bytes) } {
        tracing::warn!(target: "pipelines", %error, "the pipeline library could not be saved");
        return;
    }
    let next = saved.number + 1;
    let path = library.folder.join(format!("{next}.bin"));
    let partial = path.with_extension("partial");
    let written = std::fs::write(&partial, &bytes).and_then(|()| std::fs::rename(&partial, &path));
    if let Err(error) = written {
        let _ = std::fs::remove_file(&partial);
        tracing::warn!(target: "pipelines", %error, "the pipeline library could not be written");
        return;
    }
    if let Some(ours) = saved.ours.replace(next) {
        let _ = std::fs::remove_file(library.folder.join(format!("{ours}.bin")));
    }
    saved.number = next;
    BYTES.store(size as u64, Ordering::Relaxed);
    tracing::info!(target: "pipelines", added, mib = size >> 20, ms = started.elapsed().as_millis(), "the pipeline library is saved");
}

/// What the library did this run.
pub(crate) fn counts() -> Counts {
    Counts {
        loaded: LOADED.load(Ordering::Relaxed),
        added: ADDED.load(Ordering::Relaxed),
        bytes: BYTES.load(Ordering::Relaxed),
    }
}

#[cfg(test)]
mod tests {
    use super::{name, numbered};

    /// A name follows every part and its length, so parts cannot run into
    /// each other.
    #[test]
    fn names_follow_parts() {
        let first = name(&[b"ab", b"c"]);
        assert_eq!(first, name(&[b"ab", b"c"]));
        assert_ne!(first, name(&[b"a", b"bc"]));
        assert_eq!(first.len(), 32);
    }

    /// Numbered files come newest first, and nothing else is taken for
    /// one.
    #[test]
    fn finds_numbered_files() {
        let folder = std::env::temp_dir().join(format!("ravana-library-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for file in ["1.bin", "12.bin", "3.bin", "x.bin", "4.partial"] {
            std::fs::write(folder.join(file), b"").unwrap();
        }
        let numbers: Vec<u64> = numbered(&folder)
            .into_iter()
            .map(|(number, _)| number)
            .collect();
        let _ = std::fs::remove_dir_all(&folder);
        assert_eq!(numbers, [12, 3, 1]);
    }
}
