//! The compatibility layer that runs Windows programs on Linux: whether
//! this process runs under it, what it tells of itself and of the Linux
//! under it, and its conversions between Windows and Linux paths. The
//! layer is known by functions its `ntdll.dll` and `kernel32.dll` export
//! beside Windows' own, found in their export tables by the length and
//! the FNV-1a 64 of their names, so no name of the layer sits in the
//! source; the tables are read rather than the loader asked, as the layer
//! can hide those names from the loader. On Windows none is found and
//! nothing here changes anything.

use std::cell::Cell;
use std::ffi::{CStr, CString, c_char};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows::Win32::System::Memory::{GetProcessHeap, HEAP_FLAGS, HeapFree};

use crate::library;

/// A name known by its length and the FNV-1a 64 of its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    /// The name's length in bytes.
    pub length: usize,
    /// The FNV-1a 64 of its bytes.
    pub hash: u64,
}

impl Known {
    /// Whether `name` is this name.
    pub fn is(self, name: &[u8]) -> bool {
        name.len() == self.length && fnv1a(name) == self.hash
    }

    /// Whether `name`, in lower case, is this name.
    fn is_folded(self, name: &[u8]) -> bool {
        name.len() == self.length && fold(name.iter().map(u8::to_ascii_lowercase)) == self.hash
    }
}

/// The FNV-1a 64 of `bytes`.
pub fn fnv1a(bytes: &[u8]) -> u64 {
    fold(bytes.iter().copied())
}

