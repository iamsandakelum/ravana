//! The compiler guard on an AMD card: AMD's driver can fail inside its own
//! compiler while it makes a pipeline, reading an address in the first
//! pages, under the load of many compiles at once and not on the same
//! pipelines each run, which ends the game. A handler first in the
//! process's chain takes such a fault, a read below 64 KiB by an
//! instruction of the driver's library, on a thread making a pipeline: it
//! parks that thread for good and hands its record to the watcher, which
//! tells the record's waiters the driver failed on it, so its draws are
//! dropped, and starts a worker in the parked one's place. A fifth fault in
//! a run, or no pipeline made for two minutes after one while pipelines
//! wait, ends the run plainly, as the parked thread may hold the driver's
//! locks. Only where the driver's library is loaded, on an AMD card run by
//! AMD's own driver, unless `RAVANA_AMD_COMPILER_GUARD=0`.

use std::cell::Cell;
use std::sync::atomic::{AtomicPtr, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::Thread;
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::fault::{Fault, Position, Verdict};

use super::record::Record;

/// Whether the guard is put in place on an AMD card: on unless `0`.
static GUARD: Flag = Flag::new("RAVANA_AMD_COMPILER_GUARD", Rule::OnUnlessZero);

/// The driver's library whose compiler the guard watches.
const DRIVER: &str = "amdxc64.dll";

/// The faults the driver's compiler makes read below this address.
const LOW_PAGES: usize = 0x1_0000;

/// The workers a run starts in parked ones' places before a fault ends it.
const MOST_REPLACED: usize = 4;

/// How long the run may go after a fault with pipelines waiting and none
/// made before it ends.
const STUCK: Duration = Duration::from_secs(120);

/// How often the watcher looks at what the handler handed it.
const LOOK: Duration = Duration::from_millis(250);

/// Records the handler can hand the watcher at once.
const HANDED: usize = 8;

/// The guard in place: the driver's library's span, from its first byte to
/// past its last, and the watcher.
#[derive(Debug)]
struct Guard {
    /// The span.
    span: (usize, usize),
    /// The watcher thread.
    watcher: Thread,
}

/// The guard, once its making was tried: none where it is not wanted or
/// the driver's library is not there.
static PLACED: OnceLock<Option<Guard>> = OnceLock::new();

/// The records the handler handed the watcher, each an `Arc` let go into a
/// pointer; null where a slot is free.
static FAILED: [AtomicPtr<Record>; HANDED] =
    [const { AtomicPtr::new(std::ptr::null_mut()) }; HANDED];

/// The faults taken this run.
static FAULTS: AtomicUsize = AtomicUsize::new(0);

/// Pipelines made since the start, as the workers count them.
static MADE: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// The record this thread is making a pipeline of, while it does.
    static MAKING: Cell<*const Record> = const { Cell::new(std::ptr::null()) };
}

/// Puts the guard in place, once, on an AMD card whose driver's library is
/// loaded, unless `RAVANA_AMD_COMPILER_GUARD=0`; `replace` starts a worker
/// in a parked one's place. Whether it is in place.
pub fn place(replace: fn()) -> bool {
    PLACED
        .get_or_init(|| {
            if !GUARD.on() || !crate::host::amd_own_driver() {
                return None;
            }
            let module = ravana_sys::library::loaded(DRIVER)?;
            let span = ravana_sys::library::image_span(module)?;
            let watcher = std::thread::Builder::new()
                .name(String::from("ravana compiler guard"))
                .spawn(move || watch(replace))
                .ok()?
                .thread()
                .clone();
            ravana_sys::fault::add(caught, Position::First)?.keep();
            tracing::info!(target: "pipelines", "the compiler guard watches AMD's driver while pipelines are made");
            Some(Guard { span, watcher })
        })
        .is_some()
}

/// Makes a pipeline of `record` with `make` on this thread, watched by the
/// guard where it is in place: the thread holds a share of the record
/// while it makes it, which the handler hands on if the driver fails;
/// where the guard is not in place, made as it is.
pub fn making<T>(record: &Arc<Record>, make: impl FnOnce() -> T) -> T {
    if !matches!(PLACED.get(), Some(Some(_))) {
        return make();
    }
    MAKING.set(Arc::into_raw(Arc::clone(record)));
    let result = make();
    let held = MAKING.replace(std::ptr::null());
    if !held.is_null() {
        drop(unsafe { Arc::from_raw(held) });
    }
    MADE.fetch_add(1, Ordering::Relaxed);
    result
}

/// The handler: a read below the first 64 KiB by an instruction of the
/// driver's library, on a thread making a pipeline, hands the thread's
/// share of the record to the watcher and parks the thread for good; any
/// other fault passes on.
fn caught(fault: &mut Fault<'_>) -> Verdict {
    let Some(Some(guard)) = PLACED.get() else {
        return Verdict::Pass;
    };
    let at = fault.instruction();
    let low = fault.address().is_some_and(|address| address < LOW_PAGES);
    let inside = (guard.span.0..guard.span.1).contains(&at);
    if !fault.is_access_violation() || !low || !inside || MAKING.get().is_null() {
        return Verdict::Pass;
    }
    let held = MAKING.replace(std::ptr::null()).cast_mut();
    let handed = FAILED.iter().any(|slot| {
        slot.compare_exchange(
            std::ptr::null_mut(),
            held,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_ok()
    });
    if handed {
        guard.watcher.unpark();
    }
    loop {
        std::thread::park();
    }
}

/// The watcher's life: each record the handler hands it is refused to its
/// waiters, a worker started in the parked one's place with `replace`;
/// the run ends at the fifth fault, or when no pipeline was made for two
/// minutes after one while pipelines wait.
fn watch(replace: fn()) {
    let mut since: Option<(Instant, u64)> = None;
    loop {
        std::thread::park_timeout(LOOK);
        for slot in &FAILED {
            let held = slot.swap(std::ptr::null_mut(), Ordering::AcqRel);
            if held.is_null() {
                continue;
            }
            let record = unsafe { Arc::from_raw(held.cast_const()) };
            let faults = FAULTS.fetch_add(1, Ordering::AcqRel) + 1;
            tracing::error!(target: "pipelines", faults, key = %record.key_hex(), "AMD's driver failed inside its compiler making a pipeline: its draws are dropped and a worker takes the stopped one's place");
            super::build_queue::refused_by_driver(&record);
            super::struck::strike(&record.key_hex());
            if faults > MOST_REPLACED {
                crate::failure::fail(
                    "AMD's driver failed inside its compiler making pipelines five times in this run",
                );
            }
            replace();
            since = Some((Instant::now(), MADE.load(Ordering::Relaxed)));
        }
        if let Some((at, made)) = since
            && at.elapsed() > STUCK
            && MADE.load(Ordering::Relaxed) == made
            && super::build_queue::records_waiting()
        {
            crate::failure::fail(
                "no pipeline was made for two minutes after AMD's driver failed inside its compiler",
            );
        }
    }
}

/// The faults the guard took this run.
pub fn faults() -> usize {
    FAULTS.load(Ordering::Relaxed)
}
