//! The console's drives. On the console a title's package, its scratch
//! space and its storage are drives of their own, and titles build paths
//! on that: the package is `G:`, temporary files are `T:`, and storage is
//! a drive the platform names. Each drive here stands over a host folder:
//! a title path on one is rewritten to the folder, and every other path
//! goes to Windows as it is. Once any drive is mounted, the game may change
//! files only under the folders of writable drives; every other path,
//! however it is written, and the game folder above all, is read-only to
//! it.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::sync::{PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use windows::Win32::Globalization::{CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};
use windows::Win32::Storage::FileSystem::{GetFullPathNameW, GetLogicalDrives};
use windows::core::PCWSTR;

use crate::ffi;

/// `\\?\`: Windows takes a path behind it as it is written.
const VERBATIM: [u16; 4] = [0x5C, 0x5C, 0x3F, 0x5C];

/// `\\?\UNC\`: a network share's `\\` in that form.
const VERBATIM_SHARE: [u16; 8] = [0x5C, 0x5C, 0x3F, 0x5C, 0x55, 0x4E, 0x43, 0x5C];

/// `\`.
const BACKSLASH: u16 = 0x5C;

/// `/`.
const SLASH: u16 = 0x2F;

/// `:`.
const COLON: u16 = 0x3A;

/// `.`.
const DOT: u16 = 0x2E;

/// A root and tail of this many units or more are too long for Windows'
/// plain form, whose limit is 248 for a folder and 260 for a file.
const LONG: usize = 248;

/// The longest full path asked of Windows, in units.
const LONGEST: usize = 32_768;

/// The drive letters, by table index.
const LETTERS: &[u8; 26] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// The table index of D, the lowest letter a free-letter mount takes.
const LOWEST_FREE: usize = 3;

/// Whether the game may change what lies under a drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Read only, as the game's package is.
    ReadOnly,
    /// Read and written, as its scratch space and storage are.
    Writable,
}

/// A drive: the host folder behind it and what the game may do there.
#[derive(Debug, Clone)]
struct Drive {
    /// The folder in root form.
    root: Vec<u16>,
    /// The folder's full plain form, which paths are compared with.
    full: Vec<u16>,
    /// What the game may do under it.
    access: Access,
}

/// The drives, by letter from A.
static DRIVES: RwLock<[Option<Drive>; 26]> = RwLock::new([const { None }; 26]);

/// The drives, for reading.
fn drives() -> RwLockReadGuard<'static, [Option<Drive>; 26]> {
    DRIVES.read().unwrap_or_else(PoisonError::into_inner)
}

/// The drives, for changing.
fn drives_mut() -> RwLockWriteGuard<'static, [Option<Drive>; 26]> {
    DRIVES.write().unwrap_or_else(PoisonError::into_inner)
}

/// The letter of table index `index`.
fn letter(index: usize) -> char {
    char::from(LETTERS[index])
}

/// The table index of drive letter `unit`, in either case.
fn index_of(unit: u16) -> Option<usize> {
    let byte = u8::try_from(unit).ok()?.to_ascii_uppercase();
    LETTERS.iter().position(|&letter| letter == byte)
}

/// The host's own drives, bit 0 for A.
fn host_drives() -> u32 {
    unsafe { GetLogicalDrives() }
}

/// Whether `unit` separates the parts of a path.
fn is_separator(unit: u16) -> bool {
    unit == BACKSLASH || unit == SLASH
}

/// A drive over `root` with `access`.
fn drive(root: &Path, access: Access) -> Drive {
    let root = root_form(root);
    let full = full_form(&root);
    Drive { root, full, access }
}

