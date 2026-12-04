//! Persistent local storage: a folder of the title's own beside its
//! saves, with the room its manifest asks for, which the game sees as the
//! root of a drive. Titles rely on storage being a drive: another console
//! title keeps only what comes before the path's last `:\` and mounts
//! that, so a host folder such as `C:\Users\...` would have it write to
//! the root of `C:`. Both interface ids the game may ask for answer with
//! one object; the title asks for the second and calls the path and the
//! space with the same arguments.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::core::PCWSTR;

use super::calls::{self, AsyncBlock, Payload};
use super::{
    E_FAIL, E_INVALIDARG, E_NOT_SUFFICIENT_BUFFER, Guid, Interface, Methods, NOT_SUPPORTED, Object,
    S_OK, add_ref, identity, methods, missing,
};
use crate::com::E_ABORT;
use crate::files::drives::{self, Access};
use crate::process::record;

/// The area's provider.
pub const PROVIDER: Guid = Guid::new(
    0xf4fa_f4d4,
    0x2d04,
    0x4fce,
    [0xb3, 0xe0, 0x47, 0x4a, 0x71, 0x3a, 0x3e, 0x84],
);

/// The area's first interface id.
pub const FIRST_IID: Guid = Guid::new(
    0xd294_11df,
    0x0794,
    0x4553,
    [0x8b, 0x27, 0x95, 0xfc, 0x02, 0xd0, 0xf7, 0x5d],
);

/// The area's second interface id, the one the title asks for.
pub const SECOND_IID: Guid = Guid::new(
    0x41a4_e10c,
    0x5a7e,
    0x41d9,
    [0x8c, 0x37, 0x37, 0xbd, 0xe6, 0x2a, 0x07, 0xd6],
);

/// The room in storage, as the game reads it.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpaceInfo {
    /// What can be written now: what is left of the quota, or the disk's
    /// own free room when that is less.
    pub available_free: u64,
    /// What is left of the quota.
    pub total_free: u64,
    /// What the files under the folder take.
    pub used: u64,
    /// The quota.
    pub total: u64,
}

/// The storage folder and quota of the title record; `None` before the
/// record names a folder.
fn storage() -> Option<(std::path::PathBuf, u64)> {
    let record = record::record();
    (!record.storage.as_os_str().is_empty()).then_some((record.storage, record.quota))
}

/// The root of the drive over the storage folder, `X:\`, mounting it on a
/// free letter the first time; `None` before the record names a folder or
/// when no letter is free.
fn drive_root() -> Option<String> {
    let (folder, _) = storage()?;
    let letter = drives::mount(&folder, Access::Writable)?;
    Some(format!("{letter}:\\"))
}

/// The size of every file under `folder`, as the folder's listings give
/// them: a link counts as itself and a linked folder is not entered; an
/// entry that cannot be read counts nothing.
pub fn used(folder: &Path) -> u64 {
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

/// The bytes the caller may still write on the disk holding `folder`;
/// unlimited when Windows cannot say.
pub(super) fn disk_free(folder: &Path) -> u64 {
    let wide: Vec<u16> = folder
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut available = 0_u64;
    let asked =
        unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&raw mut available), None, None) };
    if asked.is_ok() { available } else { u64::MAX }
}

/// The room in `folder` under `quota`, or less when the disk is fuller.
pub fn space(folder: &Path, quota: u64) -> SpaceInfo {
    let used = used(folder);
    let total_free = quota.saturating_sub(used);
    SpaceInfo {
        available_free: total_free.min(disk_free(folder)),
        total_free,
        used,
        total: quota,
    }
}

/// Slot 0x18, the path's size: the length of `X:\` and its NUL.
///
/// # Safety
///
/// `out` must be null or room for a size.
unsafe extern "system" fn path_size(_this: *const Object, out: *mut usize) -> i32 {
    let Some(root) = drive_root() else {
        return NOT_SUPPORTED;
    };
    if out.is_null() {
        return E_INVALIDARG;
    }
    unsafe { out.write_unaligned(root.len() + 1) };
    S_OK
}

/// Slot 0x20, the path into the game's buffer of `size` bytes and the
/// bytes it took through `used`. A size not above the path's length
/// fails with `E_FAIL`, as on the console, where a PC gives
/// `ERROR_INSUFFICIENT_BUFFER`.
///
/// # Safety
///
/// `buffer` must be null or `size` bytes; `used` null or room for a size.
unsafe extern "system" fn path(
    _this: *const Object,
    size: usize,
    buffer: *mut u8,
    used: *mut usize,
) -> i32 {
    let Some(root) = drive_root() else {
        return NOT_SUPPORTED;
    };
    if size <= root.len() {
        return E_FAIL;
    }
    if buffer.is_null() {
        return E_NOT_SUFFICIENT_BUFFER;
    }
    unsafe { buffer.copy_from_nonoverlapping(root.as_ptr(), root.len()) };
    unsafe { buffer.wrapping_add(root.len()).write(0) };
    if !used.is_null() {
        unsafe { used.write_unaligned(root.len() + 1) };
    }
    S_OK
}

/// Slot 0x28, the room in storage.
///
/// # Safety
///
/// `out` must be null or room for the room's figures.
unsafe extern "system" fn space_info(_this: *const Object, out: *mut SpaceInfo) -> i32 {
    let Some((folder, quota)) = storage() else {
        return NOT_SUPPORTED;
    };
    if out.is_null() {
        return E_INVALIDARG;
    }
    unsafe { out.write_unaligned(space(&folder, quota)) };
    S_OK
}

/// The identity of storage's own async calls: its prompts for space.
static PROMPT: u8 = 0;

/// Slot 0x30, a prompt for `bytes` of space: nobody is there to ask, so
/// the call completes at once, `S_OK` when the bytes fit what is left of
/// the quota, else `E_ABORT`.
///
/// # Safety
///
/// `block` must be the game's async block.
unsafe extern "system" fn prompt_for_space(
    _this: *const Object,
    bytes: u64,
    block: *mut AsyncBlock,
) -> i32 {
    let fits = storage().is_some_and(|(folder, quota)| bytes <= space(&folder, quota).total_free);
    let result = if fits {
        Ok(Payload::default())
    } else {
        Err(E_ABORT)
    };
    calls::finish(block, identity(&PROMPT), result)
}

/// Slot 0x38, a prompt's result: the block's result, with no payload.
///
/// # Safety
///
/// `block` must be the game's async block of a prompt.
unsafe extern "system" fn prompt_result(_this: *const Object, block: *mut AsyncBlock) -> i32 {
    unsafe { calls::take::<()>(block, identity(&PROMPT), std::ptr::null_mut()) }
}

/// The area's methods.
static METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    path_size as *const (),
    path as *const (),
    space_info as *const (),
    prompt_for_space as *const (),
    prompt_result as *const (),
]);

/// The area's object.
static OBJECT: Object = Object::new("persistent local storage", &METHODS);

/// The area's interfaces.
pub(super) static INTERFACES: &[Interface] = &[
    (PROVIDER, FIRST_IID, &OBJECT),
    (PROVIDER, SECOND_IID, &OBJECT),
];
