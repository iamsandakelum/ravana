//! The staged region with values of its own: a record's view made once and
//! found by every list after, while what it shows stands; a view that
//! ended waiting for every list live when it ended before its slot is
//! handed out again; the events and the idle sweep that end views; a full
//! region refusing; two lists making one record at once; the region's share
//! of a heap's scratch slots; constant views found at their address alone;
//! views of title memory standing through moves of the memory table's
//! answers over other memory, by region, and keeping the answers they
//! stood at; records readied from the views staged for them; the idle
//! sweep a share of the index at a time, as the sweeping thread runs it;
//! and views made at the game's write ending after two idle frames.

use std::sync::Arc;

use super::{Live, Region};
use crate::descriptor::pc::Held;
use crate::descriptor::view::TitleView;

/// What every view the tests make shows: nothing, kept.
#[expect(
    clippy::unnecessary_wraps,
    reason = "a region's maker gives what it made, if anything"
)]
fn made(_slot: u32) -> Option<super::Made> {
    Some((None, true, (0, 0), None))
}

/// Whether a view stands, given what it shows, the answers it was made at
/// and the title memory it reads.
type Standing = fn(Option<&Held>, Option<u64>, (u64, u64)) -> bool;

/// Whatever a view shows stands.
fn stands(_held: Option<&Held>, _answers: Option<u64>, _span: (u64, u64)) -> bool {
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
    let mut take = |key: u64, frame: u64, standing: Standing| {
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
    let moved = take(1, 12, |_, _, _| false);
    assert_eq!(first, Some(0));
    assert_eq!((evented, held_nothing), (Some(1), Some(1)));
    assert!(idled.is_some() && moved.is_some() && idled != moved);
    assert_eq!(makings, 4);
}

/// With `RAVANA_STAGED_AHEAD_IDLE`, a view made at the game's write of its
/// record ends once no list asked for it in two frames, and one a list made
/// stands the eight frames as before: three frames after both were last
/// asked for, the first's record is made again and the second's found; a
/// view made at the write and asked for since keeps the two frames from
/// its last ask. Without the switch both stand the eight frames.
#[test]
fn views_made_at_the_write_end_after_two_idle_frames() {
    for short in [true, false] {
        super::AHEAD_IDLE_TESTED.set(short);
        let region = Region::new(0, 16);
        let mut live = Live::default();
        assert_eq!(region.make_ahead(1, (10, 0), made), super::Ahead::Made);
        assert_eq!(region.make_ahead(2, (10, 0), made), super::Ahead::Made);
        assert_eq!(region.take(3, (&mut live, 10, 0, 0), stands, made), Some(2));
        let asked = region.take(2, (&mut live, 12, 0, 0), stands, made);
        region.sweep_idle(13);
        let mut makings = 0;
        let mut again = |key: u64| {
            region.take(key, (&mut live, 13, 0, 0), stands, |slot| {
                makings += 1;
                made(slot)
            })
        };
        let after = [again(1), again(2), again(3)];
        assert_eq!(asked, Some(1));
        if short {
            assert_eq!(after, [Some(3), Some(1), Some(2)]);
            assert_eq!(makings, 1);
        } else {
            assert_eq!(after, [Some(0), Some(1), Some(2)]);
            assert_eq!(makings, 0);
        }
    }
    super::AHEAD_IDLE_TESTED.set(false);
}

/// A full region refuses, and a view that may not be kept gives its slot
/// back at once, as no list named it.
#[test]
fn a_full_region_refuses_and_unkept_views_give_back() {
    let region = Region::new(0, 2);
    let mut live = Live::default();
    assert_eq!(region.take(1, (&mut live, 1, 0, 0), stands, made), Some(0));
    let unkept = region.take(2, (&mut live, 1, 0, 0), stands, |_| {
        Some((None, false, (0, 0), None))
    });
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

/// A constant view over title memory, made at the memory table's answers,
/// stands through a move of the answers over other memory while views stand
/// by region, which the retries ride out where a move over a region hashed
/// to the same place came between. A move over its own memory ends it, by
/// region or not. Without the region rule, or for a view that names no
/// memory, any move of the answers ends it.
#[test]
fn views_stand_by_region_through_moves_elsewhere() {
    use crate::memory::table::{answers, answers_moved_over};
    let (own, far) = (0x7E58_0000_0000_u64, 0x7E58_4000_0000_u64);
    let span = (own + 0x100, 0x100);
    let take = |region: &Region, live: &mut Live, span: (u64, u64)| {
        let now = answers();
        region.take(
            5,
            (live, 1, now, 0x1000),
            |held, made_at, over| super::stands(held, made_at, now, over),
            |_| Some((None, true, span, None)),
        )
    };
    let by_region = |on: bool, span: (u64, u64)| {
        super::BY_REGION_TESTED.set(on);
        let region = Region::new(0, 8);
        let mut live = Live::default();
        let first = take(&region, &mut live, span);
        answers_moved_over(far, 0x40);
        let after_far = take(&region, &mut live, span);
        answers_moved_over(own, 0x40);
        let after_own = take(&region, &mut live, span);
        super::BY_REGION_TESTED.set(false);
        (first, after_far, after_own)
    };
    let stood = (0..64).any(|_| {
        let (first, after_far, after_own) = by_region(true, span);
        assert!(first.is_some() && after_own.is_some() && after_own != after_far);
        after_far == first
    });
    assert!(stood, "a move over far memory ended the view every time");
    let (first, after_far, after_own) = by_region(false, span);
    assert!(first != after_far && after_far != after_own);
    let (first, after_far, _) = by_region(true, (0, 0));
    assert_ne!(first, after_far);
}

/// A view found standing by its regions after a move of the answers over
/// other memory keeps the answers it stood at, `RAVANA_STAGED_STOOD`: the
/// next find at those answers is judged from them, where without it each
/// find is judged from the answers the view was made at; either way a move
/// over its own memory then ends it. The retries ride out a move over a
/// region hashed to the same place coming between.
#[test]
fn views_keep_the_answers_they_stood_at() {
    use crate::memory::table::{answers, answers_moved_over};
    let (own, far) = (0x7E59_0000_0000_u64, 0x7E59_4000_0000_u64);
    let span = (own + 0x100, 0x100);
    let judged = std::cell::Cell::new(None);
    let take = |region: &Region, live: &mut Live| {
        let now = answers();
        let slot = region.take(
            5,
            (live, 1, now, 0x1000),
            |held, made_at, over| {
                judged.set(made_at);
                super::stands(held, made_at, now, over)
            },
            |_| Some((None, true, span, None)),
        );
        (slot, now)
    };
    let once = |kept: bool| {
        super::STOOD_TESTED.set(kept);
        let region = Region::new(0, 8);
        let mut live = Live::default();
        let (first, made_at) = take(&region, &mut live);
        answers_moved_over(far, 0x40);
        let (after_far, stood_at) = take(&region, &mut live);
        let (again, _) = take(&region, &mut live);
        let judged_at = judged.get();
        answers_moved_over(own, 0x40);
        let (after_own, _) = take(&region, &mut live);
        super::STOOD_TESTED.set(true);
        let stood = first.is_some() && after_far == first && again == first;
        (stood, (made_at, stood_at, judged_at), after_own != first)
    };
    super::BY_REGION_TESTED.set(true);
    for kept in [true, false] {
        let found = (0..64).find_map(|_| {
            let (stood, answers_seen, ended) = once(kept);
            stood.then_some((answers_seen, ended))
        });
        let Some(((made_at, stood_at, judged_at), ended)) = found else {
            super::BY_REGION_TESTED.set(false);
            panic!("a move over far memory ended the view every time");
        };
        let expected = if kept { stood_at } else { made_at };
        assert_eq!(judged_at, Some(expected), "kept {kept}");
        assert!(ended, "a move over its own memory left the view standing");
    }
    super::BY_REGION_TESTED.set(false);
}

/// A list live in a region readies a record from the view staged for it,
/// `RAVANA_STAGED_READY`: the view its record names, as made, and what it
/// shows, read through the front. A list not live in the region, a record
/// with no staged view, a constant view, a record whose view ended, and a
/// thread with readying from staged views off find none.
#[test]
fn records_are_readied_from_their_staged_views() {
    let region = Region::new(0, 8);
    let view = TitleView::Resource {
        resource: 0x7000,
        description: None,
    };
    let mut live = Live::default();
    let made_view = region.take(5, (&mut live, 1, 0, 0), stands, |_| {
        Some((None, true, (0, 0), Some(view.clone())))
    });
    assert_eq!(made_view, Some(0));
    let constant = TitleView::Constant {
        address: 0x9000,
        size: 256,
    };
    let made_constant = region.take(6, (&mut live, 1, 0, 0x2000), stands, |_| {
        Some((None, true, (0x9000, 256), Some(constant.clone())))
    });
    assert_eq!(made_constant, Some(1));
    let found = region
        .kept(5, &live, 0)
        .map(|kept| unsafe { kept.parts() })
        .map(|(view, held)| (view.clone(), held.is_none()));
    assert_eq!(found, Some((view, true)));
    assert!(region.kept(5, &Live::default(), 0).is_none());
    assert!(region.kept(7, &live, 0).is_none());
    assert!(region.kept(6, &live, 0).is_none());
    super::READY_TESTED.set(false);
    let off = region.kept(5, &live, 0).is_none();
    super::READY_TESTED.set(true);
    assert!(off);
    region.end_key(5);
    assert!(region.kept(5, &live, 0).is_none());
}

/// The idle sweep a share at a time, `RAVANA_STAGED_SWEEPS`: of views asked
/// for at frame 1, none ends at frame 9, eight frames on; at frame 10 half
/// the index's shards end the idle views they hold and the other half's
/// stand until the next call looks at those shards, after which none stands;
/// a view asked for at frame 10 stands through both. Each frame passed takes
/// a quarter of the shards, at most all of them.
#[test]
fn the_idle_sweep_ends_views_a_share_of_shards_at_a_time() {
    let region = Region::new(0, 128);
    let mut live = Live::default();
    for key in 1..=64 {
        let _ = region.take(key, (&mut live, 1, 0, 0), stands, made);
    }
    let _ = region.take(100, (&mut live, 10, 0, 0), stands, made);
    let all = region.standing();
    region.sweep_some(9, super::SHARDS);
    let at_nine = region.standing();
    region.sweep_some(10, super::SHARDS / 2);
    let half = region.standing();
    region.sweep_some(10, super::SHARDS / 2);
    let whole = region.standing();
    assert_eq!((all, at_nine), (65, 65));
    assert!(
        half > 1 && half < 65,
        "{half} of 65 stood after half the shards"
    );
    assert_eq!(whole, 1);
    assert_eq!(
        [1, 2, 4, 9].map(super::sweep_share),
        [16, 32, 64, 64].map(|shards| shards.min(super::SHARDS))
    );
}

/// The sweeping thread's look at the frame count: with the count where it
/// looked last, nothing is asked or ended; one frame on, the idle views of a
/// quarter of the index's shards end, judged at the frame looked at, a view
/// asked for then standing; a count gone back ends nothing and is kept as
/// the one looked at; four frames on, every idle view has ended.
#[test]
fn the_sweeping_thread_ends_a_share_for_each_frame_passed() {
    let region = Arc::new(Region::new(0, 128));
    let mut live = Live::default();
    for key in 1..=64 {
        let _ = region.take(key, (&mut live, 1, 0, 0), stands, made);
    }
    let _ = region.take(100, (&mut live, 10, 0, 0), stands, made);
    let mut asked = 0;
    let mut regions = || {
        asked += 1;
        vec![Arc::clone(&region)]
    };
    let unmoved = super::swept(&mut regions, 9, 9);
    let all = region.standing();
    let one_on = super::swept(&mut regions, 9, 10);
    let quarter = region.standing();
    let back = super::swept(&mut regions, 10, 7);
    let after_back = region.standing();
    let four_on = super::swept(&mut regions, 7, 11);
    let whole = region.standing();
    assert_eq!([unmoved, one_on, back, four_on], [9, 10, 7, 11]);
    assert_eq!(asked, 3);
    assert_eq!(all, 65);
    assert!(
        quarter > 1 && quarter < 65,
        "{quarter} of 65 stood after a quarter of the shards"
    );
    assert_eq!((after_back, whole), (quarter, 1));
}
