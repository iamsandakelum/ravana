//! Workers woken at the frame's join (`RAVANA_JOIN_WAKE`, on unless 0).
//! A push of tasks to one of the game's two worker pools wakes one
//! sleeping worker for every sixteen tasks, so a push of a few leaves them
//! all to one worker while the others sleep, and the frame's thread, which
//! joins the frame's task graph at its end, waits on them. Ravana's
//! function takes the place of the frame's call to the join: while the
//! graph has tasks unfinished and a pool has tasks ready with workers
//! asleep, it asks that pool, through the game's own wake, for as many
//! workers as its busy ones and ready tasks need, all at most, then joins
//! as the game does. A pool is read only while its words are those of a
//! pool the game made. Build 1.0.2.1 only: the call, the join and the wake
//! are checked before anything is written. The line on the process's
//! memory tells the joins, those that found tasks stranded and the workers
//! woken.
//!
//! The game's join waits on its graph's event without end, so tasks left
//! ready after that first look, with every worker asleep, would hold the
//! frame for good. With `RAVANA_JOIN_WATCH` (on unless 0) a thread of
//! Ravana's looks at the pools again every millisecond while the frame's
//! thread waits in the join and asks for workers as the first look does;
//! a join waiting past two seconds is told once, with its tasks unfinished
//! and each pool's workers and tasks ready.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use ravana_sys::patch;
use windows::Win32::Foundation::{GetLastError, SetLastError};

/// `0` leaves the frame's join to the game alone.
static JOIN_WAKE: Flag = Flag::new("RAVANA_JOIN_WAKE", Rule::OnUnlessZero);

/// The frame's call to the join of its task graph.
const JOIN_CALL: usize = 0x67_B774;

/// The game's join of a task graph: it waits while the graph has tasks
/// unfinished.
const JOIN: usize = 0x509_8940;

/// The first bytes of [`JOIN`].
const JOIN_START: [u8; 12] = [
    0x56, 0x48, 0x83, 0xEC, 0x20, 0x8B, 0x41, 0x48, 0x85, 0xC0, 0x75, 0x24,
];

/// The game's wake of a pool: it marks sleeping workers busy and wakes
/// them until as many as asked are busy.
const WAKE: usize = 0x4DA_4240;

/// The first bytes of [`WAKE`].
const WAKE_START: [u8; 13] = [
    0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x8B, 0x71, 0x14,
];

/// The game's worker pools, one after the other.
const POOLS: usize = 0x71B_FD00;

/// The worker pools.
const POOL_COUNT: usize = 2;

/// The bytes of a pool.
const POOL_BYTES: usize = 0x40;

/// Where a graph counts its tasks unfinished.
const UNFINISHED_AT: usize = 0x48;

/// Where a pool keeps its workers' records.
const WORKERS_AT: usize = 0;

/// Where a pool keeps its queues, one for each level.
const QUEUES_AT: usize = 8;

/// Where a pool keeps its own number.
const NUMBER_AT: usize = 0x10;

/// Where a pool counts its workers.
const COUNT_AT: usize = 0x14;

/// Where a pool keeps its highest level.
const LAST_LEVEL_AT: usize = 0x18;

/// Where a pool marks itself made, with 1.
const MADE_AT: usize = 0x20;

/// The bytes of a worker's record.
const WORKER_BYTES: usize = 0x40;

/// Where a worker's record marks it busy, with 1, or asleep, with 0.
const BUSY_AT: usize = 0x10;

/// The bytes of a level's queue.
const QUEUE_BYTES: usize = 0x6008;

/// Where a queue counts the tasks put in it.
const TAIL_AT: usize = 0;

/// Where a queue counts the tasks taken from it.
const HEAD_AT: usize = 4;

/// Where a queue's slots begin, each holding one more than its ticket
/// while its task is ready.
const SLOTS_AT: usize = 8;

/// The slots of a queue.
const SLOTS: u32 = 2048;

