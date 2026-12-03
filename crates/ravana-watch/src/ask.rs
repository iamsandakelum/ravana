//! Questions put to the write log: what was written in a range since
//! tracking began. Private memory is asked of the kernel's write watch,
//! which forgets what it tells, so the answer goes into the log before any
//! other thread may ask about the same pages (query holds). View memory is
//! asked of the guards. Nearby ranges are asked in one kernel call (batch
//! queries), and a submission's refreshes all at once (the submission
//! query), begun early on a thread of its own.

use std::cell::RefCell;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};

use crate::log::LOG;
use crate::quiet::{self, READ_ONLY, address_of};
use crate::{guards, hooks, settings, views};

/// Pages a batch group may reach past its end and still take a range in.
const GROUP_GAP: u64 = 128;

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
    let ranges = if settings::get()
        .ask_hold_all
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        vec![(0, u64::MAX)]
    } else {
        merged(ranges)
    };
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    while held
        .iter()
        .any(|&other| ranges.iter().any(|&mine| overlap(mine, other)))
    {
        held = LET_GO.wait(held).unwrap_or_else(PoisonError::into_inner);
    }
    held.extend_from_slice(&ranges);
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
        let Some(count) = ravana_sys::vm::written_pages(start, size, &mut answer[..parts]) else {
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
            return Some(log.coverage_stamp());
        }
    }
    let light = settings::get().light();
    if guards && light && quiet::quiet(first, last) {
        let log = LOG.read();
        let stamp = LOG.next_stamp();
        log.entries(first, last, out);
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
        found = guards::guard_range(start, end)?
            .into_iter()
            .map(|block| (block, crate::log::WHOLE))
            .collect();
    }
    let stamp = note_found(&found, first, last, out);
    if from_guards && light {
        guards::publish(first, last);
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

/// Groups sorted page ranges: a range joins the group while it starts no
/// more than [`GROUP_GAP`] pages past the group's end and the group would
/// span at most [`GROUP_SPAN`] pages.
fn groups(sorted: &[(u64, u64)]) -> Vec<Vec<(u64, u64)>> {
    let mut out: Vec<Vec<(u64, u64)>> = Vec::new();
    let mut end = 0;
    for &range in sorted {
        match out.last_mut() {
            Some(group)
                if range.0 <= end + GROUP_GAP && range.1.max(end) - group[0].0 <= GROUP_SPAN =>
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
/// own queries are answered from the log.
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
        return;
    }
    let mut log = LOG.write();
    let stamp = LOG.next_stamp();
    for &(page, parts) in &found {
        log.note(page, parts, stamp);
    }
    log.cover(merged(answered), stamp);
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
    end_standing();
    batch(ranges);
    rest_of_submission(ranges);
}

/// Asks the kernel about the ranges the coverage does not hold yet, and
/// lets the query stand with them added.
fn rest_of_submission(ranges: &[(usize, usize)]) {
    let rest: Vec<(u64, u64)> = {
        let log = LOG.read();
        loud(ranges)
            .into_iter()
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
/// stands, so its coverage stays true: a new coverage stamp, every page
/// of the range noted whole with it, and the other views of those pages.
pub fn our_writes(at: usize, len: usize) {
    if len == 0 || !LOG.standing() {
        return;
    }
    let (first, last) = pages_of(at, at.saturating_add(len));
    let others: Vec<u64> = (first..last).flat_map(views::other_views).collect();
    let mut log = LOG.write();
    if !log.standing() {
        return;
    }
    let stamp = LOG.next_stamp();
    for page in (first..last).chain(others) {
        log.note(page, crate::log::WHOLE, stamp);
    }
    let spans = log.coverage().to_vec();
    log.cover(spans, stamp);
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
    let first = settings::get()
        .ask_first
        .load(std::sync::atomic::Ordering::Relaxed);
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
            crate::place::helper();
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
    if !settings::get()
        .ask_once
        .load(std::sync::atomic::Ordering::Relaxed)
    {
        return false;
    }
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
