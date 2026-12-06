//! The title's barriers passed whole.

use super::{ACCESS_COPY_DEST, ACCESS_COPY_SOURCE, ACCESS_UNORDERED, holds, twin_crossing};
use crate::list::barrier::layouts::{
    COMMON, DEPTH_STENCIL_READ, DEPTH_STENCIL_WRITE, DIRECT_UNORDERED_ACCESS, SHADER_RESOURCE,
    UNDEFINED, UNORDERED_ACCESS,
};

/// An entry takes a depth texture into unordered access from a layout with
/// texels, or out of it into one, a compute queue's unordered access as
/// the general one; none within or outside it, or from or to no layout.
#[test]
fn entries_cross_into_and_out_of_unordered_access() {
    assert_eq!(
        twin_crossing(DEPTH_STENCIL_WRITE, UNORDERED_ACCESS),
        Some(true)
    );
    assert_eq!(
        twin_crossing(UNORDERED_ACCESS, DEPTH_STENCIL_READ),
        Some(false)
    );
    assert_eq!(
        twin_crossing(DIRECT_UNORDERED_ACCESS, SHADER_RESOURCE),
        Some(false)
    );
    assert_eq!(twin_crossing(26, UNORDERED_ACCESS), None);
    assert_eq!(twin_crossing(UNDEFINED, UNORDERED_ACCESS), None);
    assert_eq!(twin_crossing(UNORDERED_ACCESS, UNDEFINED), None);
    assert_eq!(twin_crossing(COMMON, DEPTH_STENCIL_WRITE), None);
}

/// Unordered writes of Ravana's own are held in the unordered layouts and
/// the direct queue's common one; its other uses as the layouts say.
#[test]
fn own_uses_are_held() {
    assert!(holds(UNORDERED_ACCESS, ACCESS_UNORDERED));
    assert!(holds(18, ACCESS_UNORDERED) && holds(DIRECT_UNORDERED_ACCESS, ACCESS_UNORDERED));
    assert!(!holds(COMMON, ACCESS_UNORDERED));
    assert!(holds(COMMON, ACCESS_COPY_DEST) && !holds(SHADER_RESOURCE, ACCESS_COPY_SOURCE));
}
