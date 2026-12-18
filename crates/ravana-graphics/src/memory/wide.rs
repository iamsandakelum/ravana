//! Helper threads for wide work, spec 01 3.20: kept for what a submission
//! spreads over several threads, its refreshes among them, and started
//! together at the first use, each placed as the write watch places its
//! helpers. Jobs given together are queued, as many helpers woken as can
//! take them, and the giving thread takes jobs as well until none is
//! left, then waits for the last to end; fewer than two run at once on
//! the giving thread. While a submission is prepared, hot mode keeps idle
//! helpers awake a little while after their last job. The relay lands
//! flights on helpers of its own, as the spec keeps threads for landing,
//! so a landing never queues behind a submission's work nor it behind a
//! landing. A job begun to be waited for later goes to the helpers alone,
//! never to a thread giving jobs together, and is run by its waiter when
//! no helper took it by then.

use std::collections::VecDeque;
use std::ops::Range;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use ravana_core::switches::Number;

/// How many helpers to keep: `RAVANA_WIDE_THREADS`, 1 to 32, else three
/// eighths of the logical processors, 2 to 8.
static THREADS: Number = Number::new("RAVANA_WIDE_THREADS");

/// How many threads land flights, the relay's own counted:
/// `RAVANA_LAND_THREADS`, 1 to 16, else a quarter of the logical
/// processors, 1 to 4.
static LAND_THREADS: Number = Number::new("RAVANA_LAND_THREADS");

/// Microseconds a helper looks for jobs awake before it sleeps, and the
/// giving thread for the last job's end: `RAVANA_WIDE_SPIN`, 0 by default.
static SPIN: Number = Number::new("RAVANA_WIDE_SPIN");

/// Microseconds an idle helper stays awake after its last job or a
/// submission's start while a submission is prepared:
/// `RAVANA_PASSES_HOT`, 1 by default, 0 for never.
static HOT: Number = Number::new("RAVANA_PASSES_HOT");

/// Helpers before the clamp where Windows does not say how many logical
/// processors there are.
const UNKNOWN_HELPERS: usize = 4;

/// Pause hints a turn of a helper's wait awake.
const PAUSES: u32 = 32;

/// Turns of a wait awake between two yields of the processor.
const TURNS_TO_YIELD: u32 = 16;

/// A piece of work.
pub type Job = Box<dyn FnOnce() + Send>;

/// The jobs not taken yet.
#[derive(Default)]
struct Queues {
    /// Jobs given together, which their giver takes too.
    now: VecDeque<Job>,
    /// Jobs begun to be waited for later, which only helpers take.
    later: VecDeque<Job>,
}

impl Queues {
    /// The next job for a helper: one given together first.
    fn pop_any(&mut self) -> Option<Job> {
        self.now.pop_front().or_else(|| self.later.pop_front())
    }
}

/// The helpers' shared state.
struct Helpers {
    /// The jobs not taken yet.
    queue: Mutex<Queues>,
    /// Signalled when jobs come or hot mode begins.
    woken: Condvar,
    /// How many jobs are queued, read without the lock.
    queued: AtomicUsize,
    /// How many hold hot mode.
    holders: AtomicUsize,
    /// Microseconds from `epoch` of the last job begun or ended, or hot
    /// mode taken.
    busy: AtomicU64,
    /// When the helpers began.
    epoch: Instant,
    /// How many helpers there are.
    count: usize,
}

/// The helpers, started at the first use.
static HELPERS: OnceLock<Helpers> = OnceLock::new();

/// The helpers landing flights beside the relay, started at the first
/// use.
static LANDERS: OnceLock<Helpers> = OnceLock::new();

/// How many helpers to keep.
fn count() -> usize {
    helpers_for(
        THREADS.get(),
        std::thread::available_parallelism().ok().map(usize::from),
    )
}

/// How many threads `asked` for land flights, or without it on a PC of
/// `processors` logical processors, `None` where Windows does not say: a
/// quarter of them, 1 to 4, the relay's own counted.
pub fn landers_for(asked: Option<i64>, processors: Option<usize>) -> usize {
    asked
        .and_then(|asked| usize::try_from(asked.clamp(1, 16)).ok())
        .unwrap_or_else(|| {
            processors
                .map_or(2, |processors| processors / 4)
                .clamp(1, 4)
        })
}

