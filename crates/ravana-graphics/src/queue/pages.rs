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
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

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

/// What maps pages: the platform's page-mapping copies, (to, from,
/// bytes) each, from 0 unmapping; true only when every copy was made.
#[derive(Debug, Clone, Copy)]
pub struct Mappers {
    /// One copy.
    pub one: fn(u64, u64, u64) -> bool,
    /// Many copies in order, as one call.
    pub many: fn(&[(u64, u64, u64)]) -> bool,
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
}

impl Mapping {
    /// Makes the copies in one call, once the flights that may write where
    /// they map have landed, spec 03 3.9; a failure warned of once, naming
    /// the pool.
    pub fn map(self) {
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
        let failed = !self.whole || !mapped;
        if failed && !WARNED.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", pool = format_args!("{:#x}", self.pool), pool_pages = self.pool_pages, whole = self.whole, mapped, "a page mapping the title asked for failed");
        }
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
    let mapping = Mapping {
        mappers,
        copies,
        pool,
        pool_pages,
        whole,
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
