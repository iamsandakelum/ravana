//! Buffers placed in streamed memory, read by the card from allotments of
//! Ravana's own card buffers, behind `RAVANA_STREAMED_BUFFERS=1`. The game
//! keeps a streamed buffer's bytes in Ravana's arena, final from their
//! placement to their release (`super::streamed`), and a buffer object
//! names them twice: the memory the processor reads, and the address the
//! card reads. With allotments the card's address is one of Ravana's: an
//! address in a range reserved beside the arena and never backed, so a
//! processor access through one faults at once ([`open`], [`holds`]).
//!
//! The range is cut into slots of [`SLOT`] bytes. A large buffer on the
//! card takes one slot and holds allotments in 256-byte units, the last
//! [`TAIL`] bytes left to none, so a read rounded up past an allotment at
//! its end, a constant view's to 256, stays inside the buffer; an
//! allotment of more than half a slot gets a buffer of its own over as
//! many slots as it needs. Each buffer has one copy, of the card's own
//! memory, over its slots' addresses, which answers every address there
//! before any other copy is looked for, so every path that reaches the
//! card through a title address reads allotments with no change of its
//! own ([`answer`]); nothing asks the write log of it, refreshes it or
//! brings anything back from it. A buffer that comes or goes moves the
//! memory table's answers over its slots, so what was made over the copy
//! that answered there before, a staged view among them, stands no more.
//!
//! The bytes go up at the making, when a placed buffer's bytes are final,
//! and again at each of the game's fills of a vertex copy ([`filled`]):
//! taken from the arena into upload memory on the caller's thread, their
//! copy into the large buffer queued, and ahead of every submission the
//! copies queued before it sent on the copy queue, behind which the host's
//! queue waits ([`send`]). An allotment lives as long as its buffer object
//! ([`ended`]) or until the arena takes back memory its bytes lie in
//! ([`released`]); its units are free again once the card has finished
//! every submission given a value before then, those published to be sent
//! and not yet on its queue among them. Unless `RAVANA_ALLOTTED_TRIM=0`, a
//! large buffer whose units are all free again then is let go, but for one
//! on the card kept for the next, and an allotment takes room in the
//! card's buffers before those in the PC's memory, the fullest first, so
//! the buffers in the PC's memory and the nearly empty drain and go.
//! Between submissions the sender's passes send the copies whose bytes are
//! in, in the order cut up to the first a thread is still taking, with the
//! tile mappings due, so a submission's send finds only what came since; a
//! pass never waits for those bytes nor for the allotments' lock, holding
//! the lock through its send as a submission's does, so what either sends
//! later goes behind it (`RAVANA_ALLOTMENTS_EARLY`, on unless 0). With
//! `RAVANA_ALLOTTED_TILES` (on unless 0, from tiled resources tier 2, and
//! on an AMD card only with `RAVANA_AMD_WHOLE_ALLOTMENTS=0`) a
//! large buffer on the card is reserved, its tiles given memory only where
//! allotments lie: the tiles an allotment reaches take memory as it is
//! made, mapped on the copy queue ahead of its bytes, and a tile
//! no allotment reaches is mapped to no memory a while after. Such a
//! buffer is never let go: empty, it holds no memory. A line a second
//! counts what was made, sent again and let go, the tiles mapped and
//! mapped to no memory, and what lives. With `RAVANA_HEAPS_UNLOCKED`, on
//! unless 0, the buffers and tile heaps let go as the allotments settle are
//! dropped on the releasing thread once their lock is let go, so neither a
//! making nor a submission's send waits on the lock for the driver to free
//! them.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock, TryLockError};
use std::time::Instant;

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::ID3D12Heap;

use super::arena::{Arenas, Made, Piece, Want};
use super::copy::Copy;
use super::copy_queue::{self, Tile, Up};
use super::factory::{self, Buffer};
use crate::host::Host;

mod tiles;

/// Whether buffers placed in streamed memory are read by the card from
/// allotments: `RAVANA_STREAMED_BUFFERS`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests read allotments only where a test turns them on"
    )
)]
static STREAMED_BUFFERS: Flag = Flag::new("RAVANA_STREAMED_BUFFERS", Rule::OnUnlessZero);

/// Whether large buffers whose units are all free again are let go, all
/// but one on the card, and allotments take room in the card's buffers
/// first and the fullest first: `RAVANA_ALLOTTED_TRIM`, on unless 0.
static ALLOTTED_TRIM: Flag = Flag::new("RAVANA_ALLOTTED_TRIM", Rule::OnUnlessZero);

/// Whether the sender's passes send the copies whose bytes are in between
/// submissions: `RAVANA_ALLOTMENTS_EARLY`, on unless 0.
static EARLY: Flag = Flag::new("RAVANA_ALLOTMENTS_EARLY", Rule::OnUnlessZero);

/// Whether the tests make allotments whatever the switch says.
#[cfg(test)]
pub(crate) static TESTED: AtomicBool = AtomicBool::new(false);

/// The bytes of a slot of the reserved range and of a large buffer.
pub const SLOT: u64 = 64 << 20;

/// The bytes at the end of a large buffer no allotment takes.
pub const TAIL: u64 = 1 << 20;

/// An allotment's alignment and unit.
pub const UNIT: u64 = 256;

/// The units of a large buffer allotments may take.
#[expect(
    clippy::cast_possible_truncation,
    reason = "a slot holds far fewer than 2^32 units"
)]
const UNITS: u32 = ((SLOT - TAIL) / UNIT) as u32;

/// An allotment of more bytes than this gets a buffer of its own.
const OWN: u64 = SLOT / 2;

/// The arena bytes one entry of the index by system range stands for.
const REACH: usize = 1 << 16;

/// The reserved range: its start and the bytes of its whole slots.
static RANGE: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The copy of the buffer holding each slot, read at every lookup without
/// the state's lock.
static COPIES: RwLock<Vec<Option<Arc<Copy>>>> = RwLock::new(Vec::new());

thread_local! {
    /// While the game makes a buffer whose card bytes have an allotment,
    /// on this thread: where its bytes lie in the arena and the
    /// allotment's address.
    static MAKING: Cell<Option<(u64, u64)>> = const { Cell::new(None) };
}

/// Runs `work`, the game's making of a buffer whose bytes lie at `memory`
/// in the arena, with the device's calls on this thread naming the
/// allotment at `allotted` where they are given `memory`: the resource and
/// the constant view the making makes lie at the allotment. What `work`
/// gives.
pub fn making<T>(memory: u64, allotted: u64, work: impl FnOnce() -> T) -> T {
    let before = MAKING.replace(Some((memory, allotted)));
    let result = work();
    MAKING.set(before);
    result
}

/// `address` as a device's call on this thread takes it: the allotment's
/// where the game is making a buffer whose bytes lie at `address` in the
/// arena ([`making`]), `address` itself otherwise.
pub fn named(address: u64) -> u64 {
    match MAKING.get() {
        Some((memory, allotted)) if memory == address => allotted,
        _ => address,
    }
}

