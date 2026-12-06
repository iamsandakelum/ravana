//! Which of a submission's items go to the card, and in what levels, spec
//! 03's steps on the card. Every title copy and fill the flights stop
//! goes, and so does every title copy or fill that clashes with one that
//! goes: it writes what that one reads or writes, or reads what it
//! writes. What stays with the processor then writes none of their bytes
//! and reads of them only what comes before them. Items that go are cut
//! into levels, all reads of a level before all its writes: an item goes
//! one level past the highest earlier one it clashes with. Chosen group by
//! group, the items fall into groups that clash through any chain of
//! clashes; where the whole submission cannot go, a group goes whole when
//! it could go alone, and stays with the processor whole when not, its
//! lists to wait for the flights that stop it.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

/// The most items of a submission that go to the card.
const MOST: usize = 16_384;

/// The items that go to the card, in order, each by its place with its
/// level.
pub(super) type Chosen = Vec<(usize, u32)>;

/// Why a title copy at its place in a list refuses a submission.
pub(super) const COPY_IN_THE_WAY: &str =
    "a title copy at its place in a list reaches what a step on the card does";

/// Why a submission is refused, and for a title copy at its place in the
/// way, that copy and the item going to the card that met it, by their
/// places among the items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Refused {
    /// Why.
    pub(super) why: &'static str,
    /// The copy at its place and the item that met it.
    pub(super) clash: Option<(usize, usize)>,
}

impl From<&'static str> for Refused {
    /// A refusal for `why`, no clash named.
    fn from(why: &'static str) -> Self {
        Self { why, clash: None }
    }
}

/// What an item of a submission is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    /// A title copy the processor does.
    TitleCopy,
    /// A fill of a constant buffer that table slots alone read.
    SlotFill,
    /// A fill something else reads too, which stays with the processor.
    SharedFill,
    /// Vertices expanded from title memory, on the processor.
    Expansion,
    /// A title copy the card does at its place in a list.
    CopyInList,
}

/// One item of a submission: what it is, the title memory it reads and
/// writes, and whether flights in the air stop it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Item {
    /// What it is.
    pub(super) kind: Kind,
    /// What it reads, `[first, past)`.
    pub(super) read: (u64, u64),
    /// What it writes, `[first, past)`; empty for nothing.
    pub(super) write: (u64, u64),
    /// Whether flights stop it.
    pub(super) asked: bool,
}

impl Item {
    /// Whether it writes anything.
    const fn writes(&self) -> bool {
        self.write.0 < self.write.1
    }

    /// Whether an earlier item, `before`, clashes with it: its writes meet
    /// what this one reads or writes, or its reads meet what this one
    /// writes.
    const fn clashes_after(&self, before: &Self) -> bool {
        overlap(before.write, self.read)
            || overlap(before.write, self.write)
            || overlap(before.read, self.write)
    }

    /// Whether clashing with what goes to the card can draw it in too.
    const fn drawn_in(&self) -> bool {
        matches!(self.kind, Kind::TitleCopy | Kind::SlotFill)
    }
}

/// Whether ranges `a` and `b` share a byte.
const fn overlap(a: (u64, u64), b: (u64, u64)) -> bool {
    a.0 < b.1 && b.0 < a.1 && a.0 < a.1 && b.0 < b.1
}

/// Ranges kept sorted and joined when asked about.
#[derive(Debug, Default)]
struct Spans {
    /// The ranges.
    all: Vec<(u64, u64)>,
    /// Whether ranges came in since they were last joined.
    loose: bool,
}

impl Spans {
    /// Takes `range` in; nothing for an empty one.
    fn add(&mut self, range: (u64, u64)) {
        if range.0 < range.1 {
            self.all.push(range);
            self.loose = true;
        }
    }

    /// Whether `range` shares a byte with any of them.
    fn meets(&mut self, range: (u64, u64)) -> bool {
        if self.loose {
            self.all = crate::memory::pieces::join_ranges(&self.all);
            self.loose = false;
        }
        let at = self.all.partition_point(|&(_, past)| past <= range.0);
        range.0 < range.1 && self.all.get(at).is_some_and(|&(first, _)| first < range.1)
    }
}

/// What the items going to the card read and write.
#[derive(Debug, Default)]
struct Footprint {
    /// What they read.
    reads: Spans,
    /// What they write.
    writes: Spans,
}

impl Footprint {
    /// Takes `item` in.
    fn take(&mut self, item: &Item) {
        self.reads.add(item.read);
        self.writes.add(item.write);
    }

