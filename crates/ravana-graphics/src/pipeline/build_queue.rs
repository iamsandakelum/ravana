//! The build queue and its workers, spec 09 3.7. Records wait in four
//! lists: passes over the screen a draw asked for, other records a draw
//! asked for, records started early, and early ones known to be slow. A
//! promotion from early to asked for leaves the early entry behind, to be
//! dropped when popped. A worker starts making a record only while the
//! PC's free commit has room for it beside the makings running, as
//! [`super::admission`] keeps it, and never refuses one for want of room.
//! Workers start at the first use: a general worker
//! takes a screen pass first, then a record asked for, then an early one,
//! then a slow one while fewer than a quarter of the workers make slow
//! ones; two more workers take screen passes only, so passes the title
//! runs once are not lost behind a world's worth of pipelines. General
//! workers run at the lowest priority, screen workers below normal. A
//! worker that empties the queue saves the pipeline library and the play
//! history; one that leaves records queued tries the library's save for
//! busy times, and the history is written every few seconds besides; both
//! are saved at the run's end. Starting the workers on a cold start, when
//! the history's early list is empty, gives the output the count of
//! records waiting, for the hold on a first start. A record an earlier run
//! asked for is started at its creation, and one whose making took a
//! second or more is slow, as the history says, which learns both from
//! this run. A draw waits for its pipeline within the frame's wait budget,
//! spec 09 3.8, and with `RAVANA_PIPELINE_WAIT_FIRST=1` only in the frame
//! its pipeline was first asked for in: in any later frame a draw whose
//! pipeline is still being made is dropped at once, as a pipeline a
//! frame's budget did not cover would otherwise hold the threads applying
//! list calls frame after frame. The budget is half a second a frame for
//! ordinary pipelines, compute ones among them as in the spec's run unless
//! `RAVANA_COMPUTE_WAIT_MS` gives them their own, and ten seconds for
//! passes over the screen, each wait reserving what is left of the frame's
//! so other threads of the frame do not wait as well, and none once waits
//! have held the frame 20 seconds, under the title's own 30-second
//! watchdog; a draw
//! whose pipeline is still being made when the budget runs out is dropped
//! for that frame and counted by kind, a line a second saying how many
//! when any were. With `RAVANA_PASSES_WAIT` (on unless 0) a pass over the
//! screen and a compute dispatch are never dropped so: whatever the
//! budgets, in any frame, the record goes to the front of the workers'
//! queue at once, with a worker more for the burst while every general
//! worker is busy, and the call waits for it as long as the frame's hold
//! leaves, as a pass the title runs once at a scene's start, a sky's or a
//! light's cache it then carries from frame to frame, stays wrong all run
//! when it is lost once. A record first asked for 30 seconds ago with no result
//! yet goes to the front of the list it waits in, unless a worker is
//! making it, with a worker more for the burst while every general worker
//! is busy, one that ends when no draw's record waits, four at most; its
//! calls are dropped until it is made and counted, so a list thread never
//! makes a pipeline. With `RAVANA_PIPELINE_RUSH=0` the draw asking makes it
//! on its own thread instead. A worker that takes a record made meanwhile
//! does not make it again.
//! A thread of the game's may be held until nothing is queued, for a
//! longest time, as the making of its render phases is with
//! `RAVANA_PHASES_HOLD=1`, and the records created and those started at
//! their creation are counted for it; each build is noted with the
//! library's word on it for the hold's line of what the driver built while
//! the game loaded (`super::missed`).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Number, Rule};
use ravana_sys::memory::{Tier, Tiered};

use super::host_build::{self, HostPipeline};
use super::library::Word;
use super::record::{EARLY, MAKING, NOT_QUEUED, REQUESTED, Record};
use crate::output::costs::{self, Cost};

/// The general workers asked for, 1 to 64.
static WORKERS: Number = Number::new("RAVANA_PIPELINE_WORKERS");

/// Logs every pipeline built while the game runs, a line each:
/// `RAVANA_LOG_PIPELINES=1`.
static LOG_PIPELINES: Flag = Flag::new("RAVANA_LOG_PIPELINES", Rule::OnlyIfOne);

/// General workers at the lowest priority unless `0`.
static LOWEST: Flag = Flag::new("RAVANA_PIPELINE_LOWEST", Rule::OnUnlessZero);

/// The throttle on slow pipelines unless `0`.
static SLOW: Flag = Flag::new("RAVANA_PIPELINE_SLOW", Rule::OnUnlessZero);

/// Each frame's wait for screen passes in milliseconds; 0 makes them
/// ordinary, with no screen workers.
static SCREEN_WAIT_MS: Number = Number::new("RAVANA_SCREEN_WAIT_MS");

/// Each frame's wait for ordinary pipelines in milliseconds; 0 never
/// waits.
static PIPELINE_WAIT_MS: Number = Number::new("RAVANA_PIPELINE_WAIT_MS");

/// Each frame's wait for compute pipelines in milliseconds, a budget of
/// their own; unset, they share the ordinary one, as the spec's run has
/// them; 0 never waits.
static COMPUTE_WAIT_MS: Number = Number::new("RAVANA_COMPUTE_WAIT_MS");

/// Each wait reserves all that is left of the frame's budget unless `0`.
static PIPELINE_WAIT_SHARED: Flag = Flag::new("RAVANA_PIPELINE_WAIT_SHARED", Rule::OnUnlessZero);

/// Whether a draw waits for its pipeline only in the frame the pipeline
/// was first asked for in: `RAVANA_PIPELINE_WAIT_FIRST`, only with 1.
static WAIT_FIRST: Flag = Flag::new("RAVANA_PIPELINE_WAIT_FIRST", Rule::OnlyIfOne);

/// Records draws found late go to the front of the workers' queue, their
/// calls dropped until made, unless `0`, which has the draw make them.
static RUSH: Flag = Flag::new("RAVANA_PIPELINE_RUSH", Rule::OnUnlessZero);

/// Whether passes over the screen and compute dispatches wait for their
/// pipelines within the frame's hold, at the front of the workers' queue,
/// never dropped while their budgets would: `RAVANA_PASSES_WAIT`, on
/// unless 0.
static PASSES_WAIT: Flag = Flag::new("RAVANA_PASSES_WAIT", Rule::OnUnlessZero);

/// The screen wait by default.
const SCREEN_WAIT_DEFAULT: i64 = 10_000;

/// The ordinary wait by default, spec 09 3.8: half a second a frame.
const PIPELINE_WAIT_DEFAULT: i64 = 500;

/// The longest waits hold a frame: none waits past it, under the title's
/// own 30-second watchdog.
const MOST_HELD: Duration = Duration::from_secs(20);

/// The workers that take screen passes only.
const SCREEN_WORKERS: usize = 2;

/// The queue lengths at which a drained queue says what was made.
const TOLD_PEAK: u64 = 10;

/// Host pipelines made by the workers.
static MADE: AtomicU64 = AtomicU64::new(0);

/// Records created with stages and not left out, and those of them started
/// at their creation.
static CREATED: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];

/// The step a hold looks at the queue again after.
const HOLD_STEP: Duration = Duration::from_millis(50);

/// How long after its first ask a record without a result is late.
const ASK_PATIENCE: Duration = Duration::from_secs(30);

/// The most workers for bursts of late records at once.
const BURSTS_MOST: usize = 4;

/// General workers started.
static GENERAL: AtomicUsize = AtomicUsize::new(0);

/// General workers making a record now.
static BUSY: AtomicUsize = AtomicUsize::new(0);

/// Workers for bursts running now.
static BURSTS: AtomicUsize = AtomicUsize::new(0);

/// Workers for bursts started so far, which numbers them.
static BURSTS_STARTED: AtomicU64 = AtomicU64::new(0);

/// Workers started in the places of those AMD's driver stopped, which
/// numbers them.
static REPLACED: AtomicU64 = AtomicU64::new(0);

/// Adds workers while the title is held for pipelines: unless `0`.
static HOLD_WORKERS: Flag = Flag::new("RAVANA_HOLD_WORKERS", Rule::OnUnlessZero);

/// Holds an AMD card's pipeline workers to [`AMD_MOST`]: unless `0`.
static AMD_WORKERS: Flag = Flag::new("RAVANA_AMD_WORKERS", Rule::OnUnlessZero);

/// The most workers that build pipelines at once on an AMD card, the
/// screen passes' own aside, where `RAVANA_PIPELINE_WORKERS` does not set
/// their count: its driver's compiler fails under more compiles at once.
const AMD_MOST: usize = 8;

/// Holds until built going on now.
static HOLDS: AtomicUsize = AtomicUsize::new(0);

/// Workers added for a hold of the title running now.
static HOLD_RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Workers added for holds started so far, which numbers them.
static HOLD_STARTED: AtomicU64 = AtomicU64::new(0);

/// How often a worker added for a hold that finds nothing to make looks
/// again.
const HOLD_LOOK: Duration = Duration::from_millis(20);

/// What a frame spent of a wait budget.
#[derive(Debug, Clone, Copy)]
struct Spent {
    /// The frame.
    frame: u64,
    /// The time reserved or waited in it.
    time: Duration,
}

/// What the frame spent of each kind's budget.
static SPENT: [Mutex<Spent>; 3] = [
    Mutex::new(Spent {
        frame: 0,
        time: Duration::ZERO,
    }),
    Mutex::new(Spent {
        frame: 0,
        time: Duration::ZERO,
    }),
    Mutex::new(Spent {
        frame: 0,
        time: Duration::ZERO,
    }),
];

/// The kinds of pipeline a call waits for, each with a budget of its own
/// a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A graphics pipeline that is no pass over the screen.
    Ordinary,
    /// A pass over the screen or one making the first scene's inputs.
    Screen,
    /// A compute pipeline.
    Compute,
}

