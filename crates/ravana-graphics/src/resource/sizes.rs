//! The sizes the device tells: the memory a set of resources takes
//! together, and the copyable footprints of a resource's subresources by
//! the PC's documented rules, with the console's depth and stencil planes.

use std::ffi::c_void;

use super::formats::{BUFFER, ResourceDescription, TEXTURE_3D, element, footprint, levels};

/// The alignment a set of resources starts at.
const LEAST_ALIGNMENT: u64 = 1 << 16;

/// The alignment each subresource's footprint is placed at.
const PLACEMENT: u64 = 512;

/// The row pitch alignment of a plain plane.
const PITCH: u64 = 256;

/// The row pitch alignment of a depth or stencil plane.
const PLANE_PITCH: u64 = 512;

/// The depth plane's format of a depth-stencil format.
const DEPTH_PLANE: u32 = 39;

/// The stencil plane's format.
const STENCIL_PLANE: u32 = 60;

/// `D3D12_RESOURCE_ALLOCATION_INFO`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AllocationInfo {
    /// The bytes.
    pub size: u64,
    /// The alignment.
    pub alignment: u64,
}

/// What `descriptions` take together: each placed after the last at its
/// own alignment, the size where the last ends; an item with no size
/// makes the whole answer `u64::MAX` at alignment 0.
pub fn together(descriptions: &[ResourceDescription]) -> AllocationInfo {
    let mut total = AllocationInfo {
        size: 0,
        alignment: LEAST_ALIGNMENT,
    };
    for description in descriptions {
        let Some((size, alignment)) = footprint(description) else {
            tracing::warn!(target: "d3d12", format = description.format, dimension = description.dimension, "no size for a resource asked about");
            return AllocationInfo {
                size: u64::MAX,
                alignment: 0,
            };
        };
        let offset = total.size.next_multiple_of(alignment);
        total.size = offset.saturating_add(size);
        total.alignment = total.alignment.max(alignment);
    }
    total
}

/// `GetResourceAllocationInfo(visible, count, descriptions)`, device slot
/// 25, which returns a structure: the room for it comes first and the
/// device second; written to `out`, and `out` given back; no descriptions
/// count as none.
///
/// # Safety
///
/// `descriptions` is null or `count` descriptions; `out` is null or room
/// for the answer.
pub unsafe extern "system" fn allocation_info(
    out: *mut AllocationInfo,
    _device: *mut c_void,
    _visible: u32,
    count: u32,
    descriptions: *const ResourceDescription,
) -> *mut AllocationInfo {
    let listed = if descriptions.is_null() {
        &[][..]
    } else {
        let length = usize::try_from(count).unwrap_or(0);
        unsafe { std::slice::from_raw_parts(descriptions, length) }
    };
    if !out.is_null() {
        unsafe { out.write_unaligned(together(listed)) };
    }
    out
}

/// The bytes between newer resource descriptions: the plain description
/// with the sampler-feedback mip region in its tail.
pub const NEWER_DESCRIPTION: usize = 64;

/// `D3D12_RESOURCE_ALLOCATION_INFO1`: where an item lies among the others,
/// its alignment and its bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ItemInfo {
    /// Where it starts.
    pub offset: u64,
    /// Its alignment.
    pub alignment: u64,
    /// Its bytes.
    pub size: u64,
}

/// What `descriptions` take together, as [`together`], with each item's
/// place: an item with no size, and every one after it, gets
/// (`u64::MAX`, 0, `u64::MAX`).
pub fn together_with_items(
    descriptions: &[ResourceDescription],
) -> (AllocationInfo, Vec<ItemInfo>) {
    let mut total = AllocationInfo {
        size: 0,
        alignment: LEAST_ALIGNMENT,
    };
    let mut items = Vec::with_capacity(descriptions.len());
    for description in descriptions {
        let Some((size, alignment)) = footprint(description) else {
            tracing::warn!(target: "d3d12", format = description.format, dimension = description.dimension, "no size for a resource asked about");
            let unknown = ItemInfo {
                offset: u64::MAX,
                alignment: 0,
                size: u64::MAX,
            };
            items.resize(descriptions.len(), unknown);
            let whole = AllocationInfo {
                size: u64::MAX,
                alignment: 0,
            };
            return (whole, items);
        };
        let offset = total.size.next_multiple_of(alignment);
        items.push(ItemInfo {
            offset,
            alignment,
            size,
        });
        total.size = offset.saturating_add(size);
        total.alignment = total.alignment.max(alignment);
    }
    (total, items)
}

/// `GetResourceAllocationInfo2(visible, count, descriptions, items)`,
/// device slot 0x360: as `GetResourceAllocationInfo` over the newer
/// descriptions, 64 bytes apart, each item's place written to `items`
/// when it is not null; the answer's room comes first and the device
/// second.
///
/// # Safety
///
/// `descriptions` is null or `count` newer descriptions; `items` is null
/// or room for `count` items; `out` is null or room for the answer.
pub unsafe extern "system" fn allocation_info_2(
    out: *mut AllocationInfo,
    _device: *mut c_void,
    _visible: u32,
    count: u32,
    descriptions: *const u8,
    items: *mut ItemInfo,
) -> *mut AllocationInfo {
    let listed: Vec<ResourceDescription> = if descriptions.is_null() {
        Vec::new()
    } else {
        (0..usize::try_from(count).unwrap_or(0))
            .map(|index| {
                let at = descriptions.wrapping_add(index * NEWER_DESCRIPTION);
                unsafe { at.cast::<ResourceDescription>().read_unaligned() }
            })
            .collect()
    };
    let (total, places) = together_with_items(&listed);
    if !items.is_null() {
        for (index, place) in places.iter().enumerate() {
            unsafe { items.wrapping_add(index).write_unaligned(*place) };
        }
    }
    if !out.is_null() {
        unsafe { out.write_unaligned(total) };
    }
    out
}

