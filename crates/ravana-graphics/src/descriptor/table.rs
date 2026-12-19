//! The view table: one per process, behind a reader-writer lock. Views of
//! resource objects, samplers and placed patterns live here; a slot
//! record names an entry at its generation, so when a resource goes its
//! entries move to a new generation and records naming the old one decode
//! to nothing rather than to whatever is made at the same address next.
//! Constant views and views of placed memory are named whole in their
//! records and add nothing, unless they do not fit: then they become
//! entries kept for good. `RAVANA_VIEW_INLINE=0` makes every view an
//! entry but a view of a token's texture, which is always named whole, as
//! a token is no address and an entry for each would be kept for good.
//! Records are decoded with no lock unless `RAVANA_VIEW_TABLE_UNLOCKED=0`,
//! from the entries and patterns kept again for it, `unlocked`; with
//! `RAVANA_VIEW_TABLE_CHECK=1` every such read is read under the lock too
//! and a difference counted and said. A pattern keeps its number for the
//! run, and each thread holds the patterns it numbered lately
//! (`RAVANA_PATTERNS_HELD`), so a placed view's write finds its pattern's
//! number with no lock where its thread wrote one of that pattern before;
//! the place a pattern takes among them comes from a hash of its words in
//! four lanes of eight bytes at once (`RAVANA_PATTERNS_HASH_WIDE`), where
//! one word after another took a chain of 30 multiplies, the most of the
//! write's own time in the busy streets.

use std::collections::HashMap;
use std::sync::{LazyLock, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use ravana_core::switches::{Flag, Rule};

mod unlocked;

use std::sync::atomic::{AtomicU64, Ordering};

use super::record::{self, LOW_30, MOST_PATTERNS, Named};
use super::view::{TitleView, normalized, placed_address, with_address};
use crate::resource::tokens;

/// Whether constant and placed views are named whole in their records:
/// `RAVANA_VIEW_INLINE`, on unless 0.
static VIEW_INLINE: Flag = Flag::new("RAVANA_VIEW_INLINE", Rule::OnUnlessZero);

/// Whether records are decoded with no lock: `RAVANA_VIEW_TABLE_UNLOCKED`,
/// on unless 0.
static UNLOCKED: Flag = Flag::new("RAVANA_VIEW_TABLE_UNLOCKED", Rule::OnUnlessZero);

/// Whether every record decoded with no lock is decoded under it too and
/// compared: `RAVANA_VIEW_TABLE_CHECK`, only with 1.
static CHECK: Flag = Flag::new("RAVANA_VIEW_TABLE_CHECK", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// Whether the tests decode records under the lock on their thread.
    pub(crate) static LOCKED_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether records are decoded with no lock: `RAVANA_VIEW_TABLE_UNLOCKED`
/// unless 0, and unless the tests say otherwise.
fn unlocked_on() -> bool {
    #[cfg(test)]
    if LOCKED_TESTED.get() {
        return false;
    }
    UNLOCKED.on()
}

/// Records decoded with no lock that the lock found to differ.
static DIFFERED: AtomicU64 = AtomicU64::new(0);

/// The most differences said.
const MOST_SAID: u64 = 16;

/// A placed view without its address: whether it is unordered, the
/// resource's words and the view's words with 10 and 11 zero.
type Pattern = (bool, [u32; 14], [u32; 16]);

/// An entry: the view and its current generation.
#[derive(Debug, Clone)]
struct Entry {
    /// The view.
    view: TitleView,
    /// Its generation, 1 to 2^30 - 1.
    generation: u32,
}

/// The table.
#[derive(Debug, Default)]
pub struct ViewTable {
    /// The entries by index.
    entries: Vec<Entry>,
    /// The entry of each view.
    reverse: HashMap<TitleView, u32>,
    /// The entries naming each resource object.
    by_resource: HashMap<usize, Vec<u32>>,
    /// Entries let go, for reuse.
    free: Vec<u32>,
    /// The placed patterns by number.
    patterns: Vec<Pattern>,
    /// The number of each placed pattern.
    numbers: HashMap<Pattern, u32>,
}

/// The process's table.
static TABLE: LazyLock<RwLock<ViewTable>> = LazyLock::new(|| RwLock::new(ViewTable::default()));

/// Entry `index` as a position in the entries.
fn at(index: u32) -> usize {
    usize::try_from(index).unwrap_or(usize::MAX)
}

/// The table, shared.
fn shared() -> RwLockReadGuard<'static, ViewTable> {
    TABLE.read().unwrap_or_else(PoisonError::into_inner)
}

/// The table, alone.
fn alone() -> RwLockWriteGuard<'static, ViewTable> {
    TABLE.write().unwrap_or_else(PoisonError::into_inner)
}

