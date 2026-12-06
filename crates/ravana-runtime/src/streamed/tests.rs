//! A placement's map read and told to the streamed chunks' finals, and a
//! release told after it, with a map and addresses of the test's own.

use std::sync::atomic::Ordering;

use ravana_graphics::memory::finals::{self, Class};

use super::{TELLING, placed_map, released};

/// The first address the test's chunks name.
const BASE: u64 = 0xD9_0000_0000;

/// A map of one virtual chunk and two physical ones: the physical ones are
/// final once its placement is told, at their addresses while the pager
/// has made no windows, and the one given back is final no more.
#[test]
fn a_placement_makes_its_physical_chunks_final() {
    let mut map = [0_u8; 16 + 24 * 3];
    map[0] = 1;
    map[1] = 2;
    for (index, (destination, size)) in [
        (BASE + 0x10_0000, 0x1000_u64),
        (BASE, 0x2_0000),
        (BASE + 0x4_0000, 0x1_0000),
    ]
    .into_iter()
    .enumerate()
    {
        let at = 16 + 24 * index;
        map[at + 8..at + 16].copy_from_slice(&destination.to_le_bytes());
        map[at + 16..at + 24].copy_from_slice(&size.to_le_bytes());
    }
    TELLING.store(true, Ordering::Release);
    placed_map(map.as_ptr().expose_provenance());
    let at = |address: u64| usize::try_from(address).unwrap();
    assert!(finals::in_class(Class::Streamed, at(BASE)));
    assert!(finals::in_class(Class::Streamed, at(BASE + 0x4_FFFF)));
    assert!(!finals::in_class(Class::Streamed, at(BASE + 0x10_0000)));
    released(BASE, 0x2_0000);
    assert!(!finals::in_class(Class::Streamed, at(BASE)));
    assert!(finals::in_class(Class::Streamed, at(BASE + 0x4_0000)));
    released(BASE + 0x4_0000, 0x1_0000);
}
