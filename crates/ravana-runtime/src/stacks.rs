//! Stack reports (`RAVANA_STACKS=<seconds>[,<seconds>...]`): at each time
//! after the start (a negative one at once), every other thread's stack is
//! logged with its id, name, start routine, priorities and affinity, each
//! address named by module and offset as crash reports name them, to see
//! where a game that stopped moving waits. Each thread is frozen only
//! while its registers are read and its frames copied into room made
//! beforehand; nothing is allocated or logged until it runs again. From
//! main's `stacks.rs`.
//!
//! Stall reports (`RAVANA_STALL_STACKS`, on unless 0): once the game has
//! shown its first frames, a stretch with no new frame logs the same
//! report, and once more a minute later while no frame comes.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule, Text};
use windows::Wdk::System::Threading::{NtQueryInformationThread, THREADINFOCLASS};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::Debug::{CONTEXT, CONTEXT_FLAGS, GetThreadContext};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThreadId, GetThreadDescription, OpenThread, ResumeThread,
    SuspendThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
};

use crate::crash::{FRAMES, Registers, place, walk};
use crate::notices::start_routine_of;

/// `CONTEXT_FULL` for x64: control, integer and floating-point registers.
const CONTEXT_FULL: u32 = 0x0010_000B;

/// The most threads reported.
const MAX_THREADS: usize = 256;

/// `ThreadBasicInformation`.
const BASIC_INFORMATION: THREADINFOCLASS = THREADINFOCLASS(0);

/// When to report every thread's stack: seconds from the start.
static STACK_TIMES: Text = Text::new("RAVANA_STACKS");

/// Whether a stall is reported: `RAVANA_STALL_STACKS`, on unless 0.
static STALL_STACKS: Flag = Flag::new("RAVANA_STALL_STACKS", Rule::OnUnlessZero);

/// The frames the game shows before a stretch without one counts as a
/// stall, so its first loads and pipeline builds are none.
const PLAYING_AFTER: u64 = 600;

/// How long the game shows no new frame before every thread's stack is
/// logged.
const STALL: Duration = Duration::from_secs(10);

/// How long after a stall's first report it is reported again while no
/// frame comes.
const STILL_STALLED: Duration = Duration::from_secs(60);

/// How often the stall reports look at the frames shown.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// What Windows says of a thread in `ThreadBasicInformation`.
#[repr(C)]
#[derive(Debug, Default)]
struct BasicInformation {
    /// How it ended, if it did.
    exit_status: i32,
    /// Its thread environment block.
    teb: usize,
    /// Its process's id.
    process: usize,
    /// Its own id.
    thread: usize,
    /// The processors it may run on.
    affinity: usize,
    /// Its current priority.
    priority: i32,
    /// Its base priority.
    base_priority: i32,
}

/// The times `text` asks for, earliest first: seconds from the start,
/// separated by commas, a negative time meaning at once; numbers that do
/// not read, are not finite or are too long for a duration are dropped.
pub(crate) fn schedule_of(text: &str) -> Vec<Duration> {
    let mut times: Vec<Duration> = text
        .split(',')
        .filter_map(|word| word.trim().parse::<f64>().ok())
        .filter(|seconds| seconds.is_finite())
        .filter_map(|seconds| Duration::try_from_secs_f64(seconds.max(0.0)).ok())
        .collect();
    times.sort();
    times
}

/// Starts the reports' timer when `RAVANA_STACKS` asks for some.
pub(crate) fn schedule() {
    let times = STACK_TIMES.get().map_or_else(Vec::new, schedule_of);
    if times.is_empty() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana stacks"))
        .spawn(move || {
            let start = Instant::now();
            for time in times {
                std::thread::sleep(time.saturating_sub(start.elapsed()));
                report();
            }
        });
    if spawned.is_err() {
        tracing::warn!(target: "stacks", "the stack reports could not be scheduled");
    }
}

