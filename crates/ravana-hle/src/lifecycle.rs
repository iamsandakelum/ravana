//! The game's life cycle, as on the console, where a game is never told it
//! is closing. Closing its window, or Ctrl+C in Ravana's console, first
//! constrains the game and then suspends it: its own routines run, which is
//! when it finishes what it is doing and saves. Once they have returned and
//! every save Ravana is writing is on disk, the process ends.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use windows::Win32::System::Console::{
    CTRL_CLOSE_EVENT, CTRL_LOGOFF_EVENT, CTRL_SHUTDOWN_EVENT, SetConsoleCtrlHandler,
};
use windows::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows::core::BOOL;

use crate::runtime;

/// A routine the game registers: `(flag, context)`, the flag saying whether
/// it is now suspended (or constrained) rather than running freely.
type Routine = unsafe extern "system" fn(u8, *mut c_void);

/// A registration: its id, the routine and its context's address.
type Registration = (usize, Routine, usize);

/// The game's suspend and resume routines.
static STATE_ROUTINES: Mutex<Vec<Registration>> = Mutex::new(Vec::new());

/// The game's constrain routines.
static CONSTRAIN_ROUTINES: Mutex<Vec<Registration>> = Mutex::new(Vec::new());

/// How long the game's routines may take before the process ends anyway.
const ROUTINE_DEADLINE: Duration = Duration::from_secs(10);

/// How long Ravana waits for the saves it is writing.
const SAVE_DEADLINE: Duration = Duration::from_secs(20);

/// How long a closing console waits for the end, at most.
const CONSOLE_DEADLINE: Duration = Duration::from_secs(4);

/// How long the launcher's relay is given to take the last events.
const RELAY_DEADLINE: Duration = Duration::from_millis(500);

/// `ERROR_INVALID_PARAMETER`.
const INVALID_PARAMETER: u32 = 87;

/// A lock, whether or not a panicking thread held it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Ravana's replacement for the life cycle function `name`, if any.
pub(crate) fn find(name: &str) -> Option<*const ()> {
    let function = match name {
        "RegisterAppStateChangeNotification" => register_state as *const (),
        "UnregisterAppStateChangeNotification" => unregister_state as *const (),
        "RegisterAppConstrainedChangeNotification" => register_constrain as *const (),
        "UnregisterAppConstrainedChangeNotification" => unregister_constrain as *const (),
        _ => return None,
    };
    Some(function)
}

/// Adds `routine` to `list` and writes its registration.
///
/// # Safety
///
/// `registration` is null or room for a handle.
unsafe fn register(
    list: &Mutex<Vec<Registration>>,
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let Some(routine) = routine else {
        return INVALID_PARAMETER;
    };
    if registration.is_null() {
        return INVALID_PARAMETER;
    }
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
/// `registration` is null or room for a handle.
unsafe extern "system" fn register_state(
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    unsafe { register(&STATE_ROUTINES, routine, context, registration) }
}

/// `UnregisterAppStateChangeNotification(registration)`.
extern "system" fn unregister_state(registration: usize) {
    lock(&STATE_ROUTINES).retain(|&(id, _, _)| id != registration);
}

/// `RegisterAppConstrainedChangeNotification(routine, context,
/// registration out)`. The PC's own never calls the routine, so a game
/// waiting for it would never suspend.
///
/// # Safety
///
/// `registration` is null or room for a handle.
unsafe extern "system" fn register_constrain(
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    unsafe { register(&CONSTRAIN_ROUTINES, routine, context, registration) }
}

/// `UnregisterAppConstrainedChangeNotification(registration)`.
extern "system" fn unregister_constrain(registration: usize) {
    lock(&CONSTRAIN_ROUTINES).retain(|&(id, _, _)| id != registration);
}

/// Calls every routine in `list` with `flag`.
fn call(list: &Mutex<Vec<Registration>>, flag: u8) {
    let routines = lock(list).clone();
    for (_, routine, context) in routines {
        unsafe { routine(flag, std::ptr::with_exposed_provenance_mut(context)) };
    }
}

/// Ends the process at once, once the launcher's relay has the last
/// events.
fn terminate() -> ! {
    ravana_core::relay::flush(RELAY_DEADLINE);
    let process = unsafe { GetCurrentProcess() };
    let _ = unsafe { TerminateProcess(process, 0) };
    std::process::exit(0)
}

/// Ends the game as the console would, once, on a thread of its own: the
/// game's routines wait for its main thread, which may be the caller.
pub(crate) fn end(reason: &'static str) {
    static ENDING: AtomicBool = AtomicBool::new(false);
    if ENDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana end"))
        .spawn(move || finish(reason));
    if spawned.is_err() {
        terminate();
    }
}

/// Constrains and suspends the game, waits for the saves being written,
/// then ends the process.
fn finish(reason: &str) -> ! {
    tracing::info!(target: "system", reason, "the game is suspended so it can save before it ends");
    let (done, finished) = std::sync::mpsc::channel();
    let routines = std::thread::Builder::new()
        .name(String::from("ravana suspend"))
        .spawn(move || {
            call(&CONSTRAIN_ROUTINES, 1);
            call(&STATE_ROUTINES, 1);
            let _ = done.send(());
        });
    if routines.is_ok() && finished.recv_timeout(ROUTINE_DEADLINE).is_err() {
        tracing::warn!(target: "system", "the game's suspend routines had not returned in time");
    }
    if !runtime::settle_saves(SAVE_DEADLINE) {
        tracing::warn!(target: "system", "a save was still being written when the game ended");
    }
    tracing::info!(target: "system", "the game ended");
    terminate()
}

/// Ends the game when the console asks: Ctrl+C, Ctrl+Break, or the console
/// closing, which allows a few seconds.
unsafe extern "system" fn console_event(kind: u32) -> BOOL {
    end("the console asked the game to end");
    if matches!(
        kind,
        CTRL_CLOSE_EVENT | CTRL_LOGOFF_EVENT | CTRL_SHUTDOWN_EVENT
    ) {
        std::thread::sleep(CONSOLE_DEADLINE);
    }
    BOOL(1)
}

/// Lets Ctrl+C and the console closing end the game properly.
pub(crate) fn watch_console() {
    if let Err(error) = unsafe { SetConsoleCtrlHandler(Some(console_event), true) } {
        tracing::debug!(target: "system", %error, "no console events");
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::{STATE_ROUTINES, call, register_state, unregister_state};

    /// Counts the routine's calls with the flag set.
    unsafe extern "system" fn suspended(flag: u8, context: *mut c_void) {
        let count = unsafe { &*context.cast::<AtomicU32>() };
        count.fetch_add(u32::from(flag), Ordering::SeqCst);
    }

    /// Registered routines are called until unregistered.
    #[test]
    fn routines_register() {
        let count = AtomicU32::new(0);
        let context = std::ptr::from_ref(&count).cast_mut().cast();
        let mut registration = 0;
        assert_eq!(
            unsafe { register_state(Some(suspended), context, &raw mut registration) },
            0
        );
        assert_ne!(registration, 0);
        call(&STATE_ROUTINES, 1);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        unregister_state(registration);
        call(&STATE_ROUTINES, 1);
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_ne!(
            unsafe { register_state(None, context, &raw mut registration) },
            0
        );
    }
}
