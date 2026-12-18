//! The tables a list reads through lists, `RAVANA_TABLE_LISTS`: the list it
//! made of each table, a heap slot for each of the table's descriptors, kept
//! by the table's records until the list is reset, and the words of each
//! call's lists written into the list's upload memory for the card to read,
//! cut a few at a time from one piece, the words of the call before found
//! again where a call's are the same; and the lists the latest bind took,
//! by root slot, for the passes that bind what a call's tables hold. With
//! `RAVANA_LISTS_BY_RECORDS`, on unless 0, a list made stands on the moves
//! read before its words were taken, the memory table's answers and the
//! staged views ended because what they showed changed: it is found again
//! only while neither moved, at its place, and, where it names no slot by
//! its place, by its records wherever the game filled them anew, its
//! records' keys compared whole; the game fills most tables anew for every
//! call, so the same views are named and readied again without a look per
//! entry. With `RAVANA_LISTS_BY_RECORDS_CHECK=1` a list found by its records
//! is made again and the two compared. With `RAVANA_THIN_COSTS=1` it also
//! keeps the place each list was made for, by the table's records, so the
//! parts line can count lists made again for the same records at another
//! place. With `RAVANA_LISTS_BY_ADDRESS`, on unless 0, an entry whose
//! constant buffer a program's translation reads as a root constant view
//! gets the null slot in the list, no view made for it, and such lists are
//! kept apart from those of programs reading the same tables through
//! views. With `RAVANA_RECORD_SLOTS`, on unless 0, the staged slot a list
//! made found for a record whose view shows no texture is named again for
//! that record by the lists it makes after, with no look at the staged
//! region, while the moves read before it was found stand. With
//! `RAVANA_LIST_WORDS_READ`, on unless 0, a list makes words only for the
//! entries a reader may read ([`super::listing`]), the null slot for the
//! rest.

use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule};

use super::scratch::{Piece, Scratch};
use super::tables::{FreshKey, ReadyAt};
use crate::host::Host;
use crate::list::host::Spread;

/// Whether a table's list stands on the moves read before it was made and
/// is found by its records wherever the game filled them:
/// `RAVANA_LISTS_BY_RECORDS`, on unless 0.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests find lists by their records only as each test says"
    )
)]
static BY_RECORDS: Flag = Flag::new("RAVANA_LISTS_BY_RECORDS", Rule::OnUnlessZero);

/// Whether a list found by its records is made again and the two compared:
/// `RAVANA_LISTS_BY_RECORDS_CHECK`, only with 1.
#[cfg_attr(
    test,
    expect(
        dead_code,
        reason = "tests check lists found by their records only as each test says"
    )
)]
static BY_RECORDS_CHECK: Flag = Flag::new("RAVANA_LISTS_BY_RECORDS_CHECK", Rule::OnlyIfOne);

/// Whether programs read the constant buffers their tables hold as root
/// constant views bound at the constants' address:
/// `RAVANA_LISTS_BY_ADDRESS`, on unless 0.
static BY_ADDRESS: Flag = Flag::new("RAVANA_LISTS_BY_ADDRESS", Rule::OnUnlessZero);

/// `0` keeps the deferred lighting's tile depth program and the sun
/// shadow's tile classifier reading their tables' constant buffers as root
/// constant views on an NVIDIA GPU.
static TILE_VIEWS: Flag = Flag::new("RAVANA_TILE_VIEWS", Rule::OnUnlessZero);

/// Whether programs are translated to read the constant buffers their
/// tables hold as root constant views, as `RAVANA_LISTS_BY_ADDRESS` says,
/// on unless 0.
pub fn by_address() -> bool {
    BY_ADDRESS.on()
}

/// Whether, on an NVIDIA GPU, the deferred lighting's tile depth program
/// and the sun shadow's tile classifier read their tables' constant buffers
/// through views, as `RAVANA_TILE_VIEWS` says, on unless 0.
pub fn tile_views() -> bool {
    TILE_VIEWS.on()
}

