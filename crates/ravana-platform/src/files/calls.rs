//! The game's calls to Windows' file functions that take paths. A path on
//! a drive goes to Windows in its host form and any other as it is; a call
//! that could change what a protected path names is refused with
//! `ERROR_ACCESS_DENIED`. A narrow path on a drive goes to the wide twin
//! with its host form, never through these wrappers again: were the host
//! folder itself on a mounted letter, a second pass would rewrite it again
//! and miss.

use std::ffi::{c_char, c_void};

use windows::Win32::Foundation::HANDLE;

use super::drives::{self, HostPath, Narrow};
use crate::ffi;

/// Every access that can change a file: `GENERIC_WRITE`, `GENERIC_ALL`,
/// `MAXIMUM_ALLOWED`, `FILE_WRITE_DATA`, `FILE_APPEND_DATA`,
/// `FILE_WRITE_EA`, `FILE_WRITE_ATTRIBUTES`, `DELETE`, `WRITE_DAC` and
/// `WRITE_OWNER`.
const WRITE_ACCESS: u32 = 0x4000_0000
    | 0x1000_0000
    | 0x0200_0000
    | 0x2
    | 0x4
    | 0x10
    | 0x100
    | 0x1_0000
    | 0x4_0000
    | 0x8_0000;

/// `FILE_FLAG_DELETE_ON_CLOSE`.
const DELETE_ON_CLOSE: u32 = 0x0400_0000;

/// `OPEN_EXISTING`.
const OPEN_EXISTING: u32 = 3;

/// `OPEN_ALWAYS`.
const OPEN_ALWAYS: u32 = 4;

/// `ERROR_PATH_NOT_FOUND`.
const PATH_NOT_FOUND: u32 = 3;

/// `ERROR_ACCESS_DENIED`.
const ACCESS_DENIED: u32 = 5;

/// `HRESULT_FROM_WIN32(ERROR_PATH_NOT_FOUND)`.
const PATH_NOT_FOUND_RESULT: i32 = 0x8007_0003_u32.cast_signed();

/// `HRESULT_FROM_WIN32(ERROR_ACCESS_DENIED)`.
const ACCESS_DENIED_RESULT: i32 = 0x8007_0005_u32.cast_signed();

/// `INVALID_FILE_ATTRIBUTES`.
const NO_ATTRIBUTES: u32 = u32::MAX;

/// `T:\` and its NUL: the console's scratch drive, as `GetTempPathW` gives it.
const TEMP: [u16; 4] = [0x54, 0x3A, 0x5C, 0];

/// `CreateFileW` and `CreateFileA`, by the type of their path.
type CreateFile<P> =
    unsafe extern "system" fn(P, u32, u32, *const c_void, u32, u32, HANDLE) -> HANDLE;

/// A function of one path giving a `BOOL`.
type OnePath<P> = unsafe extern "system" fn(P) -> i32;

/// `GetFileAttributesW` and `GetFileAttributesA`.
type Attributes<P> = unsafe extern "system" fn(P) -> u32;

/// `INVALID_HANDLE_VALUE`.
fn invalid_handle() -> HANDLE {
    HANDLE(std::ptr::without_provenance_mut(usize::MAX))
}

/// Whether an open with `access`, `disposition` and `flags` could change
/// the file.
pub fn writes(access: u32, disposition: u32, flags: u32) -> bool {
    access & WRITE_ACCESS != 0
        || flags & DELETE_ON_CLOSE != 0
        || !matches!(disposition, OPEN_EXISTING | OPEN_ALWAYS)
}

/// Logs a refused change and sets the last error.
fn refuse(what: &str, path: &str) {
    tracing::warn!(target: "files", path, "refused to {what}: the game may not change it");
    ffi::set_last_error(ACCESS_DENIED);
}

/// Sets the last error for a missing path.
fn no_path() {
    ffi::set_last_error(PATH_NOT_FOUND);
}

