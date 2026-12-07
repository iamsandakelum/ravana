//! Why instances name no host structure: the bottom-level addresses the
//! card's tally sampled of such instances, one of each group of the
//! instance pass that had one, sorted when the structures' report speaks
//! by what the book of host structures, the title's blocks of structure
//! memory and the structures ended lately say of each, counted since the
//! start with the last address of each reason, for a line of the report.

use std::collections::{BTreeMap, HashSet};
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
    /// It lies in a block of the title's structure memory where nothing
    /// was built.
    Unbuilt,
    /// None of these.
    Other,
}

/// The reasons, in the order the counts keep them.
const WHYS: [Why; 7] = [
    Why::Zero,
    Why::Top,
    Why::Late,
    Why::Inside,
    Why::Ended,
    Why::Unbuilt,
    Why::Other,
];

/// The instances counted by reason since the start.
static COUNTS: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// The last address counted for each reason.
static LAST: [AtomicU64; 7] = [const { AtomicU64::new(0) }; 7];

/// The groups of the card's tally whose sampled addresses were sorted.
static SEEN: AtomicU32 = AtomicU32::new(0);

/// The addresses of structures ended as the title gave their memory back,
/// until [`ENDED_KEPT`] of them, then afresh.
static ENDED: Mutex<Option<HashSet<u64>>> = Mutex::new(None);

/// The ended addresses kept at most.
const ENDED_KEPT: usize = 1 << 16;

/// Notes the structures ended at `addresses`.
pub(super) fn ended(addresses: &[u64]) {
    if addresses.is_empty() {
        return;
    }
    let mut kept = ENDED.lock().unwrap_or_else(PoisonError::into_inner);
    let set = kept.get_or_insert_with(HashSet::new);
    if set.len() + addresses.len() > ENDED_KEPT {
        set.clear();
    }
    set.extend(addresses.iter().copied());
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
    let was_ended = ENDED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|set| set.contains(&address));
    if was_ended {
        return Why::Ended;
    }
    if blocks
        .range(..=address)
        .next_back()
        .is_some_and(|(&start, &size)| address < start.saturating_add(size))
    {
        return Why::Unbuilt;
    }
    Why::Other
}

/// Counts an instance naming `address` for `why`.
pub(super) fn count(why: Why, address: u64) {
    let place = WHYS
        .iter()
        .position(|&each| each == why)
        .unwrap_or(WHYS.len() - 1);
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
pub(super) fn figures() -> ([u64; 7], [u64; 7]) {
    (
        COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed)),
        LAST.each_ref().map(|last| last.load(Ordering::Relaxed)),
    )
}
