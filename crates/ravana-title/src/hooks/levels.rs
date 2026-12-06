//! The game's mip streaming: the decisions over which levels of each
//! streamed texture are held, the swap that gives a texture its new
//! levels, the functions that put levels into memory and take them out,
//! and the globals they keep.

use super::Function;

/// The mip streaming's functions and globals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MipLevels {
    /// `add_entry(job, texinfo, target, prio) -> 0 added, 1 past the job's
    /// pages, 2 its ring full`.
    pub add_entry: Function,
    /// `eligible(class, slot, job, target, force) -> bool`, the fifth
    /// argument on the stack.
    pub eligible: Function,
    /// `lower_caps(&saved, shortfall, lo, hi)`: lowers owners' level caps
    /// for a shortfall of the budget, adding to `saved`.
    pub lower_caps: Function,
    /// `expire(map)`: the stream records' expiry.
    pub expire: Function,
    /// `handle_release(&handle)`: a stream handle let go.
    pub handle_release: Function,
    /// `record_init(...)`: a stream record made, seven arguments, the last
    /// three on the stack.
    pub record_init: Function,
    /// `set_band(owner, band)`: an owner's band, its old one at +13 bits
    /// 4 to 6.
    pub set_band: Function,
    /// `swap_in(texinfo, entry)`: the slot's texture takes the job entry's
    /// levels, the entry's first qword holding the levels it held in bits
    /// 0 to 2 and those it wants in bits 61 to 63.
    pub swap_in: Function,
    /// `residency_update(job) -> issued`: a job's drops and loads.
    pub residency_update: Function,
    /// `release_levels(texinfo, entry)`: the old levels' memory let go
    /// after a swap.
    pub release_levels: Function,
    /// `release_ready(class key, levels, old memory) -> bool`.
    pub release_ready: Function,
    /// `drop_ready(texinfo, levels) -> bool`.
    pub drop_ready: Function,
    /// `slot_free_memory(texinfo, &texture) -> texture`.
    pub slot_free_memory: Function,
    /// `readback_once()`: the one streamed texture the processor reads.
    pub readback_once: Function,
    /// `rewrite_view(view, first level, mode)`.
    pub rewrite_view: Function,
    /// A byte, the streaming's pressure.
    pub pressure: usize,
    /// The pointer to the slots, 16 bytes each, a texinfo's +6 their index.
    pub slots: usize,
    /// The class table, 56 bytes an entry.
    pub classes: usize,
}

/// Build 1.0.2.1.
pub(super) const MIP_LEVELS_1_0_2_1: MipLevels = MipLevels {
    add_entry: Function {
        offset: 0xF_CFB0,
        start: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55],
        moved: &[],
    },
    eligible: Function {
        offset: 0xF_CF00,
        start: &[0x56, 0x57, 0x81, 0xE1, 0xFF, 0x0F, 0x00, 0x00],
        moved: &[],
    },
    lower_caps: Function {
        offset: 0x3E4_5000,
        start: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55],
        moved: &[],
    },
    expire: Function {
        offset: 0x4E4_63F0,
        start: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55],
        moved: &[],
    },
    handle_release: Function {
        offset: 0x4E3_AF50,
        start: &[0x56, 0x48, 0x83, 0xEC, 0x20],
        moved: &[],
    },
    record_init: Function {
        offset: 0x51A_C1F0,
        start: &[0x41, 0x56, 0x56, 0x57, 0x55],
        moved: &[],
    },
    set_band: Function {
        offset: 0x4DA_C230,
        start: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57],
        moved: &[],
    },
    swap_in: Function {
        offset: 0x43C_4BF0,
        start: &[0x56, 0x57, 0x55, 0x53, 0x0F, 0xB7, 0x41, 0x06],
        moved: &[],
    },
    residency_update: Function {
        offset: 0x12_2CE0,
        start: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54],
        moved: &[],
    },
    release_levels: Function {
        offset: 0x12_1C70,
        start: &[0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28],
        moved: &[],
    },
    release_ready: Function {
        offset: 0x4FD_2620,
        start: &[0x56, 0x48, 0x83, 0xEC, 0x20, 0x4C, 0x89, 0xC6],
        moved: &[],
    },
    drop_ready: Function {
        offset: 0x4FD_26E0,
        start: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53],
        moved: &[],
    },
    slot_free_memory: Function {
        offset: 0x516_B5D0,
        start: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53],
        moved: &[],
    },
    readback_once: Function {
        offset: 0x12_3730,
        start: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53],
        moved: &[],
    },
    rewrite_view: Function {
        offset: 0x4EC_C510,
        start: &[0x41, 0x56, 0x56, 0x57, 0x55, 0x53],
        moved: &[],
    },
    pressure: 0x98C_C2A6,
    slots: 0x9C3_E108,
    classes: 0x9C3_E1D0,
};

impl MipLevels {
    /// The decisions observed, with the swap, each with its name for the
    /// log, in the order their counts are kept.
    pub fn observed(&self) -> [(&'static str, Function); 8] {
        [
            ("job entry", self.add_entry),
            ("eligibility", self.eligible),
            ("cap lowering", self.lower_caps),
            ("record expiry", self.expire),
            ("handle release", self.handle_release),
            ("record made", self.record_init),
            ("band set", self.set_band),
            ("swap", self.swap_in),
        ]
    }

    /// Every function, observed or to be taken over, each with its name for
    /// the log.
    pub fn functions(&self) -> [(&'static str, Function); 15] {
        let observed = self.observed();
        [
            observed[0],
            observed[1],
            observed[2],
            observed[3],
            observed[4],
            observed[5],
            observed[6],
            observed[7],
            ("residency update", self.residency_update),
            ("level release", self.release_levels),
            ("release check", self.release_ready),
            ("drop check", self.drop_ready),
            ("slot memory release", self.slot_free_memory),
            ("one readback", self.readback_once),
            ("view rewrite", self.rewrite_view),
        ]
    }

    /// Checks every function of the image at `base` with `holds`: the first
    /// whose start differs, as its offset from the base, or `None` when all
    /// are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.functions()
            .into_iter()
            .find(|(_, function)| !holds(base + function.offset, function.start))
            .map(|(_, function)| function.offset)
    }
}
