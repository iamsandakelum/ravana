//! The D3D12 pipeline library, spec 09 3.15: every host pipeline a run
//! makes through it is kept across runs, so a later run loads it at once
//! instead of asking the driver again. The library lives as numbered files
//! in the cache's `pipelines` folder: the newest is loaded through a
//! read-only mapping the library holds for its life, and a save writes the
//! next number, so a file a run maps is never replaced under it; older
//! files go at the next start. A pipeline is named by a hash of its kind,
//! root signature, programs and state, so the library stays across
//! translator changes: a pipeline a change gave other programs has another
//! name and the old entry is never asked for again, costing only disk,
//! which a warm gives back by making the library again from its books once
//! it passes a cap, [`compact`]: the kept library then only lends the
//! pipelines it holds to a new one that keeps what the warm makes. Loads of
//! one name never overlap, as the library does not order them itself;
//! stores share a lock a save takes alone, so the size a save asks for is
//! the size it writes. A save writes only when pipelines were added: when
//! the build queue drains, at most every 20 s, or every 10 minutes while
//! the PC is short of memory, as the serialized library passes through it;
//! from a worker while pipelines are still queued, at most every 3 minutes
//! (`RAVANA_LIBRARY_SAVE_BUSY_S`), as a save holds every store up while it
//! writes, and a burst of new pipelines is when stores come thickest; and
//! at the run's end whatever the time. A library past 256 MiB, as one
//! `ravana warm` filled is, is saved whole by each save, so it is saved
//! only when the build queue drains, at most every 3 minutes or as long as
//! writing it at 16 MiB a second takes, and at the run's end: a run that
//! crashes keeps what it made up to its last drain. On a PC of 16 GiB or
//! less, or with `RAVANA_LIBRARY_LEAN=1`, the library is saved only while
//! the title is held for pipelines, on a first start, at a loading screen
//! or as its render phases are made, and at the run's end, never while
//! the world runs, as each save reads the library kept whole and writes
//! the new one, a gigabyte or more of memory for seconds. Unless
//! `RAVANA_LIBRARY_LEAN=0`, the view of the library kept leaves the
//! working set once its loads have settled, at the first drain of the
//! build queue, and after each save, which reads it whole: its pages go
//! to the standby list, from which a later load takes them back with no
//! read of the disk while the PC has the memory. A thread making a
//! pipeline whose root signature holds static samplers the list does not
//! place alike in every process does not use the library, as the card's
//! table of static samplers follows the order each process makes them in,
//! and the driver's own cache keeps those.

use std::cell::Cell;
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

use ravana_core::switches::{Number, Text};
use ravana_sys::file::{MappedFile, WrittenFile};
use ravana_sys::vm::Placement;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_PIPELINE_STATE_STREAM_DESC, ID3D12Device, ID3D12Device1, ID3D12Device2,
    ID3D12PipelineLibrary1, ID3D12PipelineState,
};
use windows::core::{HSTRING, Interface, PCWSTR};

/// The seconds between saves from workers while pipelines are still
/// queued.
static SAVE_BUSY_S: Number = Number::new("RAVANA_LIBRARY_SAVE_BUSY_S");

/// Whether the library kept leaves the working set and, with `1`, is saved
/// only while the title is held and at the run's end on any PC:
/// `RAVANA_LIBRARY_LEAN`; `0` neither; unset, the first on every PC and the
/// second as the PC's memory tier asks.
static LEAN: Text = Text::new("RAVANA_LIBRARY_LEAN");

/// The pause between the steps of the view's leaving the working set.
const LEAVE_PAUSE: Duration = Duration::from_millis(2);

/// Whether this process leaves the library alone, as a warm child does.
static OFF: AtomicBool = AtomicBool::new(false);

/// Whether this process makes the library again, [`compact`].
static COMPACT: AtomicBool = AtomicBool::new(false);

/// The run's library, once opened.
static SHARED: OnceLock<Option<Library>> = OnceLock::new();

