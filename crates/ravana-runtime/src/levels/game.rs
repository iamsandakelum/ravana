//! The game's mip streaming as the card levels read and write it: its class
//! table, slots, jobs with their rings of entries, the memory field of its
//! textures, the functions of its the card levels call, and the token layer
//! the tokens come from. Every place is an address, so tests stand the
//! game's memory up in buffers of their own and its functions in fakes.

use std::sync::atomic::AtomicU8;

use ravana_graphics::resource::tokens::Layer;

/// The bits of a job entry's first word that hold its texinfo's address.
pub(super) const TEXINFO_BITS: u64 = 0x1FFF_FFFF_FFFF_FFF8;

/// A value of `T` at `at`, any alignment.
///
/// # Safety
///
/// `at` is readable for `T`.
pub(super) unsafe fn peek<T: Copy>(at: usize) -> T {
    unsafe { std::ptr::with_exposed_provenance::<T>(at).read_unaligned() }
}

/// Writes `value` at `at`, any alignment.
///
/// # Safety
///
/// `at` is writable for `T`.
pub(super) unsafe fn poke<T>(at: usize, value: T) {
    unsafe { std::ptr::with_exposed_provenance_mut::<T>(at).write_unaligned(value) };
}

/// The game's functions the card levels call.
#[derive(Debug, Clone, Copy)]
pub(super) struct Calls {
    /// `pool_release(bytes)`.
    pub(super) pool_release: unsafe extern "system" fn(u64) -> u64,
    /// `round_size(bytes) -> bytes`.
    pub(super) round_size: unsafe extern "system" fn(u64) -> u64,
    /// `file_offset(texinfo, level entry) -> offset`.
    pub(super) file_offset: unsafe extern "system" fn(u64, u64) -> u64,
    /// `file_object(file index) -> file`.
    pub(super) file_object: unsafe extern "system" fn(u64) -> u64,
    /// `read_to_address(file, offset, destination, destination offset,
    /// bytes)`.
    pub(super) read: unsafe extern "system" fn(u64, u64, u64, u64, u64) -> u64,
    /// `issued_seq() -> sequence`.
    pub(super) issued_seq: unsafe extern "system" fn() -> u64,
    /// `create(owner, description, cpu, mapping, placement, bind, gpu,
    /// clear, packed, existing) -> texture`.
    pub(super) create:
        unsafe extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64,
    /// `name_hash(texinfo) -> hash`.
    pub(super) name_hash: unsafe extern "system" fn(u64) -> u64,
    /// `take_storage(texture, from)`.
    pub(super) take_storage: unsafe extern "system" fn(u64, u64) -> u64,
    /// `release_ref(texture)`.
    pub(super) release_ref: unsafe extern "system" fn(u64) -> u64,
    /// `set_min_mip(texture, 2, first)`.
    pub(super) set_min_mip: unsafe extern "system" fn(u64, u64, u64) -> u64,
    /// `slot_set_min_mip(slot index, first)`.
    pub(super) slot_set_min_mip: unsafe extern "system" fn(u64, u64) -> u64,
    /// `class_level_bytes(class key, level entry) -> bytes`.
    pub(super) class_level_bytes: unsafe extern "system" fn(u64, u64) -> u64,
    /// `requested_bytes(class key, slot index) -> bytes`.
    pub(super) requested_bytes: unsafe extern "system" fn(u64, u64) -> u64,
    /// `push_free(texinfo)`.
    pub(super) push_free: unsafe extern "system" fn(u64) -> u64,
    /// `d3d_description(out, description, bind, swizzle)`.
    pub(super) d3d_description: unsafe extern "system" fn(u64, u64, u64, u64) -> u64,
}

