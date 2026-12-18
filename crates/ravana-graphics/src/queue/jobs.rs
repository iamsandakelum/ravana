//! The submission line's work, spec 08 3.8.4 to 3.8.9: with the line on,
//! the title's queues put what they are given into one line, in the order
//! of the calls, and a thread of Ravana's, `ravana-line`, does it. A
//! submission's lists are taken from the title's lists at the call: those
//! before the first list cut at a wait go in as one run, the rest part by
//! part, each part behind the memory waits gathered before it. A signal
//! keeps its queue's place behind what the queue has in the line, and is
//! set at once when that is nothing; so do page mappings, made at once
//! when the queue has nothing there; a fence wait keeps its queue's place
//! unless the fence is there already and the queue has nothing in the
//! line; a present goes behind everything given before it, in every queue.
//! The thread runs each run on the card and waits for it, so a fence
//! behind it is set once its lists have run, and it looks again every
//! millisecond while work stands, so a fence or a value the processor
//! writes frees a wait as soon as it is there, with no call to bring it.
//! A wait whose signal comes later holds its own queue and nothing else,
//! and the title's threads never stand behind it: they only put work in,
//! waiting for room once more than `RAVANA_SUBMIT_DEPTH` submissions (64)
//! are in the line and it still has something it can do, at a present
//! until no more than `RAVANA_SUBMIT_FRAMES` presents (1) are in it, and
//! before they block on a fence, until everything free in it has been
//! done. While flights are on, a submission takes along what follows it of
//! its queue, spec 03's joined parts: waits its lists or memory meet,
//! fence waits met already or by a signal taken along, signals, set once
//! it has run, and submissions that read nothing it writes, up to
//! `RAVANA_JOIN_PARTS` submissions (8) and `RAVANA_JOIN_LISTS` lists (48),
//! prepared as one and each still sent in a call of its own; with
//! `RAVANA_JOIN_QUEUES` on unless 0 it then takes along, by the same rule, the first
//! entries of other queues that are free submissions given before the
//! first present in the line, as every title queue runs on the one host
//! queue that draws. The line
//! runs while `RAVANA_SUBMIT_LINE` is not 0 and waits are honoured and cut
//! at; otherwise the title's threads run their work, holding it behind
//! waits queue by queue.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use ravana_core::switches::{Flag, Number, Rule};

use super::fallback::{self, FenceHold};
use super::line::{DOINGS, Doing, GapCounts, LineWork, Park, Standing, SubmitLine, drains_here};
use super::pages::Mapping;
use super::present::Present;
use crate::fence;
use crate::host::Host;
use crate::list::handoff::{self, Gathered, Gathering, Run};
use crate::list::object::List;
use crate::list::wait::ValueWait;
use crate::output::costs::{self, Cost};

/// Whether the title's queues put their work into the line:
/// `RAVANA_SUBMIT_LINE`, on unless 0.
static LINE_ON: Flag = Flag::new("RAVANA_SUBMIT_LINE", Rule::OnUnlessZero);

/// Whether where the line's thread waits, and the card's gaps between
/// flights, are counted and said each second: `RAVANA_LINE_GAPS`, on
/// unless 0.
static LINE_GAPS: Flag = Flag::new("RAVANA_LINE_GAPS", Rule::OnUnlessZero);

/// Since the last line of the line's gaps: the title's fence waits put
/// into the line, and the fence and memory waits it ran as its queues'
/// first entries.
static WAITS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Where [`WAITS`] counts the fence waits put in.
const FENCES_PUT: usize = 0;

/// Where it counts the fence waits run as first entries.
const FENCES_RUN: usize = 1;

/// Where it counts the memory waits run as first entries.
const MEMORY_RUN: usize = 2;

/// Whether the line's gaps are counted, `RAVANA_LINE_GAPS`.
pub(crate) fn gaps_on() -> bool {
    LINE_GAPS.on()
}

/// Counts one wait at `kind` of [`WAITS`] while the line's gaps are
/// counted.
fn count_wait(kind: usize) {
    if let Some(count) = WAITS.get(kind).filter(|_| gaps_on()) {
        count.fetch_add(1, Ordering::Relaxed);
    }
}

/// The most submissions and presents in the line when a submission
/// returns: `RAVANA_SUBMIT_DEPTH`.
static DEPTH: Number = Number::new("RAVANA_SUBMIT_DEPTH");

/// [`DEPTH`] when unset: about two frames of the title's submissions.
const DEPTH_DEFAULT: usize = 64;

/// How long, in milliseconds, the oldest wait in the line stands with a
/// present behind it, from the first look that found nothing else free,
/// before it is passed by force, work of other queues going meanwhile, a
/// wait a landing still to come may meet never so: `RAVANA_WAIT_FORCE_MS`,
/// 0 the oldest wait passed at once whenever nothing is free while a
/// present waits.
static WAIT_FORCE_MS: Number = Number::new("RAVANA_WAIT_FORCE_MS");

/// [`WAIT_FORCE_MS`] when unset: three of the title's frames at 30 a
/// second, for the title's processor to store a value its frame's lists
/// wait for where the line came to the wait first, and short enough that
/// a wait nothing will ever meet stops the picture no longer than a hitch.
const WAIT_FORCE_MS_DEFAULT: u64 = 100;

/// How long a present stands behind a wait before it is passed by force,
/// [`WAIT_FORCE_MS`]: none for at once.
fn patience() -> Option<std::time::Duration> {
    let millis = WAIT_FORCE_MS.get().map_or(WAIT_FORCE_MS_DEFAULT, |asked| {
        u64::try_from(asked).unwrap_or(0)
    });
    (millis > 0).then(|| std::time::Duration::from_millis(millis))
}

/// The most presents in the line when a present returns:
/// `RAVANA_SUBMIT_FRAMES`.
static FRAMES: Number = Number::new("RAVANA_SUBMIT_FRAMES");

/// [`FRAMES`] when unset: the present before was shown, this one may not
/// be.
const FRAMES_DEFAULT: usize = 1;

/// How many of one queue's submissions, with the waits and signals between
/// them, are prepared as one while flights are on, spec 03's joined parts:
/// `RAVANA_JOIN_PARTS`, 8 unless set, 1 none.
static JOIN_PARTS: Number = Number::new("RAVANA_JOIN_PARTS");

/// [`JOIN_PARTS`] when unset.
const JOIN_PARTS_DEFAULT: usize = 8;

/// The most lists submissions prepared as one hold: `RAVANA_JOIN_LISTS`,
/// 48 unless set.
static JOIN_LISTS: Number = Number::new("RAVANA_JOIN_LISTS");

