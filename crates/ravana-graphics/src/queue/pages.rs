//! `CopyPageMappingsBatchX`: the title maps 64 KiB pages of a pool (memory
//! it mapped physical pages into) at the batches' destinations, as it maps
//! streamed texture pages into its tiled heap, with ranges of pool pages
//! in order, one pool page repeated, pages unmapped, or pages left as they
//! are. The batches are planned at the call and mapped through the page
//! mappers the platform hands over when the device is made, in their
//! queue's order, as on the console the mapping is the queue's work like
//! its lists: behind what the queue has in the submission line, or holds
//! behind a wait with the line off, and at once on the calling thread when
//! it has nothing before them. Pages are mapped once the flights that may
//! write where they map have landed, as those writes are for the pages
//! mapped there before.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

use crate::list::flights::{self, Why};
use crate::object::{E_INVALIDARG, S_OK};

/// A pool page's bytes.
pub const PAGE: u64 = 1 << 16;

/// Range kind: pool pages from the start on, one after another.
const RUN: u32 = 0;

/// Range kind: the start's pool page at every page.
const REPEAT: u32 = 1;

/// Range kind: nothing at every page.
const UNMAP: u32 = 2;

/// Range kind: every page as it is.
const KEEP: u32 = 3;

/// Whether a failed mapping was warned of.
static WARNED: AtomicBool = AtomicBool::new(false);

/// The platform's page mappers.
static MAPPERS: OnceLock<Mappers> = OnceLock::new();

/// Whether page mappings keep their queue's place:
/// `RAVANA_MAPPINGS_IN_ORDER`, on unless 0.
static IN_ORDER: Flag = Flag::new("RAVANA_MAPPINGS_IN_ORDER", Rule::OnUnlessZero);

/// Whether the pool pages a mapping's copies take are looked up at the
/// call as well as when they are made, and the mappings whose pages moved
/// meanwhile counted and told: `RAVANA_MAPPING_SOURCES`, on unless 0.
static SOURCES: Flag = Flag::new("RAVANA_MAPPING_SOURCES", Rule::OnUnlessZero);

/// The mappings with their pool pages looked up twice since the meter
/// last spoke, those whose pages moved, and the pages that did.
static MOVED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Mappings whose pool pages moved since the start.
static MOVED_SEEN: AtomicU64 = AtomicU64::new(0);

/// A copy of a page mapping not made yet: its mapping's number, its
/// destination's start and end, the pool memory it shows there, 0 for an
/// unmapping, and when it was asked.
type Noted = (u64, u64, u64, u64, Instant);

/// The copies of page mappings not made yet.
static PENDING: Mutex<Vec<Noted>> = Mutex::new(Vec::new());

/// The number the next mapping noted as not made takes.
static NEXT_PENDING: AtomicU64 = AtomicU64::new(1);

/// The most copies noted as not made; past them none are noted.
const MOST_PENDING: usize = 16_384;

/// Notes the destinations of `copies` as not mapped yet: their mapping's
/// number, 0 when too many are noted already.
fn note_pending(copies: &[(u64, u64, u64)]) -> u64 {
    let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    if copies.is_empty() || pending.len() + copies.len() > MOST_PENDING {
        return 0;
    }
    let number = NEXT_PENDING.fetch_add(1, Ordering::Relaxed);
    let asked = Instant::now();
    pending.extend(
        copies
            .iter()
            .map(|&(to, from, bytes)| (number, to, to.saturating_add(bytes), from, asked)),
    );
    number
}

/// Notes `copies`, each (destination, pool memory, bytes), as page
/// mappings not made yet, for a test: their number.
#[cfg(test)]
pub(crate) fn pending_for_test(copies: &[(u64, u64, u64)]) -> u64 {
    note_pending(copies)
}

/// Takes the copies of the mapping numbered `number` off those not made
/// yet, for a test.
#[cfg(test)]
pub(crate) fn made_for_test(number: u64) {
    PENDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|&(noted, ..)| noted != number);
}