impl Kind {
    /// The kind of `record`: screen passes and compute pipelines ordinary
    /// unless they have a budget of their own or passes wait.
    fn of(record: &Record) -> Self {
        let passes = PASSES_WAIT.on();
        Self::by(
            record,
            (
                screen_waits() || passes,
                COMPUTE_WAIT_MS.get().is_some() || passes,
            ),
        )
    }

    /// The kind of `record` where screen passes and compute pipelines are
    /// kinds of their own as `own_screen` and `own_compute` say.
    fn by(record: &Record, (own_screen, own_compute): (bool, bool)) -> Self {
        if record.screen() && own_screen {
            Self::Screen
        } else if own_compute
            && record
                .stages()
                .first()
                .is_some_and(|shader| shader.stage == "compute")
        {
            Self::Compute
        } else {
            Self::Ordinary
        }
    }

    /// Its place among the budgets and counts.
    const fn index(self) -> usize {
        match self {
            Self::Ordinary => 0,
            Self::Screen => 1,
            Self::Compute => 2,
        }
    }

    /// The milliseconds of its budget a frame: `set` when its switch is
    /// set, else its default.
    const fn milliseconds(self, set: Option<i64>) -> i64 {
        match (set, self) {
            (Some(set), _) => set,
            (None, Self::Ordinary | Self::Compute) => PIPELINE_WAIT_DEFAULT,
            (None, Self::Screen) => SCREEN_WAIT_DEFAULT,
        }
    }
}

/// The frame waits are holding and when the first of its waits began.
#[derive(Debug, Clone, Copy)]
struct Held {
    /// The frame.
    frame: u64,
    /// When its first wait began.
    since: Option<Instant>,
}

/// The frame waits are holding.
static HELD: Mutex<Held> = Mutex::new(Held {
    frame: 0,
    since: None,
});

/// Calls dropped because their pipeline was still being made when the
/// frame's budget ran out, by kind.
static BEING_MADE: [AtomicU64; 3] = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];

/// Whether a call dropped for its pipeline being made was said.
static BEING_MADE_SAID: AtomicBool = AtomicBool::new(false);

/// Calls dropped because their pipeline is left out by choice.
static LEFT_OUT: AtomicU64 = AtomicU64::new(0);

/// Calls dropped because the PC refused their pipeline.
static REFUSED: AtomicU64 = AtomicU64::new(0);

/// Records draws found late.
static LATE_RECORDS: AtomicU64 = AtomicU64::new(0);

/// How many of those are said.
const LATE_TOLD: u64 = 8;

/// Calls dropped with their records late.
static LATE_CALLS: AtomicU64 = AtomicU64::new(0);

/// The four lists.
#[derive(Debug, Default)]
struct Lists {
    /// Screen passes asked for.
    screen: VecDeque<Arc<Record>>,
    /// Other records asked for.
    requested: VecDeque<Arc<Record>>,
    /// Records started early.
    early: VecDeque<Arc<Record>>,
    /// Records started early that are known to be slow.
    slow: VecDeque<Arc<Record>>,
    /// Slow records being made.
    slow_running: usize,
    /// Records queued and not made.
    queued: u64,
    /// The most queued since the queue last drained.
    peak: u64,
}

impl Lists {
    /// The first record of `list` still standing early; entries promoted
    /// or taken already are dropped.
    fn first_early(list: &mut VecDeque<Arc<Record>>) -> Option<Arc<Record>> {
        while let Some(record) = list.pop_front() {
            if record.priority() == EARLY {
                return Some(record);
            }
        }
        None
    }
}

/// The build queue.
#[derive(Debug)]
pub struct Queue {
    /// The lists.
    lists: Mutex<Lists>,
    /// Woken when work is added or a slow build ends.
    work: Condvar,
    /// Whether screen passes have a list of their own.
    screen_waits: bool,
    /// The records queued and not made, as last counted under the lock,
    /// for Ravana's panels to read without taking it.
    left: AtomicU64,
}

impl Queue {
    /// An empty queue; screen passes go to a list of their own when
    /// `screen_waits`.
    pub fn new(screen_waits: bool) -> Self {
        Self {
            lists: Mutex::new(Lists::default()),
            work: Condvar::new(),
            screen_waits,
            left: AtomicU64::new(0),
        }
    }

    /// Stands `record` at `priority` and appends it to its list, unless it
    /// stands there or higher already: the list of screen passes for a
    /// screen pass asked for while they have one, the asked list for others
    /// asked for, the slow list for an early one that is `slow`, else the
    /// early list. A record new to the queue is counted as queued before a
    /// worker can take it. Wakes the workers. Whether it was new to the
    /// queue; none when nothing changed.
    pub fn start(&self, record: &Arc<Record>, priority: u8, slow: bool) -> Option<bool> {
        let mut lists = self.lists.lock().unwrap_or_else(PoisonError::into_inner);
        let before = record.priority();
        if before >= priority {
            return None;
        }
        record.set_priority(priority);
        let list = if priority == REQUESTED && record.screen() && self.screen_waits {
            &mut lists.screen
        } else if priority == REQUESTED {
            &mut lists.requested
        } else if slow {
            &mut lists.slow
        } else {
            &mut lists.early
        };
        list.push_back(Arc::clone(record));
        let new = before == NOT_QUEUED;
        if new {
            lists.queued += 1;
            lists.peak = lists.peak.max(lists.queued);
            self.left.store(lists.queued, Ordering::Relaxed);
        }
        drop(lists);
        self.work.notify_all();
        Some(new)
    }

    /// The next record for a worker, taking screen passes only when
    /// `screens_only`, slow records only while fewer than `slow_limit` are
    /// being made; none when there is nothing for it.
    pub fn pop(&self, screens_only: bool, slow_limit: usize) -> Option<Arc<Record>> {
        let mut lists = self.lists.lock().unwrap_or_else(PoisonError::into_inner);
        Self::take(&mut lists, screens_only, slow_limit)
    }