/// The shortest time between two saves but the last, with memory to
/// spare.
const SAVE_EVERY: Duration = Duration::from_secs(20);

/// The shortest time between two saves but the last while the PC is short
/// of memory.
const SAVE_EVERY_SHORT: Duration = Duration::from_secs(600);

/// The time between saves from workers while pipelines are still queued,
/// by default.
const SAVE_BUSY: Duration = Duration::from_secs(180);

/// The bytes past which a library is saved only when the build queue
/// drains and at the run's end.
const BIG: u64 = 256 << 20;

/// The shortest time between two saves of a library past [`BIG`] but the
/// last.
const BIG_SAVE_EVERY: Duration = Duration::from_secs(180);

/// The bytes a second saves of a library past [`BIG`] write at most on
/// average, between them.
const BIG_WRITE_RATE: u64 = 16 << 20;

/// Free physical memory and free commit, in bytes, at or under either of
/// which the PC turns short of memory.
const SHORT_UNDER: (u64, u64) = (3 << 30, 4 << 30);

/// Free physical memory and free commit, in bytes, both of which the PC
/// must reach again to be no longer short of memory.
const SHORT_UNTIL: (u64, u64) = (5 << 30, 6 << 30);

/// The folder of the library's files, under the cache.
pub const FOLDER: &str = "pipelines";

/// The extension of a numbered file being written.
const PARTIAL: &str = "partial";

/// The extension of a numbered file.
const NUMBERED: &str = "bin";

/// The locks one of which every load of a name holds.
const LOAD_LOCKS: usize = 64;

/// The framed length up to which a name is hashed from one buffer.
const ONE_BUFFER: usize = 8 << 10;

/// Where the library's views go, the loaded file's and the one a save
/// writes in place: above all the title's memory.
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

    /// The library's word on the last pipeline this thread asked it for,
    /// until taken: none when the thread asked it for none.
    static HELD: Cell<Option<Word>> = const { Cell::new(None) };
}

/// The library's word on a pipeline a thread asked it for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Word {
    /// It held the pipeline, which it loaded.
    Held,
    /// It did not hold it: the driver made it, and it was kept.
    NotHeld,
    /// The driver made it around the library, its root signature holding
    /// static samplers the list does not place alike in every process.
    Around,
}

/// A clock that lets a step through at most once an interval.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Gate {
    /// When it last let the step through or started, none before.
    last: Option<Instant>,
}

impl Gate {
    /// Whether the step goes ahead at `now`, at least `interval` after the
    /// last that did, the clock then set to `now`; the first ask goes ahead
    /// when `first_goes`, else it only starts the clock.
    pub fn pass(&mut self, now: Instant, interval: Duration, first_goes: bool) -> bool {
        match self.last {
            Some(last) if now.saturating_duration_since(last) < interval => false,
            Some(_) => {
                self.last = Some(now);
                true
            }
            None => {
                self.last = Some(now);
                first_goes
            }
        }
    }
}

/// Whether the PC is short of memory with `free_ram` bytes of physical
/// memory and `free_commit` bytes of commit free, when it was at the last
/// look, `was_short`: it turns short at or under 3 GiB or 4 GiB of them,
/// and stays so until it has 5 GiB and 6 GiB again.
pub const fn short_of_memory(was_short: bool, free_ram: u64, free_commit: u64) -> bool {
    if was_short {
        free_ram < SHORT_UNTIL.0 || free_commit < SHORT_UNTIL.1
    } else {
        free_ram <= SHORT_UNDER.0 || free_commit <= SHORT_UNDER.1
    }
}

/// Whether a library of `bytes` is big: saved whole by each save, so only
/// when the build queue drains and at the run's end.
pub const fn big(bytes: u64) -> bool {
    bytes > BIG
}

/// The shortest time between two saves but the last of a library of
/// `bytes`, `interval` for one that is not big: for a big one 3 minutes,
/// or as long as writing it at 16 MiB a second takes, whichever is longer,
/// and never less than `interval`.
pub fn save_interval_for(bytes: u64, interval: Duration) -> Duration {
    if !big(bytes) {
        return interval;
    }
    let writing = Duration::from_secs(bytes / BIG_WRITE_RATE);
    BIG_SAVE_EVERY.max(writing).max(interval)
}