/// Whether a stall is due a report: `shown` frames since the start, the
/// last new one `quiet` ago, `reported` reports given since it: the first
/// after [`STALL`], the second after [`STILL_STALLED`] more, none before
/// the game shows [`PLAYING_AFTER`] frames and none after the second.
pub(crate) const fn stall_due(shown: u64, quiet: Duration, reported: u32) -> bool {
    if shown < PLAYING_AFTER {
        return false;
    }
    match reported {
        0 => quiet.as_secs() >= STALL.as_secs(),
        1 => quiet.as_secs() >= STALL.as_secs() + STILL_STALLED.as_secs(),
        _ => false,
    }
}

/// Starts the stall reports unless `RAVANA_STALL_STACKS=0`: a thread that
/// looks at the frames the game has shown every second and, when
/// [`stall_due`] says so, logs how long no frame came and every other
/// thread's stack; a new frame ends the stall.
pub(crate) fn report_stalls() {
    if !STALL_STACKS.on() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana stalls"))
        .spawn(|| {
            let mut last = ravana_graphics::queue::presents();
            let mut since = Instant::now();
            let mut reported = 0_u32;
            loop {
                std::thread::sleep(LOOK_EVERY);
                let shown = ravana_graphics::queue::presents();
                if shown != last {
                    (last, since, reported) = (shown, Instant::now(), 0);
                    continue;
                }
                let quiet = since.elapsed();
                if stall_due(shown, quiet, reported) {
                    tracing::warn!(target: "stacks", seconds = quiet.as_secs(), frames = shown, "the game has shown no new frame for a while: every other thread's stack follows (RAVANA_STALL_STACKS)");
                    report();
                    reported += 1;
                }
            }
        });
    if spawned.is_err() {
        tracing::warn!(target: "stacks", "the stall reports could not start");
    }
}

/// The ids of this process's threads, but the calling one.
fn threads() -> Vec<u32> {
    let mut ids = Vec::new();
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }) else {
        return ids;
    };
    let process = unsafe { GetCurrentProcessId() };
    let me = unsafe { GetCurrentThreadId() };
    let mut entry = THREADENTRY32 {
        dwSize: u32::try_from(size_of::<THREADENTRY32>()).unwrap_or(0),
        ..THREADENTRY32::default()
    };
    let mut more = unsafe { Thread32First(snapshot, &raw mut entry) }.is_ok();
    while more && ids.len() < MAX_THREADS {
        if entry.th32OwnerProcessID == process && entry.th32ThreadID != me {
            ids.push(entry.th32ThreadID);
        }
        more = unsafe { Thread32Next(snapshot, &raw mut entry) }.is_ok();
    }
    let _ = unsafe { CloseHandle(snapshot) };
    ids
}

/// What Windows says of `thread`.
fn basic(thread: HANDLE) -> Option<BasicInformation> {
    let mut information = BasicInformation::default();
    let length = u32::try_from(size_of::<BasicInformation>()).ok()?;
    let status = unsafe {
        NtQueryInformationThread(
            thread,
            BASIC_INFORMATION,
            (&raw mut information).cast::<c_void>(),
            length,
            std::ptr::null_mut(),
        )
    };
    status.is_ok().then_some(information)
}

/// The stack of the thread whose environment block is at `teb`: its
/// lowest and highest addresses.
fn stack_of(teb: usize) -> Option<(usize, usize)> {
    let mut words = [0_u8; 16];
    if teb == 0 || !ravana_sys::safe::read(teb + 8, &mut words) {
        return None;
    }
    let high = usize::from_le_bytes(words[..8].try_into().ok()?);
    let low = usize::from_le_bytes(words[8..].try_into().ok()?);
    Some((low, high))
}

/// The frames of `thread`, whose stack is `stack`, frozen while they are
/// copied, its registers read into a record on sixteen bytes, as Windows
/// reads them in ([`Registers`]).
pub(crate) fn frames_of(
    thread: HANDLE,
    stack: (usize, usize),
    frames: &mut [u64; FRAMES],
) -> usize {
    if unsafe { SuspendThread(thread) } == u32::MAX {
        return 0;
    }
    let mut context = Registers(CONTEXT {
        ContextFlags: CONTEXT_FLAGS(CONTEXT_FULL),
        ..CONTEXT::default()
    });
    let count = if unsafe { GetThreadContext(thread, &raw mut context.0) }.is_ok() {
        walk(&context.0, stack, frames)
    } else {
        0
    };
    unsafe { ResumeThread(thread) };
    count
}

