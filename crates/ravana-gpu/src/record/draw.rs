//! What the game sets on a list for its draws and dispatches, kept as it
//! set it, and how a draw or dispatch applies it to the PC list: the
//! views and samplers, the PC root signature, the pipeline, each stage's
//! context, the input assembler, the targets and the rasterizer's state,
//! each only when it changed since the PC list last had it. A PC list
//! opened after a cut starts with nothing, so everything is applied again.

use std::ffi::c_void;
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::{
    D3D_PRIMITIVE_TOPOLOGY, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_INDEX_BUFFER_VIEW, D3D12_SHADING_RATE,
    D3D12_SHADING_RATE_COMBINER, D3D12_VERTEX_BUFFER_VIEW, D3D12_VIEWPORT,
    ID3D12GraphicsCommandList7,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use super::Recorder;
use super::timing::Label;
use crate::pipeline::{
    ConsoleRoot, ORDERED, Pipeline, PipelineKind, RootInputs, Topology, console_root_of,
    pipeline_of, roots,
};
use crate::stats::Histogram;
use crate::target::View;
use ravana_shader::native::{RootKind, RootParameter};

/// The graphics bind point.
pub(crate) const GRAPHICS: usize = 0;

/// The compute bind point.
pub(crate) const COMPUTE: usize = 1;

/// Root parameters and constants a bind point holds.
const ROOT_SLOTS: usize = 64;

/// Vertex buffer slots.
const VERTEX_SLOTS: usize = 32;

/// Render target slots.
const TARGET_SLOTS: usize = 8;

/// Viewport and scissor slots.
const VIEWPORT_SLOTS: usize = 16;

/// Bytes between a range of render-target records.
const TARGET_RECORD: u64 = 128;

/// The scissor of no clipping, used until the game sets one.
const WHOLE: RECT = RECT {
    left: 0,
    top: 0,
    right: 16_384,
    bottom: 16_384,
};

/// `DispatchX` flag: the counts are threads, not groups.
const THREAD_COUNTS: u32 = 0x20;

/// The groups of `group` threads that hold `threads` threads, along each
/// axis.
fn groups_holding(threads: [u32; 3], group: [u32; 3]) -> [u32; 3] {
    std::array::from_fn(|axis| threads[axis].div_ceil(group[axis].max(1)))
}

/// A draw or dispatch as the game called it, for traces: its name and its
/// arguments.
pub(super) type Call = (&'static str, [i64; 5]);

/// Whether the call named `name` draws into render targets: every draw
/// and mesh dispatch, not compute dispatches.
fn name_draws(name: &str) -> bool {
    name != "dispatch"
}

/// What root parameter `parameter` of a program gives it under `root`, for
/// traces: the descriptor at the start of a table range, the address of a
/// root view, or the constants; `None` for samplers the program builds.
fn describe_read(root: &Root, parameter: &RootParameter) -> Option<String> {
    let slot = usize::from(parameter.slot);
    let argument = root.arguments.get(slot).copied().unwrap_or(0);
    match parameter.kind {
        RootKind::Table => {
            let at = argument.wrapping_add(u64::from(parameter.table_offset) * 4);
            Some(format!(
                "r{} table {slot} at {at:#x}: {}",
                parameter.base_register,
                describe_descriptor(at)
            ))
        }
        RootKind::Descriptor => Some(format!(
            "r{} view {slot} at {argument:#x}{}",
            parameter.base_register,
            if crate::title::title().resolve(argument, 4).is_some() {
                ""
            } else {
                " outside the arenas"
            }
        )),
        RootKind::Constants => {
            let base = root
                .console()
                .and_then(|console| console.param(parameter.slot))
                .map_or(0, |param| usize::from(param.constant_base));
            let count = usize::try_from(parameter.dwords).unwrap_or(0);
            let values = root.constants.get(base..base + count).unwrap_or(&[]);
            Some(format!("constants {slot}: {values:08x?}"))
        }
        RootKind::ResourceHeap => Some(String::from("the resource heap")),
        RootKind::SamplerHeap => Some(String::from("the sampler heap")),
        RootKind::StaticSampler | RootKind::Other(_) => None,
    }
}

/// The texture the 32-byte descriptor at title address `at` writes, as
/// its console resource, its views' PC format and its width, when it is a
/// written view of a group the trace noted.
fn written_by(at: u64) -> Option<(u64, u32, u32)> {
    if !usize::try_from(at).is_ok_and(|address| ravana_sys::vm::readable(address, 32)) {
        return None;
    }
    let words = unsafe { (at as *const [u32; 8]).read_unaligned() };
    let (group, true) = crate::group::named(&words)? else {
        return None;
    };
    let shown = crate::trace::group(group)?;
    Some((shown.resource, shown.format, shown.size[0]))
}

/// What the 32-byte descriptor at title address `at` is, for traces: the
/// texture its T#'s group shows, a view of nothing, the memory of a V#, or
/// its words when it is neither.
fn describe_descriptor(at: u64) -> String {
    let readable = usize::try_from(at).is_ok_and(|address| ravana_sys::vm::readable(address, 32));
    if !readable {
        return String::from("unreadable");
    }
    let words = unsafe { (at as *const [u32; 8]).read_unaligned() };
    if words == [0; 8] {
        return format!("all zero; {}", crate::trace::descriptor_history(at));
    }
    if let Some((group, writable)) = crate::group::named(&words) {
        if group
            < crate::group::NULL_GROUPS + u32::try_from(crate::group::NULL_VIEWS.len()).unwrap_or(0)
        {
            return String::from("a view of nothing");
        }
        let access = if writable { "written" } else { "read" };
        return crate::trace::group(group).map_or_else(
            || format!("group {group} {access}, not noted"),
            |shown| {
                let console = std::ptr::with_exposed_provenance_mut(
                    usize::try_from(shown.resource).unwrap_or(0),
                );
                let slots =
                    unsafe { crate::residency::shown_by(console, group) }.unwrap_or_default();
                format!(
                    "group {group} {access}: texture {:#x} format {} {}x{} {} {slots}",
                    shown.resource,
                    shown.format,
                    shown.size[0],
                    shown.size[1],
                    if shown.written {
                        "drawn by the GPU"
                    } else {
                        "uploaded"
                    }
                )
            },
        );
    }
    match crate::view::extent([words[0], words[1], words[2], words[3]]) {
        Some((base, bytes, typed)) => format!(
            "buffer {base:#x} {bytes} bytes {typed:?}{}{}",
            match crate::title::title().section_of(base) {
                Some((section, offset)) => format!(" in section {section} at {offset:#x}"),
                None => String::from(" outside the arenas"),
            },
            peeked(base, bytes)
        ),
        None => format!("words {words:08x?}"),
    }
}

/// The buffer sizes and byte offsets in them whose words traces show
/// (`RAVANA_TRACE_PEEK=<bytes>:<offset>,…`, offsets in decimal or `0x`
/// hex), to follow a constant the game's CPU writes.
fn peeks() -> &'static [(u64, u64)] {
    static PEEKS: OnceLock<Vec<(u64, u64)>> = OnceLock::new();
    PEEKS.get_or_init(|| {
        let number = |text: &str| {
            text.strip_prefix("0x").map_or_else(
                || text.parse().ok(),
                |hex| u64::from_str_radix(hex, 16).ok(),
            )
        };
        std::env::var("RAVANA_TRACE_PEEK")
            .unwrap_or_default()
            .split(',')
            .filter_map(|pair| {
                let (bytes, offset) = pair.trim().split_once(':')?;
                Some((number(bytes.trim())?, number(offset.trim())?))
            })
            .collect()
    })
}

/// The words of a buffer of `bytes` at title address `base` that
/// [`peeks`] names, as text for a trace line, as floats and as bits.
fn peeked(base: u64, bytes: u64) -> String {
    peeks()
        .iter()
        .filter(|&&(size, offset)| size == bytes && offset + 16 <= bytes)
        .filter_map(|&(_, offset)| {
            let at = usize::try_from(base + offset).ok()?;
            ravana_sys::vm::readable(at, 16).then(|| {
                let words = unsafe { (at as *const [u32; 4]).read_unaligned() };
                format!(
                    " at +{offset:#x}: {:?} {words:08x?}",
                    words.map(f32::from_bits)
                )
            })
        })
        .collect()
}

/// The most texels of a render target whose title memory a traced draw
/// logs.
const TINY_TEXELS: u64 = 4;

/// Logs, in traced frame `frame`, the first 16 bytes of the title memory
/// of render target `resource` when it is tiny: what the game's CPU left
/// there, such as a first exposure it seeds, which the PC texture of a
/// texture the GPU writes does not take.
#[cold]
fn log_tiny_target(frame: u64, resource: u64) {
    let console = std::ptr::with_exposed_provenance_mut(usize::try_from(resource).unwrap_or(0));
    let Some(texture) = (unsafe { crate::residency::current(console) }) else {
        return;
    };
    let desc = unsafe { texture.resource().GetDesc() };
    if desc.Width.saturating_mul(u64::from(desc.Height)) > TINY_TEXELS {
        return;
    }
    let Some(address) = (unsafe { crate::resource::texture_address(console) }) else {
        return;
    };
    if !usize::try_from(address).is_ok_and(|at| ravana_sys::vm::readable(at, 16)) {
        return;
    }
    let words = unsafe {
        std::ptr::with_exposed_provenance::<[f32; 4]>(usize::try_from(address).unwrap_or(0))
            .read_unaligned()
    };
    tracing::info!(
        target: "d3d12",
        frame,
        resource = format_args!("{resource:#x}"),
        address = format_args!("{address:#x}"),
        size = format_args!("{}x{}", desc.Width, desc.Height),
        format = desc.Format.0,
        ?words,
        "a tiny target's title memory holds"
    );
}

/// `bytes` in lowercase hexadecimal.
fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

/// Groups of state applied at the next draw.
mod dirty {
    /// Vertex buffers.
    pub(super) const VERTICES: u32 = 1;
    /// The index buffer.
    pub(super) const INDEX: u32 = 2;
    /// Render targets and the depth buffer.
    pub(super) const TARGETS: u32 = 4;
    /// Viewports.
    pub(super) const VIEWPORTS: u32 = 8;
    /// Scissor rectangles.
    pub(super) const SCISSORS: u32 = 16;
    /// The blend factor.
    pub(super) const BLEND: u32 = 32;
    /// The stencil reference.
    pub(super) const STENCIL: u32 = 64;
    /// The depth bounds.
    pub(super) const BOUNDS: u32 = 128;
    /// The shading rate.
    pub(super) const RATE: u32 = 256;
    /// All of them.
    pub(super) const ALL: u32 = 511;
}

/// Why a draw or dispatch was dropped, for the heartbeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dropped {
    /// No pipeline was set.
    NoPipeline,
    /// The pipeline was still being built when the frame's wait for it
    /// ran out.
    Building,
    /// The pipeline could not be built.
    Refused,
    /// A compute pipeline for a draw or the other way round.
    Mismatch,
    /// A mesh dispatch of more than one row of groups, not run yet.
    Mesh,
    /// The root signature is not one Ravana read.
    NoRoot,
    /// A primitive topology the pipeline cannot draw.
    Topology,
    /// A program's code could not be put in title memory.
    Code,
    /// No upload memory for a context.
    Memory,
    /// No PC device, list, views or samplers.
    Device,
    /// A dispatch counted in threads.
    Threads,
    /// An indirect command signature Ravana does not run: one that changes
    /// root arguments, or one the PC refused.
    Signature,
    /// Indirect arguments or their count outside the open arenas.
    Arguments,
    /// A stage of the console's ray-tracing structure builder, which stays
    /// off.
    Builder,
    /// A program `RAVANA_LEAVE_OUT` names.
    LeftOut,
}

