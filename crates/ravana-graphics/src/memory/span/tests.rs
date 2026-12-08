//! A table's span: none at first, from the first entry's start to the last
//! one's end once changed, a lookup outside it answering no, and none again
//! once the table is empty.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use super::{Changing, Span, Spanned};

/// An entry from its start to `end`.
#[derive(Debug)]
struct Entry(usize);

impl Spanned for Entry {
    /// Its end.
    fn end(&self) -> usize {
        self.0
    }
}

/// A span set as each change ends: lookups meeting it may find an entry,
/// those wholly before or after it find none, and an emptied table's span
/// meets nothing.
#[test]
fn lookups_outside_the_span_find_nothing() {
    let table: RwLock<BTreeMap<usize, Arc<Entry>>> = RwLock::new(BTreeMap::new());
    let span = Span::new();
    assert!(!span.may_meet(0x1000, 16));
    {
        let mut changing = Changing::new(table.write().unwrap(), &span);
        changing.insert(0x1000, Arc::new(Entry(0x2000)));
        changing.insert(0x8000, Arc::new(Entry(0x9000)));
    }
    assert!(span.may_meet(0x1000, 0));
    assert!(span.may_meet(0x0F00, 0x200));
    assert!(span.may_meet(0x5000, 16));
    assert!(span.may_meet(0x8FFF, 1));
    assert!(!span.may_meet(0x0F00, 0x100));
    assert!(!span.may_meet(0x9000, 16));
    {
        let mut changing = Changing::new(table.write().unwrap(), &span);
        changing.remove(0x8000);
    }
    assert!(!span.may_meet(0x5000, 16));
    {
        let mut changing = Changing::new(table.write().unwrap(), &span);
        changing.remove(0x1000);
    }
    assert!(!span.may_meet(0x1000, 16));
}

/// Bench, run alone: eight threads each asking a million lookups of memory
/// outside a table of 4,096 entries, through the lock alone and through
/// the span first.
#[test]
#[ignore = "bench: cargo test --release -p ravana-graphics lookups_outside_the_span -- --ignored --nocapture"]
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
fn lookups_outside_the_span() {
    static TABLE: RwLock<BTreeMap<usize, Arc<Entry>>> = RwLock::new(BTreeMap::new());
    static SPAN: Span = Span::new();
    {
        let mut changing = Changing::new(TABLE.write().unwrap(), &SPAN);
        for n in 0..4_096 {
            let start = 0x1_0000_0000 + n * 0x1000;
            changing.insert(start, Arc::new(Entry(start + 0x800)));
        }
    }
    let ask = |first: bool| -> Duration {
        let at = Instant::now();
        std::thread::scope(|scope| {
            for thread in 0..8 {
                scope.spawn(move || {
                    let mut found = 0_usize;
                    for n in 0..1_000_000_usize {
                        let address = 0x2000_0000 + (n * 64 + thread) % 0x1000_0000;
                        if first && !SPAN.may_meet(address, 16) {
                            continue;
                        }
                        let table = TABLE.read().unwrap();
                        found += usize::from(
                            table
                                .range(..=address)
                                .next_back()
                                .is_some_and(|(_, entry)| address < entry.end()),
                        );
                    }
                    std::hint::black_box(found);
                });
            }
        });
        at.elapsed()
    };
    let locked = ask(false);
    let spanned = ask(true);
    println!(
        "8 threads x 1,000,000 lookups outside the span: {:.2} ms through the lock alone, {:.2} ms through the span first",
        locked.as_secs_f64() * 1e3,
        spanned.as_secs_f64() * 1e3,
    );
}
