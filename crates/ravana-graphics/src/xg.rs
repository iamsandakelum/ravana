//! `xg_xs.dll`, the console's texture layout library: the swizzle mode a
//! texture should use, and a computer of one texture's layout that tells
//! where each plane, level and slice lies, finds an element's byte, copies
//! between linear rows and tiled memory, and lists a 64 KiB tiled
//! texture's tiles. It lays textures out with the same layouts as the
//! device, so the two always agree. The computer counts its references at
//! slots 0 and 1; its slots past those written warn and fail.

use std::ffi::c_void;

use ravana_formats::{Dimension, Error as LayoutError, Layout, Plane, Texture};

use crate::object::{self, E_INVALIDARG, E_NOTIMPL, Kind, Object, S_OK, Table, unwritten_slots};
use crate::resource::formats::{self, ResourceDescription};

/// `E_FAIL`.
const E_FAIL: i32 = 0x8000_4005_u32.cast_signed();

/// The layout field's flag of a swizzle mode it names.
const NAMED: u32 = 0x100;

/// The flag of a render target.
const RENDER_TARGET: u32 = 1;

/// The flag of a depth-stencil texture.
const DEPTH_STENCIL: u32 = 2;

/// A linear layout.
const LINEAR: u32 = 0;

/// 4 KiB standard swizzle.
const STANDARD_4K: u32 = 5;

/// 64 KiB depth swizzle with bank swapping.
const DEPTH_64K: u32 = 24;

/// 64 KiB render swizzle with bank swapping.
const RENDER_64K: u32 = 27;

/// Levels a plane's layout record holds.
const RECORD_MIPS: usize = 15;

/// Planes a layout record holds.
const RECORD_PLANES: usize = 4;

/// Bytes of a tile of a reserved resource.
const TILE: u64 = 64 << 10;

/// The swizzle mode the library suggests for a texture of the
/// description's `dimension` and `flags`: linear for 1D, the 64 KiB depth
/// mode for depth-stencil, the 64 KiB render mode for render targets, 4
/// KiB standard for anything else; none for a dimension that is not a
/// texture's.
pub const fn suggested(dimension: u32, flags: u32) -> Option<u32> {
    match dimension {
        2 => Some(LINEAR),
        3 | 4 if flags & DEPTH_STENCIL != 0 => Some(DEPTH_64K),
        3 | 4 if flags & RENDER_TARGET != 0 => Some(RENDER_64K),
        3 | 4 => Some(STANDARD_4K),
        _ => None,
    }
}

/// `XGSuggestSwizzleMode(description, flags, layout out)`: the layout
/// field naming the suggested mode, `0x100 | mode`; invalid for no
/// description, no out pointer or a dimension that is not a texture's.
///
/// # Safety
///
/// `description` is null or a description; `out` is null or room for a
/// value.
pub unsafe extern "system" fn suggest_swizzle_mode(
    description: *const ResourceDescription,
    _flags: u32,
    out: *mut u32,
) -> i32 {
    if description.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    let description = unsafe { description.read_unaligned() };
    let Some(mode) = suggested(description.dimension, description.flags) else {
        return E_INVALIDARG;
    };
    unsafe { out.write_unaligned(NAMED | mode) };
    S_OK
}

/// A texture computer: the description and the layout it makes.
#[derive(Debug)]
pub struct Computer {
    /// The description, its layout field naming the swizzle laid out.
    description: ResourceDescription,
    /// The texture's planes.
    texture: Texture,
}

impl object::Answers for Computer {
    const KIND: Kind = Kind::TextureComputer;
    const IDS: &'static [windows::core::GUID] = &[];
}

/// The computers' table: references at 0 and 1, the layout at 0x10, the
/// element offset at 0x30, copies into and out of tiled memory at 0x40
/// and 0x48, the tiling at 0x50.
pub(crate) static TABLE: Table = Table({
    let mut slots = unwritten_slots!(Kind::TextureComputer);
    slots[0] = object::add_ref as *const ();
    slots[1] = object::release::<Computer> as *const ();
    slots[2] = layout as *const ();
    slots[6] = element_offset as *const ();
    slots[8] = copy_into as *const ();
    slots[9] = copy_out_of as *const ();
    slots[10] = tiling as *const ();
    slots
});

