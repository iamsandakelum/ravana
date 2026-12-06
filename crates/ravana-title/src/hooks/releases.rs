//! The game's statements that streamed memory is given back, while its own
//! streaming pager runs: a chunk freed alone, and a resource map's chunks
//! released. Each names memory in the pager's processor window; textures
//! the game placed there are gone from the moment the call returns, and
//! the range may be handed out again at once.

use super::Function;

/// The release statements' functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PagerReleases {
    /// `free_single_chunk(address, size, physical)`: one chunk at
    /// `address`, in window A, of `size` bytes given back.
    pub free_single_chunk: Function,
    /// `resource_map_release(manager, map)`: every chunk of a resource map
    /// given back; the map holds its virtual chunk count at byte 0, its
    /// physical chunk count at byte 1 and its page count at bytes 2 and 3,
    /// then from byte 16 its chunks of 24 bytes, the source, the
    /// destination in window A and the size, the physical ones after the
    /// virtual ones.
    pub resource_map_release: Function,
}

impl PagerReleases {
    /// The functions, each with its name for the log.
    pub fn functions(&self) -> [(&'static str, Function); 2] {
        [
            ("free single chunk", self.free_single_chunk),
            ("resource map release", self.resource_map_release),
        ]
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

/// The byte where a resource map's chunks begin.
pub const MAP_CHUNKS: usize = 16;

/// The bytes of one chunk of a resource map.
pub const MAP_CHUNK_BYTES: usize = 24;

/// Build 1.0.2.1.
pub(super) const PAGER_RELEASES_1_0_2_1: PagerReleases = PagerReleases {
    free_single_chunk: Function {
        offset: 0x4F8_EB60,
        start: &[0x48, 0x81, 0xEC, 0x98, 0x00, 0x00, 0x00],
        moved: &[],
    },
    resource_map_release: Function {
        offset: 0x4F8_EA40,
        start: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53],
        moved: &[],
    },
};
