//! The game's clearing of a large object: five loops zero its 64-byte
//! lines from +0x40 to +0x7440 with `CLZERO`, one run after another, then
//! two 32-byte runs at +0xDA40 and +0xDAC0 take zeros, a store fence
//! follows, and the mask at +0x20 takes `0xFF_FFFF_FFFF`. A processor
//! without `CLZERO` faults once a loop on it.

use super::Function;

/// The clearing's function and the bytes that tell it is the one known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Zeroing {
    /// `clear(object)`, a leaf of the game's own.
    pub clear: Function,
    /// Each loop's `CLZERO`, as an offset from the image's base.
    pub loops: [usize; 5],
    /// The stores after the loops, as an offset from the image's base.
    pub tail: usize,
    /// Their bytes: the zero register, the mask, the two 32-byte stores,
    /// the fence, the mask's store, and the return.
    pub tail_bytes: &'static [u8],
}

/// Build 1.0.2.1.
pub(super) const ZEROING_1_0_2_1: Zeroing = Zeroing {
    clear: Function {
        offset: 0x4E8_AA10,
        start: &[
            0x48, 0x8D, 0x41, 0x40, 0x4C, 0x8D, 0x91, 0xC0, 0x39, 0x00, 0x00, 0x4C, 0x8D, 0x89,
            0x40, 0x55, 0x00, 0x00,
        ],
        moved: &[],
    },
    loops: [0x4E8_AA70, 0x4E8_AA90, 0x4E8_AAB0, 0x4E8_AAD0, 0x4E8_AAF0],
    tail: 0x4E8_AAFC,
    tail_bytes: &[
        0xC5, 0xF8, 0x57, 0xC0, 0x48, 0xB8, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0xC5,
        0xFC, 0x29, 0x81, 0x40, 0xDA, 0x00, 0x00, 0xC5, 0xFC, 0x29, 0x81, 0xC0, 0xDA, 0x00, 0x00,
        0x0F, 0xAE, 0xF8, 0x48, 0x89, 0x41, 0x20, 0xC5, 0xF8, 0x77, 0xC3,
    ],
};
