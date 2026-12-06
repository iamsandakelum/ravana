//! Runs of the game's memory held back from it until their first touch, so
//! what the card wrote there can go in late. A run is made inaccessible as
//! a whole, one protection change for all its pages, and the one fault
//! handler takes its first touch, a read or a write, of the game's or of
//! one of Ravana's own routines: the run's pages get their protection back,
//! the lander the card's side installed puts in what it holds for the run,
//! and the access runs again. Runs that would share a page are one run.
//! View memory, whose protection the guard book owns, is never held, nor a
//! range of pages of more than one protection or not all committed, nor
//! anything before a lander is installed. Memory the game frees lets its
//! runs go with nothing put in, and the card's side is told, so what it
//! kept for them goes too. The lander and the forgetter run under the runs'
//! lock and hold nothing back themselves.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// A page.
const PAGE: usize = 0x1000;

/// `PAGE_NOACCESS`.
const NO_ACCESS: u32 = 0x01;

/// `MEM_COMMIT`.
const COMMITTED: u32 = 0x1000;

/// What the card's side installs to put in what it holds for a run: the
/// run's first byte and its end, and the touch that landed it. The run's
/// pages hold their protection again while it runs.
pub type Lander = fn(usize, usize, Touch);

/// The touch that landed a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Touch {
    /// One of Ravana's own routines touched it, or a reader that cannot
    /// fault asked for it.
    pub ours: bool,
    /// The touch was a write.
    pub write: bool,
}

/// What the card's side installs to let go of what it holds for a run the
/// game freed: the run's first byte and its end.
pub type Forgetter = fn(usize, usize);

/// The lander and the forgetter, once installed.
static LANDER: OnceLock<(Lander, Forgetter)> = OnceLock::new();

/// A held run: its end and the protection its pages had.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Run {
    /// The byte past its last page.
    end: usize,
    /// The protection its pages had before it was held.
    protection: u32,
}

/// The held runs by their first byte; no two share a page.
static HELD: Mutex<BTreeMap<usize, Run>> = Mutex::new(BTreeMap::new());

/// Whether any run is held, asked first by the fault handler.
static ANY: AtomicBool = AtomicBool::new(false);

/// How many runs landed lately the handler remembers, for a fault that
/// waited while another landed its run.
const RECENT: usize = 64;

/// The runs landed lately, first byte and end, newest at the write place.
static LANDED: Mutex<([(usize, usize); RECENT], usize)> = Mutex::new(([(0, 0); RECENT], 0));

/// How long after a landing a fault that waited for it may still find its
/// run among those landed lately.
const LATELY: Duration = Duration::from_millis(2);

/// When the counting of [`LAST_LANDED`] began.
static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// When a run last landed, in microseconds since [`EPOCH`], plus one; 0
/// before any.
static LAST_LANDED: AtomicU64 = AtomicU64::new(0);

/// Microseconds since [`EPOCH`], plus one.
fn now_micros() -> u64 {
    u64::try_from(EPOCH.elapsed().as_micros())
        .unwrap_or(u64::MAX)
        .saturating_add(1)
}

/// What [`COUNTS`] counts, in order.
#[derive(Debug, Clone, Copy)]
pub enum Counted {
    /// Ranges held.
    Held = 0,
    /// Ranges refused: view memory, mixed protections, uncommitted pages or
    /// a protection that would not change.
    Refused = 1,
    /// Runs the game's first touch landed.
    GameTouches = 2,
    /// Runs one of Ravana's own routines touched first.
    OwnTouches = 3,
    /// Runs landed as asked, by a reader that cannot fault.
    Asked = 4,
    /// Runs let go with their memory.
    Forgotten = 5,
}

/// How many kinds [`COUNTS`] counts.
pub const COUNTED: usize = 6;

/// What was counted since the counts were last taken.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Counts one of `what`.
fn tally(what: Counted) {
    COUNTS[what as usize].fetch_add(1, Ordering::Relaxed);
}

