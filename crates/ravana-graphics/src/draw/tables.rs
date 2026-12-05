//! Pieces of the tables a draw makes afresh, spec 06 3.6.2: a small
//! vector held inline that spills to the heap, so a bind's handful of
//! (slot, offset) pairs takes no allocation; the hash of a table's
//! records, two multiplications a record, as the standard hasher took 3 %
//! of the recording threads; the readers a table was made ready for at a
//! list's epoch, at most 16; and the tables a list made afresh, found
//! again by their records, so draws that read the same table share its
//! scratch slots, with those its latest bind took by root slot, where the
//! fill light finds what a dispatch read.

use std::collections::HashMap;

/// Up to `N` items held inline, more on the heap.
#[derive(Debug, Clone)]
pub enum Inline<T: Copy + Default, const N: usize> {
    /// The items, inline.
    Held {
        /// The room.
        items: [T; N],
        /// How many are held.
        len: usize,
    },
    /// The items, on the heap.
    Spilled(Vec<T>),
}

impl<T: Copy + Default, const N: usize> Default for Inline<T, N> {
    /// None, inline.
    fn default() -> Self {
        Self::Held {
            items: [T::default(); N],
            len: 0,
        }
    }
}

impl<T: Copy + Default + PartialEq, const N: usize> PartialEq for Inline<T, N> {
    /// Equal items in equal order, wherever they are held.
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl<T: Copy + Default, const N: usize> Inline<T, N> {
    /// Adds `item` last, moving to the heap when the room is full.
    pub fn push(&mut self, item: T) {
        match self {
            Self::Held { items, len } if *len < N => {
                items[*len] = item;
                *len += 1;
            }
            Self::Held { items, len } => {
                let mut spilled = items[..*len].to_vec();
                spilled.push(item);
                *self = Self::Spilled(spilled);
            }
            Self::Spilled(spilled) => spilled.push(item),
        }
    }

    /// The items.
    pub fn as_slice(&self) -> &[T] {
        match self {
            Self::Held { items, len } => &items[..*len],
            Self::Spilled(spilled) => spilled,
        }
    }

    /// The items, to change.
    fn as_mut_slice(&mut self) -> &mut [T] {
        match self {
            Self::Held { items, len } => &mut items[..*len],
            Self::Spilled(spilled) => spilled,
        }
    }

    /// Whether the items are on the heap.
    pub const fn spilled(&self) -> bool {
        matches!(self, Self::Spilled(_))
    }

    /// Sorts the items.
    pub fn sort(&mut self)
    where
        T: Ord,
    {
        self.as_mut_slice().sort_unstable();
    }

    /// Drops items equal to the one before them, moving back inline when
    /// what is left fits.
    pub fn dedup(&mut self)
    where
        T: PartialEq,
    {
        let slice = self.as_mut_slice();
        let mut kept = 0;
        for index in 0..slice.len() {
            if kept == 0 || slice[index] != slice[kept - 1] {
                slice[kept] = slice[index];
                kept += 1;
            }
        }
        match self {
            Self::Held { len, .. } => *len = kept,
            Self::Spilled(spilled) => {
                spilled.truncate(kept);
                if kept <= N {
                    let mut items = [T::default(); N];
                    items[..kept].copy_from_slice(spilled);
                    *self = Self::Held { items, len: kept };
                }
            }
        }
    }
}

/// The bytes of a view descriptor's record.
pub const RECORD_BYTES: usize = 32;

/// What tells a table a list made afresh from another: where its first
/// descriptor is, how many it takes, the hash of their records, and the
/// times the list had written title memory, as a title copy between two
/// draws may change the constants it fills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FreshKey {
    /// The title handle of its first descriptor.
    pub handle: u64,
    /// How many descriptors it takes.
    pub count: u32,
    /// The hash of their records.
    pub hash: u64,
    /// The list's writes of title memory before it.
    pub written: u64,
}

/// The tables a list made afresh, each with the first of the scratch
/// slots it took, held until the list is reset.
#[derive(Debug, Default)]
pub struct FreshTables {
    /// The first slot of each, by key.
    made: HashMap<FreshKey, u32>,
    /// The tables the latest bind took, made or found again: root slot,
    /// first slot and how many.
    latest: Vec<(u8, u32, u32)>,
}

impl FreshTables {
    /// The first slot of the table made as `key` says, when there is one.
    pub fn get(&self, key: &FreshKey) -> Option<u32> {
        self.made.get(key).copied()
    }

    /// Notes the table made as `key` says at slot `first`.
    pub fn insert(&mut self, key: FreshKey, first: u32) {
        self.made.insert(key, first);
    }

    /// Forgets them all, as the list's slots are given back.
    pub fn reset(&mut self) {
        self.made.clear();
        self.latest.clear();
    }

    /// Begins a bind: no table taken yet.
    pub fn begin_bind(&mut self) {
        self.latest.clear();
    }

