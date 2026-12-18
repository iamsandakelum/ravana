//! What a list binds for its draws and dispatches, spec 06 2.4 and 3.5:
//! the pipeline, each root parameter of both kinds as a table, constants
//! or a view, the vertex and index buffers, the targets and the quad
//! sample mask, which a pipeline set puts back to none. Binding calls
//! change only this state and record nothing; without a PC list they do
//! nothing. Draws and dispatches are counted as the title makes them; they
//! are not run on the card yet, which the first says once.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ravana_core::switches::{Flag, Rule};

use super::object::{List, ListState};
use crate::descriptor::write::TargetRecord;
use crate::object::Object;
use crate::pipeline::Pipeline;

/// The vertex buffer slots.
pub const VERTEX_SLOTS: usize = 32;

/// The words of a vertex or index buffer view: address low and high,
/// size, stride or format.
pub type View = [u32; 4];

/// Draws, indexed draws, mesh dispatches and indirect executions called.
static DRAWS: AtomicU64 = AtomicU64::new(0);

/// Whether a bind that reads nothing but its arguments is written down
/// with them alone: `RAVANA_LEAN_BINDS`, on unless 0, which writes each
/// down with an empty copy of the title's words beside it, 24 bytes more,
/// as before.
static LEAN_BINDS: Flag = Flag::new("RAVANA_LEAN_BINDS", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What the benches take [`lean_binds`] to say on their thread, where
    /// set.
    pub(crate) static LEAN_TESTED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether binds are written down lean, `RAVANA_LEAN_BINDS`; in tests as
/// the thread sets it, where it does.
fn lean_binds() -> bool {
    #[cfg(test)]
    if let Some(set) = LEAN_TESTED.get() {
        return set;
    }
    LEAN_BINDS.on()
}

/// Dispatches called.
static DISPATCHES: AtomicU64 = AtomicU64::new(0);

/// A root parameter as bound.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Root {
    /// Nothing.
    #[default]
    None,
    /// A table: its first descriptor's address in the title's heap.
    Table(u64),
    /// Constants.
    Constants(Vec<u32>),
    /// A view: its address.
    View(u64),
}

/// What a list binds.
#[derive(Debug, Clone, Default)]
pub struct DrawState {
    /// The title pipeline bound, 0 for none.
    pub pipeline: usize,
    /// The graphics root parameters.
    pub graphics: Vec<Root>,
    /// The compute root parameters.
    pub compute: Vec<Root>,
    /// The vertex buffers.
    pub vertex_buffers: [View; VERTEX_SLOTS],
    /// The index buffer.
    pub index_buffer: View,
    /// The render-target handles, kept for replay.
    pub targets: Vec<usize>,
    /// The depth handle, 0 for none.
    pub depth: usize,
    /// The copies of the records `targets` and `depth` point at, taken at
    /// the title's call with `RAVANA_THIN`, as the title may write the
    /// slots again once it returns; none when they point at the slots.
    pub kept: Option<Arc<[TargetRecord]>>,
    /// The quad sample mask the title set since it last set a pipeline,
    /// [`crate::draw::quad_mask`]; none for all ones, or none set, when the
    /// pipeline's own sample mask holds.
    pub quad_mask: Option<u64>,
    /// Changes of the binding other than constants.
    pub rebinds: u64,
    /// Changes of root constants.
    pub constant_changes: u64,
}

impl DrawState {
    /// The root parameters of compute when `compute`, else of graphics.
    fn roots(&mut self, compute: bool) -> &mut Vec<Root> {
        if compute {
            &mut self.compute
        } else {
            &mut self.graphics
        }
    }

    /// Puts `root` at `index` of the roots of one kind, the vector grown
    /// with nothing; a change counts as a rebind.
    pub fn bind_root(&mut self, compute: bool, index: usize, root: Root) {
        let roots = self.roots(compute);
        if roots.len() <= index {
            roots.resize(index + 1, Root::None);
        }
        if roots[index] != root {
            roots[index] = root;
            self.rebinds += 1;
        }
    }