/// What [`COUNTS`] counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Allotments made.
    Made = 0,
    /// Their bytes.
    MadeBytes = 1,
    /// Allotments sent again after a fill.
    Refilled = 2,
    /// Their bytes.
    RefilledBytes = 3,
    /// Allotments let go as the arena took their memory back.
    Released = 4,
    /// Allotments let go as their buffer object ended.
    Ended = 5,
    /// Makings refused for want of a slot or a buffer.
    Refused = 6,
    /// Copies sent on the copy queue.
    Sent = 7,
    /// Bytes of the arena that could not be read, sent as zeros.
    Unread = 8,
    /// Buffers placed in the PC's memory the card reads, the card past
    /// four fifths of its budget.
    InPc = 9,
    /// Allotments let go while a submission given a value before was not
    /// yet signalled, resting until the card has finished it too.
    Behind = 10,
    /// Large buffers let go once their units were all free again.
    LetGo = 11,
    /// Tiles of reserved buffers mapped to memory.
    TilesMapped = 12,
    /// Tiles of reserved buffers mapped to no memory.
    TilesUnmapped = 13,
    /// Heaps made for tiles.
    TileHeaps = 14,
    /// Heaps of tiles let go, all their tiles free.
    TileHeapsGone = 15,
    /// Makings refused for want of a heap for tiles.
    TilesRefused = 16,
    /// Of the copies sent, those the sender's passes sent between
    /// submissions.
    SentEarly = 17,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 18;

/// What was counted since the meter last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Since the line of what goes ahead of a submission's lists last asked,
/// the microseconds the submissions' sends took waiting for the
/// allotments' lock, waiting for bytes other threads were still taking,
/// working out the tile mappings due and sending.
static SPLIT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Each send of the tests: the value of the copy queue's fence it gave,
/// the numbers of the copies it sent, in order, and its tile mappings.
#[cfg(test)]
pub(crate) static SENT_TESTED: Mutex<Vec<(u64, Vec<u64>, usize)>> = Mutex::new(Vec::new());

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts `amount` of `what`.
fn count(what: Counted, amount: u64) {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    COUNTS[what as usize].fetch_add(amount, Ordering::Relaxed);
}

/// An allotment: where it lies, the bytes it stands for and who owns it.
#[derive(Debug, Clone, Copy)]
struct Allotment {
    /// Which making it is: a copy queued for an earlier one is dropped.
    id: u64,
    /// The first slot of its buffer.
    slot: u32,
    /// Its offset in the buffer.
    offset: u64,
    /// Its bytes, on [`UNIT`].
    length: u64,
    /// Where the processor finds its bytes, in the arena.
    system: usize,
    /// The bytes the buffer object uses there.
    used: usize,
    /// The buffer object it was made for.
    object: usize,
    /// The buffer objects it stands for: the one it was made for and
    /// those made over its bytes to share it.
    holders: u32,
}

impl Allotment {
    /// Whether its bytes in the arena share one with `[from, to)`.
    const fn meets(&self, from: usize, to: usize) -> bool {
        self.system < to && from < self.system + if self.used == 0 { 1 } else { self.used }
    }
}

/// A buffer of allotments: a large one with its free units, or one of an
/// allotment's own.
#[derive(Debug)]
struct Holder {
    /// The buffer on the card.
    buffer: Buffer,
    /// The slots it takes.
    slots: u32,
    /// A large buffer's free units: the first of each run and its length,
    /// runs apart; none for a buffer of its own.
    free: Option<BTreeMap<u32, u32>>,
    /// A reserved large buffer's tiles; none for a buffer made whole.
    tiles: Option<tiles::Tiles>,
}

/// What the allotments let go as they settle with `RAVANA_HEAPS_UNLOCKED`,
/// handed to the releasing thread as it is dropped, once their lock is let
/// go.
#[derive(Debug, Default)]
struct LetGo {
    /// The buffers let go.
    holders: Vec<Holder>,
    /// The heaps of reserved buffers' tiles let go.
    heaps: Vec<ID3D12Heap>,
}

impl LetGo {
    /// Takes in what `other` holds.
    fn join(&mut self, mut other: Self) {
        self.holders.append(&mut other.holders);
        self.heaps.append(&mut other.heaps);
    }
}

impl Drop for LetGo {
    /// Hands what it holds to the releasing thread, with the bytes of the
    /// buffers made whole and of the heaps.
    fn drop(&mut self) {
        if self.holders.is_empty() && self.heaps.is_empty() {
            return;
        }
        let whole: u64 = self
            .holders
            .iter()
            .filter(|holder| holder.tiles.is_none())
            .map(|holder| holder.buffer.size)
            .sum();
        let heaps = u64::try_from(self.heaps.len()).unwrap_or(u64::MAX);
        let bytes = whole.saturating_add(heaps.saturating_mul(tiles::HEAP_BYTES));
        let gone = (
            std::mem::take(&mut self.holders),
            std::mem::take(&mut self.heaps),
        );
        crate::resource::release::elsewhere_bytes(bytes, gone);
    }
}

/// What waits for the card to finish the submissions given a value before
/// a release.
#[derive(Debug, Clone, Copy)]
enum Rest {
    /// Units of the large buffer at a slot: its first unit and how many.
    Units(u32, u32, u32),
    /// A buffer of its own, by its first slot.
    Own(u32),
}

/// A copy queued: the upload memory its bytes lie in, where they go and
/// whether they are there yet.
#[derive(Debug)]
struct Queued {
    /// The upload memory.
    piece: Piece,
    /// The address of the allotment it goes to.
    owner: u64,
    /// The first slot of the buffer written.
    slot: u32,
    /// Where in it.
    at: u64,
    /// The bytes.
    length: u64,
    /// The making it is for.
    id: u64,
    /// Its number in the order copies are cut.
    number: u64,
    /// Whether its bytes are in its upload memory.
    taken: bool,
}

/// Everything the allotments hold, under one lock.
#[derive(Debug, Default)]
struct State {
    /// The buffers, by first slot.
    holders: BTreeMap<u32, Holder>,
    /// Which slots a buffer takes.
    taken_slots: Vec<bool>,
    /// The allotments, by address.
    allotments: BTreeMap<u64, Allotment>,
    /// By each [`REACH`] bytes of the arena an allotment's bytes meet, the
    /// addresses of the allotments there.
    by_system: HashMap<usize, Vec<u64>>,
    /// A buffer object's allotment, by the object.
    by_object: HashMap<usize, u64>,
    /// What waits, with the value of the host's submit fence it waits for.
    resting: VecDeque<(u64, Rest)>,
    /// The copies waiting for a submission, in the order cut.
    queued: Vec<Queued>,
    /// The upload memory bytes are taken into.
    arenas: Arenas,
    /// The heaps reserved buffers' tiles take memory from.
    pool: tiles::Pool,
    /// The id of the next making.
    next_id: u64,
    /// The number of the next copy cut.
    next_number: u64,
    /// What settling let go, to drop once the lock is let go.
    gone: LetGo,
}

/// The allotments.
static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Told when a making has taken its copies' bytes.
static TAKEN: Condvar = Condvar::new();

/// The allotments, their lock taken, made empty at the first use.
fn state() -> MutexGuard<'static, Option<State>> {
    let mut held = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    if held.is_none() {
        *held = Some(State::default());
    }
    held
}