/// The FNV-1a 64 of the bytes `bytes` yields.
fn fold(bytes: impl Iterator<Item = u8>) -> u64 {
    bytes.fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// `ntdll.dll`'s export that gives the layer's version.
const VERSION: Known = Known {
    length: 16,
    hash: 0xfc44_cd98_1cd6_9688,
};

/// `ntdll.dll`'s export that gives the layer's build.
const BUILD: Known = Known {
    length: 17,
    hash: 0x8eb2_2f45_27dc_ebb4,
};

/// `ntdll.dll`'s export that gives the system under the layer and its
/// release.
const HOST: Known = Known {
    length: 21,
    hash: 0xb79e_17a9_9287_40d5,
};

/// `kernel32.dll`'s export that gives a Windows path's Linux path.
const UNIX_PATH: Known = Known {
    length: 23,
    hash: 0x1bdc_07c7_0c6e_46ad,
};

/// `kernel32.dll`'s export that gives a Linux path's Windows path.
const DOS_PATH: Known = Known {
    length: 22,
    hash: 0x435b_2039_e58b_9971,
};

/// The names of the Linux tools that can show in what the layer tells of
/// itself, each with the words shown in its place: the layer's own, its
/// build for Steam's, the D3D12-to-Vulkan layer's and the launcher's.
const TOOLS: [(Known, &str); 4] = [
    (
        Known {
            length: 4,
            hash: 0xa620_0df6_5560_e354,
        },
        "layer",
    ),
    (
        Known {
            length: 6,
            hash: 0x1c0a_01e6_2020_976d,
        },
        "steam layer",
    ),
    (
        Known {
            length: 5,
            hash: 0xe7d7_3a63_6607_6bd1,
        },
        "d3d12 layer",
    ),
    (
        Known {
            length: 3,
            hash: 0x4caa_9419_3e17_2c76,
        },
        "launcher",
    ),
];

/// The version and build exports: no arguments, a string the layer keeps.
type Text = unsafe extern "C" fn() -> *const c_char;

/// The host export: the system's name and release, strings the layer
/// keeps.
type Host = unsafe extern "C" fn(*mut *const c_char, *mut *const c_char);

/// The Windows-to-Linux export: a wide Windows path in, a Linux path in
/// the process heap out, or null.
type UnixPath = unsafe extern "C" fn(*const u16) -> *mut c_char;

/// The Linux-to-Windows export: a Linux path in, a wide Windows path in
/// the process heap out, or null.
type DosPath = unsafe extern "C" fn(*const c_char) -> *mut u16;

/// The function `dll`, loaded already, exports under `name`.
fn export(dll: &str, name: Known) -> Option<usize> {
    library::export_where(library::loaded(dll)?, |held| name.is(held))
}

/// `RAVANA_LAYER_SKIPS_PLACEMENT`: `0` makes Windows' processor placement
/// calls under the compatibility layer too, which lacks some of them and
/// ends the process at the first call of one it lacks.
const SKIPS_PLACEMENT: &str = "RAVANA_LAYER_SKIPS_PLACEMENT";

thread_local! {
    /// For tests: whether the calling thread takes the process to run
    /// under the layer; none to find out.
    static PRETENDED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// For tests: has the calling thread take the process to run under the
/// layer as `layered` says, or find out again with none. Only tests call
/// it, each on its own thread, so no other thread sees it.
pub fn pretend(layered: Option<bool>) {
    PRETENDED.set(layered);
}

/// Whether this process runs under the compatibility layer: its `ntdll.dll`
/// exports the layer's version, or its `kernel32.dll` the layer's path
/// conversions. Found once; a test's [`pretend`] wins on its thread.
pub fn layered() -> bool {
    static LAYERED: OnceLock<bool> = OnceLock::new();
    PRETENDED.get().unwrap_or_else(|| {
        *LAYERED.get_or_init(|| {
            export("ntdll.dll", VERSION).is_some()
                || export("kernel32.dll", UNIX_PATH).is_some()
                || export("kernel32.dll", DOS_PATH).is_some()
        })
    })
}

/// Whether the switch's text `text` (none when unset) skips the calls.
fn skips(text: Option<&str>) -> bool {
    text != Some("0")
}

/// Whether Windows' processor placement calls are skipped, the processors
/// left to Linux: under the layer, unless `RAVANA_LAYER_SKIPS_PLACEMENT`
/// is `0`. The layer lacks some of the calls, as the CPU sets of the
/// process and its threads, and ends the process at the first call of one
/// it lacks; Linux places the threads itself.
pub(crate) fn placement_skipped() -> bool {
    static SWITCH: OnceLock<bool> = OnceLock::new();
    layered() && *SWITCH.get_or_init(|| skips(std::env::var(SKIPS_PLACEMENT).ok().as_deref()))
}

/// The string at `text`, lossily, with the tools' names masked; none for
/// null.
///
/// # Safety
///
/// `text` is null or a NUL-ended string that lives while it is read.
unsafe fn masked_text(text: *const c_char) -> Option<String> {
    if text.is_null() {
        return None;
    }
    let read = unsafe { CStr::from_ptr(text) };
    Some(mask(&read.to_string_lossy()))
}

/// What the layer's text export `name` gives, masked.
fn told(name: Known) -> Option<String> {
    let function = export("ntdll.dll", name)?;
    let function: Text = unsafe { std::mem::transmute::<usize, Text>(function) };
    let text = unsafe { function() };
    unsafe { masked_text(text) }
}

/// The layer's version, as it tells it; none on Windows.
pub fn version() -> Option<String> {
    told(VERSION)
}

/// The layer's build, as it tells it, the tools' names masked; none on
/// Windows.
pub fn build() -> Option<String> {
    told(BUILD)
}

/// The system under the layer and its release, as the layer tells them;
/// none on Windows.
pub fn host() -> Option<(String, String)> {
    let function = export("ntdll.dll", HOST)?;
    let function: Host = unsafe { std::mem::transmute::<usize, Host>(function) };
    let mut system: *const c_char = std::ptr::null();
    let mut release: *const c_char = std::ptr::null();
    unsafe { function(&raw mut system, &raw mut release) };
    let system = unsafe { masked_text(system) }?;
    let release = unsafe { masked_text(release) }?;
    Some((system, release))
}

/// Gives `block`, from the process heap, back to it.
fn free_heap(block: *const std::ffi::c_void) {
    let Ok(heap) = (unsafe { GetProcessHeap() }) else {
        return;
    };
    let _ = unsafe { HeapFree(heap, HEAP_FLAGS(0), Some(block)) };
}

/// The Linux path of the Windows path `path`, as the layer converts it;
/// none on Windows or where the layer has none for it.
pub fn unix_path(path: &Path) -> Option<String> {
    let function = export("kernel32.dll", UNIX_PATH)?;
    let function: UnixPath = unsafe { std::mem::transmute::<usize, UnixPath>(function) };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let converted = unsafe { function(wide.as_ptr()) };
    if converted.is_null() {
        return None;
    }
    let text = unsafe { CStr::from_ptr(converted) }
        .to_string_lossy()
        .into_owned();
    free_heap(converted.cast());
    Some(text)
}

/// The length of the NUL-ended wide string at `text`, without the NUL.
///
/// # Safety
///
/// `text` is a NUL-ended wide string that lives while it is read.
unsafe fn wide_length(text: *const u16) -> usize {
    let mut length = 0;
    while unsafe { text.wrapping_add(length).read() } != 0 {
        length += 1;
    }
    length
}

/// The Windows path of the Linux path `path`, as the layer converts it;
/// none on Windows or where the layer has none for it.
pub fn dos_path(path: &str) -> Option<PathBuf> {
    let function = export("kernel32.dll", DOS_PATH)?;
    let function: DosPath = unsafe { std::mem::transmute::<usize, DosPath>(function) };
    let text = CString::new(path).ok()?;
    let converted = unsafe { function(text.as_ptr()) };
    if converted.is_null() {
        return None;
    }
    let length = unsafe { wide_length(converted) };
    let wide = unsafe { std::slice::from_raw_parts(converted, length) };
    let path = PathBuf::from(String::from_utf16_lossy(wide));
    free_heap(converted.cast());
    Some(path)
}

/// Whether `text` is a Linux path from the root: one `/` first, as a
/// Windows path never starts in the forms Ravana is given; two name a
/// share.
pub fn linux_rooted(text: &str) -> bool {
    text.starts_with('/') && !text.starts_with("//")
}

/// `path` as Windows names it: under the layer a Linux path from the root
/// becomes the layer's Windows path for it; every other path, and every
/// path on Windows, is kept as it is.
pub fn windows_path(path: &Path) -> PathBuf {
    match path.to_str() {
        Some(text) if linux_rooted(text) && layered() => {
            dos_path(text).unwrap_or_else(|| path.to_path_buf())
        }
        _ => path.to_path_buf(),
    }
}

/// `text` with every name of a Linux tool, in any case, shown as the
/// words that stand for it.
pub fn mask(text: &str) -> String {
    mask_with(text, &TOOLS)
}

/// `text` with every name of `tools`, in any case, shown as the words
/// beside it.
fn mask_with(text: &str, tools: &[(Known, &str)]) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let tool = tools.iter().find(|(name, _)| {
            bytes
                .get(at..at + name.length)
                .is_some_and(|part| name.is_folded(part))
        });
        if let Some((name, words)) = tool {
            out.extend_from_slice(words.as_bytes());
            at += name.length;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned())
}

/// What the layer and the Linux under it tell of themselves, each `None`
/// where it is not told.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// The layer's version.
    pub version: Option<String>,
    /// The layer's build, the tools' names masked.
    pub build: Option<String>,
    /// The system under the layer, `Linux`.
    pub system: Option<String>,
    /// The system's kernel release.
    pub release: Option<String>,
    /// The most memory maps a Linux process may hold.
    pub map_count: Option<u64>,
    /// Whether the kernel gives the layer its synchronisation device.
    pub sync_device: bool,
    /// The processors Linux counts as the fast cores of a hybrid
    /// processor, as Linux lists them.
    pub fast_cores: Option<String>,
    /// The platform's power profile.
    pub profile: Option<String>,
    /// The first processor's frequency governor.
    pub governor: Option<String>,
    /// The first processor's energy and performance preference.
    pub preference: Option<String>,
    /// The version of NVIDIA's kernel driver.
    pub nvidia: Option<String>,
}

