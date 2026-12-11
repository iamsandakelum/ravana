//! What queues hold while their waits stand, with the line off: each
//! queue keeps, in order, the waits it was given that were not met and
//! everything given to it after them, and the queues holding anything are
//! in the waiting set. Releasing wakes the line, whose thread looks at its
//! own waits, then goes through the queues holding anything until a whole
//! pass moves nothing, each queue as far as its first wait not met; a wait
//! is passed by force only when asked (at presents). One thread releases
//! at a time; the locks go releaser, then a queue's held list, then the
//! waiting set.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

use super::Queue;
use super::pages::Mapping;
use crate::fence;
use crate::list::handoff::Run;
use crate::list::wait::ValueWait;
use crate::object::Object;
use crate::output::costs::{self, Cost};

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
    pub(crate) unsafe fn take(fence: *mut c_void) -> Self {
        unsafe { fence::hold(fence) };
        Self(fence.expose_provenance())
    }

    /// The fence.
    pub(crate) fn at(&self) -> *mut c_void {
        std::ptr::with_exposed_provenance_mut(self.0)
    }

    /// The fence's value now.
    pub(crate) fn value(&self) -> u64 {
        unsafe { fence::value(self.at()) }
    }
}

impl Clone for FenceHold {
    /// Takes another reference to the same fence.
    fn clone(&self) -> Self {
        unsafe { fence::hold(self.at()) };
        Self(self.0)
    }
}

impl Drop for FenceHold {
    /// Gives the reference back.
    fn drop(&mut self) {
        unsafe { fence::let_go(self.at()) };
    }
}

/// One thing a queue holds, its fences referenced while held; a wait
/// keeps when it began holding its queue.
#[derive(Debug)]
pub enum Held {
    /// A wait for memory to hold a value that meets it, and when it began
    /// holding.
    Memory(ValueWait, Instant),
    /// PC lists to run in order.
    Run(Run),
    /// A wait for a fence to reach a value.
    Wait {
        /// The fence.
        fence: FenceHold,
        /// The value.
        value: u64,
        /// When it began holding.
        since: Instant,
    },
    /// A signal of a fence to a value.
    Signal {
        /// The fence.
        fence: FenceHold,
        /// The value.
        value: u64,
    },
    /// Page mappings to make.
    Map(Mapping),
}

impl Held {
    /// Whether the item may be done now: a wait when its fence is reached
    /// or `forced`, anything else at once.
    fn ready(&self, forced: bool) -> bool {
        match self {
            Self::Wait { fence, value, .. } => forced || fence.value() >= *value,
            Self::Memory(wait, _) => forced || wait.met_or_ahead(),
            Self::Signal { .. } | Self::Run(_) | Self::Map(_) => true,
        }
    }

    /// When a wait began holding its queue; none for anything else.
    fn held_since(&self) -> Option<Instant> {
        match self {
            Self::Wait { since, .. } | Self::Memory(_, since) => Some(*since),
            Self::Signal { .. } | Self::Run(_) | Self::Map(_) => None,
        }
    }

    /// Notes that a wait holds its queue from `now`, as it comes first in
    /// it.
    fn holds_from(&mut self, now: Instant) {
        match self {
            Self::Wait { since, .. } | Self::Memory(_, since) => *since = now,
            Self::Signal { .. } | Self::Run(_) | Self::Map(_) => {}
        }
    }

