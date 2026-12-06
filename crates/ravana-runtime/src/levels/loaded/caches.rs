//! The readback caches over loaded textures, in the place of the game's: a
//! block-compressed texture's cache of level 0's texels and a wind entry's
//! caches of its texture's levels, made as the game makes them. For a
//! texture whose memory is a loaded token the item a cache reads is sized
//! as the game sizes it, with no copy asked, and holds the plain image of
//! its level in its plain-image mode, laid out at the item's pitch and kept
//! for the run, where the game's would copy the texture's memory on the
//! card.

use std::sync::{Mutex, PoisonError};

use ravana_graphics::resource::tokens::{self, Layer};

use super::super::game::{peek, poke};
use super::super::reader::{self, ReaderCalls};

/// The game's functions the caches call.
#[derive(Debug, Clone, Copy)]
pub(super) struct CacheCalls {
    /// `new16(bytes) -> memory`.
    pub(super) new16: unsafe extern "system" fn(u64) -> u64,
    /// `readback_level(texture, level, wait) -> item`.
    pub(super) readback_level: unsafe extern "system" fn(u64, u64, u64) -> u64,
    /// `item_level(texture, kind, level) -> item`.
    pub(super) item_level: unsafe extern "system" fn(u64, u64, u64) -> u64,
    /// `array_reserve(&array, count)`.
    pub(super) array_reserve: unsafe extern "system" fn(u64, u64) -> u64,
}

/// The tag a wind cache's 256 slots start with: no texel yet.
const NO_TEXEL: u64 = 0xDEAD_BEEF_DEAD_BEEF;

/// Plain images handed to the game's items, kept for the run, as the
/// game's caches keep the items.
static KEPT: Mutex<Vec<Vec<u8>>> = Mutex::new(Vec::new());

/// A readback item of level `level` of the texture at `texture`, whose
/// memory is the loaded token `token`, holding the level's plain image in
/// its plain-image mode: sized as the game sizes one, the sizing's read of
/// the token said to be a readback, with no copy asked; zeros where the
/// layer has no image or the item no plain layout (said). None where the
/// game made no item.
fn token_item(
    calls: &CacheCalls,
    reading: &ReaderCalls,
    layer: &Layer,
    (texture, token, level): (usize, u64, u32),
) -> u64 {
    let format = unsafe { peek::<u8>(texture + 0x3F) };
    let kind = u64::from(matches!(format, 20 | 40 | 55 | 118));
    let made = reader::reading_back(|| unsafe {
        (calls.item_level)(texture as u64, kind, u64::from(level))
    });
    let Ok(item) = usize::try_from(made) else {
        return 0;
    };
    if item == 0 {
        return 0;
    }
    let width = u32::from(unsafe { peek::<u16>(item + 8) });
    let height = u32::from(unsafe { peek::<u16>(item + 0xA) });
    let depth = if unsafe { peek::<u8>(item + 0xE) } == 3 {
        u32::from(unsafe { peek::<u16>(item + 0xC) }).max(1)
    } else {
        1
    };
    let layout = reader::plain_layout(reading, item, (width, height));
    let image = layer.level_image(token, level, 0);
    let plain = match (layout, image) {
        (Some(layout), Some(image)) => reader::laid_out(&image, layout, depth),
        (layout, _) => {
            super::super::premise("a loaded texture's cached level has no plain image");
            let (_, rows, pitch, slice) = layout.unwrap_or((0, 0, 0, 0));
            let bytes = slice * u64::from(depth.max(1)).max(1) + pitch * u64::from(rows);
            vec![0; usize::try_from(bytes).unwrap_or(0).max(16)]
        }
    };
    unsafe { poke::<u64>(item + 0x18, plain.as_ptr().addr() as u64) };
    unsafe { poke::<u8>(item + 0x4A, 1) };
    KEPT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(plain);
    made
}

