//! The fills of the processor's sampler views, in the place of the game's:
//! each, until its view has texels, sets them once with the view's
//! measures and layout from the game's table by the texture's swizzle; for
//! a texture whose memory is a loaded token the texels are the plain image
//! of the level the layout names, and the layout one of Ravana's that
//! finds texels in it row by row. And those plain layouts, objects laid
//! out as the game's layouts are, whose texel offsets are linear.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};

use ravana_graphics::resource::tokens::{self, Image, Layer};

use super::super::game::{peek, poke};

/// Where a fill finds its texture.
#[derive(Debug, Clone, Copy)]
pub(super) enum Source {
    /// In a global.
    Global(usize),
    /// From a getter, asked once.
    Once(unsafe extern "system" fn() -> u64),
    /// From a getter asked three times: whether there is a texture, the
    /// texture, and the texture whose swizzle picks the layout.
    Thrice(unsafe extern "system" fn() -> u64),
}

/// Which of the game's layouts a fill's view takes, by their index among a
/// swizzle mode's ten.
#[derive(Debug, Clone, Copy)]
pub(super) enum Pick {
    /// Always this one.
    Fixed(usize),
    /// The first for a texture of this height, else the second.
    ByHeight(u16, usize, usize),
}

/// A fill: its view, where its texture is, and its layout.
#[derive(Debug, Clone, Copy)]
pub(super) struct Fill {
    /// The view: texels at +8, measures at +0x10, layout at +0x18.
    pub(super) view: usize,
    /// Where its texture is.
    pub(super) source: Source,
    /// Its layout.
    pub(super) pick: Pick,
}

/// What every fill reaches beside its own.
#[derive(Debug, Clone, Copy)]
pub(super) struct Fills {
    /// The game's layouts: ten a swizzle mode, the second ten for mode 9.
    pub(super) layouts: usize,
    /// `cpu_address(memory, object) -> address`.
    pub(super) cpu_address: unsafe extern "system" fn(u64, u64) -> u64,
}

/// A plain layout: laid out as the game's layout objects are where its
/// readers look, the bytes of an element kept past them.
#[repr(C)]
#[derive(Debug)]
pub(super) struct PlainLayout {
    /// The table of methods.
    methods: usize,
    /// The game's address computer; none.
    computer: usize,
    /// The tiled row pitch; none.
    tiled_pitch: u32,
    /// The level it lays out: its image's own, 0.
    level: u32,
    /// The subresource; 0.
    subresource: u32,
    /// The slice; 0.
    slice: u32,
    /// The bytes of a row.
    row_pitch: u32,
    /// The bytes of a slice.
    slice_pitch: u32,
    /// The rows of a slice.
    rows: u32,
    /// The slices.
    slices: u32,
    /// The bytes of an element.
    element: u32,
    /// Nothing.
    spare: u32,
    /// The bytes of every slice.
    size: u64,
    /// The bytes of a slice.
    slice_size: u64,
    /// The bytes of an element, a block's for a block format, where the
    /// game's plain layouts have nothing.
    element_bytes: u32,
    /// Nothing.
    tail: u32,
}

/// `destroy(this, flags) -> this`: nothing, the plain layouts being kept.
unsafe extern "system" fn plain_destroy(this: u64, _flags: u64) -> u64 {
    this
}

/// The bytes of an element of the plain layout at `this`.
unsafe extern "system" fn plain_element(this: u64) -> u64 {
    u64::from(unsafe { peek::<u32>(usize::try_from(this).unwrap_or(0) + 0x30) })
}

/// The byte offset of the element at `(x, y, z)` of the plain layout at
/// `this`: rows and slices one after the other.
unsafe extern "system" fn plain_offset(this: u64, x: u64, y: u64, z: u64, _sample: u64) -> u64 {
    let at = usize::try_from(this).unwrap_or(0);
    let low = |value: u64| value & 0xFFFF_FFFF;
    let element = u64::from(unsafe { peek::<u32>(at + 0x30) });
    let row = u64::from(unsafe { peek::<u32>(at + 0x20) });
    let slice = u64::from(unsafe { peek::<u32>(at + 0x24) });
    low(x) * element + low(y) * row + low(z) * slice
}

/// A copy between tiled and plain layouts asked of a plain layout: none is
/// made, said.
unsafe extern "system" fn plain_copy(_this: u64, _a: u64, _b: u64, _c: u64) -> u64 {
    super::super::premise("a tiled copy was asked of a plain layout of a loaded texture");
    0
}

/// The bytes of a slice of the plain layout at `this`.
unsafe extern "system" fn plain_slice_size(this: u64) -> u64 {
    unsafe { peek::<u64>(usize::try_from(this).unwrap_or(0) + 0x40) }
}

/// The bytes of every slice of the plain layout at `this`.
unsafe extern "system" fn plain_size(this: u64) -> u64 {
    unsafe { peek::<u64>(usize::try_from(this).unwrap_or(0) + 0x38) }
}

/// The plain layouts' table of methods, in the game's layout class's
/// order: destroy, element bytes, texel offset, linear offset, tile copy,
/// detile copy, slice size, plain size.
static METHODS: LazyLock<[usize; 8]> = LazyLock::new(|| {
    [
        plain_destroy as *const () as usize,
        plain_element as *const () as usize,
        plain_offset as *const () as usize,
        plain_offset as *const () as usize,
        plain_copy as *const () as usize,
        plain_copy as *const () as usize,
        plain_slice_size as *const () as usize,
        plain_size as *const () as usize,
    ]
});

