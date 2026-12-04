//! The game's calls to the C runtime's functions that take paths, and to
//! the C++ library's file opener under `std::basic_filebuf::open`. A path
//! on a drive goes to the wide function with its host form and any other
//! to the function the game called, as it is; a call that could change
//! what a protected path names fails with `EACCES`. Narrow modes are
//! widened byte by byte.

use std::ffi::{c_char, c_void};

use super::drives::{self, HostPath, Narrow};
use crate::ffi;

/// `ENOENT`.
const ENOENT: i32 = 2;

/// `EACCES`.
const EACCES: i32 = 13;

/// `_O_WRONLY`, `_O_RDWR`, `_O_APPEND`, `_O_CREAT` and `_O_TRUNC`: the
/// flags of a descriptor that can write.
const WRITE_FLAGS: i32 = 0x1 | 0x2 | 0x8 | 0x100 | 0x200;

/// `ios_base::out`, `ios_base::app` and `ios_base::trunc`: the modes of a
/// C++ stream that can write.
const STREAM_WRITES: i32 = 0x2 | 0x8 | 0x10;

/// The C++ library's narrow `std::_Fiopen`.
const FIOPEN_NARROW: &str = "?_Fiopen@std@@YAPEAU_iobuf@@PEBDHH@Z";

/// The C++ library's wide `std::_Fiopen`.
const FIOPEN_WIDE: &str = "?_Fiopen@std@@YAPEAU_iobuf@@PEB_WHH@Z";

/// A C runtime stream.
type Stream = *mut c_void;

/// `_wfopen` and `fopen`, by the type of their strings.
type Open<P> = unsafe extern "C" fn(P, P) -> Stream;

/// `_wfopen_s` and `fopen_s`.
type OpenSafe<P> = unsafe extern "C" fn(*mut Stream, P, P) -> i32;

/// `_wfsopen` and `_fsopen`.
type OpenShared<P> = unsafe extern "C" fn(P, P, i32) -> Stream;

/// `_wopen` and `_open`.
type OpenLow<P> = unsafe extern "C" fn(P, i32, i32) -> i32;

/// A function of one path giving 0 or -1.
type OnePath<P> = unsafe extern "C" fn(P) -> i32;

/// `_wstat64`, `_wstat64i32` and `_stat64i32`.
type Stat<P> = unsafe extern "C" fn(P, *mut c_void) -> i32;

/// The two `std::_Fiopen`s.
type Fiopen<P> = unsafe extern "C" fn(P, i32, i32) -> Stream;

/// Sets the C runtime's `errno`.
fn set_errno(code: i32) {
    let errno = system!("ucrtbase.dll", "_errno", unsafe extern "C" fn() -> *mut i32);
    let slot = unsafe { errno() };
    if !slot.is_null() {
        unsafe { slot.write(code) };
    }
}

/// Logs a refused change and sets `errno`.
fn refuse(what: &str, path: &str) {
    tracing::warn!(target: "files", path, "refused to {what}: the game may not change it");
    set_errno(EACCES);
}

/// Whether a `fopen` mode can change the file.
pub fn mode_writes(mode: &[u16]) -> bool {
    mode.iter()
        .any(|&unit| matches!(u8::try_from(unit), Ok(b'w' | b'a' | b'+')))
}

/// The narrow `mode` widened byte by byte, with its NUL.
///
/// # Safety
///
/// `mode` must be null or a NUL-terminated string.
unsafe fn widened(mode: *const c_char) -> Option<Vec<u16>> {
    let bytes = unsafe { ffi::narrow_bytes(mode) }?;
    Some(
        bytes
            .into_iter()
            .map(u16::from)
            .chain(std::iter::once(0))
            .collect(),
    )
}

/// The wide `mode` with its NUL.
///
/// # Safety
///
/// `mode` must be null or a NUL-terminated UTF-16 string.
unsafe fn wide_mode(mode: *const u16) -> Option<Vec<u16>> {
    let mut units = unsafe { ffi::wide_units(mode) }?;
    units.push(0);
    Some(units)
}

