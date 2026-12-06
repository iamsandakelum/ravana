//! The registry's events in shadow, on the card with values of their own.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::{TESTED, drain_in_shadow, event, hosted_at};
use crate::descriptor::view::TitleView;
use crate::resource::events::reads::take_counts;

/// A placed shader view of a 256 by 256 RGBA texture of nine levels at
/// `address` from level `first`.
fn placed(address: u64, first: u32) -> TitleView {
    let mut resource = [0_u32; 14];
    resource[..12].copy_from_slice(&[3, 0, 0, 0, 256, 0, 256, 1 | 9 << 16, 28, 1, 0, 0x109]);
    let mut view = [0_u32; 16];
    view[..6].copy_from_slice(&[28, 4, 0x1688, 0, first, u32::MAX]);
    view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(address >> 32).unwrap();
    TitleView::Placed {
        unordered: false,
        resource,
        view,
    }
}

/// On the card, in shadow: a placed view from its third level is a new
/// entry whose host texture holds 64 by 64 with seven levels, its bytes
/// read whole and let go at the next drain; the same view again fills the
/// same host texture again; a view from the second level is a new host
/// texture, the old one left by the registry; a view of address 0 makes no
/// entry.
#[test]
fn events_read_their_levels_in_shadow() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    if crate::host::host().is_none() {
        return;
    }
    TESTED.store(true, Ordering::Relaxed);
    let size = 512 << 10;
    let title = vec![5_u8; size + (64 << 10)];
    let address = title
        .as_ptr()
        .expose_provenance()
        .next_multiple_of(64 << 10) as u64;
    let _ = take_counts();
    event(&placed(address, 2));
    let first = hosted_at(address).unwrap();
    assert_eq!(first.shape().held(), 2);
    let host = first.shape().host();
    assert_eq!((host.width, host.height, host.mips), (64, 64, 7));
    assert_eq!(first.queued(), 1);
    drain_in_shadow();
    assert_eq!(first.queued(), 0);
    let counts = take_counts();
    assert_eq!(counts[4], 0);
    assert!(counts[0] + counts[2] > 0);
    event(&placed(address, 2));
    let again = hosted_at(address).unwrap();
    assert!(Arc::ptr_eq(&first, &again));
    assert_eq!(again.queued(), 1);
    event(&placed(address, 1));
    let levels = hosted_at(address).unwrap();
    assert!(!Arc::ptr_eq(&first, &levels));
    assert!(first.has_left());
    assert_eq!(levels.shape().held(), 1);
    drain_in_shadow();
    event(&placed(0, 2));
    assert!(hosted_at(0).is_none());
    TESTED.store(false, Ordering::Relaxed);
    drop(title);
}
