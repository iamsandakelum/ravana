//! The threads that build pipelines, never the game's own. Background
//! workers run on the efficiency cores below normal priority and build the
//! pipelines earlier runs drew with, those their draws waited for first,
//! in the order the game made them; the game draws with a few thousand of
//! the tens of thousands it makes, and the rest are built in `ravana warm`'s
//! processes, so a draw that asks for one finds it in the driver's cache.
//! One more worker, at normal priority on any core, builds only those a
//! draw or dispatch waits for, which background workers also take first.
//! Background building waits while it would leave too little commit, or
//! too little free memory for the game; a build that runs too long has
//! another worker take its place.
//! Counts, build times, free memory and what each worker builds are logged
//! as they go.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_shader::native::RootParameter;
use ravana_sys::cpu::{self, Priority};

use crate::pipeline::describe::{Description, METHODS, Method};
use crate::pipeline::make::{self, Pipeline, Timing};
use crate::pipeline::why::Why;
use crate::pipeline::{cache, library, program};

/// The stack each worker gets: translation recurses through the blocks.
const STACK: usize = 64 << 20;

/// The most background workers made by default: each driver compile can
/// take hundreds of megabytes, so a few at once.
const MOST_WORKERS: usize = 4;

/// How often progress is logged while workers are busy.
const REPORT_EVERY: Duration = Duration::from_secs(5);

/// How many reasons for missing pipelines are listed at most.
const LISTED: usize = 16;

/// The free physical memory background builds leave the game, in MiB
/// unless `RAVANA_PIPELINE_FREE_MIB` says otherwise. Under it Windows takes
/// the game's own pages to make room, and its frames take seconds: a story
/// load that built one large compute pipeline after another with 0.3 to
/// 0.7 GiB free ran at 0.7 frames a second until memory came back.
const FREE_FLOOR_MIB: u64 = 1024;

/// What one build is taken to use of physical memory at most: measured in
/// `ravana warm`'s processes, half of 361 builds took under 14 MiB, 99 in
/// 100 under 492 MiB and the largest 591 MiB.
const BUILD_RAM: u64 = 640 << 20;

/// The free commit background builds leave, in MiB unless
/// `RAVANA_PIPELINE_COMMIT_MIB` says otherwise: when commit runs out every
/// allocation in the process fails, the driver's compiler's included, so a
/// build that would leave less waits.
const COMMIT_FLOOR_MIB: u64 = 2048;

/// What one build is taken to add to the process's commit at most,
/// reserved from the free commit while it runs.
const BUILD_BYTES: u64 = 512 << 20;

/// Commit reserved by background builds running now.
static RESERVED: AtomicU64 = AtomicU64::new(0);

/// How long a build may run before another worker takes its place.
const BUILD_LIMIT: Duration = Duration::from_secs(60);

/// The most workers started in place of builds that ran too long.
const MOST_REPLACED: usize = 4;

/// Workers started in place of builds that ran too long.
static REPLACED: AtomicUsize = AtomicUsize::new(0);

/// What a worker builds: the pipeline's name, since when, and whether
/// another worker has taken its place.
#[derive(Debug, Clone)]
struct Busy {
    /// The pipeline's name.
    name: String,
    /// When the build began.
    since: Instant,
    /// Whether another worker took this one's place.
    replaced: bool,
}

/// What each worker builds, by its number.
static BUSY: Mutex<Vec<Option<Busy>>> = Mutex::new(Vec::new());

/// Notes that worker `index` builds the pipeline named `name` from now, or
/// nothing with `None`; whether another worker took its place meanwhile.
fn note_busy(index: usize, name: Option<String>) -> bool {
    let mut busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
    if busy.len() <= index {
        busy.resize(index + 1, None);
    }
    let replaced = busy[index].as_ref().is_some_and(|was| was.replaced);
    busy[index] = name.map(|name| Busy {
        name,
        since: Instant::now(),
        replaced: false,
    });
    replaced
}

