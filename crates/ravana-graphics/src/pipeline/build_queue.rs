//! The build queue and its workers, spec 09 3.7. Records wait in four
//! lists: passes over the screen a draw asked for, other records a draw
//! asked for, records started early, and early ones known to be slow. A
//! promotion from early to asked for leaves the early entry behind, to be
//! dropped when popped. Workers start at the first use: a general worker
//! takes a screen pass first, then a record asked for, then an early one,
//! then a slow one while fewer than a quarter of the workers make slow
//! ones; two more workers take screen passes only, so passes the title
//! runs once are not lost behind a world's worth of pipelines. General
//! workers run at the lowest priority, screen workers below normal. A
//! worker that empties the queue saves the pipeline library and the play
//! history. Starting the workers on a cold start, when the history's early
//! list is empty, gives the output the count of records waiting, for the
//! hold on a first start. A record an earlier run asked for is started at
//! its creation, and one whose making took a second or more is slow, as
//! the history says, which learns both from this run. A draw waits for its
//! pipeline within the frame's wait budget, spec 09 3.8: a few
//! milliseconds a frame for ordinary pipelines and ten seconds for passes
//! over the screen, each wait reserving what is
//! left of the frame's so other threads of the frame do not wait as well;
//! a draw whose pipeline is still being made when the budget runs out is
//! dropped for that frame and counted. A record first asked for 30 seconds
//! ago with no result yet is made by the draw asking, so a worker that
//! stopped or hangs, or a record the queue lost, does not leave it out for
//! ever; a worker that takes a record made meanwhile does not make it again.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Number, Rule, Text};

use super::host_build::{self, HostPipeline};
use super::record::{EARLY, MAKING, NOT_QUEUED, REQUESTED, Record};

/// The general workers asked for, 1 to 64.
static WORKERS: Number = Number::new("RAVANA_PIPELINE_WORKERS");

/// `1` or `0` force the rules of a PC with little memory on or off.
static LIMITED: Text = Text::new("RAVANA_RESIDENCY_LIMITED");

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

/// Each wait reserves all that is left of the frame's budget unless `0`.
static PIPELINE_WAIT_SHARED: Flag = Flag::new("RAVANA_PIPELINE_WAIT_SHARED", Rule::OnUnlessZero);

/// Every pipeline started early at its creation at `1`.
static EARLY_ALL: Flag = Flag::new("RAVANA_EARLY_ALL", Rule::OnlyIfOne);

/// The screen wait by default.
const SCREEN_WAIT_DEFAULT: i64 = 10_000;

/// The ordinary wait by default: a few milliseconds a frame, so a frame
/// is never held long by pipelines being made.
const PIPELINE_WAIT_DEFAULT: i64 = 4;

/// The memory at or under which a PC has little of it.
const LIMITED_RAM: u64 = 32 << 30;

/// The workers that take screen passes only.
const SCREEN_WORKERS: usize = 2;

/// The queue lengths at which a drained queue says what was made.
const TOLD_PEAK: u64 = 10;

/// Host pipelines made by the workers.
static MADE: AtomicU64 = AtomicU64::new(0);

/// How long after a record was first asked for a draw makes it itself.
const ASK_PATIENCE: Duration = Duration::from_secs(30);

/// What a frame spent of a wait budget.
#[derive(Debug, Clone, Copy)]
struct Spent {
    /// The frame.
    frame: u64,
    /// The time reserved or waited in it.
    time: Duration,
}

/// What the frame spent of the ordinary budget and of the screen one.
static SPENT: [Mutex<Spent>; 2] = [
    Mutex::new(Spent {
        frame: 0,
        time: Duration::ZERO,
    }),
    Mutex::new(Spent {
        frame: 0,
        time: Duration::ZERO,
    }),
];

/// Calls dropped because their pipeline was still being made when the
/// frame's budget ran out.
static BEING_MADE: AtomicU64 = AtomicU64::new(0);

