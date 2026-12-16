//! The book of host structures, by the title address each was built at,
//! as the card finds them in the order it runs lists. The card runs the
//! lists Ravana sends to its queue in the order they are sent, so what a
//! list does to the book, a structure built, copied or compacted at an
//! address or taken out there, is kept with the list (`Pending`) and seen
//! by that list alone, in the order it recorded its work, until the list
//! is sent; then it becomes the book's, seen by every list recorded after,
//! which the card runs after it. A list reset without being sent drops
//! what it did. The tables of the bottom levels standing that a list's top
//! levels read are filled as it is sent (`instances`), each from the book
//! with the list's own changes made before that top level, so a top level
//! names no bottom level the card has not built yet in its order. Each
//! list counts the bottom levels it put until it is sent or let go, so a
//! table made with `RAVANA_RT_AT_CALL` on, every build of a call going at
//! once, takes room for those other lists may send before it. Lists
//! Ravana records and runs at once are sent so by [`submitted`] before
//! they run. Where the title gives its memory back the book changes once
//! every list holding work of a structure call made before it is sent or
//! let go (`order`): a list holds its calls open until then, and each
//! structure it puts keeps its call's number, so a bottom level put after
//! a newer one at its address is dropped, none takes out a newer one over
//! its bytes and a refusal takes out none newer; with
//! `RAVANA_RT_GIVE_BACKS_IN_ORDER=0` it changes at the give-back's call,
//! numbers aside. A top level put at an address makes its table what its
//! range and its instance array hold, a copy of one the tables its source's
//! hold then, so each holds what the card finds named in it once it has
//! run the lists sent; the list making the change keeps the tables they
//! held before until its reset, as the lists sent before it, which the
//! card runs first, may read what those name. A top level put on a list
//! not sent yet is noted until the list is sent or let go, so a dispatch
//! binding its address from the book meanwhile is counted, and a bottom
//! level the frame's budget gave on a list not sent yet is noted with its
//! job until the list is sent or let go, so a copy recorded on another
//! list meanwhile builds its source again (`RAVANA_RT_COPY_SOURCES_AGAIN`).
//! With `RAVANA_ORDERED_NAMES=0` the book changes as the work is recorded
//! and a table is filled as its top level is, as before.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};

use super::budget::Held;
use super::frozen::Usable;
use super::instances::Fill;
use super::order::{self, Called};
use super::positions::Piece;
use super::slabs::Range;
use super::{Kept, Structure, frozen, instances, nameless, overlapping};
use crate::list::host::HostList;

/// The book as the card will find it once it has run the lists sent so far.
pub(super) static BOOK: Mutex<BTreeMap<u64, Structure>> = Mutex::new(BTreeMap::new());