/// The disposition an open may go on with, or `None` when it is refused
/// as able to change a protected path. There nothing is created, so "open
/// always" becomes "open existing". A plain read of an existing file is
/// never checked.
fn open_as(
    protected: impl FnOnce() -> bool,
    access: u32,
    disposition: u32,
    flags: u32,
    shown: impl FnOnce() -> String,
) -> Option<u32> {
    if (disposition == OPEN_EXISTING && !writes(access, disposition, flags)) || !protected() {
        return Some(disposition);
    }
    let disposition = if disposition == OPEN_ALWAYS {
        OPEN_EXISTING
    } else {
        disposition
    };
    if writes(access, disposition, flags) {
        refuse("open a file for writing", &shown());
        return None;
    }
    Some(disposition)
}

/// Runs `change` on `path` unless it is protected; a `BOOL`.
fn change_one(path: Option<HostPath>, what: &str, change: impl FnOnce(&HostPath) -> i32) -> i32 {
    let Some(path) = path else {
        no_path();
        return 0;
    };
    if path.protected() {
        refuse(what, &path.display());
        return 0;
    }
    change(&path)
}

/// Runs `change` on two paths unless either is protected; a `BOOL`.
fn change_two(
    first: Option<HostPath>,
    second: Option<HostPath>,
    what: &str,
    change: impl FnOnce(&HostPath, &HostPath) -> i32,
) -> i32 {
    let (Some(one), Some(two)) = (first, second) else {
        no_path();
        return 0;
    };
    for path in [&one, &two] {
        if path.protected() {
            refuse(what, &path.display());
            return 0;
        }
    }
    change(&one, &two)
}

/// `CreateFileW`.
///
/// # Safety
///
/// The game's arguments to `CreateFileW`.
pub unsafe extern "system" fn create_file_w(
    name: *const u16,
    access: u32,
    share: u32,
    security: *const c_void,
    disposition: u32,
    flags: u32,
    template: HANDLE,
) -> HANDLE {
    let Some(path) = (unsafe { drives::wide_path(name) }) else {
        no_path();
        return invalid_handle();
    };
    let Some(disposition) = open_as(
        || path.protected(),
        access,
        disposition,
        flags,
        || path.display(),
    ) else {
        return invalid_handle();
    };
    let create = system!("kernel32.dll", "CreateFileW", CreateFile<*const u16>);
    unsafe {
        create(
            path.wide.as_ptr(),
            access,
            share,
            security,
            disposition,
            flags,
            template,
        )
    }
}

/// `CreateFileA`.
///
/// # Safety
///
/// The game's arguments to `CreateFileA`.
pub unsafe extern "system" fn create_file_a(
    name: *const c_char,
    access: u32,
    share: u32,
    security: *const c_void,
    disposition: u32,
    flags: u32,
    template: HANDLE,
) -> HANDLE {
    let Some(path) = (unsafe { drives::narrow_path(name) }) else {
        no_path();
        return invalid_handle();
    };
    let Some(disposition) = open_as(
        || path.protected(),
        access,
        disposition,
        flags,
        || path.display(),
    ) else {
        return invalid_handle();
    };
    match &path {
        Narrow::Rewritten(host) => {
            let create = system!("kernel32.dll", "CreateFileW", CreateFile<*const u16>);
            unsafe {
                create(
                    host.wide.as_ptr(),
                    access,
                    share,
                    security,
                    disposition,
                    flags,
                    template,
                )
            }
        }
        Narrow::Plain(_) => {
            let create = system!("kernel32.dll", "CreateFileA", CreateFile<*const c_char>);
            unsafe { create(name, access, share, security, disposition, flags, template) }
        }
    }
}

/// The flags of `CreateFile2`'s extended parameters, 0 without them.
///
/// # Safety
///
/// `parameters` must be null or point at `CREATEFILE2_EXTENDED_PARAMETERS`.
unsafe fn extended_flags(parameters: *const c_void) -> u32 {
    if parameters.is_null() {
        return 0;
    }
    let mut field = [0_u8; 4];
    let source = parameters.cast::<u8>().wrapping_add(8);
    unsafe { source.copy_to_nonoverlapping(field.as_mut_ptr(), field.len()) };
    u32::from_le_bytes(field)
}

