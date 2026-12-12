//! Why instances name no host structure: the bottom-level addresses the
//! card's tally sampled of such instances, each one's in turn over the
//! sample's places, sorted when the structures' report speaks
//! by what the book of host structures, the title's blocks of structure
//! memory, the structures ended lately and what the book did to each
//! address since the start say of each, counted since the start with the
//! last address of each reason, for a line of the report. The book tells
//! here of every bottom level it puts and of every one it takes out as
//! another is put over part of its bytes, with that other, and each
//! refusal tells the address it refused.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use super::Structure;

/// Why an instance names no host structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Why {
    /// Its address is 0: it names nothing.
    Zero,
    /// A top level stands at its address.
    Top,
    /// A bottom level stands at its address by the time it is sorted:
    /// built after the top level naming it was recorded.
    Late,
    /// Its address lies inside a structure's span, past its start.
    Inside,
    /// A structure ended there lately, its memory given back.
    Ended,
    /// The bottom level there was taken out as another structure was put
    /// over part of its bytes.
    Evicted,
    /// A build or copy there was refused.
    Refused,
    /// It lies in a block of the title's structure memory where nothing
    /// was built.
    Unbuilt,
    /// No bottom level was put there since the start, as far as the
    /// addresses kept reach.
    Unput,
    /// None of these.
    Other,
}

/// The reasons, in the order the counts keep them.
const WHYS: [Why; 10] = [
    Why::Zero,
    Why::Top,
    Why::Late,
    Why::Inside,
    Why::Ended,
    Why::Evicted,
    Why::Refused,
    Why::Unbuilt,
    Why::Unput,
    Why::Other,
];

/// The instances counted by reason since the start.
static COUNTS: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// The last address counted for each reason.
static LAST: [AtomicU64; 10] = [const { AtomicU64::new(0) }; 10];

/// The places of the card's tally whose sampled addresses were sorted.
static SEEN: AtomicU32 = AtomicU32::new(0);

/// The addresses of structures ended as the title gave their memory back,
/// until [`KEPT`] of them, then afresh.
static ENDED: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

/// The addresses a build or copy was refused at, until [`KEPT`] of them,
/// then afresh.
static REFUSED: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

/// The addresses bottom levels were put at, until [`PUT_KEPT`] of them,
/// then afresh.
static PUT: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

/// The bottom levels taken out as another structure was put over part of
/// their bytes, by address, each with the eviction that took it out, until
/// [`KEPT`] of them, then afresh.
static EVICTED: Mutex<Option<HashMap<u64, Eviction>>> = Mutex::new(None);

/// The evictions since the start, by the level of the structure put over:
/// bottom, then top.
static EVICTIONS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The last eviction.
static LAST_EVICTION: Mutex<Option<Eviction>> = Mutex::new(None);

/// The addresses ended, refused or taken out kept at most.
const KEPT: usize = 1 << 16;

/// The addresses put kept at most.
const PUT_KEPT: usize = 1 << 18;

/// A bottom level taken out as another structure was put over part of its
/// bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Eviction {
    /// The title address of the bottom level taken out, and its span.
    pub(super) evicted: (u64, u64),
    /// The title address of the structure put over it, its span, and
    /// whether it is a top level.
    pub(super) by: (u64, u64, bool),
}

/// Adds `address` to the set `kept`, made afresh past `most` addresses.
fn keep(kept: &Mutex<Option<HashSet<u64>>>, most: usize, address: u64) {
    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
    let set = kept.get_or_insert_with(HashSet::new);
    if set.len() >= most && !set.contains(&address) {
        set.clear();
    }
    set.insert(address);
}

/// Whether the set `kept` holds `address`.
fn holds(kept: &Mutex<Option<HashSet<u64>>>, address: u64) -> bool {
    kept.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|set| set.contains(&address))
}

/// Notes the structures ended at `addresses`.
pub(super) fn ended(addresses: &[u64]) {
    if addresses.is_empty() {
        return;
    }
    let mut kept = ENDED.lock().unwrap_or_else(PoisonError::into_inner);
    let set = kept.get_or_insert_with(HashSet::new);
    if set.len() + addresses.len() > KEPT {
        set.clear();
    }
    set.extend(addresses.iter().copied());
}

