//! A list's pieces of card memory for fills after its own writes, kept by
//! the bytes filled until the list writes them again.

use super::Pieces;

/// A write forgets the pieces holding any of its bytes and keeps the rest,
/// a title copy at submission forgets them all, and either asks the next
/// copy to wait for what came before it.
#[test]
fn writes_forget_the_pieces_they_meet() {
    let mut pieces = Pieces::default();
    for (from, gpu) in [(0x1000, 0xA000), (0x1100, 0xB000), (0x2000, 0xC000)] {
        pieces.taken.insert((from, 0x100), gpu);
    }
    pieces.waited = Some(pieces.writes);
    pieces.written(0x10F0, 0x1110);
    assert_eq!(pieces.taken(0x1000, 0x100), None);
    assert_eq!(pieces.taken(0x1100, 0x100), None);
    assert_eq!(pieces.taken(0x2000, 0x100), Some(0xC000));
    assert_ne!(pieces.waited, Some(pieces.writes));
    pieces.written(0x2100, 0x2200);
    assert_eq!(pieces.taken(0x2000, 0x100), Some(0xC000));
    assert_eq!(pieces.taken(0x2000, 0x80), None);
    pieces.waited = Some(pieces.writes);
    pieces.forget();
    assert_eq!(pieces.taken(0x2000, 0x100), None);
    assert_ne!(pieces.waited, Some(pieces.writes));
}
