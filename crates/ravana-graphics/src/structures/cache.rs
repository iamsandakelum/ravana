//! Bottom levels kept serialized on disk and restored in place of a build,
//! unless `RAVANA_RT_CACHE=0`. The title rehydrates its static world's
//! bottom levels from prebuilt archives each time an area streams in, the
//! same inputs each time, and each was a full build on the host. A
//! rehydrate's inputs, its geometries' descriptions and the bytes of their
//! indices and positions as the title holds them, make a key, read at the
//! call ([`prepare`]). A key the cache holds in memory is restored by a
//! deserializing copy from upload memory, weighed as a copy by the frame's
//! share; one it holds on disk only is read by a thread of its own for the
//! next time. A key built is kept: its build writes its compacted size, as
//! a build to be compacted does, a later call compacts it into a range of
//! its own and has the card write
//! its serialized size, a call after that serializes it into memory the
//! processor reads ([`settle`]), and as the list holding that copy is let
//! go after the card ran it, the bytes are checked and kept in memory and
//! written to Ravana's cache folder by that thread. Memory keeps
//! `RAVANA_RT_CACHE_MEMORY_MB` MiB, 512 unless set, or 128 on a PC of
//! 16 GiB or less, and the disk `RAVANA_RT_CACHE_MIB` MiB, 4,096 unless
//! set, the least lately used going first; at its start the thread reads
//! the folder and the newest files into memory, half of what memory
//! keeps. A serialized structure
//! holds the driver's matching identifier, which the device is asked about
//! before one is kept or restored: a driver change refuses them, and any
//! mismatch goes to a build as before, counted by why.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::Instant;

use ravana_core::switches::{Flag, Number, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_DRIVER_MATCHING_IDENTIFIER_COMPATIBLE_WITH_DEVICE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_SERIALIZE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_SERIALIZATION,
    D3D12_SERIALIZED_DATA_DRIVER_MATCHING_IDENTIFIER,
    D3D12_SERIALIZED_DATA_RAYTRACING_ACCELERATION_STRUCTURE, ID3D12GraphicsCommandList4,
};

use super::slabs::{self, Range};
use super::{Inputs, Job, Positions, Triangles, budget, cost, decode, shape_of, timing};
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer, Kind};

#[cfg(test)]
mod tests;

/// Whether built bottom levels are kept serialized and restored:
/// `RAVANA_RT_CACHE`, on unless 0.
static CACHE: Flag = Flag::new("RAVANA_RT_CACHE", Rule::OnUnlessZero);

/// The MiB the cache keeps on disk: `RAVANA_RT_CACHE_MIB`, [`DISK_MIB`]
/// unless set.
static DISK_LIMIT: Number = Number::new("RAVANA_RT_CACHE_MIB");

/// The MiB on disk unless set.
const DISK_MIB: u64 = 4096;

/// The bytes the cache keeps on disk at most, as the switch says.
fn disk_limit() -> u64 {
    DISK_LIMIT
        .get()
        .and_then(|mib| u64::try_from(mib).ok())
        .unwrap_or(DISK_MIB)
        .saturating_mul(1 << 20)
}

/// The MiB the cache keeps in memory: `RAVANA_RT_CACHE_MEMORY_MB`, the
/// PC's memory tier's unless set.
static MEMORY_LIMIT: Number = Number::new("RAVANA_RT_CACHE_MEMORY_MB");

/// The bytes the cache keeps in memory on a PC of `tier`, `asked` MiB when
/// set.
fn memory_most_for(tier: ravana_sys::memory::Tier, asked: Option<i64>) -> u64 {
    asked
        .and_then(|mib| u64::try_from(mib).ok())
        .unwrap_or(ravana_sys::memory::Tiered::of(tier).rt_cache_mib)
        .saturating_mul(1 << 20)
}

/// The bytes the cache keeps in memory, as the switch or the PC's memory
/// tier says.
fn memory_most() -> u64 {
    memory_most_for(ravana_sys::memory::tier(), MEMORY_LIMIT.get())
}

/// The bytes of a serialized structure, and of the inputs a key reads,
/// past which nothing is kept.
const MOST: u64 = 64 << 20;

/// What a key stands for: raise it whenever a build from the same inputs
/// would come out otherwise.
const VERSION: u32 = 1;

/// The bytes of a serialized structure's header.
const HEADER: usize = 56;

/// The structures a call compacts or serializes for the cache at most.
const A_CALL: usize = 16;

/// The keys read at calls kept at most before they are let go.
const PREPARED_KEPT: usize = 1 << 16;

/// The structures waiting to be serialized kept at most.
const WANTED_KEPT: usize = 4096;

/// The bytes of title memory a key reads at a time.
const PIECE: usize = 1 << 18;

/// The folder in the cache folder the structures lie in.
const FOLDER: &str = "structures";

