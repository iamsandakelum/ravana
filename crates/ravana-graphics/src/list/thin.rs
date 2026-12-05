//! List calls written down and applied by threads of Ravana's beside the
//! title's, `RAVANA_THIN=1`. The title makes tens of thousands of list
//! calls a frame, and working each out inside the call keeps its recording
//! threads busy while the card waits; on the console such a call only
//! writes a few words that the card reads when the list runs. A call given
//! to [`write()`] keeps what it reads at the call, joins its list's [`Stream`]
//! behind the calls before it, and a thread applies the stream in order,
//! several lists at once, the call returning at once. A submission writes
//! its own last call into each list's stream, which takes the list's PC
//! side out once the calls before it are applied, and the submission waits
//! in the line until every one has; on a queue off the line it waits for
//! the streams at once. A reset or a release drops the calls written down
//! for no submission, as they will not run. A list that binds a bake's
//! pipeline is applied at its calls from then on, once the calls written
//! down before are, `RAVANA_THIN_BAKE`: the pass ahead of a bake draw
//! uploads every texture slot due at that moment, which holds only when
//! the lists recorded before it are applied before it. Off by default
//! until a run has measured it.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, Weak};
use std::time::Instant;

use ravana_core::switches::{Flag, Number, Rule};

use super::object::List;
use crate::object::Object;
use crate::pipeline::Pipeline;

/// Whether list calls are written down and applied by threads of Ravana's:
/// `RAVANA_THIN=1`.
pub static THIN: Flag = Flag::new("RAVANA_THIN", Rule::OnlyIfOne);

/// How many threads apply the streams: `RAVANA_THIN_THREADS`, 8 unless set,
/// from 1 to 32.
static THREADS: Number = Number::new("RAVANA_THIN_THREADS");

/// The threads by default.
const THREADS_DEFAULT: usize = 8;

/// The most threads.
const MOST_THREADS: usize = 32;

/// How a list that binds a bake's pipeline is applied: `RAVANA_THIN_BAKE`,
/// 2 unless set; 0 by the threads like any other, 1 at its calls from that
/// bind until it binds another pipeline, once its own calls written down
/// are applied, 2 as 1 and once every list's calls written down before are
/// applied too.
static BAKE_ORDER: Number = Number::new("RAVANA_THIN_BAKE");

/// The bake order by default.
const BAKE_ORDER_DEFAULT: i64 = 2;

/// Since the streams' last line: calls applied by the threads and their
/// microseconds, streams emptied, binds of a bake's pipeline from which a
/// list was applied at its calls, and the microseconds the title waited
/// before them.
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// The streams of lists made while the switch was on, for a bake's bind to
/// wait on; some are gone.
static STREAMS: Mutex<Vec<Weak<Stream>>> = Mutex::new(Vec::new());

/// A bake order of 2 or more.
const AFTER_EVERY_LIST: u8 = 2;

/// The bake order, 0 to 2.
fn bake_order() -> u8 {
    u8::try_from(BAKE_ORDER.or(BAKE_ORDER_DEFAULT).clamp(0, 2)).unwrap_or(2)
}

/// A pipeline the tests have stand for a bake's, by address.
#[cfg(test)]
pub static TEST_BAKE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// One call written down: what it does to its list, applied later.
pub type Call = Box<dyn FnOnce() + Send>;

/// A list's calls not applied yet, in order, how many of the first belong
/// to submitted recordings, whether a thread has them to apply, and the
/// calls written down and those applied or dropped so far.
#[derive(Default)]
struct Pending {
    /// The calls not applied yet.
    calls: VecDeque<Call>,
    /// How many of the first calls belong to submitted recordings, which
    /// run whatever the list does after.
    submitted: usize,
    /// Whether a thread has them to apply.
    busy: bool,
    /// Calls written down so far.
    written: u64,
    /// Calls applied or dropped so far.
    done: u64,
    /// Threads waiting for calls written down by a moment.
    waiters: u32,
}