/// The counts since they were last taken, by [`Counted`], starting again.
pub fn tallied() -> [u64; COUNTED] {
    COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// Installs the lander and the forgetter, once; false when they were in
/// place.
pub fn install(lander: Lander, forgetter: Forgetter) -> bool {
    LANDER.set((lander, forgetter)).is_ok()
}

/// The held runs.
fn held() -> MutexGuard<'static, BTreeMap<usize, Run>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `[start, end)` widened to whole pages.
const fn pages_of(start: usize, end: usize) -> (usize, usize) {
    (start / PAGE * PAGE, end.div_ceil(PAGE) * PAGE)
}

/// The protection all of `[start, end)` has, committed, in one region; none
/// for pages of more than one protection, or not all committed.
fn protection_of(start: usize, end: usize) -> Option<u32> {
    let region = ravana_sys::vm::query(start).ok()?;
    let covers = region.base <= start && end <= region.base.saturating_add(region.size);
    (covers && region.state == COMMITTED && region.protect != NO_ACCESS).then_some(region.protect)
}

/// Holds the pages of `[start, end)`, widened to whole pages, back from the
/// game until their first touch: joined with every held run they meet, and
/// the joined run's pages made inaccessible in one change. The run held, as
/// its first byte and end; none, with nothing changed, without a lander,
/// for an empty range, for view memory, for pages of more than one
/// protection, ones not committed or ones of another protection than the
/// runs they join, or where the protection will not change.
pub fn hold(start: usize, end: usize) -> Option<(usize, usize)> {
    if LANDER.get().is_none() || end <= start {
        return None;
    }
    let (mut first, mut last) = pages_of(start, end);
    if crate::guards::is_view_memory(first, last) {
        tally(Counted::Refused);
        return None;
    }
    let mut runs = held();
    let met: Vec<(usize, Run)> = runs
        .range(..last)
        .rev()
        .take_while(|&(_, run)| run.end > first)
        .map(|(&at, &run)| (at, run))
        .collect();
    let mut protection = met.first().map(|&(_, run)| run.protection);
    for &(at, run) in &met {
        first = first.min(at);
        last = last.max(run.end);
    }
    let mut cursor = first;
    let mut pieces = met
        .iter()
        .map(|&(at, run)| (at, run.end))
        .collect::<Vec<_>>();
    pieces.sort_unstable();
    for &(at, run_end) in pieces.iter().chain(std::iter::once(&(last, last))) {
        if cursor < at {
            let Some(found) = protection_of(cursor, at) else {
                tally(Counted::Refused);
                return None;
            };
            if *protection.get_or_insert(found) != found {
                tally(Counted::Refused);
                return None;
            }
        }
        cursor = cursor.max(run_end);
    }
    let Some(protection) = protection else {
        tally(Counted::Refused);
        return None;
    };
    if unsafe { ravana_sys::vm::protect(first, last - first, NO_ACCESS) }.is_err() {
        tally(Counted::Refused);
        return None;
    }
    for (at, _) in met {
        runs.remove(&at);
    }
    runs.insert(
        first,
        Run {
            end: last,
            protection,
        },
    );
    ANY.store(true, Ordering::Release);
    tally(Counted::Held);
    Some((first, last))
}

/// Gives the run at `start` its protection back, has the lander put its
/// bytes in for `touch`, and lets it go, remembered as landed lately;
/// under the runs' lock, `runs`.
fn land_locked(runs: &mut BTreeMap<usize, Run>, start: usize, run: Run, touch: Touch) {
    let _ = unsafe { ravana_sys::vm::protect(start, run.end - start, run.protection) };
    if let Some((lander, _)) = LANDER.get() {
        lander(start, run.end, touch);
    }
    runs.remove(&start);
    ANY.store(!runs.is_empty(), Ordering::Release);
    let mut landed = LANDED.lock().unwrap_or_else(PoisonError::into_inner);
    let place = landed.1 % RECENT;
    landed.0[place] = (start, run.end);
    landed.1 = landed.1.wrapping_add(1);
    LAST_LANDED.store(now_micros(), Ordering::Release);
}

/// Whether `address` lies in a run landed within [`LATELY`] and now takes
/// the access, a write when `write`: a fault that waited while another
/// landed its run, which may run again; never one long after, nor one the
/// memory still refuses, which would only fault again.
fn landed_lately(address: usize, write: bool) -> bool {
    let last = LAST_LANDED.load(Ordering::Acquire);
    let lately = u64::try_from(LATELY.as_micros()).unwrap_or(u64::MAX);
    if last == 0 || now_micros().saturating_sub(last) > lately {
        return false;
    }
    let ran = LANDED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .0
        .iter()
        .any(|&(start, end)| start <= address && address < end);
    ran && if write {
        ravana_sys::vm::writable(address, 1)
    } else {
        ravana_sys::vm::readable(address, 1)
    }
}

/// The one fault handler's question about a read, or a write when
/// `write`, at `address`, of one of Ravana's own routines when `ours`: a
/// fault in a held run lands it, and one in a run another fault landed
/// while this one waited for the lock may run again too, as
/// [`landed_lately`] says. True when the access may run again.
pub(crate) fn take_fault(address: usize, ours: bool, write: bool) -> bool {
    if !ANY.load(Ordering::Acquire) {
        return landed_lately(address, write);
    }
    let mut runs = held();
    let found = runs
        .range(..=address)
        .next_back()
        .map(|(&start, &run)| (start, run))
        .filter(|&(_, run)| address < run.end);
    let Some((start, run)) = found else {
        drop(runs);
        return landed_lately(address, write);
    };
    land_locked(&mut runs, start, run, Touch { ours, write });
    tally(if ours {
        Counted::OwnTouches
    } else {
        Counted::GameTouches
    });
    true
}

/// Lands now every held run meeting `[start, end)`, as a first touch
/// would, for a reader that cannot fault: the kernel or the card reading
/// the game's memory. The runs landed.
pub fn land_over(start: usize, end: usize) -> usize {
    if !ANY.load(Ordering::Acquire) || end <= start {
        return 0;
    }
    let mut runs = held();
    let met: Vec<(usize, Run)> = runs
        .range(..end)
        .rev()
        .take_while(|&(_, run)| run.end > start)
        .map(|(&at, &run)| (at, run))
        .collect();
    for &(at, run) in &met {
        let touch = Touch {
            ours: true,
            write: false,
        };
        land_locked(&mut runs, at, run, touch);
        tally(Counted::Asked);
    }
    met.len()
}

/// Lets go of every held run in `[at, at + len)`, or with `len` 0 in the
/// allocation at `at`, with nothing put in, the forgetter told of each: the
/// game frees that memory.
pub fn forget(at: usize, len: usize) {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let end = if len == 0 {
        reach(at)
    } else {
        at.saturating_add(len)
    };
    let mut runs = held();
    let gone: Vec<(usize, usize)> = runs
        .range(..end)
        .rev()
        .take_while(|&(_, run)| run.end > at)
        .map(|(&start, run)| (start, run.end))
        .collect();
    for (start, run_end) in gone {
        runs.remove(&start);
        if let Some((_, forgetter)) = LANDER.get() {
            forgetter(start, run_end);
        }
        tally(Counted::Forgotten);
    }
    ANY.store(!runs.is_empty(), Ordering::Release);
}

/// How far the memory the game reserved at `at` reaches: the end of its
/// last region, walked one region at a time.
fn reach(at: usize) -> usize {
    let mut end = at;
    while let Ok(region) = ravana_sys::vm::query(end) {
        if region.allocation_base != at || region.size == 0 {
            break;
        }
        end = region.base.saturating_add(region.size);
    }
    end
}

/// The runs held now, first byte and end, in order.
pub fn runs() -> Vec<(usize, usize)> {
    held()
        .iter()
        .map(|(&start, run)| (start, run.end))
        .collect()
}

#[cfg(test)]
mod tests;
