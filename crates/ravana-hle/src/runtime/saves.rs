//! The game-save area (`XGameSave`): the user's saves, kept in Ravana's
//! data folder and never in the game folder. A provider is a folder per
//! user and service configuration; a container is one file in it holding
//! the container's exact name, display name and blobs, and a checksum. An
//! update is all or nothing, as on the console: the new file is written
//! aside and flushed, the previous one kept as the backup, and one rename
//! puts the new one in place. A damaged file falls back to its backup. The
//! asynchronous calls do their disk work on Ravana's threads. With
//! `RAVANA_SAVES` set, a run keeps its saves in that folder instead, so
//! test runs never touch the player's own.

use std::ffi::{OsString, c_char, c_void};
use std::io::Write as _;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, UNIX_EPOCH};

use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::core::PCWSTR;

use super::calls::{self, AsyncBlock, Payload};
use super::{
    Handles, Interface, Methods, Object, add_ref, c_string, identity, methods, missing, put, text,
    title, user,
};
use crate::com::{E_INVALIDARG, E_NOT_SUFFICIENT_BUFFER, Guid, S_OK};
use crate::vfs;

/// The area's provider.
const PROVIDER: Guid = Guid::new(
    0x704c_3f58,
    0xe629,
    0x4cc2,
    [0xb1, 0x97, 0x30, 0x51, 0x1b, 0x99, 0x6f, 0xe2],
);

/// The area's interface id.
const IID: Guid = Guid::new(
    0x1bff_f3af,
    0xf14a,
    0x40a3,
    [0x8e, 0x35, 0x9a, 0xda, 0x90, 0x65, 0x93, 0xf9],
);

/// `E_GS_INVALID_CONTAINER_NAME`.
const INVALID_CONTAINER_NAME: i32 = 0x8083_0001_u32.cast_signed();

/// `E_GS_NO_ACCESS`.
const NO_ACCESS: i32 = 0x8083_0002_u32.cast_signed();

/// `E_GS_OUT_OF_LOCAL_STORAGE`.
const OUT_OF_LOCAL_STORAGE: i32 = 0x8083_0003_u32.cast_signed();

/// `E_GS_UPDATE_TOO_BIG`.
const UPDATE_TOO_BIG: i32 = 0x8083_0005_u32.cast_signed();

/// `E_GS_QUOTA_EXCEEDED`.
const QUOTA_EXCEEDED: i32 = 0x8083_0006_u32.cast_signed();

/// `E_GS_PROVIDED_BUFFER_TOO_SMALL`.
const BUFFER_TOO_SMALL: i32 = 0x8083_0007_u32.cast_signed();

/// `E_GS_BLOB_NOT_FOUND`.
const BLOB_NOT_FOUND: i32 = 0x8083_0008_u32.cast_signed();

/// What the user's saves of a title may take.
const QUOTA: u64 = 256 << 20;

/// What one update may write.
const MAX_UPDATE: usize = 16 << 20;

/// A container file's first bytes: a name, then the format's version.
const MAGIC: [u8; 8] = *b"RVSAVE\0\x01";

/// The part of a container's file name taken from its name, at most.
const READABLE: usize = 64;

/// The size of one blob in a read's result: name, size, data.
const BLOB: usize = 24;

/// How many earlier versions of a container are kept.
const BACKUPS: usize = 3;

/// How often a rename the system refuses for a moment is tried.
const RENAME_TRIES: u32 = 20;

/// Every save operation, so none sees another's half-made file.
static SAVES: Mutex<()> = Mutex::new(());

/// Saves being written, counted, and woken as each is done.
static WRITING: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

/// The providers the game holds.
static PROVIDERS: Handles<Provider> = Handles::new();

/// The containers the game holds.
static CONTAINERS: Handles<Container> = Handles::new();

/// The updates the game holds.
static UPDATES: Handles<Mutex<Update>> = Handles::new();

/// The identity of provider openings.
static INITIALIZE: u8 = 0;

/// The identity of quota queries.
static QUOTA_QUERY: u8 = 0;

/// The identity of container deletions.
static DELETE: u8 = 0;

/// The identity of blob reads.
static READ: u8 = 0;

/// The identity of update submissions.
static SUBMIT: u8 = 0;

/// The save lock.
fn saves() -> MutexGuard<'static, ()> {
    SAVES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A lock, whether or not a panicking thread held it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A save being written, counted until dropped, so the game does not end
/// before it is on disk.
struct Writing;

impl Writing {
    /// Counts a write that is starting.
    fn start() -> Self {
        *lock(&WRITING.0) += 1;
        Self
    }
}

impl Drop for Writing {
    /// Counts the write done.
    fn drop(&mut self) {
        let mut count = lock(&WRITING.0);
        *count = count.saturating_sub(1);
        WRITING.1.notify_all();
    }
}

/// Waits up to `deadline` for every save being written; whether all are
/// done.
pub(super) fn settle(deadline: Duration) -> bool {
    let count = lock(&WRITING.0);
    let (count, _) = WRITING
        .1
        .wait_timeout_while(count, deadline, |count| *count > 0)
        .unwrap_or_else(PoisonError::into_inner);
    *count == 0
}

/// 64-bit FNV-1a of `bytes`, the same in every build.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// A container as kept on disk.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Saved {
    /// Its exact name.
    name: String,
    /// Its display name.
    display: String,
    /// Its blobs by name, sorted, with their data.
    blobs: Vec<(String, Vec<u8>)>,
}