/// Has another worker take the place of each build that has run longer
/// than [`BUILD_LIMIT`], up to [`MOST_REPLACED`] in all, logging each.
fn replace_overdue(pool: &'static Pool) {
    let overdue: Vec<(usize, String, f64)> = {
        let mut busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
        busy.iter_mut()
            .enumerate()
            .filter_map(|(index, building)| {
                let building = building.as_mut()?;
                if building.replaced || building.since.elapsed() < BUILD_LIMIT {
                    return None;
                }
                building.replaced = true;
                Some((
                    index,
                    building.name.clone(),
                    building.since.elapsed().as_secs_f64(),
                ))
            })
            .collect()
    };
    for (index, name, seconds) in overdue {
        let replacing = REPLACED.fetch_add(1, Ordering::AcqRel) < MOST_REPLACED;
        tracing::warn!(target: "pipelines", worker = index, pipeline = name, seconds = format_args!("{seconds:.0}"), replacing, "a pipeline build has run past its limit; another worker takes its place");
        if replacing {
            let next = BUSY
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .len()
                .max(index + 1);
            spawn(pool, next, false);
        }
    }
}

/// A background build's right to run: [`BUILD_BYTES`] of commit, and
/// [`BUILD_RAM`] of free memory, held back for it until dropped.
#[derive(Debug)]
struct Admitted;

impl Drop for Admitted {
    /// Gives back what was held back.
    fn drop(&mut self) {
        RESERVED.fetch_sub(BUILD_BYTES, Ordering::AcqRel);
    }
}

/// How long a background worker waits before looking at free memory again.
const MEMORY_RETRY: Duration = Duration::from_secs(1);

/// How much more than the floor must be free before waiting workers go
/// on, so they do not stop and start around it.
const RESUME_MARGIN: u64 = 512 << 20;

/// Whether background workers are waiting for memory, for the log.
static SHORT_OF_MEMORY: AtomicBool = AtomicBool::new(false);

/// A floor of `default_mib` MiB, or of the MiB the environment variable
/// `name` gives, in bytes.
fn floor(name: &str, default_mib: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(default_mib)
        << 20
}

/// The free physical memory background builds leave the game, in bytes.
fn free_floor() -> u64 {
    static FLOOR: OnceLock<u64> = OnceLock::new();
    *FLOOR.get_or_init(|| floor("RAVANA_PIPELINE_FREE_MIB", FREE_FLOOR_MIB))
}

/// The free commit background builds leave, in bytes.
fn commit_floor() -> u64 {
    static FLOOR: OnceLock<u64> = OnceLock::new();
    *FLOOR.get_or_init(|| floor("RAVANA_PIPELINE_COMMIT_MIB", COMMIT_FLOOR_MIB))
}

/// Free commit and free physical memory, in bytes.
#[derive(Debug, Clone, Copy)]
struct Free {
    /// Commit the PC can still promise.
    commit: u64,
    /// Physical memory free or on standby.
    physical: u64,
}

/// Whether the PC itself is too short for one more build: it would leave
/// less than the floors of commit or of free memory, by `margin` more
/// once building waits.
fn short(free: Free, margin: u64) -> bool {
    free.commit < commit_floor() + margin + BUILD_BYTES
        || free.physical < free_floor() + margin + BUILD_RAM
}

/// Whether one more build fits beside the `running` ones, each of which
/// holds back its share.
fn fits(free: Free, running: u64) -> bool {
    free.commit.saturating_sub(BUILD_BYTES * (running + 1)) >= commit_floor()
        && free.physical.saturating_sub(BUILD_RAM * (running + 1)) >= free_floor()
}

/// A background build's right to start now, or `None` when it may not
/// yet: not while it would leave less than [`commit_floor`] of commit or
/// [`free_floor`] of free memory, [`RESUME_MARGIN`] more once waiting, nor
/// while builds running now hold back the rest. Logs when building stops
/// for memory and when it goes on, with the figures.
fn admit() -> Option<Admitted> {
    let Ok(status) = ravana_sys::memory::status() else {
        RESERVED.fetch_add(BUILD_BYTES, Ordering::AcqRel);
        return Some(Admitted);
    };
    let free = Free {
        commit: status.commit_available,
        physical: status.available_physical,
    };
    let waiting = SHORT_OF_MEMORY.load(Ordering::Acquire);
    let short = short(free, if waiting { RESUME_MARGIN } else { 0 });
    if SHORT_OF_MEMORY.swap(short, Ordering::AcqRel) != short {
        let (commit_mib, free_mib) = (free.commit >> 20, free.physical >> 20);
        if short {
            tracing::info!(target: "pipelines", commit_mib, free_mib, commit_floor_mib = commit_floor() >> 20, free_floor_mib = free_floor() >> 20, "background pipeline building waits: a build would leave too little memory");
        } else {
            tracing::info!(target: "pipelines", commit_mib, free_mib, "background pipeline building goes on");
        }
    }
    let running = RESERVED.load(Ordering::Acquire) / BUILD_BYTES;
    if short || !fits(free, running) {
        return None;
    }
    RESERVED.fetch_add(BUILD_BYTES, Ordering::AcqRel);
    Some(Admitted)
}

