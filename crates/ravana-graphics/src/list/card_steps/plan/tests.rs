//! The choice of what goes to the card, on items of our own.

use super::{
    COPY_IN_THE_WAY, Item, Kind, Refused, choose, choose_each, groups, read_behind_copies,
    reads_behind_copy,
};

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
    assert_eq!(choose(&fills, false, false), Ok(vec![(0, 0)]));
    let copy = [title_copy(0x1000, 0x5000, 0x40, true)];
    assert_eq!(choose(&copy, true, false), Ok(vec![(0, 0)]));
    assert!(choose(&copy, false, false).is_err());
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
    assert_eq!(choose(&behind, true, false), Ok(vec![(0, 0), (1, 1)]));
    let over = [
        slot_fill(0x5000, 0x100, true),
        title_copy(0x8000, 0x5000, 0x40, false),
    ];
    assert_eq!(choose(&over, true, false), Ok(vec![(0, 0), (1, 1)]));
}

/// Refused: vertices expanded that flights stop, a copy onto itself, a fill
/// more than table slots read, and vertices expanded after a copy that goes
/// and writes what they read; expanded before it, they stay.
#[test]
fn what_cannot_go_is_refused() {
    let stopped = item(Kind::Expansion, 0x5000, None, 0x100, true);
    assert!(choose(&[stopped], true, false).is_err());
    assert!(choose(&[title_copy(0x1000, 0x1010, 0x100, true)], true, false).is_err());
    let shared = item(Kind::SharedFill, 0x1000, None, 0x100, true);
    assert!(choose(&[shared], true, false).is_err());
    let expanded = item(Kind::Expansion, 0x5000, None, 0x10, false);
    let copy = title_copy(0x1000, 0x5000, 0x100, true);
    assert!(choose(&[copy, expanded], true, false).is_err());
    assert_eq!(choose(&[expanded, copy], true, false), Ok(vec![(1, 0)]));
}

/// A title copy at its place in a list refuses the submission when a fill
/// that goes reads its destination, and not when it lies apart.
#[test]
fn a_copy_in_a_list_in_the_way_is_refused() {
    let fill = slot_fill(0x1000, 0x100, true);
    let onto = item(Kind::CopyInList, 0x7000, Some(0x1000), 0x100, false);
    assert!(choose(&[onto, fill], true, false).is_err());
    let apart = item(Kind::CopyInList, 0x7000, Some(0x3000), 0x100, false);
    assert_eq!(choose(&[apart, fill], true, false), Ok(vec![(1, 0)]));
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
    assert_eq!(
        choose_each(&behind, true, false),
        Ok((vec![(0, 0), (1, 1)], 0))
    );
}

/// Where the whole is refused, a group that can go goes and one that
/// cannot stays whole: a fill flights stop goes while a fill more than
/// table slots read, which flights stop too, stays with its group, and a
/// copy that goes with a title copy at its place in its way stays with it.
#[test]
fn each_leaves_what_cannot_go() {
    let shared = item(Kind::SharedFill, 0x7000, None, 0x100, true);
    let items = [slot_fill(0x1000, 0x100, true), shared];
    assert!(choose(&items, true, false).is_err());
    assert_eq!(choose_each(&items, true, false), Ok((vec![(0, 0)], 1)));
    let in_list = item(Kind::CopyInList, 0x3000, Some(0x5000), 0x40, false);
    let items = [
        title_copy(0x1000, 0x5000, 0x100, true),
        in_list,
        slot_fill(0x9000, 0x100, true),
    ];
    assert!(choose(&items, true, false).is_err());
    assert_eq!(choose_each(&items, true, false), Ok((vec![(2, 0)], 1)));
}

/// When no group flights stop can go, the submission is refused.
#[test]
fn each_refuses_when_nothing_goes() {
    let shared = item(Kind::SharedFill, 0x7000, None, 0x100, true);
    assert!(choose_each(&[shared], true, false).is_err());
}

/// A title copy at its place in a list, from `read` to `write`.
const fn copy_in_list(read: u64, write: u64, bytes: u64) -> Item {
    item(Kind::CopyInList, read, Some(write), bytes, false)
}

/// In order, a title copy at its place refuses a submission only for an
/// item going to the card behind it that meets it, named with it: a fill
/// reading its destination before it goes, one after it refuses; without
/// order both refuse.
#[test]
fn copies_in_lists_are_in_the_way_of_what_stands_behind() {
    let before = [
        slot_fill(0x5000, 0x40, true),
        copy_in_list(0x1000, 0x5000, 0x100),
    ];
    assert_eq!(choose(&before, true, true), Ok(vec![(0, 0)]));
    let refused = Refused {
        why: COPY_IN_THE_WAY,
        clash: Some((1, 0)),
    };
    assert_eq!(choose(&before, true, false), Err(refused));
    let behind = [
        copy_in_list(0x1000, 0x5000, 0x100),
        slot_fill(0x5000, 0x40, true),
    ];
    let refused = Refused {
        why: COPY_IN_THE_WAY,
        clash: Some((0, 1)),
    };
    assert_eq!(choose(&behind, true, true), Err(refused));
}

/// A fill behind a title copy at its place reading only bytes the copy
/// writes, which flights stop, reads them where the copy takes them from,
/// back through a copy of a copy; one reading past the copy's bytes, one
/// with a title copy the processor does writing them between, and one
/// that need not go stay as they were.
#[test]
fn fills_behind_copies_read_their_sources() {
    let none = |_: (u64, u64)| false;
    let mut items = [
        copy_in_list(0x1000, 0x5000, 0x100),
        copy_in_list(0x5000, 0x9000, 0x100),
        slot_fill(0x9040, 0x40, true),
        slot_fill(0x90F0, 0x40, true),
    ];
    assert_eq!(read_behind_copies(&mut items, none), 1);
    assert_eq!(items[2].read, (0x1040, 0x1080));
    assert_eq!(items[3].read, (0x90F0, 0x9130));
    let mut between = [
        copy_in_list(0x1000, 0x5000, 0x100),
        title_copy(0x7000, 0x5000, 0x40, false),
        slot_fill(0x5000, 0x40, true),
    ];
    assert_eq!(read_behind_copies(&mut between, none), 0);
    let mut idle = [
        copy_in_list(0x1000, 0x5000, 0x100),
        slot_fill(0x5000, 0x40, false),
    ];
    assert_eq!(read_behind_copies(&mut idle, none), 0);
    let flown = |range: (u64, u64)| range.0 < 0x1100 && 0x1000 < range.1;
    assert_eq!(read_behind_copies(&mut idle, flown), 1);
    assert_eq!((idle[1].read, idle[1].asked), ((0x1000, 0x1040), true));
    assert_eq!(choose(&idle, true, true), Ok(vec![(1, 0)]));
}

/// Something reading the destination of a title copy at its place whose
/// source flights write would find title memory without the copy's bytes:
/// vertices expanded there are caught, and nothing is when no flight
/// writes the copy's bytes.
#[test]
fn reads_behind_copies_are_caught() {
    let flown = |range: (u64, u64)| range.0 < 0x1100 && 0x1000 < range.1;
    let items = [
        copy_in_list(0x1000, 0x5000, 0x100),
        item(Kind::Expansion, 0x5020, None, 0x20, false),
    ];
    assert!(reads_behind_copy(&items, flown));
    assert!(!reads_behind_copy(&items, |_| false));
}