    /// Puts `values` at `offset` of the constants at `index` of one kind:
    /// the parameter made constants if it was not (a rebind), grown to hold
    /// them; a change of a value counts as a constants change.
    pub fn bind_constants(&mut self, compute: bool, index: usize, offset: usize, values: &[u32]) {
        let mut rebound = false;
        let roots = self.roots(compute);
        if roots.len() <= index {
            roots.resize(index + 1, Root::None);
        }
        if !matches!(roots[index], Root::Constants(_)) {
            roots[index] = Root::Constants(Vec::new());
            rebound = true;
        }
        let mut changed = false;
        if let Root::Constants(words) = &mut roots[index] {
            if words.len() < offset + values.len() {
                words.resize(offset + values.len(), 0);
            }
            if words[offset..offset + values.len()] != *values {
                words[offset..offset + values.len()].copy_from_slice(values);
                changed = true;
            }
        }
        if rebound {
            self.rebinds += 1;
        }
        if changed {
            self.constant_changes += 1;
        }
    }

    /// Puts `views` in the vertex buffer slots from `start`, each `None`
    /// clearing its slot; slots past 32 are not kept. A change counts as a
    /// rebind.
    pub fn bind_vertex_buffers(&mut self, start: usize, views: &[Option<View>]) {
        let mut changed = false;
        for (slot, view) in self.vertex_buffers.iter_mut().skip(start).zip(views) {
            let view = view.unwrap_or_default();
            if *slot != view {
                *slot = view;
                changed = true;
            }
        }
        if changed {
            self.rebinds += 1;
        }
    }

    /// Binds the index buffer `view`, `None` for the zero view; a change
    /// counts as a rebind.
    pub fn bind_index_buffer(&mut self, view: Option<View>) {
        let view = view.unwrap_or_default();
        if self.index_buffer != view {
            self.index_buffer = view;
            self.rebinds += 1;
        }
    }

    /// Takes `mask` as the quad sample mask, all ones as none; a change
    /// counts as a rebind.
    pub fn bind_quad_mask(&mut self, mask: u64) {
        let mask = (mask != u64::MAX).then_some(mask);
        if self.quad_mask != mask {
            self.quad_mask = mask;
            self.rebinds += 1;
        }
    }

    /// Binds `pipeline`, a title pipeline's address, its quad sample mask
    /// put back to none, as a pipeline set puts the pipeline's own sample
    /// mask back on the console; a change of pipeline counts as a rebind.
    pub fn bind_pipeline(&mut self, pipeline: usize) {
        self.quad_mask = None;
        if self.pipeline != pipeline {
            self.pipeline = pipeline;
            self.rebinds += 1;
        }
    }
}

/// Draws and dispatches the title called so far.
pub fn called() -> (u64, u64) {
    (
        DRAWS.load(Ordering::Relaxed),
        DISPATCHES.load(Ordering::Relaxed),
    )
}

/// Runs `bind` on the draw state of the list at `this`, binding only: no
/// title call is counted, nothing is recorded, and without a PC list
/// nothing changes; written down with `RAVANA_THIN`, what it reads taken
/// at the call, with nothing beside it but with `RAVANA_LEAN_BINDS=0`.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn binding(this: *mut c_void, bind: impl FnOnce(&mut DrawState) + Send + 'static) {
    if !lean_binds() {
        unsafe { binding_given(this, &[], move |state, _| bind(state)) };
        return;
    }
    let bound = move |this: *mut c_void| {
        let list = unsafe { Object::<List>::state(this) };
        let mut fields = list.lock();
        let ListState { host, state, .. } = &mut *fields;
        if host.is_some() {
            bind(state);
        }
    };
    unsafe { crate::list::thin::write(this, bound) };
}

/// As [`binding`], for a bind that reads `given` too, the title's words,
/// kept at the call with `RAVANA_THIN`, in the call's own words where they
/// are few (`crate::list::thin::write_words`).
///
/// # Safety
///
/// `this` is a live list.
unsafe fn binding_given(
    this: *mut c_void,
    given: &[u32],
    bind: impl FnOnce(&mut DrawState, &[u32]) + Send + 'static,
) {
    let bound = move |this: *mut c_void, given: &[u32]| {
        let list = unsafe { Object::<List>::state(this) };
        let mut fields = list.lock();
        let ListState { host, state, .. } = &mut *fields;
        if host.is_some() {
            bind(state, given);
        }
    };
    unsafe { crate::list::thin::write_words(this, given, bound) };
}