/// How long the oldest page mapping not made yet whose destination meets
/// title memory `[from, from + len)` has waited since it was asked; none
/// when none does.
pub fn pending_over(from: u64, len: u64) -> Option<Duration> {
    let end = from.saturating_add(len);
    PENDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|&&(_, to, until, _, _)| to < end && from < until)
        .map(|&(_, _, _, _, asked)| asked.elapsed())
        .max()
}

/// The pool memory the newest page mapping not made yet whose destination
/// holds `at` will show there; none when none does, or when that one
/// unmaps it.
pub fn pending_source(at: u64) -> Option<u64> {
    PENDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|&&(_, to, until, _, _)| (to..until).contains(&at))
        .max_by_key(|&&(number, ..)| number)
        .and_then(|&(_, to, _, from, _)| (from != 0).then(|| from + (at - to)))
}

/// The 64 KiB pages of title memory `[from, from + len)` a view of the
/// platform's shows a pool page at, and the pages there; none before the
/// platform hands its mappers over.
pub fn shown_pages(from: u64, len: u64) -> Option<(usize, usize)> {
    let mappers = MAPPERS.get()?;
    let mut pages = Vec::new();
    (mappers.sources)(from, len, &mut pages);
    Some((pages.iter().filter(|&&page| page != 0).count(), pages.len()))
}

/// Whether the moved mappings' line was given to the meter.
static MOVED_SPEAKING: AtomicBool = AtomicBool::new(false);

/// The moved mappings told before only powers of two are.
const MOVED_TOLD_FIRST: u64 = 32;

/// What maps pages: the platform's page-mapping copies, (to, from,
/// bytes) each, from 0 unmapping; true only when every copy was made.
#[derive(Debug, Clone, Copy)]
pub struct Mappers {
    /// One copy.
    pub one: fn(u64, u64, u64) -> bool,
    /// Many copies in order, as one call.
    pub many: fn(&[(u64, u64, u64)]) -> bool,
    /// The pages a copy from an address would take now, one word per
    /// page appended, 0 where none is shown.
    pub sources: fn(u64, u64, &mut Vec<u64>),
}

/// Hands the platform's page mappers over; only the first counts. False
/// when some were handed over already.
pub fn set_mappers(mappers: Mappers) -> bool {
    MAPPERS.set(mappers).is_ok()
}

/// One batch as the title passes it: the address of the first page it
/// maps, its range count, its ranges.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Batch {
    /// The address of the first page it maps.
    pub destination: u64,
    /// How many ranges it holds.
    pub count: u32,
    /// Its ranges.
    pub ranges: *const Range,
}

/// One range of a batch, in pages.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    /// What the pages become.
    pub kind: u32,
    /// The first pool page it takes.
    pub start: u32,
    /// How many pages it covers.
    pub count: u32,
}

/// The copies `ranges` make from `destination` on, over the pool at
/// `pool` of `pool_pages` pages, appended to `copies`; whether every
/// range was one the pool holds and of a known kind.
pub fn plan(
    destination: u64,
    ranges: &[Range],
    pool: u64,
    pool_pages: u32,
    copies: &mut Vec<(u64, u64, u64)>,
) -> bool {
    let fits = |start: u32, count: u32| {
        start
            .checked_add(count)
            .is_some_and(|end| end <= pool_pages)
    };
    let mut at = destination;
    let mut whole = true;
    for range in ranges {
        let bytes = u64::from(range.count) * PAGE;
        let source = pool.wrapping_add(u64::from(range.start) * PAGE);
        match range.kind {
            RUN if fits(range.start, range.count) => copies.push((at, source, bytes)),
            REPEAT if fits(range.start, 1) => {
                let pages = (0..u64::from(range.count))
                    .map(|page| (at.wrapping_add(page * PAGE), source, PAGE));
                copies.extend(pages);
            }
            UNMAP => copies.push((at, 0, bytes)),
            KEEP => {}
            _ => whole = false,
        }
        at = at.wrapping_add(bytes);
    }
    whole
}

