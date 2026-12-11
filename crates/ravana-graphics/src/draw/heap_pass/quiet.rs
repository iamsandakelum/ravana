//! What the heap buffer pass keeps of each slot by what asking a list
//! for it does, `RAVANA_PASS_QUIET`, on unless 0. A refresh brings up
//! only a copy that is not fed: of a fed copy, the fed heap, an
//! allotment, a take, an owned buffer or a read-back object, a list asks
//! nothing, and only a buffer object's copy has an object whose open write
//! lock it notes. So a slot whose view reads a fed copy with no object
//! keeps only that copy's number, and one reading a buffer object's copy
//! counts that copy; only the ranges of other copies are joined by copy and
//! asked, as every range was, the lists asked and noting exactly as before.
//! A buffer object's range that cuts to nothing at its copy's end is joined
//! as before too, as the span its copy's ranges joined into decided whether
//! its object was noted. With `RAVANA_PASS_QUIET_CHECK=1` every range is
//! joined beside them as before, and each pass compares what the two ask:
//! the spans of copies not fed, the buffer objects' copies whose open locks
//! are noted, and the objects of the class behind them; a pass that finds
//! them apart is counted, the first 16 said.
//!
//! With `RAVANA_QUIET_SLOTS`, on unless 0 while slots are kept so, a slot
//! made over a fed copy with no object is not named to the pass unless the
//! pass holds a range or an object for it: the pass would ask nothing for
//! it, as the view the slot shows was made over that very copy. The pass
//! marks the slots it holds one for, and a maker reads the mark after a
//! full fence; a slot the pass begins to hold one for has its record read
//! again after a full fence, and is named to the next pass where it changed
//! since the look, so neither misses the other's newer write. That rests
//! on the processor's store order, as x86 keeps it: the pass sets its mark
//! with a locked step, the maker's fence stands between its read of the
//! record it made the view from and its read of the mark, and the record
//! words are plain title memory, read with no lock as the pass always read
//! them. A lost race only leaves the pass an older range or object. Whole
//! passes and the sixteenths in turn still look at such slots, and the
//! check of the events counts no change from one finding that asks nothing
//! to another, as such slots go unnamed on purpose.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::hash::BuildHasherDefault;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering, fence};

use ravana_core::switches::{Flag, Rule};

use super::{HeapState, Range, keep};
use crate::list::host::Spread;
use crate::memory::copy::Copy as TitleCopy;
use crate::memory::uploaded::Object;

/// Whether the buffer pass keeps slots by what asking does:
/// `RAVANA_PASS_QUIET`, on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests keep slots so only as each test says")
)]
static PASS_QUIET: Flag = Flag::new("RAVANA_PASS_QUIET", Rule::OnUnlessZero);

/// Whether every range is kept beside for a check of what the pass asks:
/// `RAVANA_PASS_QUIET_CHECK`, only with 1.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests check quiet passes only as each test says")
)]
static PASS_QUIET_CHECK: Flag = Flag::new("RAVANA_PASS_QUIET_CHECK", Rule::OnlyIfOne);

/// Whether slots made over quiet copies may go unnamed to the pass:
/// `RAVANA_QUIET_SLOTS`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests leave quiet slots unnamed only as each test says"
    )
)]
static QUIET_SLOTS: Flag = Flag::new("RAVANA_QUIET_SLOTS", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What the tests take [`on`], [`checks`] and [`slots_on`] to say on
    /// their thread: on, off and on unless a test says.
    pub(crate) static TESTED: std::cell::Cell<(bool, bool, bool)> =
        const { std::cell::Cell::new((true, false, true)) };
}

/// Whether the buffer pass keeps slots by what asking does,
/// `RAVANA_PASS_QUIET` on unless 0; in tests as the test on the thread
/// says.
pub(super) fn on() -> bool {
    #[cfg(test)]
    {
        TESTED.get().0
    }
    #[cfg(not(test))]
    {
        PASS_QUIET.on()
    }
}