/// Whether buffers placed in streamed memory are read from allotments:
/// `RAVANA_STREAMED_BUFFERS`, on unless 0; in tests only where a test
/// turned them on.
pub fn wanted() -> bool {
    #[cfg(test)]
    {
        TESTED.load(Ordering::Relaxed)
    }
    #[cfg(not(test))]
    {
        STREAMED_BUFFERS.on()
    }
}

/// The address range `[base, base + length)` was reserved for allotments,
/// beside the arena and before the game runs: its whole slots are theirs.
pub fn open(base: usize, length: usize) {
    let slots = u64::try_from(length).unwrap_or(0) / SLOT;
    RANGE[0].store(u64::try_from(base).unwrap_or(0), Ordering::Release);
    RANGE[1].store(slots * SLOT, Ordering::Release);
    *COPIES.write().unwrap_or_else(PoisonError::into_inner) =
        vec![None; usize::try_from(slots).unwrap_or(0)];
    tracing::info!(target: "d3d12", base = format_args!("{base:#x}"), slots, "buffers placed in streamed memory are read by the card from allotments at addresses of this range (RAVANA_STREAMED_BUFFERS)");
}

/// Closes the range for the tests: no address is an allotment's from now
/// on, and everything held is let go once the copy queue has run what was
/// sent, tile mappings of the buffers and heaps let go among it, five
/// seconds at most.
#[cfg(test)]
pub(crate) fn close() {
    let sent = copy_queue::sent();
    let waiting = Instant::now();
    while copy_queue::finished() < sent && waiting.elapsed() < std::time::Duration::from_secs(5) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    RANGE[1].store(0, Ordering::Release);
    COPIES
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
    *STATE.lock().unwrap_or_else(PoisonError::into_inner) = None;
}

/// Whether `at` lies in the range reserved for allotments.
pub fn holds(at: u64) -> bool {
    let (base, bytes) = (
        RANGE[0].load(Ordering::Acquire),
        RANGE[1].load(Ordering::Acquire),
    );
    at.wrapping_sub(base) < bytes
}

/// The slot holding address `at` of the range.
fn slot_of(at: u64) -> u32 {
    u32::try_from(at.wrapping_sub(RANGE[0].load(Ordering::Acquire)) / SLOT).unwrap_or(u32::MAX)
}

/// The first address of `slot`.
fn slot_address(slot: u32) -> u64 {
    RANGE[0].load(Ordering::Acquire) + u64::from(slot) * SLOT
}

/// The copy answering `[at, at + length)`, the buffer's holding the slot
/// of `at`, when `at` lies in the range: every lookup of a title address
/// asks here first.
pub fn answer(at: u64, length: u64) -> Option<Arc<Copy>> {
    if !holds(at) {
        return None;
    }
    let _ = length;
    let copies = COPIES.read().unwrap_or_else(PoisonError::into_inner);
    copies
        .get(usize::try_from(slot_of(at)).ok()?)
        .and_then(Clone::clone)
}

/// Where the processor finds the bytes at allotment address `at`: the
/// allotment's bytes in the arena; none at an address no live allotment
/// holds.
pub fn system(at: u64) -> Option<usize> {
    if !holds(at) {
        return None;
    }
    let held = state();
    let state = held.as_ref()?;
    let (&start, allotment) = state.holding(at)?;
    Some(allotment.system + usize::try_from(at - start).ok()?)
}

/// The first run of `units` free units of `free`, taken out of it.
fn take_units(free: &mut BTreeMap<u32, u32>, units: u32) -> Option<u32> {
    let (&first, &run) = free.iter().find(|&(_, &run)| run >= units)?;
    free.remove(&first);
    if run > units {
        free.insert(first + units, run - units);
    }
    Some(first)
}

/// Whether `free`, a large buffer's free units, holds them all.
fn whole(free: &BTreeMap<u32, u32>) -> bool {
    free.len() == 1 && free.get(&0) == Some(&UNITS)
}

/// The large buffer an allotment of `units` units takes room in, of
/// `holders`, each its first slot, whether it lies in the card's memory
/// and its free units, the longest run among them: one in the card's
/// memory before one in the PC's, then the one with the fewest units
/// free, then the first; none where no run is long enough.
fn fullest(holders: &[(u32, bool, u32, u32)], units: u32) -> Option<u32> {
    holders
        .iter()
        .filter(|&&(_, _, _, longest)| longest >= units)
        .min_by_key(|&&(slot, on_card, free, _)| (!on_card, free, slot))
        .map(|&(slot, ..)| slot)
}

/// The empty large buffers to let go of `empty`, each its first slot and
/// whether it lies in the card's memory: every one in the PC's memory, and
/// those in the card's but the one of the lowest slot.
fn to_let_go(empty: &[(u32, bool)]) -> Vec<u32> {
    let kept = empty
        .iter()
        .filter(|&&(_, on_card)| on_card)
        .map(|&(slot, _)| slot)
        .min();
    empty
        .iter()
        .map(|&(slot, _)| slot)
        .filter(|&slot| Some(slot) != kept)
        .collect()
}

/// Gives `units` units from `first` back to `free`, joined with the runs
/// they touch.
fn give_units(free: &mut BTreeMap<u32, u32>, first: u32, units: u32) {
    let (mut start, mut run) = (first, units);
    if let Some((&before, &length)) = free.range(..first).next_back()
        && before + length == first
    {
        free.remove(&before);
        start = before;
        run += length;
    }
    if let Some(&length) = free.get(&(first + units)) {
        free.remove(&(first + units));
        run += length;
    }
    free.insert(start, run);
}

impl State {
    /// The allotment holding address `at`.
    fn holding(&self, at: u64) -> Option<(&u64, &Allotment)> {
        self.allotments
            .range(..=at)
            .next_back()
            .filter(|&(&start, allotment)| at < start + allotment.length.max(UNIT))
    }

