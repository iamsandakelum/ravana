//! The title's draws and dispatches run on the card, spec 06 3.7 and 3.8:
//! the host pipeline of the bound pipeline, waited for as every pipeline
//! is until frames get budgets, must fit the call; the binder sets the PC
//! heaps of the title heaps bound, the pipeline, each stage's tables'
//! slots, user data and root views, and a draw's vertex and index buffers;
//! then the call is recorded on the PC list, which keeps the pipeline
//! until it has run. A call the binder refuses is dropped and counted. A
//! dispatch counted in threads, by the console's flag, runs the groups
//! covering its threads and tells the program how many threads along X
//! run; mesh dispatches are one-dimensional, cut at 65,535 groups.
//! Indirect executions are not run here yet.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ravana_core::switches::Flag;
use ravana_core::switches::Rule;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAG_RAW, D3D12_BUFFER_UAV, D3D12_BUFFER_UAV_FLAG_RAW,
    D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_INDEX_BUFFER_VIEW,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER, D3D12_UAV_DIMENSION_BUFFER,
    D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0, D3D12_VERTEX_BUFFER_VIEW,
    ID3D12DescriptorHeap, ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12Resource,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;

use super::binder::{self, Bind, Call, Heaps, Inputs, Recorder};
use super::card::{CardCopies, rest_of};
use super::dispatch::{counts_threads, groups, mesh_groups};
use super::words::{BoundHeap, HostWords};
use crate::descriptor::heap::{DescriptorHeap, heap_of};
use crate::descriptor::pc::rebuild_slot;
use crate::host::Host;
use crate::list::host::HostList;
use crate::list::object::{List, ListState};
use crate::memory::table;
use crate::object::Object;
use crate::pipeline::Pipeline;
use crate::pipeline::build_queue;
use crate::pipeline::host_build::HostPipeline;
use crate::pipeline::root::{self, ViewKind};

/// Counts a dispatch flagged as counted in threads as groups at `0`.
static THREAD_DIMENSIONS: Flag = Flag::new("RAVANA_THREAD_DIMENSIONS", Rule::OnUnlessZero);

/// Calls recorded on the card.
static RAN: AtomicU64 = AtomicU64::new(0);

/// Calls dropped.
static DROPPED: AtomicU64 = AtomicU64::new(0);

/// Whether a pipeline that does not fit its call was said.
static MISFIT_SAID: AtomicBool = AtomicBool::new(false);

/// Whether an indirect mesh dispatch was said.
static INDIRECT_MESH_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a root unordered-access view over a copy shaders cannot write
/// was said.
static UNWRITABLE_SAID: AtomicBool = AtomicBool::new(false);

/// Calls recorded on the card and calls dropped so far.
pub fn counts() -> (u64, u64) {
    (RAN.load(Ordering::Relaxed), DROPPED.load(Ordering::Relaxed))
}

/// What a bind records, on a PC list.
#[derive(Debug)]
struct CardRecorder {
    /// The PC list.
    list: ID3D12GraphicsCommandList,
}

impl Recorder for CardRecorder {
    fn heaps(&mut self, heaps: &[ID3D12DescriptorHeap]) {
        let heaps: Vec<Option<ID3D12DescriptorHeap>> = heaps.iter().cloned().map(Some).collect();
        unsafe { self.list.SetDescriptorHeaps(&heaps) };
    }

    fn root_signature(&mut self, compute: bool, root: &ID3D12RootSignature) {
        if compute {
            unsafe { self.list.SetComputeRootSignature(root) };
        } else {
            unsafe { self.list.SetGraphicsRootSignature(root) };
        }
    }

    fn pipeline(&mut self, pipeline: &ID3D12PipelineState) {
        unsafe { self.list.SetPipelineState(pipeline) };
    }