/// Whether the buffer pass keeps every range beside for its check,
/// `RAVANA_PASS_QUIET_CHECK=1`; in tests as the test on the thread says.
pub(super) fn checks() -> bool {
    #[cfg(test)]
    {
        TESTED.get().1
    }
    #[cfg(not(test))]
    {
        PASS_QUIET_CHECK.on()
    }
}

/// Whether a slot made over a quiet copy may go unnamed to the pass,
/// `RAVANA_QUIET_SLOTS` on unless 0, and only while the pass keeps slots
/// by what asking does; in tests as the test on the thread says.
pub(super) fn slots_on() -> bool {
    #[cfg(test)]
    {
        let (quiet, _, slots) = TESTED.get();
        quiet && slots
    }
    #[cfg(not(test))]
    {
        QUIET_SLOTS.on() && PASS_QUIET.on()
    }
}

/// What a buffer slot's view reads, as the pass keeps it.
#[derive(Debug, Default)]
pub(super) enum Shown {
    /// Nothing: no buffer view, or no copy found for it.
    #[default]
    Nothing,
    /// A fed copy with no buffer object, by its serial number: no refresh
    /// brings it up and no open lock names it.
    Quiet(u64),
    /// A buffer object's copy, fed on the card, over bytes inside it: a
    /// list notes its object while a write lock on it is open.
    Object(Arc<TitleCopy>),
    /// A range a list is asked to bring up to date.
    Asked(Range),
}

impl Shown {
    /// What a slot whose view reads `range` keeps, the classes taken only
    /// when `quiet`: a fed copy with no object is quiet, a buffer object's
    /// copy whose range ends past its start, cut at the copy's end, an
    /// object; every other range is asked.
    pub(super) fn of(range: Option<Range>, quiet: bool) -> Self {
        let Some(range) = range else {
            return Self::Nothing;
        };
        if !quiet || !range.0.is_fed() {
            return Self::Asked(range);
        }
        if !range.0.has_object() {
            return Self::Quiet(range.0.serial());
        }
        if keep::end_of(&range) > range.1 {
            return Self::Object(range.0);
        }
        Self::Asked(range)
    }

    /// Whether the pass asks a list something for it: an object's open
    /// lock noted, or a range brought up.
    pub(super) const fn asks(&self) -> bool {
        matches!(self, Self::Object(_) | Self::Asked(_))
    }

    /// Whether it is nothing.
    pub(super) const fn is_nothing(&self) -> bool {
        matches!(self, Self::Nothing)
    }

    /// Its range, when one is asked.
    pub(super) const fn asked(&self) -> Option<&Range> {
        match self {
            Self::Asked(range) => Some(range),
            _ => None,
        }
    }

    /// Its buffer object's copy, when it counts one.
    const fn object(&self) -> Option<&Arc<TitleCopy>> {
        match self {
            Self::Object(copy) => Some(copy),
            _ => None,
        }
    }

    /// Its place among the classes the passes line counts: quiet, an
    /// object, asked, nothing.
    pub(super) const fn class(&self) -> usize {
        match self {
            Self::Quiet(_) => 0,
            Self::Object(_) => 1,
            Self::Asked(_) => 2,
            Self::Nothing => 3,
        }
    }
}

/// Whether two findings ask the same: one quiet copy, one object's copy,
/// one range, or nothing.
pub(super) fn same_shown(one: &Shown, other: &Shown) -> bool {
    match (one, other) {
        (Shown::Nothing, Shown::Nothing) => true,
        (Shown::Quiet(one), Shown::Quiet(other)) => one == other,
        (Shown::Object(one), Shown::Object(other)) => Arc::ptr_eq(one, other),
        (Shown::Asked(one), Shown::Asked(other)) => keep::same_range(Some(one), Some(other)),
        _ => false,
    }
}

