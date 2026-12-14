//! A submission's refreshes not done yet, spec 01 3.8 step 8: every
//! refresh step of the submission's lists joins its copy's pending span,
//! one per copy from the lowest address asked to the highest end, across
//! the lists, and the spans are brought up to date together before a
//! title copy writes title memory and after the last list's steps. A copy
//! that every list reads is so brought up once a submission where it was
//! brought up once a list. Brought up together, spec 01 3.9's flush, the
//! spans whose copies know nothing is new are dropped under one hold of
//! the write log, and the rest spread over the helper threads.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use ravana_core::switches::Text;

use super::host::{HostList, Step};
use crate::memory;
use crate::memory::back::Handed;
use crate::memory::copy::Copy;
use crate::memory::wide;
use crate::output::costs::{self, Part};

/// Whether flushes spread over the helpers: `RAVANA_WIDE_REFRESH`, on
/// with four logical processors or more, `0` never and `1` always.
static WIDE_REFRESH: Text = Text::new("RAVANA_WIDE_REFRESH");

/// The fewest logical processors that spread flushes by default.
const SPREADING_PROCESSORS: usize = 4;

/// The most pending spans dropped under one hold of the write log ahead
/// of the rest; past it, each chunk drops its own under a hold of its own.
const ONE_HOLD: usize = 256;

/// Spans to a chunk on the helpers.
const CHUNK: usize = 32;

/// The fewest spans spread over the helpers.
const FEWEST_SPREAD: usize = 4;

/// A pending span: the copy and the title addresses.
type Span = (Arc<Copy>, u64, u64);

/// Since the last counts line: flushes, the spans they brought up, those
/// whose copies knew nothing was new, and those spread over the helpers.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The kinds of steps the fills part counts, in [`FILLS`]' order.
#[derive(Debug, Clone, Copy)]
enum FillKind {
    /// A fill the processor does.
    Processor = 0,
    /// A fill left to the steps on the card.
    OnCard = 1,
    /// Vertices expanded on the processor.
    Expansion = 2,
}

/// Since its line last spoke, for each [`FillKind`]: how many, their
/// microseconds and their bytes.
static FILLS: [[AtomicU64; 3]; 3] = [const { [const { AtomicU64::new(0) }; 3] }; 3];

/// Whether the fills' line was given to the meter.
static FILLS_SPEAKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Counts a step of `kind` that took `spent` over `bytes` bytes.
fn fills_spent(kind: FillKind, spent: Duration, bytes: u64) {
    if !FILLS_SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak_fills);
    }
    let counts = &FILLS[kind as usize];
    counts[0].fetch_add(1, Ordering::Relaxed);
    counts[1].fetch_add(
        u64::try_from(spent.as_micros()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    counts[2].fetch_add(bytes, Ordering::Relaxed);
}

/// Tells once a meter second, a frame of `frames`, the fills part's steps:
/// the fills the processor did, those left to the steps on the card, and
/// the vertices expanded, each with how many, their milliseconds and, for
/// fills, their kibibytes.
fn speak_fills(frames: u64, _long: bool) {
    let counts: [[u64; 3]; 3] = std::array::from_fn(|kind| {
        std::array::from_fn(|at| FILLS[kind][at].swap(0, Ordering::Relaxed))
    });
    if counts.iter().all(|kind| kind[0] == 0) {
        return;
    }
    let per = |count: u64| format!("{:.1}", per_frame(count, frames));
    let ms = |micros: u64| format!("{:.2}", per_frame(micros, frames) / 1000.0);
    let kib = |bytes: u64| format!("{:.1}", per_frame(bytes, frames) / 1024.0);
    let [processor, card, expansions] = counts;
    tracing::info!(target: "host", processor_fills = per(processor[0]), processor_ms = ms(processor[1]), processor_kib = kib(processor[2]), card_fills = per(card[0]), card_ms = ms(card[1]), card_kib = kib(card[2]), expansions = per(expansions[0]), expansions_ms = ms(expansions[1]), "the fills part, a frame: the fills the processor did, those left to the steps on the card, and the vertices expanded");
}

/// Since the last counts line: the title copies of submissions that wrote a
/// texture an earlier list of the same submission reads.
static AFTER_READS: AtomicU64 = AtomicU64::new(0);

/// Since the last counts line, microseconds of the submitting thread: the
/// nothing-new filter under one hold, the submission's question to the
/// write log, and the guard batch.
static PHASES: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The phases of a flush the counts line times: the filter, the question,
/// the guards.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Dropping the spans whose copies know nothing is new.
    Filter,
    /// The submission's question to the write log.
    Question,
    /// The guard batch.
    Guards,
}

/// Runs `work`, counting its time as `phase` for the counts line; its
/// result.
pub fn timed<T>(phase: Phase, work: impl FnOnce() -> T) -> T {
    let started = Instant::now();
    let result = work();
    let micros = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
    PHASES[phase as usize].fetch_add(micros, Ordering::Relaxed);
    result
}

/// What [`COUNTS`] holds now, left as it is.
#[cfg(test)]
pub(crate) fn counts() -> [u64; 4] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// `count` a frame of a meter second of `frames` frames.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts and frames are far below 2^52"
)]
fn per_frame(count: u64, frames: u64) -> f64 {
    count as f64 / frames.max(1) as f64
}

