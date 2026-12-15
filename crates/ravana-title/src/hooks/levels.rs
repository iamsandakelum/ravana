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
    /// argument on the stack: unless forced, false when the job's fresh
    /// loads or entries reached the game's per-frame limits for them, or
    /// its pages passed theirs. It reads the job and keeps no pointer to
    /// it.
    pub eligible: Function,
    /// The counts of a job `eligible` compares with the per-frame limits.
    pub job: JobCounts,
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
    /// `address(texture) -> address`: a texture's resource object's
    /// address, else its memory field.
    pub address: Function,
    /// `band(d2, thresholds, n, scale) -> band`: a streamed texture's band
    /// of levels, 3 its finest and one level a band, from its squared
    /// distance `d2` against `n` thresholds four times apart scaled by
    /// `scale`: 3 less the thresholds before the first over `d2 * scale`,
    /// at least 0. Every request path asks it and caps the answer by the
    /// view after.
    pub band: Function,
    /// A byte, the streaming's pressure.
    pub pressure: usize,
    /// The pointer to the slots, 16 bytes each, a texinfo's +6 their index.
    pub slots: usize,
    /// The class table, 56 bytes an entry.
    pub classes: usize,
    /// The functions the card levels call.
    pub calls: LevelCalls,
    /// The globals the card levels read and write.
    pub globals: LevelGlobals,
}

/// The counts of a mip job the eligibility check compares with the game's
/// per-frame limits, by their offsets in the job, u32 each, and the bytes
/// of the job from its start through the last the check reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobCounts {
    /// The entries the job took, against the second limit.
    pub entries: usize,
    /// The pages, against the third.
    pub pages: usize,
    /// The fresh loads, against the first.
    pub fresh: usize,
    /// The bytes the check reads of the job.
    pub bytes: usize,
}

/// The game's functions the card levels call, by their offsets from the
/// image's base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LevelCalls {
    /// `pool_release(bytes)`: the stream pool's use less `bytes`.
    pub pool_release: usize,
    /// `round_size(bytes) -> bytes`: a level set's size as the pool hands
    /// it out.
    pub round_size: usize,
    /// `file_offset(texinfo, level entry) -> offset`.
    pub file_offset: usize,
    /// `file_object(file index) -> file`.
    pub file_object: usize,
    /// `read_to_address(file, offset, destination, destination offset,
    /// bytes)`: a storage read the stream issues.
    pub read_to_address: usize,
    /// `issued_seq() -> sequence`: the stream's sequence of reads issued.
    pub issued_seq: usize,
    /// `create(owner, description, cpu, mapping, placement, bind, gpu,
    /// clear, packed, existing) -> texture`.
    pub create: usize,
    /// `name_hash(texinfo) -> hash`.
    pub name_hash: usize,
    /// `take_storage(texture, from)`: a texture takes another's storage, or
    /// lets its own go later.
    pub take_storage: usize,
    /// `release_ref(texture)`.
    pub release_ref: usize,
    /// `set_min_mip(texture, 2, first)`: a texture's views from `first`.
    pub set_min_mip: usize,
    /// `slot_set_min_mip(slot index, first)`.
    pub slot_set_min_mip: usize,
    /// `class_level_bytes(class key, level entry) -> bytes`.
    pub class_level_bytes: usize,
    /// `requested_bytes(class key, slot index) -> bytes`.
    pub requested_bytes: usize,
    /// `push_free(texinfo)`: a slot back on the free list.
    pub push_free: usize,
    /// `d3d_description(out, description, bind, swizzle)`.
    pub d3d_description: usize,
    /// `view_words(out, view)`: a view's 16 words for the device.
    pub view_words: usize,
    /// `create_srv(resource, view, slot)`.
    pub create_srv: usize,
    /// `create_placed_srv(resource words, view words, slot)`, which ends in
    /// the publishing of the slot's record.
    pub create_placed_srv: usize,
    /// `dictionary_ready(id) -> bool`.
    pub dictionary_ready: usize,
    /// `texture_by_hash(dictionary, hash) -> texture`.
    pub texture_by_hash: usize,
    /// `item_create(...) -> item`: a readback item.
    pub item_create: usize,
    /// `item_destination_free(item)`.
    pub item_destination_free: usize,
    /// `item_destructor(item)`.
    pub item_destructor: usize,
    /// `bits(format) -> bits per element`.
    pub bits: usize,
    /// The linear offset of the game's plain layout objects, their
    /// table's fourth function.
    pub linear_offset: usize,
    /// The thread's static storage made.
    pub thread_storage: usize,
}

