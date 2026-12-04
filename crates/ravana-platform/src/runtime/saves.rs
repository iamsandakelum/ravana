//! Game saves, kept as the player's saves already are: under the title's
//! data folder, `<root>/<TITLEID>/saves`, beside persistent local storage,
//! per user and service configuration. A provider is a folder and a
//! container a folder in it, holding versions: an update writes a new
//! version folder whole and commits it with one rename, so a crash leaves
//! the old version or the new one, never a mix. Offline there is no cloud
//! copy, so nothing ever needs a sync.

use std::ffi::{c_char, c_void};
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::calls::{self, AsyncBlock, Payload};
use super::storage::disk_free;
use super::{
    Guid, Handles, Interface, Methods, Object, S_OK, add_ref, c_string, identity, methods, missing,
    put, text, user,
};
use crate::com::{E_INVALIDARG, E_NOT_SUFFICIENT_BUFFER};
use crate::process::record;

/// The area's provider.
const PROVIDER: Guid = Guid::new(
    0x704c_3f58,
    0xe629,
    0x4cc2,
    [0xb1, 0x97, 0x30, 0x51, 0x1b, 0x99, 0x6f, 0xe2],
);

/// The area's second interface id.
const IID: Guid = Guid::new(
    0x1bff_f3af,
    0xf14a,
    0x40a3,
    [0x8e, 0x35, 0x9a, 0xda, 0x90, 0x65, 0x93, 0xf9],
);

/// An invalid container name.
const INVALID_NAME: i32 = 0x8083_0001_u32.cast_signed();

/// No access.
const NO_ACCESS: i32 = 0x8083_0002_u32.cast_signed();

/// Out of local storage.
const OUT_OF_STORAGE: i32 = 0x8083_0003_u32.cast_signed();

/// An update too big.
const UPDATE_TOO_BIG: i32 = 0x8083_0005_u32.cast_signed();

/// The quota exceeded.
const QUOTA_EXCEEDED: i32 = 0x8083_0006_u32.cast_signed();

/// A buffer too small.
const BUFFER_TOO_SMALL: i32 = 0x8083_0007_u32.cast_signed();

/// A blob not found.
const BLOB_NOT_FOUND: i32 = 0x8083_0008_u32.cast_signed();

/// The room a user has per title.
const QUOTA: u64 = 256 << 20;

/// The most new data one update writes.
const UPDATE_MOST: u64 = 16 << 20;

/// `ERROR_DISK_FULL` and `ERROR_HANDLE_DISK_FULL`.
const DISK_FULL: [i32; 2] = [112, 39];

/// The size of one entry of a read's blob array.
const ENTRY: usize = 24;

/// Every disk operation of saves, one at a time.
static LOCK: Mutex<()> = Mutex::new(());

/// The identities of the area's async calls.
static INITIALIZE: u8 = 0;

/// See [`INITIALIZE`].
static QUOTA_QUERY: u8 = 0;

/// See [`INITIALIZE`].
static DELETE: u8 = 0;

/// See [`INITIALIZE`].
static READ: u8 = 0;

/// See [`INITIALIZE`].
static SUBMIT: u8 = 0;

/// Holds the saves lock.
fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The result an I/O error gives the game: out of local storage when the
/// disk is full, no access otherwise, logged.
fn mapped(error: &io::Error) -> i32 {
    if error
        .raw_os_error()
        .is_some_and(|code| DISK_FULL.contains(&code))
    {
        OUT_OF_STORAGE
    } else {
        tracing::warn!(target: "runtime", %error, "a game save failed on disk");
        NO_ACCESS
    }
}

