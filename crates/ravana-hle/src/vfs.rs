//! The game's view of storage. On the console the game's package is the
//! drive `G:` and its scratch space the drive `T:`; Ravana maps those
//! letters to the game folder and to a temporary folder of its own. The
//! game writes only there and in its storage `S:`: every other path,
//! however it is written, is read-only, so neither the game folder nor
//! anything else on this PC is ever changed by the game.

use std::ffi::OsString;
use std::ffi::c_char;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows::Win32::Globalization::{CP_ACP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};
use windows::Win32::Storage::FileSystem::GetFullPathNameW;
use windows::core::PCWSTR;

/// The longest path the game may name, in UTF-16 units.
const LONGEST_PATH: usize = 32_768;

/// The mapped drives.
static DRIVES: OnceLock<Drives> = OnceLock::new();

/// The folder behind `S:`, the game's persistent local storage, as UTF-16
/// without a trailing separator, once the game asks for it.
static STORAGE: OnceLock<Vec<u16>> = OnceLock::new();

/// The folders behind the console's drive letters.
#[derive(Debug)]
struct Drives {
    /// The game folder behind `G:`, as UTF-16 without a trailing separator.
    game: Vec<u16>,
    /// The temporary folder behind `T:`, likewise.
    temp: Vec<u16>,
    /// The folder for what must be kept: saves and local storage.
    data: PathBuf,
}

/// A game path resolved for the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HostPath {
    /// The host path, UTF-16 and NUL-terminated.
    pub(crate) wide: Vec<u16>,
    /// Whether the game may not write there: anywhere but its scratch
    /// drive `T:` and its storage `S:`.
    pub(crate) protected: bool,
}

impl HostPath {
    /// The path for the log.
    pub(crate) fn display(&self) -> String {
        let end = self
            .wide
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(self.wide.len());
        String::from_utf16_lossy(&self.wide[..end])
    }
}

/// Maps `G:` to `game` and `T:` to `temp`, and keeps saves and local
/// storage in `data`. Only the first call counts.
pub fn mount(game: &Path, temp: &Path, data: &Path) {
    let drives = Drives {
        game: folder_units(game),
        temp: folder_units(temp),
        data: data.to_path_buf(),
    };
    if DRIVES.set(drives).is_ok() {
        tracing::info!(
            target: "files",
            game = %game.display(),
            temp = %temp.display(),
            "drives G: and T: mapped"
        );
    }
}

/// Maps `S:` to `folder`, the game's persistent local storage. Only the
/// first call counts.
pub(crate) fn mount_storage(folder: &Path) {
    if STORAGE.set(folder_units(folder)).is_ok() {
        tracing::info!(target: "files", storage = %folder.display(), "drive S: mapped");
    }
}

/// The folder for saves and local storage, once mapped.
pub(crate) fn data_folder() -> Option<PathBuf> {
    DRIVES.get().map(|drives| drives.data.clone())
}

/// The game folder behind `G:`, once mapped.
pub(crate) fn game_folder() -> Option<PathBuf> {
    DRIVES
        .get()
        .map(|drives| PathBuf::from(OsString::from_wide(&drives.game)))
}

/// Resolves the game's NUL-terminated wide path at `path`.
///
/// # Safety
///
/// `path` is null or points to a NUL-terminated UTF-16 string.
pub(crate) unsafe fn resolve_wide(path: *const u16) -> Option<HostPath> {
    let units = unsafe { wide_units(path) }?;
    Some(resolve(&units))
}

/// Resolves the game's NUL-terminated narrow path at `path`, read in the
/// ANSI code page.
///
/// # Safety
///
/// `path` is null or points to a NUL-terminated string.
pub(crate) unsafe fn resolve_narrow(path: *const c_char) -> Option<HostPath> {
    let units = unsafe { narrow_to_wide(path) }?;
    Some(resolve(&units))
}

/// Resolves a game path given as UTF-16 without a NUL.
pub(crate) fn resolve(path: &[u16]) -> HostPath {
    let mut host = mapped(path).unwrap_or_else(|| path.to_vec());
    let protected = DRIVES
        .get()
        .is_some_and(|drives| !writable(&full_path(&host), drives));
    host.push(0);
    HostPath {
        wide: host,
        protected,
    }
}

/// Whether the game may write at the full host path `full`: inside its
/// scratch drive `T:` or its storage `S:`, and nowhere else.
fn writable(full: &[u16], drives: &Drives) -> bool {
    inside(full, &drives.temp) || STORAGE.get().is_some_and(|storage| inside(full, storage))
}

/// The host form of a path on a mapped drive, or `None` for other paths.
fn mapped(path: &[u16]) -> Option<Vec<u16>> {
    let drives = DRIVES.get()?;
    let rest = strip_device_prefix(path);
    let (&letter, after) = rest.split_first()?;
    let (&colon, tail) = after.split_first()?;
    if colon != u16::from(b':') {
        return None;
    }
    let root = match u8::try_from(letter).ok()?.to_ascii_uppercase() {
        b'G' => &drives.game,
        b'T' => &drives.temp,
        b'S' => STORAGE.get()?,
        _ => return None,
    };
    let mut host = root.clone();
    if !tail.is_empty() && !is_separator(tail[0]) {
        host.push(u16::from(b'\\'));
    }
    host.extend(tail.iter().map(|&unit| {
        if unit == u16::from(b'/') {
            u16::from(b'\\')
        } else {
            unit
        }
    }));
    Some(host)
}