/// The frames a structure waits for the card to write a size before it is
/// given up.
const PATIENCE: u64 = 600;

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread uses the cache; off for every other
    /// test, so none restores what another left.
    pub(super) static CACHE_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A key: the digest of a build's inputs.
pub(super) type Key = [u8; 32];

/// Why the cache did not serve or keep a structure, counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Why {
    /// The driver's matching identifier is not the device's.
    Driver,
    /// The serialized bytes do not hold together.
    Damaged,
    /// The title memory its inputs lie in did not read, or they pass
    /// [`MOST`].
    Unreadable,
    /// A geometry is built with more vertices than its count, which its
    /// key does not read.
    Widened,
    /// The serialized structure passes [`MOST`].
    Large,
    /// No room for its range or its upload.
    Room,
}

/// The reasons, in the order [`COUNTS`] keeps them after its own.
const WHYS: [Why; 6] = [
    Why::Driver,
    Why::Damaged,
    Why::Unreadable,
    Why::Widened,
    Why::Large,
    Why::Room,
];

/// Restored, serialized, written to disk, read from disk, then the
/// refusals in [`WHYS`]' order, since the start.
static COUNTS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// Where [`COUNTS`] counts structures restored.
const RESTORED: usize = 0;

/// Where it counts structures serialized and kept.
const SERIALIZED: usize = 1;

/// Where it counts files written.
const WRITTEN: usize = 2;

/// Where it counts files read.
const READ: usize = 3;

/// Where the refusals start.
const REFUSED: usize = 4;

/// The microseconds spent reading rehydrates' keys at their calls, since
/// the start.
static KEYING: AtomicU64 = AtomicU64::new(0);

/// Whether the cache is on: the switch, and in a test only on a thread
/// that asks for it.
pub(super) fn on() -> bool {
    #[cfg(test)]
    if !CACHE_TESTED.get() {
        return false;
    }
    CACHE.on()
}

/// Counts a refusal for `why`.
pub(super) fn refused(why: Why) {
    if let Some(place) = WHYS.iter().position(|&each| each == why) {
        COUNTS[REFUSED + place].fetch_add(1, Ordering::Relaxed);
    }
}

/// A serialized bottom level, checked.
#[derive(Debug)]
pub(super) struct Blob {
    /// Its bytes, header first.
    bytes: Box<[u8]>,
    /// The bytes the structure takes once restored.
    restored: u64,
}

impl Blob {
    /// `bytes` as a serialized bottom level the device takes: its header's
    /// sizes its own, no top level's pointers, and the driver's matching
    /// identifier one the device takes.
    ///
    /// # Errors
    ///
    /// [`Why::Damaged`] or [`Why::Driver`].
    pub(super) fn checked(bytes: Box<[u8]>) -> Result<Self, Why> {
        let word = |place: usize| {
            bytes
                .get(place..place + 8)
                .and_then(|word| <[u8; 8]>::try_from(word).ok())
                .map(u64::from_le_bytes)
        };
        let (Some(total), Some(restored), Some(pointers)) = (word(32), word(40), word(48)) else {
            return Err(Why::Damaged);
        };
        let len = u64::try_from(bytes.len()).unwrap_or(0);
        if total != len || restored == 0 || pointers != 0 || len > MOST {
            return Err(Why::Damaged);
        }
        if !matches_driver(&bytes) {
            return Err(Why::Driver);
        }
        Ok(Self { bytes, restored })
    }

    /// Its bytes.
    pub(super) fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The bytes of its serialized form.
    pub(super) fn len(&self) -> u64 {
        u64::try_from(self.bytes.len()).unwrap_or(u64::MAX)
    }

    /// The bytes the structure takes once restored.
    pub(super) const fn restored(&self) -> u64 {
        self.restored
    }
}

/// Whether the driver's matching identifier at the head of `bytes` is one
/// the device takes; never without a device answering DXR 1.1.
fn matches_driver(bytes: &[u8]) -> bool {
    let Some(device) = crate::rays::dxr_1_1() else {
        return false;
    };
    let Some(head) = bytes.get(..32) else {
        return false;
    };
    let mut identifier = D3D12_SERIALIZED_DATA_DRIVER_MATCHING_IDENTIFIER::default();
    let mut data4 = [0_u8; 8];
    data4.copy_from_slice(&head[8..16]);
    identifier.DriverOpaqueGUID = windows::core::GUID::from_values(
        u32::from_le_bytes([head[0], head[1], head[2], head[3]]),
        u16::from_le_bytes([head[4], head[5]]),
        u16::from_le_bytes([head[6], head[7]]),
        data4,
    );
    identifier
        .DriverOpaqueVersioningData
        .copy_from_slice(&head[16..32]);
    let answer = unsafe {
        device.CheckDriverMatchingIdentifier(
            D3D12_SERIALIZED_DATA_RAYTRACING_ACCELERATION_STRUCTURE,
            &raw const identifier,
        )
    };
    answer == D3D12_DRIVER_MATCHING_IDENTIFIER_COMPATIBLE_WITH_DEVICE
}

