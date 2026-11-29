//! Descriptor heaps and views. The game hands newer heaps memory of its
//! own for the descriptors, or none to have the heap allocate; handles are
//! addresses in that memory, the same for the CPU and the GPU. Views are
//! taken without writing descriptors until the graphics translation reads
//! them.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap;
use windows::core::{GUID, Interface};

use crate::memory::Block;
use crate::object::{
    E_INVALIDARG, E_OUTOFMEMORY, Kind, Object, PAGEABLE, SLOTS, Table, add_ref, hand_over, kind,
    missing_slots, query, release, table,
};

/// Descriptor sizes by heap type: views, samplers, render targets, depth
/// targets.
const INCREMENTS: [u32; 4] = [32, 16, 128, 128];

/// The heap's method table.
static TABLE: Table = Table({
    let mut slots: [*const (); SLOTS] = table(
        missing_slots!(kind::DESCRIPTOR_HEAP),
        query::<HeapState> as *const (),
        add_ref::<HeapState> as *const (),
        release::<HeapState> as *const (),
    );
    slots[8] = desc as *const ();
    slots[9] = start as *const ();
    slots[10] = start as *const ();
    slots
});

/// `D3D12_DESCRIPTOR_HEAP_DESC`.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct HeapDesc {
    /// Heap type.
    kind: u32,
    /// Descriptors.
    count: u32,
    /// Flags.
    flags: u32,
    /// Node mask.
    nodes: u32,
}

/// The memory newer games pass after the description: an address and its
/// size, or a null address to have the heap allocate.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
struct Placement {
    /// First byte.
    address: u64,
    /// Bytes.
    size: u64,
}

/// A descriptor heap.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct HeapState {
    /// The description.
    desc: HeapDesc,
    /// The first descriptor.
    start: u64,
    /// Memory of the heap's own, when the game gave none.
    memory: Option<Block>,
}

impl Kind for HeapState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        PAGEABLE[3],
        ID3D12DescriptorHeap::IID,
    ];
}

/// The descriptor size of heap type `kind`.
fn increment(kind: u32) -> Option<u32> {
    INCREMENTS.get(usize::try_from(kind).ok()?).copied()
}

/// `CreateDescriptorHeap(desc, iid, out)`: placed in the game's memory when
/// it passed some of exactly the heap's size.
///
/// # Safety
///
/// `desc` is null or a description, followed by a placement in newer
/// games; `iid` is null or an interface id; `out` is null or room for a
/// pointer.
pub(crate) unsafe extern "system" fn create_heap(
    _device: *mut c_void,
    desc: *const HeapDesc,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let heap = unsafe { desc.read_unaligned() };
    let Some(size) =
        increment(heap.kind).map(|step| u64::from(step) * u64::from(heap.count.max(1)))
    else {
        return E_INVALIDARG;
    };
    let mut words = [0_u8; 16];
    let after = desc.wrapping_add(1).cast::<u8>();
    unsafe { after.copy_to_nonoverlapping(words.as_mut_ptr(), words.len()) };
    let (address, rest) = words.split_at(8);
    let placement = Placement {
        address: u64::from_le_bytes(address.try_into().unwrap_or_default()),
        size: u64::from_le_bytes(rest.try_into().unwrap_or_default()),
    };
    let (start, memory) = if placement.address != 0 && placement.size == size {
        (placement.address, None)
    } else {
        let Some(block) = Block::new(usize::try_from(size).unwrap_or(usize::MAX), 256) else {
            return E_OUTOFMEMORY;
        };
        (block.address(), Some(block))
    };
    tracing::trace!(target: "d3d12", kind = heap.kind, count = heap.count, placed = memory.is_none(), "descriptor heap");
    let object = Object::create(
        &TABLE,
        HeapState {
            desc: heap,
            start,
            memory,
        },
    );
    unsafe { hand_over::<HeapState>(object, iid, out) }
}

/// `GetDescriptorHandleIncrementSize(type)`.
pub(crate) extern "system" fn increment_size(_device: *mut c_void, kind: u32) -> u32 {
    increment(kind).unwrap_or(0)
}

/// `GetDesc`, through the hidden pointer after `this`.
///
/// # Safety
///
/// `this` is a heap of Ravana's; `out` is null or room for a description.
unsafe extern "system" fn desc(this: *mut c_void, out: *mut HeapDesc) -> *mut HeapDesc {
    if !out.is_null() {
        let heap = unsafe { Object::<HeapState>::get(this) };
        unsafe { out.write_unaligned(heap.desc) };
    }
    out
}

/// `GetCPUDescriptorHandleForHeapStart` and the GPU twin, returned in a
/// register on the console.
///
/// # Safety
///
/// `this` is a heap of Ravana's.
unsafe extern "system" fn start(this: *mut c_void) -> u64 {
    unsafe { Object::<HeapState>::get(this) }.start
}

/// `CreateConstantBufferView(desc, destination)`.
pub(crate) extern "system" fn create_constant_buffer_view(
    _device: *mut c_void,
    _desc: *const c_void,
    _destination: u64,
) {
}

/// `CreateShaderResourceView(resource, desc, destination)`.
pub(crate) extern "system" fn create_shader_resource_view(
    _device: *mut c_void,
    _resource: *mut c_void,
    _desc: *const c_void,
    _destination: u64,
) {
}

