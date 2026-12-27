//! A key that ends the player's life, for leaving a mission step the game
//! cannot leave, with `RAVANA_DIE_KEY=1`: F6, pressed while the game's
//! window has the keyboard, kills the player through the game's own
//! functions, so the mission fails, and after two deaths the game's
//! mission-failed screen offers to skip the checkpoint.
//!
//! Code put in the place of the script engine's call into a program looks
//! at F6 at most every [`LOOK_MS`]. Once it went down, the next call that is
//! the outermost on its thread, with no other program running there, makes
//! its thread the one now running and its script's id the current one, as
//! the call itself does for its run; the function scripts call for the
//! player's person gives its handle, and the function that sets an entity's
//! health sets it to 0; the thread's state is put back, and the call runs as
//! it was. The call and both functions are checked first; on a build Ravana
//! does not know, or one whose code differs, nothing is changed.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch::{self, detour};
use ravana_sys::safe::{load_u8, load_u32, load_u64, write};
use ravana_title::hooks::{
    INSTANCE_ID, SCRIPT_ID_NOW, SCRIPT_THREAD_NOW, SCRIPTS_READY, ScriptCalls, THREAD_CALLS,
    THREAD_INSTANCE,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_F6};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// `RAVANA_DIE_KEY`, only at 1: F6 ends the player's life.
static DIE_KEY: Flag = Flag::new("RAVANA_DIE_KEY", Rule::OnlyIfOne);

/// The call as it was.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// The image's base and the build's functions, once the call is taken over.
static AT: OnceLock<(usize, ScriptCalls)> = OnceLock::new();

/// Whether F6 went down and the player's life is still to end.
static ASKED: AtomicBool = AtomicBool::new(false);

/// Whether F6 was down at the last look.
static HELD: AtomicBool = AtomicBool::new(false);

/// When F6 was last looked at, in milliseconds from [`START`].
static LOOKED_MS: AtomicU64 = AtomicU64::new(0);

/// When the hook first ran.
static START: OnceLock<Instant> = OnceLock::new();

/// The least time between two looks at F6, in milliseconds.
const LOOK_MS: u64 = 20;

/// The script engine's call into a program.
type ScriptCall = extern "system" fn(usize, usize, u32, usize, usize, u32) -> u64;

/// A function scripts call, given their call's context.
type Called = extern "system" fn(*mut Context);

/// What a program's call hands the function it calls.
#[repr(C)]
struct Context {
    /// The arguments' cells.
    arguments: *mut u64,
    /// The results' cells.
    results: *mut u64,
    /// The arguments given.
    count: i32,
    /// The results room is left for.
    room: u32,
}

/// Cells a call reads or writes, aligned as the functions read them.
#[repr(C, align(32))]
struct Cells([u64; 32]);

/// Whether the game's window has the keyboard: the foreground window is
/// this process's.
fn focused() -> bool {
    let window = unsafe { GetForegroundWindow() };
    if window.is_invalid() {
        return false;
    }
    let mut process = 0_u32;
    unsafe { GetWindowThreadProcessId(window, Some(&raw mut process)) };
    process == unsafe { GetCurrentProcessId() }
}

