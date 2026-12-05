//! The game's memory for its ray-tracing structures: every block of it
//! comes from one function, and every structure's memory goes back through
//! another once the card is done with it. Code put in their place hears
//! which memory holds structures and when a structure ends.

use super::Function;

/// The structure memory's functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StructureMemory {
    /// `fn(size) -> memory`: a block of structure memory from the
    /// write-combined heap, stopping in the debugger on none: the structure
    /// arena's block and each top level's come from it.
    pub block: Function,
    /// `fn(memory)`: gives a structure's memory back, to the structure
    /// arena when the arena holds it, else to the write-combined heap; every
    /// caller calls it once the card is done with the memory.
    pub given_back: Function,
}

/// Build 1.0.2.1's: a frame of 40 bytes and `mov dl, 1` before the
/// allocator's call, and a push and a frame of 32 bytes.
pub(crate) const STRUCTURE_MEMORY_1_0_2_1: StructureMemory = StructureMemory {
    block: Function {
        offset: 0x56A_BF90,
        start: &[0x48, 0x83, 0xEC, 0x28, 0xB2, 0x01],
        moved: &[],
    },
    given_back: Function {
        offset: 0xBF_AFB0,
        start: &[0x56, 0x48, 0x83, 0xEC, 0x20],
        moved: &[],
    },
};

impl StructureMemory {
    /// The functions code is put in the place of, each with its name for
    /// the log.
    pub fn functions(&self) -> [(&'static str, Function); 2] {
        [
            ("block of structure memory", self.block),
            ("structure memory given back", self.given_back),
        ]
    }

    /// Checks both functions of the image at `base` with `holds`, which
    /// says whether the bytes at an address are the ones given: the first
    /// whose start differs, as its offset from the base, or `None` when
    /// both are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.functions()
            .into_iter()
            .find(|(_, function)| !holds(base + function.offset, function.start))
            .map(|(_, function)| function.offset)
    }
}