/// Mounts `root` for the game on a free letter: the letter of a drive
/// already over this very folder, else the highest from Z down to D that
/// is neither a host drive nor mounted; `None` when none is left.
pub fn mount(root: &Path, access: Access) -> Option<char> {
    let new = drive(root, access);
    let mut drives = drives_mut();
    let same = drives.iter().position(|mounted| {
        mounted
            .as_ref()
            .is_some_and(|mounted| mounted.root == new.root)
    });
    if let Some(index) = same {
        return Some(letter(index));
    }
    let host = host_drives();
    let Some(index) = (LOWEST_FREE..LETTERS.len())
        .rev()
        .find(|&index| host & (1 << index) == 0 && drives[index].is_none())
    else {
        tracing::warn!(target: "files", root = %text_of(&new.root), "no drive letter is left for a folder");
        return None;
    };
    tracing::info!(target: "files", letter = %letter(index), root = %text_of(&new.root), ?access, "a drive mounted");
    drives[index] = Some(new);
    Some(letter(index))
}

/// Mounts `root` for the game on `letter`, in either case, replacing any
/// drive there; a letter outside A to Z is ignored. Logs whether a host
/// drive of that letter is hidden from the game.
pub fn mount_at(letter: char, root: &Path, access: Access) {
    let Some(index) = u16::try_from(u32::from(letter)).ok().and_then(index_of) else {
        return;
    };
    let new = drive(root, access);
    let hidden = host_drives() & (1 << index) != 0;
    tracing::info!(target: "files", letter = %letter.to_ascii_uppercase(), root = %text_of(&new.root), ?access, host_drive_hidden = hidden, "a drive mounted at its own letter");
    drives_mut()[index] = Some(new);
}

/// Unmounts every drive.
#[cfg(test)]
pub(crate) fn unmount_all() {
    *drives_mut() = [const { None }; 26];
}

/// `root` as a drive's folder: the current directory when empty, made
/// absolute (kept as it is when that fails), as UTF-16, and without
/// trailing separators beyond a drive root's own.
pub fn root_form(root: &Path) -> Vec<u16> {
    let root = if root.as_os_str().is_empty() {
        Path::new(".")
    } else {
        root
    };
    let absolute = std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf());
    let mut units: Vec<u16> = absolute.as_os_str().encode_wide().collect();
    while units.len() > 3 && units.last().copied().is_some_and(is_separator) {
        units.pop();
    }
    units
}

/// The host form of the title path `path` (UTF-16 without its NUL), with
/// a NUL, when it lies on a drive; `None` for any other path.
pub fn translate(path: &[u16]) -> Option<Vec<u16>> {
    let prefixed = path.starts_with(&VERBATIM);
    let rest = if prefixed {
        &path[VERBATIM.len()..]
    } else {
        path
    };
    let [letter, colon, tail @ ..] = rest else {
        return None;
    };
    if *colon != COLON {
        return None;
    }
    let index = index_of(*letter)?;
    let drives = drives();
    let drive = drives[index].as_ref()?;
    Some(host_form(&drive.root, tail, prefixed))
}

/// `tail` joined to a drive's `root` for Windows, with a NUL. Without a
/// verbatim prefix, a root and tail too long for the plain form take the
/// long form; else the prefix if any, the root, a separator unless the
/// tail starts with one, and the tail, its `/` turned into `\` when the
/// result is verbatim (Windows cleans the plain form up itself).
fn host_form(root: &[u16], tail: &[u16], prefixed: bool) -> Vec<u16> {
    if !prefixed && root.len() + tail.len() >= LONG {
        return long_form(root, tail);
    }
    let verbatim = prefixed || root.starts_with(&VERBATIM);
    let mut host = Vec::with_capacity(VERBATIM.len() + root.len() + tail.len() + 2);
    if prefixed {
        host.extend_from_slice(&VERBATIM);
    }
    host.extend_from_slice(root);
    if !tail.first().copied().is_some_and(is_separator) {
        host.push(BACKSLASH);
    }
    host.extend(tail.iter().map(|&unit| {
        if verbatim && unit == SLASH {
            BACKSLASH
        } else {
            unit
        }
    }));
    host.push(0);
    host
}