/// Whether what a list does to the book is seen by other lists only once
/// the list is sent: `RAVANA_ORDERED_NAMES`, on unless 0.
static ORDERED: Flag = Flag::new("RAVANA_ORDERED_NAMES", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread has the book change as the work is
    /// recorded, as the switch at 0 has it; off for every other test.
    pub(super) static UNORDERED_TESTED: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// Whether what a list does to the book waits for the list to be sent:
/// the switch, and in a test unless its thread turned it off.
pub(super) fn ordered() -> bool {
    #[cfg(test)]
    if UNORDERED_TESTED.get() {
        return false;
    }
    ORDERED.on()
}

/// The book, locked.
fn locked() -> std::sync::MutexGuard<'static, BTreeMap<u64, Structure>> {
    BOOK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A change a list made to the book.
#[derive(Debug)]
enum Change {
    /// A structure put at a title address.
    Put(u64, Structure),
    /// A copy of a structure put at a title address, with its source's
    /// range and instance array, whose tables it takes as the card finds
    /// them as it runs the copy.
    Copied(u64, Structure, Arc<Range>, Option<Arc<Piece>>),
    /// What stood at a title address taken out, unless put by a call
    /// numbered after the one given.
    Remove(u64, u64),
    /// The bottom level at a title address, while it still lies in the
    /// first range, given the second with the stamp its slot takes.
    Swap(u64, Arc<Range>, Arc<Range>, u32),
}

/// What a list did to the book and has not sent yet.
#[derive(Debug, Default)]
pub(crate) struct Pending {
    /// The changes, in the order recorded.
    changes: Vec<Change>,
    /// What they leave at each title address they reached: a structure, or
    /// none where one was taken out.
    view: BTreeMap<u64, Option<Structure>>,
    /// The bytes from the title of each structure its view holds, by title
    /// address.
    spans: BTreeMap<u64, u64>,
    /// The tables its top levels read, each with the count of changes
    /// recorded before it, filled as the list is sent.
    tables: Vec<(usize, Arc<Fill>)>,
    /// The witnesses of the held builds' inputs it copies, marked as the
    /// list is sent (`frozen`).
    witnesses: Vec<frozen::Witness>,
    /// The chunk of the ring its snapshots are carved from while it is
    /// recorded, let go as it is sent or reset (`frozen`).
    chunk: Option<Arc<frozen::Chunk>>,
    /// The top levels it put, noted until it is sent or let go.
    unsent: Vec<Unsent>,
    /// The title's structure calls whose work it recorded, open until it
    /// is sent or let go (`order`).
    calls: Vec<Called>,
    /// The number of the call whose work it records now, which what it
    /// puts keeps; 0 for none.
    current: u64,
    /// The bottom levels the frame's budget gave on it, noted until it is
    /// sent or let go.
    handed: Vec<Handing>,
    /// The bottom levels it put, counted among those of every list not
    /// sent yet until it is sent or let go.
    puts: Puts,
}

impl Pending {
    /// Whether it holds nothing to send.
    pub(crate) fn is_empty(&self) -> bool {
        self.changes.is_empty() && self.tables.is_empty() && self.witnesses.is_empty()
    }
}

/// The bottom levels put on lists not sent yet, every list's together.
static UNSENT_PUTS: AtomicUsize = AtomicUsize::new(0);

/// The entries a table filled as its list is sent takes room for with
/// `RAVANA_RT_AT_CALL` on, past those the book and every list not sent yet
/// reach: the bottom levels lists recorded after it may put and send
/// first, an area streaming in at once.
pub(super) const AHEAD: usize = 8_192;

/// The bottom levels a list put and has not sent, counted in
/// [`UNSENT_PUTS`] until the list is sent or let go.
#[derive(Debug, Default)]
struct Puts(usize);

impl Puts {
    /// Counts one more.
    fn add(&mut self) {
        self.0 += 1;
        UNSENT_PUTS.fetch_add(1, Ordering::Relaxed);
    }
}

impl Drop for Puts {
    fn drop(&mut self) {
        UNSENT_PUTS.fetch_sub(self.0, Ordering::Relaxed);
    }
}

/// The bottom levels put on lists not sent yet, every list's together.
pub(super) fn unsent_puts() -> usize {
    UNSENT_PUTS.load(Ordering::Relaxed)
}

/// The bottom levels the frame's budget gave on lists not sent yet, by
/// title address, each with the number of the list it was given on.
static HANDED: Mutex<BTreeMap<u64, (u64, Held)>> = Mutex::new(BTreeMap::new());

/// A bottom level noted in [`HANDED`] for the list numbered `list`, let go
/// of as that list is sent or let go.
#[derive(Debug)]
struct Handing {
    /// Its title address.
    at: u64,
    /// The number of the list it was given on.
    list: u64,
}

impl Drop for Handing {
    fn drop(&mut self) {
        let mut handed = HANDED.lock().unwrap_or_else(PoisonError::into_inner);
        if handed
            .get(&self.at)
            .is_some_and(|(list, _)| *list == self.list)
        {
            handed.remove(&self.at);
        }
    }
}

/// Notes the bottom levels `given`, each a job, whether it is a rehydrate
/// and its inputs as kept at its call, that the frame's budget gave on
/// `list`, until the list is sent or let go: a copy recorded meanwhile on
/// another list builds its source again from them ([`handed_elsewhere`]).
pub(super) fn handed(list: &mut HostList, given: &[Held]) {
    let number = list.number();
    let noted: Vec<Handing> = {
        let mut handed = HANDED.lock().unwrap_or_else(PoisonError::into_inner);
        given
            .iter()
            .map(|held| {
                let at = held.0.destination;
                handed.insert(at, (number, held.clone()));
                Handing { at, list: number }
            })
            .collect()
    };
    list.structures_mut().handed.extend(noted);
}

/// The bottom level the frame's budget gave at title address `at` on a
/// list other than `list`, not sent yet: its job, whether it is a
/// rehydrate, and its inputs as kept at its call where `list` may read
/// them, else none of them.
pub(super) fn handed_elsewhere(list: &HostList, at: u64) -> Option<Held> {
    let number = list.number();
    let handed = HANDED.lock().unwrap_or_else(PoisonError::into_inner);
    let (_, (job, rehydrate, kept)) = handed.get(&at).filter(|(given, _)| *given != number)?;
    let kept = kept
        .as_ref()
        .filter(|kept| kept.usable_on(number) == Usable::Yes)
        .cloned();
    Some((job.clone(), *rehydrate, kept))
}

/// The card addresses of the ranges of the top levels put at each title
/// address on lists not sent yet, one for each.
static UNSENT: Mutex<BTreeMap<u64, Vec<u64>>> = Mutex::new(BTreeMap::new());

/// A top level put at a title address on a list not sent yet, noted in
/// [`UNSENT`] until the list is sent or let go.
#[derive(Debug)]
struct Unsent {
    /// The title address.
    at: u64,
    /// The card address of its range.
    gpu: u64,
}

impl Unsent {
    /// Notes a top level put at title address `at` in the range at card
    /// address `gpu`.
    fn noted(at: u64, gpu: u64) -> Self {
        UNSENT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(at)
            .or_default()
            .push(gpu);
        Self { at, gpu }
    }
}

impl Drop for Unsent {
    fn drop(&mut self) {
        let mut unsent = UNSENT.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(ranges) = unsent.get_mut(&self.at) else {
            return;
        };
        if let Some(place) = ranges.iter().position(|&gpu| gpu == self.gpu) {
            ranges.swap_remove(place);
        }
        if ranges.is_empty() {
            unsent.remove(&self.at);
        }
    }
}

/// Whether a top level put at title address `at` waits on a list not sent
/// yet, and whether one of those lies elsewhere than the range at card
/// address `bound`.
pub(super) fn unsent(at: u64, bound: u64) -> (bool, bool) {
    UNSENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&at)
        .map_or((false, false), |ranges| {
            (true, ranges.iter().any(|&gpu| gpu != bound))
        })
}

