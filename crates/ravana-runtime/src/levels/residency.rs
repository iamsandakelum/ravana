//! The residency update in the place of the game's, with the commit of new
//! levels, the drops and the making of a fresh range that only it calls: a
//! job's drops, then its loads and their reads, then the pool's count, and
//! the job moved from the pending list to the reading list, stamped with
//! the reads issued. Where the game asked its pager for a range a token is
//! handed out; a read goes into the token's open change; the pager's map
//! and unmap of a level set's pages become a change of the token's level
//! set; a free is the token's release. The pool's count stays the game's,
//! but that a small range, one whose rounded size is no multiple of
//! 64 KiB, is counted at its own size, which is kept with its token until
//! its release.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use ravana_graphics::resource::tokens::{self, Content, Kind, Range};
use ravana_title::hooks::READ_BACK_HASH;

use super::game::{Class, Entry, Game, Slot, memory_of, peek, poke, set_memory_of};

/// The size each small whole token was counted at, by its layer's address
/// and the token.
static SMALL: Mutex<Option<HashMap<(usize, u64), u32>>> = Mutex::new(None);

/// Whether a rounded size is small: not a multiple of 64 KiB, the game's
/// own test at a release.
pub(super) const fn small(size: u32) -> bool {
    size & 0xFFFF != 0
}

/// Notes `token` of `game`'s layer counted at `size`.
fn note_small(game: &Game, token: u64, size: u32) {
    SMALL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get_or_insert_with(HashMap::new)
        .insert((std::ptr::from_ref(game.tokens).addr(), token), size);
}

/// The size `token` of `game`'s layer was counted at, forgotten.
fn take_small(game: &Game, token: u64) -> Option<u32> {
    SMALL
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
        .and_then(|counted| counted.remove(&(std::ptr::from_ref(game.tokens).addr(), token)))
}

/// A 16-byte aligned block of zeros handed to the game by address, as its
/// own stack blocks are.
#[repr(C, align(16))]
struct Block<const N: usize>([u8; N]);

impl<const N: usize> Block<N> {
    /// Zeros.
    const fn new() -> Self {
        Self([0; N])
    }

    /// Its address.
    fn at(&self) -> u64 {
        self.0.as_ptr().addr() as u64
    }

    /// Its address, for the game to write.
    fn at_mut(&mut self) -> u64 {
        self.0.as_mut_ptr().addr() as u64
    }

    /// Writes `value` at `offset`.
    fn put(&mut self, offset: usize, value: u64) {
        if let Some(bytes) = self.0.get_mut(offset..offset + 8) {
            bytes.copy_from_slice(&value.to_le_bytes());
        }
    }

    /// The 32-bit word at `index`.
    fn word(&self, index: usize) -> u32 {
        self.0
            .get(4 * index..4 * index + 4)
            .and_then(|bytes| bytes.try_into().ok())
            .map_or(0, u32::from_le_bytes)
    }
}

/// What names the texinfo at `texinfo`'s content but its first level: its
/// mip file's path hash and its index in the file's texinfos; none with no
/// file record, or a texinfo before the record's.
fn content(game: &Game, texinfo: usize) -> Option<Content> {
    let file_index = usize::from(unsafe { peek::<u8>(texinfo + 4) });
    let file = unsafe { peek::<usize>(game.files + 8 * file_index) };
    if file == 0 {
        return None;
    }
    let first = unsafe { peek::<usize>(file) };
    let index = texinfo.checked_sub(first)? / 8;
    Some(Content {
        path: unsafe { peek::<u32>(file + 36) },
        index: u32::try_from(index).ok()?,
    })
}

/// A token of `kind` for the texture of the texinfo at `texinfo`, of class
/// `class`, from level entry `first`, of `size` bytes asked: its range
/// with the description the game's views carry, whether the processor
/// reads it, and whether a whole cube range's bytes are the image cut to
/// its first level.
fn hand_out(
    game: &Game,
    kind: Kind,
    texinfo: usize,
    (class, first): (Class, u32),
    size: u32,
) -> u64 {
    let mut description = Block::<56>::new();
    unsafe { (game.calls.d3d_description)(description.at_mut(), class.description() as u64, 8, 1) };
    let shape = class.description();
    let array = unsafe { peek::<u16>(shape + 4) };
    let dimension = unsafe { peek::<u8>(shape + 6) };
    let levels = u32::from(unsafe { peek::<u8>(shape + 0xA) });
    let forced = unsafe { peek::<u8>(shape + 0xC) } & 0x10 != 0;
    let array_view = unsafe { peek::<i8>(shape + 0xD) } < 0;
    let shifted = kind == Kind::Whole
        && dimension == 2
        && array < 7
        && !array_view
        && !forced
        && first != levels.wrapping_sub(1);
    let range = Range {
        kind,
        texinfo,
        class: unsafe { peek::<u64>(class.0) },
        description: std::array::from_fn(|index| description.word(index)),
        first,
        size: u64::from(size),
        cpu_read: game.name_hash(texinfo) == READ_BACK_HASH,
        shifted,
        content: content(game, texinfo),
    };
    game.tokens.hand_out(&range)
}

