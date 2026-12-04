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
use crate::object::Object;

/// Whether queues honour fence waits and memory waits at all.
static QUEUE_WAIT: Flag = Flag::new("RAVANA_QUEUE_WAIT", Rule::OnUnlessZero);

/// The queues holding anything, by address.
static WAITING: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// Held by the one thread releasing.
static RELEASER: Mutex<()> = Mutex::new(());

/// Passes forced so far, for the one warning.
static FORCED: AtomicU32 = AtomicU32::new(0);

/// One thing a queue holds, its fences referenced while held.
#[derive(Debug)]
pub enum Held {
    /// A wait for the fence at an address to reach a value.
    Wait {
        /// The fence.
        fence: usize,
        /// The value.
        value: u64,
    },
    /// A signal of the fence at an address to a value.
    Signal {
        /// The fence.
        fence: usize,
        /// The value.
        value: u64,
    },
}

impl Held {
    /// The fence the item refers to.
    fn fence(&self) -> *mut c_void {
        let (Self::Wait { fence, .. } | Self::Signal { fence, .. }) = self;
        std::ptr::with_exposed_provenance_mut(*fence)
    }

    /// Whether the item may be done now: a wait when its fence is reached
    /// or `forced`, anything else at once.
    fn ready(&self, forced: bool) -> bool {
        match *self {
            Self::Wait { value, .. } => forced || unsafe { fence::value(self.fence()) } >= value,
            Self::Signal { .. } => true,
        }
    }

    /// Does the item: a wait nothing more, a signal sets its fence.
    fn finish(&self) {
        if let Self::Signal { value, .. } = *self {
            unsafe { fence::set(self.fence(), value) };
        }
    }
}

impl Drop for Held {
    /// Gives back the item's reference to its fence.
    fn drop(&mut self) {
        unsafe { fence::let_go(self.fence()) };
    }
}

/// A wait for the fence at `fence` to reach `value`, the fence referenced
/// while held.
///
/// # Safety
///
/// `fence` is a live fence.
pub unsafe fn wait(fence: *mut c_void, value: u64) -> Held {
    unsafe { fence::hold(fence) };
    Held::Wait {
        fence: fence.expose_provenance(),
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
    unsafe { fence::hold(fence) };
    Held::Signal {
        fence: fence.expose_provenance(),
        value,
    }
}

/// Whether queues honour their waits: `RAVANA_QUEUE_WAIT` is not 0.
pub fn waits_honoured() -> bool {
    QUEUE_WAIT.on()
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
                if forced
                    && matches!(item, Held::Wait { .. })
                    && FORCED.fetch_add(1, Ordering::Relaxed) == 0
                {
                    tracing::warn!(target: "d3d12", "a queue still stood at a wait at a present and runs on");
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