#[cfg(test)]
thread_local! {
    /// What [`by_records`] and [`check_on`] return on this test thread.
    pub(crate) static TESTED: std::cell::Cell<(bool, bool)> =
        const { std::cell::Cell::new((false, false)) };
    /// The tables read through lists on this test thread by how they were
    /// had, by [`Had`].
    pub(crate) static COUNTED_TESTED: std::cell::Cell<[u64; HADS]> =
        const { std::cell::Cell::new([0; HADS]) };
}

/// Whether a table's list stands on the moves read before it was made and
/// is found by its records wherever the game filled them:
/// `RAVANA_LISTS_BY_RECORDS`, on unless 0. In tests, the test thread
/// decides.
pub fn by_records() -> bool {
    #[cfg(test)]
    {
        TESTED.get().0
    }
    #[cfg(not(test))]
    {
        BY_RECORDS.on()
    }
}

/// Whether a list found by its records is made again and the two compared:
/// `RAVANA_LISTS_BY_RECORDS_CHECK`, only with 1. In tests, the test thread
/// decides.
pub fn check_on() -> bool {
    #[cfg(test)]
    {
        TESTED.get().1
    }
    #[cfg(not(test))]
    {
        BY_RECORDS_CHECK.on()
    }
}

/// Whether a list names the staged slot it found for a record again for
/// that record while the moves stand: `RAVANA_RECORD_SLOTS`, on unless 0.
static RECORD_SLOTS: Flag = Flag::new("RAVANA_RECORD_SLOTS", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What [`record_slots`] returns on this test thread.
    pub(crate) static SLOTS_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// The staged slots named again for records on this test thread
    /// ([`Listed::record_slot`]).
    pub(crate) static NAMED_AGAIN_TESTED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Whether a list names the staged slot it found for a record again for
/// that record while the moves stand: `RAVANA_RECORD_SLOTS`, on unless 0.
/// In tests, the test thread decides.
pub fn record_slots() -> bool {
    #[cfg(test)]
    {
        SLOTS_TESTED.get()
    }
    #[cfg(not(test))]
    {
        RECORD_SLOTS.on()
    }
}

/// The switch as set, whatever a test thread says, for benches that bind
/// as the game does.
#[cfg(test)]
pub(crate) fn record_slots_switched() -> bool {
    RECORD_SLOTS.on()
}

/// The bytes of upload memory a list takes at a time for its calls' lists.
const PIECE_BYTES: u64 = 4096;

/// What the card address of a call's lists is a multiple of.
const WORDS_ALIGNMENT: u64 = 16;

/// A piece of upload memory a list's calls' lists go into: the piece, the
/// bytes of it used and its bytes.
#[derive(Debug, Clone, Copy)]
struct WordsPiece {
    /// The piece.
    piece: Piece,
    /// The bytes of it used.
    used: u64,
    /// Its bytes.
    size: u64,
}

/// What a list's words stand on: the memory table's answers, which the
/// staged views of the game's memory and constants were found standing
/// at, and the staged views ended because what they showed changed or may
/// have, an event on their record or what they held giving way among them.
/// A list made while both read so names the views a list made now would.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moves {
    /// The memory table's answers.
    pub answers: u64,
    /// The staged views ended because what they showed changed.
    pub ended: u64,
}

impl Moves {
    /// Both, read now, the answers first.
    pub fn now() -> Self {
        let answers = crate::memory::table::answers();
        Self {
            answers,
            ended: crate::descriptor::staged::changes(),
        }
    }
}

/// The key of a table's records wherever the game filled them: the card
/// heap its list names slots of, by address, how many descriptors it takes,
/// the hash of their records and the list's writes of title memory before
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RecordsKey {
    /// The card heap, by address.
    pub heap: usize,
    /// How many descriptors it takes.
    pub count: u32,
    /// The hash of their records.
    pub hash: u64,
    /// The list's writes of title memory before it.
    pub written: u64,
}

