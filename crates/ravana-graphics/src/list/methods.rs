//! The tables of allocators, query heaps and lists. A list's table has 160
//! slots in two layouts: devices made as `ID3D12Device11` give their lists
//! the newer one, with two methods after the clears, every older slot from
//! 59 on two further, and three methods of its own. Recording methods come
//! with the host lists they record into; until then they stay unwritten.

use super::barrier::{barrier_groups, resource_barrier, sync_cache, sync_wait};
use super::copy::{
    copy_buffer_region, copy_memory, copy_resource, copy_resource_x, copy_texture_region,
    copy_texture_region_x,
};
use super::object::{
    Allocator, List, QueryHeap, allocate, close, driver_hint, get_type, nothing, reset, wait_32,
    wait_64, write_32, write_64,
};
use super::query::resolve;
use super::record::{clear_depth, clear_target, discard_resource, set_heaps};
use super::record::{
    set_blend_factor, set_depth_bounds, set_scissors, set_stencil_reference, set_topology,
    set_viewports,
};
use super::state::{
    set_compute_constant, set_compute_constants, set_compute_table, set_compute_view,
    set_graphics_constant, set_graphics_constants, set_graphics_table, set_graphics_view,
    set_index_buffer, set_pipeline, set_quad_mask, set_render_targets, set_vertex_buffers,
};
use super::view_clears::{clear_floats, clear_integers};
use crate::object::{self, Kind, S_OK, SLOTS, Table, unwritten_slots};

/// The first older slot the newer layout moves.
const MOVED_FROM: usize = 59;

/// How far it moves them.
const MOVED_BY: usize = 2;