/// `name` for a file name: ASCII letters, digits, `-` and `_` stay, every
/// other byte becomes `%XX`; never a dot.
fn encode(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_' {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// The name a file name encodes; `None` for a dot or a bad escape.
fn decode(text: &str) -> Option<String> {
    if text.contains('.') {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let hex = std::str::from_utf8(bytes.get(at + 1..at + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The 64-bit FNV-1a of `bytes`.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

/// A container's folder name: its encoded name cut to 100 characters,
/// `~`, and the FNV-1a of the exact name.
fn container_folder(name: &str) -> String {
    let encoded = encode(name);
    let cut: String = encoded.chars().take(100).collect();
    format!("{cut}~{:016x}", fnv1a(name.as_bytes()))
}

/// Whether `name` is a valid container name: at most 256 characters; the
/// part up to the last `/` letters, digits, `_` and `/` only; the file
/// part not empty, not ending in `.`, without `..`, letters, digits, `_`,
/// `.` and `-` only.
fn valid_name(name: &str) -> bool {
    if name.len() > 256 {
        return false;
    }
    let (path, file) = name.rsplit_once('/').unwrap_or(("", name));
    let path_ok = path
        .bytes()
        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'/');
    let file_ok = !file.is_empty()
        && !file.ends_with('.')
        && !file.contains("..")
        && file
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'));
    path_ok && file_ok
}

/// The number of a version folder's name: `v` and a canonical positive
/// number.
fn version_number(name: &str) -> Option<u64> {
    let digits = name.strip_prefix('v')?;
    let first = digits.bytes().next()?;
    if first == b'0' || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

/// A container's current version.
#[derive(Debug, Clone)]
struct Version {
    /// Its number.
    number: u64,
    /// Its folder.
    folder: PathBuf,
    /// The container's name.
    name: String,
    /// The display name.
    display: String,
    /// The blobs' names, in their order.
    blobs: Vec<String>,
    /// The highest version number any entry carries, read or not: the
    /// next version takes the one after.
    highest: u64,
}

impl Version {
    /// Blob `name`'s file, if the version has it.
    fn blob(&self, name: &str) -> Option<PathBuf> {
        self.blobs
            .iter()
            .position(|blob| blob == name)
            .map(|index| self.folder.join(index.to_string()))
    }

    /// The bytes its blobs hold.
    fn size(&self) -> u64 {
        (0..self.blobs.len())
            .map(|index| {
                fs::metadata(self.folder.join(index.to_string()))
                    .map_or(0, |metadata| metadata.len())
            })
            .sum()
    }
}

/// The error of a manifest that does not read.
fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}

/// Reads a manifest: length-prefixed strings, the container's name, the
/// display name, then each blob's name.
fn read_manifest(path: &Path) -> io::Result<(String, String, Vec<String>)> {
    let bytes = fs::read(path)?;
    let mut strings = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let length = bytes
            .get(at..at + 4)
            .and_then(|field| field.try_into().ok())
            .map(u32::from_le_bytes)
            .ok_or_else(invalid)?;
        let end = usize::try_from(length)
            .ok()
            .and_then(|length| (at + 4).checked_add(length))
            .ok_or_else(invalid)?;
        let text = bytes.get(at + 4..end).ok_or_else(invalid)?;
        strings.push(String::from_utf8(text.to_vec()).map_err(|_| invalid())?);
        at = end;
    }
    if strings.len() < 2 {
        return Err(invalid());
    }
    let blobs = strings.split_off(2);
    let display = strings.pop().unwrap_or_default();
    let name = strings.pop().unwrap_or_default();
    Ok((name, display, blobs))
}

/// The bytes of a manifest.
fn manifest_bytes(name: &str, display: &str, blobs: &[String]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for text in [name, display]
        .into_iter()
        .chain(blobs.iter().map(String::as_str))
    {
        bytes.extend(u32::try_from(text.len()).unwrap_or(u32::MAX).to_le_bytes());
        bytes.extend(text.as_bytes());
    }
    bytes
}

/// A step of a commit or a deletion: a test's child process ends itself
/// at the step its environment names.
#[cfg(test)]
fn step() {
    tests::step();
}

/// A step of a commit or a deletion.
#[cfg(not(test))]
fn step() {}

/// Whether the file name `name` ends in the extension `extension`.
fn has_extension(name: &str, extension: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|found| found == extension)
}

/// Removes a folder, errors ignored.
fn remove(folder: &Path) {
    let _ = fs::remove_dir_all(folder);
}

/// The current version of the container in `folder`, with leftovers of
/// unfinished commits and versions older than it removed; `None` when
/// there is none.
///
/// # Errors
///
/// When versions exist but none reads, or the folder cannot be read.
fn current(folder: &Path) -> io::Result<Option<Version>> {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut versions = Vec::new();
    for entry in entries.flatten() {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if has_extension(&file_name, "new") {
            remove(&entry.path());
        } else if let Some(number) = version_number(&file_name) {
            versions.push((number, entry.path()));
        }
    }
    versions.sort_by_key(|&(number, _)| std::cmp::Reverse(number));
    let Some(&(highest, _)) = versions.first() else {
        return Ok(None);
    };
    let version = versions
        .iter()
        .find_map(|(number, path)| {
            let (name, display, blobs) = read_manifest(&path.join("manifest")).ok()?;
            Some(Version {
                number: *number,
                folder: path.clone(),
                name,
                display,
                blobs,
                highest,
            })
        })
        .ok_or_else(invalid)?;
    for (older, path) in &versions {
        if *older < version.number {
            remove(path);
        }
    }
    Ok(Some(version))
}

/// The current version of the container in `folder` when it holds the
/// container `name`; one holding another name counts as missing.
///
/// # Errors
///
/// As [`current`].
fn named(folder: &Path, name: &str) -> io::Result<Option<Version>> {
    Ok(current(folder)?.filter(|version| version.name == name))
}

/// What goes into a new version: a kept blob's file, or new data.
#[derive(Debug, Clone)]
enum Blob {
    /// The file of the version before.
    Kept(PathBuf),
    /// New bytes.
    New(Vec<u8>),
}

/// Writes `data` to a new file at `path` and syncs it.
fn write_synced(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    io::Write::write_all(&mut file, data)?;
    file.sync_all()
}

/// Commits version `number` of the container in `folder`: its blobs
/// written, kept ones linked or copied, the manifest written, then one
/// rename; the version before is removed after.
///
/// # Errors
///
/// The first error writing it; the version before then stands.
fn commit(
    folder: &Path,
    number: u64,
    name: &str,
    display: &str,
    blobs: &[(String, Blob)],
    previous: Option<&Version>,
) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    let staging = folder.join(format!("v{number}.new"));
    remove(&staging);
    fs::create_dir(&staging)?;
    step();
    for (index, (_, blob)) in blobs.iter().enumerate() {
        let path = staging.join(index.to_string());
        match blob {
            Blob::New(data) => write_synced(&path, data)?,
            Blob::Kept(from) => {
                if fs::hard_link(from, &path).is_err() {
                    write_synced(&path, &fs::read(from)?)?;
                }
            }
        }
        step();
    }
    let names: Vec<String> = blobs.iter().map(|(blob, _)| blob.clone()).collect();
    write_synced(
        &staging.join("manifest"),
        &manifest_bytes(name, display, &names),
    )?;
    step();
    fs::rename(&staging, folder.join(format!("v{number}")))?;
    step();
    if let Some(previous) = previous {
        remove(&previous.folder);
    }
    step();
    Ok(())
}

/// Deletes the container in `folder`: renamed away in one step, then
/// removed.
///
/// # Errors
///
/// When it is there and cannot be renamed.
fn delete_container(folder: &Path) -> io::Result<()> {
    if !folder.exists() {
        return Ok(());
    }
    let mut gone = folder.as_os_str().to_owned();
    gone.push(".gone");
    let gone = PathBuf::from(gone);
    remove(&gone);
    step();
    fs::rename(folder, &gone)?;
    step();
    remove(&gone);
    step();
    Ok(())
}

/// Converts a container of the old layout in `old`, a folder named by its
/// encoded name holding blob files named by encoded blob name and a
/// `.display` file, into version 1 of the versioned layout under
/// `provider`; its current version once moved.
fn convert_old(provider: &Path, old: &Path, name: &str) -> Option<Version> {
    let display = fs::read_to_string(old.join(".display")).unwrap_or_default();
    let mut blobs: Vec<(String, Blob)> = fs::read_dir(old)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().is_file())
        .filter_map(|entry| {
            let blob = decode(&entry.file_name().to_string_lossy())?;
            Some((blob, Blob::Kept(entry.path())))
        })
        .collect();
    blobs.sort_by(|a, b| a.0.cmp(&b.0));
    let target = provider.join(container_folder(name));
    commit(&target, 1, name, &display, &blobs, None).ok()?;
    remove(old);
    tracing::info!(target: "runtime", container = name, "game save moved to the versioned layout");
    named(&target, name).ok().flatten()
}

