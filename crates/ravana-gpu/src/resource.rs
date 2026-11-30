//! Heaps and resources. GPU addresses are the game's own addresses, so a
//! resource is a description over memory: a committed one owns a block,
//! a placed one sits in its heap's memory, and one created at an address
//! is a view of memory the game mapped itself.

use std::ffi::c_void;
use std::sync::{Arc, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Heap, ID3D12Heap1, ID3D12Resource, ID3D12Resource1, ID3D12Resource2,
};
use windows::core::{GUID, Interface};

use ravana_formats::{Dimension, Swizzle, Texture, TextureDesc};

use crate::ledger::census::{self, Evidence};
use crate::memory::Block;
use crate::object::{
    E_INVALIDARG, E_OUTOFMEMORY, Kind, Object, PAGEABLE, S_OK, SLOTS, Table, add_ref, hand_over,
    kind, missing_slots, query, release, table, try_add_ref,
};
use crate::texture::{self, HostTexture};
use crate::upload;

/// The smallest resource alignment: 64 KiB.
const SMALL_ALIGNMENT: u64 = 1 << 16;

/// The alignment of multisampled textures: 4 MiB.
const MSAA_ALIGNMENT: u64 = 4 << 20;

/// Row pitch alignment of copyable footprints.
const PITCH_ALIGNMENT: u64 = 256;

/// Placement alignment of copyable footprints.
const PLACEMENT_ALIGNMENT: u64 = 512;

/// `D3D12_RESOURCE_DIMENSION_BUFFER`.
const BUFFER: u32 = 1;

/// `D3D12_RESOURCE_DIMENSION_TEXTURE3D`.
const TEXTURE_3D: u32 = 4;

/// `D3D12_HEAP_TYPE_READBACK`.
const READBACK: u32 = 3;

/// `D3D12_HEAP_TYPE_CUSTOM`.
const CUSTOM: u32 = 4;

/// `D3D12_CPU_PAGE_PROPERTY_WRITE_BACK`.
const WRITE_BACK: u32 = 3;

/// `D3D12_HEAP_FLAG_CREATE_NOT_ZEROED`.
const NOT_ZEROED: u32 = 0x1000;

/// The size from which resource memory is asked for in large pages.
const LARGE_PAGE: u64 = 2 << 20;

/// The allocator id of the console's Direct3D runtime.
const D3D_ALLOCATOR: u64 = 128;

/// Page size field value: 64 KiB pages.
const PAGES_64K: u64 = 1;

/// Page size field value: large (2 MiB) pages.
const PAGES_LARGE: u64 = 2;

/// Memory type field value: write-combined graphics memory.
const WRITE_COMBINED: u64 = 1;

/// Memory type field value: cacheable graphics memory.
const CACHEABLE: u64 = 2;

/// The heap's method table.
static HEAP_TABLE: Table = Table({
    let mut slots: [*const (); SLOTS] = table(
        missing_slots!(kind::HEAP),
        query::<HeapState> as *const (),
        add_ref::<HeapState> as *const (),
        release::<HeapState> as *const (),
    );
    slots[8] = heap_desc as *const ();
    slots
});

/// The resource's method table.
static RESOURCE_TABLE: Table = Table({
    let mut slots: [*const (); SLOTS] = table(
        missing_slots!(kind::RESOURCE),
        query::<ResourceState> as *const (),
        add_ref::<ResourceState> as *const (),
        release::<ResourceState> as *const (),
    );
    slots[8] = map as *const ();
    slots[9] = unmap as *const ();
    slots[10] = resource_desc as *const ();
    slots[11] = gpu_address as *const ();
    slots[14] = heap_properties as *const ();
    slots[16] = resource_desc1 as *const ();
    slots
});

/// `D3D12_HEAP_PROPERTIES`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct HeapProperties {
    /// Heap type.
    kind: u32,
    /// CPU page property.
    cpu_page: u32,
    /// Memory pool preference.
    pool: u32,
    /// Creation node mask.
    creation_nodes: u32,
    /// Visible node mask.
    visible_nodes: u32,
}

/// `D3D12_HEAP_DESC`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeapDesc {
    /// Bytes.
    size: u64,
    /// Properties.
    properties: HeapProperties,
    /// Alignment.
    alignment: u64,
    /// Flags.
    flags: u32,
}

/// `D3D12_RESOURCE_DESC`, which `D3D12_RESOURCE_DESC1` starts with.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct ResourceDesc {
    /// Dimension.
    dimension: u32,
    /// Alignment.
    alignment: u64,
    /// Width in texels or bytes.
    width: u64,
    /// Height.
    height: u32,
    /// Depth or array size.
    depth_or_array: u16,
    /// Mip levels.
    mips: u16,
    /// DXGI format.
    format: u32,
    /// Sample count.
    samples: u32,
    /// Sample quality.
    quality: u32,
    /// Texture layout.
    layout: u32,
    /// Flags.
    flags: u32,
}

/// `D3D12_RESOURCE_ALLOCATION_INFO`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct AllocationInfo {
    /// Bytes.
    size: u64,
    /// Alignment.
    alignment: u64,
}

/// `D3D12_PLACED_SUBRESOURCE_FOOTPRINT`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PlacedFootprint {
    /// Offset of the subresource.
    offset: u64,
    /// Format.
    format: u32,
    /// Width.
    width: u32,
    /// Height.
    height: u32,
    /// Depth.
    depth: u32,
    /// Bytes per row.
    row_pitch: u32,
}