/// `description` with a layout field the layouts take: the suggested
/// mode for 0, linear for 1, the mode itself for `0x100 | mode`; none
/// for any other field.
fn laid_out(description: &ResourceDescription) -> Option<ResourceDescription> {
    let layout = match description.layout {
        0 => NAMED | suggested(description.dimension, description.flags)?,
        1 => NAMED | LINEAR,
        named if named & !0xFF == NAMED => named,
        _ => return None,
    };
    Some(ResourceDescription {
        layout,
        ..*description
    })
}

/// `XGCreateTextureComputer(description, computer out)`: a computer of
/// the description's layout, holding one reference; invalid for no
/// description or out pointer, and, warned of, for a texture the layouts
/// refuse or one of more than 15 levels. Its answer is told with
/// `RAVANA_LOG_CREATES=1`, as the device's creators' are.
///
/// # Safety
///
/// `description` is null or a description; `out` is null or room for a
/// pointer.
pub unsafe extern "system" fn create_texture_computer(
    description: *const ResourceDescription,
    out: *mut *mut c_void,
) -> i32 {
    let before = object::room_before(out);
    let result = unsafe { make_computer(description, out) };
    object::tell_made("XGCreateTextureComputer", result, out, before);
    result
}

/// A computer of the description's layout, holding one reference; invalid
/// for no description or out pointer, and, warned of, for a texture the
/// layouts refuse or one of more than 15 levels.
///
/// # Safety
///
/// `description` is null or a description; `out` is null or room for a
/// pointer.
unsafe fn make_computer(description: *const ResourceDescription, out: *mut *mut c_void) -> i32 {
    if description.is_null() || out.is_null() {
        return E_INVALIDARG;
    }
    let given = unsafe { description.read_unaligned() };
    let made = laid_out(&given).and_then(|description| {
        let texture = formats::layout(&description)?;
        (usize::try_from(texture.mips).unwrap_or(usize::MAX) <= RECORD_MIPS)
            .then_some((description, texture))
    });
    let Some((description, texture)) = made else {
        tracing::warn!(target: "xg", dimension = given.dimension, width = given.width, height = given.height, depth = given.depth_or_array, mips = given.mips, format = given.format, layout = format_args!("{:#x}", given.layout), flags = given.flags, "no texture layout");
        return E_INVALIDARG;
    };
    let computer = Object::boxed(
        &TABLE,
        Computer {
            description,
            texture,
        },
    );
    unsafe { object::add_ref(computer) };
    unsafe { out.write(computer) };
    S_OK
}

/// The computer at `this`.
///
/// # Safety
///
/// `this` is a live computer.
unsafe fn computer<'a>(this: *mut c_void) -> &'a Computer {
    unsafe { Object::<Computer>::state(this) }
}

/// One level in the console's layout record.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct MipRecord {
    /// Bytes of the level in one array slice.
    pub size: u64,
    /// Bytes from the plane's start, or from the tail block's in the tail.
    pub offset: u64,
    /// Bytes of one depth slice of the level.
    pub slice_size: u64,
    /// Pitch in texels.
    pub pitch_texels: u32,
    /// Pitch in bytes.
    pub pitch_bytes: u32,
    /// Alignment of the level.
    pub alignment: u32,
    /// Padded elements across, down and deep (or array size).
    pub padded: [u32; 3],
    /// Elements holding data across and down.
    pub elements: [u32; 2],
    /// Texels across and down.
    pub texels: [u32; 2],
    /// Depth of a volume level, else the array size.
    pub depth_or_array: u32,
    /// Samples per texel.
    pub samples: u32,
    /// The swizzle mode.
    pub swizzle: u32,
    /// Bank rotation, unused on this card.
    pub bank_rotation: [u64; 2],
    /// Depth slices a block holds.
    pub slice_depth: u32,
    /// Whether the level is in the mip tail.
    pub in_tail: u32,
    /// Where a volume's tail level starts: x in bits 0-10, y in 11-21.
    pub tail_position: u32,
}

