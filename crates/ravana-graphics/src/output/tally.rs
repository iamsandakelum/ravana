//! Counts kept on each thread and added to shared totals in batches, so
//! the list threads counting at once do not meet on one count's line of
//! memory at every call: a thread adds what it holds to the totals at
//! every [`batch`]th count of its own, so a total read meanwhile lacks at
//! most that many of each thread's, which shows up at a later reading.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::LocalKey;

/// The counts a thread holds before adding them to the totals.
pub const BATCH: u32 = 64;

/// Whether tests hold counts as the game does, [`BATCH`] at a time, for
/// benches that time the threads counting: else one at a time, so a test
/// reads its figures at once.
#[cfg(test)]
pub(crate) static GAME_BATCHES: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The counts a thread holds before adding them to the totals: [`BATCH`];
/// in tests one, unless a bench asked for the game's ([`GAME_BATCHES`]).
pub fn batch() -> u32 {
    #[cfg(test)]
    if !GAME_BATCHES.load(Ordering::Relaxed) {
        return 1;
    }
    BATCH
}

/// A thread's held counts of `N` kinds, and how many it holds, each in a
/// cell of its own, so a count adds to its kind where it lies.
#[derive(Debug)]
pub struct Held<const N: usize> {
    /// The counts of each kind held.
    counts: [Cell<u64>; N],
    /// How many counts it holds.
    since: Cell<u32>,
}

impl<const N: usize> Held<N> {
    /// None held.
    pub const fn new() -> Self {
        Self {
            counts: [const { Cell::new(0) }; N],
            since: Cell::new(0),
        }
    }
}

impl<const N: usize> Default for Held<N> {
    /// None held.
    fn default() -> Self {
        Self::new()
    }
}

/// Counts one of kind `which` in this thread's `held`, adding everything
/// held to `totals` at every [`batch`]th.
pub fn add<const N: usize>(
    held: &'static LocalKey<Held<N>>,
    totals: &[AtomicU64; N],
    which: usize,
) {
    add_many(held, totals, which, 1);
}

/// Counts `amount` of kind `which` in this thread's `held`, as one count
/// toward the batch, adding everything held to `totals` at every
/// [`batch`]th.
pub fn add_many<const N: usize>(
    held: &'static LocalKey<Held<N>>,
    totals: &[AtomicU64; N],
    which: usize,
    amount: u64,
) {
    held.with(|held| {
        if let Some(count) = held.counts.get(which) {
            count.set(count.get() + amount);
        }
        let since = held.since.get() + 1;
        if since < batch() {
            held.since.set(since);
            return;
        }
        for (total, count) in totals.iter().zip(&held.counts) {
            let value = count.replace(0);
            if value != 0 {
                total.fetch_add(value, Ordering::Relaxed);
            }
        }
        held.since.set(0);
    });
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{Held, add, add_many};

    thread_local! {
        /// The test's held counts.
        static HELD: Held<3> = const { Held::new() };
    }

    /// Counts reach the totals by kind, a kind past the counts adding to
    /// none, and counts on other threads reach them too.
    #[test]
    fn counts_reach_their_totals() {
        let totals = [const { AtomicU64::new(0) }; 3];
        add(&HELD, &totals, 0);
        add(&HELD, &totals, 2);
        add(&HELD, &totals, 2);
        add(&HELD, &totals, 7);
        std::thread::scope(|scope| {
            scope.spawn(|| add(&HELD, &totals, 1));
        });
        let read = totals.each_ref().map(|total| total.load(Ordering::Relaxed));
        assert_eq!(read, [1, 1, 2]);
    }

    /// Amounts reach the totals whole, on this thread and on others.
    #[test]
    fn amounts_reach_their_totals() {
        let totals = [const { AtomicU64::new(0) }; 3];
        add_many(&HELD, &totals, 1, 5);
        add_many(&HELD, &totals, 1, 0);
        add_many(&HELD, &totals, 9, 4);
        std::thread::scope(|scope| {
            scope.spawn(|| add_many(&HELD, &totals, 2, 7));
        });
        let read = totals.each_ref().map(|total| total.load(Ordering::Relaxed));
        assert_eq!(read, [0, 5, 7]);
    }
}
