//! The game's arena of bottom levels asked of memory given back, through
//! an arena object of the test's own laid out as the game's.

use ravana_graphics::structures::Told;
use ravana_title::hooks::{ARENA_HANDED_OUT, ARENA_OWNS};

use super::{asked, told};

/// The block the test's arena hands ranges out of: its address and bytes.
const BLOCK: (u64, u64) = (0x7000_0000, 0x1_0000);

/// The ranges the test's arena handed out, each its address and bytes, the
/// first at the block's own address.
const HANDED: [(u64, u64); 2] = [(0x7000_0000, 0x100), (0x7000_0400, 0x200)];

/// The test arena's own question: whether `memory` lies in its block.
extern "system" fn owns(_object: usize, memory: u64) -> u8 {
    u8::from((BLOCK.0..BLOCK.0 + BLOCK.1).contains(&memory))
}

/// The bytes the test's arena handed out at `memory`, 0 for none.
extern "system" fn handed_out(_object: usize, memory: u64) -> u64 {
    HANDED
        .iter()
        .find(|(at, _)| *at == memory)
        .map_or(0, |(_, bytes)| *bytes)
}

/// Asked through a pointer to an arena object whose table holds the two
/// entries at the game's places: the first range, at the block's address,
/// and another are ranges; an address of the block with nothing handed
/// out there and one outside it are none of its ranges, and so is any
/// address with no arena made; a pointer of 0, or an object whose table
/// holds no such entries, tells nothing.
#[test]
fn the_arena_tells_its_ranges_from_its_block_and_from_other_memory() {
    let mut table = [0_usize; 32];
    table[ARENA_OWNS / 8] = owns as *const () as usize;
    table[ARENA_HANDED_OUT / 8] = handed_out as *const () as usize;
    let object = [table.as_ptr().expose_provenance()];
    let pointer = [object.as_ptr().expose_provenance()];
    let at = pointer.as_ptr().expose_provenance();
    let said = [0x7000_0000, 0x7000_0400, 0x7000_0800, 0x8000_0000].map(|memory| told(at, memory));
    assert_eq!(
        said,
        [Told::Range, Told::Range, Told::Elsewhere, Told::Elsewhere]
    );
    let none = [0_usize];
    assert_eq!(
        told(none.as_ptr().expose_provenance(), 0x7000_0000),
        Told::Elsewhere
    );
    assert_eq!(told(0, 0x7000_0000), Told::Unknown);
    let empty = [0_usize; 32];
    let bare = [empty.as_ptr().expose_provenance()];
    let pointer = [bare.as_ptr().expose_provenance()];
    assert_eq!(
        told(pointer.as_ptr().expose_provenance(), 0x7000_0000),
        Told::Unknown
    );
}

/// The arena object's ranges as it tells them where the game builds a
/// structure: the bytes it handed out at each range's address, 0 inside its
/// block where it handed out none and outside its block; nothing where its
/// table holds no such entries.
#[test]
fn the_arena_tells_the_bytes_it_handed_out() {
    let mut table = [0_usize; 32];
    table[ARENA_OWNS / 8] = owns as *const () as usize;
    table[ARENA_HANDED_OUT / 8] = handed_out as *const () as usize;
    let object = [table.as_ptr().expose_provenance()];
    let at = object.as_ptr().expose_provenance();
    let said = [0x7000_0000, 0x7000_0400, 0x7000_0800, 0x8000_0000].map(|memory| asked(at, memory));
    assert_eq!(said, [Some(0x100), Some(0x200), Some(0), Some(0)]);
    let empty = [0_usize; 32];
    let bare = [empty.as_ptr().expose_provenance()];
    assert_eq!(asked(bare.as_ptr().expose_provenance(), 0x7000_0000), None);
}