    /// The addresses of the live allotments whose bytes meet `[from, to)`,
    /// in order.
    fn meeting(&self, from: usize, to: usize) -> Vec<u64> {
        let last = to.max(from + 1) - 1;
        let mut found: Vec<u64> = (from / REACH..=last / REACH)
            .filter_map(|part| self.by_system.get(&part))
            .flatten()
            .copied()
            .filter(|at| {
                self.allotments
                    .get(at)
                    .is_some_and(|allotment| allotment.meets(from, to))
            })
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    /// Frees what waited for submissions the card has now finished, the
    /// tiles of reserved buffers the freed units reached among them, and
    /// the pool's tiles whose mapping to no memory the copy queue has run;
    /// with `RAVANA_ALLOTTED_TRIM` lets go of the large buffers made whole
    /// that left empty, as [`to_let_go`] chooses.
    fn settle(&mut self) {
        let Some(finished) = crate::host::made().map(Host::finished) else {
            return;
        };
        let now = crate::resource::room::now_ms();
        let mut emptied = false;
        while self
            .resting
            .front()
            .is_some_and(|&(value, _)| value <= finished)
        {
            let Some((_, rest)) = self.resting.pop_front() else {
                break;
            };
            match rest {
                Rest::Units(slot, first, units) => {
                    let Some(holder) = self.holders.get_mut(&slot) else {
                        continue;
                    };
                    if let Some(free) = holder.free.as_mut() {
                        give_units(free, first, units);
                        emptied |= whole(free) && holder.tiles.is_none();
                    }
                    if let Some(reserved) = holder.tiles.as_mut() {
                        let reach = tiles::reach(u64::from(first) * UNIT, u64::from(units) * UNIT);
                        reserved.give(reach, now, &mut self.pool);
                    }
                }
                Rest::Own(slot) => self.drop_holder(slot),
            }
        }
        let gone = self.pool.settle(copy_queue::finished());
        if !gone.is_empty() {
            count(
                Counted::TileHeapsGone,
                u64::try_from(gone.len()).unwrap_or(u64::MAX),
            );
        }
        if crate::resource::release::unlocked() {
            self.gone.heaps.extend(gone);
        }
        if emptied && ALLOTTED_TRIM.on() {
            let empty: Vec<(u32, bool)> = self
                .holders
                .iter()
                .filter(|(_, holder)| {
                    holder.tiles.is_none() && holder.free.as_ref().is_some_and(whole)
                })
                .map(|(&slot, holder)| (slot, holder.buffer.cpu == 0))
                .collect();
            for slot in to_let_go(&empty) {
                self.drop_holder(slot);
                count(Counted::LetGo, 1);
            }
        }
    }

    /// Lets go of the buffer at `slot`, its slots free and answering no
    /// more, the table's answers moved over them; with
    /// `RAVANA_HEAPS_UNLOCKED` kept to drop once the lock is let go.
    fn drop_holder(&mut self, slot: u32) {
        if let Some(holder) = self.holders.remove(&slot) {
            {
                let mut copies = COPIES.write().unwrap_or_else(PoisonError::into_inner);
                for place in slot..slot + holder.slots {
                    if let Some(taken) = self.taken_slots.get_mut(place as usize) {
                        *taken = false;
                    }
                    if let Some(copy) = copies.get_mut(place as usize) {
                        *copy = None;
                    }
                }
            }
            super::table::answers_moved_over(slot_address(slot), u64::from(holder.slots) * SLOT);
            if crate::resource::release::unlocked() {
                self.gone.holders.push(holder);
            }
        }
    }

    /// The first run of `slots` free slots of the range.
    fn free_slots(&mut self, slots: u32) -> Option<u32> {
        let all = usize::try_from(RANGE[1].load(Ordering::Acquire) / SLOT).unwrap_or(0);
        if self.taken_slots.len() != all {
            self.taken_slots.resize(all, false);
        }
        let mut run = 0_u32;
        for (place, &taken) in self.taken_slots.iter().enumerate() {
            run = if taken { 0 } else { run + 1 };
            if run == slots {
                return u32::try_from(place + 1).ok().map(|end| end - slots);
            }
        }
        None
    }

    /// Puts `buffer`, of `size` bytes, made with the lock let go, over the
    /// first run of free slots that holds it, its copy answering their
    /// addresses, the table's answers moved over them; a large one with
    /// every unit free when `large`, and a reserved one whose tiles have no
    /// memory yet when `reserved`. Its first slot; none where the range has
    /// no such run, `buffer` let go.
    fn new_holder(&mut self, buffer: Buffer, (large, reserved): (bool, bool)) -> Option<u32> {
        let size = buffer.size;
        let slots = u32::try_from(size.div_ceil(SLOT)).ok()?;
        let slot = self.free_slots(slots)?;
        let start = slot_address(slot);
        let shown = buffer.clone();
        let copy = Arc::new_cyclic(|myself| Copy::fed(start, size, shown, myself.clone()));
        {
            let mut copies = COPIES.write().unwrap_or_else(PoisonError::into_inner);
            for place in slot..slot + slots {
                if let Some(entry) = copies.get_mut(place as usize) {
                    *entry = Some(Arc::clone(&copy));
                }
                if let Some(taken) = self.taken_slots.get_mut(place as usize) {
                    *taken = true;
                }
            }
        }
        super::table::answers_moved_over(start, u64::from(slots) * SLOT);
        let free = large.then(|| BTreeMap::from([(0, UNITS)]));
        let tiles = (large && reserved).then(tiles::Tiles::new);
        self.holders.insert(
            slot,
            Holder {
                buffer,
                slots,
                free,
                tiles,
            },
        );
        Some(slot)
    }

    /// Room for an allotment of `length` bytes, on [`UNIT`], in the
    /// buffers there are or in `made`, a buffer made with the lock let go
    /// with whether it is reserved, put over free slots: the slot of its
    /// buffer and its offset there.
    ///
    /// # Errors
    ///
    /// The bytes of the buffer wanted, with whether it is a large one,
    /// where none has room and `made` is none or cannot be put in.
    fn room(
        &mut self,
        length: u64,
        made: Option<(Buffer, bool)>,
    ) -> Result<(u32, u64), (u64, bool)> {
        if length > OWN {
            let size = length + TAIL;
            return made
                .filter(|(buffer, _)| buffer.size >= size)
                .and_then(|(buffer, _)| self.new_holder(buffer, (false, false)))
                .map(|slot| (slot, 0))
                .ok_or((size, false));
        }
        let units = u32::try_from(length / UNIT).unwrap_or(u32::MAX);
        if ALLOTTED_TRIM.on() {
            let figures: Vec<(u32, bool, u32, u32)> = self
                .holders
                .iter()
                .filter_map(|(&slot, holder)| {
                    let free = holder.free.as_ref()?;
                    let longest = free.values().copied().max().unwrap_or(0);
                    let units_free = free.values().copied().sum();
                    Some((slot, holder.buffer.cpu == 0, units_free, longest))
                })
                .collect();
            if let Some(slot) = fullest(&figures, units)
                && let Some(first) = self
                    .holders
                    .get_mut(&slot)
                    .and_then(|holder| holder.free.as_mut())
                    .and_then(|free| take_units(free, units))
            {
                return Ok((slot, u64::from(first) * UNIT));
            }
        } else {
            for (&slot, holder) in &mut self.holders {
                if let Some(free) = holder.free.as_mut()
                    && let Some(first) = take_units(free, units)
                {
                    return Ok((slot, u64::from(first) * UNIT));
                }
            }
        }
        let slot = made
            .filter(|(buffer, _)| buffer.size == SLOT)
            .and_then(|(buffer, reserved)| self.new_holder(buffer, (true, reserved)))
            .ok_or((SLOT, true))?;
        self.holders
            .get_mut(&slot)
            .and_then(|holder| holder.free.as_mut())
            .and_then(|free| take_units(free, units))
            .map(|first| (slot, u64::from(first) * UNIT))
            .ok_or((SLOT, true))
    }

    /// The allotment of `length` bytes at `offset` of the buffer at `slot`
    /// holds the tiles it reaches, where that buffer is reserved, with
    /// memory from the pool and from `made`, the heaps made for it, for
    /// those that have none ([`tiles::Tiles::hold_with`]); where it is not
    /// reserved, `made` goes into the pool, which lets go of what it does
    /// not need.
    ///
    /// # Errors
    ///
    /// The tiles the pool and `made` lack, nothing held and `made` kept.
    fn hold_tiles(
        &mut self,
        slot: u32,
        offset: u64,
        length: u64,
        made: &mut Vec<ID3D12Heap>,
    ) -> Result<(), u32> {
        let Some(reserved) = self
            .holders
            .get_mut(&slot)
            .and_then(|holder| holder.tiles.as_mut())
        else {
            for heap in made.drain(..) {
                self.pool.add(heap);
            }
            return Ok(());
        };
        reserved.hold_with(tiles::reach(offset, length), &mut self.pool, made)
    }

    /// Gives back at once the units of `length` bytes at `offset` of the
    /// large buffer at `slot`, taken for an allotment that was not made.
    fn untake(&mut self, slot: u32, offset: u64, length: u64) {
        if let Some(free) = self
            .holders
            .get_mut(&slot)
            .and_then(|holder| holder.free.as_mut())
        {
            let first = u32::try_from(offset / UNIT).unwrap_or(u32::MAX);
            let units = u32::try_from(length / UNIT).unwrap_or(0);
            give_units(free, first, units);
        }
    }

    /// The tile mappings the next send puts ahead of its copies for every
    /// reserved buffer, counted, and the heaps' tiles the buffers give up.
    fn mappings(&mut self) -> (Vec<Tile>, Vec<tiles::Spot>) {
        let now = crate::resource::room::now_ms();
        let (mut mappings, mut freed) = (Vec::new(), Vec::new());
        let (mut mapped, mut unmapped) = (0, 0);
        for holder in self.holders.values_mut() {
            if let Some(reserved) = holder.tiles.as_mut() {
                let (one, other) = reserved.mappings(
                    &holder.buffer.resource,
                    (now, &self.pool),
                    &mut mappings,
                    &mut freed,
                );
                mapped += one;
                unmapped += other;
            }
        }
        if mapped > 0 {
            count(Counted::TilesMapped, mapped);
        }
        if unmapped > 0 {
            count(Counted::TilesUnmapped, unmapped);
        }
        (mappings, freed)
    }

    /// Notes `allotment` at `at`, indexed by its bytes and its object.
    fn note(&mut self, at: u64, allotment: Allotment) {
        let last = allotment.system + allotment.used.max(1) - 1;
        for part in allotment.system / REACH..=last / REACH {
            self.by_system.entry(part).or_default().push(at);
        }
        if allotment.object != 0 {
            self.by_object.insert(allotment.object, at);
        }
        self.allotments.insert(at, allotment);
    }

    /// `object` stands for its allotment no more: the allotment is
    /// forgotten when no other object stands for it. Whether it was.
    fn unhold(&mut self, object: usize) -> bool {
        let Some(at) = self.by_object.remove(&object) else {
            return false;
        };
        let Some(allotment) = self.allotments.get_mut(&at) else {
            return false;
        };
        allotment.holders = allotment.holders.saturating_sub(1);
        allotment.holders == 0 && self.forget(at).is_some()
    }

    /// Forgets the allotment at `at`, its units or buffer resting until
    /// the card has finished every submission given a value so far, as one
    /// published and not yet signalled may read it; such a rest is counted.
    fn forget(&mut self, at: u64) -> Option<Allotment> {
        let allotment = self.allotments.remove(&at)?;
        let last = allotment.system + allotment.used.max(1) - 1;
        for part in allotment.system / REACH..=last / REACH {
            if let Some(there) = self.by_system.get_mut(&part) {
                there.retain(|&other| other != at);
                if there.is_empty() {
                    self.by_system.remove(&part);
                }
            }
        }
        if allotment.holders > 1 {
            self.by_object.retain(|_, &mut other| other != at);
        } else if self.by_object.get(&allotment.object) == Some(&at) {
            self.by_object.remove(&allotment.object);
        }
        let rest = if self
            .holders
            .get(&allotment.slot)
            .is_some_and(|holder| holder.free.is_some())
        {
            let first = u32::try_from(allotment.offset / UNIT).unwrap_or(0);
            let units = u32::try_from(allotment.length / UNIT).unwrap_or(0);
            Rest::Units(allotment.slot, first, units)
        } else {
            Rest::Own(allotment.slot)
        };
        let until = crate::host::numbered();
        if until > crate::host::signalled() {
            count(Counted::Behind, 1);
        }
        self.resting.push_back((until, rest));
        Some(allotment)
    }

    /// Cuts upload memory for `length` bytes of the making `id` of the
    /// allotment at `owner` going to `at` of the buffer at `slot`, its copy
    /// queued with its bytes not yet taken, `made` taken first: where the
    /// bytes go and the copy's number.
    ///
    /// # Errors
    ///
    /// What is wanted where that needs upload memory not made yet.
    fn cut(
        &mut self,
        (owner, slot, at, length): (u64, u32, u64, u64),
        id: u64,
        made: &mut Option<Made>,
    ) -> Result<(usize, u64), Want> {
        let piece = self.arenas.cut_from(length, made, copy_queue::finished())?;
        let into = piece.cpu();
        let number = self.next_number;
        self.next_number += 1;
        self.queued.push(Queued {
            piece,
            owner,
            slot,
            at,
            length,
            id,
            number,
            taken: false,
        });
        Ok((into, number))
    }

    /// Marks the copy numbered `number` taken.
    fn mark(&mut self, number: u64) {
        if let Some(queued) = self
            .queued
            .iter_mut()
            .find(|queued| queued.number == number)
        {
            queued.taken = true;
        }
    }

    /// The number below which a send `taking` copies takes those queued:
    /// for a sender pass between submissions the first copy's still being
    /// taken, as the copies are queued in the order cut, else the next
    /// copy's.
    fn sent_until(&self, taking: Taking) -> u64 {
        match taking {
            Taking::Early => self
                .queued
                .iter()
                .find(|queued| !queued.taken)
                .map_or(self.next_number, |queued| queued.number),
            Taking::Submission | Taking::Pass => self.next_number,
        }
    }

    /// Whether every copy queued below `until` has its bytes.
    fn taken_before(&self, until: u64) -> bool {
        !self
            .queued
            .iter()
            .any(|queued| queued.number < until && !queued.taken)
    }
}

/// Which copies a send of the allotments takes, and how.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taking {
    /// A submission's: every copy queued before it, waiting for the bytes
    /// of those still being taken, its parts timed for the line of what
    /// goes ahead of a submission's lists.
    Submission,
    /// A pass of the sender's that does all of the sending: as a
    /// submission's, not timed.
    Pass,
    /// A pass of the sender's between submissions: the copies queued whose
    /// bytes are in, in the order cut up to the first still being taken,
    /// and nothing at all while another thread holds the allotments' lock.
    Early,
}