/// `path` without a leading `\\?\` or `\\.\`.
fn strip_device_prefix(path: &[u16]) -> &[u16] {
    let prefixed = path.len() >= 4
        && is_separator(path[0])
        && is_separator(path[1])
        && (path[2] == u16::from(b'?') || path[2] == u16::from(b'.'))
        && is_separator(path[3]);
    if prefixed { &path[4..] } else { path }
}

/// Whether `unit` separates path parts.
fn is_separator(unit: u16) -> bool {
    unit == u16::from(b'\\') || unit == u16::from(b'/')
}

/// Whether the full path `path` is `folder` or lies inside it, ignoring
/// ASCII case.
fn inside(path: &[u16], folder: &[u16]) -> bool {
    if path.len() < folder.len() {
        return false;
    }
    let same = path.iter().zip(folder).all(|(&a, &b)| fold(a) == fold(b));
    same && (path.len() == folder.len() || is_separator(path[folder.len()]))
}

/// `unit` with ASCII upper case folded and `/` read as `\`.
fn fold(unit: u16) -> u16 {
    match u8::try_from(unit) {
        Ok(b'/') => u16::from(b'\\'),
        Ok(byte) => u16::from(byte.to_ascii_lowercase()),
        Err(_) => unit,
    }
}

/// The absolute form of `path`, or `path` itself when Windows cannot say.
fn full_path(path: &[u16]) -> Vec<u16> {
    let mut source = path.to_vec();
    source.push(0);
    let mut buffer = vec![0_u16; 1024];
    loop {
        let written = unsafe { GetFullPathNameW(PCWSTR(source.as_ptr()), Some(&mut buffer), None) };
        let written = usize::try_from(written).unwrap_or(0);
        if written == 0 {
            return path.to_vec();
        }
        if written < buffer.len() {
            buffer.truncate(written);
            return buffer;
        }
        if written > LONGEST_PATH {
            return path.to_vec();
        }
        buffer.resize(written + 1, 0);
    }
}

/// `folder` as UTF-16 without trailing separators.
fn folder_units(folder: &Path) -> Vec<u16> {
    let mut units: Vec<u16> = folder.as_os_str().encode_wide().collect();
    while units.len() > 3 && units.last().copied().is_some_and(is_separator) {
        units.pop();
    }
    units
}

/// The UTF-16 units of the NUL-terminated string at `path`.
///
/// # Safety
///
/// `path` is null or points to a NUL-terminated UTF-16 string.
pub(crate) unsafe fn wide_units(path: *const u16) -> Option<Vec<u16>> {
    if path.is_null() {
        return None;
    }
    let mut length = 0;
    while length < LONGEST_PATH {
        let unit = path.wrapping_add(length);
        if unsafe { unit.read() } == 0 {
            break;
        }
        length += 1;
    }
    Some(unsafe { std::slice::from_raw_parts(path, length) }.to_vec())
}

/// The NUL-terminated ANSI string at `text` in UTF-16, without the NUL.
///
/// # Safety
///
/// `text` is null or points to a NUL-terminated string.
pub(crate) unsafe fn narrow_to_wide(text: *const c_char) -> Option<Vec<u16>> {
    if text.is_null() {
        return None;
    }
    let bytes = unsafe { std::ffi::CStr::from_ptr(text) }.to_bytes();
    if bytes.is_empty() {
        return Some(Vec::new());
    }
    let flags = MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0);
    let needed = unsafe { MultiByteToWideChar(CP_ACP, flags, bytes, None) };
    let mut units = vec![0_u16; usize::try_from(needed).ok()?];
    let written = unsafe { MultiByteToWideChar(CP_ACP, flags, bytes, Some(&mut units)) };
    units.truncate(usize::try_from(written).ok()?);
    Some(units)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{inside, mapped, mount, resolve};

    /// UTF-16 of `text`.
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// Mounts the test drives once.
    fn mounted() {
        mount(
            Path::new("E:\\Games\\Title"),
            Path::new("C:\\Temp\\Ravana"),
            Path::new("C:\\Temp\\Ravana\\data"),
        );
    }

    /// Drive letters map in every spelling; other paths do not.
    #[test]
    fn maps_console_drives() {
        mounted();
        assert_eq!(
            mapped(&wide("G:\\x64\\data.rpf")),
            Some(wide("E:\\Games\\Title\\x64\\data.rpf"))
        );
        assert_eq!(
            mapped(&wide("g:/a/b")),
            Some(wide("E:\\Games\\Title\\a\\b"))
        );
        assert_eq!(
            mapped(&wide("\\\\?\\T:\\log.txt")),
            Some(wide("C:\\Temp\\Ravana\\log.txt"))
        );
        assert_eq!(mapped(&wide("G:")), Some(wide("E:\\Games\\Title")));
        assert_eq!(mapped(&wide("C:\\Windows")), None);
        assert_eq!(mapped(&wide("relative\\path")), None);
    }

    /// The game writes only in its scratch drive: the game folder, other
    /// drives and every other folder of this PC are protected.
    #[test]
    fn protects_everything_but_the_scratch_drive() {
        mounted();
        assert!(resolve(&wide("G:\\save.dat")).protected);
        assert!(resolve(&wide("e:\\games\\title\\x.bin")).protected);
        assert!(!resolve(&wide("T:\\x.bin")).protected);
        assert!(!resolve(&wide("c:\\temp\\ravana\\x.bin")).protected);
        assert!(resolve(&wide("E:\\Games\\Title2\\x.bin")).protected);
        assert!(resolve(&wide("D:\\decorations\\presets\\x.bin")).protected);
        assert!(resolve(&wide("C:\\Temp\\Ravana2\\x.bin")).protected);
        assert!(inside(&wide("E:\\Games\\Title"), &wide("E:\\Games\\Title")));
    }
}