/// The generation after `generation`: never 0, wrapping at 2^30.
const fn next_generation(generation: u32) -> u32 {
    let next = generation.wrapping_add(1) & LOW_30;
    if next == 0 { 1 } else { next }
}

impl ViewTable {
    /// The entry of `view`, made when it has none: a freed entry is reused
    /// at the generation it was moved to when freed.
    fn enter(&mut self, view: TitleView) -> (u32, u32) {
        if let Some(&index) = self.reverse.get(&view)
            && let Some(entry) = self.entries.get(at(index))
        {
            return (index, entry.generation);
        }
        let resources = view.resources();
        let (index, generation) = if let Some(index) = self.free.pop() {
            let generation = self
                .entries
                .get(at(index))
                .map_or(1, |entry| entry.generation);
            if let Some(entry) = self.entries.get_mut(at(index)) {
                entry.view = view.clone();
            }
            (index, generation)
        } else {
            let index = u32::try_from(self.entries.len()).unwrap_or(u32::MAX);
            self.entries.push(Entry {
                view: view.clone(),
                generation: 1,
            });
            (index, 1)
        };
        unlocked::write_entry(index, generation, &view);
        for resource in resources {
            self.by_resource.entry(resource).or_default().push(index);
        }
        self.reverse.insert(view, index);
        (index, generation)
    }

    /// The number of `pattern`, given one when it has none and fewer than
    /// 2^22 are given.
    fn number(&mut self, pattern: Pattern) -> Option<u32> {
        if let Some(&number) = self.numbers.get(&pattern) {
            return Some(number);
        }
        let number = u32::try_from(self.patterns.len())
            .ok()
            .filter(|&number| number < MOST_PATTERNS)?;
        self.patterns.push(pattern);
        self.numbers.insert(pattern, number);
        unlocked::write_pattern(number, pattern);
        Some(number)
    }
}

/// The words of the record naming `view`: whole for a constant view that
/// fits and a placed view with a pattern number, a view of a token's
/// texture always so, else its entry, made when it has none. Placed views
/// are made alike first.
pub fn encode(view: TitleView) -> (u32, u32) {
    let view = match view {
        TitleView::Placed {
            unordered,
            resource,
            view,
        } => {
            let (resource, view) = normalized(unordered, resource, view);
            TitleView::Placed {
                unordered,
                resource,
                view,
            }
        }
        other => other,
    };
    if let Some(words) = token_words(&view) {
        return words;
    }
    if VIEW_INLINE.on()
        && let Some(words) = inline(&view)
    {
        return words;
    }
    let found = shared().reverse.get(&view).copied();
    if let Some(index) = found
        && let Some(words) = entry_words(index)
    {
        return words;
    }
    alone().enter(view)
}

/// The words of entry `index` at its current generation.
fn entry_words(index: u32) -> Option<(u32, u32)> {
    shared()
        .entries
        .get(at(index))
        .map(|entry| (index, entry.generation))
}

/// The words naming `view` whole, when it can be.
fn inline(view: &TitleView) -> Option<(u32, u32)> {
    match view {
        TitleView::Constant { address, size } => record::words(Named::Constant {
            address: *address,
            size: u64::from(*size),
        }),
        TitleView::Placed {
            unordered,
            resource,
            view,
        } => {
            let address = placed_address(view);
            if address >> 40 != 0 {
                return None;
            }
            record::words(Named::Placed {
                address,
                pattern: pattern_number((*unordered, *resource, with_address(*view, 0)))?,
            })
        }
        _ => None,
    }
}

