//! Binding a draw or dispatch, spec 06 3.6: the PC heaps of the title
//! heaps bound, the host pipeline's root signature and state, then for
//! each stage its declared table entries readied in the PC heaps, so a
//! texture they name has its copy, its user data, its root constant
//! buffer views, and its root shader-resource and unordered-access views,
//! each a table of one view, or a root view with `RAVANA_ROOT_SRV_DIRECT`
//! set. A call whose programs read Ravana's own slots, title memory by
//! address or the strides tables, is dropped until the memory-by-address
//! work binds them. What the binder asks of descriptor heaps and what it
//! records go through traits, so its decisions stand on their own.

use std::sync::atomic::{AtomicBool, Ordering};

use ravana_programs::emit::binding::{
    DIRECTORY_SLOT, FAULTS_SLOT, STRIDES_SLOT, TABLE_STRIDES_SLOT,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_INDEX_BUFFER_VIEW, D3D12_VERTEX_BUFFER_VIEW, ID3D12DescriptorHeap, ID3D12PipelineState,
    ID3D12RootSignature,
};

use super::buffers::{self, Copies};
use super::plan::TablePlan;
use super::words::{self, Bound, BoundHeap, HostWords};
use crate::list::state::{DrawState, Root};
use crate::pipeline::host_build::{HostPipeline, StageBinding};
use crate::pipeline::root::{RootView, ViewKind};

/// Whether a call dropped for Ravana's own slots was said.
static UNBOUND_SAID: AtomicBool = AtomicBool::new(false);

/// Ravana's own root view slots, bound by the memory-by-address work.
const OWN_SLOTS: [u32; 4] = [
    STRIDES_SLOT,
    TABLE_STRIDES_SLOT,
    DIRECTORY_SLOT,
    FAULTS_SLOT,
];

/// A root argument a bind sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bind {
    /// 32-bit constants from the parameter's first.
    Constants {
        /// The host root parameter.
        parameter: u32,
        /// The dwords.
        words: Vec<u32>,
    },
    /// A root view at a card address.
    View {
        /// The host root parameter.
        parameter: u32,
        /// What it gives.
        kind: ViewKind,
        /// Its card address.
        gpu: u64,
    },
    /// A descriptor table at a PC descriptor handle.
    Table {
        /// The host root parameter.
        parameter: u32,
        /// The handle of its first descriptor.
        gpu: u64,
    },
}

/// What a bind records on the PC list.
pub trait Recorder {
    /// Sets the PC descriptor heaps.
    fn heaps(&mut self, heaps: &[ID3D12DescriptorHeap]);
    /// Sets the root signature of compute when `compute`, else graphics.
    fn root_signature(&mut self, compute: bool, root: &ID3D12RootSignature);
    /// Sets the pipeline state.
    fn pipeline(&mut self, pipeline: &ID3D12PipelineState);
    /// Sets a root argument of compute when `compute`, else graphics.
    fn bind(&mut self, compute: bool, bind: Bind);
    /// Sets the vertex buffers from slot 0.
    fn vertex_buffers(&mut self, views: &[D3D12_VERTEX_BUFFER_VIEW]);
    /// Sets the index buffer.
    fn index_buffer(&mut self, view: &D3D12_INDEX_BUFFER_VIEW);
}

/// What a draw or dispatch call is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Call {
    /// A draw of vertices, indexed or not.
    Draw,
    /// A mesh dispatch.
    Mesh,
    /// A compute dispatch.
    Dispatch,
}

/// Whether `pipeline` runs `call`: a compute pipeline a dispatch, a mesh
/// pipeline a mesh dispatch, a vertex pipeline a draw (spec 06 3.7 step 1
/// and 3.8 step 4).
pub const fn fits(pipeline: &HostPipeline, call: Call) -> bool {
    match call {
        Call::Dispatch => pipeline.compute,
        Call::Mesh => pipeline.mesh,
        Call::Draw => !pipeline.compute && !pipeline.mesh,
    }
}

/// Binds what a draw reads by address besides its root arguments, spec
/// 06 3.7 steps 4 and 5: the vertex buffers in the slots of
/// `vertex_slots` a pipeline's inputs read, a bit each, and for an
/// `indexed` draw the index buffer, from `state` through `copies`; false,
/// dropping the draw, when no copy holds the index buffer.
pub fn prepare_draw(
    vertex_slots: u32,
    state: &DrawState,
    indexed: bool,
    copies: &mut dyn Copies,
    recorder: &mut dyn Recorder,
) -> bool {
    let views = buffers::vertex_views(&state.vertex_buffers, vertex_slots, copies);
    if !views.is_empty() {
        recorder.vertex_buffers(&views);
    }
    if indexed {
        let Some(view) = buffers::index_view(&state.index_buffer, copies) else {
            return false;
        };
        recorder.index_buffer(&view);
    }
    true
}

