//! The game's threads: the priorities they ask for, the processors it
//! places them on, and the argument list its `main` reads. Six of the
//! game's threads ask for idle priority, the streaming pager among them; on
//! the console they get what the rest of the title leaves of their cores,
//! but on a PC whose cores are busy such a thread ran about once in four
//! seconds, so idle through lowest become below normal. The game places its
//! threads by the console's fourteen processors, its five list-recording
//! threads on 8 to 12; Windows numbers a core's two logical processors side
//! by side, which put those five on two cores and a half, so with
//! `RAVANA_TITLE_AFFINITIES` (on unless 0) its masks are not passed on and
//! each thread keeps the processors it has.

use std::ffi::{CString, c_char};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::SystemInformation::GROUP_AFFINITY;
use windows::Win32::System::Threading::{
    GetThreadGroupAffinity, SetProcessPriorityBoost, SetThreadAffinityMask, SetThreadGroupAffinity,
    SetThreadPriority, THREAD_PRIORITY,
};

use crate::process::record;

/// `0` leaves the game's thread priorities as it asks.
static TITLE_PRIORITIES: Flag = Flag::new("RAVANA_TITLE_PRIORITIES", Rule::OnUnlessZero);

/// The priority the game gets for the one it asks: idle (-15) through
/// lowest (-2) become below normal (-1); the rest stay.
pub fn lifted(asked: i32) -> i32 {
    if TITLE_PRIORITIES.on() && (-15..=-2).contains(&asked) {
        -1
    } else {
        asked
    }
}

/// `SetThreadPriority` with the game's low priorities lifted; a thread of
/// the game's whose priority crosses normal is placed again
/// (`super::placing`).
///
/// # Safety
///
/// `thread` must be a thread handle the game holds.
pub unsafe extern "system" fn set_thread_priority(thread: HANDLE, priority: i32) -> i32 {
    let done = unsafe { SetThreadPriority(thread, THREAD_PRIORITY(lifted(priority))) }.is_ok();
    if done {
        super::placing::moved(thread);
    }
    i32::from(done)
}

/// `0` passes the game's processor masks for its threads to Windows.
static TITLE_AFFINITIES: Flag = Flag::new("RAVANA_TITLE_AFFINITIES", Rule::OnUnlessZero);

/// Whether a mask of the game's was told as not passed on.
static MASK_TOLD: AtomicBool = AtomicBool::new(false);

/// Tells, the first time, that the game's mask `mask` for a thread is not
/// passed on.
fn not_passed(mask: usize) {
    if !MASK_TOLD.swap(true, Ordering::Relaxed) {
        tracing::info!(
            mask = format_args!("{mask:#x}"),
            "the game's processor masks for its threads, made for the console's processors, are not passed on (RAVANA_TITLE_AFFINITIES)"
        );
    }
}

/// `SetThreadGroupAffinity`: with `RAVANA_TITLE_AFFINITIES` the game's mask
/// is not passed on and `previous` gets the mask the thread has, as the
/// call would tell it; else, or for a null mask, Windows' call as it is.
///
/// # Safety
///
/// `thread` must be a thread handle the game holds; `affinity` is null or
/// a `GROUP_AFFINITY`, and `previous` null or room for one.
pub unsafe extern "system" fn set_thread_group_affinity(
    thread: HANDLE,
    affinity: *const GROUP_AFFINITY,
    previous: *mut GROUP_AFFINITY,
) -> i32 {
    if affinity.is_null() || !TITLE_AFFINITIES.on() {
        let previous = (!previous.is_null()).then_some(previous);
        return i32::from(unsafe { SetThreadGroupAffinity(thread, affinity, previous) }.as_bool());
    }
    not_passed(unsafe { affinity.read_unaligned() }.Mask);
    if previous.is_null() {
        return 1;
    }
    i32::from(unsafe { GetThreadGroupAffinity(thread, previous) }.as_bool())
}

