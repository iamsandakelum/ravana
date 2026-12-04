//! The D3D12 pipeline library, spec 09 3.15 in the form of decision 20:
//! host pipelines whose making took at least 100 ms
//! (`RAVANA_LIBRARY_KEEP_MS`) are kept across runs, up to 512 MiB
//! (`RAVANA_LIBRARY_MIB`), so a later run loads them at once where the
//! driver's own cache let them go. The library lives as numbered files in
//! the cache's `host-pipelines` folder: the newest is loaded through a
//! read-only mapping the library holds for its life, and a save writes the
//! next number, so a file a run maps is never replaced under it; older
//! files go at the next start, and a folder kept for another translator
//! fingerprint is cleared. A pipeline is named by a hash of its kind, root
//! signature, programs and state. Loads of one name never overlap, as the
//! library does not order them itself; stores share a lock a save takes
//! alone, so the size a save asks for is the size it writes. A thread
//! making a pipeline whose root signature holds static samplers does not
//! use the library, as the card's table of static samplers follows the
//! order each process makes them in.

use std::cell::Cell;
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

use ravana_core::switches::Number;
use ravana_sys::file::MappedFile;
use ravana_sys::vm::Placement;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_PIPELINE_STATE_STREAM_DESC, ID3D12Device, ID3D12Device1, ID3D12Device2,
    ID3D12PipelineLibrary1, ID3D12PipelineState,
};
use windows::core::{HSTRING, Interface, PCWSTR};

/// The least time a making must take for its pipeline to be kept, in
/// milliseconds.
static KEEP_MS: Number = Number::new("RAVANA_LIBRARY_KEEP_MS");

/// The most the library may grow to, in mebibytes.
static MOST_MIB: Number = Number::new("RAVANA_LIBRARY_MIB");

/// Whether this process leaves the library alone, as a warm child does.
static OFF: AtomicBool = AtomicBool::new(false);

/// The least time kept by default.
const KEEP: Duration = Duration::from_millis(100);

/// The most bytes by default.
const MOST: u64 = 512 << 20;

/// The shortest time between two saves but the last.
const SAVE_EVERY: Duration = Duration::from_secs(60);

/// The folder of the library's files, under the cache.
pub const FOLDER: &str = "host-pipelines";

/// The file naming the translator fingerprint the library was kept for.
pub const MARK: &str = "translator.txt";

/// The extension of a numbered file being written.
const PARTIAL: &str = "partial";

/// The extension of a numbered file.
const NUMBERED: &str = "bin";

/// The locks one of which every load of a name holds.
const LOAD_LOCKS: usize = 64;

/// The framed length up to which a name is hashed from one buffer.
const ONE_BUFFER: usize = 8 << 10;

/// Where the library's view goes: above all the title's memory.
const VIEW_PLACEMENT: Placement = Placement {
    lowest: 1 << 42,
    highest: 0,
    alignment: 0,
    top_down: false,
};

thread_local! {
    /// Whether this thread makes a pipeline whose root signature holds
    /// static samplers, and so goes around the library.
    static SAMPLERS_MARK: Cell<bool> = const { Cell::new(false) };
}

/// What the run's saves did.
#[derive(Debug)]
struct Saved {
    /// When a save last ran, none before the first.
    at: Option<Instant>,
    /// Pipelines added when it last saved.
    added: u64,
    /// The newest file's number.
    number: u64,
    /// The number of the file this run saved last, if any.
    ours: Option<u64>,
}

/// What a library did this run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Pipelines loaded from it.
    pub loaded: u64,
    /// Pipelines made because they were not in it, or went around it.
    pub made: u64,
    /// Pipelines added to it.
    pub added: u64,
    /// The bytes of its file as loaded or last saved.
    pub bytes: u64,
}

