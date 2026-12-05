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
//! for no submission, as they will not run. Off by default until a run has
//! measured it.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};

use ravana_core::switches::{Flag, Number, Rule};

use super::object::List;
use crate::object::Object;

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

/// One call written down: what it does to its list, applied later.
pub type Call = Box<dyn FnOnce() + Send>;

/// A list's calls not applied yet, in order, how many of the first belong
/// to submitted recordings, and whether a thread has them to apply.
#[derive(Default)]
struct Pending {
    /// The calls not applied yet.
    calls: VecDeque<Call>,
    /// How many of the first calls belong to submitted recordings, which
    /// run whatever the list does after.
    submitted: usize,
    /// Whether a thread has them to apply.
    busy: bool,
}

/// A list's stream: its calls not applied yet, and the wake of those that
/// wait for them to be applied.
#[derive(Default)]
pub struct Stream {
    /// The calls and whether they are being applied.
    pending: Mutex<Pending>,
    /// Woken as the stream empties.
    applied: Condvar,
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
        drop(pending);
        drop(dropped);
    }

    /// Drops the calls of no submitted recording and waits until the rest
    /// are applied: those of a list let go of.
    pub fn abandon(&self) {
        self.drop_unsubmitted();
        self.settle();
    }

    /// Applies the calls written down, in order, until none is left.
    fn apply(&self) {
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        while let Some(call) = pending.calls.pop_front() {
            pending.submitted = pending.submitted.saturating_sub(1);
            drop(pending);
            call();
            pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        }
        pending.busy = false;
        self.applied.notify_all();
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

/// The threads, started the first time a stream needs them.
fn workers() -> &'static Workers {
    static WORKERS: OnceLock<&'static Workers> = OnceLock::new();
    WORKERS.get_or_init(|| {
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
    let at = this.expose_provenance();
    let list = unsafe { Object::<List>::state(this) };
    let call: Call = Box::new(move || {
        call(std::ptr::with_exposed_provenance_mut::<c_void>(at));
    });
    if submitted {
        list.stream().defer_submitted(call);
    } else {
        list.stream().defer(call);
    }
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
