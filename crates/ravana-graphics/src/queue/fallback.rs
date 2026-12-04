//! What queues hold while their waits stand, with the line off: each
//! queue keeps, in order, the waits it was given that were not met and
//! everything given to it after them, and the queues holding anything are
//! in the waiting set. Releasing goes through them until a whole pass
//! moves nothing, each queue as far as its first wait not met; a wait is
//! passed by force only when asked (at presents). One thread releases at a
//! time; the locks go releaser, then a queue's held list, then the
//! waiting set.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use ravana_core::switches::{Flag, Rule};

use super::Queue;
use crate::fence;
use crate::list::handoff::Run;
use crate::list::wait::ValueWait;
use crate::object::Object;

/// Whether queues honour fence waits and memory waits at all.
static QUEUE_WAIT: Flag = Flag::new("RAVANA_QUEUE_WAIT", Rule::OnUnlessZero);

/// Whether a submission's lists are split at their waits.
static SPLIT_WAITS: Flag = Flag::new("RAVANA_SPLIT_WAITS", Rule::OnUnlessZero);

/// Whether lists are cut into parts at their waits.
static CUT_WAITS: Flag = Flag::new("RAVANA_CUT_WAITS", Rule::OnUnlessZero);

/// The queues holding anything, by address.
static WAITING: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Held by the one thread releasing.
static RELEASER: Mutex<()> = Mutex::new(());

/// Waits passed by force so far, for the warnings.
static FORCED: AtomicU32 = AtomicU32::new(0);

/// A reference to a fence, taken while an item holds it and given back
/// when the item goes.
#[derive(Debug)]
pub struct FenceHold(usize);

impl FenceHold {
    /// Takes a reference to the fence at `fence`.
    ///
    /// # Safety
    ///
    /// `fence` is a live fence.
    unsafe fn take(fence: *mut c_void) -> Self {
        unsafe { fence::hold(fence) };
        Self(fence.expose_provenance())
    }

    /// The fence.
    fn at(&self) -> *mut c_void {
        std::ptr::with_exposed_provenance_mut(self.0)
    }
}

impl Drop for FenceHold {
    /// Gives the reference back.
    fn drop(&mut self) {
        unsafe { fence::let_go(self.at()) };
    }
}

/// One thing a queue holds, its fences referenced while held.
#[derive(Debug)]
pub enum Held {
    /// A wait for memory to hold a value that meets it.
    Memory(ValueWait),
    /// PC lists to run in order.
    Run(Run),
    /// A wait for a fence to reach a value.
    Wait {
        /// The fence.
        fence: FenceHold,
        /// The value.
        value: u64,
    },
    /// A signal of a fence to a value.
    Signal {
        /// The fence.
        fence: FenceHold,
        /// The value.
        value: u64,
    },
}

impl Held {
    /// Whether the item may be done now: a wait when its fence is reached
    /// or `forced`, anything else at once.
    fn ready(&self, forced: bool) -> bool {
        match self {
            Self::Wait { fence, value } => forced || unsafe { fence::value(fence.at()) } >= *value,
            Self::Memory(wait) => forced || wait.met(),
            Self::Signal { .. } | Self::Run(_) => true,
        }
    }

    /// Does the item: a wait nothing more, a signal sets its fence, a run
    /// runs its lists at once and waits for them.
    fn finish(self) {
        match self {
            Self::Signal { fence, value } => unsafe { fence::set(fence.at(), value) },
            Self::Run(run) => {
                if let Some(host) = crate::host::made() {
                    run.run(host);
                }
            }
            Self::Wait { .. } | Self::Memory(_) => {}
        }
    }
}

/// A wait for the fence at `fence` to reach `value`, the fence referenced
/// while held.
///
/// # Safety
///
/// `fence` is a live fence.
pub unsafe fn wait(fence: *mut c_void, value: u64) -> Held {
    Held::Wait {
        fence: unsafe { FenceHold::take(fence) },
        value,
    }
}

/// A signal of the fence at `fence` to `value`, the fence referenced while
/// held.
///
/// # Safety
///
/// `fence` is a live fence.
pub unsafe fn signal(fence: *mut c_void, value: u64) -> Held {
    Held::Signal {
        fence: unsafe { FenceHold::take(fence) },
        value,
    }
}

/// Whether queues honour their waits: `RAVANA_QUEUE_WAIT` is not 0.
pub fn waits_honoured() -> bool {
    QUEUE_WAIT.on()
}

/// Whether lists are cut into parts at their waits: waits honoured, split
/// by list and cut, each on unless its switch is 0.
pub fn cuts_at_waits() -> bool {
    QUEUE_WAIT.on() && SPLIT_WAITS.on() && CUT_WAITS.on()
}

/// The waiting set, locked.
fn waiting() -> MutexGuard<'static, Vec<usize>> {
    WAITING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Puts the queue at `queue` in the waiting set.
pub fn add(queue: usize) {
    let mut waiting = waiting();
    if !waiting.contains(&queue) {
        waiting.push(queue);
    }
}

/// Takes the queue at `queue` out of the waiting set, once no release
/// pass is looking at it, before its memory goes.
pub fn remove(queue: usize) {
    let _releaser = RELEASER.lock().unwrap_or_else(PoisonError::into_inner);
    waiting().retain(|&waiter| waiter != queue);
}

/// Releases what the queues hold, pass after pass until one moves
/// nothing: each queue's items in order, as far as its first wait not met
/// unless `forced`; a queue left with nothing leaves the waiting set.
pub fn release(forced: bool) {
    if waiting().is_empty() {
        return;
    }
    let _releaser = RELEASER.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        let queues = waiting().clone();
        let mut moved = false;
        for &address in &queues {
            let queue =
                unsafe { Object::<Queue>::state(std::ptr::with_exposed_provenance(address)) };
            let mut held = queue.held.lock().unwrap_or_else(PoisonError::into_inner);
            while held.first().is_some_and(|item| item.ready(forced)) {
                let item = held.remove(0);
                if forced && !item.ready(false) {
                    forced_past(&item);
                }
                item.finish();
                moved = true;
            }
            if held.is_empty() {
                waiting().retain(|&waiter| waiter != address);
            }
        }
        if !moved {
            return;
        }
    }
}

/// Says that the wait `item` was passed by force at a present, the first
/// 16 times and then at powers of two: for a fence, the value it wanted
/// and the one it had reached, as a signal nobody submitted leaves them.
fn forced_past(item: &Held) {
    let forced = FORCED.fetch_add(1, Ordering::Relaxed) + 1;
    if forced > 16 && !forced.is_power_of_two() {
        return;
    }
    match item {
        Held::Wait { fence, value } => {
            let reached = unsafe { fence::value(fence.at()) };
            tracing::warn!(target: "d3d12", forced, wanted = value, reached, "a queue's wait for a fence value nobody has signalled was passed by force at a present");
        }
        Held::Memory(_) => {
            tracing::warn!(target: "d3d12", forced, "a queue's wait for a value in memory was passed by force at a present");
        }
        Held::Run(_) | Held::Signal { .. } => {}
    }
}