/// The pipeline library and the file it was made from.
#[derive(Debug)]
pub struct Library {
    /// The driver's library.
    driver: ID3D12PipelineLibrary1,
    /// The file it was made from, mapped for as long as it lives.
    _blob: Option<MappedFile>,
    /// The folder of its files.
    folder: PathBuf,
    /// The least making time kept.
    keep: Duration,
    /// The most bytes it may grow to.
    most: u64,
    /// Taken shared by stores, alone by a save.
    stores: RwLock<()>,
    /// One of which each load holds, chosen by the name.
    loads: [Mutex<()>; LOAD_LOCKS],
    /// What the saves did.
    saved: Mutex<Saved>,
    /// Pipelines loaded.
    loaded: AtomicU64,
    /// Pipelines made.
    made: AtomicU64,
    /// Pipelines added.
    added: AtomicU64,
    /// The bytes of the file as loaded or last saved.
    bytes: AtomicU64,
}

/// The name of the pipeline of `kind` with the serialized root signature
/// `root`, the programs `code` and the state bytes `state`: the first 32
/// hex digits of the BLAKE3 hash of each part's length as a little-endian
/// `u64` and then its bytes, in that order. Up to 8 KiB the framed parts
/// are hashed from one buffer, else part by part, which hash the same.
pub fn name(kind: &str, root: &[u8], code: &[&[u8]], state: &[u8]) -> String {
    let parts: Vec<&[u8]> = [kind.as_bytes(), root]
        .into_iter()
        .chain(code.iter().copied())
        .chain([state])
        .collect();
    let framed: usize = parts.iter().map(|part| 8 + part.len()).sum();
    let hash = if framed <= ONE_BUFFER {
        let mut buffer = Vec::with_capacity(framed);
        for part in &parts {
            buffer.extend((part.len() as u64).to_le_bytes());
            buffer.extend_from_slice(part);
        }
        blake3::hash(&buffer)
    } else {
        let mut hasher = blake3::Hasher::new();
        for part in &parts {
            hasher.update(&(part.len() as u64).to_le_bytes());
            hasher.update(part);
        }
        hasher.finalize()
    };
    hash.to_hex()[..32].to_string()
}

/// Runs `make` with this thread marked as making a pipeline with static
/// samplers when `samplers`, else unmarked, the mark before put back
/// after.
pub fn marked<T>(samplers: bool, make: impl FnOnce() -> T) -> T {
    let before = SAMPLERS_MARK.with(|mark| mark.replace(samplers));
    let result = make();
    SAMPLERS_MARK.with(|mark| mark.set(before));
    result
}

/// Whether this thread is marked as making a pipeline with static
/// samplers.
pub fn samplers_marked() -> bool {
    SAMPLERS_MARK.with(Cell::get)
}

