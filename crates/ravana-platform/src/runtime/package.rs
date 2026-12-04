//! The package area: the game's own installation, complete and
//! launchable, every chunk ready, and no other package. The package is
//! the folder of the game's executable; its identifier is the title id
//! as eight upper-case hex digits, which the game keeps and hands back.

use std::ffi::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use super::calls::{self, AsyncBlock};
use super::{
    Guid, Interface, Methods, Object, S_OK, add_ref, identity, methods, missing, put, put_text,
    text, token,
};
use crate::com::E_INVALIDARG;
use crate::process::record;

/// The area's provider.
const PROVIDER: Guid = Guid::new(
    0xaf40_6016,
    0xe850,
    0x4aa8,
    [0xa8, 0x8d, 0x2f, 0x3d, 0xcb, 0x9d, 0xac, 0x7e],
);

/// The area's interface id.
const IID: Guid = Guid::new(
    0x0b9d_556e,
    0xab70,
    0x43f4,
    [0xba, 0xa0, 0x99, 0x99, 0xac, 0x4c, 0xb0, 0x40],
);

/// "Could not resolve an identifier for the package".
const NO_PACKAGE: i32 = 0x8924_5208_u32.cast_signed();

/// The one installation monitor's handle.
static MONITOR: u8 = 0;

/// The identity of chunk installations.
static INSTALL: u8 = 0;

/// The identity of mounts.
static MOUNT: u8 = 0;

/// The installation progress the game reads.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Progress {
    /// Bytes in all.
    total: u64,
    /// Bytes installed.
    installed: u64,
    /// Bytes needed to launch.
    launch: u64,
    /// Whether it can launch.
    launchable: bool,
    /// Whether it is complete.
    completed: bool,
}

/// The package's identifier: the title id as eight upper-case hex digits;
/// empty until the record names one.
pub fn identifier() -> String {
    let id = record::record().title_id;
    if id == 0 {
        String::new()
    } else {
        format!("{id:08X}")
    }
}

/// Whether `id` is the package's identifier.
pub fn is_identifier(id: &str) -> bool {
    let ours = identifier();
    !ours.is_empty() && id.eq_ignore_ascii_case(&ours)
}

/// Whether the game's identifier at `id` names the package.
///
/// # Safety
///
/// `id` must be null or NUL-terminated.
unsafe fn ours(id: *const c_char) -> bool {
    unsafe { text(id) }.is_some_and(|id| is_identifier(&id))
}

/// The folder of the game's executable.
fn folder() -> Option<PathBuf> {
    record::image_path(record::main_image())?
        .parent()
        .map(Path::to_path_buf)
}

/// The size of every file under `folder`.
fn size(folder: &Path) -> u64 {
    let mut bytes = 0_u64;
    let mut pending = vec![folder.to_path_buf()];
    while let Some(folder) = pending.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.file_type().is_dir() {
                pending.push(entry.path());
            } else {
                bytes = bytes.saturating_add(metadata.len());
            }
        }
    }
    bytes
}

/// The package folder's size, computed once.
fn package_size() -> u64 {
    static SIZE: OnceLock<u64> = OnceLock::new();
    *SIZE.get_or_init(|| folder().map_or(0, |folder| size(&folder)))
}

/// Slot 0x18: the package's identifier into the game's buffer.
///
/// # Safety
///
/// `buffer` must be null or `size` bytes.
unsafe extern "system" fn current_identifier(
    _this: *const Object,
    size: usize,
    buffer: *mut u8,
) -> i32 {
    unsafe { put_text(&identifier(), size, buffer, std::ptr::null_mut()) }
}

/// Slot 0x20: the game is packaged.
extern "system" fn is_packaged(_this: *const Object) -> bool {
    true
}

/// Slot 0x28: an installation monitor of the package.
///
/// # Safety
///
/// `id` must be null or NUL-terminated; `out` null or room for a handle.
unsafe extern "system" fn create_monitor(
    _this: *const Object,
    id: *const c_char,
    _count: u32,
    _selectors: *const c_void,
    _interval: u32,
    _queue: *const c_void,
    out: *mut *const c_void,
) -> i32 {
    if !unsafe { ours(id) } {
        return NO_PACKAGE;
    }
    unsafe { put(out, std::ptr::from_ref(&MONITOR).cast()) }
}

/// Slot 0x30: closing the monitor does nothing.
extern "system" fn close_monitor(_this: *const Object, _monitor: *const c_void) {}

