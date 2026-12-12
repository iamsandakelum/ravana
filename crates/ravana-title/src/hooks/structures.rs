//! The game's memory for its ray-tracing structures: every block of it
//! comes from one function, and every structure's memory goes back through
//! another once the card is done with it. Code put in their place hears
//! which memory holds structures and when a structure ends, and asks the
//! game's arena of bottom levels, whose block is one of those blocks,
//! whether memory going back is a range it handed out.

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
    /// The arena of bottom levels.
    pub arena: Arena,
}

/// The game's arena of bottom levels: an allocator object whose block, one
/// block of structure memory, it hands out ranges of, the first at the
/// block's own address. The give-back function sends memory the arena's
/// block holds back to the arena; the arena's block itself goes back
/// through the same function when the arena is made again, while the old
/// one is still the game's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Arena {
    /// The offset in the image of the pointer to the allocator object,
    /// null before the arena is made and after the device's end.
    pub pointer: usize,
    /// The offset of the give-back function's load of that pointer, `mov
    /// rcx, [rip + displacement]`, with its bytes, checked before the
    /// pointer is read.
    pub load: (usize, &'static [u8]),
}

/// The entry of the arena's table of methods that takes the object and an
/// address and says, in its low byte, whether the address lies in the
/// arena's block, reading the object alone: the give-back function's own
/// question.
pub const ARENA_OWNS: usize = 0xC0;

/// The entry of the arena's table of methods that takes the object and an
/// address and gives the bytes of the range the arena handed out at that
/// address, 0 where it handed out none, under a lock of the game's.
pub const ARENA_HANDED_OUT: usize = 0x48;

impl Arena {
    /// Whether the image at `base` loads the pointer where this says, as
    /// `holds` reads the bytes at an address: the load's bytes there, its
    /// displacement reaching the pointer from the instruction's end.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> bool {
        let (at, bytes) = self.load;
        let end = at.saturating_add(bytes.len());
        let reaches = bytes
            .get(3..7)
            .and_then(|word| <[u8; 4]>::try_from(word).ok())
            .map(i32::from_le_bytes)
            .and_then(|displacement| end.checked_add_signed(isize::try_from(displacement).ok()?))
            == Some(self.pointer);
        reaches && holds(base + at, bytes)
    }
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
    arena: Arena {
        pointer: 0x842_0808,
        load: (0xBF_AFBD, &[0x48, 0x8B, 0x0D, 0x44, 0x58, 0x82, 0x07]),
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
