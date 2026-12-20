//! The address map's writer and what its readers read.
//!
//! A page is placed from its pieces: runs of its bytes each lying wholly
//! in or out of every buffer object, the fed heap and the allotments, and
//! the copy answering each, as the memory table answers it. Each piece
//! reads through the value of the part of its copy holding it, 512 MiB a
//! part. One value over the whole page makes a whole entry; anything else
//! makes the page split: a split value whose slot names up to 15 values
//! and gives each 16-byte sub-page one of them. A sub-page holding bytes
//! of two pieces names the one holding its first byte and is mixed, never
//! exact. A split page's own entry names the split value with the
//! offset and guard of the piece at the page's start, or else of its
//! first piece with a value, and the split value's views show that
//! piece's part, so a program reading the entry alone reads that piece
//! there as before.
//!
//! A page is written whole: its slot first, then its entry, in one store,
//! so a reader sees the old page or the new. The copies it will read
//! through are told before the store and those it reads after, so what
//! keeps them current knows them before a reader can reach them through
//! the entry (`super::kept`). Values count the pages that name them; one
//! no page names is retired, waits in the order of lists until every list
//! live then has run, and only then shows nothing and is free again, its
//! copy let go. A split value is retired with its page's next change.
//!
//! Readers take no lock: the exactness of a range reads its pages'
//! entries and split slots, and the count of values given again before
//! and after; a range is exact where one value reads all of it and no
//! value was given again meanwhile.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};

use super::directory::{Directory, Run, SLOT_COPIES, SUB_PAGE, SUB_PAGES, Spec};
use super::live::Order;
use super::{FED_VALUE, PAGE, PART, READ_ONLY, halves};

/// The bytes of a page, as an offset in it.
const PAGE_BYTES: u32 = 1 << 16;

/// The most pages a range is looked at for its exactness: 4 GiB of them.
const MOST_PAGES: u64 = 1 << 16;

/// A copy of title memory as the map knows it.
pub(super) trait Shown: Send + Sync {
    /// Its serial, never given again.
    fn serial(&self) -> u64;
    /// The first title address it copies and its bytes.
    fn range(&self) -> (u64, u64);
    /// Whether it is a window, which takes stores by address.
    fn window(&self) -> bool;
}

/// Where the map's values are shown to programs: the runs of raw views.
pub(super) trait Views<C> {
    /// Shows `value` as part `part` of `copy`, or as nothing.
    fn show(&mut self, value: u32, shown: Option<(&C, u32)>);

    /// Hears the copies page `page` reads through, each with its first
    /// byte and end in the page: before its entry is stored, what it will
    /// read, and once `stored`, what it reads.
    fn reads(&mut self, _page: u64, _pieces: &[(Arc<C>, u32, u32)], _stored: bool) {}
}

/// A piece of a page: its first byte and its end in the page, and the
/// copy answering it.
#[derive(Debug)]
pub(super) struct Piece<C> {
    /// Its first byte in the page.
    pub(super) from: u32,
    /// Its end in the page.
    pub(super) to: u32,
    /// The copy answering it; none where none is had.
    pub(super) copy: Option<Arc<C>>,
}

/// A piece of a page as it reads: its first byte, its end, and the entry
/// it reads through, the value with its guard and the page's offset in
/// what the value shows.
pub(super) type Placed = (u32, u32, Option<(u32, u32)>);

/// What a page's change did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Change {
    /// Nothing: the page read so already.
    Same,
    /// The page's entry was written.
    Written,
    /// The page's entry was cleared.
    Cleared,
}

/// What a value names.
#[derive(Debug)]
enum Named<C> {
    /// Part `part` of `copy`, named by `refs` pages.
    Part {
        /// The copy.
        copy: Arc<C>,
        /// Its 512 MiB part.
        part: u32,
        /// The pages naming it.
        refs: u32,
    },
    /// A split page's slot, its views the value `designated` shows.
    Split {
        /// The value of the piece its page's own entry names.
        designated: u32,
        /// The page's pieces as they read.
        pieces: Vec<Placed>,
    },
}

