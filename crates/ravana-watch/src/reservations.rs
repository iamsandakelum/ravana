//! The game's reservations of memory with the flags it asked them with,
//! the parts of a placeholder it split among them: what a range is for,
//! as the flags tell, for the card's side, which feeds the reservations
//! of the game's graphics heap to the card as one buffer. A range freed
//! forgets every reservation it overlaps, whole; a whole allocation freed
//! forgets those starting where it does. Every call that gives the game
//! memory notes one, its commits too, so they are kept by size class and
//! the smallest holding a range is found with a lookup or two a class,
//! however many there are.

use std::collections::BTreeMap;
use std::sync::{PoisonError, RwLock};

/// A reservation's first byte, and its turn among those noted.
type Key = (usize, u64);

/// A reservation's byte past its end, its flags and the protection the
/// game asked for.
type Held = (usize, u64, u32);

/// The size classes: class `k` holds the reservations of `2^k` bytes up
/// to `2^(k+1) - 1`.
const CLASSES: usize = usize::BITS as usize;

/// The reservations noted, by size class.
static RESERVATIONS: RwLock<Kept> = RwLock::new(Kept::new());

/// The game's heaps committed whole as they were reserved, read-write,
/// by first byte with the byte past each one's end: the write-combined
/// heap and the coherent ones, which the runtime answers with plain
/// committed memory and no view, and which the game frees only as it
/// ends, so their bytes are readable for the run with nothing asked of
/// Windows.
static COMMITTED: RwLock<BTreeMap<usize, usize>> = RwLock::new(BTreeMap::new());

/// Reservations by size class, each by its first byte and turn.
#[derive(Debug)]
struct Kept {
    /// Each class's reservations.
    classes: [BTreeMap<Key, Held>; CLASSES],
    /// A bit for each class holding any.
    filled: u64,
    /// The turn the next one noted takes.
    turn: u64,
}

/// The size class of a reservation of `bytes` bytes, 0 for none.
const fn class_of(bytes: usize) -> usize {
    if bytes == 0 {
        0
    } else {
        (usize::BITS - 1 - bytes.leading_zeros()) as usize
    }
}

/// The most bytes a reservation of size class `class` holds.
const fn widest(class: usize) -> usize {
    if class + 1 >= CLASSES {
        usize::MAX
    } else {
        (1 << (class + 1)) - 1
    }
}

/// The classes `bits` holds, smallest first.
fn classes_in(mut bits: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        if bits == 0 {
            return None;
        }
        let class = bits.trailing_zeros() as usize;
        bits &= bits - 1;
        Some(class)
    })
}

impl Kept {
    /// None noted.
    const fn new() -> Self {
        Self {
            classes: [const { BTreeMap::new() }; CLASSES],
            filled: 0,
            turn: 0,
        }
    }

    /// Notes `[at, end)` with `flags` and the protection `protect`; one
    /// already noted takes them and keeps its turn.
    fn add(&mut self, (at, end): (usize, usize), (flags, protect): (u64, u32)) {
        let class = class_of(end - at);
        let Some(map) = self.classes.get_mut(class) else {
            return;
        };
        if let Some((_, known)) = map
            .range_mut((at, 0)..=(at, u64::MAX))
            .find(|(_, held)| held.0 == end)
        {
            (known.1, known.2) = (flags, protect);
            return;
        }
        map.insert((at, self.turn), (end, flags, protect));
        self.turn += 1;
        self.filled |= 1 << class;
    }

    /// Forgets, with a length, every reservation overlapping
    /// `[at, at + len)`, whole; without, those starting at `at`.
    fn forget(&mut self, at: usize, len: usize) {
        let end = at.saturating_add(len);
        for class in classes_in(self.filled) {
            let Some(map) = self.classes.get_mut(class) else {
                continue;
            };
            let (low, high) = if len == 0 {
                (at, at)
            } else {
                (at.saturating_sub(widest(class)), end.saturating_sub(1))
            };
            let gone: Vec<Key> = map
                .range((low, 0)..=(high, u64::MAX))
                .filter(|&(&(start, _), &(stop, ..))| len == 0 || (stop > at && start < end))
                .map(|(&key, _)| key)
                .collect();
            for key in gone {
                map.remove(&key);
            }
            if map.is_empty() {
                self.filled &= !(1 << class);
            }
        }
    }