/// The Linux file at `path`, read through the layer, trimmed; none where
/// it cannot be read.
fn linux_text(path: &str) -> Option<String> {
    let text = std::fs::read_to_string(dos_path(path)?).ok()?;
    Some(text.trim().to_owned()).filter(|text| !text.is_empty())
}

/// Whether the Linux file at `path` is there, as the layer sees it.
fn linux_exists(path: &str) -> bool {
    dos_path(path).is_some_and(|path| path.exists())
}

/// The driver's version in the first line of NVIDIA's version file: the
/// first word that is numbers between dots.
fn nvidia_version(text: &str) -> Option<String> {
    text.lines().next()?.split_whitespace().find_map(|word| {
        let parts: Vec<&str> = word.split('.').collect();
        (parts.len() >= 2
            && parts
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit())))
        .then(|| word.to_owned())
    })
}

/// What the layer and the Linux under it tell of themselves; none on
/// Windows. Reads a handful of small files: a moment.
pub fn facts() -> Option<Facts> {
    if !layered() {
        return None;
    }
    let (system, release) = host().unzip();
    Some(Facts {
        version: version(),
        build: build(),
        system,
        release,
        map_count: linux_text("/proc/sys/vm/max_map_count").and_then(|text| text.parse().ok()),
        sync_device: linux_exists("/dev/ntsync"),
        fast_cores: linux_text("/sys/devices/cpu_core/cpus"),
        profile: linux_text("/sys/firmware/acpi/platform_profile"),
        governor: linux_text("/sys/devices/system/cpu/cpu0/cpufreq/scaling_governor"),
        preference: linux_text(
            "/sys/devices/system/cpu/cpu0/cpufreq/energy_performance_preference",
        ),
        nvidia: linux_text("/proc/driver/nvidia/version").and_then(|text| nvidia_version(&text)),
    })
}