/// Slot 0x38: the progress of a complete installation.
///
/// # Safety
///
/// `out` must be null or room for the progress.
unsafe extern "system" fn progress(
    _this: *const Object,
    _monitor: *const c_void,
    out: *mut Progress,
) {
    let bytes = package_size();
    let _ = unsafe {
        put(
            out,
            Progress {
                total: bytes,
                installed: bytes,
                launch: bytes,
                launchable: true,
                completed: true,
            },
        )
    };
}

/// Slot 0x48: a progress callback that never fires.
///
/// # Safety
///
/// `out` must be null or room for a token.
unsafe extern "system" fn register_progress(
    _this: *const Object,
    _monitor: *const c_void,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> i32 {
    unsafe { put(out, token()) }
}

/// Slot 0x50: unregistering: nothing is pending.
extern "system" fn unregister_progress(
    _this: *const Object,
    _monitor: *const c_void,
    _token: u64,
    _wait: u8,
) -> bool {
    true
}

/// Slot 0x60: every chunk of the package is ready.
///
/// # Safety
///
/// `id` must be null or NUL-terminated; `out` null or room for the
/// availability.
unsafe extern "system" fn chunk_availability(
    _this: *const Object,
    id: *const c_char,
    _count: u32,
    _selectors: *const c_void,
    out: *mut u32,
) -> i32 {
    if !unsafe { ours(id) } {
        return NO_PACKAGE;
    }
    unsafe { put(out, 0) }
}

/// Slot 0x70: the install order changes nothing.
///
/// # Safety
///
/// `id` must be null or NUL-terminated.
unsafe extern "system" fn change_order(
    _this: *const Object,
    id: *const c_char,
    _count: u32,
    _selectors: *const c_void,
) -> i32 {
    if unsafe { ours(id) } {
        S_OK
    } else {
        NO_PACKAGE
    }
}

/// Slot 0x80: installing chunks finishes at once with the monitor.
///
/// # Safety
///
/// `id` must be null or NUL-terminated; `block` the game's async block.
unsafe extern "system" fn install_chunks(
    _this: *const Object,
    id: *const c_char,
    _count: u32,
    _selectors: *const c_void,
    _interval: u32,
    _quiet: bool,
    block: *mut AsyncBlock,
) -> i32 {
    let result = if unsafe { ours(id) } {
        Ok(calls::payload(&std::ptr::from_ref(&MONITOR).addr()))
    } else {
        Err(NO_PACKAGE)
    };
    calls::finish(block, identity(&INSTALL), result)
}

/// Slot 0x88: the installation's monitor.
///
/// # Safety
///
/// `block` must be the game's async block; `out` null or room for a
/// handle.
unsafe extern "system" fn install_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut usize,
) -> i32 {
    unsafe { calls::take(block, identity(&INSTALL), out) }
}

/// Slot 0x90: nothing to download, and nothing to confirm.
///
/// # Safety
///
/// `id` must be null or NUL-terminated; `bytes` and `confirm` null or room
/// for their values.
unsafe extern "system" fn download_size(
    _this: *const Object,
    id: *const c_char,
    _count: u32,
    _selectors: *const c_void,
    bytes: *mut u64,
    confirm: *mut bool,
) -> i32 {
    if !unsafe { ours(id) } {
        return NO_PACKAGE;
    }
    if !confirm.is_null() {
        unsafe { confirm.write_unaligned(false) };
    }
    unsafe { put(bytes, 0) }
}

/// Slot 0x98: uninstalling chunks removes nothing: the folder is the
/// player's, so the chunks stay ready.
///
/// # Safety
///
/// `id` must be null or NUL-terminated.
unsafe extern "system" fn uninstall_chunks(
    _this: *const Object,
    id: *const c_char,
    _count: u32,
    _selectors: *const c_void,
) -> i32 {
    if unsafe { ours(id) } {
        S_OK
    } else {
        NO_PACKAGE
    }
}

/// Slot 0xc8: no mount handle exists, as there is no other package.
extern "system" fn mount_path(
    _this: *const Object,
    _mount: *const c_void,
    _size: usize,
    _buffer: *mut u8,
) -> i32 {
    E_INVALIDARG
}

/// Slot 0xd0: closing a mount does nothing.
extern "system" fn close_mount(_this: *const Object, _mount: *const c_void) {}

/// Slot 0x110: no package is uninstalled.
///
/// # Safety
///
/// `id` must be null or NUL-terminated.
unsafe extern "system" fn uninstall_package(_this: *const Object, id: *const c_char) -> bool {
    tracing::info!(target: "runtime", id = unsafe { text(id) }, "the game asked to uninstall a package");
    false
}

