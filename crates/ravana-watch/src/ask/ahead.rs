//! Questions asked ahead of a submission's preparation. As the game's
//! submission comes, the ranges its lists refresh are asked on a thread of
//! their own, `ravana-ask-ahead`, and the answer joins the recent answers:
//! the spans the kernel answered for, and a stamp taken before its first
//! call. The submission, once prepared, takes a range of one of its lists
//! as answered when its pages lie in answers begun after the last moment
//! the game could still write what that list reads: its submit, or the
//! last wait its queue stood at before it went, each told as a stamp of
//! the log's own counter ([`stamp`]). Its own question, when the thread
//! has not begun it by then, is taken back. A span of the submission's
//! that no unanswered range meets stands as covered; every other span is
//! asked there and then, whatever answers hold it, and joins the coverage.
//! From the first question asked ahead, Ravana's own writes into the game's
//! memory are noted in the log at any time, so an answer given before them
//! leaves them seen.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use super::{
    Tally, as_submission, ask_group, end_standing, groups, hold, kernel_pages, loud, merged,
    nanos_since, noting, tally,
};
use crate::log::LOG;

/// Recent answers kept, at most.
const KEPT: usize = 256;

/// The longest a preparation waits for answers its lists' submissions are
/// still being asked.
const LONGEST_WAIT: Duration = Duration::from_secs(2);

/// An answer given ahead.
#[derive(Debug)]
struct Answer {
    /// The stamp taken before its first kernel call.
    start: u64,
    /// The page spans the kernel answered for, sorted and merged.
    spans: Vec<(u64, u64)>,
}

/// The recent answers, oldest first.
static ANSWERS: Mutex<VecDeque<Answer>> = Mutex::new(VecDeque::new());

/// The submissions, by the stamp of their submit, whose question is being
/// asked, `true`, or waits to be.
static ASKING: Mutex<Vec<(u64, bool)>> = Mutex::new(Vec::new());

/// Signalled when a question asked ahead has its answer.
static ANSWERED: Condvar = Condvar::new();

/// Whether a question was ever asked ahead.
static USED: AtomicBool = AtomicBool::new(false);

thread_local! {
    /// Whether this thread asks ahead, for the tally.
    static ASKING_HERE: Cell<bool> = const { Cell::new(false) };
}

/// One question for the thread asking ahead.
#[derive(Debug)]
struct Job {
    /// The stamp of its submission's submit.
    put: u64,
    /// The ranges to ask about.
    ranges: Vec<(usize, usize)>,
}

/// The thread asking ahead, made at the first question; `None` when it
/// could not be had.
static ASKER: OnceLock<Option<Mutex<Sender<Job>>>> = OnceLock::new();

/// The kinds the tally counts.
const KINDS: usize = 10;

/// What the questions asked ahead, and the preparations answered from
/// them, did since the tally was last taken, each kind at its place in
/// [`Ahead`]'s order.
static COUNTS: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// The longest kernel call asked ahead since the tally was last taken, in
/// nanoseconds.
static LONGEST: AtomicU64 = AtomicU64::new(0);

/// What the tally of questions asked ahead counts, at these places of
/// [`take_ahead_tally`]'s answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ahead {
    /// Questions asked ahead.
    Questions,
    /// The ranges they were given.
    Ranges,
    /// Their kernel calls.
    Calls,
    /// Those calls' nanoseconds.
    KernelNs,
    /// Preparations answered from them.
    Covers,
    /// The spans of those preparations that stood as covered.
    Covered,
    /// The spans asked of the kernel at those preparations.
    Asked,
    /// Preparations that waited for an answer still being asked.
    Waits,
    /// Their waits' nanoseconds.
    WaitedNs,
    /// Questions their preparations took back before they were begun.
    TakenBack,
}

/// What one list of a submission being prepared wants answered.
#[derive(Debug, Clone, Default)]
pub struct Wanted {
    /// The stamp of its submission's submit; 0 for none, a list never
    /// answered ahead.
    pub put: u64,
    /// The stamp an answer must have begun after to stand for it.
    pub after: u64,
    /// The ranges its refreshes ask about.
    pub ranges: Vec<(usize, usize)>,
}

/// `mutex` locked, a poisoned lock taken all the same.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Adds `amount` to the tally's `kind`.
fn count(kind: Ahead, amount: u64) {
    if amount != 0 {
        COUNTS[kind as usize].fetch_add(amount, Ordering::Relaxed);
    }
}

/// `length` as a count.
fn many(length: usize) -> u64 {
    u64::try_from(length).unwrap_or(u64::MAX)
}

/// The tally since it was last taken, in [`Ahead`]'s order, and the longest
/// kernel call asked ahead in nanoseconds; both start again from nothing.
pub fn take_ahead_tally() -> ([u64; KINDS], u64) {
    (
        COUNTS
            .each_ref()
            .map(|count| count.swap(0, Ordering::Relaxed)),
        LONGEST.swap(0, Ordering::Relaxed),
    )
}

