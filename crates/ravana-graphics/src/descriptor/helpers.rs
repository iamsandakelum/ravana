//! Threads kept for record rounds: a round's pieces of heap memory read and
//! its slots made are spread over them and the round's own thread. The
//! threads are made once and wait between batches, as threads made and
//! let go for each round brought the process down in parallel runs of the
//! card tests. Each takes the helper priority as it starts, and the fast
//! cores from `RAVANA_FAST_CORES=2`, as the other pools do
//! (`ravana_watch::place_pool`).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

/// The threads a batch runs on, with the caller's.
const THREADS: usize = 6;

/// Whether a call that panicked was said.
static PANIC_SAID: AtomicBool = AtomicBool::new(false);

/// A batch's work, its lifetime let go while [`Helpers::each`] holds it.
#[derive(Clone, Copy)]
struct Work(*const (dyn Fn(usize) + Sync));

// SAFETY: the work may be called from any thread, being `Sync`, and
// `Helpers::each` keeps it alive until no helper is inside a call.
unsafe impl Send for Work {}

/// The batch the helpers are at.
struct Batch {
    /// What to do with each number below `count`; none between batches.
    work: Option<Work>,
    /// The next number to give out.
    next: usize,
    /// The numbers of the batch.
    count: usize,
    /// Helpers inside a call.
    running: usize,
}

/// Threads kept for rounds, and the batch they are at.
struct Helpers {
    /// The batch.
    batch: Mutex<Batch>,
    /// Told when a batch begins.
    more: Condvar,
    /// Told when the last helper inside a call leaves it.
    idle: Condvar,
    /// Held by the caller of a batch: one batch at a time.
    turn: Mutex<()>,
}

/// The helpers, made at the first batch.
static HELPERS: OnceLock<&'static Helpers> = OnceLock::new();

/// Runs `call` for a number of a batch, a panic said once and the call
/// let go.
fn guarded(call: impl FnOnce()) {
    if catch_unwind(AssertUnwindSafe(call)).is_err() && !PANIC_SAID.swap(true, Ordering::Relaxed) {
        tracing::error!(target: "d3d12", "a record round's job failed; the round goes on without it");
    }
}

/// The next number of the batch in `batch`, with its work.
fn take(batch: &mut Batch) -> Option<(Work, usize)> {
    let work = batch.work?;
    if batch.next >= batch.count {
        return None;
    }
    batch.next += 1;
    Some((work, batch.next - 1))
}

impl Helpers {
    /// The batch, locked.
    fn batch(&self) -> MutexGuard<'_, Batch> {
        self.batch.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Helpers kept for good, their threads started.
    fn new() -> &'static Self {
        let helpers = Box::new(Self {
            batch: Mutex::new(Batch {
                work: None,
                next: 0,
                count: 0,
                running: 0,
            }),
            more: Condvar::new(),
            idle: Condvar::new(),
            turn: Mutex::new(()),
        });
        let helpers: &'static Self = Box::leak(helpers);
        for at in 1..THREADS {
            let made = std::thread::Builder::new()
                .name(format!("ravana-heap-help-{at}"))
                .spawn(move || helpers.help());
            if made.is_err() {
                tracing::warn!(target: "d3d12", "a record round's helper thread could not start; rounds use those that did");
            }
        }
        helpers
    }

    /// A helper's life: each number of each batch it can take, called.
    fn help(&self) {
        ravana_watch::place_pool();
        let mut batch = self.batch();
        loop {
            let Some((work, number)) = take(&mut batch) else {
                batch = self
                    .more
                    .wait(batch)
                    .unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            batch.running += 1;
            drop(batch);
            guarded(|| unsafe { (*work.0)(number) });
            batch = self.batch();
            batch.running -= 1;
            if batch.running == 0 {
                self.idle.notify_all();
            }
        }
    }

    /// Calls `work` with every number below `count`, on the helpers and
    /// this thread, and returns once every call has.
    #[expect(
        clippy::transmute_ptr_to_ptr,
        reason = "only a transmute lets the work's lifetime go, and each holds it until no helper is inside a call"
    )]
    fn each(&self, count: usize, work: &(dyn Fn(usize) + Sync)) {
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        let erased = unsafe {
            std::mem::transmute::<
                *const (dyn Fn(usize) + Sync + '_),
                *const (dyn Fn(usize) + Sync + 'static),
            >(work)
        };
        {
            let mut batch = self.batch();
            batch.work = Some(Work(erased));
            batch.next = 0;
            batch.count = count;
        }
        self.more.notify_all();
        loop {
            let Some((_, number)) = take(&mut self.batch()) else {
                break;
            };
            guarded(|| work(number));
        }
        let mut batch = self.batch();
        batch.work = None;
        while batch.running > 0 {
            batch = self
                .idle
                .wait(batch)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Calls `work` with every number below `count`, spread over the threads
/// kept for rounds and this one when there are two or more, and returns
/// once every call has; a call that panics is said once and let go.
pub fn each(count: usize, work: &(dyn Fn(usize) + Sync)) {
    if count < 2 {
        (0..count).for_each(|number| guarded(|| work(number)));
        return;
    }
    HELPERS.get_or_init(Helpers::new).each(count, work);
}
