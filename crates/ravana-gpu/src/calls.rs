//! The list methods the recorder translates, in the console's slot order:
//! each takes the game's arguments and records into the list's recording.
//! A call the recording could not take is counted with the calls not
//! translated yet, so the heartbeat shows it.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::{D3D12_BOX, D3D12_VIEWPORT};

use crate::list::{drop_call, recording};
use crate::record::{
    COMPUTE, GRAPHICS, Group, IndexView, Legacy, Location, Recorder, Values, VertexView,
};

/// Whether a forced depth order and a partial sample mask have been
/// logged.
static NOTED: [AtomicBool; 2] = [const { AtomicBool::new(false) }; 2];

/// `ClearState(pipeline)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `pipeline` is null or a pipeline state of
/// Ravana's.
pub(crate) unsafe extern "system" fn clear_state(this: *mut c_void, pipeline: *const c_void) {
    let record = |recorder: &mut Recorder| unsafe { recorder.clear_state(pipeline) };
    unsafe { recording(this, record) };
}

/// `DrawInstanced(vertices, instances, first vertex, first instance)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn draw_instanced(
    this: *mut c_void,
    vertices: u32,
    instances: u32,
    first: u32,
    first_instance: u32,
) {
    unsafe {
        recording(this, |recorder| {
            recorder.draw(vertices, instances, first, first_instance);
        });
    }
}

/// `DrawIndexedInstanced(indices, instances, first index, base vertex,
/// first instance)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn draw_indexed(
    this: *mut c_void,
    indices: u32,
    instances: u32,
    first: u32,
    base: i32,
    first_instance: u32,
) {
    unsafe {
        recording(this, |recorder| {
            recorder.draw_indexed(indices, instances, first, base, first_instance);
        });
    }
}

/// `Dispatch(x, y, z)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn dispatch(this: *mut c_void, x: u32, y: u32, z: u32) {
    unsafe { recording(this, |recorder| recorder.dispatch(x, y, z, 0)) };
}

/// `DispatchX(x, y, z, flags)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn dispatch_x(
    this: *mut c_void,
    x: u32,
    y: u32,
    z: u32,
    flags: u32,
) {
    unsafe { recording(this, |recorder| recorder.dispatch(x, y, z, flags)) };
}

/// `CopyBufferRegion(destination, offset, source, offset, bytes)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; both resources are null or resources of
/// Ravana's.
pub(crate) unsafe extern "system" fn copy_buffer(
    this: *mut c_void,
    destination: *mut c_void,
    destination_offset: u64,
    source: *mut c_void,
    source_offset: u64,
    bytes: u64,
) {
    let record = |recorder: &mut Recorder| unsafe {
        recorder.copy_buffer(
            destination,
            destination_offset,
            source,
            source_offset,
            bytes,
        );
    };
    unsafe { recording(this, record) };
}

/// `CopyTextureRegion(destination, x, y, z, source, region)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; both sides are null or copy sides naming
/// resources of Ravana's; `region` is null or a box.
pub(crate) unsafe extern "system" fn copy_texture(
    this: *mut c_void,
    destination: *const Location,
    x: u32,
    y: u32,
    z: u32,
    source: *const Location,
    region: *const D3D12_BOX,
) {
    let record = |recorder: &mut Recorder| unsafe {
        recorder.copy_texture(destination, [x, y, z], source, region);
    };
    unsafe { recording(this, record) };
}

/// `CopyTextureRegionX(destination, x, y, z, source, region, flags)`.
///
/// # Safety
///
/// As [`copy_texture`].
pub(crate) unsafe extern "system" fn copy_texture_x(
    this: *mut c_void,
    destination: *const Location,
    x: u32,
    y: u32,
    z: u32,
    source: *const Location,
    region: *const D3D12_BOX,
    _flags: u32,
) {
    unsafe { copy_texture(this, destination, x, y, z, source, region) };
}