/// The containers of the provider in `folder`, by exact name, after
/// removing renamed-away deletions and converting old-layout containers.
fn containers(folder: &Path) -> Vec<Version> {
    let entries: Vec<(PathBuf, String)> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| {
            (
                entry.path(),
                entry.file_name().to_string_lossy().into_owned(),
            )
        })
        .filter(|(path, _)| path.is_dir())
        .collect();
    let mut found = Vec::new();
    for (path, file) in entries {
        if has_extension(&file, "gone") {
            remove(&path);
        } else if file.contains('~') {
            found.extend(current(&path).ok().flatten());
        } else if let Some(name) = decode(&file) {
            found.extend(convert_old(folder, &path, &name));
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found.dedup_by(|a, b| a.name == b.name);
    found
}

/// The bytes the current versions of every container in `folder` hold.
fn used(folder: &Path) -> u64 {
    containers(folder).iter().map(Version::size).sum()
}

/// Whether an update writing `written` new bytes, `replaced` of them in
/// place of blobs it rewrites or deletes, fits: the quota less `used` plus
/// what it replaces, then the disk's `free` bytes, as the new version is
/// written before the old one goes.
///
/// # Errors
///
/// `QUOTA_EXCEEDED` or `OUT_OF_STORAGE`.
fn room(written: u64, replaced: u64, used: u64, free: u64) -> Result<(), i32> {
    if written > QUOTA.saturating_sub(used).saturating_add(replaced) {
        return Err(QUOTA_EXCEEDED);
    }
    if written > free {
        return Err(OUT_OF_STORAGE);
    }
    Ok(())
}

/// A provider: the folder of one user's saves under one configuration.
#[derive(Debug)]
struct Provider {
    /// The folder.
    folder: PathBuf,
}

/// A container the game made or opened.
#[derive(Debug)]
struct Container {
    /// Its provider's folder.
    provider: PathBuf,
    /// Its name.
    name: String,
    /// Its folder.
    folder: PathBuf,
}

/// An update being built.
#[derive(Debug)]
struct Update {
    /// The container's provider folder.
    provider: PathBuf,
    /// The container's name.
    name: String,
    /// The container's folder.
    folder: PathBuf,
    /// The display name it gives, if any.
    display: Option<String>,
    /// The changes in order: a write with its data, or a delete.
    changes: Mutex<Vec<(String, Option<Vec<u8>>)>>,
}

/// The providers handed out.
static PROVIDERS: Handles<Provider> = Handles::new();

/// The containers handed out.
static CONTAINERS: Handles<Container> = Handles::new();

/// The updates handed out.
static UPDATES: Handles<Update> = Handles::new();

/// Submits an update: its changes over the current blobs, checked against
/// the update limit and the room left, committed as the next version.
///
/// # Errors
///
/// The result the game's call takes.
fn submit(update: &Update) -> Result<(), i32> {
    let _held = lock();
    let current = current(&update.folder).map_err(|error| mapped(&error))?;
    if current
        .as_ref()
        .is_some_and(|version| version.name != update.name)
    {
        return Err(NO_ACCESS);
    }
    let mut blobs: Vec<(String, Blob)> = current
        .iter()
        .flat_map(|version| {
            version.blobs.iter().enumerate().map(|(index, name)| {
                let file = version.folder.join(index.to_string());
                (name.clone(), Blob::Kept(file))
            })
        })
        .collect();
    let mut replaced = 0_u64;
    let mut written = 0_u64;
    let changes = update
        .changes
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    for (name, data) in changes.iter() {
        if let Some(at) = blobs.iter().position(|(blob, _)| blob == name)
            && let (_, Blob::Kept(path)) = blobs.remove(at)
        {
            replaced += fs::metadata(path).map_or(0, |metadata| metadata.len());
        }
        if let Some(data) = data {
            written += u64::try_from(data.len()).unwrap_or(u64::MAX);
            blobs.push((name.clone(), Blob::New(data.clone())));
        }
    }
    drop(changes);
    blobs.sort_by(|a, b| a.0.cmp(&b.0));
    if written > UPDATE_MOST {
        return Err(UPDATE_TOO_BIG);
    }
    room(
        written,
        replaced,
        used(&update.provider),
        disk_free(&update.provider),
    )?;
    let display = update
        .display
        .clone()
        .or_else(|| current.as_ref().map(|version| version.display.clone()))
        .unwrap_or_default();
    let number = current.as_ref().map_or(1, |version| version.highest + 1);
    commit(
        &update.folder,
        number,
        &update.name,
        &display,
        &blobs,
        current.as_ref(),
    )
    .map_err(|error| mapped(&error))
}

/// Lays `blobs` out as the game reads them from `base`: the 24-byte
/// entries (name pointer, length, data pointer), then each name with its
/// NUL and its data.
fn layout(blobs: &[(&String, Vec<u8>)], base: usize) -> Vec<u8> {
    let mut out = vec![0_u8; blobs.len() * ENTRY];
    let mut places = Vec::with_capacity(blobs.len());
    for (name, data) in blobs {
        let name_at = base + out.len();
        out.extend(name.replace('\0', "").as_bytes());
        out.push(0);
        let data_at = base + out.len();
        out.extend(data);
        places.push((name_at, data.len(), data_at));
    }
    for (entry, (name_at, length, data_at)) in out.as_chunks_mut::<ENTRY>().0.iter_mut().zip(places)
    {
        entry[..8].copy_from_slice(&name_at.to_le_bytes());
        entry[8..12].copy_from_slice(&u32::try_from(length).unwrap_or(u32::MAX).to_le_bytes());
        entry[16..].copy_from_slice(&data_at.to_le_bytes());
    }
    out
}

/// The blobs `names` names, or all, read from the current version and
/// laid out from `base`, with their count.
///
/// # Errors
///
/// `BLOB_NOT_FOUND` for a missing container or name, or an I/O result.
fn read(
    container: &Container,
    names: Option<&[String]>,
    base: usize,
) -> Result<(Vec<u8>, usize), i32> {
    let _held = lock();
    let version = named(&container.folder, &container.name)
        .map_err(|error| mapped(&error))?
        .ok_or(BLOB_NOT_FOUND)?;
    let wanted = names.unwrap_or(&version.blobs);
    let mut blobs = Vec::with_capacity(wanted.len());
    for name in wanted {
        let path = version.blob(name).ok_or(BLOB_NOT_FOUND)?;
        blobs.push((name, fs::read(path).map_err(|error| mapped(&error))?));
    }
    Ok((layout(&blobs, base), blobs.len()))
}

/// The provider folder of the configuration `configuration` among the
/// title's saves in `saves`: `<XUID>/<encoded configuration>`, `default`
/// for a missing or empty one (an empty name would be the user's folder,
/// holding the other configurations).
fn provider_folder(saves: &Path, configuration: Option<&str>) -> PathBuf {
    let configuration = configuration
        .filter(|id| !id.is_empty())
        .map_or_else(|| String::from("default"), encode);
    saves
        .join(format!("{:016X}", user::XUID))
        .join(configuration)
}

/// The title's saves folder; `None` before the title record names its
/// storage.
fn saves_folder() -> Option<PathBuf> {
    let record = record::record();
    (!record.storage.as_os_str().is_empty()).then(|| record.saves())
}

/// Opens the provider in `folder`: made when new, its containers cleaned
/// and converted.
///
/// # Errors
///
/// `NO_ACCESS` when the folder cannot be made.
fn open(folder: PathBuf) -> Result<Provider, i32> {
    let _held = lock();
    fs::create_dir_all(&folder).map_err(|_| NO_ACCESS)?;
    containers(&folder);
    Ok(Provider { folder })
}

/// Slot 0x20: opens the provider of the configuration, at once.
///
/// # Safety
///
/// `configuration` must be null or NUL-terminated; `block` the game's
/// async block.
unsafe extern "system" fn initialize(
    _this: *const Object,
    _user: *const c_void,
    configuration: *const c_char,
    _sync_on_demand: u8,
    block: *mut AsyncBlock,
) -> i32 {
    let configuration = unsafe { text(configuration) };
    let result = saves_folder()
        .ok_or(NO_ACCESS)
        .and_then(|saves| open(provider_folder(&saves, configuration.as_deref())))
        .map(|provider| calls::payload(&PROVIDERS.add(provider)));
    calls::finish(block, identity(&INITIALIZE), result)
}

/// Slot 0x28: the provider.
///
/// # Safety
///
/// `block` must be the game's async block; `out` null or room for a
/// handle.
unsafe extern "system" fn initialize_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { calls::take(block, identity(&INITIALIZE), out) }
}

