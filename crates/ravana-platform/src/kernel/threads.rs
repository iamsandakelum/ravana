//! The game's threads: the priorities they ask for, and the argument list
//! its `main` reads. Six of the game's threads ask for idle priority, the
//! streaming pager among them; on the console they get what the rest of
//! the title leaves of their cores, but on a PC whose cores are busy such a
//! thread ran about once in four seconds, so idle through lowest become
//! below normal.

use std::ffi::{CString, c_char};
use std::sync::OnceLock;

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Threading::{SetThreadPriority, THREAD_PRIORITY};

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

/// `SetThreadPriority` with the game's low priorities lifted.
///
/// # Safety
///
/// `thread` must be a thread handle the game holds.
pub unsafe extern "system" fn set_thread_priority(thread: HANDLE, priority: i32) -> i32 {
    i32::from(unsafe { SetThreadPriority(thread, THREAD_PRIORITY(lifted(priority))) }.is_ok())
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