/// The structure the work recorded next on `list` finds at title address
/// `at`: the list's own last change there, else the book's.
pub(super) fn get(list: &HostList, at: u64) -> Option<Structure> {
    match list.structures().view.get(&at) {
        Some(own) => own.clone(),
        None => locked().get(&at).cloned(),
    }
}

/// Whether `list`'s own changes took out the structure at title address
/// `at`, so the work it records next finds none there.
pub(super) fn ended_on(list: &HostList, at: u64) -> bool {
    matches!(list.structures().view.get(&at), Some(None))
}

/// Whether a top level put at title address `at` waits on a list not sent
/// yet.
pub(super) fn waiting(at: u64) -> bool {
    UNSENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains_key(&at)
}

/// Whether the work recorded next on `list` finds title address `at` among
/// the list's own changes, not in the book.
pub(super) fn own(list: &HostList, at: u64) -> bool {
    list.structures().view.contains_key(&at)
}

/// Notes that the work recorded next on `list` is the title's structure
/// call `call`, which the list holds open until it is sent or let go and
/// whose number what it puts keeps; none, Ravana's own work or the switch
/// of `order` at 0, numbers it 0.
pub(super) fn calling(list: &mut HostList, call: Option<Called>) {
    let pending = list.structures_mut();
    pending.current = call.as_ref().map_or(0, Called::number);
    pending.calls.extend(call);
}

/// The number of the title's call whose work `list` records now; 0 for
/// none ([`calling`]).
pub(super) fn current(list: &HostList) -> u64 {
    list.structures().current
}