/// Pipelines waiting for a worker.
#[derive(Debug, Default)]
struct Queue {
    /// Those a pass over the whole screen waits for, before any other.
    screen: VecDeque<Arc<Pipeline>>,
    /// Those another draw or dispatch waits for, first come first served.
    wanted: VecDeque<Arc<Pipeline>>,
    /// Those earlier runs' draws waited for, in the order the game made
    /// them.
    earlier: VecDeque<Arc<Pipeline>>,
    /// The rest, in the order the game made them.
    background: VecDeque<Arc<Pipeline>>,
}

/// The workers' shared state.
#[derive(Debug)]
struct Pool {
    /// The efficiency cores background workers keep to.
    efficiency: Arc<[u32]>,
    /// The pipelines waiting.
    queue: Mutex<Queue>,
    /// Wakes background workers: any pipeline queued.
    ready: Condvar,
    /// Wakes the urgent worker: a pipeline a draw waits for queued.
    urgent: Condvar,
    /// Workers building right now.
    busy: AtomicUsize,
}

/// Build times in powers of two of microseconds.
#[derive(Debug)]
struct Histogram {
    /// Counts per bucket: bucket `b` holds times below `2^b` microseconds.
    buckets: [AtomicU64; 40],
    /// The longest time seen, in microseconds.
    most: AtomicU64,
}

impl Histogram {
    /// An empty histogram.
    const fn new() -> Self {
        Self {
            buckets: [const { AtomicU64::new(0) }; 40],
            most: AtomicU64::new(0),
        }
    }

    /// Counts `time`.
    fn add(&self, time: Duration) {
        let micros = u64::try_from(time.as_micros()).unwrap_or(u64::MAX);
        let bucket = usize::try_from(micros.bit_width()).unwrap_or(0);
        if let Some(bucket) = self.buckets.get(bucket.min(39)) {
            bucket.fetch_add(1, Ordering::Relaxed);
        }
        self.most.fetch_max(micros, Ordering::Relaxed);
    }

    /// How many times were counted.
    fn count(&self) -> u64 {
        self.buckets
            .iter()
            .map(|bucket| bucket.load(Ordering::Relaxed))
            .sum()
    }

    /// The upper bound of the bucket holding fraction `part` of the times,
    /// in milliseconds.
    fn quantile(&self, part: f64) -> f64 {
        let total = self.count();
        if total == 0 {
            return 0.0;
        }
        let wanted = (f64_of(total) * part).ceil();
        let mut seen = 0;
        for (bucket, count) in self.buckets.iter().enumerate() {
            seen += count.load(Ordering::Relaxed);
            if f64_of(seen) >= wanted {
                return f64_of(1_u64 << bucket.min(63)) / 1000.0;
            }
        }
        f64_of(self.most.load(Ordering::Relaxed)) / 1000.0
    }

    /// The upper bound of the bucket holding fraction `part` of the times,
    /// in microseconds.
    fn quantile_us(&self, part: f64) -> f64 {
        self.quantile(part) * 1000.0
    }

    /// The longest time seen, in milliseconds.
    fn most_ms(&self) -> f64 {
        f64_of(self.most.load(Ordering::Relaxed)) / 1000.0
    }
}

/// `value` as a float, rounded as floats do.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts and times are reported, not computed with"
)]
fn f64_of(value: u64) -> f64 {
    value as f64
}