/// The most workers a pool the game made has.
const MOST_WORKERS: u32 = 64;

/// The highest level a pool the game made has.
const MOST_LEVEL: u32 = 6;

/// The game's wake, once placed.
static WAKE_AT: AtomicUsize = AtomicUsize::new(0);

/// The game's join, once placed.
static JOIN_AT: AtomicUsize = AtomicUsize::new(0);

/// The game's pools, once placed.
static POOLS_AT: AtomicUsize = AtomicUsize::new(0);

/// The joins made with tasks unfinished.
static JOINS: AtomicU64 = AtomicU64::new(0);

/// The joins that found tasks ready with workers asleep.
static STRANDED: AtomicU64 = AtomicU64::new(0);

/// The workers woken beyond those busy.
static WOKEN: AtomicU64 = AtomicU64::new(0);

/// `0` leaves a join to the one look at its start.
static JOIN_WATCH: Flag = Flag::new("RAVANA_JOIN_WATCH", Rule::OnUnlessZero);

/// The mark the game's join sets on its graph's count of tasks unfinished
/// while it waits.
const WAITER: u32 = 0x8000_0000;

/// How long the watcher sleeps between its looks at a join.
const WATCH_EVERY: Duration = Duration::from_millis(1);

/// How long a join waits before the watcher tells it, once.
const OVERDUE: Duration = Duration::from_secs(2);

/// The number of the join the frame's thread waits in, 0 while it waits in
/// none.
static JOINING: AtomicU64 = AtomicU64::new(0);

/// The joins watched so far.
static WATCHED: AtomicU64 = AtomicU64::new(0);

/// The graph of the join watched.
static GRAPH: AtomicUsize = AtomicUsize::new(0);

/// The joins in which the watcher found tasks stranded.
static REWOKEN: AtomicU64 = AtomicU64::new(0);

/// The workers the watcher asked for beyond those busy.
static REWOKEN_WORKERS: AtomicU64 = AtomicU64::new(0);

/// The joins that waited past [`OVERDUE`].
static OVERDUE_JOINS: AtomicU64 = AtomicU64::new(0);

/// The watcher's thread, once started.
static WATCHER: OnceLock<std::thread::Thread> = OnceLock::new();

/// The game's wake, as [`WAKE`] in the image.
type Wake = unsafe extern "system" fn(usize, u32);

/// The game's join, as [`JOIN`] in the image.
type Join = unsafe extern "system" fn(usize) -> usize;

/// A pool as read at a join.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Pool {
    /// Its workers.
    workers: u32,
    /// Its workers busy.
    busy: u32,
    /// Its tasks ready, as many as its workers at most.
    ready: u32,
}

impl Pool {
    /// Whether tasks are ready while workers sleep.
    const fn stranded(self) -> bool {
        self.ready != 0 && self.busy < self.workers
    }

    /// The workers the pool is asked to have busy: those busy and one for
    /// each task ready, all at most.
    fn wanted(self) -> u32 {
        self.busy.saturating_add(self.ready).min(self.workers)
    }
}

/// What a review at a join found and asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Review {
    /// Whether the graph had tasks unfinished.
    unfinished: bool,
    /// Whether a pool had tasks ready with workers asleep.
    stranded: bool,
    /// The workers asked for beyond those busy.
    woken: u32,
}

/// Reviews the pools `pools` at a join while `unfinished` says the graph
/// has tasks unfinished: each pool with tasks stranded asked, by `wake`
/// with its number, for the workers it wants.
fn review(
    unfinished: impl Fn() -> bool,
    pools: impl Fn(usize) -> Option<Pool>,
    mut wake: impl FnMut(usize, u32),
) -> Review {
    if !unfinished() {
        return Review::default();
    }
    let read: Vec<(usize, Pool)> = (0..POOL_COUNT)
        .filter_map(|number| pools(number).map(|pool| (number, pool)))
        .collect();
    let mut found = Review {
        unfinished: true,
        stranded: read.iter().any(|(_, pool)| pool.stranded()),
        woken: 0,
    };
    for (number, pool) in read {
        let wanted = pool.wanted();
        if pool.stranded() && wanted > pool.busy && unfinished() {
            wake(number, wanted);
            found.woken += wanted - pool.busy;
        }
    }
    found
}