/// `D3D12_PLACED_SUBRESOURCE_FOOTPRINT`, 32 bytes.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Placed {
    /// Where it starts.
    pub offset: u64,
    /// Its format.
    pub format: u32,
    /// Its width.
    pub width: u32,
    /// Its height.
    pub height: u32,
    /// Its depth.
    pub depth: u32,
    /// Its row pitch.
    pub pitch: u32,
}

/// One subresource's footprint at offset 0, with its rows and row size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Footprint {
    /// The placed footprint, at offset 0.
    pub placed: Placed,
    /// Its rows.
    pub rows: u32,
    /// The bytes of a row.
    pub row_size: u64,
}

/// The footprint of subresource `index` of `description`; `None` for one
/// it does not have.
pub fn subresource(description: &ResourceDescription, index: u32) -> Option<Footprint> {
    if description.dimension == BUFFER {
        let width = u32::try_from(description.width).ok()?;
        return (index == 0).then(|| Footprint {
            placed: Placed {
                offset: 0,
                format: 0,
                width,
                height: 1,
                depth: 1,
                pitch: u32::try_from(u64::from(width).next_multiple_of(PITCH)).unwrap_or(u32::MAX),
            },
            rows: 1,
            row_size: u64::from(width),
        });
    }
    let level_count = levels(description).max(1);
    let volume = description.dimension == TEXTURE_3D;
    let slices = if volume {
        1
    } else {
        u32::from(description.depth_or_array.max(1))
    };
    let level = index % level_count;
    let plane = index / level_count / slices;
    let two_planes = matches!(description.format, 19..=22 | 44..=47);
    let (format, alignment) = match (two_planes, plane) {
        (true, 0) => (DEPTH_PLANE, PLANE_PITCH),
        (true, 1) => (STENCIL_PLANE, PLANE_PITCH),
        (false, 0) => (description.format, PITCH),
        _ => return None,
    };
    let (bytes, block) = element(format)?;
    let width = (description.width >> level).max(1).next_multiple_of(block);
    let height = (u64::from(description.height) >> level)
        .max(1)
        .next_multiple_of(block);
    let depth = if volume {
        (u64::from(description.depth_or_array) >> level).max(1)
    } else {
        1
    };
    let row_size = width / block * bytes;
    Some(Footprint {
        placed: Placed {
            offset: 0,
            format,
            width: u32::try_from(width).ok()?,
            height: u32::try_from(height).ok()?,
            depth: u32::try_from(depth).ok()?,
            pitch: u32::try_from(row_size.next_multiple_of(alignment)).ok()?,
        },
        rows: u32::try_from(height / block).ok()?,
        row_size,
    })
}

/// `GetCopyableFootprints(description, first, count, base, layouts, rows,
/// row sizes, total)`, device slot 38: each subresource from `first`
/// placed at the running end rounded up to 512, from `base`; one it does
/// not have, or every one with no description, writes its fields as
/// unknown, the total is then unknown, and one warning says so.
///
/// # Safety
///
/// `description` is null or a description; each output is null or room
/// for `count` entries (the total for one).
pub unsafe extern "system" fn copyable_footprints(
    _device: *mut c_void,
    description: *const ResourceDescription,
    first: u32,
    count: u32,
    base: u64,
    layouts: *mut Placed,
    rows: *mut u32,
    row_sizes: *mut u64,
    total: *mut u64,
) {
    let description = (!description.is_null()).then(|| unsafe { description.read_unaligned() });
    let mut end = base;
    let mut known = description.is_some();
    for slot in 0..usize::try_from(count).unwrap_or(0) {
        let index = first.saturating_add(u32::try_from(slot).unwrap_or(u32::MAX));
        let found = description
            .as_ref()
            .and_then(|description| subresource(description, index));
        known &= found.is_some();
        let (placed, row_count, row_size) = place(&mut end, found);
        if !layouts.is_null() {
            let at = unsafe { layouts.add(slot) };
            unsafe { at.write_unaligned(placed) };
        }
        if !rows.is_null() {
            let at = unsafe { rows.add(slot) };
            unsafe { at.write_unaligned(row_count) };
        }
        if !row_sizes.is_null() {
            let at = unsafe { row_sizes.add(slot) };
            unsafe { at.write_unaligned(row_size) };
        }
    }
    if !known {
        let format = description.map(|description| description.format);
        tracing::warn!(target: "d3d12", ?format, first, count, "copyable footprints asked of subresources the resource does not have");
    }
    if !total.is_null() {
        let value = if known { end - base } else { u64::MAX };
        unsafe { total.write_unaligned(value) };
    }
}

/// Places `found` at the running `end` rounded up to 512, moving the end
/// past its last row: the footprint, its rows and its row size; one not
/// found leaves the end and gives its fields as unknown.
fn place(end: &mut u64, found: Option<Footprint>) -> (Placed, u32, u64) {
    let Some(footprint) = found else {
        let unknown = Placed {
            offset: u64::MAX,
            ..Placed::default()
        };
        return (unknown, u32::MAX, u64::MAX);
    };
    let offset = end.next_multiple_of(PLACEMENT);
    let rows_down =
        (u64::from(footprint.rows) * u64::from(footprint.placed.depth)).saturating_sub(1);
    *end = offset + u64::from(footprint.placed.pitch) * rows_down + footprint.row_size;
    let placed = Placed {
        offset,
        ..footprint.placed
    };
    (placed, footprint.rows, footprint.row_size)
}
