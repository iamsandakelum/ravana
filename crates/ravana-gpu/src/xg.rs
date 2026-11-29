//! `xg_xs.dll`, the console's texture layout library: the swizzle mode a
//! texture should use, its size, where each level and slice lies, and
//! copies between linear rows and tiled memory. It sizes textures with the
//! same layouts as the device, so the two always agree.

use std::ffi::c_void;

use ravana_formats::texture::{
    ALLOW_DEPTH_STENCIL, LAYOUT_64KB_STANDARD, LAYOUT_64KB_UNDEFINED, LAYOUT_SWIZZLE,
};
use ravana_formats::{Dimension, Error, Layout, Plane, Texture, TextureDesc, swizzle_for};

use crate::object::{
    E_INVALIDARG, E_NOTIMPL, Object, S_OK, SLOTS, Table, add_ref, kind, missing_slots, release,
};
use crate::resource::{self, ResourceDesc};

/// `E_FAIL`.
const E_FAIL: i32 = 0x8000_4005_u32.cast_signed();

/// Levels a plane's layout record holds.
const RECORD_MIPS: usize = 15;

/// Planes a layout record holds.
const RECORD_PLANES: usize = 4;

/// Bytes of a tile of a reserved resource.
const TILE: u64 = 64 << 10;

/// The texture computer's method table.
static COMPUTER_TABLE: Table = Table({
    let mut slots: [*const (); SLOTS] = missing_slots!(kind::TEXTURE_COMPUTER);
    slots[0] = add_ref::<ComputerState> as *const ();
    slots[1] = release::<ComputerState> as *const ();
    slots[2] = layout as *const ();
    slots[3] = size_bytes as *const ();
    slots[4] = alignment_bytes as *const ();
    slots[5] = mip_offset as *const ();
    slots[6] = element_offset as *const ();
    slots[8] = copy_into as *const ();
    slots[9] = copy_from as *const ();
    slots[10] = tiling as *const ();
    slots[12] = is_tiled as *const ();
    slots
});

/// A texture computer: one texture's layout.
#[derive(Debug)]
pub(crate) struct ComputerState {
    /// The description it was made for.
    desc: TextureDesc,
    /// The texture's planes.
    texture: Texture,
}

/// One level in the console's layout record.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
struct MipRecord {
    /// Bytes of the level in one array slice.
    size: u64,
    /// Bytes from the plane's start, or from the tail block's in the tail.
    offset: u64,
    /// Bytes of one depth slice of the level.
    slice_size: u64,
    /// Pitch in texels.
    pitch_texels: u32,
    /// Pitch in bytes.
    pitch_bytes: u32,
    /// Alignment of the level.
    alignment: u32,
    /// Padded elements across, down and deep (or array size).
    padded: [u32; 3],
    /// Elements holding data across and down.
    elements: [u32; 2],
    /// Texels across and down.
    texels: [u32; 2],
    /// Depth of a volume level, else the array size.
    depth_or_array: u32,
    /// Samples per texel.
    samples: u32,
    /// The swizzle mode.
    swizzle: u32,
    /// Bank rotation, unused on this GPU.
    bank_rotation: [u64; 2],
    /// Depth slices a block holds.
    slice_depth: u32,
    /// Whether the level is in the mip tail.
    in_tail: u32,
    /// Where a volume's tail level starts: x in bits 0-10, y in 11-21.
    tail_position: u32,
}

/// One plane in the console's layout record.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
struct PlaneRecord {
    /// 1 data, 7 depth, 8 stencil.
    usage: u32,
    /// Bytes of the plane.
    size: u64,
    /// Bytes of one slice of the plane.
    slice_size: u64,
    /// Bytes from the texture's start.
    offset: u64,
    /// Alignment of the plane.
    alignment: u64,
    /// Bytes per element.
    element_bytes: u32,
    /// Levels outside the tail.
    standard_mips: u32,
    /// Levels in the tail.
    tail_mips: u32,
    /// Every level.
    mips: [MipRecord; RECORD_MIPS],
}