/// The tasks unfinished a graph's count `word` holds, the join's mark
/// while it waits left out.
const fn unfinished_of(word: u32) -> u32 {
    word & !WAITER
}

/// What the watcher knows of the join it watches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Watch {
    /// The join's number, 0 before the first.
    join: u64,
    /// When the watcher first saw it.
    since: Instant,
    /// Whether it was counted as found with tasks stranded.
    counted: bool,
    /// Whether it was told as waiting past [`OVERDUE`].
    told: bool,
}

impl Watch {
    /// A watch of no join yet, at `now`.
    const fn new(now: Instant) -> Self {
        Self {
            join: 0,
            since: now,
            counted: false,
            told: false,
        }
    }

    /// The watch of join `join` seen at `now`: this one where it watches
    /// that join, else one begun anew.
    fn of(self, join: u64, now: Instant) -> Self {
        if join == self.join {
            self
        } else {
            Self {
                join,
                ..Self::new(now)
            }
        }
    }

    /// Whether the join, seen at `now`, has waited past [`OVERDUE`] and
    /// was not told yet.
    fn overdue(&self, now: Instant) -> bool {
        !self.told && now.saturating_duration_since(self.since) >= OVERDUE
    }
}

/// Reviews the pools at `pools` while the graph at `graph` has tasks
/// unfinished, the join's mark left out, asking through the game's wake at
/// `wake`.
fn review_waiting(graph: usize, pools: usize, wake: usize) -> Review {
    review(
        || unfinished_of(unsafe { word(graph + UNFINISHED_AT) }) > 0,
        |number| unsafe { pool_at(pools + number * POOL_BYTES, number) },
        |number, wanted| {
            let wake = unsafe { std::mem::transmute::<usize, Wake>(wake) };
            unsafe { wake(pools + number * POOL_BYTES, wanted) };
        },
    )
}

/// Tells, once for a join waiting `waited` past [`OVERDUE`], its graph's
/// tasks unfinished and each pool's workers busy, all and tasks ready.
fn tell_overdue(graph: usize, pools: usize, waited: Duration) {
    let unfinished = unfinished_of(unsafe { word(graph + UNFINISHED_AT) });
    let read: Vec<String> = (0..POOL_COUNT)
        .map(
            |number| match unsafe { pool_at(pools + number * POOL_BYTES, number) } {
                Some(pool) => format!(
                    "{} busy of {}, {} ready",
                    pool.busy, pool.workers, pool.ready
                ),
                None => "unread".to_owned(),
            },
        )
        .collect();
    tracing::warn!(
        target: "host",
        waited_ms = waited.as_millis(),
        unfinished,
        pools = %read.join("; "),
        "the frame has waited in its join past two seconds: its graph's tasks unfinished, and each pool's workers busy, all and tasks ready (RAVANA_JOIN_WATCH)"
    );
}

/// The watcher's life: asleep while no join is watched; else every
/// [`WATCH_EVERY`] a look at the pools of the join watched, at `pools`,
/// asking through the game's wake at `wake`, and one tell of a join
/// waiting past [`OVERDUE`].
fn watch(pools: usize, wake: usize) {
    let mut watch = Watch::new(Instant::now());
    loop {
        let join = JOINING.load(Ordering::Acquire);
        if join == 0 {
            std::thread::park();
            continue;
        }
        watch = watch.of(join, Instant::now());
        std::thread::sleep(WATCH_EVERY);
        if JOINING.load(Ordering::Acquire) != join {
            continue;
        }
        let graph = GRAPH.load(Ordering::Acquire);
        let found = review_waiting(graph, pools, wake);
        if found.stranded && !watch.counted {
            watch.counted = true;
            REWOKEN.fetch_add(1, Ordering::Relaxed);
        }
        REWOKEN_WORKERS.fetch_add(u64::from(found.woken), Ordering::Relaxed);
        let now = Instant::now();
        if watch.overdue(now) {
            watch.told = true;
            OVERDUE_JOINS.fetch_add(1, Ordering::Relaxed);
            tell_overdue(graph, pools, now.saturating_duration_since(watch.since));
        }
    }
}