    /// Notes that the bind took the table of root slot `slot`, `count`
    /// slots from `first`.
    pub fn took(&mut self, slot: u8, first: u32, count: u32) {
        self.latest.push((slot, first, count));
    }

    /// The first slot and count of the table of root slot `slot` the
    /// latest bind took, when it took one.
    pub fn taken(&self, slot: u8) -> Option<(u32, u32)> {
        self.latest
            .iter()
            .find(|&&(root, _, _)| root == slot)
            .map(|&(_, first, count)| (first, count))
    }
}

/// The bytes of a record a table's hash reads.
const HASHED_BYTES: usize = 12;

/// The constants the hash mixes in.
const MIX: [u64; 4] = [
    0x9E37_79B9_7F4A_7C15,
    0xBF58_476D_1CE4_E5B9,
    0x94D0_49BB_1331_11EB,
    0x2545_F491_4F6C_DD1D,
];

/// The two halves of the 128-bit product of `a` and `b`, folded.
fn fold(a: u64, b: u64) -> u64 {
    let product = u128::from(a) * u128::from(b);
    u64::try_from(product >> 64).unwrap_or(0)
        ^ u64::try_from(product & u128::from(u64::MAX)).unwrap_or(0)
}

/// The hash of the table of `records`, each [`RECORD_BYTES`] long: the
/// first 12 bytes of each with its place, two multiplications a record,
/// begun from the number of records.
pub fn records_hash(records: &[u8]) -> u64 {
    let count = (records.len() / RECORD_BYTES) as u64;
    let mut hash = MIX[0] ^ count.wrapping_mul(MIX[1]);
    let (whole, _) = records.as_chunks::<RECORD_BYTES>();
    for (place, record) in (0_u64..).zip(whole) {
        let mut low = [0; 8];
        low.copy_from_slice(&record[..8]);
        let mut high = [0; 4];
        high.copy_from_slice(&record[8..HASHED_BYTES]);
        let first = u64::from_le_bytes(low);
        let second = u64::from(u32::from_le_bytes(high)) | place << 32;
        let mixed = fold(first ^ MIX[1], second ^ MIX[2]);
        hash = fold(hash ^ mixed, MIX[3]);
    }
    hash
}

/// What a table was made ready for: the plan reading it, the depth target
/// the draw tests, how many entries it reads directly, and whether the
/// stage stores.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reader {
    /// The table plan's identity.
    pub plan: usize,
    /// The tested depth target, 0 for none.
    pub tested_depth: usize,
    /// The entries read directly.
    pub direct: u32,
    /// Whether the stage stores to buffers.
    pub stores: bool,
}

/// The readers a table was made ready for at one epoch of its list, each
/// with whether it read the tested depth target.
#[derive(Debug, Default)]
pub struct Ready {
    /// The epoch the readers are of.
    epoch: u64,
    /// The readers.
    readers: Vec<(Reader, bool)>,
}

impl Ready {
    /// The most readers kept.
    pub const MOST: usize = 16;

    /// Whether `reader` was made ready at `epoch`, and if so whether it
    /// read the tested depth target.
    pub fn find(&self, epoch: u64, reader: &Reader) -> Option<bool> {
        if epoch != self.epoch {
            return None;
        }
        self.readers
            .iter()
            .find(|(known, _)| known == reader)
            .map(|&(_, read)| read)
    }

    /// Notes `reader` made ready at `epoch`, reading the tested depth
    /// target when `read`: a new epoch forgets the readers of the last,
    /// keeping the room; past [`Ready::MOST`] readers none is noted.
    pub fn note(&mut self, epoch: u64, reader: Reader, read: bool) {
        if epoch != self.epoch {
            self.readers.clear();
            self.epoch = epoch;
        }
        if self.readers.len() < Self::MOST
            && !self.readers.iter().any(|(known, _)| *known == reader)
        {
            self.readers.push((reader, read));
        }
    }

