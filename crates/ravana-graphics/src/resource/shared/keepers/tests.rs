//! The keeper rules' decisions: the title's first use of a member from its
//! barrier, the partners a layout counts, the histories kept out as the
//! pool is laid out, the members kept out as their copies are made, and
//! the room their copies need.

use super::super::Shares;
use super::{
    Facts, Keeper, Rules, Touch, at_making, facts_of, history, holds, touch_now, touching,
};
use crate::list::barrier::layouts::{
    COMMON, COPY_DEST, COPY_SOURCE, DEPTH_STENCIL_READ, DEPTH_STENCIL_WRITE, DIRECT_GENERIC_READ,
    DIRECT_SHADER_RESOURCE, DIRECT_UNORDERED_ACCESS, DISPLAYED, GENERIC_READ, RENDER_TARGET,
    RESOLVE_DEST, RESOLVE_SOURCE, SHADER_RESOURCE, SHADING_RATE_SOURCE, UNDEFINED,
    UNORDERED_ACCESS,
};
use crate::resource::formats::ResourceDescription;

/// A mebibyte.
const MIB: u64 = 1 << 20;

/// A member with `partners`, `partial` of them partial.
const fn facts(partners: u32, partial: u32) -> Facts {
    Facts { partners, partial }
}

/// An entry from no layout into each read layout, the direct and compute
/// queues' among them, is a read; into unordered access or the common
/// layout, an unordered write; into a layout draws, copies or resolves
/// write, the displayed layout, or no layout, neither. The title's discard,
/// or an entry from a layout, makes any of them neither.
#[test]
fn first_uses_are_told_by_the_title_s_barriers() {
    let read = [
        GENERIC_READ,
        DEPTH_STENCIL_READ,
        SHADER_RESOURCE,
        COPY_SOURCE,
        RESOLVE_SOURCE,
        SHADING_RATE_SOURCE,
        DIRECT_GENERIC_READ,
        DIRECT_SHADER_RESOURCE,
        22,
        25,
        27,
        28,
    ];
    let unordered = [
        COMMON,
        UNORDERED_ACCESS,
        18,
        DIRECT_UNORDERED_ACCESS,
        24,
        26,
        30,
    ];
    let other = [
        RENDER_TARGET,
        DEPTH_STENCIL_WRITE,
        COPY_DEST,
        RESOLVE_DEST,
        23,
        29,
        DISPLAYED,
        UNDEFINED,
    ];
    for (layouts, touch) in [
        (read.as_slice(), Touch::Read),
        (unordered.as_slice(), Touch::Unordered),
        (other.as_slice(), Touch::Other),
    ] {
        for &layout in layouts {
            assert_eq!(
                Touch::of_entry([UNDEFINED, layout], 0),
                touch,
                "layout {layout}"
            );
            assert_eq!(Touch::of_entry([UNDEFINED, layout], 1), Touch::Other);
            assert_eq!(Touch::of_entry([COMMON, layout], 0), Touch::Other);
        }
    }
    assert_eq!(
        Touch::of_entry([UNDEFINED, SHADER_RESOURCE], 2),
        Touch::Read
    );
}

/// A member counts each member it shares a byte with as a partner, and as
/// a partial one where neither holds all of the other's bytes: the first
/// and second share a mebibyte of their four and two; the third, all of
/// whose mebibyte the first holds, is a partner of the first but no
/// partial one; the fourth shares nothing.
#[test]
fn partners_and_partial_partners_are_counted() {
    let mut shares = Shares::new(4);
    shares.add(0, 1, MIB);
    shares.add(0, 2, MIB);
    let found = facts_of(&shares, &[4 * MIB, 2 * MIB, MIB, MIB]);
    assert_eq!(found, [facts(2, 1), facts(1, 1), facts(1, 0), facts(0, 0)]);
    let mut whole = Shares::new(2);
    whole.add(0, 1, 2 * MIB);
    assert_eq!(
        facts_of(&whole, &[2 * MIB, 2 * MIB]),
        [facts(1, 0), facts(1, 0)]
    );
}

/// A texture of the title's with `flags`.
fn texture_of(flags: u32) -> ResourceDescription {
    ResourceDescription {
        dimension: 3,
        width: 256,
        height: 256,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        flags,
        ..ResourceDescription::default()
    }
}

/// A texture written through unordered views, drawn to or not, with a
/// partner is a history; one with no partner, a depth texture written
/// through unordered views, a target alone, a buffer, which has no title
/// description of a texture, and any member with the rule off are not.
#[test]
fn histories_are_textures_written_through_unordered_views_with_partners() {
    let partnered = facts(1, 0);
    for flags in [0x4, 0x5] {
        assert!(history(Rules::ALL, Some(&texture_of(flags)), partnered));
        assert!(!history(Rules::ALL, Some(&texture_of(flags)), facts(0, 0)));
    }
    for flags in [0x1, 0x2, 0x6, 0x0] {
        assert!(!history(Rules::ALL, Some(&texture_of(flags)), partnered));
    }
    assert!(!history(Rules::ALL, None, partnered));
    let off = Rules {
        histories: false,
        ..Rules::ALL
    };
    assert!(!history(off, Some(&texture_of(0x4)), partnered));
}

/// As its copy is made, a member first read is kept out where it has a
/// partner, and one first written through unordered views where it has a
/// partial partner; a nested partner, no partner, any other first use or
/// the rule off keeps neither out.
#[test]
fn members_first_read_or_written_unordered_are_kept_as_their_copies_are_made() {
    assert_eq!(
        at_making(Rules::ALL, Touch::Read, facts(1, 0)),
        Some(Keeper::ReadFirst)
    );
    assert_eq!(at_making(Rules::ALL, Touch::Read, facts(0, 0)), None);
    assert_eq!(
        at_making(Rules::ALL, Touch::Unordered, facts(2, 1)),
        Some(Keeper::UnorderedFirst)
    );
    assert_eq!(at_making(Rules::ALL, Touch::Unordered, facts(2, 0)), None);
    assert_eq!(at_making(Rules::ALL, Touch::Other, facts(2, 2)), None);
    let read_off = Rules {
        read_first: false,
        ..Rules::ALL
    };
    assert_eq!(at_making(read_off, Touch::Read, facts(1, 1)), None);
    let unordered_off = Rules {
        unordered_first: false,
        ..Rules::ALL
    };
    assert_eq!(
        at_making(unordered_off, Touch::Unordered, facts(1, 1)),
        None
    );
    assert_eq!(
        at_making(unordered_off, Touch::Read, facts(1, 1)),
        Some(Keeper::ReadFirst)
    );
    assert_eq!(at_making(Rules::NONE, Touch::Read, facts(1, 1)), None);
}

/// The title's use is told to what a copy's making asks while the copy is
/// asked for, nested uses each in turn, and none after.
#[test]
fn the_touch_is_told_while_a_copy_is_asked_for() {
    assert_eq!(touch_now(), Touch::Other);
    let told = touching(Touch::Read, || {
        let inner = touching(Touch::Unordered, touch_now);
        (touch_now(), inner)
    });
    assert_eq!(told, (Touch::Read, Touch::Unordered));
    assert_eq!(touch_now(), Touch::Other);
}

/// The card's room holds a copy only where it is larger than the copy's
/// bytes, and no figures hold none.
#[test]
fn room_holds_only_what_fits_under_the_budget() {
    assert!(holds(Some(2 * MIB), MIB));
    assert!(!holds(Some(MIB), MIB));
    assert!(!holds(None, 0));
}