/// `CreateFile2`, which the video middleware uses.
///
/// # Safety
///
/// The game's arguments to `CreateFile2`.
pub unsafe extern "system" fn create_file_2(
    name: *const u16,
    access: u32,
    share: u32,
    disposition: u32,
    parameters: *const c_void,
) -> HANDLE {
    let Some(path) = (unsafe { drives::wide_path(name) }) else {
        no_path();
        return invalid_handle();
    };
    let flags = unsafe { extended_flags(parameters) };
    let Some(disposition) = open_as(
        || path.protected(),
        access,
        disposition,
        flags,
        || path.display(),
    ) else {
        return invalid_handle();
    };
    let create = system!(
        "kernel32.dll",
        "CreateFile2",
        unsafe extern "system" fn(*const u16, u32, u32, u32, *const c_void) -> HANDLE
    );
    unsafe { create(path.wide.as_ptr(), access, share, disposition, parameters) }
}

/// `DeleteFileW`.
///
/// # Safety
///
/// The game's argument to `DeleteFileW`.
pub unsafe extern "system" fn delete_file_w(name: *const u16) -> i32 {
    let path = unsafe { drives::wide_path(name) };
    change_one(path, "delete a file", |path| {
        let delete = system!("kernel32.dll", "DeleteFileW", OnePath<*const u16>);
        unsafe { delete(path.wide.as_ptr()) }
    })
}

/// `DeleteFileA`.
///
/// # Safety
///
/// The game's argument to `DeleteFileA`.
pub unsafe extern "system" fn delete_file_a(name: *const c_char) -> i32 {
    let Some(path) = (unsafe { drives::narrow_path(name) }) else {
        no_path();
        return 0;
    };
    if path.protected() {
        refuse("delete a file", &path.display());
        return 0;
    }
    match &path {
        Narrow::Rewritten(host) => {
            let delete = system!("kernel32.dll", "DeleteFileW", OnePath<*const u16>);
            unsafe { delete(host.wide.as_ptr()) }
        }
        Narrow::Plain(_) => {
            let delete = system!("kernel32.dll", "DeleteFileA", OnePath<*const c_char>);
            unsafe { delete(name) }
        }
    }
}

/// `RemoveDirectoryW`.
///
/// # Safety
///
/// The game's argument to `RemoveDirectoryW`.
pub unsafe extern "system" fn remove_directory_w(name: *const u16) -> i32 {
    let path = unsafe { drives::wide_path(name) };
    change_one(path, "remove a folder", |path| {
        let remove = system!("kernel32.dll", "RemoveDirectoryW", OnePath<*const u16>);
        unsafe { remove(path.wide.as_ptr()) }
    })
}

/// `SetFileAttributesW`.
///
/// # Safety
///
/// The game's arguments to `SetFileAttributesW`.
pub unsafe extern "system" fn set_file_attributes_w(name: *const u16, attributes: u32) -> i32 {
    let path = unsafe { drives::wide_path(name) };
    change_one(path, "change a file's attributes", |path| {
        let set = system!(
            "kernel32.dll",
            "SetFileAttributesW",
            unsafe extern "system" fn(*const u16, u32) -> i32
        );
        unsafe { set(path.wide.as_ptr(), attributes) }
    })
}

/// `CreateDirectoryW`.
///
/// # Safety
///
/// The game's arguments to `CreateDirectoryW`.
pub unsafe extern "system" fn create_directory_w(name: *const u16, security: *const c_void) -> i32 {
    let path = unsafe { drives::wide_path(name) };
    change_one(path, "create a folder", |path| {
        let create = system!(
            "kernel32.dll",
            "CreateDirectoryW",
            unsafe extern "system" fn(*const u16, *const c_void) -> i32
        );
        unsafe { create(path.wide.as_ptr(), security) }
    })
}

/// `GetFileAttributesW`.
///
/// # Safety
///
/// The game's argument to `GetFileAttributesW`.
pub unsafe extern "system" fn get_file_attributes_w(name: *const u16) -> u32 {
    let Some(path) = (unsafe { drives::wide_path(name) }) else {
        no_path();
        return NO_ATTRIBUTES;
    };
    let get = system!("kernel32.dll", "GetFileAttributesW", Attributes<*const u16>);
    unsafe { get(path.wide.as_ptr()) }
}

