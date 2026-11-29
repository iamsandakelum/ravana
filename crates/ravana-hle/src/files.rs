//! The game's own calls to the host's file functions. Paths go through the
//! console's drive letters, and anything that would change the game folder
//! is refused with `ERROR_ACCESS_DENIED`.

use std::ffi::{c_char, c_void};

use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_PATH_NOT_FOUND, HANDLE, SetLastError};

use crate::FALSE;
use crate::vfs::{self, HostPath};

/// `GENERIC_WRITE`, `GENERIC_ALL`, `MAXIMUM_ALLOWED`, `FILE_WRITE_DATA`,
/// `FILE_APPEND_DATA`, `FILE_WRITE_EA`, `FILE_WRITE_ATTRIBUTES`, `DELETE`,
/// `WRITE_DAC` and `WRITE_OWNER`: every access that can change a file.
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

/// The host functions the wrappers hand resolved paths to.
mod host {
    use std::ffi::c_void;

    use windows::Win32::Foundation::HANDLE;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        /// `CreateFileW`.
        pub(super) fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *const c_void,
            disposition: u32,
            flags: u32,
            template: HANDLE,
        ) -> HANDLE;
        /// `CreateFile2`.
        pub(super) fn CreateFile2(
            name: *const u16,
            access: u32,
            share: u32,
            disposition: u32,
            parameters: *const c_void,
        ) -> HANDLE;
        /// `CreateDirectoryW`.
        pub(super) fn CreateDirectoryW(name: *const u16, security: *const c_void) -> i32;
        /// `DeleteFileW`.
        pub(super) fn DeleteFileW(name: *const u16) -> i32;
        /// `RemoveDirectoryW`.
        pub(super) fn RemoveDirectoryW(name: *const u16) -> i32;
        /// `SetFileAttributesW`.
        pub(super) fn SetFileAttributesW(name: *const u16, attributes: u32) -> i32;
        /// `GetFileAttributesW`.
        pub(super) fn GetFileAttributesW(name: *const u16) -> u32;
        /// `GetFileAttributesExW`.
        pub(super) fn GetFileAttributesExW(name: *const u16, level: i32, data: *mut c_void) -> i32;
        /// `FindFirstFileW`.
        pub(super) fn FindFirstFileW(name: *const u16, data: *mut c_void) -> HANDLE;
        /// `FindFirstFileExW`.
        pub(super) fn FindFirstFileExW(
            name: *const u16,
            level: i32,
            data: *mut c_void,
            search: i32,
            filter: *mut c_void,
            flags: u32,
        ) -> HANDLE;
        /// `GetDiskFreeSpaceExW`.
        pub(super) fn GetDiskFreeSpaceExW(
            name: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
        /// `MoveFileExW`.
        pub(super) fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
        /// `CopyFile2`.
        pub(super) fn CopyFile2(from: *const u16, to: *const u16, parameters: *mut c_void) -> i32;
        /// `CreateHardLinkW`.
        pub(super) fn CreateHardLinkW(
            name: *const u16,
            existing: *const u16,
            security: *const c_void,
        ) -> i32;
        /// `CreateSymbolicLinkW`.
        pub(super) fn CreateSymbolicLinkW(link: *const u16, target: *const u16, flags: u32) -> u8;
    }
}

/// Ravana's replacement for the host file function `name`, if any.
pub(crate) fn find(name: &str) -> Option<*const ()> {
    let function = match name {
        "CreateFileW" => create_file_w as *const (),
        "CreateFile2" => create_file_2 as *const (),
        "CreateDirectoryW" => create_directory_w as *const (),
        "DeleteFileW" => delete_file_w as *const (),
        "RemoveDirectoryW" => remove_directory_w as *const (),
        "SetFileAttributesW" => set_file_attributes_w as *const (),
        "GetFileAttributesW" => get_file_attributes_w as *const (),
        "GetFileAttributesA" => get_file_attributes_a as *const (),
        "GetFileAttributesExW" => get_file_attributes_ex_w as *const (),
        "FindFirstFileW" => find_first_file_w as *const (),
        "FindFirstFileExW" => find_first_file_ex_w as *const (),
        "GetDiskFreeSpaceExW" => get_disk_free_space_ex_w as *const (),
        "MoveFileExW" => move_file_ex_w as *const (),
        "CopyFile2" => copy_file_2 as *const (),
        "CreateHardLinkW" => create_hard_link_w as *const (),
        "CreateSymbolicLinkW" => create_symbolic_link_w as *const (),
        "GetTempPathW" => get_temp_path_w as *const (),
        _ => return None,
    };
    Some(function)
}