/// `CopyResourceX(destination, source, flags)`.
///
/// # Safety
///
/// As [`copy_resource`].
pub(crate) unsafe extern "system" fn copy_resource_x(
    this: *mut c_void,
    destination: *mut c_void,
    source: *mut c_void,
    _flags: u32,
) {
    unsafe { copy_resource(this, destination, source) };
}

/// `CopyResource(destination, source)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; both resources are null or resources of
/// Ravana's.
pub(crate) unsafe extern "system" fn copy_resource(
    this: *mut c_void,
    destination: *mut c_void,
    source: *mut c_void,
) {
    let record = |recorder: &mut Recorder| unsafe { recorder.copy_resource(destination, source) };
    unsafe { recording(this, record) };
}

/// `CopyMemoryToMemoryX(destination, source, bytes, flags)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn copy_memory(
    this: *mut c_void,
    destination: u64,
    source: u64,
    bytes: u64,
    _flags: u32,
) {
    let record = |recorder: &mut Recorder| recorder.copy_memory_x(destination, source, bytes);
    unsafe { recording(this, record) };
}

/// `DispatchMesh(x, y, z)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn dispatch_mesh(this: *mut c_void, x: u32, y: u32, z: u32) {
    let record = |recorder: &mut Recorder| recorder.dispatch_mesh(x, y, z);
    unsafe { recording(this, record) };
}

/// `DispatchMeshX(x, flags, arguments, payload)`: `x` groups, or with the
/// group counts at title address `arguments`, an indirect mesh dispatch
/// read from there.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn dispatch_mesh_x(
    this: *mut c_void,
    x: u32,
    _flags: u64,
    arguments: u64,
    _payload: u64,
) {
    let record = |recorder: &mut Recorder| {
        if arguments == 0 {
            recorder.dispatch_mesh(x, 1, 1);
        } else {
            recorder.dispatch_mesh_at(arguments);
        }
    };
    unsafe { recording(this, record) };
}

/// `ExecuteIndirect(signature, most, arguments, offset, counts, count
/// offset)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `signature` is null or a command signature
/// of Ravana's; both buffers are null or resources of Ravana's.
pub(crate) unsafe extern "system" fn execute_indirect(
    this: *mut c_void,
    signature: *mut c_void,
    most: u32,
    arguments: *mut c_void,
    offset: u64,
    counts: *mut c_void,
    count_offset: u64,
) {
    let record = |recorder: &mut Recorder| unsafe {
        recorder.execute_indirect(signature, most, arguments, offset, counts, count_offset);
    };
    unsafe { recording(this, record) };
}

/// `BeginQuery(heap, type, index)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `heap` is null or a query heap of
/// Ravana's.
pub(crate) unsafe extern "system" fn begin_query(
    this: *mut c_void,
    heap: *const c_void,
    kind: u32,
    index: u32,
) {
    let record = |recorder: &mut Recorder| unsafe { recorder.query(heap, kind, index, false) };
    unsafe { recording(this, record) };
}

/// `EndQuery(heap, type, index)`.
///
/// # Safety
///
/// As [`begin_query`].
pub(crate) unsafe extern "system" fn end_query(
    this: *mut c_void,
    heap: *const c_void,
    kind: u32,
    index: u32,
) {
    let record = |recorder: &mut Recorder| unsafe { recorder.query(heap, kind, index, true) };
    unsafe { recording(this, record) };
}

/// `ResolveQueryData(heap, type, first, count, buffer, offset)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `heap` is null or a query heap of
/// Ravana's; `buffer` is null or a resource of Ravana's.
pub(crate) unsafe extern "system" fn resolve_queries(
    this: *mut c_void,
    heap: *const c_void,
    kind: u32,
    first: u32,
    count: u32,
    buffer: *mut c_void,
    offset: u64,
) {
    let record = |recorder: &mut Recorder| unsafe {
        recorder.resolve_queries(heap, kind, first, count, buffer, offset);
    };
    unsafe { recording(this, record) };
}

/// `IASetPrimitiveTopology(topology)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn set_topology(this: *mut c_void, topology: u32) {
    unsafe { recording(this, |recorder| recorder.set_topology(topology)) };
}

