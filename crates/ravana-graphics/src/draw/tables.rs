//! Pieces of the tables a draw makes afresh, spec 06 3.6.2: a small
//! vector held inline that spills to the heap, so a bind's handful of
//! (slot, offset) pairs takes no allocation; the hash of a table's
//! records, two multiplications a record, read where they lie; the
//! readers a table was made ready for at a list's epoch, at most 16; the
//! entries a list readied a table's views for, so a bind readies those its
//! program reads that no readying standing covers; and the tables a list
//! made afresh, found again by their records, so draws that read the same
//! table share its scratch slots, with those its latest bind took by root
//! slot, where the fill light finds what a dispatch read. The title fills
//! most tables anew for every call, in slots of a ring, so a table is found
//! again by its place and records, or with `RAVANA_TABLES_BY_RECORDS=1` by
//! its records alone, wherever the title filled them.

use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::hash::BuildHasherDefault;
use std::sync::Arc;

use ravana_core::switches::{Flag, Rule};

use crate::descriptor::pc::Rests;
use crate::list::host::Spread;
use crate::resource::copies::PcTexture;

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

/// Whether a list makes a record's view readable once while nothing it
/// rests on moved: `RAVANA_READY_ONCE`, on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests ready views once only as each test says")
)]
static READY_ONCE: Flag = Flag::new("RAVANA_READY_ONCE", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What the tests take [`ready_once`] to say on their thread.
    pub(crate) static READY_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a list makes a record's view readable once while nothing it
/// rests on moved: `RAVANA_READY_ONCE`, on unless 0; in tests only as the
/// test on the thread says, so each test binds the way it means.
pub fn ready_once() -> bool {
    #[cfg(test)]
    {
        READY_TESTED.get()
    }
    #[cfg(not(test))]
    {
        READY_ONCE.on()
    }
}

/// Whether each table record is read and decoded only once:
/// `RAVANA_RECORDS_ONCE`, on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests read records once only as each test says")
)]
static RECORDS_ONCE: Flag = Flag::new("RAVANA_RECORDS_ONCE", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What [`records_once`] returns on this test thread.
    pub(crate) static RECORDS_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether each table record is read and decoded only once:
/// `RAVANA_RECORDS_ONCE`, on unless 0. In tests, the test thread decides.
pub fn records_once() -> bool {
    #[cfg(test)]
    {
        RECORDS_TESTED.get()
    }
    #[cfg(not(test))]
    {
        RECORDS_ONCE.on()
    }
}

/// Whether a texture state change keeps constant and buffer views readied:
/// `RAVANA_READY_BY_KIND`, on unless 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests ready views by kind only as each test says")
)]
static READY_BY_KIND: Flag = Flag::new("RAVANA_READY_BY_KIND", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What [`ready_by_kind`] returns on this test thread.
    pub(crate) static KIND_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a texture state change keeps constant and buffer views readied:
/// `RAVANA_READY_BY_KIND`, on unless 0. In tests, the test thread decides.
pub fn ready_by_kind() -> bool {
    #[cfg(test)]
    {
        KIND_TESTED.get()
    }
    #[cfg(not(test))]
    {
        READY_BY_KIND.on()
    }
}

/// Whether each view a list readied stands on what it rests on alone:
/// `RAVANA_READY_STANDS`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests let readied views stand alone only as each test says"
    )
)]
static READY_STANDS: Flag = Flag::new("RAVANA_READY_STANDS", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What [`ready_stands`] returns on this test thread.
    pub(crate) static STANDS_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether each view a list readied stands on what it rests on alone, a
/// view of the game's memory while no change of the memory table's answers
/// came over its own memory and a texture's view while its copy is still
/// the texture's, rather than every view the list readied being readied
/// again at a change of the answers anywhere or at any slot an event made
/// again: `RAVANA_READY_STANDS`, on unless 0. In tests, the test thread
/// decides.
pub fn ready_stands() -> bool {
    #[cfg(test)]
    {
        STANDS_TESTED.get()
    }
    #[cfg(not(test))]
    {
        READY_STANDS.on()
    }
}

/// Whether views readied at stamp `at` are still ready at `stamp`. They are
/// when the stamps match. With `by_kind`, views that depend on no texture
/// also stay ready when only the first word, the list's texture state
/// changes, differs.
pub fn stands<const N: usize>(
    at: [u64; N],
    stamp: [u64; N],
    (textures, by_kind): (bool, bool),
) -> bool {
    at == stamp || (by_kind && !textures && at[1..] == stamp[1..])
}

/// The write locks a view a list readied over a buffer object the
/// processor writes rests on, as an object read while a lock on it is
/// open has its bytes sent up ahead of the list.
#[derive(Debug, Clone)]
pub enum Opened {
    /// The object its readying read, with its opens, closes and uploads
    /// counted before its lock was looked at.
    Object(Arc<crate::memory::uploaded::Object>, u64),
    /// Any such object, for a readying that read more than one: the write
    /// locks opened on them all before it began.
    Anywhere(u64),
}

impl Opened {
    /// Whether no lock opened on what it names since.
    fn stands(&self) -> bool {
        match self {
            Self::Object(object, events) => object.events() == *events,
            Self::Anywhere(opened) => *opened == crate::memory::uploaded::opened(),
        }
    }
}

/// What a view a list readied rests on besides the list's own moves of
/// copies and writes of title memory, which it stands on alone with
/// `RAVANA_READY_STANDS`.
#[derive(Debug, Clone)]
pub enum Rested {
    /// Nothing it stands on: a view being readied, until
    /// [`Readied::rests`] says what it rests on, or a texture view without
    /// `RAVANA_READY_STANDS`, which stands on the stamp alone. Counted as
    /// a texture view.
    Pending,
    /// The game's memory, the memory table's answers over it standing at
    /// `at`, and for a view whose copy is a buffer object's the processor
    /// writes, the write locks opened on it.
    Memory {
        /// The table's answers it stands at.
        at: u64,
        /// The memory it reads, as address and bytes; none for a view of
        /// no memory.
        span: (u64, u64),
        /// The write locks opened on the buffer objects its readying read.
        opened: Option<Opened>,
    },
    /// A texture's copy, standing while it is still the texture's.
    Copy(Arc<PcTexture>),
    /// Anything else, standing while neither the memory table's answers
    /// moved nor an event made slots again, as every view stood before.
    Events {
        /// The table's answers when it was readied.
        answers: u64,
        /// The slots made again by events when it was readied.
        views: u64,
    },
}

impl Rested {
    /// What it depends on by kind: title memory alone, title memory through
    /// a buffer object the processor writes, or textures too.
    pub const fn kind(&self) -> Rests {
        match self {
            Self::Memory { opened: None, .. } => Rests::Memory,
            Self::Memory {
                opened: Some(_), ..
            } => Rests::Objects,
            Self::Pending | Self::Copy(_) | Self::Events { .. } => Rests::Textures,
        }
    }

    /// Whether it stands now, the memory table's answers trusted by their
    /// regions when `by_region` and not at an allotment's address, as
    /// [`crate::memory::table::kept_with`] judges them. A view of memory
    /// found standing by its regions stands from then on at the answers
    /// read before the look, as every move up to them was seen against its
    /// regions, so the next look at those answers looks at none.
    fn stands(&mut self, by_region: bool) -> bool {
        match self {
            Self::Pending => false,
            Self::Memory { at, span, opened } => {
                if opened.as_ref().is_some_and(|opened| !opened.stands()) {
                    return false;
                }
                if *span == (0, 0) {
                    return true;
                }
                let now = crate::memory::table::answers();
                if now == *at {
                    return true;
                }
                let memory = (span.0, span.1.max(1));
                let kept = crate::memory::table::kept_with(*at, memory, by_region);
                if kept == crate::memory::table::Kept::Moved {
                    return false;
                }
                *at = now;
                true
            }
            Self::Copy(copy) => crate::resource::copies::current(copy),
            Self::Events { answers, views } => {
                *answers == crate::memory::table::answers()
                    && *views == crate::descriptor::pc::views_moves()
            }
        }
    }
}

/// The records whose views a list readied at one stamp, with whether a
/// storing stage reads each and what each rests on, hashed in one
/// multiplication as each is looked up for every view a call reads. A new
/// stamp forgets them all. With by kind, a stamp that differs only in
/// texture state changes forgets only the texture views. With
/// `RAVANA_READY_STANDS` the stamp holds the list's own moves alone, and
/// each record stands on what it rests on.
#[derive(Debug, Default)]
pub struct Readied {
    /// The stamp: the list's texture state changes and title memory
    /// writes, and without `RAVANA_READY_STANDS` the memory table's
    /// answers and slots rebuilt by events.
    stamp: [u64; 4],
    /// Each record, whether a storing stage reads it, and what it rests
    /// on. A new record stands on nothing until [`Readied::rests`] says
    /// what it rests on.
    records: HashMap<(u64, bool), Rested, BuildHasherDefault<Spread>>,
}

impl Readied {
    /// What the readied view of `record` depends on, if it was readied at
    /// `stamp` and, `alone`, still stands on what it rests on, the memory
    /// table's answers trusted by their regions when `by_region`.
    /// Otherwise notes it as being readied, standing on nothing, and
    /// returns `None`. A new stamp first forgets every record, or with
    /// `by_kind`, only the texture views when only texture state changes
    /// differ.
    pub fn again(
        &mut self,
        stamp: [u64; 4],
        record: (u64, bool),
        (by_kind, alone, by_region): (bool, bool, bool),
    ) -> Option<Rests> {
        if stamp != self.stamp {
            if stands(self.stamp, stamp, (false, by_kind)) {
                self.records
                    .retain(|_, rested| rested.kind() != Rests::Textures);
            } else {
                self.records.clear();
            }
            self.stamp = stamp;
        }
        match self.records.entry(record) {
            Entry::Occupied(mut found) => {
                if !alone || found.get_mut().stands(by_region) {
                    return Some(found.get().kind());
                }
                found.insert(Rested::Pending);
                None
            }
            Entry::Vacant(free) => {
                free.insert(Rested::Pending);
                None
            }
        }
    }

    /// Notes what the readied view of `record` rests on.
    pub fn rests(&mut self, record: (u64, bool), rested: Rested) {
        if let Some(kept) = self.records.get_mut(&record) {
            *kept = rested;
        }
    }

    /// Forgets every record.
    pub fn clear(&mut self) {
        self.records.clear();
    }
}

/// Whether a list finds a table it made afresh again by its records alone,
/// wherever the title filled them: `RAVANA_TABLES_BY_RECORDS`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests find tables by records only as each test says"
    )
)]
static BY_RECORDS: Flag = Flag::new("RAVANA_TABLES_BY_RECORDS", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What the tests take [`by_records`] to say on their thread.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a list finds a table it made afresh again by its records
/// alone: `RAVANA_TABLES_BY_RECORDS`, on unless 0; in tests only as the
/// test on the thread says, so each test binds the way it means.
pub fn by_records() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        BY_RECORDS.on()
    }
}