/// Puts `structure` at title address `at` for the work recorded next on
/// `list`, the structures whose bytes meet its own taken out there too,
/// those at addresses the list's own work reached judged as that work
/// left them; the book's once the list is sent, or at once with the
/// switch at 0. A top level's range and instance array then hold its
/// table ([`name`]). It keeps the number of the call recorded.
pub(super) fn put(list: &mut HostList, at: u64, mut structure: Structure) {
    structure.born = list.structures().current;
    if !ordered() {
        let mut displaced = Vec::new();
        let held = structure.held.clone();
        name(&structure, (held.clone(), held), &mut displaced);
        put_in(&mut locked(), at, structure);
        keep(list, displaced);
        return;
    }
    viewed(list, at, &structure);
    let pending = list.structures_mut();
    if structure.top {
        pending
            .unsent
            .push(Unsent::noted(at, structure.range.gpu()));
    } else {
        pending.puts.add();
    }
    pending.changes.push(Change::Put(at, structure));
}

/// Puts `structure` at title address `at` for the work recorded next on
/// `list` as [`put`] does, a copy of the structure lying in the range
/// `range` with the instance array `array`: its range and its array then
/// hold what the card finds named in those as it runs the copy, its own
/// table that of the range ([`copy_named`]). It keeps the number of the
/// call recorded.
pub(super) fn copied(
    list: &mut HostList,
    at: u64,
    mut structure: Structure,
    (range, array): (Arc<Range>, Option<Arc<Piece>>),
) {
    structure.born = list.structures().current;
    if !ordered() {
        let mut displaced = Vec::new();
        let named = copy_named(&mut structure, (&range, array.as_deref()));
        name(&structure, named, &mut displaced);
        put_in(&mut locked(), at, structure);
        keep(list, displaced);
        return;
    }
    viewed(list, at, &structure);
    let pending = list.structures_mut();
    if structure.top {
        pending
            .unsent
            .push(Unsent::noted(at, structure.range.gpu()));
    } else {
        pending.puts.add();
    }
    pending
        .changes
        .push(Change::Copied(at, structure, range, array));
}

/// Puts `structure` at title address `at` in the view of `list`'s own
/// changes, the structures whose bytes meet its own taken out there too,
/// those at addresses the list's own work reached judged as that work
/// left them.
fn viewed(list: &mut HostList, at: u64, structure: &Structure) {
    let span = (at, structure.span);
    let pending = list.structures_mut();
    let mut gone = overlapping(&*locked(), |other| other.span, span);
    gone.retain(|other| !pending.view.contains_key(other));
    gone.extend(overlapping(&pending.spans, |&span| span, span));
    for other in gone {
        pending.view.insert(other, None);
        pending.spans.remove(&other);
    }
    pending.spans.insert(at, structure.span);
    pending.view.insert(at, Some(structure.clone()));
}

/// Keeps the tables `displaced` on `list` until its reset.
fn keep(list: &mut HostList, displaced: Vec<Arc<Fill>>) {
    for table in displaced {
        list.keep_alive(table as Kept);
    }
}

/// Takes out what stands at title address `at` for the work recorded next
/// on `list`, unless a call numbered after the one recorded put it; out of
/// the book once the list is sent, or at once with the switch at 0.
pub(super) fn remove(list: &mut HostList, at: u64) {
    let current = list.structures().current;
    if !ordered() {
        apply(&mut locked(), Change::Remove(at, current), &mut Vec::new());
        return;
    }
    let pending = list.structures_mut();
    pending.view.insert(at, None);
    pending.spans.remove(&at);
    pending.changes.push(Change::Remove(at, current));
}

/// Gives the bottom level the work recorded next on `list` finds at title
/// address `at`, while it lies in `built`, the range `compacted` with
/// `stamp`, in the book once the list is sent, or at once with the switch
/// at 0; whether it lay there.
pub(super) fn swap(
    list: &mut HostList,
    at: u64,
    built: &Arc<Range>,
    (compacted, stamp): (Arc<Range>, u32),
) -> bool {
    if !ordered() {
        return swap_in(&mut locked(), at, built, (compacted, stamp));
    }
    let Some(mut structure) =
        get(list, at).filter(|structure| Arc::ptr_eq(&structure.range, built))
    else {
        return false;
    };
    structure.range = Arc::clone(&compacted);
    structure.compacted = None;
    structure.stamp = stamp;
    let pending = list.structures_mut();
    pending.spans.insert(at, structure.span);
    pending.view.insert(at, Some(structure));
    pending
        .changes
        .push(Change::Swap(at, Arc::clone(built), compacted, stamp));
    true
}