/// Slot 0x30: closes a provider.
extern "system" fn close_provider(_this: *const Object, provider: *const c_void) {
    PROVIDERS.remove(provider);
}

/// Slot 0x40: the room left, at once.
///
/// # Safety
///
/// `block` must be the game's async block.
unsafe extern "system" fn quota(
    _this: *const Object,
    provider: *const c_void,
    block: *mut AsyncBlock,
) -> i32 {
    let Some(provider) = PROVIDERS.get(provider) else {
        return E_INVALIDARG;
    };
    let left = {
        let _held = lock();
        QUOTA
            .saturating_sub(used(&provider.folder))
            .min(disk_free(&provider.folder))
    };
    let result = Ok(calls::payload(&i64::try_from(left).unwrap_or(i64::MAX)));
    calls::finish(block, identity(&QUOTA_QUERY), result)
}

/// Slot 0x48: the room left.
///
/// # Safety
///
/// `block` must be the game's async block; `out` null or room for it.
unsafe extern "system" fn quota_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut i64,
) -> i32 {
    unsafe { calls::take(block, identity(&QUOTA_QUERY), out) }
}

/// Slot 0x58: deletes a container, at once.
///
/// # Safety
///
/// `name` must be null or NUL-terminated; `block` the game's async block.
unsafe extern "system" fn delete(
    _this: *const Object,
    provider: *const c_void,
    name: *const c_char,
    block: *mut AsyncBlock,
) -> i32 {
    let (Some(provider), Some(name)) = (PROVIDERS.get(provider), unsafe { text(name) }) else {
        return E_INVALIDARG;
    };
    if !valid_name(&name) {
        return INVALID_NAME;
    }
    let result = {
        let _held = lock();
        delete_container(&provider.folder.join(container_folder(&name)))
    };
    let result = result
        .map(|()| Payload::default())
        .map_err(|error| mapped(&error));
    calls::finish(block, identity(&DELETE), result)
}

