//! The alias pool as the card's, with reservations of the tests' own far
//! from any other test's: the pool found by its reservation, and a buffer
//! in it given the card's own copy, which lists ask nothing of; and the
//! title memory copies stand for counted each byte once.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use super::{COUNTS, READ, TESTED, in_pool, note_read};
use crate::memory::taken::Reader;

/// The alias pool's flags and protection.
const POOL: (u64, u32) = (0x23, 0x2404);

/// A range lies in the pool when one reservation of the pool's flags and
/// protection holds all of it; the streaming pager's pool, the
/// write-combined heap, a range crossing out of the pool and memory no
/// reservation holds are not the pool.
#[test]
fn the_pool_is_found_by_its_reservation() {
    let base = 0x7B_0000_0000_usize;
    ravana_watch::notices::reserved(base, 1 << 20, POOL);
    ravana_watch::notices::reserved(base + (2 << 20), 1 << 20, (0x23, 0x2004));
    ravana_watch::notices::reserved(base + (4 << 20), 1 << 20, (0x283, 0x2404));
    let at = u64::try_from(base).unwrap();
    assert!(in_pool(at, 0x1000));
    assert!(in_pool(at + 0xF_F000, 0x1000));
    assert!(!in_pool(at + 0xF_F000, 0x2000));
    assert!(!in_pool(at + (2 << 20), 0x1000));
    assert!(!in_pool(at + (4 << 20), 0x1000));
    assert!(!in_pool(at + (6 << 20), 0x1000));
}

/// On the card: a buffer the game made in the pool is given a copy in the
/// card's memory alone, which a list neither refreshes nor declares
/// written; a read of the pool's title memory is counted once a copy
/// stands.
#[test]
fn pool_buffers_are_the_cards() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    TESTED.set(true);
    let Some(host) = crate::host::host() else {
        return;
    };
    let base = 0x7B_4000_0000_usize;
    ravana_watch::notices::reserved(base, 16 << 20, POOL);
    let at = u64::try_from(base).unwrap();
    crate::memory::table::register(at + 0x1_0000, 0x2_0000, 0x7B40);
    let copy = crate::memory::table::find(host, at + 0x1_0100, 0x40).unwrap();
    assert!(copy.is_fed() && copy.object().is_none());
    assert_eq!(copy.range(), (at + 0x1_0000, 0x2_0000));
    let again = crate::memory::table::find(host, at + 0x2_0000, 0x10).unwrap();
    assert!(std::sync::Arc::ptr_eq(&copy, &again));
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    list.refresh(&copy, at + 0x1_0000, 0x100);
    list.declare_written(&copy, at + 0x1_0000, 0x100);
    assert!(list.steps().is_empty() && list.declared().is_empty());
    assert!(list.read_back().is_empty());
    list.recycle();
    let fills = COUNTS[READ + Reader::Fill as usize].load(Ordering::Relaxed);
    note_read(Reader::Fill, at + 0x1_0000, 8);
    note_read(Reader::Fill, at + (32 << 20), 8);
    assert_eq!(
        COUNTS[READ + Reader::Fill as usize].load(Ordering::Relaxed),
        fills + 1
    );
    crate::memory::table::unregister(at + 0x1_0000, 0x7B40);
}

/// Ranges cover each byte once whatever their order: ranges apart add up,
/// a range inside another adds nothing, and overlapping ones add what lies
/// past the reach before them.
#[test]
fn ranges_cover_each_byte_once() {
    assert_eq!(super::covered(&mut []), 0);
    assert_eq!(super::covered(&mut [(0x100, 0x200), (0x300, 0x380)]), 0x180);
    assert_eq!(super::covered(&mut [(0x100, 0x400), (0x200, 0x300)]), 0x300);
    assert_eq!(
        super::covered(&mut [(0x200, 0x500), (0x100, 0x300), (0x480, 0x600)]),
        0x500
    );
}