/// `GetFileAttributesA`.
///
/// # Safety
///
/// The game's argument to `GetFileAttributesA`.
pub unsafe extern "system" fn get_file_attributes_a(name: *const c_char) -> u32 {
    match unsafe { drives::narrow_path(name) } {
        None => {
            no_path();
            NO_ATTRIBUTES
        }
        Some(Narrow::Rewritten(host)) => {
            let get = system!("kernel32.dll", "GetFileAttributesW", Attributes<*const u16>);
            unsafe { get(host.wide.as_ptr()) }
        }
        Some(Narrow::Plain(_)) => {
            let get = system!(
                "kernel32.dll",
                "GetFileAttributesA",
                Attributes<*const c_char>
            );
            unsafe { get(name) }
        }
    }
}

/// `GetFileAttributesExW`.
///
/// # Safety
///
/// The game's arguments to `GetFileAttributesExW`.
pub unsafe extern "system" fn get_file_attributes_ex_w(
    name: *const u16,
    level: i32,
    data: *mut c_void,
) -> i32 {
    let Some(path) = (unsafe { drives::wide_path(name) }) else {
        no_path();
        return 0;
    };
    let get = system!(
        "kernel32.dll",
        "GetFileAttributesExW",
        unsafe extern "system" fn(*const u16, i32, *mut c_void) -> i32
    );
    unsafe { get(path.wide.as_ptr(), level, data) }
}

/// `FindFirstFileW`.
///
/// # Safety
///
/// The game's arguments to `FindFirstFileW`.
pub unsafe extern "system" fn find_first_file_w(name: *const u16, data: *mut c_void) -> HANDLE {
    let Some(path) = (unsafe { drives::wide_path(name) }) else {
        no_path();
        return invalid_handle();
    };
    let find = system!(
        "kernel32.dll",
        "FindFirstFileW",
        unsafe extern "system" fn(*const u16, *mut c_void) -> HANDLE
    );
    unsafe { find(path.wide.as_ptr(), data) }
}

/// `FindFirstFileExW`.
///
/// # Safety
///
/// The game's arguments to `FindFirstFileExW`.
pub unsafe extern "system" fn find_first_file_ex_w(
    name: *const u16,
    level: i32,
    data: *mut c_void,
    search: i32,
    filter: *mut c_void,
    flags: u32,
) -> HANDLE {
    let Some(path) = (unsafe { drives::wide_path(name) }) else {
        no_path();
        return invalid_handle();
    };
    let find = system!(
        "kernel32.dll",
        "FindFirstFileExW",
        unsafe extern "system" fn(*const u16, i32, *mut c_void, i32, *mut c_void, u32) -> HANDLE
    );
    unsafe { find(path.wide.as_ptr(), level, data, search, filter, flags) }
}

/// `GetDiskFreeSpaceExW`; a null folder means the current one.
///
/// # Safety
///
/// The game's arguments to `GetDiskFreeSpaceExW`.
pub unsafe extern "system" fn get_disk_free_space_ex_w(
    name: *const u16,
    available: *mut u64,
    total: *mut u64,
    free: *mut u64,
) -> i32 {
    let path = unsafe { drives::wide_path(name) };
    let pointer = path
        .as_ref()
        .map_or(std::ptr::null(), |path| path.wide.as_ptr());
    let get = system!(
        "kernel32.dll",
        "GetDiskFreeSpaceExW",
        unsafe extern "system" fn(*const u16, *mut u64, *mut u64, *mut u64) -> i32
    );
    unsafe { get(pointer, available, total, free) }
}

/// The volume root `X:\` a rewritten path starting `X:` and a separator
/// lies on, with a NUL; `None` for any other path.
pub fn volume_root(path: &HostPath) -> Option<[u16; 4]> {
    if !path.rewritten {
        return None;
    }
    let [letter, colon, separator, ..] = path.wide[..] else {
        return None;
    };
    let is_letter = u8::try_from(letter).is_ok_and(|byte| byte.is_ascii_alphabetic());
    let separated = separator == u16::from(b'\\') || separator == u16::from(b'/');
    (is_letter && colon == u16::from(b':') && separated).then_some([
        letter,
        colon,
        u16::from(b'\\'),
        0,
    ])
}