/// A heap.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct HeapState {
    /// The description.
    desc: HeapDesc,
    /// The heap's memory.
    memory: Block,
}

impl Kind for HeapState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        PAGEABLE[3],
        ID3D12Heap::IID,
        ID3D12Heap1::IID,
    ];
}

/// What holds a resource's memory.
#[derive(Debug)]
enum Backing {
    /// A block of its own, kept for the resource's life.
    Committed(#[expect(dead_code, reason = "held only to keep the memory alive")] Block),
    /// Its heap, held by a reference.
    Placed(usize),
    /// Memory the game mapped itself.
    Address,
}

/// A resource.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct ResourceState {
    /// The description.
    desc: ResourceDesc,
    /// The first byte, also the GPU address.
    address: u64,
    /// Heap properties.
    heap: HeapProperties,
    /// Heap flags.
    heap_flags: u32,
    /// What holds the memory.
    backing: Backing,
    /// The PC texture behind a texture, once made; `None` inside when the
    /// PC cannot make it.
    host: OnceLock<Option<Arc<HostTexture>>>,
}

impl Drop for ResourceState {
    /// Lets go of the heap of a placed resource, stops following the
    /// texture's memory, and forgets a texture the GPU writes.
    fn drop(&mut self) {
        crate::refresh::forget(std::ptr::from_ref(self).addr());
        if texture::written_on_gpu(self.desc.flags) {
            crate::placed::forget_written(self.address, std::ptr::from_ref(self).addr());
        }
        if let Backing::Placed(heap) = self.backing {
            let _ = unsafe { release::<HeapState>(heap as *mut c_void) };
        }
    }
}

impl Kind for ResourceState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        PAGEABLE[3],
        ID3D12Resource::IID,
        ID3D12Resource1::IID,
        ID3D12Resource2::IID,
    ];
}

/// Bytes per texel, or per 4x4 block for block-compressed formats, and
/// whether the format is block-compressed.
fn texel_bytes(format: u32) -> (u64, bool) {
    match format {
        1..=4 => (16, false),
        5..=8 => (12, false),
        9..=22 => (8, false),
        48..=59 | 68 | 69 | 85 | 86 | 115 => (2, false),
        60..=66 => (1, false),
        70..=72 | 79..=81 => (8, true),
        73..=78 | 82..=84 | 94..=99 => (16, true),
        _ => (4, false),
    }
}

/// The rows and bytes per row of level `mip` of `desc`.
fn level_shape(desc: &ResourceDesc, mip: u32) -> (u64, u64, u64) {
    let (bytes, blocks) = texel_bytes(desc.format);
    let width = (desc.width >> mip).max(1);
    let height = u64::from((desc.height >> mip).max(1));
    let depth = if desc.dimension == TEXTURE_3D {
        u64::from((u32::from(desc.depth_or_array) >> mip).max(1))
    } else {
        1
    };
    if blocks {
        (width.div_ceil(4) * bytes, height.div_ceil(4), depth)
    } else {
        (width * bytes, height, depth)
    }
}

/// The texture `desc` describes, for the console's layouts; `None` for a
/// buffer or an unknown dimension.
pub(crate) fn texture_desc(desc: &ResourceDesc) -> Option<TextureDesc> {
    let dimension = match desc.dimension {
        2 => Dimension::D1,
        3 => Dimension::D2,
        4 => Dimension::D3,
        _ => return None,
    };
    Some(TextureDesc {
        dimension,
        width: u32::try_from(desc.width).ok()?,
        height: desc.height,
        depth_or_array: u32::from(desc.depth_or_array),
        mips: u32::from(desc.mips),
        format: desc.format,
        samples: desc.samples.max(1),
        layout: desc.layout,
        flags: desc.flags,
    })
}

/// The bytes and alignment a resource takes: a texture as the console
/// lays it out, a buffer in whole 64 KiB pages.
fn footprint(desc: &ResourceDesc) -> AllocationInfo {
    if desc.dimension != BUFFER {
        let laid_out = texture_desc(desc).map(|texture| Texture::new(&texture, crate::pipes()));
        match laid_out {
            Some(Ok(texture)) => {
                let alignment = texture.alignment.max(desc.alignment).max(256);
                return AllocationInfo {
                    size: texture.size.next_multiple_of(alignment),
                    alignment,
                };
            }
            Some(Err(error)) => {
                tracing::debug!(target: "d3d12", ?error, format = desc.format, layout = format_args!("{:#x}", desc.layout), "a texture the console layouts do not cover; sized as linear rows");
            }
            None => {}
        }
    }
    estimate(desc)
}

/// A resource's bytes and alignment as linear rows, for buffers and for
/// textures the console layouts do not cover.
fn estimate(desc: &ResourceDesc) -> AllocationInfo {
    let alignment = if desc.samples > 1 {
        MSAA_ALIGNMENT
    } else {
        SMALL_ALIGNMENT
    }
    .max(desc.alignment);
    if desc.dimension == BUFFER {
        return AllocationInfo {
            size: desc.width.next_multiple_of(SMALL_ALIGNMENT),
            alignment,
        };
    }
    let layers = if desc.dimension == TEXTURE_3D {
        1
    } else {
        u64::from(desc.depth_or_array.max(1))
    };
    let mips = u32::from(desc.mips.max(1));
    let level_bytes: u64 = (0..mips)
        .map(|mip| {
            let (row, rows, depth) = level_shape(desc, mip);
            row.next_multiple_of(PITCH_ALIGNMENT) * rows * depth
        })
        .sum();
    AllocationInfo {
        size: (level_bytes * layers * u64::from(desc.samples.max(1))).next_multiple_of(alignment),
        alignment,
    }
}