/// Notes `fill`, a table a top level recorded next on `list` reads, to be
/// filled as the list is sent from the book with the list's changes so
/// far; filled from the book now with the switch at 0.
pub(super) fn table(list: &mut HostList, fill: Arc<Fill>) {
    if !ordered() {
        fill.fill(&locked());
        return;
    }
    let pending = list.structures_mut();
    let before = pending.changes.len();
    pending.tables.push((before, fill));
}

/// Keeps `witness`, of the held builds' inputs copied on `list`, until the
/// list is sent, when it marks them good, or let go unsent, when it marks
/// them never written.
pub(super) fn witness(list: &mut HostList, witness: frozen::Witness) {
    list.structures_mut().witnesses.push(witness);
}

/// The chunk of the ring the snapshots `list` takes are carved from while
/// it is recorded: none before its first, let go once it is sent or reset,
/// so no chunk is written by another recording.
pub(super) fn open_chunk(list: &mut HostList) -> &mut Option<Arc<frozen::Chunk>> {
    &mut list.structures_mut().chunk
}

/// The entries a table filled now may need at most: the book's bottom
/// levels and the list's own changes.
pub(super) fn reach(list: &HostList) -> usize {
    locked().len() + list.structures().view.len()
}

/// The entries a table filled as `list` is sent may need with
/// `RAVANA_RT_AT_CALL` on, every build of a call going at once: [`reach`],
/// the bottom levels put on every list not sent yet, which may be sent
/// first, and [`AHEAD`] more for those lists recorded after it may put.
pub(super) fn reach_ahead(list: &HostList) -> usize {
    reach(list)
        .saturating_add(unsent_puts())
        .saturating_add(AHEAD)
}

/// Sends what `list` did to the book: each table it noted filled from the
/// book with the list's changes made before it, then each change made the
/// book's, in the order recorded; nothing after. The card runs the list
/// after every list sent before it and before every list sent after. The
/// witnesses of the held builds' inputs it copies are marked first, those
/// inputs good for the lists sent after it. The tables the ranges and
/// instance arrays its changes reach held before are kept by the list
/// until its reset ([`name`]), and its top levels are no longer noted as
/// unsent. The title's calls it held close after, and the memory given
/// back that waited for them ends what it gives back (`order`).
pub(crate) fn submitted(list: &mut HostList) {
    let pending = std::mem::take(list.structures_mut());
    if pending.is_empty() {
        drop(pending);
    } else {
        sent(list, pending);
    }
    order::settle();
}

/// [`submitted`]'s sending of `pending`, what `list` did, not empty.
fn sent(list: &mut HostList, pending: Pending) {
    if super::record::on() {
        super::record::sent(list.number());
    }
    for witness in &pending.witnesses {
        witness.sent();
    }
    let mut displaced = Vec::new();
    let mut book = locked();
    let mut tables = pending.tables.into_iter().peekable();
    for (place, change) in pending.changes.into_iter().enumerate() {
        while let Some((_, fill)) = tables.next_if(|(before, _)| *before <= place) {
            fill.fill(&book);
        }
        apply(&mut book, change, &mut displaced);
    }
    for (_, fill) in tables {
        fill.fill(&book);
    }
    drop(book);
    keep(list, displaced);
    drop(pending.unsent);
    drop(pending.calls);
}