/// The words naming `view` whole when it is a placed view of a token's
/// texture: the token's bits a record carries and its pattern's number;
/// none for any other view, or when no pattern number is left.
fn token_words(view: &TitleView) -> Option<(u32, u32)> {
    let TitleView::Placed {
        unordered,
        resource,
        view,
    } = view
    else {
        return None;
    };
    let address = placed_address(view);
    if !tokens::is_token(address) {
        return None;
    }
    record::words(Named::Token {
        bits: tokens::record_bits(address),
        pattern: pattern_number((*unordered, *resource, with_address(*view, 0)))?,
    })
}

/// The number of `pattern`, given one when it has none and fewer than 2^22
/// are given: from the patterns this thread holds where it holds it, with
/// `RAVANA_PATTERNS_HELD`, else from the table, then held.
fn pattern_number(pattern: Pattern) -> Option<u32> {
    if !held_on() {
        return numbered(pattern);
    }
    let place = if wide_on() {
        wide_place(&pattern)
    } else {
        held_place(&pattern)
    };
    let found = HELD.with_borrow(|held| match held.get(place) {
        Some(Some((kept, number))) if *kept == pattern => Some(*number),
        _ => None,
    });
    numbered_count(if found.is_some() {
        FOUND_HELD
    } else {
        FROM_TABLE
    });
    if found.is_some() {
        return found;
    }
    let number = numbered(pattern)?;
    HELD.with_borrow_mut(|held| {
        if held.is_empty() {
            held.resize(HELD_PATTERNS, None);
        }
        if let Some(kept) = held.get_mut(place) {
            *kept = Some((pattern, number));
        }
    });
    Some(number)
}

/// The number of `pattern` from the table, given one when it has none and
/// fewer than 2^22 are given.
fn numbered(pattern: Pattern) -> Option<u32> {
    let found = shared().numbers.get(&pattern).copied();
    match found {
        Some(number) => Some(number),
        None => alone().number(pattern),
    }
}