    /// Those noted with exactly `flags` as runs `[start, end)` in address
    /// order, those that touch or overlap joined.
    fn with_flags(&self, flags: u64) -> Vec<(usize, usize)> {
        let mut found: Vec<(usize, usize)> = self
            .classes
            .iter()
            .flat_map(BTreeMap::iter)
            .filter(|&(_, &(_, asked, _))| asked == flags)
            .map(|(&(start, _), &(stop, ..))| (start, stop))
            .collect();
        found.sort_unstable();
        let mut runs: Vec<(usize, usize)> = Vec::with_capacity(found.len());
        for (start, stop) in found {
            match runs.last_mut() {
                Some(run) if start <= run.1 => run.1 = run.1.max(stop),
                _ => runs.push((start, stop)),
            }
        }
        runs
    }

    /// The flags and the protection of the smallest one holding all of
    /// `[at, end)`, the first noted among the smallest.
    fn holding(&self, at: usize, end: usize) -> Option<(u64, u32)> {
        self.holder(at, end)
            .map(|holder| (holder.flags, holder.protect))
    }

    /// The smallest one holding all of `[at, end)`, the first noted among
    /// the smallest: classes looked at from the smallest that can hold the
    /// range, each from the lowest start that reaches its end, up to `at`,
    /// so the first class with one holds the smallest.
    fn holder(&self, at: usize, end: usize) -> Option<Holder> {
        let least = class_of(end.saturating_sub(at));
        for class in classes_in(self.filled & (u64::MAX << least)) {
            let low = end.saturating_sub(widest(class));
            if low > at {
                continue;
            }
            let found = self
                .classes
                .get(class)?
                .range((low, 0)..=(at, u64::MAX))
                .filter(|&(_, &(stop, ..))| end <= stop)
                .min_by_key(|&(&(start, turn), &(stop, ..))| (stop - start, turn));
            if let Some((&(start, turn), &(stop, flags, protect))) = found {
                return Some(Holder {
                    start,
                    end: stop,
                    turn,
                    flags,
                    protect,
                });
            }
        }
        None
    }
}

/// A reservation of the game's: its range, its turn among those noted,
/// which one made again over the same range after a free does not share,
/// and the flags and protection the game asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Holder {
    /// Its first byte.
    pub start: usize,
    /// The byte past its end.
    pub end: usize,
    /// Its turn among those noted.
    pub turn: u64,
    /// The flags the game asked for.
    pub flags: u64,
    /// The protection the game asked for.
    pub protect: u32,
}

/// Notes the reservation `[at, at + len)` made with `flags` and the
/// protection `protect`; an empty one is left out, and one already noted
/// takes them.
pub(crate) fn add(at: usize, len: usize, asked: (u64, u32)) {
    if len == 0 {
        return;
    }
    let end = at.saturating_add(len);
    RESERVATIONS
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .add((at, end), asked);
}

/// Forgets the reservations the game freed: with a length, every one that
/// overlaps `[at, at + len)`, whole; without (a whole allocation), those
/// starting at `at`.
pub(crate) fn forget(at: usize, len: usize) {
    RESERVATIONS
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .forget(at, len);
    let mut committed = COMMITTED.write().unwrap_or_else(PoisonError::into_inner);
    if len == 0 {
        committed.remove(&at);
    } else {
        let end = at.saturating_add(len);
        committed.retain(|&start, &mut heap_end| heap_end <= at || start >= end);
    }
}

/// Notes `[at, at + len)` one of the game's heaps committed whole as it
/// was reserved.
pub(crate) fn add_committed(at: usize, len: usize) {
    if len > 0 {
        COMMITTED
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(at, at.saturating_add(len));
    }
}

/// Whether `[at, at + len)`, a length of 0 taken as 1, lies wholly in one
/// of the game's heaps committed whole as it was reserved, so it reads
/// with nothing asked of Windows.
pub fn in_committed_heap(at: usize, len: usize) -> bool {
    let end = at.saturating_add(len.max(1));
    COMMITTED
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .range(..=at)
        .next_back()
        .is_some_and(|(_, &heap_end)| end <= heap_end)
}

