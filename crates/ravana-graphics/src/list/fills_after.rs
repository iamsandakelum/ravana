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
//! the fills whose bytes an earlier list of it writes. The line every ten
//! seconds tells how many, of each kind, and the programs reading them the
//! most.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

/// The programs the line names at most.
const NAMED: usize = 6;

/// The meter's longer lines between two of this line's.
const LONGER_LINES: u64 = 2;

/// Since the line: fills after a write of an earlier list of their
/// submission, and after a write of their own list before them.
static COUNTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Since the line: those fills by the short hash of the program reading
/// them.
static READERS: Mutex<BTreeMap<u64, u64>> = Mutex::new(BTreeMap::new());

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
/// shaders write as declared so far, the pieces whose latest fill came
/// after a write of their own bytes, and the program reading each piece
/// last, by the piece's processor address.
#[derive(Debug, Default)]
pub struct Own {
    /// The ranges its shaders write, declared so far.
    pub written: Spans,
    /// The pieces filled after a write of their own bytes in the list.
    pub after: std::collections::HashSet<usize>,
    /// The short hash of the program reading each piece last.
    pub reader: HashMap<usize, u64>,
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
}

/// The short hash of a container whose hash is `hash`, its first 16 hex
/// digits, as a number.
pub fn short_number(hash: &[u8; 32]) -> u64 {
    let mut first = [0; 8];
    first.copy_from_slice(&hash[..8]);
    u64::from_be_bytes(first)
}

/// Counts the fills of a submission's lists, in its order, each list's
/// fills as `(from, length, into)` with what it knows of them and the
/// ranges it writes: a fill whose bytes an earlier list of the
/// submission writes, else one taken after its own list wrote them.
pub fn count<'a>(lists: impl IntoIterator<Item = (Vec<(u64, u64, usize)>, &'a Own)>) {
    let mut earlier = Spans::default();
    let mut found = [0_u64; 2];
    let mut readers: Vec<u64> = Vec::new();
    for (fills, own) in lists {
        for (from, length, into) in fills {
            let kind = if earlier.meets(from, from.saturating_add(length)) {
                0
            } else if own.after.contains(&into) {
                1
            } else {
                continue;
            };
            found[kind] += 1;
            readers.push(own.reader.get(&into).copied().unwrap_or(0));
        }
        earlier.join(&own.written);
    }
    if found == [0, 0] {
        return;
    }
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    for (count, more) in COUNTS.iter().zip(found) {
        count.fetch_add(more, Ordering::Relaxed);
    }
    let mut held = READERS.lock().unwrap_or_else(PoisonError::into_inner);
    for reader in readers {
        *held.entry(reader).or_default() += 1;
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

/// Tells every second longer line of the meter, a frame of `frames`
/// frames since it last spoke: the fills after a write of an earlier list
/// of their submission and after one of their own list, and the programs
/// reading them the most, each with its fills.
fn speak(frames: u64, long: bool) {
    static FRAMES: AtomicU64 = AtomicU64::new(0);
    let frames = FRAMES.fetch_add(frames, Ordering::Relaxed) + frames;
    if !long || LONGER.fetch_add(1, Ordering::Relaxed) % LONGER_LINES != LONGER_LINES - 1 {
        return;
    }
    FRAMES.store(0, Ordering::Relaxed);
    let [lists, own] = COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let held = std::mem::take(&mut *READERS.lock().unwrap_or_else(PoisonError::into_inner));
    let mut readers: Vec<(u64, u64)> = held.into_iter().collect();
    readers.sort_by_key(|&(reader, fills)| (std::cmp::Reverse(fills), reader));
    let named: Vec<String> = readers
        .iter()
        .take(NAMED)
        .map(|&(reader, fills)| format!("{reader:016x}:{fills}"))
        .collect();
    tracing::info!(target: "host", after_lists = format_args!("{:.2}", per_frame(lists, frames)), after_own = format_args!("{:.2}", per_frame(own, frames)), readers = named.join(","), "constant fills a frame taken before a write of their bytes in their own submission: after a write of an earlier list of it, and of their own list before the bind, with the programs reading them the most");
}

#[cfg(test)]
mod tests;
