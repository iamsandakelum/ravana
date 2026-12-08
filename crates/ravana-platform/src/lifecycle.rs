//! The title's life cycle. A console title is never told it is closing:
//! quitting it or launching a new game first constrains it (its
//! constrained-change routines run), then suspends it (its suspend
//! routines run, and it has a second to save), then ends the process.
//! Closing the title's window, or Ctrl+C in Ravana's console, does the
//! same here; a relaunch then starts Ravana again, and the new process
//! waits for this one to be gone.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::System::Console::{
    CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT, SetConsoleCtrlHandler,
};
use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess, WaitForSingleObject};
use windows::core::BOOL;

/// A routine the title registers: `(flag, context)`, the flag saying the
/// title is now suspended (or constrained).
type Routine = unsafe extern "system" fn(u8, *mut c_void);

/// A registration: its id, the routine and its context's address.
type Registration = (usize, Routine, usize);

/// What runs once the title is suspended, before the process ends.
pub type Then = Box<dyn FnOnce() + Send>;

/// The title's suspend routines.
static SUSPEND: Mutex<Vec<Registration>> = Mutex::new(Vec::new());

/// The title's constrained-change routines.
static CONSTRAINED: Mutex<Vec<Registration>> = Mutex::new(Vec::new());

/// What runs last before the process ends: the GPU's pipeline cache
/// saved.
static LAST: OnceLock<fn()> = OnceLock::new();

/// How long the title's routines may run: the console's second.
const DEADLINE: Duration = Duration::from_secs(1);

/// How long the launcher's relay is given to take the last lines.
const RELAY_DEADLINE: Duration = Duration::from_millis(500);

/// How long a closing console waits for the end, at most.
const CONSOLE_DEADLINE: Duration = Duration::from_secs(4);

/// How long a relaunched process waits for the one it replaces.
const RELAUNCH_WAIT: Duration = Duration::from_secs(30);

/// The variable naming the process a relaunched one replaces.
pub const RELAUNCHED_FROM: &str = "RAVANA_RELAUNCHED_FROM";

/// `ERROR_INVALID_PARAMETER`.
const INVALID_PARAMETER: u32 = 87;

/// A lock, whether or not a panicking thread held it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Adds `routine` with `context` to `list` and writes its id, a counter
/// from 1, through `registration`.
///
/// # Safety
///
/// `registration` must be null or room for an id.
unsafe fn register(
    list: &Mutex<Vec<Registration>>,
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let (Some(routine), false) = (routine, registration.is_null()) else {
        return INVALID_PARAMETER;
    };
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    lock(list).push((id, routine, context.expose_provenance()));
    unsafe { registration.write_unaligned(id) };
    0
}

/// `RegisterAppStateChangeNotification(routine, context, registration
/// out)`.
///
/// # Safety
///
/// `registration` must be null or room for an id.
unsafe extern "system" fn register_suspend(
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    unsafe { register(&SUSPEND, routine, context, registration) }
}

/// `UnregisterAppStateChangeNotification(registration)`.
extern "system" fn unregister_suspend(registration: usize) {
    lock(&SUSPEND).retain(|&(id, _, _)| id != registration);
}

/// `RegisterAppConstrainedChangeNotification(routine, context,
/// registration out)`. Windows' own never calls the routine, as a desktop
/// program is never constrained, so a title waiting for it would never
/// suspend.
///
/// # Safety
///
/// `registration` must be null or room for an id.
unsafe extern "system" fn register_constrained(
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    unsafe { register(&CONSTRAINED, routine, context, registration) }
}

/// `UnregisterAppConstrainedChangeNotification(registration)`.
extern "system" fn unregister_constrained(registration: usize) {
    lock(&CONSTRAINED).retain(|&(id, _, _)| id != registration);
}

/// The life cycle's exports, and the window's.
pub fn exports() -> Vec<(&'static str, usize)> {
    let mut exports = vec![
        (
            "RegisterAppStateChangeNotification",
            register_suspend as *const () as usize,
        ),
        (
            "UnregisterAppStateChangeNotification",
            unregister_suspend as *const () as usize,
        ),
        (
            "RegisterAppConstrainedChangeNotification",
            register_constrained as *const () as usize,
        ),
        (
            "UnregisterAppConstrainedChangeNotification",
            unregister_constrained as *const () as usize,
        ),
    ];
    exports.extend(crate::window::exports());
    exports
}

/// Calls every routine of `routines` with flag 1, in registration order.
fn call(routines: &[Registration]) {
    for &(_, routine, context) in routines {
        unsafe { routine(1, std::ptr::with_exposed_provenance_mut(context)) };
    }
}

/// Suspends the title: every constrained-change routine, then every
/// suspend routine. The title's suspend routine waits for a state only
/// its constrained routine brings about; called alone it never returns.
fn suspend_title(constrained: &[Registration], suspend: &[Registration]) {
    call(constrained);
    call(suspend);
}

/// Has `last` run just before the process ends, once the title is
/// suspended: the GPU saves its pipeline cache there. Only the first
/// counts.
pub fn on_end(last: fn()) {
    let _ = LAST.set(last);
}