/// `CreateUnorderedAccessView(resource, counter, desc, destination)`.
pub(crate) extern "system" fn create_unordered_access_view(
    _device: *mut c_void,
    _resource: *mut c_void,
    _counter: *mut c_void,
    _desc: *const c_void,
    _destination: u64,
) {
}

/// `CreateRenderTargetView(resource, desc, destination)`.
pub(crate) extern "system" fn create_render_target_view(
    _device: *mut c_void,
    _resource: *mut c_void,
    _desc: *const c_void,
    _destination: u64,
) {
}

/// `CreateDepthStencilView(resource, desc, destination)`.
pub(crate) extern "system" fn create_depth_stencil_view(
    _device: *mut c_void,
    _resource: *mut c_void,
    _desc: *const c_void,
    _destination: u64,
) {
}

/// `CreateSampler(desc, destination)`.
pub(crate) extern "system" fn create_sampler(
    _device: *mut c_void,
    _desc: *const c_void,
    _destination: u64,
) {
}

/// `CreateSamplerX(desc, destination)`.
pub(crate) extern "system" fn create_sampler_x(
    _device: *mut c_void,
    _desc: *const c_void,
    _destination: u64,
) {
}

/// `CreatePlacedRawShaderResourceViewX` and its unordered twin.
pub(crate) extern "system" fn create_placed_raw_view(_device: *mut c_void) {}

/// `CopyDescriptorsSimple(count, destination, source, type)`: descriptors
/// are bytes at their handles.
///
/// # Safety
///
/// Both handles address `count` descriptors of heap type `kind`.
pub(crate) unsafe extern "system" fn copy_simple(
    _device: *mut c_void,
    count: u32,
    destination: u64,
    source: u64,
    kind: u32,
) {
    let Some(step) = increment(kind) else {
        return;
    };
    let bytes = usize::try_from(u64::from(count) * u64::from(step)).unwrap_or(0);
    if destination == 0 || source == 0 || bytes == 0 {
        return;
    }
    unsafe { std::ptr::copy(source as *const u8, destination as *mut u8, bytes) };
}

/// `CopyDescriptors(destination ranges, source ranges, type)`: walks both
/// lists of ranges side by side.
///
/// # Safety
///
/// The arrays hold their counts of handles and sizes; every handle
/// addresses its range's descriptors of heap type `kind`.
pub(crate) unsafe extern "system" fn copy(
    _device: *mut c_void,
    destination_count: u32,
    destination_starts: *const u64,
    destination_sizes: *const u32,
    source_count: u32,
    source_starts: *const u64,
    source_sizes: *const u32,
    kind: u32,
) {
    let Some(step) = increment(kind) else {
        return;
    };
    let ranges = |starts: *const u64, sizes: *const u32, count: u32| -> Vec<(u64, u32)> {
        let count = usize::try_from(count).unwrap_or(0);
        if starts.is_null() || count == 0 {
            return Vec::new();
        }
        let starts = unsafe { std::slice::from_raw_parts(starts, count) };
        starts
            .iter()
            .enumerate()
            .map(|(index, &start)| {
                let size = if sizes.is_null() {
                    1
                } else {
                    let entry = sizes.wrapping_add(index);
                    unsafe { entry.read_unaligned() }
                };
                (start, size)
            })
            .collect()
    };
    let destinations = ranges(destination_starts, destination_sizes, destination_count);
    let sources = ranges(source_starts, source_sizes, source_count);
    let mut source = sources.into_iter().flat_map(|(start, size)| {
        (0..u64::from(size)).map(move |index| start + index * u64::from(step))
    });
    for (start, size) in destinations {
        for index in 0..u64::from(size) {
            let Some(from) = source.next() else {
                return;
            };
            let to = start + index * u64::from(step);
            let bytes = usize::try_from(step).unwrap_or(0);
            unsafe { std::ptr::copy(from as *const u8, to as *mut u8, bytes) };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;

    use windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap;
    use windows::core::Interface;

    use super::{HeapDesc, Placement, copy_simple, create_heap, start};

    /// A description followed by a placement, as newer games pass it.
    #[repr(C)]
    struct WithPlacement {
        /// The description.
        desc: HeapDesc,
        /// The game's memory.
        placement: Placement,
    }

    /// A heap given the game's memory starts there; one without allocates.
    #[test]
    fn placement() {
        let mut memory = vec![0_u8; 32 * 4];
        let placed = WithPlacement {
            desc: HeapDesc {
                kind: 0,
                count: 4,
                flags: 1,
                nodes: 0,
            },
            placement: Placement {
                address: u64::try_from(memory.as_mut_ptr().addr()).unwrap(),
                size: 128,
            },
        };
        let iid = ID3D12DescriptorHeap::IID;
        let mut heap: *mut c_void = std::ptr::null_mut();
        let made = unsafe {
            create_heap(
                std::ptr::null_mut(),
                &raw const placed.desc,
                &raw const iid,
                &raw mut heap,
            )
        };
        assert_eq!(made, 0);
        assert_eq!(unsafe { start(heap) }, placed.placement.address);
        let base = placed.placement.address;
        unsafe { (base as *mut u8).write(0x5A) };
        unsafe { copy_simple(std::ptr::null_mut(), 1, base + 64, base, 0) };
        assert_eq!(memory[64], 0x5A);
    }
}
