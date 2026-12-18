//! List calls written down and applied by threads of Ravana's beside the
//! title's, on unless `RAVANA_THIN=0`. The title makes tens of thousands of
//! list calls a frame, and working each out inside the call keeps its
//! recording threads busy while the card waits; on the console such a call
//! only writes a few words that the card reads when the list runs. A call
//! given to [`write()`] keeps what it reads at the call and is written,
//! closure and all, into its list's chunk of words behind the calls before
//! it, with no allocation and no lock but the list's own; a chunk goes to
//! the threads once it holds 1,024 words, or at the list's close, and a
//! thread applies a list's chunks in order, several lists at once. A
//! list's first call after a hand-over or a reset takes a chunk with room
//! for a whole chunk from those the threads gave back
//! (`RAVANA_THIN_ROOM`), so none grows a step at a time on the game's
//! thread, and a list at rest holds no room. A call reading a few of the
//! title's words, as root constants are, keeps them among its own words
//! too (`RAVANA_THIN_WORDS_IN_PLACE`), with no vector of their own. A
//! thread that finds no stream in line looks for one a while before it
//! sleeps, at most two at once (`RAVANA_THIN_SPIN_US`), so a hand-over
//! meanwhile wakes no thread from the game's, where a wake is a system
//! call. There
//! are as many threads as logical processors the run's placement leaves
//! beside the game's fast cores and the submission line's core, eight at
//! least, as the game's busiest frames hold far more lists than threads
//! (`RAVANA_THIN_THREADS` sets the count); with `RAVANA_THIN_SMALL_CPU` a
//! PC of 12 logical processors or fewer has half of them, as more threads
//! than cores take the game's own threads' cores from them. A
//! submission writes its own last call into each list's stream, which takes
//! the list's PC side out once the calls before it are applied, and the
//! submission waits in the line until every one has; on a queue off the
//! line it waits for the streams at once. A reset or a release drops the
//! calls written down for no submission, as they will not run. A list that
//! binds a bake's pipeline is applied at its calls from then on, once the
//! calls handed over before are, `RAVANA_THIN_BAKE`: the pass ahead of a
//! bake draw uploads every texture slot due at that moment, which holds
//! only when the lists recorded before it are applied before it. A thread
//! notes whether the chunk it applies is of a submitted recording, which
//! the submission line waits for, or recorded ahead of any submission,
//! whose takes of scratch slots leave the reserve free; with
//! `RAVANA_THIN_DUE_FIRST` a thread takes a stream holding calls of a
//! submitted recording before the streams in line ahead of it that hold
//! only calls recorded ahead, with `RAVANA_THIN_DUE_LARGEST` the one of
//! those with the most chunks waiting, the oldest of them; and with
//! `RAVANA_THIN_YIELD_TO_DUE` a thread applying a stream whose next chunk
//! holds calls recorded ahead puts it back in line between two chunks
//! while such a stream waits there, so no submission waits behind whole
//! streams of work recorded ahead, each list's calls still in their
//! order. The streams' line
//! a second tells beside the time applying the processor time each thread
//! had, so time a thread waited for a processor or a lock shows as the
//! difference, and splits the time applying by the kind of core a
//! stream's thread was on as it began, a performance or an efficiency
//! core, and tells how long the streams holding calls of a submitted
//! recording stood in line.

use std::cell::Cell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Once, OnceLock, PoisonError, Weak};
use std::time::Instant;

use ravana_core::switches::{Flag, Number, Rule};

use super::object::List;
use crate::object::Object;
use crate::pipeline::Pipeline;

/// Whether list calls are written down and applied by threads of Ravana's:
/// on unless `RAVANA_THIN=0`, which applies each inside the title's call.
pub static THIN: Flag = Flag::new("RAVANA_THIN", Rule::OnUnlessZero);

/// How many threads apply the streams where set: `RAVANA_THIN_THREADS`,
/// from 1 to 32; unset, as [`count_of`] counts them from the processors
/// the run's placement leaves them.
static THREADS: Number = Number::new("RAVANA_THIN_THREADS");

/// The threads where the run's placement leaves them no room of their
/// own, and the fewest it gives them where it does.
const THREADS_DEFAULT: usize = 8;

/// Whether a PC of [`SMALL_CPU`] logical processors or fewer has half of
/// them apply the streams: `RAVANA_THIN_SMALL_CPU`, on unless 0.
static SMALL_CPU_ON: Flag = Flag::new("RAVANA_THIN_SMALL_CPU", Rule::OnUnlessZero);

/// The most logical processors of a PC whose threads are half of them.
const SMALL_CPU: usize = 12;

/// The fewest threads a PC of few logical processors has.
const SMALL_CPU_LEAST: usize = 2;

/// Whether the threads time each call they apply and count it by its
/// kind, the method that wrote it down: `RAVANA_THIN_COSTS`, only when 1.
static COSTS_ON: Flag = Flag::new("RAVANA_THIN_COSTS", Rule::OnlyIfOne);

/// Whether a thread takes a stream holding calls of a submitted
/// recording, which the submission line waits for, before the streams in
/// line ahead of it that hold only calls recorded ahead of any submission:
/// `RAVANA_THIN_DUE_FIRST`, on unless 0.
static DUE_FIRST: Flag = Flag::new("RAVANA_THIN_DUE_FIRST", Rule::OnUnlessZero);

/// A test's word on taking streams due first, for the threads it cannot
/// reach otherwise: 0 as `RAVANA_THIN_DUE_FIRST` says, 1 off, 2 on.
#[cfg(test)]
static DUE_FORCED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Whether the threads take streams due first, `RAVANA_THIN_DUE_FIRST`, a
/// test's word first.
fn due_first() -> bool {
    #[cfg(test)]
    match DUE_FORCED.load(Ordering::SeqCst) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    DUE_FIRST.on()
}

/// Has the threads take streams due first or not, whatever
/// `RAVANA_THIN_DUE_FIRST` says; none goes back to it.
#[cfg(test)]
pub(crate) fn force_due_first(on: Option<bool>) {
    let word = match on {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    DUE_FORCED.store(word, Ordering::SeqCst);
}

/// Whether, of the streams in line holding calls of a submitted recording,
/// a thread takes the one with the most chunks waiting, the oldest of
/// those: `RAVANA_THIN_DUE_LARGEST`, on unless 0.
static DUE_LARGEST: Flag = Flag::new("RAVANA_THIN_DUE_LARGEST", Rule::OnUnlessZero);

/// Whether a thread applying a stream whose next chunk holds calls
/// recorded ahead puts it back in line between two chunks while a stream
/// holding calls of a submitted recording waits there:
/// `RAVANA_THIN_YIELD_TO_DUE`, on unless 0.
static YIELD_TO_DUE: Flag = Flag::new("RAVANA_THIN_YIELD_TO_DUE", Rule::OnUnlessZero);

/// A test's word on putting streams back in line for those due, for the
/// threads it cannot reach otherwise: 0 as `RAVANA_THIN_YIELD_TO_DUE`
/// says, 1 off, 2 on.
#[cfg(test)]
static YIELD_FORCED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Whether the threads put streams back in line for those due,
/// `RAVANA_THIN_YIELD_TO_DUE`, a test's word first.
fn yield_to_due() -> bool {
    #[cfg(test)]
    match YIELD_FORCED.load(Ordering::SeqCst) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    YIELD_TO_DUE.on()
}

/// Has the threads put streams back in line for those due or not,
/// whatever `RAVANA_THIN_YIELD_TO_DUE` says; none goes back to it.
#[cfg(test)]
pub(crate) fn force_yield_to_due(on: Option<bool>) {
    let word = match on {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    YIELD_FORCED.store(word, Ordering::SeqCst);
}

/// Streams put back in line for a stream due since the streams' last line.
static YIELDED: AtomicU64 = AtomicU64::new(0);

/// Since the streams' last line: the streams holding calls of a submitted
/// recording that threads took from the line, their microseconds in line
/// summed and the longest, and the streams in line ahead of them they
/// were taken before.
static DUE_TAKEN: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// When the streams' times in line are counted from, fixed at the first
/// ask.
static EPOCH: OnceLock<Instant> = OnceLock::new();

/// The microseconds since [`EPOCH`].
fn micros_now() -> u64 {
    micros_since(*EPOCH.get_or_init(Instant::now))
}

/// The kinds of calls the costs line tells.
const COSTS_TOLD: usize = 20;

/// Whether the threads time the calls they apply, `RAVANA_THIN_COSTS=1`:
/// for the parts of running draws too.
pub fn costs_on() -> bool {
    COSTS_ON.on()
}

/// A thread's laps of `N` parts not yet added to their totals, and the
/// calls it holds them for.
pub type HeldLaps<const N: usize> = Cell<([u64; N], u32)>;

/// A call's parts timed as it runs, with `RAVANA_THIN_COSTS=1`: each lap
/// counts the nanoseconds since the last, or the beginning, as its part,
/// and when the call is done they go to the thread's held laps, `held`,
/// added to the totals `spent` every [`crate::output::tally::batch`]th
/// call of the thread's, so the list threads timing at once do not meet
/// on the totals' lines of memory at every lap; nothing timed without the
/// switch.
#[derive(Debug)]
pub struct Laps<'a, const N: usize> {
    /// The totals, by part.
    spent: &'a [AtomicU64; N],
    /// The thread's held laps for `spent`.
    held: &'static std::thread::LocalKey<HeldLaps<N>>,
    /// When the part being timed began.
    at: Option<Instant>,
    /// This call's time, by part.
    timed: [u64; N],
}

impl<'a, const N: usize> Laps<'a, N> {
    /// Begins timing into `spent`, through the thread's held laps `held`,
    /// when the switch is on.
    pub fn begin(
        spent: &'a [AtomicU64; N],
        held: &'static std::thread::LocalKey<HeldLaps<N>>,
    ) -> Self {
        Self {
            spent,
            held,
            at: costs_on().then(Instant::now),
            timed: [0; N],
        }
    }

    /// Counts the time since the last lap, or the beginning, as `part`;
    /// a `part` past the last lets that time go uncounted.
    pub fn lap(&mut self, part: usize) {
        let Some(at) = self.at.as_mut() else {
            return;
        };
        let now = Instant::now();
        let nanos = u64::try_from(now.duration_since(*at).as_nanos()).unwrap_or(u64::MAX);
        if let Some(lap) = self.timed.get_mut(part) {
            *lap += nanos;
        }
        *at = now;
    }
}

impl<const N: usize> Drop for Laps<'_, N> {
    /// Hands the call's laps to the thread's held ones, adding those to
    /// the totals at every [`crate::output::tally::batch`]th call.
    fn drop(&mut self) {
        if self.at.is_none() {
            return;
        }
        let (spent, laps) = (self.spent, self.timed);
        self.held.with(|cell| {
            let (mut held, mut calls) = cell.get();
            for (kept, lap) in held.iter_mut().zip(laps) {
                *kept += lap;
            }
            calls += 1;
            if calls >= crate::output::tally::batch() {
                for (total, kept) in spent.iter().zip(&mut held) {
                    if *kept != 0 {
                        total.fetch_add(*kept, Ordering::Relaxed);
                        *kept = 0;
                    }
                }
                calls = 0;
            }
            cell.set((held, calls));
        });
    }
}