/// What a list made with `RAVANA_LISTS_BY_RECORDS` stands on: the moves
/// read before its words were taken, whether a staged view it names shows a
/// texture's copy or a registry texture, which the finder looks at before
/// it names the list again, as either can go with no move counted, and, for
/// one that names no slot by its place, the keys of its records, for a
/// table of the same records elsewhere to be compared with whole.
#[derive(Debug, Clone)]
struct Stands {
    /// The moves read before its words were taken.
    at: Moves,
    /// Whether a staged view it names shows a texture's copy or a registry
    /// texture.
    textures: bool,
    /// Its records' keys, 0 for a slot of none; none where it names a slot
    /// by its place.
    keys: Option<Box<[u64]>>,
}

/// What a table's list just made stands on, with `RAVANA_LISTS_BY_RECORDS`:
/// the moves read before it was made, whether a staged view it names shows a
/// texture's copy or a registry texture, and, for one a table of the same
/// records elsewhere may name, those records and their keys.
#[derive(Debug)]
pub struct Stood {
    /// The moves read before it was made.
    pub at: Moves,
    /// Whether a staged view it names shows a texture's copy or a registry
    /// texture.
    pub textures: bool,
    /// For one a table of the same records elsewhere may name, those records
    /// and their keys.
    pub records: Option<(RecordsKey, Box<[u64]>)>,
}

/// A table's list, with what its views were last made readable at and,
/// with `RAVANA_LISTS_BY_RECORDS`, what it stands on.
#[derive(Debug, Clone)]
struct Made {
    /// Its words.
    words: Arc<[u32]>,
    /// When its views were last made readable.
    ready: Option<ReadyAt>,
    /// What it stands on; none for a list made with the switch off.
    stands: Option<Stands>,
}

/// What a list made for a table at its place is now, with
/// `RAVANA_LISTS_BY_RECORDS`.
#[derive(Debug)]
pub enum Standing {
    /// It stands: its words, when its views were last made readable and
    /// whether a staged view it names shows a texture, which may have gone.
    Stands(Arc<[u32]>, Option<ReadyAt>, bool),
    /// It was made, but the moves it stands on moved since.
    Moved,
    /// None was made.
    Absent,
}

/// A list found by its records: the key it was made under, its words, when
/// its views were last made readable and whether a staged view it names
/// shows a texture, which may have gone.
pub type FoundByRecords = (FreshKey, Arc<[u32]>, Option<ReadyAt>, bool);

/// The tables a list read through lists and the words of its calls' lists,
/// until it is reset.
#[derive(Debug, Default)]
pub struct Listed {
    /// Each table's list, with what its views were last made readable at,
    /// by the table's key, hashed in a few multiplications as each table a
    /// call reads through its list is looked up.
    made: HashMap<FreshKey, Made, BuildHasherDefault<Spread>>,
    /// With `RAVANA_LISTS_BY_RECORDS`, the key of the latest list made that
    /// names no slot by its place, by its records.
    by_records: HashMap<RecordsKey, FreshKey, BuildHasherDefault<Spread>>,
    /// The piece the words go into.
    piece: Option<WordsPiece>,
    /// The words written last.
    last: Vec<u32>,
    /// Where the words written last lie on the card.
    last_at: u64,
    /// The lists the latest bind took, by root slot.
    latest: Vec<(u8, Arc<[u32]>)>,
    /// With `RAVANA_THIN_COSTS=1`, the place of the table each list was
    /// made for last, by the table's count, records' hash and the list's
    /// writes of title memory.
    places: HashMap<(u32, u64, u64), u64>,
    /// With `RAVANA_LISTS_BY_RECORDS_CHECK=1`, the constant view, address
    /// and bytes, each slot of the list's own a table's list names was made
    /// for, by slot, for the check to tell two such slots apart by.
    constants: HashMap<u32, (u64, u32), BuildHasherDefault<Spread>>,
    /// With `RAVANA_RECORD_SLOTS`, the staged slot found for each record
    /// whose view shows no texture, by record, while the moves stood at
    /// `slots_at`.
    slots: HashMap<u64, u32, BuildHasherDefault<Spread>>,
    /// The moves read before the slots `slots` holds were found.
    slots_at: Option<Moves>,
}

