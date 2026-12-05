//! Spec 03's steps on the card, planned with values of our own.

use super::{Does, plan};

/// A title copy of `length` bytes from `from` to `to`.
const fn copy(to: u64, from: u64, length: u64, asked: bool) -> Does {
    Does::Copy {
        to,
        from,
        length,
        asked,
    }
}

/// A fill of `length` bytes from `from` that table slots alone read.
const fn fill(from: u64, length: u64, asked: bool) -> Does {
    Does::Fill {
        from,
        length,
        asked,
        slots: true,
    }
}

/// Fills flights stop go to the card, others stay; a copy is refused with
/// copies off and taken with them on.
#[test]
fn what_flights_stop_goes_to_the_card() {
    let does = [fill(0x1000, 256, true), fill(0x2000, 256, false)];
    assert_eq!(plan(&does, false), Ok(vec![(0, 0)]));
    let does = [copy(0x5000, 0x1000, 64, true)];
    assert!(plan(&does, false).is_err());
    assert_eq!(plan(&does, true), Ok(vec![(0, 0)]));
}

/// A fill reading what a copy done on the card writes goes a level after
/// it, and a copy writing what a fill on the card reads is taken along a
/// level after that fill.
#[test]
fn steps_in_the_way_are_taken_along_in_levels() {
    let does = [
        copy(0x5000, 0x1000, 0x100, true),
        fill(0x5080, 0x100, false),
        fill(0x9000, 0x100, false),
    ];
    assert_eq!(plan(&does, true), Ok(vec![(0, 0), (1, 1)]));
    let does = [fill(0x5000, 0x100, true), copy(0x5000, 0x8000, 0x40, false)];
    assert_eq!(plan(&does, true), Ok(vec![(0, 0), (1, 1)]));
}

/// Refused: vertices expanded flights stop, a copy onto itself, a fill read
/// by more than table slots, and vertices expanded behind a copy on the
/// card that read its destination; vertices expanded before it are not.
#[test]
fn what_cannot_go_to_the_card_is_refused() {
    let expanded = Does::Read {
        from: 0x5000,
        to: 0x5100,
        asked: true,
    };
    assert!(plan(&[expanded], true).is_err());
    assert!(plan(&[copy(0x1010, 0x1000, 0x100, true)], true).is_err());
    let shared = Does::Fill {
        from: 0x1000,
        length: 256,
        asked: true,
        slots: false,
    };
    assert!(plan(&[shared], true).is_err());
    let read = Does::Read {
        from: 0x5000,
        to: 0x5010,
        asked: false,
    };
    assert!(plan(&[copy(0x5000, 0x1000, 0x100, true), read], true).is_err());
    assert_eq!(
        plan(&[read, copy(0x5000, 0x1000, 0x100, true)], true),
        Ok(vec![(1, 0)])
    );
}

/// A title copy at its place in a list whose destination a fill on the
/// card reads refuses the submission; one apart from it does not.
#[test]
fn copies_at_their_place_in_the_way_are_refused() {
    let placed = Does::Placed {
        to: 0x1000,
        from: 0x7000,
        length: 0x100,
    };
    assert!(plan(&[placed, fill(0x1000, 256, true)], true).is_err());
    let apart = Does::Placed {
        to: 0x3000,
        from: 0x7000,
        length: 0x100,
    };
    assert_eq!(
        plan(&[apart, fill(0x1000, 256, true)], true),
        Ok(vec![(1, 0)])
    );
}