/// How many helpers `asked` for gives, 1 to 32, or without it a PC of
/// `processors` logical processors, `None` where Windows does not say:
/// three eighths of them, 2 to 8.
fn helpers_for(asked: Option<i64>, processors: Option<usize>) -> usize {
    asked
        .and_then(|asked| usize::try_from(asked.clamp(1, 32)).ok())
        .unwrap_or_else(|| {
            processors
                .map_or(UNKNOWN_HELPERS, |processors| processors * 3 / 8)
                .clamp(2, 8)
        })
}

/// A switch's microseconds, none below 0.
fn micros(switch: &Number, default: i64) -> u64 {
    u64::try_from(switch.or(default)).unwrap_or(0)
}

impl Helpers {
    /// Microseconds since the helpers began.
    fn now(&self) -> u64 {
        u64::try_from(self.epoch.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    /// Whether an idle helper stays awake: hot mode is held and its time
    /// since the last job or its taking has not passed.
    fn awake(&self) -> bool {
        let hot = micros(&HOT, 1);
        hot != 0
            && self.holders.load(Ordering::Acquire) > 0
            && self.now().saturating_sub(self.busy.load(Ordering::Relaxed)) < hot
    }

    /// The next job given together, taken from the queue.
    fn take(&self) -> Option<Job> {
        let job = self
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .now
            .pop_front()?;
        self.queued.fetch_sub(1, Ordering::AcqRel);
        Some(job)
    }

    /// A helper's next job: looked for awake while the spin or hot mode
    /// allows, then waited for asleep.
    fn next(&self) -> Job {
        loop {
            wait_awake(micros(&SPIN, 0), || self.queued.load(Ordering::Acquire) > 0);
            let mut turns = 0_u32;
            while self.queued.load(Ordering::Acquire) == 0 && self.awake() {
                for _ in 0..PAUSES {
                    std::hint::spin_loop();
                }
                turns = turns.wrapping_add(1);
                if turns.is_multiple_of(TURNS_TO_YIELD) {
                    std::thread::yield_now();
                }
            }
            let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(job) = queue.pop_any() {
                self.queued.fetch_sub(1, Ordering::AcqRel);
                return job;
            }
            if self.awake() {
                continue;
            }
            queue = self
                .woken
                .wait(queue)
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(job) = queue.pop_any() {
                self.queued.fetch_sub(1, Ordering::AcqRel);
                return job;
            }
        }
    }

    /// A helper's life: each job run, its start and end noted.
    fn serve(&self) {
        ravana_watch::place_pool();
        loop {
            let job = self.next();
            self.busy.store(self.now(), Ordering::Relaxed);
            let _ = std::panic::catch_unwind(AssertUnwindSafe(job));
            self.busy.store(self.now(), Ordering::Relaxed);
        }
    }
}

/// Waits awake at most `most` microseconds for `ready`.
fn wait_awake(most: u64, ready: impl Fn() -> bool) {
    if most == 0 {
        return;
    }
    let began = Instant::now();
    while !ready() && began.elapsed().as_micros() < u128::from(most) {
        for _ in 0..16 {
            std::hint::spin_loop();
        }
    }
}

/// The helpers, made and started at the first call.
fn helpers() -> &'static Helpers {
    started(&HELPERS, count, "ravana-helper")
}

/// The landing helpers, made and started at the first call: one fewer
/// than the threads that land, as the relay lands too.
fn landers() -> &'static Helpers {
    let threads = || {
        landers_for(
            LAND_THREADS.get(),
            std::thread::available_parallelism().ok().map(usize::from),
        ) - 1
    };
    started(&LANDERS, threads, "ravana-land")
}

/// The helpers `kept` holds, made with the threads `counted` counts,
/// named after `name`, and started at the first call: counted then alone,
/// as the logical processors are asked of Windows, where every call of the
/// helpers asked them.
fn started(
    kept: &'static OnceLock<Helpers>,
    counted: impl FnOnce() -> usize,
    name: &str,
) -> &'static Helpers {
    let mut fresh = false;
    let helpers = kept.get_or_init(|| {
        fresh = true;
        let count = counted();
        Helpers {
            queue: Mutex::new(Queues::default()),
            woken: Condvar::new(),
            queued: AtomicUsize::new(0),
            holders: AtomicUsize::new(0),
            busy: AtomicU64::new(0),
            epoch: Instant::now(),
            count,
        }
    });
    if fresh {
        for index in 0..helpers.count {
            let started = std::thread::Builder::new()
                .name(format!("{name}-{index}"))
                .spawn(move || helpers.serve());
            if let Err(error) = started {
                tracing::warn!(target: "d3d12", %error, "a helper thread could not be started");
            }
        }
    }
    helpers
}

