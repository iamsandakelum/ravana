//! The video player's write-back of a decoded set of planes: the decoder
//! writes the planes, texture objects of the game's, through pointers it
//! keeps, with no lock, and then this function makes the set the one the
//! frame shows. Called at the end of a frame's decode once the decode was
//! waited for.

use super::Function;

/// The player's write-back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoPlanes {
    /// `tex_bink_writeback_frame_planes(player)`: one argument; the other
    /// argument registers are passed on and its answer passed back.
    pub writeback: Function,
}

impl VideoPlanes {
    /// The functions, each with its name for the log.
    pub fn functions(&self) -> [(&'static str, Function); 1] {
        [("video write-back", self.writeback)]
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

/// The player's byte that is 0 when the player has plane textures of its
/// own.
pub const PLAYER_OWN_TEXTURES: usize = 408;

/// The player's byte that holds its state.
pub const PLAYER_STATE: usize = 452;

/// The state of a player that plays.
pub const PLAYING: u8 = 9;

/// The player's four bytes that hold the set just decoded.
pub const PLAYER_SET: usize = 108;

/// The sets a player decodes into, in turn.
pub const SETS: u32 = 3;

/// Where the player's sets of planes begin.
pub const PLAYER_PLANES: usize = 112;

/// The bytes of one set of planes.
pub const SET_BYTES: usize = 80;

/// The bytes of one plane: its pointer in the pager's window A, then four
/// bytes of its allocation, present when both are not 0.
pub const PLANE_BYTES: usize = 16;

/// The planes of a set: luma, the two chroma planes, alpha and the extra
/// plane.
pub const PLANES: usize = 5;

/// Build 1.0.2.1: `push rsi`, `push rdi`, `push rbx`, `sub rsp, 20h`.
pub(super) const VIDEO_PLANES_1_0_2_1: VideoPlanes = VideoPlanes {
    writeback: Function {
        offset: 0x532_F140,
        start: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20],
        moved: &[],
    },
};