/// A whole token of `size` rounded bytes, a small one counted at its size
/// into `counter`.
fn hand_out_whole(
    game: &Game,
    texinfo: usize,
    (class, first): (Class, u32),
    size: u32,
    counter: &mut i32,
) -> u64 {
    let token = hand_out(game, Kind::Whole, texinfo, (class, first), size);
    if small(size) {
        note_small(game, token, size);
        *counter = counter.wrapping_add(size.cast_signed());
    }
    token
}

/// Releases `token`, a whole range the game gives back at `size` rounded
/// bytes: the bytes it was counted at when small; none when not, or when
/// it is no token.
pub(super) fn release_whole(game: &Game, token: u64, size: u32) -> Option<u32> {
    if !tokens::is_token(token) {
        super::premise("a whole range given back is no token");
        return None;
    }
    let counted = take_small(game, token);
    game.tokens.release(token);
    match counted {
        Some(bytes) => Some(bytes),
        None if small(size) => {
            super::premise("a small whole range given back was never counted");
            Some(size)
        }
        None => None,
    }
}

/// Releases `token`, an in-place range.
pub(super) fn release_in_place(game: &Game, token: u64) {
    if tokens::is_token(token) {
        game.tokens.release(token);
    } else {
        super::premise("an in-place range given back is no token");
    }
}

/// The game's texture made for a slot: `create(owner, description, 1, 2,
/// placement, 8, 0, clear, 0, 0)`, placed at `address` with a view of
/// `view` bytes.
fn create(game: &Game, owner: u64, class: Class, (address, view): (u64, u64)) -> u64 {
    let mut placement = Block::<48>::new();
    placement.put(0x10, address);
    placement.put(0x18, view);
    let clear = Block::<16>::new();
    unsafe {
        (game.calls.create)(
            owner,
            class.description() as u64,
            1,
            2,
            placement.at(),
            8,
            0,
            clear.at(),
            0,
            0,
        )
    }
}

/// Reads level entry `entry` of the texinfo at `texinfo`, `extra` bytes
/// into it, into `token`'s open change at `offset` of its range, `size`
/// bytes; none when the store answered the change, `wants` false.
fn read_into(
    game: &Game,
    (token, wants): (u64, bool),
    (texinfo, entry, extra): (usize, u32, u32),
    (offset, size): (u32, u32),
) {
    if !wants {
        game.tokens.not_read(u64::from(size));
        return;
    }
    let destination = game
        .tokens
        .read_into(token, u64::from(offset), u64::from(size));
    let place = unsafe { (game.calls.file_offset)(texinfo as u64, u64::from(entry)) };
    let index = u64::from(unsafe { peek::<u8>(texinfo + 4) });
    let file = unsafe { (game.calls.file_object)(index) };
    unsafe {
        (game.calls.read)(
            file,
            place.wrapping_add(u64::from(extra)),
            destination as u64,
            0,
            u64::from(size),
        )
    };
}

/// In the place of the residency update: `job`'s drops, its loads, the
/// pool's count and its move to the reading list, the reads issued.
pub(super) fn update(game: &Game, job: usize) -> u64 {
    let mut counter = 0_i32;
    for entry in ring(job) {
        let (held, wanted) = (entry.held(), entry.wanted());
        if held > wanted && (wanted == 0 || game.class(entry.texinfo()).whole() < wanted) {
            drop_levels(game, entry, &mut counter);
        }
    }
    let out = unsafe { peek::<i32>(job + 0x7C) };
    if out < 0 {
        game.pool_release(i64::from(out.wrapping_mul(-0x1_0000)).cast_unsigned());
    }
    for entry in ring(job) {
        load(game, entry, &mut counter);
    }
    let reserved = unsafe { peek::<i32>(job + 0x78) };
    let settled = i64::from(reserved.wrapping_shl(16)).wrapping_sub(i64::from(counter));
    game.pool_release(settled.cast_unsigned());
    unsafe { poke::<u64>(job + 0x58, u64::MAX) };
    let next = unsafe { peek::<usize>(job) };
    unsafe { poke::<usize>(game.jobs_pending, next) };
    unsafe { poke::<usize>(job, 0) };
    let last = if unsafe { peek::<usize>(game.jobs_reading) } == 0 {
        game.jobs_reading
    } else {
        unsafe { peek::<usize>(game.jobs_tail) }
    };
    unsafe { poke::<usize>(last, job) };
    unsafe { poke::<usize>(game.jobs_tail, job) };
    let issued = unsafe { (game.calls.issued_seq)() };
    unsafe { poke::<u64>(job + 0x58, issued) };
    issued
}