/// The numbered files of `folder`, newest first.
fn numbered(folder: &Path) -> Vec<(u64, PathBuf)> {
    let mut files: Vec<(u64, PathBuf)> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path
                .extension()
                .is_none_or(|extension| extension != NUMBERED)
            {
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
fn driver(device: &ID3D12Device1, bytes: &[u8]) -> windows::core::Result<ID3D12PipelineLibrary1> {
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

/// Empties `folder` of numbered files and unfinished saves when its mark
/// does not name `fingerprint`, then marks it with `fingerprint`; removes
/// unfinished saves and every numbered file but the newest either way.
/// Other files, the book's and the play history's among them, stay.
fn tidy(folder: &Path, fingerprint: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let mark = folder.join(MARK);
    let renewed = std::fs::read_to_string(&mark)
        .ok()
        .is_none_or(|named| named.trim() != fingerprint);
    for entry in std::fs::read_dir(folder)?.flatten() {
        let path = entry.path();
        let partial = path
            .extension()
            .is_some_and(|extension| extension == PARTIAL);
        let numbered = path
            .extension()
            .is_some_and(|extension| extension == NUMBERED)
            && path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| stem.parse::<u64>().is_ok());
        if partial || (renewed && numbered) {
            let _ = std::fs::remove_file(&path);
        }
    }
    for (_, path) in numbered(folder).iter().skip(1) {
        let _ = std::fs::remove_file(path);
    }
    if renewed {
        std::fs::write(&mark, fingerprint)?;
    }
    Ok(())
}

impl Library {
    /// The library of `device` kept in `folder` for translations of
    /// `fingerprint`: the newest numbered file's, or an empty one where
    /// there is none or the driver refuses it, as made by another card or
    /// driver. Pipelines whose making took `keep` or longer are kept up to
    /// `most` bytes. None when the folder cannot be readied or the driver
    /// makes no library.
    pub fn open(
        device: &ID3D12Device,
        folder: &Path,
        fingerprint: &str,
        keep: Duration,
        most: u64,
    ) -> Option<Self> {
        let device: ID3D12Device1 = device.cast().ok()?;
        if let Err(error) = tidy(folder, fingerprint) {
            tracing::warn!(target: "pipelines", %error, "the pipeline library's folder cannot be readied: pipelines are not kept");
            return None;
        }
        let files = numbered(folder);
        let number = files.first().map_or(0, |&(number, _)| number);
        let mapped = files.first().and_then(|(_, path)| {
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            MappedFile::open(&wide, VIEW_PLACEMENT).ok()
        });
        let (driver, blob) = match mapped {
            Some(blob) => match driver(&device, blob.bytes()) {
                Ok(driver) => {
                    tracing::info!(target: "pipelines", mib = blob.bytes().len() >> 20, "the pipeline library kept is loaded");
                    (driver, Some(blob))
                }
                Err(error) => {
                    tracing::info!(target: "pipelines", %error, "the driver refuses the pipeline library kept, made for another card or driver: an empty one is started");
                    (Self::empty(&device)?, None)
                }
            },
            None => (Self::empty(&device)?, None),
        };
        let bytes = blob.as_ref().map_or(0, |blob| blob.bytes().len() as u64);
        Some(Self {
            driver,
            _blob: blob,
            folder: folder.to_path_buf(),
            keep,
            most,
            stores: RwLock::new(()),
            loads: std::array::from_fn(|_| Mutex::new(())),
            saved: Mutex::new(Saved {
                at: None,
                added: 0,
                number,
                ours: None,
            }),
            loaded: AtomicU64::new(0),
            made: AtomicU64::new(0),
            added: AtomicU64::new(0),
            bytes: AtomicU64::new(bytes),
        })
    }

    /// An empty library of `device`; none, said, when the driver refuses.
    fn empty(device: &ID3D12Device1) -> Option<ID3D12PipelineLibrary1> {
        driver(device, &[])
            .inspect_err(|error| {
                tracing::warn!(target: "pipelines", %error, "no pipeline library: pipelines are not kept");
            })
            .ok()
    }

    /// The lock every load of `name` holds: `h = h * 31 + byte` over its
    /// bytes, wrapping, modulo 64.
    fn load_lock(&self, name: &str) -> &Mutex<()> {
        let hash = name.bytes().fold(0_u64, |hash, byte| {
            hash.wrapping_mul(31).wrapping_add(u64::from(byte))
        });
        &self.loads[usize::try_from(hash % LOAD_LOCKS as u64).unwrap_or(0)]
    }

    /// The pipeline `name` of the stream `stream` on `device`: loaded from
    /// the library, else made, then kept when its making took long enough
    /// and the library has room; made at once when this thread is marked
    /// as making one with static samplers.
    ///
    /// # Errors
    ///
    /// Returns the driver's error when the pipeline is not made.
    pub fn load_or_make(
        &self,
        device: &ID3D12Device2,
        name: &str,
        stream: &D3D12_PIPELINE_STATE_STREAM_DESC,
    ) -> windows::core::Result<ID3D12PipelineState> {
        if samplers_marked() {
            self.made.fetch_add(1, Ordering::Relaxed);
            return unsafe { device.CreatePipelineState(stream) };
        }
        let wide = HSTRING::from(name);
        let loaded: windows::core::Result<ID3D12PipelineState> = {
            let _held = self
                .load_lock(name)
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            unsafe { self.driver.LoadPipeline(PCWSTR(wide.as_ptr()), stream) }
        };
        if let Ok(pipeline) = loaded {
            self.loaded.fetch_add(1, Ordering::Relaxed);
            return Ok(pipeline);
        }
        let started = Instant::now();
        let made: ID3D12PipelineState = unsafe { device.CreatePipelineState(stream) }?;
        self.made.fetch_add(1, Ordering::Relaxed);
        self.keep_made(&wide, &made, started.elapsed());
        Ok(made)
    }

    /// Keeps `pipeline` as `name` when its making took `took`, long enough
    /// to keep, and the library has room; a refused store is let be.
    fn keep_made(&self, name: &HSTRING, pipeline: &ID3D12PipelineState, took: Duration) {
        if took < self.keep {
            return;
        }
        let _shared = self.stores.read().unwrap_or_else(PoisonError::into_inner);
        let size = unsafe { self.driver.GetSerializedSize() } as u64;
        if size >= self.most {
            return;
        }
        if unsafe { self.driver.StorePipeline(PCWSTR(name.as_ptr()), pipeline) }.is_ok() {
            self.added.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Saves the library when pipelines were added since the last save, at
    /// most every minute but when `now`: as the next numbered file, the
    /// one this run saved before then removed. Whether a file was written.
    pub fn save(&self, now: bool) -> bool {
        let added = self.added.load(Ordering::Relaxed);
        let mut saved = self.saved.lock().unwrap_or_else(PoisonError::into_inner);
        let early = saved.at.is_some_and(|at| at.elapsed() < SAVE_EVERY && !now);
        if saved.added == added || early {
            return false;
        }
        let started = Instant::now();
        saved.at = Some(started);
        let bytes = {
            let _alone = self.stores.write().unwrap_or_else(PoisonError::into_inner);
            let size = unsafe { self.driver.GetSerializedSize() };
            let mut bytes: Vec<u8> = Vec::new();
            if bytes.try_reserve_exact(size).is_err() {
                tracing::info!(target: "pipelines", mib = size >> 20, "the pipeline library is not saved: too little memory now");
                return false;
            }
            bytes.resize(size, 0);
            if let Err(error) = unsafe { self.driver.Serialize(&mut bytes) } {
                tracing::warn!(target: "pipelines", %error, "the pipeline library is not saved");
                return false;
            }
            bytes
        };
        let next = saved.number + 1;
        let path = self.folder.join(format!("{next}.{NUMBERED}"));
        let partial = path.with_extension(PARTIAL);
        let written =
            std::fs::write(&partial, &bytes).and_then(|()| std::fs::rename(&partial, &path));
        if let Err(error) = written {
            let _ = std::fs::remove_file(&partial);
            tracing::warn!(target: "pipelines", %error, "the pipeline library is not written");
            return false;
        }
        if let Some(ours) = saved.ours.replace(next) {
            let _ = std::fs::remove_file(self.folder.join(format!("{ours}.{NUMBERED}")));
        }
        saved.number = next;
        saved.added = added;
        self.bytes.store(bytes.len() as u64, Ordering::Relaxed);
        tracing::info!(target: "pipelines", added, mib = bytes.len() >> 20, ms = started.elapsed().as_millis(), "the pipeline library is saved");
        true
    }

    /// What it did this run.
    pub fn counts(&self) -> Counts {
        Counts {
            loaded: self.loaded.load(Ordering::Relaxed),
            made: self.made.load(Ordering::Relaxed),
            added: self.added.load(Ordering::Relaxed),
            bytes: self.bytes.load(Ordering::Relaxed),
        }
    }
}

/// Leaves the library alone in this process, as a warm child does, which
/// leaves what it makes to the driver's own cache: none is opened, so
/// nothing is loaded from it, saved to it or tidied.
pub fn turn_off() {
    OFF.store(true, Ordering::Relaxed);
}

/// The run's library, opened the first time on the host device in the
/// cache's folder for translations of `fingerprint`; none without a
/// device, a cache or a library from the driver, or once it is turned off.
pub fn shared(fingerprint: &str) -> Option<&'static Library> {
    static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
    if OFF.load(Ordering::Relaxed) {
        return None;
    }
    LIBRARY
        .get_or_init(|| {
            let host = crate::host::host()?;
            let folder = super::translation::cache_root()?.join(FOLDER);
            let keep = KEEP_MS
                .get()
                .and_then(|ms| u64::try_from(ms).ok())
                .map_or(KEEP, Duration::from_millis);
            let most = MOST_MIB
                .get()
                .and_then(|mib| u64::try_from(mib).ok())
                .map_or(MOST, |mib| mib << 20);
            Library::open(host.device(), &folder, fingerprint, keep, most)
        })
        .as_ref()
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::{FOLDER, MARK, marked, name, numbered, samplers_marked, tidy};

    /// A folder of this test's own under the system's temporary folder.
    fn folder(label: &str) -> std::path::PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "ravana-{FOLDER}-{label}-{}-{number}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        path
    }

    /// Spec 09 case 17: the reference name; one buffer and part by part
    /// hash the same around 8 KiB; every part, the kind and a byte moved
    /// between programs change the name.
    #[test]
    fn names() {
        assert_eq!(
            name("graphics", b"root", &[b"vs", b"ps"], b"state"),
            "9402d2bc73e94e1548e2a550a55f878f"
        );
        let streamed = |kind: &str, root: &[u8], code: &[&[u8]], state: &[u8]| {
            let mut hasher = blake3::Hasher::new();
            for part in [kind.as_bytes(), root]
                .into_iter()
                .chain(code.iter().copied())
                .chain([state])
            {
                hasher.update(&(part.len() as u64).to_le_bytes());
                hasher.update(part);
            }
            hasher.finalize().to_hex()[..32].to_string()
        };
        for framed in [8191_usize, 8192, 8193] {
            let state = vec![7_u8; framed - 8 * 4 - "graphicsrootvs".len()];
            assert_eq!(
                name("graphics", b"root", &[b"vs"], &state),
                streamed("graphics", b"root", &[b"vs"], &state)
            );
        }
        let base = name("graphics", b"root", &[b"vs", b"ps"], b"state");
        assert_ne!(base, name("mesh", b"root", &[b"vs", b"ps"], b"state"));
        assert_ne!(base, name("graphics", b"roof", &[b"vs", b"ps"], b"state"));
        assert_ne!(base, name("graphics", b"root", &[b"vsp", b"s"], b"state"));
        assert_ne!(base, name("graphics", b"root", &[b"vs", b"ps"], b"states"));
    }

    /// Spec 09 case 18: a mark set inside another is put back when its
    /// making ends, and the outer one after.
    #[test]
    fn sampler_marks_nest() {
        assert!(!samplers_marked());
        marked(true, || {
            assert!(samplers_marked());
            marked(false, || assert!(!samplers_marked()));
            assert!(samplers_marked());
        });
        assert!(!samplers_marked());
    }

    /// Numbered files come newest first; a folder kept for another
    /// fingerprint loses them, one kept for this one keeps the newest; no
    /// unfinished save stays; the book's files and others not numbered stay
    /// whatever the fingerprint.
    #[test]
    fn tidies_numbered_files() {
        let place = folder("tidy");
        std::fs::create_dir_all(&place).unwrap();
        for file in [
            "1.bin",
            "12.bin",
            "3.bin",
            "x.bin",
            "4.partial",
            "known-pipelines.bin",
            "known-shaders.bin",
        ] {
            std::fs::write(place.join(file), b"").unwrap();
        }
        let numbers: Vec<u64> = numbered(&place)
            .into_iter()
            .map(|(number, _)| number)
            .collect();
        assert_eq!(numbers, [12, 3, 1]);
        std::fs::write(place.join(MARK), "mine").unwrap();
        tidy(&place, "mine").unwrap();
        let numbers: Vec<u64> = numbered(&place)
            .into_iter()
            .map(|(number, _)| number)
            .collect();
        assert_eq!(numbers, [12]);
        assert!(!place.join("4.partial").exists());
        tidy(&place, "another").unwrap();
        assert_eq!(numbered(&place), Vec::new());
        for kept in ["x.bin", "known-pipelines.bin", "known-shaders.bin"] {
            assert!(place.join(kept).exists(), "{kept}");
        }
        assert_eq!(
            std::fs::read_to_string(place.join(MARK)).unwrap(),
            "another"
        );
        let _ = std::fs::remove_dir_all(&place);
    }
}