/// Starts the watcher over the pools at `pools` with the game's wake at
/// `wake`, said once; a watcher that cannot start is said and left out.
fn start_watcher(pools: usize, wake: usize) {
    let started = std::thread::Builder::new()
        .name("ravana-join-watch".to_owned())
        .spawn(move || watch(pools, wake));
    match started {
        Ok(handle) => {
            let _ = WATCHER.set(handle.thread().clone());
            tracing::info!(target: "host", "a watcher looks at the game's worker pools every millisecond while the frame waits in its join, and wakes workers for tasks left stranded (RAVANA_JOIN_WATCH=0 leaves the join to the look at its start)");
        }
        Err(error) => {
            tracing::warn!(target: "host", %error, "the watcher of the frame's join could not start; the join keeps the look at its start (RAVANA_JOIN_WATCH)");
        }
    }
}

/// The `u32` at `address`, read as the game's threads write it.
///
/// # Safety
///
/// `address` is a mapped, aligned word for the whole read.
unsafe fn word(address: usize) -> u32 {
    unsafe { AtomicU32::from_ptr(address as *mut u32) }.load(Ordering::Acquire)
}

/// The pointer at `address`.
///
/// # Safety
///
/// `address` is a mapped, aligned pointer for the whole read.
unsafe fn pointer(address: usize) -> usize {
    unsafe { AtomicUsize::from_ptr(address as *mut usize) }.load(Ordering::Acquire)
}

/// Pool `number`, whose words begin at `at`, as read now; none while its
/// words are not those of a pool the game made.
///
/// # Safety
///
/// `at` is the pool's mapped words, and once made its workers' records
/// and queues stay mapped for the run.
unsafe fn pool_at(at: usize, number: usize) -> Option<Pool> {
    let workers = unsafe { word(at + COUNT_AT) };
    let last = unsafe { word(at + LAST_LEVEL_AT) };
    let records = unsafe { pointer(at + WORKERS_AT) };
    let queues = unsafe { pointer(at + QUEUES_AT) };
    let made = unsafe { word(at + MADE_AT) } == 1
        && usize::try_from(unsafe { word(at + NUMBER_AT) }).ok() == Some(number)
        && (1..=MOST_WORKERS).contains(&workers)
        && last <= MOST_LEVEL
        && records != 0
        && queues != 0
        && records.is_multiple_of(8)
        && queues.is_multiple_of(8);
    if !made {
        return None;
    }
    let mut busy = 0;
    for worker in 0..workers as usize {
        match unsafe { word(records + worker * WORKER_BYTES + BUSY_AT) } {
            0 => {}
            1 => busy += 1,
            _ => return None,
        }
    }
    let mut ready = 0;
    for level in 0..=last as usize {
        let queue = queues + level * QUEUE_BYTES;
        let head = unsafe { word(queue + HEAD_AT) };
        let count = unsafe { word(queue + TAIL_AT) }.wrapping_sub(head);
        if count > SLOTS {
            continue;
        }
        for offset in 0..count.min(workers - ready) {
            let ticket = head.wrapping_add(offset);
            let slot = (ticket % SLOTS) as usize;
            if unsafe { word(queue + SLOTS_AT + slot * 4) } != ticket.wrapping_add(1) {
                break;
            }
            ready += 1;
        }
        if ready == workers {
            break;
        }
    }
    Some(Pool {
        workers,
        busy,
        ready,
    })
}

