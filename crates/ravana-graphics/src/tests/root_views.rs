//! Spec 06 3.6.4 on the card: root views over the copy of a buffer object
//! of title memory. Constants bind in the copy where its buffer holds the
//! 64 KiB a constant view may read, and in a fill of what the copy holds
//! where it does not; other views bind in the copy, brought up to date to
//! its end.

use crate::draw::buffers::{Copies, ROOT_CBV_BYTES, root_view};
use crate::draw::run::CardHeaps;
use crate::list::host::{HostList, Step};
use crate::memory::table::{register, unregister};

/// The fills a list asked for: title address and bytes.
fn fills(list: &HostList) -> Vec<(u64, u64)> {
    list.steps()
        .iter()
        .filter_map(|step| match *step {
            Step::Fill { from, length, .. } => Some((from, length)),
            _ => None,
        })
        .collect()
}

/// A 96 KiB buffer object's copy holds its start with the buffer shaders
/// bind as room, no less than the copy; constants there bind in place,
/// and 80 KiB in, where the buffer holds less than 64 KiB, in a fill of
/// the 16 KiB the copy holds; a shader-resource view binds in place.
#[test]
fn binds_root_views_over_a_copy() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let length: u64 = 96 << 10;
    let mut title = vec![7_u8; usize::try_from(length).unwrap()];
    let base = title.as_mut_ptr().expose_provenance() as u64;
    let object = 0x5150_0096_usize;
    register(base, length, object);
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: [0, 0],
    };
    let start = card.locate(base).unwrap();
    assert_eq!(start.rest, length);
    assert!(start.room >= length);
    assert_eq!(root_view(base, true, None, &mut card), Some(start.gpu));
    assert_eq!(
        root_view(base + 0x100, false, None, &mut card),
        Some(start.gpu + 0x100)
    );
    let late = base + (80 << 10);
    let held = card.locate(late).unwrap();
    assert_eq!(held.gpu, start.gpu + (80 << 10));
    assert!(held.room < ROOT_CBV_BYTES);
    let filled = root_view(late, true, None, &mut card).unwrap();
    assert_ne!(filled, held.gpu);
    assert_eq!(fills(&list), [(late, 16 << 10)]);
    drop(list);
    unregister(base, object);
    drop(title);
}