/// The allocation attributes resource memory is asked for with: the
/// runtime's allocator id (bits 16-23), large pages from 2 MiB up and
/// 64 KiB pages below (bits 14-15), the alignment as a log2 (bits 24-28)
/// and a graphics memory type (bits 29-32), cacheable where the CPU reads
/// back. The game's allocator hooks place its swap-chain buffers by the
/// page size; the console runtime's own memory types are not known.
fn attributes(size: u64, alignment: u64, heap: HeapProperties) -> u64 {
    let pages = if size >= LARGE_PAGE {
        PAGES_LARGE
    } else {
        PAGES_64K
    };
    let read_back = heap.kind == READBACK || (heap.kind == CUSTOM && heap.cpu_page == WRITE_BACK);
    let memory = if read_back { CACHEABLE } else { WRITE_COMBINED };
    let alignment = u64::from(alignment.max(1).trailing_zeros()).min(0x1f);
    pages << 14 | D3D_ALLOCATOR << 16 | alignment << 24 | memory << 29
}

/// Memory for a resource or heap of `size` bytes aligned to `alignment`
/// from the game's allocator, zeroed unless `heap_flags` say otherwise.
fn game_memory(size: u64, alignment: u64, heap: HeapProperties, heap_flags: u32) -> Option<Block> {
    Block::from_game(
        usize::try_from(size).ok()?,
        usize::try_from(alignment).ok()?,
        attributes(size, alignment, heap),
        heap_flags & NOT_ZEROED == 0,
    )
}

/// Reads a description, or `None` for a null pointer.
///
/// # Safety
///
/// `desc` is null or a description.
pub(crate) unsafe fn read_desc(desc: *const ResourceDesc) -> Option<ResourceDesc> {
    (!desc.is_null()).then(|| unsafe { desc.read_unaligned() })
}

/// Makes a resource over `address`; a texture the GPU writes gets its PC
/// texture now, in PC layout `layout`, and is noted at its address for
/// placed views of the memory.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
#[expect(clippy::too_many_arguments, reason = "the parts of one creation call")]
unsafe fn make(
    desc: ResourceDesc,
    address: u64,
    heap: HeapProperties,
    heap_flags: u32,
    backing: Backing,
    layout: u32,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let host = OnceLock::new();
    if texture::written_on_gpu(desc.flags)
        && let Some(texture) = texture_desc(&desc)
    {
        let _ = host.set(texture::make(&texture, layout));
    }
    let written = host.get().is_some_and(Option::is_some);
    if desc.dimension == BUFFER {
        census::note(address, desc.width, Evidence::Buffer);
    } else if written {
        let laid_out = texture_desc(&desc).map(|texture| Texture::new(&texture, crate::pipes()));
        if let Some(Ok(texture)) = laid_out {
            census::note(address, texture.size, Evidence::Texture);
        }
    }
    let state = ResourceState {
        desc,
        address,
        heap,
        heap_flags,
        backing,
        host,
    };
    let resource = Object::create(&RESOURCE_TABLE, state);
    if written {
        let state = unsafe { Object::<ResourceState>::get(resource) };
        crate::placed::note_written(address, resource, std::ptr::from_ref(state).addr());
    }
    unsafe { hand_over::<ResourceState>(resource, iid, out) }
}

/// `CreateCommittedResource` and `CreateCommittedResourceX(heap
/// properties, heap flags, desc, state, clear value, iid, out)`.
///
/// # Safety
///
/// The pointers are null or the game's structures; `out` is null or room
/// for a pointer.
pub(crate) unsafe extern "system" fn create_committed(
    _device: *mut c_void,
    heap: *const HeapProperties,
    heap_flags: u32,
    desc: *const ResourceDesc,
    state: u32,
    _clear: *const c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let layout = crate::record::layout_of_state(state);
    unsafe { committed(heap, heap_flags, desc, layout, iid, out) }
}

/// A committed resource in game memory whose PC texture, if the GPU writes
/// it, starts in PC layout `layout`.
///
/// # Safety
///
/// The pointers are null or the game's structures; `out` is null or room
/// for a pointer.
unsafe fn committed(
    heap: *const HeapProperties,
    heap_flags: u32,
    desc: *const ResourceDesc,
    layout: u32,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let Some(desc) = (unsafe { read_desc(desc) }) else {
        return E_INVALIDARG;
    };
    let properties = if heap.is_null() {
        HeapProperties::default()
    } else {
        unsafe { heap.read_unaligned() }
    };
    let info = footprint(&desc);
    let Some(block) = game_memory(info.size, info.alignment, properties, heap_flags) else {
        return E_OUTOFMEMORY;
    };
    let address = block.address();
    tracing::debug!(
        target: "d3d12",
        dimension = desc.dimension,
        width = desc.width,
        height = desc.height,
        depth = desc.depth_or_array,
        mips = desc.mips,
        format = desc.format,
        flags = format_args!("{:#x}", desc.flags),
        heap = properties.kind,
        bytes = info.size,
        layout,
        address = format_args!("{address:#x}"),
        "committed resource"
    );
    unsafe {
        make(
            desc,
            address,
            properties,
            heap_flags,
            Backing::Committed(block),
            layout,
            iid,
            out,
        )
    }
}

