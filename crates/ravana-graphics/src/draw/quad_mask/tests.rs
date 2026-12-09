//! The quad sample mask read for a call: each pixel's sixteen sample bits
//! by its place in the quad, as many as its targets' samples counting;
//! complementary masks keep complementary pixels; masks of every pixel or
//! none are told apart from the rest; masks leaving pixels out are counted;
//! a bake waits for its variant, and other calls are drawn whole until
//! theirs is made.

use std::sync::Arc;
use std::time::{Duration, Instant};

use super::{Kept, SET, WHOLE, kept, pixels, set, totals, variant_made};
use crate::pipeline::Shader;
use crate::pipeline::record::{MAKING, Record};
use crate::pipeline::state::GraphicsState;
use crate::pipeline::translation::{Forms, Slot};

/// Masks of whole pixels as the title makes them for its fades, with the
/// pixels each keeps: none, one, two on a diagonal, three, and all four.
const FADES: [(u64, u32); 8] = [
    (0, 0),
    (0x0000_0000_0000_FFFF, 0b0001),
    (0x0000_0000_FFFF_0000, 0b0010),
    (0xFFFF_0000_0000_0000, 0b1000),
    (0x0000_FFFF_FFFF_0000, 0b0110),
    (0xFFFF_0000_0000_FFFF, 0b1001),
    (0xFFFF_0000_FFFF_FFFF, 0b1011),
    (u64::MAX, WHOLE),
];

/// Each fade's mask keeps its pixels, whatever the targets' samples, and
/// its complement keeps the others.
#[test]
fn reads_each_pixels_bits_by_its_place() {
    for (mask, kept_pixels) in FADES {
        for samples in [1, 2, 4, 8, 16] {
            assert_eq!(pixels(mask, samples), kept_pixels, "{mask:#x} {samples}");
            assert_eq!(pixels(!mask, samples), WHOLE ^ kept_pixels, "{mask:#x}");
        }
    }
}

/// Only the targets' samples count: sample 0 alone on targets of one, the
/// first two on targets of two, every bit on targets of sixteen; no
/// samples count as one and more than sixteen as sixteen.
#[test]
fn counts_the_targets_samples() {
    let second = 0x0002_0002_0002_0002;
    assert_eq!(pixels(second, 1), 0);
    assert_eq!(pixels(second, 2), WHOLE);
    assert_eq!(pixels(second, 0), 0);
    let last = 0x8000_0000_0000_0000;
    assert_eq!(pixels(last, 8), 0);
    assert_eq!(pixels(last, 16), 0b1000);
    assert_eq!(pixels(last, 64), 0b1000);
}

/// No mask and a mask keeping every pixel run the call as it is, one
/// keeping none leaves nothing, and one keeping some keeps them: a mask of
/// sample 0 in every pixel keeps every pixel of targets of one sample.
#[test]
fn tells_whole_parts_and_nothing_apart() {
    assert_eq!(kept(None, 1), Kept::Whole);
    assert_eq!(kept(Some(u64::MAX), 4), Kept::Whole);
    assert_eq!(kept(Some(0x0001_0001_0001_0001), 1), Kept::Whole);
    assert_eq!(kept(Some(0x0001_0001_0001_0001), 4), Kept::Whole);
    assert_eq!(kept(Some(0), 1), Kept::Nothing);
    assert_eq!(kept(Some(0x0000_FFFF_FFFF_0000), 1), Kept::Part(0b0110));
}

/// A mask leaving pixels out counts as set; all ones, which is none, does
/// not.
#[test]
fn counts_masks_leaving_pixels_out() {
    let before = totals()[SET];
    set(u64::MAX);
    set(0x0000_FFFF_FFFF_0000);
    assert_eq!(totals()[SET], before + 1);
}

/// A pipeline of `stages` short hashes, a vertex then a pixel stage, with
/// a depth-tested state.
fn record_of(stages: [&str; 2]) -> Record {
    let shaders = stages
        .into_iter()
        .zip(["vertex", "pixel"])
        .map(|(short, stage)| {
            Arc::new(Shader {
                stage,
                short: String::from(short),
                bytes: vec![0x5C; 24],
                translation: Slot::default(),
                forms: Forms::default(),
                fill_light: None,
            })
        })
        .collect();
    let mut state = GraphicsState {
        target_count: 1,
        topology: 3,
        depth_format: 20,
        ..GraphicsState::default()
    };
    state.depth.DepthEnable = true.into();
    Record::new(shaders, Some(state))
}

/// A bake's variant with no result is asked for, so its call waits for
/// it as for its pipeline, here until another thread gives a result 60 ms
/// on. Another pipeline's variant is never asked for and gives none at
/// once, so its call is drawn whole. A refused variant gives none without
/// an ask.
#[test]
fn bakes_wait_for_their_variant_and_others_draw_whole() {
    let bake = record_of(["5c00000000000001", "c0a7fe77b1862e10"]);
    assert!(bake.scene_input());
    let variant = Arc::clone(bake.masked());
    variant.set_priority(MAKING);
    let giver = {
        let variant = Arc::clone(&variant);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            variant.publish(Err(Arc::from("refused")));
        })
    };
    let mut asked = false;
    let started = Instant::now();
    let made = variant_made(&bake, |wanted| {
        asked = Arc::ptr_eq(wanted, &variant);
        wanted
            .wait(Some(Duration::from_secs(5)))
            .and_then(|made| made.as_ref().ok().map(Arc::clone))
    });
    giver.join().unwrap();
    assert!(asked && made.is_none());
    assert!(started.elapsed() >= Duration::from_millis(40));
    assert!(variant.result().is_some());
    let mut asked_again = false;
    assert!(
        variant_made(&bake, |_| {
            asked_again = true;
            None
        })
        .is_none()
    );
    assert!(!asked_again);
    let world = record_of(["5c00000000000002", "5c00000000000003"]);
    assert!(!world.scene_input());
    world.masked().set_priority(MAKING);
    let mut world_asked = false;
    let started = Instant::now();
    assert!(
        variant_made(&world, |_| {
            world_asked = true;
            None
        })
        .is_none()
    );
    assert!(!world_asked);
    assert!(started.elapsed() < Duration::from_millis(40));
    assert!(world.masked().result().is_none());
}
