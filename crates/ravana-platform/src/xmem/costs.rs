//! What mapping costs, counted while the streaming log is on and taken by
//! its line once a second: mapping calls, their pages, time, longest
//! call and wait for the view book; page-mapping copies, their time,
//! pages and pages that continue a run; and the unmaps, splits, maps and
//! commits under them, each with its time.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

/// Whether costs are counted.
static ON: AtomicBool = AtomicBool::new(false);

/// One counter of each kind, in the order the line writes them.
#[derive(Debug, Default)]
struct Counters {
    /// Mapping calls.
    calls: AtomicU64,
    /// Pages they named.
    pages: AtomicU64,
    /// Nanoseconds in them.
    call_ns: AtomicU64,
    /// Nanoseconds of the longest.
    longest_ns: AtomicU64,
    /// Nanoseconds waiting for the view book.
    wait_ns: AtomicU64,
    /// Page-mapping copy calls.
    copies: AtomicU64,
    /// Nanoseconds in them.
    copy_ns: AtomicU64,
    /// Unmaps.
    unmaps: AtomicU64,
    /// Nanoseconds in them.
    unmap_ns: AtomicU64,
    /// Splits and joins of placeholders.
    splits: AtomicU64,
    /// Nanoseconds in them.
    split_ns: AtomicU64,
    /// Maps.
    maps: AtomicU64,
    /// Nanoseconds in them.
    map_ns: AtomicU64,
    /// Commits.
    commits: AtomicU64,
    /// Nanoseconds in them.
    commit_ns: AtomicU64,
    /// Pages page-mapping copies looked at.
    copy_pages: AtomicU64,
    /// Of those, pages continuing a run of the one before.
    continuing: AtomicU64,
}

/// The counters.
static COUNTERS: Counters = Counters {
    calls: AtomicU64::new(0),
    pages: AtomicU64::new(0),
    call_ns: AtomicU64::new(0),
    longest_ns: AtomicU64::new(0),
    wait_ns: AtomicU64::new(0),
    copies: AtomicU64::new(0),
    copy_ns: AtomicU64::new(0),
    unmaps: AtomicU64::new(0),
    unmap_ns: AtomicU64::new(0),
    splits: AtomicU64::new(0),
    split_ns: AtomicU64::new(0),
    maps: AtomicU64::new(0),
    map_ns: AtomicU64::new(0),
    commits: AtomicU64::new(0),
    commit_ns: AtomicU64::new(0),
    copy_pages: AtomicU64::new(0),
    continuing: AtomicU64::new(0),
};

/// The costs since the last take.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Costs {
    /// Mapping calls.
    pub calls: u64,
    /// Pages they named.
    pub pages: u64,
    /// Nanoseconds in them.
    pub call_ns: u64,
    /// Nanoseconds of the longest.
    pub longest_ns: u64,
    /// Nanoseconds waiting for the view book.
    pub wait_ns: u64,
    /// Page-mapping copy calls.
    pub copies: u64,
    /// Nanoseconds in them.
    pub copy_ns: u64,
    /// Unmaps.
    pub unmaps: u64,
    /// Nanoseconds in them.
    pub unmap_ns: u64,
    /// Splits and joins of placeholders.
    pub splits: u64,
    /// Nanoseconds in them.
    pub split_ns: u64,
    /// Maps.
    pub maps: u64,
    /// Nanoseconds in them.
    pub map_ns: u64,
    /// Commits.
    pub commits: u64,
    /// Nanoseconds in them.
    pub commit_ns: u64,
    /// Pages page-mapping copies looked at.
    pub copy_pages: u64,
    /// Of those, pages continuing a run of the one before.
    pub continuing: u64,
}

/// Turns counting on, as the streaming log starts.
pub fn count() {
    ON.store(true, Ordering::Relaxed);
}