/// `RSSetViewports(count, viewports)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `viewports` is null or points to `count`
/// viewports.
pub(crate) unsafe extern "system" fn set_viewports(
    this: *mut c_void,
    count: u32,
    viewports: *const D3D12_VIEWPORT,
) {
    let record = |recorder: &mut Recorder| unsafe { recorder.set_viewports(count, viewports) };
    unsafe { recording(this, record) };
}

/// `RSSetScissorRects(count, rectangles)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `rectangles` is null or points to
/// `count` rectangles.
pub(crate) unsafe extern "system" fn set_scissors(
    this: *mut c_void,
    count: u32,
    rectangles: *const RECT,
) {
    let record = |recorder: &mut Recorder| unsafe { recorder.set_scissors(count, rectangles) };
    unsafe { recording(this, record) };
}

/// `OMSetBlendFactor(factor)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `factor` is null or four floats.
pub(crate) unsafe extern "system" fn set_blend_factor(this: *mut c_void, factor: *const [f32; 4]) {
    let record = |recorder: &mut Recorder| unsafe { recorder.set_blend_factor(factor) };
    unsafe { recording(this, record) };
}

/// `OMSetStencilRef(reference)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn set_stencil(this: *mut c_void, reference: u32) {
    unsafe { recording(this, |recorder| recorder.set_stencil(reference)) };
}

/// `SetPipelineState(pipeline)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `pipeline` is null or a pipeline state
/// of Ravana's.
pub(crate) unsafe extern "system" fn set_pipeline(this: *mut c_void, pipeline: *const c_void) {
    let record = |recorder: &mut Recorder| unsafe { recorder.set_pipeline(pipeline) };
    unsafe { recording(this, record) };
}

/// `ResourceBarrier(count, barriers)`: no further actions, as the console
/// answers.
///
/// # Safety
///
/// `this` is a list of Ravana's; `barriers` is null or points to `count`
/// barriers.
pub(crate) unsafe extern "system" fn resource_barrier(
    this: *mut c_void,
    count: u32,
    barriers: *const Legacy,
) -> u32 {
    let record = |recorder: &mut Recorder| unsafe {
        recorder.resource_barrier(count, barriers);
    };
    unsafe { recording(this, record) };
    0
}

/// `SetDescriptorHeaps(count, heaps)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `heaps` is null or points to `count`
/// descriptor heaps of Ravana's.
pub(crate) unsafe extern "system" fn set_heaps(
    this: *mut c_void,
    count: u32,
    heaps: *const *const c_void,
) {
    let record = |recorder: &mut Recorder| unsafe { recorder.set_heaps(count, heaps) };
    unsafe { recording(this, record) };
}

/// `SetComputeRootSignature(signature)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn set_compute_root(this: *mut c_void, signature: *const c_void) {
    let record = |recorder: &mut Recorder| recorder.set_root_signature(COMPUTE, signature);
    unsafe { recording(this, record) };
}

/// `SetGraphicsRootSignature(signature)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn set_graphics_root(
    this: *mut c_void,
    signature: *const c_void,
) {
    let record = |recorder: &mut Recorder| recorder.set_root_signature(GRAPHICS, signature);
    unsafe { recording(this, record) };
}

/// `SetComputeRootDescriptorTable`, `SetComputeRootConstantBufferView`,
/// `SetComputeRootShaderResourceView` and
/// `SetComputeRootUnorderedAccessView(slot, argument)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn set_compute_argument(
    this: *mut c_void,
    slot: u32,
    argument: u64,
) {
    let record = |recorder: &mut Recorder| recorder.set_argument(COMPUTE, slot, argument);
    unsafe { recording(this, record) };
}

/// The graphics forms of [`set_compute_argument`].
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn set_graphics_argument(
    this: *mut c_void,
    slot: u32,
    argument: u64,
) {
    let record = |recorder: &mut Recorder| recorder.set_argument(GRAPHICS, slot, argument);
    unsafe { recording(this, record) };
}