/// What the workers and the creation calls have done.
#[derive(Debug)]
struct Stats {
    /// Creation calls per method.
    calls: [AtomicU64; METHODS],
    /// New pipelines per method.
    created: [AtomicU64; METHODS],
    /// Calls declined per method, which the game then makes another way.
    declined: [AtomicU64; METHODS],
    /// Pipelines built, per method.
    built: [AtomicU64; METHODS],
    /// Pipelines with no PC pipeline, per method.
    refused: [AtomicU64; METHODS],
    /// Pipelines not built because a program of theirs is left out.
    left_out: AtomicU64,
    /// Why pipelines were refused or declined: count and an example.
    reasons: Mutex<Option<HashMap<String, (u64, String)>>>,
    /// Time spent on programs per pipeline.
    programs: Histogram,
    /// Time spent making PC pipelines, per method.
    pipelines: [Histogram; METHODS],
    /// Time the game's threads spent in creation calls.
    call_times: Histogram,
    /// When progress was last logged, in milliseconds from the first
    /// build.
    reported: AtomicU64,
    /// When the reasons were last listed, in milliseconds from the first
    /// build.
    listed: AtomicU64,
}

/// The counts.
static STATS: Stats = Stats {
    calls: [const { AtomicU64::new(0) }; METHODS],
    created: [const { AtomicU64::new(0) }; METHODS],
    declined: [const { AtomicU64::new(0) }; METHODS],
    built: [const { AtomicU64::new(0) }; METHODS],
    refused: [const { AtomicU64::new(0) }; METHODS],
    left_out: AtomicU64::new(0),
    reasons: Mutex::new(None),
    programs: Histogram::new(),
    pipelines: [const { Histogram::new() }; METHODS],
    call_times: Histogram::new(),
    reported: AtomicU64::new(0),
    listed: AtomicU64::new(0),
};

/// How often the reasons for missing pipelines are listed.
const LIST_EVERY: Duration = Duration::from_secs(30);

/// Times a creation call on the game's thread, from its start until it
/// is dropped.
#[derive(Debug)]
pub(crate) struct CallTimer(Instant);

impl CallTimer {
    /// Starts timing.
    pub(crate) fn start() -> Self {
        Self(Instant::now())
    }
}

impl Drop for CallTimer {
    /// Counts the call's time.
    fn drop(&mut self) {
        STATS.call_times.add(self.0.elapsed());
    }
}

/// Starts the workers before the game makes its first pipeline.
pub(crate) fn start() {
    let _ = pool();
}

/// When the first pipeline was made.
static STARTED: OnceLock<Instant> = OnceLock::new();

/// Counts a creation call of `method`, new or not.
pub(crate) fn called(method: Method, new: bool) {
    STATS.calls[method.index()].fetch_add(1, Ordering::Relaxed);
    if new {
        STATS.created[method.index()].fetch_add(1, Ordering::Relaxed);
    }
}

/// Counts a call of `method` declined for `why`.
pub(crate) fn declined(method: Method, why: &Why) {
    STATS.calls[method.index()].fetch_add(1, Ordering::Relaxed);
    STATS.declined[method.index()].fetch_add(1, Ordering::Relaxed);
    note(why, &format!("declined at {:#x}", method.slot()));
}

/// Counts `why` and logs it the first time it is seen, with `example`.
fn note(why: &Why, example: &str) {
    let reason = why.to_string();
    let mut reasons = STATS.reasons.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = reasons
        .get_or_insert_with(HashMap::new)
        .entry(reason.clone())
        .or_insert_with(|| (0, example.to_owned()));
    entry.0 += 1;
    if entry.0 == 1 {
        tracing::info!(target: "pipelines", kind = why.kind(), %reason, example, "a pipeline has no PC pipeline");
    }
}

/// How many programs whose root parameters a recipe leaves out are named
/// in the log.
const SKIPPED_NAMED: usize = 16;

/// Logs root parameters the recipe of the program of container `digest`
/// leaves out, for the first few programs.
pub(crate) fn note_skipped(skipped: &[RootParameter], digest: &[u8; 16]) {
    static SEEN: Mutex<Vec<[u8; 16]>> = Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    if seen.len() >= SKIPPED_NAMED || seen.contains(digest) {
        return;
    }
    seen.push(*digest);
    let program = format!("{:032x}", u128::from_be_bytes(*digest));
    for parameter in skipped {
        tracing::warn!(target: "pipelines", program, kind = ?parameter.kind, user_data = parameter.user_data, dwords = parameter.dwords, slot = parameter.slot, "a root parameter no context carries");
    }
}