/// Reads a container file's fields in order.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    /// The next `length` bytes.
    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(head)
    }

    /// The next little-endian `u32`.
    fn word(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    /// The next little-endian `u64`.
    fn long(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    /// The next length-prefixed string.
    fn string(&mut self) -> Option<String> {
        let length = usize::try_from(self.word()?).ok()?;
        String::from_utf8(self.take(length)?.to_vec()).ok()
    }
}

/// Appends `text`, prefixed with its length.
fn put_string(out: &mut Vec<u8>, text: &str) {
    out.extend_from_slice(&u32::try_from(text.len()).unwrap_or(u32::MAX).to_le_bytes());
    out.extend_from_slice(text.as_bytes());
}

impl Saved {
    /// The container's file: the magic, both names, the blob count, each
    /// blob's name and size, the blobs' data, then a checksum of it all.
    fn encode(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        put_string(&mut out, &self.name);
        put_string(&mut out, &self.display);
        let count = u32::try_from(self.blobs.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&count.to_le_bytes());
        for (name, data) in &self.blobs {
            put_string(&mut out, name);
            out.extend_from_slice(&u64::try_from(data.len()).unwrap_or(u64::MAX).to_le_bytes());
        }
        for (_, data) in &self.blobs {
            out.extend_from_slice(data);
        }
        let check = fnv(&out);
        out.extend_from_slice(&check.to_le_bytes());
        out
    }

    /// The container in `bytes`; `None` when they are damaged.
    fn decode(bytes: &[u8]) -> Option<Self> {
        let (body, check) = bytes.split_last_chunk::<8>()?;
        if fnv(body) != u64::from_le_bytes(*check) {
            return None;
        }
        let mut reader = Reader(body);
        if reader.take(MAGIC.len())? != MAGIC {
            return None;
        }
        let name = reader.string()?;
        let display = reader.string()?;
        let count = reader.word()?;
        let mut sizes = Vec::new();
        for _ in 0..count {
            let blob = reader.string()?;
            sizes.push((blob, usize::try_from(reader.long()?).ok()?));
        }
        let mut blobs = Vec::with_capacity(sizes.len());
        for (blob, size) in sizes {
            blobs.push((blob, reader.take(size)?.to_vec()));
        }
        reader.0.is_empty().then_some(Self {
            name,
            display,
            blobs,
        })
    }

    /// The blobs' total size.
    fn size(&self) -> u64 {
        self.blobs
            .iter()
            .map(|(_, data)| u64::try_from(data.len()).unwrap_or(u64::MAX))
            .sum()
    }
}

/// The path, without extension, of container `name`'s files under `root`:
/// its name made safe and short, then a hash of the exact name, so names
/// that differ only in case get files of their own.
fn stem(root: &Path, name: &str) -> PathBuf {
    let readable: String = name
        .chars()
        .take(READABLE)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    root.join(format!("{readable}~{:016x}", fnv(name.as_bytes())))
}

/// Earlier version `generation` (1 the newest) of the container at `stem`.
fn backup(stem: &Path, generation: usize) -> PathBuf {
    if generation <= 1 {
        stem.with_extension("bak")
    } else {
        stem.with_extension(format!("bak{generation}"))
    }
}

/// The container kept at `stem`: its file, or, when that is damaged, the
/// newest earlier version that reads; `None` when there is none.
fn load(stem: &Path) -> Option<Saved> {
    let file = stem.with_extension("save");
    match std::fs::read(&file) {
        Ok(bytes) => match Saved::decode(&bytes) {
            Some(saved) => return Some(saved),
            None => {
                tracing::warn!(target: "saves", file = %file.display(), "a save is damaged; an earlier version is read instead");
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(target: "saves", file = %file.display(), %error, "a save could not be read; an earlier version is read instead");
        }
    }
    (1..=BACKUPS).find_map(|generation| {
        let bytes = std::fs::read(backup(stem, generation)).ok()?;
        Saved::decode(&bytes)
    })
}

/// Renames `from` to `to`, replacing it, trying again for a moment while
/// another program, such as a virus scanner, holds the file.
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Err(error)
                if error.kind() == std::io::ErrorKind::PermissionDenied && tries < RENAME_TRIES =>
            {
                tries += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            result => return result,
        }
    }
}

/// Writes the container file `bytes` at `stem`, all or nothing: written
/// aside and flushed, the earlier versions moved down a generation and the
/// current file kept as the newest of them, then the new file put in place
/// by one rename. The current file is never touched before that rename.
fn store(stem: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let staged = stem.with_extension("new");
    let mut file = std::fs::File::create(&staged)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    let current = stem.with_extension("save");
    if current.exists() {
        for generation in (1..BACKUPS).rev() {
            let older = backup(stem, generation);
            if older.exists() {
                let _ = rename(&older, &backup(stem, generation + 1));
            }
        }
        let newest = backup(stem, 1);
        let _ = std::fs::remove_file(&newest);
        if let Err(error) = std::fs::hard_link(&current, &newest) {
            tracing::debug!(target: "saves", %error, "no earlier version kept of a save");
        }
    }
    rename(&staged, &current)
}

/// The containers under `root`, by name, with when each was last saved;
/// files an interrupted save left behind go.
fn containers(root: &Path) -> Vec<(Saved, i64)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        match path.extension().and_then(|extension| extension.to_str()) {
            Some("new") => {
                let _ = std::fs::remove_file(&path);
            }
            Some("save") => {
                if let Some(saved) = load(&path.with_extension("")) {
                    let modified = entry
                        .metadata()
                        .and_then(|metadata| metadata.modified())
                        .ok()
                        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                        .map_or(0, |since| {
                            i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
                        });
                    found.push((saved, modified));
                }
            }
            _ => {}
        }
    }
    found.sort_by(|first, second| first.0.name.cmp(&second.0.name));
    found
}