/// What tells a table a list made afresh from another: where its first
/// descriptor is, 0 when found by its records alone, how many it takes,
/// the hash of their records, and the times the list had written title
/// memory, as a title copy between two draws may change the constants it
/// fills.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FreshKey {
    /// The title handle of its first descriptor, 0 when found by its
    /// records alone.
    pub handle: u64,
    /// How many descriptors it takes.
    pub count: u32,
    /// The hash of their records.
    pub hash: u64,
    /// The list's writes of title memory before it.
    pub written: u64,
}

/// When a list readied a table's views, which of its entries, and what they
/// depend on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadyAt {
    /// The stamp: the list's texture state changes and title memory
    /// writes, the memory table's answers, slots rebuilt by events and,
    /// with `RAVANA_READY_STANDS`, the write locks opened on buffer objects
    /// the processor writes.
    pub stamp: [u64; 5],
    /// Whether a storing stage reads them.
    pub stores: bool,
    /// Whether any of them depends on texture state.
    pub textures: bool,
    /// Whether any of them was read through a buffer object the processor
    /// writes, so the write locks opened since count.
    pub objects: bool,
    /// The entries readied, which alone the stamp stands for.
    pub entries: Covered,
}

impl ReadyAt {
    /// Whether the views stand at the list's stamp `stamp` for readers
    /// that store or not as `stores` says, as [`stands`] decides, by kind
    /// when `by_kind`; the write locks opened count only where a view was
    /// read through a buffer object the processor writes.
    pub fn stands_at(&self, mut stamp: [u64; 5], stores: bool, by_kind: bool) -> bool {
        if !self.objects {
            stamp[4] = self.stamp[4];
        }
        self.stores == stores && stands(self.stamp, stamp, (self.textures, by_kind))
    }
}

