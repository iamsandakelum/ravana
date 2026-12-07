//! Target records copied at the title's call stand for their slots; the
//! quad sample mask holds until a pipeline is set; the newer layout's slot
//! 142 takes it.

use super::{DrawState, kept_records, set_quad_mask};
use crate::descriptor::record::{DEPTH_TAG, TARGET_TAG};
use crate::descriptor::write::{TargetRecord, target_record};

/// A slot written again after the call still reads, through the handle of
/// its copy, as it did at the call; handle 0 stays 0 and a copy is kept for
/// the depth's place too.
#[test]
fn kept_records_stand_for_their_slots() {
    let given = TargetRecord {
        tag: TARGET_TAG,
        described: 1,
        resource: 0x5151_0000,
        words: [10, 4, 0, 0, 0, 0],
    };
    let depth = TargetRecord {
        tag: DEPTH_TAG,
        ..given
    };
    let mut slots = [given, depth];
    let (colour_at, depth_at) = (
        std::ptr::from_ref(&slots[0]).expose_provenance(),
        std::ptr::from_ref(&slots[1]).expose_provenance(),
    );
    let (targets, kept_depth, kept) = kept_records(&[colour_at, 0], depth_at);
    slots = [TargetRecord::default(); 2];
    assert_eq!(unsafe { target_record(colour_at, TARGET_TAG) }, None);
    assert_eq!(targets[1], 0);
    assert_eq!(kept.len(), 3);
    assert_eq!(
        unsafe { target_record(targets[0], TARGET_TAG) },
        Some(given)
    );
    assert_eq!(unsafe { target_record(kept_depth, DEPTH_TAG) }, Some(depth));
    assert_eq!(slots, [TargetRecord::default(); 2]);
}

/// A mask leaving pixels out is kept, all ones is none, and a change counts
/// as a rebind; setting a pipeline, even the one bound, puts the mask back
/// to none, as the console's pipeline set puts back the pipeline's own.
#[test]
fn the_quad_mask_holds_until_a_pipeline_is_set() {
    let mut state = DrawState::default();
    assert_eq!(state.quad_mask, None);
    state.bind_pipeline(0x4000);
    let rebinds = state.rebinds;
    let fading = 0x0000_FFFF_FFFF_0000;
    state.bind_quad_mask(fading);
    assert_eq!(
        (state.quad_mask, state.rebinds),
        (Some(fading), rebinds + 1)
    );
    state.bind_quad_mask(fading);
    assert_eq!(state.rebinds, rebinds + 1);
    state.bind_pipeline(0x4000);
    assert_eq!((state.quad_mask, state.rebinds), (None, rebinds + 1));
    state.bind_quad_mask(!fading);
    state.bind_quad_mask(u64::MAX);
    assert_eq!(state.quad_mask, None);
    state.bind_quad_mask(0);
    assert_eq!(state.quad_mask, Some(0));
    state.bind_pipeline(0x5000);
    assert_eq!((state.quad_mask, state.pipeline), (None, 0x5000));
}

/// The newer layout's slot 142 is the quad sample mask's method; the older
/// layout has none there.
#[test]
fn slot_142_takes_the_quad_mask() {
    use crate::list::methods::{list_table, newer_only};
    let method = set_quad_mask as *const ();
    assert_eq!(newer_only::QUAD_SAMPLE_MASK, 142);
    assert_eq!(list_table(true).0[newer_only::QUAD_SAMPLE_MASK], method);
    assert!(
        list_table(false)
            .0
            .iter()
            .all(|&slot| !std::ptr::eq(slot, method))
    );
}