/// Slot 0x60: the deletion's result.
///
/// # Safety
///
/// `block` must be the game's async block.
unsafe extern "system" fn delete_result(_this: *const Object, block: *mut AsyncBlock) -> i32 {
    unsafe { calls::take::<()>(block, identity(&DELETE), std::ptr::null_mut()) }
}

/// What the game's container callbacks read.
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

/// What the game's blob callbacks read.
#[repr(C)]
#[derive(Debug)]
struct BlobInfo {
    /// The name.
    name: *const c_char,
    /// The size.
    size: u32,
}

/// The game's callback for each container: false to stop.
type ContainerCallback = unsafe extern "system" fn(*const ContainerInfo, *mut c_void) -> u8;

/// The game's callback for each blob: false to stop.
type BlobCallback = unsafe extern "system" fn(*const BlobInfo, *mut c_void) -> u8;

/// Calls `callback` with `version`'s information; whether to go on.
///
/// # Safety
///
/// `callback` must be the game's container callback.
unsafe fn tell_container(
    version: &Version,
    callback: ContainerCallback,
    context: *mut c_void,
) -> bool {
    let modified = fs::metadata(version.folder.join("manifest"))
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| i64::try_from(since.as_secs()).unwrap_or(0));
    let (name, display) = (c_string(&version.name), c_string(&version.display));
    let info = ContainerInfo {
        name: name.as_ptr(),
        display: display.as_ptr(),
        blob_count: u32::try_from(version.blobs.len()).unwrap_or(u32::MAX),
        total_size: version.size(),
        last_modified: modified,
        needs_sync: false,
    };
    unsafe { callback(&raw const info, context) != 0 }
}

