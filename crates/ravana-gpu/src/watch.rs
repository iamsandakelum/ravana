//! Who in the game writes what, for traces. The return addresses inside
//! the game's image on a call's stack name the game's code that made it;
//! and the page of title memory `RAVANA_WATCH` names can be watched while
//! frames are traced: made read-only, each write to it faults, is noted
//! with the writing instruction and the game's return addresses above it,
//! and runs once the page is writable again for that one instruction,
//! until enough writes are noted.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, Once, PoisonError};

use windows::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, EXCEPTION_CONTINUE_EXECUTION, EXCEPTION_CONTINUE_SEARCH,
    EXCEPTION_POINTERS, RtlCaptureStackBackTrace,
};

/// Where the game's image lies.
const GAME: std::ops::Range<u64> = 0x1_4000_0000..0x1_6000_0000;

/// The most return addresses a trace names.
const CALLERS: usize = 6;

/// The most writes to a watched page noted.
const MOST_WRITES: usize = 64;

/// Bytes of a page.
const PAGE: u64 = 0x1000;

/// An access violation.
const ACCESS_VIOLATION: u32 = 0xC000_0005;

/// A single step.
const SINGLE_STEP: u32 = 0x8000_0004;

/// The trap flag of `EFLAGS`.
const TRAP: u32 = 0x100;

/// The read-only page protection.
const READ_ONLY: u32 = 0x02;

/// The page watched, 0 for none.
static WATCHED: AtomicU64 = AtomicU64::new(0);

/// The protection the watched page had.
static ORIGINAL: AtomicU32 = AtomicU32::new(0);

/// Writes noted so far.
static NOTED: AtomicUsize = AtomicUsize::new(0);

/// Each write noted: the writing instruction, the byte written, and the
/// game's return addresses above it.
static WRITES: Mutex<Vec<(u64, u64, Vec<u64>)>> = Mutex::new(Vec::new());

thread_local! {
    /// Whether this thread steps over a write to the watched page.
    static STEPPING: AtomicBool = const { AtomicBool::new(false) };
}

/// The return addresses inside the game's image on the stack of the call
/// in progress, nearest first.
pub(crate) fn callers() -> Vec<u64> {
    let mut frames = [std::ptr::null_mut::<c_void>(); 48];
    let count = unsafe { RtlCaptureStackBackTrace(1, &mut frames, None) };
    frames[..usize::from(count)]
        .iter()
        .map(|frame| frame.addr() as u64)
        .filter(|address| GAME.contains(address))
        .take(CALLERS)
        .collect()
}

/// The values inside the game's image among the 512 quadwords of stack
/// from `stack` up: the return addresses above a faulting instruction.
fn stack_callers(stack: u64) -> Vec<u64> {
    let Ok(start) = usize::try_from(stack) else {
        return Vec::new();
    };
    let words = (0..512_usize)
        .take_while(|index| ravana_sys::vm::readable(start + index * 8, 8))
        .count();
    (0..words)
        .map(|index| unsafe {
            std::ptr::with_exposed_provenance::<u64>(start + index * 8).read_unaligned()
        })
        .filter(|value| GAME.contains(value))
        .take(CALLERS)
        .collect()
}

/// Watches the page `RAVANA_WATCH` names for writes, when it names one and
/// none is watched.
pub(crate) fn watch_wanted() {
    static WANTED: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let address = *WANTED.get_or_init(|| {
        std::env::var("RAVANA_WATCH")
            .ok()
            .and_then(|text| u64::from_str_radix(text.trim().trim_start_matches("0x"), 16).ok())
            .unwrap_or(0)
    });
    if address != 0 {
        watch(address);
    }
}