/// What the run's saves did.
#[derive(Debug)]
struct Saved {
    /// The interval between saves but the last.
    gate: Gate,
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
    /// The driver's library, which keeps what is made and is saved.
    driver: ID3D12PipelineLibrary1,
    /// While the library is made again, the one kept before, which only
    /// lends the pipelines it holds: each loaded from it is kept in
    /// `driver`.
    earlier: Option<ID3D12PipelineLibrary1>,
    /// The file the library kept before was made from, mapped for as long
    /// as it lives.
    blob: Option<MappedFile>,
    /// Whether its view left the working set once its loads settled.
    settled: AtomicBool,
    /// The folder of its files.
    folder: PathBuf,
    /// Taken shared by stores, alone by a save.
    stores: RwLock<()>,
    /// One of which each load holds, chosen by the name.
    loads: [Mutex<()>; LOAD_LOCKS],
    /// What the saves did.
    saved: Mutex<Saved>,
    /// The interval between saves from workers while pipelines are still
    /// queued.
    busy: Mutex<Gate>,
    /// Whether the PC was short of memory at the last look.
    short: AtomicBool,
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

/// Notes for this thread the library's `word` on the pipeline it was last
/// asked for.
fn remember_held(word: Word) {
    HELD.with(|cell| cell.set(Some(word)));
}

/// The library's word on the last pipeline this thread asked it for since
/// the last take: held and loaded, made by the driver, or made around it;
/// none when the thread asked it for none, as without the library.
pub fn take_held() -> Option<Word> {
    HELD.with(Cell::take)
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

/// Removes unfinished saves and every numbered file but the newest from
/// `folder`, made where it is not there. Other files, the book's and the
/// play history's among them, stay.
fn tidy(folder: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    for entry in std::fs::read_dir(folder)?.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|extension| extension == PARTIAL)
        {
            let _ = std::fs::remove_file(&path);
        }
    }
    for (_, path) in numbered(folder).iter().skip(1) {
        let _ = std::fs::remove_file(path);
    }
    Ok(())
}