/// The structures kept in memory, the least lately used first out.
#[derive(Debug, Default)]
struct Memory {
    /// Each by key, with the tick it was last used at.
    blobs: HashMap<Key, (Arc<Blob>, u64)>,
    /// The keys by the tick they were last used at.
    order: BTreeMap<u64, Key>,
    /// Their bytes.
    bytes: u64,
    /// The last tick given.
    tick: u64,
}

impl Memory {
    /// The structure kept at `key`, its use noted.
    fn recall(&mut self, key: &Key) -> Option<Arc<Blob>> {
        self.tick += 1;
        let tick = self.tick;
        let (blob, used) = self.blobs.get_mut(key)?;
        self.order.remove(used);
        *used = tick;
        self.order.insert(tick, *key);
        Some(Arc::clone(blob))
    }

    /// Keeps `blob` at `key`, the least lately used let go past `most`
    /// bytes.
    fn remember(&mut self, key: Key, blob: Arc<Blob>, most: u64) {
        if self.blobs.contains_key(&key) {
            return;
        }
        self.tick += 1;
        self.bytes += blob.len();
        self.order.insert(self.tick, key);
        self.blobs.insert(key, (blob, self.tick));
        while self.bytes > most {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            if let Some((gone, _)) = self.blobs.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(gone.len());
            }
        }
    }
}

/// The structures kept in memory.
static MEMORY_KEPT: Mutex<Option<Memory>> = Mutex::new(None);

/// Runs `with` on the structures kept in memory.
fn memory<R>(with: impl FnOnce(&mut Memory) -> R) -> R {
    let mut kept = MEMORY_KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    with(kept.get_or_insert_with(Memory::default))
}

/// The files on disk, by key, with their bytes, and the keys being read.
#[derive(Debug, Default)]
struct Disk {
    /// Each file by key, with its bytes and the tick it was last used at.
    files: HashMap<Key, (u64, u64)>,
    /// The keys by the tick they were last used at.
    order: BTreeMap<u64, Key>,
    /// Their bytes.
    bytes: u64,
    /// The last tick given.
    tick: u64,
    /// The keys asked to be read and not read yet.
    reading: HashSet<Key>,
}

/// The files on disk, as the thread keeping them found and left them.
static DISK: Mutex<Option<Disk>> = Mutex::new(None);

/// Runs `with` on the files on disk.
fn disk<R>(with: impl FnOnce(&mut Disk) -> R) -> R {
    let mut kept = DISK.lock().unwrap_or_else(PoisonError::into_inner);
    with(kept.get_or_insert_with(Disk::default))
}

/// What the thread keeping the files does.
#[derive(Debug)]
enum Work {
    /// Writes a structure.
    Write(Key, Arc<Blob>),
    /// Reads a structure into memory.
    Read(Key),
    /// Notes a structure used.
    Used(Key),
}

/// The thread keeping the files, started the first time it is asked for;
/// none without a cache folder or a thread.
static THREAD: OnceLock<Option<Mutex<Sender<Work>>>> = OnceLock::new();

/// The thread keeping the files, started the first time; none without a
/// cache folder or a thread.
fn thread() -> Option<&'static Mutex<Sender<Work>>> {
    THREAD
        .get_or_init(|| {
            let folder = folder()?;
            let (send, receive) = channel();
            std::thread::Builder::new()
                .name("ravana-structures".into())
                .spawn(move || keep_files(&folder, &receive))
                .ok()?;
            Some(Mutex::new(send))
        })
        .as_ref()
}

/// Asks the thread keeping the files for `work`.
fn ask(work: Work) {
    if let Some(send) = thread() {
        let _ = send
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(work);
    }
}

/// The folder the files lie in, made when missing; a test process's own.
fn folder() -> Option<PathBuf> {
    let root = crate::pipeline::translation::cache_root()?;
    let folder = if cfg!(test) {
        root.join(format!("{FOLDER}-{}", std::process::id()))
    } else {
        root.join(FOLDER)
    };
    std::fs::create_dir_all(&folder).ok().map(|()| folder)
}

/// The thread keeping the files in `folder`: it finds them, reads the
/// newest into memory up to half of what memory keeps, then does what
/// `receive` asks until nothing more can be asked.
fn keep_files(folder: &Path, receive: &Receiver<Work>) {
    found(folder);
    let newest: Vec<Key> = disk(|disk| disk.order.values().rev().copied().collect());
    let most = memory_most();
    let mut read = 0;
    for key in newest {
        if read > most / 2 {
            break;
        }
        if let Some(blob) = read_file(folder, &key) {
            read += blob.len();
            memory(|memory| memory.remember(key, blob, most));
        }
    }
    while let Ok(work) = receive.recv() {
        match work {
            Work::Write(key, blob) => write_file(folder, key, &blob),
            Work::Read(key) => {
                if let Some(blob) = read_file(folder, &key) {
                    memory(|memory| memory.remember(key, blob, most));
                }
                disk(|disk| disk.reading.remove(&key));
            }
            Work::Used(key) => used_file(folder, &key),
        }
    }
}

