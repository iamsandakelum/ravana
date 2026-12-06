//! The game's statement that a view slot goes back to its view heap's pool
//! of single views: a lock-free push onto a list that is last in, first
//! out, with no frame count and no fence, so the slot freed last is the
//! next one handed out, while lists in flight may still pick it by an index
//! in their data.

use super::Function;

/// The slot pool's functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotFree {
    /// `desc_view_pool_free(slot)`: gives the slot whose 32-byte record is
    /// at `slot` back, storing the free list's link into the record's first
    /// four bytes; no device call, and nothing its callers read comes back.
    pub view_pool_free: Function,
}

impl SlotFree {
    /// The functions, each with its name for the log.
    pub fn functions(&self) -> [(&'static str, Function); 1] {
        [("view pool free", self.view_pool_free)]
    }

    /// Checks every function of the image at `base` with `holds`, which
    /// says whether the bytes at an address are the ones given: the first
    /// whose start differs, as its offset from the base, or `None` when
    /// all are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.functions()
            .into_iter()
            .find(|(_, function)| !holds(base + function.offset, function.start))
            .map(|(_, function)| function.offset)
    }
}

/// Build 1.0.2.1: `mov rax, rcx` then `sub rax` of the pool's base, read
/// RIP-relative.
pub(super) const SLOT_FREE_1_0_2_1: SlotFree = SlotFree {
    view_pool_free: Function {
        offset: 0x4FB_0580,
        start: &[0x48, 0x89, 0xC8, 0x48, 0x2B, 0x05, 0x5E, 0x6F, 0x63, 0x02],
        moved: &[6],
    },
};
