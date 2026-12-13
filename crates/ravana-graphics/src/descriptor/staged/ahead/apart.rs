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
//! counted.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering, fence};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

use super::super::{APART_DROPPED, APART_HANDED, count};

/// Whether the views are made on a thread of their own:
/// `RAVANA_VIEWS_APART`, on unless 0.
static APART: Flag = Flag::new("RAVANA_VIEWS_APART", Rule::OnUnlessZero);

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

/// A game thread's calls waiting for the thread.
#[derive(Debug, Default)]
struct Queue(Mutex<Vec<Call>>);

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
    /// This game thread's queue, once it handed a call.
    static MINE: RefCell<Option<Arc<Queue>>> = const { RefCell::new(None) };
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
    let taken = MINE.with(|mine| {
        let mut mine = mine.borrow_mut();
        let queue = mine.get_or_insert_with(joined);
        let mut waiting = locked(&queue.0);
        if waiting.len() >= MOST_WAITING {
            return false;
        }
        #[cfg(test)]
        PENDING.fetch_add(1, Ordering::SeqCst);
        waiting.push(call);
        true
    });
    if !taken {
        count(APART_DROPPED);
        return true;
    }
    count(APART_HANDED);
    fence(Ordering::SeqCst);
    if ASLEEP.load(Ordering::SeqCst) {
        *locked(&WAKE.0) = true;
        WAKE.1.notify_one();
    }
    true
}

/// A new queue for the calling game thread, joined to every queue.
fn joined() -> Arc<Queue> {
    let queue = Arc::new(Queue::default());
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
    all.retain(|queue| Arc::strong_count(queue) > 1 || !locked(&queue.0).is_empty());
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
        std::mem::swap(&mut *locked(&queue.0), taken);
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

/// Sleeps until a call wakes the thread, [`NAP`] at most, unless one of
/// `queues` holds calls or a queue joined since `joined` was read.
fn sleep(queues: &[Arc<Queue>], joined: u64) {
    ASLEEP.store(true, Ordering::SeqCst);
    fence(Ordering::SeqCst);
    let waiting = JOINED.load(Ordering::SeqCst) != joined
        || queues.iter().any(|queue| !locked(&queue.0).is_empty());
    if !waiting {
        let mut woken = locked(&WAKE.0);
        if !*woken {
            woken = WAKE
                .1
                .wait_timeout(woken, NAP)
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