/// Watches the page holding title address `address` for writes, unless
/// one is watched.
fn watch(address: u64) {
    static HANDLER: Once = Once::new();
    let page = address & !(PAGE - 1);
    if page == 0
        || WATCHED
            .compare_exchange(0, page, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
    {
        return;
    }
    HANDLER.call_once(|| {
        let handle = unsafe { AddVectoredExceptionHandler(1, Some(on_exception)) };
        if handle.is_null() {
            tracing::warn!(target: "d3d12", "no handler to watch a page with");
        }
    });
    let Ok(start) = usize::try_from(page) else {
        return;
    };
    NOTED.store(0, Ordering::Release);
    match unsafe { ravana_sys::vm::protect(start, 4096, READ_ONLY) } {
        Ok(original) => {
            ORIGINAL.store(original, Ordering::Release);
            tracing::debug!(target: "d3d12", page = format_args!("{page:#x}"), "a page is watched for writes");
        }
        Err(error) => {
            WATCHED.store(0, Ordering::Release);
            tracing::debug!(target: "d3d12", %error, "a page cannot be watched");
        }
    }
}

/// Stops watching, makes the page writable again, and logs the writes
/// noted.
pub(crate) fn report() {
    let page = WATCHED.load(Ordering::Acquire);
    if page == 0 {
        return;
    }
    NOTED.store(MOST_WRITES, Ordering::Release);
    if let Ok(start) = usize::try_from(page) {
        let _ = unsafe { ravana_sys::vm::protect(start, 4096, ORIGINAL.load(Ordering::Acquire)) };
    }
    WATCHED.store(0, Ordering::Release);
    let writes = std::mem::take(&mut *WRITES.lock().unwrap_or_else(PoisonError::into_inner));
    tracing::debug!(target: "d3d12", page = format_args!("{page:#x}"), writes = writes.len(), "the watched page's writes");
    for (instruction, at, callers) in writes {
        tracing::debug!(
            target: "d3d12",
            instruction = format_args!("{instruction:#x}"),
            at = format_args!("{at:#x}"),
            callers = format_args!("{callers:#x?}"),
            "a write to the watched page"
        );
    }
}

/// The watch's exception handler: a write to the watched page is noted,
/// the page made writable and the writing instruction stepped over, then
/// the page made read-only again while fewer than [`MOST_WRITES`] were
/// noted.
///
/// # Safety
///
/// Called by Windows with the exception's records.
unsafe extern "system" fn on_exception(pointers: *mut EXCEPTION_POINTERS) -> i32 {
    let page = WATCHED.load(Ordering::Acquire);
    if pointers.is_null() || page == 0 {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let pointers = unsafe { &*pointers };
    if pointers.ExceptionRecord.is_null() || pointers.ContextRecord.is_null() {
        return EXCEPTION_CONTINUE_SEARCH;
    }
    let record = unsafe { &*pointers.ExceptionRecord };
    let context = unsafe { &mut *pointers.ContextRecord };
    let Ok(start) = usize::try_from(page) else {
        return EXCEPTION_CONTINUE_SEARCH;
    };
    match record.ExceptionCode.0.cast_unsigned() {
        ACCESS_VIOLATION
            if record.NumberParameters >= 2
                && record.ExceptionInformation[0] == 1
                && record.ExceptionInformation[1] as u64 & !(PAGE - 1) == page =>
        {
            let at = record.ExceptionInformation[1] as u64;
            if NOTED.fetch_add(1, Ordering::AcqRel) < MOST_WRITES {
                let callers = stack_callers(context.Rsp);
                WRITES.lock().unwrap_or_else(PoisonError::into_inner).push((
                    context.Rip,
                    at,
                    callers,
                ));
            }
            let _ =
                unsafe { ravana_sys::vm::protect(start, 4096, ORIGINAL.load(Ordering::Acquire)) };
            context.EFlags |= TRAP;
            STEPPING.with(|stepping| stepping.store(true, Ordering::Release));
            EXCEPTION_CONTINUE_EXECUTION
        }
        SINGLE_STEP if STEPPING.with(|stepping| stepping.swap(false, Ordering::AcqRel)) => {
            context.EFlags &= !TRAP;
            if NOTED.load(Ordering::Acquire) < MOST_WRITES
                && WATCHED.load(Ordering::Acquire) == page
            {
                let _ = unsafe { ravana_sys::vm::protect(start, 4096, READ_ONLY) };
            }
            EXCEPTION_CONTINUE_EXECUTION
        }
        _ => EXCEPTION_CONTINUE_SEARCH,
    }
}