/// Counts a kernel call of `nanos` made asking ahead, when this thread asks
/// ahead; whether it does.
pub(super) fn counted(nanos: u64) -> bool {
    if !ASKING_HERE.get() {
        return false;
    }
    count(Ahead::Calls, 1);
    count(Ahead::KernelNs, nanos);
    LONGEST.fetch_max(nanos, Ordering::Relaxed);
    true
}

/// Whether this thread asks ahead.
pub(super) fn asking_here() -> bool {
    ASKING_HERE.get()
}

/// Whether a question was ever asked ahead: our own writes are noted at any
/// time from then on.
pub(super) fn used() -> bool {
    USED.load(Ordering::SeqCst)
}

/// A new stamp of the log's counter, for the moments answers asked ahead
/// are compared with: a submission's submit, a wait leaving its queue.
pub fn stamp() -> u64 {
    LOG.next_stamp()
}

/// Asks `ranges`, of the submission whose submit took the stamp `put`, on
/// the thread asking ahead, made at the first question; nothing when that
/// thread cannot be had, and the submission's lists ask them as it is
/// prepared.
pub fn ahead(put: u64, ranges: Vec<(usize, usize)>) {
    if put == 0 || ranges.is_empty() {
        return;
    }
    let Some(sender) = ASKER.get_or_init(start_asker) else {
        return;
    };
    USED.store(true, Ordering::SeqCst);
    locked(&ASKING).push((put, false));
    if locked(sender).send(Job { put, ranges }).is_err() {
        answered(put);
    }
}

/// Starts the thread asking ahead, at the helpers' priority and placement:
/// it asks each question its preparation has not taken back.
fn start_asker() -> Option<Mutex<Sender<Job>>> {
    let (sender, jobs) = channel::<Job>();
    let started = std::thread::Builder::new()
        .name(String::from("ravana-ask-ahead"))
        .spawn(move || {
            crate::place::place(crate::place::Role::Chain);
            ASKING_HERE.set(true);
            while let Ok(Job { put, ranges }) = jobs.recv() {
                if !begin(put) {
                    continue;
                }
                let _ = std::panic::catch_unwind(move || answer(&ranges));
                answered(put);
            }
        });
    started.ok().map(|_| Mutex::new(sender))
}

/// Marks the question of the submission whose submit took the stamp `put`
/// as being asked; false when its preparation took it back first.
fn begin(put: u64) -> bool {
    let mut asking = locked(&ASKING);
    let Some((_, begun)) = asking.iter_mut().find(|(asked, _)| *asked == put) else {
        return false;
    };
    *begun = true;
    true
}

/// The question of the submission whose submit took the stamp `put` has
/// its answer, or none: those waiting are told.
fn answered(put: u64) {
    let mut asking = locked(&ASKING);
    if let Some(at) = asking.iter().position(|&(asked, _)| asked == put) {
        asking.swap_remove(at);
    }
    drop(asking);
    ANSWERED.notify_all();
}

/// Asks the kernel about `ranges`, quiet ones left out, as [`ask_noting`]
/// does; then keeps the answer, begun with a stamp taken before the first
/// call.
fn answer(ranges: &[(usize, usize)]) {
    let start = LOG.next_stamp();
    count(Ahead::Questions, 1);
    count(Ahead::Ranges, many(ranges.len()));
    let mut spans = loud(ranges);
    spans.sort_unstable();
    let answered = ask_noting(&spans);
    let mut answers = locked(&ANSWERS);
    answers.push_back(Answer {
        start,
        spans: merged(answered),
    });
    while answers.len() > KEPT {
        answers.pop_front();
    }
}

/// Asks the kernel about `spans`, sorted page ranges: nearby ones in one
/// call a group, each group held only while it is asked and what it found
/// is noted, a range no group call answered asked alone. The spans the
/// kernel answered for.
fn ask_noting(spans: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut answered = Vec::new();
    for group in groups(spans) {
        let first = group[0].0;
        let last = group.iter().map(|&(_, end)| end).max().unwrap_or(first);
        let _hold = hold(vec![(first, last)]);
        let mut asked = Vec::new();
        let mut found = Vec::new();
        ask_group(&group, &mut asked, &mut found);
        for &(from, to) in &group {
            if asked.iter().any(|&(start, end)| start <= from && to <= end) {
                continue;
            }
            let mut pages = Vec::new();
            if kernel_pages(from, to, &mut pages) {
                asked.push((from, to));
                found.extend(pages);
            }
        }
        note(&found);
        answered.extend(asked);
    }
    answered
}

/// Notes the pages `found` written under a new stamp, which a standing
/// query's coverage takes, so its answers stay at least every stamp noted.
fn note(found: &[(u64, u16)]) {
    if found.is_empty() {
        return;
    }
    let mut log = LOG.write();
    let stamp = LOG.next_stamp();
    for &(page, parts) in found {
        log.note(page, parts, stamp);
    }
    if log.standing() {
        log.lift(stamp);
    }
}

