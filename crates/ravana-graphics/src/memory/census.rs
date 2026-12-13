//! The census of the copies of title memory by the class of memory they
//! cover, to order the per-frame work by what it costs for each: the
//! title's graphics heap, its alias pool, the streaming pager's pool, its
//! write-combined heap, its coherent heaps, the windows over memory
//! outside buffers, the rest, and the windows over Ravana's arena of
//! streamed memory apart from the other windows. A copy's class is worked
//! out once, as it is made, from the reservation holding all of it, as the
//! title asked for it; the work done for each class is counted, and one
//! line a second gives it a frame: refreshes and the megabytes they took,
//! ranges asked of the write log, those of them meeting a buffer object,
//! and ranges guarded at submission, ranges declared written, megabytes
//! sent to card sides, pieces compared on the card, pieces fetched back
//! and snapshot megabytes.
//! `RAVANA_CLASS_COUNTS=0` counts nothing. Whether a range lies in the
//! alias pool is asked at every fill, title copy and refresh of a
//! submission and for every step the card might take, so with
//! `RAVANA_POOL_APART` the pool's reservations are kept apart and a range
//! none of them holds is answered with no lookup among the title's other
//! reservations, tens of thousands of commits in its arena among them.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule};

/// Whether the work is counted by class: `RAVANA_CLASS_COUNTS`, on unless
/// 0.
static CLASS_COUNTS: Flag = Flag::new("RAVANA_CLASS_COUNTS", Rule::OnUnlessZero);

/// Whether the alias pool's reservations are kept apart, so a range none of
/// them holds is known outside the pool at once: `RAVANA_POOL_APART`, on
/// unless 0.
static POOL_APART: Flag = Flag::new("RAVANA_POOL_APART", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// A test's word, for its own thread alone, on keeping the pool's
    /// reservations apart: none as `RAVANA_POOL_APART` says.
    static APART_FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Has the calling test's thread keep the pool's reservations apart or not,
/// whatever `RAVANA_POOL_APART` says; none goes back to it.
#[cfg(test)]
pub fn force_pool_apart(forced: Option<bool>) {
    APART_FORCED.set(forced);
}

/// The XMem flags of the title's graphics heap.
const GRAPHICS_HEAP: u64 = 0x27;

/// The XMem flags and protection of the title's alias pool.
const ALIAS_POOL: (u64, u32) = (0x23, 0x2404);

/// The XMem flags and protection of the streaming pager's view of its pool.
const PAGER_POOL: (u64, u32) = (0x23, 0x2004);

/// The XMem flags and protection of the title's write-combined heap.
const WRITE_COMBINED: (u64, u32) = (0x283, 0x2404);

/// The label in a reservation's protection of memory the card reads
/// coherently.
const COHERENT: u32 = 0x2_0000;

/// The class of memory a copy covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// The title's graphics heap.
    Heap = 0,
    /// The title's alias pool.
    Pool = 1,
    /// The streaming pager's pool.
    Pager = 2,
    /// The title's write-combined heap.
    WriteCombined = 3,
    /// A coherent heap of the title's.
    Coherent = 4,
    /// A window over memory outside buffers.
    Window = 5,
    /// Anything else, or a range no one reservation holds.
    Other = 6,
    /// A window over Ravana's arena of streamed memory.
    ArenaWindow = 7,
}

/// How many classes there are.
const CLASSES: usize = 8;

/// The names of the classes on the line, in their order.
const NAMES: [&str; CLASSES] = [
    "heap",
    "pool",
    "pager",
    "write_combined",
    "coherent",
    "window",
    "other",
    "arena_window",
];

/// The work counted for each class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Work {
    /// Refreshes of a copy.
    Refreshes = 0,
    /// The bytes they took.
    RefreshBytes = 1,
    /// Ranges asked of the write log at a submission.
    Asked = 2,
    /// Ranges guarded at a submission.
    Guarded = 3,
    /// Ranges declared written by shaders.
    Declared = 4,
    /// Bytes sent to card sides.
    Sent = 5,
    /// Pieces compared on the card.
    Compared = 6,
    /// Pieces fetched back from the card.
    Fetched = 7,
    /// Bytes snapshotted before a submission's lists.
    Snapshots = 8,
    /// Ranges asked of the write log at a submission that meet a buffer
    /// object.
    OverObjects = 9,
}

/// How many kinds of work are counted.
const WORKS: usize = 10;

/// Whether the work is counted by class, `RAVANA_CLASS_COUNTS`.
pub fn counting() -> bool {
    CLASS_COUNTS.on()
}