/// Slot 0x68: the container's information, once, when it exists.
///
/// # Safety
///
/// `name` must be null or NUL-terminated; `callback` null or the game's.
unsafe extern "system" fn container_info(
    _this: *const Object,
    provider: *const c_void,
    name: *const c_char,
    context: *mut c_void,
    callback: Option<ContainerCallback>,
) -> i32 {
    let (Some(provider), Some(name), Some(callback)) =
        (PROVIDERS.get(provider), unsafe { text(name) }, callback)
    else {
        return E_INVALIDARG;
    };
    if !valid_name(&name) {
        return INVALID_NAME;
    }
    let version = {
        let _held = lock();
        named(&provider.folder.join(container_folder(&name)), &name)
    };
    if let Ok(Some(version)) = version {
        unsafe { tell_container(&version, callback, context) };
    }
    S_OK
}

/// Slot 0x70: each container, by exact name, until the callback says
/// stop.
///
/// # Safety
///
/// `callback` must be null or the game's.
unsafe extern "system" fn enumerate_containers(
    _this: *const Object,
    provider: *const c_void,
    context: *mut c_void,
    callback: Option<ContainerCallback>,
) -> i32 {
    let (Some(provider), Some(callback)) = (PROVIDERS.get(provider), callback) else {
        return E_INVALIDARG;
    };
    let found = {
        let _held = lock();
        containers(&provider.folder)
    };
    for version in &found {
        if !unsafe { tell_container(version, callback, context) } {
            break;
        }
    }
    S_OK
}

/// Slot 0x80: a container handle; the container exists once an update is
/// submitted.
///
/// # Safety
///
/// `name` must be null or NUL-terminated; `out` null or room for a handle.
unsafe extern "system" fn create_container(
    _this: *const Object,
    provider: *const c_void,
    name: *const c_char,
    out: *mut *mut c_void,
) -> i32 {
    let (Some(provider), Some(name), false) = (
        PROVIDERS.get(provider),
        unsafe { text(name) },
        out.is_null(),
    ) else {
        return E_INVALIDARG;
    };
    if !valid_name(&name) {
        return INVALID_NAME;
    }
    let folder = provider.folder.join(container_folder(&name));
    let handle = CONTAINERS.add(Container {
        provider: provider.folder.clone(),
        name,
        folder,
    });
    unsafe { put(out, handle) }
}

/// Slot 0x88: closes a container handle.
extern "system" fn close_container(_this: *const Object, container: *const c_void) {
    CONTAINERS.remove(container);
}

