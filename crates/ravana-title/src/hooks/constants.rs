//! The game's uploads of constant buffers into its transient pool: each of
//! the functions that upload one, now, at a slot's deferred upload or as a
//! range its caller fills, for graphics and for compute, passes the pool's
//! allocator the alignment of the block it asks for, 16 bytes, where a
//! constant view on the PC must start on 256. Nothing else reads that
//! alignment: the allocator aligns from the pool's base, top down, a view's
//! size is rounded by other code, no two blocks are taken to be next to
//! each other, and a page that fills sooner is followed by a new one.

/// The instruction each upload passes its alignment with: `mov r8d, 10h`.
pub const ALIGN_16: [u8; 6] = [0x41, 0xB8, 0x10, 0x00, 0x00, 0x00];

/// The same instruction asking for 256 bytes: `mov r8d, 100h`.
pub const ALIGN_256: [u8; 6] = [0x41, 0xB8, 0x00, 0x01, 0x00, 0x00];

/// Where the uploads of constant buffers pass their alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConstantUploads {
    /// The offset from the image's base of each upload's [`ALIGN_16`]: the
    /// graphics and the compute slot's deferred upload, upload now and
    /// fill now.
    pub sites: &'static [usize],
}

/// Build 1.0.2.1's.
pub(super) const CONSTANT_UPLOADS_1_0_2_1: ConstantUploads = ConstantUploads {
    sites: &[
        0x4D9_F530, 0x4EE_CCD0, 0x3_78DD, 0x4_C11D, 0x248_D6ED, 0x248_D79D,
    ],
};

impl ConstantUploads {
    /// Checks every site of the image at `base` with `holds`, which says
    /// whether the bytes at an address are the ones given: the first whose
    /// bytes are not `expected`, as its offset from the base, or `None`.
    pub fn verify(
        &self,
        base: usize,
        expected: &[u8],
        holds: impl Fn(usize, &[u8]) -> bool,
    ) -> Option<usize> {
        self.sites
            .iter()
            .copied()
            .find(|&offset| !holds(base + offset, expected))
    }
}