/// The console's layout record of a texture.
#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
struct LayoutRecord {
    /// Bytes of the texture.
    size: u64,
    /// Alignment of the texture.
    alignment: u64,
    /// Levels per plane.
    mips: u32,
    /// Planes.
    planes: u32,
    /// Every plane.
    plane: [PlaneRecord; RECORD_PLANES],
    /// The `D3D12_RESOURCE_DIMENSION`.
    dimension: u32,
}

/// `D3D12_PACKED_MIP_INFO`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct PackedMips {
    /// Levels outside the tail.
    standard: u8,
    /// Levels in the tail.
    packed: u8,
    /// Tiles the tail takes.
    tiles: u32,
    /// The tail's first tile.
    start: u32,
}

/// `D3D12_SUBRESOURCE_TILING`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct SubresourceTiling {
    /// Tiles across.
    width: u32,
    /// Tiles down.
    height: u16,
    /// Tiles deep.
    depth: u16,
    /// The first tile.
    start: u32,
}

/// The `D3D12_RESOURCE_DIMENSION` of `dimension`.
const fn dimension_number(dimension: Dimension) -> u32 {
    match dimension {
        Dimension::D1 => 2,
        Dimension::D2 => 3,
        Dimension::D3 => 4,
    }
}

/// `XGSuggestSwizzleMode(desc, flags, layout out)`: the layout field naming
/// the mode the library picks, as `0x100 | mode`. A mode the field already
/// names is not kept; the 64 KiB tiled layouts are.
///
/// # Safety
///
/// `desc` is null or a description; `out` is null or room for a value.
pub(crate) unsafe extern "system" fn suggest_swizzle_mode(
    desc: *const ResourceDesc,
    _flags: u32,
    out: *mut u32,
) -> i32 {
    let Some(desc) = (unsafe { resource::read_desc(desc) }) else {
        return E_INVALIDARG;
    };
    let Some(texture) = resource::texture_desc(&desc) else {
        return E_INVALIDARG;
    };
    let layout = match texture.layout {
        kept @ (LAYOUT_64KB_UNDEFINED | LAYOUT_64KB_STANDARD) => kept,
        _ => 0,
    };
    let Some(mode) = swizzle_for(texture.dimension, layout, texture.flags) else {
        return E_INVALIDARG;
    };
    if out.is_null() {
        return E_INVALIDARG;
    }
    unsafe { out.write_unaligned(LAYOUT_SWIZZLE | mode.0) };
    S_OK
}

/// `XGCreateTextureComputer(desc, computer out)`.
///
/// # Safety
///
/// `desc` is null or a description; `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create_texture_computer(
    desc: *const ResourceDesc,
    out: *mut *mut c_void,
) -> i32 {
    let Some(desc) = (unsafe { resource::read_desc(desc) }) else {
        return E_INVALIDARG;
    };
    let Some(texture_desc) = resource::texture_desc(&desc) else {
        return E_INVALIDARG;
    };
    let texture = match Texture::new(&texture_desc, crate::pipes()) {
        Ok(texture) if texture.mips as usize <= RECORD_MIPS => texture,
        _ => {
            tracing::warn!(target: "xg", ?texture_desc, "the game asked for the layout of a texture Ravana cannot lay out");
            return E_INVALIDARG;
        }
    };
    if out.is_null() {
        return E_INVALIDARG;
    }
    tracing::debug!(
        target: "xg",
        width = texture_desc.width,
        height = texture_desc.height,
        depth = texture_desc.depth_or_array,
        mips = texture.mips,
        format = texture_desc.format,
        swizzle = texture.swizzle.0,
        bytes = texture.size,
        "texture computer"
    );
    let state = ComputerState {
        desc: texture_desc,
        texture,
    };
    unsafe { out.write(Object::create(&COMPUTER_TABLE, state)) };
    S_OK
}