/// `SetComputeRoot32BitConstant(slot, value, offset)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn set_compute_constant(
    this: *mut c_void,
    slot: u32,
    value: u32,
    offset: u32,
) {
    let record = |recorder: &mut Recorder| unsafe {
        recorder.set_constants(COMPUTE, slot, 1, &raw const value, offset);
    };
    unsafe { recording(this, record) };
}

/// `SetGraphicsRoot32BitConstant(slot, value, offset)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn set_graphics_constant(
    this: *mut c_void,
    slot: u32,
    value: u32,
    offset: u32,
) {
    let record = |recorder: &mut Recorder| unsafe {
        recorder.set_constants(GRAPHICS, slot, 1, &raw const value, offset);
    };
    unsafe { recording(this, record) };
}

/// `SetComputeRoot32BitConstants(slot, count, values, offset)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `values` is null or points to `count`
/// dwords.
pub(crate) unsafe extern "system" fn set_compute_constants(
    this: *mut c_void,
    slot: u32,
    count: u32,
    values: *const u32,
    offset: u32,
) {
    let record = |recorder: &mut Recorder| unsafe {
        recorder.set_constants(COMPUTE, slot, count, values, offset);
    };
    unsafe { recording(this, record) };
}

/// `SetGraphicsRoot32BitConstants(slot, count, values, offset)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `values` is null or points to `count`
/// dwords.
pub(crate) unsafe extern "system" fn set_graphics_constants(
    this: *mut c_void,
    slot: u32,
    count: u32,
    values: *const u32,
    offset: u32,
) {
    let record = |recorder: &mut Recorder| unsafe {
        recorder.set_constants(GRAPHICS, slot, count, values, offset);
    };
    unsafe { recording(this, record) };
}

/// `IASetIndexBuffer(view)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `view` is null or an index buffer view.
pub(crate) unsafe extern "system" fn set_index_buffer(this: *mut c_void, view: *const IndexView) {
    let record = |recorder: &mut Recorder| unsafe { recorder.set_index_buffer(view) };
    unsafe { recording(this, record) };
}

/// `IASetVertexBuffers(start, count, views)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `views` is null or points to `count`
/// vertex buffer views.
pub(crate) unsafe extern "system" fn set_vertex_buffers(
    this: *mut c_void,
    start: u32,
    count: u32,
    views: *const VertexView,
) {
    let record = |recorder: &mut Recorder| unsafe {
        recorder.set_vertex_buffers(start, count, views);
    };
    unsafe { recording(this, record) };
}

/// `OMSetRenderTargets(count, handles, single range, depth)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `handles` and `depth` are null or point
/// to handles as the game passes them.
pub(crate) unsafe extern "system" fn set_targets(
    this: *mut c_void,
    count: u32,
    handles: *const u64,
    single: i32,
    depth: *const u64,
) {
    let record = |recorder: &mut Recorder| unsafe {
        recorder.set_targets(count, handles, single != 0, depth);
    };
    unsafe { recording(this, record) };
}

/// `ClearDepthStencilView(target, flags, depth, stencil, count,
/// rectangles)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `rectangles` is null or points to
/// `count` rectangles.
pub(crate) unsafe extern "system" fn clear_depth(
    this: *mut c_void,
    target: u64,
    flags: u32,
    depth: f32,
    stencil: u8,
    count: u32,
    rectangles: *const RECT,
) {
    let record = |recorder: &mut Recorder| unsafe {
        recorder.clear_depth(target, flags, depth, stencil, count, rectangles)
    };
    let cleared = unsafe { recording(this, record) };
    if !cleared {
        drop_call(51);
    }
}

/// `ClearUnorderedAccessViewUint(view, view, resource, values, count,
/// rectangles)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; the views are 0 or descriptor slots;
/// `resource` is null or a resource of Ravana's; `values` is null or four
/// integers; `rectangles` is null or points to `count` rectangles.
pub(crate) unsafe extern "system" fn clear_unordered_uint(
    this: *mut c_void,
    gpu: u64,
    cpu: u64,
    resource: *mut c_void,
    values: *const [u32; 4],
    count: u32,
    rectangles: *const RECT,
) {
    let values = if values.is_null() {
        [0; 4]
    } else {
        unsafe { values.read_unaligned() }
    };
    let record = |recorder: &mut Recorder| unsafe {
        recorder.clear_unordered(
            [gpu, cpu],
            resource,
            Values::Uint(values),
            count,
            rectangles,
        )
    };
    if !unsafe { recording(this, record) } {
        drop_call(53);
    }
}