/// One plane in the console's layout record.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PlaneRecord {
    /// 1 data, 7 depth, 8 stencil.
    pub usage: u32,
    /// Bytes of the plane.
    pub size: u64,
    /// Bytes of one slice of the plane.
    pub slice_size: u64,
    /// Bytes from the texture's start.
    pub offset: u64,
    /// Alignment of the plane.
    pub alignment: u64,
    /// Bytes per element.
    pub element_bytes: u32,
    /// Levels outside the tail: the first tail level.
    pub standard_mips: u32,
    /// Levels in the tail.
    pub tail_mips: u32,
    /// Every level.
    pub mips: [MipRecord; RECORD_MIPS],
}

/// The console's layout record of a texture.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LayoutRecord {
    /// Bytes of the texture.
    pub size: u64,
    /// Alignment of the texture.
    pub alignment: u64,
    /// Levels per plane.
    pub mips: u32,
    /// Planes.
    pub planes: u32,
    /// Every plane.
    pub plane: [PlaneRecord; RECORD_PLANES],
    /// The resource dimension: 2 1D, 3 2D, 4 3D.
    pub dimension: u32,
}

/// The 256-byte mode a tail level of `swizzle` reports: the display kind
/// for 2, 6, 10, 18, 22 and 26, the render kind for 23 and 27, 24 as it
/// is, the standard kind for the rest.
const fn tail_swizzle(swizzle: u32) -> u32 {
    match swizzle {
        2 | 6 | 10 | 18 | 22 | 26 => 2,
        23 | 27 => 3,
        24 => 24,
        _ => 1,
    }
}

/// The record of level `mip` of `layout` for `description`.
fn mip_record(description: &ResourceDescription, layout: &Layout, mip: u32) -> MipRecord {
    let Some(level) = layout
        .mips
        .get(usize::try_from(mip).unwrap_or(usize::MAX))
        .copied()
    else {
        return MipRecord::default();
    };
    let bytes = layout.element_bytes();
    let volume = description.dimension == 4;
    let array = if volume {
        1
    } else {
        u32::from(description.depth_or_array).max(1)
    };
    let block = layout.desc.block;
    let width = u32::try_from(description.width).unwrap_or(u32::MAX);
    let mut record = MipRecord {
        pitch_texels: level.pitch * block,
        pitch_bytes: level.pitch * bytes,
        padded: [
            level.pitch,
            level.rows,
            if volume { level.slices } else { array },
        ],
        elements: [level.width, level.height],
        texels: [(width >> mip).max(1), (description.height >> mip).max(1)],
        depth_or_array: if volume { level.depth } else { array },
        samples: layout.desc.samples,
        swizzle: layout.desc.swizzle.0,
        slice_depth: layout.block[2],
        ..MipRecord::default()
    };
    let slice = u64::from(level.pitch) * u64::from(level.rows) * u64::from(bytes);
    let depth = u64::from(if volume { level.slices } else { 1 });
    match level.tail {
        None => {
            record.offset = level.offset;
            record.slice_size = slice * u64::from(layout.desc.samples);
            record.alignment = u32::try_from(layout.alignment).unwrap_or(u32::MAX);
        }
        Some(tail) => {
            record.in_tail = 1;
            record.alignment = 256;
            record.swizzle = tail_swizzle(layout.desc.swizzle.0);
            if layout.thick {
                record.slice_size = layout.alignment / u64::from(layout.block[2].max(1));
                record.tail_position = tail.x | tail.y << 11;
            } else {
                record.offset = u64::from(tail.offset);
                record.slice_size = slice;
            }
        }
    }
    record.size = record.slice_size * depth;
    record
}

/// The record of `plane` of `computer`: a stencil plane's usage 8, a
/// depth one's 7 when the texture is depth-stencil and has more than one
/// plane or a single level, else 1.
fn plane_record(computer: &Computer, plane: &Plane) -> PlaneRecord {
    let layout = &plane.layout;
    let texture = &computer.texture;
    let depth = computer.description.flags & DEPTH_STENCIL != 0
        && (texture.planes.len() > 1 || texture.mips == 1);
    let mut record = PlaneRecord {
        usage: match (plane.stencil, depth) {
            (true, _) => 8,
            (false, true) => 7,
            (false, false) => 1,
        },
        size: layout.size,
        slice_size: layout.slice_size,
        offset: plane.offset,
        alignment: layout.alignment,
        element_bytes: layout.element_bytes(),
        standard_mips: layout.first_tail_mip,
        tail_mips: texture.mips - layout.first_tail_mip,
        ..PlaneRecord::default()
    };
    for (mip, slot) in (0..texture.mips).zip(record.mips.iter_mut()) {
        *slot = mip_record(&computer.description, layout, mip);
    }
    record
}