/// The file of `key` in `folder`.
fn file_of(folder: &Path, key: &Key) -> PathBuf {
    let name = key
        .iter()
        .fold(String::with_capacity(64), |mut name, byte| {
            let _ = write!(name, "{byte:02x}");
            name
        });
    folder.join(format!("{name}.bin"))
}

/// The key a file's name tells; none for another file.
fn key_of_name(name: &str) -> Option<Key> {
    let hex = name.strip_suffix(".bin")?;
    if hex.len() != 64 {
        return None;
    }
    let mut key = [0_u8; 32];
    for (place, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(2 * place..2 * place + 2)?, 16).ok()?;
    }
    Some(key)
}

/// Notes the files in `folder`, by when they were last used, oldest first,
/// and removes those a write left part done.
fn found(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, Key, u64)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "part")
            {
                let _ = std::fs::remove_file(&path);
                return None;
            }
            let key = key_of_name(&entry.file_name().to_string_lossy())?;
            let meta = entry.metadata().ok()?;
            Some((meta.modified().ok()?, key, meta.len()))
        })
        .collect();
    files.sort_unstable();
    disk(|disk| {
        for (_, key, bytes) in files {
            disk.tick += 1;
            disk.files.insert(key, (bytes, disk.tick));
            disk.order.insert(disk.tick, key);
            disk.bytes += bytes;
        }
    });
}

/// The structure in the file of `key` in `folder`, checked, counted; a
/// file that does not read whole or check is removed, counted by why.
fn read_file(folder: &Path, key: &Key) -> Option<Arc<Blob>> {
    let path = file_of(folder, key);
    let bytes = std::fs::read(&path).ok()?;
    COUNTS[READ].fetch_add(1, Ordering::Relaxed);
    match Blob::checked(bytes.into_boxed_slice()) {
        Ok(blob) => Some(Arc::new(blob)),
        Err(why) => {
            refused(why);
            forget_file(folder, key);
            None
        }
    }
}

/// Removes the file of `key` in `folder` and its note.
fn forget_file(folder: &Path, key: &Key) {
    let _ = std::fs::remove_file(file_of(folder, key));
    disk(|disk| {
        if let Some((bytes, tick)) = disk.files.remove(key) {
            disk.order.remove(&tick);
            disk.bytes = disk.bytes.saturating_sub(bytes);
        }
    });
}

/// Writes `blob` as the file of `key` in `folder`, whole or not at all,
/// counted, then lets the least lately used files go past the disk's
/// limit.
fn write_file(folder: &Path, key: Key, blob: &Blob) {
    if disk(|disk| disk.files.contains_key(&key)) {
        return;
    }
    let path = file_of(folder, &key);
    let part = path.with_extension("part");
    if std::fs::write(&part, blob.bytes()).is_err() || std::fs::rename(&part, &path).is_err() {
        let _ = std::fs::remove_file(&part);
        return;
    }
    COUNTS[WRITTEN].fetch_add(1, Ordering::Relaxed);
    let limit = disk_limit();
    let gone: Vec<Key> = disk(|disk| {
        disk.tick += 1;
        disk.files.insert(key, (blob.len(), disk.tick));
        disk.order.insert(disk.tick, key);
        disk.bytes += blob.len();
        let mut gone = Vec::new();
        while disk.bytes > limit {
            let Some((_, oldest)) = disk.order.pop_first() else {
                break;
            };
            if let Some((bytes, _)) = disk.files.remove(&oldest) {
                disk.bytes = disk.bytes.saturating_sub(bytes);
                gone.push(oldest);
            }
        }
        gone
    });
    for key in gone {
        let _ = std::fs::remove_file(file_of(folder, &key));
    }
}

/// Notes the file of `key` in `folder` used now, on disk too.
fn used_file(folder: &Path, key: &Key) {
    let noted = disk(|disk| {
        let Some((_, tick)) = disk.files.get(key).copied() else {
            return false;
        };
        disk.order.remove(&tick);
        disk.tick += 1;
        let now = disk.tick;
        if let Some(file) = disk.files.get_mut(key) {
            file.1 = now;
        }
        disk.order.insert(now, *key);
        true
    });
    if noted
        && let Ok(file) = std::fs::File::options()
            .write(true)
            .open(file_of(folder, key))
    {
        let _ = file.set_modified(std::time::SystemTime::now());
    }
}

/// A rehydrate's key read at its call, and the structure memory holds for
/// it.
#[derive(Debug)]
struct Prepared {
    /// What tells the job it was read for apart from another at its
    /// address.
    told: u64,
    /// The key.
    key: Key,
    /// The structure kept for it in memory, if any.
    blob: Option<Arc<Blob>>,
}

/// The keys read at calls, by the title address of their job.
static PREPARED: Mutex<Option<HashMap<u64, Prepared>>> = Mutex::new(None);