    /// The room for readers.
    pub fn capacity(&self) -> usize {
        self.readers.capacity()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{FreshKey, FreshTables, Inline, RECORD_BYTES, Reader, Ready, records_hash};

    /// Spec 06 case 22: order is kept for 0 to 9 items across the inline
    /// room; sorting; dedup inline and spilled, moving back inline when
    /// what is left fits; equality by contents.
    #[test]
    fn inline_vectors() {
        for count in 0..10_u32 {
            let mut items: Inline<u32, 4> = Inline::default();
            for item in 0..count {
                items.push(item);
            }
            assert_eq!(items.as_slice(), (0..count).collect::<Vec<_>>());
            assert_eq!(items.spilled(), count > 4);
        }
        let mut items: Inline<u32, 4> = Inline::default();
        for item in [5, 1, 5, 3, 1, 3] {
            items.push(item);
        }
        items.sort();
        assert_eq!(items.as_slice(), [1, 1, 3, 3, 5, 5]);
        items.dedup();
        assert_eq!(items.as_slice(), [1, 3, 5]);
        assert!(!items.spilled());
        let mut held: Inline<u32, 4> = Inline::default();
        for item in [2, 2, 4] {
            held.push(item);
        }
        held.dedup();
        assert_eq!(held.as_slice(), [2, 4]);
        let mut wide: Inline<u32, 2> = Inline::default();
        for item in [1, 2, 3] {
            wide.push(item);
        }
        wide.dedup();
        assert!(wide.spilled());
        let mut same: Inline<u32, 4> = Inline::default();
        for item in [1, 3, 5] {
            same.push(item);
        }
        assert_eq!(items, same);
    }

    /// Spec 06 case 23: single records over a grid of words, in several
    /// places, hash apart from each other, from the empty table and from
    /// runs of zero records.
    #[test]
    fn record_hashes() {
        let words = [0_u32, 1, 0x8000_0000, u32::MAX];
        let mut seen = HashSet::new();
        assert!(seen.insert(records_hash(&[])));
        for length in 2..100 {
            assert!(seen.insert(records_hash(&vec![0; length * RECORD_BYTES])));
        }
        for &first in &words {
            for &second in &words {
                for &third in &words {
                    if first == 0 && second == 0 && third == 0 {
                        continue;
                    }
                    for place in 0..3 {
                        let mut table = vec![0_u8; 3 * RECORD_BYTES];
                        let at = place * RECORD_BYTES;
                        table[at..at + 4].copy_from_slice(&first.to_le_bytes());
                        table[at + 4..at + 8].copy_from_slice(&second.to_le_bytes());
                        table[at + 8..at + 12].copy_from_slice(&third.to_le_bytes());
                        assert!(seen.insert(records_hash(&table)));
                    }
                    let mut single = vec![0_u8; RECORD_BYTES];
                    single[..4].copy_from_slice(&first.to_le_bytes());
                    single[4..8].copy_from_slice(&second.to_le_bytes());
                    single[8..12].copy_from_slice(&third.to_le_bytes());
                    single[12..].fill(0xAB);
                    assert!(seen.insert(records_hash(&single)));
                }
            }
        }
    }

    /// Spec 06 case 24: nothing is found before noting; a noted reader is
    /// found at its epoch whatever it read; readers that differ are not; 16
    /// are kept at most; a new epoch keeps only its reader and the room; an
    /// old epoch finds nothing.
    #[test]
    fn ready_readers() {
        let reader = Reader {
            plan: 7,
            tested_depth: 0x1000,
            direct: 3,
            stores: false,
        };
        let mut ready = Ready::default();
        assert_eq!(ready.find(1, &reader), None);
        ready.note(1, reader, true);
        assert_eq!(ready.find(1, &reader), Some(true));
        for other in [
            Reader {
                stores: true,
                ..reader
            },
            Reader {
                direct: 4,
                ..reader
            },
            Reader {
                tested_depth: 0,
                ..reader
            },
        ] {
            assert_eq!(ready.find(1, &other), None);
        }
        for plan in 100..120 {
            ready.note(1, Reader { plan, ..reader }, false);
        }
        assert_eq!(
            ready.find(
                1,
                &Reader {
                    plan: 114,
                    ..reader
                }
            ),
            Some(false)
        );
        assert_eq!(
            ready.find(
                1,
                &Reader {
                    plan: 115,
                    ..reader
                }
            ),
            None
        );
        let room = ready.capacity();
        let fresh = Reader { plan: 9, ..reader };
        ready.note(2, fresh, false);
        assert_eq!(ready.find(2, &fresh), Some(false));
        assert_eq!(ready.find(2, &reader), None);
        assert_eq!(ready.capacity(), room);
        assert_eq!(ready.find(1, &fresh), None);
    }

    /// The tables a bind took are found by root slot until the next bind
    /// begins or the list is reset, and the tables made stay found by
    /// their records across binds.
    #[test]
    fn tables_taken_by_a_bind() {
        let key = FreshKey {
            handle: 0x4000,
            count: 9,
            hash: 77,
            written: 0,
        };
        let mut tables = FreshTables::default();
        tables.begin_bind();
        tables.insert(key, 640);
        tables.took(2, 640, 9);
        tables.took(0, 700, 3);
        assert_eq!(tables.taken(2), Some((640, 9)));
        assert_eq!(tables.taken(0), Some((700, 3)));
        assert_eq!(tables.taken(1), None);
        tables.begin_bind();
        assert_eq!(tables.taken(2), None);
        assert_eq!(tables.get(&key), Some(640));
        tables.took(2, 640, 9);
        tables.reset();
        assert_eq!((tables.taken(2), tables.get(&key)), (None, None));
    }
}