/// What a bind asks of descriptor heaps.
pub trait Heaps: Copies {
    /// The PC heaps of the title heaps `title` bound, view heap first.
    fn pc_heaps(&mut self, title: [usize; 2]) -> Vec<ID3D12DescriptorHeap>;
    /// The title heap `title` as user data count in it.
    fn bound(&self, title: usize) -> Option<BoundHeap>;
    /// A table of one raw view of the PC copy holding title `address`,
    /// unordered access when `writes`, or of nothing when none holds it or
    /// it is not on 16 bytes: the handle of its slot; none when no slot is
    /// free.
    fn one_view(&mut self, address: Option<u64>, writes: bool) -> Option<u64>;
    /// Readies the PC slot of the descriptor at dword `dword` of the table
    /// starting at title handle `handle` for a draw to read, by a stage
    /// that `stores` to buffers or not.
    fn ready(&mut self, handle: u64, dword: u32, stores: bool);
}

/// What a bind binds from.
#[derive(Debug)]
pub struct Inputs<'a> {
    /// The root arguments of the bind's kind.
    pub roots: &'a [Root],
    /// The title view and sampler heaps bound, 0 for none.
    pub title_heaps: [usize; 2],
    /// Whether it binds a dispatch.
    pub compute: bool,
    /// Whether root views are root descriptors, not one-view tables.
    pub direct: bool,
}

/// The root argument at `slot` of `roots`.
fn root(roots: &[Root], slot: u32) -> &Root {
    usize::try_from(slot)
        .ok()
        .and_then(|slot| roots.get(slot))
        .unwrap_or(&Root::None)
}

/// Binds the root view `view` of `kind`: a table of one view when it is
/// tabled, else a root descriptor where a copy holds its address; false
/// when no slot is free for its table.
fn bind_view(
    view: &RootView,
    kind: ViewKind,
    inputs: &Inputs<'_>,
    (heaps, recorder): (&mut dyn Heaps, &mut dyn Recorder),
) -> bool {
    let address = match root(inputs.roots, view.slot) {
        Root::View(address) => Some(*address),
        _ => None,
    };
    if view.tabled && !inputs.direct {
        let Some(gpu) = heaps.one_view(address, kind == ViewKind::Uav) else {
            return false;
        };
        recorder.bind(
            inputs.compute,
            Bind::Table {
                parameter: view.parameter,
                gpu,
            },
        );
        return true;
    }
    if let Some(gpu) = address
        .and_then(|address| buffers::root_view(address, kind == ViewKind::Cbv, None, &mut *heaps))
    {
        recorder.bind(
            inputs.compute,
            Bind::View {
                parameter: view.parameter,
                kind,
                gpu,
            },
        );
    }
    true
}

/// What a bind asks of: descriptor heaps with the PC copies, and host
/// words.
pub type Sources<'a> = (&'a mut dyn Heaps, &'a dyn HostWords);

/// Binds `pipeline` for a draw or dispatch from `inputs`, asking
/// `sources`, recording through `recorder`; false when the call must be
/// dropped.
pub fn bind(
    pipeline: &HostPipeline,
    inputs: &Inputs<'_>,
    sources: Sources<'_>,
    recorder: &mut dyn Recorder,
) -> bool {
    let (heaps, host) = sources;
    let pc = heaps.pc_heaps(inputs.title_heaps);
    if !pc.is_empty() {
        recorder.heaps(&pc);
    }
    recorder.root_signature(inputs.compute, &pipeline.root);
    recorder.pipeline(&pipeline.pipeline);
    let bound = inputs
        .title_heaps
        .map(|title| (title != 0).then(|| heaps.bound(title)).flatten());
    pipeline
        .stages
        .iter()
        .all(|stage| bind_stage(stage, inputs, bound, (&mut *heaps, host), recorder))
}

/// Binds the stage `stage` from `inputs`, the bound heaps being `bound`:
/// its user data, then its root views; false when a root view's table has
/// no free slot.
pub fn bind_stage(
    stage: &StageBinding,
    inputs: &Inputs<'_>,
    bound: [Option<BoundHeap>; 2],
    sources: Sources<'_>,
    recorder: &mut dyn Recorder,
) -> bool {
    let (heaps, host) = sources;
    let plan = TablePlan::of(
        &stage.translation.resources,
        &stage.translation.program.views,
    );
    for slot in &plan.slots {
        if let Root::Table(handle) = root(inputs.roots, u32::from(slot.slot)) {
            for entry in &slot.entries {
                heaps.ready(*handle, entry.offset, stage.translation.stores.any);
            }
        }
    }
    if let Some((parameter, dwords)) = stage.roots.user {
        let data = words::user_data(
            &stage.translation.program.user_words,
            dwords,
            &Bound {
                roots: inputs.roots,
                heaps: bound,
                fresh: &[],
            },
            host,
        );
        recorder.bind(
            inputs.compute,
            Bind::Constants {
                parameter,
                words: data,
            },
        );
    }
    let views = stage
        .roots
        .cbvs
        .iter()
        .map(|view| (view, ViewKind::Cbv))
        .chain(stage.roots.srvs.iter().map(|view| (view, ViewKind::Srv)))
        .chain(stage.roots.uavs.iter().map(|view| (view, ViewKind::Uav)));
    for (view, kind) in views {
        if OWN_SLOTS.contains(&view.slot) && kind != ViewKind::Cbv {
            if !UNBOUND_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", slot = view.slot, "calls whose programs read title memory by address or the strides tables are dropped until those are bound");
            }
            return false;
        }
        if !bind_view(view, kind, inputs, (&mut *heaps, &mut *recorder)) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests;
