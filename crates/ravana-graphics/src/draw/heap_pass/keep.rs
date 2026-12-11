//! The buffer pass's kept ranges, `RAVANA_BUFFER_KEEP=1`. A buffer slot
//! looked at again keeps the range it was found to read while its record
//! is the one the range was found from and still names a view, and what
//! the lookup of its buffer's bytes rested on stands: the fed heap, which
//! answers every address it holds before any other, while it is fed; the
//! memory table's answers otherwise, those over the buffer's own memory
//! alone with `RAVANA_ANSWERS_BY_REGION=1`, a range kept by them alone
//! found again and compared with its check. A range found where a buffer view
//! fell back to the copy holding its buffer is never kept, as a later look
//! may give it a copy of its own, nor one at an allotment's address. The
//! ranges are joined by copy as they change rather than at every pass.
//! With `RAVANA_BUFFER_KEEP_CHECK=1` the first of every 16 slots a pass
//! keeps is found again and compared, a difference counted and said and
//! the range found taken.

use std::collections::{BTreeMap, HashMap};
use std::hash::BuildHasherDefault;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule};

use super::Range;
use crate::descriptor::view::TitleView;
use crate::memory::table::Kept;

/// Whether the buffer pass keeps ranges: `RAVANA_BUFFER_KEEP`, on unless
/// 0.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests keep ranges only as each test says")
)]
static BUFFER_KEEP: Flag = Flag::new("RAVANA_BUFFER_KEEP", Rule::OnUnlessZero);

/// Whether the buffer pass finds a sample of the ranges it keeps again
/// and compares: `RAVANA_BUFFER_KEEP_CHECK`, only with 1.
#[cfg_attr(
    test,
    expect(dead_code, reason = "tests check kept ranges only as each test says")
)]
static BUFFER_KEEP_CHECK: Flag = Flag::new("RAVANA_BUFFER_KEEP_CHECK", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// What the tests take [`keeps`] and [`checks`] to say on their
    /// thread.
    pub(crate) static TESTED: std::cell::Cell<(bool, bool)> =
        const { std::cell::Cell::new((false, false)) };
}

/// Whether the buffer pass keeps ranges, `RAVANA_BUFFER_KEEP=1`; in tests
/// only as the test on the thread says.
pub(super) fn keeps() -> bool {
    #[cfg(test)]
    {
        TESTED.get().0
    }
    #[cfg(not(test))]
    {
        BUFFER_KEEP.on()
    }
}

/// Whether the buffer pass checks a sample of the ranges it keeps,
/// `RAVANA_BUFFER_KEEP_CHECK=1`; in tests only as the test on the thread
/// says.
pub(super) fn checks() -> bool {
    #[cfg(test)]
    {
        TESTED.get().1
    }
    #[cfg(not(test))]
    {
        BUFFER_KEEP_CHECK.on()
    }
}

/// The first of every this many slots a pass keeps is found again with
/// the check.
pub(super) const CHECKED_ONE_IN: u64 = 16;

/// What a range rests on when the fed heap answered its lookup.
pub(super) const ON_THE_FEED: u64 = u64::MAX;

/// What a range found by a lookup of the `width` bytes of title memory at
/// `address` rests on, worked out before the lookup: [`ON_THE_FEED`] when
/// the heap is fed and holds those bytes; else the memory table's
/// `answers`, read before it too; nothing at an allotment's address, whose
/// copy may change with no move of the answers.
pub(super) fn rests_of((address, width): (u64, u64), answers: u64) -> Option<u64> {
    if crate::memory::allotted::holds(address) {
        return None;
    }
    let fed = crate::memory::feed::on() && crate::memory::feed::holds(address, width.max(1));
    Some(if fed { ON_THE_FEED } else { answers })
}

/// What a slot's range was found from: its record words, what finding it
/// rested on, [`rests_of`], and the title memory looked up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Looked {
    /// The record words.
    pub(super) record: u64,
    /// What finding it rested on.
    pub(super) rests: u64,
    /// The title memory looked up, its address and bytes.
    pub(super) memory: (u64, u64),
}