/// Looks at F6 at most every [`LOOK_MS`]: going down while the game's window
/// has the keyboard asks for the player's life to end.
fn look_at_key() {
    let now = u64::try_from(START.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(0);
    let last = LOOKED_MS.load(Ordering::Relaxed);
    if now.saturating_sub(last) < LOOK_MS
        || LOOKED_MS
            .compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let down = unsafe { GetAsyncKeyState(i32::from(VK_F6.0)) } < 0;
    if down && !HELD.swap(true, Ordering::Relaxed) && focused() {
        ASKED.store(true, Ordering::Release);
        tracing::info!(target: "runtime", "F6 went down: the player's life ends at the next script call (RAVANA_DIE_KEY)");
    } else if !down {
        HELD.store(false, Ordering::Relaxed);
    }
}

/// Calls the function at `at` with `arguments`, its results' cells given
/// back.
fn call(at: usize, arguments: &[u64]) -> [u64; 4] {
    let mut given = Cells([0; 32]);
    let mut results = Cells([0; 32]);
    let count = arguments.len().min(given.0.len());
    given.0[..count].copy_from_slice(&arguments[..count]);
    let mut context = Context {
        arguments: given.0.as_mut_ptr(),
        results: results.0.as_mut_ptr(),
        count: i32::try_from(count).unwrap_or(0),
        room: 4,
    };
    let function = unsafe { std::mem::transmute::<usize, Called>(at) };
    function(&raw mut context);
    [results.0[0], results.0[1], results.0[2], results.0[3]]
}

/// Ends the player's life from the call into a program on `thread`, when
/// asked and the call is the outermost on its thread with no other program
/// running there: the thread made the one now running for the two calls,
/// then put back.
fn end_life(thread: usize) {
    let Some(&(base, calls)) = AT.get() else {
        return;
    };
    let block = ravana_sys::process::static_storage(0);
    if block == 0 || load_u8(block + SCRIPTS_READY).is_none_or(|ready| ready == 0) {
        return;
    }
    let running = |at: usize| at != 0 && load_u32(at + THREAD_CALLS).is_none_or(|calls| calls != 0);
    let Some(was) = load_u64(block + SCRIPT_THREAD_NOW).and_then(|at| usize::try_from(at).ok())
    else {
        return;
    };
    if thread == 0 || running(thread) || running(was) {
        return;
    }
    let Some(instance) = load_u64(thread + THREAD_INSTANCE)
        .and_then(|at| usize::try_from(at).ok())
        .filter(|&at| at != 0)
    else {
        return;
    };
    let (Some(id), Some(id_was)) = (
        load_u32(instance + INSTANCE_ID),
        load_u32(block + SCRIPT_ID_NOW),
    ) else {
        return;
    };
    if !ASKED.swap(false, Ordering::AcqRel) {
        return;
    }
    let thread_bytes = u64::try_from(thread).unwrap_or(0).to_le_bytes();
    if !write(block + SCRIPT_THREAD_NOW, &thread_bytes)
        || !write(block + SCRIPT_ID_NOW, &id.to_le_bytes())
    {
        return;
    }
    let player = call(base + calls.player.offset, &[]);
    if player[0] != 0 {
        call(
            base + calls.health.offset,
            &[player[0], player[1], 0, 0, 0, 0, 0],
        );
    }
    write(block + SCRIPT_ID_NOW, &id_was.to_le_bytes());
    write(
        block + SCRIPT_THREAD_NOW,
        &u64::try_from(was).unwrap_or(0).to_le_bytes(),
    );
    tracing::info!(target: "runtime", found = player[0] != 0, script = id, "the player's life was ended at F6 (RAVANA_DIE_KEY)");
}

/// The code put in the place of the call into a program: F6 looked at, the
/// player's life ended when asked, then the call as it was.
extern "system" fn script_call(
    thread: usize,
    entry: usize,
    count: u32,
    arguments: usize,
    results: usize,
    room: u32,
) -> u64 {
    look_at_key();
    if ASKED.load(Ordering::Acquire) {
        end_life(thread);
    }
    let original =
        unsafe { std::mem::transmute::<usize, ScriptCall>(ORIGINAL.load(Ordering::Acquire)) };
    original(thread, entry, count, arguments, results, room)
}

/// Puts code in the place of the script engine's call into a program in
/// the image at `base`, whose executable hashes to `build`, with
/// `RAVANA_DIE_KEY=1` and a build Ravana knows: the call and both functions
/// checked first, nothing changed when one differs; said either way. Called
/// before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if !DIE_KEY.on() {
        return;
    }
    let Some(calls) = build
        .and_then(ravana_title::hooks::hooks)
        .map(|hooks| hooks.script_calls)
    else {
        tracing::warn!(target: "runtime", "the script engine is unknown for this build; F6 does nothing (RAVANA_DIE_KEY)");
        return;
    };
    if let Some(offset) = calls.verify(base, patch::holds) {
        tracing::warn!(target: "runtime", offset = format_args!("{offset:#x}"), "the script engine's code differs from the known build's; F6 does nothing (RAVANA_DIE_KEY)");
        return;
    }
    if AT.set((base, calls)).is_err() {
        return;
    }
    let function = calls.call;
    let placed = unsafe {
        detour::detour(
            base + function.offset,
            function.start,
            function.moved,
            script_call as *const () as usize,
            &ORIGINAL,
        )
    };
    match placed {
        Ok(()) => {
            tracing::info!(target: "runtime", "F6 ends the player's life, so a mission step the game cannot leave can be failed and skipped (RAVANA_DIE_KEY)");
        }
        Err(error) => {
            tracing::warn!(target: "runtime", %error, "the script engine's call could not be taken over; F6 does nothing (RAVANA_DIE_KEY)");
        }
    }
}