/// Counts a shared countdown down when dropped, a job that panics too.
struct Done(Arc<(Mutex<usize>, Condvar)>);

impl Drop for Done {
    /// Takes one from the count and wakes the giver at none left.
    fn drop(&mut self) {
        let (left, ended) = &*self.0;
        let mut left = left.lock().unwrap_or_else(PoisonError::into_inner);
        *left = left.saturating_sub(1);
        if *left == 0 {
            ended.notify_all();
        }
    }
}

/// Runs `jobs` on the helpers and this thread, spec 01 3.20, and returns
/// once every one has ended.
pub fn run(jobs: Vec<Job>) {
    run_on(helpers(), jobs);
}

/// Runs `jobs` of a landing on the landing helpers and this thread, the
/// relay's, and returns once every one has ended.
pub fn run_landing(jobs: Vec<Job>) {
    run_on(landers(), jobs);
}

/// Runs `jobs` on `helpers` and this thread, and returns once every one
/// has ended.
fn run_on(helpers: &'static Helpers, jobs: Vec<Job>) {
    if jobs.len() < 2 || helpers.count == 0 {
        for job in jobs {
            job();
        }
        return;
    }
    let countdown = Arc::new((Mutex::new(jobs.len()), Condvar::new()));
    let wake = (jobs.len() - 1).min(helpers.count);
    {
        let mut queue = helpers.queue.lock().unwrap_or_else(PoisonError::into_inner);
        for job in jobs {
            let done = Done(Arc::clone(&countdown));
            helpers.queued.fetch_add(1, Ordering::AcqRel);
            queue.now.push_back(Box::new(move || {
                let _done = done;
                job();
            }));
        }
    }
    if wake >= helpers.count {
        helpers.woken.notify_all();
    } else {
        for _ in 0..wake {
            helpers.woken.notify_one();
        }
    }
    while let Some(job) = helpers.take() {
        job();
    }
    let (left, ended) = &*countdown;
    wait_awake(micros(&SPIN, 0), || {
        left.try_lock().is_ok_and(|left| *left == 0)
    });
    let mut left = left.lock().unwrap_or_else(PoisonError::into_inner);
    while *left > 0 {
        left = ended.wait(left).unwrap_or_else(PoisonError::into_inner);
    }
}

/// Calls `work` with each number below `count` on the helpers and this
/// thread, each taking the next number when free: for many small pieces
/// of work, where a job each would be mostly queue.
pub fn each(count: usize, work: impl Fn(usize) + Send + Sync + 'static) {
    in_chunks(count, 1, move |range| range.for_each(&work));
}

/// Calls `work` with the ranges of `chunk` numbers below `count` on the
/// helpers and this thread, each taking the next range when free.
pub fn in_chunks(count: usize, chunk: usize, work: impl Fn(Range<usize>) + Send + Sync + 'static) {
    let chunk = chunk.max(1);
    let ranges = count.div_ceil(chunk);
    if ranges == 0 {
        return;
    }
    let next = Arc::new(AtomicUsize::new(0));
    let work = Arc::new(work);
    let jobs = (0..(helpers().count + 1).min(ranges))
        .map(|_| {
            let (next, work) = (Arc::clone(&next), Arc::clone(&work));
            Box::new(move || {
                loop {
                    let first = next.fetch_add(chunk, Ordering::Relaxed);
                    if first >= count {
                        break;
                    }
                    work(first..(first + chunk).min(count));
                }
            }) as Job
        })
        .collect();
    run(jobs);
}

/// Ranges of numbers shared out between a thread and the helpers free to
/// help it, [`spread`].
struct Spread {
    /// The work for each range.
    work: Box<dyn Fn(Range<usize>) + Send + Sync>,
    /// The numbers, from 0.
    count: usize,
    /// The numbers to a range.
    chunk: usize,
    /// The first number of the next range not taken.
    next: AtomicUsize,
    /// The ranges done.
    done: Mutex<usize>,
    /// Woken as the last range is done.
    ended: Condvar,
}

impl Spread {
    /// Takes ranges and does them until none is left, each counted done.
    fn take_all(&self) {
        loop {
            let first = self.next.fetch_add(self.chunk, Ordering::Relaxed);
            if first >= self.count {
                break;
            }
            let range = first..first.saturating_add(self.chunk).min(self.count);
            let _ = std::panic::catch_unwind(AssertUnwindSafe(|| (self.work)(range)));
            let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
            *done += 1;
            if *done == self.count.div_ceil(self.chunk) {
                self.ended.notify_all();
            }
        }
    }