/// `GetDiskFreeSpaceW`: the call wants a volume root, so a rewritten path
/// on a lettered host folder is cut to that folder's volume root.
///
/// # Safety
///
/// The game's arguments to `GetDiskFreeSpaceW`.
pub unsafe extern "system" fn get_disk_free_space_w(
    name: *const u16,
    sectors: *mut u32,
    bytes: *mut u32,
    free: *mut u32,
    clusters: *mut u32,
) -> i32 {
    let path = unsafe { drives::wide_path(name) };
    let root = path.as_ref().and_then(volume_root);
    let pointer = match (&root, &path) {
        (Some(root), _) => root.as_ptr(),
        (None, Some(path)) => path.wide.as_ptr(),
        (None, None) => std::ptr::null(),
    };
    let get = system!(
        "kernel32.dll",
        "GetDiskFreeSpaceW",
        unsafe extern "system" fn(*const u16, *mut u32, *mut u32, *mut u32, *mut u32) -> i32
    );
    unsafe { get(pointer, sectors, bytes, free, clusters) }
}

/// `MoveFileExW`; a null target deletes the file.
///
/// # Safety
///
/// The game's arguments to `MoveFileExW`.
pub unsafe extern "system" fn move_file_ex_w(from: *const u16, to: *const u16, flags: u32) -> i32 {
    let source = unsafe { drives::wide_path(from) };
    let rename = system!(
        "kernel32.dll",
        "MoveFileExW",
        unsafe extern "system" fn(*const u16, *const u16, u32) -> i32
    );
    if to.is_null() {
        return change_one(source, "delete a file", |path| unsafe {
            rename(path.wide.as_ptr(), std::ptr::null(), flags)
        });
    }
    let target = unsafe { drives::wide_path(to) };
    change_two(source, target, "move a file", |one, two| unsafe {
        rename(one.wide.as_ptr(), two.wide.as_ptr(), flags)
    })
}

/// `SetCurrentDirectoryA`.
///
/// # Safety
///
/// The game's argument to `SetCurrentDirectoryA`.
pub unsafe extern "system" fn set_current_directory_a(name: *const c_char) -> i32 {
    if let Some(Narrow::Rewritten(host)) = unsafe { drives::narrow_path(name) } {
        let set = system!("kernel32.dll", "SetCurrentDirectoryW", OnePath<*const u16>);
        unsafe { set(host.wide.as_ptr()) }
    } else {
        let set = system!(
            "kernel32.dll",
            "SetCurrentDirectoryA",
            OnePath<*const c_char>
        );
        unsafe { set(name) }
    }
}

/// `CopyFile2`: copying out of a protected place is fine, into one is not.
///
/// # Safety
///
/// The game's arguments to `CopyFile2`.
pub unsafe extern "system" fn copy_file_2(
    from: *const u16,
    to: *const u16,
    parameters: *mut c_void,
) -> i32 {
    let source = unsafe { drives::wide_path(from) };
    let target = unsafe { drives::wide_path(to) };
    let (Some(source), Some(target)) = (source, target) else {
        return PATH_NOT_FOUND_RESULT;
    };
    if target.protected() {
        refuse("copy a file", &target.display());
        return ACCESS_DENIED_RESULT;
    }
    let copy = system!(
        "kernel32.dll",
        "CopyFile2",
        unsafe extern "system" fn(*const u16, *const u16, *mut c_void) -> i32
    );
    unsafe { copy(source.wide.as_ptr(), target.wide.as_ptr(), parameters) }
}

/// `CreateHardLinkW`: a link to a protected file would let it change, so
/// either side being protected refuses it.
///
/// # Safety
///
/// The game's arguments to `CreateHardLinkW`.
pub unsafe extern "system" fn create_hard_link_w(
    name: *const u16,
    existing: *const u16,
    security: *const c_void,
) -> i32 {
    let link = unsafe { drives::wide_path(name) };
    let target = unsafe { drives::wide_path(existing) };
    change_two(link, target, "link a file", |one, two| {
        let create = system!(
            "kernel32.dll",
            "CreateHardLinkW",
            unsafe extern "system" fn(*const u16, *const u16, *const c_void) -> i32
        );
        unsafe { create(one.wide.as_ptr(), two.wide.as_ptr(), security) }
    })
}

