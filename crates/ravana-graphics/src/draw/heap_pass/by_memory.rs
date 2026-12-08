//! The buffer slots of a view heap by the title memory their views read,
//! for the pass looking by events: the memory of each slot by its number,
//! and for every 64 slots in a row the lowest first address and the
//! highest end they read, never narrower than what they read now. A slot
//! reading other memory costs a store by its number and a widening of its
//! row's bounds; a move of the memory table's answers looks through only
//! the rows whose bounds it meets, narrowing them to what their slots read
//! now. The changes a pass finds are handed over and placed on a helper,
//! in the order found, so the pass itself only lists them; the pass that
//! next looks a move up places what is still waiting first.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// A slot and the memory its view reads now, `(start, bytes)`, or none.
pub(super) type Change = (u32, Option<(u64, u64)>);

/// The slots in a row one pair of bounds holds.
const ROW: usize = 64;

/// What a slot reading no memory reads.
const NONE: (u64, u64) = (0, 0);

/// The bounds of a row reading no memory, which no memory meets.
const EMPTY: (u64, u64) = (u64::MAX, 0);

/// The slots of a view heap by the title memory their views read.
#[derive(Debug, Default)]
pub(super) struct ByMemory {
    /// The memory each slot's view reads, `[start, end)`, by slot; `(0, 0)`
    /// where it reads none.
    of: Vec<(u64, u64)>,
    /// For each 64 slots in a row, the lowest first address and the
    /// highest end they read, never narrower than what they read now;
    /// `(u64::MAX, 0)` where they read none.
    rows: Vec<(u64, u64)>,
}

impl ByMemory {
    /// Notes that slot `slot`'s view reads the title memory `memory`,
    /// `(start, bytes)`, or none: nothing written where it read the same.
    pub(super) fn place(&mut self, slot: u32, memory: Option<(u64, u64)>) {
        let new = memory.map_or(NONE, |(start, bytes)| {
            (start, start.saturating_add(bytes.max(1)))
        });
        let Ok(at) = usize::try_from(slot) else {
            return;
        };
        if self.of.len() <= at {
            if new == NONE {
                return;
            }
            self.of.resize(at + 1, NONE);
            self.rows.resize(at / ROW + 1, EMPTY);
        }
        let Some(old) = self.of.get_mut(at) else {
            return;
        };
        if *old == new {
            return;
        }
        *old = new;
        if new == NONE {
            return;
        }
        if let Some(row) = self.rows.get_mut(at / ROW) {
            *row = (row.0.min(new.0), row.1.max(new.1));
        }
    }

    /// The slots whose views read memory one of the moves `moved`,
    /// `(start, bytes)` each, meets, by number: the rows whose bounds a
    /// move meets looked through, their bounds narrowed to what their
    /// slots read now.
    pub(super) fn named_by(&mut self, moved: &[(u64, u64)]) -> Vec<u32> {
        let spans = joined(moved);
        let mut named = Vec::new();
        let Self { of, rows } = self;
        for (number, (row, slots)) in rows.iter_mut().zip(of.chunks(ROW)).enumerate() {
            if !meets(&spans, *row) {
                continue;
            }
            let mut bounds = EMPTY;
            for (place, &memory) in slots.iter().enumerate() {
                if memory == NONE {
                    continue;
                }
                bounds = (bounds.0.min(memory.0), bounds.1.max(memory.1));
                if meets(&spans, memory) {
                    named.extend(u32::try_from(number * ROW + place).ok());
                }
            }
            *row = bounds;
        }
        named
    }

    /// The bounds of each row, for tests.
    #[cfg(test)]
    pub(super) fn rows(&self) -> &[(u64, u64)] {
        &self.rows
    }
}

/// The moves `moved`, `(start, bytes)` each, as the memory they move over,
/// `[start, end)`, sorted and joined where they meet or touch.
fn joined(moved: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut spans: Vec<(u64, u64)> = moved
        .iter()
        .map(|&(start, bytes)| (start, start.saturating_add(bytes.max(1))))
        .collect();
    spans.sort_unstable();
    let mut joined: Vec<(u64, u64)> = Vec::with_capacity(spans.len());
    for (start, end) in spans {
        match joined.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => joined.push((start, end)),
        }
    }
    joined
}

/// Whether the memory `[start, end)` meets one of `spans`, sorted and
/// apart.
fn meets(spans: &[(u64, u64)], (start, end): (u64, u64)) -> bool {
    let at = spans.partition_point(|&(_, ends)| ends <= start);
    spans.get(at).is_some_and(|&(begins, _)| begins < end)
}

/// The slots by memory of a view heap and the changes waiting to be placed
/// in it, in the order the passes found them.
#[derive(Debug, Default)]
pub(super) struct Placing {
    /// The slots by memory, held while changes are taken and placed, so
    /// they are placed in the order found.
    index: Mutex<ByMemory>,
    /// The changes waiting.
    waiting: Mutex<Vec<Change>>,
    /// Whether a helper is placing them.
    busy: AtomicBool,
}

impl Placing {
    /// Hands `changes` over in the order found, a helper begun to place
    /// them when none is at it.
    pub(super) fn hand(self: &Arc<Self>, changes: Vec<Change>) {
        if changes.is_empty() {
            return;
        }
        self.waiting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(changes);
        if !self.busy.swap(true, Ordering::AcqRel) {
            let placing = Arc::clone(self);
            drop(crate::memory::wide::later(move || placing.place_waiting()));
        }
    }

    /// Places the changes waiting until none is left, on a helper: when it
    /// finds none it lets go of being busy, and takes up again what was
    /// handed over meanwhile unless another helper did.
    fn place_waiting(&self) {
        let mut index = self.index.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let changes = self.taken();
            if changes.is_empty() {
                self.busy.store(false, Ordering::Release);
                let more = !self
                    .waiting
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .is_empty();
                if !more || self.busy.swap(true, Ordering::AcqRel) {
                    return;
                }
                continue;
            }
            for (slot, memory) in changes {
                index.place(slot, memory);
            }
        }
    }

    /// The changes waiting, taken.
    fn taken(&self) -> Vec<Change> {
        std::mem::take(&mut *self.waiting.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The slots the moves `moved` name, as [`ByMemory::named_by`] finds
    /// them, the changes still waiting placed first.
    pub(super) fn named_by(&self, moved: &[(u64, u64)]) -> Vec<u32> {
        let mut index = self.index.lock().unwrap_or_else(PoisonError::into_inner);
        for (slot, memory) in self.taken() {
            index.place(slot, memory);
        }
        index.named_by(moved)
    }
}
