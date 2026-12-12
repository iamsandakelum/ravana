//! The tables a list reads through lists: a list made for records the list
//! made one for at another place is told apart, and a reset forgets the
//! places.

use super::Listed;
use crate::draw::tables::FreshKey;

/// The key of a table of four records hashing to `hash` at `handle`.
const fn key(handle: u64, hash: u64) -> FreshKey {
    FreshKey {
        handle,
        count: 4,
        hash,
        written: 0,
    }
}

/// A list made for the same records at another place counts as made
/// elsewhere; one at the same place or for other records does not; a reset
/// forgets the places.
#[test]
fn lists_made_elsewhere_are_told() {
    let mut listed = Listed::default();
    let first = listed.made_elsewhere(&key(0x100, 7));
    let moved = listed.made_elsewhere(&key(0x200, 7));
    let again = listed.made_elsewhere(&key(0x200, 7));
    let other = listed.made_elsewhere(&key(0x300, 8));
    listed.reset();
    let after_reset = listed.made_elsewhere(&key(0x100, 7));
    assert_eq!(
        (first, moved, again, other, after_reset),
        (false, true, false, false, false)
    );
}
