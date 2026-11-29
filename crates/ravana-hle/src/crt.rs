//! The game's own calls to the C runtime's path functions. Paths go through
//! the console's drive letters, and anything that would change the game
//! folder fails with `EACCES`.

use std::ffi::{CStr, c_char, c_void};
use std::sync::OnceLock;

use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::core::{PCSTR, w};

use crate::vfs::{self, HostPath};

/// `EACCES`.
const EACCES: i32 = 13;

/// `ENOENT`.
const ENOENT: i32 = 2;

/// `_O_WRONLY`, `_O_RDWR`, `_O_APPEND`, `_O_CREAT` and `_O_TRUNC`.
const WRITE_FLAGS: i32 = 0x1 | 0x2 | 0x8 | 0x100 | 0x200;

/// A C runtime stream.
type Stream = *mut c_void;

/// Ravana's replacement for the C runtime function `name`, if any.
pub(crate) fn find(name: &str) -> Option<*const ()> {
    let function = match name {
        "fopen" => fopen as *const (),
        "_wfopen" => wfopen as *const (),
        "_fsopen" => fsopen as *const (),
        "_wfsopen" => wfsopen as *const (),
        "_open" => open as *const (),
        "_wopen" => wopen as *const (),
        "_wstat64" => wstat64 as *const (),
        "_wchdir" => wchdir as *const (),
        "remove" => remove as *const (),
        "_wremove" => wremove as *const (),
        "_wrename" => wrename as *const (),
        "_wrmdir" => wrmdir as *const (),
        _ => return None,
    };
    Some(function)
}

/// The address of the C runtime's own `name`.
fn ucrt(name: &CStr) -> Option<usize> {
    let module = unsafe { GetModuleHandleW(w!("ucrtbase.dll")) }.ok()?;
    let found = unsafe { GetProcAddress(module, PCSTR(name.as_ptr().cast())) }?;
    Some(found as usize)
}

/// The C runtime's own function `$name` with type `$type`, looked up once.
macro_rules! host {
    ($name:literal, $type:ty) => {{
        static ADDRESS: OnceLock<usize> = OnceLock::new();
        let address = *ADDRESS.get_or_init(|| ucrt($name).unwrap_or(0));
        (address != 0).then(|| unsafe { std::mem::transmute::<usize, $type>(address) })
    }};
}

/// Sets the C runtime's `errno`.
fn set_errno(code: i32) {
    if let Some(errno) = host!(c"_errno", unsafe extern "C" fn() -> *mut i32) {
        let slot = unsafe { errno() };
        if !slot.is_null() {
            unsafe { slot.write(code) };
        }
    }
}

/// Logs a refused change to the game folder and sets `errno`.
fn refuse(what: &str, path: &HostPath) {
    tracing::warn!(target: "files", path = path.display(), "refused to {what} in the game folder");
    set_errno(EACCES);
}

/// Whether a `fopen` mode can change the file.
fn mode_writes(mode: &[u16]) -> bool {
    mode.iter()
        .any(|&unit| unit == u16::from(b'w') || unit == u16::from(b'a') || unit == u16::from(b'+'))
}

/// The NUL-terminated wide form of the narrow `mode`.
///
/// # Safety
///
/// `mode` is null or a NUL-terminated string.
unsafe fn wide_mode(mode: *const c_char) -> Option<Vec<u16>> {
    let mut units = unsafe { vfs::narrow_to_wide(mode) }?;
    units.push(0);
    Some(units)
}