/// In place of the frame's call to the join of `graph`: the pools
/// reviewed, then the game's join.
extern "system" fn joined(graph: usize) -> usize {
    let join = unsafe { std::mem::transmute::<usize, Join>(JOIN_AT.load(Ordering::Acquire)) };
    let pools = POOLS_AT.load(Ordering::Acquire);
    let wake = WAKE_AT.load(Ordering::Acquire);
    let error = unsafe { GetLastError() };
    let unfinished = || i32::try_from(unsafe { word(graph + UNFINISHED_AT) }).unwrap_or(0) > 0;
    let found = review(
        unfinished,
        |number| unsafe { pool_at(pools + number * POOL_BYTES, number) },
        |number, wanted| {
            let wake = unsafe { std::mem::transmute::<usize, Wake>(wake) };
            unsafe { wake(pools + number * POOL_BYTES, wanted) };
        },
    );
    if found.unfinished {
        JOINS.fetch_add(1, Ordering::Relaxed);
        STRANDED.fetch_add(u64::from(found.stranded), Ordering::Relaxed);
        WOKEN.fetch_add(u64::from(found.woken), Ordering::Relaxed);
    }
    let watcher = WATCHER.get().filter(|_| found.unfinished);
    if let Some(watcher) = watcher {
        GRAPH.store(graph, Ordering::Release);
        JOINING.store(
            WATCHED.fetch_add(1, Ordering::Relaxed) + 1,
            Ordering::Release,
        );
        watcher.unpark();
    }
    unsafe { SetLastError(error) };
    let answer = unsafe { join(graph) };
    if watcher.is_some() {
        JOINING.store(0, Ordering::Release);
    }
    answer
}

/// Tells, with the line on the process's memory, the joins made with tasks
/// unfinished since the start, those that found tasks stranded and the
/// workers woken; nothing before the call is taken.
pub(crate) fn tell() {
    if JOIN_AT.load(Ordering::Acquire) == 0 {
        return;
    }
    tracing::info!(
        target: "host",
        joins = JOINS.load(Ordering::Relaxed),
        stranded = STRANDED.load(Ordering::Relaxed),
        woken = WOKEN.load(Ordering::Relaxed),
        watched = WATCHED.load(Ordering::Relaxed),
        rewoken = REWOKEN.load(Ordering::Relaxed),
        rewoken_workers = REWOKEN_WORKERS.load(Ordering::Relaxed),
        overdue = OVERDUE_JOINS.load(Ordering::Relaxed),
        "the frame's joins of its task graph with tasks unfinished since the start, those finding tasks ready with workers asleep, and the workers woken for them (RAVANA_JOIN_WAKE); of those the watcher watched waiting, the joins it found tasks stranded in, the workers it woke and the joins past two seconds (RAVANA_JOIN_WATCH)"
    );
}