    fn bind(&mut self, compute: bool, bind: Bind) {
        let list = &self.list;
        match bind {
            Bind::Constants { parameter, words } => {
                let count = u32::try_from(words.len()).unwrap_or(0);
                let data = words.as_ptr().cast();
                if compute {
                    unsafe { list.SetComputeRoot32BitConstants(parameter, count, data, 0) };
                } else {
                    unsafe { list.SetGraphicsRoot32BitConstants(parameter, count, data, 0) };
                }
            }
            Bind::View {
                parameter,
                kind,
                gpu,
            } => match (kind, compute) {
                (ViewKind::Cbv, true) => unsafe {
                    list.SetComputeRootConstantBufferView(parameter, gpu);
                },
                (ViewKind::Cbv, false) => unsafe {
                    list.SetGraphicsRootConstantBufferView(parameter, gpu);
                },
                (ViewKind::Srv, true) => unsafe {
                    list.SetComputeRootShaderResourceView(parameter, gpu);
                },
                (ViewKind::Srv, false) => unsafe {
                    list.SetGraphicsRootShaderResourceView(parameter, gpu);
                },
                (ViewKind::Uav, true) => unsafe {
                    list.SetComputeRootUnorderedAccessView(parameter, gpu);
                },
                (ViewKind::Uav, false) => unsafe {
                    list.SetGraphicsRootUnorderedAccessView(parameter, gpu);
                },
            },
            Bind::Table { parameter, gpu } => {
                let handle = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu };
                if compute {
                    unsafe { list.SetComputeRootDescriptorTable(parameter, handle) };
                } else {
                    unsafe { list.SetGraphicsRootDescriptorTable(parameter, handle) };
                }
            }
        }
    }

    fn vertex_buffers(&mut self, views: &[D3D12_VERTEX_BUFFER_VIEW]) {
        unsafe { self.list.IASetVertexBuffers(0, Some(views)) };
    }

    fn index_buffer(&mut self, view: &D3D12_INDEX_BUFFER_VIEW) {
        unsafe { self.list.IASetIndexBuffer(Some(view)) };
    }
}

/// The title's heaps as a bind asks for them, on a PC list.
struct CardHeaps<'a> {
    /// The host the heaps are on.
    host: &'a Host,
    /// The PC list that holds the scratch slots it takes.
    list: &'a mut HostList,
    /// The title view and sampler heaps bound, 0 for none.
    title: [usize; 2],
}

/// The title heap object at `heap`.
///
/// # Safety
///
/// `heap` is a live title descriptor heap.
unsafe fn title_heap<'a>(heap: usize) -> &'a DescriptorHeap {
    unsafe { Object::<DescriptorHeap>::state(std::ptr::with_exposed_provenance::<c_void>(heap)) }
}

/// The resource, byte offset and bytes of the PC copy holding title
/// `address` from it, brought up to date: none when no copy holds it or
/// it is not on 16 bytes, as raw views must start there.
fn raw_range(host: &Host, address: u64) -> Option<(ID3D12Resource, u64, u64)> {
    if !address.is_multiple_of(16) {
        return None;
    }
    let copy = table::find(host, address, 1)?;
    let rest = rest_of(address)?;
    copy.refresh(address, rest);
    let buffer = copy.shader_buffer();
    let offset = copy.gpu_at(address)?.checked_sub(buffer.gpu)?;
    Some((buffer.resource.clone(), offset, rest))
}