/// `CreateCommittedResource3(heap properties, heap flags, desc1, layout,
/// clear value, protected session, castable count, castable formats, iid,
/// out)`.
///
/// # Safety
///
/// The pointers are null or the game's structures; `out` is null or room
/// for a pointer.
pub(crate) unsafe extern "system" fn create_committed3(
    _device: *mut c_void,
    heap: *const HeapProperties,
    heap_flags: u32,
    desc: *const ResourceDesc,
    layout: u32,
    _clear: *const c_void,
    _protected: *mut c_void,
    _castable_count: u32,
    _castable: *const u32,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let layout = crate::record::initial_layout(layout);
    unsafe { committed(heap, heap_flags, desc, layout, iid, out) }
}

/// `CreateHeap(desc, iid, out)`.
///
/// # Safety
///
/// `desc` is null or a description; `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create_heap(
    _device: *mut c_void,
    desc: *const HeapDesc,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let desc = unsafe { desc.read_unaligned() };
    let alignment = desc.alignment.max(SMALL_ALIGNMENT);
    let Some(memory) = game_memory(desc.size, alignment, desc.properties, desc.flags) else {
        return E_OUTOFMEMORY;
    };
    tracing::debug!(
        target: "d3d12",
        bytes = desc.size,
        heap = desc.properties.kind,
        flags = format_args!("{:#x}", desc.flags),
        address = format_args!("{:#x}", memory.address()),
        "heap"
    );
    let heap = Object::create(&HEAP_TABLE, HeapState { desc, memory });
    unsafe { hand_over::<HeapState>(heap, iid, out) }
}

/// `CreatePlacedResource(heap, offset, desc, state, clear value, iid,
/// out)`: the resource holds its heap.
///
/// # Safety
///
/// `heap` is a heap of Ravana's; the pointers are null or the game's
/// structures; `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create_placed(
    _device: *mut c_void,
    heap: *mut c_void,
    offset: u64,
    desc: *const ResourceDesc,
    initial: u32,
    _clear: *const c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let Some(desc) = (unsafe { read_desc(desc) }) else {
        return E_INVALIDARG;
    };
    if heap.is_null() {
        return E_INVALIDARG;
    }
    let state = unsafe { Object::<HeapState>::get(heap) };
    let address = state.memory.address() + offset;
    let properties = state.desc.properties;
    let flags = state.desc.flags;
    unsafe { add_ref::<HeapState>(heap) };
    unsafe {
        make(
            desc,
            address,
            properties,
            flags,
            Backing::Placed(heap.addr()),
            crate::record::layout_of_state(initial),
            iid,
            out,
        )
    }
}

/// `CreatePlacedResourceX1(address, desc1, layout, clear value, iid, out)`:
/// a resource over memory the game mapped itself.
///
/// # Safety
///
/// The pointers are null or the game's structures; `out` is null or room
/// for a pointer.
pub(crate) unsafe extern "system" fn create_at_address(
    _device: *mut c_void,
    address: u64,
    desc: *const ResourceDesc,
    layout: u32,
    _clear: *const c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let Some(desc) = (unsafe { read_desc(desc) }) else {
        return E_INVALIDARG;
    };
    unsafe {
        make(
            desc,
            address,
            HeapProperties::default(),
            0,
            Backing::Address,
            crate::record::initial_layout(layout),
            iid,
            out,
        )
    }
}

/// `GetResourceAllocationInfo`, through a hidden first argument: the
/// footprint of `count` resources placed one after another.
///
/// # Safety
///
/// `out` is room for the answer; `descs` holds `count` descriptions.
pub(crate) unsafe extern "system" fn allocation_info(
    out: *mut AllocationInfo,
    _device: *mut c_void,
    _visible: u32,
    count: u32,
    descs: *const ResourceDesc,
) -> *mut AllocationInfo {
    let info = unsafe {
        combined(
            descs,
            count,
            size_of::<ResourceDesc>(),
            std::ptr::null_mut(),
        )
    };
    if !out.is_null() {
        unsafe { out.write_unaligned(info) };
    }
    out
}

/// `GetResourceAllocationInfo2`, through a hidden first argument, with
/// per-resource answers: offset, alignment and size of each.
///
/// # Safety
///
/// `out` is room for the answer; `descs` holds `count` descriptions of the
/// newer layout; `infos` is null or room for `count` answers.
pub(crate) unsafe extern "system" fn allocation_info2(
    out: *mut AllocationInfo,
    _device: *mut c_void,
    _visible: u32,
    count: u32,
    descs: *const ResourceDesc,
    infos: *mut [u64; 3],
) -> *mut AllocationInfo {
    let info = unsafe { combined(descs, count, 64, infos) };
    if !out.is_null() {
        unsafe { out.write_unaligned(info) };
    }
    out
}