#[cfg(test)]
mod tests {
    use super::{
        Known, TOOLS, dos_path, facts, fnv1a, layered, linux_rooted, mask, mask_with,
        nvidia_version, placement_skipped, pretend, skips, unix_path, windows_path,
    };

    /// Linux paths from the root are told from Windows paths, relative
    /// paths and shares; on Windows every path is kept, and under the
    /// layer a Linux path becomes a Windows path that finds the same file.
    #[test]
    fn linux_paths_become_windows_paths() {
        assert!(linux_rooted("/home/someone/bcpack-tables.bin"));
        assert!(linux_rooted("/"));
        assert!(!linux_rooted("./bcpack-tables.bin"));
        assert!(!linux_rooted("bcpack-tables.bin"));
        assert!(!linux_rooted("C:\\Games"));
        assert!(!linux_rooted("C:/Games"));
        assert!(!linux_rooted("//server/share"));
        assert!(!linux_rooted("\\\\server\\share"));
        let relative = std::path::Path::new("./bcpack-tables.bin");
        assert_eq!(windows_path(relative), relative);
        let rooted = std::path::Path::new("/proc/self/status");
        if layered() {
            let converted = windows_path(rooted);
            assert_ne!(converted, rooted);
            assert!(converted.is_file(), "{}", converted.display());
        } else {
            assert_eq!(windows_path(rooted), rooted);
        }
    }

    /// Placement is skipped under the layer unless the switch is exactly
    /// `0`; a thread's pretence is its own, and placement follows it.
    #[test]
    fn placement_is_skipped_under_the_layer() {
        assert!(skips(None));
        assert!(skips(Some("1")));
        assert!(skips(Some("")));
        assert!(!skips(Some("0")));
        pretend(Some(true));
        assert!(layered());
        let other = std::thread::spawn(layered).join().unwrap();
        assert_eq!(other, std::env::var_os("RAVANA_LANE").is_some());
        assert_eq!(
            placement_skipped(),
            std::env::var("RAVANA_LAYER_SKIPS_PLACEMENT").as_deref() != Ok("0")
        );
        pretend(Some(false));
        assert!(!layered());
        assert!(!placement_skipped());
        pretend(None);
    }

