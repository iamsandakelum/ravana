//! Where a table's constant view reads its constants.

use super::{Place, place, settled};
use crate::draw::buffers::Held;

/// A copy holding a title address at card address `gpu`, its buffer ending
/// `room` bytes on.
const fn held(gpu: u64, room: u64) -> Held {
    Held {
        gpu,
        rest: room,
        room,
    }
}

/// With constants bound in place, a view whose copy puts it on 256 bytes
/// with room for the whole view is read there; one off 256 bytes, one whose
/// buffer ends before the view does and one no copy holds are filled, by
/// why; without it every view is filled.
#[test]
fn views_on_256_bytes_with_room_are_read_in_place() {
    assert_eq!(
        place(Some(held(0x1_0000, 0x1000)), 0x100, true),
        Place::InCopy(0x1_0000)
    );
    assert_eq!(
        place(Some(held(0x1_0100, 0x100)), 0x100, true),
        Place::InCopy(0x1_0100)
    );
    assert_eq!(
        place(Some(held(0x1_0010, 0x1000)), 0x100, true),
        Place::OffAlignment
    );
    assert_eq!(
        place(Some(held(0x1_0000, 0xF0)), 0x100, true),
        Place::NoRoom
    );
    assert_eq!(place(None, 0x100, true), Place::NoCopy);
    assert_eq!(
        place(Some(held(0x1_0000, 0x1000)), 0x100, false),
        Place::Off
    );
    assert_eq!(place(None, 0x100, false), Place::NoCopy);
}

/// A copy whose buffer has room past its own end is no room for a view
/// longer than the copy; a view placed in a copy stays in place only where
/// the list brings up to date that copy at the same address for all of it,
/// else it is filled as moved; any other place stands.
#[test]
fn views_stay_in_place_only_in_their_own_copy() {
    let short = Held {
        gpu: 0x1_0000,
        rest: 0x80,
        room: 0x1000,
    };
    assert_eq!(place(Some(short), 0x100, true), Place::NoRoom);
    let placed = Place::InCopy(0x1_0000);
    assert_eq!(settled(placed, Some((0x1_0000, 0x100)), 0x100), placed);
    assert_eq!(
        settled(placed, Some((0x2_0010, 0x100)), 0x100),
        Place::Moved
    );
    assert_eq!(settled(placed, Some((0x1_0000, 0x80)), 0x100), Place::Moved);
    assert_eq!(settled(placed, None, 0x100), Place::Moved);
    assert_eq!(settled(Place::NoCopy, None, 0x100), Place::NoCopy);
}