/// How the range found as `looked` says stands: on the fed heap, still
/// while it is fed; else as the memory table says of the memory looked up
/// since its answers were what it rested on, trusted by their regions when
/// `by_region`.
pub(super) fn standing(looked: &Looked, by_region: bool) -> Kept {
    if looked.rests == ON_THE_FEED {
        if crate::memory::feed::on() {
            Kept::Still
        } else {
            Kept::Moved
        }
    } else {
        crate::memory::table::kept_with(looked.rests, looked.memory, by_region)
    }
}

/// The words `(i, g)` of the record `record` holds, `g` above `i`.
fn words(record: u64) -> (u32, u32) {
    let low = u32::try_from(record & 0xFFFF_FFFF).unwrap_or(0);
    let high = u32::try_from(record >> 32).unwrap_or(0);
    (low, high)
}

/// The view the record words `record` name, when there is one.
pub(super) fn view_of(record: u64) -> Option<TitleView> {
    let (i, g) = words(record);
    crate::descriptor::table::decode(i, g)
}

/// Whether the record words `record` still name a view: an entry of the
/// view table while its generation stands; every record naming its view
/// whole always.
pub(super) fn names_view(record: u64) -> bool {
    let (_, g) = words(record);
    g >> 30 != 0 || view_of(record).is_some()
}

/// Whether two ranges are the same: one copy, address and bytes.
pub(super) fn same_range(one: Option<&Range>, other: Option<&Range>) -> bool {
    match (one, other) {
        (Some((a, a_at, a_bytes)), Some((b, b_at, b_bytes))) => {
            Arc::ptr_eq(a, b) && a_at == b_at && a_bytes == b_bytes
        }
        (None, None) => true,
        _ => false,
    }
}

/// Slots kept, slots found again and kept ranges a check found to differ,
/// by [`KEPT`], [`FOUND`] and [`DIFFERED`].
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// The place in [`COUNTS`] of slots kept.
pub(super) const KEPT: usize = 0;

/// The place in [`COUNTS`] of slots found again.
pub(super) const FOUND: usize = 1;

/// The place in [`COUNTS`] of kept ranges a check found to differ.
pub(super) const DIFFERED: usize = 2;

#[cfg(test)]
thread_local! {
    /// What this thread's passes counted, for the tests.
    static COUNTED: std::cell::Cell<[u64; 3]> = const { std::cell::Cell::new([0; 3]) };
}

/// Counts `count` at `which` of [`COUNTS`], and on the thread for the
/// tests.
pub(super) fn count(which: usize, count: u64) {
    if count == 0 {
        return;
    }
    COUNTS[which].fetch_add(count, Ordering::Relaxed);
    #[cfg(test)]
    COUNTED.with(|counted| {
        let mut now = counted.get();
        now[which] += count;
        counted.set(now);
    });
}

/// The slots this thread's passes kept, found again and found to differ
/// so far, for the tests.
#[cfg(test)]
pub(crate) fn counted() -> [u64; 3] {
    COUNTED.get()
}

/// Kept ranges a check said differed so far.
static SAID: AtomicU64 = AtomicU64::new(0);

/// The most kept ranges a check says differed.
const MOST_SAID: u64 = 16;

/// A check found the range slot `slot` kept, from record `record` resting
/// on `rests`, to differ from the one found again: counted, and said up to
/// [`MOST_SAID`] times.
pub(super) fn differed(slot: u32, record: u64, rests: Option<u64>) {
    count(DIFFERED, 1);
    if SAID.fetch_add(1, Ordering::Relaxed) < MOST_SAID {
        let fed = rests == Some(ON_THE_FEED);
        tracing::warn!(target: "d3d12", slot, record = format_args!("{record:#x}"), fed, "a buffer slot's kept range differs from the one found again");
    }
}

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// The memory table's answers when the line last spoke.
static ANSWERS_TOLD: AtomicU64 = AtomicU64::new(0);

/// Gives the line to the meter, the first time.
pub(super) fn speak_once() {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
}

