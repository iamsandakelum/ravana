//! Shelves on the card, each test with a shelf of its own: small copies
//! cut from one buffer at their steps, a piece let go cut again once the
//! card is done with it, and the buffers left with no piece let go but
//! one.

use super::{ALIGN, BLOCK, MOST, STEP, Shelf, TAIL};
use crate::memory::factory::Kind;

/// Waits up to ten seconds for `host`'s card to finish every submission
/// given a value so far, as a piece let go now rests until then.
fn card_done(host: &crate::host::Host) {
    let stamp = crate::host::numbered();
    let began = std::time::Instant::now();
    while host.finished() < stamp && began.elapsed() < std::time::Duration::from_secs(10) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Pieces of one shelf lie in one buffer at multiples of 1,536 bytes, none
/// touching another nor the buffer's last 64 KiB, their bytes rounded up
/// to 256, their card address the buffer's and their start, and 64 KiB or
/// more readable from any of their bytes; nothing and more than 512 KiB
/// are not cut.
#[test]
fn small_copies_share_a_buffer() {
    static SHELF: Shelf = Shelf::new(Kind::Unordered);
    let Some(host) = crate::host::host() else {
        return;
    };
    let (first, zeroed) = SHELF.cut(host, 100).unwrap();
    assert!(zeroed);
    let (second, zeroed) = SHELF.cut(host, 3000).unwrap();
    assert!(zeroed);
    assert_eq!(first.resource, second.resource);
    assert_eq!((first.size, second.size), (STEP, 3072));
    let base = unsafe { first.resource.GetGPUVirtualAddress() };
    for piece in [&first, &second] {
        assert!(piece.at.is_multiple_of(ALIGN), "{}", piece.at);
        assert_eq!(piece.gpu, base + piece.at);
        assert_eq!(piece.cpu, 0);
        assert!(piece.at + piece.size <= BLOCK - TAIL);
        let last = piece.gpu + piece.size - 4;
        assert!(piece.room_from(last).unwrap() >= 64 << 10);
        assert_eq!(piece.room_from(piece.gpu - 1), None);
    }
    assert!(first.at + first.size <= second.at || second.at + second.size <= first.at);
    assert!(SHELF.cut(host, 0).is_none());
    assert!(SHELF.cut(host, MOST + 1).is_none());
    assert_eq!(SHELF.figures(), [1, STEP + 3072, 0]);
}

/// A piece let go rests, then is cut again at its place once the card has
/// finished every submission given a value when it went, no longer said
/// to hold zeros; the buffer, left with no piece, stays as the one kept
/// empty.
#[test]
fn a_piece_let_go_is_cut_again_once_the_card_is_done() {
    static SHELF: Shelf = Shelf::new(Kind::Unordered);
    let Some(host) = crate::host::host() else {
        return;
    };
    let (piece, zeroed) = SHELF.cut(host, 4096).unwrap();
    assert!(zeroed);
    let (resource, at) = (piece.resource.clone(), piece.at);
    let clone = piece.clone();
    drop(piece);
    assert_eq!(SHELF.figures(), [1, 4096, 0]);
    drop(clone);
    assert_eq!(SHELF.figures(), [1, 0, 4096]);
    card_done(host);
    let (again, zeroed) = SHELF.cut(host, 4096).unwrap();
    assert_eq!((&again.resource, again.at, zeroed), (&resource, at, false));
    assert_eq!(SHELF.figures(), [1, 4096, 0]);
}

/// Pieces past one buffer's room go into a second; once all are let go
/// and the card is done, the next cut lets the second go and keeps the
/// first.
#[test]
fn buffers_with_no_piece_go_but_one() {
    static SHELF: Shelf = Shelf::new(Kind::Unordered);
    let Some(host) = crate::host::host() else {
        return;
    };
    let pieces: Vec<_> = (0..12).map(|_| SHELF.cut(host, MOST).unwrap().0).collect();
    assert_eq!(SHELF.figures()[0], 2);
    assert_ne!(pieces[0].resource, pieces[11].resource);
    drop(pieces);
    card_done(host);
    let (small, _) = SHELF.cut(host, 16).unwrap();
    assert_eq!(small.at, 0);
    assert_eq!(SHELF.figures(), [1, STEP, 0]);
}

/// A shelf in the PC's memory the card reads gives pieces the processor
/// reaches at their own start.
#[test]
fn pieces_in_the_pcs_memory_are_mapped_at_their_start() {
    static SHELF: Shelf = Shelf::new(Kind::Shared);
    let Some(host) = crate::host::host() else {
        return;
    };
    let (first, _) = SHELF.cut(host, 300).unwrap();
    let (second, _) = SHELF.cut(host, 300).unwrap();
    assert_ne!(first.cpu, 0);
    assert_eq!(
        second.cpu - first.cpu,
        usize::try_from(second.at - first.at).unwrap()
    );
}