/// The reservations made with exactly `flags` as runs `[start, end)` in
/// address order, those that touch or overlap joined.
pub fn with_flags(flags: u64) -> Vec<(usize, usize)> {
    RESERVATIONS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .with_flags(flags)
}

/// The flags and the protection of the smallest reservation holding all of
/// `[at, at + len)`, when one does; of the smallest, the first noted.
pub fn holding(at: usize, len: usize) -> Option<(u64, u32)> {
    let end = at.saturating_add(len.max(1));
    RESERVATIONS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .holding(at, end)
}

/// The smallest reservation holding all of `[at, at + len)`, a length of
/// 0 taken as 1, when one does; of the smallest, the first noted.
pub fn holder(at: usize, len: usize) -> Option<Holder> {
    let end = at.saturating_add(len.max(1));
    RESERVATIONS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .holder(at, end)
}

#[cfg(test)]
mod tests {
    use super::{Kept, holder, holding, in_committed_heap, with_flags};
    use crate::notices::{committed_heap, freed, reserved};

    /// The holder of a range is the smallest reservation around it, with
    /// its own range, flags and protection; the same range reserved again
    /// after a free takes a new turn, and noted again unfreed keeps it.
    #[test]
    fn holders_tell_their_range_and_turn() {
        let base = 0x7B_0000_0000;
        let size = 1 << 22;
        reserved(base, size, (0x23, 0x2404));
        reserved(base + size / 4, size / 4, (0x23, 0x2004));
        let first = holder(base + 8, 16).unwrap();
        assert_eq!(
            (first.start, first.end, first.flags, first.protect),
            (base, base + size, 0x23, 0x2404)
        );
        let inner = holder(base + size / 4, 1).unwrap();
        assert_eq!((inner.start, inner.end), (base + size / 4, base + size / 2));
        reserved(base, size, (0x23, 0x2404));
        assert_eq!(holder(base, 0), Some(first));
        freed(base, 0);
        reserved(base, size, (0x23, 0x2404));
        let again = holder(base, size).unwrap();
        assert_eq!((again.start, again.end), (first.start, first.end));
        assert_ne!(again.turn, first.turn);
        freed(base + size / 4, size / 4);
        freed(base, size);
        assert_eq!(holder(base, 1), None);
    }

    /// A reservation as a list of them in the order noted holds it: its
    /// first byte, the byte past its end, its flags and protection.
    type Listed = (usize, usize, u64, u32);

    /// Reservations are found by their flags alone, those that touch
    /// joined into one run and others apart; a part freed forgets the
    /// reservation it lies in, whole, and a whole allocation freed those
    /// starting where it does.
    #[test]
    fn reservations_by_their_flags() {
        let flags = 0x5A0;
        let base = 0x7C_0000_0000;
        let size = 1 << 20;
        reserved(base, size, (flags, 4));
        reserved(base + size, size, (flags, 4));
        reserved(base + 4 * size, size, (flags, 4));
        reserved(base + 2 * size, size, (flags + 1, 0x2404));
        reserved(base + 6 * size, 0, (flags, 4));
        assert_eq!(holding(base + 2 * size + 8, 16), Some((flags + 1, 0x2404)));
        assert_eq!(holding(base + 2 * size - 8, 16), None);
        assert_eq!(
            with_flags(flags),
            [(base, base + 2 * size), (base + 4 * size, base + 5 * size)]
        );
        assert_eq!(with_flags(flags + 1), [(base + 2 * size, base + 3 * size)]);
        freed(base + 4096, 4096);
        assert_eq!(
            with_flags(flags),
            [
                (base + size, base + 2 * size),
                (base + 4 * size, base + 5 * size)
            ]
        );
        freed(base + 4 * size, 0);
        assert_eq!(with_flags(flags), [(base + size, base + 2 * size)]);
        freed(base + size, size);
        freed(base + 2 * size, size);
        assert!(with_flags(flags).is_empty() && with_flags(flags + 1).is_empty());
    }