impl Dropped {
    /// Every reason, in the order of [`DROPS`].
    pub(crate) const ALL: [Self; REASONS] = [
        Self::NoPipeline,
        Self::Building,
        Self::Refused,
        Self::Mismatch,
        Self::Mesh,
        Self::NoRoot,
        Self::Topology,
        Self::Code,
        Self::Memory,
        Self::Device,
        Self::Threads,
        Self::Signature,
        Self::Arguments,
        Self::Builder,
        Self::LeftOut,
    ];

    /// Its name, for logs.
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::NoPipeline => "no_pipeline",
            Self::Building => "building",
            Self::Refused => "refused",
            Self::Mismatch => "mismatch",
            Self::Mesh => "mesh",
            Self::NoRoot => "no_root",
            Self::Topology => "topology",
            Self::Code => "code",
            Self::Memory => "memory",
            Self::Device => "device",
            Self::Threads => "threads",
            Self::Signature => "signature",
            Self::Arguments => "arguments",
            Self::Builder => "builder",
            Self::LeftOut => "left_out",
        }
    }

    /// Its index in [`DROPS`].
    const fn index(self) -> usize {
        match self {
            Self::NoPipeline => 0,
            Self::Building => 1,
            Self::Refused => 2,
            Self::Mismatch => 3,
            Self::Mesh => 4,
            Self::NoRoot => 5,
            Self::Topology => 6,
            Self::Code => 7,
            Self::Memory => 8,
            Self::Device => 9,
            Self::Threads => 10,
            Self::Signature => 11,
            Self::Arguments => 12,
            Self::Builder => 13,
            Self::LeftOut => 14,
        }
    }

    /// Counts one draw or dispatch dropped for it.
    pub(crate) fn count(self) {
        if let Some(count) = DROPS.get(self.index()) {
            count.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// How many reasons a draw or dispatch is dropped for.
const REASONS: usize = 15;

/// The heap index past the groups of views of nothing: a T# naming a group
/// before it names nothing.
const NOTHING: u32 = crate::group::NULL_GROUPS + 9;

/// Draws and dispatches dropped since the last count, by reason.
static DROPS: [AtomicU64; REASONS] = [const { AtomicU64::new(0) }; REASONS];

/// Draws and dispatches recorded.
static RECORDED: AtomicU64 = AtomicU64::new(0);

/// [`RECORDED`] when last counted.
static COUNTED: AtomicU64 = AtomicU64::new(0);

/// Contexts written, and those a draw reused from the one before, since
/// the last count.
static CONTEXTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Vertex and index buffers that are not in an open arena, since the last
/// count.
static UNRESOLVED: AtomicU64 = AtomicU64::new(0);

/// Render targets and depth buffers set whose records were not current
/// ones of Ravana's, since the last count.
static STALE: AtomicU64 = AtomicU64::new(0);

/// Counts a target or depth buffer the game set whose record at `record`
/// is not a current one of Ravana's, logging the slot's first words the
/// first few times.
fn stale(record: u64) {
    static NOTED: AtomicU64 = AtomicU64::new(0);
    STALE.fetch_add(1, Ordering::Relaxed);
    if record != 0 && NOTED.fetch_add(1, Ordering::Relaxed) < 8 {
        let words = unsafe { (record as *const [u32; 8]).read_unaligned() };
        tracing::debug!(
            target: "d3d12",
            slot = format_args!("{record:#x}"),
            words = format_args!("{words:08x?}"),
            "a target the game set has no current record of Ravana's"
        );
    }
}

/// The time each draw and dispatch took to record.
pub(crate) static DRAW_TIMES: Histogram = Histogram::new();

/// What draws and dispatches did since the last count: recorded, dropped
/// by reason, contexts written and reused, buffers not in an arena, and
/// targets set without a current record.
pub(crate) fn counts() -> (u64, [u64; REASONS], [u64; 2], u64, u64) {
    let recorded = RECORDED.load(Ordering::Relaxed);
    (
        recorded.saturating_sub(COUNTED.swap(recorded, Ordering::Relaxed)),
        DROPS
            .each_ref()
            .map(|count| count.swap(0, Ordering::Relaxed)),
        CONTEXTS
            .each_ref()
            .map(|count| count.swap(0, Ordering::Relaxed)),
        UNRESOLVED.swap(0, Ordering::Relaxed),
        STALE.swap(0, Ordering::Relaxed),
    )
}

/// Draws and dispatches recorded since the game started.
pub(crate) fn recorded() -> u64 {
    RECORDED.load(Ordering::Relaxed)
}

/// A vertex buffer as the game set it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct VertexView {
    /// Its title address.
    pub(crate) va: u64,
    /// Its bytes.
    pub(crate) bytes: u32,
    /// Bytes per vertex.
    pub(crate) stride: u32,
}

/// The index buffer as the game set it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct IndexView {
    /// Its title address.
    pub(crate) va: u64,
    /// Its bytes.
    pub(crate) bytes: u32,
    /// Its format: 16 or 32-bit indices.
    pub(crate) format: u32,
}