/// The totals of `spent`, each counted from zero again.
pub fn take_laps<const N: usize>(spent: &[AtomicU64; N]) -> [u64; N] {
    spent
        .each_ref()
        .map(|total| total.swap(0, Ordering::Relaxed))
}

/// The most threads.
const MOST_THREADS: usize = 32;

/// How a list that binds a bake's pipeline is applied: `RAVANA_THIN_BAKE`,
/// 2 unless set; 0 by the threads like any other, 1 at its calls from that
/// bind until it binds another pipeline, once its own calls written down
/// are applied, 2 as 1 and once every list's calls handed over before are
/// applied too.
static BAKE_ORDER: Number = Number::new("RAVANA_THIN_BAKE");

/// The bake order by default.
const BAKE_ORDER_DEFAULT: i64 = 2;

/// A bake order at which a bake's bind waits for every list.
const AFTER_EVERY_LIST: u8 = 2;

/// The words at which a list's chunk goes to the threads.
const CHUNK_WORDS: usize = 1024;

/// The words a chunk kept for use again may hold room for at most.
const SPARE_WORDS: usize = 16 * CHUNK_WORDS;

/// Whether a list's chunk comes with room for a whole chunk of calls, a
/// list's own left without one between its recordings:
/// `RAVANA_THIN_ROOM`, on unless 0.
static ROOM: Flag = Flag::new("RAVANA_THIN_ROOM", Rule::OnUnlessZero);

/// A test's word on the chunks' room: 0 as `RAVANA_THIN_ROOM` says, 1
/// off, 2 on.
#[cfg(test)]
static ROOM_FORCED: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// Whether chunks come with their room, `RAVANA_THIN_ROOM`, a test's word
/// first.
fn room_on() -> bool {
    #[cfg(test)]
    match ROOM_FORCED.load(Ordering::SeqCst) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    ROOM.on()
}

