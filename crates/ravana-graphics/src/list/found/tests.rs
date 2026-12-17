//! A list's kept copies on the card: a copy found once is kept and given
//! again, and once a buffer object is registered over its memory, which
//! moves the table's answers, the new object's copy is found instead; by
//! region, a kept copy stands through moves over other memory; the fed
//! graphics heap answers first.

use std::sync::{Arc, PoisonError};

use super::{FED_TESTED, Found, TESTED};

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

/// The child test of the fed heap answering first, in a process of its
/// own, as the heap's copy is made once a process.
const FED_CHILD: &str = "list::found::tests::fed_first_child";

/// In a process of its own: the fed graphics heap answers a list's finds
/// first, [`fed_first_child`].
#[test]
fn the_fed_heap_answers_first() {
    crate::tests::in_own_process(FED_CHILD);
}

/// The body of [`the_fed_heap_answers_first`]: over a fed heap of 256 KiB,
/// four finds at addresses of their own are the heap's one copy with no
/// find asked of the memory table where the heap answers first
/// (`RAVANA_FED_FIRST`), and the same copy asked of the table four times
/// without it; a buffer object outside the heap is asked of the table
/// either way.
#[test]
fn fed_first_child() {
    if !crate::tests::own_process(FED_CHILD) {
        return;
    }
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 256 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1D_4000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement) else {
        return;
    };
    let heap = u64::try_from(memory).unwrap();
    ravana_watch::notices::reserved(memory, size, (crate::memory::feed::HEAP_FLAGS, 0x04));
    crate::memory::feed::TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    crate::memory::feed::hooked();
    let fed = crate::memory::table::find(host, heap + 0x400, 0x40).unwrap();
    assert!(fed.is_fed());
    TESTED.set(true);
    let mut asked = Vec::new();
    for first in [true, false] {
        FED_TESTED.set(Some(first));
        let mut found = Found::default();
        let before = crate::memory::table::finds_tested();
        for number in 0..4 {
            let copy = found.find(host, heap + 0x1000 + number * 0x100, 0x40);
            assert!(copy.is_some_and(|copy| Arc::ptr_eq(&copy, &fed)));
        }
        asked.push(crate::memory::table::finds_tested() - before);
        found.clear();
    }
    let title = vec![0_u8; 2 * (64 << 10)];
    let start = (title.as_ptr().expose_provenance() as u64).next_multiple_of(64 << 10);
    let object = 0x6F17_0003_usize;
    crate::memory::table::register(start, 64 << 10, object);
    FED_TESTED.set(Some(true));
    let mut found = Found::default();
    let before = crate::memory::table::finds_tested();
    let plain = found.find(host, start + 0x40, 0x40);
    let plain_asked = crate::memory::table::finds_tested() - before;
    found.clear();
    crate::memory::table::unregister(start, object);
    FED_TESTED.set(None);
    TESTED.set(false);
    assert_eq!(asked, [0, 4]);
    assert_eq!(plain_asked, 1);
    assert!(plain.is_some_and(|copy| !copy.is_fed()));
}