/// Runs `with` on the keys read at calls.
fn prepared<R>(with: impl FnOnce(&mut HashMap<u64, Prepared>) -> R) -> R {
    let mut kept = PREPARED.lock().unwrap_or_else(PoisonError::into_inner);
    with(kept.get_or_insert_with(HashMap::new))
}

/// Reads the key of the rehydrate `job` at its call, with the structure
/// memory holds for it, and asks the thread keeping the files to read it
/// for the next time where only the disk holds it, the thread started the
/// first time; nothing with the cache off, or where its inputs do not
/// read, counted.
pub(super) fn prepare(job: &Job) {
    if !on() {
        return;
    }
    let _ = thread();
    let started = Instant::now();
    let key = key_of(job);
    let spent = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    KEYING.fetch_add(spent, Ordering::Relaxed);
    let Some(key) = key else {
        refused(Why::Unreadable);
        return;
    };
    let blob = memory(|memory| memory.recall(&key));
    if blob.is_none() {
        let read = disk(|disk| disk.files.contains_key(&key) && disk.reading.insert(key));
        if read {
            ask(Work::Read(key));
        }
    }
    let told = told(job);
    prepared(|prepared| {
        if prepared.len() >= PREPARED_KEPT {
            prepared.clear();
        }
        prepared.insert(job.destination, Prepared { told, key, blob });
    });
}

/// The bytes of the structure memory holds for `job`, read at its call,
/// which a copy restores in place of its build; none for another.
pub(super) fn restorable(job: &Job) -> Option<u64> {
    if !on() {
        return None;
    }
    let told = told(job);
    prepared(|prepared| {
        prepared
            .get(&job.destination)
            .filter(|one| one.told == told)
            .and_then(|one| one.blob.as_ref())
            .map(|blob| blob.len())
    })
}

/// The key read at the call of `job` and the structure memory held for it
/// then, taken; none for a job not read.
pub(super) fn taken(job: &Job) -> Option<(Key, Option<Arc<Blob>>)> {
    if !on() {
        return None;
    }
    let told = told(job);
    prepared(|prepared| {
        let one = prepared.remove(&job.destination)?;
        (one.told == told).then_some((one.key, one.blob))
    })
}

/// Whether `blob` may stand for a build whose geometries were `widened`
/// past their counts, which its key does not read, with the driver
/// taking it now; counted by why where not.
pub(super) fn usable(blob: &Blob, widened: bool) -> bool {
    let why = if widened {
        Why::Widened
    } else if matches_driver(blob.bytes()) {
        return true;
    } else {
        Why::Driver
    };
    refused(why);
    false
}

/// Counts a structure restored, its file noted used.
pub(super) fn restored(key: Key) {
    COUNTS[RESTORED].fetch_add(1, Ordering::Relaxed);
    ask(Work::Used(key));
}

/// What tells `job` apart from another at its address: its flags and its
/// geometries' descriptions and places, cheaply.
fn told(job: &Job) -> u64 {
    let mix = |key: u64, value: u64| (key ^ value).wrapping_mul(0x0100_0000_01b3);
    let mut told = [job.destination, u64::from(job.flags), job.span]
        .into_iter()
        .fold(0xcbf2_9ce4_8422_2325, mix);
    if let Ok(Inputs::Bottom(geometries)) = &job.inputs {
        for triangles in geometries {
            told = [
                u64::from(triangles.flags),
                u64::from(triangles.index_format),
                u64::from(triangles.vertex_format),
                u64::from(triangles.indices),
                u64::from(triangles.vertices),
                triangles.index_buffer,
                triangles.vertex_buffer,
                triangles.stride,
                u64::from(triangles.swap),
            ]
            .into_iter()
            .fold(told, mix);
        }
    }
    told
}

/// The key of the bottom level `job` builds: [`VERSION`], the host's
/// flags it is built with, the least memory among them where bottom levels
/// take it, and for each geometry its description, its transform's bytes
/// and the bytes of title memory its indices and positions lie in, as its
/// build reads them; none for another job, a format the host does not
/// build from, inputs past [`MOST`] or memory that does not read.
pub(super) fn key_of(job: &Job) -> Option<Key> {
    let Ok(Inputs::Bottom(geometries)) = &job.inputs else {
        return None;
    };
    let mut hasher = blake3::Hasher::new();
    hasher.update(&VERSION.to_le_bytes());
    hasher.update(&crate::rays::built_flags(job.flags, false).to_le_bytes());
    let mut read = 0_u64;
    let mut piece = Vec::new();
    for triangles in geometries {
        for word in [
            u64::from(triangles.flags),
            u64::from(triangles.index_format),
            u64::from(triangles.vertex_format),
            u64::from(triangles.indices),
            u64::from(triangles.vertices),
            triangles.stride,
            u64::from(triangles.swap),
        ] {
            hasher.update(&word.to_le_bytes());
        }
        hasher.update(&triangles.transform.unwrap_or([0; 48]));
        for (at, len) in title_reads(triangles)? {
            read = read.saturating_add(len);
            if read > MOST {
                return None;
            }
            hash_memory(&mut hasher, (at, len), &mut piece)?;
        }
    }
    Some(*hasher.finalize().as_bytes())
}