/// Opens a stream on the resolved path with the wide `mode` and share flag.
///
/// # Safety
///
/// `mode` is NUL-terminated.
unsafe fn open_stream(path: Option<HostPath>, mode: &[u16], share: Option<i32>) -> Stream {
    let Some(path) = path else {
        set_errno(ENOENT);
        return std::ptr::null_mut();
    };
    if path.protected && mode_writes(mode) {
        refuse("open a file for writing", &path);
        return std::ptr::null_mut();
    }
    match share {
        Some(share) => host!(
            c"_wfsopen",
            unsafe extern "C" fn(*const u16, *const u16, i32) -> Stream
        )
        .map_or(std::ptr::null_mut(), |open| unsafe {
            open(path.wide.as_ptr(), mode.as_ptr(), share)
        }),
        None => host!(
            c"_wfopen",
            unsafe extern "C" fn(*const u16, *const u16) -> Stream
        )
        .map_or(std::ptr::null_mut(), |open| unsafe {
            open(path.wide.as_ptr(), mode.as_ptr())
        }),
    }
}

/// The game's `fopen`.
///
/// # Safety
///
/// The game's arguments to `fopen`.
unsafe extern "C" fn fopen(name: *const c_char, mode: *const c_char) -> Stream {
    let Some(mode) = (unsafe { wide_mode(mode) }) else {
        return std::ptr::null_mut();
    };
    let path = unsafe { vfs::resolve_narrow(name) };
    unsafe { open_stream(path, &mode, None) }
}

/// The game's `_wfopen`.
///
/// # Safety
///
/// The game's arguments to `_wfopen`.
unsafe extern "C" fn wfopen(name: *const u16, mode: *const u16) -> Stream {
    let Some(mut mode) = (unsafe { vfs::wide_units(mode) }) else {
        return std::ptr::null_mut();
    };
    mode.push(0);
    let path = unsafe { vfs::resolve_wide(name) };
    unsafe { open_stream(path, &mode, None) }
}

/// The game's `_fsopen`.
///
/// # Safety
///
/// The game's arguments to `_fsopen`.
unsafe extern "C" fn fsopen(name: *const c_char, mode: *const c_char, share: i32) -> Stream {
    let Some(mode) = (unsafe { wide_mode(mode) }) else {
        return std::ptr::null_mut();
    };
    let path = unsafe { vfs::resolve_narrow(name) };
    unsafe { open_stream(path, &mode, Some(share)) }
}

/// The game's `_wfsopen`.
///
/// # Safety
///
/// The game's arguments to `_wfsopen`.
unsafe extern "C" fn wfsopen(name: *const u16, mode: *const u16, share: i32) -> Stream {
    let Some(mut mode) = (unsafe { vfs::wide_units(mode) }) else {
        return std::ptr::null_mut();
    };
    mode.push(0);
    let path = unsafe { vfs::resolve_wide(name) };
    unsafe { open_stream(path, &mode, Some(share)) }
}

/// Opens a descriptor on the resolved path.
fn open_descriptor(path: Option<HostPath>, flags: i32, permission: i32) -> i32 {
    let Some(path) = path else {
        set_errno(ENOENT);
        return -1;
    };
    if path.protected && flags & WRITE_FLAGS != 0 {
        refuse("open a file for writing", &path);
        return -1;
    }
    host!(c"_wopen", unsafe extern "C" fn(*const u16, i32, i32) -> i32).map_or(-1, |open| unsafe {
        open(path.wide.as_ptr(), flags, permission)
    })
}

/// The game's `_open`.
///
/// # Safety
///
/// The game's arguments to `_open`.
unsafe extern "C" fn open(name: *const c_char, flags: i32, permission: i32) -> i32 {
    open_descriptor(unsafe { vfs::resolve_narrow(name) }, flags, permission)
}

/// The game's `_wopen`.
///
/// # Safety
///
/// The game's arguments to `_wopen`.
unsafe extern "C" fn wopen(name: *const u16, flags: i32, permission: i32) -> i32 {
    open_descriptor(unsafe { vfs::resolve_wide(name) }, flags, permission)
}