/// [`same_shown`] with a finding kept, `kept`, none counting as nothing.
pub(super) fn same_kept(kept: Option<&Shown>, found: &Shown) -> bool {
    kept.map_or(found.is_nothing(), |kept| same_shown(kept, found))
}

/// Whether the finding kept, `kept`, and the one found, `found`, both ask
/// nothing while slots made over quiet copies go unnamed, `slots`: a
/// change between them is one a maker leaves unnamed on purpose, which the
/// check of the events does not count.
pub(super) fn unnamed_alike(slots: bool, kept: Option<&Shown>, found: &Shown) -> bool {
    slots && !found.asks() && !kept.is_some_and(Shown::asks)
}

/// The buffer objects' copies the slots' views read, each with how many
/// read it, and whether the copies behind which objects are noted moved
/// since a pass last took that.
#[derive(Debug, Default)]
pub(super) struct Objects {
    /// The copies by serial number, each with its count of slots.
    copies: HashMap<u64, (Arc<TitleCopy>, u32), BuildHasherDefault<Spread>>,
    /// Whether a copy came or went, or a range asked of a buffer object's
    /// copy came or went.
    moved: bool,
}

impl Objects {
    /// Notes a slot's finding `old` given way to `new`: an object's copy
    /// counted down and up, and moved where a copy came or went or either
    /// asks a range of a buffer object's copy.
    pub(super) fn swap(&mut self, old: &Shown, new: &Shown) {
        if let Some(copy) = old.object() {
            self.less(copy);
        }
        if let Some(copy) = new.object() {
            self.more(copy);
        }
        let of_object = |shown: &Shown| shown.asked().is_some_and(|range| range.0.has_object());
        if of_object(old) || of_object(new) {
            self.moved = true;
        }
    }

    /// Counts `copy` once more, moved when it comes.
    fn more(&mut self, copy: &Arc<TitleCopy>) {
        match self.copies.entry(copy.serial()) {
            Entry::Occupied(mut held) => held.get_mut().1 += 1,
            Entry::Vacant(free) => {
                free.insert((Arc::clone(copy), 1));
                self.moved = true;
            }
        }
    }

    /// Counts `copy` once less, moved when it goes.
    fn less(&mut self, copy: &Arc<TitleCopy>) {
        let serial = copy.serial();
        let Some(held) = self.copies.get_mut(&serial) else {
            return;
        };
        held.1 = held.1.saturating_sub(1);
        if held.1 == 0 {
            self.copies.remove(&serial);
            self.moved = true;
        }
    }

    /// The copies counted.
    pub(super) fn copies(&self) -> Vec<Arc<TitleCopy>> {
        self.copies
            .values()
            .map(|(copy, _)| Arc::clone(copy))
            .collect()
    }

    /// Whether the copies moved since the last asking, taken.
    pub(super) fn take_moved(&mut self) -> bool {
        std::mem::replace(&mut self.moved, false)
    }
}

/// Brings `open`, the buffer objects of the class behind the copies a
/// pass asks of, up to date with what it found, the spans asked and the
/// buffer objects' copies counted, `fed`: made again from those copies'
/// objects when the copies `moved`, as the pass made them from every span,
/// once each; else only those that left the class taken out, as leaving it
/// is for good and those held cannot go.
pub(super) fn behind(
    open: &mut Vec<Arc<Object>>,
    (spans, fed): (&[Range], &[Arc<TitleCopy>]),
    moved: bool,
) {
    if !moved {
        open.retain(|object| object.in_class());
        return;
    }
    let mut seen: HashSet<usize> = HashSet::new();
    let mut objects = Vec::new();
    let spanned = spans
        .iter()
        .map(|(copy, _, _)| copy)
        .filter(|copy| copy.has_object());
    for copy in fed.iter().chain(spanned) {
        if let Some(object) = copy.object().filter(|object| object.in_class())
            && seen.insert(Arc::as_ptr(&object).addr())
        {
            objects.push(object);
        }
    }
    *open = objects;
}