/// The game's globals the card levels read and write, by their offsets
/// from the image's base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LevelGlobals {
    /// The class table, 56 bytes an entry.
    pub classes: usize,
    /// The pointer to the slots, 16 bytes each.
    pub slots: usize,
    /// The head of the jobs pending.
    pub jobs_pending: usize,
    /// The head of the jobs reading.
    pub jobs_reading: usize,
    /// The tail of the jobs reading.
    pub jobs_reading_tail: usize,
    /// A word, the textures with resource objects of their own.
    pub tracked: usize,
    /// The mip files' records, by a texinfo's +4.
    pub files: usize,
    /// The readback's dictionary id; its done byte, texture, item and
    /// table follow at +4, +8, +0x10 and +0x20.
    pub readback: usize,
    /// The game's thread-storage index.
    pub thread_index: usize,
}

/// The name hash of the one streamed texture the processor reads.
pub const READ_BACK_HASH: u64 = 0xC4A9_C59F_29BB_24DD;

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
    job: JobCounts {
        entries: 0x70,
        pages: 0x74,
        fresh: 0x90,
        bytes: 0x94,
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
    address: Function {
        offset: 0x4EC_C8F0,
        start: &[0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xC8],
        moved: &[],
    },
    band: Function {
        offset: 0x4F5_0520,
        start: &[0x45, 0x85, 0xC0, 0x74, 0x2C],
        moved: &[],
    },
    pressure: 0x98C_C2A6,
    slots: 0x9C3_E108,
    classes: 0x9C3_E1D0,
    calls: LevelCalls {
        pool_release: 0x221_C130,
        round_size: 0x4FD_2840,
        file_offset: 0x4ED_31E0,
        file_object: 0x55C_4FE0,
        read_to_address: 0x19_41B0,
        issued_seq: 0x19_40C0,
        create: 0x520_4E60,
        name_hash: 0x50E_2130,
        take_storage: 0x545_4CA0,
        release_ref: 0x4FB_0380,
        set_min_mip: 0x555_EB70,
        slot_set_min_mip: 0x4EC_C4F0,
        class_level_bytes: 0x3BD_D2C0,
        requested_bytes: 0x43C_5080,
        push_free: 0x516_B6B0,
        d3d_description: 0x4EC_C7F0,
        view_words: 0x4EC_C890,
        create_srv: 0x16_4EE0,
        create_placed_srv: 0x4EC_C800,
        dictionary_ready: 0x4E3_EE00,
        texture_by_hash: 0x2E_7220,
        item_create: 0x5CA_C460,
        item_destination_free: 0x1F7_9130,
        item_destructor: 0x18E_F680,
        bits: 0x4D9_F3C0,
        linear_offset: 0x248_4B50,
        thread_storage: 0x55D_B994,
    },
    globals: LevelGlobals {
        classes: 0x9C3_E1D0,
        slots: 0x9C3_E108,
        jobs_pending: 0x9C3_D808,
        jobs_reading: 0x9C3_D818,
        jobs_reading_tail: 0x9C3_D820,
        tracked: 0xA94_3AB8,
        files: 0x929_CF20,
        readback: 0x8D4_2B40,
        thread_index: 0x6E0_8B2C,
    },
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

    /// The functions the card levels take the place of, and the address
    /// getter they watch, each with its name for the log.
    pub fn replaced(&self) -> [(&'static str, Function); 9] {
        [
            ("residency update", self.residency_update),
            ("level release", self.release_levels),
            ("release check", self.release_ready),
            ("drop check", self.drop_ready),
            ("swap", self.swap_in),
            ("slot memory release", self.slot_free_memory),
            ("one readback", self.readback_once),
            ("view rewrite", self.rewrite_view),
            ("address", self.address),
        ]
    }

    /// The offsets of every function the card levels call, and of the one
    /// whose address the reader compares.
    #[cfg(test)]
    pub(crate) fn called(&self) -> [usize; 27] {
        let c = &self.calls;
        [
            c.pool_release,
            c.round_size,
            c.file_offset,
            c.file_object,
            c.read_to_address,
            c.issued_seq,
            c.create,
            c.name_hash,
            c.take_storage,
            c.release_ref,
            c.set_min_mip,
            c.slot_set_min_mip,
            c.class_level_bytes,
            c.requested_bytes,
            c.push_free,
            c.d3d_description,
            c.view_words,
            c.create_srv,
            c.create_placed_srv,
            c.dictionary_ready,
            c.texture_by_hash,
            c.item_create,
            c.item_destination_free,
            c.item_destructor,
            c.bits,
            c.linear_offset,
            c.thread_storage,
        ]
    }

    /// Checks every function of the image at `base` with `holds`, those
    /// watched, those taken over and the address getter: the first whose
    /// start differs, as its offset from the base, or `None` when all are
    /// as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.functions()
            .into_iter()
            .chain(std::iter::once(("address", self.address)))
            .find(|(_, function)| !holds(base + function.offset, function.start))
            .map(|(_, function)| function.offset)
    }
}