/// Counts a draw when `draw`, else a dispatch, as a title call on the
/// list at `this`, and asks for the host pipeline of the pipeline it
/// binds without waiting for it; neither runs on the card yet, said once.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn not_run(this: *mut c_void, draw: bool) {
    let list = unsafe { Object::<List>::state(this) };
    {
        let mut fields = list.lock();
        if let Some(host) = fields.host.as_mut() {
            host.title_call();
        }
        let bound = fields.state.pipeline;
        if bound != 0 {
            let pipeline =
                unsafe { Object::<Pipeline>::state(std::ptr::with_exposed_provenance(bound)) };
            crate::pipeline::build_queue::request(pipeline.record());
        }
    }
    let counter = if draw { &DRAWS } else { &DISPATCHES };
    counter.fetch_add(1, Ordering::Relaxed);
}

/// Tells the first bind in the run of `pipeline`, null or a live
/// pipeline: each stage's container size and short hash.
///
/// # Safety
///
/// `pipeline` is null or a live pipeline.
unsafe fn tell_first_bind(pipeline: *mut c_void) {
    if pipeline.is_null() {
        return;
    }
    let bound = unsafe { Object::<Pipeline>::state(pipeline) };
    if bound.first_bind() {
        for shader in bound.stages() {
            tracing::info!(target: "d3d12", pipeline = format_args!("{:#x}", pipeline.addr()), frame = crate::frames_begun(), stage = shader.stage, bytes = shader.facts.len, hash = shader.short.as_str(), "a pipeline's first bind");
        }
    }
}

/// Binds `pipeline`, null for none, in `state` as a list starts with it
/// when it is made or reset, its first bind in the run told.
///
/// # Safety
///
/// `pipeline` is null or a live pipeline.
pub unsafe fn start_with(state: &mut DrawState, pipeline: *mut c_void) {
    unsafe { tell_first_bind(pipeline) };
    state.pipeline = pipeline.expose_provenance();
}

/// `SetPipelineState(pipeline)`: the pipeline bound, its first bind in the
/// run telling each stage's container size and short hash; the quad sample
/// mask goes back to none.
///
/// # Safety
///
/// `this` is a live list; `pipeline` is null or a live pipeline.
pub unsafe extern "system" fn set_pipeline(this: *mut c_void, pipeline: *mut c_void) {
    unsafe { tell_first_bind(pipeline) };
    unsafe { crate::list::thin::pipeline_set(this, pipeline) };
    let address = pipeline.expose_provenance();
    unsafe { binding(this, move |state| state.bind_pipeline(address)) };
}

/// The quad sample mask, slot 142 of the newer layout: sixteen sample bits
/// for each pixel of a 2 by 2 quad, from the low bits up the pixel at even
/// x and y, at odd x, at odd y, and at both odd, for the draws until the
/// next pipeline is set. The title's state flush sets it before its draws,
/// and again after each pipeline it sets while it is not all ones.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn set_quad_mask(this: *mut c_void, mask: u64) {
    crate::draw::quad_mask::set(mask);
    unsafe { binding(this, move |state| state.bind_quad_mask(mask)) };
}

/// `SetComputeRootDescriptorTable(index, first)`: with the game's table
/// fills heard, the note of the table this thread just filled taken, the
/// table told to the next round when rounds leave it to the draws, and the
/// views of its placed buffers made with `RAVANA_VIEWS_AHEAD`.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn set_compute_table(this: *mut c_void, index: u32, first: u64) {
    if crate::descriptor::fills::wanted()
        && let Some(layout) = crate::descriptor::fills::noted(first)
    {
        if crate::descriptor::fills::rounds_leave() {
            crate::descriptor::fills::describe(first, layout);
        }
        crate::descriptor::staged::ahead::table_bound(first, layout);
    }
    let index = usize::try_from(index).unwrap_or(usize::MAX);
    unsafe {
        binding(this, move |state| {
            state.bind_root(true, index, Root::Table(first));
        });
    }
}

/// `SetGraphicsRootDescriptorTable(index, first)`: with the game's table
/// fills heard, the note of the table this thread just filled taken, the
/// table told to the next round when rounds leave it to the draws, and the
/// views of its placed buffers made with `RAVANA_VIEWS_AHEAD`.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn set_graphics_table(this: *mut c_void, index: u32, first: u64) {
    if crate::descriptor::fills::wanted()
        && let Some(layout) = crate::descriptor::fills::noted(first)
    {
        if crate::descriptor::fills::rounds_leave() {
            crate::descriptor::fills::describe(first, layout);
        }
        crate::descriptor::staged::ahead::table_bound(first, layout);
    }
    let index = usize::try_from(index).unwrap_or(usize::MAX);
    unsafe {
        binding(this, move |state| {
            state.bind_root(false, index, Root::Table(first));
        });
    }
}