/// Every range the pass found, kept and joined beside the slots kept by
/// what asking does, for their check; partial when begun after a pass, as
/// the ranges found before are not known.
#[derive(Debug, Default)]
pub(super) struct Check {
    /// Each slot's range, by slot number.
    ranges: Vec<Option<Range>>,
    /// The ranges joined by copy.
    joined: keep::Joined,
    /// Whether it was begun after a pass kept slots.
    partial: bool,
}

/// What a check compares, in its order.
const PARTS: [&str; 3] = [
    "the spans of copies not fed",
    "the buffer objects' copies whose open locks are noted",
    "the objects of the class behind them",
];

impl Check {
    /// A check begun now, partial after a pass kept slots, `after`.
    pub(super) fn begun(after: bool) -> Self {
        Self {
            partial: after,
            ..Self::default()
        }
    }

    /// Notes that slot `slot` reads `range`, joined in step.
    pub(super) fn put(&mut self, slot: u32, range: Option<Range>) {
        let Ok(at) = usize::try_from(slot) else {
            return;
        };
        if at >= self.ranges.len() {
            if range.is_none() {
                return;
            }
            let len = at.saturating_add(1).next_power_of_two();
            self.ranges.resize_with(len, || None);
        }
        let Some(place) = self.ranges.get_mut(at) else {
            return;
        };
        if keep::same_range(place.as_ref(), range.as_ref()) {
            return;
        }
        if let Some(old) = place.take() {
            self.joined.take(&old);
        }
        if let Some(new) = &range {
            self.joined.add(new);
        }
        *place = range;
    }

    /// What of a pass's asking differs from what joining every range asks,
    /// the spans `spans` and the buffer objects' copies `fed` it asks and
    /// the objects `objects` behind them; none when nothing does or the
    /// check is partial.
    pub(super) fn compare(
        &self,
        (spans, fed): (&[Range], &[Arc<TitleCopy>]),
        objects: &[Arc<Object>],
    ) -> Option<&'static str> {
        if self.partial {
            return None;
        }
        let every = self.joined.spans();
        let unfed = |spans: &[Range]| {
            let mut kept: Vec<(u64, u64, u64)> = spans
                .iter()
                .filter(|(copy, _, _)| !copy.is_fed())
                .map(|(copy, from, to)| (copy.serial(), *from, *to))
                .collect();
            kept.sort_unstable();
            kept
        };
        if unfed(&every) != unfed(spans) {
            return Some(PARTS[0]);
        }
        let noted = |spans: &[Range]| {
            spans
                .iter()
                .filter(|(copy, from, to)| copy.is_fed() && copy.has_object() && to > from)
                .map(|(copy, _, _)| copy.serial())
                .collect::<Vec<u64>>()
        };
        let mut before = noted(&every);
        let mut now = noted(spans);
        now.extend(fed.iter().map(|copy| copy.serial()));
        for list in [&mut before, &mut now] {
            list.sort_unstable();
            list.dedup();
        }
        if before != now {
            return Some(PARTS[1]);
        }
        let mut before: Vec<usize> = every
            .iter()
            .filter_map(|(copy, _, _)| copy.object())
            .filter(|object| object.in_class())
            .map(|object| Arc::as_ptr(&object).addr())
            .collect();
        let mut now: Vec<usize> = objects
            .iter()
            .map(|object| Arc::as_ptr(object).addr())
            .collect();
        for list in [&mut before, &mut now] {
            list.sort_unstable();
            list.dedup();
        }
        (before != now).then_some(PARTS[2])
    }
}

/// Since the line last spoke: slots made over quiet copies left unnamed,
/// those named as the pass held something for them, and passes whose
/// check found what they ask differ, by the places below.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The place in [`COUNTS`] of slots made over quiet copies left unnamed.
const UNNAMED: usize = 0;

/// The place in [`COUNTS`] of slots made over quiet copies named as the
/// pass held something for them.
const NAMED: usize = 1;

/// The place in [`COUNTS`] of passes whose check found a difference.
const DIFFERED: usize = 2;