/// Has chunks come with their room or not, whatever `RAVANA_THIN_ROOM`
/// says; none goes back to it.
#[cfg(test)]
pub(crate) fn force_room(on: Option<bool>) {
    let word = match on {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    ROOM_FORCED.store(word, Ordering::SeqCst);
}

/// The words of room a chunk comes with: a whole chunk and the largest
/// closure past it.
const ROOM_WORDS: usize = CHUNK_WORDS + 64;

/// Since the streams' last line: calls applied by the threads and their
/// microseconds, chunks applied, streams emptied, calls dropped unapplied,
/// binds of a bake's pipeline from which a list was applied at its calls,
/// and the microseconds the title waited before them.
static COUNTS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// Since the streams' last line: the microseconds of the streams applied
/// on a thread that was on a performance core as it began, on an
/// efficiency core, and where the kind of core was not known; and how many
/// streams were applied on each.
static BY_CORE: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// The kinds of core [`BY_CORE`] tells apart.
const CORE_KINDS: usize = 3;

/// The threads' clocks, each with the processor time it read at the last
/// line, in units of 100 nanoseconds.
static CLOCKS: Mutex<Vec<(ravana_sys::cpu::ThreadClock, u64)>> = Mutex::new(Vec::new());

/// The threads' ids, as each began serving.
static IDS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// The ids of the threads applying list calls, those started so far.
pub fn thread_ids() -> Vec<u32> {
    locked(&IDS).clone()
}

/// One call in this many on each of the game's threads is timed, its time
/// standing for all of them.
const TIMED_ONE_IN: u64 = 16;

/// Since the calls' last line: the game's list calls and the nanoseconds
/// its threads spent inside them, both from the calls timed; then the
/// calls applied at the call and their nanoseconds, every one timed.
static CALLS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The timed stretches inside list calls a thread holds before adding them
/// to the calls' totals and to what can hold a frame, so the game's
/// threads do not meet on those counts' lines of memory at every timed
/// call.
const INSIDE_BATCH: u32 = 8;

thread_local! {
    /// The list calls this thread made, for the one in sixteen it times.
    static MADE: Cell<u64> = const { Cell::new(0) };

    /// This thread's time inside list calls not yet added to the totals:
    /// its nanoseconds, the timed calls among it, the stretches held, and
    /// the nanoseconds under a whole microsecond what can hold a frame has
    /// not been given.
    static INSIDE: Cell<(u64, u64, u32, u64)> = const { Cell::new((0, 0, 0, 0)) };

    /// The nanoseconds under a whole microsecond of this thread's calls
    /// applied at the call that what can hold a frame has not been given.
    static AT_CALL_UNDER: Cell<u64> = const { Cell::new(0) };

    /// Whether this thread applies a chunk of calls recorded ahead of any
    /// submission of them, which no submission in the line waits for yet.
    static AHEAD: Cell<bool> = const { Cell::new(false) };
}

/// The threads applying a chunk of a submitted recording now, which the
/// submission line waits for.
static DUE_APPLYING: AtomicU64 = AtomicU64::new(0);

/// A thread applying a chunk of calls, noted for the takes of scratch
/// slots its calls make: one of a submitted recording, which the line
/// waits for, counted among those applied now, or one recorded ahead of
/// any submission.
#[derive(Debug)]
struct Applying {
    /// Whether the chunk is of a submitted recording.
    due: bool,
}

impl Applying {
    /// Notes the calling thread as applying a chunk, of a submitted
    /// recording when `due`.
    fn begin(due: bool) -> Self {
        AHEAD.set(!due);
        if due {
            DUE_APPLYING.fetch_add(1, Ordering::AcqRel);
        }
        Self { due }
    }
}

impl Drop for Applying {
    /// Notes the calling thread as applying nothing.
    fn drop(&mut self) {
        AHEAD.set(false);
        if self.due {
            DUE_APPLYING.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// Whether the calling thread applies calls recorded ahead of any
/// submission of them, whose takes of scratch slots leave the reserve to
/// the work the submission line waits for.
pub fn applying_ahead() -> bool {
    AHEAD.get()
}

/// Whether any thread applies calls of a submitted recording now, which
/// the submission line waits for and which goes on without the threads
/// applying calls recorded ahead.
pub fn due_applying() -> bool {
    DUE_APPLYING.load(Ordering::Acquire) > 0
}

/// The streams of lists made while the switch was on, for a bake's bind to
/// wait on; some are gone.
static STREAMS: Mutex<Vec<Weak<Stream>>> = Mutex::new(Vec::new());

/// Chunks kept for use again.
static SPARE: Mutex<Vec<Chunk>> = Mutex::new(Vec::new());

/// The calls of one kind applied and their nanoseconds.
#[derive(Clone, Copy)]
struct Cost {
    /// The kind, by the name of the closure's type.
    kind: fn() -> &'static str,
    /// Calls applied.
    calls: u64,
    /// Their nanoseconds.
    nanos: u64,
}

/// Since the costs line, `RAVANA_THIN_COSTS`: calls applied and their
/// nanoseconds by kind.
static COSTS: Mutex<Vec<Cost>> = Mutex::new(Vec::new());

/// A pipeline the tests have stand for a bake's, by address.
#[cfg(test)]
pub static TEST_BAKE: AtomicUsize = AtomicUsize::new(0);

/// `mutex` locked, whatever a thread that panicked holding it left.
fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The bake order, 0 to 2.
fn bake_order() -> u8 {
    u8::try_from(BAKE_ORDER.or(BAKE_ORDER_DEFAULT).clamp(0, 2)).unwrap_or(AFTER_EVERY_LIST)
}

/// A call written into a chunk: what applies its closure, what drops it
/// unapplied, the word the closure starts at, and its kind.
#[derive(Clone, Copy)]
struct Entry {
    /// Applies the closure at the given word, moving it out.
    apply: unsafe fn(*mut u64),
    /// Drops the closure at the given word unapplied.
    drop: unsafe fn(*mut u64),
    /// The closure's first word.
    at: usize,
    /// The kind of call, by the name of the type of the closure written
    /// down.
    kind: fn() -> &'static str,
    /// The game's render phase it was written in, `crate::phase::NONE`
    /// for none or while phases are not told apart.
    phase: u16,
}

/// Calls written down together, in order: each call's entry, and the words
/// the closures lie in.
#[derive(Default)]
struct Chunk {
    /// The calls.
    entries: Vec<Entry>,
    /// The closures' words.
    words: Vec<u64>,
}

impl Chunk {
    /// Writes `call`, of `kind`, in behind the calls before it: its closure
    /// moved into whole words, or a box of it when it asks for more than a
    /// word's alignment.
    fn push<F: FnOnce() + Send + 'static>(&mut self, call: F, kind: fn() -> &'static str) {
        if align_of::<F>() > align_of::<u64>() {
            self.place(Box::new(call), kind);
        } else {
            self.place(call, kind);
        }
    }

    /// Writes `call`, of `kind`, whose alignment is at most a word's, into
    /// whole words behind the calls before it.
    fn place<F: FnOnce() + Send + 'static>(&mut self, call: F, kind: fn() -> &'static str) {
        let words = size_of::<F>().div_ceil(size_of::<u64>());
        let at = self.words.len();
        self.words.resize(at + words, 0);
        let place = self.words.as_mut_ptr().wrapping_add(at).cast::<F>();
        unsafe { place.write(call) };
        self.entries.push(Entry {
            apply: apply_at::<F>,
            drop: drop_at::<F>,
            at,
            kind,
            phase: crate::phase::written(),
        });
    }

    /// Whether it holds no call.
    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// An empty chunk with room for a whole chunk of calls.
    fn with_room() -> Self {
        Self {
            entries: Vec::with_capacity(CHUNK_WORDS),
            words: Vec::with_capacity(ROOM_WORDS),
        }
    }

    /// Whether it has room for a whole chunk of calls.
    fn roomy(&self) -> bool {
        self.entries.capacity() >= CHUNK_WORDS && self.words.capacity() >= ROOM_WORDS
    }

    /// Makes room in it for a whole chunk of calls.
    fn make_room(&mut self) {
        self.entries
            .reserve(CHUNK_WORDS.saturating_sub(self.entries.len()));
        self.words
            .reserve(ROOM_WORDS.saturating_sub(self.words.len()));
    }

    /// Whether it is full enough to go to the threads.
    fn full(&self) -> bool {
        self.words.len() >= CHUNK_WORDS || self.entries.len() >= CHUNK_WORDS
    }

    /// Applies its calls in order, emptying it, those after `cut` first
    /// says so dropped unapplied, each applied call's time counted by its
    /// kind into `costs` when given; how many were applied and dropped.
    fn apply(&mut self, cut: impl Fn() -> bool, mut costs: Option<&mut Vec<Cost>>) -> (u64, u64) {
        let base = self.words.as_mut_ptr();
        let (mut applied, mut dropped) = (0, 0);
        let mut cutting = false;
        let phases = crate::phase::on();
        for entry in self.entries.drain(..) {
            cutting = cutting || cut();
            if cutting {
                unsafe { (entry.drop)(base.wrapping_add(entry.at)) };
                dropped += 1;
            } else if let Some(costs) = costs.as_deref_mut() {
                if phases {
                    crate::phase::applying(entry.phase);
                }
                let began = Instant::now();
                unsafe { (entry.apply)(base.wrapping_add(entry.at)) };
                add_cost(costs, entry.kind, began.elapsed());
                applied += 1;
            } else {
                if phases {
                    crate::phase::applying(entry.phase);
                }
                unsafe { (entry.apply)(base.wrapping_add(entry.at)) };
                applied += 1;
            }
        }
        self.words.clear();
        (applied, dropped)
    }

    /// Drops its calls unapplied, emptying it; how many.
    fn discard(&mut self) -> u64 {
        let base = self.words.as_mut_ptr();
        let calls = self.entries.len();
        for entry in self.entries.drain(..) {
            unsafe { (entry.drop)(base.wrapping_add(entry.at)) };
        }
        self.words.clear();
        u64::try_from(calls).unwrap_or(u64::MAX)
    }
}

impl Drop for Chunk {
    /// Drops the calls still in it unapplied.
    fn drop(&mut self) {
        self.discard();
    }
}

/// Applies the closure of type `F` at `at`, moving it out.
///
/// # Safety
///
/// `at` holds a closure of type `F` written by [`Chunk::push`], neither
/// applied nor dropped yet.
unsafe fn apply_at<F: FnOnce()>(at: *mut u64) {
    let call = unsafe { at.cast::<F>().read() };
    call();
}

/// Counts a call of `kind` applied in `took` among `costs`.
fn add_cost(costs: &mut Vec<Cost>, kind: fn() -> &'static str, took: std::time::Duration) {
    let nanos = u64::try_from(took.as_nanos()).unwrap_or(u64::MAX);
    if let Some(cost) = costs
        .iter_mut()
        .find(|cost| std::ptr::fn_addr_eq(cost.kind, kind))
    {
        cost.calls += 1;
        cost.nanos += nanos;
    } else {
        costs.push(Cost {
            kind,
            calls: 1,
            nanos,
        });
    }
}

/// Adds `costs`, a thread's from the stream it applied, to those since the
/// costs line.
fn merge(costs: Vec<Cost>) {
    let mut all = locked(&COSTS);
    for cost in costs {
        if let Some(known) = all
            .iter_mut()
            .find(|known| std::ptr::fn_addr_eq(known.kind, cost.kind))
        {
            known.calls += cost.calls;
            known.nanos += cost.nanos;
        } else {
            all.push(cost);
        }
    }
}

/// `name`, a closure's type name, without the crate's path before it and
/// the closure marks after it.
fn trimmed(name: &'static str) -> &'static str {
    let mut name = name.strip_prefix("ravana_graphics::").unwrap_or(name);
    while let Some(shorter) = name.strip_suffix("::{{closure}}") {
        name = shorter;
    }
    name
}

/// The `told` kinds of `costs` the threads spent longest on, longest
/// first, each by its trimmed name with its calls and nanoseconds, kinds
/// of one name joined.
fn top(costs: &[Cost], told: usize) -> Vec<(&'static str, u64, u64)> {
    let mut joined: Vec<(&'static str, u64, u64)> = Vec::new();
    for cost in costs {
        let name = trimmed((cost.kind)());
        if let Some(entry) = joined.iter_mut().find(|(known, _, _)| *known == name) {
            entry.1 += cost.calls;
            entry.2 += cost.nanos;
        } else {
            joined.push((name, cost.calls, cost.nanos));
        }
    }
    joined.sort_unstable_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(b.0)));
    joined.truncate(told);
    joined
}

/// Drops the closure of type `F` at `at` unapplied.
///
/// # Safety
///
/// As [`apply_at`].
unsafe fn drop_at<F>(at: *mut u64) {
    unsafe { std::ptr::drop_in_place(at.cast::<F>()) };
}

/// A chunk kept for use again, or a new one: with its room made where
/// chunks come with room (`RAVANA_THIN_ROOM`), which those kept have.
fn spare() -> Chunk {
    let kept = locked(&SPARE).pop();
    if !room_on() {
        return kept.unwrap_or_default();
    }
    match kept {
        Some(mut chunk) => {
            if !chunk.roomy() {
                chunk.make_room();
            }
            chunk
        }
        None => Chunk::with_room(),
    }
}

/// Keeps `chunk`, emptied, for use again, while few are kept, 256 at most
/// or 64 with 16 GiB of memory or less, and its room is not out of the
/// ordinary; where chunks come with room, only one that has it, as every
/// chunk a list fills came with it and a list at rest gives back one with
/// none, which nothing would make room in but an allocation.
fn give_spare(chunk: Chunk) {
    if !chunk.is_empty() || chunk.words.capacity() > SPARE_WORDS {
        return;
    }
    if room_on() && !chunk.roomy() {
        return;
    }
    let mut spare = locked(&SPARE);
    if spare.len() < ravana_sys::memory::tiered().thin_spare_chunks {
        spare.push(chunk);
    }
}

/// Gives `front`, a list's chunk of calls not handed over, a chunk with
/// room in its place where it is empty and has none, where chunks come
/// with room: a list's own is left without room between its recordings,
/// as a hand-over or a drop leaves it, so a list at rest holds none.
fn roomed(front: &mut Chunk) {
    if front.is_empty() && !front.roomy() && room_on() {
        *front = spare();
    }
}

/// A list's chunks handed over and not applied yet, in order, how many of
/// the first belong to submitted recordings, whether a thread has them to
/// apply, and the chunks handed over and those applied or dropped so far.
#[derive(Default)]
struct Pending {
    /// The chunks not applied yet.
    chunks: VecDeque<Chunk>,
    /// How many of the first chunks belong to submitted recordings, which
    /// run whatever the list does after.
    submitted: usize,
    /// Whether a thread has them to apply.
    busy: bool,
    /// Chunks handed over so far.
    written: u64,
    /// Chunks applied or dropped so far.
    done: u64,
    /// Threads waiting for the chunks handed over by a moment.
    waiters: u32,
}

/// A list's stream: the calls written at its calls and not handed over
/// yet, the chunks handed over and not applied, the wake of those that
/// wait for them, and whether the list is applied at its calls.
#[derive(Default)]
pub struct Stream {
    /// The calls written down and not handed over yet.
    front: Mutex<Chunk>,
    /// The chunks handed over.
    pending: Mutex<Pending>,
    /// Woken as the stream empties, and as chunks are done while a thread
    /// waits for them.
    applied: Condvar,
    /// Whether the list is applied at its calls, from a bind of a bake's
    /// pipeline.
    at_call: AtomicBool,
    /// How many times calls of no submitted recording were dropped, which
    /// a chunk of such calls being applied stops at.
    cuts: AtomicU64,
    /// How many submissions were handed over, each keeping the chunk
    /// being applied, which comes before it, from a drop made after it.
    /// Counted under the pending lock once the submission's chunk is in
    /// line, where the threads read it with the chunks kept.
    submits: AtomicU64,
    /// Whether chunks of a submitted recording wait in it, as its pending
    /// chunks say, set and cleared under their lock and read without it by
    /// a thread choosing a stream.
    due: AtomicBool,
    /// The chunks waiting in it, as its pending chunks hold them, set under
    /// their lock and read without it by a thread choosing a stream.
    waiting: AtomicUsize,
    /// When it last went in line for a thread, in microseconds since
    /// [`EPOCH`].
    queued: AtomicU64,
}

impl std::fmt::Debug for Stream {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let pending = locked(&self.pending);
        formatter
            .debug_struct("Stream")
            .field("chunks", &pending.chunks.len())
            .field("busy", &pending.busy)
            .field("here", &self.at_call.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl Stream {
    /// A stream for a new list, kept among the live ones while the switch
    /// is on, for a bake's bind to wait on.
    pub fn opened() -> Arc<Self> {
        let stream = Arc::new(Self::default());
        if THIN.on() {
            let mut live = locked(&STREAMS);
            if live.len() >= 256 && live.len().is_power_of_two() {
                live.retain(|known| known.strong_count() > 0);
            }
            live.push(Arc::downgrade(&stream));
        }
        stream
    }

    /// Writes `call` down behind the calls before it, the chunk going to
    /// the threads once full.
    pub fn defer<F: FnOnce() + Send + 'static>(self: &Arc<Self>, call: F) {
        self.defer_as(call, std::any::type_name::<F>);
    }

    /// As [`Stream::defer`], the call counted as of `kind` on the costs
    /// line.
    pub fn defer_as<F: FnOnce() + Send + 'static>(
        self: &Arc<Self>,
        call: F,
        kind: fn() -> &'static str,
    ) {
        let mut front = locked(&self.front);
        roomed(&mut front);
        front.push(call, kind);
        if front.full() {
            self.send_front(&mut front, false);
        }
    }

    /// As [`Stream::defer`], for the last call of a submitted recording,
    /// handed over at once: it and every call before it are applied
    /// whatever the list does after. The submission is counted as its
    /// chunk goes in line, not before: counted first, a thread that took
    /// the list's last chunk in between found it neither kept nor safe
    /// from a drop, and the list's reset or release then dropped the rest
    /// of it, its labels and its close with it, so the list went to the
    /// queue open and the card was removed (combined-14, -22, -23, -24).
    pub fn defer_submitted<F: FnOnce() + Send + 'static>(self: &Arc<Self>, call: F) {
        self.defer_submitted_as(call, std::any::type_name::<F>);
    }

    /// As [`Stream::defer_submitted`], the call counted as of `kind` on the
    /// costs line.
    pub fn defer_submitted_as<F: FnOnce() + Send + 'static>(
        self: &Arc<Self>,
        call: F,
        kind: fn() -> &'static str,
    ) {
        let mut front = locked(&self.front);
        roomed(&mut front);
        front.push(call, kind);
        self.send_front(&mut front, true);
    }

    /// Hands the calls written down to the threads.
    pub fn flush(self: &Arc<Self>) {
        let mut front = locked(&self.front);
        self.send_front(&mut front, false);
    }

    /// Hands the calls of `front` over, the last of a submitted recording
    /// when `submitted`, counted then, and the stream to a thread when
    /// none has it.
    fn send_front(self: &Arc<Self>, front: &mut Chunk, submitted: bool) {
        if front.is_empty() {
            return;
        }
        let left = if room_on() { Chunk::default() } else { spare() };
        let chunk = std::mem::replace(front, left);
        let mut pending = locked(&self.pending);
        pending.chunks.push_back(chunk);
        self.waiting.store(pending.chunks.len(), Ordering::Release);
        pending.written += 1;
        if submitted {
            pending.submitted = pending.chunks.len();
            self.submits.fetch_add(1, Ordering::Release);
            self.due.store(true, Ordering::Release);
        }
        if !pending.busy {
            pending.busy = true;
            drop(pending);
            workers().send(Arc::clone(self));
        }
    }

    /// Waits until every call written down is applied.
    pub fn settle(self: &Arc<Self>) {
        self.flush();
        let mut pending = locked(&self.pending);
        while pending.busy || !pending.chunks.is_empty() {
            pending = self
                .applied
                .wait(pending)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Drops the calls written down for no submitted recording, as they
    /// will not run, a chunk of them being applied stopping at its next
    /// call.
    pub fn drop_unsubmitted(&self) {
        self.cuts.fetch_add(1, Ordering::Release);
        let mut front = std::mem::take(&mut *locked(&self.front));
        let mut dropped: Vec<Chunk> = {
            let mut pending = locked(&self.pending);
            let kept = pending.submitted;
            let dropped: Vec<Chunk> = pending.chunks.drain(kept..).collect();
            self.waiting.store(pending.chunks.len(), Ordering::Release);
            pending.done += u64::try_from(dropped.len()).unwrap_or(u64::MAX);
            if pending.waiters > 0 {
                self.applied.notify_all();
            }
            dropped
        };
        let calls = front.discard() + dropped.iter_mut().map(Chunk::discard).sum::<u64>();
        COUNTS[4].fetch_add(calls, Ordering::Relaxed);
        for chunk in dropped {
            give_spare(chunk);
        }
        give_spare(front);
    }

    /// Drops the calls of no submitted recording and waits until the rest
    /// are applied: those of a list let go of.
    pub fn abandon(self: &Arc<Self>) {
        self.drop_unsubmitted();
        self.settle();
    }

    /// Waits until the chunks handed over by now are applied or dropped,
    /// those handed over after and the calls not handed over not waited
    /// for.
    fn wait_handed(&self) {
        let mut pending = locked(&self.pending);
        let target = pending.written;
        pending.waiters += 1;
        while pending.done < target {
            pending = self
                .applied
                .wait(pending)
                .unwrap_or_else(PoisonError::into_inner);
        }
        pending.waiters -= 1;
    }

    /// Applies the chunks handed over, in order, until none is left,
    /// counted, and with `RAVANA_THIN_COSTS=1` each call's time by its
    /// kind; a chunk of no submitted recording stops at a drop of such
    /// calls made meanwhile, unless a submission written down since keeps
    /// it. With `RAVANA_THIN_YIELD_TO_DUE`, between two chunks the stream
    /// goes back in line, still its thread's to take, when its next chunk
    /// holds calls recorded ahead, nothing waits for its chunks and a
    /// stream holding calls of a submitted recording waits in line.
    fn apply(self: &Arc<Self>) {
        let began = Instant::now();
        let core = core_kind();
        let mut costs = COSTS_ON.on().then(Vec::new);
        let (mut calls, mut dropped, mut chunks) = (0, 0, 0);
        let mut pending = locked(&self.pending);
        let mut yielded = false;
        while let Some(mut chunk) = pending.chunks.pop_front() {
            self.waiting.store(pending.chunks.len(), Ordering::Release);
            let kept = pending.submitted > 0;
            pending.submitted = pending.submitted.saturating_sub(1);
            if pending.submitted == 0 {
                self.due.store(false, Ordering::Release);
            }
            let (cuts, submits) = (
                self.cuts.load(Ordering::Acquire),
                self.submits.load(Ordering::Acquire),
            );
            drop(pending);
            let cut = || {
                !kept
                    && self.cuts.load(Ordering::Acquire) != cuts
                    && self.submits.load(Ordering::Acquire) == submits
            };
            let applying = Applying::begin(kept);
            let (applied, cut) = chunk.apply(cut, costs.as_mut());
            drop(applying);
            calls += applied;
            dropped += cut;
            chunks += 1;
            give_spare(chunk);
            pending = locked(&self.pending);
            pending.done += 1;
            if pending.waiters > 0 {
                self.applied.notify_all();
            }
            if pending.submitted == 0
                && pending.waiters == 0
                && !pending.chunks.is_empty()
                && yield_to_due()
                && workers().due_waiting()
            {
                yielded = true;
                break;
            }
        }
        if yielded {
            drop(pending);
            YIELDED.fetch_add(1, Ordering::Relaxed);
            workers().send(Arc::clone(self));
        } else {
            pending.busy = false;
            self.applied.notify_all();
            drop(pending);
            COUNTS[3].fetch_add(1, Ordering::Relaxed);
        }
        COUNTS[0].fetch_add(calls, Ordering::Relaxed);
        COUNTS[1].fetch_add(micros_since(began), Ordering::Relaxed);
        COUNTS[2].fetch_add(chunks, Ordering::Relaxed);
        COUNTS[4].fetch_add(dropped, Ordering::Relaxed);
        BY_CORE[core].fetch_add(micros_since(began), Ordering::Relaxed);
        BY_CORE[CORE_KINDS + core].fetch_add(1, Ordering::Relaxed);
        crate::output::frame_records::add(
            crate::output::frame_records::Event::Apply,
            began.elapsed(),
        );
        if let Some(costs) = costs {
            merge(costs);
        }
    }
}

/// The streams with chunks to apply, and the threads' wake.
#[derive(Default)]
struct Workers {
    /// The streams waiting for a thread.
    waiting: Mutex<VecDeque<Arc<Stream>>>,
    /// Woken as a stream comes.
    came: Condvar,
    /// The streams in line, set under the line's lock and read without it
    /// by the threads looking at it, on a line of memory of its own, apart
    /// from the line's lock the hand-overs take.
    lined: Apart<AtomicUsize>,
    /// The threads looking at the line between streams
    /// (`RAVANA_THIN_SPIN_US`), counted in before they look and out before
    /// their last look under the line's lock, on a line of memory of its
    /// own.
    looking: Apart<AtomicUsize>,
}

/// A value on lines of memory of its own, so threads reading it often
/// meet no other value's writes there.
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

impl Workers {
    /// Gives `stream` to a thread, noting when it went in line, and wakes
    /// one unless a thread looks at the line, which takes it with no wake.
    fn send(&self, stream: Arc<Stream>) {
        stream.queued.store(micros_now(), Ordering::Relaxed);
        {
            let mut waiting = locked(&self.waiting);
            waiting.push_back(stream);
            self.lined.store(waiting.len(), Ordering::Release);
        }
        if self.looking.load(Ordering::SeqCst) == 0 {
            self.came.notify_one();
        }
    }

    /// The stream a thread takes next from the line `waiting` holds, as
    /// [`take_next`] takes it, the streams left counted.
    fn take(&self, waiting: &mut VecDeque<Arc<Stream>>) -> Option<Arc<Stream>> {
        let stream = take_next(waiting, due_first(), DUE_LARGEST.on())?;
        self.lined.store(waiting.len(), Ordering::Release);
        Some(stream)
    }

    /// Looks at the line for a stream with no lock for up to
    /// `RAVANA_THIN_SPIN_US` microseconds, where fewer than
    /// [`MOST_LOOKING`] threads look: whether one came. The thread is
    /// counted out before it returns, and must look under the line's lock
    /// before it sleeps.
    fn look_awhile(&self) -> bool {
        let us = look_us();
        if us == 0 {
            return false;
        }
        if self.looking.fetch_add(1, Ordering::SeqCst) >= MOST_LOOKING {
            self.looking.fetch_sub(1, Ordering::SeqCst);
            return false;
        }
        let began = Instant::now();
        let came = 'looking: loop {
            for _ in 0..LOOKS_A_TIME {
                if self.lined.load(Ordering::Acquire) > 0 {
                    break 'looking true;
                }
                std::hint::spin_loop();
            }
            if began.elapsed().as_micros() >= u128::from(us) {
                break false;
            }
        };
        self.looking.fetch_sub(1, Ordering::SeqCst);
        LOOKS[usize::from(!came)].fetch_add(1, Ordering::Relaxed);
        LOOKS[2].fetch_add(micros_since(began), Ordering::Relaxed);
        came
    }

    /// Whether a stream holding calls of a submitted recording waits in
    /// line, as a look that never waits for the line's lock finds it.
    fn due_waiting(&self) -> bool {
        self.waiting.try_lock().is_ok_and(|waiting| {
            waiting
                .iter()
                .any(|stream| stream.due.load(Ordering::Acquire))
        })
    }

    /// A thread's life: placed as a thread applying list calls
    /// (`ravana_watch::place_list_thread`), never waiting for
    /// the submission line, then serving for ever; a panic in it ends the
    /// run, as the streams it held would never be applied.
    fn serve(&self) {
        ravana_watch::place_list_thread();
        locked(&IDS).push(ravana_sys::cpu::current_thread_id());
        if let Ok(clock) = ravana_sys::cpu::ThreadClock::current() {
            let spent = clock.spent().unwrap_or(0);
            locked(&CLOCKS).push((clock, spent));
        }
        crate::queue::line::never_drain_here();
        if catch_unwind(AssertUnwindSafe(|| self.serve_for_ever())).is_err() {
            crate::failure::fail("a thread applying list calls panicked");
        }
    }

    /// Applies each stream that comes whole, the oldest first, or with
    /// `RAVANA_THIN_DUE_FIRST` one holding calls of a submitted recording
    /// first, as [`take_next`] takes them. With the line empty a thread
    /// looks at it a while before it sleeps, [`Workers::look_awhile`]; a
    /// thread that took a stream while more wait and none looks wakes
    /// another, as a hand-over a looking thread took woke none.
    fn serve_for_ever(&self) {
        loop {
            let stream = self.next_stream();
            if look_us() > 0
                && self.lined.load(Ordering::Acquire) > 0
                && self.looking.load(Ordering::SeqCst) == 0
            {
                LOOKS[3].fetch_add(1, Ordering::Relaxed);
                self.came.notify_one();
            }
            stream.apply();
        }
    }

    /// The next stream from the line: at once where one waits, else after
    /// a look a while, else after a sleep until one comes, looked for
    /// under the line's lock before each sleep.
    fn next_stream(&self) -> Arc<Stream> {
        let mut waiting = locked(&self.waiting);
        loop {
            if let Some(stream) = self.take(&mut waiting) {
                return stream;
            }
            drop(waiting);
            let came = self.look_awhile();
            waiting = locked(&self.waiting);
            if came {
                continue;
            }
            if let Some(stream) = self.take(&mut waiting) {
                return stream;
            }
            waiting = self
                .came
                .wait(waiting)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// The microseconds a thread applying list calls looks at the empty line
/// before it sleeps, so the game's hand-overs that come meanwhile wake no
/// thread: `RAVANA_THIN_SPIN_US`, [`LOOK_US`] unless set, 0 sleeping at
/// once, at most [`MOST_LOOK_US`].
static SPIN_US: Number = Number::new("RAVANA_THIN_SPIN_US");

/// The microseconds a thread looks unless `RAVANA_THIN_SPIN_US` says.
const LOOK_US: i64 = 30;

/// The most microseconds a thread looks.
const MOST_LOOK_US: i64 = 500;

/// The most threads looking at the line at once.
const MOST_LOOKING: usize = 2;

/// The looks at the line between two readings of the clock.
const LOOKS_A_TIME: u32 = 64;

/// A test's word on the looks: `u64::MAX` as `RAVANA_THIN_SPIN_US` says,
/// else the microseconds.
#[cfg(test)]
static LOOK_FORCED: AtomicU64 = AtomicU64::new(u64::MAX);

/// Has the threads look for `us` microseconds whatever
/// `RAVANA_THIN_SPIN_US` says; none goes back to it.
#[cfg(test)]
pub(crate) fn force_look(us: Option<u64>) {
    LOOK_FORCED.store(us.unwrap_or(u64::MAX), Ordering::SeqCst);
}

/// The microseconds a thread looks at the empty line,
/// `RAVANA_THIN_SPIN_US`, a test's word first.
fn look_us() -> u64 {
    #[cfg(test)]
    {
        let forced = LOOK_FORCED.load(Ordering::SeqCst);
        if forced != u64::MAX {
            return forced;
        }
    }
    u64::try_from(SPIN_US.or(LOOK_US).clamp(0, MOST_LOOK_US)).unwrap_or(0)
}

/// Since the streams' last line: the looks at the line that found a
/// stream and those that found none, the microseconds looking, and the
/// wakes threads made for the streams left in line.
static LOOKS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The stream a thread takes next from `waiting`, the streams in line in
/// the order they came: with `due_first` the first holding calls of a
/// submitted recording, which the submission line waits for, with
/// `largest` the one of those with the most chunks waiting, the first of
/// them, else the first; one holding such calls counted with its time in
/// line and the streams in line ahead of it.
fn take_next(
    waiting: &mut VecDeque<Arc<Stream>>,
    due_first: bool,
    largest: bool,
) -> Option<Arc<Stream>> {
    let mut due = waiting
        .iter()
        .enumerate()
        .filter(|(_, stream)| stream.due.load(Ordering::Acquire));
    let chosen = if largest {
        due.max_by_key(|&(at, stream)| {
            (
                stream.waiting.load(Ordering::Acquire),
                std::cmp::Reverse(at),
            )
        })
    } else {
        due.next()
    };
    let at = chosen.filter(|_| due_first).map_or(0, |(at, _)| at);
    let stream = waiting.remove(at)?;
    if stream.due.load(Ordering::Acquire) {
        let stood = micros_now().saturating_sub(stream.queued.load(Ordering::Relaxed));
        DUE_TAKEN[0].fetch_add(1, Ordering::Relaxed);
        DUE_TAKEN[1].fetch_add(stood, Ordering::Relaxed);
        DUE_TAKEN[2].fetch_max(stood, Ordering::Relaxed);
        DUE_TAKEN[3].fetch_add(u64::try_from(at).unwrap_or(u64::MAX), Ordering::Relaxed);
    }
    Some(stream)
}

/// The kind of core the calling thread runs on now, as [`BY_CORE`] counts
/// it: 0 a performance core, every core of a processor of one kind among
/// them, 1 an efficiency core, 2 one Windows did not tell.
fn core_kind() -> usize {
    static FAST: OnceLock<Vec<((u16, u8), bool)>> = OnceLock::new();
    let fast = FAST.get_or_init(|| ravana_sys::cpu::fast_processors().unwrap_or_default());
    let here = ravana_sys::cpu::current_processor();
    fast.iter()
        .find(|(processor, _)| *processor == here)
        .map_or(2, |&(_, fast)| usize::from(!fast))
}

/// The processor time the threads had since the last line, each, in
/// milliseconds a frame of `frames`, in the order they started.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's processor time in units of 100 nanoseconds is far below 2^52"
)]
fn processor_ms(frames: u64) -> Vec<f64> {
    locked(&CLOCKS)
        .iter_mut()
        .map(|(clock, last)| {
            let spent = clock.spent().unwrap_or(*last);
            let since = spent.saturating_sub(*last);
            *last = spent;
            since as f64 / 1e4 / frames.max(1) as f64
        })
        .collect()
}

/// The nanoseconds since `began`.
fn nanos_since(began: Instant) -> u64 {
    u64::try_from(began.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

/// Holds `nanos` more of this thread's time inside list calls, of `calls`
/// timed calls, adding what it holds to the calls' totals and, in whole
/// microseconds, to what can hold a frame at every [`INSIDE_BATCH`]th
/// stretch.
fn hold_inside(nanos: u64, calls: u64) {
    INSIDE.with(|inside| {
        let (held, timed, stretches, under) = inside.get();
        let (held, timed, stretches) = (held + nanos, timed + calls, stretches + 1);
        if stretches < INSIDE_BATCH {
            inside.set((held, timed, stretches, under));
            return;
        }
        CALLS[0].fetch_add(timed, Ordering::Relaxed);
        CALLS[1].fetch_add(held, Ordering::Relaxed);
        let all = held + under;
        ravana_core::held::add(ravana_core::held::Held::ListCalls, all / 1000);
        inside.set((0, 0, 0, all % 1000));
    });
}

/// The microseconds since `began`.
fn micros_since(began: Instant) -> u64 {
    u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// The streams' line each meter second, per frame: calls applied by the
/// threads and their milliseconds on all of them, chunks applied, streams
/// emptied, calls dropped unapplied, binds of a bake's pipeline from which
/// a list was applied at its calls, and the milliseconds the title waited
/// before them; then the processor time the threads had, all of them and
/// each, and the milliseconds of applying by the kind of core a stream's
/// thread was on as it began, performance, efficiency or untold, with the
/// share of the streams applied on efficiency cores; and the streams
/// holding calls of a submitted recording taken from the line, their
/// milliseconds in line on average and at the longest, and the streams in
/// line ahead of them they were taken before, `RAVANA_THIN_DUE_FIRST`,
/// with the streams put back in line for them, `RAVANA_THIN_YIELD_TO_DUE`.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let [calls, micros, chunks, emptied, dropped, binds, waited] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let [due, due_micros, due_longest, due_passed] = DUE_TAKEN
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let by_core = BY_CORE
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let yielded = YIELDED.swap(0, Ordering::Relaxed);
    let [found, idle, looked, chained] = LOOKS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let each = processor_ms(frames);
    if calls + dropped + binds == 0 {
        return;
    }
    let on_processor: f64 = each.iter().sum();
    let threads: Vec<String> = each.iter().map(|ms| format!("{ms:.1}")).collect();
    let streams: u64 = by_core[CORE_KINDS..].iter().sum();
    let efficient_share = by_core[CORE_KINDS + 1] as f64 / streams.max(1) as f64;
    crate::output::overlay::lists_second(
        per_frame(calls, frames),
        per_frame(micros, frames) / 1000.0,
        thread_count(),
    );
    let per = |count: u64| format!("{:.1}", per_frame(count, frames));
    let millis = |micros: u64| format!("{:.2}", per_frame(micros, frames) / 1000.0);
    tracing::info!(target: "host", applied = per(calls), applying_ms = millis(micros), chunks = per(chunks), emptied = per(emptied), dropped = per(dropped), bake_binds = per(binds), bake_waited_ms = millis(waited), bake_order = bake_order(), on_processor_ms = format_args!("{on_processor:.1}"), threads_ms = %threads.join(" "), performance_ms = millis(by_core[0]), efficiency_ms = millis(by_core[1]), untold_ms = millis(by_core[2]), efficiency_streams = format_args!("{efficient_share:.2}"), due_streams = per(due), due_in_line_ms = format_args!("{:.2}", due_micros as f64 / 1000.0 / due.max(1) as f64), due_in_line_longest_ms = format_args!("{:.2}", due_longest as f64 / 1000.0), due_passed = per(due_passed), due_first = due_first(), yielded = per(yielded), looks_found = per(found), looks_idle = per(idle), looking_ms = millis(looked), chained = per(chained), spin_us = look_us(), "the game's list calls applied on Ravana's threads, a frame (RAVANA_THIN), with the threads' processor time, all and each, and the time applying by the kind of core a stream's thread began on; the streams holding calls of a submitted recording taken from the line, their milliseconds in line on average and at the longest, and the streams in line ahead of them they were taken before (RAVANA_THIN_DUE_FIRST), and the streams of calls recorded ahead put back in line for them (RAVANA_THIN_YIELD_TO_DUE); the threads' looks at the empty line before they sleep that found a stream, handed over with no wake, and that found none, their milliseconds, and the wakes threads made for the streams left in line (RAVANA_THIN_SPIN_US)");
}

/// The costs line each meter second, with `RAVANA_THIN_COSTS=1`: the
/// kinds of calls the threads spent longest on, each with its
/// milliseconds and calls a frame and its microseconds a call.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts and nanoseconds are far below 2^52"
)]
fn speak_costs(frames: u64, _long: bool) {
    let costs = std::mem::take(&mut *locked(&COSTS));
    if costs.is_empty() {
        return;
    }
    let rows: Vec<String> = top(&costs, COSTS_TOLD)
        .into_iter()
        .map(|(name, calls, nanos)| {
            format!(
                "{name}: {:.2} ms {:.0} calls {:.1} us",
                per_frame(nanos, frames) / 1_000_000.0,
                per_frame(calls, frames),
                nanos as f64 / 1_000.0 / calls.max(1) as f64
            )
        })
        .collect();
    tracing::info!(target: "host", kinds = costs.len(), top = %rows.join("; "), "the kinds of list calls the threads spent longest on, a frame (RAVANA_THIN_COSTS)");
}

/// The calls' line each meter second, per frame: the game's list calls and
/// the milliseconds its threads spent inside them, from the calls timed,
/// one in sixteen, with the switch or without, and every close's hand-over
/// of its calls; then the calls its threads applied at the call, from a
/// bind of a bake's pipeline on, and their milliseconds, a part of the
/// time inside.
fn speak_calls(frames: u64, _long: bool) {
    let [calls, nanos, at_call, at_call_nanos] = CALLS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if calls == 0 {
        return;
    }
    let per = |count: u64| format!("{:.0}", per_frame(count, frames));
    let millis = |nanos: u64| format!("{:.2}", per_frame(nanos, frames) / 1e6);
    tracing::info!(target: "host", calls = per(calls), inside_ms = millis(nanos), at_call = per(at_call), at_call_ms = millis(at_call_nanos), written_down = THIN.on(), "the game's list calls a frame and its threads' time inside them, one in 16 timed and every close's hand-over of its calls, and of them the calls applied at the call, from a bind of a bake's pipeline on, every one timed");
}

/// `count` a frame of `frames` frames.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn per_frame(count: u64, frames: u64) -> f64 {
    count as f64 / frames.max(1) as f64
}

/// How many threads apply the streams, as [`count_of`] counts them from
/// `RAVANA_THIN_THREADS`, the room the run's placement leaves them and,
/// with `RAVANA_THIN_SMALL_CPU`, the PC's logical processors, fixed at the
/// first ask so every ask after agrees with the threads started.
fn thread_count() -> usize {
    static COUNT: OnceLock<usize> = OnceLock::new();
    *COUNT.get_or_init(|| {
        let logical = SMALL_CPU_ON
            .on()
            .then(|| std::thread::available_parallelism().ok().map(usize::from))
            .flatten();
        count_of(THREADS.get(), ravana_watch::list_room(), logical)
    })
}

/// The threads for `set`, `RAVANA_THIN_THREADS` as set, `room`, the
/// logical processors the run's placement leaves beside the game's fast
/// cores and the line's core, and `logical`, the PC's logical processors
/// where they count: `set` from 1 to 32 where it is a count; else half of
/// `logical`, [`SMALL_CPU_LEAST`] at the least, where it is [`SMALL_CPU`]
/// or fewer, as more threads than cores take the game's threads' cores
/// from them; else `room` from [`THREADS_DEFAULT`] to 32, else
/// [`THREADS_DEFAULT`].
fn count_of(set: Option<i64>, room: Option<usize>, logical: Option<usize>) -> usize {
    match set.and_then(|set| usize::try_from(set).ok()) {
        Some(set) => set.clamp(1, MOST_THREADS),
        None => match logical.filter(|&logical| logical <= SMALL_CPU) {
            Some(logical) => (logical / 2).max(SMALL_CPU_LEAST),
            None => room.map_or(THREADS_DEFAULT, |room| {
                room.clamp(THREADS_DEFAULT, MOST_THREADS)
            }),
        },
    }
}

/// The threads, started the first time a stream needs them, said with
/// what counted them, and the streams' line.
fn workers() -> &'static Workers {
    static WORKERS: OnceLock<&'static Workers> = OnceLock::new();
    WORKERS.get_or_init(|| {
        crate::output::meter::add_speaker(speak);
        if COSTS_ON.on() {
            crate::output::meter::add_speaker(speak_costs);
        }
        let threads = thread_count();
        tracing::info!(target: "host", threads, set = ?THREADS.get(), room = ?ravana_watch::list_room(), small_cpu = SMALL_CPU_ON.on(), "threads applying the game's list calls: RAVANA_THIN_THREADS where set, else half the logical processors of a PC of 12 or fewer (RAVANA_THIN_SMALL_CPU), else the logical processors the placement leaves beside the game's fast cores and the line's core, 8 at least, or 8 where it leaves none");
        let workers: &'static Workers = Box::leak(Box::default());
        for index in 0..threads {
            let started = std::thread::Builder::new()
                .name(format!("ravana-list-{index}"))
                .spawn(move || workers.serve());
            if let Err(error) = started {
                tracing::warn!(target: "d3d12", %error, "a thread applying list calls could not start");
            }
        }
        workers
    })
}