/// The work counted since the meter last spoke, by class.
static COUNTS: [[AtomicU64; WORKS]; CLASSES] =
    [const { [const { AtomicU64::new(0) }; WORKS] }; CLASSES];

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// The class of `[start, start + length)`, a window when `window`, one
/// over Ravana's arena when it starts there: by the reservation holding
/// all of it.
pub fn of(start: u64, length: u64, window: bool) -> Class {
    if window {
        return if super::streamed::in_arena(start) {
            Class::ArenaWindow
        } else {
            Class::Window
        };
    }
    let (Ok(at), Ok(bytes)) = (usize::try_from(start), usize::try_from(length.max(1))) else {
        return Class::Other;
    };
    class_of(ravana_watch::reservations::holding(at, bytes))
}

/// The bytes of the title's alias pool: its reservations' runs, each held
/// whole by one reservation of the pool's flags and protection, summed.
pub fn pool_bytes() -> u64 {
    ravana_watch::reservations::with_flags(ALIAS_POOL.0)
        .into_iter()
        .filter(|&(start, end)| {
            ravana_watch::reservations::holding(start, end.saturating_sub(start))
                == Some(ALIAS_POOL)
        })
        .map(|(start, end)| u64::try_from(end.saturating_sub(start)).unwrap_or(0))
        .sum()
}

/// Whether the reservation holding all of `[start, start + length)`, a
/// length of 0 taken as 1, is one of the title's alias pool, as [`of`]
/// classes it: with the pool's reservations kept apart,
/// `RAVANA_POOL_APART`, a range none of them holds is not, with no lookup
/// among the others.
pub fn in_pool(start: u64, length: u64) -> bool {
    let (Ok(at), Ok(bytes)) = (usize::try_from(start), usize::try_from(length.max(1))) else {
        return false;
    };
    if pool_apart() && !ravana_watch::reservations::kept_holds(at, bytes) {
        return false;
    }
    class_of(ravana_watch::reservations::holding(at, bytes)) == Class::Pool
}

/// Whether the pool's reservations are kept apart: `RAVANA_POOL_APART`, or
/// a test's word, the watch asked to keep them apart at the first ask, as
/// it keeps one kind apart.
fn pool_apart() -> bool {
    static KEPT: OnceLock<bool> = OnceLock::new();
    let kept = || *KEPT.get_or_init(|| ravana_watch::reservations::keep_apart(ALIAS_POOL));
    #[cfg(test)]
    if let Some(forced) = APART_FORCED.get() {
        return forced && kept();
    }
    POOL_APART.on() && kept()
}

/// The class of memory a reservation of XMem flags and protection
/// `holding` holds; none for memory no one reservation holds.
pub fn class_of(holding: Option<(u64, u32)>) -> Class {
    match holding {
        Some((GRAPHICS_HEAP, _)) => Class::Heap,
        Some(found) if found == ALIAS_POOL => Class::Pool,
        Some(found) if found == PAGER_POOL => Class::Pager,
        Some(found) if found == WRITE_COMBINED => Class::WriteCombined,
        Some((_, protect)) if protect & COHERENT != 0 => Class::Coherent,
        _ => Class::Other,
    }
}

/// Counts `amount` of `work` for copies of `class`.
pub fn count(class: Class, work: Work, amount: u64) {
    if amount == 0 || !CLASS_COUNTS.on() {
        return;
    }
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    COUNTS[class as usize][work as usize].fetch_add(amount, Ordering::Relaxed);
}

/// Tells, a frame over the second's `frames`, the work of each class that
/// had any, as one field a class.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let frames = frames.max(1) as f64;
    let rows: Vec<String> = COUNTS
        .iter()
        .enumerate()
        .filter_map(|(class, works)| {
            let taken: [u64; WORKS] =
                std::array::from_fn(|work| works[work].swap(0, Ordering::Relaxed));
            if taken.iter().all(|&amount| amount == 0) {
                return None;
            }
            let per = |work: Work| taken[work as usize] as f64 / frames;
            let mb = |work: Work| per(work) / f64::from(1 << 20);
            Some(format!(
                "{}: refreshes {:.1} refresh_mb {:.2} asked {:.1} over_objects {:.1} guarded {:.1} declared {:.1} sent_mb {:.2} compared {:.0} fetched {:.1} snapshot_mb {:.2}",
                NAMES[class],
                per(Work::Refreshes),
                mb(Work::RefreshBytes),
                per(Work::Asked),
                per(Work::OverObjects),
                per(Work::Guarded),
                per(Work::Declared),
                mb(Work::Sent),
                per(Work::Compared),
                per(Work::Fetched),
                mb(Work::Snapshots),
            ))
        })
        .collect();
    if rows.is_empty() {
        return;
    }
    tracing::info!(target: "host", classes = %rows.join("; "), "copies by class per frame (RAVANA_CLASS_COUNTS)");
}

#[cfg(test)]
mod tests;