/// The bytes of title memory the build of `triangles` reads its indices
/// and positions from, as its geometry is made ready: each title address
/// and its bytes; none for a format the host does not build from or a
/// packed head that does not read.
fn title_reads(triangles: &Triangles) -> Option<Vec<(u64, u64)>> {
    let shape = shape_of(triangles).ok()?;
    let indices = if shape.index_bytes == 0 {
        0
    } else {
        triangles.indices / 3 * 3
    };
    let vertices = if shape.index_bytes != 0 && indices == 0 {
        0
    } else {
        triangles.vertices
    };
    let mut reads = Vec::with_capacity(2);
    if indices > 0 {
        let len = if shape.packed {
            decode::packed_len(triangles.index_buffer)?
        } else {
            u64::from(indices) * shape.index_bytes
        };
        reads.push((triangles.index_buffer, len));
    }
    if vertices > 0 {
        let between = u64::from(vertices - 1).checked_mul(triangles.stride)?;
        if shape.positions == Positions::Quantised {
            let head = triangles.vertex_buffer.checked_sub(decode::HEAD)?;
            reads.push((head, decode::HEAD + between + shape.vertex_bytes));
        } else {
            reads.push((triangles.vertex_buffer, between + shape.vertex_bytes));
        }
    }
    Some(reads)
}

/// Adds the `len` bytes of title memory at `at` to `hasher`, read a piece
/// at a time into `piece`, grown to [`PIECE`] at most as the reads ask;
/// none where they do not all read.
fn hash_memory(
    hasher: &mut blake3::Hasher,
    (at, len): (u64, u64),
    piece: &mut Vec<u8>,
) -> Option<()> {
    let wanted = usize::try_from(len).map_or(PIECE, |len| len.min(PIECE));
    if piece.len() < wanted {
        piece.resize(wanted, 0);
    }
    let mut done = 0_u64;
    while done < len {
        let step = usize::try_from((len - done).min(u64::try_from(piece.len()).ok()?)).ok()?;
        let place = usize::try_from(at.checked_add(done)?).ok()?;
        let into = piece.get_mut(..step)?;
        if !ravana_sys::safe::read(place, into) {
            return None;
        }
        hasher.update(into);
        done += u64::try_from(step).ok()?;
    }
    Some(())
}

/// The serialized size the card writes for a structure waiting to be
/// serialized, compacted, in memory the processor reads.
#[derive(Debug)]
pub(super) struct Sizes(Buffer);

// SAFETY: a D3D12 resource is free-threaded, and its bytes are written by
// the card alone and read by the processor without a lock.
unsafe impl Send for Sizes {}
// SAFETY: as above.
unsafe impl Sync for Sizes {}

impl Sizes {
    /// A buffer for the size on `host`, zeroed; none where none can be
    /// had.
    fn made(host: &Host) -> Option<Arc<Self>> {
        let buffer = factory::make(host, Kind::Shared, 256).filter(|buffer| buffer.cpu != 0)?;
        unsafe { std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu).write_bytes(0, 16) };
        Some(Arc::new(Self(buffer)))
    }

    /// The size the card wrote; 0 before it did.
    fn read(&self) -> u64 {
        unsafe { std::ptr::with_exposed_provenance::<u64>(self.0.cpu).read_volatile() }
    }
}

/// A structure built that the cache wants serialized, by its key.
#[derive(Debug)]
struct Wanted {
    /// Its key.
    key: Key,
    /// The range it was built in.
    built: Weak<Range>,
    /// Where the card writes its compacted size as its build ends.
    compacted_size: Arc<super::posted::Slot>,
    /// Where the card writes its serialized size once compacted, made as
    /// it is.
    sizes: Option<Arc<Sizes>>,
    /// The range it is compacted into, once a call did.
    compacted: Option<Arc<Range>>,
    /// Whether Ravana compacts it on its own, which then hands the cache
    /// its compaction ([`own_compacted`]).
    own: bool,
    /// The frame it was last asked of the card at.
    asked: u64,
}

/// The structures built that the cache wants serialized.
static WANTED: Mutex<Vec<Wanted>> = Mutex::new(Vec::new());

/// Notes the bottom level of `key` built in `built`, whose build writes its
/// compacted size into `compacted_size`, to be serialized at later calls,
/// from the compaction Ravana makes on its own where `own`; nothing where
/// memory or the disk holds `key` already.
pub(super) fn wanted(
    key: Key,
    built: &Arc<Range>,
    compacted_size: Arc<super::posted::Slot>,
    own: bool,
) {
    if memory(|memory| memory.blobs.contains_key(&key))
        || disk(|disk| disk.files.contains_key(&key))
    {
        return;
    }
    let mut wanted = WANTED.lock().unwrap_or_else(PoisonError::into_inner);
    if wanted.len() >= WANTED_KEPT {
        wanted.remove(0);
    }
    wanted.push(Wanted {
        key,
        built: Arc::downgrade(built),
        compacted_size,
        sizes: None,
        compacted: None,
        own,
        asked: crate::frames_begun(),
    });
}