/// Applies `call`, a call of the list at `this` with what it read at the
/// call, given the list again: at once without the switch or while the
/// list is applied at its calls; with it, written down in the list's
/// stream for a thread to apply after the calls before it, the call
/// returning at once.
///
/// # Safety
///
/// `this` is a live list, alive until its stream is applied, as its
/// release waits for that.
pub unsafe fn write(this: *mut c_void, call: impl FnOnce(*mut c_void) + Send + 'static) {
    unsafe { written(this, call, false) };
}

/// As [`write()`], for the last call of a submitted recording of the list
/// at `this`: it and every call before it are applied whatever the list
/// does after.
///
/// # Safety
///
/// As [`write()`].
pub unsafe fn write_submitted(this: *mut c_void, call: impl FnOnce(*mut c_void) + Send + 'static) {
    unsafe { written(this, call, true) };
}

/// Whether this thread times the list call it makes now: one in sixteen.
fn timed_now() -> bool {
    MADE.with(|made| {
        let count = made.get().wrapping_add(1);
        made.set(count);
        count % TIMED_ONE_IN == 0
    })
}

/// [`write()`], the call the last of a submitted recording when
/// `submitted`; one call in sixteen on each thread timed, for the calls'
/// line.
///
/// # Safety
///
/// As [`write()`].
unsafe fn written(
    this: *mut c_void,
    call: impl FnOnce(*mut c_void) + Send + 'static,
    submitted: bool,
) {
    static SPEAKING: Once = Once::new();
    if !timed_now() {
        unsafe { written_now(this, call, submitted) };
        return;
    }
    SPEAKING.call_once(|| crate::output::meter::add_speaker(speak_calls));
    let began = Instant::now();
    unsafe { written_now(this, call, submitted) };
    hold_inside(nanos_since(began) * TIMED_ONE_IN, TIMED_ONE_IN);
}

