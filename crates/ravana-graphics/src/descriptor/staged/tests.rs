//! The staged region with values of its own: a record's view made once and
//! found by every list after, while what it shows stands; a view that
//! ended waiting for every list live when it ended before its slot is
//! handed out again; the events and the idle sweep that end views; a full
//! region refusing; two lists making one record at once; the region's share
//! of a heap's scratch slots; constant views found at their address alone.

use std::sync::Arc;

use super::{Live, Region};
use crate::descriptor::pc::Held;

/// What every view the tests make shows: nothing, kept.
#[expect(
    clippy::unnecessary_wraps,
    reason = "a region's maker gives what it made, if anything"
)]
fn made(_slot: u32) -> Option<super::Made> {
    Some((None, true))
}

/// Whatever a view shows stands.
fn stands(_held: Option<&Held>, _answers: u64) -> bool {
    true
}

/// A record's view is made once, into the region's first slot, and found
/// there by a second list, with no second making.
#[test]
fn a_view_is_made_once_and_found() {
    let region = Region::new(1_000, 8);
    let (mut first, mut second) = (Live::default(), Live::default());
    let mut makings = 0;
    let one = region.take(7, (&mut first, 1, 0, 0), stands, |slot| {
        makings += 1;
        made(slot)
    });
    let again = region.take(7, (&mut second, 1, 0, 0), stands, |slot| {
        makings += 1;
        made(slot)
    });
    assert_eq!((one, again, makings), (Some(1_000), Some(1_000), 1));
    assert!(first.is_live() && second.is_live());
    assert_eq!(region.standing(), 1);
}

/// A view that ended waits, its slot taken by none, until the list that
/// named it ends; a list made live after it ended neither finds it nor
/// holds it back.
#[test]
fn an_ended_view_waits_for_the_lists_live_when_it_ended() {
    let region = Region::new(0, 1);
    let mut naming = Live::default();
    assert_eq!(
        region.take(3, (&mut naming, 1, 0, 0), stands, made),
        Some(0)
    );
    region.end_key(3);
    let mut later = Live::default();
    let while_named = region.take(4, (&mut later, 1, 0, 0), stands, made);
    naming.end();
    let after = region.take(4, (&mut later, 1, 0, 0), stands, made);
    assert_eq!((while_named, after), (None, Some(0)));
}

/// What ends a view: an event on its record, no list asking for it for
/// eight frames, and what it shows standing no more, as its answers moving
/// under it; each time the next ask makes it again. An event on what views
/// hold ends only those holding what it picks: a view showing nothing
/// stands through it.
#[test]
fn views_end_by_event_idleness_and_standing() {
    let region = Region::new(0, 16);
    let mut live = Live::default();
    let mut makings = 0;
    let mut take = |key: u64, frame: u64, standing: fn(Option<&Held>, u64) -> bool| {
        region.take(key, (&mut live, frame, 0, 0), standing, |slot| {
            makings += 1;
            made(slot)
        })
    };
    let first = take(1, 1, stands);
    region.end_key(1);
    let evented = take(1, 2, stands);
    region.end_holding(|_| true);
    let held_nothing = take(1, 3, stands);
    region.sweep_idle(3 + 9);
    let idled = take(1, 12, stands);
    let moved = take(1, 12, |_, _| false);
    assert_eq!(first, Some(0));
    assert_eq!((evented, held_nothing), (Some(1), Some(1)));
    assert!(idled.is_some() && moved.is_some() && idled != moved);
    assert_eq!(makings, 4);
}

/// A full region refuses, and a view that may not be kept gives its slot
/// back at once, as no list named it.
#[test]
fn a_full_region_refuses_and_unkept_views_give_back() {
    let region = Region::new(0, 2);
    let mut live = Live::default();
    assert_eq!(region.take(1, (&mut live, 1, 0, 0), stands, made), Some(0));
    let unkept = region.take(2, (&mut live, 1, 0, 0), stands, |_| Some((None, false)));
    assert_eq!(unkept, None);
    assert_eq!(region.take(2, (&mut live, 1, 0, 0), stands, made), Some(1));
    assert_eq!(region.take(3, (&mut live, 1, 0, 0), stands, made), None);
    assert_eq!(region.take(0, (&mut live, 1, 0, 0), stands, made), None);
}

/// Many lists asking for one record at once each get a slot that shows
/// it; one view stands in the index, and the slots of those not kept wait
/// for their lists before they are handed out again.
#[test]
fn lists_racing_for_a_record_each_name_a_slot() {
    let region = Arc::new(Region::new(0, 64));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let region = Arc::clone(&region);
            std::thread::spawn(move || {
                let mut live = Live::default();
                let slot = region.take(9, (&mut live, 1, 0, 0), stands, made);
                (slot, live)
            })
        })
        .collect();
    let mut lives = Vec::new();
    for thread in threads {
        let (slot, live) = thread.join().unwrap();
        assert!(slot.is_some());
        lives.push(live);
    }
    assert_eq!(region.standing(), 1);
    let before = region.waiting();
    drop(lives);
    assert!(before <= 7);
    assert_eq!(region.waiting(), 0);
}

/// The staged region's share of a heap's scratch slots: none with lists
/// off; with them on half, the ring keeping at least 32,768 slots.
#[test]
fn regions_take_half_the_scratch() {
    super::TESTED.set(false);
    let off = super::slots_for(262_144);
    super::TESTED.set(true);
    let shares = [262_144, 65_536, 40_000, 1_000].map(super::slots_for);
    super::TESTED.set(false);
    assert_eq!(off, 0);
    assert_eq!(shares, [131_072, 32_768, 7_232, 0]);
}

/// A constant view is found only by lists asking at the card address it was
/// made at: one asking at another address makes it again there, and the
/// view made first ends, waiting for the list that named it.
#[test]
fn constant_views_are_found_at_their_address() {
    let region = Region::new(0, 8);
    let mut live = Live::default();
    let first = region.take(5, (&mut live, 1, 3, 0x1000), stands, made);
    let again = region.take(5, (&mut live, 1, 3, 0x1000), stands, made);
    let elsewhere = region.take(5, (&mut live, 1, 3, 0x2000), stands, made);
    assert_eq!((first, again, elsewhere), (Some(0), Some(0), Some(1)));
    assert_eq!((region.standing(), region.waiting()), (1, 1));
}