/// Slot 0x98: the current version's blobs whose names start with
/// `prefix`, or all, until the callback says stop.
///
/// # Safety
///
/// `prefix` must be null or NUL-terminated; `callback` null or the game's.
unsafe extern "system" fn enumerate_blobs(
    _this: *const Object,
    container: *const c_void,
    prefix: *const c_char,
    context: *mut c_void,
    callback: Option<BlobCallback>,
) -> i32 {
    let (Some(container), Some(callback)) = (CONTAINERS.get(container), callback) else {
        return E_INVALIDARG;
    };
    let prefix = unsafe { text(prefix) }.unwrap_or_default();
    let version = {
        let _held = lock();
        named(&container.folder, &container.name)
    };
    let Ok(Some(version)) = version else {
        return S_OK;
    };
    for (index, name) in version.blobs.iter().enumerate() {
        if !name.starts_with(&prefix) {
            continue;
        }
        let size = fs::metadata(version.folder.join(index.to_string()))
            .map_or(0, |metadata| metadata.len());
        let text = c_string(name);
        let info = BlobInfo {
            name: text.as_ptr(),
            size: u32::try_from(size).unwrap_or(u32::MAX),
        };
        if unsafe { callback(&raw const info, context) } == 0 {
            break;
        }
    }
    S_OK
}

