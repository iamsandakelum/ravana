//! The game's waits counted and credited where they stand, without the
//! game: the timing functions the hooks run, called with stand-ins for the
//! game's functions.

use std::time::Duration;

use super::{
    ALL_QUEUES, ASYNC_BATCH, CARD_WAIT, DRAIN, EVERY_FRAME, FLUSH_AND_WAIT, FRAME, KICK, OPEN,
    PRESENT, READ_BACK, RING_COMPUTE, RING_GRAPHICS, RING_ONE_FREE, Site, TALLIES, Tally, WAITING,
    card_timed, figures, frame_timed, has_free, hooks, ring_timed, semaphore_word, table, timed,
};

/// A card wait inside a flush that waits inside a read-back is timed once
/// and credited to both; a card wait made inside another counts once; one
/// made outside every function counts as made elsewhere; a frame-end wait
/// inside a wait for every frame is that wait's part, and one alone is the
/// frame's, its card wait credited to it; a list ring's take is timed only
/// when its ring had no list free; every site is closed again after.
#[test]
fn waits_are_counted_and_credited_where_they_stand() {
    let _ = TALLIES.each_ref().map(Tally::take);
    let pause = Duration::from_millis(2);
    let paused = || {
        std::thread::sleep(pause);
        7
    };
    let nested = timed(Site::ReadBack, || {
        timed(Site::FlushAndWait, || card_timed(|| card_timed(paused)))
    });
    assert_eq!(nested, 7);
    assert_eq!(card_timed(|| 3), 3);
    timed(Site::EveryFrame, || frame_timed(|| card_timed(|| 0)));
    frame_timed(|| card_timed(paused));
    ring_timed(Some(RING_ONE_FREE), || 0);
    ring_timed(Some(RING_ONE_FREE - 1), || 0);
    ring_timed(None, || 0);
    let taken = TALLIES.each_ref().map(Tally::take);
    let of = |site: Site| taken[site as usize];
    let at_least = u64::try_from(pause.as_nanos()).unwrap();
    assert_eq!(of(Site::ReadBack)[0], 1);
    assert_eq!(of(Site::FlushAndWait)[0], 1);
    assert!(of(Site::ReadBack)[2] >= at_least);
    assert!(of(Site::FlushAndWait)[2] >= at_least);
    assert!(of(Site::ReadBack)[1] >= of(Site::ReadBack)[2]);
    assert_eq!(of(Site::Card)[0], 4);
    assert_eq!(of(Site::Elsewhere)[0], 1);
    assert_eq!(of(Site::EveryFrame)[0], 1);
    assert_eq!(of(Site::Frame)[0], 1);
    assert!(of(Site::Frame)[2] >= at_least);
    assert_eq!(of(Site::Ring)[0], 1);
    assert_eq!(of(Site::Kick), [0, 0, 0]);
    assert_eq!(OPEN.get(), 0);
    assert!(!WAITING.get());
}

/// A ring's semaphore word has a list free from bit 32 up, read signed as
/// the game reads it, whatever its low bits hold.
#[test]
fn a_ring_has_a_list_free_from_bit_32() {
    assert!(has_free(RING_ONE_FREE));
    assert!(has_free((5 << 32) | 0x7F));
    assert!(!has_free(RING_ONE_FREE - 1));
    assert!(!has_free(0));
    assert!(!has_free(-1));
}

/// A ring's semaphore word is read where its address points, and none at
/// no address.
#[test]
fn semaphore_words_are_read_where_they_stand() {
    let word = Box::new((3_i64 << 32) | 0x80);
    let at = std::ptr::from_ref(&*word).expose_provenance() as u64;
    assert_eq!(semaphore_word(at), Some((3 << 32) | 0x80));
    assert_eq!(semaphore_word(0), None);
}

/// A site's figures are its calls, milliseconds and card milliseconds a
/// frame, with two decimals, and a second of no frames counts as one.
#[test]
fn figures_are_a_frame_with_two_decimals() {
    assert_eq!(
        figures([60, 30_000_000, 15_000_000], 30),
        ["2.00", "1.00", "0.50"]
    );
    assert_eq!(figures([1, 2_500_000, 0], 0), ["1.00", "2.50", "0.00"]);
}

/// Each function's code stands at its place, the place the build's table
/// names it at.
#[test]
fn each_hook_stands_at_its_functions_place() {
    let waits = table(Some(ravana_title::identity::KNOWN_BUILDS[0].blake3)).unwrap();
    assert_eq!(table(Some("00")), None);
    assert_eq!(table(None), None);
    let names = waits.functions().map(|(name, _)| name);
    let placed = hooks();
    let expected = [
        (FRAME, "frame-end wait", super::frame as *const () as usize),
        (
            EVERY_FRAME,
            "wait for every frame",
            super::every_frame as *const () as usize,
        ),
        (PRESENT, "present", super::present as *const () as usize),
        (
            FLUSH_AND_WAIT,
            "flush and wait",
            super::flush_and_wait as *const () as usize,
        ),
        (
            READ_BACK,
            "synchronous read-back",
            super::read_back as *const () as usize,
        ),
        (DRAIN, "drain", super::drain as *const () as usize),
        (
            ALL_QUEUES,
            "wait for all queues",
            super::all_queues as *const () as usize,
        ),
        (
            RING_COMPUTE,
            "compute list ring",
            super::ring_compute as *const () as usize,
        ),
        (
            RING_GRAPHICS,
            "graphics list ring",
            super::ring_graphics as *const () as usize,
        ),
        (KICK, "kick", super::kick as *const () as usize),
        (
            ASYNC_BATCH,
            "async batch",
            super::async_batch as *const () as usize,
        ),
        (
            CARD_WAIT,
            "card wait",
            super::card_wait as *const () as usize,
        ),
    ];
    for (place, name, hook) in expected {
        assert_eq!(names[place], name);
        assert_eq!(placed[place], hook);
    }
}