    /// Notes `[at, end)` in `listed` as a list in the order noted would.
    fn list_add(listed: &mut Vec<Listed>, (at, end): (usize, usize), (flags, protect): (u64, u32)) {
        match listed
            .iter_mut()
            .find(|&&mut (start, stop, ..)| start == at && stop == end)
        {
            Some(known) => (known.2, known.3) = (flags, protect),
            None => listed.push((at, end, flags, protect)),
        }
    }

    /// Forgets in `listed` what freeing `[at, at + len)` forgets.
    fn list_forget(listed: &mut Vec<Listed>, at: usize, len: usize) {
        let end = at.saturating_add(len);
        listed.retain(|&(start, stop, ..)| {
            if len == 0 {
                start != at
            } else {
                stop <= at || start >= end
            }
        });
    }

    /// The smallest of `listed` holding all of `[at, end)`, the first in
    /// order among the smallest, by its flags and protection.
    fn list_holding(listed: &[Listed], at: usize, end: usize) -> Option<(u64, u32)> {
        listed
            .iter()
            .filter(|&&(start, stop, ..)| start <= at && end <= stop)
            .min_by_key(|&&(start, stop, ..)| stop - start)
            .map(|&(_, _, flags, protect)| (flags, protect))
    }

    /// Reservations kept by size class answer as a list of every one in
    /// the order noted does: the smallest holding a range, the first noted
    /// among equals, through nested, overlapping and repeated notes and
    /// both kinds of freeing, and the runs of each flag.
    #[test]
    fn size_classes_answer_as_the_list_does() {
        let mut kept = Kept::new();
        let mut listed: Vec<Listed> = Vec::new();
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let base = 0x30_0000_0000_usize;
        let page = |pick: u64| base + usize::try_from(pick % 4096).unwrap() * 4096;
        let length = |pick: u64| 4096_usize << (pick % 12);
        for _ in 0..6000 {
            let at = page(next());
            match next() % 10 {
                0..=5 => {
                    let range = (at, at + length(next()));
                    let asked = (next() % 4, u32::try_from(next() % 3).unwrap());
                    kept.add(range, asked);
                    list_add(&mut listed, range, asked);
                }
                6 if !listed.is_empty() => {
                    let index = usize::try_from(next()).unwrap() % listed.len();
                    let (start, stop, ..) = listed[index];
                    let asked = (next() % 4, 9);
                    kept.add((start, stop), asked);
                    list_add(&mut listed, (start, stop), asked);
                }
                7 if !listed.is_empty() => {
                    let index = usize::try_from(next()).unwrap() % listed.len();
                    let start = listed[index].0;
                    kept.forget(start, 0);
                    list_forget(&mut listed, start, 0);
                }
                8 => {
                    let len = length(next()) / 8;
                    kept.forget(at, len);
                    list_forget(&mut listed, at, len);
                }
                _ => {}
            }
            for _ in 0..8 {
                let from = page(next()) + usize::try_from(next() % 4096).unwrap();
                let end = from + usize::try_from(next() % (1 << 16)).unwrap().max(1);
                assert_eq!(kept.holding(from, end), list_holding(&listed, from, end));
            }
        }
        for flags in 0..4 {
            let mut found: Vec<(usize, usize)> = listed
                .iter()
                .filter(|&&(_, _, asked, _)| asked == flags)
                .map(|&(start, stop, ..)| (start, stop))
                .collect();
            found.sort_unstable();
            let mut runs: Vec<(usize, usize)> = Vec::new();
            for (start, stop) in found {
                match runs.last_mut() {
                    Some(run) if start <= run.1 => run.1 = run.1.max(stop),
                    _ => runs.push((start, stop)),
                }
            }
            assert_eq!(kept.with_flags(flags), runs);
        }
        assert!(listed.len() > 64);
    }

    /// A heap committed whole holds every range wholly inside it and none
    /// that runs past it; freed, it holds none.
    #[test]
    fn committed_heaps_hold_their_ranges() {
        let base = 0x7D_0000_0000;
        let size = 1 << 20;
        committed_heap(base, size);
        assert!(in_committed_heap(base, size));
        assert!(in_committed_heap(base + 64, 0));
        assert!(!in_committed_heap(base + size - 8, 16));
        assert!(!in_committed_heap(base - 8, 16));
        freed(base + 4096, 4096);
        assert!(!in_committed_heap(base, 16));
    }
}