/// Tells, for a meter second of `frames` frames, the title copies a frame
/// that wrote a texture an earlier list of their submission reads, which
/// its lead-in reads only after every step, where the spec reads each at
/// its place among them; and beside preparing's parts, what the refreshes
/// did a frame when there were any: the flushes,
/// the spans they brought up, those whose copies knew nothing was new,
/// those spread over the helpers, the parts of long takes, and of takes of
/// changes only the megabytes compared, found unchanged and taken, with
/// their runs; the megabytes of landed pages left and taken; the
/// refreshes of memory not watched and what they took whole, the stale
/// runs of pages held before and never held, and of these last those on
/// pages a refresh held only part of, which it takes again at the next,
/// and the milliseconds, summed over the threads, of
/// the filter, the submission's question and its guards, the refreshes'
/// asking and planning, their taking, their questions alone and their
/// looks whether nothing is new, with the refreshes that asked and the
/// pages they planned.
pub fn tell_counts(frames: u64) {
    tell_questions(frames);
    let after = AFTER_READS.swap(0, Ordering::Relaxed);
    if frames > 0 {
        tracing::info!(target: "host", copies = format_args!("{:.2}", per_frame(after, frames)), "title copies a frame writing a texture an earlier list of their submission reads, which its lead-in reads only after them");
    }
    let [flushes, spans, known, spread] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let [parts, compared, unchanged, taken, runs] = memory::copy::changes_tally();
    let [echoed, landed_taken] = memory::copy::echo_tally();
    let [unwatched, whole, held, fresh, fresh_partial] = memory::copy::taken_tally();
    let [asking, taking, alone, looks] = memory::copy::time_tally();
    let [asked_spans, asked_pages] = memory::copy::asked_tally();
    let learnt = memory::copy::learnt_tally();
    let [filter, question, guards] = PHASES
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let millis = |micros: u64| format!("{:.1}", per_frame(micros, frames) / 1000.0);
    if flushes == 0 {
        return;
    }
    let per = |count: u64| format!("{:.1}", per_frame(count, frames));
    let megabytes =
        |bytes: u64| format!("{:.2}", per_frame(bytes, frames) / f64::from(1_u32 << 20));
    tracing::info!(target: "host", flushes = per(flushes), refreshes = per(spans), known_nothing_new = per(known), spread = per(spread), parts = per(parts), changes_compared_mb = megabytes(compared), changes_unchanged_mb = megabytes(unchanged), changes_taken_mb = megabytes(taken), changes_runs = per(runs), landed_left_mb = megabytes(echoed), landed_taken_mb = megabytes(landed_taken), unwatched = per(unwatched), unwatched_mb = megabytes(whole), held_runs_mb = megabytes(held), fresh_runs_mb = megabytes(fresh), fresh_partial_mb = megabytes(fresh_partial), filter_ms = millis(filter), question_ms = millis(question), guards_ms = millis(guards), asking_ms = millis(asking), taking_ms = millis(taking), question_alone_ms = millis(alone), looks_ms = millis(looks), asked_spans = per(asked_spans), asked_pages = per(asked_pages), learnt_views = per(learnt), "refreshes per frame, beside their part");
}

/// Tells, for a meter second of `frames` frames, what the submissions'
/// questions to the write log did a frame when anything was asked: the
/// queries, the ranges they were given and those not quiet, their kernel
/// calls with those refused, the MiB walked, the pages found written and
/// the milliseconds, the calls of a millisecond or more with their
/// milliseconds and the longest call, the waits for ranges another thread
/// held with their milliseconds, the milliseconds noting in the log and
/// those of the queries in all; then every other thread's kernel calls
/// and their milliseconds; then the ranges asked one by one, answered
/// from a standing query's coverage, as quiet, by the kernel and by guards
/// put on there and then with their milliseconds; the times a thread
/// found the log's lock taken; and the slowest kernel calls outside the
/// queries, each with its range and milliseconds. The questions asked
/// ahead have a line of their own.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's nanoseconds are far below 2^52"
)]
fn tell_questions(frames: u64) {
    use ravana_watch::ask::Tally;
    static LOG_WAITS: AtomicU64 = AtomicU64::new(0);
    let (tally, longest) = ravana_watch::ask::take_tally();
    let slowest = ravana_watch::ask::take_slowest_other();
    let waits = ravana_watch::log_waits();
    let log_waits = waits.saturating_sub(LOG_WAITS.swap(waits, Ordering::Relaxed));
    tell_ahead(frames);
    tell_by_caller(frames);
    if tally.iter().all(|&count| count == 0) {
        return;
    }
    let of = |kind: Tally| tally[kind as usize];
    let per = |kind: Tally| format!("{:.1}", per_frame(of(kind), frames));
    let millis = |kind: Tally| format!("{:.1}", per_frame(of(kind), frames) / 1e6);
    tracing::info!(
        target: "host",
        queries = per(Tally::Submissions),
        ranges = per(Tally::Ranges),
        loud = per(Tally::Loud),
        calls = per(Tally::Calls),
        refused = per(Tally::Refused),
        walked_mb = format!("{:.1}", per_frame(of(Tally::WalkedKib), frames) / 1024.0),
        found_pages = per(Tally::Found),
        kernel_ms = millis(Tally::KernelNs),
        slow = per(Tally::Slow),
        slow_ms = millis(Tally::SlowNs),
        longest_ms = format!("{:.2}", longest as f64 / 1e6),
        held_waits = per(Tally::HeldWaits),
        held_ms = millis(Tally::HeldNs),
        log_ms = millis(Tally::LogNs),
        queries_ms = millis(Tally::SubmissionNs),
        other_calls = per(Tally::OtherCalls),
        other_ms = millis(Tally::OtherNs),
        ranges_covered = per(Tally::Covered),
        ranges_quiet = per(Tally::Quiet),
        ranges_kernel = per(Tally::Kernel),
        ranges_guarded = per(Tally::Guarded),
        ranges_guarded_ms = millis(Tally::GuardedNs),
        log_lock_waits = format!("{:.1}", per_frame(log_waits, frames)),
        other_slowest = %slowest
            .iter()
            .map(|(start, size, nanos, who)| format!("{start:#x}+{}KiB {:.2}ms {who}", size >> 10, *nanos as f64 / 1e6))
            .collect::<Vec<_>>()
            .join(", "),
        "the write log's questions per frame: the submitting thread's queries, then every other kernel call, then the ranges asked one by one"
    );
}