    /// As [`Queue::pop`], waiting until there is a record for the worker.
    pub fn next(&self, screens_only: bool, slow_limit: usize) -> Arc<Record> {
        let mut lists = self.lists.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(record) = Self::take(&mut lists, screens_only, slow_limit) {
                return record;
            }
            lists = self
                .work
                .wait(lists)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The next record a draw asked for, a screen pass first, standing it
    /// as being made; none when no draw's record waits.
    pub fn pop_asked(&self) -> Option<Arc<Record>> {
        let mut lists = self.lists.lock().unwrap_or_else(PoisonError::into_inner);
        let taken = lists
            .screen
            .pop_front()
            .or_else(|| lists.requested.pop_front());
        if let Some(record) = &taken {
            record.set_priority(MAKING);
        }
        taken
    }

    /// Moves `record`, as asked for, to the front of the list of screen
    /// passes for a screen pass while they have one, else of the asked
    /// list, out of the place it waited in; an entry it leaves in an early
    /// list is dropped when popped, and a record new to the queue is
    /// counted as queued. Wakes the workers. Whether it moved: not when it
    /// has a result or a worker is making it.
    pub fn rush(&self, record: &Arc<Record>) -> bool {
        let mut lists = self.lists.lock().unwrap_or_else(PoisonError::into_inner);
        let before = record.priority();
        if before == MAKING || record.result().is_some() {
            return false;
        }
        lists.screen.retain(|queued| !Arc::ptr_eq(queued, record));
        lists
            .requested
            .retain(|queued| !Arc::ptr_eq(queued, record));
        record.set_priority(REQUESTED);
        if record.screen() && self.screen_waits {
            lists.screen.push_front(Arc::clone(record));
        } else {
            lists.requested.push_front(Arc::clone(record));
        }
        if before == NOT_QUEUED {
            lists.queued += 1;
            lists.peak = lists.peak.max(lists.queued);
            self.left.store(lists.queued, Ordering::Relaxed);
        }
        drop(lists);
        self.work.notify_all();
        true
    }

    /// Takes the next record from `lists` for a worker as [`Queue::pop`]
    /// says, standing it as being made.
    fn take(lists: &mut Lists, screens_only: bool, slow_limit: usize) -> Option<Arc<Record>> {
        let mut taken = lists.screen.pop_front();
        if taken.is_none() && !screens_only {
            taken = lists
                .requested
                .pop_front()
                .or_else(|| Lists::first_early(&mut lists.early));
            if taken.is_none() && lists.slow_running < slow_limit {
                taken = Lists::first_early(&mut lists.slow);
                if let Some(record) = &taken {
                    record.mark_slow();
                    lists.slow_running += 1;
                }
            }
        }
        if let Some(record) = &taken {
            record.set_priority(MAKING);
        }
        taken
    }

    /// Notes that a record taken from the queue was made, a slow one when
    /// `slow`, whose end wakes the workers. The most queued since the queue
    /// last drained, when this one drained it.
    pub fn done(&self, slow: bool) -> Option<u64> {
        let mut lists = self.lists.lock().unwrap_or_else(PoisonError::into_inner);
        if slow {
            lists.slow_running = lists.slow_running.saturating_sub(1);
        }
        lists.queued = lists.queued.saturating_sub(1);
        self.left.store(lists.queued, Ordering::Relaxed);
        let drained = (lists.queued == 0).then(|| std::mem::take(&mut lists.peak));
        drop(lists);
        if slow {
            self.work.notify_all();
        }
        drained
    }

    /// Records queued and not made.
    pub fn queued(&self) -> u64 {
        self.lists
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .queued
    }

    /// Records queued and not made as last counted, read without the lock.
    pub fn left(&self) -> u64 {
        self.left.load(Ordering::Relaxed)
    }
}

/// The general workers for `logical` processors: `asked` clamped to 1 to
/// 64 when given; else the share the PC's memory `tier` gives, three
/// quarters of them, 2 to 4, with 16 GiB of memory or less, 2 to 8 with
/// 32 GiB or less, two thirds of them, 2 to 16, with more.
pub fn general_workers(logical: usize, asked: Option<i64>, tier: Tier) -> usize {
    if let Some(asked) = asked {
        return usize::try_from(asked.clamp(1, 64)).unwrap_or(1);
    }
    Tiered::of(tier).workers.of(logical)
}

/// `count` workers held to `AMD_MOST`, eight, where `amd`.
pub const fn amd_held(count: usize, amd: bool) -> usize {
    if amd && count > AMD_MOST {
        AMD_MOST
    } else {
        count
    }
}

/// Whether the workers are held to [`AMD_MOST`]: on an AMD card run by
/// AMD's own driver whose worker count no switch sets, unless
/// `RAVANA_AMD_WORKERS=0`.
fn amd_bound() -> bool {
    WORKERS.get().is_none() && AMD_WORKERS.on() && crate::host::amd_own_driver()
}

/// The most slow records made at once by `logical` processors: unlimited
/// with the throttle off, else a quarter of two thirds of them, 2 to 16,
/// at least 1.
pub fn slow_limit(logical: usize, throttled: bool) -> usize {
    if throttled {
        ((logical * 2 / 3).clamp(2, 16) / 4).max(1)
    } else {
        usize::MAX
    }
}

/// Whether screen passes have their own list, workers and wait.
pub fn screen_waits() -> bool {
    SCREEN_WAIT_MS.or(SCREEN_WAIT_DEFAULT) != 0
}

/// The run's queue.
static QUEUE: LazyLock<Queue> = LazyLock::new(|| Queue::new(screen_waits()));

/// The workers started, once: 0 when none could be.
fn workers() -> usize {
    static STARTED: OnceLock<usize> = OnceLock::new();
    *STARTED.get_or_init(|| {
        let logical = std::thread::available_parallelism().map_or(1, usize::from);
        let amd = amd_bound();
        let general = amd_held(general_workers(logical, WORKERS.get(), ravana_sys::memory::tier()), amd);
        let slow = slow_limit(logical, SLOW.on());
        let level = if LOWEST.on() { -2 } else { -1 };
        let screens = if screen_waits() { SCREEN_WORKERS } else { 0 };
        let mut started = 0;
        for (number, screens_only) in (0..general)
            .map(|number| (number, false))
            .chain((0..screens).map(|number| (number, true)))
        {
            let kind = if screens_only { "screen pipelines" } else { "pipelines" };
            let spawned = super::pipeline_thread(format!("ravana {kind} {number}"))
                .spawn(move || {
                    let level = if screens_only { -1 } else { level };
                    let _ = ravana_sys::cpu::set_current_thread_level(level);
                    work(screens_only, slow);
                });
            if spawned.is_ok() {
                started += 1;
                GENERAL.fetch_add(usize::from(!screens_only), Ordering::Relaxed);
            }
        }
        let guarded = super::guard::place(replace_worker);
        tracing::info!(target: "pipelines", general, screens, slow = slow.min(64), started, amd_held = amd, guarded, "pipeline workers started");
        crate::output::meter::add_speaker(speak);
        super::history::keep_written();
        if super::history::cold_start() {
            crate::output::hold::hold_on_first_start(waiting, raise_for_hold);
        }
        started
    })
}

/// A worker's life: takes the next record, makes it unless a draw made
/// it meanwhile, and publishes what came of it, over and over; a general
/// worker counts as busy while it has one.
fn work(screens_only: bool, slow_limit: usize) {
    let general = usize::from(!screens_only);
    loop {
        let record = QUEUE.next(screens_only, slow_limit);
        BUSY.fetch_add(general, Ordering::AcqRel);
        make_taken(&record);
        BUSY.fetch_sub(general, Ordering::AcqRel);
    }
}

/// Makes `record`, taken from the queue, within the room the PC's free
/// commit leaves, unless a draw made it meanwhile, and publishes what came
/// of it; the compiler guard watches the making where it is in place.
fn make_taken(record: &Arc<Record>) {
    let result = record.result().cloned().unwrap_or_else(|| {
        let ticket = super::admission::admit();
        if let Some(made) = record.result() {
            return made.clone();
        }
        let started = Instant::now();
        let _ = super::library::take_held();
        let made = super::guard::making(record, || host_build::make(record));
        super::admission::end(ticket);
        let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        super::history::note_made(&record.key_hex(), ms);
        tell_built(record, ms, &made);
        made
    });
    made(record, result);
}

/// Notes that `record` was built in `ms` milliseconds, coming to `made`,
/// with the pipeline library's word on it: for the hold's line of what the
/// driver built while the game loaded ([`super::missed`]), and with
/// `RAVANA_LOG_PIPELINES=1` said, its key, the library's part, whether a
/// draw had asked for it by then, whether it is a quad-mask variant,
/// whether it was refused, and its programs. The library's word is taken
/// either way, so this thread's next build starts without it.
fn tell_built(record: &Record, ms: u64, made: &super::record::Made) {
    let held = super::library::take_held();
    super::missed::note(record, made, held);
    if !LOG_PIPELINES.on() {
        return;
    }
    tracing::info!(target: "pipelines", key = %record.key_hex(), ms, library = library_word(held), asked = record.was_asked(), quad = record.quad_mask(), refused = made.is_err(), programs = %host_build::shaders(record), "a pipeline is built");
}

/// The log's word for the pipeline library's part in a build, as its
/// `word` says: `held`, `not held`, `around` where the build went around
/// it, or `none` where the build did not ask it.
const fn library_word(word: Option<Word>) -> &'static str {
    match word {
        Some(Word::Held) => "held",
        Some(Word::NotHeld) => "not held",
        Some(Word::Around) => "around",
        None => "none",
    }
}

/// Tells the waiters of `record`, whose worker AMD's driver stopped inside
/// its compiler, that it was refused, so its draws are dropped.
pub(super) fn refused_by_driver(record: &Record) {
    made(
        record,
        Err(Arc::from(
            "AMD's driver failed inside its compiler making it",
        )),
    );
}

/// Whether records wait to be made.
pub(super) fn records_waiting() -> bool {
    QUEUE.queued() > 0
}

/// Starts a general worker in the place of one AMD's driver stopped, at
/// the general workers' priority.
fn replace_worker() {
    let logical = std::thread::available_parallelism().map_or(1, usize::from);
    let slow = slow_limit(logical, SLOW.on());
    let level = if LOWEST.on() { -2 } else { -1 };
    let number = REPLACED.fetch_add(1, Ordering::Relaxed);
    let spawned =
        super::pipeline_thread(format!("ravana pipelines again {number}")).spawn(move || {
            let _ = ravana_sys::cpu::set_current_thread_level(level);
            work(false, slow);
        });
    if let Err(error) = spawned {
        tracing::warn!(target: "pipelines", %error, "no worker took the stopped one's place");
    }
}

/// A worker for a burst of late records: makes the records draws asked
/// for until none waits, then ends.
fn burst() {
    while let Some(record) = QUEUE.pop_asked() {
        make_taken(&record);
    }
    BURSTS.fetch_sub(1, Ordering::AcqRel);
}

/// Whether a worker for a burst is wanted with `busy` of `general` general
/// workers making records and `bursts` such workers running: only while
/// every general worker is busy, four at most.
const fn burst_wanted(busy: usize, general: usize, bursts: usize) -> bool {
    general > 0 && busy >= general && bursts < BURSTS_MOST
}

/// Starts a worker for a burst of late records, at the general workers'
/// priority, when one is wanted: whether one started.
fn add_burst() -> bool {
    let general = GENERAL.load(Ordering::Acquire);
    let busy = BUSY.load(Ordering::Acquire);
    let counted = BURSTS.try_update(Ordering::AcqRel, Ordering::Acquire, |bursts| {
        burst_wanted(busy, general, bursts).then_some(bursts + 1)
    });
    if counted.is_err() {
        return false;
    }
    let number = BURSTS_STARTED.fetch_add(1, Ordering::Relaxed);
    let level = if LOWEST.on() { -2 } else { -1 };
    let spawned =
        super::pipeline_thread(format!("ravana pipelines burst {number}")).spawn(move || {
            let _ = ravana_sys::cpu::set_current_thread_level(level);
            burst();
        });
    if spawned.is_err() {
        BURSTS.fetch_sub(1, Ordering::AcqRel);
    }
    spawned.is_ok()
}

/// Workers a hold of the title adds to `general` ones on `logical`
/// processors on a PC of the memory `tier`: as many as bring them to three
/// quarters of the processors, six at most with 16 GiB of memory or less,
/// as each cold compile takes the driver's memory; none where the general
/// workers are as many already.
pub fn hold_workers_wanted(logical: usize, general: usize, tier: Tier) -> usize {
    let total = logical * 3 / 4;
    Tiered::of(tier)
        .hold_most
        .map_or(total, |most| total.min(most))
        .saturating_sub(general)
}

/// The most slow records the workers added for a hold make at once on
/// `logical` processors: a quarter of them, never fewer than the general
/// workers' `base`.
pub fn hold_slow_limit(logical: usize, base: usize) -> usize {
    (logical / 4).max(base)
}

/// Whether the title is held for pipelines now: a hold until built going
/// on, or a first start's frames held.
pub(super) fn title_held() -> bool {
    HOLDS.load(Ordering::Acquire) > 0 || crate::output::hold::holding()
}

