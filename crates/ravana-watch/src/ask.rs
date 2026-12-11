//! Questions put to the write log: what was written in a range since
//! tracking began. Private memory is asked of the kernel's write watch,
//! which forgets what it tells, so the answer goes into the log before any
//! other thread may ask about the same pages (query holds). View memory is
//! asked of the guards. Nearby ranges are asked in one kernel call (batch
//! queries), and a submission's refreshes all at once (the submission
//! query), begun early on a thread of its own, or answered from questions
//! asked as the submission came (`ahead`).

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::Number;

use crate::log::LOG;
use crate::quiet::{self, READ_ONLY, address_of};
use crate::{guards, hooks, settings, views};

mod ahead;

pub use ahead::{Ahead, Wanted, ahead, cover, stamp, take_ahead_tally};

/// Pages a batch group may reach past its end and still take a range in,
/// unless `RAVANA_ASK_GAP_BLOCKS` names another count.
const GROUP_GAP: u64 = 128;

/// `RAVANA_ASK_GAP_BLOCKS`: the pages, of 64 KiB, a batch group may reach
/// past its end and still take a range in, 1 or more; 128 without it.
static ASK_GAP: Number = Number::new("RAVANA_ASK_GAP_BLOCKS");

/// The pages a batch group may reach past its end and still take a range
/// in, read once: what `RAVANA_ASK_GAP_BLOCKS` names, else [`GROUP_GAP`].
fn group_gap() -> u64 {
    static GAP: OnceLock<u64> = OnceLock::new();
    *GAP.get_or_init(|| {
        ASK_GAP
            .get()
            .and_then(|gap| u64::try_from(gap).ok())
            .filter(|&gap| gap >= 1)
            .unwrap_or(GROUP_GAP)
    })
}

/// A kernel call outside submission queries kept among the slowest:
/// nanoseconds, start, bytes and who made it.
type Slow = (u64, usize, usize, String);

/// The slowest kernel calls outside submission queries since they were
/// last taken, at most [`SLOWEST`].
static SLOWEST_OTHER: Mutex<Vec<Slow>> = Mutex::new(Vec::new());

/// How many of the slowest calls outside submission queries are kept.
const SLOWEST: usize = 3;

/// The slowest kernel calls outside submission queries since this was last
/// asked, slowest first: start, bytes, nanoseconds and who made it, as
/// [`ByCaller::who`] names it; none kept from then on.
pub fn take_slowest_other() -> Vec<(usize, usize, u64, String)> {
    std::mem::take(&mut *SLOWEST_OTHER.lock().unwrap_or_else(PoisonError::into_inner))
        .into_iter()
        .map(|(nanos, start, size, who)| (start, size, nanos, who))
        .collect()
}

/// Keeps a kernel call outside submission queries of `size` bytes at
/// `start` that took `nanos` among the slowest, made by `who`.
fn keep_slowest(nanos: u64, (start, size): (usize, usize), who: impl FnOnce() -> String) {
    let mut kept = SLOWEST_OTHER.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.len() == SLOWEST && kept.last().is_some_and(|&(least, ..)| least >= nanos) {
        return;
    }
    ranked(&mut kept, (nanos, start, size, who()));
}

/// Puts `call`, its nanoseconds first, among `kept`, the slowest calls
/// slowest first, keeping at most [`SLOWEST`].
fn ranked(kept: &mut Vec<Slow>, call: Slow) {
    if kept.len() == SLOWEST && kept.last().is_some_and(|&(least, ..)| least >= call.0) {
        return;
    }
    kept.push(call);
    kept.sort_unstable_by_key(|&(nanos, ..)| std::cmp::Reverse(nanos));
    kept.truncate(SLOWEST);
}