/// Slot 0x128: mounting another package: none is installed.
///
/// # Safety
///
/// `id` must be null or NUL-terminated; `block` the game's async block.
unsafe extern "system" fn mount_with_ui(
    _this: *const Object,
    id: *const c_char,
    block: *mut AsyncBlock,
) -> i32 {
    tracing::info!(target: "runtime", id = unsafe { text(id) }, "the game asked to mount a package that is not installed");
    calls::finish(block, identity(&MOUNT), Err(NO_PACKAGE))
}

/// Slot 0x130: the mount's result: no package.
///
/// # Safety
///
/// `block` must be the game's async block; `out` null or room for a
/// handle.
unsafe extern "system" fn mount_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut usize,
) -> i32 {
    unsafe { calls::take(block, identity(&MOUNT), out) }
}

/// Slot 0x138: no package to list, of any kind.
extern "system" fn enumerate(
    _this: *const Object,
    _kind: u32,
    _scope: u32,
    _context: *mut c_void,
    _callback: *const c_void,
) -> i32 {
    S_OK
}

/// The area's methods.
static METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    current_identifier as *const (),
    is_packaged as *const (),
    create_monitor as *const (),
    close_monitor as *const (),
    progress as *const (),
    missing::<8> as *const (),
    register_progress as *const (),
    unregister_progress as *const (),
    missing::<11> as *const (),
    chunk_availability as *const (),
    missing::<13> as *const (),
    change_order as *const (),
    missing::<15> as *const (),
    install_chunks as *const (),
    install_result as *const (),
    download_size as *const (),
    uninstall_chunks as *const (),
    missing::<20> as *const (),
    missing::<21> as *const (),
    missing::<22> as *const (),
    missing::<23> as *const (),
    missing::<24> as *const (),
    mount_path as *const (),
    close_mount as *const (),
    missing::<27> as *const (),
    missing::<28> as *const (),
    missing::<29> as *const (),
    missing::<30> as *const (),
    missing::<31> as *const (),
    missing::<32> as *const (),
    missing::<33> as *const (),
    uninstall_package as *const (),
    missing::<35> as *const (),
    missing::<36> as *const (),
    mount_with_ui as *const (),
    mount_result as *const (),
    enumerate as *const (),
]);

/// The area's object.
static OBJECT: Object = Object::new("package", &METHODS);

/// The area's interfaces.
pub(super) static INTERFACES: &[Interface] = &[(PROVIDER, IID, &OBJECT)];

#[cfg(test)]
mod tests {
    use super::{
        NO_PACKAGE, Progress, chunk_availability, create_monitor, current_identifier, is_packaged,
        progress, register_progress, unregister_progress,
    };
    use crate::com::S_OK;
    use crate::process::record::{self, Record};
    use crate::testing::serial;

    /// Case 8.6.6: progress registrations give a token and unregister at
    /// once with or without waiting; the identifier is the title id's eight
    /// hex digits and fits 33 bytes; the game is packaged; its own chunks
    /// are ready and another package's are no package; the progress is
    /// complete and launchable with all three counts equal.
    #[test]
    fn the_package_is_complete() {
        let _serial = serial();
        record::set_record(Record {
            title_id: 0x7952_987A,
            ..Record::default()
        });
        let this = std::ptr::null();
        let none = std::ptr::null();
        let mut token = 0_u64;
        let registered =
            unsafe { register_progress(this, none, std::ptr::null_mut(), none, &raw mut token) };
        assert_eq!(registered, S_OK);
        assert_ne!(token, 0);
        assert!(unregister_progress(this, none, token, 0));
        assert!(unregister_progress(this, none, token, 1));
        let mut identifier = [0xff_u8; 33];
        let written = unsafe { current_identifier(this, 33, identifier.as_mut_ptr()) };
        assert_eq!(written, S_OK);
        assert_eq!(&identifier[..9], b"7952987A\0");
        assert!(is_packaged(this));
        let mut ready = 7_u32;
        let own = c"7952987A".as_ptr();
        assert_eq!(
            unsafe { chunk_availability(this, own, 0, none, &raw mut ready) },
            S_OK
        );
        assert_eq!(ready, 0);
        let other = c"dlc".as_ptr();
        assert_eq!(
            unsafe { chunk_availability(this, other, 0, none, &raw mut ready) },
            NO_PACKAGE
        );
        let mut monitor = std::ptr::null();
        let made = unsafe { create_monitor(this, own, 0, none, 0, none, &raw mut monitor) };
        assert_eq!(made, S_OK);
        let mut seen = Progress {
            total: 1,
            installed: 2,
            launch: 3,
            launchable: false,
            completed: false,
        };
        unsafe { progress(this, monitor, &raw mut seen) };
        assert_eq!(seen.total, seen.installed);
        assert_eq!(seen.total, seen.launch);
        assert!(seen.launchable && seen.completed);
        record::set_record(Record::default());
    }
}
