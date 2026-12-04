//! The runtime's cases of spec 14 that need more than one module: stand-in
//! title libraries mapped, bound and told of threads; write sites and the
//! frame-rate change run against the instructions they replace; crash
//! reports, the process's end and stack reports.

mod crash;
mod fixture;
mod sites;
mod title;

use std::ffi::c_void;
use std::path::Path;
use std::process::{Command, Stdio};

/// Hands every thread's start and end in the test program to the
/// notices, as the runtime library's entry point does in the game's
/// process.
#[used]
#[unsafe(link_section = ".CRT$XLR")]
static THREAD_NOTICES: unsafe extern "system" fn(*mut c_void, u32, *mut c_void) = forward_notice;

/// The test program's TLS callback.
///
/// # Safety
///
/// Called by Windows on each thread's start and end.
unsafe extern "system" fn forward_notice(
    _module: *mut c_void,
    reason: u32,
    _reserved: *mut c_void,
) {
    crate::notices::thread(reason);
}

/// Runs the test `name` alone in a child of this test program with
/// `variable` set to `value` and `folder` as its working folder; its exit
/// code.
fn child(name: &str, variable: &str, value: &Path, folder: &Path) -> Option<i32> {
    Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--test-threads=1", "--nocapture"])
        .env(variable, value)
        .current_dir(folder)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .code()
}