/// A call's page mappings, planned from the title's batches at the call:
/// the mappers they go through, the copies in order, the pool, and whether
/// every range was one the pool holds and of a known kind.
#[derive(Debug)]
pub struct Mapping {
    /// The mappers.
    mappers: Mappers,
    /// The copies, (to, from, bytes) each.
    copies: Vec<(u64, u64, u64)>,
    /// The pool's address.
    pool: u64,
    /// The pool's pages.
    pool_pages: u32,
    /// Whether every range was planned.
    whole: bool,
    /// The pool pages its copies took at the call, and when, unless
    /// `RAVANA_MAPPING_SOURCES=0`.
    taken: Option<(Vec<u64>, Instant)>,
    /// Its number among the mappings noted as not made; 0 when not noted.
    pending: u64,
}

impl Mapping {
    /// Makes the copies in one call, once the flights that may write where
    /// they map have landed, spec 03 3.9; a failure warned of once, naming
    /// the pool. With the pool pages taken at the call, those its copies
    /// take now are compared with them first.
    pub fn map(self) {
        if let Some((taken, asked)) = &self.taken {
            let now = sources_of(&self.mappers, &self.copies);
            note_moved(
                (self.pool, moved_copy(&self.copies, taken, &now)),
                (changed(taken, &now), taken.len()),
                asked.elapsed(),
            );
        }
        let destinations: Vec<(u64, u64)> = self
            .copies
            .iter()
            .map(|&(to, _, bytes)| (to, to.saturating_add(bytes)))
            .collect();
        if !destinations.is_empty() {
            flights::settle(Why::Mapping, || flights::touches(&destinations));
        }
        let mapped = match self.copies.as_slice() {
            [] => true,
            [(to, from, bytes)] => (self.mappers.one)(*to, *from, *bytes),
            all => (self.mappers.many)(all),
        };
        if self.pending != 0 {
            PENDING
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|&(number, ..)| number != self.pending);
        }
        let failed = !self.whole || !mapped;
        if failed && !WARNED.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", pool = format_args!("{:#x}", self.pool), pool_pages = self.pool_pages, whole = self.whole, mapped, "a page mapping the title asked for failed");
        }
    }
}

/// The pool pages `copies` take now, through `mappers`: one word per page
/// of each copy that takes pages, in order.
fn sources_of(mappers: &Mappers, copies: &[(u64, u64, u64)]) -> Vec<u64> {
    let mut pages = Vec::new();
    for &(_, from, bytes) in copies {
        if from != 0 {
            (mappers.sources)(from, bytes, &mut pages);
        }
    }
    pages
}

/// The pages of `before` and `after`, a mapping's pool pages at its call
/// and when it is made, that differ, and those only one of them has.
pub fn changed(before: &[u64], after: &[u64]) -> usize {
    let differ = before
        .iter()
        .zip(after)
        .filter(|(one, two)| one != two)
        .count();
    differ + before.len().abs_diff(after.len())
}

/// The first of `copies` that takes pool pages whose pages differ
/// between `before` and `after`, a word per page of each copy that takes
/// pages, in order: its destination and source.
pub fn moved_copy(copies: &[(u64, u64, u64)], before: &[u64], after: &[u64]) -> Option<(u64, u64)> {
    let mut at = 0_usize;
    for &(to, from, bytes) in copies.iter().filter(|copy| copy.1 != 0) {
        let pages = usize::try_from(bytes.div_ceil(PAGE)).unwrap_or(usize::MAX);
        let end = at.saturating_add(pages);
        if before.get(at..end) != after.get(at..end) {
            return Some((to, from));
        }
        at = end;
    }
    None
}