/// Whether an open with `access`, `disposition` and `flags` could change
/// the file.
/// Whether an open with `access`, `disposition` and `flags` could change
/// the file.
fn writes(access: u32, disposition: u32, flags: u32) -> bool {
    access & WRITE_ACCESS != 0
        || flags & DELETE_ON_CLOSE != 0
        || !matches!(disposition, OPEN_EXISTING | OPEN_ALWAYS)
}

/// Logs a refused change to the game folder and sets the last error.
fn refuse(what: &str, path: &HostPath) {
    tracing::warn!(target: "files", path = path.display(), "refused to {what} in the game folder");
    unsafe { SetLastError(ERROR_ACCESS_DENIED) };
}

/// Sets the last error for a missing path argument.
fn no_path() {
    unsafe { SetLastError(ERROR_PATH_NOT_FOUND) };
}

/// The invalid handle value.
fn invalid_handle() -> HANDLE {
    HANDLE(-1_isize as *mut c_void)
}

/// The disposition a protected path may open with: creating is never
/// allowed there, so "open always" becomes "open existing".
fn safe_disposition(path: &HostPath, disposition: u32) -> u32 {
    if path.protected && disposition == OPEN_ALWAYS {
        OPEN_EXISTING
    } else {
        disposition
    }
}

/// Runs `change` on `path` unless it lies in the game folder.
fn change_one(path: Option<HostPath>, what: &str, change: impl FnOnce(&HostPath) -> i32) -> i32 {
    let Some(path) = path else {
        no_path();
        return FALSE;
    };
    if path.protected {
        refuse(what, &path);
        return FALSE;
    }
    change(&path)
}

/// Runs `change` on two paths unless either lies in the game folder.
fn change_two(
    first: Option<HostPath>,
    second: Option<HostPath>,
    what: &str,
    change: impl FnOnce(&HostPath, &HostPath) -> i32,
) -> i32 {
    let (Some(one), Some(two)) = (first, second) else {
        no_path();
        return FALSE;
    };
    for path in [&one, &two] {
        if path.protected {
            refuse(what, path);
            return FALSE;
        }
    }
    change(&one, &two)
}

/// Runs `read` on `path`, or gives `missing` after setting the last error.
fn read_one<T>(path: Option<HostPath>, missing: T, read: impl FnOnce(&HostPath) -> T) -> T {
    path.map_or_else(
        || {
            no_path();
            missing
        },
        |path| read(&path),
    )
}