/// The readback item of level `level` of the texture at `texture`: the
/// game's, `wait` saying whether its copy is waited for, or for a texture
/// whose memory is a loaded token one in its plain-image mode.
fn item(
    calls: &CacheCalls,
    reading: &ReaderCalls,
    layer: &Layer,
    (texture, level, wait): (usize, u32, bool),
) -> u64 {
    let memory = unsafe { peek::<u64>(texture + 0x18) };
    if tokens::is_token(memory) {
        return token_item(calls, reading, layer, (texture, memory, level));
    }
    unsafe { (calls.readback_level)(texture as u64, u64::from(level), u64::from(wait)) }
}

/// In the place of a block-compressed texture's cache of level 0, for the
/// texture at `texture`: 0x4508 bytes from the general heap, the item of
/// level 0 waited for at their start, the 0x400 tags at +0x4008 none and
/// the locks after them clear; a format no block one is said, as the game
/// stops there. The cache, 0 when the heap had no room.
pub(super) fn bc_cache(
    calls: &CacheCalls,
    reading: &ReaderCalls,
    layer: &Layer,
    texture: usize,
) -> u64 {
    let made = unsafe { (calls.new16)(0x4508) };
    let Ok(cache) = usize::try_from(made) else {
        return 0;
    };
    if cache == 0 {
        return 0;
    }
    let level_0 = item(calls, reading, layer, (texture, 0, true));
    unsafe { poke::<u64>(cache, level_0) };
    if !reader::blocks(unsafe { peek::<u8>(texture + 0x3F) }) {
        super::super::premise("a block cache was made of a texture of no block format");
    }
    unsafe { poke::<[u8; 0x400]>(cache + 0x4008, [0xFF; 0x400]) };
    unsafe { poke::<[u8; 0x100]>(cache + 0x4408, [0; 0x100]) };
    made
}

/// In the place of a wind entry's caches, for the entry at `entry`:
/// nothing without a texture or with caches already; else one for every
/// level when the entry asks all, for level 0 otherwise, none for a
/// texture of no level: the entry's array given room and its new places
/// cleared, then each cache of 0x1010 bytes from the general heap with its
/// 256 tags empty, their count and the level's item behind them, put in
/// its place, none where the heap had no room.
pub(super) fn wind_caches(calls: &CacheCalls, reading: &ReaderCalls, layer: &Layer, entry: usize) {
    let texture = unsafe { peek::<usize>(entry + 0xD0) };
    if texture == 0 || unsafe { peek::<u32>(entry + 0xDC) } != 0 {
        return;
    }
    let count = if unsafe { peek::<u8>(entry + 0xB9) } == 1 {
        u32::from(unsafe { peek::<u8>(texture + 0x42) })
    } else {
        1
    };
    if count == 0 {
        unsafe { poke::<u32>(entry + 0xDC, 0) };
        return;
    }
    if unsafe { peek::<u32>(entry + 0xD8) } < count {
        unsafe { (calls.array_reserve)((entry + 0xD8) as u64, u64::from(count)) };
    }
    let array = unsafe { peek::<usize>(entry + 0xE0) };
    for index in 0..usize::try_from(count).unwrap_or(0) {
        unsafe { poke::<u64>(array + 8 * index, 0) };
    }
    unsafe { poke::<u32>(entry + 0xDC, count) };
    for level in 0..count {
        let made = unsafe { (calls.new16)(0x1010) };
        let cache = usize::try_from(made).unwrap_or(0);
        if cache != 0 {
            let level_item = item(calls, reading, layer, (texture, level, false));
            for tag in 0..256 {
                let at = cache + 16 * tag;
                unsafe { poke::<u32>(at, u32::MAX) };
                unsafe { poke::<u64>(at + 4, NO_TEXEL) };
                unsafe { poke::<u16>(at + 0xC, 0) };
            }
            unsafe { poke::<u64>(cache + 0x1008, level_item) };
            unsafe { poke::<u32>(cache + 0x1000, 0x100) };
        }
        let array = unsafe { peek::<usize>(entry + 0xE0) };
        let index = usize::try_from(level).unwrap_or(0);
        unsafe { poke::<u64>(array + 8 * index, cache as u64) };
    }
}