/// Ends the title as the console would, for `reason`, then runs `then`:
/// its constrained-change routines and then its suspend routines run on a
/// thread of their own (the title's routines may wait for the caller's
/// thread), and the process ends when they return or after a second.
/// Only the first request counts.
pub fn end(reason: &'static str, then: Option<Then>) {
    static ENDING: AtomicBool = AtomicBool::new(false);
    if ENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let constrained = lock(&CONSTRAINED).clone();
    let suspend = lock(&SUSPEND).clone();
    tracing::info!(
        target: "system",
        constrained = constrained.len(),
        suspend = suspend.len(),
        "{reason}: suspending the title"
    );
    let then = Mutex::new(then);
    let ending = std::sync::Arc::new(move |how: &str| finish(how, &then));
    let routines = std::sync::Arc::clone(&ending);
    let suspending = std::thread::Builder::new()
        .name(String::from("ravana suspend"))
        .spawn(move || {
            suspend_title(&constrained, &suspend);
            routines("title suspended");
        });
    let waiting = std::thread::Builder::new()
        .name(String::from("ravana end"))
        .spawn(move || {
            std::thread::sleep(DEADLINE);
            ending("title did not finish suspending in time");
        });
    if suspending.is_err() || waiting.is_err() {
        terminate();
    }
}

/// Ends the process, once, after `then` (taken once) and the last step,
/// the desktops' modes given back.
fn finish(how: &str, then: &Mutex<Option<Then>>) {
    static FINISHED: AtomicBool = AtomicBool::new(false);
    if FINISHED.swap(true, Ordering::AcqRel) {
        return;
    }
    tracing::info!(target: "system", "{how}; ending the title");
    if let Some(then) = lock(then).take() {
        then();
    }
    if let Some(last) = LAST.get() {
        last();
    }
    crate::window::give_back_modes();
    terminate();
}

/// Ends the process at once with code 0, once the launcher's relay has the
/// last lines.
fn terminate() -> ! {
    ravana_core::relay::flush(RELAY_DEADLINE);
    let process = unsafe { GetCurrentProcess() };
    let _ = unsafe { TerminateProcess(process, 0) };
    std::process::exit(0)
}

/// Ends the title when the console asks: Ctrl+C, Ctrl+Break, or the
/// console closing, which allows a few seconds.
unsafe extern "system" fn console_event(kind: u32) -> BOOL {
    end("the console asked the title to end", None);
    if matches!(
        kind,
        CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT
    ) {
        std::thread::sleep(CONSOLE_DEADLINE);
    }
    BOOL(1)
}

/// Lets Ctrl+C and the console closing end the title properly.
pub fn watch_console() {
    if let Err(error) = unsafe { SetConsoleCtrlHandler(Some(console_event), true) } {
        tracing::debug!(target: "system", %error, "no console events");
    }
}

/// Starts Ravana again with `arguments`, the "then" step of a relaunch:
/// the new process inherits a handle to this one, named by
/// [`RELAUNCHED_FROM`], and waits for it to end before it touches the
/// title's files.
pub fn relaunch(arguments: &[String]) {
    let program = match std::env::current_exe() {
        Ok(program) => program,
        Err(error) => {
            tracing::error!(target: "system", %error, "no relaunch: Ravana's executable is unknown; the title just ends");
            return;
        }
    };
    let mut command = std::process::Command::new(program);
    command.args(arguments);
    if let Some(handle) = inheritable_self() {
        command.env(RELAUNCHED_FROM, handle.to_string());
    }
    match command.spawn() {
        Ok(child) => tracing::info!(target: "system", pid = child.id(), "the title relaunches"),
        Err(error) => {
            tracing::error!(target: "system", %error, "the relaunch did not start; the title just ends");
        }
    }
}

/// A real, inheritable handle to this process, as a number; `None` when
/// Windows refuses one.
fn inheritable_self() -> Option<usize> {
    let process = unsafe { GetCurrentProcess() };
    let mut handle = HANDLE::default();
    let duplicated = unsafe {
        DuplicateHandle(
            process,
            process,
            process,
            &raw mut handle,
            0,
            true,
            DUPLICATE_SAME_ACCESS,
        )
    };
    duplicated.ok().map(|()| handle.0.addr())
}

/// The relaunch hand-off of a new process: when [`RELAUNCHED_FROM`] names
/// the process this one replaces, the variable is removed and that
/// process is given up to 30 seconds to end.
pub fn wait_for_the_one_replaced() {
    let Some(number) = std::env::var(RELAUNCHED_FROM)
        .ok()
        .and_then(|text| text.trim().parse::<usize>().ok())
    else {
        return;
    };
    unsafe { std::env::remove_var(RELAUNCHED_FROM) };
    let handle = HANDLE(std::ptr::with_exposed_provenance_mut(number));
    let millis = u32::try_from(RELAUNCH_WAIT.as_millis()).unwrap_or(u32::MAX);
    let waited = unsafe { WaitForSingleObject(handle, millis) };
    if waited != WAIT_OBJECT_0 {
        tracing::warn!(target: "system", "the process this one replaces had not ended in time");
    }
    let _ = unsafe { CloseHandle(handle) };
}

#[cfg(test)]
mod tests;