/// The kernel calls outside submission queries of one caller on one kind
/// of thread since they were last taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ByCaller {
    /// Who they were for, as [`asking_for`] named it; empty for none.
    pub caller: &'static str,
    /// The kind of thread that made them: its name without the number
    /// behind its last dash, `title` for a thread with no name.
    pub thread: String,
    /// The calls.
    pub calls: u64,
    /// Their nanoseconds.
    pub nanos: u64,
    /// The longest call's nanoseconds.
    pub longest: u64,
}

impl ByCaller {
    /// Who made them: the caller and the kind of thread, `caller@thread`,
    /// the thread alone for no caller named.
    pub fn who(&self) -> String {
        who_of(self.caller, &self.thread)
    }
}

/// `caller@thread`, or `thread` alone for no `caller`.
fn who_of(caller: &str, thread: &str) -> String {
    if caller.is_empty() {
        thread.to_owned()
    } else {
        format!("{caller}@{thread}")
    }
}

/// The kernel calls outside submission queries since they were last
/// taken, by caller and kind of thread.
static BY_CALLER: Mutex<Vec<ByCaller>> = Mutex::new(Vec::new());

/// Names `caller` as who this thread's kernel calls outside submission
/// queries are for until the guard goes, for the tally by caller; the
/// caller named before is named again then.
pub fn asking_for(caller: &'static str) -> AskingFor {
    AskingFor(CALLER.replace(caller))
}

/// The caller named before [`asking_for`], named again as it goes.
#[derive(Debug)]
pub struct AskingFor(&'static str);

impl Drop for AskingFor {
    /// Names the caller named before again.
    fn drop(&mut self) {
        CALLER.set(self.0);
    }
}

/// The kind of a thread named `name`: the name without a number behind
/// its last dash, `title` for a thread with no name, as the title's own
/// threads have none Ravana can read.
fn kind_of(name: Option<&str>) -> &str {
    let Some(name) = name else {
        return "title";
    };
    match name.rsplit_once('-') {
        Some((kind, number))
            if !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()) =>
        {
            kind
        }
        _ => name,
    }
}

/// Counts a kernel call outside submission queries of `size` bytes at
/// `start` that took `nanos` for this thread's caller and kind, and keeps
/// it among the slowest.
fn tally_caller(nanos: u64, (start, size): (usize, usize)) {
    let caller = CALLER.get();
    let current = std::thread::current();
    let thread = kind_of(current.name());
    keep_slowest(nanos, (start, size), || who_of(caller, thread));
    let mut by = BY_CALLER.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(entry) = by
        .iter_mut()
        .find(|entry| entry.caller == caller && entry.thread == thread)
    {
        entry.calls += 1;
        entry.nanos = entry.nanos.saturating_add(nanos);
        entry.longest = entry.longest.max(nanos);
        return;
    }
    by.push(ByCaller {
        caller,
        thread: thread.to_owned(),
        calls: 1,
        nanos,
        longest: nanos,
    });
}

/// The kernel calls outside submission queries since this was last asked,
/// by caller and kind of thread, most nanoseconds first; none kept from
/// then on.
pub fn take_by_caller() -> Vec<ByCaller> {
    let mut taken = std::mem::take(&mut *BY_CALLER.lock().unwrap_or_else(PoisonError::into_inner));
    taken.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.nanos));
    taken
}

/// Pages a batch group may span at most.
const GROUP_SPAN: u64 = 16_384;

/// Bytes of a part of a page.
const PART: usize = 0x1000;

/// Page ranges some thread is asking about.
static HELD: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());

/// Signalled when held ranges are let go.
static LET_GO: Condvar = Condvar::new();

thread_local! {
    /// The kernel's answer, grown to the largest question.
    static ANSWER: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };

    /// Whether this thread is in a submission query, for the tally.
    static IN_SUBMISSION: Cell<bool> = const { Cell::new(false) };

    /// Who this thread's kernel calls outside submission queries are for,
    /// as [`asking_for`] names it; empty while none is named.
    static CALLER: Cell<&'static str> = const { Cell::new("") };
}

/// What the questions to the write log did since the tally was last
/// taken, each kind at its place in [`Tally`]'s order.
static TALLY: [AtomicU64; TALLIES] = [const { AtomicU64::new(0) }; TALLIES];

