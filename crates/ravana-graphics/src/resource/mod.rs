//! The console's resources and the memory they live in: formats and the
//! sizes resources take, the title's heaps and resources over title
//! memory, the sizes the device tells, and the properties of a custom heap
//! standing for each kind of heap, the console's memory being one, unified
//! and coherent; the PC's copies of textures, their uploads and states,
//! and the render-target and depth views made on them; and the streamed
//! levels the card alone holds, under tokens.

use std::ffi::c_void;

pub mod ahead;
pub mod alias;
pub mod casts;
pub mod copies;
pub mod detail;
pub mod events;
pub mod formats;
pub mod levels;
pub mod locks;
pub mod objects;
pub mod placed;
pub mod pool;
pub mod prints;
pub mod read_backs;
pub mod release;
pub mod room;
pub mod shared;
pub mod sizes;
pub mod sources;
pub mod targets;
pub mod tokens;
pub mod unread;

/// `D3D12_HEAP_TYPE_DEFAULT`.
const DEFAULT: i32 = 1;

/// `D3D12_HEAP_TYPE_UPLOAD`.
const UPLOAD: i32 = 2;

/// `D3D12_HEAP_TYPE_READBACK`.
const READBACK: i32 = 3;

/// `D3D12_HEAP_TYPE_CUSTOM`.
const CUSTOM: i32 = 4;

/// `D3D12_CPU_PAGE_PROPERTY_NOT_AVAILABLE`.
const NOT_AVAILABLE: i32 = 1;

/// `D3D12_CPU_PAGE_PROPERTY_WRITE_BACK`.
const WRITE_BACK: i32 = 3;

/// `D3D12_MEMORY_POOL_L0`.
const POOL_L0: i32 = 1;

/// `D3D12_HEAP_PROPERTIES`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeapProperties {
    /// The heap's kind.
    pub kind: i32,
    /// What the processor's pages are like.
    pub cpu_page: i32,
    /// The memory pool.
    pub pool: i32,
    /// The node the heap is made on.
    pub creation_nodes: u32,
    /// The nodes that see it.
    pub visible_nodes: u32,
}

/// The custom heap that stands for a heap of `kind` on `nodes`: the
/// card's own memory not mapped for the processor, upload and read-back
/// memory written back, both in the one pool; other kinds unknown; the
/// node masks at least 1.
pub const fn custom_heap(nodes: u32, kind: i32) -> HeapProperties {
    let cpu_page = match kind {
        DEFAULT => NOT_AVAILABLE,
        UPLOAD | READBACK => WRITE_BACK,
        _ => 0,
    };
    let nodes = if nodes == 0 { 1 } else { nodes };
    HeapProperties {
        kind: CUSTOM,
        cpu_page,
        pool: if cpu_page == 0 { 0 } else { POOL_L0 },
        creation_nodes: nodes,
        visible_nodes: nodes,
    }
}

/// `GetCustomHeapProperties(nodes, kind)`, device slot 26, which returns
/// a structure: the room for it comes first and the device second, as the
/// title's calls pass them; written to `out`, and `out` given back.
///
/// # Safety
///
/// `out` is null or room for the properties.
pub unsafe extern "system" fn custom_heap_properties(
    out: *mut HeapProperties,
    _device: *mut c_void,
    nodes: u32,
    kind: i32,
) -> *mut HeapProperties {
    if !out.is_null() {
        unsafe { out.write_unaligned(custom_heap(nodes, kind)) };
    }
    out
}
