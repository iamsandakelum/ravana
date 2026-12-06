//! The choice of what goes to the card, on items of our own.

use super::{Item, Kind, choose, choose_each, groups};

/// An item of `kind` reading `bytes` from `read` and writing them at
/// `write`, none for no write, stopped by flights when `asked`.
const fn item(kind: Kind, read: u64, write: Option<u64>, bytes: u64, asked: bool) -> Item {
    let write = match write {
        Some(at) => (at, at + bytes),
        None => (0, 0),
    };
    Item {
        kind,
        read: (read, read + bytes),
        write,
        asked,
    }
}

/// A fill table slots alone read.
const fn slot_fill(read: u64, bytes: u64, asked: bool) -> Item {
    item(Kind::SlotFill, read, None, bytes, asked)
}

/// A title copy the processor does.
const fn title_copy(read: u64, write: u64, bytes: u64, asked: bool) -> Item {
    item(Kind::TitleCopy, read, Some(write), bytes, asked)
}

/// Only what flights stop goes when nothing clashes; a title copy goes
/// only with copies on.
#[test]
fn only_what_flights_stop_goes() {
    let fills = [
        slot_fill(0x1000, 0x100, true),
        slot_fill(0x2000, 0x100, false),
    ];
    assert_eq!(choose(&fills, false), Ok(vec![(0, 0)]));
    let copy = [title_copy(0x1000, 0x5000, 0x40, true)];
    assert_eq!(choose(&copy, true), Ok(vec![(0, 0)]));
    assert!(choose(&copy, false).is_err());
}

/// What clashes with what goes is drawn in a level later: a fill reading a
/// copy's destination, and a copy writing what a fill reads; a fill apart
/// from both stays.
#[test]
fn clashing_items_are_drawn_in_a_level_later() {
    let behind = [
        title_copy(0x1000, 0x5000, 0x100, true),
        slot_fill(0x5080, 0x100, false),
        slot_fill(0x9000, 0x100, false),
    ];
    assert_eq!(choose(&behind, true), Ok(vec![(0, 0), (1, 1)]));
    let over = [
        slot_fill(0x5000, 0x100, true),
        title_copy(0x8000, 0x5000, 0x40, false),
    ];
    assert_eq!(choose(&over, true), Ok(vec![(0, 0), (1, 1)]));
}

/// Refused: vertices expanded that flights stop, a copy onto itself, a fill
/// more than table slots read, and vertices expanded after a copy that goes
/// and writes what they read; expanded before it, they stay.
#[test]
fn what_cannot_go_is_refused() {
    let stopped = item(Kind::Expansion, 0x5000, None, 0x100, true);
    assert!(choose(&[stopped], true).is_err());
    assert!(choose(&[title_copy(0x1000, 0x1010, 0x100, true)], true).is_err());
    let shared = item(Kind::SharedFill, 0x1000, None, 0x100, true);
    assert!(choose(&[shared], true).is_err());
    let expanded = item(Kind::Expansion, 0x5000, None, 0x10, false);
    let copy = title_copy(0x1000, 0x5000, 0x100, true);
    assert!(choose(&[copy, expanded], true).is_err());
    assert_eq!(choose(&[expanded, copy], true), Ok(vec![(1, 0)]));
}

/// A title copy at its place in a list refuses the submission when a fill
/// that goes reads its destination, and not when it lies apart.
#[test]
fn a_copy_in_a_list_in_the_way_is_refused() {
    let fill = slot_fill(0x1000, 0x100, true);
    let onto = item(Kind::CopyInList, 0x7000, Some(0x1000), 0x100, false);
    assert!(choose(&[onto, fill], true).is_err());
    let apart = item(Kind::CopyInList, 0x7000, Some(0x3000), 0x100, false);
    assert_eq!(choose(&[apart, fill], true), Ok(vec![(1, 0)]));
}

/// Items that clash through a chain are one group, a copy writing what a
/// fill reads joining the copy writing what that copy reads; fills that
/// only read the same bytes are apart, and so is an item clashing with
/// nothing.
#[test]
fn clashing_items_form_groups() {
    let items = [
        slot_fill(0x5000, 0x100, true),
        slot_fill(0x5000, 0x100, false),
        title_copy(0x1000, 0x5080, 0x40, false),
        title_copy(0x9000, 0x1000, 0x40, false),
        slot_fill(0xA000, 0x100, false),
    ];
    let roots = groups(&items);
    assert_eq!(roots[0], roots[2]);
    assert_eq!(roots[1], roots[2]);
    assert_eq!(roots[3], roots[2]);
    assert_ne!(roots[4], roots[0]);
    let reads = [
        slot_fill(0x5000, 0x100, true),
        slot_fill(0x5000, 0x100, true),
    ];
    let roots = groups(&reads);
    assert_ne!(roots[0], roots[1]);
}

/// A write meeting reads that opened before it joins all of them, and a
/// read opening under an open write joins it, whichever opened first at
/// the same start.
#[test]
fn groups_join_across_open_ranges() {
    let items = [
        slot_fill(0x1000, 0x1000, false),
        slot_fill(0x1800, 0x1000, false),
        title_copy(0x8000, 0x1C00, 0x100, false),
        slot_fill(0x1C80, 0x10, false),
    ];
    let roots = groups(&items);
    assert!(roots.iter().all(|&root| root == roots[0]), "{roots:?}");
}

/// When the whole submission can go, choosing group by group chooses the
/// same and leaves nothing.
#[test]
fn each_takes_the_whole_when_it_can() {
    let behind = [
        title_copy(0x1000, 0x5000, 0x100, true),
        slot_fill(0x5080, 0x100, false),
        slot_fill(0x9000, 0x100, false),
    ];
    assert_eq!(choose_each(&behind, true), Ok((vec![(0, 0), (1, 1)], 0)));
}

/// Where the whole is refused, a group that can go goes and one that
/// cannot stays whole: a fill flights stop goes while a fill more than
/// table slots read, which flights stop too, stays with its group, and a
/// copy that goes with a title copy at its place in its way stays with it.
#[test]
fn each_leaves_what_cannot_go() {
    let shared = item(Kind::SharedFill, 0x7000, None, 0x100, true);
    let items = [slot_fill(0x1000, 0x100, true), shared];
    assert!(choose(&items, true).is_err());
    assert_eq!(choose_each(&items, true), Ok((vec![(0, 0)], 1)));
    let in_list = item(Kind::CopyInList, 0x3000, Some(0x5000), 0x40, false);
    let items = [
        title_copy(0x1000, 0x5000, 0x100, true),
        in_list,
        slot_fill(0x9000, 0x100, true),
    ];
    assert!(choose(&items, true).is_err());
    assert_eq!(choose_each(&items, true), Ok((vec![(2, 0)], 1)));
}

/// When no group flights stop can go, the submission is refused.
#[test]
fn each_refuses_when_nothing_goes() {
    let shared = item(Kind::SharedFill, 0x7000, None, 0x100, true);
    assert!(choose_each(&[shared], true).is_err());
}