/// T9 F7: starts the workers a hold of the title adds, as many as are
/// wanted and not running yet, at the general workers' priority; each
/// makes queued records, slow ones while fewer than its own limit are
/// made, as long as the title is held, and then ends. None with
/// `RAVANA_HOLD_WORKERS=0`.
fn raise_for_hold() {
    if !HOLD_WORKERS.on() {
        return;
    }
    let logical = std::thread::available_parallelism().map_or(1, usize::from);
    let general = GENERAL.load(Ordering::Acquire);
    let wanted = hold_workers_wanted(logical, general, ravana_sys::memory::tier());
    let wanted = if amd_bound() {
        wanted.min(AMD_MOST.saturating_sub(general))
    } else {
        wanted
    };
    let slow = hold_slow_limit(logical, slow_limit(logical, SLOW.on()));
    let level = if LOWEST.on() { -2 } else { -1 };
    let mut started = 0_usize;
    while HOLD_RUNNING
        .try_update(Ordering::AcqRel, Ordering::Acquire, |running| {
            (running < wanted).then_some(running + 1)
        })
        .is_ok()
    {
        let number = HOLD_STARTED.fetch_add(1, Ordering::Relaxed);
        let spawned =
            super::pipeline_thread(format!("ravana pipelines hold {number}")).spawn(move || {
                let _ = ravana_sys::cpu::set_current_thread_level(level);
                serve_hold(
                    title_held,
                    || QUEUE.pop(false, slow),
                    |record| make_taken(&record),
                    HOLD_LOOK,
                );
                HOLD_RUNNING.fetch_sub(1, Ordering::AcqRel);
            });
        if spawned.is_err() {
            HOLD_RUNNING.fetch_sub(1, Ordering::AcqRel);
            break;
        }
        started += 1;
    }
    if started > 0 {
        tracing::info!(target: "pipelines", started, slow = slow.min(64), "workers added while the title is held for pipelines");
    }
}

/// Makes what `pop` gives with `make` while `held` says the title is held,
/// looking again every `look` while it gives nothing; how many it made.
fn serve_hold<T>(
    held: impl Fn() -> bool,
    pop: impl Fn() -> Option<T>,
    make: impl Fn(T),
    look: Duration,
) -> usize {
    let mut count = 0;
    while held() {
        match pop() {
            Some(item) => {
                make(item);
                count += 1;
            }
            None => std::thread::sleep(look),
        }
    }
    count
}

/// Publishes `result` as `record`'s and ends its slow build if it was one;
/// when the queue drained, tells what was made, saves the library and the
/// history and lets the translations' program bytes go where the disk
/// holds them, else tries the library's save for busy times.
fn made(record: &Record, result: super::record::Made) {
    record.publish(result);
    MADE.fetch_add(1, Ordering::Relaxed);
    let Some(peak) = QUEUE.done(record.slow_taken()) else {
        host_build::save_while_queued();
        return;
    };
    if peak >= TOLD_PEAK {
        let library = super::library::opened().map(super::library::Library::counts);
        let tally = host_build::tally();
        tracing::info!(target: "pipelines", made = MADE.load(Ordering::Relaxed), ?library, wave64 = tally.wave64, wave32 = tally.wave32, wave_any = tally.wave_any, graphics = tally.graphics, refused = tally.refused, "the pipeline queue drained");
    }
    host_build::save(false);
    super::history::save();
    super::translation::let_go_after_drain();
}

/// Saves the pipeline library and the play history now, whatever their
/// intervals: the run's last step, so the next start loads the pipelines
/// this run made and starts those its draws asked for. A library no
/// pipeline opened is left alone.
pub fn save_now() {
    host_build::save(true);
    super::history::save();
}

/// Starts making `record` at `priority`: queued for the workers, or made
/// on this thread when no worker could be started and it was not queued.
pub fn start(record: &Arc<Record>, priority: u8) {
    if workers() == 0 {
        if record.priority() == NOT_QUEUED {
            record.set_priority(MAKING);
            let started = Instant::now();
            let _ = super::library::take_held();
            let result = host_build::make(record);
            let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            tracing::debug!(target: "pipelines", ms, "a pipeline made on the asking thread");
            tell_built(record, ms, &result);
            record.publish(result);
        }
        return;
    }
    let slow = SLOW.on() && super::history::slow(&record.key_hex());
    QUEUE.start(record, priority, slow);
}

/// Records queued and not made now.
pub fn queued() -> u64 {
    QUEUE.queued()
}

/// Records queued and not made, as last counted, read without the queue's
/// lock: for Ravana's panels, whose thread must take no lock a busy thread
/// takes.
pub fn left_to_make() -> u64 {
    QUEUE.left()
}

/// The workers a hold of the title added running now, for Ravana's panels.
pub fn hold_workers() -> usize {
    HOLD_RUNNING.load(Ordering::Relaxed)
}

/// Host pipelines the workers made so far.
pub fn made_so_far() -> u64 {
    MADE.load(Ordering::Relaxed)
}

/// Records queued and not made now, as the hold on a first start counts
/// them.
fn waiting() -> usize {
    usize::try_from(queued()).unwrap_or(usize::MAX)
}

/// Starts `record` at its creation where it should be, spec 09 3.16: a
/// record making the first scene's inputs as asked for, so it goes to the
/// screen list; one an earlier run asked for, or one new since the warm
/// built every record, [`super::built::lacks`], as early. Its quad-mask
/// variant is started early too where an earlier
/// run's draws asked for it. One without shaders or left out by choice is
/// not started.
pub fn created(record: &Arc<Record>) {
    if record.left_out().is_some() || record.stages().is_empty() {
        return;
    }
    CREATED[0].fetch_add(1, Ordering::Relaxed);
    if record.scene_input() {
        CREATED[1].fetch_add(1, Ordering::Relaxed);
        start(record, REQUESTED);
    } else if early(&record.key_hex()) {
        CREATED[1].fetch_add(1, Ordering::Relaxed);
        start(record, EARLY);
    }
    if crate::draw::quad_mask::on() && super::history::wanted_early(&record.masked_key_hex()) {
        start(record.masked(), EARLY);
    }
}

/// Whether the record of `key` is started early at its creation: an
/// earlier run asked for it, or it is new since the warm built every
/// record.
fn early(key: &str) -> bool {
    super::history::wanted_early(key) || super::built::lacks(key)
}

/// Records created so far with stages and not left out, and those of them
/// started at their creation.
pub fn creations() -> (u64, u64) {
    (
        CREATED[0].load(Ordering::Relaxed),
        CREATED[1].load(Ordering::Relaxed),
    )
}

/// What a hold until the queue drained found: the records queued at its
/// start, those made while it lasted, how long it took and the records
/// still queued when it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hold {
    /// Records queued and not made at its start.
    pub queued: u64,
    /// Host pipelines the workers made while it lasted.
    pub made: u64,
    /// How long it lasted.
    pub waited: Duration,
    /// Records still queued at its end: none unless it gave up.
    pub left: u64,
}

/// Holds the calling thread until no record is queued for making, or
/// `longest` has passed, looking again every 50 ms; the title counts as
/// held meanwhile, so workers are added while it lasts.
pub fn hold_until_built(longest: Duration) -> Hold {
    HOLDS.fetch_add(1, Ordering::AcqRel);
    raise_for_hold();
    let hold = hold_with(
        queued,
        made_so_far,
        longest,
        (HOLD_STEP, std::thread::sleep),
    );
    HOLDS.fetch_sub(1, Ordering::AcqRel);
    hold
}

/// [`hold_until_built`] on the counts `queued` and `made` give, sleeping
/// with `sleep` a `step` at a time.
fn hold_with(
    queued: impl Fn() -> u64,
    made: impl Fn() -> u64,
    longest: Duration,
    (step, sleep): (Duration, impl Fn(Duration)),
) -> Hold {
    let started = Instant::now();
    let at_start = queued();
    let made_before = made();
    let mut slept = Duration::ZERO;
    while queued() > 0 && slept < longest {
        sleep(step);
        slept += step;
    }
    Hold {
        queued: at_start,
        made: made().saturating_sub(made_before),
        waited: started.elapsed().max(slept),
        left: queued(),
    }
}

/// Starts making `record` as asked for by a draw or dispatch, without
/// waiting for it.
pub fn request(record: &Arc<Record>) {
    if record.result().is_none() && record.left_out().is_none() {
        start(record, REQUESTED);
    }
}

/// The host pipeline of `record` for a draw or dispatch, spec 09 3.6:
/// started as asked for when it has none yet, then waited for within the
/// frame's budget of its kind, spec 09 3.8; 30 seconds after its first ask
/// without it, late, moved to the front of the workers' queue, or made on
/// this thread with `RAVANA_PIPELINE_RUSH=0`; none when it is refused or
/// the budget ran out first.
pub fn ask(record: &Arc<Record>) -> Option<Arc<HostPipeline>> {
    ask_patiently(
        record,
        ASK_PATIENCE,
        (RUSH.on(), PASSES_WAIT.on()),
        (budget, &HELD),
    )
}

/// [`ask`] on the budgets `budget` gives each kind, a record without a
/// result `patience` after its first ask late: with `rush`, moved to the
/// front of the workers' queue and its call dropped, else made on this
/// thread, the first result published standing; said for the first few.
/// With `passes`, a pass over the screen or a compute pipeline goes to the
/// front at once and is waited for within the frame's hold instead. The
/// frame's hold is kept in `held`.
fn ask_patiently(
    record: &Arc<Record>,
    patience: Duration,
    (rush, passes): (bool, bool),
    (budget, held): (fn(Kind) -> Duration, &Mutex<Held>),
) -> Option<Arc<HostPipeline>> {
    if record.left_out().is_some() {
        LEFT_OUT.fetch_add(1, Ordering::Relaxed);
        super::left_out::asked(record);
        return None;
    }
    if record.note_asked() {
        super::history::note_used(&record.key_hex());
    }
    request(record);
    let asked = record.first_asked();
    let kind = Kind::of(record);
    let made = if passes && kind != Kind::Ordinary {
        record.result().or_else(|| {
            to_the_front(record);
            within_hold(record, kind, held)
        })?
    } else {
        record
            .result()
            .or_else(|| within(record, kind, budget(kind), (&SPENT[kind.index()], held)))
            .or_else(|| {
                (asked.elapsed() >= patience)
                    .then(|| late(record, patience, rush))
                    .flatten()
            })?
    };
    let made = made.as_ref().ok().map(Arc::clone);
    if made.is_none() {
        REFUSED.fetch_add(1, Ordering::Relaxed);
    }
    made
}