    /// Waits until every range is done.
    fn wait(&self) {
        let ranges = self.count.div_ceil(self.chunk);
        let mut done = self.done.lock().unwrap_or_else(PoisonError::into_inner);
        while *done < ranges {
            done = self
                .ended
                .wait(done)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Calls `work` with the ranges of `chunk` numbers below `count`, on this
/// thread and on the helpers free to help it, each taking the next range
/// when free, and returns once every range is done. The helpers' share is
/// queued where only helpers take jobs, so no thread giving jobs together
/// is ever held by it, and this thread takes ranges whatever the helpers
/// do: a helper that comes late finds none left. For work begun on a
/// helper, as [`later`] begins it.
pub fn spread(count: usize, chunk: usize, work: impl Fn(Range<usize>) + Send + Sync + 'static) {
    let chunk = chunk.max(1);
    let ranges = count.div_ceil(chunk);
    if ranges == 0 {
        return;
    }
    let shared = Arc::new(Spread {
        work: Box::new(work),
        count,
        chunk,
        next: AtomicUsize::new(0),
        done: Mutex::new(0),
        ended: Condvar::new(),
    });
    let helpers = helpers();
    let others = helpers.count.min(ranges - 1);
    if others > 0 {
        let mut queue = helpers.queue.lock().unwrap_or_else(PoisonError::into_inner);
        for _ in 0..others {
            let helping = Arc::clone(&shared);
            helpers.queued.fetch_add(1, Ordering::AcqRel);
            queue.later.push_back(Box::new(move || helping.take_all()));
        }
        drop(queue);
        for _ in 0..others {
            helpers.woken.notify_one();
        }
    }
    shared.take_all();
    shared.wait();
}

/// The work of a job begun to be waited for later, until a helper or its
/// waiter takes it.
type LaterWork<T> = Box<dyn FnOnce() -> T + Send>;

/// What a job begun to be waited for later has given.
enum Given<T> {
    /// Nothing yet: it has not ended.
    Not,
    /// What it gave as it ended, until its waiter takes it.
    Gave(T),
    /// It ended in a panic, or its waiter took what it gave.
    Nothing,
}

/// What a job begun to be waited for later and the thread running it
/// share.
struct LaterShared<T> {
    /// The work, until a helper or the waiter takes it.
    work: Mutex<Option<LaterWork<T>>>,
    /// What it gave.
    given: Mutex<Given<T>>,
    /// Woken as it ends.
    ended: Condvar,
}

impl<T> LaterShared<T> {
    /// Runs the work here when nobody took it yet, what it gives kept and
    /// its waiter woken; whether it ran here.
    fn run(&self) -> bool {
        let Some(work) = self
            .work
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return false;
        };
        let given =
            std::panic::catch_unwind(AssertUnwindSafe(work)).map_or(Given::Nothing, Given::Gave);
        *self.given.lock().unwrap_or_else(PoisonError::into_inner) = given;
        self.ended.notify_all();
        true
    }
}

/// A job begun on the helpers to be waited for later.
pub struct Later<T> {
    /// What it shares with the thread running it.
    shared: Arc<LaterShared<T>>,
}

impl<T> std::fmt::Debug for Later<T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Later")
            .field("ended", &self.ended())
            .finish()
    }
}

impl<T> Later<T> {
    /// Whether it has ended.
    pub fn ended(&self) -> bool {
        !matches!(
            *self
                .shared
                .given
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
            Given::Not
        )
    }

    /// `look` given what it gave, when it has ended and gave something its
    /// waiter has not taken yet, without waiting and leaving it for the
    /// waiter; none otherwise.
    pub fn peek<R>(&self, look: impl FnOnce(&T) -> R) -> Option<R> {
        match &*self
            .shared
            .given
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
        {
            Given::Gave(value) => Some(look(value)),
            Given::Not | Given::Nothing => None,
        }
    }

    /// What it gave, once it has ended: run on this thread when no helper
    /// took it yet, else waited for; none when it panicked. Whether it ran
    /// here beside.
    pub fn wait(self) -> (Option<T>, bool) {
        let here = self.shared.run();
        let mut given = self
            .shared
            .given
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while matches!(*given, Given::Not) {
            given = self
                .shared
                .ended
                .wait(given)
                .unwrap_or_else(PoisonError::into_inner);
        }
        match std::mem::replace(&mut *given, Given::Nothing) {
            Given::Gave(value) => (Some(value), here),
            Given::Not | Given::Nothing => (None, here),
        }
    }
}

