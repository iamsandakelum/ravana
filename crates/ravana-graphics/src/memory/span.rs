//! The span the entries of a table of title memory cover, kept beside the
//! table as it changes, so a lookup outside it answers with no lock,
//! `RAVANA_SPAN_FIRST`, on unless 0. Every lookup of the copy for title
//! memory asked the buffer objects, the buffers taken as the card's and the
//! read-back objects under each table's lock in turn, each lock a write to
//! a line the list threads share, though most lookups ask memory none of
//! them holds. A table's entries never share a byte, so its span runs from
//! its first entry's start to its last entry's end, set as each change of
//! the table ends, before its lock is let go: a lookup that finds the span
//! from before a change answers as it would have before it.

use std::collections::BTreeMap;
use std::ops::Deref;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, RwLockWriteGuard};

use ravana_core::switches::{Flag, Rule};

/// Whether a lookup outside a table's span answers with no lock:
/// `RAVANA_SPAN_FIRST`, on unless 0.
static SPAN_FIRST: Flag = Flag::new("RAVANA_SPAN_FIRST", Rule::OnUnlessZero);

/// An entry of a table kept by its start that knows its end.
pub trait Spanned {
    /// The address past its last byte.
    fn end(&self) -> usize;
}

/// The span a table's entries cover; none at first.
#[derive(Debug)]
pub struct Span {
    /// The first entry's start; the highest address with none.
    low: AtomicUsize,
    /// The last entry's end; 0 with none.
    high: AtomicUsize,
}

impl Span {
    /// A span of no entries.
    pub const fn new() -> Self {
        Self {
            low: AtomicUsize::new(usize::MAX),
            high: AtomicUsize::new(0),
        }
    }

    /// Whether `[at, at + length)`, a length of 0 taken as 1, may meet an
    /// entry: it meets the span, or always without `RAVANA_SPAN_FIRST`.
    pub fn may_meet(&self, at: usize, length: usize) -> bool {
        !SPAN_FIRST.on()
            || (at < self.high.load(Ordering::Acquire)
                && at.saturating_add(length.max(1)) > self.low.load(Ordering::Acquire))
    }

    /// Sets the span from `table`'s first and last entries.
    fn set_from<T: Spanned>(&self, table: &BTreeMap<usize, Arc<T>>) {
        let low = table
            .first_key_value()
            .map_or(usize::MAX, |(&start, _)| start);
        let high = table.last_key_value().map_or(0, |(_, entry)| entry.end());
        self.low.store(low, Ordering::Release);
        self.high.store(high, Ordering::Release);
    }
}

impl Default for Span {
    /// A span of no entries.
    fn default() -> Self {
        Self::new()
    }
}

/// A table's write guard that sets its span as the change ends, before the
/// lock is let go.
#[derive(Debug)]
pub struct Changing<'a, T: Spanned> {
    /// The table, written.
    table: RwLockWriteGuard<'a, BTreeMap<usize, Arc<T>>>,
    /// Its span.
    span: &'a Span,
}

impl<'a, T: Spanned> Changing<'a, T> {
    /// The table `table`, written, whose span is `span`.
    pub const fn new(table: RwLockWriteGuard<'a, BTreeMap<usize, Arc<T>>>, span: &'a Span) -> Self {
        Self { table, span }
    }

    /// Puts `entry` in at `start`: the entry that was there, if any.
    pub fn insert(&mut self, start: usize, entry: Arc<T>) -> Option<Arc<T>> {
        self.table.insert(start, entry)
    }

    /// Takes out the entry at `start`, if any.
    pub fn remove(&mut self, start: usize) -> Option<Arc<T>> {
        self.table.remove(&start)
    }
}

impl<T: Spanned> Deref for Changing<'_, T> {
    type Target = BTreeMap<usize, Arc<T>>;

    /// The table.
    fn deref(&self) -> &Self::Target {
        &self.table
    }
}

impl<T: Spanned> Drop for Changing<'_, T> {
    /// Sets the span from the table as it stands.
    fn drop(&mut self) {
        self.span.set_from(&self.table);
    }
}

#[cfg(test)]
mod tests;