/// Where the game keeps what the card levels read and write, and the
/// layer their tokens come from.
#[derive(Debug, Clone, Copy)]
pub(super) struct Game {
    /// The functions called.
    pub(super) calls: Calls,
    /// The class table.
    pub(super) classes: usize,
    /// The pointer to the slots.
    pub(super) slots: usize,
    /// The head of the jobs pending.
    pub(super) jobs_pending: usize,
    /// The head of the jobs reading.
    pub(super) jobs_reading: usize,
    /// The tail of the jobs reading.
    pub(super) jobs_tail: usize,
    /// The mip files' records.
    pub(super) files: usize,
    /// The token layer.
    pub(super) tokens: &'static Layer,
}

impl Game {
    /// The class of the texinfo at `texinfo`, by the low 12 bits of its
    /// key.
    pub(super) fn class(&self, texinfo: usize) -> Class {
        let key = unsafe { peek::<u32>(texinfo) };
        self.class_of(key)
    }

    /// The class of key `key`.
    pub(super) fn class_of(&self, key: u32) -> Class {
        Class(self.classes + 56 * usize::try_from(key & 0xFFF).unwrap_or(0))
    }

    /// The slot of the texinfo at `texinfo`, by its index at +6.
    pub(super) fn slot(&self, texinfo: usize) -> Slot {
        let base = unsafe { peek::<usize>(self.slots) };
        let index = usize::from(unsafe { peek::<u16>(texinfo + 6) });
        Slot(base + 16 * index)
    }

    /// The pool's use less `bytes`.
    pub(super) fn pool_release(&self, bytes: u64) {
        unsafe { (self.calls.pool_release)(bytes) };
    }

    /// `bytes` as the pool hands them out.
    pub(super) fn round_size(&self, bytes: u32) -> u32 {
        let rounded = unsafe { (self.calls.round_size)(u64::from(bytes)) };
        u32::try_from(rounded & u64::from(u32::MAX)).unwrap_or(0)
    }

    /// The texinfo's name hash.
    pub(super) fn name_hash(&self, texinfo: usize) -> u64 {
        unsafe { (self.calls.name_hash)(texinfo as u64) }
    }
}

/// A class table entry, 56 bytes.
#[derive(Debug, Clone, Copy)]
pub(super) struct Class(pub(super) usize);

impl Class {
    /// Its key.
    pub(super) fn key(self) -> u32 {
        unsafe { peek(self.0) }
    }

    /// Its second word: its level entries in bits 0 to 2, the levels that
    /// reload whole in bits 24 to 26, and a whole swap's late view in bit
    /// 27.
    fn word(self) -> u32 {
        unsafe { peek(self.0 + 4) }
    }

    /// The levels that reload whole.
    pub(super) fn whole(self) -> u32 {
        self.word() >> 24 & 7
    }

    /// Whether a whole swap's view moves at the release, not at the swap.
    pub(super) fn late_view(self) -> bool {
        self.word() & 0x800_0000 != 0
    }

    /// Its level entries.
    pub(super) fn entries(self) -> u32 {
        (self.word() & 7) + u32::from(self.key() >= 0x1000_0000)
    }

    /// The level entry where a count of `levels` levels starts.
    pub(super) fn first(self, levels: u32) -> u32 {
        self.entries().wrapping_sub(levels)
    }

    /// The 16-bit word at `offset` of entry `entry` of a table at
    /// `table`, past four entries none.
    fn table(self, table: usize, entry: u32) -> u16 {
        let at = usize::try_from(entry).unwrap_or(usize::MAX);
        if at >= 4 {
            return 0;
        }
        unsafe { peek(self.0 + table + 2 * at) }
    }

    /// Where level entry `entry` lies in the full layout, in 4 KiB pages.
    pub(super) fn offset(self, entry: u32) -> u32 {
        u32::from(self.table(24, entry))
    }

    /// The 4 KiB pages of level entry `entry`; for a whole set, of the set
    /// from that entry on.
    pub(super) fn pages(self, entry: u32) -> u32 {
        u32::from(self.table(32, entry))
    }

    /// Its slices.
    pub(super) fn slices(self) -> u32 {
        u32::from(unsafe { peek::<u16>(self.0 + 40) })
    }

    /// The pages from one slice to the next.
    pub(super) fn stride(self) -> u32 {
        u32::from(unsafe { peek::<u16>(self.0 + 42) })
    }