/// The longest kernel call since the tally was last taken, in nanoseconds.
static LONGEST: AtomicU64 = AtomicU64::new(0);

/// Kernel calls in submission queries, their nanoseconds and the longest
/// one's, since [`kernel_calls_for_record`] last took them.
static RECORD_CALLS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The kinds the tally counts.
const TALLIES: usize = 21;

/// A kernel call this long or longer counts as slow.
const SLOW: Duration = Duration::from_millis(1);

/// What the tally counts, at these places of [`take_tally`]'s answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tally {
    /// Submission queries.
    Submissions,
    /// The ranges they were given.
    Ranges,
    /// Those of them that were not quiet.
    Loud,
    /// Kernel calls in submission queries.
    Calls,
    /// Those the kernel refused.
    Refused,
    /// The KiB they walked.
    WalkedKib,
    /// The 4 KiB pages they found written.
    Found,
    /// Their nanoseconds.
    KernelNs,
    /// Those of a millisecond or more.
    Slow,
    /// Their nanoseconds.
    SlowNs,
    /// Waits in submission queries for ranges another thread held.
    HeldWaits,
    /// Their nanoseconds.
    HeldNs,
    /// Nanoseconds of submission queries noting what they found in the log.
    LogNs,
    /// Nanoseconds of the submission queries in all.
    SubmissionNs,
    /// Kernel calls outside submission queries.
    OtherCalls,
    /// Their nanoseconds.
    OtherNs,
    /// Range queries answered from the coverage of a query that stands.
    Covered,
    /// Range queries answered as quiet.
    Quiet,
    /// Range queries asked of the kernel.
    Kernel,
    /// Range queries of view memory guarded on the spot.
    Guarded,
    /// Nanoseconds of those guards.
    GuardedNs,
}

/// Adds `amount` to the tally's `kind`.
fn tally(kind: Tally, amount: u64) {
    if amount != 0 {
        TALLY[kind as usize].fetch_add(amount, Ordering::Relaxed);
    }
}