impl Heaps for CardHeaps<'_> {
    fn pc_heaps(&mut self, title: [usize; 2]) -> Vec<ID3D12DescriptorHeap> {
        title
            .into_iter()
            .filter(|&heap| heap != 0)
            .filter_map(|heap| unsafe { heap_of(heap) })
            .map(|pc| pc.heap().clone())
            .collect()
    }

    fn bound(&self, title: usize) -> Option<BoundHeap> {
        let heap = unsafe { title_heap(title) };
        Some(BoundHeap {
            start: u64::try_from(heap.start()).ok()?,
            descriptor: u64::from(heap.increment()),
            count: u64::from(heap.count()),
        })
    }

    fn one_view(&mut self, address: Option<u64>, writes: bool) -> Option<u64> {
        let views = self.title[0];
        if views == 0 {
            return None;
        }
        let pc = unsafe { heap_of(views) }?;
        let slot = self.list.take_slots(&pc, 1)?;
        let at = pc.cpu(slot);
        let device = self.host.device();
        let range = address.and_then(|address| raw_range(self.host, address));
        let range = range.filter(|(resource, _, _)| {
            let writable = (unsafe { resource.GetDesc() }.Flags & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS).0 != 0;
            if writes && !writable && !UNWRITABLE_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", "a root unordered-access view over a copy shaders cannot write binds nothing");
            }
            writable || !writes
        });
        let (resource, first, elements) = range.map_or((None, 0, 0), |(resource, offset, rest)| {
            (
                Some(resource),
                offset / 4,
                u32::try_from(rest / 4).unwrap_or(u32::MAX),
            )
        });
        if writes {
            let description = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV {
                        FirstElement: first,
                        NumElements: elements,
                        StructureByteStride: 0,
                        CounterOffsetInBytes: 0,
                        Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                    },
                },
            };
            unsafe {
                device.CreateUnorderedAccessView(
                    resource.as_ref(),
                    None::<&ID3D12Resource>,
                    Some(&raw const description),
                    at,
                );
            }
        } else {
            let description = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: first,
                        NumElements: elements,
                        StructureByteStride: 0,
                        Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                    },
                },
            };
            unsafe {
                device.CreateShaderResourceView(
                    resource.as_ref(),
                    Some(&raw const description),
                    at,
                );
            }
        }
        Some(pc.gpu(slot))
    }

    fn ready(&mut self, handle: u64, dword: u32) {
        let Ok(address) = usize::try_from(handle.saturating_add(u64::from(dword) * 4)) else {
            return;
        };
        for title in self.title.into_iter().filter(|&heap| heap != 0) {
            let heap = unsafe { title_heap(title) };
            let Some(slot) = heap.slot(address) else {
                continue;
            };
            if let Some(pc) = heap.card_side()
                && !pc.shows(slot)
            {
                rebuild_slot(self.host, &pc, heap, slot, true);
            }
            return;
        }
    }
}

/// Host words as a draw works them out: the threads of a dispatch counted
/// in threads; the memory-by-address words are not worked out yet.
#[derive(Debug, Clone, Copy)]
struct DrawWords {
    /// The threads along X of a dispatch counted in threads, 0 for all.
    threads: u32,
}

impl HostWords for DrawWords {
    fn copies_base(&self) -> u32 {
        0
    }

    fn view_address(&self, _table: u64, _dword: u32) -> Option<u64> {
        None
    }

    fn root_skew(&self, _address: u64) -> u32 {
        0
    }

    fn dispatch_threads(&self) -> u32 {
        self.threads
    }
}

/// Counts a call dropped.
fn dropped() {
    DROPPED.fetch_add(1, Ordering::Relaxed);
}

/// Runs `call` on the list at `this`: the bound pipeline's host pipeline
/// asked for, bound with the list's state, a draw's buffers bound for an
/// `indexed` one or not, the call recorded by `record`, the dispatch
/// threads word holding `threads`; dropped and counted when anything is
/// missing.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn run(
    this: *mut c_void,
    call: Call,
    (indexed, threads): (bool, u32),
    record: impl FnOnce(&HostList, &HostPipeline),
) {
    let Some(host) = crate::host::made() else {
        return;
    };
    let list = unsafe { Object::<List>::state(this) };
    let mut fields = list.lock();
    let ListState {
        host: pc,
        state,
        heaps,
        ..
    } = &mut *fields;
    let Some(pc) = pc.as_mut() else {
        return;
    };
    if state.pipeline == 0 {
        dropped();
        return;
    }
    let pipeline = unsafe {
        Object::<Pipeline>::state(std::ptr::with_exposed_provenance::<c_void>(state.pipeline))
    };
    let Some(made) = build_queue::ask(pipeline.record()) else {
        dropped();
        return;
    };
    if !binder::fits(&made, call) {
        if !MISFIT_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", ?call, compute = made.compute, mesh = made.mesh, "a call whose pipeline does not fit it is dropped");
        }
        dropped();
        return;
    }
    let compute = call == Call::Dispatch;
    let inputs = Inputs {
        roots: if compute {
            &state.compute
        } else {
            &state.graphics
        },
        title_heaps: *heaps,
        compute,
        direct: root::direct(),
    };
    let mut recorder = CardRecorder {
        list: pc.list().clone(),
    };
    let copies = CardCopies { host };
    let words = DrawWords { threads };
    let bound = {
        let mut card = CardHeaps {
            host,
            list: pc,
            title: *heaps,
        };
        binder::bind(&made, &inputs, (&mut card, &copies, &words), &mut recorder)
    };
    if !bound
        || (call == Call::Draw
            && !binder::prepare_draw(made.vertex_slots, state, indexed, &copies, &mut recorder))
    {
        dropped();
        return;
    }
    pc.indirect.keep(Arc::clone(&made));
    record(pc, &made);
    RAN.fetch_add(1, Ordering::Relaxed);
}