/// The most callers [`tell_by_caller`] names.
const CALLERS_TOLD: usize = 8;

/// Tells, for a meter second of `frames` frames, the kernel calls outside
/// submission queries a frame by who made them, the caller and the kind
/// of thread, most milliseconds first: the calls, their milliseconds and
/// the longest call's; their milliseconds a frame in all and the caller
/// whose calls took most, over every thread, handed to Ravana's panels
/// too while one shows.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's calls and nanoseconds are far below 2^52"
)]
fn tell_by_caller(frames: u64) {
    let by = ravana_watch::ask::take_by_caller();
    let mut callers: Vec<(&'static str, u64)> = Vec::new();
    for entry in &by {
        match callers
            .iter_mut()
            .find(|(caller, _)| *caller == entry.caller)
        {
            Some((_, nanos)) => *nanos = nanos.saturating_add(entry.nanos),
            None => callers.push((entry.caller, entry.nanos)),
        }
    }
    let all: u64 = callers.iter().map(|&(_, nanos)| nanos).sum();
    let top = callers
        .iter()
        .max_by_key(|&&(_, nanos)| nanos)
        .map_or("", |&(caller, _)| caller);
    crate::output::overlay::watch_second(per_frame(all, frames) / 1e6, top);
    if by.is_empty() {
        return;
    }
    let told = by
        .iter()
        .take(CALLERS_TOLD)
        .map(|entry| {
            format!(
                "{} {:.1} calls {:.2}ms longest {:.2}ms",
                entry.who(),
                per_frame(entry.calls, frames),
                per_frame(entry.nanos, frames) / 1e6,
                entry.longest as f64 / 1e6
            )
        })
        .collect::<Vec<_>>()
        .join(", ");
    tracing::info!(target: "host", callers = by.len(), by_caller = %told, "kernel write-watch calls outside the submissions' queries per frame, by caller and thread: calls, milliseconds and the longest");
}

/// Tells, for a meter second of `frames` frames, what the questions asked
/// ahead of submissions did a frame when any was asked or answered for:
/// the questions, their ranges, their kernel calls with their milliseconds
/// and the longest call, then the preparations answered from them, the
/// spans that stood as covered and those asked there, the waits for
/// answers still being asked with their milliseconds, and the questions
/// taken back before they were begun; the spans and the time waited
/// handed to Ravana's panels too while one shows.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's nanoseconds are far below 2^52"
)]
fn tell_ahead(frames: u64) {
    use ravana_watch::ask::Ahead;
    let (tally, longest) = ravana_watch::ask::take_ahead_tally();
    let of = |kind: Ahead| tally[kind as usize];
    crate::output::overlay::asked_second(
        per_frame(of(Ahead::Covered), frames),
        per_frame(of(Ahead::Asked), frames),
        per_frame(of(Ahead::WaitedNs), frames) / 1e6,
    );
    if tally.iter().all(|&count| count == 0) {
        return;
    }
    let per = |kind: Ahead| format!("{:.1}", per_frame(of(kind), frames));
    let millis = |kind: Ahead| format!("{:.1}", per_frame(of(kind), frames) / 1e6);
    tracing::info!(
        target: "host",
        questions = per(Ahead::Questions),
        ranges = per(Ahead::Ranges),
        calls = per(Ahead::Calls),
        kernel_ms = millis(Ahead::KernelNs),
        longest_ms = format!("{:.2}", longest as f64 / 1e6),
        preparations = per(Ahead::Covers),
        covered = per(Ahead::Covered),
        asked_there = per(Ahead::Asked),
        waits = per(Ahead::Waits),
        waited_ms = millis(Ahead::WaitedNs),
        taken_back = per(Ahead::TakenBack),
        "the write log's questions asked ahead of submissions per frame, on a thread of their own, and the preparations answered from them (RAVANA_ASK_AHEAD)"
    );
}

/// A submission's refreshes not done yet: one span per copy.
#[derive(Debug, Default)]
pub struct Pending {
    /// The copies in the order they first came, each with its span of
    /// title addresses.
    spans: Vec<Span>,
    /// Where each copy, by serial, stands in `spans`.
    places: HashMap<u64, usize>,
}