/// The wait budget of `kind` a frame, as its switch or its default says.
fn budget(kind: Kind) -> Duration {
    let set = match kind {
        Kind::Ordinary => PIPELINE_WAIT_MS.get(),
        Kind::Screen => SCREEN_WAIT_MS.get(),
        Kind::Compute => COMPUTE_WAIT_MS.get(),
    };
    Duration::from_millis(u64::try_from(kind.milliseconds(set)).unwrap_or(0))
}

/// What is left at `now` of the time waits may hold `frame`, as `cell`
/// keeps it: the frame's first wait starts its clock, and after 20 s
/// nothing is left.
fn hold_left(cell: &Mutex<Held>, frame: u64, now: Instant) -> Duration {
    let mut held = cell.lock().unwrap_or_else(PoisonError::into_inner);
    if held.frame != frame || held.since.is_none() {
        *held = Held {
            frame,
            since: Some(now),
        };
    }
    let since = held.since.unwrap_or(now);
    MOST_HELD.saturating_sub(now.saturating_duration_since(since))
}

/// Reserves for a wait in `frame` what is left of `budget` in `cell`, spec
/// 09 3.8: a new frame starts the budget again; shared, all that is left
/// is reserved at once, so other threads of the frame find none while one
/// waits.
fn reserve(cell: &Mutex<Spent>, budget: Duration, frame: u64, shared: bool) -> Duration {
    let mut spent = cell.lock().unwrap_or_else(PoisonError::into_inner);
    if spent.frame != frame {
        *spent = Spent {
            frame,
            time: Duration::ZERO,
        };
    }
    let left = budget.saturating_sub(spent.time);
    if shared {
        spent.time += left;
    }
    left
}

/// Settles in `cell` a wait in `frame` that reserved `left` and waited
/// `waited`: shared, the part not waited is given back; else what was
/// waited is added. Nothing once the frame has changed.
fn settle(cell: &Mutex<Spent>, frame: u64, (left, waited): (Duration, Duration), shared: bool) {
    let mut spent = cell.lock().unwrap_or_else(PoisonError::into_inner);
    if spent.frame != frame {
        return;
    }
    if shared {
        spent.time = spent.time.saturating_sub(left.saturating_sub(waited));
    } else {
        spent.time += waited;
    }
}

/// Whether a draw in `frame` waits for a pipeline first asked for in
/// frame `first`: always, unless waits are kept to the first frame,
/// `first_only`, and `frame` is a later one.
pub const fn waits_in(frame: u64, first: u64, first_only: bool) -> bool {
    !first_only || frame <= first
}

/// The result of `record`, of `kind`, as waited for within `budget` a
/// frame, spec 09 3.8, what the frame spent of it kept in `spent` and the
/// frame's hold in `held`; nothing is waited once waits have held the
/// frame 20 s, nor with `RAVANA_PIPELINE_WAIT_FIRST=1` in a frame after
/// the one the record was first asked for in. The time waited counts as
/// the frame's pipeline hold. None when the budget ran out first or no
/// wait was due, the call then dropped for the frame, counted by kind and
/// said once.
fn within<'a>(
    record: &'a Record,
    kind: Kind,
    budget: Duration,
    (spent, held): (&Mutex<Spent>, &Mutex<Held>),
) -> Option<&'a super::record::Made> {
    let cell = spent;
    let shared = PIPELINE_WAIT_SHARED.on();
    let frame = crate::frames_begun();
    let budget = if waits_in(frame, record.first_frame(), WAIT_FIRST.on()) {
        budget
    } else {
        Duration::ZERO
    };
    let reserved = reserve(cell, budget, frame, shared);
    let started = Instant::now();
    let left = reserved.min(hold_left(held, frame, started));
    let made = if left.is_zero() {
        record.result()
    } else {
        record.wait(Some(left))
    };
    let waited = started.elapsed().min(left);
    costs::add(Cost::PipelineHold, waited, 0);
    settle(cell, frame, (reserved, waited), shared);
    if !left.is_zero() {
        crate::output::frame_records::add(
            crate::output::frame_records::Event::Pipeline,
            started.elapsed(),
        );
    }
    if made.is_none() {
        BEING_MADE[kind.index()].fetch_add(1, Ordering::Relaxed);
        if !BEING_MADE_SAID.swap(true, Ordering::Relaxed) {
            tracing::info!(target: "pipelines", "calls whose pipelines are still being made are dropped until they are made");
        }
    }
    made
}

/// Moves `record`, a pass's or a dispatch's that waits for it, to the front
/// of the list it waits in the first time, unless a worker is making it,
/// with a worker more for the burst while every general worker is busy.
fn to_the_front(record: &Arc<Record>) {
    if record.note_late() && QUEUE.rush(record) {
        add_burst();
    }
}

/// The result of `record`, a pass over the screen or a compute pipeline,
/// of `kind`, waited for as long as the frame's hold in `held` leaves,
/// whatever the frame's budgets and in any frame: none only once waits
/// have held the frame 20 s, the call then dropped for the frame, counted
/// by kind and said once. The time waited counts as the frame's pipeline
/// hold.
fn within_hold<'a>(
    record: &'a Record,
    kind: Kind,
    held: &Mutex<Held>,
) -> Option<&'a super::record::Made> {
    let frame = crate::frames_begun();
    let started = Instant::now();
    let left = hold_left(held, frame, started);
    let made = if left.is_zero() {
        record.result()
    } else {
        record.wait(Some(left))
    };
    costs::add(Cost::PipelineHold, started.elapsed().min(left), 0);
    if !left.is_zero() {
        crate::output::frame_records::add(
            crate::output::frame_records::Event::Pipeline,
            started.elapsed(),
        );
    }
    if made.is_none() {
        BEING_MADE[kind.index()].fetch_add(1, Ordering::Relaxed);
        if !BEING_MADE_SAID.swap(true, Ordering::Relaxed) {
            tracing::info!(target: "pipelines", "calls whose pipelines are still being made are dropped until they are made");
        }
    }
    made
}

/// What a draw does with `record`, without a result `patience` after its
/// first ask: with `rush`, counts its call dropped and, the first time,
/// moves it to the front of the workers' queue unless one is making it,
/// with a worker more for the burst while every general worker is busy,
/// making nothing here; without, makes it on this thread, the making
/// counted as the frame's pipeline hold, and publishes what came of it,
/// unless a stage's container has left memory, which only a pipeline
/// builder reads back: then as with `rush`. Said for the first few
/// records.
fn late(record: &Arc<Record>, patience: Duration, rush: bool) -> Option<&super::record::Made> {
    if rush || record.stages().iter().any(|shader| !shader.holds()) {
        LATE_CALLS.fetch_add(1, Ordering::Relaxed);
        if record.note_late() {
            let front = QUEUE.rush(record);
            let burst = front && add_burst();
            let count = LATE_RECORDS.fetch_add(1, Ordering::Relaxed) + 1;
            if count <= LATE_TOLD {
                tracing::warn!(target: "pipelines", pipeline = %record.key_hex(), seconds = patience.as_secs(), count, front, burst, "a pipeline the workers did not make in time goes to the front of their queue unless one is making it, its calls dropped until it is made");
            }
        }
        return None;
    }
    let count = LATE_RECORDS.fetch_add(1, Ordering::Relaxed) + 1;
    if count <= LATE_TOLD {
        tracing::warn!(target: "pipelines", pipeline = %record.key_hex(), seconds = patience.as_secs(), count, "a pipeline the workers did not make in time is made by the draw asking for it");
    }
    let making = Instant::now();
    let _ = super::library::take_held();
    let result = host_build::make(record);
    let took = making.elapsed();
    tell_built(
        record,
        u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
        &result,
    );
    record.publish(result);
    costs::add(Cost::PipelineHold, took, 0);
    record.result()
}

/// Calls dropped so far because their pipeline is left out by choice.
pub fn dropped_left_out() -> u64 {
    LEFT_OUT.load(Ordering::Relaxed)
}

/// Calls dropped so far because the PC refused their pipeline.
pub fn dropped_refused() -> u64 {
    REFUSED.load(Ordering::Relaxed)
}

/// Calls dropped so far because their pipeline was still being made.
pub fn dropped_being_made() -> u64 {
    dropped_by_kind().iter().sum()
}

/// Calls dropped so far because their pipeline was still being made: ordinary,
/// screen passes and compute.
pub fn dropped_by_kind() -> [u64; 3] {
    BEING_MADE
        .each_ref()
        .map(|count| count.load(Ordering::Relaxed))
}

/// Each count's calls a frame over the `frames` since the counts in
/// `last` were taken, which become `totals`.
#[expect(
    clippy::cast_precision_loss,
    reason = "calls and frames in a second are far below 2^52"
)]
fn per_frame<const N: usize>(totals: [u64; N], last: &[AtomicU64; N], frames: u64) -> [f64; N] {
    std::array::from_fn(|kind| {
        let since = totals[kind].saturating_sub(last[kind].swap(totals[kind], Ordering::Relaxed));
        if frames == 0 {
            0.0
        } else {
            since as f64 / frames as f64
        }
    })
}

