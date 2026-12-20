//! The layouts title textures' copies are kept in.

use super::{
    COMMON, COPY_DEST, COPY_SOURCE, DEPTH_STENCIL_READ, DEPTH_STENCIL_WRITE, DIRECT_GENERIC_READ,
    DIRECT_SHADER_RESOURCE, DIRECT_UNORDERED_ACCESS, DISPLAYED, GENERIC_READ, Kept, RENDER_TARGET,
    RESOLVE_DEST, SHADER_RESOURCE, UNDEFINED, UNORDERED_ACCESS, WHOLE, allowed, general, holds,
    made_in, of_state, side, written,
};
use crate::list::barrier::laid::own::Own;

/// A render target's flags.
const TARGET: u32 = 0x1;

/// A depth target's flags, which unordered access never joins on the PC.
const DEPTH: u32 = 0x2;

/// An unordered texture's flags.
const UNORDERED: u32 = 0x4;

/// The displayed back buffer is the common layout with any access; a
/// layout the copy's flags refuse, a depth texture's unordered access
/// above all, is the common layout with copies, no access kept; a compute
/// queue's layouts are the general ones; a read layout takes shaders'
/// reads as generic read with copies' reads; anything else stands as the
/// title gives it.
#[test]
fn sides_as_the_pc_takes_them() {
    assert_eq!(side(DISPLAYED, 0x80, 0x10, TARGET), (COMMON, 0, 0x1));
    assert_eq!(
        side(UNORDERED_ACCESS, 0x10, 0x80, DEPTH),
        (COMMON, 0, 0x80 | 0x200)
    );
    assert_eq!(
        side(DIRECT_UNORDERED_ACCESS, 0x10, 0x80, DEPTH),
        (COMMON, 0, 0x80 | 0x200)
    );
    assert_eq!(
        side(UNORDERED_ACCESS, 0x8000_0000, 0, DEPTH),
        (COMMON, 0x8000_0000, 0)
    );
    assert_eq!(
        side(UNORDERED_ACCESS, 0x10, 0x80, UNORDERED),
        (UNORDERED_ACCESS, 0x10, 0x80)
    );
    assert_eq!(
        side(26, 0x10, 0x80, UNORDERED),
        (UNORDERED_ACCESS, 0x10, 0x80)
    );
    assert_eq!(
        side(SHADER_RESOURCE, 0x80, 0x10, TARGET),
        (GENERIC_READ, 0x80 | 0x800, 0x10 | 0x200)
    );
    assert_eq!(
        side(SHADER_RESOURCE, 0x80, 0x1, TARGET),
        (GENERIC_READ, 0x80 | 0x800, 0x1)
    );
    assert_eq!(
        side(27, 0x80, 0x80, UNORDERED),
        (GENERIC_READ, 0x80 | 0x800, 0x80 | 0x200)
    );
    assert_eq!(
        side(DIRECT_SHADER_RESOURCE, 0x80, 0x10, TARGET),
        (DIRECT_GENERIC_READ, 0x80 | 0x800, 0x10 | 0x200)
    );
    assert_eq!(
        side(DIRECT_GENERIC_READ, 0x80 | 0x40, 0x10, DEPTH),
        (DIRECT_GENERIC_READ, 0x80 | 0x40 | 0x800, 0x10 | 0x200)
    );
    assert_eq!(
        side(SHADER_RESOURCE, 0x8000_0000, 0, TARGET),
        (GENERIC_READ, 0x8000_0000, 0)
    );
    assert_eq!(
        side(RENDER_TARGET, 0x8, 0x40, TARGET),
        (RENDER_TARGET, 0x8, 0x40)
    );
    assert_eq!(side(RENDER_TARGET, 0x8, 0x40, 0), (COMMON, 0, 0x40 | 0x200));
    assert_eq!(
        side(DEPTH_STENCIL_WRITE, 0x20, 0x20, DEPTH),
        (DEPTH_STENCIL_WRITE, 0x20, 0x20)
    );
}

/// A copy is made in the layout its creation layout comes to, none in the
/// common one or in one its flags refuse.
#[test]
fn copies_are_made_in_their_layouts() {
    assert_eq!(made_in(UNDEFINED, TARGET), COMMON);
    assert_eq!(made_in(SHADER_RESOURCE, TARGET), GENERIC_READ);
    assert_eq!(made_in(DISPLAYED, TARGET), COMMON);
    assert_eq!(made_in(UNORDERED_ACCESS, DEPTH), COMMON);
    assert_eq!(made_in(RENDER_TARGET, TARGET), RENDER_TARGET);
    assert_eq!(made_in(RENDER_TARGET, UNORDERED), COMMON);
    assert_eq!(made_in(29, UNORDERED), COPY_DEST);
}