/// The submission query of a submission whose lists are `wanted`, over the
/// spans `spans` of all of them, answered as far as the answers asked ahead
/// go: its lists' submissions' questions not begun yet are taken back and
/// those being asked waited for, at most two seconds; each span no
/// unanswered range of a list meets is covered as it is; every other span
/// is asked of the kernel here as `ask_noting` asks, whatever answers
/// hold it; then the covered spans and those the kernel answered for stand
/// as the coverage under a new stamp, the query standing when it holds
/// anything.
pub fn cover(wanted: &[Wanted], spans: &[(usize, usize)]) {
    as_submission(|| {
        tally(Tally::Ranges, many(spans.len()));
        end_standing();
        wait_for(wanted);
        let unanswered = unanswered(wanted);
        let mut spans = loud(spans);
        tally(Tally::Loud, many(spans.len()));
        spans.sort_unstable();
        let (mut covered, rest): (Vec<_>, Vec<_>) = spans
            .into_iter()
            .partition(|&span| !meets(&unanswered, span));
        count(Ahead::Covers, 1);
        count(Ahead::Covered, many(covered.len()));
        count(Ahead::Asked, many(rest.len()));
        covered.extend(ask_noting(&rest));
        noting(|| {
            let covered = merged(covered);
            let standing = !covered.is_empty();
            let mut log = LOG.write();
            let stamp = LOG.next_stamp();
            log.cover(covered, stamp);
            log.set_standing(standing);
        });
    });
}

/// Takes back the questions of `wanted`'s lists' submissions the thread
/// asking ahead has not begun, which the preparation asks itself sooner
/// than the thread would come to them, and waits, at most
/// [`LONGEST_WAIT`], while one of them is still being asked; both counted.
fn wait_for(wanted: &[Wanted]) {
    let ours = |put: u64| put != 0 && wanted.iter().any(|list| list.put == put);
    let waiting = |asking: &[(u64, bool)]| asking.iter().any(|&(put, _)| ours(put));
    let mut asking = locked(&ASKING);
    let before = asking.len();
    asking.retain(|&(put, begun)| begun || !ours(put));
    count(Ahead::TakenBack, many(before - asking.len()));
    if !waiting(&asking) {
        return;
    }
    let began = Instant::now();
    while waiting(&asking) {
        let left = LONGEST_WAIT.saturating_sub(began.elapsed());
        if left.is_zero() {
            break;
        }
        asking = ANSWERED
            .wait_timeout(asking, left)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
    drop(asking);
    count(Ahead::Waits, 1);
    count(Ahead::WaitedNs, nanos_since(began));
}

/// The page ranges of `wanted`'s lists the recent answers do not answer
/// for, sorted and merged: a list's range is answered when its pages lie in
/// the answers begun after its `after`, and a list with no submit is
/// answered for nothing.
fn unanswered(wanted: &[Wanted]) -> Vec<(u64, u64)> {
    let lowest = wanted
        .iter()
        .filter(|list| list.put != 0)
        .map(|list| list.after)
        .min();
    let recent: Vec<(u64, Vec<(u64, u64)>)> = lowest.map_or_else(Vec::new, |lowest| {
        locked(&ANSWERS)
            .iter()
            .filter(|answer| answer.start > lowest)
            .map(|answer| (answer.start, answer.spans.clone()))
            .collect()
    });
    let mut unions: Vec<(u64, Vec<(u64, u64)>)> = Vec::new();
    let mut out = Vec::new();
    for list in wanted {
        let ranges = loud(&list.ranges);
        if list.put == 0 {
            out.extend(ranges);
            continue;
        }
        let at = unions
            .iter()
            .position(|&(after, _)| after == list.after)
            .unwrap_or_else(|| {
                unions.push((list.after, answered_after(&recent, list.after)));
                unions.len() - 1
            });
        let union = &unions[at].1;
        out.extend(ranges.into_iter().filter(|&range| !holds(union, range)));
    }
    merged(out)
}

/// The spans of the answers of `recent` begun after `after`, sorted and
/// merged.
fn answered_after(recent: &[(u64, Vec<(u64, u64)>)], after: u64) -> Vec<(u64, u64)> {
    merged(
        recent
            .iter()
            .filter(|&&(start, _)| start > after)
            .flat_map(|(_, spans)| spans.iter().copied())
            .collect(),
    )
}

/// Whether one range of `union`, sorted and merged, holds all of
/// `(first, last)`.
fn holds(union: &[(u64, u64)], (first, last): (u64, u64)) -> bool {
    let at = union.partition_point(|&(_, end)| end <= first);
    union
        .get(at)
        .is_some_and(|&(start, end)| start <= first && last <= end)
}

/// Whether a range of `ranges`, sorted and merged, overlaps
/// `(first, last)`.
fn meets(ranges: &[(u64, u64)], (first, last): (u64, u64)) -> bool {
    let at = ranges.partition_point(|&(_, end)| end <= first);
    ranges.get(at).is_some_and(|&(start, _)| start < last)
}

#[cfg(test)]
mod tests;