/// `ClearUnorderedAccessViewFloat(view, view, resource, values, count,
/// rectangles)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; the views are 0 or descriptor slots;
/// `resource` is null or a resource of Ravana's; `values` is null or four
/// floats; `rectangles` is null or points to `count` rectangles.
pub(crate) unsafe extern "system" fn clear_unordered_float(
    this: *mut c_void,
    gpu: u64,
    cpu: u64,
    resource: *mut c_void,
    values: *const [f32; 4],
    count: u32,
    rectangles: *const RECT,
) {
    let values = if values.is_null() {
        [0.0; 4]
    } else {
        unsafe { values.read_unaligned() }
    };
    let record = |recorder: &mut Recorder| unsafe {
        recorder.clear_unordered(
            [gpu, cpu],
            resource,
            Values::Float(values),
            count,
            rectangles,
        )
    };
    if !unsafe { recording(this, record) } {
        drop_call(54);
    }
}

/// `ResolveSubresource(destination, its subresource, source, its
/// subresource, format)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; both are null or resources of Ravana's.
pub(crate) unsafe extern "system" fn resolve(
    this: *mut c_void,
    destination: *mut c_void,
    to: u32,
    source: *mut c_void,
    from: u32,
    format: u32,
) {
    let record = |recorder: &mut Recorder| unsafe {
        recorder.resolve(destination, to, source, from, format)
    };
    if !unsafe { recording(this, record) } {
        drop_call(19);
    }
}

/// `SetPredication(buffer, offset, operation)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `buffer` is null or a resource of
/// Ravana's.
pub(crate) unsafe extern "system" fn set_predication(
    this: *mut c_void,
    buffer: *mut c_void,
    offset: u64,
    operation: u32,
) {
    let record =
        |recorder: &mut Recorder| unsafe { recorder.set_predication(buffer, offset, operation) };
    if !unsafe { recording(this, record) } {
        drop_call(31);
    }
}

/// `ClearRenderTargetView(target, colour, count, rectangles)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `colour` is null or four floats;
/// `rectangles` is null or points to `count` rectangles.
pub(crate) unsafe extern "system" fn clear_target(
    this: *mut c_void,
    target: u64,
    colour: *const [f32; 4],
    count: u32,
    rectangles: *const RECT,
) {
    let record = |recorder: &mut Recorder| unsafe {
        recorder.clear_target(target, colour, count, rectangles)
    };
    let cleared = unsafe { recording(this, record) };
    if !cleared {
        drop_call(52);
    }
}

/// `OMSetDepthBoundsX(min, max)`.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn set_depth_bounds(this: *mut c_void, min: f32, max: f32) {
    unsafe { recording(this, |recorder| recorder.set_depth_bounds(min, max)) };
}

/// `SetPixelShaderDepthForceZOrderX(force)`: nothing on the PC; logged
/// once.
pub(crate) extern "system" fn force_z_order(_this: *mut c_void, force: i32) {
    if !NOTED[0].swap(true, Ordering::Relaxed) {
        tracing::debug!(target: "d3d12", force, "the game forces depth order; the PC has nothing for it");
    }
}

/// `DriverHintX(hint, value)`: no hints taken.
pub(crate) extern "system" fn driver_hint(_this: *mut c_void, _hint: u64, _value: u64) -> u64 {
    0
}

/// `RSSetShadingRate(rate, combiners)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `combiners` is null or two combiners.
pub(crate) unsafe extern "system" fn set_shading_rate(
    this: *mut c_void,
    rate: u32,
    combiners: *const [u32; 2],
) {
    let record = |recorder: &mut Recorder| unsafe {
        recorder.set_shading_rate(rate, combiners);
    };
    unsafe { recording(this, record) };
}