/// [`JOIN_LISTS`] when unset.
const JOIN_LISTS_DEFAULT: usize = 48;

/// Whether a submission also takes along the first entries of other title
/// queues that are free submissions given before the first present in the
/// line, under the same rule as its own queue's: `RAVANA_JOIN_QUEUES`, on
/// unless 0. Every title queue runs on the one host queue that draws.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests join other queues only as each test says")
)]
static JOIN_QUEUES: Flag = Flag::new("RAVANA_JOIN_QUEUES", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What the tests take [`across_on`] to say on their thread.
    pub(crate) static ACROSS_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether submissions take along other queues' first entries,
/// `RAVANA_JOIN_QUEUES` on unless 0; in tests only as the test on the
/// thread says.
fn across_on() -> bool {
    #[cfg(test)]
    {
        ACROSS_TESTED.get()
    }
    #[cfg(not(test))]
    {
        JOIN_QUEUES.on()
    }
}

/// Submissions put in parts that were logged so far.
static PARTS_LOGGED: AtomicU32 = AtomicU32::new(0);

/// How many submissions put in parts are logged.
const PARTS_TOLD: u32 = 8;

/// Waits passed by force at presents so far, for the warnings.
static FORCED_TOLD: AtomicU32 = AtomicU32::new(0);

/// How many waits passed by force are always warned of; after them, only
/// the powers of two.
const FORCED_TOLD_ALWAYS: u32 = 16;

/// The line, once made.
static LINE: OnceLock<SubmitLine<LineJob>> = OnceLock::new();

/// Whether the line's thread runs, once its start was tried.
static SERVED: OnceLock<bool> = OnceLock::new();

/// The line's thread's processor time, once it runs.
static LINE_CLOCK: OnceLock<ravana_sys::cpu::ThreadClock> = OnceLock::new();

/// The line's thread's id, once it runs; 0 before.
static LINE_THREAD: AtomicU32 = AtomicU32::new(0);

/// The id of the line's thread, once it runs.
pub fn line_thread() -> Option<u32> {
    Some(LINE_THREAD.load(Ordering::Relaxed)).filter(|&id| id != 0)
}

/// The line's thread's processor time at the last meter second, in units
/// of 100 nanoseconds.
static LINE_SPENT: AtomicU64 = AtomicU64::new(0);

/// Submissions and presents put into the line and not yet done.
static UNDONE: AtomicU64 = AtomicU64::new(0);

/// When each queue's last job was done, by the queue's address.
static DONE: Mutex<Vec<(usize, Instant)>> = Mutex::new(Vec::new());

/// What the line counts for its line each second.
#[derive(Debug, Clone, Copy)]
enum Count {
    /// Submissions put in.
    Submissions,
    /// Presents put in.
    Presents,
    /// The submissions and presents found in the line at each put, summed.
    Depth,
    /// The most submissions and presents in the line after a put.
    Deepest,
    /// Microseconds the line's thread worked.
    Working,
    /// Microseconds the title's threads waited for room.
    Room,
    /// Microseconds the title's threads waited at presents.
    AtPresents,
    /// Microseconds the title's threads waited in drains.
    Draining,
    /// Drains asked by the title's threads.
    Drains,
    /// Waits passed by force at presents.
    Passed,
    /// Submissions prepared together with the one before them.
    Joined,
    /// Submissions others were prepared together with, the first of each
    /// group.
    Groups,
    /// Calls putting lists on the queue that draws.
    QueueCalls,
    /// Submissions of another queue than their group's first prepared
    /// together with it, `RAVANA_JOIN_QUEUES`.
    Across,
    /// Microseconds the line's thread spent on submissions.
    OnRuns,
    /// Microseconds it spent on presents, the wait for the flights before
    /// them with them.
    OnPresents,
    /// Microseconds it spent mapping pages.
    OnMaps,
    /// Microseconds it spent setting fences.
    OnSignals,
    /// Microseconds spent inside `ExecuteCommandLists`.
    Executing,
    /// Submissions whose lists' calls were applied after they were put,
    /// counted as the line turns each into its parts.
    Gathered,
    /// Microseconds from each one's put to the last of its lists giving
    /// what it gives, summed.
    Gathering,
    /// The longest of them.
    GatheringLongest,
    /// Microseconds from that to the line turning it into its parts,
    /// summed.
    GatheredWaiting,
}

/// The kinds counted.
const COUNTS: usize = 23;

/// Counts a call that put lists on the queue that draws, for the line.
pub fn note_queue_call() {
    COUNTED[Count::QueueCalls as usize].fetch_add(1, Ordering::Relaxed);
}

/// Adds `spent`, the time one call spent inside `ExecuteCommandLists`.
pub fn note_execute(spent: std::time::Duration) {
    COUNTED[Count::Executing as usize].fetch_add(
        u64::try_from(spent.as_micros()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
}

/// What the line counted since its last line, in the order of [`Count`].
static COUNTED: [AtomicU64; COUNTS] = [const { AtomicU64::new(0) }; COUNTS];

/// A job of the line: the queue it was given to, by address, and what it
/// is.
#[derive(Debug)]
pub struct LineJob {
    /// The queue's address; the queue itself may be let go meanwhile.
    queue: usize,
    /// What the job is.
    work: Work,
    /// When the job was put into the line.
    entered: Instant,
}

/// What a job of the line is.
#[derive(Debug)]
enum Work {
    /// A wait for a fence to reach a value.
    Fence {
        /// The fence.
        fence: FenceHold,
        /// The value.
        value: u64,
        /// When it was put in.
        put: Instant,
    },
    /// A wait for memory to hold a value that meets it.
    Memory {
        /// The wait.
        wait: ValueWait,
        /// When it was put in.
        put: Instant,
    },
    /// PC lists to run in order.
    Run(Run),
    /// Submissions prepared as one, spec 03's joined parts, of one queue
    /// and, with `RAVANA_JOIN_QUEUES` on, of the first entries of others:
    /// their lists, where in their order each part after the first begins,
    /// the signals taken along, set once they have run, and the other
    /// queues whose submissions were taken along.
    Joined {
        /// The lists.
        run: Run,
        /// Where each part after the first begins.
        parts: Vec<usize>,
        /// The signals taken along.
        signals: Vec<(FenceHold, u64)>,
        /// The other queues whose submissions were taken along, by
        /// address.
        others: Vec<usize>,
    },
    /// A signal of a fence to a value.
    Signal {
        /// The fence.
        fence: FenceHold,
        /// The value.
        value: u64,
    },
    /// Page mappings to make.
    Map(Mapping),
    /// A present for the output.
    Present(Present),
    /// A submission whose lists' calls are still being applied, which
    /// becomes its runs and waits once they are.
    Lists {
        /// What its lists give.
        gathering: Gathering,
        /// When it was put in.
        put: Instant,
    },
}

/// What a job stands at.
#[derive(Debug, Clone)]
pub enum Stand {
    /// A fence reaching a value.
    Fence(FenceHold, u64),
    /// Memory holding a value that meets a wait, at the game's queue at
    /// the address given.
    Memory(ValueWait, usize),
    /// A submission's lists giving what they give.
    Lists(Arc<Gathered>),
}

impl LineJob {
    /// A job of the queue at `queue`; a run's lists are noted as sent on
    /// that queue, for the card's time by queue, before any other queue's
    /// submission joins them.
    fn new(queue: usize, mut work: Work) -> Self {
        if let Work::Run(run) = &mut work {
            run.sent_on(queue);
        }
        Self {
            queue,
            work,
            entered: Instant::now(),
        }
    }
}

impl Work {
    /// For a wait, when it began holding its queue: when it was put in,
    /// or when the queue's last job before it was done, `last`, if that
    /// came later; none for anything else.
    fn holding_since(&self, last: Option<Instant>) -> Option<Instant> {
        match self {
            Self::Fence { put, .. } | Self::Memory { put, .. } => {
                Some(last.map_or(*put, |last| last.max(*put)))
            }
            Self::Run(_)
            | Self::Joined { .. }
            | Self::Signal { .. }
            | Self::Map(_)
            | Self::Present(_)
            | Self::Lists { .. } => None,
        }
    }

    /// What the line's thread spends on it is counted as, apart from its
    /// working time as a whole: none for waits and placeholders.
    const fn kind_of_work(&self) -> Option<Count> {
        match self {
            Self::Run(_) | Self::Joined { .. } => Some(Count::OnRuns),
            Self::Present(_) => Some(Count::OnPresents),
            Self::Map(_) => Some(Count::OnMaps),
            Self::Signal { .. } => Some(Count::OnSignals),
            Self::Fence { .. } | Self::Memory { .. } | Self::Lists { .. } => None,
        }
    }

    /// Whether `next`, the following work of the same queue or the first
    /// entry of another, may be taken along into this submission, spec
    /// 03's joined parts, at most `most` parts and `most_lists` lists: a
    /// memory wait this one's lists meet once they have run, or memory and
    /// flights meet already; a fence wait met already or by a signal taken
    /// along; a signal; a submission this one may be prepared with, their
    /// ray-tracing structure work within the cap of its pacing,
    /// `crate::list::pacing`. Nothing for anything else.
    fn takes(&self, next: &Self, (most, most_lists): (usize, usize)) -> bool {
        let (run, parts, signals): (&Run, usize, &[(FenceHold, u64)]) = match self {
            Self::Run(run) => (run, 0, &[]),
            Self::Joined {
                run,
                parts,
                signals,
                ..
            } => (run, parts.len(), signals),
            _ => return false,
        };
        match next {
            Self::Memory { wait, .. } => run.meets_behind(wait),
            Self::Fence { fence, value, .. } => {
                fence.value() >= *value
                    || signals
                        .iter()
                        .any(|(held, to)| held.at() == fence.at() && to >= value)
            }
            Self::Signal { .. } => true,
            Self::Run(more) => {
                parts + 1 < most
                    && run.order.len() + more.order.len() <= most_lists
                    && run.joins(more)
                    && crate::list::pacing::joins(run.structure_work(), more.structure_work())
            }
            Self::Joined { .. } | Self::Map(_) | Self::Present(_) | Self::Lists { .. } => false,
        }
    }
}

/// How many of one queue's submissions are prepared as one at most, and
/// the most lists they hold: none joined unless flights are on, nor while
/// a take of scratch descriptor slots waits for slots to come back, as
/// each submission prepared then goes to the card on its own at once, its
/// lists' slots with it.
fn joins() -> (usize, usize) {
    if !crate::list::flights::on() || crate::descriptor::scratch::starving() {
        return (1, 1);
    }
    let read = |number: &Number, unset: usize| {
        number
            .get()
            .and_then(|asked| usize::try_from(asked).ok())
            .unwrap_or(unset)
            .max(1)
    };
    (
        read(&JOIN_PARTS, JOIN_PARTS_DEFAULT),
        read(&JOIN_LISTS, JOIN_LISTS_DEFAULT),
    )
}

/// The jobs of a submission to the queue at `queue` made of `run`, the
/// lists before the first one cut at a wait, and `parts`, the rest part by
/// part, each behind its waits, which were put in at `put`; the uploads
/// each run's lists ask handed to be read ahead of its lead-ins, and the
/// runs taken as one for the textures read back behind them
/// ([`handoff::read_backs_together`]).
fn jobs_of(
    queue: usize,
    (mut run, mut parts): (Run, Vec<(Vec<ValueWait>, Run)>),
    put: Instant,
) -> Vec<LineJob> {
    handoff::read_backs_together(
        std::iter::once(&mut run).chain(parts.iter_mut().map(|(_, part)| part)),
    );
    let mut jobs = Vec::new();
    if !run.is_empty() {
        run.read_uploads_ahead();
        jobs.push(LineJob::new(queue, Work::Run(run)));
    }
    for (waits, run) in parts {
        let waiting = waits
            .into_iter()
            .map(|wait| LineJob::new(queue, Work::Memory { wait, put }));
        jobs.extend(waiting);
        if !run.is_empty() {
            run.read_uploads_ahead();
            jobs.push(LineJob::new(queue, Work::Run(run)));
        }
    }
    jobs
}

impl LineWork for LineJob {
    type Condition = Stand;

    fn condition(&self) -> Option<Stand> {
        match &self.work {
            Work::Fence { fence, value, .. } => Some(Stand::Fence(fence.clone(), *value)),
            Work::Memory { wait, .. } => Some(Stand::Memory(*wait, self.queue)),
            Work::Lists { gathering, .. } => Some(Stand::Lists(Arc::clone(&gathering.gathered))),
            Work::Run(_)
            | Work::Joined { .. }
            | Work::Signal { .. }
            | Work::Map(_)
            | Work::Present(_) => None,
        }
    }

    fn is_met(condition: &Stand) -> bool {
        match condition {
            Stand::Fence(fence, value) => fence.value() >= *value,
            Stand::Memory(wait, queue) => {
                if wait.met() {
                    return true;
                }
                if !wait.met_or_ahead() {
                    return false;
                }
                if let Some(number) = crate::list::flights::meeting(wait) {
                    crate::list::beside::passed(*queue, number);
                }
                true
            }
            Stand::Lists(gathered) => gathered.done(),
        }
    }

    fn parks_at(condition: &Stand) -> Park {
        match condition {
            Stand::Fence(..) => Park::Fence,
            Stand::Memory(wait, _) if crate::list::flights::waits_for_landing(wait) => {
                Park::Landing
            }
            Stand::Memory(..) => Park::Writer,
            Stand::Lists(_) => Park::Gathering,
        }
    }

    fn lands(condition: &Stand) -> bool {
        match condition {
            Stand::Memory(wait, _) => crate::list::flights::waits_for_landing(wait),
            Stand::Fence(fence, value) => crate::list::flights::signals_reach(fence.at(), *value),
            Stand::Lists(_) => false,
        }
    }

    fn brings(&self, condition: &Stand) -> bool {
        match (&self.work, condition) {
            (Work::Run(run) | Work::Joined { run, .. }, Stand::Memory(wait, _)) => run.writes(wait),
            (Work::Lists { gathering, .. }, Stand::Memory(wait, _)) => {
                gathering.gathered.writes(wait)
            }
            (Work::Signal { fence, value }, Stand::Fence(stood, least)) => {
                fence.at() == stood.at() && value >= least
            }
            (Work::Joined { signals, .. }, Stand::Fence(stood, least)) => signals
                .iter()
                .any(|(fence, value)| fence.at() == stood.at() && value >= least),
            _ => false,
        }
    }

    fn is_present(&self) -> bool {
        matches!(self.work, Work::Present(_))
    }

    fn is_submission(&self) -> bool {
        matches!(
            self.work,
            Work::Run(_) | Work::Joined { .. } | Work::Lists { .. }
        )
    }

    fn take_along(&mut self, mut next: Self) -> Result<bool, Self> {
        let most = joins();
        let across = next.queue != self.queue;
        let alike = crate::host::made().is_none_or(|host| {
            crate::list::beside::queue_for(host, next.queue)
                == crate::list::beside::queue_for(host, self.queue)
        });
        let allowed = !across || (across_on() && alike && matches!(next.work, Work::Run(_)));
        if most.0 < 2 || !allowed || !self.work.takes(&next.work, most) {
            return Err(next);
        }
        next.taken_out();
        if matches!(self.work, Work::Run(_)) {
            let placeholder = Work::Joined {
                run: Run::default(),
                parts: Vec::new(),
                signals: Vec::new(),
                others: Vec::new(),
            };
            if let Work::Run(run) = std::mem::replace(&mut self.work, placeholder) {
                self.work = Work::Joined {
                    run,
                    parts: Vec::new(),
                    signals: Vec::new(),
                    others: Vec::new(),
                };
            }
        }
        let Work::Joined {
            run,
            parts,
            signals,
            others,
        } = &mut self.work
        else {
            return Err(next);
        };
        match next.work {
            Work::Run(more) => {
                parts.push(run.join(more));
                tally(Count::Joined, 1);
                if across {
                    tally(Count::Across, 1);
                    if !others.contains(&next.queue) {
                        others.push(next.queue);
                    }
                }
                Ok(true)
            }
            Work::Signal { fence, value } => {
                signals.push((fence, value));
                Ok(false)
            }
            Work::Fence { .. } | Work::Memory { .. } => Ok(false),
            work => Err(Self::new(next.queue, work)),
        }
    }

    fn joins_queues(&self) -> bool {
        across_on() && joins().0 > 1 && matches!(self.work, Work::Run(_) | Work::Joined { .. })
    }

    fn is_placeholder(&self) -> bool {
        matches!(self.work, Work::Lists { .. })
    }

    fn mark_now() -> u64 {
        crate::descriptor::aside::round_after_now()
    }

    fn mark_later() -> u64 {
        crate::descriptor::aside::round_after_now()
    }

    fn raises(&self) -> bool {
        match &self.work {
            Work::Memory { wait, .. } => !crate::descriptor::aside::marks_on() || wait.met(),
            _ => true,
        }
    }

    fn marked(&mut self, mark: u64) {
        handoff::give_mark(mark);
    }

    fn taken_out(&mut self) {
        match &mut self.work {
            Work::Fence { .. } | Work::Memory { .. } => crate::list::ahead::wait_went(self.queue),
            Work::Run(run) => run.waits_went(crate::list::ahead::went(self.queue)),
            Work::Joined { .. }
            | Work::Signal { .. }
            | Work::Map(_)
            | Work::Present(_)
            | Work::Lists { .. } => {}
        }
    }

    fn expand(self) -> Vec<Self> {
        let Self {
            queue,
            work,
            entered,
        } = self;
        let Work::Lists { gathering, put } = work else {
            return vec![Self {
                queue,
                work,
                entered,
            }];
        };
        note_gathered(&gathering.gathered, put);
        let jobs = jobs_of(queue, gathering.runs(), put);
        let runs = jobs.iter().filter(|job| job.is_submission()).count();
        let runs = u64::try_from(runs).unwrap_or(u64::MAX);
        UNDONE.fetch_add(runs, Ordering::AcqRel);
        UNDONE.fetch_sub(1, Ordering::AcqRel);
        tally(Count::Submissions, runs);
        jobs
    }

    fn wait_until_free(condition: &Stand) {
        if let Stand::Lists(gathered) = condition {
            gathered.wait();
        }
    }

    fn run(self, forced: bool) {
        if let Work::Lists { gathering, .. } = &self.work {
            gathering.gathered.wait();
            for job in self.expand() {
                job.run(forced);
            }
            return;
        }
        let began = Instant::now();
        let Self {
            queue,
            work,
            entered,
        } = self;
        let holding = work.holding_since(last_done(queue));
        if forced {
            passed_by_force(
                &work,
                holding.map(|since| began.saturating_duration_since(since)),
            );
        }
        let kind = work.kind_of_work();
        match work {
            Work::Fence { .. } => count_wait(FENCES_RUN),
            Work::Memory { .. } => count_wait(MEMORY_RUN),
            Work::Lists { .. } => {}
            Work::Run(run) => {
                if let Some(host) = crate::host::made() {
                    let which = crate::list::beside::queue_for(host, queue);
                    crate::list::beside::routed(queue, which, || run.run(host));
                }
                UNDONE.fetch_sub(1, Ordering::AcqRel);
            }
            Work::Joined {
                run,
                parts,
                signals,
                others,
            } => {
                if let Some(host) = crate::host::made() {
                    let which = crate::list::beside::queue_for(host, queue);
                    crate::list::beside::routed(queue, which, || run.run_parts(host, &parts));
                }
                if !parts.is_empty() {
                    tally(Count::Groups, 1);
                }
                let joined = u64::try_from(parts.len()).unwrap_or(u64::MAX);
                UNDONE.fetch_sub(joined.saturating_add(1), Ordering::AcqRel);
                for (held, value) in signals {
                    unsafe { fence::set(held.at(), value) };
                }
                let done = Instant::now();
                for other in others {
                    note_done(other, done);
                }
            }
            Work::Signal { fence: held, value } => unsafe { fence::set(held.at(), value) },
            Work::Map(mapping) => mapping.map(),
            Work::Present(given) => {
                crate::list::flights::settle_for_present();
                crate::list::flights::mark_present(entered);
                super::show(&given);
                UNDONE.fetch_sub(1, Ordering::AcqRel);
            }
        }
        let done = Instant::now();
        if let Some(since) = holding {
            costs::add(Cost::SignalHold, done.saturating_duration_since(since), 0);
        }
        note_done(queue, done);
        tally_since(Count::Working, began);
        if let Some(kind) = kind {
            tally_since(kind, began);
        }
        crate::output::frame_records::add(
            crate::output::frame_records::Event::Line,
            began.elapsed(),
        );
    }
}

/// Adds `amount` to what the line counted of `kind`.
fn tally(kind: Count, amount: u64) {
    if amount != 0 {
        COUNTED[kind as usize].fetch_add(amount, Ordering::Relaxed);
    }
}

/// Adds the microseconds since `since` to what the line counted of `kind`.
fn tally_since(kind: Count, since: Instant) {
    tally(
        kind,
        u64::try_from(since.elapsed().as_micros()).unwrap_or(u64::MAX),
    );
}

/// Counts a submission put into the line at `put` whose lists, `gathered`,
/// all gave what they give, as the line turns it into its parts now: the
/// time from the put to the last list given, the longest of them, and the
/// time since; nothing for one not done.
fn note_gathered(gathered: &Gathered, put: Instant) {
    let Some(done) = gathered.done_at() else {
        return;
    };
    let micros =
        |elapsed: std::time::Duration| u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
    let took = micros(done.saturating_duration_since(put));
    tally(Count::Gathered, 1);
    tally(Count::Gathering, took);
    COUNTED[Count::GatheringLongest as usize].fetch_max(took, Ordering::Relaxed);
    tally(Count::GatheredWaiting, micros(done.elapsed()));
}

/// The queues' last jobs done, locked.
fn done() -> MutexGuard<'static, Vec<(usize, Instant)>> {
    DONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// When the last job of the queue at `queue` was done; none before its
/// first.
fn last_done(queue: usize) -> Option<Instant> {
    done()
        .iter()
        .find(|&&(owner, _)| owner == queue)
        .map(|&(_, at)| at)
}

/// Notes that a job of the queue at `queue` was done at `at`.
fn note_done(queue: usize, at: Instant) {
    let mut done = done();
    match done.iter_mut().find(|(owner, _)| *owner == queue) {
        Some((_, last)) => *last = at,
        None => done.push((queue, at)),
    }
}

/// Forgets the queue at `queue`, let go.
pub(crate) fn forget(queue: usize) {
    done().retain(|&(owner, _)| owner != queue);
}

/// Counts a wait passed by force at a present and says so, the first 16
/// times and then at powers of two: for a fence, the value it wanted and
/// the one it had reached; for memory, where it looked, the value it
/// wanted and the value there; for both, how long it had held its queue,
/// `held`.
fn passed_by_force(work: &Work, held: Option<std::time::Duration>) {
    tally(Count::Passed, 1);
    let forced = FORCED_TOLD.fetch_add(1, Ordering::Relaxed) + 1;
    if forced > FORCED_TOLD_ALWAYS && !forced.is_power_of_two() {
        return;
    }
    let held_ms = held.map_or(0.0, |held| held.as_secs_f64() * 1_000.0);
    match work {
        Work::Fence { fence, value, .. } => {
            let reached = fence.value();
            tracing::warn!(target: "d3d12", forced, wanted = value, reached, queue_held_ms = format_args!("{held_ms:.1}"), "the line passed a queue's wait at a present: nothing had brought its fence to the value");
        }
        Work::Memory { wait, .. } => {
            let there = wait
                .value_now()
                .map_or_else(|| String::from("unreadable"), |value| value.to_string());
            tracing::warn!(target: "d3d12", forced, address = format_args!("{:#x}", wait.address), wanted = wait.reference, %there, queue_held_ms = format_args!("{held_ms:.1}"), "the line passed a queue's wait at a present: memory never held the value");
        }
        Work::Run(_)
        | Work::Joined { .. }
        | Work::Signal { .. }
        | Work::Map(_)
        | Work::Present(_)
        | Work::Lists { .. } => {}
    }
}

/// The most submissions and presents in the line when a submission
/// returns, at least 1.
fn most_submissions() -> usize {
    DEPTH
        .get()
        .and_then(|most| usize::try_from(most).ok())
        .unwrap_or(DEPTH_DEFAULT)
        .max(1)
}

/// The most presents in the line when a present returns.
fn most_presents() -> usize {
    FRAMES
        .get()
        .and_then(|most| usize::try_from(most).ok())
        .unwrap_or(FRAMES_DEFAULT)
}

/// Whether a queue made now puts its work into the line:
/// `RAVANA_SUBMIT_LINE` not 0, waits honoured and cut at, and the line's
/// thread running, started the first time. The crate's own tests leave
/// it off unless a test asks for it, as their queues expect their work
/// done when the call returns.
pub(crate) fn wanted() -> bool {
    !cfg!(test) && LINE_ON.on() && fallback::cuts_at_waits() && line().is_some()
}

/// The line, its thread started the first time, patient as
/// `RAVANA_WAIT_FORCE_MS` says; none when the thread cannot start.
pub(crate) fn line() -> Option<&'static SubmitLine<LineJob>> {
    let line = LINE.get_or_init(|| {
        SubmitLine::new(super::forces())
            .patient(patience())
            .measured(gaps_on())
    });
    SERVED.get_or_init(|| start(line)).then_some(line)
}

/// Whether the line's thread runs and has work it can do without waiting
/// for anything more, which sends submissions, their lists' scratch slots
/// with them, to the card.
pub fn line_busy() -> bool {
    running().is_some_and(SubmitLine::busy)
}

/// Notes, while the line's gaps are counted, that the card has run every
/// flight sent to it, as the relay takes the last in the air: a gap opens
/// until the next lists are sent. An estimate: the relay sees it late by
/// its own wake, and with submissions sent apart a flight published and
/// not sent yet hides the gap before its send.
pub(crate) fn card_idle() {
    if let Some(line) = running() {
        line.card_idle();
    }
}

/// Notes, while the line's gaps are counted, that lists went to the card,
/// which ends its gap.
pub(crate) fn card_fed() {
    if let Some(line) = running() {
        line.card_fed();
    }
}

/// The line, when its thread runs; never starts it.
fn running() -> Option<&'static SubmitLine<LineJob>> {
    if SERVED.get() == Some(&true) {
        LINE.get()
    } else {
        None
    }
}

/// Starts the line's thread on `line`: whether it runs, said with the
/// line's bounds and its line given to the meter, or warned of when
/// Windows refuses the thread.
fn start(line: &'static SubmitLine<LineJob>) -> bool {
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana-line"))
        .spawn(move || serve(line));
    match spawned {
        Ok(_) => {
            crate::output::meter::add_speaker(speak);
            tracing::info!(target: "d3d12", submissions = most_submissions(), presents = most_presents(), "the title's queues put their work into the submission line, which a thread of Ravana's serves");
            true
        }
        Err(error) => {
            tracing::warn!(target: "d3d12", %error, "the submission line has no thread: the title's threads run their queue work themselves");
            false
        }
    }
}

/// The line's thread: placed, then serving `line` for ever; a panic in it
/// ends the run, as nothing would do the title's work after it.
fn serve(line: &'static SubmitLine<LineJob>) {
    ravana_watch::place_line();
    LINE_THREAD.store(ravana_sys::cpu::current_thread_id(), Ordering::Relaxed);
    if let Ok(clock) = ravana_sys::cpu::ThreadClock::current() {
        LINE_SPENT.store(clock.spent().unwrap_or(0), Ordering::Relaxed);
        let _ = LINE_CLOCK.set(clock);
    }
    if catch_unwind(AssertUnwindSafe(|| serve_for_ever(line))).is_err() {
        crate::failure::fail("the thread serving the submission line panicked");
    }
}

/// Serves `line` on the calling thread for ever.
fn serve_for_ever(line: &SubmitLine<LineJob>) {
    line.serve();
}

/// Puts the submission of `titles` to the queue at `queue` into the line,
/// their PC sides taken from the title's lists now and `host`'s fresh ones
/// left in their place: the lists before the first one cut at a wait as
/// one run, the rest part by part, each part behind the memory waits
/// gathered before it, every side given the write log's stamp of the
/// submit and a run with no parts asked ahead (`crate::list::ahead`); then
/// waits for room. The first 8 submissions put in parts are logged.
pub(crate) fn submit(queue: usize, titles: &[&List], host: &Host) {
    let Some(line) = line() else {
        return;
    };
    let stamp = crate::list::ahead::submitted();
    let first = titles
        .iter()
        .position(|list| handoff::is_cut(list))
        .unwrap_or(titles.len());
    let put = Instant::now();
    let mut run = if first > 0 {
        handoff::whole(&titles[..first], host)
    } else {
        Run::default()
    };
    let mut parts = if first < titles.len() {
        handoff::in_parts(&titles[first..], host)
    } else {
        Vec::new()
    };
    crate::list::ahead::given(stamp, &mut run, &mut parts);
    if !parts.is_empty() && PARTS_LOGGED.fetch_add(1, Ordering::Relaxed) < PARTS_TOLD {
        let waits: usize = parts.iter().map(|(waits, _)| waits.len()).sum();
        tracing::debug!(target: "d3d12", lists = titles.len() - first, parts = parts.len(), waits, "a submission goes into the line part by part");
    }
    let jobs = jobs_of(queue, (run, parts), put);
    if jobs.is_empty() {
        return;
    }
    let runs = jobs.iter().filter(|job| job.is_submission()).count();
    let runs = u64::try_from(runs).unwrap_or(u64::MAX);
    let before = UNDONE.fetch_add(runs, Ordering::AcqRel);
    tally(Count::Submissions, runs);
    tally(Count::Depth, before);
    COUNTED[Count::Deepest as usize].fetch_max(before + runs, Ordering::Relaxed);
    line.put(queue, jobs);
    room(line, before + runs);
}

/// Puts into the line, for the queue at `queue`, a submission of the
/// lists at `lists`, by address, whose calls are written down: each list's
/// stream gives its PC side once the calls before are applied, on `host`,
/// given the write log's stamp of the submit, and the line holds the
/// submission until every one has, counted as one submission until then,
/// the last asking ahead what they refresh; then waits for room as
/// [`submit`] does.
///
/// # Safety
///
/// Each of `lists` is a live list.
pub(crate) unsafe fn submit_written(queue: usize, lists: &[usize], host: &'static Host) {
    let Some(line) = line() else {
        return;
    };
    let stamp = crate::list::ahead::submitted();
    let gathering = unsafe { handoff::gather(lists, host, stamp) };
    let put = Instant::now();
    let before = UNDONE.fetch_add(1, Ordering::AcqRel);
    tally(Count::Depth, before);
    COUNTED[Count::Deepest as usize].fetch_max(before + 1, Ordering::Relaxed);
    line.put(
        queue,
        vec![LineJob::new(queue, Work::Lists { gathering, put })],
    );
    room(line, before + 1);
}

/// Waits for room once `queued` submissions and presents are in the line,
/// more than [`most_submissions`]: until no more submissions than that
/// are in it, or all it holds stands at something; the wait counted.
fn room(line: &SubmitLine<LineJob>, queued: u64) {
    let most = most_submissions();
    if queued <= u64::try_from(most).unwrap_or(u64::MAX) {
        return;
    }
    let began = Instant::now();
    line.wait_for_room(most);
    tally_since(Count::Room, began);
}

/// Puts a signal of the fence at `fence` to `value` behind what the queue
/// at `queue` has in the line, or sets the fence at once when the queue
/// has nothing there; the line looks again either way.
///
/// # Safety
///
/// `fence` is a live fence.
pub(crate) unsafe fn signal(queue: usize, fence: *mut c_void, value: u64) {
    let Some(line) = line() else {
        unsafe { fence::set(fence, value) };
        return;
    };
    let held = unsafe { FenceHold::take(fence) };
    let job = LineJob::new(queue, Work::Signal { fence: held, value });
    line.put_behind(queue, job, false, || unsafe { fence::set(fence, value) });
}

/// Puts a wait for the fence at `fence` to reach `value` behind what the
/// queue at `queue` has in the line, keeping its place; a value reached
/// already, with nothing of the queue's in the line, is nothing. Whether
/// the wait went in.
///
/// # Safety
///
/// `fence` is a live fence.
pub(crate) unsafe fn wait(queue: usize, fence: *mut c_void, value: u64) -> bool {
    let Some(line) = line() else {
        return false;
    };
    let held = unsafe { FenceHold::take(fence) };
    let always = held.value() < value;
    let put = Instant::now();
    let job = LineJob::new(
        queue,
        Work::Fence {
            fence: held,
            value,
            put,
        },
    );
    let mut passed = false;
    line.put_behind(queue, job, always, || passed = true);
    if !passed {
        count_wait(FENCES_PUT);
    }
    !passed
}

/// Puts the page mappings `mapping` of the queue at `queue` behind what
/// the queue has in the line, keeping its place; gives them back when the
/// queue has nothing there, or there is no line, to be made at once.
pub(crate) fn map(queue: usize, mapping: Mapping) -> Option<Mapping> {
    let Some(line) = line() else {
        return Some(mapping);
    };
    line.put_behind_or_back(queue, mapping, |mapping| {
        LineJob::new(queue, Work::Map(mapping))
    })
}

/// Puts the present `given`, of the queue at `queue`, into the line behind
/// everything given before it, in every queue, then waits until no more
/// than [`most_presents`] presents are in the line, the wait counted.
pub(crate) fn present(queue: usize, given: Present) {
    let Some(line) = line() else {
        super::show(&given);
        return;
    };
    UNDONE.fetch_add(1, Ordering::AcqRel);
    tally(Count::Presents, 1);
    line.put(queue, vec![LineJob::new(queue, Work::Present(given))]);
    let began = Instant::now();
    line.wait_for_presents(most_presents());
    tally_since(Count::AtPresents, began);
    ravana_core::held::since(ravana_core::held::Held::PresentWaits, began);
}

/// Has the line looked at again, when its thread runs: a fence or a value
/// its waits stand at may have moved, or a submission's lists may have
/// given what they give.
pub(crate) fn wake() {
    if let Some(line) = running() {
        line.wake();
    }
}

/// Has the line looked at again, when its thread runs, as [`wake`] does,
/// unless its lock is held, which this never waits for: whether it was
/// asked, or there is no line to ask.
pub(crate) fn try_wake() -> bool {
    running().is_none_or(SubmitLine::try_wake)
}

/// Waits, when the line's thread runs, until everything free in the line
/// has been done, the wait counted; at once on the line's own thread and
/// those it waits for.
pub(crate) fn drain() {
    let Some(line) = running() else {
        return;
    };
    if !drains_here() {
        return;
    }
    let began = Instant::now();
    line.drain();
    tally_since(Count::Draining, began);
    tally(Count::Drains, 1);
}

/// Tells a meter second of the line, a frame over its `frames`: what went
/// through the line, as [`speak_counts`] says, and with `RAVANA_LINE_GAPS`
/// where its thread waited, as [`speak_second`] says.
fn speak(frames: u64, _long: bool) {
    let counted = COUNTED
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    speak_second(&counted, running(), frames);
}

/// Tells a second of the line, a frame over `frames`: `counted`, its
/// counts, when they counted anything, as [`speak_counts`] says, and while
/// the gaps of `line`, the line when its thread runs, are counted, those,
/// taken, whatever `counted` holds, so a second its thread spent parked
/// with nothing else counted is told too, as [`speak_gaps`] says: the gaps
/// told.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's frames are far below 2^52"
)]
fn speak_second(
    counted: &[u64; COUNTS],
    line: Option<&SubmitLine<LineJob>>,
    frames: u64,
) -> Option<GapCounts> {
    let frames = frames.max(1) as f64;
    if counted.iter().any(|&count| count > 0) {
        speak_counts(counted, frames);
    }
    let gaps = line
        .filter(|line| line.gaps_on())
        .map(SubmitLine::take_gaps)?;
    speak_gaps(&gaps, frames);
    Some(gaps)
}

