//! Views of the game's per-draw memory made on a thread of their own,
//! `RAVANA_VIEWS_APART`, on unless 0. The game's own threads made each
//! view at their table bind or view write (`super`), some 7,000 a frame in
//! the busy streets at 1.5 to 2.8 us each, and looked 35,000 more up, on
//! the threads that record the game's frame. With the switch on, such a
//! thread only hands the bind or the write on, and the thread
//! `ravana-views` makes the views as the game's thread would have: a list
//! finds each standing where the thread was ahead of it and makes it where
//! it was not, as without views made ahead. A view is kept only where the
//! record it was made from still lies in its slot once it is made, as the
//! game may have written the slot again since its call. Each of the game's
//! threads hands its calls to a queue of its own; the thread takes every
//! queue's calls in turn, looks on for a while after the last, and sleeps
//! until a call wakes it. A queue holding [`MOST_WAITING`] calls takes no
//! more until the thread empties it, those calls left to the lists and
//! counted. A queue is a ring only its game thread writes and only the
//! thread reads (`RAVANA_VIEWS_APART_RING`), so a hand takes no lock and no
//! fence, where it took the queue's lock, whose line the thread took back
//! at every look, and a full fence before it read whether the thread
//! sleeps; a hand that misses the thread's going to sleep leaves its call
//! to the thread's next nap's end, [`RING_NAP`] later, or to the lists.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering, fence};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

use super::super::{APART_DROPPED, APART_HANDED, count};

/// Whether the views are made on a thread of their own:
/// `RAVANA_VIEWS_APART`, on unless 0.
static APART: Flag = Flag::new("RAVANA_VIEWS_APART", Rule::OnUnlessZero);

/// Whether a game thread's calls go in a ring it alone writes, with no
/// lock and no fence: `RAVANA_VIEWS_APART_RING`, on unless 0.
static RING: Flag = Flag::new("RAVANA_VIEWS_APART_RING", Rule::OnUnlessZero);

/// The longest the thread sleeps without a call waking it where the calls
/// go in rings, as a hand reads whether it sleeps with no fence.
const RING_NAP: Duration = Duration::from_millis(2);

/// The calls a queue holds at most.
const MOST_WAITING: usize = 8_192;

/// How long the thread looks on for calls after the last before it sleeps.
const LOOK_ON: Duration = Duration::from_micros(200);

/// The longest the thread sleeps without a call waking it.
const NAP: Duration = Duration::from_millis(50);

/// A call of the game's whose views the thread makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Call {
    /// A bind of the table at the first address, which the game's runtime
    /// filled with the layout at the second.
    Bound(u64, u64),
    /// A write of a placed buffer view at a handle past the slots its
    /// heap's card side mirrors.
    Written(usize),
}

/// A game thread's calls waiting for the thread: under a lock, or with
/// `RAVANA_VIEWS_APART_RING` in a ring of three words a call that only
/// that thread writes and only the thread reads.
#[derive(Debug)]
struct Queue {
    /// The calls, under a lock.
    locked: Mutex<Vec<Call>>,
    /// The ring's words: a call's kind, then its two values.
    words: Box<[AtomicU64]>,
    /// The calls handed into the ring so far, written by the game's thread
    /// alone, on lines of memory of its own.
    tail: Apart<AtomicU64>,
    /// The calls the thread took from the ring so far, written by it alone,
    /// on lines of memory of its own.
    head: Apart<AtomicU64>,
}

/// A value on lines of memory of its own, so a thread writing it meets no
/// other value's readers there.
#[derive(Debug, Default)]
#[repr(align(128))]
struct Apart<T>(T);

impl<T> std::ops::Deref for Apart<T> {
    type Target = T;

    /// The value.
    fn deref(&self) -> &T {
        &self.0
    }
}

/// A ring's words a call.
const WORDS_A_CALL: usize = 3;

/// The word of a ring that tells a bind.
const BOUND: u64 = 1;

/// The word of a ring that tells a write.
const WRITTEN: u64 = 2;

impl Queue {
    /// An empty queue, its ring made where the calls go in rings.
    fn new() -> Self {
        let words = if ring_on() {
            (0..MOST_WAITING * WORDS_A_CALL)
                .map(|_| AtomicU64::new(0))
                .collect()
        } else {
            Box::default()
        };
        Self {
            locked: Mutex::new(Vec::new()),
            words,
            tail: Apart::default(),
            head: Apart::default(),
        }
    }

