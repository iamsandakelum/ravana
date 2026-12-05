//! What a rewritten slot keeps showing, with values of its own.

use super::{Kin, keeps, kin};
use crate::descriptor::view::TitleView;

/// A placed shader view of a 2D texture `width` by `height` in `format`,
/// its view of dimension `dimension`, at `address`.
fn placed(width: u32, height: u32, format: u32, dimension: u32, address: u64) -> TitleView {
    let mut resource = [0_u32; 14];
    resource[0] = 3;
    resource[3] = 1;
    resource[4] = width;
    resource[6] = height;
    resource[8] = format;
    let mut view = [0_u32; 16];
    view[0] = format;
    view[1] = dimension;
    view[10] = u32::try_from(address & u64::from(u32::MAX)).unwrap();
    view[11] = u32::try_from(address >> 32).unwrap();
    TitleView::Placed {
        unordered: false,
        resource,
        view,
    }
}

/// The same placed texture is kin Same; one of its description elsewhere
/// Moved; the same format and dimension in another size of the same
/// shape Sized; another shape Other; another view dimension or a buffer
/// Unlike. Same, Moved and Sized are kept at the default keeping, Other
/// only at 2, Unlike never.
#[test]
fn rewritten_slots_keep_their_kin() {
    let shown = placed(256, 128, 28, 4, 0x1_0000_0000);
    let elsewhere = placed(256, 128, 28, 4, 0x2_0000_0000);
    let larger = placed(512, 256, 28, 4, 0x3_0000_0000);
    let wider = placed(512, 128, 28, 4, 0x3_0000_0000);
    let array = placed(256, 128, 28, 5, 0x1_0000_0000);
    let TitleView::Placed {
        mut resource, view, ..
    } = shown.clone()
    else {
        unreachable!();
    };
    resource[0] = 1;
    let buffer = TitleView::Placed {
        unordered: false,
        resource,
        view,
    };
    assert_eq!(kin(&shown, &shown), Kin::Same);
    assert_eq!(kin(&shown, &elsewhere), Kin::Moved);
    assert_eq!(kin(&shown, &larger), Kin::Sized);
    assert_eq!(kin(&shown, &wider), Kin::Other);
    assert_eq!(kin(&shown, &array), Kin::Unlike);
    assert_eq!(kin(&shown, &buffer), Kin::Unlike);
    assert!(keeps(&shown, &shown) && keeps(&shown, &elsewhere) && keeps(&shown, &larger));
    assert!(!keeps(&shown, &wider) && !keeps(&shown, &array));
    assert!(Kin::Other.kept(2) && !Kin::Moved.kept(0) && Kin::Same.kept(0));
    assert!(!Kin::Unlike.kept(2));
}