/// `SetThreadAffinityMask`: with `RAVANA_TITLE_AFFINITIES` the game's mask
/// is not passed on and the answer is the mask the thread has, as the
/// call's would be; else Windows' call as it is.
///
/// # Safety
///
/// `thread` must be a thread handle the game holds.
pub unsafe extern "system" fn set_thread_affinity_mask(thread: HANDLE, mask: usize) -> usize {
    if !TITLE_AFFINITIES.on() {
        return unsafe { SetThreadAffinityMask(thread, mask) };
    }
    not_passed(mask);
    let mut has = GROUP_AFFINITY::default();
    if unsafe { GetThreadGroupAffinity(thread, &raw mut has) }.as_bool() {
        has.Mask
    } else {
        0
    }
}

/// `0` passes the game's turning off of wake boosts for its process to
/// Windows, Ravana's threads among those losing them.
static KEEP_BOOSTS: Flag = Flag::new("RAVANA_KEEP_BOOSTS", Rule::OnUnlessZero);

/// Whether the game's turning off of wake boosts was told.
static BOOSTS_TOLD: AtomicBool = AtomicBool::new(false);

/// `SetProcessPriorityBoost`: with `RAVANA_KEEP_BOOSTS`, the game's wish
/// for its own process is applied to its own threads
/// (`super::placing::boosts`), told once, and the process keeps its
/// boosts, so Ravana's threads keep theirs; else, or for another process,
/// Windows' call as it is.
///
/// # Safety
///
/// `process` must be a process handle the game holds.
pub unsafe extern "system" fn set_process_priority_boost(process: HANDLE, disable: i32) -> i32 {
    if !KEEP_BOOSTS.on() || !ravana_sys::process::is_current_process(process) {
        return i32::from(unsafe { SetProcessPriorityBoost(process, disable != 0) }.is_ok());
    }
    if disable != 0 && !BOOSTS_TOLD.swap(true, Ordering::Relaxed) {
        tracing::info!(
            "the game turns wake boosts off for its process; only its own threads lose them (RAVANA_KEEP_BOOSTS)"
        );
    }
    super::placing::boosts(disable == 0);
    1
}

/// The argument block the game's `main` reads, made once and kept for the
/// rest of the process: the addresses of the count and of the pointer to
/// the array.
static BLOCK: OnceLock<(usize, usize)> = OnceLock::new();

/// The program name and the title's arguments, those holding a NUL left
/// out.
pub fn argument_list() -> Vec<String> {
    let program = std::env::args_os()
        .next()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    std::iter::once(program)
        .chain(record::arguments().iter().cloned())
        .filter(|argument| !argument.contains('\0'))
        .collect()
}

/// Makes the block: the strings, an array of their pointers ending in a
/// null pointer, and the count without it; all kept for good, since the
/// game keeps the pointers.
fn block() -> (usize, usize) {
    *BLOCK.get_or_init(|| {
        let arguments = argument_list();
        tracing::info!(arguments = ?arguments, "the title's argument list");
        let mut pointers: Vec<*const c_char> = arguments
            .into_iter()
            .filter_map(|argument| CString::new(argument).ok())
            .map(|argument| CString::into_raw(argument).cast_const())
            .collect();
        let count = i32::try_from(pointers.len()).unwrap_or(i32::MAX);
        pointers.push(std::ptr::null());
        let array: &'static mut [*const c_char] = Box::leak(pointers.into_boxed_slice());
        let array_slot: &'static mut *const *const c_char = Box::leak(Box::new(array.as_ptr()));
        let count_slot: &'static mut i32 = Box::leak(Box::new(count));
        (
            std::ptr::from_mut(count_slot).expose_provenance(),
            std::ptr::from_mut(array_slot).expose_provenance(),
        )
    })
}

/// `__p___argc`: the address of the argument count, the same every call.
pub extern "C" fn argc_address() -> *mut i32 {
    std::ptr::with_exposed_provenance_mut(block().0)
}

/// `__p___argv`: the address of the argument array's pointer, the same
/// every call.
pub extern "C" fn argv_address() -> *mut *mut *mut c_char {
    std::ptr::with_exposed_provenance_mut(block().1)
}