/// The layout record of the computer at `this`.
///
/// # Safety
///
/// `this` is a live computer.
pub unsafe fn record_of(this: *mut c_void) -> LayoutRecord {
    let computer = unsafe { computer(this) };
    let texture = &computer.texture;
    let mut record = LayoutRecord {
        size: texture.size,
        alignment: texture.alignment,
        mips: texture.mips,
        planes: u32::try_from(texture.planes.len()).unwrap_or(0),
        dimension: match texture
            .planes
            .first()
            .map(|plane| plane.layout.desc.dimension)
        {
            Some(Dimension::D1) => 2,
            Some(Dimension::D3) => 4,
            _ => 3,
        },
        ..LayoutRecord::default()
    };
    for (plane, slot) in texture.planes.iter().zip(record.plane.iter_mut()) {
        *slot = plane_record(computer, plane);
    }
    record
}

/// Slot 0x10, the layout: the record written through `out`, zeroed
/// first; invalid for no out pointer.
///
/// # Safety
///
/// `this` is a live computer; `out` is null or room for the record.
unsafe extern "system" fn layout(this: *mut c_void, out: *mut LayoutRecord) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let record = unsafe { record_of(this) };
    unsafe { out.write_unaligned(record) };
    S_OK
}

/// Slot 0x30, `(plane, mip, x, y, z or slice, sample, bit out)`: the byte
/// of the element from the texture's start, the bit out set to 0; 0,
/// told, for a position outside or a plane the texture has not.
///
/// # Safety
///
/// `this` is a live computer; `bit` is null or room for a value.
unsafe extern "system" fn element_offset(
    this: *mut c_void,
    plane: u32,
    mip: u32,
    x: u64,
    y: u32,
    z: u32,
    sample: u32,
    bit: *mut u32,
) -> u64 {
    if !bit.is_null() {
        unsafe { bit.write_unaligned(0) };
    }
    let computer = unsafe { computer(this) };
    let found = computer
        .texture
        .planes
        .get(usize::try_from(plane).unwrap_or(usize::MAX))
        .and_then(|layer| {
            let x = u32::try_from(x).ok()?;
            layer
                .layout
                .offset(mip, x, y, z, sample)
                .map(|offset| layer.offset + offset)
        });
    found.unwrap_or_else(|| {
        tracing::warn!(target: "xg", plane, mip, x, y, z, sample, "an element outside the texture was asked for");
        0
    })
}

/// The plane, level, slice and plane bytes of `subresource` of `plane`.
fn subresource(
    computer: &Computer,
    plane: u32,
    subresource: u32,
) -> Option<(&Plane, u32, u32, usize)> {
    let layer = computer.texture.planes.get(usize::try_from(plane).ok()?)?;
    let mips = computer.texture.mips.max(1);
    let (mip, slice) = (subresource % mips, subresource / mips);
    layer.layout.mips.get(usize::try_from(mip).ok()?)?;
    let bytes = usize::try_from(layer.layout.size).ok()?;
    Some((layer, mip, slice, bytes))
}

/// The bytes the linear side of a copy of level `mip` of `layout` covers
/// with rows `row` and depth slices `depth` bytes apart.
fn linear_bytes(layout: &Layout, mip: u32, row: usize, depth: usize) -> Option<usize> {
    let level = layout.mips.get(usize::try_from(mip).ok()?)?;
    let depths = usize::try_from(layout.subresource_depth(mip)).ok()?;
    let row_bytes =
        usize::try_from(level.width).ok()? * usize::try_from(layout.element_bytes()).ok()?;
    let rows = usize::try_from(level.height).ok()?;
    Some(depths.saturating_sub(1) * depth + rows.saturating_sub(1) * row + row_bytes)
}