/// The footprint of `count` descriptions `stride` bytes apart, placed one
/// after another, writing each one's offset, alignment and size to
/// `infos` when given. The size is where the last one ends, not rounded up
/// to the alignment: the game sizes its archive reads of a small texture by
/// it, and its archives hold such textures in their own 4 KiB pages.
///
/// # Safety
///
/// `descs` holds `count` descriptions `stride` bytes apart; `infos` is null
/// or room for `count` answers.
unsafe fn combined(
    descs: *const ResourceDesc,
    count: u32,
    stride: usize,
    infos: *mut [u64; 3],
) -> AllocationInfo {
    if descs.is_null() || count == 0 {
        return AllocationInfo {
            size: u64::MAX,
            alignment: SMALL_ALIGNMENT,
        };
    }
    let mut total = 0_u64;
    let mut alignment = SMALL_ALIGNMENT;
    for index in 0..usize::try_from(count).unwrap_or(0) {
        let mut desc_bytes = [0_u8; size_of::<ResourceDesc>()];
        let at = descs.cast::<u8>().wrapping_add(index * stride);
        unsafe { at.copy_to_nonoverlapping(desc_bytes.as_mut_ptr(), desc_bytes.len()) };
        let desc = unsafe {
            std::ptr::from_ref(&desc_bytes)
                .cast::<ResourceDesc>()
                .read_unaligned()
        };
        let one = footprint(&desc);
        let offset = total.next_multiple_of(one.alignment);
        if !infos.is_null() {
            let slot = infos.wrapping_add(index);
            unsafe { slot.write_unaligned([offset, one.alignment, one.size]) };
        }
        total = offset + one.size;
        alignment = alignment.max(one.alignment);
    }
    AllocationInfo {
        size: total,
        alignment,
    }
}

/// `GetCopyableFootprints(desc, first, count, base offset, layouts, rows,
/// row sizes, total)`.
///
/// # Safety
///
/// `desc` is null or a description; the out arrays are null or room for
/// `count` entries; `total` is null or room for a value.
pub(crate) unsafe extern "system" fn copyable_footprints(
    _device: *mut c_void,
    desc: *const ResourceDesc,
    first: u32,
    count: u32,
    base: u64,
    layouts: *mut PlacedFootprint,
    rows: *mut u32,
    row_sizes: *mut u64,
    total: *mut u64,
) {
    let Some(desc) = (unsafe { read_desc(desc) }) else {
        return;
    };
    let mips = u32::from(desc.mips.max(1));
    let mut offset = base;
    for index in 0..count {
        let subresource = first + index;
        let mip = if desc.dimension == BUFFER {
            0
        } else {
            subresource % mips
        };
        let (row, row_count, depth) = if desc.dimension == BUFFER {
            (desc.width, 1, 1)
        } else {
            level_shape(&desc, mip)
        };
        let pitch = row.next_multiple_of(PITCH_ALIGNMENT);
        offset = offset.next_multiple_of(PLACEMENT_ALIGNMENT);
        let slot = usize::try_from(index).unwrap_or(0);
        if !layouts.is_null() {
            let footprint = PlacedFootprint {
                offset,
                format: desc.format,
                width: u32::try_from((desc.width >> mip).max(1)).unwrap_or(u32::MAX),
                height: (desc.height >> mip).max(1),
                depth: u32::try_from(depth).unwrap_or(1),
                row_pitch: u32::try_from(pitch).unwrap_or(u32::MAX),
            };
            unsafe { layouts.wrapping_add(slot).write_unaligned(footprint) };
        }
        if !rows.is_null() {
            let count = u32::try_from(row_count).unwrap_or(u32::MAX);
            unsafe { rows.wrapping_add(slot).write_unaligned(count) };
        }
        if !row_sizes.is_null() {
            unsafe { row_sizes.wrapping_add(slot).write_unaligned(row) };
        }
        offset += pitch * row_count * depth;
    }
    if !total.is_null() {
        unsafe { total.write_unaligned(offset - base) };
    }
}

/// `GetCustomHeapProperties`, through a hidden first argument: the
/// console's memory is one pool the CPU reaches for every heap type.
///
/// # Safety
///
/// `out` is null or room for the answer.
pub(crate) unsafe extern "system" fn custom_heap_properties(
    out: *mut HeapProperties,
    _device: *mut c_void,
    nodes: u32,
    kind: u32,
) -> *mut HeapProperties {
    let cpu_page = match kind {
        2 => 2,
        3 => 3,
        _ => 1,
    };
    if !out.is_null() {
        let properties = HeapProperties {
            kind: 4,
            cpu_page,
            pool: 1,
            creation_nodes: nodes,
            visible_nodes: nodes,
        };
        unsafe { out.write_unaligned(properties) };
    }
    out
}

/// `RegisterPagePoolX(address, page count, handle out)`: the pool is the
/// game's own memory, so its handle is its address.
///
/// # Safety
///
/// `out` is null or room for a handle.
pub(crate) unsafe extern "system" fn register_page_pool(
    _device: *mut c_void,
    address: u64,
    pages: u32,
    out: *mut u64,
) -> i32 {
    tracing::debug!(target: "d3d12", address = format_args!("{address:#x}"), pages, "page pool registered");
    crate::remap::register_pool(address, pages);
    if !out.is_null() {
        unsafe { out.write_unaligned(address) };
    }
    S_OK
}

/// `UnregisterPagePoolX(handle)`: the handle is the pool's address.
pub(crate) extern "system" fn unregister_page_pool(_device: *mut c_void, handle: u64) -> i32 {
    crate::remap::unregister_pool(handle);
    S_OK
}

/// `ID3D12Heap::GetDesc`, through the hidden pointer after `this`.
///
/// # Safety
///
/// `this` is a heap of Ravana's; `out` is null or room for a description.
unsafe extern "system" fn heap_desc(this: *mut c_void, out: *mut HeapDesc) -> *mut HeapDesc {
    if !out.is_null() {
        let heap = unsafe { Object::<HeapState>::get(this) };
        unsafe { out.write_unaligned(heap.desc) };
    }
    out
}