    /// Hands `call` into the ring, on its game thread, `seen` the calls
    /// taken as it last read them: whether it had room.
    fn push(&self, call: Call, seen: &mut u64) -> bool {
        let most = u64::try_from(MOST_WAITING).unwrap_or(u64::MAX);
        let tail = self.tail.load(Ordering::Relaxed);
        if tail.wrapping_sub(*seen) >= most {
            *seen = self.head.load(Ordering::Acquire);
            if tail.wrapping_sub(*seen) >= most {
                return false;
            }
        }
        let (kind, first, second) = match call {
            Call::Bound(first, layout) => (BOUND, first, layout),
            Call::Written(handle) => (WRITTEN, u64::try_from(handle).unwrap_or(0), 0),
        };
        let at = usize::try_from(tail % most).unwrap_or(0) * WORDS_A_CALL;
        if let Some(words) = self.words.get(at..at + WORDS_A_CALL) {
            words[0].store(kind, Ordering::Relaxed);
            words[1].store(first, Ordering::Relaxed);
            words[2].store(second, Ordering::Relaxed);
        }
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        true
    }

    /// Takes every call waiting, in the ring or under the lock, into
    /// `taken`, on the thread.
    fn take(&self, taken: &mut Vec<Call>) {
        std::mem::swap(&mut *locked(&self.locked), taken);
        let most = u64::try_from(MOST_WAITING).unwrap_or(u64::MAX);
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        for number in head..tail {
            let at = usize::try_from(number % most).unwrap_or(0) * WORDS_A_CALL;
            let Some(words) = self.words.get(at..at + WORDS_A_CALL) else {
                continue;
            };
            let first = words[1].load(Ordering::Relaxed);
            match words[0].load(Ordering::Relaxed) {
                BOUND => taken.push(Call::Bound(first, words[2].load(Ordering::Relaxed))),
                WRITTEN => taken.push(Call::Written(usize::try_from(first).unwrap_or(0))),
                _ => {}
            }
        }
        if tail != head {
            self.head.store(tail, Ordering::Release);
        }
    }

    /// Whether calls wait, in the ring or under the lock.
    fn waiting(&self) -> bool {
        self.tail.load(Ordering::Acquire) != self.head.load(Ordering::Relaxed)
            || !locked(&self.locked).is_empty()
    }
}

/// Whether the calls go in rings, `RAVANA_VIEWS_APART_RING`, decided once
/// for the run, as every queue's ring is made by it.
fn ring_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| RING.on())
}

/// Every game thread's queue.
static QUEUES: Mutex<Vec<Arc<Queue>>> = Mutex::new(Vec::new());

/// Queues joined so far, for the thread to take a new list of them.
static JOINED: AtomicU64 = AtomicU64::new(0);

/// Whether the thread sleeps, or is about to.
static ASLEEP: AtomicBool = AtomicBool::new(false);

/// Whether a call came since the thread last woke, and its wake.
static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

/// The nanoseconds the thread spent making views since the staged views'
/// last line.
static BUSY: AtomicU64 = AtomicU64::new(0);

/// The calls handed and not yet made, for the tests to wait on.
#[cfg(test)]
static PENDING: AtomicU64 = AtomicU64::new(0);

/// What the thread runs each time it takes calls, for benches whose game
/// threads take test switches of their own, which the thread takes too so
/// it makes the views those threads would have.
#[cfg(test)]
pub(crate) static WAYS: Mutex<Option<fn()>> = Mutex::new(None);

thread_local! {
    /// This game thread's queue, once it handed a call, with the calls the
    /// thread took from its ring as this thread last read them.
    static MINE: RefCell<Option<(Arc<Queue>, u64)>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// What the tests take [`on`] to say on their thread.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the views are made on a thread of their own:
/// `RAVANA_VIEWS_APART`, on unless 0. In tests, the test thread decides.
pub(crate) fn on() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        APART.on()
    }
}

/// The switch as set, whatever a test thread says, for benches that call
/// as the game does.
#[cfg(test)]
pub(crate) fn switched() -> bool {
    APART.on()
}

/// A lock, whether or not a panicking thread held it.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the thread runs, started the first time it is asked.
fn running() -> bool {
    static STARTED: OnceLock<bool> = OnceLock::new();
    *STARTED.get_or_init(|| {
        std::thread::Builder::new()
            .name(String::from("ravana-views"))
            .spawn(serve)
            .is_ok()
    })
}

/// Hands `call` to the thread, with the switch on and the thread running:
/// whether it was handed, the caller making its views itself where it was
/// not. A full queue takes it as handed, its views left to the lists.
pub(crate) fn hand(call: Call) -> bool {
    if !on() || !running() {
        return false;
    }
    let ring = ring_on();
    let taken = MINE.with(|mine| {
        let mut mine = mine.borrow_mut();
        let (queue, seen) = mine.get_or_insert_with(|| (joined(), 0));
        #[cfg(test)]
        PENDING.fetch_add(1, Ordering::SeqCst);
        if ring {
            return queue.push(call, seen);
        }
        let mut waiting = locked(&queue.locked);
        if waiting.len() >= MOST_WAITING {
            return false;
        }
        waiting.push(call);
        true
    });
    if !taken {
        #[cfg(test)]
        PENDING.fetch_sub(1, Ordering::SeqCst);
        count(APART_DROPPED);
        return true;
    }
    count(APART_HANDED);
    if !ring {
        fence(Ordering::SeqCst);
    }
    if ASLEEP.load(if ring {
        Ordering::Relaxed
    } else {
        Ordering::SeqCst
    }) {
        *locked(&WAKE.0) = true;
        WAKE.1.notify_one();
    }
    true
}

