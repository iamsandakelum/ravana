//! Fills of constants that come after a write of their bytes in their own
//! submission. A constant view the PC cannot bind in its copy reads a fill,
//! a copy of the title's bytes the processor takes into the list's scratch
//! as the list is submitted, or the card in front of the submission's
//! lists; either is taken before any work of the submission runs, so where
//! a shader of an earlier list of the submission, or of the same list
//! before the bind, writes those bytes, the fill holds what they held
//! before, where the console's card would read what the shader wrote.
//! Each list keeps the ranges its shaders write as they are declared and
//! the fills taken after a write of their own bytes; each submission adds
//! the fills whose bytes an earlier list of it writes.
//!
//! With `RAVANA_FILLS_AFTER_WRITES`, on unless 0, such a fill reads what
//! the card wrote, at its place in the console's order. One after a write
//! of its own list is copied by the card at the bind, behind everything
//! the list recorded before, out of the buffer shaders bind of the copy
//! the write went through, into card memory of the list's own (`card`). A
//! submission one of whose lists fills bytes an earlier list of it is
//! declared to write goes to the card in two, that list beginning the
//! second: the first is sent ahead, and the second's fills meet it as a
//! flight, copied by the steps on the card behind it or taken once it has
//! landed, as any fill a flight writes is. Writes no landing brings back,
//! into the fed heap or left on the card, are not cut at: with
//! `RAVANA_FILLS_BEHIND_WRITES` (`behind`) such fills, those of the fed
//! heap's ranges only the card writes and those of buffers taken as the
//! card's the bind could not copy are copied on the card right in front of
//! the reading list instead, run by run out of the copy holding each part.
//!
//! The line every ten seconds tells, a frame, the fills of each kind still
//! taken before such a write, the programs reading them the most, the
//! fills copied on the card, the submissions cut, and the fills copied in
//! front of their lists, by why, with those left and the programs reading
//! those copied the most.

pub mod behind;
pub mod card;
pub mod takes;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};

use crate::memory::copy::Copy;

/// Whether fills after a write of their bytes in their own submission read
/// what the card wrote: `RAVANA_FILLS_AFTER_WRITES`, on unless 0.
static AFTER_WRITES: Flag = Flag::new("RAVANA_FILLS_AFTER_WRITES", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// A test's word, for its own thread alone, on the switch: none as it
    /// says.
    static FORCED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether fills after a write of their bytes in their own submission read
/// what the card wrote: `RAVANA_FILLS_AFTER_WRITES`, or a test's word.
pub fn on() -> bool {
    #[cfg(test)]
    if let Some(forced) = FORCED.get() {
        return forced;
    }
    AFTER_WRITES.on()
}

/// Has the calling test's fills after writes read what the card wrote, or
/// not, whatever `RAVANA_FILLS_AFTER_WRITES` says; none goes back to it.
#[cfg(test)]
pub fn force(on: Option<bool>) {
    FORCED.set(on);
}

/// The programs the line names at most.
const NAMED: usize = 6;

/// The meter's longer lines between two of this line's.
const LONGER_LINES: u64 = 2;

/// What the line counts, in [`COUNTS`]' order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Fills taken after a write of an earlier list of their submission.
    AfterLists = 0,
    /// Fills taken after a write of their own list before them.
    AfterOwn = 1,
    /// Fills after a write of their own list copied on the card.
    OnCard = 2,
    /// Submissions cut before a list filling what an earlier one writes.
    Cut = 3,
    /// Fills copied on the card in front of their list, behind a write of
    /// an earlier list of their submission.
    Behind = 4,
    /// Fills of the fed heap's ranges only the card writes copied on the
    /// card in front of their list.
    CardOwn = 5,
    /// Fills of bytes the card wrote where title memory does not see it
    /// that could not be copied in front of their list.
    Left = 6,
    /// Fills of a buffer taken as the card's copied on the card in front of
    /// their list, no earlier list of their submission writing them.
    Takes = 7,
    /// Of those left, the fills after a write of their own list.
    LeftOwn = 8,
}

/// Since the line, each of [`Counted`].
static COUNTS: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

