//! The game's reads into its own memory. Windows' own writes there never
//! fault: a read into a block the guards keep read-only, to see the
//! game's next write, fails with `ERROR_NOACCESS` instead, and the game's
//! synchronous reads, straight into 4 KiB aligned buffers, retry a failed
//! read forever. So each read opens a kernel-write window over its buffer
//! for as long as Windows writes there.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_watch::kernel::kernel_will_write;
use windows::Win32::Foundation::HANDLE;

use crate::ffi;

/// `ERROR_IO_PENDING`.
const IO_PENDING: u32 = 997;

/// `ERROR_NOACCESS`.
const NO_ACCESS: u32 = 998;

/// Whether a read that went on after its call was logged.
static PENDING_TOLD: AtomicBool = AtomicBool::new(false);

/// Reads that failed for want of access to their buffer.
static NO_ACCESS_READS: AtomicU64 = AtomicU64::new(0);

/// Notes how a failed read failed: once for a read that goes on after the
/// call, and on the 1st, 2nd, 4th and every doubling for a buffer Windows
/// could not write.
fn note_failure(error: u32) {
    match error {
        IO_PENDING => {
            if !PENDING_TOLD.swap(true, Ordering::Relaxed) {
                tracing::info!(target: "files", "a title read goes on after its call returns");
            }
        }
        NO_ACCESS => {
            let count = NO_ACCESS_READS.fetch_add(1, Ordering::Relaxed) + 1;
            if count.is_power_of_two() {
                tracing::warn!(target: "files", count, "a title read failed: Windows could not write its buffer");
            }
        }
        _ => {}
    }
}

/// Reads that failed for want of access to their buffer, so far.
pub fn no_access_reads() -> u64 {
    NO_ACCESS_READS.load(Ordering::Relaxed)
}

/// `ReadFile`, inside a kernel-write window over the buffer; the last
/// error is Windows' own, whatever the window did.
///
/// # Safety
///
/// The game's arguments to `ReadFile`.
pub unsafe extern "system" fn read_file(
    file: HANDLE,
    buffer: *mut c_void,
    length: u32,
    read: *mut u32,
    overlapped: *mut c_void,
) -> i32 {
    let window = kernel_will_write(buffer.addr(), usize::try_from(length).unwrap_or(0));
    let host = system!(
        "kernel32.dll",
        "ReadFile",
        unsafe extern "system" fn(HANDLE, *mut c_void, u32, *mut u32, *mut c_void) -> i32
    );
    let done = unsafe { host(file, buffer, length, read, overlapped) };
    let error = ffi::last_error();
    if done == 0 {
        note_failure(error);
    }
    drop(window);
    ffi::set_last_error(error);
    done
}

/// `fread`, inside a kernel-write window over size times count bytes: the
/// C runtime reads large requests straight into the caller's buffer.
///
/// # Safety
///
/// The game's arguments to `fread`.
pub unsafe extern "C" fn fread(
    buffer: *mut c_void,
    size: usize,
    count: usize,
    stream: *mut c_void,
) -> usize {
    let _window = kernel_will_write(buffer.addr(), size.saturating_mul(count));
    let host = system!(
        "ucrtbase.dll",
        "fread",
        unsafe extern "C" fn(*mut c_void, usize, usize, *mut c_void) -> usize
    );
    unsafe { host(buffer, size, count, stream) }
}

/// This part's exports, by name.
pub(super) fn exports() -> Vec<(&'static str, usize)> {
    vec![
        ("ReadFile", read_file as *const () as usize),
        ("fread", fread as *const () as usize),
    ]
}