/// A new queue for the calling game thread, joined to every queue.
fn joined() -> Arc<Queue> {
    let queue = Arc::new(Queue::new());
    locked(&QUEUES).push(Arc::clone(&queue));
    JOINED.fetch_add(1, Ordering::SeqCst);
    queue
}

/// The thread: takes every queue's calls in turn and makes their views,
/// looks on for [`LOOK_ON`] after the last, then sleeps until a call wakes
/// it.
fn serve() {
    ravana_watch::place_pool();
    let mut queues: Vec<Arc<Queue>> = Vec::new();
    let mut joined = 0;
    let mut taken: Vec<Call> = Vec::new();
    let mut last = Instant::now();
    loop {
        let now = JOINED.load(Ordering::SeqCst);
        if now != joined {
            joined = now;
            queues.clear();
            queues = current();
        }
        if take_all(&queues, &mut taken) {
            last = Instant::now();
        } else if last.elapsed() < LOOK_ON {
            std::thread::yield_now();
        } else {
            sleep(&queues, joined);
            last = Instant::now();
        }
    }
}

/// Every queue whose game thread is alive or which holds calls, those of
/// threads gone and emptied let go.
fn current() -> Vec<Arc<Queue>> {
    let mut all = locked(&QUEUES);
    all.retain(|queue| Arc::strong_count(queue) > 1 || queue.waiting());
    all.clone()
}

/// Takes every queue's calls in turn through `taken` and makes their
/// views, the time counted: whether there were any.
fn take_all(queues: &[Arc<Queue>], taken: &mut Vec<Call>) -> bool {
    #[cfg(test)]
    if let Some(ways) = *locked(&WAYS) {
        ways();
    }
    let began = Instant::now();
    let mut any = false;
    for queue in queues {
        queue.take(taken);
        any |= !taken.is_empty();
        for call in taken.drain(..) {
            make(call);
            #[cfg(test)]
            PENDING.fetch_sub(1, Ordering::SeqCst);
        }
    }
    if any {
        let nanos = u64::try_from(began.elapsed().as_nanos()).unwrap_or(u64::MAX);
        BUSY.fetch_add(nanos, Ordering::Relaxed);
    }
    any
}

/// Makes the views of `call` as the game's thread would have.
fn make(call: Call) {
    match call {
        Call::Bound(first, layout) => super::bound(first, layout),
        Call::Written(handle) => super::made_past(handle),
    }
}

/// Sleeps until a call wakes the thread, [`NAP`] at most, or [`RING_NAP`]
/// where the calls go in rings, unless one of `queues` holds calls or a
/// queue joined since `joined` was read.
fn sleep(queues: &[Arc<Queue>], joined: u64) {
    ASLEEP.store(true, Ordering::SeqCst);
    fence(Ordering::SeqCst);
    let waiting =
        JOINED.load(Ordering::SeqCst) != joined || queues.iter().any(|queue| queue.waiting());
    if !waiting {
        let mut woken = locked(&WAKE.0);
        if !*woken {
            woken = WAKE
                .1
                .wait_timeout(woken, if ring_on() { RING_NAP } else { NAP })
                .map_or_else(|poisoned| poisoned.into_inner().0, |(guard, _)| guard);
        }
        *woken = false;
    }
    ASLEEP.store(false, Ordering::SeqCst);
}

/// The nanoseconds the thread spent making views since the last ask.
pub(crate) fn take_busy_nanos() -> u64 {
    BUSY.swap(0, Ordering::Relaxed)
}