/// The words of a [`Covered`], a bit an entry: 256 entries.
const COVERED_WORDS: usize = 4;

/// The entries of a table a list readied at one stamp, a bit by entry
/// number below 256. Readying is the reading program's work, for the
/// entries it reads and no others, so a stamp stands for those alone, and a
/// program reading the same table, at its place or found by its records
/// elsewhere, readies the others it reads. An entry past the bits is never
/// covered: it is readied at every read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Covered([u64; COVERED_WORDS]);

impl Covered {
    /// Whether entry `number` is covered.
    pub fn covers(&self, number: u32) -> bool {
        usize::try_from(number / 64)
            .ok()
            .and_then(|word| self.0.get(word))
            .is_some_and(|bits| bits >> (number % 64) & 1 != 0)
    }

    /// Notes entry `number` covered, where it has a bit.
    pub fn cover(&mut self, number: u32) {
        if let Some(bits) = usize::try_from(number / 64)
            .ok()
            .and_then(|word| self.0.get_mut(word))
        {
            *bits |= 1 << (number % 64);
        }
    }
}

/// The readying a bind owes the entries of a table it reads, from what the
/// table's views were last made readable at: none for the entries covered
/// at a stamp that stands at the list's stamp now, each entry it reads
/// else; with what the entries covered and those readied since depend on,
/// and whether one was readied since.
#[derive(Debug, Clone, Copy, Default)]
pub struct Owing {
    /// The entries covered: those of a readying that stands, and those
    /// readied since.
    covered: Covered,
    /// Whether any of them depends on texture state.
    textures: bool,
    /// Whether any of them was read through a buffer object the processor
    /// writes.
    objects: bool,
    /// Whether an entry was readied since.
    readied: bool,
}