/// The number of background workers: `RAVANA_PIPELINE_WORKERS`, or half
/// the efficiency cores, at least two and at most [`MOST_WORKERS`].
fn worker_count(efficiency: usize) -> usize {
    std::env::var("RAVANA_PIPELINE_WORKERS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or((efficiency / 2).clamp(2, MOST_WORKERS))
        .clamp(1, 64)
}

/// Which pipelines nothing waits for yet are built in the game's process,
/// as `RAVANA_PIPELINES` asks: those earlier runs drew with or waited for
/// (the default), `all` of them, or none (`wanted`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ahead {
    /// Those earlier runs drew with or waited for.
    Drawn,
    /// Every one.
    All,
    /// None.
    Wanted,
}

/// What `RAVANA_PIPELINES` asks to build ahead of a draw.
fn ahead() -> Ahead {
    static AHEAD: OnceLock<Ahead> = OnceLock::new();
    *AHEAD.get_or_init(|| match std::env::var("RAVANA_PIPELINES").as_deref() {
        Ok("all") => Ahead::All,
        Ok("wanted") => Ahead::Wanted,
        _ => Ahead::Drawn,
    })
}

/// Whether `pipeline` is built before a draw asks for it, and first: in
/// the game's process only those earlier runs drew with or waited for are,
/// unless `RAVANA_PIPELINES` asks otherwise; `ravana warm` builds the
/// rest into the driver's cache, so a draw that asks finds them quickly.
fn built_ahead(pipeline: &Pipeline) -> Option<bool> {
    let key = pipeline.key();
    let waited = super::history::WAITED.earlier(key);
    match ahead() {
        Ahead::All => Some(waited),
        Ahead::Drawn if waited || super::history::USED.earlier(key) => Some(waited),
        Ahead::Drawn | Ahead::Wanted => None,
    }
}

/// The pool, its workers started the first time.
fn pool() -> &'static Pool {
    static POOL: OnceLock<Pool> = OnceLock::new();
    static STARTED_WORKERS: std::sync::Once = std::sync::Once::new();
    let pool = POOL.get_or_init(|| Pool {
        efficiency: Arc::from(cpu::efficiency_sets().unwrap_or_default()),
        queue: Mutex::new(Queue::default()),
        ready: Condvar::new(),
        urgent: Condvar::new(),
        busy: AtomicUsize::new(0),
    });
    STARTED_WORKERS.call_once(|| {
        let count = worker_count(pool.efficiency.len());
        for index in 0..=count {
            spawn(pool, index, index == count);
        }
        tracing::info!(target: "pipelines", workers = count, efficiency_cores = pool.efficiency.len(), "pipeline workers started");
    });
    pool
}

/// Starts worker `index` of `pool`, the urgent one or a background one.
fn spawn(pool: &'static Pool, index: usize, urgent: bool) {
    let name = if urgent {
        String::from("ravana pipelines urgent")
    } else {
        format!("ravana pipelines {index}")
    };
    let spawned = std::thread::Builder::new()
        .name(name)
        .stack_size(STACK)
        .spawn(move || run(pool, index, urgent));
    if let Err(error) = spawned {
        tracing::error!(target: "pipelines", %error, "no thread to build pipelines");
    }
}

/// Queues `pipeline` for building in the background.
pub(crate) fn submit(pipeline: Arc<Pipeline>) {
    let _ = STARTED.get_or_init(Instant::now);
    let Some(earlier) = built_ahead(&pipeline) else {
        return;
    };
    let pool = pool();
    {
        let mut queue = pool.queue.lock().unwrap_or_else(PoisonError::into_inner);
        if earlier {
            queue.earlier.push_back(pipeline);
        } else {
            queue.background.push_back(pipeline);
        }
    }
    pool.ready.notify_one();
}

/// Queues `pipeline` ahead of everything nothing waits for, a pass over
/// the screen ahead of the rest, and notes in the list kept for later runs
/// that a draw waited for it.
pub(crate) fn want(pipeline: &Arc<Pipeline>) {
    super::history::WAITED.note(pipeline.key());
    let pool = pool();
    {
        let mut queue = pool.queue.lock().unwrap_or_else(PoisonError::into_inner);
        if pipeline.covers_screen() {
            queue.screen.push_back(Arc::clone(pipeline));
        } else {
            queue.wanted.push_back(Arc::clone(pipeline));
        }
    }
    pool.urgent.notify_one();
    pool.ready.notify_one();
}