/// One bind point's root signature and arguments.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Root {
    /// The game's root signature, as an address.
    signature: usize,
    /// Each parameter's table handle or view address.
    arguments: [u64; ROOT_SLOTS],
    /// The root constants, every parameter's at its base.
    constants: [u32; ROOT_SLOTS],
}

impl Default for Root {
    /// No root signature and nothing set.
    fn default() -> Self {
        Self {
            signature: 0,
            arguments: [0; ROOT_SLOTS],
            constants: [0; ROOT_SLOTS],
        }
    }
}

impl State {
    /// The root signature and arguments of bind point `point`.
    pub(super) fn root(&self, point: usize) -> &Root {
        &self.roots[point.min(COMPUTE)]
    }

    /// The pipeline set.
    pub(super) fn pipeline(&self) -> Option<&Arc<Pipeline>> {
        self.pipeline.as_ref()
    }

    /// The index buffer set.
    pub(super) fn index_view(&self) -> IndexView {
        self.index
    }

    /// Vertex buffer `slot`, if one is set there.
    pub(super) fn vertex_view(&self, slot: usize) -> Option<VertexView> {
        self.vertices[..self.vertex_count]
            .get(slot)
            .copied()
            .filter(|view| view.va != 0)
    }
}

impl Root {
    /// Root parameter `slot`'s table start or view address.
    pub(super) fn argument(&self, slot: usize) -> u64 {
        self.arguments.get(slot).copied().unwrap_or(0)
    }

    /// The game's root signature, if Ravana read it.
    fn console(&self) -> Option<&ConsoleRoot> {
        unsafe { console_root_of(std::ptr::with_exposed_provenance(self.signature)) }
    }
}

/// What the game set on a list, as it set it.
#[derive(Debug, Clone)]
pub(crate) struct State {
    /// The pipeline.
    pipeline: Option<Arc<Pipeline>>,
    /// The graphics and compute root signatures and arguments.
    roots: [Root; 2],
    /// The starts of the view and sampler heaps.
    heaps: [u64; 2],
    /// The primitive topology.
    topology: u32,
    /// The index buffer.
    index: IndexView,
    /// The vertex buffers.
    vertices: [VertexView; VERTEX_SLOTS],
    /// Vertex buffer slots set, from the first.
    vertex_count: usize,
    /// The render targets, resolved from the game's records when it set
    /// them, as the console takes its descriptors then.
    targets: [View; TARGET_SLOTS],
    /// Render targets set, from the first.
    target_count: usize,
    /// The depth buffer, resolved when the game set it.
    depth: Option<View>,
    /// The viewports.
    viewports: [D3D12_VIEWPORT; VIEWPORT_SLOTS],
    /// Viewports set.
    viewport_count: usize,
    /// The scissor rectangles.
    scissors: [RECT; VIEWPORT_SLOTS],
    /// Scissor rectangles set.
    scissor_count: usize,
    /// The blend factor.
    blend: [f32; 4],
    /// The stencil reference.
    stencil: u32,
    /// The depth bounds.
    bounds: [f32; 2],
    /// The shading rate and its combiners, once set.
    rate: Option<(u32, [u32; 2])>,
}

impl Default for State {
    /// A list's state after a reset.
    fn default() -> Self {
        Self {
            pipeline: None,
            roots: [Root::default(); 2],
            heaps: [0; 2],
            topology: 0,
            index: IndexView::default(),
            vertices: [VertexView::default(); VERTEX_SLOTS],
            vertex_count: 0,
            targets: [View::default(); TARGET_SLOTS],
            target_count: 0,
            depth: None,
            viewports: [D3D12_VIEWPORT::default(); VIEWPORT_SLOTS],
            viewport_count: 0,
            scissors: [RECT::default(); VIEWPORT_SLOTS],
            scissor_count: 0,
            blend: [1.0; 4],
            stencil: 0,
            bounds: [0.0, 1.0],
            rate: None,
        }
    }
}

/// A context a parameter has bound: its GPU address and its dwords.
type BoundContext = Option<(u64, [u32; 64])>;

/// What the PC list being recorded has of the state.
#[derive(Debug, Clone)]
pub(crate) struct Bound {
    /// Whether the view and sampler heaps are set.
    heaps: bool,
    /// Whether the graphics and compute root signatures are set.
    roots: [bool; 2],
    /// Whether the graphics table of ordered views points at the view
    /// heap set.
    ordered: bool,
    /// The PC pipeline set, as an address.
    pipeline: usize,
    /// The primitive topology set.
    topology: i32,
    /// Groups of state not applied yet.
    dirty: u32,
    /// The context each graphics parameter has bound.
    contexts: [BoundContext; 3],
    /// The context the compute parameter has bound.
    compute: BoundContext,
    /// Whether the PC list has a shading rate set other than full rate
    /// with the combiners passing it through.
    rate: bool,
}

impl Default for Bound {
    /// A PC list just opened: nothing set, everything to apply.
    fn default() -> Self {
        Self {
            heaps: false,
            roots: [false; 2],
            ordered: false,
            pipeline: 0,
            topology: -1,
            dirty: dirty::ALL,
            contexts: [None; 3],
            compute: None,
            rate: false,
        }
    }
}

/// The PC topology a draw of console topology `console` uses with a
/// pipeline drawing `drawn`; `None` when the pipeline cannot draw it.
pub(crate) fn pc_topology(console: u32, drawn: Topology) -> Option<D3D_PRIMITIVE_TOPOLOGY> {
    let fits = match drawn {
        Topology::Rectangle => return Some(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST),
        Topology::Point => console == 1,
        Topology::Line => matches!(console, 2 | 3 | 10 | 11),
        Topology::Triangle => matches!(console, 4 | 5 | 12 | 13),
        _ => false,
    };
    fits.then(|| D3D_PRIMITIVE_TOPOLOGY(i32::try_from(console).unwrap_or(0)))
}

/// Reads `count` values of `T` at `values`, at most `most`.
///
/// # Safety
///
/// `values` is null or points to `count` readable values.
pub(super) unsafe fn read_all<T: Copy>(values: *const T, count: u32, most: usize) -> Vec<T> {
    if values.is_null() {
        return Vec::new();
    }
    let count = usize::try_from(count).unwrap_or(0).min(most);
    (0..count)
        .map(|index| unsafe { values.wrapping_add(index).read_unaligned() })
        .collect()
}

impl Recorder {
    /// `Reset(allocator, pipeline)` and `ClearState(pipeline)`: the state
    /// a new list has, with `pipeline` set.
    ///
    /// # Safety
    ///
    /// `pipeline` is null or a pipeline state of Ravana's.
    pub(crate) unsafe fn clear_state(&mut self, pipeline: *const c_void) {
        self.state = State::default();
        self.state.pipeline = unsafe { pipeline_of(pipeline) }.cloned();
        self.bound.dirty = dirty::ALL;
    }

    /// `SetPipelineState(pipeline)`.
    ///
    /// # Safety
    ///
    /// `pipeline` is null or a pipeline state of Ravana's.
    pub(crate) unsafe fn set_pipeline(&mut self, pipeline: *const c_void) {
        self.state.pipeline = unsafe { pipeline_of(pipeline) }.cloned();
    }