/// The long form of `tail` on a drive over `root`, with a NUL: the root
/// with a verbatim prefix (a root already in that form kept, a share's
/// `\\server\share` made `\\?\UNC\server\share`) and no trailing `\`, then
/// the tail's parts joined with `\`, empty parts and `.` left out and `..`
/// taking off the last part, never above the root. The long form turns
/// Windows' own clean-up off, so it is done here.
pub fn long_form(root: &[u16], tail: &[u16]) -> Vec<u16> {
    let mut host: Vec<u16> = if root.starts_with(&VERBATIM) {
        root.to_vec()
    } else if root.len() >= 2 && root[..2].iter().copied().all(is_separator) {
        VERBATIM_SHARE.iter().chain(&root[2..]).copied().collect()
    } else {
        VERBATIM.iter().chain(root).copied().collect()
    };
    while host.last() == Some(&BACKSLASH) {
        host.pop();
    }
    let mut parts: Vec<&[u16]> = Vec::new();
    for part in tail.split(|&unit| is_separator(unit)) {
        match part {
            [] | [DOT] => {}
            [DOT, DOT] => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    for part in parts {
        host.push(BACKSLASH);
        host.extend_from_slice(part);
    }
    host.push(0);
    host
}

/// `bytes` read in the ANSI code page, as UTF-16.
pub fn ansi(bytes: &[u8]) -> Option<Vec<u16>> {
    if bytes.is_empty() {
        return Some(Vec::new());
    }
    let flags = MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0);
    let needed = unsafe { MultiByteToWideChar(CP_ACP, flags, bytes, None) };
    let mut units = vec![0_u16; usize::try_from(needed).ok().filter(|&needed| needed > 0)?];
    let written = unsafe { MultiByteToWideChar(CP_ACP, flags, bytes, Some(&mut units)) };
    units.truncate(usize::try_from(written).ok()?);
    Some(units)
}

/// The host form of the narrow title path `path`, read in the ANSI code
/// page, when it lies on a drive. Only a path that starts, after an
/// optional `\\?\`, with a letter and `:` is converted at all.
pub fn translate_narrow(path: &[u8]) -> Option<Vec<u16>> {
    let rest = path.strip_prefix(b"\\\\?\\").unwrap_or(path);
    let [letter, b':', ..] = rest else {
        return None;
    };
    if !letter.is_ascii_alphabetic() {
        return None;
    }
    translate(&ansi(path)?)
}

/// Whether the game may not change what the host path `host` names, with
/// or without its NUL: false while no drive is mounted, else true unless
/// its full form lies in the folder of a writable drive.
pub fn protected(host: &[u16]) -> bool {
    let drives = drives();
    if drives.iter().all(Option::is_none) {
        return false;
    }
    let full = full_form(host);
    !drives
        .iter()
        .flatten()
        .any(|drive| drive.access == Access::Writable && inside(&full, &drive.full))
}

/// The full plain form of `path`, which may end in a NUL: a verbatim
/// prefix taken off (a share's put back to `\\`), then made absolute and
/// cleaned up by Windows; the path as it is when Windows cannot say.
fn full_form(path: &[u16]) -> Vec<u16> {
    let end = path
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(path.len());
    let path = &path[..end];
    let plain: Vec<u16> = if starts_with_folded(path, &VERBATIM_SHARE) {
        [BACKSLASH, BACKSLASH]
            .iter()
            .chain(&path[VERBATIM_SHARE.len()..])
            .copied()
            .collect()
    } else {
        path.strip_prefix(&VERBATIM).unwrap_or(path).to_vec()
    };
    full_path(&plain).unwrap_or(plain)
}

/// Windows' full path of `path`, or `None` when it cannot say.
fn full_path(path: &[u16]) -> Option<Vec<u16>> {
    let source: Vec<u16> = path.iter().copied().chain(std::iter::once(0)).collect();
    let mut buffer = vec![0_u16; 1024];
    loop {
        let written = unsafe { GetFullPathNameW(PCWSTR(source.as_ptr()), Some(&mut buffer), None) };
        let written = usize::try_from(written).ok()?;
        if written == 0 || written > LONGEST {
            return None;
        }
        if written < buffer.len() {
            buffer.truncate(written);
            return Some(buffer);
        }
        buffer.resize(written + 1, 0);
    }
}

/// Whether `path` starts with `prefix`, ASCII case aside.
fn starts_with_folded(path: &[u16], prefix: &[u16]) -> bool {
    path.len() >= prefix.len() && path.iter().zip(prefix).all(|(&a, &b)| fold(a) == fold(b))
}

/// Whether the full path `path` is `folder` or lies inside it, ASCII case
/// aside.
fn inside(path: &[u16], folder: &[u16]) -> bool {
    let folder = match folder.split_last() {
        Some((&last, rest)) if is_separator(last) => rest,
        _ => folder,
    };
    starts_with_folded(path, folder)
        && path
            .get(folder.len())
            .is_none_or(|&unit| is_separator(unit))
}

/// `unit` with ASCII upper case folded and `/` read as `\`.
fn fold(unit: u16) -> u16 {
    match u8::try_from(unit) {
        Ok(b'/') => BACKSLASH,
        Ok(byte) => u16::from(byte.to_ascii_lowercase()),
        Err(_) => unit,
    }
}

/// `units` for the log, up to a NUL.
fn text_of(units: &[u16]) -> String {
    let end = units
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

/// A title path made ready for Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostPath {
    /// What Windows is given, UTF-16 and NUL-terminated.
    pub wide: Vec<u16>,
    /// Whether the path lay on a drive and was rewritten.
    pub rewritten: bool,
}

impl HostPath {
    /// The title path `path` (UTF-16 without its NUL), rewritten when it
    /// lies on a drive; traced with its host form.
    pub fn new(path: &[u16]) -> Self {
        let (wide, rewritten) = match translate(path) {
            Some(host) => (host, true),
            None => (
                path.iter().copied().chain(std::iter::once(0)).collect(),
                false,
            ),
        };
        tracing::debug!(target: "files", title = %text_of(path), host = %text_of(&wide), "a title path");
        Self { wide, rewritten }
    }

    /// Whether the game may not change what the path names.
    pub fn protected(&self) -> bool {
        protected(&self.wide)
    }

    /// The path for the log.
    pub fn display(&self) -> String {
        text_of(&self.wide)
    }
}

/// A narrow title path made ready for Windows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Narrow {
    /// It lay on a drive: Windows' wide function takes its host form.
    Rewritten(HostPath),
    /// It did not: Windows' narrow function takes the title's own string,
    /// these bytes.
    Plain(Vec<u8>),
}