/// [`written`] itself: at once without the switch or while the list is
/// applied at its calls, else written down.
///
/// # Safety
///
/// As [`write()`].
unsafe fn written_now<C: FnOnce(*mut c_void) + Send + 'static>(
    this: *mut c_void,
    call: C,
    submitted: bool,
) {
    if !THIN.on() {
        call(this);
        return;
    }
    let stream = unsafe { Object::<List>::state(this) }.stream();
    if stream.at_call.load(Ordering::Relaxed) {
        let began = Instant::now();
        call(this);
        applied_at_call(began);
        return;
    }
    let at = this.expose_provenance();
    let call = move || call(std::ptr::with_exposed_provenance_mut::<c_void>(at));
    if submitted {
        stream.defer_submitted_as(call, std::any::type_name::<C>);
    } else {
        stream.defer_as(call, std::any::type_name::<C>);
    }
}

/// Counts a call applied at the call, begun at `began`, for the calls'
/// line and as what can hold a frame.
fn applied_at_call(began: Instant) {
    hold_at_call(nanos_since(began));
}

/// Counts a call applied at the call that took `nanos`: for the calls'
/// line, and as what can hold a frame in whole microseconds, the rest
/// kept for this thread's next, so calls under a microsecond each still
/// add up.
fn hold_at_call(nanos: u64) {
    CALLS[2].fetch_add(1, Ordering::Relaxed);
    CALLS[3].fetch_add(nanos, Ordering::Relaxed);
    let all = AT_CALL_UNDER.with(|under| {
        let all = under.get() + nanos;
        under.set(all % 1000);
        all
    });
    ravana_core::held::add(ravana_core::held::Held::AtCall, all / 1000);
}

