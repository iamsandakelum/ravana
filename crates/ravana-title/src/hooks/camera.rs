//! The game's look input: the one function both of its player cameras,
//! the orbiting third-person one and the first-person and free one, call
//! each frame to fill their look block with the turn the look stick asks
//! for, and the block's fields Ravana reads and writes after it, to add
//! the mouse's turn.

use super::{Function, PUSH_R15_R14_RSI_RDI_RBP_RBX};

/// The look input of one build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LookInput {
    /// `fill(block, first)`: fills a camera's look block for the frame
    /// from the look stick: the heading and pitch to turn by, in radians,
    /// times the block's own factors and then its zoom's, and whether the
    /// player looks around. The cameras read the block once it returns.
    pub fill: Function,
    /// Its two calls, from the orbiting camera's update and the first-person
    /// and free camera's, each with its five bytes, checked with it.
    pub calls: [(usize, [u8; 5]); 2],
    /// The engine's clock, milliseconds, a word, which the fill writes
    /// into the block while the stick is held.
    pub engine_clock: usize,
    /// The game's frame count, a word.
    pub frame_count: usize,
}

/// Where a look block keeps the turn for the frame: the heading in radians,
/// left positive, then the pitch, up positive, two floats.
pub const TURN: usize = 0x00;

/// Where it keeps its zoom's factors on the heading and the pitch, two
/// floats, already in the turn.
pub const ZOOM: usize = 0x30;

/// Where it keeps how hard the look input is held, squared, a float: the
/// vehicles' cameras hold off swinging back while it is above 0.
pub const STRENGTH: usize = 0x8C;

/// Where it keeps when the look input was last held, on the engine's
/// clock, a word.
pub const HELD_AT: usize = 0x90;

/// Where it keeps whether the player looks around, a byte: the vehicles'
/// cameras hold off swinging back while it is set.
pub const LOOKING: usize = 0x94;

/// Build 1.0.2.1's: the fill's six pushes, its calls at the two cameras'
/// updates, and the engine's clock and frame count beside each other.
pub(super) const LOOK_INPUT_1_0_2_1: LookInput = LookInput {
    fill: Function {
        offset: 0xE4_E3D0,
        start: PUSH_R15_R14_RSI_RDI_RBP_RBX,
        moved: &[],
    },
    calls: [
        (0x322_0CD3, [0xE8, 0xF8, 0xD6, 0xC2, 0xFD]),
        (0x420_A142, [0xE8, 0x89, 0x42, 0xC4, 0xFC]),
    ],
    engine_clock: 0xABB_EF40,
    frame_count: 0xABB_EF44,
};

impl LookInput {
    /// Where the call at `site` with `bytes` leads, as an offset from the
    /// image's base.
    fn target((site, bytes): (usize, [u8; 5])) -> usize {
        let [_, a, b, c, d] = bytes;
        let offset = i32::from_le_bytes([a, b, c, d]);
        site.wrapping_add(5)
            .wrapping_add_signed(isize::try_from(offset).unwrap_or(0))
    }

    /// Checks the fill's start and both calls in the image at `base` with
    /// `holds`, which says whether the bytes at an address are the ones
    /// given: the first that differs or leads elsewhere, as its offset from
    /// the base, or `None` when all are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        if let Some(&(site, _)) = self
            .calls
            .iter()
            .find(|&&call| Self::target(call) != self.fill.offset)
        {
            return Some(site);
        }
        if !holds(base + self.fill.offset, self.fill.start) {
            return Some(self.fill.offset);
        }
        self.calls
            .iter()
            .find(|(site, bytes)| !holds(base + site, bytes))
            .map(|&(site, _)| site)
    }
}

#[cfg(test)]
mod tests {
    use super::{HELD_AT, LOOK_INPUT_1_0_2_1, LOOKING, STRENGTH, TURN, ZOOM};

    /// The end of build 1.0.2.1's code and the start of its data, as
    /// offsets from the image's base.
    const CODE_END: usize = 0x5F4_1000;

    /// See [`CODE_END`].
    const DATA_START: usize = 0x67E_2000;

    /// Where a look block's first part of its own begins: every field
    /// Ravana touches lies before it.
    const FIRST_PART: usize = 0xA0;

    /// The fill lies in the code with a start a jump fits in and nothing
    /// moved, both calls lead to it, the clock and the frame count lie in
    /// the data side by side, the block's fields keep apart before its
    /// first part, and the check names the first part that differs.
    #[test]
    fn the_look_input_lies_where_it_belongs() {
        let look = LOOK_INPUT_1_0_2_1;
        assert!(look.fill.offset < CODE_END);
        assert!((5..=19).contains(&look.fill.start.len()));
        assert_eq!(look.fill.moved, &[] as &[usize]);
        for (site, bytes) in look.calls {
            assert!(site < CODE_END);
            assert_eq!(bytes[0], 0xE8);
            let rel = i32::from_le_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
            let target = (site + 5).wrapping_add_signed(isize::try_from(rel).unwrap());
            assert_eq!(target, look.fill.offset);
        }
        assert!(look.engine_clock >= DATA_START);
        assert_eq!(look.frame_count, look.engine_clock + 4);
        const { assert!(TURN + 8 <= ZOOM && ZOOM + 8 <= STRENGTH) };
        const { assert!(STRENGTH + 4 <= HELD_AT && HELD_AT + 4 <= LOOKING) };
        const { assert!(LOOKING < FIRST_PART) };
        let base = 0x1_4000_0000;
        assert_eq!(look.verify(base, |_, _| true), None);
        assert_eq!(look.verify(base, |_, _| false), Some(look.fill.offset));
        let second = look.calls[1].0;
        assert_eq!(look.verify(base, |at, _| at != base + second), Some(second));
        let mut astray = look;
        astray.calls[0].1[1] ^= 1;
        assert_eq!(astray.verify(base, |_, _| true), Some(look.calls[0].0));
    }
}
