//! The swap and what follows it, in the place of the game's: the slot's
//! texture takes a job's levels, the old memory is given back after it
//! with the pool's count and the slot's counters, the questions whether a
//! release or a drop may go answered from the tokens' reads still to land
//! where the game asked whether pages were pinned for reading, and a slot's
//! memory freed. A token is kept as it is where the game rounded an old
//! in-place address down to 64 KiB.

use std::sync::atomic::Ordering;

use ravana_graphics::resource::tokens;

use super::game::{Entry, Game, memory_of, peek, poke, set_memory_of};
use super::residency::{free_texture_range, release_in_place, release_whole, small};

/// In the place of the swap: the slot's texture takes the entry's levels.
/// A whole set, or a switch between whole and in place, puts the entry's
/// token in the texture's memory field with its pitch and count, the entry
/// keeping the old memory for its release; otherwise the counters move.
/// The view moves as the game's does.
pub(super) fn swap_in(game: &Game, texinfo: usize, entry: Entry) {
    let slot = game.slot(texinfo);
    let texture = slot.texture();
    if texture == 0 {
        return;
    }
    let (held, wanted) = (entry.held(), entry.wanted());
    let class = game.class(texinfo);
    let whole = class.whole();
    if held != 0 && (whole >= held || whole >= wanted) {
        let old = memory_of(texture);
        let pitch = if whole >= held {
            let bytes = if whole >= wanted {
                class.pages(class.first(wanted)) << 12
            } else {
                class.size().wrapping_sub(class.base())
            };
            bytes >> 10
        } else {
            4 * class.pages(class.first(wanted))
        };
        set_memory_of(texture, entry.memory());
        let at = usize::try_from(texture).unwrap_or(0);
        let count = unsafe { peek::<u16>(at + 0xC) };
        unsafe { poke::<u16>(at + 0xC, count & 0xF000 | 0x400) };
        unsafe { poke::<u32>(at + 8, pitch) };
        entry.set_memory(old);
        slot.pending().fetch_add(1, Ordering::SeqCst);
    } else {
        if slot.pending().load(Ordering::SeqCst) == 0 {
            slot.set_resident(entry.wanted());
        }
        entry.set_memory(0);
        slot.set_requested(entry.wanted());
    }
    if !class.late_view() || entry.memory() == 0 {
        unsafe { (game.calls.set_min_mip)(slot.texture(), 2, u64::from(slot.shown(class))) };
    }
}

/// In the place of the release after a swap: the old memory the entry kept
/// given back, the slot's requested levels and swaps pending moved, and at
/// the last swap pending its resident levels and view.
pub(super) fn release_levels(game: &Game, texinfo: usize, entry: Entry) {
    let held = entry.held();
    if held == 0 {
        return;
    }
    let wanted = entry.wanted();
    let slot = game.slot(texinfo);
    let class = game.class(texinfo);
    let whole = class.whole();
    let index = u64::from(unsafe { peek::<u16>(texinfo + 6) });
    if whole >= held {
        slot.set_requested(wanted);
        if slot.pending().fetch_sub(1, Ordering::SeqCst) == 1 {
            slot.set_resident(entry.wanted());
            let first = u64::from(slot.shown(class));
            if class.late_view() {
                unsafe { (game.calls.set_min_mip)(slot.texture(), 2, first) };
            } else {
                unsafe { (game.calls.slot_set_min_mip)(index, first) };
            }
        }
        let size = game.round_size(class.pages(class.first(entry.held())) << 12);
        let counted = release_whole(game, entry.memory(), size).or((!small(size)).then_some(size));
        if let Some(bytes) = counted.filter(|&bytes| bytes != 0) {
            game.pool_release(u64::from(bytes));
        }
    } else if whole >= wanted {
        slot.set_requested(wanted);
        if slot.pending().fetch_sub(1, Ordering::SeqCst) == 1 {
            slot.set_resident(entry.wanted());
            unsafe { (game.calls.slot_set_min_mip)(index, u64::from(slot.shown(class))) };
        }
        let at = class.first(entry.held());
        let bytes = ((class.offset(at) + class.pages(at)) << 12).wrapping_add(0xFFFF) & 0x3FFF_0000;
        release_in_place(game, entry.memory());
        game.pool_release(u64::from(bytes));
    }
}

/// In the place of the question whether a releasing job's old memory
/// `old` may go, for levels `levels` of the class of key `key`: yes with
/// no level held, or a set in place staying in place; else when no read
/// into its token is still to land. A value that is no token is said and
/// answered yes.
pub(super) fn release_ready(game: &Game, key: u32, levels: u64, old: u64) -> bool {
    let held = u32::try_from(levels & 7).unwrap_or(0);
    if held == 0 {
        return true;
    }
    let whole = game.class_of(key).whole();
    if whole < held && u64::from(whole) < levels >> 61 {
        return true;
    }
    if !tokens::is_token(old) {
        super::premise("a releasing job's old memory is no token");
        return true;
    }
    !game.tokens.reads_pending(old)
}

/// In the place of the question whether a drop of the texinfo at `texinfo`
/// to `levels` may go: yes with nothing held or wanted, a set in place with
/// no slices, or a whole set kept; else when no read into the slot
/// texture's token is still to land.
pub(super) fn drop_ready(game: &Game, texinfo: usize, levels: u64) -> bool {
    let held = u32::try_from(levels & 7).unwrap_or(0);
    let wanted = u32::try_from(levels >> 61).unwrap_or(0);
    if held == 0 && wanted == 0 {
        return true;
    }
    let class = game.class(texinfo);
    if class.whole() < held {
        if class.slices() == 0 {
            return true;
        }
    } else if wanted != 0 {
        return true;
    }
    let token = memory_of(game.slot(texinfo).texture());
    if !tokens::is_token(token) {
        super::premise("a dropping texture's memory is no token");
        return true;
    }
    !game.tokens.reads_pending(token)
}

/// In the place of a slot's memory freed: the texture at the slot's field
/// `field` gives back its token, a whole one with the pool's count of its
/// requested bytes, a small one at the size it was counted at; then the
/// field cleared and the slot pushed onto the free list. The texture.
pub(super) fn slot_free(game: &Game, texinfo: usize, field: usize) -> u64 {
    let texture = unsafe { peek::<u64>(field) };
    if memory_of(texture) != 0 {
        let class = game.class(texinfo);
        let slot = game.slot(texinfo);
        let requested = slot.requested();
        let in_place = if requested == 0 {
            class.whole() == 0
        } else {
            class.whole() < requested
        };
        if in_place {
            free_texture_range(game, texture);
        } else {
            let key = u64::from(unsafe { peek::<u32>(texinfo) });
            let index = u64::from(unsafe { peek::<u16>(texinfo + 6) });
            let bytes = unsafe { (game.calls.requested_bytes)(key, index) };
            let size = game.round_size(u32::try_from(bytes & u64::from(u32::MAX)).unwrap_or(0));
            let owner = slot.texture();
            let counted =
                release_whole(game, memory_of(owner), size).or((!small(size)).then_some(size));
            set_memory_of(owner, 0);
            if let Some(bytes) = counted.filter(|&bytes| bytes != 0) {
                game.pool_release(u64::from(bytes));
            }
        }
    }
    unsafe { poke::<u64>(field, 0) };
    unsafe { (game.calls.push_free)(texinfo as u64) };
    texture
}