/// The entries of `job`'s ring from its read index to its write index,
/// wrapping at its capacity.
fn ring(job: usize) -> Vec<Entry> {
    let read = unsafe { peek::<u32>(job + 0x68) };
    let write = unsafe { peek::<u32>(job + 0x6C) };
    if read == write {
        return Vec::new();
    }
    let ring = unsafe { peek::<usize>(job + 0x60) };
    let entries = unsafe { peek::<usize>(ring) };
    let capacity = unsafe { peek::<u32>(ring + 0x10) };
    let mut found = Vec::new();
    let mut at = read;
    loop {
        found.push(Entry(entries + 16 * usize::try_from(at).unwrap_or(0)));
        at += 1;
        if at == capacity {
            at = 0;
        }
        if at == write || found.len() > usize::try_from(capacity).unwrap_or(0) {
            break;
        }
    }
    found
}

/// One entry's load in the residency update: a drop to a coarser whole set
/// read again whole; a first residency, whole or in place, its texture
/// made; whole to whole, whole to in place and in place to in place, each
/// then committed.
fn load(game: &Game, entry: Entry, counter: &mut i32) {
    let texinfo = entry.texinfo();
    let class = game.class(texinfo);
    let (held, wanted, whole) = (entry.held(), entry.wanted(), class.whole());
    if held >= wanted {
        if wanted >= 1 && whole >= wanted {
            let first = class.first(wanted);
            let bytes = class.pages(first) << 12;
            let size = game.round_size(bytes);
            let token = hand_out_whole(game, texinfo, (class, first), size, counter);
            entry.set_memory(token);
            read_into(
                game,
                (token, game.tokens.wants_reads(token)),
                (texinfo, first, 0),
                (0, bytes),
            );
            game.tokens.issued(token);
            game.slot(texinfo).set_requested(entry.wanted());
        }
        return;
    }
    let first = class.first(wanted);
    if held == 0 {
        let texture = if whole >= wanted {
            let size = game.round_size(class.pages(first) << 12);
            fresh_range(game, texinfo, (first, size, class.size()), counter)
        } else {
            let owner = game.name_hash(texinfo);
            let token = hand_out(game, Kind::InPlace, texinfo, (class, first), class.size());
            let view = u64::from(class.size().wrapping_sub(class.base()));
            create(game, owner, class, (token, view))
        };
        if texture == 0 {
            super::stop("the game's texture for a mip slot was not made");
            return;
        }
        entry.set_memory(texture);
    } else if whole >= wanted {
        let size = game.round_size(class.pages(first) << 12);
        let token = hand_out_whole(game, texinfo, (class, first), size, counter);
        entry.set_memory(token);
    } else if whole >= held {
        let token = hand_out(game, Kind::InPlace, texinfo, (class, first), class.size());
        entry.set_memory(token);
    }
    commit(game, entry.texinfo(), entry);
}

/// The fresh range of a first whole residency: a whole token of `size`
/// bytes holding the levels from entry `first`, and the game's texture
/// placed at it with a view of `view` bytes, of `size` when 0.
fn fresh_range(
    game: &Game,
    texinfo: usize,
    (first, size, view): (u32, u32, u32),
    counter: &mut i32,
) -> u64 {
    let class = game.class(texinfo);
    let owner = game.name_hash(texinfo);
    let token = hand_out_whole(game, texinfo, (class, first), size, counter);
    let view = if view == 0 { size } else { view };
    create(game, owner, class, (token, u64::from(view)))
}

/// The slot takes the job's new texture `texture`: its storage moves into
/// the slot's texture when it has one, else it is the slot's texture.
fn slot_takes(game: &Game, slot: Slot, texture: u64) {
    if slot.texture() == 0 {
        slot.set_texture(texture);
        slot.set_resident(0);
    } else {
        unsafe { (game.calls.take_storage)(slot.texture(), texture) };
    }
}

