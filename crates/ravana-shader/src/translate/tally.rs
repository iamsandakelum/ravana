//! A count, by console opcode, of the PC instructions a translation emits,
//! for `ravana shaders --show`: where a program's size goes.

use std::cell::RefCell;
use std::collections::HashMap;

thread_local! {
    /// The counts while a tallied translation runs on this thread: per
    /// opcode, its instructions in the program and the PC instructions
    /// they emitted.
    static TALLY: RefCell<Option<HashMap<&'static str, [usize; 2]>>> = const { RefCell::new(None) };
}

/// Notes that one console instruction `name` emitted `emitted` PC
/// instructions, while a tallied translation runs.
pub(super) fn note(name: &'static str, emitted: usize) {
    TALLY.with(|tally| {
        if let Some(counts) = tally.borrow_mut().as_mut() {
            let entry = counts.entry(name).or_default();
            entry[0] += 1;
            entry[1] += emitted;
        }
    });
}

/// Forgets what an attempt counted, when a translation starts over.
pub(super) fn restart() {
    TALLY.with(|tally| {
        if let Some(counts) = tally.borrow_mut().as_mut() {
            counts.clear();
        }
    });
}

/// Runs `body` with the tally on; what it gives and the counts, largest
/// emitted first, as (opcode, its instructions, PC instructions emitted).
pub(super) fn tallied<T>(body: impl FnOnce() -> T) -> (T, super::Tally) {
    TALLY.with(|tally| *tally.borrow_mut() = Some(HashMap::new()));
    let result = body();
    let counts = TALLY
        .with(|tally| tally.borrow_mut().take())
        .unwrap_or_default();
    let mut list: super::Tally = counts
        .into_iter()
        .map(|(name, [count, emitted])| (name, count, emitted))
        .collect();
    list.sort_by_key(|&(_, _, emitted)| std::cmp::Reverse(emitted));
    (result, list)
}
