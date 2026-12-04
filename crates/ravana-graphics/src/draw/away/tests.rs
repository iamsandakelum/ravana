//! Spec 05 3.21 with values of their own: memory away kept shown until the
//! wait passes with the same record, forgotten when back, at once with no
//! wait, and never for a slot with nothing built.

use std::time::{Duration, Instant};

use super::{back, gone_after};

/// A title heap's address of its own.
const HEAP: usize = 0x7a00_0000;

/// A slot shows what it showed at the first look and until the wait has
/// passed with the same record, then is made null once; a new record
/// starts the wait again; memory back forgets the note; with no wait it is
/// made null at once; a slot with nothing built never is.
#[test]
fn memory_away_waits_before_nothing_shows() {
    let wait = Duration::from_millis(3_000);
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    assert!(!gone_after(HEAP, 3, 0x55, at(0), wait));
    assert!(!gone_after(HEAP, 3, 0x55, at(2_999), wait));
    assert!(gone_after(HEAP, 3, 0x55, at(3_000), wait));
    assert!(!gone_after(HEAP, 3, 0x55, at(3_001), wait));
    assert!(!gone_after(HEAP, 3, 0x66, at(5_000), wait));
    assert!(!gone_after(HEAP, 3, 0x66, at(7_000), wait));
    back(HEAP, 3);
    assert!(!gone_after(HEAP, 3, 0x66, at(9_000), wait));
    assert!(!gone_after(HEAP, 3, 0x66, at(11_000), wait));
    assert!(gone_after(HEAP, 3, 0x66, at(12_000), wait));
    assert!(gone_after(HEAP, 4, 0x77, at(0), Duration::ZERO));
    assert!(!gone_after(HEAP, 5, 0, at(0), Duration::ZERO));
}