/// A list's stream: its calls not applied yet, and the wake of those that
/// wait for them to be applied.
#[derive(Default)]
pub struct Stream {
    /// The calls and whether they are being applied.
    pending: Mutex<Pending>,
    /// Woken as the stream empties, and as calls are done while a thread
    /// waits for them.
    applied: Condvar,
    /// Whether the list is applied at its calls, from a bind of a bake's
    /// pipeline.
    at_call: AtomicBool,
}

impl std::fmt::Debug for Stream {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        formatter
            .debug_struct("Stream")
            .field("calls", &pending.calls.len())
            .field("busy", &pending.busy)
            .finish_non_exhaustive()
    }
}

impl Stream {
    /// A stream for a new list, kept among the live ones while the switch
    /// is on, for a bake's bind to wait on.
    pub fn opened() -> Arc<Self> {
        let stream = Arc::new(Self::default());
        if THIN.on() {
            let mut live = STREAMS.lock().unwrap_or_else(PoisonError::into_inner);
            if live.len() >= 256 && live.len().is_power_of_two() {
                live.retain(|known| known.strong_count() > 0);
            }
            live.push(Arc::downgrade(&stream));
        }
        stream
    }

    /// Writes `call` down behind the calls before it, for a thread to apply.
    pub fn defer(self: &Arc<Self>, call: Call) {
        self.put(call, false);
    }

    /// As [`Stream::defer`], for the last call of a submitted recording: it
    /// and every call before it are applied whatever the list does after.
    pub fn defer_submitted(self: &Arc<Self>, call: Call) {
        self.put(call, true);
    }

    /// Writes `call` down, the last call of a submitted recording when
    /// `submitted`, and hands the stream to a thread when none has it.
    fn put(self: &Arc<Self>, call: Call, submitted: bool) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.calls.push_back(call);
        pending.written += 1;
        if submitted {
            pending.submitted = pending.calls.len();
        }
        if !pending.busy {
            pending.busy = true;
            drop(pending);
            workers().send(Arc::clone(self));
        }
    }

    /// Waits until every call written down is applied.
    pub fn settle(&self) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        while pending.busy || !pending.calls.is_empty() {
            pending = self
                .applied
                .wait(pending)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Drops the calls not applied yet that belong to no submitted
    /// recording, as they will not run.
    pub fn drop_unsubmitted(&self) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        let kept = pending.submitted;
        let dropped: Vec<Call> = pending.calls.drain(kept..).collect();
        pending.done += u64::try_from(dropped.len()).unwrap_or(u64::MAX);
        if pending.waiters > 0 {
            self.applied.notify_all();
        }
        drop(pending);
        drop(dropped);
    }

    /// Waits until the calls written down by now are applied or dropped,
    /// those written down after not waited for.
    fn wait_handed(&self) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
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

    /// Drops the calls of no submitted recording and waits until the rest
    /// are applied: those of a list let go of.
    pub fn abandon(&self) {
        self.drop_unsubmitted();
        self.settle();
    }

    /// Applies the calls written down, in order, until none is left,
    /// counted.
    fn apply(&self) {
        let began = Instant::now();
        let mut applied = 0;
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        while let Some(call) = pending.calls.pop_front() {
            pending.submitted = pending.submitted.saturating_sub(1);
            drop(pending);
            call();
            applied += 1;
            pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            pending.done += 1;
            if pending.waiters > 0 {
                self.applied.notify_all();
            }
        }
        pending.busy = false;
        self.applied.notify_all();
        drop(pending);
        COUNTS[0].fetch_add(applied, Ordering::Relaxed);
        COUNTS[1].fetch_add(micros_since(began), Ordering::Relaxed);
        COUNTS[2].fetch_add(1, Ordering::Relaxed);
    }
}

/// The streams with calls to apply, and the threads' wake.
#[derive(Default)]
struct Workers {
    /// The streams waiting for a thread.
    waiting: Mutex<VecDeque<Arc<Stream>>>,
    /// Woken as a stream comes.
    came: Condvar,
}

impl Workers {
    /// Gives `stream` to a thread.
    fn send(&self, stream: Arc<Stream>) {
        self.waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(stream);
        self.came.notify_one();
    }