impl Pending {
    /// Joins `[from, to)` of `copy` into its pending span; nothing for an
    /// empty range.
    pub fn join(&mut self, copy: &Arc<Copy>, from: u64, to: u64) {
        if from >= to {
            return;
        }
        if let Some(&place) = self.places.get(&copy.serial())
            && let Some(span) = self.spans.get_mut(place)
        {
            span.1 = span.1.min(from);
            span.2 = span.2.max(to);
            return;
        }
        self.places.insert(copy.serial(), self.spans.len());
        self.spans.push((Arc::clone(copy), from, to));
    }

    /// The pending spans, in the order their copies first came.
    pub fn spans(&self) -> &[Span] {
        &self.spans
    }

    /// Brings every pending span's copy up to date over it and forgets
    /// them, spec 01 3.9's flush: with light refresh and at most 256
    /// pending, the spans whose copies know nothing is new are dropped
    /// under one shared hold of the write log; with no submission query
    /// standing, the rest of watched memory outside final ranges is asked
    /// of the log in one batch; four or
    /// more go over the helpers when flushes spread, one after another
    /// otherwise. The bytes taken.
    pub fn bring_up(&mut self) -> u64 {
        self.places.clear();
        if self.spans.is_empty() {
            return 0;
        }
        COUNTS[0].fetch_add(1, Ordering::Relaxed);
        COUNTS[1].fetch_add(self.spans.len() as u64, Ordering::Relaxed);
        let light = memory::copy::light();
        let checked = light && self.spans.len() <= ONE_HOLD;
        if checked {
            let before = self.spans.len();
            timed(Phase::Filter, || {
                let reading = ravana_watch::reading();
                self.spans
                    .retain(|(copy, from, to)| !copy.knows_nothing_new(&reading, *from, *to));
            });
            COUNTS[2].fetch_add((before - self.spans.len()) as u64, Ordering::Relaxed);
        }
        let batch = self.spans.len() > 1 && !ravana_watch::standing();
        if batch {
            let ranges: Vec<(usize, usize)> = self
                .spans
                .iter()
                .filter(|(copy, ..)| copy.watched())
                .flat_map(|(_, from, to)| not_final(*from, *to))
                .collect();
            let _caller = ravana_watch::ask::asking_for("refresh batch");
            ravana_watch::ask::batch(&ranges);
        }
        let spans = std::mem::take(&mut self.spans);
        let taken = if spreads() && spans.len() >= FEWEST_SPREAD {
            COUNTS[3].fetch_add(spans.len() as u64, Ordering::Relaxed);
            spread(spans, light, checked)
        } else {
            spans
                .iter()
                .map(|(copy, from, to)| refresh(copy, *from, *to, checked))
                .sum()
        };
        if batch {
            ravana_watch::ask::end_batch();
        }
        taken
    }
}

/// Whether flushes spread over the helpers, read once.
fn spreads() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        spreading(
            WIDE_REFRESH.get(),
            std::thread::available_parallelism().ok().map(usize::from),
        )
    })
}

/// Whether the setting `text` spreads flushes on a PC of `processors`
/// logical processors, `None` where Windows does not say.
fn spreading(text: Option<&str>, processors: Option<usize>) -> bool {
    text != Some("0") && (text == Some("1") || processors.unwrap_or(0) >= SPREADING_PROCESSORS)
}

/// Brings `spans` up to date on the helpers and this thread, spec 01 3.9
/// step 3: with light refresh in chunks of 32, each chunk of a flush of
/// more than 256 first dropping, under a hold of the write log of its own,
/// the spans whose copies know nothing is new; without, a job each. A span
/// already found not known, `checked`, or so found by its chunk, is not
/// looked at again. The bytes taken.
fn spread(spans: Vec<Span>, light: bool, checked: bool) -> u64 {
    let taken = Arc::new(AtomicU64::new(0));
    let spans: Arc<[Span]> = spans.into();
    if light {
        let filtered = spans.len() > ONE_HOLD;
        let (all, sum) = (Arc::clone(&spans), Arc::clone(&taken));
        wide::in_chunks(spans.len(), CHUNK, move |range| {
            let Some(chunk) = all.get(range) else {
                return;
            };
            let mut known = [false; CHUNK];
            if filtered {
                let reading = ravana_watch::reading();
                for (quiet, (copy, from, to)) in known.iter_mut().zip(chunk) {
                    *quiet = copy.knows_nothing_new(&reading, *from, *to);
                }
                let dropped = known.iter().filter(|&&quiet| quiet).count();
                COUNTS[2].fetch_add(dropped as u64, Ordering::Relaxed);
            }
            let bytes: u64 = chunk
                .iter()
                .zip(known)
                .map(|((copy, from, to), quiet)| {
                    if quiet {
                        0
                    } else {
                        refresh(copy, *from, *to, checked || filtered)
                    }
                })
                .sum();
            sum.fetch_add(bytes, Ordering::Relaxed);
        });
    } else {
        let jobs = (0..spans.len())
            .map(|index| {
                let (all, sum) = (Arc::clone(&spans), Arc::clone(&taken));
                Box::new(move || {
                    if let Some((copy, from, to)) = all.get(index) {
                        sum.fetch_add(refresh(copy, *from, *to, false), Ordering::Relaxed);
                    }
                }) as wide::Job
            })
            .collect();
        wide::run(jobs);
    }
    taken.load(Ordering::Relaxed)
}