thread_local! {
    /// This thread's counts of quiet makings not yet added to [`COUNTS`].
    static HELD: crate::output::tally::Held<3> = const { std::cell::Cell::new(([0; 3], 0)) };
}

#[cfg(test)]
thread_local! {
    /// The passes on this thread whose check found a difference, for the
    /// tests.
    static DIFFERED_HERE: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Differences the check said so far.
static SAID: AtomicU64 = AtomicU64::new(0);

/// The most differences the check says.
const MOST_SAID: u64 = 16;

/// Counts a pass whose check found `part` differ, said up to
/// [`MOST_SAID`] times; nothing for none.
pub(super) fn checked(part: Option<&'static str>) {
    let Some(part) = part else {
        return;
    };
    COUNTS[DIFFERED].fetch_add(1, Ordering::Relaxed);
    #[cfg(test)]
    DIFFERED_HERE.set(DIFFERED_HERE.get() + 1);
    if SAID.fetch_add(1, Ordering::Relaxed) < MOST_SAID {
        tracing::warn!(target: "d3d12", part, "a quiet heap buffer pass asks otherwise than joining every range would (RAVANA_PASS_QUIET_CHECK; the first 16 are said)");
    }
}

/// The passes on this thread whose check found a difference so far, for
/// the tests.
#[cfg(test)]
pub(crate) fn differed_here() -> u64 {
    DIFFERED_HERE.get()
}

/// What was counted since the line last spoke, taken: slots made over
/// quiet copies left unnamed and named, and passes whose check found a
/// difference.
pub(super) fn taken() -> [u64; 3] {
    COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed))
}

/// A buffer slot's mark for the heap buffer pass, held while its view is
/// made with `RAVANA_QUIET_SLOTS`: set as it goes, unless
/// [`BufferMark::made`] finds the view made over a quiet copy and the pass
/// holding nothing it asks for the slot.
#[derive(Debug)]
#[must_use = "the slot is named to the pass as its mark goes"]
pub struct BufferMark<'a> {
    /// The pass state of the slot's heap, until the mark is set or left.
    state: Option<&'a HeapState>,
    /// The slot.
    slot: u32,
}

impl<'a> BufferMark<'a> {
    /// The mark of slot `slot` of the heap whose pass state is `state`.
    pub(super) const fn new(state: &'a HeapState, slot: u32) -> Self {
        Self {
            state: Some(state),
            slot,
        }
    }

    /// The slot's view was made, over a fed copy with no object when
    /// `quiet`: then, read after a full fence, the pass's mark of the
    /// slots it holds something for decides, the slot left unnamed where
    /// it holds nothing; named otherwise, as the mark goes.
    pub fn made(mut self, quiet: bool) {
        let Some(state) = self.state.filter(|_| quiet) else {
            return;
        };
        fence(Ordering::SeqCst);
        let counted = if state.asking.is_marked(self.slot) {
            NAMED
        } else {
            self.state = None;
            UNNAMED
        };
        crate::output::tally::add(&HELD, &COUNTS, counted);
    }
}

impl Drop for BufferMark<'_> {
    /// Names the slot to the pass, unless its making left it unnamed.
    fn drop(&mut self) {
        if let Some(state) = self.state.take() {
            state.changed_buffers.mark_one(self.slot);
        }
    }
}

/// Names to the next pass each of `newly`, slots of the heap the pass
/// over it began to hold something for, with the record words their views
/// were read from, whose record words `now` gives differ: read after a
/// full fence, so a maker that found the pass held nothing for the slot
/// before it held something leaves the newer record to be seen here.
pub(super) fn named_again(state: &HeapState, newly: &[(u32, u64)], now: impl Fn(u32) -> u64) {
    if newly.is_empty() {
        return;
    }
    fence(Ordering::SeqCst);
    for &(slot, record) in newly {
        if now(slot) != record {
            state.changed_buffers.mark_one(slot);
        }
    }
}
