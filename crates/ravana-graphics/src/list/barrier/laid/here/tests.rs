//! What a list knows of a laid copy where it has got to.

use super::{Here, How, Spot};
use crate::list::barrier::laid::own::Own;
use crate::list::barrier::layouts::{
    COMMON, DEPTH_STENCIL_WRITE, DIRECT_GENERIC_READ, GENERIC_READ, RENDER_TARGET,
    UNORDERED_ACCESS, WHOLE,
};

/// A list that names a copy nowhere knows nothing of it; its own work's
/// start is chosen, its brackets keep that choice, and the title's barrier
/// states the layout after it, whatever the list knew before.
#[test]
fn own_work_chooses_and_the_title_states() {
    let mut here = Here::new([1, 1, 1]);
    assert_eq!(here.spots(WHOLE), [(WHOLE, Spot::Unnamed)]);
    assert_eq!(here.unnamed(|_| GENERIC_READ), [(WHOLE, GENERIC_READ)]);
    here.step(WHOLE, GENERIC_READ, How::Start(Own::Upscale));
    assert_eq!(here.unnamed(|_| COMMON), Vec::<([u32; 6], u32)>::new());
    here.step(WHOLE, COMMON, How::Own(Own::Upscale));
    here.step(WHOLE, GENERIC_READ, How::Own(Own::Upscale));
    assert_eq!(
        here.spots(WHOLE),
        [(WHOLE, Spot::Chosen(GENERIC_READ, Own::Upscale))]
    );
    here.step(
        WHOLE,
        RENDER_TARGET,
        How::Told {
            stated: UNORDERED_ACCESS,
            by: Own::Upscale,
        },
    );
    assert_eq!(here.spots(WHOLE), [(WHOLE, Spot::Stated(RENDER_TARGET))]);
}

/// Ravana's brackets on subresources a barrier of the title's stated keep
/// them stated, so the title's next barrier is never told otherwise; a
/// discard of subresources named nowhere chooses them.
#[test]
fn brackets_keep_what_the_title_stated() {
    let mut here = Here::new([1, 1, 1]);
    here.step(WHOLE, DIRECT_GENERIC_READ, How::Title);
    here.step(WHOLE, COMMON, How::Own(Own::Upscale));
    here.step(WHOLE, DIRECT_GENERIC_READ, How::Own(Own::Upscale));
    assert_eq!(
        here.spots(WHOLE),
        [(WHOLE, Spot::Stated(DIRECT_GENERIC_READ))]
    );
    let mut discarded = Here::new([1, 1, 1]);
    discarded.step(WHOLE, RENDER_TARGET, How::Own(Own::Discard));
    assert_eq!(
        discarded.spots(WHOLE),
        [(WHOLE, Spot::Chosen(RENDER_TARGET, Own::Discard))]
    );
}

/// Subresources apart are known each by its index: a barrier of one level
/// leaves the other levels unnamed, which take the layouts given them,
/// each by its index where they differ; a range over subresources that
/// share a spot is that range whole.
#[test]
fn subresources_apart_are_known_each() {
    let mut here = Here::new([3, 1, 1]);
    here.step([1, 0, 0, 0, 0, 0], DEPTH_STENCIL_WRITE, How::Title);
    assert_eq!(
        here.spots(WHOLE),
        [
            ([0, 0, 0, 0, 0, 0], Spot::Unnamed),
            ([1, 0, 0, 0, 0, 0], Spot::Stated(DEPTH_STENCIL_WRITE)),
            ([2, 0, 0, 0, 0, 0], Spot::Unnamed),
        ]
    );
    assert_eq!(
        here.spots([1, 1, 0, 1, 0, 1]),
        [([1, 1, 0, 1, 0, 1], Spot::Stated(DEPTH_STENCIL_WRITE))]
    );
    let unnamed = here.unnamed(|index| if index == 0 { GENERIC_READ } else { COMMON });
    assert_eq!(
        unnamed,
        [
            ([0, 0, 0, 0, 0, 0], GENERIC_READ),
            ([2, 0, 0, 0, 0, 0], COMMON)
        ]
    );
    for (range, layout) in unnamed {
        here.step(range, layout, How::Start(Own::Item));
    }
    here.step(WHOLE, GENERIC_READ, How::Title);
    assert_eq!(here.spots(WHOLE), [(WHOLE, Spot::Stated(GENERIC_READ))]);
}