/// `Map(subresource, range, data)`: the resource's own address.
///
/// # Safety
///
/// `this` is a resource of Ravana's; `data` is null or room for a pointer.
unsafe extern "system" fn map(
    this: *mut c_void,
    _subresource: u32,
    _range: *const c_void,
    data: *mut *mut c_void,
) -> i32 {
    if !data.is_null() {
        let address = unsafe { Object::<ResourceState>::get(this) }.address;
        unsafe { data.write_unaligned(address as *mut c_void) };
    }
    S_OK
}

/// `Unmap`: nothing to do.
extern "system" fn unmap(_this: *mut c_void, _subresource: u32, _range: *const c_void) {}

/// `GetDesc`, through the hidden pointer after `this`.
///
/// # Safety
///
/// `this` is a resource of Ravana's; `out` is null or room for a
/// description.
unsafe extern "system" fn resource_desc(
    this: *mut c_void,
    out: *mut ResourceDesc,
) -> *mut ResourceDesc {
    if !out.is_null() {
        let resource = unsafe { Object::<ResourceState>::get(this) };
        unsafe { out.write_unaligned(resource.desc) };
    }
    out
}

/// `GetDesc1`, through the hidden pointer after `this`: the plain
/// description with no sampler feedback region.
///
/// # Safety
///
/// `this` is a resource of Ravana's; `out` is null or room for the newer
/// description.
unsafe extern "system" fn resource_desc1(this: *mut c_void, out: *mut [u8; 64]) -> *mut [u8; 64] {
    if !out.is_null() {
        let desc = unsafe { Object::<ResourceState>::get(this) }.desc;
        let mut bytes = [0_u8; 64];
        let source = std::ptr::from_ref(&desc).cast::<u8>();
        unsafe { source.copy_to_nonoverlapping(bytes.as_mut_ptr(), size_of::<ResourceDesc>()) };
        unsafe { out.write_unaligned(bytes) };
    }
    out
}

/// The address of the resource at `resource` when it is a buffer.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
pub(crate) unsafe fn buffer_address(resource: *mut c_void) -> Option<u64> {
    if resource.is_null() {
        return None;
    }
    let state = unsafe { Object::<ResourceState>::get(resource) };
    (state.desc.dimension == BUFFER).then_some(state.address)
}

/// A reference to one of the game's resources, which keeps its memory
/// alive while work reads it, given back when dropped.
#[derive(Debug)]
pub(crate) struct Held(*mut c_void);

unsafe impl Send for Held {}

impl Held {
    /// Takes a reference to `resource`.
    ///
    /// # Safety
    ///
    /// `resource` is a live resource of Ravana's.
    unsafe fn new(resource: *mut c_void) -> Self {
        unsafe { add_ref::<ResourceState>(resource) };
        Self(resource)
    }

    /// Takes a reference to `resource` unless its last one is already gone.
    ///
    /// # Safety
    ///
    /// `resource` is a resource of Ravana's whose memory is not yet freed.
    pub(crate) unsafe fn try_new(resource: *mut c_void) -> Option<Self> {
        unsafe { try_add_ref::<ResourceState>(resource) }.then_some(Self(resource))
    }

    /// The resource held.
    pub(crate) const fn resource(&self) -> *mut c_void {
        self.0
    }
}

/// Queues a fresh upload of the PC texture behind the game texture `held`
/// holds, when that texture has one; whether one was queued.
pub(crate) fn upload_again(held: Held) -> bool {
    let state = unsafe { Object::<ResourceState>::get(held.0) };
    let Some(Some(host)) = state.host.get() else {
        return false;
    };
    let Some(desc) = texture_desc(&state.desc) else {
        return false;
    };
    upload::enqueue(Arc::clone(host), desc, state.address, Some(held));
    true
}

impl Drop for Held {
    /// Gives the reference back.
    fn drop(&mut self) {
        unsafe { release::<ResourceState>(self.0) };
    }
}

/// The bytes of the resource at `resource` when it is a buffer.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
pub(crate) unsafe fn buffer_bytes(resource: *mut c_void) -> Option<u64> {
    if resource.is_null() {
        return None;
    }
    let state = unsafe { Object::<ResourceState>::get(resource) };
    (state.desc.dimension == BUFFER).then_some(state.desc.width)
}

/// The game's address of the resource at `resource`.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
pub(crate) unsafe fn address(resource: *mut c_void) -> Option<u64> {
    if resource.is_null() {
        return None;
    }
    Some(unsafe { Object::<ResourceState>::get(resource) }.address)
}

/// The console texture `resource` is, with its description; `None` for
/// buffers.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
pub(crate) unsafe fn described(resource: *mut c_void) -> Option<TextureDesc> {
    if resource.is_null() {
        return None;
    }
    texture_desc(&unsafe { Object::<ResourceState>::get(resource) }.desc)
}

/// The PC texture behind the texture at `resource`, made the first time;
/// `None` for buffers and textures the PC cannot make.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
pub(crate) unsafe fn host_texture(resource: *mut c_void) -> Option<Arc<HostTexture>> {
    if resource.is_null() {
        return None;
    }
    let state = unsafe { Object::<ResourceState>::get(resource) };
    state
        .host
        .get_or_init(|| {
            let desc = texture_desc(&state.desc)?;
            let made = texture::make(&desc, 0)?;
            if !texture::written_on_gpu(desc.flags) {
                let layout = Texture::new(&desc, crate::pipes()).ok();
                let bytes = layout.as_ref().map_or(0, |layout| layout.size);
                let linear = layout.is_some_and(|layout| layout.swizzle == Swizzle::LINEAR);
                if linear {
                    describe_linear(&desc, state.address, bytes);
                }
                census::note(state.address, bytes, Evidence::Texture);
                crate::refresh::note(
                    resource,
                    std::ptr::from_ref(state).addr(),
                    state.address,
                    bytes,
                    linear,
                );
                let held = unsafe { Held::new(resource) };
                upload::enqueue(Arc::clone(&made), desc, state.address, Some(held));
            }
            Some(made)
        })
        .clone()
}

