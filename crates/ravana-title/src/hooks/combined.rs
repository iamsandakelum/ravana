//! The game's writes into its write-combined heap: the end of every write
//! window, the release of a buffer's memory, and the making of the rings
//! whose members the card writes or whose members are buffer objects the
//! processor writes whole. A buffer there is final from the end of a
//! write of the game's to the next, and code put in the place of these
//! functions tells when.

use super::Function;

/// The write-combined heap's functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteCombinedWrites {
    /// `fn(lock)`: the end of every write window, called even when the lock
    /// failed, its caller having cleared it.
    pub unlock: Function,
    /// `fn(parts)`: gives a buffer's memory back, the memory when the buffer
    /// owns it and its processor kind, a byte.
    pub release: Function,
    /// `fn(ring, flags, maker) -> bool`: makes a ring's two or three members
    /// on the calling thread; every buffer ring makes its members here.
    pub ring_fill: Function,
    /// The functions that make rings whose members the card writes from
    /// their making, each with at most three arguments, every one making
    /// its rings through the ring fill on its thread.
    pub card_rings: [Function; 4],
    /// The function that makes the ring whose members are buffer objects
    /// the processor writes whole despite a copy-destination bind.
    pub object_rings: [Function; 1],
    /// `fn(buffer)`: what a buffer object's destructor calls while its
    /// memory or resource is set; it passes the release the memory only
    /// when the buffer allocated it.
    pub buffer_release: Function,
}

/// Three pushes, rsi, rdi and rbx, and a frame of 96 bytes.
const PUSH_RSI_RDI_RBX_FRAME_96: &[u8] = &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x60];

/// A function at `offset` that starts with `start`, nothing in it moved.
const fn plain(offset: usize, start: &'static [u8]) -> Function {
    Function {
        offset,
        start,
        moved: &[],
    }
}

/// Build 1.0.2.1's.
pub(crate) const WRITE_COMBINED_1_0_2_1: WriteCombinedWrites = WriteCombinedWrites {
    unlock: plain(0x4E8_ABE0, &[0x49, 0x89, 0xC8, 0x48, 0x8B, 0x49, 0x10]),
    release: plain(0x4FA_FE10, &[0x56, 0x48, 0x83, 0xEC, 0x20]),
    ring_fill: plain(0x249_59D0, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54]),
    card_rings: [
        plain(
            0x5D1_58A0,
            &[0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0x80, 0x00, 0x00, 0x00],
        ),
        plain(0x22_C990, &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54]),
        plain(0x15E_1170, PUSH_RSI_RDI_RBX_FRAME_96),
        plain(0xCB_C970, &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x50]),
    ],
    object_rings: [plain(0xCB_BFE0, &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x58])],
    buffer_release: plain(0x4FA_FDB0, &[0x56, 0x48, 0x83, 0xEC, 0x40]),
};

impl WriteCombinedWrites {
    /// The functions code is put in the place of, each with its name for
    /// the log.
    pub fn functions(&self) -> [(&'static str, Function); 9] {
        [
            ("unlock", self.unlock),
            ("release of a buffer's memory", self.release),
            ("ring fill", self.ring_fill),
            ("first ring the card writes", self.card_rings[0]),
            ("second ring the card writes", self.card_rings[1]),
            ("third ring the card writes", self.card_rings[2]),
            ("fourth ring the card writes", self.card_rings[3]),
            ("ring of buffer objects", self.object_rings[0]),
            ("buffer release", self.buffer_release),
        ]
    }

    /// Checks every function of the image at `base` with `holds`, which
    /// says whether the bytes at an address are the ones given: the first
    /// whose start differs, as its offset from the base, or `None` when all
    /// are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.functions()
            .into_iter()
            .find(|(_, function)| !holds(base + function.offset, function.start))
            .map(|(_, function)| function.offset)
    }
}
