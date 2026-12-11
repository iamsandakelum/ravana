//! Flights, spec 03 3.9 and 3.10: by default, at stage 3, and at any
//! stage `RAVANA_LATE_WAIT` gives above 0, a submission goes to the card
//! without a wait and joins the landing line, and a thread of its own, the
//! relay, lands what is in the line as the card finishes it, in the order
//! it came: what shaders wrote brought back and the lists' deferred writes
//! done. A queue's fence signal given while anything is in the line goes
//! into it behind the flights and is set once they have landed; with
//! `RAVANA_LANDER=1` once what title memory shows of them has, the rest of
//! their landing, their lists recycled and what they hold let go, left to
//! a thread of its own, the lander, so no signal waits for it. Whoever is about to read or write title memory
//! the flights may write waits until the flights that may write it have
//! landed, and below stage 3 a present until the whole line has, each wait
//! counted by its reason; the relay never waits so, and never prepares a
//! submission: what queues hold once values have landed is released by a
//! helper thread.

use std::cell::Cell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Once, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Number, Rule};

use super::host::{Deferred, SlotReturns};
use super::wait::{ValueWait, compares};
use crate::host::Host;
use crate::memory::copy::Copy;
use crate::queue::values::Written;

/// The stage of flights, spec 03 3.9: `RAVANA_LATE_WAIT`, 1 for flights
/// the relay lands, 2 for flights with the game's bytes merged under their
/// writes rather than waited for, 3, the default, for those with presents
/// that wait for none; 0 or any other value waits for each submission.
static LATE_WAIT: Number = Number::new("RAVANA_LATE_WAIT");

/// The stage when `RAVANA_LATE_WAIT` is unset, as the spec runs it.
const RUN_STAGE: u8 = 3;

/// The stage when the switch is unset here: [`RUN_STAGE`], but none for
/// the crate's own tests, which look at memory once a submission returns
/// unless one asks for flights.
const UNSET: u8 = if cfg!(test) { 0 } else { RUN_STAGE };

/// The most PC lists in the air before a submission sent waits for some
/// to land, spec 03 3.7: `RAVANA_LATE_WAIT_LISTS`, 256 unless set, at
/// least 1.
static MOST_LISTS: Number = Number::new("RAVANA_LATE_WAIT_LISTS");

/// Whether the lists of flights the relay took to land count out of those
/// in the air as it takes them, the card having run them, so the most
/// lists in the air measure the card and not the relay's landing:
/// `RAVANA_CROWD_BY_CARD`, on unless 0.
static CROWD_BY_CARD: Flag = Flag::new("RAVANA_CROWD_BY_CARD", Rule::OnUnlessZero);

/// Whether a wait for a value a flight in the air will write counts as
/// met, spec 03 3.9: `RAVANA_MET_BY_FLIGHTS`, on unless 0.
static MET_BY_FLIGHTS: Flag = Flag::new("RAVANA_MET_BY_FLIGHTS", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// A test's word, for its own thread alone, on the stage of flights:
    /// 0 as the switch says, else one more than the stage.
    static FORCED: Cell<u8> = const { Cell::new(0) };

    /// A test's most PC lists in the air, for its own thread alone; 0 as
    /// the switch says.
    static MOST_FORCED: Cell<usize> = const { Cell::new(0) };
}

/// What lands a flight once the card has run it: its plan of what shaders
/// wrote, taken out so a batch of flights compares and fetches together,
/// spec 03 3.10, then the rest of its landing.
pub trait Lands: Send {
    /// The plan of what its shaders wrote, taken out; none the second time.
    fn plan(&mut self) -> Option<crate::memory::back::Plan>;

    /// Hands to `returns`, the card having run its lists, what they hold
    /// only while they may run, their scratch descriptor slots, spec 05
    /// 3.25.3, which the relay gives back one step a heap: while its
    /// batch's fetch runs on the copy queue, as soon as they are handed
    /// (`RAVANA_SLOTS_AT_TAKE`); else before the rest of its landing, or,
    /// where the lander takes that rest, with those of its whole batch once
    /// the signals of the batch are set; nothing unless it says.
    fn ran(&mut self, _returns: &mut SlotReturns) {}

    /// Lands what title memory, and the binds of the submissions after it,
    /// must find of it once every plan of its batch is in title memory,
    /// before the signals behind it are set; nothing unless it says.
    fn land_memory(&mut self, _host: &Host) {}

    /// Lands the rest on the lander, once the signals behind it are set:
    /// its lists recycled and what else it holds let go.
    fn land(self: Box<Self>, host: &Host);

    /// The values its landing writes once its lists have run, in order;
    /// none unless it says.
    fn values(&self) -> Vec<Deferred> {
        Vec::new()
    }

    /// The copies its shaders are declared to write, by serial, each with
    /// a title range declared of it; none unless it says.
    fn through(&self) -> Vec<Through> {
        Vec::new()
    }

    /// The copies its shaders are declared to write, which [`Lands::through`]
    /// names by serial; none unless it says.
    fn copies(&self) -> Vec<Arc<Copy>> {
        Vec::new()
    }

    /// The title copies done on the card in front of its lists, by the
    /// destination copy's serial, with each title range; none unless it
    /// says.
    fn copied(&self) -> Vec<Through> {
        Vec::new()
    }

    /// The card's nanoseconds its ray-tracing structure work is estimated
    /// to take; none unless it says.
    fn structure(&self) -> u64 {
        0
    }
}

/// A copy a flight's shaders are declared to write, by serial, and a
/// title range declared of it.
pub type Through = (u64, (u64, u64));

/// What lands a flight once the card has run it.
pub type Land = Box<dyn Lands>;

/// A submission on the card.
struct Flown {
    /// The host fence's value signalled behind it.
    value: u64,
    /// What lands it.
    land: Land,
    /// The title memory it may write.
    written: Vec<(u64, u64)>,
    /// How many PC lists it ran.
    lists: usize,
    /// The values its landing writes.
    values: Vec<Deferred>,
    /// The copies its shaders write through.
    through: Vec<Through>,
    /// The copies themselves.
    copies: Vec<Arc<Copy>>,
    /// The title copies done on the card in front of its lists.
    copied: Vec<Through>,
    /// The card's nanoseconds of its structure work, estimated.
    structure: u64,
}

/// One thing in the landing line, in the order it came.
enum Item {
    /// A submission on the card.
    Flight(Flown),
    /// A title fence, by address, to set to a value behind the flights
    /// before it.
    Signal(usize, u64),
    /// A title present, called at the instant it holds. Its age is counted
    /// once everything before it in the line has landed.
    Present(Instant),
}

/// The landing line.
struct Line {
    /// What waits for the card, in order.
    items: VecDeque<Item>,
    /// Whether the relay is landing items it took out of the line.
    landing: bool,
    /// The title memory the flights in the line, and those being landed,
    /// may write: sorted, joined.
    written: Vec<(u64, u64)>,
    /// The PC lists of the flights in the line, and those being landed but
    /// where `RAVANA_CROWD_BY_CARD` counts them out as the relay takes them.
    lists: usize,
    /// The card's nanoseconds of ray-tracing structure work estimated for
    /// the flights in the line and those being landed.
    structure: u64,
    /// How many times the relay has landed what it took, wrapping.
    landings: u64,
    /// The values the flights being landed write, in order.
    in_hand: Vec<Deferred>,
    /// The copies the flights being landed write through.
    in_hand_through: Vec<Through>,
    /// The copies themselves.
    in_hand_copies: Vec<Arc<Copy>>,
    /// The title copies done on the card of the flights being landed.
    in_hand_copied: Vec<Through>,
}

/// The line.
static LINE: Mutex<Line> = Mutex::new(Line {
    items: VecDeque::new(),
    landing: false,
    written: Vec::new(),
    lists: 0,
    structure: 0,
    landings: 0,
    in_hand: Vec::new(),
    in_hand_through: Vec::new(),
    in_hand_copies: Vec::new(),
    in_hand_copied: Vec::new(),
});

/// Why the line is waited for, spec 03 3.9's drain points, each counted a
/// frame with the time it took.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// A present, or work of ours run at once: point 1.
    Synchronous,
    /// The next submission reaches title memory flights may write: point 2.
    Read,
    /// A refresh would leave the title's bytes stale under a flight's
    /// writes: point 3.
    Stale,
    /// The title blocks on a fence with no event: point 5.
    Fence,
    /// The flights hold the most PC lists allowed: point 6.
    Most,
    /// Pages are mapped anew where flights may write, as their writes are
    /// for the pages mapped there before.
    Mapping,
    /// The sweep's turn at stage 3, as it may let go of what flights use.
    Sweep,
    /// The texture uploads lead-ins staged and hold on the card pass their
    /// cap, `RAVANA_STAGING_CAP_MB`.
    Staging,
    /// The ray-tracing structure work in the air and a submission's own
    /// pass their cap, or the submission holds an item that goes to the
    /// card alone, `RAVANA_STRUCTURE_PACING`.
    Structure,
}

impl Why {
    /// Every reason, in the order the counts line says them.
    const ALL: [Self; 9] = [
        Self::Synchronous,
        Self::Read,
        Self::Stale,
        Self::Fence,
        Self::Most,
        Self::Mapping,
        Self::Sweep,
        Self::Staging,
        Self::Structure,
    ];

    /// The reason's place among the counts.
    const fn slot(self) -> usize {
        match self {
            Self::Synchronous => 0,
            Self::Read => 1,
            Self::Stale => 2,
            Self::Fence => 3,
            Self::Most => 4,
            Self::Mapping => 5,
            Self::Sweep => 6,
            Self::Staging => 7,
            Self::Structure => 8,
        }
    }