/// `SyncTopOfPipeX` and `SyncBottomOfPipeX(flags, control, address,
/// bytes)`: a full barrier on the queue.
///
/// # Safety
///
/// `this` is a list of Ravana's.
pub(crate) unsafe extern "system" fn sync_pipe(
    this: *mut c_void,
    _flags: u32,
    _control: u32,
    _address: u64,
    _bytes: u64,
) {
    unsafe { recording(this, Recorder::sync_pipe) };
}

/// `OMSetSampleMaskX(mask)`: every sample is drawn; a partial mask is
/// logged once.
pub(crate) extern "system" fn sample_mask(_this: *mut c_void, mask: u64) {
    if mask & 0xFFFF != 0xFFFF && !NOTED[1].swap(true, Ordering::Relaxed) {
        tracing::info!(target: "d3d12", mask = format_args!("{mask:#x}"), "the game masks samples; every sample is drawn");
    }
}

/// `Barrier(count, groups)`.
///
/// # Safety
///
/// `this` is a list of Ravana's; `groups` is null or points to `count`
/// barrier groups.
pub(crate) unsafe extern "system" fn barrier(this: *mut c_void, count: u32, groups: *const Group) {
    let record = |recorder: &mut Recorder| unsafe { recorder.barrier(count, groups) };
    unsafe { recording(this, record) };
}

/// Slots of the methods here, for the list's table: each slot and its
/// method.
pub(crate) const SLOTS: [(usize, *const ()); 56] = [
    (11, clear_state as *const ()),
    (12, draw_instanced as *const ()),
    (13, draw_indexed as *const ()),
    (14, dispatch as *const ()),
    (15, copy_buffer as *const ()),
    (16, copy_texture as *const ()),
    (17, copy_resource as *const ()),
    (85, copy_texture_x as *const ()),
    (86, copy_resource_x as *const ()),
    (62, copy_memory as *const ()),
    (100, dispatch_mesh_x as *const ()),
    (129, dispatch_mesh as *const ()),
    (61, execute_indirect as *const ()),
    (53, clear_unordered_uint as *const ()),
    (54, clear_unordered_float as *const ()),
    (19, resolve as *const ()),
    (31, set_predication as *const ()),
    (20, set_topology as *const ()),
    (28, begin_query as *const ()),
    (29, end_query as *const ()),
    (30, resolve_queries as *const ()),
    (21, set_viewports as *const ()),
    (22, set_scissors as *const ()),
    (23, set_blend_factor as *const ()),
    (24, set_stencil as *const ()),
    (25, set_pipeline as *const ()),
    (26, resource_barrier as *const ()),
    (32, set_heaps as *const ()),
    (33, set_compute_root as *const ()),
    (34, set_graphics_root as *const ()),
    (35, set_compute_argument as *const ()),
    (36, set_graphics_argument as *const ()),
    (37, set_compute_constant as *const ()),
    (38, set_graphics_constant as *const ()),
    (39, set_compute_constants as *const ()),
    (40, set_graphics_constants as *const ()),
    (41, set_compute_argument as *const ()),
    (42, set_graphics_argument as *const ()),
    (43, set_compute_argument as *const ()),
    (44, set_graphics_argument as *const ()),
    (45, set_compute_argument as *const ()),
    (46, set_graphics_argument as *const ()),
    (47, set_index_buffer as *const ()),
    (48, set_vertex_buffers as *const ()),
    (50, set_targets as *const ()),
    (51, clear_depth as *const ()),
    (52, clear_target as *const ()),
    (70, set_depth_bounds as *const ()),
    (75, force_z_order as *const ()),
    (80, dispatch_x as *const ()),
    (101, driver_hint as *const ()),
    (126, set_shading_rate as *const ()),
    (131, sync_pipe as *const ()),
    (132, sync_pipe as *const ()),
    (142, sample_mask as *const ()),
    (146, barrier as *const ()),
];