/// Whether an open is refused: one `writing` of a path that `protected`
/// says the game may not change. A read is never checked.
fn refused(
    writing: bool,
    protected: impl FnOnce() -> bool,
    shown: impl FnOnce() -> String,
) -> bool {
    if writing && protected() {
        refuse("open a file for writing", &shown());
        return true;
    }
    false
}

/// `_wfopen` of a resolved path.
fn open_wide(path: &HostPath, mode: &[u16]) -> Stream {
    if refused(mode_writes(mode), || path.protected(), || path.display()) {
        return std::ptr::null_mut();
    }
    let open = system!("ucrtbase.dll", "_wfopen", Open<*const u16>);
    unsafe { open(path.wide.as_ptr(), mode.as_ptr()) }
}

/// `fopen`.
///
/// # Safety
///
/// The game's arguments to `fopen`.
pub unsafe extern "C" fn fopen(name: *const c_char, mode: *const c_char) -> Stream {
    let (Some(path), Some(wide)) = (unsafe { drives::narrow_path(name) }, unsafe {
        widened(mode)
    }) else {
        set_errno(ENOENT);
        return std::ptr::null_mut();
    };
    match &path {
        Narrow::Rewritten(host) => open_wide(host, &wide),
        Narrow::Plain(_) => {
            if refused(mode_writes(&wide), || path.protected(), || path.display()) {
                return std::ptr::null_mut();
            }
            let open = system!("ucrtbase.dll", "fopen", Open<*const c_char>);
            unsafe { open(name, mode) }
        }
    }
}

/// `_wfopen`.
///
/// # Safety
///
/// The game's arguments to `_wfopen`.
pub unsafe extern "C" fn wfopen(name: *const u16, mode: *const u16) -> Stream {
    let (Some(path), Some(mode)) = (unsafe { drives::wide_path(name) }, unsafe {
        wide_mode(mode)
    }) else {
        set_errno(ENOENT);
        return std::ptr::null_mut();
    };
    open_wide(&path, &mode)
}

/// Writes a null stream through `out` and returns `code`.
///
/// # Safety
///
/// `out` must be null or room for a stream pointer.
unsafe fn failed_safe(out: *mut Stream, code: i32) -> i32 {
    if !out.is_null() {
        unsafe { out.write(std::ptr::null_mut()) };
    }
    code
}

/// `_wfopen_s` of a resolved path.
///
/// # Safety
///
/// `out` must be null or room for a stream pointer.
unsafe fn open_wide_safe(out: *mut Stream, path: &HostPath, mode: &[u16]) -> i32 {
    if refused(mode_writes(mode), || path.protected(), || path.display()) {
        return unsafe { failed_safe(out, EACCES) };
    }
    let open = system!("ucrtbase.dll", "_wfopen_s", OpenSafe<*const u16>);
    unsafe { open(out, path.wide.as_ptr(), mode.as_ptr()) }
}

/// `fopen_s`.
///
/// # Safety
///
/// The game's arguments to `fopen_s`.
pub unsafe extern "C" fn fopen_s(
    out: *mut Stream,
    name: *const c_char,
    mode: *const c_char,
) -> i32 {
    let (Some(path), Some(wide)) = (unsafe { drives::narrow_path(name) }, unsafe {
        widened(mode)
    }) else {
        set_errno(ENOENT);
        return unsafe { failed_safe(out, ENOENT) };
    };
    match &path {
        Narrow::Rewritten(host) => unsafe { open_wide_safe(out, host, &wide) },
        Narrow::Plain(_) => {
            if refused(mode_writes(&wide), || path.protected(), || path.display()) {
                return unsafe { failed_safe(out, EACCES) };
            }
            let open = system!("ucrtbase.dll", "fopen_s", OpenSafe<*const c_char>);
            unsafe { open(out, name, mode) }
        }
    }
}

/// `_wfopen_s`.
///
/// # Safety
///
/// The game's arguments to `_wfopen_s`.
pub unsafe extern "C" fn wfopen_s(out: *mut Stream, name: *const u16, mode: *const u16) -> i32 {
    let (Some(path), Some(mode)) = (unsafe { drives::wide_path(name) }, unsafe {
        wide_mode(mode)
    }) else {
        set_errno(ENOENT);
        return unsafe { failed_safe(out, ENOENT) };
    };
    unsafe { open_wide_safe(out, &path, &mode) }
}

