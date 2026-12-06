//! A loaded texture's place, in the place of the game's: its lines as they
//! are, but that the memory a streamed resource placed its levels in is
//! handed to the token layer, detiled there into a texture of the card's,
//! and the texture's resource is made at the loaded token in its place;
//! the memory field then names the token, as the layer is told. And every
//! texture's release, watched: once it has run, a loaded token its memory
//! field named is told the field names it no more.

use std::sync::atomic::{AtomicUsize, Ordering};

use ravana_graphics::resource::tokens::{self, Kind, Layer, Range};

use super::super::game::{peek, poke};

/// The game's functions the place calls, beside the description's.
#[derive(Debug, Clone, Copy)]
pub(super) struct PlaceCalls {
    /// `place_base(texture)`.
    pub(super) place_base: unsafe extern "system" fn(u64) -> u64,
    /// `needs_state_track(bind) -> bool`.
    pub(super) needs_state_track: unsafe extern "system" fn(u64) -> u64,
    /// `alloc_state_track(texture, levels, slices, bind)`.
    pub(super) alloc_state_track: unsafe extern "system" fn(u64, u64, u64, u64) -> u64,
    /// `plain_size(&description) -> bytes`.
    pub(super) plain_size: unsafe extern "system" fn(u64) -> u64,
    /// `create(texture, &placement, 0, 0) -> bool`.
    pub(super) create: unsafe extern "system" fn(u64, u64, u64, u64) -> u64,
    /// `view_init(view)`.
    pub(super) view_init: unsafe extern "system" fn(u64) -> u64,
    /// `view_clamp(texture, &clamp, &params)`.
    pub(super) view_clamp: unsafe extern "system" fn(u64, u64, u64) -> u64,
    /// `view_writer(view, texture, &params) -> bool`.
    pub(super) view_writer: unsafe extern "system" fn(u64, u64, u64) -> u64,
    /// `d3d_description(out, description, bind, 1)`: the 14 words of a
    /// description as views carry them.
    pub(super) d3d_description: unsafe extern "system" fn(u64, u64, u64, u64) -> u64,
    /// The loaded textures' table of methods.
    pub(super) vtable: usize,
    /// The view parameters of every level, 16 bytes.
    pub(super) view_params: usize,
}

/// A 16-byte aligned block of zeros handed to the game by address.
#[repr(C, align(16))]
struct Block<const N: usize>([u8; N]);

impl<const N: usize> Block<N> {
    /// Zeros.
    const fn new() -> Self {
        Self([0; N])
    }

    /// The address of its byte `offset`.
    fn at(&mut self, offset: usize) -> usize {
        self.0.as_mut_ptr().addr() + offset
    }

    /// The 32-bit word at `index`.
    fn word(&self, index: usize) -> u32 {
        self.0
            .get(4 * index..4 * index + 4)
            .and_then(|bytes| bytes.try_into().ok())
            .map_or(0, u32::from_le_bytes)
    }
}

/// The kind byte of the view of the texture at `texture`, by its dimension,
/// array size and flags, as the game's place writes it.
pub(super) fn view_kind(texture: usize) -> u8 {
    let dimension = unsafe { peek::<u8>(texture + 0x3E) };
    let array = unsafe { peek::<u16>(texture + 0x3C) };
    let flat = unsafe { peek::<i8>(texture + 0x45) } >= 0;
    match dimension {
        0 => {
            if array <= 1 && flat {
                0x20
            } else {
                0x30
            }
        }
        1 => {
            let cube = unsafe { peek::<u8>(texture + 0x41) } != 0;
            let single = array <= 1 && flat;
            match (cube, single) {
                (true, true) => 0x51,
                (true, false) => 0x71,
                (false, true) => 0x41,
                (false, false) => 0x61,
            }
        }
        2 => {
            if array <= 6 && flat {
                0x82
            } else {
                0x92
            }
        }
        3 => 0xA3,
        _ => 0x14,
    }
}

