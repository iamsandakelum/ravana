//! The game's loaded textures: the place constructor of a texture whose
//! levels a streamed resource's memory holds, every texture's release, the
//! processor's readers of such textures' memory, the call sites of the one
//! that samples a colour ramp, and the functions and globals they reach.

use super::Function;

/// The loaded textures' functions, call sites and globals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadedTextures {
    /// `init(texture, map) -> texture`: a loaded texture's place
    /// constructor, which makes its resource at its memory and its view.
    pub init: Function,
    /// `release(texture)`: every texture's release of its memory and its
    /// resource object.
    pub release: Function,
    /// The fills of the processor's sampler views, each run until its view
    /// has texels: its texels, measures and layout set once.
    pub fills: [Function; 8],
    /// `bc_cache(texture) -> cache`: a block-compressed texture's cache of
    /// level 0's texels, read back.
    pub bc_cache: Function,
    /// `wind_readbacks(entry)`: a wind entry's caches of its texture's
    /// levels, read back.
    pub wind_readbacks: Function,
    /// `rows(object)`: an archetype extension's rows of words, read from
    /// the memory of its drawable's first texture with a view and memory
    /// of its own.
    pub rows: Function,
    /// The colour ramp sampler's call of `cpu_address(memory, object)`,
    /// five bytes: its start, the call as it is.
    pub ramp_address: Function,
    /// The colour ramp sampler's call of `layout_create(key) -> layout`.
    pub ramp_layout: Function,
    /// The functions the replacements call.
    pub calls: LoadedCalls,
    /// The globals they read and write.
    pub globals: LoadedGlobals,
}

/// The game functions the loaded textures' replacements call, as offsets
/// from the image's base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadedCalls {
    /// `place_base(texture)`: a placed texture's base fields.
    pub place_base: usize,
    /// `needs_state_track(bind) -> bool`.
    pub needs_state_track: usize,
    /// `alloc_state_track(texture, levels, slices, bind)`.
    pub alloc_state_track: usize,
    /// `plain_size(&description) -> bytes`: a description's plain bytes.
    pub plain_size: usize,
    /// `create(texture, &placement, 0, 0) -> bool`: a texture's resource
    /// made at the placement's address, its memory field set.
    pub create: usize,
    /// `view_init(view)`.
    pub view_init: usize,
    /// `view_clamp(texture, &clamp, &params)`.
    pub view_clamp: usize,
    /// `view_writer(view, texture, &params) -> bool`.
    pub view_writer: usize,
    /// `cpu_address(memory, object) -> address`: memory moved from the
    /// card's window to the processor's.
    pub cpu_address: usize,
    /// `new16(bytes) -> memory`: the general heap's allocation aligned to
    /// 16 bytes.
    pub new16: usize,
    /// `readback_level(texture, level, wait) -> item`: a readback item of a
    /// texture's level, its copy on the card asked.
    pub readback_level: usize,
    /// `item_level(texture, kind, level) -> item`: a readback item of a
    /// texture's level, sized, with no copy asked.
    pub item_level: usize,
    /// `array_reserve(&array, count)`: room for `count` elements of a
    /// growable array of pointers.
    pub array_reserve: usize,
    /// `element_move(to, from)`: one 16-byte row element moved.
    pub element_move: usize,
    /// `drawable(object) -> drawable`: an archetype extension's drawable.
    pub drawable: usize,
    /// `alloc(alignment, bytes) -> memory`: the thread allocator's.
    pub alloc: usize,
    /// `free(memory)`: the thread allocator's.
    pub free: usize,
    /// `layout_create(key) -> layout`: the layout a texel reader reads a
    /// description through, which the colour ramp's second call reaches.
    pub layout_create: usize,
    /// The getters of the textures the fills read, in their order.
    pub getters: [usize; 6],
}

/// The game globals the loaded textures' replacements reach, as offsets
/// from the image's base.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoadedGlobals {
    /// The loaded textures' table of methods.
    pub vtable: usize,
    /// The view parameters of every level, 16 bytes.
    pub view_params: usize,
    /// The sampler views' layouts, ten a swizzle mode, the second ten for
    /// swizzle mode 9.
    pub layouts: usize,
    /// The view a texture with none of its own has.
    pub default_view: usize,
    /// The fills' views, in the fills' order: texels at +8, measures at
    /// +0x10, layout at +0x18.
    pub views: [usize; 8],
    /// The globals holding the textures of the first and fifth fills.
    pub textures: [usize; 2],
}