/// Begins `work` on a helper and returns at once, for its waiter to take
/// what it gives later with [`Later::wait`]: queued where only helpers
/// take jobs, behind those given together, and one helper woken. A thread
/// giving jobs together never takes it, so a long job never holds a giver;
/// its waiter runs it itself when no helper took it by then.
pub fn later<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Later<T> {
    let shared = Arc::new(LaterShared {
        work: Mutex::new(Some(Box::new(work))),
        given: Mutex::new(Given::Not),
        ended: Condvar::new(),
    });
    let helpers = helpers();
    let running = Arc::clone(&shared);
    {
        let mut queue = helpers.queue.lock().unwrap_or_else(PoisonError::into_inner);
        helpers.queued.fetch_add(1, Ordering::AcqRel);
        queue.later.push_back(Box::new(move || {
            running.run();
        }));
    }
    helpers.woken.notify_one();
    Later { shared }
}

/// Hot mode held while a submission is prepared, spec 01 3.20.
#[derive(Debug)]
pub struct Hot(bool);

/// Takes hot mode where a submission's preparing begins: the first
/// holder wakes every helper, and idle helpers stay awake for
/// `RAVANA_PASSES_HOT` microseconds after their last job; nothing at 0.
pub fn hot() -> Hot {
    if micros(&HOT, 1) == 0 {
        return Hot(false);
    }
    let helpers = helpers();
    helpers.busy.store(helpers.now(), Ordering::Relaxed);
    if helpers.holders.fetch_add(1, Ordering::AcqRel) == 0 {
        let _queue = helpers.queue.lock().unwrap_or_else(PoisonError::into_inner);
        helpers.woken.notify_all();
    }
    Hot(true)
}