/// The plain layouts and images handed to the game, kept for the run, as
/// the game keeps the views and caches that point at them; and by token
/// and level, the addresses of each layout and its texels.
static KEPT: Mutex<Kept> = Mutex::new(Kept {
    held: Vec::new(),
    by_level: None,
});

/// The plain layouts and images handed to the game.
#[derive(Debug)]
struct Kept {
    /// Each layout with its image.
    held: Vec<(Box<PlainLayout>, Image)>,
    /// By token and level, the addresses of a layout and its texels.
    by_level: Option<HashMap<(u64, u32), (usize, usize)>>,
}

/// The plain layout and texels of level `level` of loaded token `token`,
/// `element` bytes an element, made once and kept for the run: their
/// addresses; none without the level's image.
pub(super) fn plain_of(
    layer: &Layer,
    token: u64,
    level: u32,
    element: u32,
) -> Option<(usize, usize)> {
    let known = KEPT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .by_level
        .as_ref()
        .and_then(|by_level| by_level.get(&(token, level)).copied());
    if known.is_some() {
        return known;
    }
    let image = layer.level_image(token, level, 0)?;
    let made = plain_layout(&image, element);
    KEPT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .by_level
        .get_or_insert_with(HashMap::new)
        .insert((token, level), made);
    Some(made)
}

/// A plain layout of `image`, `element` bytes an element, kept with the
/// image for the run: its address, and that of the image's bytes.
pub(super) fn plain_layout(image: &Image, element: u32) -> (usize, usize) {
    let slice = u64::from(image.row_bytes) * u64::from(image.rows);
    let layout = Box::new(PlainLayout {
        methods: METHODS.as_ptr().addr(),
        computer: 0,
        tiled_pitch: 0,
        level: 0,
        subresource: 0,
        slice: 0,
        row_pitch: image.row_bytes,
        slice_pitch: u32::try_from(slice).unwrap_or(u32::MAX),
        rows: image.rows,
        slices: image.depth,
        element,
        spare: 0,
        size: slice * u64::from(image.depth.max(1)),
        slice_size: slice,
        element_bytes: element,
        tail: 0,
    });
    let at = std::ptr::from_ref::<PlainLayout>(&layout).addr();
    let texels = image.bytes.as_ptr().addr();
    KEPT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .held
        .push((layout, image.clone()));
    (at, texels)
}

/// The texture of `source`, and the one whose swizzle picks the layout;
/// none while there is none.
fn texture_of(source: Source) -> Option<(usize, usize)> {
    let texture = match source {
        Source::Global(at) => unsafe { peek::<usize>(at) },
        Source::Once(getter) => usize::try_from(unsafe { getter() }).unwrap_or(0),
        Source::Thrice(getter) => {
            if unsafe { getter() } == 0 {
                return None;
            }
            let texture = usize::try_from(unsafe { getter() }).unwrap_or(0);
            let swizzled = usize::try_from(unsafe { getter() }).unwrap_or(0);
            return (texture != 0).then_some((texture, swizzled));
        }
    };
    (texture != 0).then_some((texture, texture))
}

/// In the place of a fill: nothing while its view has texels or there is
/// no texture; else the view's layout, measures and texels set, the plain
/// image of the layout's level and a plain layout for a texture whose
/// memory is a loaded token.
pub(super) fn fill(fills: &Fills, layer: &Layer, fill: &Fill) {
    if unsafe { peek::<u64>(fill.view + 8) } != 0 {
        return;
    }
    let Some((texture, swizzled)) = texture_of(fill.source) else {
        return;
    };
    let width = unsafe { peek::<u16>(texture + 0x38) };
    let height = unsafe { peek::<u16>(texture + 0x3A) };
    let index = match fill.pick {
        Pick::Fixed(index) => index,
        Pick::ByHeight(at, first, other) => {
            if height == at {
                first
            } else {
                other
            }
        }
    };
    let mode = if unsafe { peek::<u8>(swizzled + 0x40) } == 9 {
        10
    } else {
        0
    };
    let layout = unsafe { peek::<u64>(fills.layouts + 8 * (mode + index)) };
    let memory = unsafe { peek::<u64>(texture + 0x18) };
    let (layout, texels) = if tokens::is_token(memory) {
        let level = unsafe { peek::<u32>(usize::try_from(layout).unwrap_or(0) + 0x14) };
        let element = unsafe { peek::<u32>(usize::try_from(layout).unwrap_or(0) + 0x30) };
        let Some((plain, texels)) = plain_of(layer, memory, level, element) else {
            return;
        };
        (plain as u64, texels as u64)
    } else {
        let object = unsafe { peek::<u64>(texture + 0x20) };
        (layout, unsafe { (fills.cpu_address)(memory, object) })
    };
    unsafe { poke::<u64>(fill.view + 0x18, layout) };
    unsafe { poke::<u64>(fill.view + 0x10, u64::from(width) | u64::from(height) << 32) };
    unsafe { poke::<u64>(fill.view + 8, texels) };
}
