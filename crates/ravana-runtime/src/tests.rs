//! The runtime's cases of spec 14 that need more than one module: stand-in
//! title libraries mapped, bound and told of threads; write sites and the
//! frame-rate change run against the instructions they replace; crash
//! reports, the process's end and stack reports; and spec 02 3.10's
//! allocator for Ravana's own code.

mod allocator;
mod crash;
mod fixture;
mod sites;
mod title;

use std::path::Path;
use std::process::{Command, Stdio};

/// What Windows calls on each thread's start and end in the test program,
/// with the image, the reason and a reserved word.
type ThreadHook = unsafe extern "system" fn(usize, u32, usize);

/// The test program's entry in the list of thread hooks the C runtime
/// gathers from its `.CRT$XL` sections, so the notices hear of threads as
/// the runtime library's entry point hears of them in the game's process.
#[used]
#[unsafe(link_section = ".CRT$XLN")]
static THREAD_HOOKS: [ThreadHook; 1] = [hear_thread];

/// Hands a thread's start or end to the notices.
///
/// # Safety
///
/// Called by Windows with a reason.
unsafe extern "system" fn hear_thread(_image: usize, reason: u32, _reserved: usize) {
    crate::notices::thread(reason);
}

/// A run of the test `name` alone, in a child of this test program working
/// in `folder`, its output dropped; the caller adds what it needs.
fn rerun(name: &str, folder: &Path) -> Command {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .arg(name)
        .arg("--exact")
        .arg("--test-threads=1")
        .current_dir(folder)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}