    /// The reason's word in the counts line.
    const fn word(self) -> &'static str {
        match self {
            Self::Synchronous => "synchronous",
            Self::Read => "read",
            Self::Stale => "stale",
            Self::Fence => "fence",
            Self::Most => "most",
            Self::Mapping => "mapping",
            Self::Sweep => "sweep",
            Self::Staging => "staging",
            Self::Structure => "structure",
        }
    }
}

/// What a submission reaches in title memory that flights may write, by
/// the kind of its step, for the read waits' counts, spec 03 3.9 point 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reached {
    /// A title buffer copy done by the processor.
    Copy,
    /// The processor's part of a title copy done at its place.
    Placed,
    /// A fill of a constant buffer from title memory.
    Fill,
    /// Vertices expanded from title memory.
    Expand,
    /// A snapshot of what shaders are declared to write.
    Snapshot,
    /// A title texture a lead-in uploads, the submission's own or one
    /// carried from a submission before.
    Upload,
}

impl Reached {
    /// Every kind, in the order the counts line says them.
    const ALL: [Self; 6] = [
        Self::Copy,
        Self::Placed,
        Self::Fill,
        Self::Expand,
        Self::Snapshot,
        Self::Upload,
    ];

    /// The kind's word in the counts line.
    const fn word(self) -> &'static str {
        match self {
            Self::Copy => "copies",
            Self::Placed => "placed",
            Self::Fill => "fills",
            Self::Expand => "expansions",
            Self::Snapshot => "snapshots",
            Self::Upload => "uploads",
        }
    }
}

/// Since the last counts line, by [`Reached`]: read waits that kind's
/// steps had a part in.
static READ_BY: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Told when something joins the line.
static MOVED: Condvar = Condvar::new();

/// Told when the relay has landed what it took.
static LANDED: Condvar = Condvar::new();

/// Whether the helper is to release what queues hold.
static POKED: Mutex<bool> = Mutex::new(false);

/// Told when the helper is poked.
static POKE: Condvar = Condvar::new();

/// Whether levels' slots are due to be made again on the submitting side,
/// as the relay leaves that to it.
static LEVELS_DUE: AtomicU8 = AtomicU8::new(0);

/// A test's hold on the relay: while set, it lands nothing.
#[cfg(test)]
static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    /// Whether this thread is the relay.
    static RELAY: Cell<bool> = const { Cell::new(false) };
}

/// Since the last counts line: flights sent and landed, signals set
/// behind flights, the relay's microseconds landing and waiting for the
/// card, waits found met by flights in the air, the lander's microseconds,
/// then the microseconds from the relay taking a batch to each signal of
/// it set, summed, the signals so set and the longest of them, then the
/// relay's microseconds landing what title memory shows of its flights,
/// and its microseconds letting go of what their lists held only while
/// they could run.
static COUNTS: [AtomicU64; 12] = [const { AtomicU64::new(0) }; 12];

/// The landings whose rest the lander takes, in the order they landed.
static TO_LAND: Mutex<Vec<Land>> = Mutex::new(Vec::new());

/// Told when the lander has landings to take.
static TO_LAND_MOVED: Condvar = Condvar::new();

/// The landings handed to the lander whose rest it has not done yet.
static LANDER_PENDING: AtomicU64 = AtomicU64::new(0);

/// Whether the relay wakes the submission line itself once a landing has
/// set what the line's waits may stand at, the helper poked only where the
/// line's lock is held then or the title's queues hold work themselves,
/// rather than leaving every wake to the helper: `RAVANA_RELAY_WAKES`, only
/// with 1, as in play its wakes let presents pass waits on memory not yet
/// landed.
static RELAY_WAKES: Flag = Flag::new("RAVANA_RELAY_WAKES", Rule::OnlyIfOne);

/// Since the last counts line: the landings after which the relay woke
/// the line itself, and those whose wake it left to the helper as the
/// line's lock was held.
static WAKES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether the relay gives the scratch slots of a batch's flights back
/// while it waits for the batch's fetch on the copy queue, flight by
/// flight as long as the copy runs, rather than once the batch's memory
/// has landed and its signals are set: `RAVANA_SLOTS_AT_TAKE`, only with
/// 1. The flights the copy left no time for give theirs back as before.
static SLOTS_AT_TAKE: Flag = Flag::new("RAVANA_SLOTS_AT_TAKE", Rule::OnlyIfOne);

/// A test's word on giving slots back at the take, for the relay it cannot
/// reach otherwise: 0 as `RAVANA_SLOTS_AT_TAKE` says, 1 off, 2 on.
#[cfg(test)]
static SLOTS_FORCED: AtomicU8 = AtomicU8::new(0);

/// Since the last counts line: the flights whose scratch slots the relay
/// gave back while their batch's fetch ran.
static AT_TAKE: AtomicU64 = AtomicU64::new(0);

/// Whether the relay gives slots back while a fetch runs,
/// `RAVANA_SLOTS_AT_TAKE`.
fn slots_at_take() -> bool {
    #[cfg(test)]
    match SLOTS_FORCED.load(Ordering::SeqCst) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    SLOTS_AT_TAKE.on()
}