/// What the container files under `root` take.
fn used(root: &Path) -> u64 {
    std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "save")
        })
        .filter_map(|entry| entry.metadata().ok())
        .map(|metadata| metadata.len())
        .sum()
}

/// The free space on the disk holding `path`.
pub(super) fn disk_free(path: &Path) -> u64 {
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0_u64;
    match unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&raw mut free), None, None) } {
        Ok(()) => free,
        Err(_) => u64::MAX,
    }
}

/// What is left of the quota under `root`, or less when the disk is
/// fuller.
fn remaining(root: &Path) -> u64 {
    QUOTA.saturating_sub(used(root)).min(disk_free(root))
}

/// The game-save error for a failed file operation on `path`.
fn failure(path: &Path, error: &std::io::Error) -> i32 {
    tracing::warn!(target: "saves", path = %path.display(), %error, "a save operation failed");
    if error.kind() == std::io::ErrorKind::StorageFull {
        OUT_OF_LOCAL_STORAGE
    } else {
        NO_ACCESS
    }
}

/// Whether `name` is a valid container name: a path part of letters,
/// digits, `_` and `/`, then a file part of letters, digits, `_`, `.` and
/// `-` that is not empty, holds no `..` and does not end in `.`; 256
/// characters at most.
fn valid_container(name: &str) -> bool {
    let (path, file) = name.rsplit_once('/').unwrap_or(("", name));
    name.len() <= 256
        && path
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'/')
        && !file.is_empty()
        && !file.ends_with('.')
        && !file.contains("..")
        && file
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

/// The folder all saves go under: `asked`, the `RAVANA_SAVES` of the run,
/// when it names one, else `saves` in Ravana's data folder `data`.
fn saves_root(asked: Option<OsString>, data: &Path) -> PathBuf {
    asked
        .filter(|folder| !folder.is_empty())
        .map_or_else(|| data.join("saves"), PathBuf::from)
}

/// A provider: the folder of one configuration's containers.
#[derive(Debug)]
struct Provider {
    /// The folder.
    root: PathBuf,
}

impl Provider {
    /// The user's provider for `configuration` (a service configuration
    /// id; none is `default`), its folder made if need be.
    fn open(configuration: Option<&str>) -> Result<Self, i32> {
        let data = vfs::data_folder().ok_or(NO_ACCESS)?;
        let title = title::title().ok_or(NO_ACCESS)?;
        let configuration = configuration
            .filter(|id| !id.is_empty())
            .unwrap_or("default");
        let folder: String = configuration
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let root = saves_root(std::env::var_os("RAVANA_SAVES"), &data)
            .join(format!("{title:08X}"))
            .join(format!("{:016X}", user::XUID))
            .join(folder);
        if let Err(error) =
            ravana_core::guard::create_dir_guarded(&root, vfs::game_folder().as_deref())
        {
            tracing::warn!(target: "saves", root = %root.display(), %error, "no folder for game saves");
            return Err(NO_ACCESS);
        }
        tracing::info!(target: "saves", root = %root.display(), "game saves opened");
        Ok(Self { root })
    }
}

/// A container the game opened.
#[derive(Debug)]
struct Container {
    /// Its provider's folder.
    root: PathBuf,
    /// Its exact name.
    name: String,
}

impl Container {
    /// The container as saved; `None` while it has never been saved.
    fn saved(&self) -> Option<Saved> {
        load(&stem(&self.root, &self.name)).filter(|saved| saved.name == self.name)
    }

    /// The named blobs (every blob for `None`), in the order asked.
    fn read(&self, names: Option<Vec<String>>) -> Result<Vec<(String, Vec<u8>)>, i32> {
        let saved = {
            let _saves = saves();
            self.saved().ok_or(BLOB_NOT_FOUND)?
        };
        let Some(names) = names else {
            return Ok(saved.blobs);
        };
        names
            .into_iter()
            .map(|name| {
                let data = saved
                    .blobs
                    .iter()
                    .find(|(blob, _)| *blob == name)
                    .ok_or(BLOB_NOT_FOUND)?;
                Ok((name, data.1.clone()))
            })
            .collect()
    }
}

/// An update being made to a container.
#[derive(Debug, Clone)]
struct Update {
    /// The container's provider folder.
    root: PathBuf,
    /// The container's exact name.
    name: String,
    /// The new display name, if any.
    display: Option<String>,
    /// Blob writes (`Some`) and deletions (`None`), in order.
    changes: Vec<(String, Option<Vec<u8>>)>,
    /// The bytes written so far.
    written: usize,
}

impl Update {
    /// Applies the update as one new file of its container.
    fn submit(&self) -> i32 {
        let _saves = saves();
        let stem = stem(&self.root, &self.name);
        let mut saved = load(&stem)
            .filter(|saved| saved.name == self.name)
            .unwrap_or_else(|| Saved {
                name: self.name.clone(),
                ..Saved::default()
            });
        for (blob, data) in &self.changes {
            saved.blobs.retain(|(name, _)| name != blob);
            if let Some(data) = data {
                saved.blobs.push((blob.clone(), data.clone()));
            }
        }
        saved.blobs.sort_by(|first, second| first.0.cmp(&second.0));
        if let Some(display) = &self.display {
            saved.display.clone_from(display);
        }
        let bytes = saved.encode();
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let current =
            std::fs::metadata(stem.with_extension("save")).map_or(0, |metadata| metadata.len());
        if used(&self.root)
            .saturating_sub(current)
            .saturating_add(size)
            > QUOTA
        {
            return QUOTA_EXCEEDED;
        }
        if size > disk_free(&self.root) {
            return OUT_OF_LOCAL_STORAGE;
        }
        match store(&stem, &bytes) {
            Ok(()) => {
                let blobs: Vec<&str> = self.changes.iter().map(|(blob, _)| blob.as_str()).collect();
                tracing::info!(target: "saves", container = self.name, ?blobs, bytes = size, "the game saved");
                S_OK
            }
            Err(error) => failure(&stem, &error),
        }
    }
}