/// Hands the calls the list at `this` wrote down to the threads, as its
/// close does, the time counted as the game's inside its list calls, as a
/// close's hand-over may wake a thread.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe fn send_written(this: *mut c_void) {
    if THIN.on() {
        let began = Instant::now();
        unsafe { Object::<List>::state(this) }.stream().flush();
        hold_inside(nanos_since(began), 0);
    }
}

/// Whether draws with the pipeline at `pipeline` bake, judged at its bind.
///
/// # Safety
///
/// `pipeline` is null or a live pipeline.
unsafe fn draws_bake(pipeline: *mut c_void) -> bool {
    #[cfg(test)]
    if pipeline.addr() != 0 && pipeline.addr() == TEST_BAKE.load(Ordering::Relaxed) {
        return true;
    }
    !pipeline.is_null()
        && crate::draw::bake::bakes_with(unsafe { Object::<Pipeline>::state(pipeline) })
}

/// Notes that the list at `this` binds the pipeline at `pipeline`, before
/// the bind is written down: from a bind of a bake's, with a bake order
/// of 1 or more, the list is applied at its calls once its own calls
/// written down are applied and, with 2, once every list's calls handed
/// over before are too, the wait counted; from a bind of another, its
/// calls are written down again.
///
/// # Safety
///
/// `this` is a live list; `pipeline` is null or a live pipeline.
pub unsafe fn pipeline_set(this: *mut c_void, pipeline: *mut c_void) {
    if !THIN.on() {
        return;
    }
    let order = bake_order();
    let baking = order > 0 && unsafe { draws_bake(pipeline) };
    let stream = unsafe { Object::<List>::state(this) }.stream();
    if baking == stream.at_call.load(Ordering::Relaxed) {
        return;
    }
    if !baking {
        stream.at_call.store(false, Ordering::Relaxed);
        return;
    }
    let began = Instant::now();
    stream.flush();
    if order >= AFTER_EVERY_LIST {
        let live: Vec<Arc<Stream>> = locked(&STREAMS).iter().filter_map(Weak::upgrade).collect();
        for other in live.iter().filter(|other| !Arc::ptr_eq(other, stream)) {
            other.wait_handed();
        }
    }
    stream.settle();
    stream.at_call.store(true, Ordering::Relaxed);
    let waited = micros_since(began);
    COUNTS[5].fetch_add(1, Ordering::Relaxed);
    COUNTS[6].fetch_add(waited, Ordering::Relaxed);
    ravana_core::held::add(ravana_core::held::Held::BakeWaits, waited);
}