/// Brings `[from, to)` of `copy` up to date: the bytes taken.
fn refresh(copy: &Copy, from: u64, to: u64, checked: bool) -> u64 {
    if checked {
        copy.refresh_checked(from, to - from)
    } else {
        copy.refresh(from, to - from)
    }
}

/// What a submission of `lists` asks the write log about, spec 01 3.8
/// step 6.1 and 3.10: for each copy its refresh steps bring up that takes
/// part in batch questions, one span from the lowest address asked to the
/// highest end across the lists, in the order the copies first come, less
/// the parts final ranges hold, which copies take without asking. Memory
/// the log cannot answer for is left out, and with light refresh memory
/// views show, as the kernel only refuses them, and the groups holding
/// them with them; the guard batch takes those.
pub fn asked(lists: &[&HostList]) -> Vec<(usize, usize)> {
    asked_of(lists, true, false)
}

/// What [`asked`] gives for `lists`, left out of the census: the ranges
/// one list of a submission being prepared wants answered.
pub fn asked_quietly(lists: &[&HostList]) -> Vec<(usize, usize)> {
    asked_of(lists, false, false)
}

/// What a submission of `lists` asks the write log about as it comes, for
/// the question asked ahead of it: what [`asked`] gives, with the spans the
/// heap buffer pass jobs of its lists that have ended found, which the
/// submission takes as it is prepared; left out of the census.
pub fn asked_ahead(lists: &[&HostList]) -> Vec<(usize, usize)> {
    asked_of(lists, false, true)
}

/// What [`asked`] gives for `lists`, counted in the census when `counted`,
/// those meeting a buffer object apart as well, with the spans their ended
/// heap buffer pass jobs found when `finds`.
fn asked_of(lists: &[&HostList], counted: bool, finds: bool) -> Vec<(usize, usize)> {
    let light = memory::copy::light();
    let wanted = |copy: &Arc<Copy>| copy.watched() && !(light && copy.on_views());
    let mut pending = Pending::default();
    for list in lists {
        for step in list.steps() {
            if let Step::Refresh { copy, from, to } = step
                && wanted(copy)
            {
                pending.join(copy, *from, *to);
            }
        }
        if finds {
            list.ended_pass_finds(|copy, from, to| {
                if wanted(copy) {
                    pending.join(copy, from, to);
                }
            });
        }
    }
    pending
        .spans
        .iter()
        .flat_map(|(copy, from, to)| {
            let parts = not_final(*from, *to);
            if counted && !parts.is_empty() {
                memory::census::count(copy.class(), memory::census::Work::Asked, 1);
                if memory::census::counting() && over_objects(&parts) {
                    memory::census::count(copy.class(), memory::census::Work::OverObjects, 1);
                }
            }
            parts
        })
        .collect()
}

/// Whether a buffer object shares a byte with one of `parts`.
fn over_objects(parts: &[(usize, usize)]) -> bool {
    parts
        .iter()
        .any(|&(start, end)| memory::uploaded::meets_object(start, end))
}

/// The parts of `[from, to)` no final range holds, in order: the write log
/// is asked about those alone, as a copy takes a final range's bytes once a
/// generation and asks nothing about them (`memory::finals`). With Ravana's
/// arena in the streaming pager's place, streamed memory is plain memory
/// the kernel's write watch answers for, page by page, so its placed chunks
/// are left out here.
fn not_final(from: u64, to: u64) -> Vec<(usize, usize)> {
    let (Ok(from), Ok(to)) = (usize::try_from(from), usize::try_from(to)) else {
        return Vec::new();
    };
    memory::finals::outside(from, to).unwrap_or_else(|| vec![(from, to)])
}

/// The ranges of memory views show that the refresh steps of `lists`
/// bring up, spec 01 3.8 step 6.3: what the guard batch guards in one go.
pub fn guarded(lists: &[&HostList]) -> Vec<(usize, usize)> {
    lists
        .iter()
        .flat_map(|list| list.steps())
        .filter_map(|step| match step {
            Step::Refresh { copy, from, to } if copy.on_views() => {
                memory::census::count(copy.class(), memory::census::Work::Guarded, 1);
                Some((usize::try_from(*from).ok()?, usize::try_from(*to).ok()?))
            }
            _ => None,
        })
        .collect()
}

/// Does at submission what `lists` asked of title memory, in their order,
/// spec 03 3.13 with spec 01 3.8 step 8: refreshes join their copies'
/// pending spans across the lists, brought up to date before each title
/// copy and after the last step, and title copies, expansions and fills
/// are done where they stand. The time of each kind is counted as its
/// part of preparing. The bytes refreshed and the bytes copied.
pub fn prepare(lists: &[&HostList]) -> (u64, u64) {
    prepare_handing(lists, &mut Vec::new())
}