/// Whether each thread holds the patterns it numbered lately:
/// `RAVANA_PATTERNS_HELD`, on unless 0.
static PATTERNS_HELD: Flag = Flag::new("RAVANA_PATTERNS_HELD", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What [`held_on`] says on this test thread; as the switch says
    /// where none.
    pub(crate) static HELD_TESTED: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// Whether threads hold the patterns they numbered,
/// `RAVANA_PATTERNS_HELD`; in tests the test thread's word first.
fn held_on() -> bool {
    #[cfg(test)]
    if let Some(tested) = HELD_TESTED.get() {
        return tested;
    }
    PATTERNS_HELD.on()
}

/// The patterns a thread holds, one a place, as a power of two.
const HELD_PATTERNS: usize = 1024;

thread_local! {
    /// The patterns this thread numbered lately, each at the place its
    /// hash gives, with its number: a pattern keeps its number for the
    /// run, so none held goes stale, and a pattern at another's place
    /// takes it.
    static HELD: std::cell::RefCell<Vec<Option<(Pattern, u32)>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// The place among a thread's held patterns of `pattern`: the high bits
/// of a multiplicative hash of its words, one after another.
fn held_place(pattern: &Pattern) -> usize {
    let mut hash = u64::from(pattern.0);
    for &word in pattern.1.iter().chain(&pattern.2) {
        hash = (hash.rotate_left(5) ^ u64::from(word)).wrapping_mul(0x517C_C1B7_2722_0A95);
    }
    usize::try_from(hash >> (u64::BITS - HELD_PATTERNS.trailing_zeros())).unwrap_or(0)
}

/// Whether a pattern's place among those held comes from its words hashed
/// in four lanes: `RAVANA_PATTERNS_HASH_WIDE`, on unless 0.
static HASH_WIDE: Flag = Flag::new("RAVANA_PATTERNS_HASH_WIDE", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What [`wide_on`] says on this test thread; as the switch says
    /// where none.
    pub(crate) static WIDE_TESTED: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// Whether patterns' places come from [`wide_place`],
/// `RAVANA_PATTERNS_HASH_WIDE`; in tests the test thread's word first.
fn wide_on() -> bool {
    #[cfg(test)]
    if let Some(tested) = WIDE_TESTED.get() {
        return tested;
    }
    HASH_WIDE.on()
}

/// The multipliers of [`wide_place`]'s four lanes, odd and of mixed bits.
const LANE_KEYS: [u64; 4] = [
    0x9E37_79B9_7F4A_7C15,
    0xC2B2_AE3D_27D4_EB4F,
    0x1656_67B1_9E37_79F9,
    0x85EB_CA77_C2B2_AE63,
];

/// The place among a thread's held patterns of `pattern`, as
/// [`held_place`] gives one, from a hash of its words two at a time in
/// four lanes that do not wait on one another, joined and mixed at the
/// end: a chain of four multiplies a lane where one hash took 30.
fn wide_place(pattern: &Pattern) -> usize {
    let mut lanes = [u64::from(pattern.0), 1, 2, 3];
    for (at, &[low, high]) in pattern
        .1
        .as_chunks::<2>()
        .0
        .iter()
        .chain(pattern.2.as_chunks::<2>().0)
        .enumerate()
    {
        let lane = at % LANE_KEYS.len();
        let words = u64::from(low) | u64::from(high) << 32;
        lanes[lane] = (lanes[lane] ^ words).wrapping_mul(LANE_KEYS[lane]);
    }
    let [a, b, c, d] = lanes;
    let mut hash = a ^ b.rotate_left(17) ^ c.rotate_left(31) ^ d.rotate_left(47);
    hash = (hash ^ hash >> 32).wrapping_mul(LANE_KEYS[0]);
    hash ^= hash >> 29;
    usize::try_from(hash >> (u64::BITS - HELD_PATTERNS.trailing_zeros())).unwrap_or(0)
}

/// Since the line last spoke: placed views' patterns found among those
/// their thread holds, and those numbered from the view table.
static NUMBERED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Where [`NUMBERED`] counts the patterns found among those held.
const FOUND_HELD: usize = 0;

/// Where it counts those numbered from the table.
const FROM_TABLE: usize = 1;

/// Whether the patterns' line was given to the meter.
static SPEAKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

thread_local! {
    /// This thread's counts of [`NUMBERED`] not yet added to them.
    static NUMBERED_HELD: crate::output::tally::Held<2> = const { crate::output::tally::Held::new() };
}

/// Counts a pattern numbered at `which` of [`NUMBERED`], on this thread
/// first, the line given to the meter at the first.
fn numbered_count(which: usize) {
    if !SPEAKING.load(Ordering::Relaxed) && !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak_numbered);
    }
    crate::output::tally::add(&NUMBERED_HELD, &NUMBERED, which);
}

/// Tells, a frame over the second's `frames`, the placed views' patterns
/// found among those their thread holds and those numbered from the table.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak_numbered(frames: u64, _long: bool) {
    let [held, table] = NUMBERED
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if held + table == 0 {
        return;
    }
    let frames = frames.max(1) as f64;
    tracing::info!(
        target: "d3d12",
        held = format_args!("{:.1}", held as f64 / frames),
        table = format_args!("{:.1}", table as f64 / frames),
        hash_wide = wide_on(),
        "placed views' patterns numbered a frame: found among those their thread holds, and numbered from the view table (RAVANA_PATTERNS_HELD, RAVANA_PATTERNS_HASH_WIDE)"
    );
}

