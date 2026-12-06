//! The layouts title textures' copies are kept in.

use super::{
    COMMON, COPY_DEST, COPY_SOURCE, DEPTH_STENCIL_READ, DEPTH_STENCIL_WRITE, DIRECT_GENERIC_READ,
    DISPLAYED, GENERIC_READ, Kept, RENDER_TARGET, RESOLVE_DEST, SHADER_RESOURCE, UNDEFINED,
    UNORDERED_ACCESS, WHOLE, holds, made_in, of_state, side, written,
};

/// The displayed back buffer is the common layout with any access; a
/// depth texture's unordered access, its twin's, is the common layout with
/// copies, no access kept; a read layout takes shaders' reads as generic
/// read with copies' reads; anything else stands as the title gives it.
#[test]
fn sides_as_the_pc_takes_them() {
    assert_eq!(side(DISPLAYED, 0x80, 0x10, false), (COMMON, 0, 0x1));
    assert_eq!(
        side(UNORDERED_ACCESS, 0x10, 0x80, true),
        (COMMON, 0, 0x80 | 0x200)
    );
    assert_eq!(
        side(UNORDERED_ACCESS, 0x8000_0000, 0, true),
        (COMMON, 0x8000_0000, 0)
    );
    assert_eq!(
        side(UNORDERED_ACCESS, 0x10, 0x80, false),
        (UNORDERED_ACCESS, 0x10, 0x80)
    );
    assert_eq!(
        side(SHADER_RESOURCE, 0x80, 0x10, false),
        (GENERIC_READ, 0x80 | 0x800, 0x10 | 0x200)
    );
    assert_eq!(
        side(SHADER_RESOURCE, 0x80, 0x1, false),
        (GENERIC_READ, 0x80 | 0x800, 0x1)
    );
    assert_eq!(
        side(DIRECT_GENERIC_READ, 0x80 | 0x40, 0x10, false),
        (DIRECT_GENERIC_READ, 0x80 | 0x40 | 0x800, 0x10 | 0x200)
    );
    assert_eq!(
        side(SHADER_RESOURCE, 0x8000_0000, 0, false),
        (GENERIC_READ, 0x8000_0000, 0)
    );
    assert_eq!(
        side(RENDER_TARGET, 0x8, 0x40, false),
        (RENDER_TARGET, 0x8, 0x40)
    );
}

/// A copy is made in the layout its creation layout comes to, none in the
/// common one.
#[test]
fn copies_are_made_in_their_layouts() {
    assert_eq!(made_in(UNDEFINED, false), COMMON);
    assert_eq!(made_in(SHADER_RESOURCE, false), GENERIC_READ);
    assert_eq!(made_in(DISPLAYED, false), COMMON);
    assert_eq!(made_in(UNORDERED_ACCESS, true), COMMON);
    assert_eq!(made_in(RENDER_TARGET, false), RENDER_TARGET);
}

/// Each legacy state stands for its layout; several reads with the depth
/// read for the direct queue's generic read, other mixes for generic read.
#[test]
fn states_stand_for_layouts() {
    assert_eq!(of_state(0), COMMON);
    assert_eq!(of_state(0x4), RENDER_TARGET);
    assert_eq!(of_state(0x8), UNORDERED_ACCESS);
    assert_eq!(of_state(0x10), DEPTH_STENCIL_WRITE);
    assert_eq!(of_state(0x20), DEPTH_STENCIL_READ);
    assert_eq!(of_state(0xC0), SHADER_RESOURCE);
    assert_eq!(of_state(0x400), COPY_DEST);
    assert_eq!(of_state(0x800), COPY_SOURCE);
    assert_eq!(of_state(0x1000), RESOLVE_DEST);
    assert_eq!(of_state(0x20 | 0x80), DIRECT_GENERIC_READ);
    assert_eq!(of_state(0x80 | 0x800), GENERIC_READ);
}

/// Shaders' reads, copies' reads and copies' writes are held in the
/// layouts that allow them and in no other; the title writes in targets,
/// unordered access, depth writes and copy and resolve destinations.
#[test]
fn layouts_hold_their_uses() {
    assert!(holds(COMMON, 0x80) && holds(GENERIC_READ, 0x80) && holds(SHADER_RESOURCE, 0x80));
    assert!(!holds(RENDER_TARGET, 0x80) && !holds(COPY_SOURCE, 0x80));
    assert!(holds(COPY_SOURCE, 0x800) && holds(GENERIC_READ, 0x800));
    assert!(!holds(SHADER_RESOURCE, 0x800));
    assert!(holds(COPY_DEST, 0x400) && holds(COMMON, 0x400));
    assert!(!holds(GENERIC_READ, 0x400));
    assert!(!holds(COMMON, 0x10));
    assert!(written(RENDER_TARGET) && written(UNORDERED_ACCESS) && written(COPY_DEST));
    assert!(!written(SHADER_RESOURCE) && !written(COMMON));
}

/// A copy's subresources take the layouts barriers state: all of them at
/// once, one by its index, or a range of levels, slices and planes, each
/// kept apart only while they differ.
#[test]
fn copies_keep_their_layouts() {
    let mut kept = Kept::new(COMMON, [3, 2, 1]);
    assert_eq!(kept.ranges(), [(WHOLE, COMMON)]);
    kept.stated([1, 0, 0, 0, 0, 0], RENDER_TARGET);
    let ranges = kept.ranges();
    assert_eq!(ranges.len(), 6);
    assert_eq!(ranges[1], ([1, 0, 0, 0, 0, 0], RENDER_TARGET));
    assert_eq!(ranges[0].1, COMMON);
    kept.stated([0, 3, 0, 2, 0, 1], RENDER_TARGET);
    assert_eq!(kept.ranges(), [(WHOLE, RENDER_TARGET)]);
    kept.stated([0, 1, 1, 1, 0, 1], GENERIC_READ);
    let ranges = kept.ranges();
    assert_eq!(ranges[3], ([3, 0, 0, 0, 0, 0], GENERIC_READ));
    assert_eq!(ranges[0].1, RENDER_TARGET);
    kept.stated(WHOLE, COPY_DEST);
    assert_eq!(kept.ranges(), [(WHOLE, COPY_DEST)]);
    kept.stated([9, 0, 0, 0, 0, 0], COMMON);
    assert_eq!(kept.ranges().len(), 6);
}