    /// `SetDescriptorHeaps(count, heaps)`: the starts of the view and
    /// sampler heaps, which contexts name.
    ///
    /// # Safety
    ///
    /// `heaps` is null or points to `count` descriptor heaps of Ravana's.
    pub(crate) unsafe fn set_heaps(&mut self, count: u32, heaps: *const *const c_void) {
        for heap in unsafe { read_all(heaps, count, 4) } {
            match unsafe { crate::descriptor::heap_start(heap) } {
                Some((0, start)) => self.state.heaps[0] = start,
                Some((1, start)) => self.state.heaps[1] = start,
                _ => {}
            }
        }
    }

    /// `Set{Graphics,Compute}RootSignature(signature)` for bind point
    /// `point`.
    pub(crate) fn set_root_signature(&mut self, point: usize, signature: *const c_void) {
        if let Some(root) = self.state.roots.get_mut(point) {
            root.signature = signature.expose_provenance();
        }
    }

    /// `Set*RootDescriptorTable`, `Set*RootConstantBufferView`,
    /// `Set*RootShaderResourceView` and `Set*RootUnorderedAccessView`:
    /// parameter `slot` of bind point `point` takes `argument`.
    pub(crate) fn set_argument(&mut self, point: usize, slot: u32, argument: u64) {
        if let Some(at) = self
            .state
            .roots
            .get_mut(point)
            .and_then(|root| root.arguments.get_mut(usize::try_from(slot).ok()?))
        {
            *at = argument;
        }
    }

    /// `Set*Root32BitConstants(slot, count, values, offset)` of bind point
    /// `point`: the constants go at the parameter's base in the root
    /// signature set.
    ///
    /// # Safety
    ///
    /// `values` is null or points to `count` readable dwords.
    pub(crate) unsafe fn set_constants(
        &mut self,
        point: usize,
        slot: u32,
        count: u32,
        values: *const u32,
        offset: u32,
    ) {
        let Some(root) = self.state.roots.get_mut(point) else {
            return;
        };
        let Some(base) = u8::try_from(slot)
            .ok()
            .and_then(|slot| root.console()?.param(slot))
            .map(|param| usize::from(param.constant_base))
        else {
            return;
        };
        let start = base + usize::try_from(offset).unwrap_or(ROOT_SLOTS);
        for (index, value) in unsafe { read_all(values, count, ROOT_SLOTS) }
            .into_iter()
            .enumerate()
        {
            if let Some(at) = root.constants.get_mut(start + index) {
                *at = value;
            }
        }
    }

    /// `IASetPrimitiveTopology(topology)`.
    pub(crate) fn set_topology(&mut self, topology: u32) {
        self.state.topology = topology;
    }

    /// `IASetIndexBuffer(view)`.
    ///
    /// # Safety
    ///
    /// `view` is null or a readable index buffer view.
    pub(crate) unsafe fn set_index_buffer(&mut self, view: *const IndexView) {
        self.state.index = if view.is_null() {
            IndexView::default()
        } else {
            unsafe { view.read_unaligned() }
        };
        self.bound.dirty |= dirty::INDEX;
    }

    /// `IASetVertexBuffers(start, count, views)`; null views clear the
    /// slots.
    ///
    /// # Safety
    ///
    /// `views` is null or points to `count` readable vertex buffer views.
    pub(crate) unsafe fn set_vertex_buffers(
        &mut self,
        start: u32,
        count: u32,
        views: *const VertexView,
    ) {
        let start = usize::try_from(start).unwrap_or(VERTEX_SLOTS);
        let count = usize::try_from(count).unwrap_or(0);
        for index in 0..count {
            let Some(slot) = self.state.vertices.get_mut(start + index) else {
                break;
            };
            *slot = if views.is_null() {
                VertexView::default()
            } else {
                unsafe { views.wrapping_add(index).read_unaligned() }
            };
        }
        self.state.vertex_count = self
            .state
            .vertices
            .iter()
            .rposition(|view| view.va != 0)
            .map_or(0, |last| last + 1);
        self.bound.dirty |= dirty::VERTICES;
    }

    /// `OMSetRenderTargets(count, handles, single range, depth)`: the views
    /// the game's records name now, since the game may write other views
    /// into the same slots before it draws. Targets from the first whose
    /// record is not current are left out, and counted.
    ///
    /// # Safety
    ///
    /// `handles` is null or points to `count` handles, or to one when
    /// `single`; `depth` is null or points to one handle.
    pub(crate) unsafe fn set_targets(
        &mut self,
        count: u32,
        handles: *const u64,
        single: bool,
        depth: *const u64,
    ) {
        let count = usize::try_from(count).unwrap_or(0).min(TARGET_SLOTS);
        self.state.targets = [View::default(); TARGET_SLOTS];
        self.state.target_count = 0;
        if !handles.is_null() {
            let first = unsafe { handles.read_unaligned() };
            for index in 0..count {
                let record = if single {
                    first + index as u64 * TARGET_RECORD
                } else {
                    unsafe { handles.wrapping_add(index).read_unaligned() }
                };
                let Some(view) = (unsafe { crate::target::render_target_view(record) }) else {
                    stale(record);
                    break;
                };
                self.state.targets[index] = view;
                self.state.target_count = index + 1;
            }
        }
        let depth = if depth.is_null() {
            0
        } else {
            unsafe { depth.read_unaligned() }
        };
        self.state.depth = unsafe { crate::target::depth_stencil_view(depth) };
        if depth != 0 && self.state.depth.is_none() {
            stale(depth);
        }
        self.bound.dirty |= dirty::TARGETS;
    }

    /// `RSSetViewports(count, viewports)`.
    ///
    /// # Safety
    ///
    /// `viewports` is null or points to `count` viewports.
    pub(crate) unsafe fn set_viewports(&mut self, count: u32, viewports: *const D3D12_VIEWPORT) {
        let read = unsafe { read_all(viewports, count, VIEWPORT_SLOTS) };
        self.state.viewports[..read.len()].copy_from_slice(&read);
        self.state.viewport_count = read.len();
        self.bound.dirty |= dirty::VIEWPORTS;
    }

    /// `RSSetScissorRects(count, rectangles)`.
    ///
    /// # Safety
    ///
    /// `rectangles` is null or points to `count` rectangles.
    pub(crate) unsafe fn set_scissors(&mut self, count: u32, rectangles: *const RECT) {
        let read = unsafe { read_all(rectangles, count, VIEWPORT_SLOTS) };
        self.state.scissors[..read.len()].copy_from_slice(&read);
        self.state.scissor_count = read.len();
        self.bound.dirty |= dirty::SCISSORS;
    }

    /// `OMSetBlendFactor(factor)`; null is all ones.
    ///
    /// # Safety
    ///
    /// `factor` is null or four readable floats.
    pub(crate) unsafe fn set_blend_factor(&mut self, factor: *const [f32; 4]) {
        self.state.blend = if factor.is_null() {
            [1.0; 4]
        } else {
            unsafe { factor.read_unaligned() }
        };
        self.bound.dirty |= dirty::BLEND;
    }

    /// `OMSetStencilRef(reference)`.
    pub(crate) fn set_stencil(&mut self, reference: u32) {
        self.state.stencil = reference;
        self.bound.dirty |= dirty::STENCIL;
    }

    /// `OMSetDepthBoundsX(min, max)`.
    pub(crate) fn set_depth_bounds(&mut self, min: f32, max: f32) {
        self.state.bounds = [min, max];
        self.bound.dirty |= dirty::BOUNDS;
    }

    /// `RSSetShadingRate(rate, combiners)`: kept when the PC knows the rate
    /// and the combiners.
    ///
    /// # Safety
    ///
    /// `combiners` is null or two readable combiners.
    pub(crate) unsafe fn set_shading_rate(&mut self, rate: u32, combiners: *const [u32; 2]) {
        let combiners = if combiners.is_null() {
            [0; 2]
        } else {
            unsafe { combiners.read_unaligned() }
        };
        let known = matches!(rate, 0 | 1 | 4 | 5 | 6 | 9 | 10) && combiners.iter().all(|&c| c <= 4);
        self.state.rate = known.then_some((rate, combiners));
        self.bound.dirty |= dirty::RATE;
    }