/// Makes `change` the book's, the tables the ranges and instance arrays
/// it reaches held before put in `displaced` ([`name`]); a removal takes
/// out nothing a call numbered after its own put, while calls are
/// numbered (`order`).
fn apply(book: &mut BTreeMap<u64, Structure>, change: Change, displaced: &mut Vec<Arc<Fill>>) {
    match change {
        Change::Put(at, structure) => {
            let held = structure.held.clone();
            name(&structure, (held.clone(), held), displaced);
            put_in(book, at, structure);
        }
        Change::Copied(at, mut structure, range, array) => {
            let named = copy_named(&mut structure, (&range, array.as_deref()));
            name(&structure, named, displaced);
            put_in(book, at, structure);
        }
        Change::Remove(at, number) => {
            let newer = order::on() && book.get(&at).is_some_and(|standing| standing.born > number);
            if !newer && book.remove(&at).is_some_and(|structure| !structure.top) {
                instances::changed();
            }
        }
        Change::Swap(at, built, compacted, stamp) => {
            swap_in(book, at, &built, (compacted, stamp));
        }
    }
}

/// Makes the tables `named` what the range and the instance array of
/// `structure`, a top level, hold: what the card finds named in them once
/// it has run the change putting it in the book. The tables they held
/// before go into `displaced`, for the list making the change to keep
/// until its reset, as the lists sent before it may read what those name.
/// Nothing for a bottom level.
fn name(
    structure: &Structure,
    (range, array): (Option<Arc<Fill>>, Option<Arc<Fill>>),
    displaced: &mut Vec<Arc<Fill>>,
) {
    if !structure.top {
        return;
    }
    displaced.extend(structure.range.named().replace(range));
    if let Some(piece) = &structure.copy {
        displaced.extend(piece.named().replace(array));
    }
}

/// The tables `structure`, put at an address as a copy of the structure
/// lying in `range` with the instance array `array`, takes: what the card
/// finds named in those as it runs the copy, its range's and its array's,
/// the first made its own table too.
fn copy_named(
    structure: &mut Structure,
    (range, array): (&Range, Option<&Piece>),
) -> (Option<Arc<Fill>>, Option<Arc<Fill>>) {
    let held = range.named().get();
    let listed = array.and_then(|piece| piece.named().get());
    structure.held.clone_from(&held);
    (held, listed)
}

/// Gives the bottom level in `book` at title address `at`, while it lies
/// in `built`, the range `compacted` with `stamp`, compacted for good, and
/// notes the change for the instances' tables; whether it lay there.
fn swap_in(
    book: &mut BTreeMap<u64, Structure>,
    at: u64,
    built: &Arc<Range>,
    (compacted, stamp): (Arc<Range>, u32),
) -> bool {
    let Some(structure) = book
        .get_mut(&at)
        .filter(|structure| Arc::ptr_eq(&structure.range, built))
    else {
        return false;
    };
    structure.range = compacted;
    structure.compacted = None;
    structure.stamp = stamp;
    instances::changed();
    true
}

/// Puts `structure` in `book` under title address `at`, the structures
/// whose bytes from the title meet its own taken out, so those in the book
/// lie apart; a bottom level made, ended or changed so noted for the
/// instances' tables, and a bottom level put or taken out so noted for the
/// sort of instances naming none (`nameless`). While calls are numbered
/// (`order`), a bottom level put by a call before the one that put what
/// stands at `at` is dropped, counted, and none put by a call after its own
/// is taken out: the title gave that memory back between the two calls,
/// and the older one stands only until that give-back ends it.
fn put_in(book: &mut BTreeMap<u64, Structure>, at: u64, structure: Structure) {
    let numbered = order::on() && !structure.top;
    let newer = |other: &Structure| numbered && other.born > structure.born;
    if book.get(&at).is_some_and(newer) {
        order::count(order::DROPPED);
        return;
    }
    let shown = instances::shown(&structure);
    let over = (at, structure.span, structure.top);
    for gone in overlapping(book, |other| other.span, (at, structure.span)) {
        if book.get(&gone).is_some_and(newer) {
            continue;
        }
        let Some(other) = book.remove(&gone) else {
            continue;
        };
        if !other.top {
            instances::changed();
            nameless::evicted((gone, other.span), over);
        }
    }
    if !structure.top {
        nameless::put(at);
        super::evict::forget(at, at.saturating_add(1), u64::MAX);
    }
    let replaced = book.insert(at, structure);
    if replaced.as_ref().and_then(instances::shown) != shown {
        instances::changed();
    }
}