impl Listed {
    /// The list of the table `key` names, with what its views were last
    /// made readable at, when the list made one.
    pub fn get(&self, key: &FreshKey) -> Option<(Arc<[u32]>, Option<ReadyAt>)> {
        self.made
            .get(key)
            .map(|made| (Arc::clone(&made.words), made.ready))
    }

    /// The list of the table `key` names as it stands at `moves`, with
    /// `RAVANA_LISTS_BY_RECORDS`: its words where it was made at those
    /// moves, else whether one was made.
    pub fn standing(&self, key: &FreshKey, moves: Moves) -> Standing {
        match self.made.get(key) {
            Some(Made {
                words,
                ready,
                stands: Some(stands),
            }) if stands.at == moves => {
                Standing::Stands(Arc::clone(words), *ready, stands.textures)
            }
            Some(_) => Standing::Moved,
            None => Standing::Absent,
        }
    }

    /// The list made for the records `records` names elsewhere, whose keys
    /// are `keys`, as it stands at `moves`, with `RAVANA_LISTS_BY_RECORDS`:
    /// the key it was made under, its words, when its views were last made
    /// readable and whether a staged view it names shows a texture, where
    /// the latest such list names no slot by its place, was made at those
    /// moves and was made for those keys.
    pub fn by_records(
        &self,
        records: &RecordsKey,
        keys: &[u64],
        moves: Moves,
    ) -> Option<FoundByRecords> {
        let key = self.by_records.get(records)?;
        let made = self.made.get(key)?;
        let stands = made.stands.as_ref()?;
        let same = stands.at == moves && stands.keys.as_deref() == Some(keys);
        same.then(|| (*key, Arc::clone(&made.words), made.ready, stands.textures))
    }

    /// Whether a list was made for the records `records` names elsewhere,
    /// which [`Listed::by_records`] may find: none, and the records' keys
    /// need not be read.
    pub fn has_records(&self, records: &RecordsKey) -> bool {
        self.by_records.contains_key(records)
    }

    /// Notes `words`, the list of the table `key` names, its views not made
    /// readable yet: with `RAVANA_LISTS_BY_RECORDS` standing on what `stood`
    /// says and, where it names no slot by its place, found again by the
    /// records `stood` gives with their keys.
    pub fn insert(&mut self, key: FreshKey, words: Arc<[u32]>, stood: Option<Stood>) {
        let stands = stood.map(|stood| {
            let keys = stood.records.map(|(records, keys)| {
                self.by_records.insert(records, key);
                keys
            });
            Stands {
                at: stood.at,
                textures: stood.textures,
                keys,
            }
        });
        self.made.insert(
            key,
            Made {
                words,
                ready: None,
                stands,
            },
        );
    }

    /// Notes that the views of the table `key` names were made readable at
    /// `ready`.
    pub fn readied(&mut self, key: &FreshKey, ready: ReadyAt) {
        if let Some(made) = self.made.get_mut(key) {
            made.ready = Some(ready);
        }
    }