/// Puts Ravana's function in place of the frame's call to the join in the
/// image at `base` whose executable hashes to `build`, unless
/// `RAVANA_JOIN_WAKE=0`: the call, the join and the wake checked first,
/// nothing written where one differs. Called before the game runs.
pub(crate) fn install(base: usize, build: Option<&str>) {
    if build.and_then(ravana_title::hooks::hooks).is_none() {
        return;
    }
    if !JOIN_WAKE.on() {
        tracing::info!(target: "host", "the frame's join of its task graph is left to the game (RAVANA_JOIN_WAKE=0)");
        return;
    }
    if !patch::holds(base + JOIN, &JOIN_START) || !patch::holds(base + WAKE, &WAKE_START) {
        tracing::warn!(target: "host", "the game's join or wake of its workers differs from the known build's; its joins are left to it (RAVANA_JOIN_WAKE)");
        return;
    }
    JOIN_AT.store(base + JOIN, Ordering::Release);
    WAKE_AT.store(base + WAKE, Ordering::Release);
    POOLS_AT.store(base + POOLS, Ordering::Release);
    if let Err(error) =
        unsafe { patch::retarget(base + JOIN_CALL, base + JOIN, joined as *const () as usize) }
    {
        JOIN_AT.store(0, Ordering::Release);
        tracing::warn!(target: "host", %error, "the frame's call to its join could not be taken; its joins are left to the game (RAVANA_JOIN_WAKE)");
        return;
    }
    if JOIN_WATCH.on() {
        start_watcher(base + POOLS, base + WAKE);
    } else {
        tracing::info!(target: "host", "the frame's join keeps the look at its start alone (RAVANA_JOIN_WATCH=0)");
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::time::{Duration, Instant};

    use super::{
        BUSY_AT, COUNT_AT, LAST_LEVEL_AT, MADE_AT, NUMBER_AT, OVERDUE, POOL_BYTES, Pool,
        QUEUE_BYTES, QUEUES_AT, Review, SLOTS_AT, TAIL_AT, WAITER, WORKER_BYTES, WORKERS_AT, Watch,
        pool_at, review, unfinished_of,
    };

    /// A graph's count read while its join waits leaves the join's mark
    /// out: the tasks unfinished stay, and the mark alone is none.
    #[test]
    fn a_waiting_join_counts_its_tasks_without_its_mark() {
        assert_eq!(unfinished_of(WAITER | 3), 3);
        assert_eq!(unfinished_of(WAITER), 0);
        assert_eq!(unfinished_of(5), 5);
        assert_eq!(unfinished_of(0), 0);
    }

    /// A join is told once when it waits past the overdue time, and a new
    /// join begins its watch anew.
    #[test]
    fn a_join_waiting_long_is_told_once() {
        let start = Instant::now();
        let watch = Watch::new(start).of(1, start);
        assert!(!watch.overdue(start + Duration::from_millis(1_999)));
        assert!(watch.overdue(start + OVERDUE));
        let told = Watch {
            told: true,
            ..watch
        };
        assert!(!told.overdue(start + OVERDUE * 3));
        assert_eq!(told.of(1, start + OVERDUE), told);
        let next = told.of(2, start + OVERDUE);
        assert_eq!(next.join, 2);
        assert!(!next.told);
        assert!(!next.counted);
        assert!(!next.overdue(start + OVERDUE + Duration::from_millis(5)));
    }

    /// A pool's words as the game makes them, its workers' records and
    /// one level's queue, in memory the test holds and writes only through
    /// their addresses.
    struct Made {
        /// The memory: the pool's words, the records and the queue.
        _memory: [Vec<u64>; 3],
        /// The pool's words.
        at: usize,
        /// The workers' records.
        records: usize,
    }

    impl Made {
        /// Pool `number` of `workers` workers, those of `busy` busy, its
        /// queue having taken `head` tasks of `tail` put in it, the next
        /// `ready` of them ready.
        fn new(
            number: u32,
            workers: u32,
            busy: &[usize],
            head: u32,
            tail: u32,
            ready: u32,
        ) -> Self {
            let mut pool = vec![0_u64; POOL_BYTES / 8];
            let mut records = vec![0_u64; workers as usize * WORKER_BYTES / 8];
            let mut queue = vec![0_u64; QUEUE_BYTES.div_ceil(8)];
            let at = pool.as_mut_ptr() as usize;
            let records_at = records.as_mut_ptr() as usize;
            let queue_at = queue.as_mut_ptr() as usize;
            for &worker in busy {
                put(records_at + worker * WORKER_BYTES + BUSY_AT, 1);
            }
            put(queue_at + TAIL_AT, tail);
            put(queue_at + 4, head);
            for ticket in head..head + ready {
                put(
                    queue_at + SLOTS_AT + (ticket % 2048) as usize * 4,
                    ticket + 1,
                );
            }
            put_pointer(at + WORKERS_AT, records_at);
            put_pointer(at + QUEUES_AT, queue_at);
            put(at + NUMBER_AT, number);
            put(at + COUNT_AT, workers);
            put(at + LAST_LEVEL_AT, 0);
            put(at + MADE_AT, 1);
            Self {
                _memory: [pool, records, queue],
                at,
                records: records_at,
            }
        }
    }

    /// Writes `value` at `address`, a word of a [`Made`] pool's memory.
    fn put(address: usize, value: u32) {
        unsafe { (address as *mut u32).write(value) };
    }

    /// Writes `value` at `address`, a pointer of a [`Made`] pool's memory.
    fn put_pointer(address: usize, value: usize) {
        unsafe { (address as *mut usize).write(value) };
    }

    /// A pool is read as the game keeps it: its workers, those busy, and
    /// its tasks ready, as many as its workers at most.
    #[test]
    fn a_pool_is_read_as_the_game_keeps_it() {
        let made = Made::new(1, 4, &[2], 10, 13, 3);
        assert_eq!(
            unsafe { pool_at(made.at, 1) },
            Some(Pool {
                workers: 4,
                busy: 1,
                ready: 3
            })
        );
        let many = Made::new(0, 2, &[], 2040, 2050, 10);
        assert_eq!(
            unsafe { pool_at(many.at, 0) },
            Some(Pool {
                workers: 2,
                busy: 0,
                ready: 2
            })
        );
        let taken = Made::new(0, 4, &[0, 1], 7, 9, 0);
        assert_eq!(
            unsafe { pool_at(taken.at, 0) }.map(|pool| pool.ready),
            Some(0)
        );
    }

    /// A pool whose words are not those of a pool the game made is not
    /// read: unmade, of another number, of no workers or a busy mark
    /// neither 0 nor 1.
    #[test]
    fn a_pool_unmade_is_not_read() {
        let made = Made::new(0, 4, &[], 0, 0, 0);
        assert!(unsafe { pool_at(made.at, 1) }.is_none());
        put(made.at + MADE_AT, 0);
        assert!(unsafe { pool_at(made.at, 0) }.is_none());
        let none = Made::new(0, 4, &[], 0, 0, 0);
        put(none.at + COUNT_AT, 0);
        assert!(unsafe { pool_at(none.at, 0) }.is_none());
        let odd = Made::new(0, 4, &[], 0, 0, 0);
        put(odd.records + BUSY_AT, 7);
        assert!(unsafe { pool_at(odd.at, 0) }.is_none());
        let unset = Made::new(0, 4, &[], 0, 0, 0);
        put_pointer(unset.at + WORKERS_AT, 0);
        assert!(unsafe { pool_at(unset.at, 0) }.is_none());
    }

    /// A join with tasks unfinished asks each pool with tasks ready and
    /// workers asleep for its busy workers and one for each task ready,
    /// all at most; one with nothing unfinished reads nothing.
    #[test]
    fn a_join_wakes_workers_for_tasks_stranded() {
        let pools = [
            Some(Pool {
                workers: 8,
                busy: 1,
                ready: 3,
            }),
            Some(Pool {
                workers: 2,
                busy: 2,
                ready: 5,
            }),
        ];
        let mut asked = Vec::new();
        let found = review(
            || true,
            |number| pools[number],
            |number, wanted| asked.push((number, wanted)),
        );
        assert_eq!(asked, [(0, 4)]);
        assert_eq!(
            found,
            Review {
                unfinished: true,
                stranded: true,
                woken: 3
            }
        );
        let read = Cell::new(0);
        let found = review(
            || false,
            |number| {
                read.set(read.get() + 1);
                pools[number]
            },
            |_, _| panic!("nothing is asked of a finished graph"),
        );
        assert_eq!(found, Review::default());
        assert_eq!(read.get(), 0);
        let full = [
            Some(Pool {
                workers: 4,
                busy: 1,
                ready: 9,
            }),
            None,
        ];
        let mut asked = Vec::new();
        let found = review(
            || true,
            |number| full[number],
            |number, wanted| asked.push((number, wanted)),
        );
        assert_eq!(asked, [(0, 4)]);
        assert_eq!(found.woken, 3);
    }
}