/// Has the relay give slots back while a fetch runs or not, whatever
/// `RAVANA_SLOTS_AT_TAKE` says; none goes back to it.
#[cfg(test)]
pub fn force_slots_at_take(on: Option<bool>) {
    let word = match on {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    SLOTS_FORCED.store(word, Ordering::SeqCst);
}

/// Whether the rest of a landing, its lists recycled and what it holds let
/// go, is left to the lander once the signals behind it are set, rather
/// than done before the next item of the line: `RAVANA_LANDER`, on unless
/// 0.
static LANDER: Flag = Flag::new("RAVANA_LANDER", Rule::OnUnlessZero);

/// A test's word on the lander, for the relay it cannot reach otherwise: 0
/// as `RAVANA_LANDER` says, 1 off, 2 on.
#[cfg(test)]
static LANDER_FORCED: AtomicU8 = AtomicU8::new(0);

/// Whether the rest of a landing goes to the lander, `RAVANA_LANDER=1`.
fn lander_on() -> bool {
    #[cfg(test)]
    match LANDER_FORCED.load(Ordering::SeqCst) {
        1 => return false,
        2 => return true,
        _ => {}
    }
    LANDER.on()
}

/// Has the relay leave the rest of landings to the lander or not, whatever
/// `RAVANA_LANDER` says; none goes back to it.
#[cfg(test)]
pub fn force_lander(on: Option<bool>) {
    let word = match on {
        None => 0,
        Some(false) => 1,
        Some(true) => 2,
    };
    LANDER_FORCED.store(word, Ordering::SeqCst);
}

/// Whether the lander has done the rest of every landing handed to it.
fn lander_idle() -> bool {
    LANDER_PENDING.load(Ordering::Acquire) == 0
}

/// Whether the calling thread is the relay or the lander, which give back
/// what landed flights held and so never wait for it.
pub fn lands_here() -> bool {
    RELAY.get()
}

/// Since the last counts line, by reason: waits for the line and their
/// microseconds.
static WAITS: [[AtomicU64; 2]; 9] = [const { [const { AtomicU64::new(0) }; 2] }; 9];

/// The line, locked.
fn line() -> MutexGuard<'static, Line> {
    LINE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether submissions fly; always on the relay's thread, which only
/// lands flights.
pub fn on() -> bool {
    RELAY.get() || stage() > 0
}

/// The stage of flights, spec 03 3.9, read once: 0 none, 1 flights, 2
/// flights with the game's bytes merged under their writes, 3 those with
/// presents that wait for none.
pub fn stage() -> u8 {
    static STAGE: OnceLock<u8> = OnceLock::new();
    #[cfg(test)]
    if let Some(forced) = FORCED.get().checked_sub(1) {
        return forced;
    }
    *STAGE.get_or_init(|| stage_of(LATE_WAIT.get(), UNSET))
}

/// The stage `RAVANA_LATE_WAIT` gives as `asked`: 1, 2 and 3 as they are;
/// `unset` when it is unset; 0 and any other value none.
pub(crate) const fn stage_of(asked: Option<i64>, unset: u8) -> u8 {
    match asked {
        None => unset,
        Some(1) => 1,
        Some(2) => 2,
        Some(3) => 3,
        Some(_) => 0,
    }
}

/// Has the submissions of the calling test's thread fly at stage 1 or
/// not, whatever the switch says; other threads' go as it says.
#[cfg(test)]
pub fn force(flying: bool) {
    force_stage(u8::from(flying));
}

/// Has the submissions of the calling test's thread fly at `stage`,
/// whatever the switch says.
#[cfg(test)]
pub fn force_stage(stage: u8) {
    FORCED.set(stage + 1);
}

/// Has the submissions of the calling test's thread wait for landings
/// once `lists` PC lists are in the air, whatever the switch says; 0 goes
/// back to the switch.
#[cfg(test)]
pub fn force_most(lists: usize) {
    MOST_FORCED.set(lists);
}

/// Holds the relay from landing anything, or lets it go on, for a test
/// that needs flights landed in one batch: set under the line's lock,
/// under which the relay looks at it before it takes anything, and the
/// relay woken to look again.
#[cfg(test)]
pub fn hold_relay(held: bool) {
    let line = line();
    HELD.store(held, Ordering::SeqCst);
    drop(line);
    MOVED.notify_all();
}

/// Whether a test holds the relay from landing anything.
#[cfg(test)]
fn relay_held() -> bool {
    HELD.load(Ordering::SeqCst)
}

/// Whether a test holds the relay from landing anything: never outside
/// tests.
#[cfg(not(test))]
const fn relay_held() -> bool {
    false
}

/// `ranges` joined into `into`, which stays sorted and joined.
fn join(into: &mut Vec<(u64, u64)>, ranges: &[(u64, u64)]) {
    into.extend(ranges.iter().copied().filter(|&(from, to)| from < to));
    into.sort_unstable();
    into.dedup_by(|next, kept| {
        if next.0 <= kept.1 {
            kept.1 = kept.1.max(next.1);
            return true;
        }
        false
    });
}

/// Sends a submission into the line as a flight, the host's fence at
/// `value` behind it, `written` the title memory it may write, `lists` the
/// PC lists it ran, at least one counted, and `land` what lands it once
/// the card has run it. The relay and the helper start with the first.
/// The submitting side then waits for landings while the line is
/// [`crowded`], spec 03 3.7, counted as one of preparing's flight waits.
pub fn fly(value: u64, written: &[(u64, u64)], lists: usize, land: Land) {
    start();
    let values = land.values();
    let through = land.through();
    let written_through = land.copies();
    let copied = land.copied();
    let structure = land.structure();
    {
        let mut line = line();
        join(&mut line.written, written);
        line.lists += lists.max(1);
        line.structure = line.structure.saturating_add(structure);
        IN_FLIGHT.store(line.structure, Ordering::Relaxed);
        line.items.push_back(Item::Flight(Flown {
            value,
            land,
            written: written.to_vec(),
            lists: lists.max(1),
            values,
            through,
            copies: written_through,
            copied,
            structure,
        }));
    }
    COUNTS[0].fetch_add(1, Ordering::Relaxed);
    MOVED.notify_all();
}

/// Whether the line holds as many PC lists in the air as it lets fly,
/// `RAVANA_LATE_WAIT_LISTS`, or more: the submitting side then waits for
/// landings before it goes on, as the card runs that far behind. With
/// `RAVANA_CROWD_BY_CARD` the lists of flights the relay took to land are
/// no longer counted, as the card has run them.
pub fn crowded() -> bool {
    line().lists >= most_lists()
}

/// The PC lists of the flights in `items`.
fn lists_in(items: &VecDeque<Item>) -> usize {
    items
        .iter()
        .map(|item| match item {
            Item::Flight(flown) => flown.lists,
            Item::Signal(..) | Item::Present(..) => 0,
        })
        .sum()
}

/// The card's nanoseconds of ray-tracing structure work estimated for the
/// flights in the line and those being landed, as the line last noted it:
/// read without its lock, for a thread that asks often.
pub fn structure() -> u64 {
    IN_FLIGHT.load(Ordering::Relaxed)
}

/// The line's structure work in the air as it last changed, at a flight's
/// sending or a landing, for [`structure`].
static IN_FLIGHT: AtomicU64 = AtomicU64::new(0);

/// The most PC lists in the air, read once: `RAVANA_LATE_WAIT_LISTS`, 256
/// unless set, at least 1.
fn most_lists() -> usize {
    static MOST: OnceLock<usize> = OnceLock::new();
    #[cfg(test)]
    if MOST_FORCED.get() > 0 {
        return MOST_FORCED.get();
    }
    *MOST.get_or_init(|| usize::try_from(MOST_LISTS.or(256).max(1)).unwrap_or(256))
}

/// A queue's signal of the fence at `fence` to `value`, spec 03 3.9: with
/// anything in the line or being landed, it goes into the line behind it
/// and is set once that has landed. Whether it went in; if not, the
/// caller sets the fence now.
pub fn behind(fence: *const c_void, value: u64) -> bool {
    if !on() || RELAY.get() {
        return false;
    }
    let mut line = line();
    if line.items.is_empty() && !line.landing {
        return false;
    }
    line.items.push_back(Item::Signal(fence.addr(), value));
    drop(line);
    COUNTS[2].fetch_add(1, Ordering::Relaxed);
    MOVED.notify_all();
    true
}

/// Present ages since the last take. In order: summed microseconds,
/// presents, and the oldest in microseconds.
static AGES: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Counts the age of a present the title called at `called`, now that the
/// work before it has landed.
fn present_aged(called: Instant) {
    let age = u64::try_from(called.elapsed().as_micros()).unwrap_or(u64::MAX);
    AGES[0].fetch_add(age, Ordering::Relaxed);
    AGES[1].fetch_add(1, Ordering::Relaxed);
    AGES[2].fetch_max(age, Ordering::Relaxed);
}

/// Puts a present the title called at `called` into the line behind the
/// flights in it, so its age is counted as it lands. With nothing in the
/// line, on the relay, or with flights off, its age is counted now.
pub fn mark_present(called: Instant) {
    if !on() || RELAY.get() {
        present_aged(called);
        return;
    }
    let mut line = line();
    if line.items.is_empty() && !line.landing {
        drop(line);
        present_aged(called);
        return;
    }
    line.items.push_back(Item::Present(called));
    drop(line);
    MOVED.notify_all();
}

/// The present ages since the last take, taken: summed microseconds,
/// presents, and the oldest in microseconds.
pub fn take_present_ages() -> [u64; 3] {
    std::array::from_fn(|at| AGES[at].swap(0, Ordering::Relaxed))
}

/// Waits until everything in the line has landed, for a present or work
/// of ours run at once; nothing on the relay or with flights off. Whether
/// it waited.
pub fn drain() -> bool {
    drain_for(Why::Synchronous)
}

/// A present's wait for the line, spec 03 3.9 point 1: until everything
/// in it has landed, below stage 3; at stage 3 none, the present's list
/// going to the card behind the flights, which land as the card finishes
/// them. Whether it waited.
pub fn settle_for_present() -> bool {
    stage() < 3 && drain()
}

/// Waits until everything in the line has landed, for `why`; nothing on
/// the relay or with flights off. Whether it waited.
pub fn drain_for(why: Why) -> bool {
    settle(why, || true)
}

/// Waits for the line to land until `still` says no more or nothing is
/// left in it and the lander has done the rest of what landed, `still`
/// asked first and again each time the relay or the lander has done
/// something, spec 03 3.7 step 7's wait for landings: a submission goes on
/// once the flights it reaches have landed, those after them left in the
/// air. Before each wait a pass of the fed heap's lane owed and not begun
/// is made, as a flight's lists may wait on the card for it. Nothing on the
/// relay or with flights off. Whether it waited, counted for `why` with the
/// time.
pub fn settle(why: Why, still: impl Fn() -> bool) -> bool {
    debug_assert!(
        !crate::queue::line::holds_line(),
        "a wait for landings under the submission line's lock"
    );
    if !on() || RELAY.get() {
        return false;
    }
    let started = Instant::now();
    let mut waited = false;
    loop {
        let seen = {
            let line = line();
            if line.items.is_empty() && !line.landing && lander_idle() {
                break;
            }
            line.landings
        };
        if !still() {
            break;
        }
        waited = true;
        crate::memory::feed::settle_made();
        let mut line = line();
        while line.landings == seen && (!line.items.is_empty() || line.landing || !lander_idle()) {
            line = LANDED.wait(line).unwrap_or_else(PoisonError::into_inner);
        }
    }
    if waited {
        let [count, micros] = &WAITS[why.slot()];
        count.fetch_add(1, Ordering::Relaxed);
        micros.fetch_add(
            u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
    }
    waited
}

/// Whether nothing is in the line or being landed.
pub fn idle() -> bool {
    let line = line();
    line.items.is_empty() && !line.landing
}

/// Whether any of `ranges` of title memory touches what the flights in the
/// line, or being landed, may write: overlaps it, a range that only meets
/// another's end not touching it.
pub fn touches(ranges: &[(u64, u64)]) -> bool {
    touches_in(&line().written, ranges)
}

/// Counts, for a read wait about to begin, each kind of `reach`, a
/// submission's steps with the title memory each reaches, that touches
/// what the flights may write; nothing when none does.
pub fn count_read_waits(reach: &[(Reached, (u64, u64))]) {
    let touching = touching_in(&line().written, reach);
    for (count, touches) in READ_BY.iter().zip(touching) {
        if touches {
            count.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// For each kind of [`Reached`], in its order, whether some range of
/// `reach` of that kind touches `written`, sorted and joined.
fn touching_in(written: &[(u64, u64)], reach: &[(Reached, (u64, u64))]) -> [bool; 6] {
    Reached::ALL.map(|kind| {
        reach
            .iter()
            .any(|&(of, range)| of == kind && touches_in(written, &[range]))
    })
}

/// Whether any of `ranges` touches `written`, sorted and joined.
fn touches_in(written: &[(u64, u64)], ranges: &[(u64, u64)]) -> bool {
    ranges.iter().any(|&(from, to)| {
        let at = written.partition_point(|&(_, end)| end <= from);
        from < to && written.get(at).is_some_and(|&(start, _)| start < to)
    })
}

/// Whether the flights in the air, those being landed among them, meet
/// `wait` once they have landed, spec 03 3.9, unless
/// `RAVANA_MET_BY_FLIGHTS=0`: true when one writes the wait's place
/// exactly, at least as wide, a value that meets it, the first such in
/// order, counted; false when they cannot change its value; none when they
/// may, unknown, as while a batch whose shaders may write the place is
/// being landed. A wait found met lets
/// the work behind it go to the card behind the flight that meets it,
/// which is the order the wait asks for.
pub fn meets(wait: &ValueWait) -> Option<bool> {
    if !MET_BY_FLIGHTS.on() {
        return Some(false);
    }
    let line = line();
    if line.items.is_empty() && !line.landing {
        return Some(false);
    }
    let queued = line.items.iter().flat_map(|item| match item {
        Item::Flight(flown) => flown.values.as_slice(),
        Item::Signal(..) | Item::Present(..) => &[],
    });
    let found = met_in(&line.written, line.in_hand.iter().chain(queued), wait);
    drop(line);
    if found == Some(true) {
        COUNTS[5].fetch_add(1, Ordering::Relaxed);
    }
    found
}

/// Whether a landing still to come may meet `wait`, for the line's gaps
/// and the waits it passes: flights in the line or being landed write its
/// place with a value that meets it, or may write it, their shaders or a
/// value not known before they land. That holds with
/// `RAVANA_MET_BY_FLIGHTS=0` too, where a wait a flight's value meets
/// stands until the flight has landed. Not counted as a wait met.
pub fn waits_for_landing(wait: &ValueWait) -> bool {
    let line = line();
    if line.items.is_empty() && !line.landing {
        return false;
    }
    let queued = line.items.iter().flat_map(|item| match item {
        Item::Flight(flown) => flown.values.as_slice(),
        Item::Signal(..) | Item::Present(..) => &[],
    });
    met_in(&line.written, line.in_hand.iter().chain(queued), wait) != Some(false)
}

/// Whether a landing still to come may set the title fence at `fence` to
/// `value` or past it: a signal of that fence to such a value waits in
/// the line behind flights, or a batch is being landed, whose signals are
/// out of the line until they are set.
pub fn signals_reach(fence: *const c_void, value: u64) -> bool {
    let line = line();
    line.landing
        || line
            .items
            .iter()
            .any(|item| matches!(item, Item::Signal(at, to) if *at == fence.addr() && *to >= value))
}

/// The value of the host's fence behind the first flight in the line
/// whose landing meets `wait` exactly, 0 where one being landed does, as
/// the card has run those; none where none does, `RAVANA_MET_BY_FLIGHTS=0`
/// among them: the flight work let past the wait goes behind.
pub fn meeting(wait: &ValueWait) -> Option<u64> {
    if !MET_BY_FLIGHTS.on() {
        return None;
    }
    let line = line();
    if met_in(&[], line.in_hand.iter(), wait) == Some(true) {
        return Some(0);
    }
    line.items.iter().find_map(|item| match item {
        Item::Flight(flown) if met_in(&[], flown.values.iter(), wait) == Some(true) => {
            Some(flown.value)
        }
        _ => None,
    })
}

/// What the flights in the line and those being landed write, taken at
/// once, for spec 03's steps on the card: the title memory their shaders
/// may write, the copies they write it through and the values behind them.
#[derive(Debug, Default)]
pub struct Writers {
    /// The title memory their shaders may write: sorted, joined.
    written: Vec<(u64, u64)>,
    /// Each copy written through, by serial, with its ranges joined.
    through: Vec<Through>,
    /// The copies written through, each once.
    copies: Vec<Arc<Copy>>,
    /// The title memory the values behind them write: sorted, joined.
    values: Vec<(u64, u64)>,
}

/// Steps refused as two copies were written through, the first few told.
static TWO_TOLD: AtomicU64 = AtomicU64::new(0);

/// The steps refused for two copies that are told with the copies.
const TWO_TOLD_MOST: u64 = 8;

impl Writers {
    /// What `through` and `values` write, `written` by shaders, sorted
    /// and joined, with the `copies` written through, each kept once.
    fn of(
        written: Vec<(u64, u64)>,
        (mut through, mut copies): (Vec<Through>, Vec<Arc<Copy>>),
        values: impl Iterator<Item = (u64, u64)>,
    ) -> Self {
        copies.sort_unstable_by_key(|copy| copy.serial());
        copies.dedup_by_key(|copy| copy.serial());
        through.sort_unstable();
        through.dedup_by(|next, kept| {
            if next.0 == kept.0 && next.1.0 <= kept.1.1 {
                kept.1.1 = kept.1.1.max(next.1.1);
                return true;
            }
            false
        });
        let mut joined = Vec::new();
        join(&mut joined, &values.collect::<Vec<_>>());
        Self {
            written,
            through,
            copies,
            values: joined,
        }
    }

    /// The copy of serial `serial` the flights write through, when it is
    /// one.
    pub fn copy(&self, serial: u64) -> Option<&Arc<Copy>> {
        self.copies
            .binary_search_by_key(&serial, |copy| copy.serial())
            .ok()
            .and_then(|at| self.copies.get(at))
    }

    /// The copy of serial `serial` as a refusal tells it: its title range,
    /// what it is, and the buffer shaders write it in.
    fn told(&self, serial: u64) -> String {
        self.copy(serial).map_or_else(
            || format!("copy {serial}, gone"),
            |copy| {
                let (start, length) = copy.range();
                let kind = if copy.is_window() {
                    "a window"
                } else {
                    "a buffer object's copy"
                };
                let side = if copy.card().is_some() {
                    "with a card side"
                } else {
                    "in the PC's memory"
                };
                format!("copy {serial}, {kind} of {start:#x}+{length:#x}, {side}")
            },
        )
    }

    /// Whether the flights' shaders may write any of `[from, to)`.
    pub fn touches(&self, from: u64, to: u64) -> bool {
        touches_in(&self.written, &[(from, to)])
    }

    /// The copy, by serial, the flights write `[from, to)` through: none
    /// when none writes there.
    ///
    /// # Errors
    ///
    /// Why its bytes are not on one copy's card side once the flights have
    /// run: they write it through two copies, or a value behind a flight
    /// is written there, which reaches title memory alone as it lands.
    pub fn holder(&self, from: u64, to: u64) -> Result<Option<u64>, &'static str> {
        let runs = self.runs(from, to)?;
        match runs.first() {
            None => Ok(None),
            Some(&(serial, ..)) if runs.iter().all(|&(other, ..)| other == serial) => {
                Ok(Some(serial))
            }
            Some(_) => Err("flights write it through two copies"),
        }
    }

    /// The runs of `[from, to)` the flights write, each cut to it, in
    /// address order, with the serial of the copy each is written through,
    /// runs of one copy that meet joined.
    ///
    /// # Errors
    ///
    /// Why their bytes are not on the copies once the flights have run: a
    /// value behind a flight is written there, which reaches title memory
    /// alone as it lands, or the flights write a byte through two copies,
    /// the first few of which are told with both copies.
    pub fn runs(&self, from: u64, to: u64) -> Result<Vec<(u64, u64, u64)>, &'static str> {
        if touches_in(&self.values, &[(from, to)]) {
            return Err("a value behind a flight is written there");
        }
        let mut met: Vec<(u64, u64, u64)> = self
            .through
            .iter()
            .filter(|&&(_, (low, high))| low < to && from < high)
            .map(|&(serial, (low, high))| (serial, low.max(from), high.min(to)))
            .collect();
        met.sort_unstable_by_key(|&(_, low, _)| low);
        let mut runs: Vec<(u64, u64, u64)> = Vec::with_capacity(met.len());
        for (serial, low, high) in met {
            match runs.last_mut() {
                Some(last) if last.0 == serial && low <= last.2 => last.2 = last.2.max(high),
                Some(last) if low < last.2 => {
                    if TWO_TOLD.fetch_add(1, Ordering::Relaxed) < TWO_TOLD_MOST {
                        tracing::info!(target: "d3d12", from = format_args!("{from:#x}"), to = format_args!("{to:#x}"), first = %self.told(last.0), second = %self.told(serial), "a step on the card refused: the flights write a byte of what it reaches through two copies");
                    }
                    return Err("flights write a byte through two copies");
                }
                _ => runs.push((serial, low, high)),
            }
        }
        Ok(runs)
    }
}

/// Whether a refresh of `refreshes`, each copy by serial with the title
/// range it brings up, would take the title's bytes where a title copy
/// done on the card by a flight in the air or being landed writes through
/// another copy: title memory holds that copy's bytes only once the flight
/// has landed, where the processor's copy had put them there at once.
pub fn refreshes_meet_card_copies(refreshes: &[Through]) -> bool {
    if refreshes.is_empty() {
        return false;
    }
    let line = line();
    let queued = line.items.iter().flat_map(|item| match item {
        Item::Flight(flown) => flown.copied.as_slice(),
        Item::Signal(..) | Item::Present(..) => &[],
    });
    line.in_hand_copied
        .iter()
        .chain(queued)
        .any(|&(serial, (low, high))| {
            refreshes
                .iter()
                .any(|&(other, (from, to))| other != serial && from < high && low < to)
        })
}

/// What the flights in the line and those being landed write, at once.
pub fn writers() -> Writers {
    let line = line();
    let flown = line.items.iter().filter_map(|item| match item {
        Item::Flight(flown) => Some(flown),
        Item::Signal(..) | Item::Present(..) => None,
    });
    let mut through = line.in_hand_through.clone();
    let mut copies = line.in_hand_copies.clone();
    let mut values: Vec<&Deferred> = line.in_hand.iter().collect();
    for flown in flown {
        through.extend_from_slice(&flown.through);
        copies.extend(flown.copies.iter().cloned());
        values.extend(&flown.values);
    }
    let values = values.into_iter().map(|write| {
        let at = write.address as u64;
        (at, at.saturating_add(write.bytes as u64))
    });
    Writers::of(line.written.clone(), (through, copies), values)
}

/// Whether `values`, written in order once flights have landed, meet
/// `wait`, the flights' shaders writing `written`, spec 03 3.9: true at
/// the first that writes the wait's place exactly, at least as wide, a
/// value that meets it; none, unknown, when another overlaps the place or
/// the shaders may write it; else false.
fn met_in<'a>(
    written: &[(u64, u64)],
    values: impl Iterator<Item = &'a Deferred>,
    wait: &ValueWait,
) -> Option<bool> {
    let width = if wait.wide { 8 } else { 4 };
    let place = (wait.address, wait.address.saturating_add(width));
    let mut unsure = touches_in(written, &[place]);
    let low = |value: u64| {
        if wait.wide {
            value
        } else {
            value & u64::from(u32::MAX)
        }
    };
    for write in values {
        let from = u64::try_from(write.address).unwrap_or(u64::MAX);
        let to = from.saturating_add(u64::try_from(write.bytes).unwrap_or(0));
        if to <= place.0 || from >= place.1 {
            continue;
        }
        let exact = from == place.0 && to >= place.1;
        match write.written {
            Written::Plain(value)
                if exact && compares(low(value), wait.compare, low(wait.reference)) =>
            {
                return Some(true);
            }
            _ => unsure = true,
        }
    }
    if unsure { None } else { Some(false) }
}

/// Notes that levels' slots are due to be made again; the submitting side
/// makes them before its next preparing.
pub fn levels_due() {
    LEVELS_DUE.store(1, Ordering::Release);
}

/// Whether levels' slots were due, the note taken.
pub fn take_levels_due() -> bool {
    LEVELS_DUE.swap(0, Ordering::AcqRel) != 0
}

/// Starts the relay and the helper, once.
fn start() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let relay = std::thread::Builder::new()
            .name(String::from("ravana-relay"))
            .spawn(relay);
        if let Err(error) = relay {
            crate::failure::fail(&format!("no thread to land flights: {error}"));
        }
        let helper = std::thread::Builder::new()
            .name(String::from("ravana-late-wait"))
            .spawn(helper);
        if let Err(error) = helper {
            crate::failure::fail(&format!("no thread to release what queues hold behind flights: {error}"));
        }
        let lander = std::thread::Builder::new()
            .name(String::from("ravana-lander"))
            .spawn(lander);
        if let Err(error) = lander {
            crate::failure::fail(&format!("no thread to recycle the lists of landed flights: {error}"));
        }
        crate::output::meter::add_speaker(speak);
        tracing::info!(target: "d3d12", "submissions go to the card without a wait each, landed by a thread of their own (RAVANA_LATE_WAIT)");
    });
}

