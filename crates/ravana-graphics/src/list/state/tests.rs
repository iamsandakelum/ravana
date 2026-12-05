//! Target records copied at the title's call stand for their slots.

use super::kept_records;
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
