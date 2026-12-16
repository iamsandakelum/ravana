//! The process's threads as Windows lists them, and the names they were
//! given: read by the stall reports, the game's time split and the driver
//! threads' placement.

use std::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::Threading::{GetCurrentProcessId, GetThreadDescription};

/// The ids of this process's threads; none when Windows cannot list them.
pub(crate) fn ids() -> Vec<u32> {
    let mut ids = Vec::new();
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }) else {
        return ids;
    };
    let process = unsafe { GetCurrentProcessId() };
    let mut entry = THREADENTRY32 {
        dwSize: u32::try_from(size_of::<THREADENTRY32>()).unwrap_or(0),
        ..THREADENTRY32::default()
    };
    let mut more = unsafe { Thread32First(snapshot, &raw mut entry) }.is_ok();
    while more {
        if entry.th32OwnerProcessID == process {
            ids.push(entry.th32ThreadID);
        }
        more = unsafe { Thread32Next(snapshot, &raw mut entry) }.is_ok();
    }
    let _ = unsafe { CloseHandle(snapshot) };
    ids
}

/// The name `thread`, a handle with the right to query its limited
/// information, was given; empty for none.
pub(crate) fn name_of(thread: HANDLE) -> String {
    let Ok(name) = (unsafe { GetThreadDescription(thread) }) else {
        return String::new();
    };
    let text = unsafe { name.to_string() }.unwrap_or_default();
    let _ = unsafe { LocalFree(Some(HLOCAL(name.0.cast::<c_void>()))) };
    text
}