/// The costs since the last take, the counters zeroed.
pub fn take() -> Costs {
    let take = |counter: &AtomicU64| counter.swap(0, Ordering::Relaxed);
    let c = &COUNTERS;
    Costs {
        calls: take(&c.calls),
        pages: take(&c.pages),
        call_ns: take(&c.call_ns),
        longest_ns: take(&c.longest_ns),
        wait_ns: take(&c.wait_ns),
        copies: take(&c.copies),
        copy_ns: take(&c.copy_ns),
        unmaps: take(&c.unmaps),
        unmap_ns: take(&c.unmap_ns),
        splits: take(&c.splits),
        split_ns: take(&c.split_ns),
        maps: take(&c.maps),
        map_ns: take(&c.map_ns),
        commits: take(&c.commits),
        commit_ns: take(&c.commit_ns),
        copy_pages: take(&c.copy_pages),
        continuing: take(&c.continuing),
    }
}

/// A timing begun while counting is on.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Timing(Option<Instant>);

/// Begins a timing; nothing when counting is off.
pub(crate) fn start() -> Timing {
    Timing(ON.load(Ordering::Relaxed).then(Instant::now))
}

impl Timing {
    /// Nanoseconds since the timing began, or `None` when counting is off.
    fn elapsed(self) -> Option<u64> {
        self.0
            .map(|began| u64::try_from(began.elapsed().as_nanos()).unwrap_or(u64::MAX))
    }
}

/// Adds one to `count` and the time since `timing` to `time`.
fn add(timing: Timing, count: &AtomicU64, time: &AtomicU64) {
    if let Some(nanoseconds) = timing.elapsed() {
        count.fetch_add(1, Ordering::Relaxed);
        time.fetch_add(nanoseconds, Ordering::Relaxed);
    }
}

/// A mapping call of `pages` pages ended.
pub(crate) fn call(timing: Timing, pages: usize) {
    if let Some(nanoseconds) = timing.elapsed() {
        COUNTERS.calls.fetch_add(1, Ordering::Relaxed);
        COUNTERS
            .pages
            .fetch_add(u64::try_from(pages).unwrap_or(u64::MAX), Ordering::Relaxed);
        COUNTERS.call_ns.fetch_add(nanoseconds, Ordering::Relaxed);
        COUNTERS
            .longest_ns
            .fetch_max(nanoseconds, Ordering::Relaxed);
    }
}

/// The view book was waited for since `timing`.
pub(crate) fn waited(timing: Timing) {
    if let Some(nanoseconds) = timing.elapsed() {
        COUNTERS.wait_ns.fetch_add(nanoseconds, Ordering::Relaxed);
    }
}

/// A page-mapping copy call ended.
pub(crate) fn copy(timing: Timing) {
    add(timing, &COUNTERS.copies, &COUNTERS.copy_ns);
}

/// A copy looked at `pages` pages, `continuing` of them continuing a run.
pub(crate) fn copy_pages(pages: usize, continuing: usize) {
    if ON.load(Ordering::Relaxed) {
        let count = |pages: usize| u64::try_from(pages).unwrap_or(u64::MAX);
        COUNTERS
            .copy_pages
            .fetch_add(count(pages), Ordering::Relaxed);
        COUNTERS
            .continuing
            .fetch_add(count(continuing), Ordering::Relaxed);
    }
}

/// An unmap ended.
pub(crate) fn unmap(timing: Timing) {
    add(timing, &COUNTERS.unmaps, &COUNTERS.unmap_ns);
}

/// A split or join ended.
pub(crate) fn split(timing: Timing) {
    add(timing, &COUNTERS.splits, &COUNTERS.split_ns);
}

/// A map ended.
pub(crate) fn map(timing: Timing) {
    add(timing, &COUNTERS.maps, &COUNTERS.map_ns);
}

/// A commit ended.
pub(crate) fn commit(timing: Timing) {
    add(timing, &COUNTERS.commits, &COUNTERS.commit_ns);
}
