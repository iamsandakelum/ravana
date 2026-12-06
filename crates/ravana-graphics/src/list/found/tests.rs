//! A list's kept copies on the card: a copy found once is kept and given
//! again, and once a buffer object is registered over its memory, which
//! moves the table's answers, the new object's copy is found instead.

use std::sync::{Arc, PoisonError};

use super::{Found, TESTED};

/// A buffer object's copy is kept, the same copy given for the same
/// bytes; another object registered over the memory moves the answers,
/// and its copy is found then; every kept answer is the one the table
/// gives.
#[test]
fn kept_copies_follow_the_table() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    TESTED.set(true);
    let title = vec![0_u8; 4 * (64 << 10)];
    let start = (title.as_ptr().expose_provenance() as u64).next_multiple_of(64 << 10);
    let (first, second) = (0x6F17_0001_usize, 0x6F17_0002_usize);
    crate::memory::table::register(start, 64 << 10, first);
    let mut found = Found::default();
    let Some(kept) = found.find(host, start + 32, 64) else {
        panic!("no copy of a buffer object");
    };
    let again = found.find(host, start + 32, 64).unwrap();
    assert!(Arc::ptr_eq(&kept, &again));
    let table = crate::memory::table::find(host, start + 32, 64).unwrap();
    assert!(Arc::ptr_eq(&kept, &table));
    crate::memory::table::unregister(start, first);
    crate::memory::table::register(start, 128 << 10, second);
    let moved = found.find(host, start + 32, 64).unwrap();
    assert!(!Arc::ptr_eq(&kept, &moved));
    assert_eq!(moved.range(), (start, 128 << 10));
    let table = crate::memory::table::find(host, start + 32, 64).unwrap();
    assert!(Arc::ptr_eq(&moved, &table));
    found.clear();
    crate::memory::table::unregister(start, second);
    TESTED.set(false);
    drop((kept, again, moved, table));
}