/// Deletes container `name` under `root` with its earlier versions.
fn delete(root: &Path, name: &str) -> i32 {
    let _saves = saves();
    let stem = stem(root, name);
    let current = stem.with_extension("save");
    match std::fs::remove_file(&current) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return failure(&current, &error);
        }
        _ => {}
    }
    let _ = std::fs::remove_file(stem.with_extension("new"));
    for generation in 1..=BACKUPS {
        let _ = std::fs::remove_file(backup(&stem, generation));
    }
    tracing::info!(target: "saves", container = name, "the game deleted a save");
    S_OK
}

/// Blobs as the game reads them: the blob array, then each name with its
/// NUL and the blob's data, pointers being `base` plus offsets.
fn layout(blobs: &[(String, Vec<u8>)], base: u64) -> Vec<u8> {
    let mut out = vec![0_u8; blobs.len() * BLOB];
    let mut places = Vec::with_capacity(blobs.len());
    for (name, data) in blobs {
        let name_at = base + u64::try_from(out.len()).unwrap_or(0);
        out.extend_from_slice(name.as_bytes());
        out.push(0);
        let data_at = base + u64::try_from(out.len()).unwrap_or(0);
        out.extend_from_slice(data);
        places.push((
            name_at,
            u32::try_from(data.len()).unwrap_or(u32::MAX),
            data_at,
        ));
    }
    for (entry, (name_at, size, data_at)) in out.as_chunks_mut::<BLOB>().0.iter_mut().zip(places) {
        entry[..8].copy_from_slice(&name_at.to_le_bytes());
        entry[8..12].copy_from_slice(&size.to_le_bytes());
        entry[16..].copy_from_slice(&data_at.to_le_bytes());
    }
    out
}

/// The `count` names the game passes, or `None` for every blob.
///
/// # Safety
///
/// `names` is null or `count` strings.
unsafe fn names(names: *const *const c_char, count: u32) -> Option<Vec<String>> {
    if names.is_null() {
        return None;
    }
    let count = usize::try_from(count).unwrap_or(0);
    let names = unsafe { std::slice::from_raw_parts(names, count) };
    Some(
        names
            .iter()
            .map(|&name| unsafe { text(name) }.unwrap_or_default())
            .collect(),
    )
}

/// `XGameSaveContainerInfo`.
#[repr(C)]
#[derive(Debug)]
struct ContainerInfo {
    /// The name.
    name: *const c_char,
    /// The display name.
    display: *const c_char,
    /// How many blobs it has.
    blob_count: u32,
    /// Their total size.
    total_size: u64,
    /// When it was last saved, in seconds since 1970.
    last_modified: i64,
    /// Whether it waits for a cloud sync: never offline.
    needs_sync: bool,
}

/// `XGameSaveBlobInfo`.
#[repr(C)]
#[derive(Debug)]
struct BlobInfo {
    /// The name.
    name: *const c_char,
    /// The size.
    size: u32,
}

/// The game's callback for each container: `(info, context)`, false to
/// stop.
type ContainerCallback = unsafe extern "system" fn(*const ContainerInfo, *mut c_void) -> u8;

/// The game's callback for each blob: `(info, context)`, false to stop.
type BlobCallback = unsafe extern "system" fn(*const BlobInfo, *mut c_void) -> u8;

/// Tells `callback` of each container under `root` that `keep` accepts,
/// until it says stop; never under the save lock, as it may call back.
fn report(
    root: &Path,
    keep: impl Fn(&str) -> bool,
    context: *mut c_void,
    callback: ContainerCallback,
) {
    let found = {
        let _saves = saves();
        containers(root)
    };
    for (saved, modified) in found.into_iter().filter(|(saved, _)| keep(&saved.name)) {
        let name = c_string(&saved.name);
        let display = c_string(&saved.display);
        let info = ContainerInfo {
            name: name.as_ptr(),
            display: display.as_ptr(),
            blob_count: u32::try_from(saved.blobs.len()).unwrap_or(u32::MAX),
            total_size: saved.size(),
            last_modified: modified,
            needs_sync: false,
        };
        if unsafe { callback(&raw const info, context) } == 0 {
            break;
        }
    }
}

/// `XGameSaveInitializeProviderAsync(user, configuration, sync on demand,
/// block)`.
///
/// # Safety
///
/// `configuration` is null or a NUL-terminated string; `block` is null or
/// an async block.
unsafe extern "system" fn initialize_async(
    _this: *const Object,
    _user: *const c_void,
    configuration: *const c_char,
    _sync_on_demand: u8,
    block: *mut AsyncBlock,
) -> i32 {
    let configuration = unsafe { text(configuration) };
    calls::defer(block, identity(&INITIALIZE), move || {
        let provider = Provider::open(configuration.as_deref())?;
        Ok(calls::payload(&PROVIDERS.add(provider)))
    })
}