/// Waits until the thread has made the views of every call handed, for
/// the tests.
#[cfg(test)]
pub(crate) fn drained() {
    let since = Instant::now();
    while PENDING.load(Ordering::SeqCst) != 0 && since.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering, fence};
    use std::time::Instant;

    use super::{ASLEEP, Call, MOST_WAITING, Queue, locked};

    /// The `number`th call of a run: binds and writes in turn, each with
    /// values of its own.
    fn nth(number: u64) -> Call {
        if number.is_multiple_of(2) {
            Call::Bound(number, number.wrapping_mul(3))
        } else {
            Call::Written(usize::try_from(number).unwrap_or(0))
        }
    }

    /// A game thread handing 100,000 calls into its ring while the thread
    /// takes them, the ring going round many times and full now and then:
    /// every call comes once, in the order handed.
    #[test]
    fn a_ring_gives_every_call_once_in_order() {
        let queue = Arc::new(Queue::new());
        let calls = 100_000_u64;
        let handing = {
            let queue = Arc::clone(&queue);
            std::thread::spawn(move || {
                let mut seen = 0;
                for number in 0..calls {
                    while !queue.push(nth(number), &mut seen) {
                        std::hint::spin_loop();
                    }
                }
            })
        };
        let (mut got, mut taken) = (Vec::new(), Vec::new());
        let since = Instant::now();
        while got.len() < usize::try_from(calls).unwrap() && since.elapsed().as_secs() < 30 {
            queue.take(&mut taken);
            got.append(&mut taken);
        }
        handing.join().unwrap();
        assert_eq!(got.len(), usize::try_from(calls).unwrap());
        assert!(
            got.iter()
                .zip(0..)
                .all(|(&call, number)| call == nth(number))
        );
        assert!(!queue.waiting());
    }

    /// A ring holding [`MOST_WAITING`] calls takes no more until the thread
    /// takes them, then takes calls again.
    #[test]
    fn a_full_ring_takes_no_more_until_taken() {
        let queue = Queue::new();
        let mut seen = 0;
        for number in 0..u64::try_from(MOST_WAITING).unwrap() {
            assert!(queue.push(nth(number), &mut seen));
        }
        assert!(!queue.push(nth(0), &mut seen));
        let mut taken = Vec::new();
        queue.take(&mut taken);
        assert_eq!(taken.len(), MOST_WAITING);
        assert!(queue.push(nth(7), &mut seen));
        taken.clear();
        queue.take(&mut taken);
        assert_eq!(taken, [nth(7)]);
    }

    /// A bench, with `--ignored --nocapture` in release: one game thread and
    /// then eight hand 1,000,000 calls each to queues of their own while a
    /// thread takes them as the views' thread looks, under the lock with a
    /// fence before the look at whether it sleeps, and into rings with
    /// neither, five rounds of each way in turn; it tells the nanoseconds a
    /// hand took at the median thread of each way at the median round.
    #[test]
    #[ignore = "a bench: run with --ignored --nocapture, in release"]
    #[expect(clippy::print_stdout, reason = "a bench tells its times")]
    fn hands_bench() {
        let hands = 1_000_000_u32;
        for threads in [1_usize, 8] {
            let mut taken_times = [Vec::new(), Vec::new()];
            for round in 0..10_u32 {
                let ring = round % 2 == 1;
                let queues: Vec<Arc<Queue>> =
                    (0..threads).map(|_| Arc::new(Queue::new())).collect();
                let (done, started) = (AtomicBool::new(false), AtomicUsize::new(0));
                let mut each: Vec<f64> = std::thread::scope(|scope| {
                    scope.spawn(|| {
                        let mut taken = Vec::new();
                        while !done.load(Ordering::Acquire) {
                            let mut any = false;
                            for queue in &queues {
                                queue.take(&mut taken);
                                any |= !taken.is_empty();
                                taken.clear();
                            }
                            if !any {
                                std::thread::yield_now();
                            }
                        }
                    });
                    let handing: Vec<_> = queues
                        .iter()
                        .map(|queue| {
                            let started = &started;
                            scope.spawn(move || {
                                started.fetch_add(1, Ordering::AcqRel);
                                while started.load(Ordering::Acquire) < threads {
                                    std::hint::spin_loop();
                                }
                                let began = Instant::now();
                                let mut seen = 0;
                                for number in (0..hands).map(u64::from) {
                                    if ring {
                                        while !queue.push(nth(number), &mut seen) {
                                            std::hint::spin_loop();
                                        }
                                        std::hint::black_box(ASLEEP.load(Ordering::Relaxed));
                                    } else {
                                        locked(&queue.locked).push(nth(number));
                                        fence(Ordering::SeqCst);
                                        std::hint::black_box(ASLEEP.load(Ordering::SeqCst));
                                    }
                                }
                                began.elapsed().as_secs_f64() * 1e9 / f64::from(hands)
                            })
                        })
                        .collect();
                    let each = handing
                        .into_iter()
                        .map(|thread| thread.join().unwrap())
                        .collect();
                    done.store(true, Ordering::Release);
                    each
                });
                each.sort_unstable_by(f64::total_cmp);
                taken_times[usize::from(ring)].push(each[each.len() / 2]);
            }
            let [locked_time, ring_time] = taken_times.each_mut().map(|times| {
                times.sort_unstable_by(f64::total_cmp);
                times[times.len() / 2]
            });
            println!(
                "views' hands, {threads} threads: {locked_time:.1} ns a hand under the lock, {ring_time:.1} ns into a ring, {:.2} of the time",
                ring_time / locked_time
            );
        }
    }
}