/// The list methods by their older slot.
pub mod slot {
    /// `GetDevice`.
    pub const GET_DEVICE: usize = 7;
    /// `GetType`.
    pub const GET_TYPE: usize = 8;
    /// `Close`.
    pub const CLOSE: usize = 9;
    /// `Reset`.
    pub const RESET: usize = 10;
    /// `DrawInstanced`.
    pub const DRAW: usize = 12;
    /// `DrawIndexedInstanced`.
    pub const DRAW_INDEXED: usize = 13;
    /// `Dispatch`.
    pub const DISPATCH: usize = 14;
    /// `CopyBufferRegion`.
    pub const COPY_BUFFER_REGION: usize = 15;
    /// `CopyTextureRegion`.
    pub const COPY_TEXTURE_REGION: usize = 16;
    /// `CopyResource`.
    pub const COPY_RESOURCE: usize = 17;
    /// `IASetPrimitiveTopology`.
    pub const TOPOLOGY: usize = 20;
    /// `RSSetViewports`.
    pub const VIEWPORTS: usize = 21;
    /// `RSSetScissorRects`.
    pub const SCISSORS: usize = 22;
    /// `OMSetBlendFactor`.
    pub const BLEND_FACTOR: usize = 23;
    /// `OMSetStencilRef`.
    pub const STENCIL_REFERENCE: usize = 24;
    /// `SetPipelineState`.
    pub const SET_PIPELINE: usize = 25;
    /// `ResourceBarrier`.
    pub const RESOURCE_BARRIER: usize = 26;
    /// `BeginQuery`.
    pub const BEGIN_QUERY: usize = 28;
    /// `EndQuery`.
    pub const END_QUERY: usize = 29;
    /// `ResolveQueryData`.
    pub const RESOLVE_QUERY_DATA: usize = 30;
    /// `SetDescriptorHeaps`.
    pub const SET_DESCRIPTOR_HEAPS: usize = 32;
    /// `SetComputeRootDescriptorTable`.
    pub const COMPUTE_TABLE: usize = 35;
    /// `SetGraphicsRootDescriptorTable`.
    pub const GRAPHICS_TABLE: usize = 36;
    /// `SetComputeRoot32BitConstant`.
    pub const COMPUTE_CONSTANT: usize = 37;
    /// `SetGraphicsRoot32BitConstant`.
    pub const GRAPHICS_CONSTANT: usize = 38;
    /// `SetComputeRoot32BitConstants`.
    pub const COMPUTE_CONSTANTS: usize = 39;
    /// `SetGraphicsRoot32BitConstants`.
    pub const GRAPHICS_CONSTANTS: usize = 40;
    /// The root views, compute and graphics in turn: CBV, SRV, UAV.
    pub const ROOT_VIEWS: usize = 41;
    /// `IASetIndexBuffer`.
    pub const INDEX_BUFFER: usize = 47;
    /// `IASetVertexBuffers`.
    pub const VERTEX_BUFFERS: usize = 48;
    /// `OMSetRenderTargets`.
    pub const RENDER_TARGETS: usize = 50;
    /// `ClearDepthStencilView`.
    pub const CLEAR_DEPTH: usize = 51;
    /// `ClearRenderTargetView`.
    pub const CLEAR_TARGET: usize = 52;
    /// `ClearUnorderedAccessViewUint`.
    pub const CLEAR_UNORDERED_INTEGERS: usize = 53;
    /// `ClearUnorderedAccessViewFloat`.
    pub const CLEAR_UNORDERED_FLOATS: usize = 54;
    /// `DiscardResource`, which does nothing but for a copy in the alias
    /// pool's heaps (`super::record::discard_resource`): what a discard
    /// leaves is undefined, and what the resource held is as good as any.
    pub const DISCARD_RESOURCE: usize = 55;
    /// `SetComputeRootSignature`.
    pub const SET_COMPUTE_ROOT_SIGNATURE: usize = 33;
    /// `SetGraphicsRootSignature`.
    pub const SET_GRAPHICS_ROOT_SIGNATURE: usize = 34;
    /// `ExecuteIndirect`, the first slot the newer layout moves.
    pub const EXECUTE_INDIRECT: usize = 59;
    /// `OMSetDepthBoundsX`.
    pub const DEPTH_BOUNDS: usize = 68;
    /// `DispatchX`.
    pub const DISPATCH_X: usize = 78;
    /// `DispatchMeshX`.
    pub const DISPATCH_MESH_X: usize = 98;
    /// `DispatchMesh`.
    pub const DISPATCH_MESH: usize = 127;
    /// `SetPixelShaderDepthForceZOrderX`.
    pub const DEPTH_FORCE_Z_ORDER: usize = 73;
    /// `DriverHintX`.
    pub const DRIVER_HINT: usize = 99;
    /// The shading rate.
    pub const SHADING_RATE: usize = 124;
    /// `SyncTopOfPipeX`.
    pub const SYNC_TOP: usize = 129;
    /// `SyncBottomOfPipeX`.
    pub const SYNC_BOTTOM: usize = 130;
    /// `ResetX`.
    pub const RESET_X: usize = 137;
    /// `Write32BitValueBottomOfPipeX`.
    pub const WRITE_32: usize = 69;
    /// `Write64BitValueBottomOfPipeX`.
    pub const WRITE_64: usize = 70;
    /// `Wait32BitValueX`.
    pub const WAIT_32: usize = 71;
    /// `Wait64BitValueX`.
    pub const WAIT_64: usize = 72;
    /// `CopyMemoryToMemoryX`.
    pub const COPY_MEMORY_X: usize = 60;
    /// `CopyTextureRegionX`.
    pub const COPY_TEXTURE_REGION_X: usize = 83;
    /// `CopyResourceX`.
    pub const COPY_RESOURCE_X: usize = 84;
}

/// The methods only the newer layout has, at their slots there.
pub mod newer_only {
    /// The event marker profilers read, which graphics libraries call
    /// around their passes with the event's encoded words.
    pub const EVENT_MARKER: usize = 59;
    /// The quad sample mask: sixteen sample bits for each pixel of a 2 by
    /// 2 quad, which the title's state flush sets before its draws.
    pub const QUAD_SAMPLE_MASK: usize = 142;
    /// `Barrier`, the enhanced barriers.
    pub const BARRIER: usize = 146;
    /// `AllocateFromCommandAllocatorX`.
    pub const ALLOCATE: usize = 148;
}