/// Since the line: the fills still taken after a write of their bytes, by
/// the short hash of the program reading them.
static READERS: Mutex<BTreeMap<u64, u64>> = Mutex::new(BTreeMap::new());

/// Since the line: the fills copied in front of their list, by the short
/// hash of the program reading them.
static SERVED: Mutex<BTreeMap<u64, u64>> = Mutex::new(BTreeMap::new());

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// The meter's longer lines seen, to speak every [`LONGER_LINES`] of them.
static LONGER: AtomicU64 = AtomicU64::new(0);

/// Title ranges written, joined where they meet: each start with its end.
#[derive(Debug, Default, Clone)]
pub struct Spans(BTreeMap<u64, u64>);

impl Spans {
    /// Adds `[from, to)`, joined with the ranges it meets or touches.
    pub fn add(&mut self, from: u64, to: u64) {
        if to <= from {
            return;
        }
        let (mut start, mut end) = (from, to);
        let before = self
            .0
            .range(..=from)
            .next_back()
            .map(|(&at, &past)| (at, past));
        if let Some((at, past)) = before
            && past >= from
        {
            start = at;
            end = end.max(past);
        }
        let met: Vec<(u64, u64)> = self
            .0
            .range(start..=end)
            .map(|(&at, &past)| (at, past))
            .collect();
        for (at, past) in met {
            end = end.max(past);
            self.0.remove(&at);
        }
        self.0.insert(start, end);
    }

    /// The ranges held that meet `[from, to)`, cut to it, in order.
    pub fn within(&self, from: u64, to: u64) -> impl Iterator<Item = (u64, u64)> + '_ {
        let first = self
            .0
            .range(..=from)
            .next_back()
            .filter(|&(_, &past)| past > from)
            .map_or(from, |(&at, _)| at);
        self.0
            .range(first..to.max(first))
            .map(move |(&at, &past)| (at.max(from), past.min(to)))
            .filter(|&(at, past)| at < past)
    }

    /// The parts of `[from, to)` no range held meets, in order.
    pub fn missing(&self, from: u64, to: u64) -> Vec<(u64, u64)> {
        let mut gaps = Vec::new();
        let mut at = from;
        for (start, past) in self.within(from, to) {
            if start > at {
                gaps.push((at, start));
            }
            at = at.max(past);
        }
        if at < to {
            gaps.push((at, to));
        }
        gaps
    }

    /// Whether `[from, to)` meets a range held.
    pub fn meets(&self, from: u64, to: u64) -> bool {
        to > from
            && self
                .0
                .range(..to)
                .next_back()
                .is_some_and(|(_, &past)| past > from)
    }

    /// Adds every range `other` holds.
    pub fn join(&mut self, other: &Self) {
        for (&from, &to) in &other.0 {
            self.add(from, to);
        }
    }

    /// Whether it holds no range.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// What a list knows of its fills against its own writes: the ranges its
/// shaders write as declared so far, alone and by the copy each goes
/// through, the pieces whose latest fill came after a write of their own
/// bytes, the program reading each piece last, by the piece's processor
/// address, the card memory such fills are copied into, and the pieces
/// copied on the card in front of it at its submission.
#[derive(Debug, Default)]
pub struct Own {
    /// The ranges its shaders write, declared so far.
    pub written: Spans,
    /// The same ranges, by the copy each write goes through.
    pub through: Vec<(Arc<Copy>, Spans)>,
    /// The pieces filled after a write of their own bytes in the list.
    pub after: HashSet<usize, crate::list::host::ListMaps>,
    /// The short hash of the program reading each piece last.
    pub reader: HashMap<usize, u64, crate::list::host::ListMaps>,
    /// The card memory fills after its own writes are copied into.
    pub pieces: card::Pieces,
    /// The pieces copied on the card in front of it at its submission,
    /// behind what wrote their bytes, by processor address.
    pub behind: HashSet<usize, crate::list::host::ListMaps>,
}

impl Own {
    /// Notes a fill of `[from, from + length)` into the piece at processor
    /// address `into`, read by the program of short hash `reader`.
    pub fn filled(&mut self, (from, length): (u64, u64), into: usize, reader: u64) {
        self.reader.insert(into, reader);
        if self.written.meets(from, from.saturating_add(length)) {
            self.after.insert(into);
        }
    }

