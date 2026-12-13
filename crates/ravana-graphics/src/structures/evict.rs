//! Bottom levels no top level named lately let go while host structures
//! press on the card, the least lately named first, and built again once a
//! top level names one again, unless `RAVANA_RT_EVICT_UNNAMED=0`. Each
//! instance pass marks the bottom levels it finds with the frame its top
//! level was recorded at, and a range's slot takes the frame it is taken
//! at (`stamps`), so a bottom level's mark tells the frame a top level last
//! named it, or that it was made. At most once a second, with the card's
//! use past its target, the bottom levels in the book unnamed for
//! [`IDLE_FRAMES`] or more go, the oldest mark first, until what their
//! ranges and copies take covers the excess: the memory host structures'
//! ranges and copies take past [`AIM`] of their quarter of the target, or
//! the card's use past its budget, whichever is more. Their memory goes
//! once the top levels built while they stood, which hold it, are built
//! again and the lists that used them are reset, and the room it leaves
//! serves the next builds (`RAVANA_RT_FREE_ROOM`). Each is remembered with
//! the job that built it last at its address; once the card's sample of
//! what instances named and found nothing at names one, the frame's budget
//! builds it again first (`budget`), a rehydrate restored from the cache
//! where it holds it, and a copy whose source was let go builds that
//! source first. One whose memory the title gives back or releases, or at
//! whose address a bottom level is put, is forgotten; past [`KEPT`] the
//! oldest are.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};

use super::book::BOOK;
use super::budget::Held;
use super::{Rebuild, instances, positions, slabs, stamps};

/// Whether bottom levels no top level named lately go while host
/// structures press on the card: `RAVANA_RT_EVICT_UNNAMED`, on unless 0.
static EVICT: Flag = Flag::new("RAVANA_RT_EVICT_UNNAMED", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// The bytes a test on this thread lets go and the frames a bottom
    /// level must have gone unnamed, in place of what the card's use asks;
    /// none for every other test, which lets none go.
    pub(super) static TESTED: std::cell::Cell<Option<(u64, u32)>> = const { std::cell::Cell::new(None) };
}

/// The frames a bottom level goes unnamed before it may be let go.
const IDLE_FRAMES: u32 = 900;

/// The milliseconds between looks at what to let go.
const EVERY_MS: u64 = 1_000;

/// The bottom levels let go that are remembered at most.
const KEPT: usize = 1 << 16;

/// The share of their quarter of the card's target host structures' ranges
/// and copies are let down to: three quarters.
const AIM: (u64, u64) = (3, 4);

/// Where [`COUNTS`] counts the bottom levels let go.
const LET_GO: usize = 0;

/// Where it counts the bytes their ranges and copies took.
const LET_GO_BYTES: usize = 1;

/// Where it counts those built again as named.
const BUILT_AGAIN: usize = 2;

/// Since the start: bottom levels let go, the bytes their ranges and
/// copies took, and those built again as named.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// When the last look was, by the room's clock.
static LOOKED: AtomicU64 = AtomicU64::new(0);

/// A bottom level let go: what builds it again, the turn it was let go
/// at, and the number of the title's call that put it (`order`).
type Gone = (Arc<Rebuild>, u64, u64);

/// The bottom levels let go and not built again.
struct Evicted {
    /// Each by title address.
    by_address: BTreeMap<u64, Gone>,
    /// The addresses by the turn each was let go at.
    by_turn: BTreeMap<u64, u64>,
    /// The last turn given.
    turn: u64,
}

impl Evicted {
    /// Forgets the one at `at`; what built it again, where it was there.
    fn take(&mut self, at: u64) -> Option<Arc<Rebuild>> {
        let (rebuild, turn, _) = self.by_address.remove(&at)?;
        self.by_turn.remove(&turn);
        Some(rebuild)
    }
}

/// The bottom levels let go and not built again.
static EVICTED: Mutex<Evicted> = Mutex::new(Evicted {
    by_address: BTreeMap::new(),
    by_turn: BTreeMap::new(),
    turn: 0,
});

/// Lets go of the bottom levels unnamed lately that what the card's use
/// asks now calls for ([`asked`]).
pub(super) fn run() {
    if let Some((bytes, idle)) = asked().filter(|&(bytes, _)| bytes > 0) {
        let_go(bytes, idle);
    }
}

