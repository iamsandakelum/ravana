//! The stack report: with `RAVANA_STACKS` set to a number of seconds, every
//! thread's stack is logged that long after start, named by module and
//! offset as crash reports name them, to see where a game that stopped
//! moving waits. Each thread is frozen only while its frames are copied;
//! nothing is allocated or logged until it runs again.

use std::time::Duration;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::Debug::{CONTEXT, CONTEXT_FLAGS, GetThreadContext};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThreadId, GetThreadDescription, OpenThread, ResumeThread,
    SuspendThread, THREAD_GET_CONTEXT, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
};

use crate::crash::{FRAMES, place, walk};

/// `CONTEXT_FULL` for x64: control, integer and floating-point registers.
const CONTEXT_FULL: u32 = 0x0010_000B;

/// The most threads reported.
const MAX_THREADS: usize = 256;

/// Starts the report's timer when `RAVANA_STACKS` asks for one.
pub(crate) fn schedule() {
    let Some(seconds) = std::env::var("RAVANA_STACKS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
    else {
        return;
    };
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana stacks"))
        .spawn(move || {
            std::thread::sleep(Duration::from_secs(seconds));
            report();
        });
    if spawned.is_err() {
        tracing::warn!("the stack report could not start");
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

/// The frames of thread `thread`, frozen while they are copied.
fn frames_of(thread: HANDLE, frames: &mut [u64; FRAMES]) -> usize {
    if unsafe { SuspendThread(thread) } == u32::MAX {
        return 0;
    }
    let mut context = CONTEXT {
        ContextFlags: CONTEXT_FLAGS(CONTEXT_FULL),
        ..CONTEXT::default()
    };
    let count = if unsafe { GetThreadContext(thread, &raw mut context) }.is_ok() {
        walk(context, frames)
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

/// Logs every other thread's stack.
fn report() {
    let ids = threads();
    tracing::info!(target: "stacks", threads = ids.len(), "every thread's stack, as it is now");
    let mut frames = [0_u64; FRAMES];
    for id in ids {
        let access = THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_LIMITED_INFORMATION;
        let Ok(thread) = (unsafe { OpenThread(access, false, id) }) else {
            continue;
        };
        let count = frames_of(thread, &mut frames);
        let name = name_of(thread);
        let _ = unsafe { CloseHandle(thread) };
        let places: Vec<String> = frames[..count]
            .iter()
            .map(|&address| place(address))
            .collect();
        tracing::info!(target: "stacks", "thread {id} {name}: {}", places.join(" < "));
    }
}