/// The view the record words `(i, g)` name: `None` for an entry at an
/// old generation, an unknown pattern, or nothing; read with no lock
/// unless `RAVANA_VIEW_TABLE_UNLOCKED=0`, and under it too, compared, with
/// `RAVANA_VIEW_TABLE_CHECK=1`.
pub fn decode(i: u32, g: u32) -> Option<TitleView> {
    if !unlocked_on() {
        return decode_locked(i, g);
    }
    let read = match record::named(i, g) {
        Named::Entry { index, generation } => match unlocked::read_entry(index, generation) {
            unlocked::Read::View(view) => Some(view),
            unlocked::Read::Gone => None,
            unlocked::Read::Locked => return decode_locked(i, g),
        },
        Named::Placed { address, pattern } => {
            let Some((unordered, resource, view)) = unlocked::read_pattern(pattern) else {
                return decode_locked(i, g);
            };
            Some(TitleView::Placed {
                unordered,
                resource,
                view: with_address(view, address),
            })
        }
        Named::Token { bits, pattern } => {
            let Some((unordered, resource, view)) = unlocked::read_pattern(pattern) else {
                return decode_locked(i, g);
            };
            Some(TitleView::Placed {
                unordered,
                resource,
                view: with_address(view, tokens::from_record(bits)),
            })
        }
        Named::Constant { .. } | Named::Nothing => return decode_locked(i, g),
    };
    if CHECK.on() {
        let locked = decode_locked(i, g);
        if locked != read {
            let differed = DIFFERED.fetch_add(1, Ordering::Relaxed) + 1;
            if differed <= MOST_SAID {
                tracing::warn!(target: "d3d12", i, g, differed, unlocked = ?read, locked = ?locked, "a record decoded with no lock differs from the view table's");
            }
            return locked;
        }
    }
    read
}

/// The view the record words `(i, g)` name, read under the table's lock.
fn decode_locked(i: u32, g: u32) -> Option<TitleView> {
    match record::named(i, g) {
        Named::Entry { index, generation } => shared()
            .entries
            .get(at(index))
            .filter(|entry| entry.generation == generation)
            .map(|entry| entry.view.clone()),
        Named::Constant { address, size } => Some(TitleView::Constant {
            address,
            size: u32::try_from(size).unwrap_or(u32::MAX),
        }),
        Named::Placed { address, pattern } => {
            let table = shared();
            let (unordered, resource, view) = *table.patterns.get(at(pattern))?;
            Some(TitleView::Placed {
                unordered,
                resource,
                view: with_address(view, address),
            })
        }
        Named::Token { bits, pattern } => {
            let table = shared();
            let (unordered, resource, view) = *table.patterns.get(at(pattern))?;
            Some(TitleView::Placed {
                unordered,
                resource,
                view: with_address(view, tokens::from_record(bits)),
            })
        }
        Named::Nothing => None,
    }
}

/// The resource object at `resource` went: every entry still naming it
/// moves to its next generation and is let go for reuse.
pub fn released(resource: usize) {
    if resource == 0 {
        return;
    }
    let mut table = alone();
    let Some(indices) = table.by_resource.remove(&resource) else {
        return;
    };
    for index in indices {
        let Some(entry) = table.entries.get(at(index)) else {
            continue;
        };
        let view = entry.view.clone();
        if table.reverse.get(&view) != Some(&index) || !view.names(resource) {
            continue;
        }
        table.reverse.remove(&view);
        if let Some(entry) = table.entries.get_mut(at(index)) {
            super::kept::forget(u64::from(entry.generation) << 32 | u64::from(index));
            entry.generation = next_generation(entry.generation);
            unlocked::write_entry(index, entry.generation, &entry.view);
        }
        table.free.push(index);
    }
}

/// How many entries and patterns the table holds.
pub fn sizes() -> (usize, usize) {
    let table = shared();
    (table.entries.len(), table.patterns.len())
}

/// How many entries the table ever held, how many of them stand free now,
/// and how many patterns it holds, for the tables' census.
pub fn standing() -> (usize, usize, usize) {
    let table = shared();
    (table.entries.len(), table.free.len(), table.patterns.len())
}

/// How many of the views live entries hold `picked` takes, read under the
/// table's lock, for the records' census.
pub fn live_where(picked: impl Fn(&TitleView) -> bool) -> usize {
    shared().reverse.keys().filter(|view| picked(view)).count()
}