    /// Whether `item` clashes with any of them.
    fn clashes(&mut self, item: &Item) -> bool {
        self.writes.meets(item.read)
            || self.writes.meets(item.write)
            || self.reads.meets(item.write)
    }
}

/// Checks that `item` can go to the card, title copies with `copies`.
///
/// # Errors
///
/// Why it cannot.
const fn can_go(item: &Item, copies: bool) -> Result<(), &'static str> {
    match item.kind {
        Kind::TitleCopy if !copies => {
            Err("a title copy, done on the card with RAVANA_CARD_STEPS=2")
        }
        Kind::TitleCopy if overlap(item.read, item.write) => Err("a title copy onto itself"),
        Kind::TitleCopy | Kind::SlotFill => Ok(()),
        Kind::SharedFill => Err("a fill something other than table slots reads"),
        Kind::Expansion => Err("vertices expanded read what flights write"),
        Kind::CopyInList => Err("a title copy at its place in a list"),
    }
}

/// The items of `items`, by their place, that go to the card, in order,
/// each with its level, title copies among them with `copies`, a title
/// copy at its place in the way only of items standing after it when
/// `ordered`; or why the submission is refused and waits for the flights.
///
/// # Errors
///
/// Why what the flights stop cannot all go to the card: vertices expanded
/// read what flights write, an item that must go cannot, too many items
/// go, a title copy at its place in a list is in the way, named with the
/// item it meets, or an item left to the processor reads what a copy going
/// before it writes.
pub(super) fn choose(items: &[Item], copies: bool, ordered: bool) -> Result<Chosen, Refused> {
    if items
        .iter()
        .any(|item| item.asked && item.kind == Kind::Expansion)
    {
        return Err("vertices expanded read what flights write".into());
    }
    let mut going: Vec<bool> = items.iter().map(|item| item.asked).collect();
    let mut footprint = Footprint::default();
    for item in items.iter().filter(|item| item.asked) {
        can_go(item, copies)?;
        footprint.take(item);
    }
    let any_copy = items.iter().any(|item| item.kind == Kind::TitleCopy);
    loop {
        if going.iter().filter(|&&on| on).count() > MOST {
            return Err("too many steps depend on it".into());
        }
        if !any_copy {
            break;
        }
        let drawn: Vec<usize> = (0..items.len())
            .filter(|&at| !going[at] && items[at].drawn_in() && footprint.clashes(&items[at]))
            .collect();
        if drawn.is_empty() {
            break;
        }
        for at in drawn {
            can_go(&items[at], copies)?;
            going[at] = true;
            footprint.take(&items[at]);
        }
    }
    if let Some(clash) = copy_in_the_way(items, &going, ordered) {
        return Err(Refused {
            why: COPY_IN_THE_WAY,
            clash: Some(clash),
        });
    }
    left_behind_copies(items, &going)?;
    Ok(levelled(items, &going))
}

/// The first title copy at its place in a list that an item going to the
/// card meets, and that item, by their places: one that reads what the
/// copy writes, or writes what it reads or writes. With `ordered` only an
/// item standing after the copy counts, as one before it runs ahead of it
/// on the card as it does in its list.
fn copy_in_the_way(items: &[Item], going: &[bool], ordered: bool) -> Option<(usize, usize)> {
    items
        .iter()
        .enumerate()
        .filter(|(_, copy)| copy.kind == Kind::CopyInList)
        .find_map(|(place, copy)| {
            let first = if ordered { place + 1 } else { 0 };
            (first..items.len())
                .find(|&at| {
                    at != place
                        && going.get(at).copied().unwrap_or(false)
                        && meets_copy(&items[at], copy)
                })
                .map(|at| (place, at))
        })
}

/// Whether `item` meets the title copy at its place `copy`: reads what it
/// writes, or writes what it reads or writes.
const fn meets_copy(item: &Item, copy: &Item) -> bool {
    overlap(item.read, copy.write)
        || (item.writes() && (overlap(item.write, copy.write) || overlap(item.write, copy.read)))
}