/// `XGameSaveInitializeProviderResult(block, provider out)`.
///
/// # Safety
///
/// `block` is null or an async block; `out` is null or room for a handle.
unsafe extern "system" fn initialize_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { calls::take(block, identity(&INITIALIZE), out) }
}

/// `XGameSaveCloseProvider(provider)`.
extern "system" fn close_provider(_this: *const Object, provider: *mut c_void) {
    PROVIDERS.remove(provider);
}

/// `XGameSaveGetRemainingQuotaAsync(provider, block)`.
///
/// # Safety
///
/// `block` is null or an async block.
unsafe extern "system" fn quota_async(
    _this: *const Object,
    provider: *mut c_void,
    block: *mut AsyncBlock,
) -> i32 {
    let Some(provider) = PROVIDERS.get(provider) else {
        return E_INVALIDARG;
    };
    calls::defer(block, identity(&QUOTA_QUERY), move || {
        let left = {
            let _saves = saves();
            remaining(&provider.root)
        };
        Ok(calls::payload(&i64::try_from(left).unwrap_or(i64::MAX)))
    })
}

/// `XGameSaveGetRemainingQuotaResult(block, quota out)`.
///
/// # Safety
///
/// `block` is null or an async block; `out` is null or room for a size.
unsafe extern "system" fn quota_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut i64,
) -> i32 {
    unsafe { calls::take(block, identity(&QUOTA_QUERY), out) }
}

/// `XGameSaveDeleteContainerAsync(provider, name, block)`.
///
/// # Safety
///
/// `name` is null or a NUL-terminated string; `block` is null or an async
/// block.
unsafe extern "system" fn delete_async(
    _this: *const Object,
    provider: *mut c_void,
    name: *const c_char,
    block: *mut AsyncBlock,
) -> i32 {
    let (Some(provider), Some(name)) = (PROVIDERS.get(provider), unsafe { text(name) }) else {
        return E_INVALIDARG;
    };
    if !valid_container(&name) {
        return INVALID_CONTAINER_NAME;
    }
    let writing = Writing::start();
    calls::defer(block, identity(&DELETE), move || {
        let _writing = writing;
        let status = delete(&provider.root, &name);
        if status < 0 {
            Err(status)
        } else {
            Ok(Payload::default())
        }
    })
}

/// `XGameSaveDeleteContainerResult(block)`.
///
/// # Safety
///
/// `block` is null or an async block.
unsafe extern "system" fn delete_result(_this: *const Object, block: *mut AsyncBlock) -> i32 {
    unsafe { calls::take(block, identity(&DELETE), std::ptr::null_mut::<()>()) }
}

/// `XGameSaveGetContainerInfo(provider, name, context, callback)`: the
/// callback hears of the container if it exists.
///
/// # Safety
///
/// `name` is null or a NUL-terminated string.
unsafe extern "system" fn container_info(
    _this: *const Object,
    provider: *mut c_void,
    name: *const c_char,
    context: *mut c_void,
    callback: Option<ContainerCallback>,
) -> i32 {
    let (Some(provider), Some(name), Some(callback)) =
        (PROVIDERS.get(provider), unsafe { text(name) }, callback)
    else {
        return E_INVALIDARG;
    };
    if !valid_container(&name) {
        return INVALID_CONTAINER_NAME;
    }
    report(&provider.root, |found| found == name, context, callback);
    S_OK
}

/// `XGameSaveEnumerateContainerInfo(provider, context, callback)`.
extern "system" fn enumerate_containers(
    _this: *const Object,
    provider: *mut c_void,
    context: *mut c_void,
    callback: Option<ContainerCallback>,
) -> i32 {
    let (Some(provider), Some(callback)) = (PROVIDERS.get(provider), callback) else {
        return E_INVALIDARG;
    };
    report(&provider.root, |_| true, context, callback);
    S_OK
}

/// `XGameSaveCreateContainer(provider, name, container out)`: the container
/// is saved once an update to it is.
///
/// # Safety
///
/// `name` is null or a NUL-terminated string; `out` is null or room for a
/// handle.
unsafe extern "system" fn create_container(
    _this: *const Object,
    provider: *mut c_void,
    name: *const c_char,
    out: *mut *mut c_void,
) -> i32 {
    let (Some(provider), Some(name)) = (PROVIDERS.get(provider), unsafe { text(name) }) else {
        return E_INVALIDARG;
    };
    if !valid_container(&name) {
        return INVALID_CONTAINER_NAME;
    }
    let container = Container {
        root: provider.root.clone(),
        name,
    };
    unsafe { put(out, CONTAINERS.add(container)) }
}

/// `XGameSaveCloseContainer(container)`.
extern "system" fn close_container(_this: *const Object, container: *mut c_void) {
    CONTAINERS.remove(container);
}

/// `XGameSaveEnumerateBlobInfoByName(container, prefix, context,
/// callback)`: every blob for no prefix.
///
/// # Safety
///
/// `prefix` is null or a NUL-terminated string.
unsafe extern "system" fn enumerate_blobs(
    _this: *const Object,
    container: *mut c_void,
    prefix: *const c_char,
    context: *mut c_void,
    callback: Option<BlobCallback>,
) -> i32 {
    let (Some(container), Some(callback)) = (CONTAINERS.get(container), callback) else {
        return E_INVALIDARG;
    };
    let prefix = unsafe { text(prefix) }.unwrap_or_default();
    let blobs = {
        let _saves = saves();
        container.saved().map_or_else(Vec::new, |saved| saved.blobs)
    };
    for (name, data) in blobs.iter().filter(|(name, _)| name.starts_with(&prefix)) {
        let name = c_string(name);
        let info = BlobInfo {
            name: name.as_ptr(),
            size: u32::try_from(data.len()).unwrap_or(u32::MAX),
        };
        if unsafe { callback(&raw const info, context) } == 0 {
            break;
        }
    }
    S_OK
}