/// Drops the calls of the list at `this` written down for no submitted
/// recording, as they will not run: what a reset leaves behind.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe fn drop_unsubmitted(this: *mut c_void) {
    if THIN.on() {
        unsafe { Object::<List>::state(this) }
            .stream()
            .drop_unsubmitted();
    }
}

/// As [`write()`], for a call that reads `given` too, a run of the title's:
/// handed over in place without the switch; with it, copied at the call.
///
/// # Safety
///
/// As [`write()`].
pub unsafe fn write_copied<T: Clone + Send + 'static>(
    this: *mut c_void,
    given: &[T],
    call: impl FnOnce(*mut c_void, &[T]) + Send + 'static,
) {
    if !THIN.on() {
        call(this, given);
        return;
    }
    let given = given.to_vec();
    unsafe { write(this, move |this| call(this, &given)) };
}

/// Whether a call reading a few of the title's words keeps them in its
/// own words written down, where it copied them into a vector of their
/// own: `RAVANA_THIN_WORDS_IN_PLACE`, on unless 0.
static WORDS_IN_PLACE: Flag = Flag::new("RAVANA_THIN_WORDS_IN_PLACE", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What [`words_in_place`] says on this test thread; as the switch
    /// says where none.
    pub(crate) static WORDS_TESTED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Whether calls keep a few words in place, `RAVANA_THIN_WORDS_IN_PLACE`;
/// in tests the test thread's word first.
fn words_in_place() -> bool {
    #[cfg(test)]
    if let Some(tested) = WORDS_TESTED.get() {
        return tested;
    }
    WORDS_IN_PLACE.on()
}

/// Up to `N` of the title's words kept in a call's own words.
#[derive(Debug, Clone, Copy)]
struct Words<const N: usize> {
    /// The words, the first `count` of them held.
    words: [u32; N],
    /// How many are held.
    count: usize,
}

impl<const N: usize> Words<N> {
    /// `given`, which is at most `N` words, kept.
    fn of(given: &[u32]) -> Self {
        let mut words = [0; N];
        let count = given.len().min(N);
        words[..count].copy_from_slice(&given[..count]);
        Self { words, count }
    }

    /// The words held.
    fn as_slice(&self) -> &[u32] {
        &self.words[..self.count]
    }
}

/// The most words a call keeps in its own words in the smaller of the two
/// sizes it keeps them in.
const FEW_WORDS: usize = 4;

/// The most words a call keeps in its own words.
const MOST_WORDS: usize = 16;

/// As [`write_copied`], for a call that reads `given`, a run of the title's
/// words: where they are 16 or fewer and calls keep words in place
/// (`RAVANA_THIN_WORDS_IN_PLACE`), kept in the call's own words written
/// down, in one of two sizes, with no allocation; else copied into a
/// vector of their own.
///
/// # Safety
///
/// As [`write()`].
pub unsafe fn write_words(
    this: *mut c_void,
    given: &[u32],
    call: impl FnOnce(*mut c_void, &[u32]) + Send + 'static,
) {
    if !THIN.on() || !words_in_place() || given.len() > MOST_WORDS {
        unsafe { write_copied(this, given, call) };
        return;
    }
    if given.len() <= FEW_WORDS {
        let kept = Words::<FEW_WORDS>::of(given);
        unsafe { write(this, move |this| call(this, kept.as_slice())) };
    } else {
        let kept = Words::<MOST_WORDS>::of(given);
        unsafe { write(this, move |this| call(this, kept.as_slice())) };
    }
}

/// Waits until the list at `this` has applied its calls written down, for
/// a call that is not written down, which meets the list after them.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe fn settle(this: *mut c_void) {
    if THIN.on() {
        unsafe { Object::<List>::state(this) }.stream().settle();
    }
}