/// The reads of an entry's new levels: a whole set's in one read into its
/// whole token; in place, the new levels into the token, one read for a
/// single slice, one per level and slice for several; the token's new
/// level set set for an in-place growth; none for a change the store
/// answered; then the token's change issued.
fn commit(game: &Game, texinfo: usize, entry: Entry) {
    let slot = game.slot(texinfo);
    let (held, wanted) = (entry.held(), entry.wanted());
    if held == 0 && wanted == 0 {
        slot.set_texture(entry.memory());
        slot.set_resident(0);
        return;
    }
    let class = game.class(texinfo);
    let whole = class.whole();
    if whole >= wanted {
        let memory = entry.memory();
        let token = if memory == 0 {
            memory_of(slot.texture())
        } else if held != 0 {
            memory
        } else {
            let token = memory_of(memory);
            slot_takes(game, slot, memory);
            token
        };
        let first = class.first(entry.wanted());
        let bytes = class.pages(first) << 12;
        read_into(
            game,
            (token, game.tokens.wants_reads(token)),
            (texinfo, first, 0),
            (0, bytes),
        );
        game.tokens.issued(token);
        return;
    }
    let (token, from) = if held == 0 {
        slot_takes(game, slot, entry.memory());
        (memory_of(slot.texture()), 0)
    } else if whole < held {
        let token = memory_of(slot.texture());
        set_levels(game, token, class.first(wanted));
        (token, held)
    } else {
        (entry.memory(), 0)
    };
    commit_in_place(game, (texinfo, class), (token, from, wanted));
    game.tokens.issued(token);
}

/// The reads of an in-place growth of `token` from `from` levels to
/// `wanted` for the texinfo at `texinfo` of class `class`.
fn commit_in_place(
    game: &Game,
    (texinfo, class): (usize, Class),
    (token, from, wanted): (u64, u32, u32),
) {
    let wants = game.tokens.wants_reads(token);
    let next = class.first(from + 1);
    let start = if from == 0 { 0 } else { class.offset(next) };
    let slices = class.slices();
    if slices == 1 {
        let last = class.first(wanted);
        let bytes = class
            .pages(last)
            .wrapping_add(class.offset(last))
            .wrapping_sub(start)
            << 12;
        read_into(
            game,
            (token, wants),
            (texinfo, next, 0),
            (class.offset(next) << 12, bytes),
        );
        return;
    }
    let key = u64::from(unsafe { peek::<u32>(texinfo) });
    for levels in from + 1..=wanted {
        let at = class.first(levels);
        let part = u32::try_from(
            unsafe { (game.calls.class_level_bytes)(key, u64::from(at)) } & 0xFFF_0000,
        )
        .unwrap_or(0);
        let mut extra = 0_u32;
        for slice in 0..slices {
            let place = class
                .offset(at)
                .wrapping_add(slice.wrapping_mul(class.stride()))
                << 12;
            read_into(game, (token, wants), (texinfo, at, extra), (place, part));
            extra = extra.wrapping_add(part);
        }
    }
}

/// `token`, an in-place range, holds the levels from entry `first` on.
fn set_levels(game: &Game, token: u64, first: u32) {
    if tokens::is_token(token) {
        game.tokens.set_levels(token, first);
    } else {
        super::premise("an in-place texture's memory is no token");
    }
}

/// An entry's drop: to no level its slot texture's token given back and
/// the texture released or emptied, an in-place set dropped to fewer
/// levels its token's level set shrunk.
fn drop_levels(game: &Game, entry: Entry, counter: &mut i32) {
    let texinfo = entry.texinfo();
    let slot = game.slot(texinfo);
    let (held, wanted) = (entry.held(), entry.wanted());
    if held == 0 && wanted == 0 {
        if !slot.held_elsewhere() && slot.texture() != 0 {
            unsafe { (game.calls.release_ref)(slot.texture()) };
            slot.set_texture(0);
            slot.set_resident(0);
        }
        return;
    }
    let class = game.class(texinfo);
    let whole = class.whole();
    let keep = if whole >= held {
        if wanted != 0 {
            super::stop("a whole level set was dropped to some levels");
            return;
        }
        let size = game.round_size(class.pages(class.first(held)) << 12);
        let texture = slot.texture();
        if let Some(bytes) = release_whole(game, memory_of(texture), size) {
            *counter = counter.wrapping_sub(bytes.cast_signed());
        }
        set_memory_of(texture, 0);
        entry.memory() != 0 || slot.held_elsewhere()
    } else if wanted == 0 {
        let keep = entry.memory() != 0 || slot.held_elsewhere();
        free_texture_range(game, slot.texture());
        keep
    } else {
        let token = memory_of(slot.texture());
        set_levels(game, token, class.first(wanted));
        game.tokens.issued(token);
        if slot.resident() > wanted {
            slot.set_resident(wanted);
        }
        return;
    };
    if keep {
        unsafe { (game.calls.take_storage)(slot.texture(), 0) };
        unsafe { (game.calls.set_min_mip)(slot.texture(), 2, 0) };
    } else {
        unsafe { (game.calls.release_ref)(slot.texture()) };
        slot.set_texture(0);
    }
    slot.set_resident(0);
}

/// An in-place texture's range given back with no count: its token
/// released and its memory field cleared.
pub(super) fn free_texture_range(game: &Game, texture: u64) {
    let token = memory_of(texture);
    if token != 0 {
        release_in_place(game, token);
        set_memory_of(texture, 0);
    }
}