/// A retired value waiting for the lists live at its retirement.
#[derive(Debug)]
struct Rest<C> {
    /// The epoch standing at its retirement.
    epoch: u64,
    /// The value.
    value: u32,
    /// The copy it showed, let go once it is free.
    copy: Option<Arc<C>>,
}

/// What the map did since the counts were last taken.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Counts {
    /// Values given to copies' parts.
    pub(super) numbered: u64,
    /// Values retired.
    pub(super) retired: u64,
    /// Values free again after their wait.
    pub(super) freed: u64,
    /// Pages' entries written.
    pub(super) written: u64,
    /// Pages' entries cleared.
    pub(super) cleared: u64,
    /// Split pages written.
    pub(super) splits: u64,
    /// Mixed sub-pages written.
    pub(super) mixed: u64,
    /// Pieces left without a value as none was free.
    pub(super) no_value: u64,
    /// Pages left empty as no split value was free.
    pub(super) no_split: u64,
    /// Pieces past a split slot's 15 entries, left without one.
    pub(super) crowded: u64,
}

/// What the map's readers read with no lock.
#[derive(Debug)]
pub(super) struct Shared {
    /// The directory.
    pub(super) directory: Directory,
    /// The run's slots.
    pub(super) run: u32,
    /// The first split value.
    pub(super) split_first: u32,
    /// The fault buffer's card address; 0 for none.
    pub(super) faults: u64,
    /// Per value, the second of the map's clock it was last used in.
    used: Box<[AtomicU32]>,
    /// Values freed after a retirement so far.
    reuses: AtomicU64,
    /// The fed heap's first byte and end as value 1 reads it; both 0
    /// before it is placed.
    fed: [AtomicU64; 2],
    /// The map's clock, in seconds.
    now: AtomicU32,
}

impl Shared {
    /// Readers' side of a map over `directory` with a run of `run` slots,
    /// its last eighth split values, and the fault buffer at `faults`.
    pub(super) fn new(directory: Directory, run: u32, faults: u64) -> Self {
        Self {
            directory,
            run,
            split_first: run - run / 8,
            faults,
            used: (0..run).map(|_| AtomicU32::new(0)).collect(),
            reuses: AtomicU64::new(0),
            fed: [const { AtomicU64::new(0) }; 2],
            now: AtomicU32::new(0),
        }
    }

    /// Whether title memory `[base, base + size)` reads exactly by address
    /// now: within the fed heap as value 1 reads it, or one value reading
    /// every byte of it, through whole entries or runs of split pages
    /// with no mixed sub-page, and no value freed again meanwhile. That
    /// value is marked used. No lock taken.
    pub(super) fn exact(&self, base: u64, size: u64) -> bool {
        let Some(end) = base.checked_add(size.max(1)) else {
            return false;
        };
        let fed_end = self.fed[1].load(Ordering::Acquire);
        if fed_end != 0 && base >= self.fed[0].load(Ordering::Acquire) && end <= fed_end {
            return true;
        }
        let (first, last) = (base / PAGE, (end - 1) / PAGE);
        if last >= self.directory.pages() || last - first >= MOST_PAGES {
            return false;
        }
        let reuses = self.reuses.load(Ordering::Acquire);
        let mut named = None;
        for page in first..=last {
            let from = if page == first { base % PAGE } else { 0 };
            let to = if page == last {
                (end - 1) % PAGE
            } else {
                PAGE - 1
            };
            let Some(value) = self.reading(page, from, to) else {
                return false;
            };
            if *named.get_or_insert(value) != value {
                return false;
            }
        }
        if self.reuses.load(Ordering::Acquire) != reuses {
            return false;
        }
        named.inspect(|&value| self.touch(value)).is_some()
    }

    /// The value every byte from `from` to `to` of page `page` reads
    /// through, its guard left out; none where none does.
    fn reading(&self, page: u64, from: u64, to: u64) -> Option<u32> {
        let (value, _) = halves(self.directory.entry(page));
        let value = value & !READ_ONLY;
        if value == 0 {
            return None;
        }
        if value < self.split_first {
            return Some(value);
        }
        let slot = self.directory.slot(value - self.split_first)?;
        slot.holding(from / SUB_PAGE, to / SUB_PAGE)
            .map(|value| value & !READ_ONLY)
    }

