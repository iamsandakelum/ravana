//! Zeros for the alias pool's textures taken into use for shaders: the
//! subresources an entry names, the boxes zeros are copied in, and the
//! formats their clears are viewed in. The card test is the pool's,
//! `members_taken_into_use_for_shaders_read_zeros`.

use super::{ZERO_BYTES, boxes, named, view_format};

/// A range naming every subresource names every level and slice; one
/// naming a subresource by index names its level and slice; a range of
/// each names those within the texture's.
#[test]
fn entries_name_their_levels_and_slices() {
    assert_eq!(named(4, 3, [u32::MAX, 0, 0, 0, 0, 0]), (0..4, 0..3));
    assert_eq!(named(4, 3, [9, 0, 0, 0, 0, 0]), (1..2, 2..3));
    assert_eq!(named(4, 3, [1, 2, 1, 5, 0, 1]), (1..3, 1..3));
    assert_eq!(named(4, 3, [2, u32::MAX, 0, 0, 0, 1]), (2..4, 0..1));
    assert_eq!(named(0, 0, [u32::MAX, 0, 0, 0, 0, 0]), (0..1, 0..1));
}

/// A level within the zeros is copied whole, as many slices at a time as
/// they hold; a larger one row band by row band, each within the zeros,
/// the bands covering every row once.
#[test]
fn zeros_are_copied_in_boxes_they_hold() {
    assert_eq!(boxes(32, 1, 256), [[0, 0, 32, 1]]);
    assert_eq!(boxes(64, 4, 1024), [[0, 0, 64, 4]]);
    let pitch = 3840 * 8;
    let bands = boxes(2160, 1, pitch);
    let rows = u32::try_from(ZERO_BYTES / u64::from(pitch)).unwrap();
    assert_eq!(
        bands.len(),
        2160_usize.div_ceil(usize::try_from(rows).unwrap())
    );
    let mut next = 0;
    for [y, z, height, depth] in bands {
        assert_eq!((y, z, depth), (next, 0, 1));
        assert!(u64::from(height) * u64::from(pitch) <= ZERO_BYTES);
        next = y + height;
    }
    assert_eq!(next, 2160);
    let slice = 2048 * 1024;
    let slabs = boxes(1024, 9, 2048);
    let per = u32::try_from(ZERO_BYTES / slice).unwrap();
    assert_eq!(slabs.first(), Some(&[0, 0, 1024, per]));
    assert_eq!(slabs.last().map(|last| last[1] + last[3]), Some(9));
}

/// A clear views a texture in its own format, or in the plain member of a
/// typeless family Ravana makes castable; any other typeless format has
/// no view to clear through.
#[test]
fn clears_view_typed_formats() {
    assert_eq!(view_format(28), Some(28));
    assert_eq!(view_format(26), Some(26));
    assert_eq!(view_format(10), Some(10));
    assert_eq!(view_format(27), Some(28));
    assert_eq!(view_format(90), Some(87));
    assert_eq!(view_format(92), Some(88));
    for typeless in [1, 9, 19, 23, 39, 53, 70] {
        assert_eq!(view_format(typeless), None, "{typeless}");
    }
}