/// The next pipeline for a worker, waiting for one; an urgent worker takes
/// only wanted ones, and gives up after [`REPORT_EVERY`] with none so the
/// counts are logged while nothing is built.
fn next(pool: &Pool, urgent: bool) -> Option<Arc<Pipeline>> {
    let mut queue = pool.queue.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        if let Some(pipeline) = queue
            .screen
            .pop_front()
            .or_else(|| queue.wanted.pop_front())
        {
            return Some(pipeline);
        }
        if !urgent
            && let Some(pipeline) = queue
                .earlier
                .pop_front()
                .or_else(|| queue.background.pop_front())
        {
            return Some(pipeline);
        }
        if urgent {
            let (waited, timeout) = pool
                .urgent
                .wait_timeout(queue, REPORT_EVERY)
                .unwrap_or_else(PoisonError::into_inner);
            if timeout.timed_out() && waited.screen.is_empty() && waited.wanted.is_empty() {
                return None;
            }
            queue = waited;
        } else {
            queue = pool
                .ready
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Puts `pipeline`, taken but not built, back at the front of the
/// background queue, and waits until a pipeline is queued or
/// [`MEMORY_RETRY`] passes.
fn put_back(pool: &Pool, pipeline: Arc<Pipeline>) {
    let mut queue = pool.queue.lock().unwrap_or_else(PoisonError::into_inner);
    queue.background.push_front(pipeline);
    let _ = pool
        .ready
        .wait_timeout(queue, MEMORY_RETRY)
        .unwrap_or_else(PoisonError::into_inner);
}

/// Worker `index` of `pool`: builds pipelines until the process ends, or
/// until a build of its ran so long that another worker took its place.
/// Background workers keep to the efficiency cores below normal priority.
fn run(pool: &'static Pool, index: usize, urgent: bool) {
    let priority = if urgent {
        Priority::Normal
    } else {
        let _ = cpu::keep_current_thread_on(&pool.efficiency);
        Priority::BelowNormal
    };
    let _ = cpu::set_current_thread_priority(priority);
    loop {
        let Some(pipeline) = next(pool, urgent) else {
            if STARTED.get().is_some() {
                report(pool, false);
            }
            continue;
        };
        let admitted = if urgent || pipeline.is_wanted() {
            None
        } else if let Some(admitted) = admit() {
            Some(admitted)
        } else {
            put_back(pool, pipeline);
            report(pool, false);
            continue;
        };
        let Some(description) = pipeline.take() else {
            continue;
        };
        pool.busy.fetch_add(1, Ordering::AcqRel);
        let wanted = pipeline.is_wanted() && !urgent;
        if wanted {
            let _ = cpu::set_current_thread_priority(Priority::Normal);
        }
        note_busy(index, Some(example(&pipeline, &description)));
        let timing = pipeline.build(&description);
        let replaced = note_busy(index, None);
        if wanted {
            let _ = cpu::set_current_thread_priority(priority);
        }
        drop(admitted);
        finished(&pipeline, &description, timing);
        let idle = pool.busy.fetch_sub(1, Ordering::AcqRel) == 1;
        report(pool, idle);
        if replaced && !urgent {
            return;
        }
    }
}

/// Counts a pipeline a worker finished from `description` in `timing`.
fn finished(pipeline: &Pipeline, description: &Description, timing: Timing) {
    STATS.programs.add(timing.programs);
    let method = pipeline.method().index();
    match pipeline.built() {
        Some(Ok(_)) => {
            STATS.pipelines[method].add(timing.pipeline);
            STATS.built[method].fetch_add(1, Ordering::Relaxed);
        }
        Some(Err(why)) if why.is_left_out() => {
            STATS.left_out.fetch_add(1, Ordering::Relaxed);
        }
        Some(Err(why)) => {
            STATS.refused[method].fetch_add(1, Ordering::Relaxed);
            note(why, &example(pipeline, description));
        }
        None => {}
    }
}

/// The sum of `counts`.
fn total(counts: &[AtomicU64; METHODS]) -> u64 {
    counts
        .iter()
        .map(|count| count.load(Ordering::Relaxed))
        .sum()
}

/// Pipelines built in the game's process so far.
pub(crate) fn built() -> u64 {
    total(&STATS.built)
}

/// What each method has made so far, those it was called for: calls, new
/// pipelines, declined, built and refused, and build times.
fn by_method() -> String {
    let load = |counts: &[AtomicU64; METHODS], index: usize| counts[index].load(Ordering::Relaxed);
    Method::ALL
        .iter()
        .filter(|method| load(&STATS.calls, method.index()) > 0)
        .map(|method| {
            let index = method.index();
            let times = &STATS.pipelines[index];
            format!(
                "{:#x}: {} calls, {} new, {} declined, {} built, {} refused, ms p50 {:.1} p90 {:.1} p99 {:.1} max {:.1}",
                method.slot(),
                load(&STATS.calls, index),
                load(&STATS.created, index),
                load(&STATS.declined, index),
                load(&STATS.built, index),
                load(&STATS.refused, index),
                times.quantile(0.5),
                times.quantile(0.9),
                times.quantile(0.99),
                times.most_ms(),
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// `pipeline` named for logs as [`example`] names it, or by its key when
/// it has no description.
pub(crate) fn name(pipeline: &Pipeline) -> String {
    pipeline.description().map_or_else(
        || cache::hex(&pipeline.key()[..8]),
        |description| example(pipeline, description),
    )
}

/// A pipeline named for logs: its shader containers' names where the
/// archive has them, else its key, and the method that made it.
fn example(pipeline: &Pipeline, description: &Description) -> String {
    let library = library::ready();
    let names: Vec<String> = description
        .stages
        .iter()
        .map(|stage| {
            library
                .and_then(|library| library.name(&stage.digest))
                .map_or_else(|| cache::hex(&stage.digest[..6]), ToOwned::to_owned)
        })
        .collect();
    format!("{} from {:#x}", names.join(" + "), pipeline.method().slot())
}

/// Logs progress every [`REPORT_EVERY`], and when the queue runs dry,
/// having another worker take the place of any build that ran too long.
fn report(pool: &'static Pool, idle: bool) {
    replace_overdue(pool);
    let since = STARTED.get().map_or(Duration::ZERO, Instant::elapsed);
    let now = u64::try_from(since.as_millis()).unwrap_or(u64::MAX);
    let last = STATS.reported.load(Ordering::Relaxed);
    let queued = {
        let queue = pool.queue.lock().unwrap_or_else(PoisonError::into_inner);
        queue.background.len() + queue.earlier.len() + queue.wanted.len() + queue.screen.len()
    };
    let drained = idle && queued == 0;
    if queued == 0 && pool.busy.load(Ordering::Acquire) == 0 {
        super::stored::save();
    }
    let due = now.saturating_sub(last) >= u64::try_from(REPORT_EVERY.as_millis()).unwrap_or(5000);
    if !(drained || due)
        || STATS
            .reported
            .compare_exchange(last, now, Ordering::AcqRel, Ordering::Relaxed)
            .is_err()
    {
        return;
    }
    let pipelines = make::count();
    ravana_core::vitals::pipelines(
        u64::try_from(pipelines.saturating_sub(queued)).unwrap_or(u64::MAX),
        u64::try_from(queued).unwrap_or(u64::MAX),
    );
    let [made, kept, refused] = program::counts();
    let memory = ravana_sys::memory::process();
    let free = ravana_sys::memory::status().ok();
    tracing::info!(
        target: "pipelines",
        pipelines,
        built = total(&STATS.built),
        refused = total(&STATS.refused),
        declined = total(&STATS.declined),
        left_out = STATS.left_out.load(Ordering::Relaxed),
        queued,
        programs = format_args!("{made} translated, {kept} from disk, {refused} refused, ms p50 {:.1} p90 {:.1} max {:.1}", STATS.programs.quantile(0.5), STATS.programs.quantile(0.9), STATS.programs.most_ms()),
        memory_mib = format_args!("private {} working set {}", memory.private >> 20, memory.working_set >> 20),
        free_mib = format_args!("commit {} physical {}", free.map_or(0, |status| status.commit_available >> 20), free.map_or(0, |status| status.available_physical >> 20)),
        busy = busy_list(),
        library = library_counts(),
        call_us = format_args!("p50 {:.0} p99 {:.0} max {:.0}", STATS.call_times.quantile_us(0.5), STATS.call_times.quantile_us(0.99), STATS.call_times.most_ms() * 1000.0),
        seconds = since.as_secs(),
        "pipelines"
    );
    tracing::info!(target: "pipelines", "{}", by_method());
    let listed = STATS.listed.load(Ordering::Relaxed);
    let list_due =
        now.saturating_sub(listed) >= u64::try_from(LIST_EVERY.as_millis()).unwrap_or(30_000);
    if (drained || list_due)
        && STATS
            .listed
            .compare_exchange(listed, now, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
    {
        log_reasons();
    }
}

/// What the pipeline library did this run, as one line.
fn library_counts() -> String {
    let counts = super::stored::counts();
    format!(
        "{} loaded, {} added, {} MiB",
        counts.loaded,
        counts.added,
        counts.bytes >> 20
    )
}

/// What each busy worker builds and for how long, as one line.
fn busy_list() -> String {
    let busy = BUSY.lock().unwrap_or_else(PoisonError::into_inner);
    let listed: Vec<String> = busy
        .iter()
        .enumerate()
        .filter_map(|(index, building)| {
            building.as_ref().map(|building| {
                format!(
                    "{index}: {} {:.1} s",
                    building.name,
                    building.since.elapsed().as_secs_f64()
                )
            })
        })
        .collect();
    if listed.is_empty() {
        String::from("none")
    } else {
        listed.join("; ")
    }
}

/// The counts and build times so far, as one line.
#[cfg(test)]
pub(crate) fn summary() -> String {
    format!(
        "built {} · refused {} · programs ms p50 {:.1} p90 {:.1} max {:.1} · {}",
        total(&STATS.built),
        total(&STATS.refused),
        STATS.programs.quantile(0.5),
        STATS.programs.quantile(0.9),
        STATS.programs.most_ms(),
        by_method(),
    )
}

/// Logs every reason pipelines were refused or declined, most common
/// first.
fn log_reasons() {
    let reasons = STATS.reasons.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(reasons) = reasons.as_ref() else {
        return;
    };
    let mut listed: Vec<_> = reasons.iter().collect();
    listed.sort_by_key(|(_, (count, _))| std::cmp::Reverse(*count));
    for (reason, (count, example)) in listed.into_iter().take(LISTED) {
        tracing::info!(target: "pipelines", count, %reason, example, "no PC pipeline");
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Free, Histogram, fits, short, worker_count};

    /// Times fall in power-of-two buckets; quantiles name their upper
    /// bounds.
    #[test]
    fn histograms() {
        let histogram = Histogram::new();
        for millis in [1, 2, 3, 4, 100] {
            histogram.add(Duration::from_millis(millis));
        }
        assert_eq!(histogram.count(), 5);
        assert!((histogram.most_ms() - 100.0).abs() < 0.01);
        let median = histogram.quantile(0.5);
        assert!((2.0..=4.2).contains(&median), "{median}");
        assert!(histogram.quantile(1.0) >= 100.0);
        assert!((Histogram::new().quantile(0.5)).abs() < f64::EPSILON);
    }

    /// Background builds leave the game its free memory and commit: none
    /// starts under the floors, and each one running holds back its share.
    #[test]
    fn builds_leave_memory_to_the_game() {
        if std::env::var_os("RAVANA_PIPELINE_FREE_MIB").is_some()
            || std::env::var_os("RAVANA_PIPELINE_COMMIT_MIB").is_some()
        {
            return;
        }
        let gib = 1_u64 << 30;
        let plenty = Free {
            commit: 40 * gib,
            physical: 8 * gib,
        };
        assert!(!short(plenty, 0));
        assert!(fits(plenty, 0) && fits(plenty, 4));
        let paging = Free {
            commit: 40 * gib,
            physical: gib / 2,
        };
        assert!(short(paging, 0));
        assert!(!fits(paging, 0));
        let room_for_one = Free {
            commit: 40 * gib,
            physical: 2 * gib,
        };
        assert!(fits(room_for_one, 0));
        assert!(!fits(room_for_one, 1));
        let little_commit = Free {
            commit: 2 * gib,
            physical: 8 * gib,
        };
        assert!(short(little_commit, 0));
        assert!(!fits(little_commit, 0));
    }

    /// Half the efficiency cores work, within bounds.
    #[test]
    fn counts_workers() {
        if std::env::var_os("RAVANA_PIPELINE_WORKERS").is_none() {
            assert_eq!(worker_count(16), 4);
            assert_eq!(worker_count(0), 2);
            assert_eq!(worker_count(6), 3);
        }
    }
}