/// The constants at `values`, `count` of them; none for null.
///
/// # Safety
///
/// `values` is null or `count` readable words.
unsafe fn words<'a>(values: *const u32, count: u32) -> &'a [u32] {
    if values.is_null() {
        return &[];
    }
    unsafe { std::slice::from_raw_parts(values, usize::try_from(count).unwrap_or(0)) }
}

/// `SetComputeRoot32BitConstant(index, value, offset)`.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn set_compute_constant(
    this: *mut c_void,
    index: u32,
    value: u32,
    offset: u32,
) {
    let (index, offset) = (
        usize::try_from(index).unwrap_or(0),
        usize::try_from(offset).unwrap_or(0),
    );
    unsafe {
        binding(this, move |state| {
            state.bind_constants(true, index, offset, &[value]);
        });
    }
}

/// `SetGraphicsRoot32BitConstant(index, value, offset)`.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn set_graphics_constant(
    this: *mut c_void,
    index: u32,
    value: u32,
    offset: u32,
) {
    let (index, offset) = (
        usize::try_from(index).unwrap_or(0),
        usize::try_from(offset).unwrap_or(0),
    );
    unsafe {
        binding(this, move |state| {
            state.bind_constants(false, index, offset, &[value]);
        });
    }
}

/// `SetComputeRoot32BitConstants(index, count, values, offset)`.
///
/// # Safety
///
/// `this` is a live list; `values` is null or `count` words.
pub unsafe extern "system" fn set_compute_constants(
    this: *mut c_void,
    index: u32,
    count: u32,
    values: *const u32,
    offset: u32,
) {
    let given = unsafe { words(values, count) };
    let (index, offset) = (
        usize::try_from(index).unwrap_or(0),
        usize::try_from(offset).unwrap_or(0),
    );
    unsafe {
        binding_given(this, given, move |state, given| {
            state.bind_constants(true, index, offset, given);
        });
    }
}

/// `SetGraphicsRoot32BitConstants(index, count, values, offset)`.
///
/// # Safety
///
/// `this` is a live list; `values` is null or `count` words.
pub unsafe extern "system" fn set_graphics_constants(
    this: *mut c_void,
    index: u32,
    count: u32,
    values: *const u32,
    offset: u32,
) {
    let given = unsafe { words(values, count) };
    let (index, offset) = (
        usize::try_from(index).unwrap_or(0),
        usize::try_from(offset).unwrap_or(0),
    );
    unsafe {
        binding_given(this, given, move |state, given| {
            state.bind_constants(false, index, offset, given);
        });
    }
}

/// `SetComputeRootConstantBufferView`, `...ShaderResourceView` and
/// `...UnorderedAccessView(index, address)`: a view at the parameter.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn set_compute_view(this: *mut c_void, index: u32, address: u64) {
    let index = usize::try_from(index).unwrap_or(usize::MAX);
    unsafe {
        binding(this, move |state| {
            state.bind_root(true, index, Root::View(address));
        });
    }
}

/// The graphics forms of [`set_compute_view`].
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn set_graphics_view(this: *mut c_void, index: u32, address: u64) {
    let index = usize::try_from(index).unwrap_or(usize::MAX);
    unsafe {
        binding(this, move |state| {
            state.bind_root(false, index, Root::View(address));
        });
    }
}

/// `IASetIndexBuffer(view)`: null binds the zero view.
///
/// # Safety
///
/// `this` is a live list; `view` is null or a view.
pub unsafe extern "system" fn set_index_buffer(this: *mut c_void, view: *const View) {
    let given = (!view.is_null()).then(|| unsafe { view.read_unaligned() });
    unsafe { binding(this, move |state| state.bind_index_buffer(given)) };
}

/// `IASetVertexBuffers(start, count, views)`: null views clear the slots.
///
/// # Safety
///
/// `this` is a live list; `views` is null or `count` views.
pub unsafe extern "system" fn set_vertex_buffers(
    this: *mut c_void,
    start: u32,
    count: u32,
    views: *const View,
) {
    let count = usize::try_from(count).unwrap_or(0).min(VERTEX_SLOTS);
    let given: Vec<Option<View>> = (0..count)
        .map(|index| {
            (!views.is_null()).then(|| unsafe { views.wrapping_add(index).read_unaligned() })
        })
        .collect();
    let start = usize::try_from(start).unwrap_or(VERTEX_SLOTS);
    unsafe { binding(this, move |state| state.bind_vertex_buffers(start, &given)) };
}

