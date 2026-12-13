//! The order of the title's structure calls and the memory it gives back,
//! unless `RAVANA_RT_GIVE_BACKS_IN_ORDER=0`. The title gives a structure's
//! memory back frames after the calls that last name it, without waiting
//! for the card, while Ravana applies those calls on its list threads once
//! their list's calls go there and makes what they did the book's as the
//! list is sent (`book`), which may be later still. A give-back applied at
//! its call so went ahead of calls made before it: a copy found no source
//! and was refused, a top level's table, filled as its list was sent,
//! lacked the bottom level, and a build sent after it stood again in
//! memory the title had handed out anew, taking out what was built there
//! since. So each structure call takes a number as the title makes it,
//! open until the list holding its work is sent or let go, and each
//! give-back the next one: it ends structures only once every call
//! numbered before it is closed, and then only those put by calls before
//! it ([`settle`]). A call left open past [`STALE`] holds no give-back
//! back, counted. Streamed memory the game releases, where its prebuilt
//! bottom levels lie, takes its number and waits its turn the same way
//! ([`release`]). A bottom level a call asked before memory given back or
//! released holding its address never stands after it, unless
//! `RAVANA_RT_GIVE_BACKS_WIN=0`: its build is dropped, counted, as its call
//! is applied after the give-back's, as it is about to be given after
//! waiting for a later frame or taken by a copy called after the
//! give-back, and once the give-back ends what it gives back
//! ([`given_back_after`]).

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};