impl Drop for Hot {
    /// Lets hot mode go.
    fn drop(&mut self) {
        if self.0
            && let Some(helpers) = HELPERS.get()
        {
            helpers.holders.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{
        Job, each, helpers_for, hot, in_chunks, landers_for, later, run, run_landing, spread,
    };

    /// Work spread over the helpers free to help visits every number once
    /// and returns only once all are done, its own thread taking ranges too;
    /// a spread from inside a job begun to be waited for later does the
    /// same.
    #[test]
    fn spread_work_visits_every_number_once() {
        for count in [0_usize, 1, 7, 300, 1025] {
            let seen: Arc<Vec<AtomicUsize>> =
                Arc::new((0..count).map(|_| AtomicUsize::new(0)).collect());
            let marks = Arc::clone(&seen);
            spread(count, 16, move |range| {
                for index in range {
                    marks[index].fetch_add(1, Ordering::Relaxed);
                }
            });
            assert!(seen.iter().all(|mark| mark.load(Ordering::Relaxed) == 1));
        }
        let inside = later(|| {
            let total = Arc::new(AtomicUsize::new(0));
            let adding = Arc::clone(&total);
            spread(1000, 10, move |range| {
                adding.fetch_add(range.len(), Ordering::Relaxed);
            });
            total.load(Ordering::Relaxed)
        });
        assert_eq!(inside.wait().0, Some(1000));
    }

    /// A job begun to be waited for later runs on a helper while its
    /// beginner goes on, and its waiter takes what it gave once it ends;
    /// one waited for while a helper still runs it is waited for, not run
    /// twice; one that panics gives nothing and still lets its waiter go.
    #[test]
    fn later_jobs_run_aside_and_are_waited_for() {
        let (go, gate) = std::sync::mpsc::channel::<()>();
        let ran = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&ran);
        let job = later(move || {
            let _ = gate.recv();
            counted.fetch_add(1, Ordering::Relaxed);
            7_u32
        });
        assert!(!job.ended());
        assert_eq!(ran.load(Ordering::Relaxed), 0);
        go.send(()).unwrap();
        let (given, _) = job.wait();
        assert_eq!(given, Some(7));
        assert_eq!(ran.load(Ordering::Relaxed), 1);
        let (given, _) = later(|| -> u32 { panic!("a job that fails") }).wait();
        assert_eq!(given, None);
        let many: Vec<_> = (0..64_u32).map(|n| later(move || n * 2)).collect();
        let sum: u32 = many.into_iter().filter_map(|job| job.wait().0).sum();
        assert_eq!(sum, (0..64).map(|n| n * 2).sum());
    }

    /// A giver of jobs together never takes a job begun to be waited for
    /// later: with every helper held, its jobs still end, and the later job
    /// is run by its waiter.
    #[test]
    fn givers_leave_later_jobs_to_helpers_or_their_waiter() {
        let job = later(|| 5_u32);
        let ran = Arc::new(AtomicUsize::new(0));
        let jobs = (0..3)
            .map(|_| {
                let ran = Arc::clone(&ran);
                Box::new(move || {
                    ran.fetch_add(1, Ordering::Relaxed);
                }) as Job
            })
            .collect();
        run(jobs);
        assert_eq!(ran.load(Ordering::Relaxed), 3);
        assert_eq!(job.wait().0, Some(5));
    }

    /// Spec 01 case 20 with counts of our own: every job runs once, and
    /// the runner returns only once all have.
    #[test]
    fn every_job_runs_once() {
        for count in [0_usize, 1, 3, 9, 257] {
            let ran = Arc::new(AtomicUsize::new(0));
            let jobs = (0..count)
                .map(|_| {
                    let ran = Arc::clone(&ran);
                    Box::new(move || {
                        ran.fetch_add(1, Ordering::Relaxed);
                    }) as Job
                })
                .collect();
            run(jobs);
            assert_eq!(ran.load(Ordering::Relaxed), count);
        }
    }

    /// Spec 01 case 20 with counts of our own: with the helpers held
    /// awake, each index is visited once, and chunks of seven cover every
    /// index once.
    #[test]
    fn every_index_once_while_awake() {
        let _awake = hot();
        for count in [2_usize, 5, 11, 33, 777] {
            let seen: Arc<Vec<AtomicUsize>> =
                Arc::new((0..count).map(|_| AtomicUsize::new(0)).collect());
            let marks = Arc::clone(&seen);
            each(count, move |index| {
                marks[index].fetch_add(1, Ordering::Relaxed);
            });
            assert!(seen.iter().all(|mark| mark.load(Ordering::Relaxed) == 1));
            let sum = Arc::new(AtomicUsize::new(0));
            let total = Arc::clone(&sum);
            in_chunks(count, 7, move |range| {
                total.fetch_add(range.map(|index| index + 1).sum(), Ordering::Relaxed);
            });
            assert_eq!(sum.load(Ordering::Relaxed), count * (count + 1) / 2);
        }
    }

    /// Spec 01 3.20's count with values of our own: as asked, 1 to 32;
    /// else three eighths of the logical processors, 2 to 8, and 4 where
    /// Windows does not say.
    #[test]
    fn helpers_by_processors() {
        assert_eq!(helpers_for(Some(0), Some(24)), 1);
        assert_eq!(helpers_for(Some(5), None), 5);
        assert_eq!(helpers_for(Some(99), Some(2)), 32);
        assert_eq!(helpers_for(None, Some(24)), 8);
        assert_eq!(helpers_for(None, Some(12)), 4);
        assert_eq!(helpers_for(None, Some(3)), 2);
        assert_eq!(helpers_for(None, None), 4);
    }

    /// The threads that land, the relay's own counted: as asked, 1 to 16;
    /// else a quarter of the logical processors, 1 to 4, and 2 where
    /// Windows does not say.
    #[test]
    fn landers_by_processors() {
        assert_eq!(landers_for(Some(0), Some(32)), 1);
        assert_eq!(landers_for(Some(40), None), 16);
        assert_eq!(landers_for(None, Some(32)), 4);
        assert_eq!(landers_for(None, Some(8)), 2);
        assert_eq!(landers_for(None, Some(2)), 1);
        assert_eq!(landers_for(None, None), 2);
    }

    /// A landing's jobs each run once on the landing helpers and the
    /// giving thread, and the runner returns only once all have.
    #[test]
    fn every_landing_job_runs_once() {
        for count in [0_usize, 1, 5, 64] {
            let ran = Arc::new(AtomicUsize::new(0));
            let jobs = (0..count)
                .map(|_| {
                    let ran = Arc::clone(&ran);
                    Box::new(move || {
                        ran.fetch_add(1, Ordering::Relaxed);
                    }) as Job
                })
                .collect();
            run_landing(jobs);
            assert_eq!(ran.load(Ordering::Relaxed), count);
        }
    }
}