/// The game's `_wstat64`.
///
/// # Safety
///
/// The game's arguments to `_wstat64`.
unsafe extern "C" fn wstat64(name: *const u16, out: *mut c_void) -> i32 {
    let Some(path) = (unsafe { vfs::resolve_wide(name) }) else {
        set_errno(ENOENT);
        return -1;
    };
    host!(
        c"_wstat64",
        unsafe extern "C" fn(*const u16, *mut c_void) -> i32
    )
    .map_or(-1, |stat| unsafe { stat(path.wide.as_ptr(), out) })
}

/// The game's `_wchdir`.
///
/// # Safety
///
/// The game's argument to `_wchdir`.
unsafe extern "C" fn wchdir(name: *const u16) -> i32 {
    let Some(path) = (unsafe { vfs::resolve_wide(name) }) else {
        set_errno(ENOENT);
        return -1;
    };
    host!(c"_wchdir", unsafe extern "C" fn(*const u16) -> i32)
        .map_or(-1, |change| unsafe { change(path.wide.as_ptr()) })
}

/// Runs the C runtime's one-path function `$name` unless the path lies in
/// the game folder.
fn change_path(path: Option<HostPath>, what: &str, call: impl FnOnce(*const u16) -> i32) -> i32 {
    let Some(path) = path else {
        set_errno(ENOENT);
        return -1;
    };
    if path.protected {
        refuse(what, &path);
        return -1;
    }
    call(path.wide.as_ptr())
}

/// The game's `remove`.
///
/// # Safety
///
/// The game's argument to `remove`.
unsafe extern "C" fn remove(name: *const c_char) -> i32 {
    change_path(
        unsafe { vfs::resolve_narrow(name) },
        "delete a file",
        |path| {
            host!(c"_wremove", unsafe extern "C" fn(*const u16) -> i32)
                .map_or(-1, |remove| unsafe { remove(path) })
        },
    )
}

/// The game's `_wremove`.
///
/// # Safety
///
/// The game's argument to `_wremove`.
unsafe extern "C" fn wremove(name: *const u16) -> i32 {
    change_path(
        unsafe { vfs::resolve_wide(name) },
        "delete a file",
        |path| {
            host!(c"_wremove", unsafe extern "C" fn(*const u16) -> i32)
                .map_or(-1, |remove| unsafe { remove(path) })
        },
    )
}

/// The game's `_wrmdir`.
///
/// # Safety
///
/// The game's argument to `_wrmdir`.
unsafe extern "C" fn wrmdir(name: *const u16) -> i32 {
    change_path(
        unsafe { vfs::resolve_wide(name) },
        "remove a folder",
        |path| {
            host!(c"_wrmdir", unsafe extern "C" fn(*const u16) -> i32)
                .map_or(-1, |remove| unsafe { remove(path) })
        },
    )
}

/// The game's `_wrename`.
///
/// # Safety
///
/// The game's arguments to `_wrename`.
unsafe extern "C" fn wrename(from: *const u16, to: *const u16) -> i32 {
    let (Some(one), Some(two)) = (unsafe { vfs::resolve_wide(from) }, unsafe {
        vfs::resolve_wide(to)
    }) else {
        set_errno(ENOENT);
        return -1;
    };
    for path in [&one, &two] {
        if path.protected {
            refuse("rename a file", path);
            return -1;
        }
    }
    host!(
        c"_wrename",
        unsafe extern "C" fn(*const u16, *const u16) -> i32
    )
    .map_or(-1, |rename| unsafe {
        rename(one.wide.as_ptr(), two.wide.as_ptr())
    })
}

#[cfg(test)]
mod tests {
    use super::{find, mode_writes};

    /// UTF-16 of `text`.
    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    /// Read modes are reads; write, append and update modes are writes.
    #[test]
    fn modes() {
        assert!(!mode_writes(&wide("rb")));
        assert!(mode_writes(&wide("wb")));
        assert!(mode_writes(&wide("a")));
        assert!(mode_writes(&wide("r+b")));
        assert!(find("fopen").is_some());
        assert!(find("printf").is_none());
    }
}