/// The allotments' lock for a send `taking` copies: waited for, the
/// allotments made empty at the first use, but by a sender pass between
/// submissions, which takes it only where no other thread holds it.
fn held_for(taking: Taking) -> Option<MutexGuard<'static, Option<State>>> {
    if taking != Taking::Early {
        return Some(state());
    }
    match STATE.try_lock() {
        Ok(held) => Some(held),
        Err(TryLockError::Poisoned(poisoned)) => Some(poisoned.into_inner()),
        Err(TryLockError::WouldBlock) => None,
    }
}

/// Adds the parts of a submission's send between the moments `marks`
/// gives, its start, the lock taken, the bytes waited for, the mappings
/// worked out and its end, to [`SPLIT`].
fn split_timed([began, locked, waited, mapped, sent]: [Instant; 5]) {
    let parts = [
        locked.saturating_duration_since(began),
        waited.saturating_duration_since(locked),
        mapped.saturating_duration_since(waited),
        sent.saturating_duration_since(mapped),
    ];
    for (total, part) in SPLIT.iter().zip(parts) {
        total.fetch_add(
            u64::try_from(part.as_micros()).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
    }
}

/// The microseconds the submissions' sends took since the last ask,
/// taken: waiting for the allotments' lock, waiting for bytes other
/// threads were still taking, working out the tile mappings due and
/// sending.
pub fn split_micros_taken() -> [u64; 4] {
    std::array::from_fn(|at| SPLIT[at].swap(0, Ordering::Relaxed))
}

/// Takes `used` bytes of the arena at `system` into upload memory at
/// `into`, the rest of `length` zeros: what cannot be read goes up as
/// zeros, counted.
fn take_bytes(system: usize, used: usize, into: usize, length: usize) {
    let place = std::ptr::with_exposed_provenance_mut::<u8>(into);
    let out = unsafe { std::slice::from_raw_parts_mut(place, length) };
    let (read, rest) = out.split_at_mut(used.min(length));
    if !super::copy::read_whole(system, read) {
        count(Counted::Unread, u64::try_from(read.len()).unwrap_or(0));
    }
    rest.fill(0);
}

/// Queues `[from, to)` of the bytes of the allotment `allotment`, a part
/// of the arena its bytes lie in or, at its making, all of it with the
/// zeros past its bytes, to go up ahead of the next submission: upload
/// memory cut under the lock, made on `host` with the lock let go where
/// none is free, and the bytes taken with the lock let go. Whether they
/// were queued.
fn queue(host: &Host, allotment: Allotment, (from, to): (usize, usize)) -> bool {
    let Some(skip) = from.checked_sub(allotment.system) else {
        return false;
    };
    let (Ok(at), Ok(length)) = (u64::try_from(skip), u64::try_from(to.saturating_sub(from))) else {
        return false;
    };
    if length == 0 || at + length > allotment.length {
        return false;
    }
    let owner = slot_address(allotment.slot) + allotment.offset;
    let mut made: Option<Made> = None;
    loop {
        let cut = {
            let mut held = state();
            let Some(state) = held.as_mut() else {
                return false;
            };
            state.cut(
                (owner, allotment.slot, allotment.offset + at, length),
                allotment.id,
                &mut made,
            )
        };
        match cut {
            Ok((into, number)) => {
                let bytes = usize::try_from(length).unwrap_or(0);
                let used = (allotment.system + allotment.used).saturating_sub(from);
                take_bytes(from, used, into, bytes);
                if let Some(state) = state().as_mut() {
                    state.mark(number);
                }
                TAKEN.notify_all();
                return true;
            }
            Err(want) => match want.make(host) {
                Some(fresh) => made = Some(fresh),
                None => return false,
            },
        }
    }
}

/// A buffer for allotments of `size` bytes on `host`, a large one when
/// `large`, with whether it lies in the card's memory and whether it is
/// reserved: a large one is reserved, its tiles given memory as allotments
/// reach them, where [`tiles::on`] holds and the card has room for a large
/// buffer, else made whole in the card's memory or the PC's as there is
/// room; none where the device refuses it.
fn holder_buffer(host: &Host, size: u64, large: bool) -> Option<(Buffer, bool, bool)> {
    if large
        && tiles::on(host)
        && crate::resource::room::may_place(size)
        && let Some(buffer) = tiles::reserve(host)
    {
        return Some((buffer, true, true));
    }
    factory::placeable(host, size).map(|(buffer, on_card)| (buffer, on_card, false))
}

/// Makes an allotment on `host` for the buffer object `object` whose card
/// bytes are the `used` bytes of the arena at `system`, their copy queued
/// to go up ahead of the next submission: its address; none where the
/// range has no slot or the card no buffer for it, counted, the buffer
/// then read from the arena as before. A buffer made for it that found no
/// run of free slots in the range is not made again: the making is
/// refused, where it made and dropped buffers for ever while the range
/// stayed full. An allotment the object had before
/// is let go. Each round settles first; the heaps made for its tiles with
/// the lock let go stay the making's own until, with the pool's free
/// tiles, they hold every tile it wants (`State::hold_tiles`), so no
/// settle lets them go before they are held.
pub fn make(host: &Host, object: usize, system: usize, used: usize) -> Option<u64> {
    if !wanted() || RANGE[1].load(Ordering::Acquire) == 0 || system == 0 {
        return None;
    }
    let length = u64::try_from(used.max(1)).ok()?.next_multiple_of(UNIT);
    let mut made: Option<(Buffer, bool)> = None;
    let mut heaps: Vec<ID3D12Heap> = Vec::new();
    let mut let_go = LetGo::default();
    let allotment = loop {
        let mut held = state();
        let state = held.as_mut()?;
        state.settle();
        let_go.join(std::mem::take(&mut state.gone));
        if object != 0 {
            state.unhold(object);
        }
        let offered = made.take();
        let tried = offered.is_some();
        let (slot, offset) = match state.room(length, offered) {
            Ok(room) => room,
            Err((size, large)) if !tried && size != 0 => {
                drop(held);
                let Some((buffer, on_card, reserved)) = holder_buffer(host, size, large) else {
                    count(Counted::Refused, 1);
                    return None;
                };
                if !on_card {
                    count(Counted::InPc, 1);
                }
                if !reserved {
                    crate::removal::name(&buffer.resource, || {
                        format!("allotments of streamed buffers, {size} bytes")
                    });
                }
                made = Some((buffer, reserved));
                continue;
            }
            Err(_) => {
                drop(held);
                count(Counted::Refused, 1);
                return None;
            }
        };
        if let Err(short) = state.hold_tiles(slot, offset, length, &mut heaps) {
            state.untake(slot, offset, length);
            drop(held);
            for _ in 0..short.div_ceil(tiles::HEAP_TILES) {
                let Some(heap) = tiles::heap(host) else {
                    count(Counted::Refused, 1);
                    count(Counted::TilesRefused, 1);
                    return None;
                };
                count(Counted::TileHeaps, 1);
                heaps.push(heap);
            }
            continue;
        }
        let allotment = Allotment {
            id: state.next_id,
            slot,
            offset,
            length,
            system,
            used,
            object,
            holders: 1,
        };
        state.next_id += 1;
        state.note(slot_address(slot) + offset, allotment);
        break allotment;
    };
    count(Counted::Made, 1);
    count(Counted::MadeBytes, allotment.length);
    let whole = usize::try_from(allotment.length).unwrap_or(0);
    queue(host, allotment, (system, system + whole));
    Some(slot_address(allotment.slot) + allotment.offset)
}

/// The game wrote `[system, system + length)` of the arena on the
/// processor, a fill of a vertex copy or a lock that may write: the part
/// of it each allotment's bytes hold goes up again ahead of the next
/// submission.
pub fn filled(system: usize, length: usize) {
    if RANGE[1].load(Ordering::Acquire) == 0 || length == 0 {
        return;
    }
    let Some(host) = crate::host::made() else {
        return;
    };
    let found: Vec<Allotment> = {
        let held = state();
        let Some(state) = held.as_ref() else {
            return;
        };
        state
            .meeting(system, system.saturating_add(length))
            .into_iter()
            .filter_map(|at| state.allotments.get(&at).copied())
            .collect()
    };
    let end = system.saturating_add(length);
    for allotment in found {
        let part = (
            system.max(allotment.system),
            end.min(allotment.system + allotment.used),
        );
        if part.0 < part.1 && queue(host, allotment, part) {
            count(Counted::Refilled, 1);
            count(
                Counted::RefilledBytes,
                u64::try_from(part.1 - part.0).unwrap_or(0),
            );
        }
    }
}

/// The arena takes back `[system, system + length)`: every allotment whose
/// bytes meet it is let go, whatever the memory was handed out for.
pub fn released(system: usize, length: usize) {
    if RANGE[1].load(Ordering::Acquire) == 0 || length == 0 {
        return;
    }
    let mut held = state();
    let Some(state) = held.as_mut() else {
        return;
    };
    for at in state.meeting(system, system.saturating_add(length)) {
        if state.forget(at).is_some() {
            count(Counted::Released, 1);
        }
    }
}

/// The game ended the buffer object `object`: its allotment is let go
/// once no other object stands for it.
pub fn ended(object: usize) {
    if RANGE[1].load(Ordering::Acquire) == 0 || object == 0 {
        return;
    }
    let mut held = state();
    let Some(state) = held.as_mut() else {
        return;
    };
    if state.unhold(object) {
        count(Counted::Ended, 1);
    }
}

/// The address of the allotment the buffer object `object` stands for;
/// none where it stands for none.
pub fn of_object(object: usize) -> Option<u64> {
    if RANGE[1].load(Ordering::Acquire) == 0 || object == 0 {
        return None;
    }
    state().as_ref()?.by_object.get(&object).copied()
}

/// The buffer object `object`, made over the bytes of the allotment at
/// `at`, shares it: the allotment lives while either stands for it, and
/// what either's card address names is the same bytes. Whether there was
/// such an allotment; an allotment `object` stood for before is let go.
pub fn share(object: usize, at: u64) -> bool {
    if RANGE[1].load(Ordering::Acquire) == 0 || object == 0 {
        return false;
    }
    let mut held = state();
    let Some(state) = held.as_mut() else {
        return false;
    };
    if state.by_object.get(&object) == Some(&at) {
        return true;
    }
    state.unhold(object);
    let Some(allotment) = state.allotments.get_mut(&at) else {
        return false;
    };
    allotment.holders += 1;
    state.by_object.insert(object, at);
    true
}

/// Sends on `host`'s copy queue, ahead of a submission, every copy queued
/// before it, once each has its bytes, in the order cut, behind those the
/// sender's passes sent between submissions: the host's queue runs behind
/// them. A copy for an allotment made again since, or let go, is dropped;
/// where every copy was, nothing is sent, and the upload memory they were
/// cut from waits for no send before it is cut again. The parts of its
/// time are counted for the line of what goes ahead of a submission's
/// lists, [`split_micros_taken`].
pub fn send(host: &Host) {
    send_cut(Taking::Submission, |mappings, ups, own| {
        copy_queue::send_mapped(host, mappings, ups, own)
    });
}

/// Sends on `host`'s copy queue, from a sender pass between submissions,
/// the copies queued whose bytes are in, in the order cut up to the first
/// a thread is still taking, behind the tile mappings due, as [`send`]
/// sends them, so the next submission's send finds only what came since:
/// nothing with `RAVANA_ALLOTMENTS_EARLY=0`, where no copy is ready, or
/// while another thread holds the allotments' lock, which it never waits
/// for. Whether any copy or mapping went.
pub fn send_early(host: &Host) -> bool {
    EARLY.on()
        && send_cut(Taking::Early, |mappings, ups, own| {
            copy_queue::send_mapped(host, mappings, ups, own)
        })
}

/// What [`send`] does, the copies put on the copy queue in `pass`, the
/// sender's pass of sends, whose value the pieces are noted taken by;
/// whether any went.
pub fn send_in(pass: &mut copy_queue::Pass, host: &Host) -> bool {
    send_cut(Taking::Pass, |mappings, ups, own| {
        copy_queue::send_in_mapped(pass, host, mappings, ups, own).then(|| pass.value())
    })
}

/// The copies queued that a send `taking` them takes, [`State::sent_until`],
/// once each has its bytes, given to `send` in the order cut with the
/// buffers of their own, those of allotments made again or let go dropped,
/// behind the tile mappings of reserved buffers due, the pieces of arenas
/// noted taken by the value `send` gives and the heaps' tiles mapped to no
/// memory resting behind it, all under the allotments' lock, so a send
/// after it gets a higher value and goes behind it on the copy queue; a
/// sender pass between submissions finding no copy ready does nothing, the
/// mappings left due. A submission's parts timed, [`split_timed`]. Whether
/// any copy or mapping went.
fn send_cut(
    taking: Taking,
    send: impl FnOnce(&[Tile], &[Up<'_>], Vec<Buffer>) -> Option<u64>,
) -> bool {
    if RANGE[1].load(Ordering::Acquire) == 0 {
        return false;
    }
    let began = Instant::now();
    let Some(mut held) = held_for(taking) else {
        return false;
    };
    let locked = Instant::now();
    let Some(until) = held.as_ref().map(|state| state.sent_until(taking)) else {
        return false;
    };
    while held
        .as_ref()
        .is_some_and(|state| !state.taken_before(until))
    {
        held = TAKEN.wait(held).unwrap_or_else(PoisonError::into_inner);
    }
    let waited = Instant::now();
    let Some(state) = held.as_mut() else {
        return false;
    };
    if taking == Taking::Early
        && state
            .queued
            .first()
            .is_none_or(|queued| queued.number >= until)
    {
        return false;
    }
    state.settle();
    let let_go = std::mem::take(&mut state.gone);
    let (sending, kept): (Vec<Queued>, Vec<Queued>) = std::mem::take(&mut state.queued)
        .into_iter()
        .partition(|queued| queued.number < until);
    state.queued = kept;
    let (mappings, freed) = state.mappings();
    let mapped = Instant::now();
    let (allotments, holders) = (&state.allotments, &state.holders);
    let going: Vec<(&Queued, &Holder)> = sending
        .iter()
        .filter(|queued| {
            allotments
                .get(&queued.owner)
                .is_some_and(|allotment| allotment.id == queued.id)
        })
        .filter_map(|queued| holders.get(&queued.slot).map(|holder| (queued, holder)))
        .collect();
    let ups: Vec<Up<'_>> = going
        .iter()
        .map(|&(queued, holder)| Up {
            to: &holder.buffer.resource,
            at: queued.at,
            from: &queued.piece.buffer.resource,
            offset: queued.piece.offset,
            length: queued.length,
        })
        .collect();
    let own: Vec<Buffer> = sending
        .iter()
        .filter(|queued| queued.piece.arena.is_none())
        .map(|queued| queued.piece.buffer.clone())
        .collect();
    let value = send(&mappings, &ups, own).unwrap_or(0);
    #[cfg(test)]
    SENT_TESTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((
            value,
            going.iter().map(|&(queued, _)| queued.number).collect(),
            mappings.len(),
        ));
    let went = u64::try_from(ups.len()).unwrap_or(u64::MAX);
    for queued in &sending {
        state.arenas.taken(queued.piece.arena, value);
    }
    for spot in freed {
        state.pool.rest(value, spot);
    }
    drop(held);
    drop(let_go);
    count(Counted::Sent, went);
    match taking {
        Taking::Early => count(Counted::SentEarly, went),
        Taking::Submission => split_timed([began, locked, waited, mapped, Instant::now()]),
        Taking::Pass => {}
    }
    went > 0 || !mappings.is_empty()
}

/// The buffers of allotments for the ledger: how many there are, the
/// bytes of the card's or the PC's memory they hold, a reserved one's
/// tiles with memory, the bytes of the allotments living in them, those of
/// them no allotment lives in, and the buffers by the share of the memory
/// they hold that allotments take, under a tenth, a quarter, a half, three
/// quarters and the rest.
pub fn holders_filled() -> (u64, u64, u64, u64, [u64; 5]) {
    let held = state();
    let Some(state) = held.as_ref() else {
        return (0, 0, 0, 0, [0; 5]);
    };
    let mut live: HashMap<u32, u64> = HashMap::new();
    for allotment in state.allotments.values() {
        *live.entry(allotment.slot).or_default() += allotment.length;
    }
    let mut filled = [0_u64; 5];
    let (mut bytes, mut used, mut empty) = (0, 0, 0);
    for (slot, holder) in &state.holders {
        let size = holder
            .tiles
            .as_ref()
            .map_or(holder.buffer.size, |reserved| {
                reserved.figures().1 * tiles::TILE
            });
        let taken = live.get(slot).copied().unwrap_or(0);
        bytes += size;
        used += taken;
        if taken == 0 {
            empty += 1;
        }
        let share = taken.saturating_mul(100) / size.max(1);
        let bin = [10, 25, 50, 75]
            .iter()
            .position(|&bound| share < bound)
            .unwrap_or(4);
        filled[bin] += 1;
    }
    let count = u64::try_from(state.holders.len()).unwrap_or(u64::MAX);
    (count, bytes, used, empty, filled)
}

/// The milliseconds an upload arena of the allotments stands idle before
/// it may go on a PC of 16 GiB of memory or less.
const ARENA_IDLE_MS: u64 = 10_000;

/// The upload arenas of the allotments kept whatever stands idle.
const ARENAS_KEPT: usize = 2;

/// On a PC of 16 GiB of memory or less, lets go of the last upload arenas
/// of the allotments idle ten seconds, their submissions finished, two
/// kept, on the releasing thread; the state is looked at only when no one
/// else holds it.
fn trim_arenas() {
    if !ravana_sys::memory::tiered().upload_spare.1 {
        return;
    }
    let gone = match STATE.try_lock() {
        Ok(mut state) => state.as_mut().map_or_else(Vec::new, |state| {
            state.arenas.trim(
                copy_queue::finished(),
                crate::resource::room::now_ms(),
                (ARENA_IDLE_MS, ARENAS_KEPT),
            )
        }),
        Err(_) => Vec::new(),
    };
    if !gone.is_empty() {
        crate::resource::release::elsewhere(gone);
    }
}

/// Lets go of idle upload arenas on a PC of 16 GiB of memory or less, then
/// tells once a meter second what allotments did, when anything did: the
/// allotments made and their kibibytes, those sent again after a fill and
/// their kibibytes, those let go by a release and by their object's end
/// and those of them resting behind a submission published and not yet
/// signalled, the makings refused, the copies sent and of them those the
/// sender's passes sent between submissions, the kibibytes that could not
/// be read, the large buffers let go, the tiles of reserved
/// buffers mapped and mapped to no memory, the heaps made for tiles and
/// let go, and the makings refused for want of one; and the allotments
/// living, their mebibytes, the buffers, the reserved ones among them, the
/// tiles allotments reach, the tiles with memory and the heaps of tiles;
/// the panels handed the bytes the buffers hold in memory, a reserved
/// one's tiles with memory, against the buffers whole.
fn speak(_frames: u64, _long: bool) {
    trim_arenas();
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    if counts.iter().all(|&amount| amount == 0) {
        return;
    }
    let (live, live_bytes, buffers, reserved, (tiles_reached, tiles_held), tile_heaps) =
        state().as_ref().map_or((0, 0, 0, 0, (0, 0), 0), |state| {
            let tiled: Vec<(u64, u64, u64)> = state
                .holders
                .values()
                .filter_map(|holder| holder.tiles.as_ref().map(tiles::Tiles::figures))
                .collect();
            (
                state.allotments.len(),
                state
                    .allotments
                    .values()
                    .map(|allotment| allotment.length)
                    .sum::<u64>(),
                state.holders.len(),
                tiled.len(),
                tiled.iter().fold((0, 0), |(reached, held), figures| {
                    (reached + figures.0, held + figures.1)
                }),
                state.pool.heaps(),
            )
        });
    let (held, whole) = state().as_ref().map_or((0, 0), |state| {
        state
            .holders
            .values()
            .fold((0, 0), |(held, whole), holder| {
                let size = holder.buffer.size;
                let backed = holder
                    .tiles
                    .as_ref()
                    .map_or(size, |tiled| tiled.figures().1 * tiles::TILE);
                (held + backed, whole + size)
            })
    });
    crate::output::overlay::allotments_second(held, whole);
    let at = |what: Counted| counts[what as usize];
    tracing::info!(
        target: "d3d12",
        made = at(Counted::Made),
        made_kib = at(Counted::MadeBytes) >> 10,
        refilled = at(Counted::Refilled),
        refilled_kib = at(Counted::RefilledBytes) >> 10,
        released = at(Counted::Released),
        ended = at(Counted::Ended),
        behind = at(Counted::Behind),
        refused = at(Counted::Refused),
        sent = at(Counted::Sent),
        sent_early = at(Counted::SentEarly),
        unread_kib = at(Counted::Unread) >> 10,
        in_pc = at(Counted::InPc),
        let_go = at(Counted::LetGo),
        tiles_mapped = at(Counted::TilesMapped),
        tiles_unmapped = at(Counted::TilesUnmapped),
        tile_heaps_made = at(Counted::TileHeaps),
        tile_heaps_gone = at(Counted::TileHeapsGone),
        tiles_refused = at(Counted::TilesRefused),
        live,
        live_mib = live_bytes >> 20,
        buffers,
        reserved,
        tiles = tiles_reached,
        tiles_mib = (tiles_reached * tiles::TILE) >> 20,
        tiles_held = tiles_held,
        tiles_held_mib = (tiles_held * tiles::TILE) >> 20,
        tile_heaps,
        tile_heaps_mib = (tile_heaps * tiles::HEAP_BYTES) >> 20,
        "streamed buffers' allotments on the card in the last second, the copies the sender's passes sent between submissions among those sent (RAVANA_STREAMED_BUFFERS, RAVANA_ALLOTTED_TILES, RAVANA_ALLOTMENTS_EARLY)"
    );
}

#[cfg(test)]
mod tests;