/// Whether a call dropped for its pipeline being made was said.
static BEING_MADE_SAID: AtomicBool = AtomicBool::new(false);

/// Host pipelines draws made themselves after waiting in vain.
static RECOVERED: AtomicU64 = AtomicU64::new(0);

/// How many of those are said.
const RECOVERED_TOLD: u64 = 8;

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
}

impl Queue {
    /// An empty queue; screen passes go to a list of their own when
    /// `screen_waits`.
    pub fn new(screen_waits: bool) -> Self {
        Self {
            lists: Mutex::new(Lists::default()),
            work: Condvar::new(),
            screen_waits,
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
}

/// The general workers for `logical` processors: `asked` clamped to 1 to
/// 64 when given; else three quarters of them, 2 to 8, on a PC with
/// `limited` memory, two thirds of them, 2 to 16, on others.
pub fn general_workers(logical: usize, asked: Option<i64>, limited: bool) -> usize {
    if let Some(asked) = asked {
        return usize::try_from(asked.clamp(1, 64)).unwrap_or(1);
    }
    if limited {
        (logical * 3 / 4).clamp(2, 8)
    } else {
        (logical * 2 / 3).clamp(2, 16)
    }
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

/// Whether the PC has little memory: as `RAVANA_RESIDENCY_LIMITED` forces
/// it, else 32 GiB or less.
fn limited() -> bool {
    match LIMITED.get() {
        Some("1") => true,
        Some("0") => false,
        _ => ravana_sys::memory::status().is_ok_and(|status| status.total_physical <= LIMITED_RAM),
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
        let general = general_workers(logical, WORKERS.get(), limited());
        let slow = slow_limit(logical, SLOW.on());
        let level = if LOWEST.on() { -2 } else { -1 };
        let screens = if screen_waits() { SCREEN_WORKERS } else { 0 };
        let mut started = 0;
        for (number, screens_only) in (0..general)
            .map(|number| (number, false))
            .chain((0..screens).map(|number| (number, true)))
        {
            let kind = if screens_only { "screen pipelines" } else { "pipelines" };
            let spawned = std::thread::Builder::new()
                .name(format!("ravana {kind} {number}"))
                .spawn(move || {
                    let level = if screens_only { -1 } else { level };
                    let _ = ravana_sys::cpu::set_current_thread_level(level);
                    work(screens_only, slow);
                });
            if spawned.is_ok() {
                started += 1;
            }
        }
        tracing::info!(target: "pipelines", general, screens, slow = slow.min(64), started, "pipeline workers started");
        if super::history::cold_start() {
            crate::output::hold::hold_on_first_start(waiting);
        }
        started
    })
}

/// A worker's life: takes the next record, makes it unless a draw made
/// it meanwhile, and publishes what came of it, over and over.
fn work(screens_only: bool, slow_limit: usize) {
    loop {
        let record = QUEUE.next(screens_only, slow_limit);
        let result = record.result().cloned().unwrap_or_else(|| {
            let started = Instant::now();
            let made = host_build::make(&record);
            let ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            super::history::note_made(&record.key_hex(), ms);
            made
        });
        made(&record, result);
    }
}

/// Publishes `result` as `record`'s, ends its slow build if it was one,
/// and when the queue drained, tells what was made and saves the library.
fn made(record: &Record, result: super::record::Made) {
    record.publish(result);
    MADE.fetch_add(1, Ordering::Relaxed);
    if let Some(peak) = QUEUE.done(record.slow_taken()) {
        if peak >= TOLD_PEAK {
            let library = host_build::library().map(super::library::Library::counts);
            tracing::info!(target: "pipelines", made = MADE.load(Ordering::Relaxed), ?library, "the pipeline queue drained");
        }
        host_build::save(false);
        super::history::save();
    }
}

/// Starts making `record` at `priority`: queued for the workers, or made
/// on this thread when no worker could be started and it was not queued.
pub fn start(record: &Arc<Record>, priority: u8) {
    if workers() == 0 {
        if record.priority() == NOT_QUEUED {
            record.set_priority(MAKING);
            let started = Instant::now();
            let result = host_build::make(record);
            tracing::debug!(target: "pipelines", ms = started.elapsed().as_millis(), "a pipeline made on the asking thread");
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

/// Records queued and not made now, as the hold on a first start counts
/// them.
fn waiting() -> usize {
    usize::try_from(queued()).unwrap_or(usize::MAX)
}

/// Starts `record` at its creation where it should be, spec 09 3.16: a
/// record making the first scene's inputs as asked for, so it goes to the
/// screen list; one an earlier run asked for, or any with
/// `RAVANA_EARLY_ALL=1`, as early.
pub fn created(record: &Arc<Record>) {
    if record.scene_input() {
        start(record, REQUESTED);
    } else if EARLY_ALL.on() || super::history::wanted_early(&record.key_hex()) {
        start(record, EARLY);
    }
}

/// Starts making `record` as asked for by a draw or dispatch, without
/// waiting for it.
pub fn request(record: &Arc<Record>) {
    if record.result().is_none() {
        start(record, REQUESTED);
    }
}

/// The host pipeline of `record` for a draw or dispatch, spec 09 3.6:
/// started as asked for when it has none yet, then waited for until made,
/// as every pipeline is until frames have wait budgets, and made on this
/// thread after 30 seconds without it; none when it is refused.
pub fn ask(record: &Arc<Record>) -> Option<Arc<HostPipeline>> {
    ask_patiently(record, ASK_PATIENCE)
}

/// [`ask`], the pipeline made on this thread when `patience` has passed
/// since the record was first asked for without a result, the first
/// result published standing; said for the first few.
fn ask_patiently(record: &Arc<Record>, patience: Duration) -> Option<Arc<HostPipeline>> {
    if record.note_asked() {
        super::history::note_used(&record.key_hex());
    }
    request(record);
    let asked = record.first_asked();
    let made = record
        .result()
        .or_else(|| within_budget(record))
        .or_else(|| {
            (asked.elapsed() >= patience)
                .then(|| recover(record, patience))
                .flatten()
        })?;
    made.as_ref().ok().map(Arc::clone)
}

/// The milliseconds of the wait budget of screen passes when `screen`,
/// else of ordinary pipelines, a frame.
fn budget(screen: bool) -> Duration {
    let milliseconds = if screen {
        SCREEN_WAIT_MS.or(SCREEN_WAIT_DEFAULT)
    } else {
        PIPELINE_WAIT_MS.or(PIPELINE_WAIT_DEFAULT)
    };
    Duration::from_millis(u64::try_from(milliseconds).unwrap_or(0))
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

/// The result of `record` as waited for within the frame's budget, spec
/// 09 3.8, a screen pass on the screen budget while screen passes have
/// one; none when the budget ran out first, the call then dropped for the
/// frame, counted and said once.
fn within_budget(record: &Record) -> Option<&super::record::Made> {
    let screen = record.screen() && screen_waits();
    let cell = &SPENT[usize::from(screen)];
    let shared = PIPELINE_WAIT_SHARED.on();
    let frame = crate::frames_begun();
    let left = reserve(cell, budget(screen), frame, shared);
    let started = Instant::now();
    let made = if left.is_zero() {
        record.result()
    } else {
        record.wait(Some(left))
    };
    settle(cell, frame, (left, started.elapsed().min(left)), shared);
    if made.is_none() {
        BEING_MADE.fetch_add(1, Ordering::Relaxed);
        if !BEING_MADE_SAID.swap(true, Ordering::Relaxed) {
            tracing::info!(target: "pipelines", "calls whose pipelines are still being made are dropped until they are made");
        }
    }
    made
}

/// Makes `record` on this thread, publishing what came of it, as `patience`
/// passed since it was first asked for; said for the first few.
fn recover(record: &Record, patience: Duration) -> Option<&super::record::Made> {
    let count = RECOVERED.fetch_add(1, Ordering::Relaxed) + 1;
    if count <= RECOVERED_TOLD {
        tracing::warn!(target: "pipelines", pipeline = %record.key_hex(), seconds = patience.as_secs(), count, "a pipeline the workers did not make in time is made by the draw asking for it");
    }
    record.publish(host_build::make(record));
    record.result()
}

/// Calls dropped so far because their pipeline was still being made.
pub fn dropped_being_made() -> u64 {
    BEING_MADE.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12PipelineState};
    use windows::core::Interface;

    use std::sync::Mutex;
    use std::time::Instant;

    use super::{Queue, Spent, general_workers, reserve, settle, slow_limit};
    use crate::list::object::{List, make_list};
    use crate::list::state::{draw, set_pipeline};
    use crate::object::{Object, S_OK, release};
    use crate::pipeline::record::{EARLY, MAKING, REQUESTED, Record};
    use crate::pipeline::state::GraphicsState;
    use crate::pipeline::{Bytecode, GraphicsHead, Pipeline, create_graphics, intern};

    /// A record of a compute shader of `tag`'s bytes.
    fn record(tag: u8) -> Arc<Record> {
        Arc::new(Record::new(vec![intern("compute", &[tag; 24])], None))
    }

    /// Whether `left` is the record `right`.
    fn same(left: Option<&Arc<Record>>, right: &Arc<Record>) -> bool {
        left.is_some_and(|left| Arc::ptr_eq(left, right))
    }

    /// Spec 09 case 6: worker counts.
    #[test]
    fn counts_workers() {
        assert_eq!(general_workers(1, None, false), 2);
        assert_eq!(general_workers(24, None, false), 16);
        assert_eq!(general_workers(64, None, false), 16);
        assert_eq!(general_workers(8, Some(0), false), 1);
        assert_eq!(general_workers(8, Some(20), false), 20);
        assert_eq!(general_workers(8, None, true), 6);
        assert_eq!(general_workers(16, None, true), 8);
        assert_eq!(general_workers(24, None, true), 8);
        assert_eq!(general_workers(8, Some(12), true), 12);
        assert_eq!(general_workers(32, None, true), 8);
        assert_eq!(slow_limit(32, true), 4);
        assert_eq!(slow_limit(2, true), 1);
        assert_eq!(slow_limit(2, false), usize::MAX);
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
        assert_eq!(queue.done(false), None);
        assert_eq!(queue.done(false), None);
        assert_eq!(queue.done(false), Some(3));
        assert_eq!(queue.queued(), 0);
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

    /// A record no worker will take is dropped while its pipeline is
    /// being made, waiting no more than the frame's budget; once its
    /// patience since it was first asked for runs out, the draw asking makes
    /// it, and what came of it stands.
    #[test]
    fn asks_recover() {
        let record = Arc::new(Record::new(Vec::new(), None));
        record.set_priority(MAKING);
        let dropped = super::dropped_being_made();
        let started = Instant::now();
        assert!(super::ask_patiently(&record, Duration::from_millis(200)).is_none());
        assert!(started.elapsed() < Duration::from_millis(150));
        assert!(record.result().is_none());
        assert!(super::dropped_being_made() > dropped);
        std::thread::sleep(Duration::from_millis(250));
        assert!(super::ask_patiently(&record, Duration::from_millis(200)).is_none());
        assert!(record.result().is_some_and(Result::is_err));
        assert_eq!(record.priority(), MAKING);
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
    /// goes on without waiting; a worker refuses a pipeline with no
    /// shaders within seconds.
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
        unsafe { draw(list) };
        let result = record.wait(Some(Duration::from_secs(10)));
        assert!(result.is_some_and(Result::is_err));
        assert_eq!(unsafe { release::<List>(list) }, 0);
        assert_eq!(unsafe { release::<Pipeline>(pipeline) }, 0);
    }
}