/// Notes a mapping of the pool at `pool`, made `waited` after its call,
/// `moved` of whose `pages` pool pages differ from those at the call,
/// `copy` the first copy whose pages moved: counted, and the moved ones
/// told among the first 32 and at every power of two.
fn note_moved(
    (pool, copy): (u64, Option<(u64, u64)>),
    (moved, pages): (usize, usize),
    waited: Duration,
) {
    if !MOVED_SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak_moved);
    }
    MOVED[0].fetch_add(1, Ordering::Relaxed);
    if moved == 0 {
        return;
    }
    MOVED[1].fetch_add(1, Ordering::Relaxed);
    MOVED[2].fetch_add(u64::try_from(moved).unwrap_or(u64::MAX), Ordering::Relaxed);
    let seen = MOVED_SEEN.fetch_add(1, Ordering::Relaxed) + 1;
    if seen <= MOVED_TOLD_FIRST || seen.is_power_of_two() {
        let (to, from) = copy.unwrap_or_default();
        tracing::info!(
            target: "d3d12",
            seen,
            pool = format_args!("{pool:#x}"),
            to = format_args!("{to:#x}"),
            from = format_args!("{from:#x}"),
            pages,
            moved,
            waited_ms = waited.as_millis(),
            "a page mapping whose pool pages moved while it waited"
        );
    }
}

/// Tells the mappings looked up twice in the last second, those whose
/// pool pages moved, and the pages that did, when there were any.
fn speak_moved(_frames: u64, _long: bool) {
    let [mappings, moved, pages] = MOVED
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if mappings > 0 {
        tracing::info!(target: "d3d12", mappings, moved, pages, "page mappings in the last second, and those whose pool pages moved while they waited");
    }
}

/// `CopyPageMappingsBatchX(count, batches, pool, pool pages, flags)`,
/// through the platform's page mappers, in the queue's order.
///
/// # Safety
///
/// As [`copy_on`].
pub unsafe extern "system" fn copy_page_mappings(
    queue: *mut c_void,
    count: u32,
    batches: *const Batch,
    pool: u64,
    pool_pages: u32,
    _flags: u32,
) -> i32 {
    unsafe { copy_on(queue, MAPPERS.get(), count, batches, pool, pool_pages) }
}

/// The page mappings of `count` batches at `batches` over the pool at
/// `pool` of `pool_pages` pages, given to the queue at `queue`, through
/// `mappers`: the copies every batch's ranges make, gathered at the call,
/// a batch without ranges passed by and a range the pool does not hold or
/// of an unknown kind left out; then mapped in one call, keeping the
/// queue's place unless `RAVANA_MAPPINGS_IN_ORDER=0`, a failure warned of
/// once, naming the pool. `S_OK` whatever failed, `E_INVALIDARG` without
/// mappers, or without batches when some are counted.
///
/// # Safety
///
/// `queue` is null or a live queue; `batches` is null or `count` of the
/// title's batches, each with null or its count of ranges.
pub unsafe fn copy_on(
    queue: *mut c_void,
    mappers: Option<&Mappers>,
    count: u32,
    batches: *const Batch,
    pool: u64,
    pool_pages: u32,
) -> i32 {
    let Some(&mappers) = mappers else {
        return E_INVALIDARG;
    };
    if count == 0 {
        return S_OK;
    }
    if batches.is_null() {
        return E_INVALIDARG;
    }
    let length = usize::try_from(count).unwrap_or(0);
    let batches = unsafe { std::slice::from_raw_parts(batches, length) };
    let mut copies = Vec::new();
    let mut whole = true;
    for batch in batches.iter().filter(|batch| !batch.ranges.is_null()) {
        let ranges_length = usize::try_from(batch.count).unwrap_or(0);
        let ranges = unsafe { std::slice::from_raw_parts(batch.ranges, ranges_length) };
        whole &= plan(batch.destination, ranges, pool, pool_pages, &mut copies);
    }
    let taken = SOURCES
        .on()
        .then(|| (sources_of(&mappers, &copies), Instant::now()));
    let pending = note_pending(&copies);
    let mapping = Mapping {
        mappers,
        copies,
        pool,
        pool_pages,
        whole,
        taken,
        pending,
    };
    let mapping = if mapping.copies.is_empty() || !IN_ORDER.on() {
        Some(mapping)
    } else {
        unsafe { super::keep_place(queue, mapping) }
    };
    if let Some(mapping) = mapping {
        mapping.map();
    }
    S_OK
}