/// Where a symbolic link at `link` to `target` leads: the target as a
/// title path, or beside the link when it is relative.
fn link_leads_to(link: &HostPath, target: &[u16]) -> HostPath {
    let target = HostPath::new(target);
    let relative =
        !target.rewritten && !matches!(target.wide[..], [_, 0x3A, ..] | [0x5C | 0x2F, ..]);
    if !relative {
        return target;
    }
    let end = link.wide.len().saturating_sub(1);
    let folder = link.wide[..end]
        .iter()
        .rposition(|&unit| unit == 0x5C || unit == 0x2F)
        .map_or(&[][..], |at| &link.wide[..=at]);
    HostPath {
        wide: folder.iter().chain(&target.wide).copied().collect(),
        rewritten: false,
    }
}

/// `CreateSymbolicLinkW`: a link is refused when it lies in a protected
/// place or leads to one, since writes through it would change what it
/// leads to.
///
/// # Safety
///
/// The game's arguments to `CreateSymbolicLinkW`.
pub unsafe extern "system" fn create_symbolic_link_w(
    name: *const u16,
    target: *const u16,
    flags: u32,
) -> u8 {
    let link = unsafe { drives::wide_path(name) };
    let leads = link.as_ref().and_then(|link| {
        let units = unsafe { ffi::wide_units(target) }?;
        Some(link_leads_to(link, &units))
    });
    let made = change_two(link, leads, "make a link", |one, _| {
        let create = system!(
            "kernel32.dll",
            "CreateSymbolicLinkW",
            unsafe extern "system" fn(*const u16, *const u16, u32) -> u8
        );
        i32::from(unsafe { create(one.wide.as_ptr(), target, flags) })
    });
    u8::from(made != 0)
}

/// `GetTempPathW`: the console's scratch drive, `T:\`.
///
/// # Safety
///
/// `buffer` must be null or hold `length` units.
pub unsafe extern "system" fn get_temp_path_w(length: u32, buffer: *mut u16) -> u32 {
    let needed = u32::try_from(TEMP.len()).unwrap_or(u32::MAX);
    if buffer.is_null() || length < needed {
        return needed;
    }
    unsafe { std::ptr::copy_nonoverlapping(TEMP.as_ptr(), buffer, TEMP.len()) };
    needed - 1
}

/// This part's exports, by name.
pub(super) fn exports() -> Vec<(&'static str, usize)> {
    vec![
        ("CreateFileW", create_file_w as *const () as usize),
        ("CreateFileA", create_file_a as *const () as usize),
        ("CreateFile2", create_file_2 as *const () as usize),
        ("DeleteFileW", delete_file_w as *const () as usize),
        ("DeleteFileA", delete_file_a as *const () as usize),
        ("RemoveDirectoryW", remove_directory_w as *const () as usize),
        (
            "SetFileAttributesW",
            set_file_attributes_w as *const () as usize,
        ),
        ("CreateDirectoryW", create_directory_w as *const () as usize),
        (
            "GetFileAttributesW",
            get_file_attributes_w as *const () as usize,
        ),
        (
            "GetFileAttributesA",
            get_file_attributes_a as *const () as usize,
        ),
        (
            "GetFileAttributesExW",
            get_file_attributes_ex_w as *const () as usize,
        ),
        ("FindFirstFileW", find_first_file_w as *const () as usize),
        (
            "FindFirstFileExW",
            find_first_file_ex_w as *const () as usize,
        ),
        (
            "GetDiskFreeSpaceExW",
            get_disk_free_space_ex_w as *const () as usize,
        ),
        (
            "GetDiskFreeSpaceW",
            get_disk_free_space_w as *const () as usize,
        ),
        ("MoveFileExW", move_file_ex_w as *const () as usize),
        (
            "SetCurrentDirectoryA",
            set_current_directory_a as *const () as usize,
        ),
        ("CopyFile2", copy_file_2 as *const () as usize),
        ("CreateHardLinkW", create_hard_link_w as *const () as usize),
        (
            "CreateSymbolicLinkW",
            create_symbolic_link_w as *const () as usize,
        ),
        ("GetTempPathW", get_temp_path_w as *const () as usize),
    ]
}