/// Does what [`prepare`] does, and the processor's part of each title
/// copy the card does at its place, spec 04 3.4 at submission, where it
/// stands, after the refreshes pending before it; as every submission
/// before it was waited for, no submission in the air may write its
/// bytes. What each such part put into title memory joins `handed`, for
/// what its copy is compared with after the lists.
pub fn prepare_handing(lists: &[&HostList], handed: &mut Vec<Handed>) -> (u64, u64) {
    prepare_lists(lists, handed, false).0
}

/// Does what [`prepare_handing`] does, for a submission whose read waits
/// were left to its lists when `late`, `RAVANA_LATE_READ_WAIT`: before
/// the first step of each list, the flights in the air that may write what
/// that list's steps read or write on the processor are waited for until
/// none writes it, the earlier lists' steps done meanwhile; refreshes
/// pending across a wait take what the landings put there, as landings
/// tell the standing question to the write log what they write. Also how
/// long it waited, when it did, which the caller keeps out of the copies'
/// time.
pub fn prepare_waiting(
    lists: &[&HostList],
    handed: &mut Vec<Handed>,
    late: bool,
) -> ((u64, u64), Option<Duration>) {
    prepare_lists(lists, handed, late)
}

/// What the processor reads or writes of title memory at submission for
/// the steps of `list`, each with the kind of step that reaches it: its
/// title copies not done on the card, the processor's part of those done
/// at their place, its fills not done on the card and its expansions.
fn read_on_processor(list: &HostList) -> Vec<(super::flights::Reached, (u64, u64))> {
    use super::flights::Reached;
    let mut out = Vec::new();
    for (at, step) in list.steps().iter().enumerate() {
        match step {
            Step::Refresh { .. } => {}
            Step::Copy { .. } if list.copied_on_card(at) => {}
            Step::Copy { to, from, length } => {
                out.push((Reached::Copy, (*to, to + length)));
                out.push((Reached::Copy, (*from, from + length)));
            }
            Step::Placed(_) if super::placed::no_wait() => {}
            Step::Placed(placed) => {
                out.push((Reached::Placed, (placed.to, placed.to + placed.length)));
                out.push((Reached::Placed, (placed.from, placed.from + placed.length)));
            }
            Step::Fill { into, .. } if list.filled_on_card(*into) => {}
            Step::Fill { from, into, length } => {
                let read = list.fill_read(*into, *length);
                out.push((Reached::Fill, (*from, from + read)));
            }
            Step::Expand(expansion) => {
                let bytes = expansion.rectangles * 3 * expansion.stride;
                out.push((
                    Reached::Expand,
                    (expansion.from, expansion.from + bytes as u64),
                ));
            }
        }
    }
    out
}

/// Whether the processor's part of the copy at its place `placed`, step
/// `at` of list `index` of `lists`, writes title memory at its destination,
/// and how long it waited for flights first, when it did: always and no
/// wait without `RAVANA_PLACED_NO_WAIT=1`, as its list waited before its
/// steps; with it, when no flight in the air may write its source or
/// destination; else, as the card copies from the source's copy behind the
/// flights and the destination is declared written, title memory is left
/// to the landing, counted, unless a step the processor does after it reads
/// the destination, for which the flights writing either are waited for
/// first, the wait counted as preparing's flight waits.
fn placed_free(
    lists: &[&HostList],
    (index, at): (usize, usize),
    placed: &super::placed::Placed,
) -> (bool, Option<Duration>) {
    if !super::placed::no_wait() {
        return (true, None);
    }
    let ranges = [
        (placed.to, placed.to + placed.length),
        (placed.from, placed.from + placed.length),
    ];
    if !super::flights::touches(&ranges) {
        return (true, None);
    }
    if !read_after(lists, (index, at), placed) {
        super::placed::left_to_landing();
        return (false, None);
    }
    let began = Instant::now();
    costs::timed(Part::FlightWaits, || {
        super::flights::settle(super::flights::Why::Read, || {
            super::flights::touches(&ranges)
        })
    });
    (true, Some(began.elapsed()))
}

/// Whether a step after step `at` of list `index` of `lists`, of that list
/// or a later one, reads the destination of the copy at its place `placed`
/// from title memory: a fill or title copy the processor does, vertices it
/// expands, a later copy at its place reading it as its source, or a
/// refresh of another copy of it.
fn read_after(
    lists: &[&HostList],
    (index, at): (usize, usize),
    placed: &super::placed::Placed,
) -> bool {
    let (low, high) = (placed.to, placed.to + placed.length);
    let meets = |from: u64, to: u64| from < high && low < to;
    lists
        .iter()
        .enumerate()
        .skip(index)
        .any(|(list_index, list)| {
            let first = if list_index == index { at + 1 } else { 0 };
            list.steps()
                .iter()
                .enumerate()
                .skip(first)
                .any(|(step_at, step)| match step {
                    Step::Fill { into, .. } if list.filled_on_card(*into) => false,
                    Step::Fill { from, into, length } => {
                        meets(*from, from + list.fill_read(*into, *length))
                    }
                    Step::Copy { .. } if list.copied_on_card(step_at) => false,
                    Step::Copy { from, length, .. } => meets(*from, from + length),
                    Step::Placed(later) => meets(later.from, later.from + later.length),
                    Step::Expand(expansion) => {
                        let bytes = (expansion.rectangles * 3 * expansion.stride) as u64;
                        meets(expansion.from, expansion.from + bytes)
                    }
                    Step::Refresh { copy, from, to } => {
                        !Arc::ptr_eq(copy, &placed.copy) && meets(*from, *to)
                    }
                })
        })
}