/// The computer behind `this`.
///
/// # Safety
///
/// `this` is a texture computer of Ravana's.
unsafe fn computer<'a>(this: *mut c_void) -> &'a ComputerState {
    unsafe { Object::<ComputerState>::get(this) }
}

/// The record of level `mip` of `layout`.
fn mip_record(desc: &TextureDesc, layout: &Layout, mip: u32) -> MipRecord {
    let Some(level) = layout.mips.get(mip as usize).copied() else {
        return MipRecord::default();
    };
    let bytes = layout.element_bytes();
    let volume = desc.dimension == Dimension::D3;
    let array = if volume {
        1
    } else {
        desc.depth_or_array.max(1)
    };
    let block = layout.desc.block;
    let mut record = MipRecord {
        pitch_texels: level.pitch * block,
        pitch_bytes: level.pitch * bytes,
        padded: [
            level.pitch,
            level.rows,
            if volume { level.slices } else { array },
        ],
        elements: [level.width, level.height],
        texels: [(desc.width >> mip).max(1), (desc.height >> mip).max(1)],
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
            if layout.thick {
                record.slice_size = layout.alignment / u64::from(layout.block[2]);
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

/// The record of `plane`, named depth beside a stencil plane or without
/// levels, as the console's library names it.
fn plane_record(state: &ComputerState, plane: &Plane) -> PlaneRecord {
    let layout = &plane.layout;
    let texture = &state.texture;
    let depth = state.desc.flags & ALLOW_DEPTH_STENCIL != 0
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
        *slot = mip_record(&state.desc, layout, mip);
    }
    record
}

/// Slot 2, `GetResourceLayout(layout out)`.
///
/// # Safety
///
/// `this` is a texture computer; `out` is null or room for the record.
unsafe extern "system" fn layout(this: *mut c_void, out: *mut LayoutRecord) -> i32 {
    if out.is_null() {
        return E_INVALIDARG;
    }
    let state = unsafe { computer(this) };
    let texture = &state.texture;
    let mut record = LayoutRecord {
        size: texture.size,
        alignment: texture.alignment,
        mips: texture.mips,
        planes: u32::try_from(texture.planes.len()).unwrap_or(0),
        dimension: dimension_number(state.desc.dimension),
        ..LayoutRecord::default()
    };
    for (plane, slot) in texture.planes.iter().zip(record.plane.iter_mut()) {
        *slot = plane_record(state, plane);
    }
    unsafe { out.write_unaligned(record) };
    S_OK
}

/// Slot 3, `GetResourceSizeBytes`.
///
/// # Safety
///
/// `this` is a texture computer.
unsafe extern "system" fn size_bytes(this: *mut c_void) -> u64 {
    unsafe { computer(this) }.texture.size
}

/// Slot 4, `GetResourceBaseAlignmentBytes`.
///
/// # Safety
///
/// `this` is a texture computer.
unsafe extern "system" fn alignment_bytes(this: *mut c_void) -> u64 {
    unsafe { computer(this) }.texture.alignment
}

/// Slot 5, `GetMipLevelOffsetBytes(plane, mip)`: where the level starts in
/// the texture's first slice.
///
/// # Safety
///
/// `this` is a texture computer.
unsafe extern "system" fn mip_offset(this: *mut c_void, plane: u32, mip: u32) -> u64 {
    let state = unsafe { computer(this) };
    let Some(plane) = state.texture.planes.get(plane as usize) else {
        return 0;
    };
    plane.layout.mips.get(mip as usize).map_or(0, |level| {
        plane.offset + level.offset + level.tail.map_or(0, |tail| u64::from(tail.offset))
    })
}

/// Slot 6, `GetTexelElementOffsetBytes(plane, mip, x, y, z or slice,
/// sample, bit offset out)`: the element's bytes from the texture's start,
/// 0 outside the texture.
///
/// # Safety
///
/// `this` is a texture computer; `bit` is null or room for a value.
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
    let state = unsafe { computer(this) };
    let Some(plane) = state.texture.planes.get(plane as usize) else {
        return 0;
    };
    let Ok(x) = u32::try_from(x) else {
        return 0;
    };
    plane
        .layout
        .offset(mip, x, y, z, sample)
        .map_or(0, |offset| plane.offset + offset)
}

/// The plane, level and slice of `subresource`, and the bytes of its
/// tiled plane.
fn subresource(
    state: &ComputerState,
    plane: u32,
    subresource: u32,
) -> Option<(&Plane, u32, u32, usize)> {
    let plane = state.texture.planes.get(plane as usize)?;
    let mips = state.texture.mips.max(1);
    let bytes = usize::try_from(plane.layout.size).ok()?;
    Some((plane, subresource % mips, subresource / mips, bytes))
}

/// The linear bytes level `mip` of `layout` takes with rows `row` and
/// depth slices `depth` bytes apart.
fn linear_bytes(layout: &Layout, mip: u32, row: usize, depth: usize) -> Option<usize> {
    let level = layout.mips.get(mip as usize)?;
    let depths = layout.subresource_depth(mip) as usize;
    let row_bytes = level.width as usize * layout.element_bytes() as usize;
    Some((depths - 1) * depth + (level.height as usize).saturating_sub(1) * row + row_bytes)
}

/// The answer for a copy's outcome.
fn copy_result(result: Result<(), Error>, state: &ComputerState, what: &str) -> i32 {
    match result {
        Ok(()) => S_OK,
        Err(error) => {
            tracing::warn!(target: "xg", ?error, desc = ?state.desc, "a copy {what} a texture failed");
            E_INVALIDARG
        }
    }
}

/// Slot 8, `CopyIntoSubresource(tiled base, plane, subresource, linear
/// rows, row pitch, depth pitch)`.
///
/// # Safety
///
/// `this` is a texture computer; `tiled` holds the texture and `linear` its
/// rows, as the game passes them.
unsafe extern "system" fn copy_into(
    this: *mut c_void,
    tiled: *mut u8,
    plane: u32,
    index: u32,
    linear: *const u8,
    row: u32,
    depth: u32,
) -> i32 {
    let state = unsafe { computer(this) };
    let (row, depth) = (row as usize, depth as usize);
    let Some((plane, mip, slice, size)) = subresource(state, plane, index) else {
        return E_INVALIDARG;
    };
    let Some(length) = linear_bytes(&plane.layout, mip, row, depth) else {
        return E_INVALIDARG;
    };
    if tiled.is_null() || linear.is_null() {
        return E_INVALIDARG;
    }
    let start = tiled.wrapping_add(usize::try_from(plane.offset).unwrap_or(0));
    let target = unsafe { std::slice::from_raw_parts_mut(start, size) };
    let source = unsafe { std::slice::from_raw_parts(linear, length) };
    copy_result(
        plane.layout.tile(target, mip, slice, source, row, depth),
        state,
        "into",
    )
}

/// Slot 9, `CopyFromSubresource(linear rows, plane, subresource, sample,
/// tiled base, row pitch, depth pitch)`.
///
/// # Safety
///
/// `this` is a texture computer; `tiled` holds the texture and `linear` its
/// rows, as the game passes them.
unsafe extern "system" fn copy_from(
    this: *mut c_void,
    linear: *mut u8,
    plane: u32,
    index: u32,
    _sample: u32,
    tiled: *const u8,
    row: u32,
    depth: u32,
) -> i32 {
    let state = unsafe { computer(this) };
    let (row, depth) = (row as usize, depth as usize);
    let Some((plane, mip, slice, size)) = subresource(state, plane, index) else {
        return E_INVALIDARG;
    };
    let Some(length) = linear_bytes(&plane.layout, mip, row, depth) else {
        return E_INVALIDARG;
    };
    if tiled.is_null() || linear.is_null() {
        return E_INVALIDARG;
    }
    let start = tiled.wrapping_add(usize::try_from(plane.offset).unwrap_or(0));
    let source = unsafe { std::slice::from_raw_parts(start, size) };
    let target = unsafe { std::slice::from_raw_parts_mut(linear, length) };
    copy_result(
        plane.layout.detile(source, mip, slice, target, row, depth),
        state,
        "out of",
    )
}

/// Slot 10, `GetResourceTiling(tile count out, packed levels out, tile
/// shape out, subresource count in and out, first subresource, tilings
/// out)`, in 64 KiB tiles of the first plane of a 2D texture. The tail is
/// the packed part, the first tile of each slice; with a tail only the
/// first slice's levels are listed, a second slice's as zeroes, as the
/// console's library does.
///
/// # Safety
///
/// `this` is a texture computer; each output is null or room for its
/// answer, `out` for `*count` entries.
unsafe extern "system" fn tiling(
    this: *mut c_void,
    tiles: *mut u32,
    packed: *mut PackedMips,
    shape: *mut [u32; 3],
    count: *mut u32,
    first: u32,
    out: *mut SubresourceTiling,
) -> i32 {
    let state = unsafe { computer(this) };
    let Some(plane) = state.texture.planes.first() else {
        return E_FAIL;
    };
    let layout = &plane.layout;
    if layout.alignment != TILE {
        return E_FAIL;
    }
    if layout.thick {
        return E_NOTIMPL;
    }
    let mips = state.texture.mips;
    let standard = layout.first_tail_mip;
    let tail = standard < mips;
    let tail_tiles = match standard {
        0 => layout.slice_size / TILE,
        _ if tail => layout
            .mips
            .get(standard as usize - 1)
            .map_or(0, |level| level.offset / TILE),
        _ => 0,
    };
    if !tiles.is_null() {
        unsafe { tiles.write_unaligned(u32::try_from(layout.size / TILE).unwrap_or(u32::MAX)) };
    }
    if !packed.is_null() {
        let info = PackedMips {
            standard: u8::try_from(standard).unwrap_or(u8::MAX),
            packed: u8::try_from(mips - standard).unwrap_or(u8::MAX),
            tiles: u32::try_from(tail_tiles).unwrap_or(u32::MAX),
            start: 0,
        };
        unsafe { packed.write_unaligned(info) };
    }
    if !shape.is_null() {
        let texels = layout.desc.block;
        let size = [
            layout.block[0] * texels,
            layout.block[1] * texels,
            layout.block[2],
        ];
        unsafe { shape.write_unaligned(size) };
    }
    if count.is_null() || standard == 0 {
        if !count.is_null() {
            unsafe { count.write_unaligned(0) };
        }
        return S_OK;
    }
    let room = unsafe { count.read_unaligned() };
    let slices = if tail {
        layout.slices.min(2)
    } else {
        layout.slices
    };
    let listed = (standard * slices).saturating_sub(first).min(room);
    for index in 0..listed {
        let (slice, mip) = ((first + index) / standard, (first + index) % standard);
        let entry = match layout.mips.get(mip as usize) {
            Some(level) if !(tail && slice > 0) => SubresourceTiling {
                width: level.pitch / layout.block[0],
                height: u16::try_from(level.rows / layout.block[1]).unwrap_or(u16::MAX),
                depth: 1,
                start: u32::try_from((u64::from(slice) * layout.slice_size + level.offset) / TILE)
                    .unwrap_or(u32::MAX),
            },
            _ => SubresourceTiling {
                width: 0,
                height: 0,
                depth: 0,
                start: 0,
            },
        };
        if !out.is_null() {
            unsafe { out.wrapping_add(index as usize).write_unaligned(entry) };
        }
    }
    unsafe { count.write_unaligned(listed) };
    S_OK
}

/// Slot 12, `IsTiledResource`: whether the texture was described as a
/// reserved resource's 64 KiB tiles of the driver's swizzle.
///
/// # Safety
///
/// `this` is a texture computer.
unsafe extern "system" fn is_tiled(this: *mut c_void) -> i32 {
    i32::from(unsafe { computer(this) }.desc.layout == LAYOUT_64KB_UNDEFINED)
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use super::{
        LayoutRecord, MipRecord, PlaneRecord, create_texture_computer, suggest_swizzle_mode,
    };

    /// A `D3D12_RESOURCE_DESC` of a 2D texture.
    fn desc(width: u64, height: u32, mips: u16, format: u32, layout: u32, flags: u32) -> [u8; 56] {
        let mut bytes = [0_u8; 56];
        bytes[0..4].copy_from_slice(&3_u32.to_le_bytes());
        bytes[16..24].copy_from_slice(&width.to_le_bytes());
        bytes[24..28].copy_from_slice(&height.to_le_bytes());
        bytes[28..30].copy_from_slice(&1_u16.to_le_bytes());
        bytes[30..32].copy_from_slice(&mips.to_le_bytes());
        bytes[32..36].copy_from_slice(&format.to_le_bytes());
        bytes[36..40].copy_from_slice(&1_u32.to_le_bytes());
        bytes[44..48].copy_from_slice(&layout.to_le_bytes());
        bytes[48..52].copy_from_slice(&flags.to_le_bytes());
        bytes
    }

    /// The records are the console's sizes.
    #[test]
    fn record_sizes() {
        assert_eq!(size_of::<MipRecord>(), 0x70);
        assert_eq!(size_of::<PlaneRecord>(), 0x6C8);
        assert_eq!(size_of::<LayoutRecord>(), 0x1B40);
        assert_eq!(std::mem::offset_of!(MipRecord, pitch_bytes), 0x1C);
        assert_eq!(std::mem::offset_of!(MipRecord, bank_rotation), 0x50);
        assert_eq!(std::mem::offset_of!(PlaneRecord, mips), 0x38);
        assert_eq!(std::mem::offset_of!(LayoutRecord, dimension), 0x1B38);
    }

    /// The suggestion names a mode; a computer lays the texture out,
    /// copies rows in and out, and is released.
    #[test]
    fn computer() {
        let plain = desc(300, 200, 3, 28, 0, 0);
        let mut suggested = 0;
        let result = unsafe { suggest_swizzle_mode(plain.as_ptr().cast(), 0, &raw mut suggested) };
        assert_eq!((result, suggested), (0, 0x105));
        let mut computer: *mut c_void = std::ptr::null_mut();
        let named = desc(300, 200, 3, 28, suggested, 0);
        let result = unsafe { create_texture_computer(named.as_ptr().cast(), &raw mut computer) };
        assert_eq!(result, 0);
        let mut record = Box::new(LayoutRecord::default());
        assert_eq!(unsafe { super::layout(computer, &raw mut *record) }, 0);
        assert_eq!((record.mips, record.planes, record.dimension), (3, 1, 3));
        assert_eq!(record.plane[0].mips[0].pitch_bytes, 320 * 4);
        assert_eq!(record.size, unsafe { super::size_bytes(computer) });
        let rows: Vec<u8> = (0_u32..300 * 200 * 4)
            .map(|index| u8::try_from(index % 253).unwrap())
            .collect();
        let mut tiled = vec![0_u8; usize::try_from(record.size).unwrap()];
        let into =
            unsafe { super::copy_into(computer, tiled.as_mut_ptr(), 0, 0, rows.as_ptr(), 1200, 0) };
        assert_eq!(into, 0);
        let mut back = vec![0_u8; rows.len()];
        let out = unsafe {
            super::copy_from(
                computer,
                back.as_mut_ptr(),
                0,
                0,
                0,
                tiled.as_ptr(),
                1200,
                0,
            )
        };
        assert_eq!((out, back == rows), (0, true));
        assert_eq!(
            unsafe { crate::object::release::<super::ComputerState>(computer) },
            0
        );
    }
}