/// The slot of the method at older slot `old` in the newer layout when
/// `newer`, else in the older one.
pub const fn in_layout(old: usize, newer: bool) -> usize {
    if newer && old >= MOVED_FROM {
        old + MOVED_BY
    } else {
        old
    }
}

/// `Reset` of an allocator, and the console's second form at slot 9:
/// nothing is held by it.
extern "system" fn reset_allocator(_this: *mut std::ffi::c_void) -> i32 {
    S_OK
}

/// The allocators' table.
pub static ALLOCATOR: Table = Table({
    let mut slots = object::table(
        unwritten_slots!(Kind::Allocator),
        object::query::<Allocator> as *const (),
        object::release::<Allocator> as *const (),
    );
    slots[7] = object::get_device::<Allocator> as *const ();
    slots[8] = reset_allocator as *const ();
    slots[9] = reset_allocator as *const ();
    slots
});

/// The query heaps' table.
pub static QUERY_HEAP: Table = Table({
    let mut slots = object::table(
        unwritten_slots!(Kind::QueryHeap),
        object::query::<QueryHeap> as *const (),
        object::release::<QueryHeap> as *const (),
    );
    slots[7] = object::get_device::<QueryHeap> as *const ();
    slots
});

/// A list table in the newer layout when `newer`, else in the older one.
const fn list(newer: bool) -> [*const (); SLOTS] {
    let mut slots = object::table(
        unwritten_slots!(Kind::List),
        object::query::<List> as *const (),
        object::release::<List> as *const (),
    );
    slots[slot::GET_DEVICE] = object::get_device::<List> as *const ();
    slots[slot::GET_TYPE] = get_type as *const ();
    slots[slot::CLOSE] = close as *const ();
    slots[slot::RESET] = reset as *const ();
    slots[slot::DRAW] = crate::draw::run::draw_instanced as *const ();
    slots[slot::DRAW_INDEXED] = crate::draw::run::draw_indexed as *const ();
    slots[slot::DISPATCH] = crate::draw::run::dispatch as *const ();
    slots[slot::COPY_BUFFER_REGION] = copy_buffer_region as *const ();
    slots[slot::COPY_TEXTURE_REGION] = copy_texture_region as *const ();
    slots[slot::COPY_RESOURCE] = copy_resource as *const ();
    slots[in_layout(slot::COPY_MEMORY_X, newer)] = copy_memory as *const ();
    slots[in_layout(slot::COPY_TEXTURE_REGION_X, newer)] = copy_texture_region_x as *const ();
    slots[in_layout(slot::COPY_RESOURCE_X, newer)] = copy_resource_x as *const ();
    slots[slot::SET_PIPELINE] = set_pipeline as *const ();
    slots[slot::COMPUTE_TABLE] = set_compute_table as *const ();
    slots[slot::GRAPHICS_TABLE] = set_graphics_table as *const ();
    slots[slot::COMPUTE_CONSTANT] = set_compute_constant as *const ();
    slots[slot::GRAPHICS_CONSTANT] = set_graphics_constant as *const ();
    slots[slot::COMPUTE_CONSTANTS] = set_compute_constants as *const ();
    slots[slot::GRAPHICS_CONSTANTS] = set_graphics_constants as *const ();
    slots[slot::ROOT_VIEWS] = set_compute_view as *const ();
    slots[slot::ROOT_VIEWS + 1] = set_graphics_view as *const ();
    slots[slot::ROOT_VIEWS + 2] = set_compute_view as *const ();
    slots[slot::ROOT_VIEWS + 3] = set_graphics_view as *const ();
    slots[slot::ROOT_VIEWS + 4] = set_compute_view as *const ();
    slots[slot::ROOT_VIEWS + 5] = set_graphics_view as *const ();
    slots[slot::INDEX_BUFFER] = set_index_buffer as *const ();
    slots[slot::VERTEX_BUFFERS] = set_vertex_buffers as *const ();
    slots[slot::RENDER_TARGETS] = set_render_targets as *const ();
    slots[in_layout(slot::EXECUTE_INDIRECT, newer)] =
        crate::draw::run::execute_indirect as *const ();
    slots[in_layout(slot::DISPATCH_X, newer)] = crate::draw::run::dispatch_x as *const ();
    slots[in_layout(slot::DISPATCH_MESH_X, newer)] = crate::draw::run::dispatch_mesh_x as *const ();
    slots[in_layout(slot::DISPATCH_MESH, newer)] = crate::draw::run::dispatch_mesh as *const ();
    slots[slot::TOPOLOGY] = set_topology as *const ();
    slots[slot::VIEWPORTS] = set_viewports as *const ();
    slots[slot::SCISSORS] = set_scissors as *const ();
    slots[slot::BLEND_FACTOR] = set_blend_factor as *const ();
    slots[slot::STENCIL_REFERENCE] = set_stencil_reference as *const ();
    slots[slot::RESOURCE_BARRIER] = resource_barrier as *const ();
    slots[slot::BEGIN_QUERY] = nothing as *const ();
    slots[slot::END_QUERY] = nothing as *const ();
    slots[slot::RESOLVE_QUERY_DATA] = resolve as *const ();
    slots[slot::SET_DESCRIPTOR_HEAPS] = set_heaps as *const ();
    slots[slot::CLEAR_DEPTH] = clear_depth as *const ();
    slots[slot::CLEAR_TARGET] = clear_target as *const ();
    slots[slot::CLEAR_UNORDERED_INTEGERS] = clear_integers as *const ();
    slots[slot::CLEAR_UNORDERED_FLOATS] = clear_floats as *const ();
    slots[slot::DISCARD_RESOURCE] = discard_resource as *const ();
    slots[slot::SET_COMPUTE_ROOT_SIGNATURE] = nothing as *const ();
    slots[slot::SET_GRAPHICS_ROOT_SIGNATURE] = nothing as *const ();
    slots[in_layout(slot::DEPTH_BOUNDS, newer)] = set_depth_bounds as *const ();
    slots[in_layout(slot::DEPTH_FORCE_Z_ORDER, newer)] = nothing as *const ();
    slots[in_layout(slot::DRIVER_HINT, newer)] = driver_hint as *const ();
    slots[in_layout(slot::SHADING_RATE, newer)] = nothing as *const ();
    slots[in_layout(slot::SYNC_TOP, newer)] = sync_cache as *const ();
    slots[in_layout(slot::SYNC_BOTTOM, newer)] = sync_wait as *const ();
    slots[in_layout(slot::RESET_X, newer)] = reset as *const ();
    slots[in_layout(slot::WRITE_32, newer)] = write_32 as *const ();
    slots[in_layout(slot::WRITE_64, newer)] = write_64 as *const ();
    slots[in_layout(slot::WAIT_32, newer)] = wait_32 as *const ();
    slots[in_layout(slot::WAIT_64, newer)] = wait_64 as *const ();
    if newer {
        slots[newer_only::EVENT_MARKER] = nothing as *const ();
        slots[newer_only::QUAD_SAMPLE_MASK] = set_quad_mask as *const ();
        slots[newer_only::BARRIER] = barrier_groups as *const ();
        slots[newer_only::ALLOCATE] = allocate as *const ();
    }
    slots
}

/// The lists' table in the older layout.
pub(crate) static OLDER: Table = Table(list(false));

/// The lists' table in the newer layout.
pub(crate) static NEWER: Table = Table(list(true));

/// The list table of the newer layout when `newer`, else the older.
pub fn list_table(newer: bool) -> &'static Table {
    if newer { &NEWER } else { &OLDER }
}
