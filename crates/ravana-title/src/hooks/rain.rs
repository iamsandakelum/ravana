//! The rain's height range. In rain the game draws a depth map of the
//! scene around the camera from above, the rain collision phase, and the
//! weathering's height map build makes world heights of it with the
//! phase's top and bottom, which the game tick writes together with the
//! phase's view. The phase's prepare, at the update and render sync,
//! copies the view for the depth draws but not the range, and the build
//! reads the range when the render thread records it.

use super::{CallSite, Function};

/// The rain collision phase's prepare and the height map build's two
/// reads of the phase's height range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RainRange {
    /// `prepare(phase)`: at the update and render sync, copies the phase's
    /// view for its depth draws, not its height range.
    pub prepare: Function,
    /// The build's two calls of the phase's getter, the first followed by a
    /// load of the range's top from what it returns, the second by one of
    /// its bottom.
    pub build_calls: [CallSite; 2],
    /// `phase() -> phase`, the getter both calls go to, as an offset from
    /// the image's base.
    pub getter: usize,
    /// Where the range's top and bottom lie in the phase, two floats.
    pub range_offset: usize,
}

impl RainRange {
    /// Checks the prepare's start and both calls in the image at `base`
    /// with `holds`, which says whether the bytes at an address are the
    /// ones given: the first that differs, as its offset from the base, or
    /// `None` when all are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        let [first, second] = &self.build_calls;
        [
            (self.prepare.offset, self.prepare.start),
            (first.offset, &first.bytes[..]),
            (second.offset, &second.bytes[..]),
        ]
        .into_iter()
        .find(|&(offset, bytes)| !holds(base + offset, bytes))
        .map(|(offset, _)| offset)
    }
}

/// Build 1.0.2.1's: the prepare's two pushes and frame, the build's two
/// calls of the getter.
pub(super) const RAIN_RANGE_1_0_2_1: RainRange = RainRange {
    prepare: Function {
        offset: 0x200_E050,
        start: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x38],
        moved: &[],
    },
    build_calls: [
        CallSite {
            offset: 0x359_DEFD,
            bytes: [0xE8, 0x2E, 0xB5, 0xC0, 0xFD],
        },
        CallSite {
            offset: 0x359_DF10,
            bytes: [0xE8, 0x1B, 0xB5, 0xC0, 0xFD],
        },
    ],
    getter: 0x11A_9430,
    range_offset: 0xF50,
};

#[cfg(test)]
mod tests {
    use super::RAIN_RANGE_1_0_2_1;

    /// The end of build 1.0.2.1's code, as an offset from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// The prepare lies in the code with a start a jump fits in and nothing
    /// moved, both calls lie in the code in order and go to the getter, and
    /// the check names the first part that differs.
    #[test]
    fn the_rain_range_lies_where_it_belongs() {
        let range = RAIN_RANGE_1_0_2_1;
        assert!(range.prepare.offset < CODE_END);
        assert!((5..=19).contains(&range.prepare.start.len()));
        assert_eq!(range.prepare.moved, &[] as &[usize]);
        for call in range.build_calls {
            assert!(call.offset < CODE_END);
            assert_eq!(call.bytes[0], 0xE8);
            let [_, a, b, c, d] = call.bytes;
            let rel = i32::from_le_bytes([a, b, c, d]);
            let target = (call.offset + 5).wrapping_add_signed(isize::try_from(rel).unwrap());
            assert_eq!(target, range.getter);
        }
        assert!(range.build_calls[0].offset < range.build_calls[1].offset);
        let base = 0x1_4000_0000;
        assert_eq!(range.verify(base, |_, _| true), None);
        assert_eq!(range.verify(base, |_, _| false), Some(range.prepare.offset));
        let second = base + range.build_calls[1].offset;
        assert_eq!(
            range.verify(base, |at, _| at != second),
            Some(range.build_calls[1].offset)
        );
    }
}