/// `DrawInstanced(vertices, instances, first vertex, first instance)`.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn draw_instanced(
    this: *mut c_void,
    vertices: u32,
    instances: u32,
    first_vertex: u32,
    first_instance: u32,
) {
    unsafe { crate::list::state::draw(this) };
    let record = |pc: &HostList, _: &HostPipeline| unsafe {
        pc.list()
            .DrawInstanced(vertices, instances, first_vertex, first_instance);
    };
    unsafe { run(this, Call::Draw, (false, 0), record) };
}

/// `DrawIndexedInstanced(indices, instances, first index, base vertex,
/// first instance)`.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn draw_indexed(
    this: *mut c_void,
    indices: u32,
    instances: u32,
    first_index: u32,
    base_vertex: i32,
    first_instance: u32,
) {
    unsafe { crate::list::state::draw(this) };
    let record = |pc: &HostList, _: &HostPipeline| unsafe {
        pc.list().DrawIndexedInstanced(
            indices,
            instances,
            first_index,
            base_vertex,
            first_instance,
        );
    };
    unsafe { run(this, Call::Draw, (true, 0), record) };
}

/// `Dispatch(x, y, z)`.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn dispatch(this: *mut c_void, x: u32, y: u32, z: u32) {
    unsafe { dispatch_x(this, x, y, z, 0) };
}

/// `DispatchX(x, y, z, flags)`: counted in threads when `flags` carries
/// the console's bit for it and `RAVANA_THREAD_DIMENSIONS` is not `0`.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn dispatch_x(this: *mut c_void, x: u32, y: u32, z: u32, flags: u32) {
    unsafe { crate::list::state::dispatch(this) };
    let threads = counts_threads(flags, !THREAD_DIMENSIONS.on());
    let record = |pc: &HostList, made: &HostPipeline| {
        let [x, y, z] = if threads {
            let group = made
                .stages
                .first()
                .map_or([1; 3], |stage| stage.translation.group);
            groups([x, y, z], group)
        } else {
            [x, y, z]
        };
        unsafe { pc.list().Dispatch(x, y, z) };
    };
    let threads = if threads { x } else { 0 };
    unsafe {
        run(this, Call::Dispatch, (false, threads), record);
    }
}

/// Runs a mesh dispatch of `x` groups on the list at `this`, cut at
/// 65,535.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn mesh(this: *mut c_void, x: u32) {
    let record = |pc: &HostList, _: &HostPipeline| {
        if let Some(newest) = pc.newest() {
            unsafe { newest.DispatchMesh(mesh_groups(x).0, 1, 1) };
        }
    };
    unsafe { run(this, Call::Mesh, (false, 0), record) };
}

/// `DispatchMesh(x, y, z)`: one-dimensional, as the title's mesh programs
/// are.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn dispatch_mesh(this: *mut c_void, x: u32, _y: u32, _z: u32) {
    unsafe { crate::list::state::draw(this) };
    unsafe { mesh(this, x) };
}

/// `DispatchMeshX(x, flags, indirect arguments, payload)`: an indirect one
/// is dropped, said once.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn dispatch_mesh_x(
    this: *mut c_void,
    x: u32,
    _flags: u32,
    indirect: u64,
    _payload: u64,
) {
    unsafe { crate::list::state::draw(this) };
    if indirect != 0 {
        if !INDIRECT_MESH_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", "indirect mesh dispatches are dropped");
        }
        dropped();
        return;
    }
    unsafe { mesh(this, x) };
}