impl Owing {
    /// The readying owed a table whose views were made readable at `ready`,
    /// at the list's stamp `stamp`, for readers that store or not as
    /// `stores` says, by kind when `by_kind`: every entry where there is no
    /// stamp or no readying, or the readying stands no more, else those it
    /// does not cover.
    pub fn begin(
        stamp: Option<[u64; 5]>,
        ready: Option<ReadyAt>,
        (stores, by_kind): (bool, bool),
    ) -> Self {
        stamp
            .zip(ready)
            .filter(|(stamp, ready)| ready.stands_at(*stamp, stores, by_kind))
            .map_or_else(Self::default, |(_, ready)| Self {
                covered: ready.entries,
                textures: ready.textures,
                objects: ready.objects,
                readied: false,
            })
    }

    /// Whether entry `number` is owed its readying.
    pub fn owes(&self, number: u32) -> bool {
        !self.covered.covers(number)
    }

    /// Notes entry `number` readied, its view depending on what `rests`
    /// says.
    pub fn readied(&mut self, number: u32, rests: Rests) {
        self.covered.cover(number);
        self.textures |= rests == Rests::Textures;
        self.objects |= rests == Rests::Objects;
        self.readied = true;
    }

    /// Whether an entry was readied since it began, so the table's views
    /// are made readable at a new stamp.
    pub const fn any(&self) -> bool {
        self.readied
    }

    /// The table's views made readable at the list's stamp `stamp`, read
    /// once the readying ended, for readers that store or not as `stores`
    /// says: the entries covered when it began and those readied since. A
    /// readying that stood at the stamp read before it began stands with
    /// what was readied since at the stamp after, as the two differ only by
    /// what that readying moved, as within one readying of every entry.
    pub const fn ready_at(&self, stamp: [u64; 5], stores: bool) -> ReadyAt {
        ReadyAt {
            stamp,
            stores,
            textures: self.textures,
            objects: self.objects,
            entries: self.covered,
        }
    }
}