    /// The card address of `words` written for a call to read, into
    /// `scratch`, the list's upload memory on `host`: where the words written
    /// last lie when they are the same, else cut on 16 bytes from the piece
    /// in use, a piece of 4 KiB or of the words' bytes taken when it has no
    /// room. None when no memory can be had.
    pub fn place(&mut self, host: &Host, scratch: &mut Scratch, words: &[u32]) -> Option<u64> {
        if !self.last.is_empty() && self.last == words {
            return Some(self.last_at);
        }
        let bytes = u64::try_from(words.len()).ok()?.checked_mul(4)?;
        let room = self
            .piece
            .filter(|piece| piece.size.saturating_sub(piece.used) >= bytes);
        let mut held = if let Some(held) = room {
            held
        } else {
            let size = bytes.max(PIECE_BYTES);
            WordsPiece {
                piece: scratch.take(host, size)?,
                used: 0,
                size,
            }
        };
        write_words(
            held.piece
                .cpu
                .checked_add(usize::try_from(held.used).ok()?)?,
            words,
        );
        let at = held.piece.gpu + held.used;
        held.used = (held.used + bytes)
            .next_multiple_of(WORDS_ALIGNMENT)
            .min(held.size);
        self.piece = Some(held);
        self.last.clear();
        self.last.extend_from_slice(words);
        self.last_at = at;
        Some(at)
    }

    /// Notes the place of the table `key` names, a list just made for it,
    /// by its records alone, with `RAVANA_THIN_COSTS=1`: whether this list
    /// made a list for the same records at another place before.
    pub fn made_elsewhere(&mut self, key: &FreshKey) -> bool {
        self.places
            .insert((key.count, key.hash, key.written), key.handle)
            .is_some_and(|handle| handle != key.handle)
    }

    /// Notes that slot `slot` of the list's own, which a table's list
    /// names, was made for the constant view `view`, address and bytes, or
    /// for a view of another kind, none, with
    /// `RAVANA_LISTS_BY_RECORDS_CHECK=1`.
    pub fn made_for(&mut self, slot: u32, view: Option<(u64, u32)>) {
        match view {
            Some(view) => {
                self.constants.insert(slot, view);
            }
            None => {
                self.constants.remove(&slot);
            }
        }
    }

    /// The constant view, address and bytes, slot `slot` of the list's own
    /// was made for, as [`Listed::made_for`] noted it; none for a view of
    /// another kind or a slot not noted.
    pub fn constant_of(&self, slot: u32) -> Option<(u64, u32)> {
        self.constants.get(&slot).copied()
    }

    /// The staged slot found for record `key` with `RAVANA_RECORD_SLOTS`,
    /// as it stands at `moves`, read now: one found while the moves stood
    /// there, which still shows the record's view as no move came since,
    /// the list, live since it found the slot, keeping it from going back.
    /// Every slot found before the moves moved is forgotten, those found
    /// from now on standing on `moves`.
    pub fn record_slot(&mut self, key: u64, moves: Moves) -> Option<u32> {
        if self.slots_at != Some(moves) {
            self.slots.clear();
            self.slots_at = Some(moves);
            return None;
        }
        let slot = self.slots.get(&key).copied();
        #[cfg(test)]
        if slot.is_some() {
            NAMED_AGAIN_TESTED.set(NAMED_AGAIN_TESTED.get() + 1);
        }
        slot
    }

    /// Notes `slot`, the staged slot just found for record `key`, whose
    /// view shows no texture, with the moves read before it was found at
    /// `moves`: kept where those are the moves the slots held stand on.
    pub fn found_slot(&mut self, key: u64, slot: u32, moves: Moves) {
        if self.slots_at == Some(moves) {
            self.slots.insert(key, slot);
        }
    }

    /// Begins a bind: no list taken yet.
    pub fn begin_bind(&mut self) {
        self.latest.clear();
    }

    /// Notes that the bind took `words` as the list of the table of root
    /// slot `slot`.
    pub fn took(&mut self, slot: u8, words: Arc<[u32]>) {
        self.latest.push((slot, words));
    }

    /// The list of the table of root slot `slot` the latest bind took, when
    /// it took one.
    pub fn taken(&self, slot: u8) -> Option<&[u32]> {
        self.latest
            .iter()
            .find(|&&(root, _)| root == slot)
            .map(|(_, words)| &**words)
    }