/// Hands the cache `range`, which Ravana compacts the bottom level built
/// in `built` into on its own, for the cache to serialize it from there.
pub(super) fn own_compacted(built: &Arc<Range>, range: &Arc<Range>) {
    if !on() {
        return;
    }
    let mut wanted = WANTED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(one) = wanted
        .iter_mut()
        .find(|one| one.compacted.is_none() && std::ptr::eq(one.built.as_ptr(), Arc::as_ptr(built)))
    {
        one.compacted = Some(Arc::clone(range));
        one.asked = crate::frames_begun();
    }
}

/// What a call does for the structures waiting to be serialized.
#[derive(Debug, Default)]
struct Steps {
    /// Those whose compacted size the card wrote, Ravana not compacting
    /// them on its own: each built range compacted into a range of its own.
    compact: Vec<(Arc<Range>, Arc<Range>)>,
    /// Those compacted: their serialized size asked.
    measure: Vec<(Arc<Range>, Arc<Sizes>)>,
    /// Those whose serialized size the card wrote: serialized.
    serialize: Vec<(Key, Arc<Range>, u64)>,
}

impl Steps {
    /// How many structures it steps.
    fn len(&self) -> usize {
        self.measure.len() + self.serialize.len()
    }
}

/// Takes at most [`A_CALL`] steps of the structures waiting to be
/// serialized, letting go of those whose range went before they were
/// compacted, that waited past [`PATIENCE`] frames or whose sizes pass
/// [`MOST`], counted; ranges are taken on `host` for the compactions the
/// cache makes itself.
fn steps(host: &Host) -> Steps {
    let now = crate::frames_begun();
    let mut steps = Steps::default();
    let mut wanted = WANTED.lock().unwrap_or_else(PoisonError::into_inner);
    wanted.retain_mut(|one| {
        if steps.len() >= A_CALL {
            return true;
        }
        let waiting = now.saturating_sub(one.asked) <= PATIENCE;
        if let Some(compacted) = &one.compacted {
            return measured(host, one, Arc::clone(compacted), &mut steps).unwrap_or(waiting);
        }
        if one.own || one.built.strong_count() == 0 {
            return one.built.strong_count() > 0 && waiting;
        }
        let len = one.compacted_size.read();
        if len == 0 {
            return waiting;
        }
        if len > MOST {
            refused(Why::Large);
            return false;
        }
        let (Some(built), Some(range)) = (
            one.built.upgrade(),
            slabs::take(host, len.div_ceil(slabs::ALIGNMENT) * slabs::ALIGNMENT),
        ) else {
            refused(Why::Room);
            return false;
        };
        one.compacted = Some(Arc::clone(&range));
        steps.compact.push((built, Arc::clone(&range)));
        measured(host, one, range, &mut steps).unwrap_or(true)
    });
    steps
}

/// The step of `one`, compacted into `compacted`, added to `steps`: its
/// serialized size asked of the card where not yet, made on `host`, else
/// its serialization once the card wrote that size. Whether `one` waits
/// still; none while the card has not written the size asked.
fn measured(
    host: &Host,
    one: &mut Wanted,
    compacted: Arc<Range>,
    steps: &mut Steps,
) -> Option<bool> {
    let Some(sizes) = &one.sizes else {
        let Some(sizes) = Sizes::made(host) else {
            refused(Why::Room);
            return Some(false);
        };
        one.sizes = Some(Arc::clone(&sizes));
        one.asked = crate::frames_begun();
        steps.measure.push((compacted, sizes));
        return Some(true);
    };
    let len = sizes.read();
    if len == 0 {
        return None;
    }
    if len > MOST {
        refused(Why::Large);
        return Some(false);
    }
    steps.serialize.push((one.key, compacted, len));
    Some(false)
}

/// A structure being serialized into memory the processor reads, kept as
/// the list copying it is let go after the card ran it.
struct Serializing {
    /// Its key.
    key: Key,
    /// The memory it is serialized into, its header zeroed before.
    buffer: Buffer,
    /// Its serialized bytes.
    len: u64,
}

// SAFETY: a D3D12 resource is free-threaded, and its bytes are written by
// the card alone before the list holding this is let go.
unsafe impl Send for Serializing {}
// SAFETY: as above.
unsafe impl Sync for Serializing {}