/// `XGameSaveReadBlobData(container, names, count in and out, size,
/// blobs out)`.
///
/// # Safety
///
/// `names` is null or `*count` strings; `count` is null or a count; `out`
/// is null or `size` bytes.
unsafe extern "system" fn read_blobs(
    _this: *const Object,
    container: *mut c_void,
    blob_names: *const *const c_char,
    count: *mut u32,
    size: usize,
    out: *mut u8,
) -> i32 {
    let Some(container) = CONTAINERS.get(container) else {
        return E_INVALIDARG;
    };
    let wanted = if count.is_null() {
        0
    } else {
        unsafe { count.read_unaligned() }
    };
    let blobs = match container.read(unsafe { names(blob_names, wanted) }) {
        Ok(blobs) => blobs,
        Err(failure) => return failure,
    };
    let bytes = layout(&blobs, u64::try_from(out.addr()).unwrap_or(0));
    if out.is_null() || size < bytes.len() {
        return BUFFER_TOO_SMALL;
    }
    unsafe { out.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
    unsafe { put(count, u32::try_from(blobs.len()).unwrap_or(u32::MAX)) }
}

/// `XGameSaveReadBlobDataAsync(container, names, count, block)`: the result
/// holds the blobs with pointers as offsets, made whole when taken.
///
/// # Safety
///
/// `names` is null or `count` strings; `block` is null or an async block.
unsafe extern "system" fn read_async(
    _this: *const Object,
    container: *mut c_void,
    blob_names: *const *const c_char,
    count: u32,
    block: *mut AsyncBlock,
) -> i32 {
    let Some(container) = CONTAINERS.get(container) else {
        return E_INVALIDARG;
    };
    let wanted = unsafe { names(blob_names, count) };
    calls::defer(block, identity(&READ), move || {
        let blobs = container.read(wanted)?;
        Ok(calls::bytes(&layout(&blobs, 0)))
    })
}

/// The little-endian word at `at`.
///
/// # Safety
///
/// `at` is eight readable bytes.
unsafe fn read_word(at: *const u8) -> u64 {
    u64::from_le_bytes(unsafe { at.cast::<[u8; 8]>().read() })
}

/// `XGameSaveReadBlobDataResult(block, size, blobs out, count out)`. A
/// buffer too small leaves the result for another try.
///
/// # Safety
///
/// `block` is null or an async block; `out` is null or `size` bytes;
/// `count` is null or room for a count.
unsafe extern "system" fn read_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    size: usize,
    out: *mut u8,
    count: *mut u32,
) -> i32 {
    let mut used = 0;
    let identity = std::ptr::without_provenance(identity(&READ));
    let status = unsafe {
        calls::result(
            std::ptr::null(),
            block,
            identity,
            size,
            out.cast(),
            &raw mut used,
        )
    };
    if status == E_NOT_SUFFICIENT_BUFFER {
        return BUFFER_TOO_SMALL;
    }
    if status < 0 {
        return status;
    }
    let base = u64::try_from(out.addr()).unwrap_or(0);
    let blobs = if used < BLOB {
        0
    } else {
        usize::try_from(unsafe { read_word(out) }).unwrap_or(0) / BLOB
    };
    for index in 0..blobs {
        for field in [0, 16] {
            let word = out.wrapping_add(index * BLOB + field);
            let offset = unsafe { read_word(word) };
            unsafe { word.cast::<[u8; 8]>().write((base + offset).to_le_bytes()) };
        }
    }
    unsafe { put(count, u32::try_from(blobs).unwrap_or(u32::MAX)) }
}

/// `XGameSaveCreateUpdate(container, display name, update out)`.
///
/// # Safety
///
/// `display` is null or a NUL-terminated string; `out` is null or room for
/// a handle.
unsafe extern "system" fn create_update(
    _this: *const Object,
    container: *mut c_void,
    display: *const c_char,
    out: *mut *mut c_void,
) -> i32 {
    let Some(container) = CONTAINERS.get(container) else {
        return E_INVALIDARG;
    };
    let update = Update {
        root: container.root.clone(),
        name: container.name.clone(),
        display: unsafe { text(display) },
        changes: Vec::new(),
        written: 0,
    };
    unsafe { put(out, UPDATES.add(Mutex::new(update))) }
}

/// `XGameSaveCloseUpdate(update)`.
extern "system" fn close_update(_this: *const Object, update: *mut c_void) {
    UPDATES.remove(update);
}

/// `XGameSaveSubmitBlobWrite(update, name, data, size)`.
///
/// # Safety
///
/// `name` is null or a NUL-terminated string; `data` is null or `size`
/// bytes.
unsafe extern "system" fn write_blob(
    _this: *const Object,
    update: *mut c_void,
    name: *const c_char,
    data: *const u8,
    size: usize,
) -> i32 {
    let (Some(update), Some(name)) = (UPDATES.get(update), unsafe { text(name) }) else {
        return E_INVALIDARG;
    };
    if name.is_empty() || (data.is_null() && size > 0) {
        return E_INVALIDARG;
    }
    let mut update = lock(&update);
    if update.written.saturating_add(size) > MAX_UPDATE {
        return UPDATE_TOO_BIG;
    }
    let bytes = if size == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(data, size) }.to_vec()
    };
    update.written += size;
    update.changes.push((name, Some(bytes)));
    S_OK
}