/// The PC texture behind the texture at `resource` if it has been made;
/// never makes one.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
pub(crate) unsafe fn made_texture(resource: *mut c_void) -> Option<Arc<HostTexture>> {
    if resource.is_null() {
        return None;
    }
    let state = unsafe { Object::<ResourceState>::get(resource) };
    state.host.get().and_then(Option::clone)
}

/// Linear textures described in the log so far.
static LINEAR_DESCRIBED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many linear textures are described in the log.
const LINEAR_LOGGED: u64 = 64;

/// Logs linear texture `desc`, `bytes` long at `address`, the first
/// [`LINEAR_LOGGED`] times: its shape, how its ends sit in their pages and
/// the memory it lies in, which tell how its writes can be followed.
fn describe_linear(desc: &TextureDesc, address: u64, bytes: u64) {
    if LINEAR_DESCRIBED.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= LINEAR_LOGGED {
        return;
    }
    let region = usize::try_from(address)
        .ok()
        .and_then(|at| ravana_sys::vm::query(at).ok());
    tracing::info!(
        target: "d3d12",
        address = format_args!("{address:#x}"),
        bytes,
        width = desc.width,
        height = desc.height,
        depth_or_array = desc.depth_or_array,
        mips = desc.mips,
        format = desc.format,
        head = address & 0xFFF,
        tail = (address + bytes) & 0xFFF,
        kind = region.map_or(0, |region| region.kind),
        protect = format_args!("{:#x}", region.map_or(0, |region| region.protect)),
        allocation = format_args!("{:#x}", region.map_or(0, |region| region.allocation_base)),
        "a linear texture, which the CPU writes"
    );
}

/// The PC texture behind the texture at `resource` when the GPU writes it:
/// a render target, a depth buffer or one shaders write. `None` for the
/// others, which are uploaded and stay in the common layout, and for
/// buffers.
///
/// # Safety
///
/// `resource` is null or a resource of Ravana's.
pub(crate) unsafe fn written_texture(resource: *mut c_void) -> Option<Arc<HostTexture>> {
    if resource.is_null() {
        return None;
    }
    let state = unsafe { Object::<ResourceState>::get(resource) };
    let desc = texture_desc(&state.desc)?;
    if !texture::written_on_gpu(desc.flags) {
        return None;
    }
    unsafe { host_texture(resource) }
}

/// A console render-target texture of `width` by `height` texels in
/// console format `format`, made as the game makes one, for tests of
/// lists.
#[cfg(test)]
pub(crate) fn target_for_tests(width: u32, height: u32, format: u32) -> *mut c_void {
    let desc = ResourceDesc {
        dimension: 3,
        alignment: 0,
        width: u64::from(width),
        height,
        depth_or_array: 1,
        mips: 1,
        format,
        samples: 1,
        quality: 0,
        layout: 0,
        flags: 1,
    };
    let heap = HeapProperties {
        kind: 1,
        ..HeapProperties::default()
    };
    let iid = <ID3D12Resource as Interface>::IID;
    let mut out: *mut c_void = std::ptr::null_mut();
    let made = unsafe {
        create_committed(
            std::ptr::null_mut(),
            &raw const heap,
            0,
            &raw const desc,
            0,
            std::ptr::null(),
            &raw const iid,
            &raw mut out,
        )
    };
    if made == S_OK {
        out
    } else {
        std::ptr::null_mut()
    }
}

/// A console 16-bit depth texture of `width` by `height` texels that
/// shaders may read, committed, for tests of lists.
#[cfg(test)]
pub(crate) fn depth_for_tests(width: u32, height: u32) -> *mut c_void {
    let desc = ResourceDesc {
        dimension: 3,
        alignment: 0,
        width: u64::from(width),
        height,
        depth_or_array: 1,
        mips: 1,
        format: 55,
        samples: 1,
        quality: 0,
        layout: 0,
        flags: 2,
    };
    let heap = HeapProperties {
        kind: 1,
        ..HeapProperties::default()
    };
    let iid = <ID3D12Resource as Interface>::IID;
    let mut out: *mut c_void = std::ptr::null_mut();
    let made = unsafe {
        create_committed(
            std::ptr::null_mut(),
            &raw const heap,
            0,
            &raw const desc,
            0,
            std::ptr::null(),
            &raw const iid,
            &raw mut out,
        )
    };
    if made == S_OK {
        out
    } else {
        std::ptr::null_mut()
    }
}

/// A console buffer of `bytes` over memory at title address `address`,
/// as the game makes one over memory it mapped, for tests of lists.
#[cfg(test)]
pub(crate) fn buffer_for_tests(address: u64, bytes: u64) -> *mut c_void {
    let desc = ResourceDesc {
        dimension: BUFFER,
        alignment: 0,
        width: bytes,
        height: 1,
        depth_or_array: 1,
        mips: 1,
        format: 0,
        samples: 1,
        quality: 0,
        layout: 1,
        flags: 0,
    };
    let iid = <ID3D12Resource as Interface>::IID;
    let mut out: *mut c_void = std::ptr::null_mut();
    let made = unsafe {
        make(
            desc,
            address,
            HeapProperties::default(),
            0,
            Backing::Address,
            0,
            &raw const iid,
            &raw mut out,
        )
    };
    if made == S_OK {
        out
    } else {
        std::ptr::null_mut()
    }
}

