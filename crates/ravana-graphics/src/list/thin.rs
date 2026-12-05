//! List calls written down and applied by threads of Ravana's beside the
//! title's, `RAVANA_THIN=1`. The title makes tens of thousands of list
//! calls a frame, and working each out inside the call keeps its recording
//! threads busy while the card waits; on the console such a call only
//! writes a few words that the card reads when the list runs. A call given
//! to [`run`] keeps what it reads at the call, joins its list's [`Stream`]
//! behind the calls before it, and a thread applies the stream in order,
//! several lists at once. A list's close, reset and release, and a
//! submission of it, wait until its stream is applied. In this first step
//! a call written down is still waited for before it returns, so the title
//! sees every call done as before while the threads and the streams are
//! put to work. Off by default until a run has measured it.

use std::collections::VecDeque;
use std::ffi::c_void;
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

/// A list's calls not applied yet, in order, and whether a thread is
/// applying them now.
#[derive(Default)]
struct Pending {
    /// The calls not applied yet.
    calls: VecDeque<Call>,
    /// Whether a thread is applying them.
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
        let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        pending.calls.push_back(call);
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

    /// Applies the calls written down, in order, until none is left.
    fn apply(&self) {
        loop {
            let call = {
                let mut pending = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(call) = pending.calls.pop_front() {
                    call
                } else {
                    pending.busy = false;
                    self.applied.notify_all();
                    return;
                }
            };
            call();
        }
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

    /// A thread's work: each stream that comes applied whole, the oldest
    /// first.
    fn serve(&self) {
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
/// call: at once without the switch; with it, written down in the list's
/// stream for a thread to apply, and waited for.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe fn run(this: *mut c_void, call: impl FnOnce() + Send + 'static) {
    if !THIN.on() {
        call();
        return;
    }
    let list = unsafe { Object::<List>::state(this) };
    let stream = list.stream();
    stream.defer(Box::new(call));
    stream.settle();
}

#[cfg(test)]
mod tests;