/// What a copy's outcome returns: a failure is `E_INVALIDARG`, told with
/// the description.
fn copied(result: Result<(), LayoutError>, computer: &Computer, way: &str) -> i32 {
    match result {
        Ok(()) => S_OK,
        Err(error) => {
            let description = &computer.description;
            tracing::warn!(target: "xg", ?error, width = description.width, height = description.height, format = description.format, layout = format_args!("{:#x}", description.layout), "a copy {way} a texture failed");
            E_INVALIDARG
        }
    }
}

/// Slot 0x40, `(tiled base, plane, subresource, linear, row pitch, depth
/// pitch)`: linear rows copied into the tiled texture; invalid for null
/// pointers or a plane or level the texture has not.
///
/// # Safety
///
/// `this` is a live computer; `tiled` is null or the whole texture,
/// writable; `linear` is null or the rows the pitches cover, readable.
unsafe extern "system" fn copy_into(
    this: *mut c_void,
    tiled: *mut u8,
    plane: u32,
    index: u32,
    linear: *const u8,
    row: u32,
    depth: u32,
) -> i32 {
    let computer = unsafe { computer(this) };
    let (row, depth) = (
        usize::try_from(row).unwrap_or(0),
        usize::try_from(depth).unwrap_or(0),
    );
    let Some((layer, mip, slice, size)) = subresource(computer, plane, index) else {
        return E_INVALIDARG;
    };
    let Some(length) = linear_bytes(&layer.layout, mip, row, depth) else {
        return E_INVALIDARG;
    };
    if tiled.is_null() || linear.is_null() {
        return E_INVALIDARG;
    }
    let start = tiled.wrapping_add(usize::try_from(layer.offset).unwrap_or(0));
    let target = unsafe { std::slice::from_raw_parts_mut(start, size) };
    let source = unsafe { std::slice::from_raw_parts(linear, length) };
    copied(
        layer.layout.tile(target, mip, slice, source, row, depth),
        computer,
        "into",
    )
}

/// Slot 0x48, `(linear, plane, subresource, sample, tiled base, row
/// pitch, depth pitch)`: the tiled texture copied out to linear rows;
/// invalid for null pointers or a plane or level the texture has not.
///
/// # Safety
///
/// `this` is a live computer; `tiled` is null or the whole texture,
/// readable; `linear` is null or the rows the pitches cover, writable.
unsafe extern "system" fn copy_out_of(
    this: *mut c_void,
    linear: *mut u8,
    plane: u32,
    index: u32,
    _sample: u32,
    tiled: *const u8,
    row: u32,
    depth: u32,
) -> i32 {
    let computer = unsafe { computer(this) };
    let (row, depth) = (
        usize::try_from(row).unwrap_or(0),
        usize::try_from(depth).unwrap_or(0),
    );
    let Some((layer, mip, slice, size)) = subresource(computer, plane, index) else {
        return E_INVALIDARG;
    };
    let Some(length) = linear_bytes(&layer.layout, mip, row, depth) else {
        return E_INVALIDARG;
    };
    if tiled.is_null() || linear.is_null() {
        return E_INVALIDARG;
    }
    let start = tiled.wrapping_add(usize::try_from(layer.offset).unwrap_or(0));
    let source = unsafe { std::slice::from_raw_parts(start, size) };
    let target = unsafe { std::slice::from_raw_parts_mut(linear, length) };
    copied(
        layer.layout.detile(source, mip, slice, target, row, depth),
        computer,
        "out of",
    )
}

/// A tail's levels: how many are outside it and in it, its tiles and its
/// first tile.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PackedMips {
    /// Levels outside the tail.
    pub standard: u8,
    /// Levels in the tail.
    pub packed: u8,
    /// Tiles the tail takes.
    pub tiles: u32,
    /// The tail's first tile.
    pub start: u32,
}

/// The tiles of one level of one slice.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SubresourceTiling {
    /// Tiles across.
    pub width: u32,
    /// Tiles down.
    pub height: u16,
    /// Tiles deep.
    pub depth: u16,
    /// The first tile.
    pub start: u32,
}

