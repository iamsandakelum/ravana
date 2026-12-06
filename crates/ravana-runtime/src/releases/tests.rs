//! The pager's release statements read as the registry hears them, with
//! values of their own.

use super::{physical_chunks, window_b};

/// A resource map of two virtual chunks and two physical ones gives the
/// physical ones, its destinations and sizes, and a map of none gives none.
#[test]
fn maps_give_their_physical_chunks() {
    let mut map = [0_u8; 16 + 24 * 4];
    map[0] = 2;
    map[1] = 2;
    for (index, (destination, size)) in [
        (0x1000_u64, 0x10_u64),
        (0x2000, 0x20),
        (0x3000, 0x30),
        (0x4000, 0x40),
    ]
    .into_iter()
    .enumerate()
    {
        let at = 16 + 24 * index;
        map[at + 8..at + 16].copy_from_slice(&destination.to_le_bytes());
        map[at + 16..at + 24].copy_from_slice(&size.to_le_bytes());
    }
    let address = map.as_ptr().expose_provenance() as u64;
    assert_eq!(physical_chunks(address), [(0x3000, 0x30), (0x4000, 0x40)]);
    let empty = [0_u8; 16];
    assert_eq!(
        physical_chunks(empty.as_ptr().expose_provenance() as u64),
        []
    );
    assert_eq!(physical_chunks(0), []);
}

/// Before the pager made its windows an address stays as it is.
#[test]
fn addresses_stay_without_windows() {
    assert_eq!(window_b(0x1234_5000), 0x1234_5000);
}
