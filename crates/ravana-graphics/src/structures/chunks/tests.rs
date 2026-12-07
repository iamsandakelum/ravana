//! The chunks of structure work as a loss's report tells them: their
//! event's text, their items, the number an event's text names, the item
//! the card stopped at, and the manifest and the last chunks recorded.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use super::{
    Chunk, Item, KEPT, Kind, NEXT, RING, TOLD, item_text, keep, lines_of, number_of, text, told,
    told_of,
};

/// A bottom-level item at `destination` of `triangles` triangles in two
/// geometries with 4 KiB of scratch, an update from itself when `update`.
fn bottom(destination: u64, triangles: u64, update: bool) -> Item {
    Item {
        destination,
        source: if update { destination } else { 0 },
        update,
        count: triangles,
        geometries: 2,
        flags: 0x4,
        scratch: 4096,
    }
}

/// A chunk numbered `number` of `items` of bottom levels, second of three,
/// on host list 7, recorded `before` ago from `now`.
fn chunk(number: u64, items: Vec<Item>, now: Instant, before: Duration) -> Chunk {
    Chunk {
        number,
        list: 7,
        kind: Kind::Bottoms,
        place: (2, 3),
        items,
        at: now.checked_sub(before).unwrap_or(now),
    }
}

/// A chunk's text names its number, kind and place, its items and
/// updates, their triangles, geometries and scratch, and its first and
/// last title addresses; one of no items says so with no addresses.
#[test]
fn a_chunk_is_named_by_what_it_holds() {
    let items = [bottom(0x1000, 300, false), bottom(0x2000, 12, true)];
    assert_eq!(
        text(41, Kind::Bottoms, (2, 3), &items),
        "structures chunk 41: bottom levels 2 of 3, 2 items (1 updates), 312 triangles in 4 geometries, 8 KiB scratch, first 0x1000, last 0x2000"
    );
    assert_eq!(
        text(42, Kind::Passes, (1, 1), &[]),
        "structures chunk 42: passes 1 of 1, 0 items, 0 threads"
    );
}

/// An item is told by its kind, its addresses, what it counts, its flags
/// and its scratch.
#[test]
fn items_are_told_by_what_they_build() {
    assert_eq!(
        item_text(Kind::Bottoms, 4, &bottom(0x1000, 300, true)),
        "item 5 a bottom-level update of 0x1000 from 0x1000, 300 triangles in 2 geometries, flags 0x4, 4 KiB scratch"
    );
    let copy = Item {
        destination: 0x3000,
        source: 0x1000,
        count: 65_536,
        ..Item::default()
    };
    assert_eq!(
        item_text(Kind::Copies, 0, &copy),
        "item 1 a copy of 0x3000 from 0x1000, 65536 bytes"
    );
}

/// A chunk's text gives its number back; other text, a marked number's
/// among it, gives none.
#[test]
fn an_events_text_names_its_chunk() {
    let said = text(99, Kind::Tops, (1, 1), &[bottom(0x10, 3, false)]);
    assert_eq!(number_of(&said), Some(99));
    assert_eq!(number_of("op 1234"), None);
    assert_eq!(number_of("structures chunk x: none"), None);
}

/// The context of a stop inside a kept chunk is told with its list and the
/// first item not done, as the builds the records count finished since
/// the event say, a barrier among them not counted; with all done it says
/// so; a chunk of passes counts its dispatches; a chunk no longer kept is
/// told by its text.
#[test]
fn the_item_stopped_at_is_named() {
    let items = vec![bottom(0xA000, 30, false), bottom(0xB000, 60, true)];
    let said = text(17, Kind::Bottoms, (2, 3), &items);
    let ring = VecDeque::from([chunk(17, items, Instant::now(), Duration::ZERO)]);
    let first = told_of(Some(&ring), &said, Some(&[15, 31])).unwrap();
    assert!(
        first.ends_with("on host list 7; the first item not done: item 2 a bottom-level update of 0xb000 from 0xb000, 60 triangles in 2 geometries, flags 0x4, 4 KiB scratch"),
        "{first}"
    );
    let all = told_of(Some(&ring), &said, Some(&[31, 31])).unwrap();
    assert!(all.ends_with("; every item done"), "{all}");
    let closed = told_of(Some(&ring), &said, None).unwrap();
    assert!(closed.ends_with("on host list 7"), "{closed}");
    let passes = vec![Item::default(), Item::default()];
    let passes_said = text(18, Kind::Passes, (1, 1), &passes);
    let mut passes_chunk = chunk(18, passes, Instant::now(), Duration::ZERO);
    passes_chunk.kind = Kind::Passes;
    let ring = VecDeque::from([passes_chunk]);
    let pass = told_of(Some(&ring), &passes_said, Some(&[6, 31])).unwrap();
    assert!(
        pass.ends_with("the first item not done: item 2 a pass of 0x0, 0 threads"),
        "{pass}"
    );
    assert_eq!(told("op 12", Some(&[])), None);
    let gone = text(u64::MAX, Kind::Bottoms, (1, 1), &[]);
    let unkept = told(&gone, Some(&[])).unwrap();
    assert!(
        unkept.ends_with("(its manifest no longer kept)"),
        "{unkept}"
    );
}

/// The report gives the named chunk item by item, then the last chunks
/// recorded, oldest first, each with how long before and its list, no more
/// than it tells.
#[test]
fn the_report_tells_the_named_chunk_and_the_last() {
    let now = Instant::now();
    let ring: VecDeque<Chunk> = (1..=40)
        .map(|number| {
            let items = vec![bottom(number * 0x100, 3, false)];
            chunk(number, items, now, Duration::from_millis(40 - number))
        })
        .collect();
    let lines = lines_of(&ring, 5, now);
    assert!(lines[0].starts_with("the chunk the records named, item by item: structures chunk 5:"));
    assert_eq!(
        lines[1],
        "item 1 a bottom-level build of 0x500, 3 triangles in 2 geometries, flags 0x4, 4 KiB scratch"
    );
    assert_eq!(
        lines[2],
        format!("the last {TOLD} chunks of structure work recorded, oldest first:")
    );
    assert!(lines[3].starts_with("31 ms before, host list 7: structures chunk 9:"));
    assert_eq!(lines.len(), 3 + TOLD);
    assert_eq!(lines_of(&VecDeque::new(), 5, now), Vec::<String>::new());
}

/// The ring keeps no more than its count of chunks, the oldest let go.
#[test]
fn the_ring_keeps_the_newest() {
    let now = Instant::now();
    let first = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    keep(chunk(first, Vec::new(), now, Duration::ZERO));
    for _ in 0..KEPT {
        let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        keep(chunk(number, Vec::new(), now, Duration::ZERO));
    }
    let ring = RING.lock().unwrap();
    assert!(ring.len() <= KEPT);
    assert!(ring.iter().all(|kept| kept.number != first));
}