/// Tells, a frame over `frames`, what went through the line, from
/// `counted`: submissions and presents put in, the line's depth at each
/// put on average and at its most, the time its thread worked, the
/// processor time it had meanwhile (`on_processor_ms`: worked less this is
/// time it was ready but not running), and of the worked time the time on
/// submissions, presents, page mappings and fences, the time the title's
/// threads waited for room, at presents and in drains, the drains, the
/// waits passed at presents, and the submissions prepared alone, those
/// others were joined to and those joined to them, of those the ones of
/// another queue than their group's first, the depth and the times handed
/// to Ravana's extended figures while they show. It also logs the time
/// spent inside `ExecuteCommandLists`, and of the submissions whose lists'
/// calls were applied after they were put, those turned into their parts,
/// with the time from the put to the last list given on average and at the
/// longest, and the time from that to their turn on average.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts and microseconds are far below 2^52"
)]
fn speak_counts(counted: &[u64; COUNTS], frames: f64) {
    let of = |kind: Count| counted[kind as usize];
    let per = |kind: Count| of(kind) as f64 / frames;
    let ms = |kind: Count| of(kind) as f64 / 1_000.0 / frames;
    let depth = of(Count::Depth) as f64 / of(Count::Submissions).max(1) as f64;
    let gathered = of(Count::Gathered).max(1) as f64;
    let on_processor = LINE_CLOCK
        .get()
        .and_then(ravana_sys::cpu::ThreadClock::spent)
        .map_or(0.0, |spent| {
            processor_ms(spent, LINE_SPENT.swap(spent, Ordering::Relaxed), frames)
        });
    let gathering = (
        of(Count::Gathering) as f64 / 1_000.0 / gathered,
        of(Count::GatheringLongest) as f64 / 1_000.0,
    );
    crate::output::overlay::line_second(
        (depth, of(Count::Deepest)),
        (ms(Count::Working), on_processor),
        ms(Count::Room),
        [
            ms(Count::OnRuns),
            ms(Count::OnPresents),
            ms(Count::OnMaps),
            ms(Count::OnSignals),
        ],
    );
    tracing::info!(
        target: "d3d12",
        submissions = format_args!("{:.1}", per(Count::Submissions)),
        presents = format_args!("{:.1}", per(Count::Presents)),
        depth = format_args!("{depth:.1}"),
        deepest = of(Count::Deepest),
        working_ms = format_args!("{:.1}", ms(Count::Working)),
        on_processor_ms = format_args!("{on_processor:.1}"),
        on_runs_ms = format_args!("{:.1}", ms(Count::OnRuns)),
        on_presents_ms = format_args!("{:.1}", ms(Count::OnPresents)),
        on_maps_ms = format_args!("{:.1}", ms(Count::OnMaps)),
        on_signals_ms = format_args!("{:.2}", ms(Count::OnSignals)),
        room_ms = format_args!("{:.1}", ms(Count::Room)),
        at_presents_ms = format_args!("{:.1}", ms(Count::AtPresents)),
        drains_ms = format_args!("{:.1}", ms(Count::Draining)),
        drains = format_args!("{:.1}", per(Count::Drains)),
        passed = format_args!("{:.2}", per(Count::Passed)),
        alone = format_args!(
            "{:.1}",
            of(Count::Submissions)
                .saturating_sub(of(Count::Joined))
                .saturating_sub(of(Count::Groups)) as f64
                / frames
        ),
        groups = format_args!("{:.1}", per(Count::Groups)),
        joined = format_args!("{:.1}", per(Count::Joined)),
        across = format_args!("{:.1}", per(Count::Across)),
        queue_calls = format_args!("{:.1}", per(Count::QueueCalls)),
        execute_ms = format_args!("{:.2}", ms(Count::Executing)),
        gathered = format_args!("{:.1}", per(Count::Gathered)),
        gathering_ms = format_args!("{:.2}", gathering.0),
        gathering_longest_ms = format_args!("{:.2}", gathering.1),
        gathered_waiting_ms = format_args!("{:.2}", of(Count::GatheredWaiting) as f64 / 1_000.0 / gathered),
        "the submission line, a frame; of the submissions whose lists' calls were applied after they were put, those turned into their parts, the milliseconds from the put to the last list given on average and at the longest, and from that to their turn on average"
    );
}