/// The tiling of plane 0 of `computer` in 64 KiB tiles: total tiles, the
/// tail's levels, the tile's shape in texels, and up to `room` levels'
/// tilings from `first`, the standard levels of every slice in turn, at
/// most two slices with a tail, all but slice 0 zeroed.
///
/// # Errors
///
/// `E_FAIL` for a layout not of 64 KiB tiles, `E_NOTIMPL` for a thick
/// one.
pub fn tiles_of(
    computer: &Computer,
    first: u32,
    room: u32,
) -> Result<(u32, PackedMips, [u32; 3], Vec<SubresourceTiling>), i32> {
    let plane = computer.texture.planes.first().ok_or(E_FAIL)?;
    let layout = &plane.layout;
    if layout.alignment != TILE {
        return Err(E_FAIL);
    }
    if layout.thick {
        return Err(E_NOTIMPL);
    }
    let mips = computer.texture.mips;
    let standard = layout.first_tail_mip;
    let tail = standard < mips;
    let tail_start = match standard {
        0 => layout.slice_size / TILE,
        _ if tail => layout
            .mips
            .get(usize::try_from(standard - 1).unwrap_or(usize::MAX))
            .map_or(0, |level| level.offset / TILE),
        _ => 0,
    };
    let packed = PackedMips {
        standard: u8::try_from(standard).unwrap_or(u8::MAX),
        packed: u8::try_from(mips - standard).unwrap_or(u8::MAX),
        tiles: u32::try_from(tail_start).unwrap_or(u32::MAX),
        start: 0,
    };
    let texels = layout.desc.block;
    let shape = [
        layout.block[0] * texels,
        layout.block[1] * texels,
        layout.block[2],
    ];
    let total = u32::try_from(layout.size / TILE).unwrap_or(u32::MAX);
    if standard == 0 {
        return Ok((total, packed, shape, Vec::new()));
    }
    let slices = if tail {
        layout.slices.min(2)
    } else {
        layout.slices
    };
    let listed = (standard * slices).saturating_sub(first).min(room);
    let tilings = (0..listed)
        .map(|index| {
            let (slice, mip) = ((first + index) / standard, (first + index) % standard);
            match layout.mips.get(usize::try_from(mip).unwrap_or(usize::MAX)) {
                Some(level) if !(tail && slice > 0) => SubresourceTiling {
                    width: level.pitch / layout.block[0].max(1),
                    height: u16::try_from(level.rows / layout.block[1].max(1)).unwrap_or(u16::MAX),
                    depth: 1,
                    start: u32::try_from(
                        (u64::from(slice) * layout.slice_size + level.offset) / TILE,
                    )
                    .unwrap_or(u32::MAX),
                },
                _ => SubresourceTiling::default(),
            }
        })
        .collect();
    Ok((total, packed, shape, tilings))
}

/// Slot 0x50, `(total tiles out, packed levels out, tile shape out, count
/// in and out, first, tilings out)`: plane 0's tiling written to the out
/// pointers given, the count set to how many tilings were written.
///
/// # Safety
///
/// `this` is a live computer; each out pointer is null or room for its
/// value, `out` for as many tilings as `count` holds.
unsafe extern "system" fn tiling(
    this: *mut c_void,
    tiles: *mut u32,
    packed: *mut PackedMips,
    shape: *mut [u32; 3],
    count: *mut u32,
    first: u32,
    out: *mut SubresourceTiling,
) -> i32 {
    let computer = unsafe { computer(this) };
    let room = if count.is_null() {
        0
    } else {
        unsafe { count.read_unaligned() }
    };
    let (total, levels, size, tilings) = match tiles_of(computer, first, room) {
        Ok(found) => found,
        Err(code) => return code,
    };
    if !tiles.is_null() {
        unsafe { tiles.write_unaligned(total) };
    }
    if !packed.is_null() {
        unsafe { packed.write_unaligned(levels) };
    }
    if !shape.is_null() {
        unsafe { shape.write_unaligned(size) };
    }
    if !out.is_null() {
        for (index, entry) in tilings.iter().enumerate() {
            unsafe { out.wrapping_add(index).write_unaligned(*entry) };
        }
    }
    if !count.is_null() {
        unsafe { count.write_unaligned(u32::try_from(tilings.len()).unwrap_or(0)) };
    }
    S_OK
}