/// The loaded textures of build 1.0.2.1.
pub(super) const LOADED_TEXTURES_1_0_2_1: LoadedTextures = LoadedTextures {
    init: Function {
        offset: 0x32_5090,
        start: &[0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x78],
        moved: &[],
    },
    release: Function {
        offset: 0x4FB_0460,
        start: &[0x56, 0x48, 0x83, 0xEC, 0x40],
        moved: &[],
    },
    fills: [
        Function {
            offset: 0xB_4670,
            start: &[
                0x48, 0x83, 0xEC, 0x28, 0x48, 0x83, 0x3D, 0x94, 0xBD, 0xE1, 0x07, 0x00,
            ],
            moved: &[],
        },
        Function {
            offset: 0xB_46E0,
            start: &[0x56, 0x48, 0x83, 0xEC, 0x20],
            moved: &[],
        },
        Function {
            offset: 0xB_4760,
            start: &[0x56, 0x48, 0x83, 0xEC, 0x20],
            moved: &[],
        },
        Function {
            offset: 0x1F_2960,
            start: &[0x56, 0x48, 0x83, 0xEC, 0x20],
            moved: &[],
        },
        Function {
            offset: 0x2D_EC90,
            start: &[
                0x48, 0x83, 0xEC, 0x28, 0x48, 0x83, 0x3D, 0x94, 0x17, 0xBF, 0x07, 0x00,
            ],
            moved: &[],
        },
        Function {
            offset: 0x2E7_8200,
            start: &[
                0x48, 0x83, 0xEC, 0x28, 0x48, 0x83, 0x3D, 0xC4, 0x1F, 0x05, 0x05, 0x00,
            ],
            moved: &[],
        },
        Function {
            offset: 0x2E7_82A0,
            start: &[
                0x48, 0x83, 0xEC, 0x28, 0x48, 0x83, 0x3D, 0xA4, 0x37, 0x05, 0x05, 0x00,
            ],
            moved: &[],
        },
        Function {
            offset: 0x2E7_8340,
            start: &[
                0x48, 0x83, 0xEC, 0x28, 0x48, 0x83, 0x3D, 0xA4, 0x80, 0x05, 0x05, 0x00,
            ],
            moved: &[],
        },
    ],
    bc_cache: Function {
        offset: 0x56E_1990,
        start: &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28],
        moved: &[],
    },
    wind_readbacks: Function {
        offset: 0x97_82F0,
        start: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53],
        moved: &[],
    },
    rows: Function {
        offset: 0x404_D770,
        start: &[0x55, 0x41, 0x57, 0x41, 0x56],
        moved: &[],
    },
    ramp_address: Function {
        offset: 0x77_A75D,
        start: &[0xE8, 0xDE, 0x81, 0x85, 0x04],
        moved: &[],
    },
    ramp_layout: Function {
        offset: 0x77_A876,
        start: &[0xE8, 0x45, 0xF3, 0x1F, 0x00],
        moved: &[],
    },
    calls: LoadedCalls {
        place_base: 0x4EC_5580,
        needs_state_track: 0x4EC_5500,
        alloc_state_track: 0x48_D790,
        plain_size: 0x97_9820,
        create: 0x193_DE10,
        view_init: 0x4EC_5540,
        view_clamp: 0x54D_BDA0,
        view_writer: 0x501_F530,
        cpu_address: 0x4FD_2940,
        new16: 0x4F9_7130,
        readback_level: 0x97_9590,
        item_level: 0x97_9750,
        array_reserve: 0x579_1040,
        element_move: 0x5F0_1A50,
        drawable: 0x4E9_1330,
        alloc: 0x4D9_C140,
        free: 0x4D9_C130,
        layout_create: 0x97_9BC0,
        getters: [
            0x5CD_6EE0, 0x504_3E10, 0x504_3D40, 0x504_3D70, 0x504_3CE0, 0x504_3D10,
        ],
    },
    globals: LoadedGlobals {
        vtable: 0x61E_0370,
        view_params: 0x615_C120,
        layouts: 0x7EC_88A0,
        default_view: 0x999_E9E0,
        views: [
            0x7ED_0408, 0x7EC_8948, 0x7ED_03C8, 0x7EC_EB48, 0x7ED_0428, 0x7EC_A1C8, 0x7EC_BA48,
            0x7ED_03E8,
        ],
        textures: [0x7C8_4470, 0x7C8_4480],
    },
};

impl LoadedTextures {
    /// Every function and call site of the loaded textures, each with its
    /// name for the log.
    pub fn functions(&self) -> [(&'static str, Function); 15] {
        let f = &self.fills;
        [
            ("loaded texture's place", self.init),
            ("texture release", self.release),
            ("sampler view fill", f[0]),
            ("sampler view fill", f[1]),
            ("sampler view fill", f[2]),
            ("sampler view fill", f[3]),
            ("sampler view fill", f[4]),
            ("sampler view fill", f[5]),
            ("sampler view fill", f[6]),
            ("sampler view fill", f[7]),
            ("block level-0 cache", self.bc_cache),
            ("wind level caches", self.wind_readbacks),
            ("rows of words", self.rows),
            ("colour ramp's address call", self.ramp_address),
            ("colour ramp's layout call", self.ramp_layout),
        ]
    }

    /// Checks every function and call site of the image at `base` with
    /// `holds`: the first whose start differs, as its offset from the base,
    /// or `None` when all are as expected.
    pub fn verify(&self, base: usize, holds: impl Fn(usize, &[u8]) -> bool) -> Option<usize> {
        self.functions()
            .into_iter()
            .find(|(_, function)| !holds(base + function.offset, function.start))
            .map(|(_, function)| function.offset)
    }

    /// The offsets of every function the replacements call.
    #[cfg(test)]
    pub(crate) fn called(&self) -> [usize; 24] {
        let c = &self.calls;
        let g = &c.getters;
        [
            c.place_base,
            c.needs_state_track,
            c.alloc_state_track,
            c.plain_size,
            c.create,
            c.view_init,
            c.view_clamp,
            c.view_writer,
            c.cpu_address,
            c.new16,
            c.readback_level,
            c.item_level,
            c.array_reserve,
            c.element_move,
            c.drawable,
            c.alloc,
            c.free,
            c.layout_create,
            g[0],
            g[1],
            g[2],
            g[3],
            g[4],
            g[5],
        ]
    }
}