/// `GetGPUVirtualAddress`.
///
/// # Safety
///
/// `this` is a resource of Ravana's.
unsafe extern "system" fn gpu_address(this: *mut c_void) -> u64 {
    unsafe { Object::<ResourceState>::get(this) }.address
}

/// `GetHeapProperties(properties, flags)`.
///
/// # Safety
///
/// `this` is a resource of Ravana's; both are null or room for answers.
unsafe extern "system" fn heap_properties(
    this: *mut c_void,
    properties: *mut HeapProperties,
    flags: *mut u32,
) -> i32 {
    let resource = unsafe { Object::<ResourceState>::get(this) };
    if !properties.is_null() {
        unsafe { properties.write_unaligned(resource.heap) };
    }
    if !flags.is_null() {
        unsafe { flags.write_unaligned(resource.heap_flags) };
    }
    S_OK
}

#[cfg(test)]
mod tests {
    use super::{
        AllocationInfo, HeapDesc, HeapProperties, PlacedFootprint, ResourceDesc, allocation_info,
        attributes, footprint,
    };

    /// A 2D texture description.
    fn texture(width: u64, height: u32, mips: u16, format: u32) -> ResourceDesc {
        ResourceDesc {
            dimension: 3,
            alignment: 0,
            width,
            height,
            depth_or_array: 1,
            mips,
            format,
            samples: 1,
            quality: 0,
            layout: 0,
            flags: 0,
        }
    }

    /// The structures are the console's sizes.
    #[test]
    fn layouts() {
        assert_eq!(size_of::<ResourceDesc>(), 56);
        assert_eq!(size_of::<HeapDesc>(), 48);
        assert_eq!(size_of::<PlacedFootprint>(), 32);
        assert_eq!(size_of::<AllocationInfo>(), 16);
    }

    /// Large resources ask for large pages, small ones for 64 KiB pages,
    /// with the runtime's allocator id, the alignment's log2 and a
    /// cacheable memory type only where the CPU reads back.
    #[test]
    fn allocation_attributes() {
        let gpu_only = HeapProperties {
            kind: 1,
            ..HeapProperties::default()
        };
        let read_back = HeapProperties {
            kind: 3,
            ..HeapProperties::default()
        };
        let large = attributes(32 << 20, 1 << 16, gpu_only);
        assert_eq!(large >> 14 & 3, 2);
        assert_eq!(large >> 16 & 0xff, 128);
        assert_eq!(large >> 24 & 0x1f, 16);
        assert_eq!(large >> 29 & 0xf, 1);
        let small = attributes(1 << 20, 1 << 16, read_back);
        assert_eq!(small >> 14 & 3, 1);
        assert_eq!(small >> 29 & 0xf, 2);
    }

    /// Two Series X swap-chain buffers fill the game's 64 MiB block to
    /// within the 2 MiB it checks for.
    #[test]
    fn swap_chain_buffers_fill_their_block() {
        let mut target = texture(3840, 2160, 1, 28);
        target.flags = 0x30_0005;
        let buffer = footprint(&target);
        let left = (64_u64 << 20) - 2 * buffer.size;
        assert!(left <= 0x1F_FFFF);
    }

    /// A small texture is answered its own size, at the 64 KiB alignment
    /// whatever was asked, and two are placed each at its own alignment;
    /// buffers and 64 KiB layouts keep whole 64 KiB pages.
    #[test]
    fn answers_small_textures_their_own_size() {
        let answer = |descs: &[ResourceDesc]| {
            let mut out = AllocationInfo::default();
            let count = u32::try_from(descs.len()).unwrap();
            unsafe {
                allocation_info(&raw mut out, std::ptr::null_mut(), 0, count, descs.as_ptr())
            };
            (out.size, out.alignment)
        };
        let mut small = texture(32, 16, 1, 28);
        small.alignment = 4096;
        assert_eq!(answer(&[small]), (4096, 1 << 16));
        assert_eq!(answer(&[small, small]), (8192, 1 << 16));
        small.alignment = 0;
        assert_eq!(answer(&[small]), (4096, 1 << 16));
        let mut render = texture(3840, 2160, 1, 28);
        render.flags = 1;
        assert_eq!(answer(&[render]), (510 << 16, 1 << 16));
        let mut buffer = texture(100, 1, 1, 0);
        buffer.dimension = 1;
        assert_eq!(answer(&[buffer]), (1 << 16, 1 << 16));
    }

    /// Textures take the console's layout sizes: 4 KiB standard blocks
    /// unless the layout field names a mode.
    #[test]
    fn footprints() {
        let rgba = footprint(&texture(256, 256, 1, 28));
        assert_eq!((rgba.size, rgba.alignment), (256 * 1024, 4096));
        let bc1 = footprint(&texture(1024, 1024, 11, 71));
        assert!(bc1.size >= 512 * 1024 && bc1.size.is_multiple_of(4096));
        let mut render = texture(3840, 2160, 1, 28);
        render.flags = 1;
        assert_eq!(footprint(&render).size, 510 << 16);
    }
}