    /// Forgets every list and the piece in use, as the list's upload memory
    /// goes back.
    pub fn reset(&mut self) {
        self.made.clear();
        self.by_records.clear();
        self.piece = None;
        self.last.clear();
        self.latest.clear();
        self.places.clear();
        self.constants.clear();
        self.slots.clear();
        self.slots_at = None;
    }
}

/// Writes `words` into the upload memory at processor address `at`.
fn write_words(at: usize, words: &[u32]) {
    let out = std::ptr::with_exposed_provenance_mut::<u32>(at);
    unsafe { std::ptr::copy_nonoverlapping(words.as_ptr(), out, words.len()) };
}

/// How the tables read through lists were had, for the line: found standing
/// at their place, found by their records elsewhere, made, made again as
/// what one made at their place stood on moved, checked against one made
/// again and differing from it.
#[derive(Debug, Clone, Copy)]
pub enum Had {
    /// Found standing at its place.
    AtPlace = 0,
    /// Found by its records elsewhere.
    ByRecords = 1,
    /// Made.
    Made = 2,
    /// Made again, as what the one made at its place stood on moved.
    Moved = 3,
    /// Found by its records and made again for the check.
    Checked = 4,
    /// Found by its records and differing from the one made again.
    Differed = 5,
}

/// How many kinds [`Had`] counts.
pub(crate) const HADS: usize = 6;

/// Since the line: the tables read through lists by how they were had.
static HAD: [AtomicU64; HADS] = [const { AtomicU64::new(0) }; HADS];

thread_local! {
    /// This thread's counts not yet in [`HAD`].
    static HELD: crate::output::tally::Held<HADS> = const { crate::output::tally::Held::new() };
}

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts a table read through its list had as `had`, the line given to
/// the meter at the first; the check's counts at once, as they come
/// seldom.
pub fn count(had: Had) {
    if !SPEAKING.load(Ordering::Relaxed) && !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    #[cfg(test)]
    count_tested(had);
    match had {
        Had::Checked | Had::Differed => {
            HAD[had as usize].fetch_add(1, Ordering::Relaxed);
        }
        _ => crate::output::tally::add(&HELD, &HAD, had as usize),
    }
}

/// The tables read through lists on every thread since the last ask, by
/// how they were had, each counted from zero again, for benches.
#[cfg(test)]
pub(crate) fn take_had() -> [u64; HADS] {
    HAD.each_ref().map(|count| count.swap(0, Ordering::Relaxed))
}

/// Counts a table read through its list had as `had` on this test thread.
#[cfg(test)]
fn count_tested(had: Had) {
    let mut counted = COUNTED_TESTED.get();
    if let Some(count) = counted.get_mut(had as usize) {
        *count += 1;
    }
    COUNTED_TESTED.set(counted);
}

/// The line each meter second, with `RAVANA_LISTS_BY_RECORDS`: the tables
/// read through lists a frame by how they were had, and in the second
/// those checked and those differing.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let [at_place, by_records, made, moved, checked, differed] =
        HAD.each_ref().map(|count| count.swap(0, Ordering::Relaxed));
    if at_place + by_records + made == 0 {
        return;
    }
    let per = |amount: u64| format!("{:.1}", amount as f64 / frames.max(1) as f64);
    tracing::info!(target: "d3d12", at_place = per(at_place), by_records = per(by_records), made = per(made), made_again = per(moved), checked, differed, check = check_on(), "tables read through lists a frame: found standing at their place, found by their records where the game filled them anew, made, made again as what the one at their place stood on moved; and in the second, those found by their records made again for the check and those differing (RAVANA_LISTS_BY_RECORDS, RAVANA_LISTS_BY_RECORDS_CHECK)");
}

#[cfg(test)]
mod tests;
