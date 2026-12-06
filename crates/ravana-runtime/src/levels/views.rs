//! The rewrite of a texture's view to another first level, in the place of
//! the game's: its lines as they are, but for a texture with no resource
//! object whose memory is a token, whose cube view keeps the full
//! description and names its first level, as every other kind does, where
//! the game cut the description to start at that level: a token's texture
//! holds its levels from the first on, every face, never one image cut at
//! an address.

use ravana_graphics::resource::tokens;

use super::game::{Game, peek};

/// The game's functions the rewrite calls, beside those of [`Game`].
#[derive(Debug, Clone, Copy)]
pub(super) struct ViewCalls {
    /// `create_srv(resource, view, slot)`.
    pub(super) create_srv: unsafe extern "system" fn(u64, u64, u64) -> u64,
    /// `view_words(out, view)`.
    pub(super) view_words: unsafe extern "system" fn(u64, u64) -> u64,
    /// `create_placed_srv(resource words, view words, slot)`.
    pub(super) create_placed: unsafe extern "system" fn(u64, u64, u64) -> u64,
    /// The word of textures with resource objects of their own.
    pub(super) tracked: usize,
}

/// A 16-byte aligned block handed to the game by address.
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

    /// Writes the bytes of `value` at `offset`.
    fn put(&mut self, offset: usize, value: &[u8]) {
        if let Some(bytes) = self.0.get_mut(offset..offset + value.len()) {
            bytes.copy_from_slice(value);
        }
    }

    /// The bytes at `offset`, `len` of them, as a little-endian number.
    fn get(&self, offset: usize, len: usize) -> u64 {
        let mut bytes = [0_u8; 8];
        if let (Some(from), Some(to)) = (self.0.get(offset..offset + len), bytes.get_mut(..len)) {
            to.copy_from_slice(from);
        }
        u64::from_le_bytes(bytes)
    }
}

/// Whether the texture at `texture` has a resource object of its own, as
/// the game counts them.
fn tracked(calls: &ViewCalls, texture: usize) -> bool {
    let index = unsafe { peek::<u16>(texture + 0x12) };
    index.wrapping_sub(1) < unsafe { peek::<u16>(calls.tracked) }
}

/// The address the view of the texture at `texture` names: its resource
/// object's, or its memory field, a token as it is.
fn address_of(texture: usize) -> u64 {
    let object = unsafe { peek::<usize>(texture + 0x20) };
    if object == 0 {
        return unsafe { peek(texture + 0x18) };
    }
    let table = unsafe { peek::<usize>(object) };
    let address = unsafe { peek::<usize>(table + 0x58) };
    let address =
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(usize) -> u64>(address) };
    unsafe { address(object) }
}

/// In the place of the rewrite of the view at `view` to the levels from
/// `first`, 15 for the coarsest alone, with component `mode`.
pub(super) fn rewrite(game: &Game, calls: &ViewCalls, view: usize, first: u32, mode: u32) -> u64 {
    let texture = unsafe { peek::<usize>(view + 8) };
    let slot = unsafe { peek::<u64>(view + 0x18) };
    let byte = |offset: usize| unsafe { peek::<u8>(texture + offset) };
    let format = u32::from(byte(0x3F));
    let levels = u32::from(byte(0x42));
    let first = if first == 15 {
        levels.wrapping_sub(1)
    } else {
        first
    };
    let mut words = Block::<40>::new();
    words.put(0, &format.to_le_bytes());
    let mapping = if mode == 2 {
        0x1688
    } else {
        (mode & 0xFFFF_EFFF) ^ 0x1924
    };
    words.put(8, &mapping.to_le_bytes());
    let array = unsafe { peek::<u16>(texture + 0x3C) };
    let dimension = byte(0x3E);
    let forced = byte(0x44) & 0x10 != 0;
    let array_view = unsafe { peek::<i8>(texture + 0x45) } < 0;
    let count = levels.wrapping_sub(first);
    let mut cut = false;
    if (dimension < 2 && array >= 2) || (dimension == 2 && array >= 7) || array_view {
        let slices = if dimension == 3 { 1 } else { u32::from(array) };
        for (offset, value) in [
            (4, 5),
            (0x10, first),
            (0x14, count),
            (0x18, 0),
            (0x1C, slices),
            (0x20, u32::from(format == 0x16)),
            (0x24, 0),
        ] {
            words.put(offset, &value.to_le_bytes());
        }
    } else if dimension == 2 {
        for (offset, value) in [(4, 9), (0x10, first), (0x14, count), (0x18, 0)] {
            words.put(offset, &value.to_le_bytes());
        }
        let token = unsafe { peek::<usize>(texture + 0x20) } == 0
            && tokens::is_token(unsafe { peek::<u64>(texture + 0x18) });
        cut = !forced && !tracked(calls, texture) && first != levels.wrapping_sub(1) && !token;
    } else if dimension == 3 && array >= 2 {
        for (offset, value) in [(4, 8), (0x10, first), (0x14, count), (0x18, 0)] {
            words.put(offset, &value.to_le_bytes());
        }
    } else {
        for (offset, value) in [
            (4, 4),
            (0x10, first),
            (0x14, count),
            (0x18, u32::from(format == 0x16)),
            (0x1C, 0),
        ] {
            words.put(offset, &value.to_le_bytes());
        }
    }
    if !cut && tracked(calls, texture) {
        let object = unsafe { peek::<u64>(texture + 0x20) };
        return unsafe { (calls.create_srv)(object, words.at(), slot) };
    }
    if cut {
        words.put(0x10, &0_u32.to_le_bytes());
    }
    let mut placed = Block::<64>::new();
    unsafe { (calls.view_words)(placed.at_mut(), words.at()) };
    placed.put(0x28, &address_of(texture).to_le_bytes());
    let fifteenth: u32 = if byte(0x45) & 0x40 != 0 {
        0xFFFF_FFFC
    } else {
        3
    };
    placed.put(0x3C, &fifteenth.to_le_bytes());
    let mut resource = Block::<56>::new();
    let bind = u64::from(unsafe { peek::<u16>(texture + 0xE) });
    unsafe { (game.calls.d3d_description)(resource.at_mut(), (texture + 0x38) as u64, bind, 1) };
    if cut {
        let shift = first & 0x3F;
        let width = resource.get(0x10, 8) >> shift;
        resource.put(0x10, &width.to_le_bytes());
        let height = u32::try_from(resource.get(0x18, 4))
            .unwrap_or(0)
            .checked_shr(first & 0x1F)
            .unwrap_or(0);
        resource.put(0x18, &height.to_le_bytes());
        let cut_levels = u16::try_from(resource.get(0x1E, 2))
            .unwrap_or(0)
            .wrapping_sub(u16::try_from(first).unwrap_or(0));
        resource.put(0x1E, &cut_levels.to_le_bytes());
    }
    unsafe { (calls.create_placed)(resource.at(), placed.at(), slot) }
}