/// The line each meter second while ranges are kept: slots kept and found
/// again a frame, kept ranges a check found to differ, the slots with
/// ranges and the copies they join into over every view heap, and the
/// memory table's answers' moves a frame, which a range not on the fed
/// heap stands only between.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let frames = frames.max(1) as f64;
    let [kept, found, differed] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    if kept + found == 0 {
        return;
    }
    let (slots, copies) = super::kept_totals();
    let answers = crate::memory::table::answers();
    let moved = answers.saturating_sub(ANSWERS_TOLD.swap(answers, Ordering::Relaxed));
    tracing::info!(target: "d3d12", kept = format_args!("{:.1}", kept as f64 / frames), found = format_args!("{:.1}", found as f64 / frames), differed, slots, copies, answers_moved = format_args!("{:.1}", moved as f64 / frames), "buffer slots the heap buffer passes kept the ranges of and found again, a frame (RAVANA_BUFFER_KEEP)");
}

/// The ranges of one copy the slots read: the copy, and how many of them
/// start at each address and end at each, the ends cut to the copy's end.
#[derive(Debug)]
struct Spanned {
    /// The copy.
    copy: Arc<crate::memory::copy::Copy>,
    /// How many ranges start at each address.
    starts: BTreeMap<u64, u32>,
    /// How many ranges end at each address.
    ends: BTreeMap<u64, u32>,
}

/// The slots' ranges joined by copy, kept in step with them: each copy's
/// span from the lowest address a range starts at to the highest it ends
/// at, as joining every range at each pass gives.
#[derive(Debug, Default)]
pub(super) struct Joined {
    /// The ranges of each copy by its serial number, hashed through
    /// [`crate::list::host::Spread`].
    copies: HashMap<u64, Spanned, BuildHasherDefault<crate::list::host::Spread>>,
}

/// Where `range` ends, cut to its copy's end.
pub(super) fn end_of((copy, address, bytes): &Range) -> u64 {
    let (start, length) = copy.range();
    address.saturating_add(*bytes).min(start + length)
}

/// Counts `at` once more in `counts`.
fn more(counts: &mut BTreeMap<u64, u32>, at: u64) {
    *counts.entry(at).or_insert(0) += 1;
}

/// Counts `at` once less in `counts`, leaving it out at none.
fn less(counts: &mut BTreeMap<u64, u32>, at: u64) {
    if let Some(count) = counts.get_mut(&at) {
        *count -= 1;
        if *count == 0 {
            counts.remove(&at);
        }
    }
}

impl Joined {
    /// The ranges of `ranges` joined.
    pub(super) fn of<'a>(ranges: impl Iterator<Item = &'a Range>) -> Self {
        let mut joined = Self::default();
        for range in ranges {
            joined.add(range);
        }
        joined
    }

    /// Joins `range` in.
    pub(super) fn add(&mut self, range: &Range) {
        let end = end_of(range);
        let spanned = self
            .copies
            .entry(range.0.serial())
            .or_insert_with(|| Spanned {
                copy: Arc::clone(&range.0),
                starts: BTreeMap::new(),
                ends: BTreeMap::new(),
            });
        more(&mut spanned.starts, range.1);
        more(&mut spanned.ends, end);
    }

    /// Takes `range`, joined in before, out; a copy left with none goes.
    pub(super) fn take(&mut self, range: &Range) {
        let serial = range.0.serial();
        let Some(spanned) = self.copies.get_mut(&serial) else {
            return;
        };
        less(&mut spanned.starts, range.1);
        less(&mut spanned.ends, end_of(range));
        if spanned.starts.is_empty() {
            self.copies.remove(&serial);
        }
    }

    /// Each copy's span: the copy, the lowest address a range of it starts
    /// at and the highest one ends at.
    pub(super) fn spans(&self) -> Vec<Range> {
        self.copies
            .values()
            .filter_map(|spanned| {
                let (&from, _) = spanned.starts.first_key_value()?;
                let (&to, _) = spanned.ends.last_key_value()?;
                Some((Arc::clone(&spanned.copy), from, to))
            })
            .collect()
    }

    /// How many copies the ranges join into.
    pub(super) fn count(&self) -> usize {
        self.copies.len()
    }
}