/// A compute queue's layouts are the general ones, a video queue's common
/// layout the common one, the rest as they are; a copy's flags allow the
/// target, unordered and depth layouts and refuse shaders' layouts.
#[test]
fn layouts_the_direct_lists_and_flags_take() {
    assert_eq!(general(24), COMMON);
    assert_eq!(general(25), GENERIC_READ);
    assert_eq!(general(26), UNORDERED_ACCESS);
    assert_eq!(general(28), COPY_SOURCE);
    assert_eq!(general(30), COMMON);
    assert_eq!(general(DIRECT_GENERIC_READ), DIRECT_GENERIC_READ);
    assert!(allowed(RENDER_TARGET, TARGET) && !allowed(RENDER_TARGET, DEPTH));
    assert!(allowed(UNORDERED_ACCESS, UNORDERED) && !allowed(DIRECT_UNORDERED_ACCESS, DEPTH));
    assert!(allowed(DEPTH_STENCIL_READ, DEPTH) && !allowed(DEPTH_STENCIL_WRITE, TARGET));
    assert!(!allowed(SHADER_RESOURCE, DEPTH | 0x8) && allowed(GENERIC_READ, DEPTH | 0x8));
    assert!(allowed(COMMON, 0) && allowed(COPY_DEST, 0));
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

/// Each layout stands for the legacy state that allows what it does, a
/// compute queue's as the general one's, the common state for the rest.
#[test]
fn layouts_stand_for_states() {
    assert_eq!(super::state_of(COMMON), 0);
    assert_eq!(super::state_of(RENDER_TARGET), 0x4);
    assert_eq!(super::state_of(26), 0x8);
    assert_eq!(super::state_of(DEPTH_STENCIL_READ), 0x20);
    assert_eq!(super::state_of(GENERIC_READ), 0xC0 | 0x800);
    assert_eq!(super::state_of(DIRECT_GENERIC_READ), 0x20 | 0xC0 | 0x800);
    assert_eq!(super::state_of(DISPLAYED), 0);
    assert_eq!(super::state_of(UNDEFINED), 0);
}

/// Shaders' reads, copies' reads and copies' writes are held in the
/// layouts that allow them and in no other; the title writes in targets,
/// unordered access, depth writes and copy and resolve destinations, a
/// compute queue's among them.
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
    assert!(written(26) && written(29) && written(DIRECT_UNORDERED_ACCESS));
    assert!(!written(SHADER_RESOURCE) && !written(COMMON) && !written(27));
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

/// The layout a range has is the one all its subresources share: the
/// whole copy's while they have one, else none where they differ.
#[test]
fn ranges_have_one_layout_or_none() {
    let mut kept = Kept::new(RENDER_TARGET, [2, 1, 2]);
    assert_eq!(kept.layout_of(WHOLE), Some(RENDER_TARGET));
    assert_eq!(kept.layout_of([1, 0, 0, 0, 0, 0]), Some(RENDER_TARGET));
    kept.stated([0, 2, 0, 1, 1, 1], GENERIC_READ);
    assert_eq!(kept.layout_of([0, 2, 0, 1, 1, 1]), Some(GENERIC_READ));
    assert_eq!(kept.layout_of([0, 2, 0, 1, 0, 1]), Some(RENDER_TARGET));
    assert_eq!(kept.layout_of([3, 0, 0, 0, 0, 0]), Some(GENERIC_READ));
    assert_eq!(kept.layout_of(WHOLE), None);
    assert_eq!(kept.layout_of([7, 0, 0, 0, 0, 0]), None);
}

/// Ravana's own work leaves a copy elsewhere than the title last stated
/// it, with the use that did, until a barrier of the title's states it or
/// a lead-in takes it back; a subresource apart is taken back alone, and
/// one the title gave up has no way back, as any layout stands for none.
/// The layouts the title's barriers recorded so far are kept apart from
/// the card's.
#[test]
fn own_work_leaves_copies_astray_until_stated_or_returned() {
    let mut kept = Kept::new(RENDER_TARGET, [1, 1, 1]);
    assert!(!kept.astray() && kept.left_by().is_none());
    kept.moved(WHOLE, GENERIC_READ, Own::Upscale);
    assert_eq!(kept.layout_of(WHOLE), Some(GENERIC_READ));
    assert_eq!(kept.title_of(WHOLE), Some(RENDER_TARGET));
    assert!(kept.astray());
    assert_eq!(kept.left_by(), Some(Own::Upscale));
    assert_eq!(kept.back(0), Some(RENDER_TARGET));
    kept.returned(WHOLE, RENDER_TARGET);
    assert!(!kept.astray() && kept.left_by().is_none());
    kept.moved(WHOLE, COMMON, Own::Item);
    kept.stated(WHOLE, UNORDERED_ACCESS);
    assert!(!kept.astray());
    assert_eq!(kept.title_of(WHOLE), Some(UNORDERED_ACCESS));
    assert_eq!(kept.layout_of(WHOLE), Some(UNORDERED_ACCESS));
    let mut apart = Kept::new(COMMON, [2, 1, 1]);
    apart.moved([1, 0, 0, 0, 0, 0], COPY_SOURCE, Own::AliasFill);
    assert_eq!((apart.back(0), apart.back(1)), (None, Some(COMMON)));
    assert_eq!(apart.at(1), COPY_SOURCE);
    apart.stated([1, 0, 0, 0, 0, 0], RENDER_TARGET);
    assert!(!apart.astray());
    assert_eq!(apart.ranges().len(), 2);
    let mut met = Kept::new(COMMON, [2, 1, 1]);
    met.moved(WHOLE, GENERIC_READ, Own::Upscale);
    met.stated([0, 0, 0, 0, 0, 0], RENDER_TARGET);
    assert!(met.astray());
    met.stated([1, 0, 0, 0, 0, 0], COMMON);
    assert!(!met.astray() && met.left_by().is_none());
    let mut given = Kept::new(UNDEFINED, [1, 1, 1]);
    given.moved(WHOLE, COMMON, Own::Upscale);
    assert!(!given.astray());
    assert_eq!(given.back(0), None);
    let mut heard = Kept::new(RENDER_TARGET, [1, 1, 1]);
    heard.heard(WHOLE, UNORDERED_ACCESS);
    assert_eq!(heard.heard_at(0), UNORDERED_ACCESS);
    assert_eq!(heard.layout_of(WHOLE), Some(RENDER_TARGET));
}