/// Fills of table slots in `items` that stand behind a title copy at its
/// place in a list, read nothing but bytes it writes and must go to the
/// card, as they are stopped by flights or `flights` write what the copies
/// they read through read or write: made to read the same bytes where the
/// copy takes them from, through copies of copies back to the first. A
/// fill done on the card runs ahead of the lists, where it would read the
/// copy's destination as it stood before the copy; the copy puts there
/// its source as the submission finds it, which the card holds ahead of
/// the lists too. Left as they are: a fill that reads more than the copy
/// writes, and one behind a title copy the processor does between the copy
/// and itself that writes what either reads. How many were moved.
pub(super) fn read_behind_copies(
    items: &mut [Item],
    flights: impl Fn((u64, u64)) -> bool,
) -> usize {
    let copies: Vec<(usize, (u64, u64), u64)> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.kind == Kind::CopyInList)
        .map(|(place, item)| (place, item.write, item.read.0))
        .collect();
    if copies.is_empty() {
        return 0;
    }
    let mut moved = 0;
    for at in 0..items.len() {
        let fill = items[at];
        if fill.kind != Kind::SlotFill || fill.read.0 >= fill.read.1 {
            continue;
        }
        let length = fill.read.1 - fill.read.0;
        let (mut from, mut before, mut waits) = (fill.read.0, at, fill.asked);
        let found = loop {
            let Some(&(place, to, source)) = copies
                .iter()
                .rev()
                .find(|&&(place, to, _)| place < before && overlap(to, (from, from + length)))
            else {
                break before < at;
            };
            let span = place + 1..before;
            if from < to.0
                || from + length > to.1
                || written_between(items, span.clone(), (from, from + length))
            {
                break false;
            }
            waits |= flights(to) || flights((source, source + (to.1 - to.0)));
            (from, before) = (source + (from - to.0), place);
            if written_between(items, span, (from, from + length)) {
                break false;
            }
        };
        if found && waits {
            items[at].read = (from, from + length);
            items[at].asked = true;
            moved += 1;
        }
    }
    moved
}

/// Whether a title copy the processor does among the items of `items` at
/// the places `span` writes into `range`.
fn written_between(items: &[Item], span: std::ops::Range<usize>, range: (u64, u64)) -> bool {
    items.get(span).is_some_and(|between| {
        between
            .iter()
            .any(|other| other.kind == Kind::TitleCopy && overlap(other.write, range))
    })
}

/// Whether an item of `items` reads the destination of a title copy at its
/// place whose source or destination `flights` write: title memory does
/// not hold that copy's bytes until the flights have landed, so a fill,
/// vertices expanded or a title copy reading them there would read what
/// was there before.
pub(super) fn reads_behind_copy(items: &[Item], flights: impl Fn((u64, u64)) -> bool) -> bool {
    items.iter().enumerate().any(|(place, copy)| {
        copy.kind == Kind::CopyInList
            && (flights(copy.read) || flights(copy.write))
            && items
                .iter()
                .enumerate()
                .any(|(at, other)| at != place && overlap(other.read, copy.write))
    })
}

/// The items of `items` that go to the card, title copies among them with
/// `copies` and copies at their place in the way only of what stands after
/// them when `ordered`, and how many items flights stop stay with the
/// processor: group by group when `each`, as [`choose_each`] chooses, else
/// as [`choose`] chooses, none staying.
///
/// # Errors
///
/// Why the submission is refused, as the one that chose says.
pub(super) fn choose_by(
    items: &[Item],
    (copies, ordered): (bool, bool),
    each: bool,
) -> Result<(Chosen, usize), Refused> {
    if each {
        choose_each(items, copies, ordered)
    } else {
        Ok((choose(items, copies, ordered)?, 0))
    }
}

/// The items of `items` that go to the card, in order, each with its level,
/// title copies among them with `copies`, and how many items flights stop
/// stay with the processor: all as [`choose`] chooses them when it takes
/// the whole submission; else group by group of clashing items, a group
/// going whole as [`choose`] chooses for it alone and, refused, staying
/// with the processor whole, its lists to wait for the flights that stop
/// it.
///
/// # Errors
///
/// The whole submission's refusal when no group flights stop can go, or
/// too many items go.
pub(super) fn choose_each(
    items: &[Item],
    copies: bool,
    ordered: bool,
) -> Result<(Chosen, usize), Refused> {
    let whole = match choose(items, copies, ordered) {
        Ok(all) => return Ok((all, 0)),
        Err(refused) => refused,
    };
    let mut members: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (at, root) in groups(items).into_iter().enumerate() {
        members.entry(root).or_default().push(at);
    }
    let mut going = vec![false; items.len()];
    let mut left = 0;
    for places in members.values() {
        let asked = places.iter().filter(|&&at| items[at].asked).count();
        if asked == 0 {
            continue;
        }
        let group: Vec<Item> = places.iter().map(|&at| items[at]).collect();
        match choose(&group, copies, ordered) {
            Ok(chosen) => {
                for (index, _) in chosen {
                    if let Some(&at) = places.get(index) {
                        going[at] = true;
                    }
                }
            }
            Err(_) => left += asked,
        }
    }
    let count = going.iter().filter(|&&on| on).count();
    if count == 0 {
        return Err(whole);
    }
    if count > MOST {
        return Err("too many steps depend on it".into());
    }
    Ok((levelled(items, &going), left))
}