/// The relay's life, spec 03 3.10: everything ahead of the first flight
/// the card has not run is taken out of the line and landed in order, the
/// flights first done, then the signals behind them set; with nothing to
/// land it waits for the card on an event of its own, and while a test
/// holds it, it takes nothing.
fn relay() {
    RELAY.set(true);
    ravana_watch::place_helper();
    crate::queue::line::never_drain_here();
    let Some(host) = crate::host::made() else {
        return;
    };
    let Ok(event) = crate::residency::Event::new() else {
        crate::failure::fail("no event for the thread that lands flights");
    };
    loop {
        let next = {
            let mut line = line();
            loop {
                if line.items.is_empty() || relay_held() {
                    line = MOVED.wait(line).unwrap_or_else(PoisonError::into_inner);
                    continue;
                }
                let finished = host.finished();
                let ready = landable(&line.items, finished);
                if ready == 0 {
                    let value = match line.items.front() {
                        Some(Item::Flight(flown)) => flown.value,
                        _ => finished,
                    };
                    break Err(value);
                }
                line.landing = true;
                let taken = line.items.drain(..ready).collect::<Vec<Item>>();
                if crate::queue::jobs::gaps_on()
                    && !line
                        .items
                        .iter()
                        .any(|item| matches!(item, Item::Flight(_)))
                {
                    crate::queue::jobs::card_idle();
                }
                if CROWD_BY_CARD.on() {
                    line.lists = lists_in(&line.items);
                    line.landings = line.landings.wrapping_add(1);
                    LANDED.notify_all();
                }
                line.in_hand = taken
                    .iter()
                    .flat_map(|item| match item {
                        Item::Flight(flown) => flown.values.as_slice(),
                        Item::Signal(..) | Item::Present(..) => &[],
                    })
                    .copied()
                    .collect();
                line.in_hand_through = taken
                    .iter()
                    .flat_map(|item| match item {
                        Item::Flight(flown) => flown.through.as_slice(),
                        Item::Signal(..) | Item::Present(..) => &[],
                    })
                    .copied()
                    .collect();
                line.in_hand_copies = taken
                    .iter()
                    .flat_map(|item| match item {
                        Item::Flight(flown) => flown.copies.as_slice(),
                        Item::Signal(..) | Item::Present(..) => &[],
                    })
                    .cloned()
                    .collect();
                line.in_hand_copied = taken
                    .iter()
                    .flat_map(|item| match item {
                        Item::Flight(flown) => flown.copied.as_slice(),
                        Item::Signal(..) | Item::Present(..) => &[],
                    })
                    .copied()
                    .collect();
                break Ok(taken);
            }
        };
        let started = Instant::now();
        let slot = match next {
            Ok(items) => {
                land(host, items, started);
                3
            }
            Err(value) => {
                if !host.wait_for(value, &event) {
                    std::thread::sleep(Duration::from_millis(1));
                }
                4
            }
        };
        COUNTS[slot].fetch_add(
            u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
        if slot == 4 {
            crate::output::frame_records::add(
                crate::output::frame_records::Event::Card,
                started.elapsed(),
            );
        }
    }
}

/// How many of `items`, from the front, may land with the card's fence at
/// `finished`, spec 03 3.10: everything ahead of the first flight the card
/// has not run, so what is queued behind that flight waits too.
fn landable(items: &VecDeque<Item>, finished: u64) -> usize {
    items
        .iter()
        .position(|item| matches!(item, Item::Flight(flown) if flown.value > finished))
        .unwrap_or(items.len())
}

/// Sets the title fence at `fence` to `value` as its signal lands, the lag
/// since the relay took it at `taken` counted.
fn signal_landed(fence: usize, value: u64, taken: Instant) {
    unsafe { crate::fence::set_now(std::ptr::with_exposed_provenance(fence), value) };
    let lag = u64::try_from(taken.elapsed().as_micros()).unwrap_or(u64::MAX);
    COUNTS[7].fetch_add(lag, Ordering::Relaxed);
    COUNTS[8].fetch_add(1, Ordering::Relaxed);
    COUNTS[9].fetch_max(lag, Ordering::Relaxed);
}

/// Lands `items` taken out of the line at `taken`, spec 03 3.10's batch:
/// what the shaders of all its flights wrote compared, fetched together and
/// merged, before anything else, with `RAVANA_SLOTS_AT_TAKE` the flights'
/// scratch slots given back while the fetch runs on the copy queue; then in
/// order what title memory shows of each flight landed, with the rest of
/// its landing unless the lander takes that, and each signal set, how long
/// after `taken` counted; then what the lists of the flights left to the
/// lander held only while they could run let go, their scratch slots given
/// back in one step a heap for the whole batch, timed; then the line's
/// written memory made again of what is left, the waiters told, and the
/// line woken, by the relay itself with `RAVANA_RELAY_WAKES` where its lock
/// is free, else by the helper poked; and last, with `RAVANA_LANDER=1`, the
/// rest of each flight's landing handed to the lander.
fn land(host: &Host, mut items: Vec<Item>, taken: Instant) {
    if host.removed().is_some() {
        crate::failure::fail("flights on the card");
    }
    let plans: Vec<crate::memory::back::Plan> = items
        .iter_mut()
        .filter_map(|item| match item {
            Item::Flight(flown) => flown.land.plan(),
            Item::Signal(..) | Item::Present(..) => None,
        })
        .collect();
    if !plans.is_empty() {
        let bringing_back = Instant::now();
        let at_take = slots_at_take();
        let mut meanwhile = |copying: &dyn Fn() -> bool| {
            if at_take {
                hand_back_while(&mut items, copying);
            }
        };
        crate::memory::back::after_all(host, plans, &mut meanwhile);
        crate::output::costs::add(
            crate::output::costs::Cost::CopyBack,
            bringing_back.elapsed(),
            0,
        );
    }
    let lander = lander_on();
    let mut rest = Vec::new();
    for item in items {
        match item {
            Item::Flight(mut flown) => {
                let showing = Instant::now();
                flown.land.land_memory(host);
                COUNTS[10].fetch_add(
                    u64::try_from(showing.elapsed().as_micros()).unwrap_or(u64::MAX),
                    Ordering::Relaxed,
                );
                if lander {
                    rest.push(flown.land);
                } else {
                    let mut returns = SlotReturns::default();
                    flown.land.ran(&mut returns);
                    returns.give_back();
                    flown.land.land(host);
                }
                COUNTS[1].fetch_add(1, Ordering::Relaxed);
                crate::failure::note_landed(1);
            }
            Item::Present(called) => present_aged(called),
            Item::Signal(fence, value) => signal_landed(fence, value, taken),
        }
    }
    let letting_go = Instant::now();
    let mut returns = SlotReturns::default();
    for landing in &mut rest {
        landing.ran(&mut returns);
    }
    returns.give_back();
    COUNTS[11].fetch_add(
        u64::try_from(letting_go.elapsed().as_micros()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    {
        let mut line = line();
        LANDER_PENDING.fetch_add(
            u64::try_from(rest.len()).unwrap_or(u64::MAX),
            Ordering::AcqRel,
        );
        line.landing = false;
        line.landings = line.landings.wrapping_add(1);
        line.in_hand.clear();
        line.in_hand_through.clear();
        line.in_hand_copies.clear();
        line.in_hand_copied.clear();
        let mut written = Vec::new();
        let mut structure = 0_u64;
        for item in &line.items {
            if let Item::Flight(flown) = item {
                join(&mut written, &flown.written);
                structure = structure.saturating_add(flown.structure);
            }
        }
        line.written = written;
        line.lists = lists_in(&line.items);
        line.structure = structure;
        IN_FLIGHT.store(structure, Ordering::Relaxed);
    }
    LANDED.notify_all();
    wake_after_landing();
    if !rest.is_empty() {
        TO_LAND
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .append(&mut rest);
        TO_LAND_MOVED.notify_one();
    }
}

/// Hands the scratch slots of the flights among `items` back, in order,
/// while `copying` says their batch's fetch is still on the copy queue,
/// as [`hand_back_each`] does, timed with the relay's letting go and
/// counted; the flights the copy left no time for hand theirs back where
/// they did before, and those handed here then find none.
fn hand_back_while(items: &mut [Item], copying: &dyn Fn() -> bool) {
    let letting_go = Instant::now();
    let handed = hand_back_each(items, copying, SlotReturns::give_back);
    if handed == 0 {
        return;
    }
    COUNTS[11].fetch_add(
        u64::try_from(letting_go.elapsed().as_micros()).unwrap_or(u64::MAX),
        Ordering::Relaxed,
    );
    AT_TAKE.fetch_add(handed, Ordering::Relaxed);
}

/// Hands the scratch slots of the flights among `items` back, in order,
/// `copying` asked before each: each flight's go to `give_back`, one step
/// a heap, as soon as its lists have handed them, so once the copy has
/// ended no more than one flight's handing back and giving back is left
/// to finish; how many flights handed theirs.
fn hand_back_each(
    items: &mut [Item],
    copying: &dyn Fn() -> bool,
    mut give_back: impl FnMut(SlotReturns),
) -> u64 {
    let mut handed = 0_u64;
    for item in items.iter_mut() {
        let Item::Flight(flown) = item else {
            continue;
        };
        if !copying() {
            break;
        }
        let mut returns = SlotReturns::default();
        flown.land.ran(&mut returns);
        give_back(returns);
        handed += 1;
    }
    handed
}

/// Wakes the line after a landing: with `RAVANA_RELAY_WAKES`, on the relay
/// where the line's lock is free, counted, the helper poked only where it
/// is held, counted, or where the title's queues hold work themselves;
/// otherwise every wake goes to the helper.
fn wake_after_landing() {
    let woken = || {
        let free = crate::queue::jobs::try_wake();
        WAKES[usize::from(!free)].fetch_add(1, Ordering::Relaxed);
        free
    };
    if helper_needed(RELAY_WAKES.on(), woken, crate::queue::fallback::holding) {
        *POKED.lock().unwrap_or_else(PoisonError::into_inner) = true;
        POKE.notify_one();
    }
}

/// Whether the helper is poked after a landing: always unless the relay
/// `wakes` the line itself; where it does, when `woken`, its own try, found
/// the line's lock held, or the title's queues hold work themselves,
/// `holding`, which only a release lets go.
fn helper_needed(
    wakes: bool,
    woken: impl FnOnce() -> bool,
    holding: impl FnOnce() -> bool,
) -> bool {
    !(wakes && woken()) || holding()
}

/// The lander's life: the rest of each landing the relay hands it, in the
/// order they landed, its lists recycled and what it holds let go, away
/// from the relay, so that no signal stands behind it; once a batch is
/// done the waiters are told, as a wait for the whole line or for what
/// lists give back at their reset waits for it too.
fn lander() {
    RELAY.set(true);
    ravana_watch::place_helper();
    let Some(host) = crate::host::made() else {
        return;
    };
    loop {
        let landings = {
            let mut waiting = TO_LAND.lock().unwrap_or_else(PoisonError::into_inner);
            while waiting.is_empty() {
                waiting = TO_LAND_MOVED
                    .wait(waiting)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            std::mem::take(&mut *waiting)
        };
        let started = Instant::now();
        let count = u64::try_from(landings.len()).unwrap_or(u64::MAX);
        for landing in landings {
            landing.land(host);
        }
        COUNTS[6].fetch_add(
            u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
        LANDER_PENDING.fetch_sub(count, Ordering::AcqRel);
        {
            let mut line = line();
            line.landings = line.landings.wrapping_add(1);
        }
        LANDED.notify_all();
    }
}

/// The helper's life: each time the relay has landed something, what the
/// queues hold is released, as values flights wrote may meet their waits.
fn helper() {
    ravana_watch::place_helper();
    loop {
        {
            let mut poked = POKED.lock().unwrap_or_else(PoisonError::into_inner);
            while !*poked {
                poked = POKE.wait(poked).unwrap_or_else(PoisonError::into_inner);
            }
            *poked = false;
        }
        crate::queue::fallback::release(false);
    }
}

/// Says once a meter second, when anything flew, what the flights did a
/// frame: sent, landed, waits for the line and their milliseconds, signals
/// set behind flights, queue waits found met by flights, the waits by
/// reason with their milliseconds, the relay's milliseconds landing and
/// waiting for the card, the lander's milliseconds and the landings it has
/// yet to do, the relay's milliseconds landing what title memory shows of
/// its flights and letting go of what their lists held only while they
/// could run, the milliseconds from the relay taking a batch to a signal of
/// it set, on average and at the longest, the wakes of the line the relay
/// did itself and those it left to the helper as the line's lock was held,
/// the flights whose scratch slots came back while their batch's fetch ran,
/// and the merges under flights' writes; the relay's landing, the lag to a
/// signal, the waits with the most lists in the air, the sweep's waits and
/// the objects let go and not dropped yet handed to Ravana's panels too
/// while one shows.
fn speak(frames: u64, _long: bool) {
    let [
        sent,
        landed,
        behind,
        landing,
        idle,
        met,
        recycling,
        lag,
        lagged,
        longest,
        shown,
        letting_go,
    ] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let [relay_wakes, helper_wakes] = WAKES
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let at_take = AT_TAKE.swap(0, Ordering::Relaxed);
    let waits = WAITS.each_ref().map(|[count, micros]| {
        (
            count.swap(0, Ordering::Relaxed),
            micros.swap(0, Ordering::Relaxed),
        )
    });
    if sent + landed == 0 {
        return;
    }
    let per = |count: u64| format!("{:.1}", per_frame(count, frames));
    let millis = |micros: u64| format!("{:.1}", per_frame(micros, frames) / 1000.0);
    let (all, waited) = waits
        .iter()
        .fold((0, 0), |(all, waited), &(count, micros)| {
            (all + count, waited + micros)
        });
    let reasons = Why::ALL
        .iter()
        .zip(waits)
        .filter(|&(_, (count, _))| count > 0)
        .map(|(why, (count, micros))| {
            format!("{} {} for {} ms", why.word(), per(count), millis(micros))
        })
        .collect::<Vec<String>>()
        .join(", ");
    let read_by = Reached::ALL
        .iter()
        .zip(
            READ_BY
                .each_ref()
                .map(|count| count.swap(0, Ordering::Relaxed)),
        )
        .filter(|&(_, count)| count > 0)
        .map(|(kind, count)| format!("{} {}", kind.word(), per(count)))
        .collect::<Vec<String>>()
        .join(", ");
    let [pages, runs, bytes, unwatched, silent, alone, over] = crate::memory::copy::under_tally();
    let refused = format!(
        "not watched {}, log silent {}, no card side {}, budget {}",
        per(unwatched),
        per(silent),
        per(alone),
        per(over)
    );
    let signal_lag = format!("{:.2}", per_frame(lag, lagged) / 1000.0);
    let signal_lag_longest = format!("{:.2}", per_frame(longest, 1) / 1000.0);
    let crowded = waits.get(Why::Most.slot()).map_or(0, |&(_, micros)| micros);
    let swept = waits
        .get(Why::Sweep.slot())
        .map_or(0, |&(_, micros)| micros);
    crate::output::overlay::relay_second(
        per_frame(landing, frames) / 1000.0,
        per_frame(lag, lagged) / 1000.0,
        per_frame(crowded, frames) / 1000.0,
        per_frame(swept, frames) / 1000.0,
        per_frame(crate::resource::release::counts().0, 1),
    );
    tracing::info!(target: "host", sent = per(sent), landed = per(landed), waits = per(all), waited_ms = millis(waited), signals_behind = per(behind), met_by_flights = per(met), reasons, read_by, relay_landing_ms = millis(landing), relay_waiting_ms = millis(idle), lander_ms = millis(recycling), relay_memory_ms = millis(shown), relay_slots_ms = millis(letting_go), lander_behind = LANDER_PENDING.load(Ordering::Relaxed), signal_lag_ms = signal_lag, signal_lag_longest_ms = signal_lag_longest, relay_wakes = per(relay_wakes), helper_wakes = per(helper_wakes), slots_at_take = per(at_take), under_pages = per(pages), under_runs = per(runs), under_kib = format!("{:.1}", per_frame(bytes, frames) / 1024.0), under_refused = refused, "flights per frame");
}

/// `count` a frame of `frames` frames.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn per_frame(count: u64, frames: u64) -> f64 {
    count as f64 / frames.max(1) as f64
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use super::{
        Item, Lands, RUN_STAGE, Reached, UNSET, Writers, hand_back_each, helper_needed, join,
        landable, met_in, stage_of, touching_in,
    };
    use crate::host::Host;
    use crate::list::handoff::{Turn, settle_due, settle_every, sweep_turn};
    use crate::list::host::Deferred;
    use crate::list::wait::ValueWait;
    use crate::queue::values::Written;

    /// A flight's landing held in what it lands until a test opens its
    /// gate, noting that it began: (began, open) with their bell.
    struct Gated(std::sync::Arc<(std::sync::Mutex<(bool, bool)>, std::sync::Condvar)>);

    impl Lands for Gated {
        /// No plan.
        fn plan(&mut self) -> Option<crate::memory::back::Plan> {
            None
        }

        /// Notes that it began, then waits until the gate opens.
        fn land_memory(&mut self, _host: &Host) {
            let (state, bell) = &*self.0;
            let mut state = state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.0 = true;
            bell.notify_all();
            while !state.1 {
                state = bell
                    .wait(state)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }

        /// Nothing left to land.
        fn land(self: Box<Self>, _host: &Host) {}
    }

    /// On the card with flights on for this thread and the most lists in
    /// the air set to 2: a flight of three lists the card has run, its
    /// landing held while it lands, no longer crowds the line once the
    /// relay has taken it, as the card is done with it; once its gate
    /// opens it lands and the line is idle.
    #[test]
    fn flights_being_landed_leave_the_card_room() {
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(host) = crate::host::host() else {
            return;
        };
        super::force(true);
        super::force_most(2);
        super::drain();
        let gate = std::sync::Arc::new((
            std::sync::Mutex::new((false, false)),
            std::sync::Condvar::new(),
        ));
        super::fly(
            host.finished(),
            &[],
            3,
            Box::new(Gated(std::sync::Arc::clone(&gate))),
        );
        let began = {
            let (state, bell) = &*gate;
            let start = std::time::Instant::now();
            let mut state = state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while !state.0 && start.elapsed() < std::time::Duration::from_secs(10) {
                state = bell
                    .wait_timeout(state, std::time::Duration::from_millis(100))
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0;
            }
            state.0
        };
        let crowded = super::crowded();
        {
            let (state, bell) = &*gate;
            state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .1 = true;
            bell.notify_all();
        }
        super::drain();
        let idle = super::idle();
        super::force_most(0);
        super::force(false);
        assert!(began, "the relay never took the flight");
        assert!(
            !crowded,
            "a flight the card has run crowded the line while it landed"
        );
        assert!(idle);
    }

    /// On the card with flights on for this thread: while a batch whose
    /// shaders may write a wait's place is being landed, out of the line
    /// with its landing held, the flights may still meet the wait, so their
    /// answer is unknown and the wait one only a landing can meet, and a
    /// landing may still set any fence; once the batch has landed they
    /// cannot change the wait's value and no landing is to come.
    #[test]
    fn a_batch_being_landed_may_still_meet_waits() {
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(host) = crate::host::host() else {
            return;
        };
        super::force(true);
        super::drain();
        let place = Box::new(0_u64);
        let address =
            u64::try_from(std::ptr::from_ref(place.as_ref()).expose_provenance()).unwrap_or(0);
        let wait = equal(address, 5, true);
        let gate = std::sync::Arc::new((
            std::sync::Mutex::new((false, false)),
            std::sync::Condvar::new(),
        ));
        super::fly(
            host.finished(),
            &[(address, address + 8)],
            1,
            Box::new(Gated(std::sync::Arc::clone(&gate))),
        );
        let began = {
            let (state, bell) = &*gate;
            let start = std::time::Instant::now();
            let mut state = state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while !state.0 && start.elapsed() < std::time::Duration::from_secs(10) {
                state = bell
                    .wait_timeout(state, std::time::Duration::from_millis(100))
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .0;
            }
            state.0
        };
        let answers = || {
            (
                super::meets(&wait),
                super::waits_for_landing(&wait),
                super::signals_reach(std::ptr::null(), 1),
            )
        };
        let landing = answers();
        {
            let (state, bell) = &*gate;
            state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .1 = true;
            bell.notify_all();
        }
        super::drain();
        let landed = answers();
        super::force(false);
        assert!(began, "the relay never took the flight");
        assert_eq!(landing, (None, true, true));
        assert_eq!(landed, (Some(false), false, false));
        assert_eq!(*place, 0);
    }

    /// On the card with flights on for this thread: a title fence's signal
    /// queued behind a flight the card has not run reaches its fence up to
    /// its own value, and no other fence, until the flight has landed and
    /// the fence holds the value.
    #[test]
    fn signals_queued_behind_flights_reach_their_fence() {
        use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, ID3D12Fence};
        use windows::core::Interface;
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(host) = crate::host::host() else {
            return;
        };
        super::force(true);
        super::drain();
        let mut fence = std::ptr::null_mut();
        let id = ID3D12Fence::IID;
        let made = unsafe {
            crate::fence::create(std::ptr::null_mut(), 1, 0, &raw const id, &raw mut fence)
        };
        assert_eq!(made, crate::object::S_OK);
        let blocker: ID3D12Fence =
            unsafe { host.device().CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
        crate::list::send::wait_sent();
        unsafe { host.queue().Wait(&blocker, 1) }.unwrap();
        let value = host.signal_next().unwrap();
        super::fly(value, &[], 1, Box::new(Nothing));
        let queued = super::behind(fence, 3);
        let reach = [
            super::signals_reach(fence, 3),
            super::signals_reach(fence, 4),
            super::signals_reach(std::ptr::null(), 1),
        ];
        unsafe { blocker.Signal(1) }.unwrap();
        super::drain();
        let set = unsafe { crate::fence::value(fence) };
        let after = super::signals_reach(fence, 3);
        unsafe { crate::fence::let_go(fence) };
        super::force(false);
        assert!(queued, "the signal did not go behind the flight");
        assert_eq!(reach, [true, false, false]);
        assert_eq!((set, after), (3, false));
    }

    /// A flight's landing that does nothing, for the line's order alone.
    struct Nothing;

    impl Lands for Nothing {
        /// No plan.
        fn plan(&mut self) -> Option<crate::memory::back::Plan> {
            None
        }

        /// Nothing to land.
        fn land(self: Box<Self>, _host: &Host) {}
    }

    /// What a test notes, in order.
    type Notes = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

    /// Adds `what` to `notes`.
    fn note(notes: &Notes, what: String) {
        notes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(what);
    }

    /// A flight's landing that notes, by its number, when its lists hand
    /// back their slots.
    struct Handing(usize, Notes);

    impl Lands for Handing {
        /// No plan.
        fn plan(&mut self) -> Option<crate::memory::back::Plan> {
            None
        }

        /// Notes that its lists handed back their slots.
        fn ran(&mut self, _returns: &mut crate::list::host::SlotReturns) {
            note(&self.1, format!("ran {}", self.0));
        }

        /// Nothing left to land.
        fn land(self: Box<Self>, _host: &Host) {}
    }

    /// A flight numbered `number` whose landing notes into `notes`.
    fn handing(number: usize, notes: &Notes) -> Item {
        Item::Flight(super::Flown {
            value: 1,
            land: Box::new(Handing(number, std::sync::Arc::clone(notes))),
            written: Vec::new(),
            lists: 1,
            values: Vec::new(),
            through: Vec::new(),
            copies: Vec::new(),
            copied: Vec::new(),
            structure: 0,
        })
    }

    /// While a batch's fetch runs, each flight's slots go back as soon as
    /// its lists have handed them, before the copy is asked about the
    /// next: with the copy ending after two asks, of [flight 0, signal,
    /// flight 1, flight 2] the first two hand theirs and give them back one
    /// after the other, the third is left for later, and nothing is given
    /// back once the copy has said it ended.
    #[test]
    fn slots_go_back_flight_by_flight_while_the_copy_runs() {
        let notes = Notes::default();
        let mut items = [
            handing(0, &notes),
            Item::Signal(0, 1),
            handing(1, &notes),
            handing(2, &notes),
        ];
        let asks = std::cell::Cell::new(0);
        let copying = || {
            note(&notes, String::from("asked"));
            asks.set(asks.get() + 1);
            asks.get() <= 2
        };
        let handed = hand_back_each(&mut items, &copying, |_| {
            note(&notes, String::from("given"));
        });
        assert_eq!(handed, 2);
        let order = notes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert_eq!(
            order,
            [
                "asked", "ran 0", "given", "asked", "ran 1", "given", "asked"
            ]
        );
    }

    /// A line of our own: `F` and a fence value for a flight, `W` for a
    /// signal to set behind the flights before it.
    fn line_of(items: &[(char, u64)]) -> VecDeque<Item> {
        items
            .iter()
            .map(|&(kind, value)| {
                if kind == 'F' {
                    Item::Flight(super::Flown {
                        value,
                        land: Box::new(Nothing),
                        written: Vec::new(),
                        lists: 1,
                        values: Vec::new(),
                        through: Vec::new(),
                        copies: Vec::new(),
                        copied: Vec::new(),
                        structure: 0,
                    })
                } else {
                    Item::Signal(0, value)
                }
            })
            .collect()
    }

    /// Spec 03 case 1 with values of our own: landing stops at the first
    /// flight the card has not run, items behind it waiting too. Of
    /// [flight 5, signal, signal, flight 6, signal], none lands at 4, three
    /// at 5, all at 6 and 7; an empty line lands nothing; two signals alone
    /// land at 0; [signal, flight 9, signal] lands the first at 8; the tail
    /// [flight 6, signal] lands nothing at 5 and both at 6.
    #[test]
    fn landing_stops_at_the_first_flight_not_run() {
        let line = line_of(&[('F', 5), ('W', 0), ('W', 0), ('F', 6), ('W', 0)]);
        let landed: Vec<usize> = [4, 5, 6, 7].iter().map(|&at| landable(&line, at)).collect();
        assert_eq!(landed, [0, 3, 5, 5]);
        assert_eq!(landable(&VecDeque::new(), 9), 0);
        assert_eq!(landable(&line_of(&[('W', 0), ('W', 0)]), 0), 2);
        assert_eq!(landable(&line_of(&[('W', 0), ('F', 9), ('W', 0)]), 8), 1);
        let tail = line_of(&[('F', 6), ('W', 0)]);
        assert_eq!((landable(&tail, 5), landable(&tail, 6)), (0, 2));
    }

    /// Spec 03 3.9's stages from `RAVANA_LATE_WAIT`: 1, 2 and 3 as they
    /// are, unset stage 3 as the spec runs it, 0, 4 and -1 none; the
    /// crate's own tests take none when it is unset.
    #[test]
    fn stages_from_the_switch() {
        let stages: Vec<u8> = [Some(1), Some(2), Some(3), None, Some(0), Some(4), Some(-1)]
            .into_iter()
            .map(|asked| stage_of(asked, RUN_STAGE))
            .collect();
        assert_eq!(stages, [1, 2, 3, 3, 0, 0, 0]);
        assert_eq!(stage_of(None, UNSET), 0);
    }

    /// Spec 03 3.9's sweep: submissions waited for, or none in the air,
    /// sweep now; below stage 3 flights in the air leave it to the
    /// submission after a present's wait, due or not; at stage 3 the one
    /// finding it due waits for them to land first, and one finding it not
    /// due leaves it.
    #[test]
    fn the_sweeps_turn() {
        assert_eq!(sweep_turn(false, false, 0, false), Turn::Now);
        assert_eq!(sweep_turn(true, true, 3, false), Turn::Now);
        assert_eq!(sweep_turn(true, false, 2, true), Turn::Not);
        assert_eq!(sweep_turn(true, false, 1, false), Turn::Not);
        assert_eq!(sweep_turn(true, false, 3, true), Turn::Landed);
        assert_eq!(sweep_turn(true, false, 3, false), Turn::Not);
    }

    /// The sweep's waits for the flights are spaced by
    /// `RAVANA_SWEEP_SETTLE_MS`, five seconds unset and as set otherwise,
    /// 0 waiting whenever the sweep is due: before its first wait it may
    /// wait whenever it is due; after, not before that many milliseconds
    /// have passed since its last.
    #[test]
    fn the_sweeps_waits_are_spaced() {
        assert_eq!(settle_every(None), Some(5000));
        assert_eq!(settle_every(Some(0)), Some(0));
        assert_eq!(settle_every(Some(250)), Some(250));
        assert!(settle_due(10, 5, None));
        assert!(settle_due(10, 0, settle_every(None)));
        assert!(!settle_due(4000, 1000, settle_every(None)));
        assert!(settle_due(6000, 1000, settle_every(None)));
        assert!(settle_due(1500, 1000, settle_every(Some(0))));
    }

    /// A write of `bytes` bytes of `written` at `address`.
    fn write(address: usize, bytes: usize, written: Written) -> Deferred {
        Deferred {
            address,
            bytes,
            written,
        }
    }

    /// A wait at `address` for a value equal to `reference`, 64 bits when
    /// `wide`.
    fn equal(address: u64, reference: u64, wide: bool) -> ValueWait {
        ValueWait {
            address,
            compare: 3,
            reference,
            wide,
        }
    }

    /// Spec 03 3.9's waits met by flights, with values of our own: a
    /// write of the wait's place, as wide, of a value that meets it meets
    /// it, the first such in order even with a later one of another value;
    /// an eight-byte write meets a four-byte wait by its low half; a write
    /// of another value, one covering part of the place, a clock and a
    /// shader write over the place leave it unknown; writes elsewhere and
    /// none at all cannot change it.
    #[test]
    fn waits_met_by_the_values_flights_write() {
        let wait = equal(0x1000, 5, true);
        let five = write(0x1000, 8, Written::Plain(5));
        let six = write(0x1000, 8, Written::Plain(6));
        assert_eq!(met_in(&[], [five].iter(), &wait), Some(true));
        assert_eq!(met_in(&[], [five, six].iter(), &wait), Some(true));
        assert_eq!(met_in(&[], [six].iter(), &wait), None);
        let low = write(0x1000, 8, Written::Plain(0x7_0000_0005));
        assert_eq!(
            met_in(&[], [low].iter(), &equal(0x1000, 5, false)),
            Some(true)
        );
        let half = write(0x1004, 4, Written::Plain(0));
        assert_eq!(met_in(&[], [half].iter(), &wait), None);
        let narrow = write(0x1000, 4, Written::Plain(5));
        assert_eq!(met_in(&[], [narrow].iter(), &wait), None);
        let clock = write(0x1000, 8, Written::GpuClock);
        assert_eq!(met_in(&[], [clock].iter(), &wait), None);
        assert_eq!(met_in(&[(0x0F00, 0x1004)], [].iter(), &wait), None);
        let elsewhere = write(0x2000, 8, Written::Plain(5));
        assert_eq!(
            met_in(&[(0x3000, 0x4000)], [elsewhere].iter(), &wait),
            Some(false)
        );
        assert_eq!(met_in(&[], [].iter(), &wait), Some(false));
    }

    /// Spec 03 3.9 point 2's read waits by kind, with values of our own: a
    /// fill, a snapshot and an upload touching what flights write count, a
    /// copy beside it and a placed copy only meeting its end do not, nor
    /// does any kind with nothing reached.
    #[test]
    fn read_waits_by_kind() {
        let written = [(0x1000, 0x2000)];
        let reach = [
            (Reached::Copy, (0x3000, 0x3100)),
            (Reached::Fill, (0x1F00, 0x2100)),
            (Reached::Placed, (0x2000, 0x2100)),
            (Reached::Snapshot, (0x0800, 0x1001)),
            (Reached::Upload, (0x1800, 0x1900)),
        ];
        assert_eq!(
            touching_in(&written, &reach),
            [false, false, true, false, true, true]
        );
        assert_eq!(touching_in(&written, &[]), [false; 6]);
    }

    /// What holds bytes flights write, for the steps on the card: the copy
    /// they write them through, its ranges joined; none where no flight
    /// writes; refused where two copies or a value behind a flight write
    /// them, a range only meeting another's end not counting, a byte two
    /// copies write told apart from runs of two copies side by side, whose
    /// runs are given each with its copy.
    #[test]
    fn the_copy_flights_write_through() {
        let writers = Writers::of(
            vec![(0x1000, 0x5000)],
            (
                vec![
                    (7, (0x1000, 0x2000)),
                    (7, (0x1800, 0x3000)),
                    (9, (0x4000, 0x5000)),
                    (7, (0x4800, 0x4900)),
                    (11, (0x5100, 0x5200)),
                ],
                Vec::new(),
            ),
            [(0x2FFC, 0x3000), (0x6000, 0x6008)].into_iter(),
        );
        assert!(writers.touches(0x2000, 0x2100));
        assert!(!writers.touches(0x5000, 0x5100));
        assert_eq!(writers.holder(0x2800, 0x2900), Ok(Some(7)));
        assert_eq!(writers.holder(0x1000, 0x2FFC), Ok(Some(7)));
        assert_eq!(writers.holder(0x3000, 0x4000), Ok(None));
        assert_eq!(writers.holder(0x4000, 0x4100), Ok(Some(9)));
        assert_eq!(
            writers.holder(0x4880, 0x4890),
            Err("flights write a byte through two copies")
        );
        assert_eq!(
            writers.holder(0x4F00, 0x5180),
            Err("flights write it through two copies")
        );
        assert_eq!(
            writers.runs(0x4F00, 0x5180),
            Ok(vec![(9, 0x4F00, 0x5000), (11, 0x5100, 0x5180)])
        );
        assert_eq!(
            writers.holder(0x2F00, 0x3000),
            Err("a value behind a flight is written there")
        );
        assert_eq!(writers.holder(0x6008, 0x7000), Ok(None));
    }

    /// After a landing the helper is poked every time while the relay does
    /// not wake the line itself, the relay's own try not even made; where
    /// it does, only when its try found the line's lock held, or the
    /// title's queues hold work themselves.
    #[test]
    fn the_helper_wakes_the_line_only_where_the_relay_cannot() {
        let made = std::cell::Cell::new(0);
        let relay = |free: bool| {
            let made = &made;
            move || {
                made.set(made.get() + 1);
                free
            }
        };
        assert!(helper_needed(false, relay(true), || false));
        assert_eq!(made.get(), 0);
        assert!(!helper_needed(true, relay(true), || false));
        assert!(helper_needed(true, relay(false), || false));
        assert!(helper_needed(true, relay(true), || true));
        assert_eq!(made.get(), 3);
    }

    /// The line's written memory with values of our own: ranges join where
    /// they overlap or meet, stay sorted, and empty ones are left out.
    #[test]
    fn written_ranges_join() {
        let mut written = vec![(10, 20)];
        join(&mut written, &[(40, 50), (18, 30), (30, 35), (60, 60)]);
        assert_eq!(written, [(10, 35), (40, 50)]);
        join(&mut written, &[(0, 5), (34, 41)]);
        assert_eq!(written, [(0, 5), (10, 50)]);
    }
}
