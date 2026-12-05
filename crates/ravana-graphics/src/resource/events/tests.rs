//! Placed views served at the title's events, with values of their own.

use super::{Kind, first_of, kind_of, takes};
use crate::descriptor::view::TitleView;

/// A placed shader view of a 2D texture of `levels` levels at `address`,
/// from level `first`.
fn placed(address: u64, levels: u32, first: u32) -> TitleView {
    let mut resource = [0; 14];
    resource[0] = 3;
    resource[4] = 256;
    resource[6] = 256;
    resource[7] = 1 | levels << 16;
    resource[8] = 28;
    resource[9] = 1;
    let mut view = [0; 16];
    view[0] = 28;
    view[1] = 4;
    view[4] = first;
    view[5] = u32::MAX;
    view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(address >> 32).unwrap();
    TitleView::Placed {
        unordered: false,
        resource,
        view,
    }
}

/// An event finds the registry new at an address with no event before;
/// the same description and first level again, the texture filled anew;
/// the same description from another level; or another description.
#[test]
fn events_find_their_kind() {
    let key = [3_u32; 14];
    let mut other = key;
    other[4] = 512;
    assert_eq!(kind_of(None, &key, 2), Kind::New);
    assert_eq!(kind_of(Some((key, 2)), &key, 2), Kind::Again);
    assert_eq!(kind_of(Some((key, 0)), &key, 2), Kind::Levels);
    assert_eq!(kind_of(Some((other, 2)), &key, 2), Kind::Other);
}

/// Placed shader views of textures at an address are served at their
/// events, from the first level a 2D view shows, held to 15; buffers,
/// unordered views and views of no memory are not, nor other views.
#[test]
fn placed_texture_views_are_events() {
    super::TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    let view = placed(0x4_0000_0000, 9, 2);
    assert!(takes(&view));
    let TitleView::Placed { view: words, .. } = view else {
        return;
    };
    assert_eq!(first_of(&words), 2);
    let mut far = words;
    far[4] = 40;
    assert_eq!(first_of(&far), 15);
    let mut array = words;
    array[1] = 5;
    assert_eq!(first_of(&array), 0);
    assert!(!takes(&placed(0, 9, 0)));
    if let TitleView::Placed { resource, view, .. } = placed(0x4_0000_0000, 9, 0) {
        let mut buffer = resource;
        buffer[0] = 1;
        assert!(!takes(&TitleView::Placed {
            unordered: false,
            resource: buffer,
            view,
        }));
        assert!(!takes(&TitleView::Placed {
            unordered: true,
            resource,
            view,
        }));
    }
    assert!(!takes(&TitleView::Constant {
        address: 0x1000,
        size: 256,
    }));
}