/// Before the steps of `list` in a submission whose read waits were left
/// to its lists: when the flights in the air may write what they read or
/// write on the processor, the kinds counted and the flights waited for
/// until none writes it, the time counted as preparing's flight waits. How
/// long it waited, when it did.
fn wait_for_list(list: &HostList) -> Option<Duration> {
    let reach = read_on_processor(list);
    let ranges: Vec<(u64, u64)> = reach.iter().map(|&(_, range)| range).collect();
    if ranges.is_empty() || !super::flights::touches(&ranges) {
        return None;
    }
    super::flights::count_read_waits(&reach);
    let began = Instant::now();
    let waited = costs::timed(Part::FlightWaits, || {
        super::flights::settle(super::flights::Why::Read, || {
            super::flights::touches(&ranges)
        })
    });
    waited.then(|| began.elapsed())
}

/// [`prepare_handing`], the flights each list's processor steps reach
/// waited for before that list's steps when `late`: also how long it
/// waited, when it did.
fn prepare_lists(
    lists: &[&HostList],
    handed: &mut Vec<Handed>,
    late: bool,
) -> ((u64, u64), Option<Duration>) {
    super::fills_after::count(lists.iter().map(|list| list.fills_after()));
    let mut pending = Pending::default();
    let mut done = (0, 0);
    let mut spent = [Duration::ZERO; costs::PARTS];
    let mut waited: Option<Duration> = None;
    let mut looked: Option<usize> = None;
    let read = textures_read(lists);
    let steps = lists.iter().enumerate().flat_map(|(index, list)| {
        list.steps()
            .iter()
            .enumerate()
            .map(move |(at, step)| (index, at, step))
    });
    for (index, at, step) in steps {
        if late && looked != Some(index) {
            looked = Some(index);
            if let Some(took) = lists.get(index).and_then(|list| wait_for_list(list)) {
                waited = Some(waited.unwrap_or_default() + took);
            }
        }
        let started = Instant::now();
        let part = match step {
            Step::Refresh { copy, from, to } => {
                pending.join(copy, *from, *to);
                Part::Refresh
            }
            Step::Copy { .. } if lists.get(index).is_some_and(|list| list.copied_on_card(at)) => {
                Part::TitleCopies
            }
            Step::Copy { to, from, length } => {
                if writes_earlier_read(&read, index, *to, *length) {
                    AFTER_READS.fetch_add(1, Ordering::Relaxed);
                }
                done.0 += pending.bring_up();
                spent[Part::Refresh as usize] += started.elapsed();
                let copying = Instant::now();
                if memory::copy::copy_title(*to, *from, *length) {
                    done.1 += length;
                }
                spent[Part::TitleCopies as usize] += copying.elapsed();
                continue;
            }
            Step::Placed(placed) => {
                if writes_earlier_read(&read, index, placed.to, placed.length) {
                    AFTER_READS.fetch_add(1, Ordering::Relaxed);
                }
                done.0 += pending.bring_up();
                spent[Part::Refresh as usize] += started.elapsed();
                let (free, took) = placed_free(lists, (index, at), placed);
                if let Some(took) = took {
                    waited = Some(waited.unwrap_or_default() + took);
                }
                let copying = Instant::now();
                if let Some(bytes) = placed.at_submission(free) {
                    handed.push((Arc::clone(&placed.copy), placed.to, bytes));
                }
                done.1 += placed.length;
                spent[Part::TitleCopies as usize] += copying.elapsed();
                continue;
            }
            Step::Expand(expansion) => {
                expansion.run();
                fills_spent(FillKind::Expansion, started.elapsed(), 0);
                Part::Fills
            }
            Step::Fill { from, into, length } => {
                if lists
                    .get(index)
                    .is_some_and(|list| list.filled_on_card(*into))
                {
                    fills_spent(FillKind::OnCard, started.elapsed(), *length);
                } else {
                    memory::taken::note_read(memory::taken::Reader::Fill, *from, *length);
                    memory::owned::note_read(memory::taken::Reader::Fill, *from, *length);
                    crate::draw::scratch::fill(*from, *into, *length);
                    fills_spent(FillKind::Processor, started.elapsed(), *length);
                }
                Part::Fills
            }
        };
        spent[part as usize] += started.elapsed();
    }
    let started = Instant::now();
    done.0 += pending.bring_up();
    spent[Part::Refresh as usize] += started.elapsed();
    for part in [Part::Refresh, Part::TitleCopies, Part::Fills] {
        costs::add_part(part, spent[part as usize]);
    }
    (done, waited)
}

/// The title memory each of `lists` reads textures from, by list: the span
/// of every texture it uploads.
fn textures_read(lists: &[&HostList]) -> Vec<Vec<(u64, u64)>> {
    lists
        .iter()
        .map(|list| {
            list.uploads()
                .iter()
                .filter_map(|upload| {
                    let bytes = crate::resource::formats::layout(&upload.description)?.size;
                    Some((upload.address, upload.address.checked_add(bytes)?))
                })
                .collect()
        })
        .collect()
}