/// Says after the frame line, for a second of `frames` frames, how many
/// calls a frame were dropped while their pipelines were made, by kind,
/// and how many of them with their records late; nothing for a second with
/// none.
fn speak(frames: u64, _long: bool) {
    static LAST: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
    let by_kind = dropped_by_kind();
    let totals = [
        by_kind[0],
        by_kind[1],
        by_kind[2],
        LATE_CALLS.load(Ordering::Relaxed),
    ];
    let [ordinary, screen, compute, late] = per_frame(totals, &LAST, frames);
    if ordinary + screen + compute > 0.0 {
        tracing::info!(
            target: "pipelines",
            ordinary = format_args!("{ordinary:.1}"),
            screen = format_args!("{screen:.1}"),
            compute = format_args!("{compute:.1}"),
            late = format_args!("{late:.1}"),
            "calls a frame dropped while their pipelines are made"
        );
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12PipelineState};
    use windows::core::Interface;

    use std::sync::Mutex;
    use std::time::Instant;

    use super::{
        Held, Kind, MOST_HELD, Queue, Spent, Tier, amd_held, burst_wanted, general_workers,
        hold_left, hold_slow_limit, hold_with, hold_workers_wanted, per_frame, reserve, serve_hold,
        settle, slow_limit, within,
    };
    use crate::list::object::{List, make_list};
    use crate::list::state::{draw, set_pipeline};
    use crate::object::{Object, S_OK, release};
    use crate::pipeline::record::{EARLY, MAKING, NOT_QUEUED, REQUESTED, Record, SCENE_INPUTS};
    use crate::pipeline::state::GraphicsState;
    use crate::pipeline::{Bytecode, GraphicsHead, Pipeline, create_graphics, intern};
    use crate::pipeline::{Shader, host_build, left_out};
    use std::sync::atomic::AtomicU64;

    /// The log names the pipeline library's part in a build in a word.
    #[test]
    fn names_the_library_part_in_a_word() {
        use crate::pipeline::library::Word;

        assert_eq!(super::library_word(Some(Word::Held)), "held");
        assert_eq!(super::library_word(Some(Word::NotHeld)), "not held");
        assert_eq!(super::library_word(Some(Word::Around)), "around");
        assert_eq!(super::library_word(None), "none");
    }

    /// A frame's hold no wait has used.
    fn fresh_hold() -> Mutex<Held> {
        Mutex::new(Held {
            frame: u64::MAX,
            since: None,
        })
    }

    /// The bytes of a test shader of `stage`: the stage's name, then 24
    /// bytes of `tag`. Shaders are interned by their bytes alone, so the
    /// name keeps a compute shader and a vertex shader of one tag apart.
    /// Without it, whichever test interned the bytes first decided the
    /// stage the other test's record found.
    fn shader_bytes(stage: &str, tag: u8) -> Vec<u8> {
        let mut bytes = stage.as_bytes().to_vec();
        bytes.extend([tag; 24]);
        bytes
    }

    /// A record of a compute shader of `tag`'s bytes.
    fn record(tag: u8) -> Arc<Record> {
        Arc::new(Record::new(
            vec![intern("compute", &shader_bytes("compute", tag))],
            None,
        ))
    }

    /// Whether `left` is the record `right`.
    fn same(left: Option<&Arc<Record>>, right: &Arc<Record>) -> bool {
        left.is_some_and(|left| Arc::ptr_eq(left, right))
    }

    /// A hold ends as soon as the queue holds nothing, counting the records
    /// queued at its start and those made meanwhile; one whose queue never
    /// drains gives up at its longest, saying what is left; one with
    /// nothing queued does not sleep at all.
    #[test]
    fn a_hold_lasts_until_the_queue_drains_or_its_longest() {
        use std::sync::atomic::Ordering;
        let left = AtomicU64::new(3);
        let made = AtomicU64::new(10);
        let sleep = |_: Duration| {
            left.fetch_sub(1, Ordering::Relaxed);
            made.fetch_add(1, Ordering::Relaxed);
        };
        let hold = hold_with(
            || left.load(Ordering::Relaxed),
            || made.load(Ordering::Relaxed),
            Duration::from_secs(60),
            (Duration::from_millis(50), sleep),
        );
        assert_eq!((hold.queued, hold.made, hold.left), (3, 3, 0));
        assert!(hold.waited >= Duration::from_millis(150));
        let stuck = hold_with(
            || 7,
            || 0,
            Duration::from_millis(200),
            (Duration::from_millis(50), |_| {}),
        );
        assert_eq!((stuck.queued, stuck.made, stuck.left), (7, 0, 7));
        assert!(stuck.waited >= Duration::from_millis(200));
        let slept = AtomicU64::new(0);
        let empty = hold_with(
            || 0,
            || 0,
            Duration::from_secs(1),
            (Duration::from_millis(50), |_| {
                slept.fetch_add(1, Ordering::Relaxed);
            }),
        );
        assert_eq!((empty.left, slept.load(Ordering::Relaxed)), (0, 0));
    }

    /// Spec 09 case 6: worker counts; an AMD card's held to eight.
    #[test]
    fn counts_workers() {
        let (large, limited) = (Tier::Large, Tier::Limited);
        assert_eq!(general_workers(1, None, large), 2);
        assert_eq!(general_workers(24, None, large), 16);
        assert_eq!(general_workers(64, None, large), 16);
        assert_eq!(general_workers(8, Some(0), large), 1);
        assert_eq!(general_workers(8, Some(20), large), 20);
        assert_eq!(general_workers(8, None, limited), 6);
        assert_eq!(general_workers(16, None, limited), 8);
        assert_eq!(general_workers(24, None, limited), 8);
        assert_eq!(general_workers(8, Some(12), limited), 12);
        assert_eq!(general_workers(32, None, limited), 8);
        assert_eq!(general_workers(32, None, Tier::Small), 4);
        assert_eq!(general_workers(8, None, Tier::Small), 4);
        assert_eq!(general_workers(4, None, Tier::Small), 3);
        assert_eq!(amd_held(general_workers(24, None, large), true), 8);
        assert_eq!(amd_held(general_workers(24, None, large), false), 16);
        assert_eq!(amd_held(general_workers(8, None, large), true), 5);
        assert_eq!(slow_limit(32, true), 4);
        assert_eq!(slow_limit(2, true), 1);
        assert_eq!(slow_limit(2, false), usize::MAX);
    }

    /// T9 F7: a hold of the title adds workers until three quarters of the
    /// logical processors make pipelines, 16 beside 8 on 32, none where the
    /// general workers are as many; they make slow records while fewer than
    /// a quarter of the processors are, never fewer than the general rule.
    #[test]
    fn counts_workers_added_for_a_hold() {
        let (large, limited, small) = (Tier::Large, Tier::Limited, Tier::Small);
        assert_eq!(hold_workers_wanted(32, 8, large), 16);
        assert_eq!(hold_workers_wanted(32, 8, limited), 16);
        assert_eq!(hold_workers_wanted(16, 8, limited), 4);
        assert_eq!(hold_workers_wanted(8, 6, limited), 0);
        assert_eq!(hold_workers_wanted(4, 20, large), 0);
        assert_eq!(hold_workers_wanted(32, 4, small), 2);
        assert_eq!(hold_workers_wanted(8, 4, small), 2);
        assert_eq!(hold_workers_wanted(4, 3, small), 0);
        assert_eq!(hold_slow_limit(32, slow_limit(32, true)), 8);
        assert_eq!(hold_slow_limit(8, 4), 4);
        assert_eq!(hold_slow_limit(32, usize::MAX), usize::MAX);
    }

    /// A worker added for a hold makes what it is given while the title is
    /// held, waits while nothing is queued, and ends once the hold does,
    /// leaving the rest queued.
    #[test]
    fn workers_added_for_a_hold_end_with_it() {
        use std::sync::atomic::Ordering;

        let queued = Mutex::new((0..5).collect::<Vec<u32>>());
        let made = Mutex::new(Vec::new());
        let looks = AtomicU64::new(0);
        let count = serve_hold(
            || looks.fetch_add(1, Ordering::Relaxed) < 4,
            || queued.lock().unwrap().pop(),
            |item| made.lock().unwrap().push(item),
            Duration::from_millis(1),
        );
        assert_eq!(count, 4);
        assert_eq!(*made.lock().unwrap(), [4, 3, 2, 1]);
        assert_eq!(*queued.lock().unwrap(), [0]);
        let empty: Mutex<Vec<u32>> = Mutex::new(Vec::new());
        let looks = AtomicU64::new(0);
        let started = Instant::now();
        let none = serve_hold(
            || looks.fetch_add(1, Ordering::Relaxed) < 3,
            || empty.lock().unwrap().pop(),
            |_| {},
            Duration::from_millis(5),
        );
        assert_eq!(none, 0);
        assert!(started.elapsed() >= Duration::from_millis(15));
    }

    /// Spec 09 case 10: a promotion leaves the early entry behind; pops
    /// take what was asked for first, then what is still early.
    #[test]
    fn promotes() {
        let queue = Queue::new(true);
        let (a, b, c) = (record(0xC1), record(0xC2), record(0xC3));
        assert_eq!(queue.start(&a, EARLY, false), Some(true));
        assert_eq!(queue.start(&b, EARLY, false), Some(true));
        assert_eq!(queue.start(&c, REQUESTED, false), Some(true));
        assert_eq!(queue.start(&b, REQUESTED, false), Some(false));
        assert_eq!(queue.start(&b, REQUESTED, false), None);
        assert!(same(queue.pop(false, 4).as_ref(), &c));
        assert!(same(queue.pop(false, 4).as_ref(), &b));
        assert_eq!(b.priority(), MAKING);
        assert_eq!(queue.start(&b, REQUESTED, false), None);
        assert!(same(queue.pop(false, 4).as_ref(), &a));
        assert!(queue.pop(false, 4).is_none());
        assert_eq!(queue.queued(), 3);
        assert_eq!(queue.left(), 3);
        assert_eq!(queue.done(false), None);
        assert_eq!(queue.done(false), None);
        assert_eq!(queue.done(false), Some(3));
        assert_eq!(queue.queued(), 0);
        assert_eq!(queue.left(), 0);
    }

    /// Spec 09 case 11: with a limit of one, one slow record is made at a
    /// time; a slow record asked for is not counted as slow.
    #[test]
    fn throttles_slow_records() {
        let queue = Queue::new(true);
        let (l1, l2, x, q) = (record(0xD1), record(0xD2), record(0xD3), record(0xD4));
        for slow in [&l1, &l2, &x] {
            queue.start(slow, EARLY, true);
        }
        queue.start(&q, EARLY, false);
        assert!(same(queue.pop(false, 1).as_ref(), &q));
        assert!(same(queue.pop(false, 1).as_ref(), &l1));
        assert!(l1.slow_taken());
        assert!(queue.pop(false, 1).is_none());
        queue.start(&x, REQUESTED, false);
        assert!(same(queue.pop(false, 1).as_ref(), &x));
        assert!(!x.slow_taken());
        assert!(queue.pop(false, 1).is_none());
        assert_eq!(queue.done(true), None);
        assert!(same(queue.pop(false, 1).as_ref(), &l2));
    }

    /// Spec 09 case 12: a screen worker takes the screen pass and then
    /// nothing; a general worker takes the world's record.
    #[test]
    fn screens_first() {
        let queue = Queue::new(true);
        let world = record(0xE1);
        let pass = Arc::new(Record::new(
            vec![intern("vertex", &[0xE2; 24]), intern("pixel", &[0xE3; 24])],
            Some(GraphicsState {
                target_count: 1,
                topology: 3,
                ..GraphicsState::default()
            }),
        ));
        assert!(pass.screen());
        queue.start(&world, REQUESTED, false);
        queue.start(&pass, REQUESTED, false);
        assert!(same(queue.pop(true, 4).as_ref(), &pass));
        assert!(queue.pop(true, 4).is_none());
        assert!(same(queue.pop(false, 4).as_ref(), &world));
    }

    /// A draw waits for a pipeline in the frame it was first asked for in
    /// and, with waits kept to the first frame, in no later one; without,
    /// in every frame; a record notes the frame of its first ask once.
    #[test]
    fn waits_are_kept_to_the_first_frame() {
        assert!(super::waits_in(5, 5, true));
        assert!(!super::waits_in(6, 5, true));
        assert!(super::waits_in(6, 5, false));
        assert!(super::waits_in(4, 5, true));
        let record = Record::new(Vec::new(), None);
        let frame = crate::frames_begun();
        assert!(record.note_asked());
        assert!(!record.note_asked());
        assert!(record.first_frame() >= frame);
        assert!(record.first_frame() <= crate::frames_begun());
    }

    /// With `RAVANA_PIPELINE_RUSH=0`, a record no worker will take is
    /// dropped while its pipeline is being made, the call waiting only
    /// within the frame's budget and coming back with nothing made while
    /// its patience lasts; once its patience since it was first asked for
    /// has run out, the draw asking makes it, and what came of it stands.
    /// Patience is given per call, so no clock the machine's load can slow
    /// decides the outcome.
    #[test]
    fn asks_recover() {
        let record = Arc::new(Record::new(Vec::new(), None));
        record.set_priority(MAKING);
        let dropped = super::dropped_being_made();
        let small = |_| Duration::from_millis(20);
        let patient = Duration::from_secs(3_600);
        let held = fresh_hold();
        assert!(super::ask_patiently(&record, patient, (false, false), (small, &held)).is_none());
        assert!(record.result().is_none());
        assert!(super::dropped_being_made() > dropped);
        assert!(
            super::ask_patiently(&record, Duration::ZERO, (false, false), (small, &held)).is_none()
        );
        assert!(record.result().is_some_and(Result::is_err));
        assert_eq!(record.priority(), MAKING);
    }

    /// By default a record no worker will take is dropped past its
    /// patience as well: nothing is made on the asking thread, each such
    /// call is counted late and the record is found late once. Patience is
    /// given per call, so no clock the machine's load can slow decides the
    /// outcome.
    #[test]
    fn late_asks_make_nothing() {
        use std::sync::atomic::Ordering;
        let record = Arc::new(Record::new(Vec::new(), None));
        record.set_priority(MAKING);
        let small = |_| Duration::from_millis(20);
        let held = fresh_hold();
        let patient = Duration::from_secs(3_600);
        assert!(super::ask_patiently(&record, patient, (true, false), (small, &held)).is_none());
        let late = super::LATE_CALLS.load(Ordering::Relaxed);
        assert!(
            super::ask_patiently(&record, Duration::ZERO, (true, false), (small, &held)).is_none()
        );
        assert!(
            super::ask_patiently(&record, Duration::ZERO, (true, false), (small, &held)).is_none()
        );
        assert!(record.result().is_none());
        assert!(super::LATE_CALLS.load(Ordering::Relaxed) >= late + 2);
        assert!(!record.note_late());
        assert_eq!(record.priority(), MAKING);
    }

    /// With passes waiting, a compute dispatch whose pipeline a worker
    /// finishes 60 ms after the dispatch moved it to the front waits for it,
    /// whatever its budget of 1 ms says, and is not dropped, its record
    /// moved to the front of the workers' queue once; an ordinary draw on
    /// the same budget is dropped at once, and without passes waiting so is
    /// the dispatch, long before its worker finishes 2 s on. The first
    /// worker starts its 60 ms only once the record is at the front, so a
    /// test thread held up by a loaded machine still finds no result before
    /// it asks.
    #[test]
    fn passes_wait_for_their_pipelines() {
        let tiny = |_| Duration::from_millis(1);
        let patient = Duration::from_secs(3_600);
        let held = fresh_hold();
        let dispatch = record(0xC1);
        dispatch.set_priority(MAKING);
        let worker = {
            let record = Arc::clone(&dispatch);
            std::thread::spawn(move || {
                let begun = Instant::now();
                while !record.is_late() && begun.elapsed() < Duration::from_secs(10) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                std::thread::sleep(Duration::from_millis(60));
                record.publish(Err(Arc::from("made")));
            })
        };
        let dropped = super::dropped_being_made();
        let started = Instant::now();
        assert!(super::ask_patiently(&dispatch, patient, (true, true), (tiny, &held)).is_none());
        assert!(started.elapsed() >= Duration::from_millis(40));
        assert!(dispatch.result().is_some());
        assert!(!dispatch.note_late());
        worker.join().unwrap();
        let draw = Arc::new(Record::new(Vec::new(), None));
        draw.set_priority(MAKING);
        assert!(super::ask_patiently(&draw, patient, (true, true), (tiny, &held)).is_none());
        assert!(draw.result().is_none());
        assert!(super::dropped_being_made() > dropped);
        let unwaited = record(0xC2);
        unwaited.set_priority(MAKING);
        let worker = {
            let record = Arc::clone(&unwaited);
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(2));
                record.publish(Err(Arc::from("made")));
            })
        };
        let before = super::dropped_being_made();
        assert!(super::ask_patiently(&unwaited, patient, (true, false), (tiny, &held)).is_none());
        assert!(unwaited.result().is_none());
        assert!(super::dropped_being_made() > before);
        worker.join().unwrap();
    }

    /// A pass over the screen of shaders of `tag`'s bytes.
    fn pass(tag: u8) -> Arc<Record> {
        Arc::new(Record::new(
            vec![
                intern("vertex", &shader_bytes("vertex", tag)),
                intern("pixel", &shader_bytes("pixel", tag)),
            ],
            Some(GraphicsState {
                target_count: 1,
                topology: 3,
                ..GraphicsState::default()
            }),
        ))
    }

    /// A late record goes to the front of the list it waits in, an early
    /// one to the front of the asked list with its early entry dropped when
    /// popped, one new to the queue counted, a screen pass to the front of
    /// the screen list; one being made or made stays; a burst takes asked
    /// records alone.
    #[test]
    fn late_records_go_to_the_front() {
        let queue = Queue::new(true);
        let (a, b, c, d) = (record(0xA1), record(0xA2), record(0xA3), record(0xA4));
        queue.start(&a, REQUESTED, false);
        queue.start(&b, REQUESTED, false);
        queue.start(&c, EARLY, false);
        queue.start(&d, REQUESTED, false);
        assert!(queue.rush(&d));
        assert!(queue.rush(&c));
        assert_eq!(c.priority(), REQUESTED);
        assert_eq!(queue.queued(), 4);
        assert!(same(queue.pop_asked().as_ref(), &c));
        assert!(same(queue.pop_asked().as_ref(), &d));
        assert!(!queue.rush(&d));
        assert!(same(queue.pop(false, 4).as_ref(), &a));
        assert!(same(queue.pop_asked().as_ref(), &b));
        assert!(queue.pop_asked().is_none());
        assert!(queue.pop(false, 4).is_none());
        let fresh = record(0xA5);
        assert!(queue.rush(&fresh));
        assert_eq!(queue.queued(), 5);
        let made = record(0xA6);
        made.publish(Err(Arc::from("made for the test")));
        assert!(!queue.rush(&made));
        let (first, second) = (pass(0xA7), pass(0xA8));
        assert!(first.screen() && second.screen());
        queue.start(&first, REQUESTED, false);
        queue.start(&second, REQUESTED, false);
        assert!(queue.rush(&second));
        assert!(same(queue.pop(true, 4).as_ref(), &second));
        assert!(same(queue.pop(true, 4).as_ref(), &first));
        assert!(same(queue.pop_asked().as_ref(), &fresh));
        assert_eq!(queue.queued(), 7);
    }

    /// A worker for a burst is wanted only while every general worker is
    /// busy, four at most, and never without general workers.
    #[test]
    fn bursts_only_while_all_are_busy() {
        assert!(burst_wanted(8, 8, 0));
        assert!(burst_wanted(8, 8, 3));
        assert!(!burst_wanted(8, 8, 4));
        assert!(!burst_wanted(7, 8, 0));
        assert!(!burst_wanted(0, 0, 0));
    }

    /// Spec 09 3.8: shared, a wait reserves what is left of the frame's
    /// budget, so a second finds none, and gives back what it did not wait;
    /// a new frame starts again; not shared, only what was waited counts.
    #[test]
    fn budgets_frames() {
        let cell = Mutex::new(Spent {
            frame: 0,
            time: Duration::ZERO,
        });
        let budget = Duration::from_millis(10);
        let left = reserve(&cell, budget, 7, true);
        assert_eq!(left, budget);
        assert_eq!(reserve(&cell, budget, 7, true), Duration::ZERO);
        settle(&cell, 7, (left, Duration::from_millis(3)), true);
        assert_eq!(reserve(&cell, budget, 7, true), Duration::from_millis(7));
        assert_eq!(reserve(&cell, budget, 8, true), budget);
        let left = reserve(&cell, budget, 9, false);
        assert_eq!(left, budget);
        settle(&cell, 9, (left, Duration::from_millis(4)), false);
        assert_eq!(reserve(&cell, budget, 9, false), Duration::from_millis(6));
        settle(&cell, 8, (left, Duration::from_millis(4)), false);
        assert_eq!(reserve(&cell, budget, 9, false), Duration::from_millis(6));
    }

    /// Spec 09 3.8's budgets: half a second for ordinary pipelines, compute
    /// ones among them unless their switch gives them a budget of their
    /// own, and ten for passes over the screen, a switch set standing over
    /// each; a pass over the screen or a compute pipeline is a kind of its
    /// own only as its own budget or passes waiting make it one.
    #[test]
    fn budgets_by_kind() {
        assert_eq!(Kind::Ordinary.milliseconds(None), 500);
        assert_eq!(Kind::Screen.milliseconds(None), 10_000);
        assert_eq!(Kind::Compute.milliseconds(None), 500);
        assert_eq!(Kind::Compute.milliseconds(Some(40)), 40);
        assert_eq!(Kind::Ordinary.milliseconds(Some(0)), 0);
        assert_eq!(Kind::by(&record(91), (true, false)), Kind::Ordinary);
        assert_eq!(Kind::by(&record(91), (false, true)), Kind::Compute);
        assert_eq!(Kind::by(&pass(92), (false, true)), Kind::Ordinary);
        assert_eq!(Kind::by(&pass(92), (true, false)), Kind::Screen);
        let empty = Record::new(Vec::new(), None);
        assert_eq!(Kind::of(&empty), Kind::Ordinary);
    }

    /// A dispatch whose pipeline is made 50 ms after it asks waits for it
    /// within the compute budget instead of being dropped.
    #[test]
    fn dispatches_wait_for_their_pipelines() {
        let record = record(92);
        record.set_priority(MAKING);
        let spent = Mutex::new(Spent {
            frame: 0,
            time: Duration::ZERO,
        });
        let held = Mutex::new(Held {
            frame: 0,
            since: None,
        });
        let maker = Arc::clone(&record);
        let making = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            maker.publish(Err(Arc::from("made for the test")));
        });
        let started = Instant::now();
        let made = within(
            &record,
            Kind::Compute,
            Duration::from_secs(3),
            (&spent, &held),
        );
        assert!(made.is_some());
        assert!(started.elapsed() >= Duration::from_millis(40));
        assert!(started.elapsed() < Duration::from_secs(2));
        let _ = making.join();
    }

    /// Waits may hold a frame 20 s from its first wait: 19 s on, one is
    /// left; past 20 s none; a new frame starts the clock again.
    #[test]
    fn stops_waiting_on_a_long_held_frame() {
        let held = Mutex::new(Held {
            frame: 0,
            since: None,
        });
        let first = Instant::now();
        assert_eq!(hold_left(&held, 5, first), MOST_HELD);
        assert_eq!(
            hold_left(&held, 5, first + Duration::from_secs(19)),
            Duration::from_secs(1)
        );
        assert_eq!(
            hold_left(&held, 5, first + Duration::from_secs(21)),
            Duration::ZERO
        );
        assert_eq!(
            hold_left(&held, 6, first + Duration::from_secs(21)),
            MOST_HELD
        );
    }

    /// The map of the heads' blend shapes makes the first scene's inputs,
    /// so it is a screen pass started as asked for at its creation.
    #[test]
    fn queues_the_head_map_as_asked_for() {
        assert!(SCENE_INPUTS.contains(&"61e54e90adccaf6a"));
        let shader = Arc::new(Shader::new(
            "compute",
            String::from("61e54e90adccaf6a"),
            &[0x61; 24],
        ));
        let record = Arc::new(Record::new(vec![shader], None));
        assert!(record.scene_input() && record.screen());
        assert_eq!(Kind::of(&record), Kind::Screen);
        super::created(&record);
        assert!(record.priority() != NOT_QUEUED || record.result().is_some());
    }

    /// The six pixel shaders that fill lighting lookup tables once make
    /// the first scene's inputs. Their records are screen records even when
    /// they draw rectangle lists with a depth test, so a draw waits for them
    /// and never drops them, and each is started as asked for at its
    /// creation.
    #[test]
    fn queues_the_lighting_table_bakes_as_asked_for() {
        let tables = [
            "a467d848ace5810d",
            "8992ac65c3b6b5eb",
            "f9b6e2728e0628b0",
            "1b86ffadd1d70850",
            "8919e24c5ce2816a",
            "2a0d503ba0532798",
        ];
        let mut state = GraphicsState {
            target_count: 1,
            topology: crate::pipeline::state::RECTANGLES,
            depth_format: 20,
            ..GraphicsState::default()
        };
        state.depth.DepthEnable = true.into();
        assert!(!state.screen_pass());
        for (index, short) in tables.into_iter().enumerate() {
            assert!(SCENE_INPUTS.contains(&short));
            let pixel = Arc::new(Shader::new("pixel", String::from(short), &[0x7A; 24]));
            let vertex = intern("vertex", &[0x7B; 40]);
            let record = Arc::new(Record::new(vec![vertex, pixel], Some(state.clone())));
            assert!(record.scene_input() && record.screen());
            assert_eq!(Kind::of(&record), Kind::Screen);
            if index == 0 {
                super::created(&record);
                assert!(record.priority() != NOT_QUEUED || record.result().is_some());
            }
        }
    }

    /// Spec 09 case 8: a record left out by choice is never queued or
    /// made; asked for twice it has no host pipeline either time and both
    /// are counted; made directly it says why.
    #[test]
    fn leaves_out_on_purpose() {
        let shader = Arc::new(Shader::new(
            "compute",
            String::from(left_out::DEFAULT[0]),
            &[0x02; 24],
        ));
        let record = Arc::new(Record::new(vec![shader], None));
        assert!(record.left_out().is_some());
        let before = super::dropped_left_out();
        super::created(&record);
        assert!(super::ask(&record).is_none());
        assert!(super::ask(&record).is_none());
        assert_eq!(record.priority(), NOT_QUEUED);
        assert!(record.result().is_none());
        assert!(super::dropped_left_out() >= before + 2);
        let made = host_build::make(&record);
        assert!(made.is_err_and(|why| why.starts_with("never built, by choice: ")));
    }

    /// The calls dropped a frame are counted by kind since the counts were
    /// last taken, none for a second without frames.
    #[test]
    fn counts_drops_by_kind() {
        let last = [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)];
        assert_eq!(per_frame([3, 0, 6], &last, 3), [1.0, 0.0, 2.0]);
        assert_eq!(per_frame([3, 0, 6], &last, 3), [0.0, 0.0, 0.0]);
        assert_eq!(per_frame([5, 4, 6], &last, 0), [0.0, 0.0, 0.0]);
        assert_eq!(per_frame([5, 5, 6], &last, 1), [0.0, 1.0, 0.0]);
    }

    /// Spec 09 cases 5 and 7: a first request queues the record and a
    /// worker answers it within seconds; a pipeline with no shaders is
    /// refused, its result present with no host pipeline.
    #[test]
    fn workers_answer_requests() {
        let record = Arc::new(Record::new(Vec::new(), None));
        super::request(&record);
        let made = record.wait(Some(Duration::from_secs(10)));
        assert!(made.is_some_and(Result::is_err));
        assert!(super::ask(&record).is_none());
    }

    /// A draw on a list binding a pipeline asks for its host pipeline and
    /// goes on without waiting, the bind written down with `RAVANA_THIN`
    /// applied first as for a call that is not; a worker refuses a
    /// pipeline with no shaders within seconds.
    #[test]
    fn draws_ask_for_their_pipelines() {
        if crate::host::host().is_none() {
            return;
        }
        let null = std::ptr::null_mut();
        let mut list = null;
        let id = ID3D12GraphicsCommandList::IID;
        assert_eq!(
            unsafe { make_list(0, false, &raw const id, &raw mut list) },
            S_OK
        );
        let head = GraphicsHead {
            root: 0,
            stages: [Bytecode {
                at: std::ptr::null(),
                length: 0,
            }; 5],
        };
        let mut pipeline = null;
        let id = ID3D12PipelineState::IID;
        let made =
            unsafe { create_graphics(null, &raw const head, &raw const id, &raw mut pipeline) };
        assert_eq!(made, S_OK);
        let record = Arc::clone(unsafe { Object::<Pipeline>::state(pipeline) }.record());
        unsafe { set_pipeline(list, pipeline) };
        unsafe { crate::list::thin::settle(list) };
        unsafe { draw(list) };
        let result = record.wait(Some(Duration::from_secs(10)));
        assert!(result.is_some_and(Result::is_err));
        assert_eq!(unsafe { release::<List>(list) }, 0);
        assert_eq!(unsafe { release::<Pipeline>(pipeline) }, 0);
    }
}