/// The bytes of bottom levels to let go now and the frames one must have
/// gone unnamed: [`excess`] and [`IDLE_FRAMES`], at most once every
/// [`EVERY_MS`]; none with `RAVANA_RT_EVICT_UNNAMED=0`, and in a test none
/// unless its thread asks.
fn asked() -> Option<(u64, u32)> {
    if cfg!(test) {
        return tested();
    }
    if !EVICT.on() {
        return None;
    }
    let now = crate::resource::room::now_ms();
    let looked = LOOKED.load(Ordering::Relaxed);
    if now < looked.saturating_add(EVERY_MS)
        || LOOKED
            .compare_exchange(looked, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_err()
    {
        return None;
    }
    Some((excess(), IDLE_FRAMES))
}

/// What a test on this thread asks of [`asked`].
#[cfg(test)]
fn tested() -> Option<(u64, u32)> {
    TESTED.get()
}

/// Nothing: outside the tests no thread asks in their place.
#[cfg(not(test))]
const fn tested() -> Option<(u64, u32)> {
    None
}

/// The bytes of bottom levels to let go now: with the card's use past its
/// target, what host structures' ranges and copies take past [`AIM`] of
/// their quarter of it, or the card's use past its budget, whichever is
/// more; none otherwise, or with no budget known.
fn excess() -> u64 {
    let target = crate::resource::room::target();
    let [(in_use, _), _] = crate::resource::room::accounts();
    if target == 0 || in_use <= target {
        return 0;
    }
    let taken = slabs::taken().saturating_add(positions::figures().1);
    let (share, of) = AIM;
    let aim = target / 4 / of * share;
    taken
        .saturating_sub(aim)
        .max(in_use.saturating_sub(crate::resource::room::budget()))
}

/// Lets go of the bottom levels in the book that no top level named for
/// `idle` frames or more, those with a job to build them again, the least
/// lately named first, until what their ranges and copies take passes
/// `bytes`: each taken out of the book, as the title's memory still holds
/// it, remembered and counted.
fn let_go(bytes: u64, idle: u32) {
    let now = stamps::mark_now();
    let mut book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut unnamed: Vec<(u32, u64)> = book
        .iter()
        .filter(|(_, structure)| structure.rebuild.is_some())
        .filter_map(|(&at, structure)| {
            let age = now.wrapping_sub(stamps::marked(structure.range.slot())?);
            (age >= idle && age < u32::MAX / 2).then_some((age, at))
        })
        .collect();
    unnamed.sort_unstable_by(|one, other| other.cmp(one));
    let (mut freed, mut gone) = (0_u64, Vec::new());
    for (_, at) in unnamed {
        if freed >= bytes {
            break;
        }
        let Some(structure) = book.remove(&at) else {
            continue;
        };
        instances::changed();
        let copy = structure.copy.as_ref().map_or(0, |piece| piece.len());
        freed = freed.saturating_add(structure.range.len().saturating_add(copy));
        let born = structure.born;
        gone.extend(structure.rebuild.map(|rebuild| (at, rebuild, born)));
    }
    drop(book);
    COUNTS[LET_GO].fetch_add(u64::try_from(gone.len()).unwrap_or(0), Ordering::Relaxed);
    COUNTS[LET_GO_BYTES].fetch_add(freed, Ordering::Relaxed);
    remember(gone);
}

/// Remembers the bottom levels `gone`, each by title address with what
/// builds it again and the number of the call that put it, the oldest
/// forgotten past [`KEPT`].
fn remember(gone: Vec<(u64, Arc<Rebuild>, u64)>) {
    if gone.is_empty() {
        return;
    }
    let mut evicted = EVICTED.lock().unwrap_or_else(PoisonError::into_inner);
    for (at, rebuild, born) in gone {
        evicted.turn += 1;
        let turn = evicted.turn;
        evicted.take(at);
        evicted.by_address.insert(at, (rebuild, turn, born));
        evicted.by_turn.insert(turn, at);
    }
    while evicted.by_address.len() > KEPT {
        let Some((_, oldest)) = evicted.by_turn.pop_first() else {
            break;
        };
        evicted.by_address.remove(&oldest);
    }
}

/// The jobs that build again the bottom levels let go at `addresses`, each
/// held as a build with its inputs read from the title's memory once
/// recorded, forgotten and counted; none for an address none was let go at.
pub(super) fn revived(addresses: &[u64]) -> Vec<Held> {
    if addresses.is_empty() {
        return Vec::new();
    }
    let mut evicted = EVICTED.lock().unwrap_or_else(PoisonError::into_inner);
    if evicted.by_address.is_empty() {
        return Vec::new();
    }
    let held: Vec<Held> = addresses
        .iter()
        .filter_map(|&at| evicted.take(at))
        .map(|rebuild| (rebuild.0.clone(), rebuild.1, None))
        .collect();
    drop(evicted);
    COUNTS[BUILT_AGAIN].fetch_add(u64::try_from(held.len()).unwrap_or(0), Ordering::Relaxed);
    held
}

/// Forgets the bottom levels let go at title addresses from `start` up to
/// `end` that calls numbered before `before` put: their memory went back,
/// or another is put there.
pub(super) fn forget(start: u64, end: u64, before: u64) {
    let mut evicted = EVICTED.lock().unwrap_or_else(PoisonError::into_inner);
    if evicted.by_address.is_empty() {
        return;
    }
    let gone: Vec<u64> = evicted
        .by_address
        .range(start..end)
        .filter(|(_, (_, _, born))| *born < before)
        .map(|(&at, _)| at)
        .collect();
    for at in gone {
        evicted.take(at);
    }
}

/// Since the start: the bottom levels let go, the bytes their ranges and
/// copies took, those built again as named; and those remembered now.
pub(super) fn figures() -> ([u64; 3], usize) {
    let counts = COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed));
    let remembered = EVICTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .by_address
        .len();
    (counts, remembered)
}