    /// The fed heap's first byte and bytes as value 1 reads it, once
    /// placed.
    pub(super) fn fed(&self) -> Option<(u64, u64)> {
        let end = self.fed[1].load(Ordering::Acquire);
        let start = self.fed[0].load(Ordering::Acquire);
        (end != 0).then(|| (start, end - start))
    }

    /// Page `page`'s entry: its value with the guard, and its offset.
    pub(super) fn entry(&self, page: u64) -> (u32, u32) {
        halves(self.directory.entry(page))
    }

    /// Marks `value` used in the map's second, storing only a change.
    pub(super) fn touch(&self, value: u32) {
        let now = self.now.load(Ordering::Relaxed);
        if let Some(used) = usize::try_from(value).ok().and_then(|at| self.used.get(at))
            && used.load(Ordering::Relaxed) != now
        {
            used.store(now, Ordering::Relaxed);
        }
    }

    /// The second `value` was last used in.
    pub(super) fn used(&self, value: u32) -> u32 {
        usize::try_from(value)
            .ok()
            .and_then(|at| self.used.get(at))
            .map_or(0, |used| used.load(Ordering::Relaxed))
    }

    /// Sets the map's clock to `seconds`.
    pub(super) fn set_now(&self, seconds: u32) {
        self.now.store(seconds, Ordering::Relaxed);
    }

    /// The map's clock.
    pub(super) fn now(&self) -> u32 {
        self.now.load(Ordering::Relaxed)
    }

    /// Values freed after a retirement so far.
    #[cfg(test)]
    pub(super) fn reuses(&self) -> u64 {
        self.reuses.load(Ordering::Acquire)
    }
}

/// The address map's writer: what each value names, the values free and
/// those waiting, and the pages placed. Behind one lock; readers read
/// [`Shared`] alone.
#[derive(Debug)]
pub(super) struct Map<C> {
    /// What readers read.
    shared: Arc<Shared>,
    /// The order of the lists that read the map.
    order: &'static Order,
    /// What each value names; none for a free or waiting one.
    named: Vec<Option<Named<C>>>,
    /// Copy values free, the next given last.
    free: Vec<u32>,
    /// Split values free, the next given last.
    free_splits: Vec<u32>,
    /// Values by copy serial and part.
    by_part: HashMap<(u64, u32), u32>,
    /// Retired values waiting, oldest first.
    resting: VecDeque<Rest<C>>,
    /// The pages with an entry.
    placed: BTreeSet<u64>,
    /// The serials of copies whose entries take stores by address.
    open: HashSet<u64>,
    /// The serial of the fed heap's copy, once known.
    fed: Option<u64>,
    /// The values given since the last place, retired where no page names
    /// them once it is done.
    fresh: Vec<u32>,
    /// What it did since the counts were last taken.
    counts: Counts,
}

impl<C: Shown> Map<C> {
    /// An empty map whose readers read `shared` and whose values wait for
    /// the lists of `order`.
    pub(super) fn new(shared: Arc<Shared>, order: &'static Order) -> Self {
        let run = shared.run;
        let first = shared.split_first;
        Self {
            named: (0..run).map(|_| None).collect(),
            free: (FED_VALUE + 1..first).rev().collect(),
            free_splits: (first..run).rev().collect(),
            shared,
            order,
            by_part: HashMap::new(),
            resting: VecDeque::new(),
            placed: BTreeSet::new(),
            open: HashSet::new(),
            fed: None,
            fresh: Vec::new(),
            counts: Counts::default(),
        }
    }

    /// What readers read.
    pub(super) const fn shared(&self) -> &Arc<Shared> {
        &self.shared
    }

    /// What it did since the last take, taken.
    pub(super) fn take_counts(&mut self) -> Counts {
        std::mem::take(&mut self.counts)
    }