impl Narrow {
    /// The narrow title path `path`, rewritten when it lies on a drive;
    /// traced with its host form.
    pub fn new(path: &[u8]) -> Self {
        if let Some(wide) = translate_narrow(path) {
            tracing::debug!(target: "files", title = %String::from_utf8_lossy(path), host = %text_of(&wide), "a narrow title path");
            return Self::Rewritten(HostPath {
                wide,
                rewritten: true,
            });
        }
        tracing::debug!(target: "files", title = %String::from_utf8_lossy(path), "a narrow title path, as it is");
        Self::Plain(path.to_vec())
    }

    /// Whether the game may not change what the path names.
    pub fn protected(&self) -> bool {
        match self {
            Self::Rewritten(host) => host.protected(),
            Self::Plain(bytes) => protected(&ansi(bytes).unwrap_or_default()),
        }
    }

    /// The path for the log.
    pub fn display(&self) -> String {
        match self {
            Self::Rewritten(host) => host.display(),
            Self::Plain(bytes) => String::from_utf8_lossy(bytes).into_owned(),
        }
    }
}

/// The wide title path at `path`, made ready; `None` for a null pointer.
///
/// # Safety
///
/// `path` must be null or point at a NUL-terminated UTF-16 string.
pub unsafe fn wide_path(path: *const u16) -> Option<HostPath> {
    let units = unsafe { ffi::wide_units(path) }?;
    Some(HostPath::new(&units))
}

/// The narrow title path at `path`, made ready; `None` for a null pointer.
///
/// # Safety
///
/// `path` must be null or point at a NUL-terminated string.
pub unsafe fn narrow_path(path: *const std::ffi::c_char) -> Option<Narrow> {
    let bytes = unsafe { ffi::narrow_bytes(path) }?;
    Some(Narrow::new(&bytes))
}
