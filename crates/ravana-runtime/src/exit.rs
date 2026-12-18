//! The process's end, in the order `ExitProcess` keeps for modules it
//! loaded itself. The title's `exit` reaches the C runtime's, which runs
//! the handlers registered for the process's end, Ravana's among them:
//! that one takes the attached images out of the notice list, stops thread
//! notices, saves the pipeline library and play history for the next
//! start, shuts DLSS's Streamline down before the devices go, writes an
//! instrumented build's path counts, puts back the game's mappings Ravana
//! changed for its keyboard device, and ends every other thread under a
//! five-second watchdog, then tells the images the process is going, the
//! DLLs last attached first and then the executable. Images that do not
//! finish in time are abandoned.

use std::sync::Once;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, GetCurrentThreadId, OpenThread,
    THREAD_QUERY_INFORMATION, THREAD_TERMINATE, TerminateProcess, TerminateThread,
};

use crate::notices::{self, Attached};

/// How long the images have to finish before the process ends anyway.
const DEADLINE: Duration = Duration::from_secs(5);

/// The code the watchdog ends the process with.
const ABANDONED: u32 = 1;

/// The watchdog thread's id, once it runs.
static WATCHDOG: AtomicU32 = AtomicU32::new(0);

/// A C runtime function that registers a handler for the process's end.
type Register = unsafe extern "C" fn(extern "C" fn()) -> i32;

/// Registers Ravana's handler for the process's end with the C runtime the
/// title's `exit` reaches, once.
pub(crate) fn register() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let registered = ravana_platform::host::procedure("ucrtbase.dll", "_crt_atexit")
            .is_some_and(|address| {
                let register = unsafe { std::mem::transmute::<usize, Register>(address) };
                unsafe { register(at_exit) == 0 }
            });
        if !registered {
            tracing::warn!(target: "system", "the title's images will not hear of the process's end");
        }
    });
}

/// Ravana's handler for the process's end: the session's frame time lows
/// are said and the play samples of the whole run told, the pipeline
/// library and play history are saved while every thread still runs, as
/// one ended may hold their locks, a build
/// instrumented for profile-guided optimisation writes its path counts,
/// the game's mappings Ravana changed for its keyboard device are put back,
/// and the log's lines are given a short while to reach its file, then the
/// images are told as `ExitProcess` would tell them, once every other
/// thread is ended.
extern "C" fn at_exit() {
    let images = notices::take_all_for_exit();
    start_watchdog();
    ravana_graphics::output::meter::say_lows();
    crate::play_samples::finish();
    ravana_graphics::pipeline::build_queue::save_now();
    ravana_graphics::upscale::shut_down();
    ravana_core::pgo::finish();
    crate::keyboard::undo();
    ravana_core::logging::flush(ravana_core::logging::LAST_LINES);
    stop_every_other_thread(&[]);
    detach_for_exit(&images);
}

/// Tells `images` (last attached first) the process is going: the DLLs
/// first, then the executable.
pub(crate) fn detach_for_exit(images: &[Attached]) {
    let (dlls, exes): (Vec<&Attached>, Vec<&Attached>) = images.iter().partition(|image| image.dll);
    for image in dlls.into_iter().chain(exes) {
        notices::process_detach(image, 1);
    }
}

/// Starts the watchdog, which ends the process five seconds from now, and
/// waits until it runs; ends the process at once when it never does. The
/// watchdog takes no heap and no lock after it starts, as an ended thread
/// may hold them.
fn start_watchdog() {
    if WATCHDOG.load(Ordering::SeqCst) != 0 {
        return;
    }
    let started = std::thread::Builder::new()
        .name(String::from("ravana exit watchdog"))
        .spawn(|| {
            WATCHDOG.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
            std::thread::sleep(DEADLINE);
            end_now(ABANDONED);
        });
    if started.is_err() {
        end_now(ABANDONED);
    }
    let since = Instant::now();
    while WATCHDOG.load(Ordering::SeqCst) == 0 {
        if since.elapsed() >= DEADLINE {
            end_now(ABANDONED);
        }
        std::thread::yield_now();
    }
}

/// Ends the process with `code`.
fn end_now(code: u32) -> ! {
    let process = unsafe { GetCurrentProcess() };
    let _ = unsafe { TerminateProcess(process, code) };
    std::process::abort()
}

/// Ends every thread of the process but this one, the watchdog and
/// `kept`, round after round until a snapshot shows no thread not seen
/// before; threads that started in `ntdll.dll`, Windows' own pool workers,
/// are left alone, as ending one ends the process.
pub(crate) fn stop_every_other_thread(kept: &[u32]) {
    let mut seen = vec![
        unsafe { GetCurrentThreadId() },
        WATCHDOG.load(Ordering::SeqCst),
    ];
    seen.extend(kept);
    loop {
        let fresh: Vec<u32> = threads()
            .into_iter()
            .filter(|id| !seen.contains(id))
            .collect();
        if fresh.is_empty() {
            return;
        }
        for id in fresh {
            seen.push(id);
            end_thread(id);
        }
    }
}

/// The ids of the process's threads now.
fn threads() -> Vec<u32> {
    let process = unsafe { GetCurrentProcessId() };
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }) else {
        return Vec::new();
    };
    let mut entry = THREADENTRY32 {
        dwSize: u32::try_from(size_of::<THREADENTRY32>()).unwrap_or(0),
        ..THREADENTRY32::default()
    };
    let mut ids = Vec::new();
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

/// Ends thread `id` with code 0, unless it started in `ntdll.dll`.
fn end_thread(id: u32) {
    let access = THREAD_TERMINATE | THREAD_QUERY_INFORMATION;
    let Ok(thread) = (unsafe { OpenThread(access, false, id) }) else {
        return;
    };
    if !started_in_ntdll(thread) {
        let _ = unsafe { TerminateThread(thread, 0) };
    }
    let _ = unsafe { CloseHandle(thread) };
}

/// Whether `thread`'s start routine lies in `ntdll.dll`.
fn started_in_ntdll(thread: HANDLE) -> bool {
    notices::start_routine_of(thread)
        .and_then(ravana_sys::process::module_at)
        .is_some_and(|(module, _)| module.eq_ignore_ascii_case("ntdll.dll"))
}
