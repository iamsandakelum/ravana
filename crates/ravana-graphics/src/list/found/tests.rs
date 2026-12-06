//! A list's kept copies on the card: a copy found once is kept and given
//! again, and once a buffer object is registered over its memory, which
//! moves the table's answers, the new object's copy is found instead; by
//! region, a kept copy stands through moves over other memory.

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

/// With answers by region and their check: a kept copy is given again
/// after a move of the answers over memory far off, standing by its
/// regions alone, found again by the check and the same; after a move over
/// its own memory it is found again in the table.
#[test]
fn kept_copies_stand_by_region() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    TESTED.set(true);
    crate::memory::table::BY_REGION_TESTED.set((true, true));
    let title = vec![0_u8; 4 * (64 << 10)];
    let start = (title.as_ptr().expose_provenance() as u64).next_multiple_of(64 << 10);
    let object = 0x6F17_0003_usize;
    crate::memory::table::register(start, 64 << 10, object);
    let mut found = Found::default();
    let kept = found.find(host, start + 32, 64).unwrap();
    let before = crate::memory::table::region_counted();
    let mut stood = false;
    for _ in 0..64 {
        crate::memory::table::answers_moved_over(0x7E57_4000_0000, 0x40);
        let again = found.find(host, start + 32, 64).unwrap();
        assert!(Arc::ptr_eq(&kept, &again));
        if crate::memory::table::region_counted()[0] > before[0] {
            stood = true;
            break;
        }
    }
    assert!(stood, "no kept copy stood by its regions");
    let counted = crate::memory::table::region_counted();
    assert!(counted[1] > before[1]);
    assert_eq!(counted[2], before[2]);
    crate::memory::table::answers_moved_over(start, 64 << 10);
    let again = found.find(host, start + 32, 64).unwrap();
    assert!(Arc::ptr_eq(&kept, &again));
    assert_eq!(crate::memory::table::region_counted()[0], counted[0]);
    found.clear();
    crate::memory::table::unregister(start, object);
    crate::memory::table::BY_REGION_TESTED.set((false, false));
    TESTED.set(false);
    drop((kept, again));
}