/// Notes a build or copy refused at `address`.
pub(super) fn refused(address: u64) {
    keep(&REFUSED, KEPT, address);
}

/// Notes a bottom level put at `address`, which no end, refusal or
/// eviction there before tells of any more.
pub(super) fn put(address: u64) {
    keep(&PUT, PUT_KEPT, address);
    for kept in [&ENDED, &REFUSED] {
        if let Some(set) = kept.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            set.remove(&address);
        }
    }
    if let Some(map) = EVICTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
    {
        map.remove(&address);
    }
}

/// Notes the bottom level at `evicted`'s address, of its span, taken out
/// as the structure `by`, at its address with its span and whether it is a
/// top level, was put over part of its bytes.
pub(super) fn evicted(evicted: (u64, u64), by: (u64, u64, bool)) {
    let eviction = Eviction { evicted, by };
    EVICTIONS[usize::from(by.2)].fetch_add(1, Ordering::Relaxed);
    *LAST_EVICTION.lock().unwrap_or_else(PoisonError::into_inner) = Some(eviction);
    let mut kept = EVICTED.lock().unwrap_or_else(PoisonError::into_inner);
    let map = kept.get_or_insert_with(HashMap::new);
    if map.len() >= KEPT && !map.contains_key(&evicted.0) {
        map.clear();
    }
    map.insert(evicted.0, eviction);
}

/// The eviction that took out the bottom level at `address` last, as far
/// as the addresses kept reach.
pub(super) fn eviction_of(address: u64) -> Option<Eviction> {
    EVICTED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|map| map.get(&address).copied())
}

/// Why the instance naming `address` names no structure of `book`, with
/// the title's `blocks` of structure memory by address and size.
pub(super) fn why(
    book: &BTreeMap<u64, Structure>,
    blocks: &BTreeMap<u64, u64>,
    address: u64,
) -> Why {
    if address == 0 {
        return Why::Zero;
    }
    match book.get(&address) {
        Some(structure) if structure.top => return Why::Top,
        Some(_) => return Why::Late,
        None => {}
    }
    if book
        .range(..address)
        .next_back()
        .is_some_and(|(&start, structure)| address < start.saturating_add(structure.span))
    {
        return Why::Inside;
    }
    if holds(&ENDED, address) {
        return Why::Ended;
    }
    if eviction_of(address).is_some() {
        return Why::Evicted;
    }
    if holds(&REFUSED, address) {
        return Why::Refused;
    }
    if blocks
        .range(..=address)
        .next_back()
        .is_some_and(|(&start, &size)| address < start.saturating_add(size))
    {
        return Why::Unbuilt;
    }
    if holds(&PUT, address) {
        return Why::Other;
    }
    Why::Unput
}

/// Where [`WHYS`] keeps `why`.
pub(super) fn place(why: Why) -> usize {
    WHYS.iter()
        .position(|&each| each == why)
        .unwrap_or(WHYS.len() - 1)
}

/// Counts an instance naming `address` for `why`.
pub(super) fn count(why: Why, address: u64) {
    let place = place(why);
    COUNTS[place].fetch_add(1, Ordering::Relaxed);
    LAST[place].store(address, Ordering::Relaxed);
}

/// Sorts by why the addresses the card's tally sampled since the last
/// sort, each counted, by what `book` and the title's `blocks` of
/// structure memory say of it now.
pub(super) fn sort_sampled(book: &BTreeMap<u64, Structure>, blocks: &BTreeMap<u64, u64>) {
    let (_, turns) = super::instances::missed();
    let seen = SEEN.swap(turns, Ordering::Relaxed);
    for address in super::instances::sampled(seen, turns) {
        count(why(book, blocks, address), address);
    }
}

/// The counts by reason since the start and the last address of each, in
/// [`Why`]'s order.
pub(super) fn figures() -> ([u64; 10], [u64; 10]) {
    (
        COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed)),
        LAST.each_ref().map(|last| last.load(Ordering::Relaxed)),
    )
}

/// The evictions since the start by the level of the structure put over,
/// bottom then top, and the last one.
pub(super) fn evictions() -> ([u64; 2], Option<Eviction>) {
    (
        EVICTIONS
            .each_ref()
            .map(|count| count.load(Ordering::Relaxed)),
        *LAST_EVICTION.lock().unwrap_or_else(PoisonError::into_inner),
    )
}