    /// Notes that its shaders write title `[from, to)` through `copy`, the
    /// copies written last looked at first.
    pub fn wrote(&mut self, copy: &Arc<Copy>, from: u64, to: u64) {
        self.written.add(from, to);
        if let Some((_, spans)) = self
            .through
            .iter_mut()
            .rev()
            .find(|(known, _)| Arc::ptr_eq(known, copy))
        {
            spans.add(from, to);
            return;
        }
        let mut spans = Spans::default();
        spans.add(from, to);
        self.through.push((Arc::clone(copy), spans));
    }
}

/// The short hash of a container whose hash is `hash`, its first 16 hex
/// digits, as a number.
pub fn short_number(hash: &[u8; 32]) -> u64 {
    let mut first = [0; 8];
    first.copy_from_slice(&hash[..8]);
    u64::from_be_bytes(first)
}

/// The fills of a submission's lists, in its order, each list's fills as
/// `(from, length, into)` with what it knows of them and the ranges it
/// writes, taken before a write of their bytes: how many an earlier list
/// of the submission writes, how many were taken after their own list
/// wrote them, and the short hash of the program reading each. A fill
/// copied on the card in front of its list behind the earlier lists'
/// writes is no longer taken before them.
fn found<'a>(
    lists: impl IntoIterator<Item = (Vec<(u64, u64, usize)>, &'a Own)>,
) -> ([u64; 2], Vec<u64>) {
    let mut earlier = Spans::default();
    let mut found = [0_u64; 2];
    let mut readers: Vec<u64> = Vec::new();
    for (fills, own) in lists {
        for (from, length, into) in fills {
            let kind = if earlier.meets(from, from.saturating_add(length)) {
                if own.behind.contains(&into) {
                    continue;
                }
                Counted::AfterLists
            } else if own.after.contains(&into) {
                Counted::AfterOwn
            } else {
                continue;
            };
            found[kind as usize] += 1;
            readers.push(own.reader.get(&into).copied().unwrap_or(0));
        }
        earlier.join(&own.written);
    }
    (found, readers)
}

/// Counts the fills of a submission's lists that `found` finds, by kind
/// and by reader.
pub fn count<'a>(lists: impl IntoIterator<Item = (Vec<(u64, u64, usize)>, &'a Own)>) {
    let (found, readers) = found(lists);
    if found == [0, 0] {
        return;
    }
    speaking();
    for (count, more) in COUNTS.iter().zip(found) {
        count.fetch_add(more, Ordering::Relaxed);
    }
    let mut held = READERS.lock().unwrap_or_else(PoisonError::into_inner);
    for reader in readers {
        *held.entry(reader).or_default() += 1;
    }
}

/// What a list reaches of title memory at its submission as
/// [`first_reader`] takes it: the ranges its fills read, then those its
/// shaders are declared to write, each from its first byte to past its
/// last.
pub type ReadsAndWrites = (Vec<(u64, u64)>, Vec<(u64, u64)>);

/// The place of the first of a submission's lists, in its order, each
/// given as the title ranges its fills read and those it is declared to
/// write, whose fills read bytes an earlier list of it writes; none when
/// none does. The first list is never one.
pub fn first_reader(lists: impl IntoIterator<Item = ReadsAndWrites>) -> Option<usize> {
    let mut earlier = Spans::default();
    for (place, (fills, written)) in lists.into_iter().enumerate() {
        if !earlier.is_empty() && fills.iter().any(|&(from, to)| earlier.meets(from, to)) {
            return Some(place);
        }
        for (from, to) in written {
            earlier.add(from, to);
        }
    }
    None
}

/// Counts a fill after a write of its own list copied on the card.
pub fn taken_on_card() {
    note(Counted::OnCard);
}

/// Counts a submission cut before a list filling bytes an earlier list of
/// it writes.
pub fn cut() {
    note(Counted::Cut);
}