/// The names in the game's list of `count`, or `None` for a null list.
///
/// # Safety
///
/// `names` must be null or hold `count` strings, each null or
/// NUL-terminated.
unsafe fn names_of(names: *const *const c_char, count: u32) -> Option<Vec<String>> {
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

/// Slot 0xa0: reads blobs into the game's buffer at once.
///
/// # Safety
///
/// `names` must be null or hold `*count` names; `count` room for the
/// count; `buffer` null or `size` bytes.
unsafe extern "system" fn read_blobs(
    _this: *const Object,
    container: *const c_void,
    names: *const *const c_char,
    count: *mut u32,
    size: usize,
    buffer: *mut u8,
) -> i32 {
    let (Some(container), false) = (CONTAINERS.get(container), count.is_null()) else {
        return E_INVALIDARG;
    };
    let asked = unsafe { count.read_unaligned() };
    let names = unsafe { names_of(names, asked) };
    match read(&container, names.as_deref(), buffer.addr()) {
        Ok((layout, read_count)) => {
            if buffer.is_null() || size < layout.len() {
                return BUFFER_TOO_SMALL;
            }
            unsafe { buffer.copy_from_nonoverlapping(layout.as_ptr(), layout.len()) };
            unsafe { count.write_unaligned(u32::try_from(read_count).unwrap_or(u32::MAX)) };
            S_OK
        }
        Err(code) => code,
    }
}

/// Slot 0xa8: reads blobs at once, laid out from 0.
///
/// # Safety
///
/// `names` must be null or hold `count` names; `block` the game's async
/// block.
unsafe extern "system" fn read_async(
    _this: *const Object,
    container: *const c_void,
    names: *const *const c_char,
    count: u32,
    block: *mut AsyncBlock,
) -> i32 {
    let Some(container) = CONTAINERS.get(container) else {
        return E_INVALIDARG;
    };
    let names = unsafe { names_of(names, count) };
    let result = read(&container, names.as_deref(), 0).map(|(layout, _)| calls::bytes(&layout));
    calls::finish(block, identity(&READ), result)
}

/// The little-endian word at `at`.
///
/// # Safety
///
/// `at` must be eight readable bytes.
unsafe fn word_at(at: *const u8) -> usize {
    let mut word = [0_u8; 8];
    unsafe { at.copy_to_nonoverlapping(word.as_mut_ptr(), 8) };
    usize::from_le_bytes(word)
}

/// Slot 0xb0: the read's blobs into the game's buffer, their pointers made
/// to point into it.
///
/// # Safety
///
/// `block` must be the game's async block; `buffer` null or `size` bytes;
/// `count` null or room for the count.
unsafe extern "system" fn read_result(
    this: *const Object,
    block: *mut AsyncBlock,
    size: usize,
    buffer: *mut u8,
    count: *mut u32,
) -> i32 {
    let mut used = 0_usize;
    let marker = std::ptr::without_provenance(identity(&READ));
    let code = unsafe { calls::result(this, block, marker, size, buffer.cast(), &raw mut used) };
    if code == E_NOT_SUFFICIENT_BUFFER {
        return BUFFER_TOO_SMALL;
    }
    if code < 0 {
        return code;
    }
    let base = buffer.addr();
    let first_name = if used >= ENTRY {
        unsafe { word_at(buffer) }
    } else {
        0
    };
    let entries = first_name / ENTRY;
    for index in 0..entries {
        for offset in [0, 16] {
            let field = buffer.wrapping_add(index * ENTRY + offset);
            let pointer = unsafe { word_at(field) } + base;
            unsafe { field.copy_from_nonoverlapping(pointer.to_le_bytes().as_ptr(), 8) };
        }
    }
    if !count.is_null() {
        unsafe { count.write_unaligned(u32::try_from(entries).unwrap_or(u32::MAX)) };
    }
    code
}

/// Slot 0xb8: an update of a container, with a display name or none.
///
/// # Safety
///
/// `display` must be null or NUL-terminated; `out` null or room for a
/// handle.
unsafe extern "system" fn create_update(
    _this: *const Object,
    container: *const c_void,
    display: *const c_char,
    out: *mut *mut c_void,
) -> i32 {
    let (Some(container), false) = (CONTAINERS.get(container), out.is_null()) else {
        return E_INVALIDARG;
    };
    let handle = UPDATES.add(Update {
        provider: container.provider.clone(),
        name: container.name.clone(),
        folder: container.folder.clone(),
        display: unsafe { text(display) },
        changes: Mutex::new(Vec::new()),
    });
    unsafe { put(out, handle) }
}

/// Slot 0xc0: closes an update.
extern "system" fn close_update(_this: *const Object, update: *const c_void) {
    UPDATES.remove(update);
}

/// Slot 0xc8: a blob to write.
///
/// # Safety
///
/// `name` must be null or NUL-terminated; `data` null or `size` bytes.
unsafe extern "system" fn write_blob(
    _this: *const Object,
    update: *const c_void,
    name: *const c_char,
    data: *const u8,
    size: u32,
) -> i32 {
    let (Some(update), Some(name)) = (UPDATES.get(update), unsafe { text(name) }) else {
        return E_INVALIDARG;
    };
    if name.is_empty() || (data.is_null() && size > 0) {
        return E_INVALIDARG;
    }
    if u64::from(size) > UPDATE_MOST {
        return UPDATE_TOO_BIG;
    }
    let bytes = if size == 0 {
        Vec::new()
    } else {
        let length = usize::try_from(size).unwrap_or(0);
        unsafe { std::slice::from_raw_parts(data, length) }.to_vec()
    };
    update
        .changes
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((name, Some(bytes)));
    S_OK
}

/// Slot 0xd0: a blob to delete.
///
/// # Safety
///
/// `name` must be null or NUL-terminated.
unsafe extern "system" fn delete_blob(
    _this: *const Object,
    update: *const c_void,
    name: *const c_char,
) -> i32 {
    let (Some(update), Some(name)) = (UPDATES.get(update), unsafe { text(name) }) else {
        return E_INVALIDARG;
    };
    if name.is_empty() {
        return E_INVALIDARG;
    }
    update
        .changes
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((name, None));
    S_OK
}

/// Slot 0xe0: submits an update, at once.
///
/// # Safety
///
/// `block` must be the game's async block.
unsafe extern "system" fn submit_async(
    _this: *const Object,
    update: *const c_void,
    block: *mut AsyncBlock,
) -> i32 {
    let Some(update) = UPDATES.get(update) else {
        return E_INVALIDARG;
    };
    let result = submit(&update).map(|()| Payload::default());
    calls::finish(block, identity(&SUBMIT), result)
}

/// Slot 0xe8: the submission's result.
///
/// # Safety
///
/// `block` must be the game's async block.
unsafe extern "system" fn submit_result(_this: *const Object, block: *mut AsyncBlock) -> i32 {
    unsafe { calls::take::<()>(block, identity(&SUBMIT), std::ptr::null_mut()) }
}

/// The area's methods.
static METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    missing::<3> as *const (),
    initialize as *const (),
    initialize_result as *const (),
    close_provider as *const (),
    missing::<7> as *const (),
    quota as *const (),
    quota_result as *const (),
    missing::<10> as *const (),
    delete as *const (),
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
    delete_blob as *const (),
    missing::<27> as *const (),
    submit_async as *const (),
    submit_result as *const (),
]);

/// The area's object.
static OBJECT: Object = Object::new("game saves", &METHODS);

/// The area's interfaces: the provider's own id, and the second.
pub(super) static INTERFACES: &[Interface] =
    &[(PROVIDER, PROVIDER, &OBJECT), (PROVIDER, IID, &OBJECT)];

#[cfg(test)]
mod tests;