/// Runs `job` once on every thread applying list calls, for benches that
/// give those threads what the test switches say on the bench's own: each
/// thread takes a stream whose call runs `job` and waits until every
/// thread has taken one. Returns once all have run it.
#[cfg(test)]
pub(crate) fn on_every_thread(job: impl Fn() + Send + Sync + 'static) {
    let threads = thread_count();
    let met = Arc::new(std::sync::Barrier::new(threads));
    let job = Arc::new(job);
    let streams: Vec<Arc<Stream>> = (0..threads).map(|_| Arc::new(Stream::default())).collect();
    for stream in &streams {
        let (met, job) = (Arc::clone(&met), Arc::clone(&job));
        stream.defer(move || {
            job();
            met.wait();
        });
        stream.flush();
    }
    for stream in &streams {
        stream.settle();
    }
}

/// The turn of holding every thread applying list calls: two holds at once
/// would each wait for threads the other holds.
#[cfg(test)]
static HOLDING: Mutex<()> = Mutex::new(());

/// Every thread applying list calls held in a call of a stream of its own
/// until let go, for benches that hand the threads whole frames of lists
/// before any is applied, and tests of the order the threads take streams
/// in; one hold at a time.
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct Hold {
    /// The turn of holding, kept while this lives.
    _turn: MutexGuard<'static, ()>,
    /// Whether the threads may go on, and their wake.
    gate: Arc<(Mutex<bool>, Condvar)>,
    /// The streams the threads are held in.
    streams: Vec<Arc<Stream>>,
    /// The microseconds the holds' calls took, by the kind of core each
    /// began on, as [`BY_CORE`] tells them.
    held: Arc<[AtomicU64; CORE_KINDS]>,
}

#[cfg(test)]
impl Hold {
    /// Lets the threads go on and waits until each has left its hold.
    pub(crate) fn release(&self) {
        let (open, wake) = &*self.gate;
        *locked(open) = true;
        wake.notify_all();
        for stream in &self.streams {
            stream.settle();
        }
    }

    /// The microseconds the holds' calls took once let go, by the kind of
    /// core each began on, which the streams' counts hold among the time
    /// applying, for benches to take out.
    pub(crate) fn spent(&self) -> [u64; CORE_KINDS] {
        self.held
            .each_ref()
            .map(|micros| micros.load(Ordering::Relaxed))
    }
}

/// Holds every thread applying list calls, each in a call of a stream of
/// its own, until [`Hold::release`], once no other hold lives. Returns once
/// every thread is held, so the streams handed over meanwhile wait in
/// line, none applied.
#[cfg(test)]
pub(crate) fn hold_every_thread() -> Hold {
    let turn = locked(&HOLDING);
    let threads = thread_count();
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let met = Arc::new(std::sync::Barrier::new(threads + 1));
    let held: Arc<[AtomicU64; CORE_KINDS]> = Arc::new([const { AtomicU64::new(0) }; CORE_KINDS]);
    let streams = (0..threads)
        .map(|_| {
            let stream = Arc::new(Stream::default());
            let (gate, met, held) = (Arc::clone(&gate), Arc::clone(&met), Arc::clone(&held));
            stream.defer(move || {
                let (core, began) = (core_kind(), Instant::now());
                met.wait();
                let (open, wake) = &*gate;
                let mut open = locked(open);
                while !*open {
                    open = wake.wait(open).unwrap_or_else(PoisonError::into_inner);
                }
                held[core].fetch_add(micros_since(began), Ordering::Relaxed);
            });
            stream.flush();
            stream
        })
        .collect();
    met.wait();
    Hold {
        _turn: turn,
        gate,
        streams,
        held,
    }
}

/// How many threads apply the streams, for benches.
#[cfg(test)]
pub(crate) fn threads() -> usize {
    thread_count()
}

/// The processor time the threads had since the last ask, in
/// milliseconds, all of them together, for benches.
#[cfg(test)]
pub(crate) fn take_processor_ms() -> f64 {
    processor_ms(1).iter().sum()
}

/// The microseconds of the streams applied since the last ask on a thread
/// that began on a performance core, an efficiency core and one untold,
/// each counted from zero again, for benches.
#[cfg(test)]
pub(crate) fn take_by_core() -> [u64; CORE_KINDS] {
    let taken = BY_CORE
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    [taken[0], taken[1], taken[2]]
}

/// The calls the threads applied since the last ask and the microseconds
/// they spent applying them, each counted from zero again, for benches.
#[cfg(test)]
pub(crate) fn take_applied() -> (u64, u64) {
    (
        COUNTS[0].swap(0, Ordering::Relaxed),
        COUNTS[1].swap(0, Ordering::Relaxed),
    )
}

#[cfg(test)]
mod tests;