    /// The PC list with everything a draw needs applied; why not when it
    /// cannot be drawn.
    pub(super) fn ready_graphics(&mut self) -> Result<ID3D12GraphicsCommandList7, Dropped> {
        self.ready_drawing(PipelineKind::Vertex)
    }

    /// The PC list with everything a mesh dispatch needs applied; why not
    /// when it cannot be dispatched.
    pub(super) fn ready_mesh(&mut self) -> Result<ID3D12GraphicsCommandList7, Dropped> {
        self.ready_drawing(PipelineKind::Mesh)
    }

    /// The PC list with everything a draw by a pipeline of `kind` needs
    /// applied: the input assembler only for vertex pipelines.
    fn ready_drawing(&mut self, kind: PipelineKind) -> Result<ID3D12GraphicsCommandList7, Dropped> {
        let pipeline = self.state.pipeline.clone().ok_or(Dropped::NoPipeline)?;
        let built = pipeline
            .wait_within()
            .ok_or(Dropped::Building)?
            .as_ref()
            .map_err(|why| unbuilt(why.is_left_out(), &pipeline))?;
        if pipeline.kind() != kind {
            return Err(Dropped::Mismatch);
        }
        let topology = if kind == PipelineKind::Mesh {
            None
        } else {
            Some(pc_topology(self.state.topology, built.topology).ok_or(Dropped::Topology)?)
        };
        let mut contexts = [(0_u32, [0_u32; 64]); 2];
        let staged = built.stages.len().min(contexts.len());
        {
            let root = &self.state.roots[GRAPHICS];
            let console = root.console().ok_or(Dropped::NoRoot)?;
            let inputs = RootInputs {
                root: console,
                arguments: &root.arguments,
                constants: &root.constants,
                view_heap: self.state.heaps[0],
                sampler_heap: self.state.heaps[1],
            };
            for (index, (slot, stage)) in contexts.iter_mut().zip(&built.stages).enumerate() {
                let code = stage.code_address().ok_or(Dropped::Code)?;
                let spill = self
                    .spills
                    .place(1 + index, stage, &inputs)
                    .ok_or(Dropped::Memory)?;
                *slot = (stage.parameter, stage.context(&inputs, code, spill));
            }
        }
        let list = self.ready_list(GRAPHICS)?;
        let pso = built.pipeline.as_raw().addr();
        if self.bound.pipeline != pso {
            unsafe { list.SetPipelineState(&built.pipeline) };
            self.bound.pipeline = pso;
        }
        if let Some(topology) = topology
            && self.bound.topology != topology.0
        {
            unsafe { list.IASetPrimitiveTopology(topology) };
            self.bound.topology = topology.0;
        }
        self.apply(&list);
        for (parameter, context) in contexts.iter().take(staged) {
            self.bind_context(&list, GRAPHICS, *parameter, context)?;
        }
        Ok(list)
    }

    /// Forgets the graphics state set on the PC list after Ravana drew a
    /// pass of its own there: the next draw sets the root signature, the
    /// pipeline, the topology, the targets, viewports and scissors again.
    pub(super) fn unbind_graphics(&mut self) {
        self.bound.roots[GRAPHICS] = false;
        self.bound.pipeline = 0;
        self.bound.topology = -1;
        self.bound.dirty |= dirty::TARGETS | dirty::VIEWPORTS | dirty::SCISSORS;
    }

    /// The PC list with the views, samplers and the root signature of bind
    /// point `point` set.
    pub(super) fn ready_list(
        &mut self,
        point: usize,
    ) -> Result<ID3D12GraphicsCommandList7, Dropped> {
        let views = crate::title::title().views().ok_or(Dropped::Device)?;
        let samplers = crate::sampler::samplers().ok_or(Dropped::Device)?;
        let roots = roots().ok_or(Dropped::Device)?;
        let list = self.list().ok_or(Dropped::Device)?.clone();
        if !self.bound.heaps {
            unsafe {
                list.SetDescriptorHeaps(&[
                    Some(views.heap().clone()),
                    Some(samplers.heap().clone()),
                ]);
            }
            self.bound.heaps = true;
            self.bound.ordered = false;
        }
        if !self.bound.roots[point] {
            if point == COMPUTE {
                unsafe { list.SetComputeRootSignature(&roots.compute) };
                self.bound.compute = None;
            } else {
                unsafe { list.SetGraphicsRootSignature(&roots.graphics) };
                self.bound.contexts = [None; 3];
                self.bound.ordered = false;
            }
            self.bound.roots[point] = true;
        }
        if point == GRAPHICS && !self.bound.ordered {
            let start = unsafe { views.heap().GetGPUDescriptorHandleForHeapStart() };
            unsafe { list.SetGraphicsRootDescriptorTable(ORDERED, start) };
            self.bound.ordered = true;
        }
        Ok(list)
    }

    /// Applies the input assembler's, the targets' and the rasterizer's
    /// state that changed.
    fn apply(&mut self, list: &ID3D12GraphicsCommandList7) {
        let dirty = std::mem::take(&mut self.bound.dirty);
        if dirty & dirty::VERTICES != 0 {
            let mut views = [D3D12_VERTEX_BUFFER_VIEW::default(); VERTEX_SLOTS];
            let count = self.state.vertex_count;
            for (view, set) in views.iter_mut().zip(&self.state.vertices[..count]) {
                *view = D3D12_VERTEX_BUFFER_VIEW {
                    BufferLocation: resolved(set.va, set.bytes),
                    SizeInBytes: set.bytes,
                    StrideInBytes: set.stride,
                };
            }
            unsafe { list.IASetVertexBuffers(0, Some(&views[..count])) };
        }
        if dirty & dirty::INDEX != 0 && self.state.index.va != 0 {
            let index = self.state.index;
            let view = D3D12_INDEX_BUFFER_VIEW {
                BufferLocation: resolved(index.va, index.bytes),
                SizeInBytes: index.bytes,
                Format: DXGI_FORMAT(index.format.cast_signed()),
            };
            unsafe { list.IASetIndexBuffer(Some(&raw const view)) };
        }
        if dirty & dirty::TARGETS != 0 {
            self.apply_targets(list);
        }
        if dirty & dirty::VIEWPORTS != 0 && self.state.viewport_count > 0 {
            unsafe { list.RSSetViewports(&self.state.viewports[..self.state.viewport_count]) };
        }
        if dirty & (dirty::SCISSORS | dirty::VIEWPORTS) != 0 {
            let whole = [WHOLE; VIEWPORT_SLOTS];
            let rectangles = if self.state.scissor_count > 0 {
                &self.state.scissors[..self.state.scissor_count]
            } else {
                &whole[..self.state.viewport_count.clamp(1, VIEWPORT_SLOTS)]
            };
            unsafe { list.RSSetScissorRects(rectangles) };
        }
        if dirty & dirty::BLEND != 0 {
            unsafe { list.OMSetBlendFactor(Some(&self.state.blend)) };
        }
        if dirty & dirty::STENCIL != 0 {
            unsafe { list.OMSetStencilRef(self.state.stencil) };
        }
        if dirty & dirty::BOUNDS != 0 {
            unsafe { list.OMSetDepthBounds(self.state.bounds[0], self.state.bounds[1]) };
        }
        if dirty & dirty::RATE != 0 && (self.state.rate.is_some() || self.bound.rate) {
            let (rate, combiners) = self.state.rate.unwrap_or((0, [0; 2]));
            let combiners = combiners.map(|c| D3D12_SHADING_RATE_COMBINER(c.cast_signed()));
            unsafe {
                list.RSSetShadingRate(
                    D3D12_SHADING_RATE(rate.cast_signed()),
                    Some(combiners.as_ptr()),
                );
            }
            self.bound.rate = self.state.rate.is_some();
        }
    }