/// Whether a title copy of `length` bytes into `to`, made by the list at
/// `index` of a submission whose lists read textures from `read`, writes a
/// texture a list before it reads.
fn writes_earlier_read(read: &[Vec<(u64, u64)>], index: usize, to: u64, length: u64) -> bool {
    let end = to.saturating_add(length);
    read.get(..index)
        .unwrap_or(&[])
        .iter()
        .flatten()
        .any(|&(start, stop)| start < end && to < stop)
}

/// Has the guards' line said each meter second, the first time asked.
pub fn speak_guards_once() {
    static SPEAKING: std::sync::Once = std::sync::Once::new();
    SPEAKING.call_once(|| crate::output::meter::add_speaker(speak_guards));
}

/// The guards' line each meter second, per frame: the write faults the
/// game's threads took on memory guarded for changes and ran on from, and
/// the milliseconds the handler spent on them on those threads.
fn speak_guards(frames: u64, _long: bool) {
    let [faults, micros] = ravana_watch::fault::take_writes();
    if faults == 0 {
        return;
    }
    let per = |count: u64| format!("{:.1}", per_frame(count, frames));
    let millis = |micros: u64| format!("{:.2}", per_frame(micros, frames) / 1000.0);
    tracing::info!(target: "host", faults = per(faults), handler_ms = millis(micros), "write faults the game took on guarded memory, a frame");
}

#[cfg(test)]
mod tests {
    use super::{not_final, per_frame, read_on_processor, spreading, writes_earlier_read};
    use crate::memory::finals::{self, Class, Ended};

    /// A submission asks the write log only about the parts of a span no
    /// final range holds, at addresses of our own: around two final chunks
    /// three parts, inside one nothing, and the whole span again once the
    /// chunks go.
    #[test]
    fn spans_asked_leave_final_ranges_out() {
        let base = 0xD9_0000_0000_usize;
        let at = |offset: usize| u64::try_from(base + offset).unwrap();
        finals::make(
            Class::Streamed,
            (base + 0x1000, base + 0x2000),
            base + 0x1000,
        );
        finals::make(
            Class::Streamed,
            (base + 0x3000, base + 0x4000),
            base + 0x3000,
        );
        assert_eq!(
            not_final(at(0), at(0x5000)),
            [
                (base, base + 0x1000),
                (base + 0x2000, base + 0x3000),
                (base + 0x4000, base + 0x5000)
            ]
        );
        assert_eq!(not_final(at(0x1100), at(0x1F00)), [] as [(usize, usize); 0]);
        assert_eq!(
            not_final(at(0x1800), at(0x3800)),
            [(base + 0x2000, base + 0x3000)]
        );
        finals::end(base, base + 0x5000, Ended::Released);
        assert_eq!(not_final(at(0), at(0x5000)), [(base, base + 0x5000)]);
    }

    /// On the card: what a list's steps read or write on the processor at
    /// submission, which a late read wait waits for: both ends of a title
    /// copy and the source of a fill.
    #[test]
    fn processor_steps_reach_their_memory() {
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(host) = crate::host::host() else {
            return;
        };
        let mut list = crate::list::host::HostList::fresh(host).unwrap();
        list.defer_copy(0x10_0000, 0x50_0000, 16);
        assert!(list.fill(host, 0x70_0000, 64).is_some());
        let ranges: Vec<(u64, u64)> = read_on_processor(&list)
            .into_iter()
            .map(|(_, range)| range)
            .collect();
        assert!(ranges.contains(&(0x10_0000, 0x10_0010)));
        assert!(ranges.contains(&(0x50_0000, 0x50_0010)));
        assert!(ranges.iter().any(|&(from, _)| from == 0x70_0000));
        assert!(list.close().is_ok());
    }

    /// A copy writes a texture an earlier list reads only where its bytes
    /// meet that texture's and the list reading it comes first.
    #[test]
    fn copies_meet_textures_read_before() {
        let read = vec![vec![(0x1000, 0x2000)], Vec::new(), vec![(0x8000, 0x9000)]];
        assert!(writes_earlier_read(&read, 1, 0x1800, 0x10));
        assert!(writes_earlier_read(&read, 2, 0x0F00, 0x101));
        assert!(!writes_earlier_read(&read, 0, 0x1800, 0x10));
        assert!(!writes_earlier_read(&read, 2, 0x2000, 0x100));
        assert!(!writes_earlier_read(&read, 1, 0x8800, 0x10));
    }

    /// The counts line's figures with values of our own: a count over a
    /// meter second's frames, and over one frame where none came.
    #[test]
    fn counts_go_per_frame() {
        assert!((per_frame(45, 15) - 3.0).abs() < f64::EPSILON);
        assert!((per_frame(7, 0) - 7.0).abs() < f64::EPSILON);
    }

    /// Spec 01 3.9 step 3's switch with values of our own: on with four
    /// logical processors or more, `0` never, `1` always, and other text
    /// as unset.
    #[test]
    fn flushes_spread_by_processors() {
        assert!(spreading(None, Some(6)));
        assert!(spreading(None, Some(4)));
        assert!(!spreading(None, Some(3)));
        assert!(!spreading(None, None));
        assert!(spreading(Some("1"), Some(2)));
        assert!(!spreading(Some("0"), Some(64)));
        assert!(spreading(Some("yes"), Some(8)));
    }
}
