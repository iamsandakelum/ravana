//! Which of a submission's items go to the card, and in what levels, spec
//! 03's steps on the card. Every title copy and fill the flights stop
//! goes, and so does every title copy or fill that clashes with one that
//! goes: it writes what that one reads or writes, or reads what it
//! writes. What stays with the processor then writes none of their bytes
//! and reads of them only what comes before them. Items that go are cut
//! into levels, all reads of a level before all its writes: an item goes
//! one level past the highest earlier one it clashes with.

/// The most items of a submission that go to the card.
const MOST: usize = 16_384;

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
/// each with its level, title copies among them with `copies`; or why the
/// submission is refused and waits for the flights.
///
/// # Errors
///
/// Why what the flights stop cannot all go to the card: vertices expanded
/// read what flights write, an item that must go cannot, too many items
/// go, a title copy at its place in a list is in the way, or an item left
/// to the processor reads what a copy going before it writes.
pub(super) fn choose(items: &[Item], copies: bool) -> Result<Vec<(usize, u32)>, &'static str> {
    if items
        .iter()
        .any(|item| item.asked && item.kind == Kind::Expansion)
    {
        return Err("vertices expanded read what flights write");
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
            return Err("too many steps depend on it");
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
    let in_the_way = items.iter().any(|item| {
        item.kind == Kind::CopyInList
            && (footprint.reads.meets(item.write)
                || footprint.writes.meets(item.write)
                || footprint.writes.meets(item.read))
    });
    if in_the_way {
        return Err("a title copy at its place in a list reaches what a step on the card does");
    }
    left_behind_copies(items, &going)?;
    Ok(levelled(items, &going))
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
fn levelled(items: &[Item], going: &[bool]) -> Vec<(usize, u32)> {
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