/// Whether memory given back waits for the structure calls made before it:
/// `RAVANA_RT_GIVE_BACKS_IN_ORDER`, on unless 0.
static IN_ORDER: Flag = Flag::new("RAVANA_RT_GIVE_BACKS_IN_ORDER", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread ends structures as the title gives
    /// their memory back, as the switch at 0 has it; off for every other
    /// test.
    pub(super) static AT_CALL_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a bottom level a call asked before memory given back or
/// released holding its address is dropped wherever it waits:
/// `RAVANA_RT_GIVE_BACKS_WIN`, on unless 0.
static WIN: Flag = Flag::new("RAVANA_RT_GIVE_BACKS_WIN", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread keeps a bottom level asked before
    /// memory given back holding its address, as `RAVANA_RT_GIVE_BACKS_WIN=0`
    /// has it; off for every other test.
    pub(super) static LOST_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// How long a call stays open before it holds no give-back back.
const STALE: Duration = Duration::from_secs(10);

/// Where [`COUNTS`] counts give-backs made while a call before them was
/// open.
pub(super) const WAITED: usize = 0;

/// Where it counts give-backs that ended a structure the book did not hold
/// at their call, which ending at the call missed.
pub(super) const LATE: usize = 1;

/// Where it counts give-backs that went past a call left open past
/// [`STALE`].
pub(super) const FORCED: usize = 2;

/// Where it counts bottom levels put after a newer one at their address,
/// dropped.
pub(super) const DROPPED: usize = 3;

/// What [`WAITED`], [`LATE`], [`FORCED`] and [`DROPPED`] count, since the
/// start.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Memory the title gave back, with what its address held at the call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Given {
    /// Its number among the calls.
    pub(super) number: u64,
    /// The title address.
    pub(super) memory: u64,
    /// The bytes of the block of structure memory at that address at the
    /// call; none where there was none.
    pub(super) block: Option<u64>,
    /// Whether a build waited for a later frame at that address at the
    /// call.
    pub(super) waited: bool,
    /// Whether the book held a structure at that address at the call.
    pub(super) held: bool,
    /// The bytes of streamed memory released from that address, every
    /// structure put in them ending; none for memory given back.
    pub(super) released: Option<u64>,
    /// Whether the title's arena told whether the memory is one of its
    /// ranges, `block` then being whole or none as it said.
    pub(super) told: bool,
}

impl Given {
    /// Whether it holds title address `at` before it ends what it gives
    /// back: the streamed memory released, the whole block where the
    /// title's arena told it one, else its address alone.
    fn holds(&self, at: u64) -> bool {
        let bytes = match (self.released, self.block) {
            (Some(bytes), _) => bytes,
            (None, Some(size)) if self.told => size,
            _ => 1,
        };
        (self.memory..self.memory.saturating_add(bytes.max(1))).contains(&at)
    }
}

/// The numbers taken, the calls open and the give-backs waiting.
#[derive(Debug)]
struct Order {
    /// The number the next call or give-back takes.
    next: u64,
    /// The calls open, by number, with when each was made.
    open: BTreeMap<u64, Instant>,
    /// The give-backs waiting for calls before them, in their order.
    waiting: VecDeque<Given>,
    /// The number of the last block of structure memory made at each
    /// address.
    made: BTreeMap<u64, u64>,
}

/// The run's order.
static ORDER: Mutex<Order> = Mutex::new(Order {
    next: 1,
    open: BTreeMap::new(),
    waiting: VecDeque::new(),
    made: BTreeMap::new(),
});

/// Held while give-backs end what they give back, so they end it in their
/// order.
static SETTLING: Mutex<()> = Mutex::new(());

/// The order, locked; no other lock is taken under it.
fn order() -> MutexGuard<'static, Order> {
    ORDER.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether give-backs wait for the calls before them: the switch, and in a
/// test unless its thread turned it off.
pub(super) fn on() -> bool {
    #[cfg(test)]
    if AT_CALL_TESTED.get() {
        return false;
    }
    IN_ORDER.on()
}

/// Whether a bottom level asked before memory given back or released
/// holding its address is dropped: the switch, and in a test unless its
/// thread turned it off.
pub(super) fn wins() -> bool {
    #[cfg(test)]
    if LOST_TESTED.get() {
        return false;
    }
    WIN.on()
}

/// Whether memory given back or released holding title address `at`
/// waits, numbered after `asked` and before `before`, for the calls before
/// it: a bottom level the call numbered `asked` asked there never stands
/// after it. Never with the switch at 0.
pub(super) fn given_back_after(at: u64, asked: u64, before: u64) -> bool {
    if !wins() {
        return false;
    }
    order()
        .waiting
        .iter()
        .any(|given| given.number > asked && given.number < before && given.holds(at))
}

/// A structure call of the title's, by its number, open while it lives;
/// closed, the give-backs that waited for it alone end what they give
/// back at once ([`settle`]), whether its list was sent or let go.
#[derive(Debug)]
pub(crate) struct Called(u64);

impl Called {
    /// Its number.
    pub(super) const fn number(&self) -> u64 {
        self.0
    }
}

impl Drop for Called {
    fn drop(&mut self) {
        let ready = {
            let mut order = order();
            order.open.remove(&self.0);
            let oldest = order.open.keys().next().copied().unwrap_or(u64::MAX);
            order
                .waiting
                .front()
                .is_some_and(|given| given.number < oldest)
        };
        if ready {
            settle();
        }
    }
}

/// A structure call the title makes now, open until it is dropped with
/// the work of the list it records on; none with the switch at 0.
pub(super) fn called() -> Option<Called> {
    if !on() {
        return None;
    }
    let made = Instant::now();
    let mut order = order();
    let number = order.next;
    order.next += 1;
    order.open.insert(number, made);
    Some(Called(number))
}

/// Notes the block of structure memory made at `memory` now.
pub(super) fn block_made(memory: u64) {
    if !on() {
        return;
    }
    let mut order = order();
    let number = order.next;
    order.next += 1;
    order.made.insert(memory, number);
}

/// Whether a block of structure memory was made at the address `given`
/// gave back after it.
pub(super) fn made_since(given: &Given) -> bool {
    order()
        .made
        .get(&given.memory)
        .is_some_and(|&made| made > given.number)
}

/// The memory at `memory` given back now, with the bytes of the block of
/// structure memory there, whether a build waited there and whether the
/// book held a structure there, as the call found them, and whether the
/// title's arena `told` the block whole or none: numbered after every call
/// made so far, it waits for those still open, counted, then ends what it
/// gives back with every other give-back ready ([`settle`]).
pub(super) fn give_back(memory: u64, (block, waited, held): (Option<u64>, bool, bool), told: bool) {
    queued(|number| Given {
        number,
        memory,
        block,
        waited,
        held,
        released: None,
        told,
    });
}

/// The `bytes` of streamed memory at `memory` released now: numbered after
/// every call made so far, it waits for those still open, counted, then
/// ends every structure a call before it put in them, with every other
/// give-back ready ([`settle`]).
pub(super) fn release(memory: u64, bytes: u64) {
    queued(|number| Given {
        number,
        memory,
        block: None,
        waited: false,
        held: false,
        released: Some(bytes),
        told: true,
    });
}

/// Queues the give-back `made` makes of the next number, counted where a
/// call before it is open, then ends what every give-back ready gives
/// back ([`settle`]).
fn queued(made: impl FnOnce(u64) -> Given) {
    {
        let mut order = order();
        let number = order.next;
        order.next += 1;
        if !order.open.is_empty() {
            COUNTS[WAITED].fetch_add(1, Ordering::Relaxed);
        }
        let given = made(number);
        order.waiting.push_back(given);
    }
    settle();
}

/// Ends, in their order, what the give-backs waiting give back once every
/// call numbered before them is closed, calls open past [`STALE`] not
/// counting, each give-back that went past one counted.
pub(super) fn settle() {
    let _settling = SETTLING.lock().unwrap_or_else(PoisonError::into_inner);
    let ready: Vec<Given> = {
        let mut order = order();
        if order.waiting.is_empty() {
            return;
        }
        let first = order.open.keys().next().copied().unwrap_or(u64::MAX);
        let oldest = order
            .open
            .iter()
            .find(|&(_, made)| made.elapsed() <= STALE)
            .map_or(u64::MAX, |(&number, _)| number);
        let count = order
            .waiting
            .iter()
            .take_while(|given| given.number < oldest)
            .count();
        let ready: Vec<Given> = order.waiting.drain(..count).collect();
        let forced = ready.iter().filter(|given| given.number > first).count();
        COUNTS[FORCED].fetch_add(u64::try_from(forced).unwrap_or(0), Ordering::Relaxed);
        ready
    };
    for given in &ready {
        super::ended_in_order(given);
    }
}

/// Counts one of what [`COUNTS`] counts, at `what`.
pub(super) fn count(what: usize) {
    if let Some(count) = COUNTS.get(what) {
        count.fetch_add(1, Ordering::Relaxed);
    }
}

/// What [`COUNTS`] counts since the start: give-backs that waited, those
/// that ended a structure the book did not hold at their call, those that
/// went past a call left open, and bottom levels dropped as put after a
/// newer one.
pub(super) fn figures() -> [u64; 4] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// The give-backs waiting now.
#[cfg(test)]
pub(super) fn waiting() -> usize {
    order().waiting.len()
}