    /// The copy values free, those waiting, and the parts and split pages
    /// named.
    pub(super) fn figures(&self) -> (usize, usize, usize, usize) {
        let (parts, splits) = self
            .named
            .iter()
            .flatten()
            .fold((0, 0), |(parts, splits), named| match named {
                Named::Part { .. } => (parts + 1, splits),
                Named::Split { .. } => (parts, splits + 1),
            });
        (self.free.len(), self.resting.len(), parts, splits)
    }

    /// The pages with an entry.
    pub(super) fn placed(&self) -> impl Iterator<Item = u64> + '_ {
        self.placed.iter().copied()
    }

    /// The pages with an entry that meet title memory `[start, start +
    /// bytes)`.
    pub(super) fn placed_in(&self, start: u64, bytes: u64) -> Vec<u64> {
        let first = start / PAGE;
        let last = start.saturating_add(bytes.max(1) - 1) / PAGE;
        self.placed.range(first..=last).copied().collect()
    }

    /// Whether page `page` has an entry.
    pub(super) fn has(&self, page: u64) -> bool {
        self.placed.contains(&page)
    }

    /// Marks every value page `page` reads through used.
    pub(super) fn touch_page(&self, page: u64) {
        for value in named_values(&self.current(page)) {
            self.shared.touch(value);
        }
    }

    /// The copy and part `value` shows, for a part's value.
    pub(super) fn part(&self, value: u32) -> Option<(&Arc<C>, u32)> {
        match self.named.get(usize::try_from(value).ok()?)?.as_ref()? {
            Named::Part { copy, part, .. } => Some((copy, *part)),
            Named::Split { .. } => None,
        }
    }

    /// Each value named, with what its views show: a part's own, a split
    /// value's its designated part's.
    pub(super) fn each_shown(&self, mut show: impl FnMut(u32, Option<(&C, u32)>)) {
        for (value, named) in (0_u32..).zip(&self.named) {
            match named {
                Some(Named::Part { copy, part, .. }) => show(value, Some((copy, *part))),
                Some(Named::Split { designated, .. }) => {
                    show(
                        value,
                        self.part(*designated).map(|(copy, part)| (&**copy, part)),
                    );
                }
                None => {}
            }
        }
    }

    /// The fed heap's copy is the one of serial `serial`: its first part
    /// takes value 1.
    pub(super) fn set_fed(&mut self, serial: u64) {
        self.fed = Some(serial);
    }

    /// Whether the fed heap's first part holds value 1.
    pub(super) fn fed_named(&self) -> bool {
        self.part(FED_VALUE).is_some()
    }

    /// Tells readers the fed heap reads through value 1 from `start` for
    /// `bytes`.
    pub(super) fn publish_fed(&self, start: u64, bytes: u64) {
        self.shared.fed[0].store(start, Ordering::Release);
        self.shared.fed[1].store(start.saturating_add(bytes), Ordering::Release);
    }

    /// The bit `copy`'s entries carry: none for a window or a copy open to
    /// stores by address, the read-only bit for any other.
    fn guard(&self, copy: &C) -> u32 {
        if copy.window() || self.open.contains(&copy.serial()) {
            0
        } else {
            READ_ONLY
        }
    }

    /// Opens the copy of serial `serial` to stores by address: every page
    /// naming it written again without the read-only bit for it. Whether
    /// it was not open before.
    pub(super) fn open(&mut self, serial: u64, views: &mut dyn Views<C>) -> bool {
        if !self.open.insert(serial) {
            return false;
        }
        let values: Vec<u32> = self
            .by_part
            .iter()
            .filter(|&(&(known, _), _)| known == serial)
            .map(|(_, &value)| value)
            .collect();
        for value in values {
            self.rewrite_value(value, |entry| Some((entry.0 & !READ_ONLY, entry.1)), views);
        }
        true
    }

    /// The value showing part `part` of `copy`, given now where it has
    /// none: value 1 to the fed heap's first part, even where it took
    /// another before the fed heap was known, else the next free one, its
    /// views written; none where none is free.
    fn value_of(&mut self, copy: &Arc<C>, part: u32, views: &mut dyn Views<C>) -> Option<u32> {
        let key = (copy.serial(), part);
        let fed = self.fed == Some(key.0) && part == 0;
        if let Some(&value) = self.by_part.get(&key)
            && (!fed || value == FED_VALUE)
        {
            return Some(value);
        }
        let value = if fed {
            FED_VALUE
        } else if let Some(value) = self.free.pop() {
            value
        } else {
            self.counts.no_value += 1;
            return None;
        };
        let slot = self.named.get_mut(usize::try_from(value).ok()?)?;
        *slot = Some(Named::Part {
            copy: Arc::clone(copy),
            part,
            refs: 0,
        });
        self.by_part.insert(key, value);
        views.show(value, Some((copy, part)));
        self.shared.touch(value);
        self.fresh.push(value);
        self.counts.numbered += 1;
        Some(value)
    }

    /// The pieces of page `page` as they read: each cut where its copy's
    /// parts change, given the value of its part, adjacent pieces reading
    /// alike joined.
    fn reading_of(
        &mut self,
        page: u64,
        pieces: &[Piece<C>],
        views: &mut dyn Views<C>,
    ) -> Vec<Placed> {
        let start = page * PAGE;
        let mut placed = Vec::new();
        for piece in pieces {
            let Some(copy) = &piece.copy else {
                placed.push((piece.from, piece.to, None));
                continue;
            };
            let (first, length) = copy.range();
            let mut from = piece.from;
            while from < piece.to {
                let at = start + u64::from(from);
                let Some(into) = at.checked_sub(first).filter(|&into| into < length) else {
                    placed.push((from, piece.to, None));
                    break;
                };
                let part = into / PART;
                let part_start = first + part * PART;
                let part_end = (part_start + PART).min(first + length);
                let to = u32::try_from(part_end.saturating_sub(start))
                    .unwrap_or(PAGE_BYTES)
                    .min(piece.to);
                let entry = u32::try_from(part).ok().and_then(|part| {
                    let value = self.value_of(copy, part, views)?;
                    let offset = start.wrapping_sub(part_start) & u64::from(u32::MAX);
                    Some((value | self.guard(copy), u32::try_from(offset).ok()?))
                });
                placed.push((from, to.max(from + 1), entry));
                from = to.max(from + 1);
            }
        }
        joined(placed)
    }

    /// Places page `page` as `pieces` say, each piece read through its
    /// copy's value; nothing past the directory or at its last page.
    pub(super) fn place(
        &mut self,
        page: u64,
        pieces: &[Piece<C>],
        views: &mut dyn Views<C>,
    ) -> Change {
        if page + 1 >= self.shared.directory.pages() {
            return Change::Same;
        }
        let reading = self.reading_of(page, pieces, views);
        let change = self.write(page, reading, views);
        self.retire_unnamed();
        change
    }

    /// The pieces page `page` reads as now: a whole entry's one, a split
    /// page's own, or one reading nothing.
    pub(super) fn current(&self, page: u64) -> Vec<Placed> {
        let (value, offset) = self.shared.entry(page);
        let bare = value & !READ_ONLY;
        if bare == 0 {
            return vec![(0, PAGE_BYTES, None)];
        }
        if bare < self.shared.split_first {
            return vec![(0, PAGE_BYTES, Some((value, offset)))];
        }
        match self
            .named
            .get(usize::try_from(bare).unwrap_or(usize::MAX))
            .and_then(Option::as_ref)
        {
            Some(Named::Split { pieces, .. }) => pieces.clone(),
            _ => vec![(0, PAGE_BYTES, None)],
        }
    }

    /// Writes page `page` to read as `reading`: nothing where it reads so
    /// already; else `views` told the copies it will read through, the
    /// values it names counted, a split page's slot written and shown
    /// first, its entry stored in one store, `views` told what it reads
    /// now, and the values the page named before let go, one no page names
    /// any more retired, its split value with them.
    fn write(&mut self, page: u64, reading: Vec<Placed>, views: &mut dyn Views<C>) -> Change {
        let reading = crowded_out(reading, &mut self.counts.crowded);
        let before = self.current(page);
        if before == reading {
            return Change::Same;
        }
        let copies = self.copies_of(&reading);
        views.reads(page, &copies, false);
        let (old_value, _) = self.shared.entry(page);
        let old_values = named_values(&before);
        let (entry, offset, named) = match shape(&reading) {
            Shape::Empty => (0, 0, BTreeSet::new()),
            Shape::Whole(value, offset) => (value, offset, BTreeSet::from([value & !READ_ONLY])),
            Shape::Split => {
                if let Some(written) = self.split(reading, views) {
                    written
                } else {
                    self.counts.no_split += 1;
                    (0, 0, BTreeSet::new())
                }
            }
        };
        for &value in &named {
            self.refer(value, 1);
        }
        fence(Ordering::SeqCst);
        self.shared.directory.write(page, entry, offset);
        for &value in &old_values {
            self.refer(value, -1);
        }
        let old_bare = old_value & !READ_ONLY;
        if old_bare >= self.shared.split_first {
            self.retire(old_bare);
        }
        views.reads(page, if entry == 0 { &[] } else { &copies }, true);
        if entry == 0 {
            self.placed.remove(&page);
            self.counts.cleared += 1;
            Change::Cleared
        } else {
            self.placed.insert(page);
            self.counts.written += 1;
            Change::Written
        }
    }

    /// The copy each piece of `reading` with an entry reads through, with
    /// the piece's first byte and end in its page.
    fn copies_of(&self, reading: &[Placed]) -> Vec<(Arc<C>, u32, u32)> {
        reading
            .iter()
            .filter_map(|&(from, to, entry)| {
                let (value, _) = entry?;
                let (copy, _) = self.part(value & !READ_ONLY)?;
                Some((Arc::clone(copy), from, to))
            })
            .collect()
    }

    /// Writes a split slot for a page reading as `reading`, shown as its
    /// designated piece's part: the page's entry, value and offset, and
    /// the values the slot names; none where no split value is free.
    fn split(
        &mut self,
        reading: Vec<Placed>,
        views: &mut dyn Views<C>,
    ) -> Option<(u32, u32, BTreeSet<u32>)> {
        let (spec, (designated, offset)) = spec_of(&reading)?;
        let value = self.free_splits.pop()?;
        let index = value - self.shared.split_first;
        self.shared.directory.write_slot(index, &spec);
        let bare = designated & !READ_ONLY;
        let shown = self.part(bare).map(|(copy, part)| (Arc::clone(copy), part));
        views.show(value, shown.as_ref().map(|(copy, part)| (&**copy, *part)));
        self.counts.splits += 1;
        self.counts.mixed += spec
            .runs
            .iter()
            .filter(|run| run.mixed)
            .map(|run| u64::from(run.last - run.first) + 1)
            .sum::<u64>();
        let named: BTreeSet<u32> = spec
            .copies
            .iter()
            .map(|&(value, _)| value & !READ_ONLY)
            .filter(|&value| value != 0)
            .collect();
        if let Some(slot) = self.named.get_mut(usize::try_from(value).ok()?) {
            *slot = Some(Named::Split {
                designated: bare,
                pieces: reading,
            });
        }
        Some((value | (designated & READ_ONLY), offset, named))
    }

    /// Moves the count of pages naming `value` by `by`; one named by none
    /// is retired.
    fn refer(&mut self, value: u32, by: i32) {
        let Some(Some(Named::Part { refs, .. })) = usize::try_from(value)
            .ok()
            .and_then(|at| self.named.get_mut(at))
        else {
            return;
        };
        *refs = refs.saturating_add_signed(by);
        if *refs == 0 {
            self.retire(value);
        }
    }

    /// Retires each value given since the last place that no page names,
    /// as one given for a piece left out of its page is.
    fn retire_unnamed(&mut self) {
        for value in std::mem::take(&mut self.fresh) {
            let unnamed = matches!(
                usize::try_from(value)
                    .ok()
                    .and_then(|at| self.named.get(at)),
                Some(Some(Named::Part { refs: 0, .. }))
            );
            if unnamed {
                self.retire(value);
            }
        }
    }

    /// Retires `value`: it names nothing from now on and waits, with the
    /// copy it showed, for the lists live now; never the fed heap's.
    fn retire(&mut self, value: u32) {
        if value == FED_VALUE {
            return;
        }
        let Some(named) = usize::try_from(value)
            .ok()
            .and_then(|at| self.named.get_mut(at))
            .and_then(Option::take)
        else {
            return;
        };
        let copy = match named {
            Named::Part { copy, part, .. } => {
                let key = (copy.serial(), part);
                if self.by_part.get(&key) == Some(&value) {
                    self.by_part.remove(&key);
                }
                Some(copy)
            }
            Named::Split { .. } => None,
        };
        self.resting.push_back(Rest {
            epoch: self.order.epoch(),
            value,
            copy,
        });
        self.counts.retired += 1;
    }

    /// Frees the retired values every list live at their retirement has
    /// run past: each shown as nothing and counted as given again for
    /// readers. The epoch moves on first when values were retired in the
    /// standing one, so lists joining later hold none. The copies the
    /// freed values showed, for the caller to let go.
    pub(super) fn settle(&mut self, views: &mut dyn Views<C>) -> Vec<Arc<C>> {
        if self
            .resting
            .back()
            .is_some_and(|rest| rest.epoch == self.order.epoch())
        {
            self.order.advance();
        }
        let oldest = self.order.oldest_live();
        let mut gone = Vec::new();
        while self.resting.front().is_some_and(|rest| rest.epoch < oldest) {
            let Some(rest) = self.resting.pop_front() else {
                break;
            };
            views.show(rest.value, None);
            gone.extend(rest.copy);
            self.shared.reuses.fetch_add(1, Ordering::AcqRel);
            if rest.value >= self.shared.split_first {
                self.free_splits.push(rest.value);
            } else {
                self.free.push(rest.value);
            }
            self.counts.freed += 1;
        }
        gone
    }

    /// Rewrites every page naming `value` with each of its pieces reading
    /// through it as `change` gives its entry anew, none for none.
    fn rewrite_value(
        &mut self,
        value: u32,
        change: impl Fn((u32, u32)) -> Option<(u32, u32)>,
        views: &mut dyn Views<C>,
    ) {
        let Some((copy, part)) = self.part(value) else {
            return;
        };
        let (start, length) = copy.range();
        let from = start + u64::from(part) * PART;
        let bytes = length.saturating_sub(u64::from(part) * PART).min(PART);
        for page in self.placed_in(from, bytes) {
            let reading = self.current(page);
            if !reading
                .iter()
                .any(|&(_, _, entry)| entry.is_some_and(|(named, _)| named & !READ_ONLY == value))
            {
                continue;
            }
            let anew = reading
                .into_iter()
                .map(|(from, to, entry)| match entry {
                    Some(entry) if entry.0 & !READ_ONLY == value => (from, to, change(entry)),
                    other => (from, to, other),
                })
                .collect();
            self.write(page, joined(anew), views);
        }
        self.retire_unnamed();
    }

    /// Takes `value` out of every page naming it, its pieces reading
    /// nothing; never the fed heap's.
    pub(super) fn unplace(&mut self, value: u32, views: &mut dyn Views<C>) {
        if value != FED_VALUE {
            self.rewrite_value(value, |_| None, views);
        }
    }

    /// The values of copies' parts, but the fed heap's, with the second
    /// each was last used in and whether its copy is a window.
    pub(super) fn parts(&self) -> Vec<(u32, u32, bool)> {
        (0_u32..)
            .zip(&self.named)
            .filter(|&(value, _)| value != FED_VALUE)
            .filter_map(|(value, named)| match named {
                Some(Named::Part { copy, .. }) => {
                    Some((value, self.shared.used(value), copy.window()))
                }
                _ => None,
            })
            .collect()
    }

    /// The copy values free and waiting to be.
    pub(super) fn spare(&self) -> usize {
        self.free.len()
            + self
                .resting
                .iter()
                .filter(|rest| rest.value < self.shared.split_first)
                .count()
    }
}

