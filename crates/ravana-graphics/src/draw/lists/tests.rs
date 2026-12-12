//! The tables a list reads through lists: a list made for records the list
//! made one for at another place is told apart, and a reset forgets the
//! places; with `RAVANA_LISTS_BY_RECORDS`, a list stands at its place only
//! while the moves it was made at stand, and is found by its records
//! elsewhere only where it names no slot by its place, its keys are the
//! same whole and its moves stand, the latest such list made for them first.

use std::sync::Arc;

use super::{Listed, Moves, RecordsKey, Standing, Stood};
use crate::draw::tables::{Covered, FreshKey, ReadyAt};

/// The key of a table of four records hashing to `hash` at `handle`.
const fn key(handle: u64, hash: u64) -> FreshKey {
    FreshKey {
        handle,
        count: 4,
        hash,
        written: 0,
    }
}

/// The key of the records of a table of four hashing to `hash`, of the card
/// heap at 0x1000.
const fn records(hash: u64) -> RecordsKey {
    RecordsKey {
        heap: 0x1000,
        count: 4,
        hash,
        written: 0,
    }
}

/// The moves at `answers` answers and `ended` views ended.
const fn moves(answers: u64, ended: u64) -> Moves {
    Moves { answers, ended }
}

/// What a list stands on: the moves `at`, whether it names a texture's view
/// and, for one found by its records, those and their keys.
fn stood(at: Moves, textures: bool, records: Option<(RecordsKey, &[u64])>) -> Stood {
    Stood {
        at,
        textures,
        records: records.map(|(records, keys)| (records, Box::from(keys))),
    }
}

/// Four words starting at `first`.
fn words(first: u32) -> Arc<[u32]> {
    Arc::from([first, first + 1, first + 2, first + 3].as_slice())
}

/// The words of a standing list and whether it names a texture's view,
/// none for any other answer.
fn standing_words(standing: Standing) -> Option<(Arc<[u32]>, bool)> {
    match standing {
        Standing::Stands(words, _, textures) => Some((words, textures)),
        Standing::Moved | Standing::Absent => None,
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

/// A list stands at its place at the moves it was made at, telling whether
/// it names a texture's view, not once the answers or the ended views
/// moved, and one made with no moves never stands; a place with none has
/// none.
#[test]
fn lists_stand_at_their_place_while_their_moves_stand() {
    let mut listed = Listed::default();
    listed.insert(
        key(0x100, 7),
        words(10),
        Some(stood(moves(3, 5), true, None)),
    );
    listed.insert(key(0x200, 8), words(20), None);
    let standing = standing_words(listed.standing(&key(0x100, 7), moves(3, 5)));
    let answers_moved = listed.standing(&key(0x100, 7), moves(4, 5));
    let views_ended = listed.standing(&key(0x100, 7), moves(3, 6));
    let unstamped = listed.standing(&key(0x200, 8), moves(3, 5));
    let absent = listed.standing(&key(0x300, 7), moves(3, 5));
    let (standing, textures) = standing.unwrap();
    assert_eq!((&*standing, textures), (&*words(10), true));
    assert!(matches!(answers_moved, Standing::Moved));
    assert!(matches!(views_ended, Standing::Moved));
    assert!(matches!(unstamped, Standing::Moved));
    assert!(matches!(absent, Standing::Absent));
}

/// A list kept by its records is found elsewhere with the key it was made
/// under and its readying, while its moves stand and for the same keys
/// whole, not for keys that differ under the same hash; a list naming a slot
/// by its place, kept with no records, leaves the latest kept one to be
/// found; a later one kept for the same records is found instead, telling
/// it names a texture's view; a reset forgets them.
#[test]
fn lists_are_found_by_their_records_while_they_stand() {
    let mut listed = Listed::default();
    let keys = [1_u64, 2, 0, 4];
    let at = moves(3, 5);
    let made = key(0x100, 7);
    listed.insert(
        made,
        words(10),
        Some(stood(at, false, Some((records(7), &keys)))),
    );
    let ready = ReadyAt {
        stamp: [1, 2, 3, 4, 5],
        stores: false,
        textures: false,
        objects: false,
        entries: Covered::default(),
    };
    listed.readied(&made, ready);
    let found = listed.by_records(&records(7), &keys, at);
    let other_keys = listed.by_records(&records(7), &[1, 2, 0, 5], at);
    let answers_moved = listed.by_records(&records(7), &keys, moves(4, 5));
    let views_ended = listed.by_records(&records(7), &keys, moves(3, 6));
    let other_records = listed.by_records(&records(8), &keys, at);
    listed.insert(key(0x200, 7), words(20), Some(stood(at, false, None)));
    let after_placed = listed
        .by_records(&records(7), &keys, at)
        .map(|found| found.0);
    listed.insert(
        key(0x300, 7),
        words(30),
        Some(stood(at, true, Some((records(7), &keys)))),
    );
    let latest = listed
        .by_records(&records(7), &keys, at)
        .map(|found| (found.0, found.3));
    listed.reset();
    let after_reset = listed.by_records(&records(7), &keys, at);
    let (found_as, found_words, found_ready, textures) = found.unwrap();
    assert_eq!(found_as, made);
    assert_eq!(&*found_words, &*words(10));
    assert_eq!((found_ready, textures), (Some(ready), false));
    assert!(other_keys.is_none() && answers_moved.is_none() && views_ended.is_none());
    assert!(other_records.is_none());
    assert_eq!(after_placed, Some(made));
    assert_eq!(latest, Some((key(0x300, 7), true)));
    assert!(after_reset.is_none());
}