    /// The hash is FNV-1a 64: the empty name gives its offset basis, and a
    /// name is known by its length and hash, in its own case or folded.
    #[test]
    fn knows_names_by_hash() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        let known = Known {
            length: 7,
            hash: fnv1a(b"ntdll32"),
        };
        assert!(known.is(b"ntdll32"));
        assert!(!known.is(b"NTDLL32"));
        assert!(known.is_folded(b"NTDLL32"));
        assert!(!known.is(b"ntdll3"));
    }

    /// Masking puts each name's words where the name shows, in any case,
    /// inside a word too, and leaves the rest as it is, multi-byte letters
    /// included; the tools' table masks none of a text without their
    /// names and holds distinct names, each with words of its own.
    #[test]
    fn masks_names() {
        let tools = [
            (
                Known {
                    length: 4,
                    hash: fnv1a(b"zork"),
                },
                "game",
            ),
            (
                Known {
                    length: 3,
                    hash: fnv1a(b"qix"),
                },
                "other",
            ),
        ];
        assert_eq!(mask_with("zork-10.0", &tools), "game-10.0");
        assert_eq!(mask_with("ZORK 9 (Qix-2)", &tools), "game 9 (other-2)");
        assert_eq!(mask_with("libzorkqix.so", &tools), "libgameother.so");
        assert_eq!(mask_with("café ⇒ zor", &tools), "café ⇒ zor");
        assert_eq!(
            mask("10.0 (Ubuntu 10.0~repack-12ubuntu1)"),
            "10.0 (Ubuntu 10.0~repack-12ubuntu1)"
        );
        for (index, (name, words)) in TOOLS.iter().enumerate() {
            assert_ne!(*words, "");
            assert!(TOOLS[index + 1..].iter().all(|(other, _)| other != name));
        }
    }

    /// The driver's version is the first dotted number of the first line,
    /// in both of NVIDIA's kernel modules' wordings; none without one.
    #[test]
    fn reads_nvidia_versions() {
        let closed = "NVRM version: NVIDIA UNIX x86_64 Kernel Module  580.82.07  Thu Aug 21 2025\nGCC version: gcc 14";
        assert_eq!(nvidia_version(closed).as_deref(), Some("580.82.07"));
        let open =
            "NVRM version: NVIDIA UNIX Open Kernel Module for x86_64  590.44.01  Release Build";
        assert_eq!(nvidia_version(open).as_deref(), Some("590.44.01"));
        assert_eq!(nvidia_version("no version here"), None);
        assert_eq!(nvidia_version(""), None);
    }

    /// The layer is found exactly where the test lane runs the tests, which
    /// sets `RAVANA_LANE`, and facts are told exactly under it, whole there:
    /// the layer's version and build, Linux and its release, and the map
    /// limit; paths go to Linux and back.
    #[test]
    fn facts_are_told_under_the_layer() {
        assert_eq!(layered(), std::env::var_os("RAVANA_LANE").is_some());
        let Some(facts) = facts() else {
            assert!(!layered());
            assert!(unix_path(std::path::Path::new("C:\\")).is_none());
            assert!(dos_path("/").is_none());
            return;
        };
        assert!(layered());
        assert!(facts.version.is_some(), "{facts:?}");
        assert!(facts.build.is_some(), "{facts:?}");
        assert_eq!(facts.system.as_deref(), Some("Linux"), "{facts:?}");
        assert!(facts.release.is_some(), "{facts:?}");
        assert!(facts.map_count.is_some_and(|count| count > 0), "{facts:?}");
        let windows = dos_path("/proc/self").unwrap();
        let back = unix_path(&windows).unwrap();
        assert_eq!(back, "/proc/self", "{}", windows.display());
    }
}