/// Tells, a frame over `frames`, where the line's thread spent its time
/// and the card's gaps between flights fell, from `gaps`: the thread's
/// milliseconds by what it did, parked by reason among it, the card's gaps
/// with their milliseconds, the longest, and their milliseconds by what
/// the thread did in them, the waits that ran out their relook and the
/// looks after them that found work, the wakes of the parked thread by an
/// ask with their milliseconds from the ask to the end of the wait on
/// average and at the longest, and the title's fence waits put into the
/// line and the fence and memory waits run as first entries of their
/// queues; then the mixed parks split by what their queues' first entries
/// stood at, the entries counted and the milliseconds under each, on the
/// line and in the card's gaps, and the line's stands by what freed them,
/// counted, with their milliseconds on the line and in the card's gaps;
/// the card's gaps and what freed them handed to the panels too.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts and microseconds are far below 2^52"
)]
fn speak_gaps(gaps: &GapCounts, frames: f64) {
    let [fences_put, fences_run, memory_run] = WAITS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let millis = |micros: u64| micros as f64 / 1_000.0 / frames;
    let split = |bins: &[u64; DOINGS]| {
        bins.iter()
            .enumerate()
            .filter(|&(_, &micros)| micros > 0)
            .map(|(slot, &micros)| format!("{} {:.2}", Doing::word(slot), millis(micros)))
            .collect::<Vec<String>>()
            .join(", ")
    };
    let named = |bins: &[u64], told: &dyn Fn(u64) -> String| {
        bins.iter()
            .enumerate()
            .filter(|&(_, &count)| count > 0)
            .map(|(slot, &count)| format!("{} {}", Standing::freed_word(slot), told(count)))
            .collect::<Vec<String>>()
            .join(", ")
    };
    let in_ms = |micros: u64| format!("{:.2}", millis(micros));
    let per = |count: u64| format!("{:.1}", count as f64 / frames);
    let woken = gaps.woken as f64 / 1_000.0 / gaps.wakes.max(1) as f64;
    let card_gap_ms = millis(gaps.card.iter().sum());
    crate::output::overlay::gaps_second(
        (card_gap_ms, gaps.longest as f64 / 1_000.0),
        gaps.freed.map(millis),
        gaps.freed_card.map(millis),
        gaps.mixed.map(millis),
    );
    tracing::info!(
        target: "d3d12",
        line_ms = %split(&gaps.line),
        card_gaps = per(gaps.gaps),
        card_gap_ms = format_args!("{card_gap_ms:.2}"),
        card_gap_longest_ms = format_args!("{:.2}", gaps.longest as f64 / 1_000.0),
        card_gap_line_ms = %split(&gaps.card),
        relooks = per(gaps.relooks),
        relooks_found = per(gaps.relooks_found),
        wakes = per(gaps.wakes),
        woken_ms = format_args!("{woken:.2}"),
        woken_longest_ms = format_args!("{:.2}", gaps.woken_longest as f64 / 1_000.0),
        fences_put = per(fences_put),
        fences_run = per(fences_run),
        memory_run = per(memory_run),
        mixed_heads = %named(&gaps.mixed_heads, &per),
        mixed_ms = %named(&gaps.mixed, &in_ms),
        card_gap_mixed_ms = %named(&gaps.mixed_card, &in_ms),
        freed = %named(&gaps.freed_count, &per),
        freed_ms = %named(&gaps.freed, &in_ms),
        card_gap_freed_ms = %named(&gaps.freed_card, &in_ms),
        "where the line's thread spent its time and the card's gaps between flights fell, a frame (RAVANA_LINE_GAPS): the thread's milliseconds by what it did, the card's gaps from the relay's take of the last flight in the air to the next lists sent (an estimate), their milliseconds, the longest and their milliseconds by what the thread did in them, relooks and those whose look found work, wakes by an ask with the time to the end of the wait on average and at the longest, the title's fence waits put into the line and the fence and memory waits run first of their queues; the mixed parks by what their queues' first entries stood at (gathering: lists still applied; unsent: a memory wait whose writer is another queue's submission in the line, not sent; ungathered: one no submission writes while another queue's lists are still applied; landing: one only a flight's landing meets; unseen: one nothing in the line or the air writes, the processor's or work not given yet; fence), the entries counted and their milliseconds on the line and in the card's gaps, a park under each of its entries'; and the line's stands, from its first park after work to the next work found, by what freed them (the first entry's standing, or put: new work), counted, with their milliseconds on the line and in the card's gaps"
    );
}

/// Milliseconds of processor time a frame, from a thread's time `spent`
/// now and `last` a meter second before, both in units of 100 nanoseconds,
/// over `frames` frames.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's processor time in 100 ns units is far below 2^52"
)]
fn processor_ms(spent: u64, last: u64, frames: f64) -> f64 {
    spent.saturating_sub(last) as f64 / 10_000.0 / frames.max(1.0)
}

#[cfg(test)]
mod tests;