/// `_wfsopen` of a resolved path.
fn open_wide_shared(path: &HostPath, mode: &[u16], share: i32) -> Stream {
    if refused(mode_writes(mode), || path.protected(), || path.display()) {
        return std::ptr::null_mut();
    }
    let open = system!("ucrtbase.dll", "_wfsopen", OpenShared<*const u16>);
    unsafe { open(path.wide.as_ptr(), mode.as_ptr(), share) }
}

/// `_fsopen`.
///
/// # Safety
///
/// The game's arguments to `_fsopen`.
pub unsafe extern "C" fn fsopen(name: *const c_char, mode: *const c_char, share: i32) -> Stream {
    let (Some(path), Some(wide)) = (unsafe { drives::narrow_path(name) }, unsafe {
        widened(mode)
    }) else {
        set_errno(ENOENT);
        return std::ptr::null_mut();
    };
    match &path {
        Narrow::Rewritten(host) => open_wide_shared(host, &wide, share),
        Narrow::Plain(_) => {
            if refused(mode_writes(&wide), || path.protected(), || path.display()) {
                return std::ptr::null_mut();
            }
            let open = system!("ucrtbase.dll", "_fsopen", OpenShared<*const c_char>);
            unsafe { open(name, mode, share) }
        }
    }
}

/// `_wfsopen`.
///
/// # Safety
///
/// The game's arguments to `_wfsopen`.
pub unsafe extern "C" fn wfsopen(name: *const u16, mode: *const u16, share: i32) -> Stream {
    let (Some(path), Some(mode)) = (unsafe { drives::wide_path(name) }, unsafe {
        wide_mode(mode)
    }) else {
        set_errno(ENOENT);
        return std::ptr::null_mut();
    };
    open_wide_shared(&path, &mode, share)
}

/// `_wopen` of a resolved path.
fn open_low_wide(path: &HostPath, flags: i32, permission: i32) -> i32 {
    if refused(
        flags & WRITE_FLAGS != 0,
        || path.protected(),
        || path.display(),
    ) {
        return -1;
    }
    let open = system!("ucrtbase.dll", "_wopen", OpenLow<*const u16>);
    unsafe { open(path.wide.as_ptr(), flags, permission) }
}

/// `_open`. Its third argument is optional, but on x64 it travels in the
/// same register either way, so it is passed on as it came.
///
/// # Safety
///
/// The game's arguments to `_open`.
pub unsafe extern "C" fn open(name: *const c_char, flags: i32, permission: i32) -> i32 {
    let Some(path) = (unsafe { drives::narrow_path(name) }) else {
        set_errno(ENOENT);
        return -1;
    };
    match &path {
        Narrow::Rewritten(host) => open_low_wide(host, flags, permission),
        Narrow::Plain(_) => {
            if refused(
                flags & WRITE_FLAGS != 0,
                || path.protected(),
                || path.display(),
            ) {
                return -1;
            }
            let open = system!("ucrtbase.dll", "_open", OpenLow<*const c_char>);
            unsafe { open(name, flags, permission) }
        }
    }
}

/// `_wopen`, which the HTTP client library uses.
///
/// # Safety
///
/// The game's arguments to `_wopen`.
pub unsafe extern "C" fn wopen(name: *const u16, flags: i32, permission: i32) -> i32 {
    let Some(path) = (unsafe { drives::wide_path(name) }) else {
        set_errno(ENOENT);
        return -1;
    };
    open_low_wide(&path, flags, permission)
}

/// `_wstat64`.
///
/// # Safety
///
/// The game's arguments to `_wstat64`.
pub unsafe extern "C" fn wstat64(name: *const u16, out: *mut c_void) -> i32 {
    let Some(path) = (unsafe { drives::wide_path(name) }) else {
        set_errno(ENOENT);
        return -1;
    };
    let stat = system!("ucrtbase.dll", "_wstat64", Stat<*const u16>);
    unsafe { stat(path.wide.as_ptr(), out) }
}

