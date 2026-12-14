//! What mapping costs, counted while the streaming log is on and taken by
//! its line once a second, or under the compatibility layer written to the
//! log every ten seconds: mapping calls, their pages, time, longest call
//! and wait for the view book; page-mapping copies, their time, pages and
//! pages that continue a run; and the unmaps, splits, maps and commits
//! under them, each with its time.

use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

/// `RAVANA_LAYER_COSTS`: `0` writes no line of the mapping costs under the
/// compatibility layer.
static LAYER_COSTS: Flag = Flag::new("RAVANA_LAYER_COSTS", Rule::OnUnlessZero);

/// How often the line of the mapping costs is written under the layer.
const LAYER_EVERY: Duration = Duration::from_secs(10);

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

/// Whether costs are counted.
#[cfg(test)]
fn counting() -> bool {
    ON.load(Ordering::Relaxed)
}

/// Whether the line of the mapping costs is written: under the
/// compatibility layer, as `layered` says, with the switch on, as `switch`
/// says, and no streaming log taking the costs, as `streaming` says.
const fn writes_layer_line(layered: bool, switch: bool, streaming: bool) -> bool {
    layered && switch && !streaming
}

/// Under the compatibility layer, where each map and unmap of the game's
/// memory is a request to the layer's own server, turns counting on and
/// starts a thread that writes the costs to the log every ten seconds,
/// once; not where the streaming log takes them, nor with
/// `RAVANA_LAYER_COSTS=0`.
pub(crate) fn layer_line() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let streaming = crate::dstorage::log::on();
        if !writes_layer_line(ravana_sys::layer::layered(), LAYER_COSTS.on(), streaming) {
            return;
        }
        count();
        let _ = std::thread::Builder::new()
            .name(String::from("ravana-layer-costs"))
            .spawn(|| {
                loop {
                    std::thread::sleep(LAYER_EVERY);
                    tell(&take());
                }
            });
    });
}

/// Writes `costs`, ten seconds of them, to the log, where a mapping call
/// or a copy was made, times in microseconds.
fn tell(costs: &Costs) {
    if costs.calls == 0 && costs.copies == 0 {
        return;
    }
    let micros = |nanoseconds: u64| nanoseconds / 1_000;
    tracing::info!(
        target: "xmem",
        calls = costs.calls,
        pages = costs.pages,
        call_us = micros(costs.call_ns),
        longest_us = micros(costs.longest_ns),
        book_wait_us = micros(costs.wait_ns),
        copies = costs.copies,
        copy_us = micros(costs.copy_ns),
        unmaps = costs.unmaps,
        unmap_us = micros(costs.unmap_ns),
        splits = costs.splits,
        split_us = micros(costs.split_ns),
        maps = costs.maps,
        map_us = micros(costs.map_ns),
        commits = costs.commits,
        commit_us = micros(costs.commit_ns),
        "mapping of the game's memory in the last 10 s under the compatibility layer (RAVANA_LAYER_COSTS)"
    );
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

#[cfg(test)]
mod tests {
    use super::{counting, layer_line, writes_layer_line};

    /// The line is written only under the compatibility layer, with its
    /// switch on and no streaming log; once started under the layer, as in
    /// the test lane, the costs are counted.
    #[test]
    fn the_layer_line_counts_only_under_the_layer() {
        assert!(writes_layer_line(true, true, false));
        assert!(!writes_layer_line(false, true, false));
        assert!(!writes_layer_line(true, false, false));
        assert!(!writes_layer_line(true, true, true));
        layer_line();
        let lane = std::env::var_os("RAVANA_LANE").is_some()
            && std::env::var("RAVANA_LAYER_COSTS").as_deref() != Ok("0");
        if lane {
            assert!(counting());
        }
    }
}
