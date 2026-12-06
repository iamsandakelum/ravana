//! The shapes of placed textures at their events, with values of their
//! own.

use super::{Shape, first_level, from_level, ranges};
use crate::resource::copies::held_bytes;
use crate::resource::formats::{ResourceDescription, layout};
use crate::resource::levels::read_from;

/// A texture of `width` by `height` texels, `slices` slices and `mips`
/// levels in `format`, laid out in the console's 64 KiB standard mode.
fn texture(width: u64, height: u32, slices: u16, mips: u16, format: u32) -> ResourceDescription {
    ResourceDescription {
        dimension: 3,
        width,
        height,
        depth_or_array: slices,
        mips,
        format,
        samples: 1,
        layout: 0x109,
        ..ResourceDescription::default()
    }
}

/// A view of 256 by 256 RGBA from its third level holds the levels from
/// there: 64 by 64 with seven levels, reading the bytes those levels take
/// from the texture's start, every subresource uploaded.
#[test]
fn held_levels_start_at_the_first_shown() {
    let description = texture(256, 256, 1, 9, 28);
    let shape = Shape::of(&description, 2, false).unwrap();
    assert_eq!((shape.base(), shape.held(), shape.levels()), (2, 2, 7));
    let host = shape.host();
    assert_eq!((host.width, host.height, host.mips), (64, 64, 7));
    let laid = layout(&description).unwrap();
    assert_eq!(shape.size(), held_bytes(&laid, 2));
    assert!(shape.len() >= shape.size() && shape.len() <= laid.size);
    assert_eq!(shape.subresources(), [(0, 7)]);
}

/// A block-compressed texture of 1000 texels a side viewed from its
/// fourth level, whose levels from there are no whole blocks: on a card
/// that takes such a top level the host texture starts at the level held;
/// else it keeps the title's top level and uploads from the level held on.
#[test]
fn blocks_of_no_whole_side_keep_the_top() {
    let description = texture(1000, 1000, 1, 10, 71);
    let laid = layout(&description).unwrap();
    let held = read_from(&laid.planes[0].layout, 3);
    assert!(held >= 2);
    let taken = Shape::of(&description, 3, true).unwrap();
    assert_eq!((taken.base(), taken.held()), (held, held));
    assert_eq!(taken.subresources(), [(0, 10 - held)]);
    let kept = Shape::of(&description, 3, false).unwrap();
    assert_eq!((kept.base(), kept.held(), kept.levels()), (0, held, 10));
    assert_eq!(kept.host().width, 1000);
    assert_eq!(kept.subresources(), [(held, 10 - held)]);
}

/// A 2D array viewed from its third level holds every level of every
/// slice, read whole.
#[test]
fn arrays_hold_every_level() {
    let description = texture(256, 256, 6, 9, 28);
    let shape = Shape::of(&description, 2, false).unwrap();
    assert_eq!((shape.base(), shape.held(), shape.levels()), (0, 0, 9));
    assert_eq!(shape.size(), layout(&description).unwrap().size);
    assert_eq!(shape.subresources(), [(0, 54)]);
}

/// Subresource runs: from a level of one slice, every slice whole, and
/// from a level in each of three slices.
#[test]
fn subresource_runs() {
    assert_eq!(ranges(7, 1, 2), [(2, 5)]);
    assert_eq!(ranges(9, 6, 0), [(0, 54)]);
    assert_eq!(ranges(9, 3, 2), [(2, 7), (11, 7), (20, 7)]);
    assert_eq!(ranges(4, 1, 9), [(3, 1)]);
}

/// The first level of a view: word 4 of the dimensions that name one, at
/// most the 15th, and 0 for the rest.
#[test]
fn first_levels_of_views() {
    let view = |dimension: u32, first: u32| {
        let mut words = [0_u32; 16];
        words[1] = dimension;
        words[4] = first;
        words
    };
    for dimension in [4, 5, 8, 9, 10] {
        assert_eq!(first_level(&view(dimension, 3)), 3, "dimension {dimension}");
    }
    assert_eq!(first_level(&view(4, 20)), 15);
    assert_eq!(first_level(&view(2, 3)), 0);
    assert_eq!(first_level(&view(3, 3)), 0);
}

/// Views move to the host texture's levels: the first level and the count
/// clamped to those filled, the minimum level clamp at its word for each
/// dimension moved by the base; a view of no texture's levels refused.
#[test]
fn views_move_to_the_host_levels() {
    let view = |dimension: u32, first: u32, count: u32| {
        let mut words = [0_u32; 10];
        words[1] = dimension;
        words[4] = first;
        words[5] = count;
        words
    };
    for (dimension, clamp_at) in [(2, 6), (3, 8), (4, 7), (5, 9), (8, 6), (9, 6), (10, 8)] {
        let mut words = view(dimension, 3, u32::MAX);
        words[clamp_at] = 2.5_f32.to_bits();
        assert!(from_level(&mut words, 2, 2, 7), "dimension {dimension}");
        assert_eq!((words[4], words[5]), (1, u32::MAX));
        assert_eq!(
            f32::from_bits(words[clamp_at]),
            0.5,
            "dimension {dimension}"
        );
    }
    let mut finite = view(4, 1, 4);
    assert!(from_level(&mut finite, 2, 2, 7));
    assert_eq!((finite[4], finite[5]), (0, 3));
    let mut held = view(4, 0, u32::MAX);
    assert!(from_level(&mut held, 0, 3, 9));
    assert_eq!((held[4], held[5]), (3, u32::MAX));
    let mut low = view(4, 0, 2);
    assert!(from_level(&mut low, 0, 3, 9));
    assert_eq!((low[4], low[5]), (3, 1));
    assert!(!from_level(&mut view(1, 0, 1), 0, 0, 1));
}

/// An entry's range meets what reaches into it, from below or inside, and
/// nothing beside it.
#[test]
fn entries_meet_what_reaches_them() {
    let shape = Shape::of(&texture(256, 256, 1, 9, 28), 2, false).unwrap();
    let start = 0x10_0000;
    let end = start + shape.len();
    assert!(shape.meets(start, start - 16, start + 1));
    assert!(shape.meets(start, end - 1, end + 64));
    assert!(!shape.meets(start, end, end + 64));
    assert!(!shape.meets(start, start - 64, start));
}