/// `XGameSaveSubmitUpdateAsync(update, block)`: the update as it stands is
/// saved; the game may close it at once.
///
/// # Safety
///
/// `block` is null or an async block.
unsafe extern "system" fn submit_async(
    _this: *const Object,
    update: *mut c_void,
    block: *mut AsyncBlock,
) -> i32 {
    let Some(update) = UPDATES.get(update) else {
        return E_INVALIDARG;
    };
    let update = lock(&update).clone();
    let writing = Writing::start();
    calls::defer(block, identity(&SUBMIT), move || {
        let _writing = writing;
        let status = update.submit();
        if status < 0 {
            Err(status)
        } else {
            Ok(Payload::default())
        }
    })
}

/// `XGameSaveSubmitUpdateResult(block)`.
///
/// # Safety
///
/// `block` is null or an async block.
unsafe extern "system" fn submit_result(_this: *const Object, block: *mut AsyncBlock) -> i32 {
    unsafe { calls::take(block, identity(&SUBMIT), std::ptr::null_mut::<()>()) }
}

/// The area's methods.
static METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    missing::<3> as *const (),
    initialize_async as *const (),
    initialize_result as *const (),
    close_provider as *const (),
    missing::<7> as *const (),
    quota_async as *const (),
    quota_result as *const (),
    missing::<10> as *const (),
    delete_async as *const (),
    delete_result as *const (),
    container_info as *const (),
    enumerate_containers as *const (),
    missing::<15> as *const (),
    create_container as *const (),
    close_container as *const (),
    missing::<18> as *const (),
    enumerate_blobs as *const (),
    read_blobs as *const (),
    read_async as *const (),
    read_result as *const (),
    create_update as *const (),
    close_update as *const (),
    write_blob as *const (),
    missing::<26> as *const (),
    missing::<27> as *const (),
    submit_async as *const (),
    submit_result as *const (),
]);

/// The area's object.
static OBJECT: Object = Object::new("game saves", &METHODS);