/// In the place of a loaded texture's place, for the texture at `texture`:
/// its base and table of methods, its state track where its bind wants
/// one, its level count cut one at a time while its memory holds less than
/// the levels' plain bytes, its resource made at a loaded token for its
/// memory when `loaded` and the layer takes it, else at the memory, and its
/// view set up and written. The texture.
pub(super) fn place(calls: &PlaceCalls, layer: &Layer, texture: usize, loaded: bool) -> usize {
    unsafe { (calls.place_base)(texture as u64) };
    unsafe { poke::<u64>(texture, calls.vtable as u64) };
    let bind = unsafe { peek::<u16>(texture + 0xE) };
    if unsafe { (calls.needs_state_track)(u64::from(bind)) } & 0xFF != 0 {
        let levels = unsafe { peek::<u8>(texture + 0x42) };
        let slices = if unsafe { peek::<u8>(texture + 0x3E) } == 3 {
            1
        } else {
            unsafe { peek::<u16>(texture + 0x3C) }
        };
        unsafe {
            (calls.alloc_state_track)(
                texture as u64,
                u64::from(levels),
                u64::from(slices),
                u64::from(bind),
            )
        };
    }
    let size = (u32::from(unsafe { peek::<u16>(texture + 0xC) }) & 0xFFF)
        .wrapping_mul(unsafe { peek::<u32>(texture + 8) });
    let plain = || unsafe { (calls.plain_size)((texture + 0x38) as u64) } & 0xFFFF_FFFF;
    if u64::from(size) < plain() {
        let mut levels = unsafe { peek::<u8>(texture + 0x42) }.wrapping_sub(1);
        loop {
            unsafe { poke::<u8>(texture + 0x42, levels) };
            if levels < 2 || u64::from(size) >= plain() {
                break;
            }
            levels = levels.wrapping_sub(1);
        }
    }
    let memory = unsafe { peek::<u64>(texture + 0x18) };
    let token = if loaded && memory != 0 && !tokens::is_token(memory) {
        let mut words = Block::<56>::new();
        unsafe {
            (calls.d3d_description)(
                words.at(0) as u64,
                (texture + 0x38) as u64,
                u64::from(bind),
                1,
            )
        };
        let range = Range {
            kind: Kind::Loaded,
            texinfo: texture,
            class: 0,
            description: std::array::from_fn(|index| words.word(index)),
            first: 0,
            size: u64::from(size),
            cpu_read: false,
            shifted: false,
            content: None,
        };
        usize::try_from(memory)
            .ok()
            .and_then(|memory| layer.hand_out_loaded(&range, memory))
    } else {
        None
    };
    let mut placement = Block::<48>::new();
    unsafe { poke::<u64>(placement.at(0x10), token.unwrap_or(memory)) };
    unsafe { poke::<u64>(placement.at(0x18), u64::from(size)) };
    let made = unsafe { (calls.create)(texture as u64, placement.at(0) as u64, 0, 0) };
    if made.to_le_bytes()[0] == 0 {
        super::super::premise("a loaded texture's resource was not made");
    }
    if let Some(token) = token {
        layer.field_names(token, unsafe { peek::<u64>(texture + 0x18) } == token);
    }
    let slot = unsafe { peek::<u64>(texture + 0x28) };
    unsafe { (calls.view_init)(slot) };
    let view = unsafe { peek::<usize>(texture + 0x28) };
    unsafe { poke::<u64>(view + 8, texture as u64) };
    unsafe { poke::<u8>(view + 0x10, view_kind(texture)) };
    unsafe { poke::<u32>(view + 0x12, u32::MAX) };
    unsafe { poke::<u16>(view + 0x16, u16::MAX) };
    let mut frame = Block::<0x40>::new();
    let params = frame.at(0x14);
    let levels = u32::from(unsafe { peek::<u16>(texture + 0x4C) });
    unsafe { poke::<u32>(params, levels) };
    let every_level = unsafe { peek::<[u8; 16]>(calls.view_params) };
    unsafe { poke::<[u8; 16]>(params + 4, every_level) };
    let clamp = frame.at(0x0E);
    unsafe { (calls.view_clamp)(texture as u64, clamp as u64, params as u64) };
    let view = unsafe { peek::<u64>(texture + 0x28) };
    let written = unsafe { (calls.view_writer)(view, texture as u64, params as u64) };
    if written.to_le_bytes()[0] == 0 {
        super::super::premise("a loaded texture's view was not written");
    }
    texture
}

/// The texture release as it was.
static RELEASE: AtomicUsize = AtomicUsize::new(0);

/// The trampoline of the release, for its detour.
pub(super) fn release_original() -> &'static AtomicUsize {
    &RELEASE
}

/// The release of the texture at `texture` as it was, then, when its memory
/// field named a loaded token, the layer told it names it no more.
pub(super) fn release(layer: &Layer, texture: u64) -> u64 {
    let memory = unsafe { peek::<u64>(usize::try_from(texture).unwrap_or(0) + 0x18) };
    let at = RELEASE.load(Ordering::Acquire);
    let original =
        unsafe { std::mem::transmute_copy::<usize, unsafe extern "system" fn(u64) -> u64>(&at) };
    let released = unsafe { original(texture) };
    if tokens::is_token(memory) && layer.is_loaded(memory) {
        layer.field_names(memory, false);
    }
    released
}