/// `_stat64i32`.
///
/// # Safety
///
/// The game's arguments to `_stat64i32`.
pub unsafe extern "C" fn stat64i32(name: *const c_char, out: *mut c_void) -> i32 {
    match unsafe { drives::narrow_path(name) } {
        None => {
            set_errno(ENOENT);
            -1
        }
        Some(Narrow::Rewritten(host)) => {
            let stat = system!("ucrtbase.dll", "_wstat64i32", Stat<*const u16>);
            unsafe { stat(host.wide.as_ptr(), out) }
        }
        Some(Narrow::Plain(_)) => {
            let stat = system!("ucrtbase.dll", "_stat64i32", Stat<*const c_char>);
            unsafe { stat(name, out) }
        }
    }
}

/// Runs `change` on `path` unless it is protected; 0 or -1 with `errno`.
fn change_path(path: Option<HostPath>, what: &str, change: impl FnOnce(&HostPath) -> i32) -> i32 {
    let Some(path) = path else {
        set_errno(ENOENT);
        return -1;
    };
    if path.protected() {
        refuse(what, &path.display());
        return -1;
    }
    change(&path)
}

/// `_wchmod`.
///
/// # Safety
///
/// The game's arguments to `_wchmod`.
pub unsafe extern "C" fn wchmod(name: *const u16, mode: i32) -> i32 {
    change_path(
        unsafe { drives::wide_path(name) },
        "change a file's mode",
        |path| {
            let change = system!(
                "ucrtbase.dll",
                "_wchmod",
                unsafe extern "C" fn(*const u16, i32) -> i32
            );
            unsafe { change(path.wide.as_ptr(), mode) }
        },
    )
}

/// `_wutime64`.
///
/// # Safety
///
/// The game's arguments to `_wutime64`.
pub unsafe extern "C" fn wutime64(name: *const u16, times: *mut c_void) -> i32 {
    change_path(
        unsafe { drives::wide_path(name) },
        "change a file's times",
        |path| {
            let change = system!(
                "ucrtbase.dll",
                "_wutime64",
                unsafe extern "C" fn(*const u16, *mut c_void) -> i32
            );
            unsafe { change(path.wide.as_ptr(), times) }
        },
    )
}

/// `_wchdir`.
///
/// # Safety
///
/// The game's argument to `_wchdir`.
pub unsafe extern "C" fn wchdir(name: *const u16) -> i32 {
    let Some(path) = (unsafe { drives::wide_path(name) }) else {
        set_errno(ENOENT);
        return -1;
    };
    let change = system!("ucrtbase.dll", "_wchdir", OnePath<*const u16>);
    unsafe { change(path.wide.as_ptr()) }
}

/// `_wremove` of a resolved path.
fn remove_wide(path: Option<HostPath>) -> i32 {
    change_path(path, "delete a file", |path| {
        let remove = system!("ucrtbase.dll", "_wremove", OnePath<*const u16>);
        unsafe { remove(path.wide.as_ptr()) }
    })
}

/// `remove`.
///
/// # Safety
///
/// The game's argument to `remove`.
pub unsafe extern "C" fn remove(name: *const c_char) -> i32 {
    match unsafe { drives::narrow_path(name) } {
        None => {
            set_errno(ENOENT);
            -1
        }
        Some(Narrow::Rewritten(host)) => remove_wide(Some(host)),
        Some(path @ Narrow::Plain(_)) => {
            if path.protected() {
                refuse("delete a file", &path.display());
                return -1;
            }
            let remove = system!("ucrtbase.dll", "remove", OnePath<*const c_char>);
            unsafe { remove(name) }
        }
    }
}

/// `_wremove`.
///
/// # Safety
///
/// The game's argument to `_wremove`.
pub unsafe extern "C" fn wremove(name: *const u16) -> i32 {
    remove_wide(unsafe { drives::wide_path(name) })
}