    /// The full texture's bytes.
    pub(super) fn size(self) -> u32 {
        unsafe { peek(self.0 + 44) }
    }

    /// The in-place base: where an in-place texture's view starts.
    pub(super) fn base(self) -> u32 {
        u32::from(unsafe { peek::<u16>(self.0 + 48) })
    }

    /// Its texture description, at +8.
    pub(super) fn description(self) -> usize {
        self.0 + 8
    }
}

/// A slot, 16 bytes: its texture, whether something else holds it, its
/// swaps pending and its levels requested and resident.
#[derive(Debug, Clone, Copy)]
pub(super) struct Slot(pub(super) usize);

impl Slot {
    /// Its texture.
    pub(super) fn texture(self) -> u64 {
        unsafe { peek(self.0) }
    }

    /// Puts `texture` in as its texture.
    pub(super) fn set_texture(self, texture: u64) {
        unsafe { poke(self.0, texture) };
    }

    /// Whether something else holds its texture, so a drop keeps it.
    pub(super) fn held_elsewhere(self) -> bool {
        (unsafe { peek::<u32>(self.0 + 8) }) != 0
    }

    /// Its swaps pending, which the game changes with locked
    /// instructions.
    pub(super) fn pending(self) -> &'static AtomicU8 {
        unsafe { AtomicU8::from_ptr(std::ptr::with_exposed_provenance_mut(self.0 + 11)) }
    }

    /// Its levels requested.
    pub(super) fn requested(self) -> u32 {
        u32::from(unsafe { peek::<u8>(self.0 + 12) })
    }

    /// Puts `levels` in as its levels requested.
    pub(super) fn set_requested(self, levels: u32) {
        unsafe { poke(self.0 + 12, levels.to_le_bytes()[0]) };
    }

    /// Its levels resident.
    pub(super) fn resident(self) -> u32 {
        u32::from(unsafe { peek::<u8>(self.0 + 14) })
    }

    /// Puts `levels` in as its levels resident.
    pub(super) fn set_resident(self, levels: u32) {
        unsafe { poke(self.0 + 14, levels.to_le_bytes()[0]) };
    }

    /// The first level its views show for `class`: where the fewer of its
    /// requested and resident levels start, or 15, the coarsest alone, for
    /// none.
    pub(super) fn shown(self, class: Class) -> u32 {
        let levels = self.requested().min(self.resident());
        if levels == 0 { 15 } else { class.first(levels) }
    }
}

/// A job entry, 16 bytes: its levels held and wanted with its texinfo, and
/// its memory.
#[derive(Debug, Clone, Copy)]
pub(super) struct Entry(pub(super) usize);

impl Entry {
    /// Its first word.
    pub(super) fn levels(self) -> u64 {
        unsafe { peek(self.0) }
    }

    /// Its texinfo's address.
    pub(super) fn texinfo(self) -> usize {
        usize::try_from(self.levels() & TEXINFO_BITS).unwrap_or(0)
    }

    /// The levels it holds now.
    pub(super) fn held(self) -> u32 {
        u32::try_from(self.levels() & 7).unwrap_or(0)
    }

    /// The levels it wants.
    pub(super) fn wanted(self) -> u32 {
        u32::try_from(self.levels() >> 61).unwrap_or(0)
    }

    /// Its memory.
    pub(super) fn memory(self) -> u64 {
        unsafe { peek(self.0 + 8) }
    }

    /// Puts `memory` in as its memory.
    pub(super) fn set_memory(self, memory: u64) {
        unsafe { poke(self.0 + 8, memory) };
    }
}

/// The memory field of the texture at `texture`.
pub(super) fn memory_of(texture: u64) -> u64 {
    unsafe { peek(usize::try_from(texture).unwrap_or(0) + 0x18) }
}

/// Puts `memory` in as the memory field of the texture at `texture`.
pub(super) fn set_memory_of(texture: u64, memory: u64) {
    unsafe { poke(usize::try_from(texture).unwrap_or(0) + 0x18, memory) };
}