    /// Binds the render targets and the depth buffer as the game set them.
    fn apply_targets(&self, list: &ID3D12GraphicsCommandList7) {
        let mut handles = [D3D12_CPU_DESCRIPTOR_HANDLE::default(); TARGET_SLOTS];
        for (handle, view) in handles
            .iter_mut()
            .zip(&self.state.targets[..self.state.target_count])
        {
            *handle = view.handle;
        }
        let depth = self.state.depth.map(|view| view.handle);
        let count = u32::try_from(self.state.target_count).unwrap_or(0);
        unsafe {
            list.OMSetRenderTargets(
                count,
                (count > 0).then_some(handles.as_ptr()),
                false,
                depth.as_ref().map(std::ptr::from_ref),
            );
        }
    }

    /// Binds `context` to parameter `parameter` of bind point `point`,
    /// unless the parameter has it bound already.
    fn bind_context(
        &mut self,
        list: &ID3D12GraphicsCommandList7,
        point: usize,
        parameter: u32,
        context: &[u32; 64],
    ) -> Result<(), Dropped> {
        let slot = if point == COMPUTE {
            &mut self.bound.compute
        } else {
            self.bound
                .contexts
                .get_mut(usize::try_from(parameter).unwrap_or(usize::MAX))
                .ok_or(Dropped::Device)?
        };
        if slot.as_ref().is_some_and(|(_, bound)| bound == context) {
            CONTEXTS[1].fetch_add(1, Ordering::Relaxed);
            return Ok(());
        }
        let slice = self.ring.take(256, 256).ok_or(Dropped::Memory)?;
        unsafe {
            slice.cpu.cast::<[u32; 64]>().write_unaligned(*context);
        }
        if point == COMPUTE {
            unsafe { list.SetComputeRootConstantBufferView(parameter, slice.gpu) };
        } else {
            unsafe { list.SetGraphicsRootConstantBufferView(parameter, slice.gpu) };
        }
        *slot = Some((slice.gpu, *context));
        CONTEXTS[0].fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// The context the compute parameter has bound, for tests.
    #[cfg(test)]
    pub(crate) fn compute_context(&self) -> Option<[u32; 64]> {
        self.bound.compute.map(|(_, context)| context)
    }

    /// The PC list with everything a dispatch needs applied; why not when
    /// it cannot be dispatched.
    pub(super) fn ready_compute(&mut self) -> Result<ID3D12GraphicsCommandList7, Dropped> {
        let pipeline = self.state.pipeline.clone().ok_or(Dropped::NoPipeline)?;
        let built = pipeline
            .wait_within()
            .ok_or(Dropped::Building)?
            .as_ref()
            .map_err(|why| unbuilt(why.is_left_out(), &pipeline))?;
        if pipeline.kind() != PipelineKind::Compute {
            return Err(Dropped::Mismatch);
        }
        let stage = built.stages.first().ok_or(Dropped::Refused)?;
        if stage.builder && !crate::pipeline::builder_runs() {
            return Err(Dropped::Builder);
        }
        let context = {
            let root = &self.state.roots[COMPUTE];
            let console = root.console().ok_or(Dropped::NoRoot)?;
            let inputs = RootInputs {
                root: console,
                arguments: &root.arguments,
                constants: &root.constants,
                view_heap: self.state.heaps[0],
                sampler_heap: self.state.heaps[1],
            };
            let spill = self
                .spills
                .place(0, stage, &inputs)
                .ok_or(Dropped::Memory)?;
            stage.context(&inputs, stage.code_address().ok_or(Dropped::Code)?, spill)
        };
        let list = self.ready_list(COMPUTE)?;
        let pso = built.pipeline.as_raw().addr();
        if self.bound.pipeline != pso {
            unsafe { list.SetPipelineState(&built.pipeline) };
            self.bound.pipeline = pso;
        }
        self.bind_context(&list, COMPUTE, stage.parameter, &context)?;
        Ok(list)
    }

    /// What the call `name` with the pipeline set runs, for its time on the
    /// card.
    fn label(&self, name: &'static str) -> Label {
        let stages = self
            .state
            .pipeline
            .as_ref()
            .and_then(|pipeline| pipeline.built())
            .and_then(|built| built.as_ref().ok())
            .map_or(&[][..], |built| &built.stages[..]);
        Label::of(name, stages)
    }

    /// Records the game's `call` with `record` on the list `ready` gave,
    /// counting it, or counting why it was dropped; traced frames log it.
    pub(super) fn record_draw(
        &mut self,
        call: Call,
        ready: fn(&mut Self) -> Result<ID3D12GraphicsCommandList7, Dropped>,
        record: impl FnOnce(&ID3D12GraphicsCommandList7),
    ) {
        let started = Instant::now();
        let traced = crate::trace::frame();
        if traced.is_some() {
            crate::trace::note_traced_list(std::ptr::from_ref(self).addr());
        }
        let snapshot = traced.is_some().then_some(call);
        let drawing = name_draws(call.0);
        let run = traced.filter(|_| drawing).and_then(|_| self.run_key());
        if traced.is_some() && drawing {
            self.before_draw(run);
        }
        let dropped = match ready(self) {
            Ok(list) => {
                if let Some(call) = snapshot {
                    self.snapshot(&list, call);
                }
                if crate::removal::marking() {
                    let marker = format!("{} {}", call.0, self.label(call.0).named());
                    let text: Vec<u16> = marker.encode_utf16().chain([0]).collect();
                    let bytes = u32::try_from(text.len() * 2).unwrap_or(0);
                    unsafe { list.SetMarker(0, Some(text.as_ptr().cast()), bytes) };
                    crate::removal::note(&list, marker);
                }
                let pair = self.timed.begin(&list);
                record(&list);
                if let Some(pair) = pair {
                    let label = self.label(call.0);
                    self.timed.end(&list, pair, label);
                }
                if !drawing {
                    self.after_dispatch(&list);
                }
                RECORDED.fetch_add(1, Ordering::Relaxed);
                None
            }
            Err(why) => {
                why.count();
                Some(why)
            }
        };
        DRAW_TIMES.since(started);
        if let Some(frame) = traced {
            self.trace_draw(frame, call, dropped);
            if !drawing && dropped.is_none() {
                let written = self.written_textures();
                let [first, _] = self.label(call.0).programs;
                self.checkpoint_written(&written, first);
            }
            if let Some(run) = run.filter(|_| dropped.is_none()) {
                let [first, pixel] = self.label(call.0).programs;
                self.after_draw(run, if pixel == 0 { first } else { pixel });
            }
        }
    }

    /// After a dispatch recorded into `list`: when its program is one the
    /// stand-in for the diffuse light follows ([`crate::ambient`]), the
    /// stand-in's passes are recorded over the image it wrote, and the
    /// compute state is set again before the next dispatch.
    fn after_dispatch(&mut self, list: &ID3D12GraphicsCommandList7) {
        let role = self
            .state
            .pipeline
            .as_ref()
            .and_then(|pipeline| pipeline.built())
            .and_then(|built| built.as_ref().ok())
            .and_then(|built| built.stages.first())
            .and_then(|stage| stage.ambient);
        let Some(role) = role else {
            return;
        };
        let Some(image) = self.compute_view(role.image()) else {
            return;
        };
        let Some((group, true)) = crate::group::named(&image) else {
            return;
        };
        if group < NOTHING || crate::group::class_of(&image) != role.class() {
            return;
        }
        let [width, height] = crate::group::extent(&image);
        let depth = (role == crate::ambient::Role::Resolve)
            .then(|| self.compute_view(crate::ambient::DEPTH))
            .flatten()
            .and_then(|words| match crate::group::named(&words) {
                Some((depth, false)) if depth >= NOTHING && crate::group::class_of(&words) == 0 => {
                    Some((depth, crate::group::extent(&words)))
                }
                _ => None,
            });
        let views = crate::ambient::Views {
            image: (group, [width, height, (image[4] & 0x1FFF) + 1]),
            depth,
        };
        if crate::ambient::record(list, role, views) {
            self.bound.roots[COMPUTE] = false;
            self.bound.pipeline = 0;
            self.bound.compute = None;
        }
    }

    /// The T# at dword `dword` of the table the bound compute root
    /// parameter `slot` names, when it can be read.
    fn compute_view(&self, (slot, dword): (usize, u64)) -> Option<[u32; 8]> {
        let table = self.state.roots[COMPUTE]
            .arguments
            .get(slot)
            .copied()
            .unwrap_or(0);
        let at = table.wrapping_add(dword * 4);
        if table == 0
            || !usize::try_from(at).is_ok_and(|address| ravana_sys::vm::readable(address, 32))
        {
            return None;
        }
        Some(unsafe { (at as *const [u32; 8]).read_unaligned() })
    }

    /// The textures the bound compute pipeline's tables give it written
    /// views of, each once: console resource, views' PC format and width.
    fn written_textures(&self) -> Vec<(u64, u32, u32)> {
        let state = &self.state;
        let Some(built) = state
            .pipeline
            .as_ref()
            .and_then(|pipeline| pipeline.built())
            .and_then(|built| built.as_ref().ok())
        else {
            return Vec::new();
        };
        let root = &state.roots[COMPUTE];
        let mut written: Vec<(u64, u32, u32)> = Vec::new();
        for parameter in built.stages.iter().flat_map(|stage| stage.layout.iter()) {
            if parameter.kind != RootKind::Table {
                continue;
            }
            let argument = root
                .arguments
                .get(usize::from(parameter.slot))
                .copied()
                .unwrap_or(0);
            let at = argument.wrapping_add(u64::from(parameter.table_offset) * 4);
            if let Some(texture) = written_by(at)
                && !written.iter().any(|known| known.0 == texture.0)
            {
                written.push(texture);
            }
        }
        written
    }

    /// The run a draw now belongs to: its first render target, the
    /// target's view format, and the first eight bytes of the pipeline's
    /// key; `None` without a target or a pipeline.
    fn run_key(&self) -> Option<super::checkpoint::RunKey> {
        let target = self.state.targets[..self.state.target_count].first()?;
        let key = self.state.pipeline.as_ref()?.key();
        let pipeline = u64::from_le_bytes([
            key[0], key[1], key[2], key[3], key[4], key[5], key[6], key[7],
        ]);
        Some((target.resource, target.format, pipeline))
    }

    /// The depth, stencil and depth bounds tests of the pipeline set, with
    /// the bounds and the stencil reference set, as a traced draw logs them.
    fn traced_tests(&self) -> Option<String> {
        let state = &self.state;
        let tests = state
            .pipeline
            .as_ref()
            .and_then(|pipeline| pipeline.built())
            .and_then(|built| built.as_ref().ok())
            .and_then(|built| built.tests)?;
        Some(format!(
            "depth {} func {} write {} stencil {} read {:#x} write {:#x} func {} pass {} fail {} bounds {} at {:?} reference {}",
            tests.DepthEnable.0,
            tests.DepthFunc.0,
            tests.DepthWriteMask.0,
            tests.StencilEnable.0,
            tests.StencilReadMask,
            tests.StencilWriteMask,
            tests.FrontFace.StencilFunc.0,
            tests.FrontFace.StencilPassOp.0,
            tests.FrontFace.StencilFailOp.0,
            tests.DepthBoundsTestEnable.0,
            state.bounds,
            state.stencil,
        ))
    }

    /// Logs `call` of the traced frame `frame`, dropped for `dropped` or
    /// not, with the state it drew with, and notes the targets it wrote.
    #[cold]
    fn trace_draw(&self, frame: u64, (name, arguments): Call, dropped: Option<Dropped>) {
        let state = &self.state;
        let targets: Vec<String> = state.targets[..state.target_count]
            .iter()
            .map(|view| format!("{:#x}/{}", view.resource, view.format))
            .collect();
        let depth = state
            .depth
            .map(|view| format!("{:#x}/{}", view.resource, view.format));
        let pipeline = state.pipeline.as_ref().map(|pipeline| {
            let key = pipeline.key();
            format!(
                "{:016x} {:?}",
                u64::from_le_bytes([
                    key[0], key[1], key[2], key[3], key[4], key[5], key[6], key[7]
                ]),
                pipeline.kind()
            )
        });
        let programs: Vec<String> = state
            .pipeline
            .as_ref()
            .and_then(|pipeline| pipeline.built())
            .and_then(|built| built.as_ref().ok())
            .map_or_else(Vec::new, |built| {
                built
                    .stages
                    .iter()
                    .map(|stage| hex(&stage.digest))
                    .collect()
            });
        let reads: Vec<String> = state
            .pipeline
            .as_ref()
            .and_then(|pipeline| pipeline.built())
            .and_then(|built| built.as_ref().ok())
            .map_or_else(Vec::new, |built| {
                let point = if name_draws(name) { GRAPHICS } else { COMPUTE };
                built
                    .stages
                    .iter()
                    .enumerate()
                    .flat_map(|(index, stage)| {
                        stage
                            .layout
                            .iter()
                            .filter_map(move |parameter| {
                                describe_read(&state.roots[point], parameter)
                                    .map(|read| format!("stage {index} {read}"))
                            })
                            .collect::<Vec<String>>()
                    })
                    .collect()
            });
        let tests = self.traced_tests();
        let viewport = state.viewports[..state.viewport_count].first().map(|at| {
            [
                at.TopLeftX,
                at.TopLeftY,
                at.Width,
                at.Height,
                at.MinDepth,
                at.MaxDepth,
            ]
        });
        let scissor = state.scissors[..state.scissor_count]
            .first()
            .map(|at| [at.left, at.top, at.right, at.bottom]);
        tracing::debug!(
            target: "d3d12",
            frame,
            list = format_args!("{:#x}", std::ptr::from_ref(self).addr()),
            call = name,
            arguments = ?arguments,
            pipeline = ?pipeline,
            programs = ?programs,
            dropped = ?dropped.map(Dropped::name),
            targets = ?targets,
            depth = ?depth,
            tests = ?tests,
            viewport = ?viewport,
            scissor = ?scissor,
            topology = state.topology,
            reads = ?reads,
            "traced draw"
        );
        if dropped.is_none() && name_draws(name) {
            for view in &state.targets[..state.target_count] {
                crate::trace::touch(view.resource, view.format, "drawn");
                log_tiny_target(frame, view.resource);
            }
            if let Some(view) = state.depth {
                crate::trace::touch(view.resource, view.format, "depth");
            }
        }
    }

    /// `DrawInstanced(vertices, instances, first vertex, first instance)`.
    pub(crate) fn draw(&mut self, vertices: u32, instances: u32, first: u32, first_instance: u32) {
        let call = (
            "draw",
            [vertices, instances, first, first_instance, 0].map(i64::from),
        );
        self.record_draw(call, Self::ready_graphics, |list| unsafe {
            list.DrawInstanced(vertices, instances, first, first_instance);
        });
    }

    /// `DrawIndexedInstanced(indices, instances, first index, base vertex,
    /// first instance)`.
    pub(crate) fn draw_indexed(
        &mut self,
        indices: u32,
        instances: u32,
        first: u32,
        base: i32,
        first_instance: u32,
    ) {
        let call = (
            "draw_indexed",
            [
                i64::from(indices),
                i64::from(instances),
                i64::from(first),
                i64::from(base),
                i64::from(first_instance),
            ],
        );
        self.record_draw(call, Self::ready_graphics, |list| unsafe {
            list.DrawIndexedInstanced(indices, instances, first, base, first_instance);
        });
    }

    /// `DispatchMesh(x, y, z)` and `DispatchMeshX` without arguments in
    /// memory: translated mesh programs number their groups along x only,
    /// so a grid of more than one row is not run yet.
    pub(crate) fn dispatch_mesh(&mut self, x: u32, y: u32, z: u32) {
        if y != 1 || z != 1 {
            Dropped::Mesh.count();
            return;
        }
        let call = ("dispatch_mesh", [x, y, z, 0, 0].map(i64::from));
        self.record_draw(call, Self::ready_mesh, |list| unsafe {
            list.DispatchMesh(x, 1, 1);
        });
    }

    /// `Dispatch(x, y, z)` and `DispatchX(x, y, z, flags)`: counts of
    /// threads run as the groups that hold them, in the bound program's
    /// group size.
    pub(crate) fn dispatch(&mut self, x: u32, y: u32, z: u32, flags: u32) {
        let [x, y, z] = if flags & THREAD_COUNTS == 0 {
            [x, y, z]
        } else {
            let Some(group) = self.compute_group() else {
                Dropped::Threads.count();
                return;
            };
            groups_holding([x, y, z], group)
        };
        let call = ("dispatch", [x, y, z, flags, 0].map(i64::from));
        self.record_draw(call, Self::ready_compute, |list| unsafe {
            list.Dispatch(x, y, z);
        });
    }

    /// The console's thread-group size of the compute program bound, once
    /// its pipeline is built; `None` while it is not, or for a program of
    /// unknown size.
    fn compute_group(&self) -> Option<[u32; 3]> {
        let pipeline = self.state.pipeline.as_ref()?;
        let built = pipeline.wait_within()?.as_ref().ok()?;
        built
            .stages
            .first()
            .map(|stage| stage.group)
            .filter(|group| group.iter().all(|&size| size > 0))
    }

    /// `ClearRenderTargetView(target, colour, count, rectangles)`.
    ///
    /// # Safety
    ///
    /// `colour` is null or four readable floats; `rectangles` is null or
    /// points to `count` rectangles.
    pub(crate) unsafe fn clear_target(
        &mut self,
        record: u64,
        colour: *const [f32; 4],
        count: u32,
        rectangles: *const RECT,
    ) -> bool {
        let Some(view) = (unsafe { crate::target::render_target_view(record) }) else {
            return false;
        };
        let colour = if colour.is_null() {
            [0.0; 4]
        } else {
            unsafe { colour.read_unaligned() }
        };
        let rectangles = unsafe { read_all(rectangles, count, 1024) };
        if crate::trace::frame().is_some() {
            self.end_run_into(view.resource);
        }
        let Some(list) = self.list() else {
            return false;
        };
        unsafe {
            list.ClearRenderTargetView(
                view.handle,
                &colour,
                (!rectangles.is_empty()).then_some(rectangles.as_slice()),
            );
        }
        if let Some(frame) = crate::trace::frame() {
            tracing::debug!(target: "d3d12", frame, list = format_args!("{:#x}", std::ptr::from_ref(self).addr()), target = format_args!("{:#x}/{}", view.resource, view.format), ?colour, rectangles = rectangles.len(), "traced clear");
            crate::trace::touch(view.resource, view.format, "cleared");
        }
        true
    }

    /// `ClearDepthStencilView(target, flags, depth, stencil, count,
    /// rectangles)`.
    ///
    /// # Safety
    ///
    /// `rectangles` is null or points to `count` rectangles.
    pub(crate) unsafe fn clear_depth(
        &mut self,
        record: u64,
        flags: u32,
        depth: f32,
        stencil: u8,
        count: u32,
        rectangles: *const RECT,
    ) -> bool {
        let Some(view) = (unsafe { crate::target::depth_stencil_view(record) }) else {
            return false;
        };
        let rectangles = unsafe { read_all(rectangles, count, 1024) };
        if let Some(frame) = crate::trace::frame() {
            tracing::debug!(target: "d3d12", frame, list = format_args!("{:#x}", std::ptr::from_ref(self).addr()), target = format_args!("{:#x}/{}", view.resource, view.format), flags, depth, stencil, rectangles = rectangles.len(), "traced depth clear");
        }
        let Some(list) = self.list() else {
            return false;
        };
        unsafe {
            list.ClearDepthStencilView(
                view.handle,
                windows::Win32::Graphics::Direct3D12::D3D12_CLEAR_FLAGS(flags.cast_signed() & 3),
                depth,
                stencil,
                (!rectangles.is_empty()).then_some(rectangles.as_slice()),
            );
        }
        true
    }
}

/// The reason a draw or dispatch naming `pipeline`, which has no PC
/// pipeline, is dropped for: a program of it is left out when `left_out`,
/// else it could not be built.
fn unbuilt(left_out: bool, pipeline: &Pipeline) -> Dropped {
    if left_out {
        Dropped::LeftOut
    } else {
        refused(pipeline)
    }
}

/// Notes a draw or dispatch whose pipeline could not be built, naming the
/// pipeline the first few times; the reason it is dropped for.
fn refused(pipeline: &Pipeline) -> Dropped {
    static NOTED: AtomicU64 = AtomicU64::new(0);
    if NOTED.fetch_add(1, Ordering::Relaxed) < 16 {
        let key = pipeline.key();
        tracing::debug!(
            target: "d3d12",
            key = format_args!("{:016x}", u64::from_le_bytes([key[0], key[1], key[2], key[3], key[4], key[5], key[6], key[7]])),
            method = ?pipeline.method(),
            "a draw or dispatch names a pipeline that could not be built"
        );
    }
    Dropped::Refused
}

/// The GPU address where `bytes` at title address `va` are, for the input
/// assembler; zero, which reads nothing, when they are not in an open
/// arena.
fn resolved(va: u64, bytes: u32) -> u64 {
    if va == 0 {
        return 0;
    }
    crate::title::title()
        .resolve_opened(va, u64::from(bytes).max(1))
        .map_or_else(
            || {
                UNRESOLVED.fetch_add(1, Ordering::Relaxed);
                0
            },
            |resolved| resolved.gpu,
        )
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;

    use super::{Dropped, IndexView, VertexView, pc_topology};
    use crate::pipeline::Topology;

    /// Topologies follow the pipeline's kind of primitive; rectangle lists
    /// draw as triangle lists.
    #[test]
    fn topologies() {
        assert_eq!(
            pc_topology(4, Topology::Triangle),
            Some(D3D_PRIMITIVE_TOPOLOGY(4))
        );
        assert_eq!(
            pc_topology(5, Topology::Triangle),
            Some(D3D_PRIMITIVE_TOPOLOGY(5))
        );
        assert_eq!(pc_topology(2, Topology::Triangle), None);
        assert_eq!(
            pc_topology(3, Topology::Line),
            Some(D3D_PRIMITIVE_TOPOLOGY(3))
        );
        assert_eq!(
            pc_topology(1, Topology::Point),
            Some(D3D_PRIMITIVE_TOPOLOGY(1))
        );
        assert_eq!(
            pc_topology(17, Topology::Rectangle),
            Some(D3D_PRIMITIVE_TOPOLOGY(4))
        );
        assert_eq!(pc_topology(17, Topology::Triangle), None);
        assert_eq!(pc_topology(4, Topology::Undefined), None);
    }

    /// The game's views have the console's 16-byte layout, and every
    /// reason has its own name.
    #[test]
    fn layouts_and_reasons() {
        assert_eq!(size_of::<VertexView>(), 16);
        assert_eq!(size_of::<IndexView>(), 16);
        let mut names: Vec<&str> = Dropped::ALL.iter().map(|why| why.name()).collect();
        names.dedup();
        assert_eq!(names.len(), Dropped::ALL.len());
    }
}

#[cfg(test)]
mod thread_count_tests {
    use super::groups_holding;

    /// Threads are run as the groups that hold them; a part of a group
    /// takes a whole one.
    #[test]
    fn thread_counts_fill_whole_groups() {
        assert_eq!(groups_holding([8847, 1, 1], [64, 1, 1]), [139, 1, 1]);
        assert_eq!(groups_holding([64, 1, 1], [64, 1, 1]), [1, 1, 1]);
        assert_eq!(groups_holding([0, 12, 9], [64, 4, 4]), [0, 3, 3]);
        assert_eq!(groups_holding([5, 5, 5], [0, 1, 1]), [5, 5, 5]);
    }
}