/// The name a thread was given, if any.
fn name_of(thread: HANDLE) -> String {
    unsafe { GetThreadDescription(thread) }
        .ok()
        .and_then(|name| unsafe { name.to_string() }.ok())
        .unwrap_or_default()
}

/// One thread's report line, opened with `access`: `None` when it cannot
/// be opened.
pub(crate) fn thread_report(id: u32, frames: &mut [u64; FRAMES]) -> Option<String> {
    let access = THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION;
    let thread = unsafe { OpenThread(access, false, id) }.ok()?;
    let information = basic(thread);
    let stack = information
        .as_ref()
        .and_then(|information| stack_of(information.teb))
        .unwrap_or((0, usize::MAX));
    let count = frames_of(thread, stack, frames);
    let name = name_of(thread);
    let start = start_routine_of(thread).map_or_else(String::new, |start| place(start as u64));
    let _ = unsafe { CloseHandle(thread) };
    let places: Vec<String> = frames[..count]
        .iter()
        .map(|&address| place(address))
        .collect();
    let (priority, base, affinity) = information.map_or((0, 0, 0), |information| {
        (
            information.priority,
            information.base_priority,
            information.affinity,
        )
    });
    Some(format!(
        "thread {id} '{name}' from {start}, priority {priority} (base {base}), processors {affinity:#x}: {}",
        places.join(" < ")
    ))
}

/// Logs every other thread's stack, each line kept however many threads
/// there are.
fn report() {
    let ids = threads();
    ravana_core::logging::keeping_all(|| {
        tracing::info!(target: "stacks", threads = ids.len(), "every other thread's stack");
        let mut frames = [0_u64; FRAMES];
        for id in ids {
            if let Some(line) = thread_report(id, &mut frames) {
                tracing::info!(target: "stacks", "{line}");
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, mpsc};

    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{
        GetCurrentThreadId, OpenThread, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION,
        THREAD_SUSPEND_RESUME,
    };

    use std::time::Duration;

    use super::{PLAYING_AFTER, basic, frames_of, stack_of, stall_due};
    use crate::crash::{FRAMES, Registers};

    /// No stall is reported before the game shows its first frames; then
    /// the first report comes after 10 seconds with no new frame, the
    /// second a minute later, and no third.
    #[test]
    fn stalls_are_reported_twice_once_frames_came() {
        let seconds = Duration::from_secs;
        assert!(!stall_due(PLAYING_AFTER - 1, seconds(600), 0));
        assert!(!stall_due(PLAYING_AFTER, seconds(9), 0));
        assert!(stall_due(PLAYING_AFTER, seconds(10), 0));
        assert!(!stall_due(PLAYING_AFTER, seconds(69), 1));
        assert!(stall_due(PLAYING_AFTER, seconds(70), 1));
        assert!(!stall_due(PLAYING_AFTER, seconds(3600), 2));
    }

    /// A thread's registers are read into a record on sixteen bytes, and a
    /// busy thread frozen twenty times gives its frames every time, its
    /// instruction pointer first.
    #[test]
    fn frozen_threads_give_their_frames() {
        assert_eq!(align_of::<Registers>(), 16);
        let running = Arc::new(AtomicBool::new(true));
        let (send, given) = mpsc::channel();
        let spinning = Arc::clone(&running);
        let spinner = std::thread::spawn(move || {
            send.send(unsafe { GetCurrentThreadId() }).unwrap();
            let mut turns = 0_u64;
            while spinning.load(Ordering::Relaxed) {
                turns = std::hint::black_box(turns.wrapping_add(1));
            }
        });
        let id = given.recv().unwrap();
        let access = THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION;
        let thread = unsafe { OpenThread(access, false, id) }.unwrap();
        let stack = basic(thread)
            .and_then(|information| stack_of(information.teb))
            .unwrap();
        let mut frames = [0_u64; FRAMES];
        for _ in 0..20 {
            assert!(frames_of(thread, stack, &mut frames) > 0);
            assert_ne!(frames[0], 0);
        }
        running.store(false, Ordering::Relaxed);
        spinner.join().unwrap();
        let _ = unsafe { CloseHandle(thread) };
    }
}
