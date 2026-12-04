//! Stand-ins for imports no module provides. Each is a 32-byte thunk that
//! loads its record into `rcx` and jumps to the handler, leaving the
//! title's return address in place so the handler returns straight to the
//! caller. A call traps by default (decision 6.1.24 of the plan): going on
//! with a made-up answer usually crashes later, further from the cause.
//! Tests may ask for 0 to be returned instead. From main's `stubs.rs`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_sys::vm::{self, Placement};
use windows::Win32::System::Diagnostics::Debug::{DebugBreak, IsDebuggerPresent};

/// Bytes per thunk.
const THUNK: usize = 32;

/// The granularity blocks of thunks are made in.
const PAGE: usize = 4096;

/// `MEM_COMMIT | MEM_RESERVE`.
const COMMIT_RESERVE: u32 = 0x3000;

/// `PAGE_READWRITE`.
const READ_WRITE: u32 = 0x04;

/// `PAGE_EXECUTE_READ`.
const EXECUTE_READ: u32 = 0x20;

/// What a call of a missing import does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Policy {
    /// A line in the crash log, a break into an attached debugger, then the
    /// process aborts.
    Trap,
    /// A warning at the first call, and 0 returned.
    #[cfg_attr(not(test), expect(dead_code, reason = "only tests ask for it"))]
    ReturnZero,
}

/// One missing import's record, kept for the process's life: the handler
/// is handed it.
#[derive(Debug)]
struct Missing {
    /// `dll!name`, or `dll!#ordinal`.
    name: String,
    /// What a call does.
    policy: Policy,
    /// Calls so far.
    calls: AtomicU64,
    /// Whether a call was told of.
    told: AtomicBool,
}

/// Calls of every missing import so far, all images together.
static CALLS: AtomicU64 = AtomicU64::new(0);

/// Calls of every missing import so far.
#[cfg_attr(not(test), expect(dead_code, reason = "only tests count them"))]
pub(crate) fn calls() -> u64 {
    CALLS.load(Ordering::Relaxed)
}

/// Thunks for the missing imports `names` (each `dll!symbol`) under
/// `policy`, in a block of their own that is made read-execute and never
/// freed; the address of each, in order.
///
/// # Errors
///
/// A message when the block cannot be had or made executable.
pub(crate) fn make(names: &[String], policy: Policy) -> Result<Vec<usize>, String> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let bytes = (names.len() * THUNK).next_multiple_of(PAGE);
    let base = vm::allocate(None, bytes, COMMIT_RESERVE, READ_WRITE, Placement::ANYWHERE)
        .map_err(|error| format!("no memory for the stand-ins of missing imports: {error}"))?;
    let handler = handle as *const () as usize;
    let mut code = vec![0xCC_u8; bytes];
    let mut thunks = Vec::with_capacity(names.len());
    for (index, (name, room)) in names
        .iter()
        .zip(code.as_chunks_mut::<THUNK>().0)
        .enumerate()
    {
        let record: &'static Missing = Box::leak(Box::new(Missing {
            name: name.clone(),
            policy,
            calls: AtomicU64::new(0),
            told: AtomicBool::new(false),
        }));
        thunk(
            room,
            std::ptr::from_ref(record).expose_provenance(),
            handler,
        );
        thunks.push(base + index * THUNK);
    }
    let block = std::ptr::with_exposed_provenance_mut::<u8>(base);
    unsafe { std::ptr::copy_nonoverlapping(code.as_ptr(), block, bytes) };
    unsafe { vm::protect(base, bytes, EXECUTE_READ) }
        .map_err(|error| format!("the stand-ins of missing imports cannot run: {error}"))?;
    ravana_sys::patch::settle(base, bytes);
    Ok(thunks)
}

/// Fills `room` with `mov rcx, record; mov rax, handler; jmp rax`; the
/// rest stays `int3`.
fn thunk(room: &mut [u8], record: usize, handler: usize) {
    room[..2].copy_from_slice(&[0x48, 0xB9]);
    room[2..10].copy_from_slice(&record.to_le_bytes());
    room[10..12].copy_from_slice(&[0x48, 0xB8]);
    room[12..20].copy_from_slice(&handler.to_le_bytes());
    room[20..22].copy_from_slice(&[0xFF, 0xE0]);
}

/// The first return address on the stack outside Ravana's own module, as
/// `module+offset`: where the title called from, as the thunks jump.
fn title_caller() -> String {
    let base = |address: usize| ravana_sys::process::module_at(address).map(|(_, base)| base);
    let own = base(title_caller as *const () as usize);
    ravana_sys::process::return_addresses(0, 8)
        .into_iter()
        .find(|&address| base(address) != own)
        .map_or_else(
            || String::from("an unknown place"),
            |address| crate::crash::place(address as u64),
        )
}

/// Where every thunk jumps, with its record: counts the call, then traps
/// or gives 0 as the record's policy says, naming where the title called
/// from.
extern "system" fn handle(record: &'static Missing) -> u64 {
    CALLS.fetch_add(1, Ordering::Relaxed);
    record.calls.fetch_add(1, Ordering::Relaxed);
    match record.policy {
        Policy::ReturnZero => {
            if !record.told.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "imports", import = record.name.as_str(), caller = title_caller(), "the title called a function no module provides; it gets 0");
            }
            0
        }
        Policy::Trap => trap(&record.name, &title_caller()),
    }
}

/// Ends the process for a call of the missing import `name` from
/// `caller`: an error and a crash-log line, a break into an attached
/// debugger, then an abort.
fn trap(name: &str, caller: &str) -> ! {
    ravana_platform::loader::crash_note(&format!(
        "Ravana: the title called {name}, which no module provides, from {caller}"
    ));
    if unsafe { IsDebuggerPresent() }.as_bool() {
        unsafe { DebugBreak() };
    }
    std::process::abort()
}