    /// Does the item: a wait nothing more, a signal sets its fence, a run
    /// runs its lists at once and waits for them, page mappings are made.
    fn finish(self) {
        match self {
            Self::Signal { fence, value } => unsafe { fence::set(fence.at(), value) },
            Self::Run(run) => {
                if let Some(host) = crate::host::made() {
                    run.run(host);
                }
            }
            Self::Map(mapping) => mapping.map(),
            Self::Wait { .. } | Self::Memory(..) => {}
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
        since: Instant::now(),
    }
}

/// A wait for memory to hold a value that meets `wait`, holding from now.
pub fn memory(wait: ValueWait) -> Held {
    Held::Memory(wait, Instant::now())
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

/// Whether any queue holds work behind a wait, which only a release lets
/// go: with the submission line on, none does.
pub fn holding() -> bool {
    !waiting().is_empty()
}

/// Takes the queue at `queue` out of the waiting set, once no release
/// pass is looking at it, before its memory goes.
pub fn remove(queue: usize) {
    let _releaser = RELEASER.lock().unwrap_or_else(PoisonError::into_inner);
    waiting().retain(|&waiter| waiter != queue);
}

/// Wakes the line, as a fence or a value its waits stand at may have
/// moved, then releases what the queues hold, pass after pass until one
/// moves nothing: each queue's items in order, as far as its first wait
/// not met unless `forced`; a queue left with nothing leaves the waiting
/// set.
pub fn release(forced: bool) {
    super::jobs::wake();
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
            let (any, waited) = let_go(&mut held, forced);
            if !waited.is_zero() {
                costs::add(Cost::SignalHold, waited, 0);
            }
            moved |= any;
            if held.is_empty() {
                waiting().retain(|&waiter| waiter != address);
            }
        }
        if !moved {
            return;
        }
    }
}

/// Lets go of what a queue holds, `held`, in order, as far as its first
/// wait not met unless `forced`: whether anything went, and how long the
/// first item that went had held the queue, when it was a wait. A wait
/// left first holds from now, as what held it before went.
fn let_go(held: &mut Vec<Held>, forced: bool) -> (bool, Duration) {
    let mut waited = Duration::ZERO;
    let mut went = false;
    while held.first().is_some_and(|item| item.ready(forced)) {
        let item = held.remove(0);
        if forced && !item.ready(false) {
            forced_past(&item);
        }
        if !went && let Some(since) = item.held_since() {
            waited = since.elapsed();
        }
        item.finish();
        went = true;
    }
    if went && let Some(first) = held.first_mut() {
        first.holds_from(Instant::now());
    }
    (went, waited)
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
        Held::Wait { fence, value, .. } => {
            let reached = fence.value();
            tracing::warn!(target: "d3d12", forced, wanted = value, reached, "a queue's wait for a fence value nobody has signalled was passed by force at a present");
        }
        Held::Memory(..) => {
            tracing::warn!(target: "d3d12", forced, "a queue's wait for a value in memory was passed by force at a present");
        }
        Held::Run(_) | Held::Signal { .. } | Held::Map(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::{Held, let_go};
    use crate::list::wait::ValueWait;

    /// A wait for `value` to hold 5, holding since `since`.
    fn waiting(value: &u64, since: Instant) -> Held {
        let address = u64::try_from(std::ptr::from_ref(value).expose_provenance()).unwrap();
        Held::Memory(
            ValueWait {
                address,
                compare: 3,
                reference: 5,
                wide: true,
            },
            since,
        )
    }

    /// Slice 5's held signals: a wait met after holding its queue 40 ms
    /// counts those 40 ms; a wait behind it, met in the same pass, counts
    /// nothing, as the first held the queue for it; the wait left first
    /// holds from now; a pass that lets nothing go counts nothing.
    #[test]
    fn held_waits_count_their_time() {
        ravana_sys::probe::install();
        let (met, unmet) = (5_u64, 4_u64);
        let long_ago = Instant::now()
            .checked_sub(Duration::from_millis(40))
            .unwrap();
        let mut held = vec![
            waiting(&met, long_ago),
            waiting(&met, long_ago),
            waiting(&unmet, long_ago),
        ];
        let (went, waited) = let_go(&mut held, false);
        assert!(went);
        assert!(waited >= Duration::from_millis(40), "{waited:?}");
        assert_eq!(held.len(), 1);
        let since = held[0].held_since().unwrap();
        assert!(since.elapsed() < Duration::from_millis(40));
        assert_eq!(let_go(&mut held, false), (false, Duration::ZERO));
        assert_eq!(held.len(), 1);
    }
}