/// `_wrmdir`.
///
/// # Safety
///
/// The game's argument to `_wrmdir`.
pub unsafe extern "C" fn wrmdir(name: *const u16) -> i32 {
    change_path(
        unsafe { drives::wide_path(name) },
        "remove a folder",
        |path| {
            let remove = system!("ucrtbase.dll", "_wrmdir", OnePath<*const u16>);
            unsafe { remove(path.wide.as_ptr()) }
        },
    )
}

/// `_wrename`.
///
/// # Safety
///
/// The game's arguments to `_wrename`.
pub unsafe extern "C" fn wrename(from: *const u16, to: *const u16) -> i32 {
    let (Some(one), Some(two)) = (unsafe { drives::wide_path(from) }, unsafe {
        drives::wide_path(to)
    }) else {
        set_errno(ENOENT);
        return -1;
    };
    for path in [&one, &two] {
        if path.protected() {
            refuse("rename a file", &path.display());
            return -1;
        }
    }
    let rename = system!(
        "ucrtbase.dll",
        "_wrename",
        unsafe extern "C" fn(*const u16, *const u16) -> i32
    );
    unsafe { rename(one.wide.as_ptr(), two.wide.as_ptr()) }
}

/// The wide `std::_Fiopen` of a resolved path.
fn fiopen_wide_path(path: &HostPath, mode: i32, protection: i32) -> Stream {
    if refused(
        mode & STREAM_WRITES != 0,
        || path.protected(),
        || path.display(),
    ) {
        return std::ptr::null_mut();
    }
    let open = system!("msvcp140.dll", FIOPEN_WIDE, Fiopen<*const u16>);
    unsafe { open(path.wide.as_ptr(), mode, protection) }
}

/// The narrow `std::_Fiopen`, under `std::basic_filebuf::open`.
///
/// # Safety
///
/// The game's arguments to `std::_Fiopen`.
pub unsafe extern "C" fn fiopen_narrow(name: *const c_char, mode: i32, protection: i32) -> Stream {
    let Some(path) = (unsafe { drives::narrow_path(name) }) else {
        set_errno(ENOENT);
        return std::ptr::null_mut();
    };
    match &path {
        Narrow::Rewritten(host) => fiopen_wide_path(host, mode, protection),
        Narrow::Plain(_) => {
            if refused(
                mode & STREAM_WRITES != 0,
                || path.protected(),
                || path.display(),
            ) {
                return std::ptr::null_mut();
            }
            let open = system!("msvcp140.dll", FIOPEN_NARROW, Fiopen<*const c_char>);
            unsafe { open(name, mode, protection) }
        }
    }
}

/// The wide `std::_Fiopen`.
///
/// # Safety
///
/// The game's arguments to `std::_Fiopen`.
pub unsafe extern "C" fn fiopen_wide(name: *const u16, mode: i32, protection: i32) -> Stream {
    let Some(path) = (unsafe { drives::wide_path(name) }) else {
        set_errno(ENOENT);
        return std::ptr::null_mut();
    };
    fiopen_wide_path(&path, mode, protection)
}

/// This part's exports, by name.
pub(super) fn exports() -> Vec<(&'static str, usize)> {
    vec![
        ("fopen", fopen as *const () as usize),
        ("fopen_s", fopen_s as *const () as usize),
        ("_wfopen", wfopen as *const () as usize),
        ("_wfopen_s", wfopen_s as *const () as usize),
        ("_fsopen", fsopen as *const () as usize),
        ("_wfsopen", wfsopen as *const () as usize),
        ("_open", open as *const () as usize),
        ("_wopen", wopen as *const () as usize),
        ("_wstat64", wstat64 as *const () as usize),
        ("_stat64i32", stat64i32 as *const () as usize),
        ("_wchmod", wchmod as *const () as usize),
        ("_wutime64", wutime64 as *const () as usize),
        ("_wchdir", wchdir as *const () as usize),
        ("remove", remove as *const () as usize),
        ("_wremove", wremove as *const () as usize),
        ("_wrmdir", wrmdir as *const () as usize),
        ("_wrename", wrename as *const () as usize),
        (FIOPEN_NARROW, fiopen_narrow as *const () as usize),
        (FIOPEN_WIDE, fiopen_wide as *const () as usize),
    ]
}