/// `placed` with adjacent pieces reading alike joined.
fn joined(placed: Vec<Placed>) -> Vec<Placed> {
    let mut out: Vec<Placed> = Vec::with_capacity(placed.len());
    for (from, to, entry) in placed {
        match out.last_mut() {
            Some(last) if last.2 == entry && last.1 == from => last.1 = to,
            _ => out.push((from, to, entry)),
        }
    }
    out
}

/// `reading` with the pieces past the 15th entry reading nothing, as a
/// split slot names no more, each counted in `crowded`.
fn crowded_out(reading: Vec<Placed>, crowded: &mut u64) -> Vec<Placed> {
    let mut entries: Vec<(u32, u32)> = Vec::new();
    let kept = reading
        .into_iter()
        .map(|(from, to, entry)| {
            let Some(entry) = entry else {
                return (from, to, None);
            };
            if entries.contains(&entry) {
                return (from, to, Some(entry));
            }
            if entries.len() < SLOT_COPIES - 1 {
                entries.push(entry);
                return (from, to, Some(entry));
            }
            *crowded += 1;
            (from, to, None)
        })
        .collect();
    joined(kept)
}

/// The values, guards left out, the pieces of `reading` name.
fn named_values(reading: &[Placed]) -> BTreeSet<u32> {
    reading
        .iter()
        .filter_map(|&(_, _, entry)| entry.map(|(value, _)| value & !READ_ONLY))
        .collect()
}