/// The record at `handle` as it is now, all zeros for none or memory that
/// cannot be read, which holds no record of either kind.
fn record_now(handle: usize) -> TargetRecord {
    let mut bytes = [0_u8; size_of::<TargetRecord>()];
    if handle == 0 || !ravana_sys::safe::read(handle, &mut bytes) {
        return TargetRecord::default();
    }
    unsafe { bytes.as_ptr().cast::<TargetRecord>().read_unaligned() }
}

/// The records at the target `handles` and at `depth` copied now, with
/// the handles of the copies, which stand for them from then on; 0 stays
/// 0.
fn kept_records(handles: &[usize], depth: usize) -> (Vec<usize>, usize, Arc<[TargetRecord]>) {
    let kept: Arc<[TargetRecord]> = handles
        .iter()
        .chain(std::iter::once(&depth))
        .map(|&handle| record_now(handle))
        .collect();
    let at = |index: usize, handle: usize| {
        if handle == 0 {
            0
        } else {
            std::ptr::from_ref(&kept[index]).expose_provenance()
        }
    };
    let targets = handles
        .iter()
        .enumerate()
        .map(|(index, &handle)| at(index, handle))
        .collect();
    let depth = at(handles.len(), depth);
    (targets, depth, kept)
}

/// `OMSetRenderTargets(count, handles, one range, depth)`: the handles
/// kept for replay, the 128-byte slots of one range when it is one, and
/// the targets bound on the PC list over their textures' copies. A title
/// call; written down with `RAVANA_THIN`, the records at the handles
/// copied at the call, as D3D12 reads them there, the copies standing for
/// the handles from then on.
///
/// # Safety
///
/// `this` is a live list; `handles` is null or `count` handles (one with
/// `one_range`); `depth` is null or a handle.
pub unsafe extern "system" fn set_render_targets(
    this: *mut c_void,
    count: u32,
    handles: *const usize,
    one_range: i32,
    depth: *const usize,
) {
    let count = usize::try_from(count).unwrap_or(0).min(8);
    let targets: Vec<usize> = if handles.is_null() {
        Vec::new()
    } else if one_range != 0 {
        let first = unsafe { handles.read_unaligned() };
        (0..count).map(|index| first + index * 128).collect()
    } else {
        (0..count)
            .map(|index| unsafe { handles.wrapping_add(index).read_unaligned() })
            .collect()
    };
    let depth = if depth.is_null() {
        0
    } else {
        unsafe { depth.read_unaligned() }
    };
    let handles = if crate::list::thin::THIN.on() {
        let (targets, depth, kept) = kept_records(&targets, depth);
        (targets, depth, Some(kept))
    } else {
        (targets, depth, None)
    };
    let bound = move |this: *mut c_void| unsafe { bind_targets_now(this, handles) };
    unsafe { crate::list::thin::write(this, bound) };
}

/// [`set_render_targets`] applied on the list at `this`: the target and
/// depth handles, with the copies of their records when they were kept at
/// the call.
///
/// # Safety
///
/// `this` is a live list; each handle is 0 or any address.
unsafe fn bind_targets_now(
    this: *mut c_void,
    (targets, depth, kept): (Vec<usize>, usize, Option<Arc<[TargetRecord]>>),
) {
    let list = unsafe { Object::<List>::state(this) };
    let mut fields = list.lock();
    let ListState { host, state, .. } = &mut *fields;
    if let Some(host) = host.as_mut() {
        host.title_call();
        state.targets = targets;
        state.depth = depth;
        state.kept = kept;
        if let Some(device) = crate::host::made() {
            unsafe {
                crate::draw::targets::bind_targets(device, host, &state.targets, state.depth);
            }
        }
    }
}

/// `DrawInstanced`, `DrawIndexedInstanced`, `DispatchMesh`,
/// `DispatchMeshX` and `ExecuteIndirect`, which spec 06 3.3 counts as
/// draws: counted, not run yet.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn draw(this: *mut c_void) {
    unsafe { not_run(this, true) };
}

/// `Dispatch` and `DispatchX`: counted, not run yet.
///
/// # Safety
///
/// `this` is a live list.
pub unsafe extern "system" fn dispatch(this: *mut c_void) {
    unsafe { not_run(this, false) };
}

#[cfg(test)]
mod tests;