/// The game's `CreateFileW`.
///
/// # Safety
///
/// The game's arguments to `CreateFileW`.
unsafe extern "system" fn create_file_w(
    name: *const u16,
    access: u32,
    share: u32,
    security: *const c_void,
    disposition: u32,
    flags: u32,
    template: HANDLE,
) -> HANDLE {
    let Some(path) = (unsafe { vfs::resolve_wide(name) }) else {
        no_path();
        return invalid_handle();
    };
    let disposition = safe_disposition(&path, disposition);
    if path.protected && writes(access, disposition, flags) {
        refuse("open a file for writing", &path);
        return invalid_handle();
    }
    tracing::trace!(target: "files", path = path.display(), access = format_args!("{access:#x}"), "CreateFileW");
    unsafe {
        host::CreateFileW(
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

/// The game's `CreateFile2`.
///
/// # Safety
///
/// The game's arguments to `CreateFile2`.
unsafe extern "system" fn create_file_2(
    name: *const u16,
    access: u32,
    share: u32,
    disposition: u32,
    parameters: *const c_void,
) -> HANDLE {
    let Some(path) = (unsafe { vfs::resolve_wide(name) }) else {
        no_path();
        return invalid_handle();
    };
    let flags = if parameters.is_null() {
        0
    } else {
        let mut field = [0_u8; 4];
        let source = parameters.cast::<u8>().wrapping_add(8);
        unsafe { source.copy_to_nonoverlapping(field.as_mut_ptr(), field.len()) };
        u32::from_le_bytes(field)
    };
    let disposition = safe_disposition(&path, disposition);
    if path.protected && writes(access, disposition, flags) {
        refuse("open a file for writing", &path);
        return invalid_handle();
    }
    unsafe { host::CreateFile2(path.wide.as_ptr(), access, share, disposition, parameters) }
}

/// The game's `CreateDirectoryW`.
///
/// # Safety
///
/// The game's arguments to `CreateDirectoryW`.
unsafe extern "system" fn create_directory_w(name: *const u16, security: *const c_void) -> i32 {
    let path = unsafe { vfs::resolve_wide(name) };
    change_one(path, "create a folder", |path| unsafe {
        host::CreateDirectoryW(path.wide.as_ptr(), security)
    })
}

/// The game's `DeleteFileW`.
///
/// # Safety
///
/// The game's argument to `DeleteFileW`.
unsafe extern "system" fn delete_file_w(name: *const u16) -> i32 {
    let path = unsafe { vfs::resolve_wide(name) };
    change_one(path, "delete a file", |path| unsafe {
        host::DeleteFileW(path.wide.as_ptr())
    })
}

/// The game's `RemoveDirectoryW`.
///
/// # Safety
///
/// The game's argument to `RemoveDirectoryW`.
unsafe extern "system" fn remove_directory_w(name: *const u16) -> i32 {
    let path = unsafe { vfs::resolve_wide(name) };
    change_one(path, "remove a folder", |path| unsafe {
        host::RemoveDirectoryW(path.wide.as_ptr())
    })
}

/// The game's `SetFileAttributesW`.
///
/// # Safety
///
/// The game's arguments to `SetFileAttributesW`.
unsafe extern "system" fn set_file_attributes_w(name: *const u16, attributes: u32) -> i32 {
    let path = unsafe { vfs::resolve_wide(name) };
    change_one(path, "change attributes", |path| unsafe {
        host::SetFileAttributesW(path.wide.as_ptr(), attributes)
    })
}

/// The game's `GetFileAttributesW`.
///
/// # Safety
///
/// The game's argument to `GetFileAttributesW`.
unsafe extern "system" fn get_file_attributes_w(name: *const u16) -> u32 {
    let path = unsafe { vfs::resolve_wide(name) };
    read_one(path, u32::MAX, |path| unsafe {
        host::GetFileAttributesW(path.wide.as_ptr())
    })
}

/// The game's `GetFileAttributesA`.
///
/// # Safety
///
/// The game's argument to `GetFileAttributesA`.
unsafe extern "system" fn get_file_attributes_a(name: *const c_char) -> u32 {
    let path = unsafe { vfs::resolve_narrow(name) };
    read_one(path, u32::MAX, |path| unsafe {
        host::GetFileAttributesW(path.wide.as_ptr())
    })
}

/// The game's `GetFileAttributesExW`.
///
/// # Safety
///
/// The game's arguments to `GetFileAttributesExW`.
unsafe extern "system" fn get_file_attributes_ex_w(
    name: *const u16,
    level: i32,
    data: *mut c_void,
) -> i32 {
    let path = unsafe { vfs::resolve_wide(name) };
    read_one(path, FALSE, |path| unsafe {
        host::GetFileAttributesExW(path.wide.as_ptr(), level, data)
    })
}

/// The game's `FindFirstFileW`.
///
/// # Safety
///
/// The game's arguments to `FindFirstFileW`.
unsafe extern "system" fn find_first_file_w(name: *const u16, data: *mut c_void) -> HANDLE {
    let path = unsafe { vfs::resolve_wide(name) };
    read_one(path, invalid_handle(), |path| unsafe {
        host::FindFirstFileW(path.wide.as_ptr(), data)
    })
}

/// The game's `FindFirstFileExW`.
///
/// # Safety
///
/// The game's arguments to `FindFirstFileExW`.
unsafe extern "system" fn find_first_file_ex_w(
    name: *const u16,
    level: i32,
    data: *mut c_void,
    search: i32,
    filter: *mut c_void,
    flags: u32,
) -> HANDLE {
    let path = unsafe { vfs::resolve_wide(name) };
    read_one(path, invalid_handle(), |path| unsafe {
        host::FindFirstFileExW(path.wide.as_ptr(), level, data, search, filter, flags)
    })
}

/// The game's `GetDiskFreeSpaceExW`; a null folder means the current one.
///
/// # Safety
///
/// The game's arguments to `GetDiskFreeSpaceExW`.
unsafe extern "system" fn get_disk_free_space_ex_w(
    name: *const u16,
    available: *mut u64,
    total: *mut u64,
    free: *mut u64,
) -> i32 {
    let path = unsafe { vfs::resolve_wide(name) };
    let pointer = path
        .as_ref()
        .map_or(std::ptr::null(), |path| path.wide.as_ptr());
    unsafe { host::GetDiskFreeSpaceExW(pointer, available, total, free) }
}

/// The game's `MoveFileExW`; a null target deletes the file.
///
/// # Safety
///
/// The game's arguments to `MoveFileExW`.
unsafe extern "system" fn move_file_ex_w(from: *const u16, to: *const u16, flags: u32) -> i32 {
    let source = unsafe { vfs::resolve_wide(from) };
    if to.is_null() {
        return change_one(source, "delete a file", |path| unsafe {
            host::MoveFileExW(path.wide.as_ptr(), std::ptr::null(), flags)
        });
    }
    let target = unsafe { vfs::resolve_wide(to) };
    change_two(source, target, "move a file", |one, two| unsafe {
        host::MoveFileExW(one.wide.as_ptr(), two.wide.as_ptr(), flags)
    })
}

/// The game's `CopyFile2`: copying out of the game folder is fine, into it
/// is not.
///
/// # Safety
///
/// The game's arguments to `CopyFile2`.
unsafe extern "system" fn copy_file_2(
    from: *const u16,
    to: *const u16,
    parameters: *mut c_void,
) -> i32 {
    let source = unsafe { vfs::resolve_wide(from) };
    let target = unsafe { vfs::resolve_wide(to) };
    let (Some(source), Some(target)) = (source, target) else {
        return 0x8007_0003_u32.cast_signed();
    };
    if target.protected {
        refuse("copy a file", &target);
        return 0x8007_0005_u32.cast_signed();
    }
    unsafe { host::CopyFile2(source.wide.as_ptr(), target.wide.as_ptr(), parameters) }
}

/// The game's `CreateHardLinkW`; a link to a game file would let it be
/// changed, so either side in the game folder is refused.
///
/// # Safety
///
/// The game's arguments to `CreateHardLinkW`.
unsafe extern "system" fn create_hard_link_w(
    name: *const u16,
    existing: *const u16,
    security: *const c_void,
) -> i32 {
    let link = unsafe { vfs::resolve_wide(name) };
    let target = unsafe { vfs::resolve_wide(existing) };
    change_two(link, target, "link a file", |one, two| unsafe {
        host::CreateHardLinkW(one.wide.as_ptr(), two.wide.as_ptr(), security)
    })
}

/// The game's `CreateSymbolicLinkW`.
///
/// # Safety
///
/// The game's arguments to `CreateSymbolicLinkW`.
unsafe extern "system" fn create_symbolic_link_w(
    link: *const u16,
    target: *const u16,
    flags: u32,
) -> u8 {
    let path = unsafe { vfs::resolve_wide(link) };
    let made = change_one(path, "create a link", |path| {
        i32::from(unsafe { host::CreateSymbolicLinkW(path.wide.as_ptr(), target, flags) })
    });
    u8::from(made != FALSE)
}

/// The game's `GetTempPathW`: the console's scratch drive.
///
/// # Safety
///
/// `buffer` is null or holds `length` units.
unsafe extern "system" fn get_temp_path_w(length: u32, buffer: *mut u16) -> u32 {
    const TEMP: [u16; 4] = [b'T' as u16, b':' as u16, b'\\' as u16, 0];
    let needed = u32::try_from(TEMP.len()).unwrap_or(u32::MAX);
    if buffer.is_null() || length < needed {
        return needed;
    }
    unsafe { std::ptr::copy_nonoverlapping(TEMP.as_ptr(), buffer, TEMP.len()) };
    needed - 1
}

#[cfg(test)]
mod tests {
    use super::{OPEN_ALWAYS, OPEN_EXISTING, writes};

    /// Reads are allowed; anything that can change a file is a write.
    #[test]
    fn write_detection() {
        assert!(!writes(0x8000_0000, OPEN_EXISTING, 0x80));
        assert!(!writes(0x8000_0000, OPEN_ALWAYS, 0));
        assert!(writes(0x4000_0000, OPEN_EXISTING, 0));
        assert!(writes(0x8000_0000, 2, 0));
        assert!(writes(0x8000_0000, OPEN_EXISTING, 0x0400_0000));
        assert!(writes(0x1_0000, OPEN_EXISTING, 0));
    }
}