/// Counts a fill copied on the card in front of its list for `why`, read
/// by the program of short hash `reader`.
pub fn copied_behind(why: behind::Why, reader: u64) {
    note(match why {
        behind::Why::Lists => Counted::Behind,
        behind::Why::CardOwn => Counted::CardOwn,
        behind::Why::Takes => Counted::Takes,
    });
    *SERVED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(reader)
        .or_default() += 1;
}

/// Counts `fills` fills of bytes the card wrote where title memory does
/// not see it that could not be copied in front of their list.
pub fn left_behind(fills: u64) {
    if fills == 0 {
        return;
    }
    speaking();
    COUNTS[Counted::Left as usize].fetch_add(fills, Ordering::Relaxed);
}

/// Counts `fills` of the fills left that come after a write of their own
/// list before them.
pub fn left_own(fills: u64) {
    if fills == 0 {
        return;
    }
    speaking();
    COUNTS[Counted::LeftOwn as usize].fetch_add(fills, Ordering::Relaxed);
}

/// Adds one to the count of `what`, the line given to the meter the first
/// time.
fn note(what: Counted) {
    speaking();
    COUNTS[what as usize].fetch_add(1, Ordering::Relaxed);
}

/// Gives the line to the meter, the first time.
fn speaking() {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
}

/// `count` a frame of `frames` frames.
#[expect(
    clippy::cast_precision_loss,
    reason = "counts and frames stay far below 2^52"
)]
fn per_frame(count: u64, frames: u64) -> f64 {
    count as f64 / frames.max(1) as f64
}

/// The programs of `held` with the most fills, each by its short hash
/// with its fills, most first, taken out of it.
fn most_read(held: &Mutex<BTreeMap<u64, u64>>) -> String {
    let taken = std::mem::take(&mut *held.lock().unwrap_or_else(PoisonError::into_inner));
    let mut readers: Vec<(u64, u64)> = taken.into_iter().collect();
    readers.sort_by_key(|&(reader, fills)| (std::cmp::Reverse(fills), reader));
    let named: Vec<String> = readers
        .iter()
        .take(NAMED)
        .map(|&(reader, fills)| format!("{reader:016x}:{fills}"))
        .collect();
    named.join(",")
}

/// Tells every second longer line of the meter, a frame of `frames`
/// frames since it last spoke: the fills still taken after a write of an
/// earlier list of their submission and after one of their own list, the
/// programs reading them the most, each with its fills, the fills after a
/// write of their own list copied on the card, the submissions cut before
/// a list filling what an earlier one writes, the fills copied on the card
/// in front of their list behind an earlier list's write, of the fed
/// heap's ranges only the card writes and of the takes, those that could
/// not be and of them those after a write of their own list, and the
/// programs reading those copied the most.
fn speak(frames: u64, long: bool) {
    static FRAMES: AtomicU64 = AtomicU64::new(0);
    let frames = FRAMES.fetch_add(frames, Ordering::Relaxed) + frames;
    if !long || LONGER.fetch_add(1, Ordering::Relaxed) % LONGER_LINES != LONGER_LINES - 1 {
        return;
    }
    FRAMES.store(0, Ordering::Relaxed);
    let [
        lists,
        own,
        on_card,
        cut,
        behind,
        card_own,
        left,
        takes,
        left_own,
    ] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let per = |count: u64| format!("{:.2}", per_frame(count, frames));
    tracing::info!(target: "host", after_lists = per(lists), after_own = per(own), readers = most_read(&READERS), on_card = per(on_card), cut = per(cut), behind = per(behind), card_own = per(card_own), takes = per(takes), left = per(left), left_own = per(left_own), served = most_read(&SERVED), "constant fills a frame taken before a write of their bytes in their own submission: after a write of an earlier list of it, and of their own list before the bind, with the programs reading them the most; and those read where the card wrote them (RAVANA_FILLS_AFTER_WRITES): fills after a write of their own list copied on the card at the bind, and submissions cut before a list filling what an earlier one writes; and (RAVANA_FILLS_BEHIND_WRITES) fills copied on the card in front of their list, run by run out of the copy holding each, behind a write of an earlier list of it, those of the fed heap's ranges only the card writes and those of buffers taken as the card's, those the card could not copy and of them those after a write of their own list, and the programs reading those copied the most");
}

#[cfg(test)]
mod tests;