    /// A thread's life: placed as Ravana's helpers are, never waiting for
    /// the submission line, then serving for ever; a panic in it ends the
    /// run, as the streams it held would never be applied.
    fn serve(&self) {
        ravana_watch::place_helper();
        crate::queue::line::never_drain_here();
        if catch_unwind(AssertUnwindSafe(|| self.serve_for_ever())).is_err() {
            crate::failure::fail("a thread applying list calls panicked");
        }
    }

    /// Applies each stream that comes whole, the oldest first.
    fn serve_for_ever(&self) {
        loop {
            let stream = {
                let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
                loop {
                    if let Some(stream) = waiting.pop_front() {
                        break stream;
                    }
                    waiting = self
                        .came
                        .wait(waiting)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            };
            stream.apply();
        }
    }
}

/// The microseconds since `began`.
fn micros_since(began: Instant) -> u64 {
    u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// The streams' line each meter second, per frame: calls applied by the
/// threads and their milliseconds on all of them, streams emptied, binds
/// of a bake's pipeline from which a list was applied at its calls, and
/// the milliseconds the title waited before them.
fn speak(frames: u64, _long: bool) {
    let [calls, micros, emptied, binds, waited] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if calls + binds == 0 {
        return;
    }
    let per = |count: u64| format!("{:.1}", per_frame(count, frames));
    let millis = |micros: u64| format!("{:.2}", per_frame(micros, frames) / 1000.0);
    tracing::info!(target: "host", applied = per(calls), applying_ms = millis(micros), emptied = per(emptied), bake_binds = per(binds), bake_waited_ms = millis(waited), bake_order = bake_order(), "the game's list calls applied on Ravana's threads, a frame (RAVANA_THIN)");
}

/// `count` a frame of `frames` frames.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn per_frame(count: u64, frames: u64) -> f64 {
    count as f64 / frames.max(1) as f64
}

/// The threads, started the first time a stream needs them, and the
/// streams' line.
fn workers() -> &'static Workers {
    static WORKERS: OnceLock<&'static Workers> = OnceLock::new();
    WORKERS.get_or_init(|| {
        crate::output::meter::add_speaker(speak);
        let workers: &'static Workers = Box::leak(Box::default());
        let count = THREADS
            .get()
            .and_then(|set| usize::try_from(set).ok())
            .unwrap_or(THREADS_DEFAULT)
            .clamp(1, MOST_THREADS);
        for index in 0..count {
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
/// call, given the list again: at once without the switch; with it,
/// written down in the list's stream for a thread to apply after the calls
/// before it, the call returning at once.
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

/// [`write()`], the call the last of a submitted recording when
/// `submitted`.
///
/// # Safety
///
/// As [`write()`].
unsafe fn written(
    this: *mut c_void,
    call: impl FnOnce(*mut c_void) + Send + 'static,
    submitted: bool,
) {
    if !THIN.on() {
        call(this);
        return;
    }
    let list = unsafe { Object::<List>::state(this) };
    if list.stream().at_call.load(Ordering::Relaxed) {
        call(this);
        return;
    }
    let at = this.expose_provenance();
    let call: Call = Box::new(move || {
        call(std::ptr::with_exposed_provenance_mut::<c_void>(at));
    });
    if submitted {
        list.stream().defer_submitted(call);
    } else {
        list.stream().defer(call);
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
/// written down are applied and, with 2, once every list's calls written
/// down before are too, the wait counted; from a bind of another, its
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
    if order >= AFTER_EVERY_LIST {
        let live: Vec<Arc<Stream>> = STREAMS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        for other in live.iter().filter(|other| !Arc::ptr_eq(other, stream)) {
            other.wait_handed();
        }
    }
    stream.settle();
    stream.at_call.store(true, Ordering::Relaxed);
    COUNTS[3].fetch_add(1, Ordering::Relaxed);
    COUNTS[4].fetch_add(micros_since(began), Ordering::Relaxed);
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

#[cfg(test)]
mod tests;