impl Library {
    /// The library of `device` kept in `folder`: the newest numbered
    /// file's, or an empty one where there is none or the driver refuses
    /// it, as made by another card or driver; made again when `again`, an
    /// empty one keeping what is made, the kept one only lending the
    /// pipelines it holds. None when the folder cannot be readied or the
    /// driver makes no library.
    pub fn open(device: &ID3D12Device, folder: &Path, again: bool) -> Option<Self> {
        let device: ID3D12Device1 = device.cast().ok()?;
        if let Err(error) = tidy(folder) {
            tracing::warn!(target: "pipelines", %error, "the pipeline library's folder cannot be readied: pipelines are not kept");
            return None;
        }
        let files = numbered(folder);
        let number = files.first().map_or(0, |&(number, _)| number);
        let mapped = files.first().and_then(|(_, path)| {
            let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
            MappedFile::open(&wide, VIEW_PLACEMENT).ok()
        });
        if let Some(first) = mapped.as_ref().and_then(|blob| blob.bytes().first()) {
            ravana_sys::named::name_base(std::ptr::from_ref(first).addr(), "pipeline_library");
        }
        let (kept, blob) = match mapped {
            Some(blob) => match driver(&device, blob.bytes()) {
                Ok(driver) => {
                    tracing::info!(target: "pipelines", mib = blob.bytes().len() >> 20, again, "the pipeline library kept is loaded");
                    (Some(driver), Some(blob))
                }
                Err(error) => {
                    tracing::info!(target: "pipelines", %error, "the driver refuses the pipeline library kept, made for another card or driver: an empty one is started");
                    (None, None)
                }
            },
            None => (None, None),
        };
        let bytes = blob.as_ref().map_or(0, |blob| blob.bytes().len() as u64);
        let (driver, earlier, bytes) = match kept {
            Some(kept) if again => (Self::empty(&device)?, Some(kept), 0),
            Some(kept) => (kept, None, bytes),
            None => (Self::empty(&device)?, None, 0),
        };
        Some(Self {
            driver,
            earlier,
            blob,
            settled: AtomicBool::new(false),
            folder: folder.to_path_buf(),
            stores: RwLock::new(()),
            loads: std::array::from_fn(|_| Mutex::new(())),
            saved: Mutex::new(Saved {
                gate: Gate::default(),
                added: 0,
                number,
                ours: None,
            }),
            busy: Mutex::new(Gate::default()),
            short: AtomicBool::new(false),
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
    /// the library, else made and kept in it; made at once when this
    /// thread is marked as making one with static samplers. While the
    /// library is made again, one loaded from the library kept before is
    /// kept in the new one.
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
            remember_held(Word::Around);
            return unsafe { device.CreatePipelineState(stream) };
        }
        let wide = HSTRING::from(name);
        let started = Instant::now();
        let source = self.earlier.as_ref().unwrap_or(&self.driver);
        let loaded: windows::core::Result<ID3D12PipelineState> = {
            let _held = self
                .load_lock(name)
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            unsafe { source.LoadPipeline(PCWSTR(wide.as_ptr()), stream) }
        };
        let short: String = name.chars().take(16).collect();
        if let Ok(pipeline) = loaded {
            self.loaded.fetch_add(1, Ordering::Relaxed);
            remember_held(Word::Held);
            crate::failure::note(format!(
                "the pipeline library loaded {short} in {:.1} ms",
                started.elapsed().as_secs_f64() * 1000.0
            ));
            if self.earlier.is_some() {
                self.keep(&wide, &pipeline);
            }
            return Ok(pipeline);
        }
        let made: ID3D12PipelineState = unsafe { device.CreatePipelineState(stream) }?;
        self.made.fetch_add(1, Ordering::Relaxed);
        remember_held(Word::NotHeld);
        crate::failure::note(format!(
            "the pipeline library made {short} in {:.1} ms, not holding it",
            started.elapsed().as_secs_f64() * 1000.0
        ));
        self.keep(&wide, &made);
        Ok(made)
    }

    /// Keeps `pipeline` as `name` for later runs; a refused store, as of a
    /// name the library holds with another description, is let be.
    fn keep(&self, name: &HSTRING, pipeline: &ID3D12PipelineState) {
        let _shared = self.stores.read().unwrap_or_else(PoisonError::into_inner);
        if unsafe { self.driver.StorePipeline(PCWSTR(name.as_ptr()), pipeline) }.is_ok() {
            self.added.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// The time between saves but the last now: 10 minutes while the PC is
    /// short of memory, as the last look and the figures now say, else
    /// 20 s.
    fn save_interval(&self) -> Duration {
        let before = self.short.load(Ordering::Relaxed);
        let short = ravana_sys::memory::status().map_or(before, |status| {
            short_of_memory(before, status.available_physical, status.commit_available)
        });
        if short != before {
            self.short.store(short, Ordering::Relaxed);
            tracing::info!(target: "pipelines", short, "the pipeline library's saves follow the PC's free memory");
        }
        if short { SAVE_EVERY_SHORT } else { SAVE_EVERY }
    }

    /// Saves the library from a worker while pipelines are still queued:
    /// the first call only starts the clock, and after it a save is tried
    /// at most once every `RAVANA_LIBRARY_SAVE_BUSY_S` seconds, 180 by
    /// default, under [`Library::save`]'s own interval; never for a big
    /// library, which waits for the queue to drain. Whether a file was
    /// written.
    pub fn save_while_queued(&self) -> bool {
        if big(self.bytes.load(Ordering::Relaxed))
            || !may_save(false, lean_saves(), super::build_queue::title_held())
        {
            return false;
        }
        let interval = SAVE_BUSY_S
            .get()
            .and_then(|seconds| u64::try_from(seconds).ok())
            .map_or(SAVE_BUSY, Duration::from_secs);
        let due = self
            .busy
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pass(Instant::now(), interval, false);
        due && self.save(false)
    }

    /// Saves the library when pipelines were added since the last save: at
    /// most once an interval, 20 s, or 10 minutes while the PC is short of
    /// memory, for a library past 256 MiB at least 3 minutes or as long as
    /// writing it at 16 MiB a second takes, which a try past it starts again
    /// whether or not anything was added; but at once when `now`; as the
    /// next numbered file, the one this run saved before then removed. The
    /// driver writes the library straight into a mapped view of the new
    /// file, so a save takes no buffer of the library's size. Whether a
    /// file was written.
    pub fn save(&self, now: bool) -> bool {
        if !self.settled.swap(true, Ordering::Relaxed) {
            self.leave();
        }
        if !may_save(now, lean_saves(), super::build_queue::title_held()) {
            return false;
        }
        let interval = save_interval_for(self.bytes.load(Ordering::Relaxed), self.save_interval());
        let mut saved = self.saved.lock().unwrap_or_else(PoisonError::into_inner);
        let started = Instant::now();
        let due = saved.gate.pass(started, interval, true);
        if !due && !now {
            return false;
        }
        saved.gate = Gate {
            last: Some(started),
        };
        let added = self.added.load(Ordering::Relaxed);
        if saved.added == added {
            return false;
        }
        let next = saved.number + 1;
        let path = self.folder.join(format!("{next}.{NUMBERED}"));
        let partial = path.with_extension(PARTIAL);
        let wide: Vec<u16> = partial.as_os_str().encode_wide().chain([0]).collect();
        let (file, size) = {
            let _alone = self.stores.write().unwrap_or_else(PoisonError::into_inner);
            let size = unsafe { self.driver.GetSerializedSize() };
            let mut file = match WrittenFile::create(&wide, size, VIEW_PLACEMENT) {
                Ok(file) => file,
                Err(error) => {
                    tracing::info!(target: "pipelines", %error, mib = size >> 20, "the pipeline library is not saved: its file cannot be made now");
                    return false;
                }
            };
            if let Err(error) = unsafe { self.driver.Serialize(file.pages()) } {
                drop(file);
                let _ = std::fs::remove_file(&partial);
                tracing::warn!(target: "pipelines", %error, "the pipeline library is not saved");
                return false;
            }
            (file, size)
        };
        let written = file
            .finish()
            .map_err(|error| std::io::Error::other(error.to_string()))
            .and_then(|()| std::fs::rename(&partial, &path));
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
        self.bytes.store(size as u64, Ordering::Relaxed);
        crate::failure::note(format!(
            "the pipeline library saved {} MiB in {} ms",
            size >> 20,
            started.elapsed().as_millis()
        ));
        tracing::info!(target: "pipelines", added, mib = size >> 20, ms = started.elapsed().as_millis(), "the pipeline library is saved");
        drop(saved);
        self.leave();
        true
    }

    /// Takes the view of the library kept out of the working set, unless
    /// `RAVANA_LIBRARY_LEAN=0`; the first time said, with its mebibytes,
    /// or that the compatibility layer leaves it to Linux.
    fn leave(&self) {
        static SAID: std::sync::Once = std::sync::Once::new();
        let Some(blob) = self.blob.as_ref().filter(|_| LEAN.get() != Some("0")) else {
            return;
        };
        let left = blob.leave_working_set(LEAVE_PAUSE);
        SAID.call_once(|| {
            let mib = blob.bytes().len() >> 20;
            if left {
                tracing::info!(target: "pipelines", mib, "the view of the pipeline library kept leaves the working set after its loads and saves");
            } else {
                tracing::info!(target: "pipelines", mib, "the view of the pipeline library kept is left in the working set: the compatibility layer leaves a process's pages to Linux");
            }
        });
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

/// Whether the library is saved only while the title is held and at the
/// run's end: with `RAVANA_LIBRARY_LEAN=1`; never with `0`; unset, as the
/// PC's memory tier asks, on a PC of 16 GiB or less.
fn lean_saves() -> bool {
    match LEAN.get() {
        Some("1") => true,
        Some("0") => false,
        _ => ravana_sys::memory::tiered().library_saves_held,
    }
}

/// Whether a save may be tried: at once when asked `now`, at the run's
/// end; else with saves not `lean`, or while the title is `held` for
/// pipelines.
pub const fn may_save(now: bool, lean: bool, held: bool) -> bool {
    now || !lean || held
}

/// Leaves the library alone in this process, as a warm child does, which
/// leaves what it makes to the driver's own cache: none is opened, so
/// nothing is loaded from it, saved to it or tidied.
pub fn turn_off() {
    OFF.store(true, Ordering::Relaxed);
}

/// Has this process make the library again, as a warm past the library's
/// cap asks: the library opened is an empty one keeping what is made, the
/// kept one only lending the pipelines it holds, so the next save holds
/// only the pipelines made from now on. Asked before the library opens.
pub fn compact() {
    COMPACT.store(true, Ordering::Relaxed);
}

/// The run's library, opened the first time on the host device in the
/// cache's folder, made again as [`compact`] asks; none without a device,
/// a cache or a library from the driver, or once it is turned off.
pub fn shared() -> Option<&'static Library> {
    if OFF.load(Ordering::Relaxed) {
        return None;
    }
    SHARED
        .get_or_init(|| {
            let host = crate::host::host()?;
            let folder = super::translation::cache_root()?.join(FOLDER);
            Library::open(host.device(), &folder, COMPACT.load(Ordering::Relaxed))
        })
        .as_ref()
}

/// The run's library when a pipeline opened it already; none before, so
/// asking makes no device, translator or library.
pub fn opened() -> Option<&'static Library> {
    SHARED.get().and_then(Option::as_ref)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use super::{
        FOLDER, Gate, Word, big, marked, may_save, name, numbered, remember_held, samplers_marked,
        save_interval_for, short_of_memory, take_held, tidy,
    };

    /// With lean saves, as a PC of 16 GiB or less has, a save is tried only
    /// while the title is held for pipelines and at the run's end, never
    /// while the world runs; without, as before, at every drain and from
    /// busy workers, under the intervals.
    #[test]
    fn no_save_while_the_world_runs() {
        let tier = |tier| ravana_sys::memory::Tiered::of(tier).library_saves_held;
        let lean = tier(ravana_sys::memory::Tier::Small);
        assert!(lean);
        assert!(!may_save(false, lean, false));
        assert!(may_save(false, lean, true));
        assert!(may_save(true, lean, false));
        for big_pc in [
            ravana_sys::memory::Tier::Large,
            ravana_sys::memory::Tier::Limited,
        ] {
            assert!(may_save(false, tier(big_pc), false));
        }
    }

    /// A thread takes what the library said of its last pipeline once, the
    /// last word standing, and a thread it said nothing to takes nothing.
    #[test]
    fn a_thread_takes_the_library_word_once() {
        let taken = std::thread::spawn(|| {
            let before = take_held();
            remember_held(Word::NotHeld);
            remember_held(Word::Around);
            let around = take_held();
            remember_held(Word::Held);
            (before, around, take_held(), take_held())
        })
        .join()
        .unwrap();
        assert_eq!(taken, (None, Some(Word::Around), Some(Word::Held), None));
    }

    /// Spec 09 3.15.4 and 3.15.5: a save gate lets its first try through
    /// and then one 20 s after the last, a try past the interval starting
    /// it again; the busy gate's first try only starts its clock, and the
    /// next goes 180 s after it, not 179 s.
    #[test]
    fn saves_keep_their_intervals() {
        let start = Instant::now();
        let at = |seconds: u64| start + Duration::from_secs(seconds);
        let drained = Duration::from_secs(20);
        let mut gate = Gate::default();
        assert!(gate.pass(at(0), drained, true));
        assert!(!gate.pass(at(19), drained, true));
        assert!(gate.pass(at(20), drained, true));
        assert!(!gate.pass(at(39), drained, true));
        assert!(gate.pass(at(41), drained, true));
        let queued = Duration::from_secs(180);
        let mut busy = Gate::default();
        assert!(!busy.pass(at(3), queued, false));
        assert!(!busy.pass(at(182), queued, false));
        assert!(busy.pass(at(183), queued, false));
        assert!(!busy.pass(at(300), queued, false));
        assert!(busy.pass(at(363), queued, false));
    }

    /// T8 F4's interim save: a library of 256 MiB is saved as any is, at
    /// the interval asked; one past it is big, saved at most every 3
    /// minutes, or as long as writing it at 16 MiB a second takes, 192 s
    /// for 3 GiB, and never sooner than the interval asked, 10 minutes
    /// while the PC is short of memory.
    #[test]
    fn big_libraries_save_when_the_queue_drains() {
        let twenty = Duration::from_secs(20);
        assert!(!big(256 << 20));
        assert!(big((256 << 20) + 1));
        assert_eq!(save_interval_for(256 << 20, twenty), twenty);
        assert_eq!(
            save_interval_for((256 << 20) + 1, twenty),
            Duration::from_secs(180)
        );
        assert_eq!(
            save_interval_for(1_100 << 20, twenty),
            Duration::from_secs(180)
        );
        assert_eq!(save_interval_for(3 << 30, twenty), Duration::from_secs(192));
        assert_eq!(
            save_interval_for(1 << 30, Duration::from_secs(600)),
            Duration::from_secs(600)
        );
    }

    /// Spec 09 3.15.4's memory pressure: the PC turns short of memory with
    /// 3 GiB of free physical memory or 4 GiB of free commit, not with a
    /// byte more of each, and stays short until it has 5 GiB and 6 GiB
    /// again.
    #[test]
    fn memory_runs_short_and_eases() {
        let gib = |count: u64| count << 30;
        assert!(!short_of_memory(false, gib(3) + 1, gib(4) + 1));
        assert!(short_of_memory(false, gib(3), gib(12)));
        assert!(short_of_memory(false, gib(12), gib(4)));
        assert!(short_of_memory(true, gib(5) - 1, gib(12)));
        assert!(short_of_memory(true, gib(12), gib(6) - 1));
        assert!(!short_of_memory(true, gib(5), gib(6)));
    }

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

    /// T8 F2: numbered files come newest first; tidying keeps the newest
    /// whatever translator made it, as a translator change no longer
    /// clears the library, and no unfinished save; the book's files and
    /// others not numbered stay.
    #[test]
    fn tidies_numbered_files() {
        let place = folder("tidy");
        std::fs::create_dir_all(&place).unwrap();
        for (file, length) in [
            ("1.bin", 1),
            ("12.bin", 12),
            ("3.bin", 3),
            ("x.bin", 0),
            ("4.partial", 4),
            ("known-pipelines.bin", 0),
            ("known-shaders.bin", 0),
            ("translator.txt", 5),
        ] {
            std::fs::write(place.join(file), vec![0_u8; length]).unwrap();
        }
        let numbers: Vec<u64> = numbered(&place)
            .into_iter()
            .map(|(number, _)| number)
            .collect();
        assert_eq!(numbers, [12, 3, 1]);
        tidy(&place).unwrap();
        let numbers: Vec<u64> = numbered(&place)
            .into_iter()
            .map(|(number, _)| number)
            .collect();
        assert_eq!(numbers, [12]);
        assert!(!place.join("4.partial").exists());
        tidy(&place).unwrap();
        assert_eq!(numbered(&place).len(), 1);
        for kept in [
            "x.bin",
            "known-pipelines.bin",
            "known-shaders.bin",
            "translator.txt",
        ] {
            assert!(place.join(kept).exists(), "{kept}");
        }
        let _ = std::fs::remove_dir_all(&place);
    }
}