/// The tables a list made afresh, each with the first of the scratch
/// slots it took, the title handle it was made from and what its views
/// were last made readable at, held until the list is reset.
#[derive(Debug, Default)]
pub struct FreshTables {
    /// The first slot, the title handle and the readying of each, by key,
    /// hashed in a few multiplications as each table made afresh a call
    /// reads is looked up.
    made: HashMap<FreshKey, (u32, u64, Option<ReadyAt>), BuildHasherDefault<Spread>>,
    /// The tables the latest bind took, made or found again: root slot,
    /// first slot and how many.
    latest: Vec<(u8, u32, u32)>,
}

impl FreshTables {
    /// The first slot of the table made as `key` says, the title handle it
    /// was made from and what its views were last made readable at, when
    /// there is one.
    pub fn get(&self, key: &FreshKey) -> Option<(u32, u64, Option<ReadyAt>)> {
        self.made.get(key).copied()
    }

    /// Notes the table made as `key` says at slot `first` from the title
    /// handle `handle`, its views not made readable yet.
    pub fn insert(&mut self, key: FreshKey, (first, handle): (u32, u64)) {
        self.made.insert(key, (first, handle, None));
    }

    /// Notes that the views of the table made as `key` says were made
    /// readable at `ready`.
    pub fn readied(&mut self, key: &FreshKey, ready: ReadyAt) {
        if let Some(entry) = self.made.get_mut(key) {
            entry.2 = Some(ready);
        }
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

/// The hash begun for a table of `count` records.
fn begun(count: u64) -> u64 {
    MIX[0] ^ count.wrapping_mul(MIX[1])
}

/// `hash` with the first [`HASHED_BYTES`] of the record at `place` mixed in.
fn mixed(hash: u64, place: u64, record: [u8; HASHED_BYTES]) -> u64 {
    let mut low = [0; 8];
    low.copy_from_slice(&record[..8]);
    let mut high = [0; 4];
    high.copy_from_slice(&record[8..]);
    let first = u64::from_le_bytes(low);
    let second = u64::from(u32::from_le_bytes(high)) | place << 32;
    fold(hash ^ fold(first ^ MIX[1], second ^ MIX[2]), MIX[3])
}

/// The hash of the table of `records`, each [`RECORD_BYTES`] long: the
/// first 12 bytes of each with its place, two multiplications a record,
/// begun from the number of records.
pub fn records_hash(records: &[u8]) -> u64 {
    let (whole, _) = records.as_chunks::<RECORD_BYTES>();
    let count = u64::try_from(whole.len()).unwrap_or(u64::MAX);
    (0_u64..)
        .zip(whole)
        .fold(begun(count), |hash, (place, record)| {
            let mut first = [0; HASHED_BYTES];
            first.copy_from_slice(&record[..HASHED_BYTES]);
            mixed(hash, place, first)
        })
}

/// The hash of the `count` records from title handle `start`, as
/// [`records_hash`] hashes their bytes, each read where it lies: no copy
/// of the table is made.
///
/// # Safety
///
/// `start` is the handle of a descriptor of a view heap holding `count`
/// descriptors from it.
pub unsafe fn records_hash_at(start: usize, count: u32) -> u64 {
    unsafe { records_hash_of(start, count, 0..count) }
}

/// The hash of the records at `places` among the `count` records from
/// title handle `start`, each read where it lies and mixed with its place
/// as [`records_hash_at`] mixes it, begun from `count`: the places
/// `0..count` give [`records_hash_at`]'s hash.
///
/// # Safety
///
/// `start` is the handle of a descriptor of a view heap holding `count`
/// descriptors from it, and each of `places` is below `count`.
pub unsafe fn records_hash_of(
    start: usize,
    count: u32,
    places: impl IntoIterator<Item = u32>,
) -> u64 {
    places
        .into_iter()
        .fold(begun(u64::from(count)), |hash, place| {
            let at = start + usize::try_from(place).unwrap_or(0) * RECORD_BYTES;
            let record = std::ptr::with_exposed_provenance::<[u8; HASHED_BYTES]>(at);
            mixed(hash, u64::from(place), unsafe { record.read_unaligned() })
        })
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

    use super::{
        Covered, FreshKey, FreshTables, Inline, Opened, Owing, RECORD_BYTES, Reader, Readied,
        Ready, ReadyAt, Rested, records_hash, records_hash_at,
    };
    use crate::descriptor::pc::Rests;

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

    /// A table's records hashed where they lie hash as their bytes do,
    /// for tables of none to nine records, whatever the bytes past each
    /// record's first twelve.
    #[test]
    fn records_hash_where_they_lie() {
        let bytes: Vec<u8> = (0..9 * RECORD_BYTES)
            .map(|index| u8::try_from(index * 37 % 251).unwrap_or(0))
            .collect();
        for count in 0..=9_usize {
            let table = &bytes[..count * RECORD_BYTES];
            let start = table.as_ptr().expose_provenance();
            let counted = u32::try_from(count).unwrap();
            assert_eq!(
                unsafe { records_hash_at(start, counted) },
                records_hash(table)
            );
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
        let ready = ReadyAt {
            stamp: [1, 2, 3, 4, 5],
            stores: true,
            textures: false,
            objects: false,
            entries: Covered::default(),
        };
        let mut tables = FreshTables::default();
        tables.begin_bind();
        tables.insert(key, (640, 0x4000));
        tables.readied(&key, ready);
        tables.took(2, 640, 9);
        tables.took(0, 700, 3);
        assert_eq!(tables.taken(2), Some((640, 9)));
        assert_eq!(tables.taken(0), Some((700, 3)));
        assert_eq!(tables.taken(1), None);
        tables.begin_bind();
        assert_eq!(tables.taken(2), None);
        assert_eq!(tables.get(&key), Some((640, 0x4000, Some(ready))));
        tables.took(2, 640, 9);
        tables.reset();
        assert_eq!((tables.taken(2), tables.get(&key)), (None, None));
    }

    /// A table's views stand at the stamp they were readied at, for the
    /// same readers; by kind, through texture state changes alone where
    /// none depends on texture state; and through write locks opened since
    /// unless one was read through a buffer object the processor writes.
    #[test]
    fn tables_stand_at_their_stamp() {
        let ready = ReadyAt {
            stamp: [1, 2, 3, 4, 5],
            stores: true,
            textures: false,
            objects: false,
            entries: Covered::default(),
        };
        assert!(ready.stands_at([1, 2, 3, 4, 5], true, false));
        assert!(!ready.stands_at([1, 2, 3, 4, 5], false, false));
        assert!(ready.stands_at([1, 2, 3, 4, 6], true, false));
        assert!(!ready.stands_at([1, 2, 3, 5, 5], true, false));
        assert!(!ready.stands_at([1, 2, 4, 4, 5], true, false));
        assert!(!ready.stands_at([1, 3, 3, 4, 5], true, false));
        assert!(!ready.stands_at([9, 2, 3, 4, 5], true, false));
        assert!(ready.stands_at([9, 2, 3, 4, 6], true, true));
        let objects = ReadyAt {
            objects: true,
            ..ready
        };
        assert!(objects.stands_at([1, 2, 3, 4, 5], true, false));
        assert!(!objects.stands_at([1, 2, 3, 4, 6], true, false));
        assert!(!objects.stands_at([9, 2, 3, 4, 6], true, true));
        let textures = ReadyAt {
            textures: true,
            ..ready
        };
        assert!(!textures.stands_at([9, 2, 3, 4, 5], true, true));
    }

    /// A table's entries readied are covered by number, each apart, the
    /// first and last of a word alike; an entry past the bits is never
    /// covered, noted or not.
    #[test]
    fn readied_entries_are_covered_by_number() {
        let mut covered = Covered::default();
        for number in [0, 7, 63, 64, 255, 256, 9000] {
            covered.cover(number);
        }
        let held: Vec<u32> = (0..300).filter(|&number| covered.covers(number)).collect();
        assert_eq!(held, [0, 7, 63, 64, 255]);
        assert!(!covered.covers(9000) && !covered.covers(u32::MAX));
    }

    /// A bind owes each entry it reads where the table's readying stands no
    /// more or there is none, and only the entries it does not cover where
    /// it stands: a program reading entries 0 and 7 readies them, a second
    /// reading 0 to 7 then readies 1 to 6 alone, one a texture's view, and
    /// the readying after stands for all eight at the stamp read after,
    /// through a texture state change only while none of them depends on
    /// texture state; what the covered entries depend on is kept with them.
    /// A storing reader, or a list with no stamp, owes every entry again.
    #[test]
    fn binds_owe_the_entries_a_readying_does_not_cover() {
        let stamp = [1, 2, 3, 4, 5];
        let mut first = Owing::begin(Some(stamp), None, (false, true));
        assert!((0..8).all(|number| first.owes(number)) && !first.any());
        for number in [0, 7] {
            first.readied(number, Rests::Memory);
        }
        assert!(first.any());
        let ready = first.ready_at(stamp, false);
        let mut second = Owing::begin(Some(stamp), Some(ready), (false, true));
        let owed: Vec<u32> = (0..8).filter(|&number| second.owes(number)).collect();
        assert_eq!(owed, [1, 2, 3, 4, 5, 6]);
        assert!(!second.any());
        for number in owed {
            let rests = if number == 3 {
                Rests::Textures
            } else {
                Rests::Memory
            };
            second.readied(number, rests);
        }
        let moved = [6, 2, 3, 4, 5];
        let after = second.ready_at(moved, false);
        assert_eq!((after.textures, after.objects), (true, false));
        let standing = Owing::begin(Some(moved), Some(after), (false, true));
        assert!((0..8).all(|number| !standing.owes(number)));
        assert!(Owing::begin(Some([7, 2, 3, 4, 5]), Some(after), (false, true)).owes(0));
        assert!(!Owing::begin(Some([7, 2, 3, 4, 5]), Some(ready), (false, true)).owes(0));
        let objects = ReadyAt {
            objects: true,
            ..ready
        };
        let mut carried = Owing::begin(Some(stamp), Some(objects), (false, true));
        carried.readied(1, Rests::Memory);
        let kept = carried.ready_at(stamp, false);
        assert!(kept.objects && !kept.textures);
        assert!([0, 1, 7].iter().all(|&number| kept.entries.covers(number)));
        assert!(!kept.entries.covers(2));
        assert!(Owing::begin(Some(stamp), Some(ready), (true, true)).owes(0));
        assert!(Owing::begin(None, Some(ready), (false, true)).owes(0));
    }

    /// With views standing alone, a readied view of no memory stands, one
    /// still being readied never does, and one read through buffer objects
    /// the processor writes is readied again once a lock opened on them
    /// since; it counts as such a view, and like a view of memory alone it
    /// is kept through texture state changes, while views still being
    /// readied are let go then.
    #[test]
    fn readied_views_stand_alone() {
        let alone = (true, true, false);
        let stamp = [1, 2, 0, 0];
        let moved = [3, 2, 0, 0];
        let nothing = Rested::Memory {
            at: 0,
            span: (0, 0),
            opened: None,
        };
        let opened_since = Rested::Memory {
            at: 0,
            span: (0, 0),
            opened: Some(Opened::Anywhere(u64::MAX)),
        };
        let mut readied = Readied::default();
        assert_eq!(readied.again(stamp, (10, false), alone), None);
        readied.rests((10, false), nothing);
        assert_eq!(
            readied.again(stamp, (10, false), alone),
            Some(Rests::Memory)
        );
        assert_eq!(readied.again(stamp, (20, false), alone), None);
        assert_eq!(readied.again(stamp, (20, false), alone), None);
        assert_eq!(readied.again(stamp, (30, false), alone), None);
        readied.rests((30, false), opened_since.clone());
        assert_eq!(
            readied.again(stamp, (30, false), (true, false, false)),
            Some(Rests::Objects)
        );
        assert_eq!(readied.again(stamp, (30, false), alone), None);
        readied.rests((30, false), opened_since);
        assert_eq!(
            readied.again(moved, (10, false), alone),
            Some(Rests::Memory)
        );
        assert_eq!(
            readied.again(moved, (30, false), (true, false, false)),
            Some(Rests::Objects)
        );
        assert_eq!(
            readied.again(moved, (20, false), (true, false, false)),
            None
        );
    }
}