impl Drop for Serializing {
    fn drop(&mut self) {
        let Ok(len) = usize::try_from(self.len) else {
            return;
        };
        let mut bytes = vec![0_u8; len].into_boxed_slice();
        unsafe {
            std::ptr::with_exposed_provenance::<u8>(self.buffer.cpu)
                .copy_to_nonoverlapping(bytes.as_mut_ptr(), len);
        };
        match Blob::checked(bytes) {
            Ok(blob) => {
                let blob = Arc::new(blob);
                COUNTS[SERIALIZED].fetch_add(1, Ordering::Relaxed);
                memory(|memory| memory.remember(self.key, Arc::clone(&blob), memory_most()));
                ask(Work::Write(self.key, blob));
            }
            Err(Why::Damaged) => {}
            Err(why) => refused(why),
        }
    }
}

/// Records on `list` of `host` the steps due for the structures waiting to
/// be serialized: each whose compacted size the card wrote compacted into
/// a range of its own, its serialized size asked of the card; each whose
/// serialized size it wrote serialized into memory the processor reads,
/// taken as the list is let go ([`Serializing`]); their estimates counted
/// against the frame's share and as the list's structure work.
pub(super) fn settle(host: &Host, list: &mut HostList) {
    if !on() {
        return;
    }
    let steps = steps(host);
    if steps.len() == 0 {
        return;
    }
    let Some(newest) = list.newest().cloned() else {
        return;
    };
    let list4: &ID3D12GraphicsCommandList4 = &newest;
    super::copy_wait(host, list4);
    for (built, range) in &steps.compact {
        unsafe {
            list4.CopyRaytracingAccelerationStructure(
                range.gpu(),
                built.gpu(),
                D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT,
            );
        };
        account(list, built.len());
        list.keep_alive(Arc::clone(built) as super::Kept);
        list.keep_alive(Arc::clone(range) as super::Kept);
    }
    if !steps.compact.is_empty() {
        super::copy_wait(host, list4);
    }
    for (range, sizes) in &steps.measure {
        let asked = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
            DestBuffer: sizes.0.gpu,
            InfoType: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_SERIALIZATION,
        };
        unsafe {
            list4
                .EmitRaytracingAccelerationStructurePostbuildInfo(&raw const asked, &[range.gpu()]);
        };
        list.keep_alive(Arc::clone(range) as super::Kept);
        list.keep_alive(Arc::clone(sizes) as super::Kept);
    }
    for (key, range, len) in steps.serialize {
        let Some(buffer) = factory::make(host, Kind::Shared, len).filter(|buffer| buffer.cpu != 0)
        else {
            refused(Why::Room);
            continue;
        };
        unsafe { std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu).write_bytes(0, HEADER) };
        unsafe {
            list4.CopyRaytracingAccelerationStructure(
                buffer.gpu,
                range.gpu(),
                D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_SERIALIZE,
            );
        };
        account(list, len);
        list.keep_alive(Arc::clone(&range) as super::Kept);
        list.keep_alive(Arc::new(Serializing { key, buffer, len }) as super::Kept);
    }
    super::copy_wait(host, list4);
}

/// Counts a copy of `bytes` against the frame's share and as `list`'s
/// structure work.
fn account(list: &mut HostList, bytes: u64) {
    budget::spend(cost::copy(bytes));
    list.add_structure_work(timing::learnt(cost::copy(bytes)), false);
}

/// The figures of the structures' line: restored, serialized, written,
/// read and the milliseconds spent reading keys, the refusals by why in
/// [`WHYS`]' order, and the bytes on disk and in memory.
pub(super) fn figures() -> ([u64; 5], [u64; 6], u64, u64) {
    let counts = COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed));
    let mut refusals = [0; 6];
    refusals.copy_from_slice(&counts[REFUSED..]);
    let on_disk = DISK
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map_or(0, |disk| disk.bytes);
    let in_memory = MEMORY_KEPT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map_or(0, |memory| memory.bytes);
    (
        [
            counts[RESTORED],
            counts[SERIALIZED],
            counts[WRITTEN],
            counts[READ],
            KEYING.load(Ordering::Relaxed) / 1000,
        ],
        refusals,
        on_disk,
        in_memory,
    )
}

/// Lets go of everything the cache keeps in memory and of the keys read,
/// for a test standing for a later session.
#[cfg(test)]
pub(super) fn forget_memory() {
    *MEMORY_KEPT.lock().unwrap_or_else(PoisonError::into_inner) = None;
    *PREPARED.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// Lets go of the structures waiting to be serialized, so a test's steps
/// take only its own.
#[cfg(test)]
pub(super) fn forget_wanted() {
    WANTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

/// Replaces the structure memory keeps at `key` by `change` of its bytes,
/// for a test standing for another driver or damage.
#[cfg(test)]
pub(super) fn changed_in_memory(key: &Key, change: impl FnOnce(&mut [u8])) {
    memory(|memory| {
        if let Some((blob, _)) = memory.blobs.get_mut(key) {
            let mut bytes = blob.bytes.clone();
            change(&mut bytes);
            *blob = Arc::new(Blob {
                bytes,
                restored: blob.restored,
            });
        }
    });
}