/// The shape of a page reading as `reading`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// It reads nothing.
    Empty,
    /// One entry reads all of it: the value with its guard and the offset.
    Whole(u32, u32),
    /// Its pieces read through more than one entry, or some read nothing.
    Split,
}

/// The shape of a page reading as `reading`, its pieces joined.
fn shape(reading: &[Placed]) -> Shape {
    match reading {
        [(0, PAGE_BYTES, Some((value, offset)))] => Shape::Whole(*value, *offset),
        _ if reading.iter().all(|&(_, _, entry)| entry.is_none()) => Shape::Empty,
        _ => Shape::Split,
    }
}

/// The split slot of a page reading as `reading`, with the entry of its
/// designated piece, the one at the page's start, else its first with
/// one: its entries in the order the pieces name them, and its runs of
/// sub-pages, a sub-page reading through the piece holding its first
/// byte and mixed where that piece ends within it. None where no piece
/// reads anything.
pub(super) fn spec_of(reading: &[Placed]) -> Option<(Spec, (u32, u32))> {
    let designated = reading
        .first()
        .and_then(|piece| piece.2)
        .or_else(|| reading.iter().find_map(|piece| piece.2))?;
    let mut copies = vec![(0, 0)];
    let mut runs: Vec<Run> = Vec::new();
    let mut at = 0;
    for sub in 0..SUB_PAGES {
        let start = u32::try_from(sub * SUB_PAGE).unwrap_or(PAGE_BYTES);
        let end = start + u32::try_from(SUB_PAGE).unwrap_or(0);
        while reading.get(at).is_some_and(|piece| piece.1 <= start) {
            at += 1;
        }
        let (_, to, entry) = *reading.get(at)?;
        let index = entry.map_or(0, |entry| {
            copies
                .iter()
                .position(|&known| known == entry)
                .unwrap_or_else(|| {
                    copies.push(entry);
                    copies.len() - 1
                })
        });
        let index = u8::try_from(index).unwrap_or(0);
        let mixed = to < end;
        let sub = u16::try_from(sub).unwrap_or(u16::MAX);
        match runs.last_mut() {
            Some(last) if !mixed && !last.mixed && last.index == index && last.last + 1 == sub => {
                last.last = sub;
            }
            _ => runs.push(Run {
                first: sub,
                last: sub,
                index,
                mixed,
            }),
        }
    }
    Some((Spec { copies, runs }, designated))
}