/// The nanoseconds since `since`.
fn nanos_since(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

/// The kernel calls in submission queries since the last time asked,
/// their nanoseconds and the longest one's, for a frame's record; all
/// start again from nothing.
pub fn kernel_calls_for_record() -> [u64; 3] {
    RECORD_CALLS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// The tally since it was last taken, in [`Tally`]'s order, and the
/// longest kernel call's nanoseconds; both start again from nothing.
pub fn take_tally() -> ([u64; TALLIES], u64) {
    (
        TALLY
            .each_ref()
            .map(|count| count.swap(0, Ordering::Relaxed)),
        LONGEST.swap(0, Ordering::Relaxed),
    )
}

/// Runs `work` as a submission query, its kernel calls, waits and time
/// counted as the query's; a query inside another is counted once.
fn as_submission<T>(work: impl FnOnce() -> T) -> T {
    if IN_SUBMISSION.get() {
        return work();
    }
    IN_SUBMISSION.set(true);
    let started = Instant::now();
    let result = work();
    tally(Tally::Submissions, 1);
    tally(Tally::SubmissionNs, nanos_since(started));
    IN_SUBMISSION.set(false);
    result
}

/// Ranges of pages held against other questions until dropped.
#[derive(Debug)]
pub(crate) struct Hold {
    /// The ranges held.
    ranges: Vec<(u64, u64)>,
}

impl Drop for Hold {
    /// Lets the ranges go and wakes threads waiting for them.
    fn drop(&mut self) {
        let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
        for range in &self.ranges {
            if let Some(at) = held.iter().position(|other| other == range) {
                held.swap_remove(at);
            }
        }
        drop(held);
        LET_GO.notify_all();
    }
}

/// Sorts `ranges`, drops empty ones and joins those that overlap or touch.
pub(crate) fn merged(mut ranges: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    ranges.retain(|&(first, last)| first < last);
    ranges.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::with_capacity(ranges.len());
    for (first, last) in ranges {
        match out.last_mut() {
            Some(previous) if first <= previous.1 => previous.1 = previous.1.max(last),
            _ => out.push((first, last)),
        }
    }
    out
}

/// Whether two ranges overlap; touching is not overlapping.
fn overlap(a: (u64, u64), b: (u64, u64)) -> bool {
    a.0 < b.1 && b.0 < a.1
}

/// Holds the page ranges `ranges` together: waits while any range another
/// thread holds overlaps one of them. Everything is held with
/// `RAVANA_ASK_HOLD_ALL=1`.
pub(crate) fn hold(ranges: Vec<(u64, u64)>) -> Hold {
    let ranges = if settings::get().ask_hold_all.load(Ordering::Relaxed) {
        vec![(0, u64::MAX)]
    } else {
        merged(ranges)
    };
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    let mut waited: Option<Instant> = None;
    while held
        .iter()
        .any(|&other| ranges.iter().any(|&mine| overlap(mine, other)))
    {
        waited.get_or_insert_with(Instant::now);
        held = LET_GO.wait(held).unwrap_or_else(PoisonError::into_inner);
    }
    held.extend_from_slice(&ranges);
    if let Some(since) = waited.filter(|_| IN_SUBMISSION.get()) {
        tally(Tally::HeldWaits, 1);
        tally(Tally::HeldNs, nanos_since(since));
    }
    Hold { ranges }
}

/// The pages `[first, last)` of the byte range `[start, end)`.
pub(crate) fn pages_of(start: usize, end: usize) -> (u64, u64) {
    guards::blocks_of(start, end)
}

/// Asks the kernel which 4 KiB pages of pages `[first, last)` were written
/// since it was last asked, and appends them folded into (page, mask of
/// parts); false when the range is not write-watched memory of one
/// reservation. The caller holds the range.
pub(crate) fn kernel_pages(first: u64, last: u64, out: &mut Vec<(u64, u16)>) -> bool {
    if first >= last {
        return true;
    }
    let start = address_of(first);
    let size = address_of(last) - start;
    ANSWER.with_borrow_mut(|answer| {
        let parts = size / PART;
        if answer.len() < parts {
            answer.resize(parts, 0);
        }
        let asked = Instant::now();
        let changes = crate::mapping::changes();
        let written = ravana_sys::vm::written_pages(start, size, &mut answer[..parts]);
        let remapped = crate::mapping::changes() != changes;
        note_call(asked.elapsed(), (start, size), written, remapped);
        let Some(count) = written else {
            return false;
        };
        for &address in &answer[..count] {
            let page = quiet::block_of(address);
            let part = 1_u16 << ((address >> 12) & 15);
            match out.last_mut() {
                Some((last_page, mask)) if *last_page == page => *mask |= part,
                _ => out.push((page, part)),
            }
        }
        true
    })
}

/// Kernel calls this long or longer are said.
const STALLED: Duration = Duration::from_millis(100);

/// Kernel calls said as stalled so far.
static STALLS: AtomicU64 = AtomicU64::new(0);

/// Counts a kernel call of `size` bytes that took `took` and answered
/// `written` pages: a submission query's apart from the questions asked
/// ahead and from the rest. One of 100 ms or more is said, the first 8
/// times and then at powers of two, with its address, size and pages, and
/// whether a change of mapping came while it ran, `remapped`.
fn note_call(
    took: Duration,
    (start, size): (usize, usize),
    written: Option<usize>,
    remapped: bool,
) {
    let nanos = u64::try_from(took.as_nanos()).unwrap_or(u64::MAX);
    if took >= STALLED {
        let stalls = STALLS.fetch_add(1, Ordering::Relaxed) + 1;
        if stalls <= 8 || stalls.is_power_of_two() {
            tracing::warn!(target: "watch", stalls, ms = took.as_millis(), start = format_args!("{start:#x}"), mib = size >> 20, found = written, remapped, submission = IN_SUBMISSION.get(), ahead = ahead::asking_here(), "a question to the kernel's write watch stood a long time");
        }
    }
    if ahead::counted(nanos) {
        return;
    }
    if !IN_SUBMISSION.get() {
        tally(Tally::OtherCalls, 1);
        tally(Tally::OtherNs, nanos);
        tally_caller(nanos, (start, size));
        return;
    }
    tally(Tally::Calls, 1);
    tally(Tally::KernelNs, nanos);
    RECORD_CALLS[0].fetch_add(1, Ordering::Relaxed);
    RECORD_CALLS[1].fetch_add(nanos, Ordering::Relaxed);
    RECORD_CALLS[2].fetch_max(nanos, Ordering::Relaxed);
    tally(
        Tally::WalkedKib,
        u64::try_from(size >> 10).unwrap_or(u64::MAX),
    );
    match written {
        Some(count) => tally(Tally::Found, u64::try_from(count).unwrap_or(u64::MAX)),
        None => tally(Tally::Refused, 1),
    }
    if took >= SLOW {
        tally(Tally::Slow, 1);
        tally(Tally::SlowNs, nanos);
    }
    LONGEST.fetch_max(nanos, Ordering::Relaxed);
}

/// What was written in `[start, end)` since tracking began: fills `out`
/// with (page, stamp) for each page found written, in page order, and
/// returns the stamp of the answer, which is at least every stamp listed.
/// With `guards`, view memory is asked of the guards; without, `None`
/// when the kernel cannot say. `None` too for memory that is neither.
pub fn query(start: usize, end: usize, guards: bool, out: &mut Vec<(u64, u64)>) -> Option<u64> {
    out.clear();
    if guards {
        hooks::make_lazy_real(start, end.saturating_sub(start));
    }
    let (first, last) = pages_of(start, end);
    {
        let log = LOG.read();
        if log.covered(first, last) {
            log.entries(first, last, out);
            tally(Tally::Covered, 1);
            return Some(log.coverage_stamp());
        }
    }
    let light = settings::get().light();
    if guards && light && quiet::quiet(first, last) {
        let log = LOG.read();
        let stamp = LOG.next_stamp();
        log.entries(first, last, out);
        tally(Tally::Quiet, 1);
        return Some(stamp);
    }
    let _hold = hold(vec![(first, last)]);
    {
        let log = LOG.read();
        if log.covered(first, last) {
            log.entries(first, last, out);
            return Some(log.coverage_stamp());
        }
    }
    let mut found = Vec::new();
    let skip = guards && light && READ_ONLY.any_set(first, last);
    let asked = !skip && kernel_pages(first, last, &mut found);
    let from_guards = !asked;
    if from_guards {
        if !guards {
            return None;
        }
        let guarding = Instant::now();
        let guarded = guards::guard_range(start, end);
        tally(Tally::Guarded, 1);
        tally(Tally::GuardedNs, nanos_since(guarding));
        found = guarded?
            .into_iter()
            .map(|block| (block, crate::log::WHOLE))
            .collect();
    } else {
        tally(Tally::Kernel, 1);
    }
    let stamp = note_found(&found, first, last, out);
    if from_guards && light && !found.is_empty() {
        let blocks: Vec<u64> = found.iter().map(|&(block, _)| block).collect();
        guards::publish(&blocks);
    }
    Some(stamp)
}

/// What was written in `[start, end)` since tracking began, as [`query`]
/// answers it without guards, the kernel asked even where a submission
/// query covers the range: for a reader that must see every write made so
/// far, such as an upload taken at the close of one of the game's write
/// locks, which the coverage of a query standing since before the lock
/// would miss. Pages found while a query stands move its coverage up to
/// their stamp, as Ravana's own writes do, so its answers stay at least
/// every stamp they list. `None` for memory the kernel does not watch.
pub fn query_now(start: usize, end: usize, out: &mut Vec<(u64, u64)>) -> Option<u64> {
    out.clear();
    let (first, last) = pages_of(start, end);
    let _hold = hold(vec![(first, last)]);
    let mut found = Vec::new();
    if !kernel_pages(first, last, &mut found) {
        return None;
    }
    tally(Tally::Kernel, 1);
    let stamp = note_found(&found, first, last, out);
    if !found.is_empty() && LOG.standing() {
        let mut log = LOG.write();
        if log.standing() && log.coverage_stamp() < stamp {
            let spans = log.coverage().to_vec();
            log.cover(spans, stamp);
        }
    }
    Some(stamp)
}

/// Notes the pages found under a new stamp (no write lock when there are
/// none) and reads the entries of `[first, last)` into `out`; the stamp.
fn note_found(found: &[(u64, u16)], first: u64, last: u64, out: &mut Vec<(u64, u64)>) -> u64 {
    if found.is_empty() {
        let log = LOG.read();
        let stamp = LOG.next_stamp();
        log.entries(first, last, out);
        return stamp;
    }
    let mut log = LOG.write();
    let stamp = LOG.next_stamp();
    for &(page, parts) in found {
        log.note(page, parts, stamp);
    }
    log.entries(first, last, out);
    stamp
}

/// The page ranges of the non-empty ranges of `ranges` that are not quiet.
fn loud(ranges: &[(usize, usize)]) -> Vec<(u64, u64)> {
    ranges
        .iter()
        .filter(|&&(start, end)| start < end)
        .map(|&(start, end)| pages_of(start, end))
        .filter(|&(first, last)| !quiet::quiet(first, last))
        .collect()
}

/// Runs `work` with the log written, its time counted as a submission
/// query's noting when it is one.
fn noting<T>(work: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let result = work();
    if IN_SUBMISSION.get() {
        tally(Tally::LogNs, nanos_since(started));
    }
    result
}

/// Groups sorted page ranges: a range joins the group while it starts no
/// more than [`group_gap`] pages past the group's end and the group would
/// span at most [`GROUP_SPAN`] pages.
fn groups(sorted: &[(u64, u64)]) -> Vec<Vec<(u64, u64)>> {
    let mut out: Vec<Vec<(u64, u64)>> = Vec::new();
    let mut end = 0;
    for &range in sorted {
        match out.last_mut() {
            Some(group)
                if range.0 <= end + group_gap() && range.1.max(end) - group[0].0 <= GROUP_SPAN =>
            {
                group.push(range);
                end = end.max(range.1);
            }
            _ => {
                out.push(vec![range]);
                end = range.1;
            }
        }
    }
    out
}

/// Asks the kernel about a group of two or more ranges in one call over
/// its span; a refusal splits the group in halves, and a single range is
/// left to its own query. Appends the spans answered and the pages found.
fn ask_group(ranges: &[(u64, u64)], answered: &mut Vec<(u64, u64)>, found: &mut Vec<(u64, u16)>) {
    if ranges.len() < 2 {
        return;
    }
    let first = ranges[0].0;
    let last = ranges.iter().map(|&(_, end)| end).max().unwrap_or(first);
    let mut pages = Vec::new();
    if kernel_pages(first, last, &mut pages) {
        answered.push((first, last));
        found.extend(pages);
        return;
    }
    let (left, right) = ranges.split_at(ranges.len() / 2);
    ask_group(left, answered, found);
    ask_group(right, answered, found);
}

/// One kernel query for many ranges before their refreshes: the answered
/// spans become the batch coverage, under one new stamp, so the ranges'
/// own queries are answered from the log; with none answered, any coverage
/// before goes, as it covers none of these.
pub fn batch(ranges: &[(usize, usize)]) {
    if LOG.standing() {
        return;
    }
    let mut spans = loud(ranges);
    if spans.len() < 2 {
        return;
    }
    spans.sort_unstable();
    if LOG.read().standing() {
        return;
    }
    let groups = groups(&spans);
    let held: Vec<(u64, u64)> = groups
        .iter()
        .map(|group| {
            let last = group
                .iter()
                .map(|&(_, end)| end)
                .max()
                .unwrap_or(group[0].0);
            (group[0].0, last)
        })
        .collect();
    let _hold = hold(held);
    let mut answered = Vec::new();
    let mut found = Vec::new();
    for group in &groups {
        ask_group(group, &mut answered, &mut found);
    }
    if answered.is_empty() {
        let mut log = LOG.write();
        if !log.standing() {
            log.uncover();
        }
        return;
    }
    noting(|| {
        let mut log = LOG.write();
        let stamp = LOG.next_stamp();
        for &(page, parts) in &found {
            log.note(page, parts, stamp);
        }
        log.cover(merged(answered), stamp);
    });
}

/// Whether the log answers questions over `[start, end)` from a coverage
/// now, a standing submission query's or a batch's, without the kernel.
pub fn covered(start: usize, end: usize) -> bool {
    let (first, last) = pages_of(start, end);
    LOG.read().covered(first, last)
}

/// Ends a batch: the coverage goes, unless a submission query stands.
pub fn end_batch() {
    if LOG.standing() {
        return;
    }
    let mut log = LOG.write();
    if !log.standing() {
        log.uncover();
    }
}

/// The submission query: one batch over every range a submission's lists
/// refresh, then the rest asked range by range; the answered spans stand
/// as the coverage for the whole submission, under one new stamp.
pub fn submission(ranges: &[(usize, usize)]) {
    as_submission(|| {
        tally(
            Tally::Ranges,
            u64::try_from(ranges.len()).unwrap_or(u64::MAX),
        );
        end_standing();
        batch(ranges);
        rest_of_submission(ranges);
    });
}

/// Asks the kernel about the ranges the coverage does not hold yet, and
/// lets the query stand with them added.
fn rest_of_submission(ranges: &[(usize, usize)]) {
    let rest: Vec<(u64, u64)> = {
        let loud = loud(ranges);
        tally(Tally::Loud, u64::try_from(loud.len()).unwrap_or(u64::MAX));
        let log = LOG.read();
        loud.into_iter()
            .filter(|&(first, last)| !log.covered(first, last))
            .collect()
    };
    let _hold = hold(rest.clone());
    let mut just: Vec<(u64, u64)> = Vec::new();
    let mut found = Vec::new();
    let mut added = 0;
    for (first, last) in rest {
        let inside = just
            .iter()
            .any(|&(start, end)| start <= first && last <= end);
        if inside || LOG.read().covered(first, last) {
            continue;
        }
        let mut pages = Vec::new();
        if kernel_pages(first, last, &mut pages) {
            found.extend(pages);
            just.push((first, last));
            added += 1;
            if added % 16 == 0 {
                just = merged(just);
            }
        }
    }
    noting(|| {
        let mut log = LOG.write();
        let stamp = LOG.next_stamp();
        for &(page, parts) in &found {
            log.note(page, parts, stamp);
        }
        let mut spans = log.coverage().to_vec();
        spans.extend(just);
        let spans = merged(spans);
        let standing = !spans.is_empty();
        log.cover(spans, stamp);
        log.set_standing(standing);
    });
}

/// Ends the standing submission query, its coverage with it.
pub fn end_standing() {
    if !LOG.standing() {
        return;
    }
    let mut log = LOG.write();
    if log.standing() {
        log.set_standing(false);
        log.uncover();
    }
}

/// Notes our own writes into the game's memory while a submission query
/// stands, so its coverage stays true, and at any time once a question was
/// asked ahead, so an answer given before them leaves them seen: every page
/// of the range noted whole under a new stamp, and the other views of those
/// pages; a standing query's coverage takes the stamp.
pub fn our_writes(at: usize, len: usize) {
    our_writes_all(&[(at, len)]);
}

/// Notes our own writes over every range `(at, len)` of `ranges` as
/// [`our_writes`] notes one, under one hold of the log's lock and one
/// stamp, for writes landed together.
pub fn our_writes_all(ranges: &[(usize, usize)]) {
    let always = ahead::used();
    if ranges.iter().all(|&(_, len)| len == 0) || !(always || LOG.standing()) {
        return;
    }
    let pages: Vec<u64> = ranges
        .iter()
        .filter(|&&(_, len)| len != 0)
        .flat_map(|&(at, len)| {
            let (first, last) = pages_of(at, at.saturating_add(len));
            first..last
        })
        .collect();
    let others: Vec<u64> = pages
        .iter()
        .flat_map(|&page| views::other_views(page))
        .collect();
    let mut log = LOG.write();
    let standing = log.standing();
    if !(always || standing) {
        return;
    }
    let stamp = LOG.next_stamp();
    for &page in pages.iter().chain(&others) {
        log.note(page, crate::log::WHOLE, stamp);
    }
    if standing {
        log.lift(stamp);
    }
}

/// The early start of a submission query, waited for where the query was
/// made before.
#[derive(Debug)]
pub struct Early {
    /// Signalled when the query is done; `None` when it ran at once.
    done: Option<Receiver<()>>,
}

impl Early {
    /// Waits until the early query is done.
    pub fn wait(self) {
        if let Some(done) = self.done {
            let _ = done.recv();
        }
    }
}

/// The thread kept for early queries, made at the first.
static ASKER: OnceLock<Option<Mutex<Sender<Job>>>> = OnceLock::new();

/// One early query for the asking thread.
#[derive(Debug)]
struct Job {
    /// The ranges to ask about.
    ranges: Vec<(usize, usize)>,
    /// Told when the query is done.
    done: Sender<()>,
}

/// Begins the submission query on the thread kept for it, as soon as the
/// submission holds its lock; with `RAVANA_ASK_FIRST=0`, or when that
/// thread cannot be had, the query runs here and now.
pub fn begin_submission(ranges: Vec<(usize, usize)>) -> Early {
    let first = settings::get().ask_first.load(Ordering::Relaxed);
    if first && let Some(sender) = ASKER.get_or_init(start_asker) {
        let (done, wait) = channel();
        let job = Job { ranges, done };
        let sent = sender
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .send(job);
        match sent {
            Ok(()) => return Early { done: Some(wait) },
            Err(returned) => submission(&returned.0.ranges),
        }
        return Early { done: None };
    }
    submission(&ranges);
    Early { done: None }
}

/// Starts the asking thread: on the fast cores, at the helpers' priority.
fn start_asker() -> Option<Mutex<Sender<Job>>> {
    let (sender, jobs) = channel::<Job>();
    let started = std::thread::Builder::new()
        .name(String::from("ravana-ask"))
        .spawn(move || {
            crate::place::place(crate::place::Role::Chain);
            while let Ok(job) = jobs.recv() {
                let ranges = job.ranges;
                let _ = std::panic::catch_unwind(move || submission(&ranges));
                let _ = job.done.send(());
            }
        });
    started.ok().map(|_| Mutex::new(sender))
}

/// After an early start, asks about the ranges the query did not cover:
/// nothing when every range is empty, quiet or inside the standing
/// coverage; the rest added to the standing query; the whole submission
/// query when none stands. Whether anything was asked.
pub fn more(ranges: &[(usize, usize)]) -> bool {
    if !settings::get().ask_once.load(Ordering::Relaxed) {
        return false;
    }
    as_submission(|| more_of(ranges))
}

/// [`more`] once the submission query is counted.
fn more_of(ranges: &[(usize, usize)]) -> bool {
    if LOG.standing() {
        let left = {
            let log = LOG.read();
            loud(ranges)
                .into_iter()
                .any(|(first, last)| !log.covered(first, last))
        };
        if !left {
            return false;
        }
        rest_of_submission(ranges);
        return true;
    }
    submission(ranges);
    true
}

#[cfg(test)]
mod tests;