/// Items joined into groups, each group found by its root.
#[derive(Debug)]
struct Sets {
    /// Each item's parent, a root its own.
    parent: Vec<usize>,
}

impl Sets {
    /// Each of `count` items a group of its own.
    fn new(count: usize) -> Self {
        Self {
            parent: (0..count).collect(),
        }
    }

    /// The root of the group of the item at `at`, the way to it halved.
    fn root(&mut self, mut at: usize) -> usize {
        while let Some(&up) = self.parent.get(at)
            && up != at
        {
            let above = self.parent.get(up).copied().unwrap_or(up);
            if let Some(place) = self.parent.get_mut(at) {
                *place = above;
            }
            at = above;
        }
        at
    }

    /// Joins the groups of the items at `a` and `b`, the lower root
    /// staying.
    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        if let Some(place) = self.parent.get_mut(a.max(b)) {
            *place = a.min(b);
        }
    }
}

/// The group of each item of `items`, by its root: an item is in the group
/// of every item it clashes with, through any chain of clashes, and ranges
/// that meet only in what both read join nothing. One sweep of the ranges
/// by their start finds them: every range open at a start holds it, so a
/// range opening joins the open writes, all in one group by then, and a
/// write opening joins the open reads too, which count as one range from
/// then on, as far as the furthest of them.
fn groups(items: &[Item]) -> Vec<usize> {
    let mut ranges: Vec<(u64, u64, usize, bool)> = Vec::with_capacity(items.len() * 2);
    for (at, item) in items.iter().enumerate() {
        if item.read.0 < item.read.1 {
            ranges.push((item.read.0, item.read.1, at, false));
        }
        if item.writes() {
            ranges.push((item.write.0, item.write.1, at, true));
        }
    }
    ranges.sort_unstable_by_key(|&(first, ..)| first);
    let mut sets = Sets::new(items.len());
    let mut writes: Option<(usize, u64)> = None;
    let mut reads: BinaryHeap<Reverse<(u64, usize)>> = BinaryHeap::new();
    for (first, past, at, write) in ranges {
        if writes.is_some_and(|(_, end)| end <= first) {
            writes = None;
        }
        while reads.peek().is_some_and(|Reverse((end, _))| *end <= first) {
            reads.pop();
        }
        if let Some((open, _)) = writes {
            sets.join(at, open);
        }
        if write {
            let mut far = None;
            for Reverse((end, read)) in reads.drain() {
                sets.join(at, read);
                far = far.max(Some(end));
            }
            if let Some(far) = far {
                reads.push(Reverse((far, at)));
            }
            writes = Some(writes.map_or((at, past), |(open, end)| (open, end.max(past))));
        } else {
            reads.push(Reverse((past, at)));
        }
    }
    (0..items.len()).map(|at| sets.root(at)).collect()
}

/// Checks that nothing left to the processor, vertices expanded or a fill,
/// reads what an item going to the card before it writes, `going` the
/// items that go.
///
/// # Errors
///
/// What reads behind such an item.
fn left_behind_copies(items: &[Item], going: &[bool]) -> Result<(), &'static str> {
    let mut written = Spans::default();
    for (item, &goes) in items.iter().zip(going) {
        if goes {
            written.add(item.write);
            continue;
        }
        let why = match item.kind {
            Kind::Expansion => "vertices expanded read what a title copy on the card writes",
            Kind::SlotFill | Kind::SharedFill => {
                "a fill left to the processor reads what a title copy on the card writes"
            }
            Kind::TitleCopy | Kind::CopyInList => continue,
        };
        if written.meets(item.read) {
            return Err(why);
        }
    }
    Ok(())
}

/// The items `going` names, in order, each with its level: one past the
/// highest of the earlier ones it clashes with, which for an item writing
/// nothing can only be an earlier writer.
fn levelled(items: &[Item], going: &[bool]) -> Chosen {
    let mut placed: Vec<(usize, u32)> = Vec::new();
    let mut writers: Vec<(usize, u32)> = Vec::new();
    for (at, item) in items.iter().enumerate().filter(|&(at, _)| going[at]) {
        let earlier: &[(usize, u32)] = if item.writes() { &placed } else { &writers };
        let level = earlier
            .iter()
            .filter(|&&(before, _)| item.clashes_after(&items[before]))
            .map(|&(_, level)| level + 1)
            .max()
            .unwrap_or(0);
        if item.writes() {
            writers.push((at, level));
        }
        placed.push((at, level));
    }
    placed
}

#[cfg(test)]
mod tests;