/// The area's interfaces.
pub(super) static INTERFACES: &[Interface] = &[(PROVIDER, IID, &OBJECT)];

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use super::super::calls::{self, AsyncBlock};
    use super::{
        BLOB_NOT_FOUND, BUFFER_TOO_SMALL, BlobInfo, CONTAINERS, ContainerInfo,
        INVALID_CONTAINER_NAME, PROVIDERS, Provider, Saved, backup, close_container,
        close_provider, close_update, container_info, create_container, create_update,
        enumerate_blobs, enumerate_containers, load, read_async, read_blobs, read_result,
        saves_root, stem, store, submit_async, submit_result, valid_container, write_blob,
    };
    use crate::com::S_OK;

    /// A container of two blobs.
    fn sample() -> Saved {
        Saved {
            name: "slot/One".into(),
            display: "One".into(),
            blobs: vec![("a".into(), vec![1, 2, 3]), ("b".into(), Vec::new())],
        }
    }

    /// `RAVANA_SAVES` names the folder saves go under; unset or empty, they
    /// go under the data folder's `saves`.
    #[test]
    fn saves_go_where_the_run_asks() {
        let data = std::path::Path::new(r"C:\data");
        assert_eq!(saves_root(None, data), data.join("saves"));
        assert_eq!(saves_root(Some("".into()), data), data.join("saves"));
        assert_eq!(
            saves_root(Some(r"D:\test-saves\fresh".into()), data),
            std::path::PathBuf::from(r"D:\test-saves\fresh")
        );
    }

    /// Files round-trip; a damaged file falls back to its backup.
    #[test]
    fn files_round_trip() {
        let saved = sample();
        let bytes = saved.encode();
        assert_eq!(Saved::decode(&bytes), Some(saved.clone()));
        let mut damaged = bytes.clone();
        damaged[12] ^= 1;
        assert_eq!(Saved::decode(&damaged), None);
        let folder = tempfile::tempdir().unwrap();
        let stem = stem(folder.path(), &saved.name);
        assert_ne!(stem, super::stem(folder.path(), "slot/one"));
        store(&stem, &bytes).unwrap();
        let newer = Saved {
            display: "Two".into(),
            ..saved.clone()
        };
        store(&stem, &newer.encode()).unwrap();
        assert_eq!(load(&stem), Some(newer));
        std::fs::write(stem.with_extension("save"), &damaged).unwrap();
        assert_eq!(load(&stem), Some(saved));
    }

    /// Each save keeps the three before it; damaged files fall back to the
    /// newest earlier version that reads.
    #[test]
    fn earlier_versions_are_kept() {
        let folder = tempfile::tempdir().unwrap();
        let stem = stem(folder.path(), "slot");
        let version = |number: u8| Saved {
            name: "slot".into(),
            display: String::new(),
            blobs: vec![("data".into(), vec![number])],
        };
        for number in 1..=5 {
            store(&stem, &version(number).encode()).unwrap();
        }
        assert_eq!(load(&stem), Some(version(5)));
        for (generation, number) in [(1, 4), (2, 3), (3, 2)] {
            let bytes = std::fs::read(backup(&stem, generation)).unwrap();
            assert_eq!(Saved::decode(&bytes), Some(version(number)));
        }
        assert!(!backup(&stem, 4).exists());
        std::fs::write(stem.with_extension("save"), b"broken").unwrap();
        std::fs::write(backup(&stem, 1), b"broken").unwrap();
        assert_eq!(load(&stem), Some(version(3)));
    }

    /// Container names follow the console's rules.
    #[test]
    fn container_names() {
        assert!(valid_container("profile/slot_1.sav"));
        assert!(!valid_container("slot."));
        assert!(!valid_container("a..b"));
        assert!(!valid_container("bad name"));
        assert!(!valid_container(""));
    }

    /// Counts the containers and blobs reported, never stopping.
    unsafe extern "system" fn count(_info: *const ContainerInfo, context: *mut c_void) -> u8 {
        unsafe { *context.cast::<u32>() += 1 };
        1
    }

    /// Counts the blobs reported.
    unsafe extern "system" fn count_blob(_info: *const BlobInfo, context: *mut c_void) -> u8 {
        unsafe { *context.cast::<u32>() += 1 };
        1
    }

    /// Waits for the call on `block` and returns its status.
    fn wait(block: *mut AsyncBlock) -> i32 {
        unsafe { calls::status(std::ptr::null(), block, 1) }
    }

    /// A provider over `folder` with the container `slot1`, saved with one
    /// blob of 40 sevens: the provider and container handles.
    fn saved_slot(folder: &std::path::Path) -> (*mut c_void, *mut c_void) {
        let this = std::ptr::null();
        let provider = PROVIDERS.add(Provider {
            root: folder.to_path_buf(),
        });
        let mut container = std::ptr::null_mut();
        let name = c"slot1".as_ptr();
        assert_eq!(
            unsafe { create_container(this, provider, name, &raw mut container) },
            S_OK
        );
        let mut update = std::ptr::null_mut();
        let display = c"Slot one".as_ptr();
        assert_eq!(
            unsafe { create_update(this, container, display, &raw mut update) },
            S_OK
        );
        let data = [7_u8; 40];
        let blob = c"data".as_ptr();
        assert_eq!(
            unsafe { write_blob(this, update, blob, data.as_ptr(), 40) },
            S_OK
        );
        let mut block = AsyncBlock::blank();
        let block = &raw mut block;
        assert_eq!(unsafe { submit_async(this, update, block) }, S_OK);
        close_update(this, update);
        assert_eq!(wait(block), S_OK);
        assert_eq!(unsafe { submit_result(this, block) }, S_OK);
        (provider, container)
    }

    /// Saved containers and their blobs are reported; bad names are refused.
    #[test]
    fn saves_are_reported() {
        let this = std::ptr::null();
        let folder = tempfile::tempdir().unwrap();
        let (provider, container) = saved_slot(folder.path());
        let mut refused = std::ptr::null_mut();
        let bad = c"bad name".as_ptr();
        assert_eq!(
            unsafe { create_container(this, provider, bad, &raw mut refused) },
            INVALID_CONTAINER_NAME
        );
        let mut found = 0_u32;
        let context = (&raw mut found).cast();
        assert_eq!(
            enumerate_containers(this, provider, context, Some(count)),
            S_OK
        );
        assert_eq!(found, 1);
        let other = c"other".as_ptr();
        assert_eq!(
            unsafe { container_info(this, provider, other, context, Some(count)) },
            S_OK
        );
        assert_eq!(found, 1);
        let mut blobs = 0_u32;
        let all = std::ptr::null();
        let context = (&raw mut blobs).cast();
        assert_eq!(
            unsafe { enumerate_blobs(this, container, all, context, Some(count_blob)) },
            S_OK
        );
        assert_eq!(blobs, 1);
        close_container(this, container);
        assert!(CONTAINERS.get(container).is_none());
        close_provider(this, provider);
    }

    /// Saved blobs read back at once and asynchronously; a missing one is
    /// not found.
    #[test]
    fn saves_read_back() {
        let this = std::ptr::null();
        let folder = tempfile::tempdir().unwrap();
        let (provider, container) = saved_slot(folder.path());
        let mut buffer = [0_u64; 16];
        let out = buffer.as_mut_ptr().cast::<u8>();
        let mut read = 0_u32;
        let all = std::ptr::null();
        assert_eq!(
            unsafe { read_blobs(this, container, all, &raw mut read, 8, out) },
            BUFFER_TOO_SMALL
        );
        assert_eq!(
            unsafe { read_blobs(this, container, all, &raw mut read, 128, out) },
            S_OK
        );
        assert_eq!(read, 1);
        let offset = usize::try_from(buffer[2]).unwrap() - out.addr();
        let bytes = unsafe { std::slice::from_raw_parts(out, 128) };
        assert_eq!(&bytes[offset..offset + 40], &[7_u8; 40]);
        let wanted = [c"data".as_ptr()];
        let mut block = AsyncBlock::blank();
        let block = &raw mut block;
        assert_eq!(
            unsafe { read_async(this, container, wanted.as_ptr(), 1, block) },
            S_OK
        );
        assert_eq!(wait(block), S_OK);
        let mut copy = [0_u64; 16];
        let out = copy.as_mut_ptr().cast::<u8>();
        assert_eq!(
            unsafe { read_result(this, block, 128, out, &raw mut read) },
            S_OK
        );
        assert_eq!((read, copy[1] & 0xFFFF_FFFF), (1, 40));
        let missing = [c"none".as_ptr()];
        let mut absent = AsyncBlock::blank();
        let absent = &raw mut absent;
        assert_eq!(
            unsafe { read_async(this, container, missing.as_ptr(), 1, absent) },
            S_OK
        );
        assert_eq!(wait(absent), BLOB_NOT_FOUND);
        close_container(this, container);
        close_provider(this, provider);
    }
}
