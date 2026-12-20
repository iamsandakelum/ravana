//! Making a host pipeline, spec 09 3.9 to 3.11: a compute pipeline of one
//! compute shader, or a graphics pipeline of a mesh or vertex shader and a
//! pixel shader if there is one, with the state its stream kept. Every
//! stage is translated first; the root signature is the stages' own
//! (`root`); the pipeline goes through the library under a name of its
//! kind, root signature, programs and state. Blending is turned off on
//! integer render targets, which D3D12 refuses to blend and the console
//! ignores; a depth bounds test the card lacks is dropped, said. A vertex
//! pipeline drawing the console's rectangle lists gets the translator's
//! geometry stage completing each rectangle, and is made without it, said,
//! where the stage is refused or the pipeline with it is. A graphics
//! pipeline's pixel stage hands its render targets their colour as the
//! console's driver has it handed over for their formats (`exports`). A
//! quad-mask variant takes its pixel stage's quad-mask form, or Ravana's
//! mask stage where it has none, each reading the position in the row its
//! first stage writes it, and writes every sample. The host
//! pipeline keeps where each stage's bindings went, the vertex buffer
//! slots its inputs read and their byte offsets, for draws.

use std::borrow::Cow;
use std::collections::HashSet;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError};

use ravana_core::switches::Text;
use ravana_programs::emit::quad_mask;
use ravana_programs::emit::rectangles::rectangle_stage;
use ravana_programs::emit::translate::HostProgram;
use ravana_programs::native::ColourExports;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_DESC, D3D12_FEATURE_D3D12_OPTIONS7, D3D12_FEATURE_D3D12_OPTIONS19,
    D3D12_FEATURE_DATA_D3D12_OPTIONS7, D3D12_FEATURE_DATA_D3D12_OPTIONS19,
    D3D12_INDEX_BUFFER_STRIP_CUT_VALUE, D3D12_INPUT_ELEMENT_DESC, D3D12_INPUT_LAYOUT_DESC,
    D3D12_MESH_SHADER_TIER_NOT_SUPPORTED, D3D12_PIPELINE_STATE_STREAM_DESC,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_CS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_GS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_IB_STRIP_CUT_VALUE,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_INPUT_LAYOUT, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS,
    D3D12_PRIMITIVE_TOPOLOGY_TYPE, D3D12_SHADER_BYTECODE, ID3D12CommandSignature, ID3D12Device,
    ID3D12Device2, ID3D12PipelineState, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::{BOOL, HSTRING, Interface};

use super::library::{self, Library};
use super::record::{Made, Record};
use super::root::{self, Layout, StageRoots, Visibility};
use super::state::{GraphicsState, QUADS, RECTANGLES, TRIANGLES};
use super::translation::{self, Translation};
use super::{Shader, exports};
use crate::draw::plan::TablePlan;
use crate::resource::formats::element;

/// Which pipelines whose root signatures hold static samplers go through
/// the library: unset, those whose samplers the list places alike in every
/// process; `1`, every one; `0`, none.
static LIBRARY_SAMPLERS: Text = Text::new("RAVANA_LIBRARY_STATIC_SAMPLERS");

/// D3D12's offset that appends an element after the one before it.
const APPEND: u32 = u32::MAX;

/// The last vertex buffer slot a mask counts.
const LAST_SLOT: u32 = 31;

/// The integer formats, which never blend: the UINT and SINT forms of
/// RGBA32, RGB32, RGBA16, RG32, RGBA8, RG16, R32, RG8, R16 and R8, and
/// `R10G10B10A2_UINT`.
pub const INTEGER_FORMATS: [u32; 21] = [
    3, 4, 7, 8, 12, 14, 17, 18, 25, 30, 32, 36, 38, 42, 43, 50, 52, 57, 59, 62, 64,
];

/// The most depth bounds tests dropped that are said.
const DEPTH_BOUNDS_SAID: u32 = 4;

/// Why a quad-mask variant is not made when its first stage writes no
/// position in a row, which its pixel stage must read its own in.
const NO_POSITION_ROW: &str = "a quad-mask variant whose first stage writes no position in a row";

/// Depth bounds tests dropped so far.
static DEPTH_BOUNDS_DROPPED: AtomicU32 = AtomicU32::new(0);

/// The pipelines the device made this run, in the order of [`Tally`]'s
/// fields: compute pipelines whose program asks its waves to have 64 lanes,
/// 32 lanes or nothing, and graphics pipelines; then those it refused.
static TALLIED: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// The pipelines the device made and refused this run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Tally {
    /// Compute pipelines whose program asks for waves of 64 lanes.
    pub(crate) wave64: u64,
    /// Compute pipelines whose program asks for waves of 32 lanes.
    pub(crate) wave32: u64,
    /// Compute pipelines whose program leaves the waves' lanes to the
    /// driver.
    pub(crate) wave_any: u64,
    /// Graphics pipelines, whose programs never ask.
    pub(crate) graphics: u64,
    /// Pipelines the device refused.
    pub(crate) refused: u64,
}

/// Where a pipeline of `shape` whose first program asks its waves to have
/// `wave_size` lanes is counted among [`TALLIED`], refused when `refused`.
const fn tally_place(shape: Shape, wave_size: Option<u32>, refused: bool) -> usize {
    match (refused, shape, wave_size) {
        (true, ..) => 4,
        (false, Shape::Compute, Some(64)) => 0,
        (false, Shape::Compute, Some(32)) => 1,
        (false, Shape::Compute, _) => 2,
        (false, Shape::Mesh | Shape::Vertex, _) => 3,
    }
}

/// What the device made and refused this run, as [`TALLIED`] counts it.
pub(crate) fn tally() -> Tally {
    let [wave64, wave32, wave_any, graphics, refused] = TALLIED
        .each_ref()
        .map(|count| count.load(Ordering::Relaxed));
    Tally {
        wave64,
        wave32,
        wave_any,
        graphics,
        refused,
    }
}

/// Why a pipeline AMD's own driver failed to compile in two runs is not
/// made.
const STRUCK: &str =
    "never built: AMD's driver failed to compile it in two runs (RAVANA_AMD_BAD_PIPELINES)";

/// The refusals said once, by reason.
static SAID: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// A stage of a host pipeline: its shader, its translation, what its
/// program reads of its tables and where its bindings went.
#[derive(Debug)]
pub struct StageBinding {
    /// The shader.
    pub shader: Arc<Shader>,
    /// Its translation.
    pub translation: Arc<Translation>,
    /// What its program reads of its descriptor tables, worked out once
    /// for every call that binds it.
    pub plan: TablePlan,
    /// Where its user data and root views went.
    pub roots: StageRoots,
}

/// An input element with its byte offset worked out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Input {
    /// Its vertex buffer slot.
    pub slot: u32,
    /// Its byte offset in the vertex.
    pub offset: u32,
    /// Its PC format.
    pub format: u32,
    /// Whether it steps per instance.
    pub per_instance: bool,
    /// Instances per step.
    pub step_rate: u32,
}

/// A host pipeline and what draws need of it.
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each is a fact of its own that draws read apart"
)]
pub struct HostPipeline {
    /// Whether it is a compute pipeline.
    pub compute: bool,
    /// Whether its first stage is a mesh shader.
    pub mesh: bool,
    /// The pipeline.
    pub pipeline: ID3D12PipelineState,
    /// Its root signature.
    pub root: ID3D12RootSignature,
    /// Its stages, in order.
    pub stages: Vec<StageBinding>,
    /// The vertex buffer slots its inputs read, a bit each, slots past 31
    /// counted as 31.
    pub vertex_slots: u32,
    /// Its inputs, offsets worked out.
    pub inputs: Vec<Input>,
    /// Whether a geometry stage completes the console's rectangles.
    pub rectangles: bool,
    /// Whether it is the game's interface composite, before whose draw
    /// frame generation copies the frame without the interface.
    pub composite: bool,
    /// Whether it is the draw that lays a movie frame over the interface
    /// stage, which keeps the movie's 16:9 shape.
    pub movie: bool,
    /// Its shaders, by stage and short hash.
    pub name: String,
    /// The host pipeline's own hash, as the library names it: its kind,
    /// root signature, programs and state.
    pub key: String,
    /// Its depth, stencil, cull and blend state in one line.
    pub summary: String,
    /// The command signature of its folded dispatches, made at the first
    /// one; none where the device refused it.
    pub folded: OnceLock<Option<ID3D12CommandSignature>>,
    /// The command signatures of its runs of indirect executions, by kind:
    /// draws, indexed draws, dispatches and mesh dispatches, each made at
    /// the kind's first run; none where its records cannot carry their root
    /// arguments or the device refused, `crate::draw::runs`.
    pub runs: [OnceLock<Option<crate::draw::runs::RunSignature>>; 4],
}

/// Says `reason` the first time.
fn say_once(reason: &str, record: &Record) {
    let first = SAID
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(reason.to_string());
    if first {
        tracing::warn!(target: "pipelines", %reason, shaders = shaders(record), "a pipeline is not made: its draws are dropped");
    }
}

/// The shaders of `record`, by stage and short hash.
pub(super) fn shaders(record: &Record) -> String {
    record
        .stages()
        .iter()
        .map(|shader| format!("{} {}", shader.stage, shader.short))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A refusal of `record` for `reason`, said the first time.
fn refused(record: &Record, reason: &str) -> Made {
    say_once(reason, record);
    Err(Arc::from(reason))
}

/// Whether the card behind `device` runs mesh shaders.
fn meshes(device: &ID3D12Device) -> bool {
    static MESHES: OnceLock<bool> = OnceLock::new();
    *MESHES.get_or_init(|| {
        let mut data = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
        let size = u32::try_from(size_of_val(&data)).unwrap_or(0);
        let pointer = (&raw mut data).cast::<c_void>();
        unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS7, pointer, size) }
            .is_ok_and(|()| data.MeshShaderTier != D3D12_MESH_SHADER_TIER_NOT_SUPPORTED)
    })
}

/// Whether the card behind `device` filters anisotropically with a point
/// mip filter.
pub(crate) fn anisotropic_point_mip(device: &ID3D12Device) -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        let mut data = D3D12_FEATURE_DATA_D3D12_OPTIONS19::default();
        let size = u32::try_from(size_of_val(&data)).unwrap_or(0);
        let pointer = (&raw mut data).cast::<c_void>();
        unsafe { device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS19, pointer, size) }
            .is_ok_and(|()| data.AnisoFilterWithPointMipSupported.as_bool())
    })
}

/// The run's pipeline library, opened the first time, once the run has a
/// translator.
pub fn library() -> Option<&'static Library> {
    translation::translator()?;
    library::shared()
}

/// Saves the run's library when a pipeline opened it, at most once its
/// interval but at once when `now`; nothing is opened for it.
pub fn save(now: bool) {
    if let Some(library) = library::opened() {
        library.save(now);
    }
}

/// Saves the run's library from a worker while pipelines are still queued,
/// when a pipeline opened it, at most once the interval for such saves.
pub fn save_while_queued() {
    if let Some(library) = library::opened() {
        library.save_while_queued();
    }
}

/// The shapes a record's stages may take.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// One compute shader.
    Compute,
    /// A mesh shader and a pixel shader if there is one.
    Mesh,
    /// A vertex shader and a pixel shader if there is one.
    Vertex,
}

/// A record's first stage and pixel stage, and the shape they take.
type Shaped<'a> = (Shape, &'a Arc<Shader>, Option<&'a Arc<Shader>>);

/// A pipeline's stages' shaders and translations, the first stage first.
type Stages = Vec<(Arc<Shader>, Arc<Translation>)>;

/// The shape of `stages` with the shaders of its first stage and pixel
/// stage; why it is none.
fn shape(stages: &[Arc<Shader>]) -> Result<Shaped<'_>, &'static str> {
    if let [only] = stages
        && only.stage == "compute"
    {
        return Ok((Shape::Compute, only, None));
    }
    if stages
        .iter()
        .any(|shader| !matches!(shader.stage, "vertex" | "pixel" | "mesh"))
    {
        return Err("only vertex, mesh, pixel and compute are translated");
    }
    let find = |stage: &str| stages.iter().find(|shader| shader.stage == stage);
    let pixel = find("pixel");
    match (find("mesh"), find("vertex")) {
        (Some(mesh), _) => Ok((Shape::Mesh, mesh, pixel)),
        (None, Some(vertex)) => Ok((Shape::Vertex, vertex, pixel)),
        (None, None) => Err("no vertex or mesh shader"),
    }
}

/// What a host pipeline is assembled from.
#[derive(Debug)]
struct Assembly<'a> {
    /// The shape its stages take.
    shape: Shape,
    /// Its stages' shaders and translations, the first stage first.
    stages: Stages,
    /// Its stages' PC programs' bytes, in their order.
    codes: Vec<Arc<[u8]>>,
    /// The state of a graphics pipeline.
    state: Option<&'a GraphicsState>,
}

#[cfg(test)]
impl<'a> Assembly<'a> {
    /// The assembly of `stages` of `shape` with `state`, their programs'
    /// bytes read from their translations, none where one is refused, for
    /// tests.
    fn of(shape: Shape, stages: Stages, state: Option<&'a GraphicsState>) -> Self {
        let codes = codes_of(&stages).unwrap_or_default();
        Self {
            shape,
            stages,
            codes,
            state,
        }
    }
}

/// The PC programs' bytes of `stages`, in their order, each made again
/// from the translations on disk on this thread where it left memory.
///
/// # Errors
///
/// Returns why one cannot be made again.
fn codes_of(stages: &Stages) -> Result<Vec<Arc<[u8]>>, Arc<str>> {
    stages
        .iter()
        .map(|(shader, translation)| translation.code(shader))
        .collect()
}

/// The host pipeline of `record`, made on the host device.
///
/// # Errors
///
/// Returns why it has none: left out by choice, stages the host does not
/// make, no device, mesh shaders the card lacks, a stage that does not
/// translate, or the device's refusal.
pub fn make(record: &Record) -> Made {
    if let Some(why) = record.left_out() {
        return Err(Arc::from(format!("never built, by choice: {why}")));
    }
    if super::struck::left_out(&record.key_hex()) {
        return Err(Arc::from(STRUCK));
    }
    let (shape, first, pixel) = match shape(record.stages()) {
        Ok(shape) => shape,
        Err(reason) => return refused(record, reason),
    };
    let Some(host) = crate::host::host() else {
        return refused(record, "no host graphics device");
    };
    if shape == Shape::Mesh && !meshes(host.device()) {
        return refused(record, "a mesh pipeline on a card without mesh shaders");
    }
    let made_with = state_of(record);
    let state = match (shape, made_with.as_deref()) {
        (Shape::Compute, _) => None,
        (_, Some(state)) => Some(state),
        (_, None) => return refused(record, "a graphics pipeline made without its state"),
    };
    let stages = stages_of(record, first, pixel)?;
    let codes = codes_of(&stages).inspect_err(|why| {
        tracing::warn!(target: "pipelines", %why, shaders = shaders(record), "a pipeline's program bytes cannot be made again from the disk: its draws are dropped");
    })?;
    let assembly = Assembly {
        shape,
        stages,
        codes,
        state,
    };
    let assembled = assemble(&assembly, host.device(), host.depth_bounds(), library());
    let wave_size = assembly.stages[0].1.program.finished.wave_size;
    TALLIED[tally_place(shape, wave_size, assembled.is_err())].fetch_add(1, Ordering::Relaxed);
    assembled.map(Arc::new).map_err(|(error, reason)| {
        tracing::warn!(target: "pipelines", %error, shaders = shaders(record), "{reason}: its draws are dropped");
        Arc::from(reason)
    })
}

/// The stages `record` is made of, its first stage `first` and its pixel
/// stage `pixel` where it has one, each with its translation, the pixel
/// stage's for the colour exports of the record's targets: a quad-mask
/// variant's pixel stage in its quad-mask form for the row its first stage
/// writes its position in, or Ravana's mask stage for that row where it
/// has none. A mesh shader whose outputs pass the PC's 32 KiB and its
/// pixel stage take their forms without what the pixel stage never reads
/// (`unread`).
///
/// # Errors
///
/// Returns why a stage has no translation, or that a quad-mask variant's
/// first stage writes no position in a row.
fn stages_of(
    record: &Record,
    first: &Arc<Shader>,
    pixel: Option<&Arc<Shader>>,
) -> Result<Stages, Arc<str>> {
    let first_made = translation::of(first).clone()?;
    let mut stages = vec![(Arc::clone(first), Arc::clone(&first_made))];
    let exports = record.state().map_or_default(exports::of);
    if !record.quad_mask() {
        if let Some(pixel) = pixel {
            stages.push((Arc::clone(pixel), translation::exported_of(pixel, exports)?));
        }
        return Ok(without_unread(stages, (None, exports)));
    }
    let row = quad_mask::position_row(&first_made.code(first)?)
        .ok_or_else(|| Arc::from(NO_POSITION_ROW))?;
    if let Some(pixel) = pixel {
        stages.push((
            Arc::clone(pixel),
            translation::masked_of(pixel, row, exports)?,
        ));
        return Ok(without_unread(stages, (Some(row), exports)));
    }
    let stage = translation::mask_stage(row);
    let made = translation::of(&stage).clone()?;
    stages.push((stage, made));
    Ok(stages)
}

/// `stages`, a mesh shader's and a pixel shader's taking their forms
/// without what the pixel shader never reads where `unread` pairs them, the
/// pixel shader's in the quad-mask form and with the exports `form` gives;
/// as they are otherwise.
fn without_unread(mut stages: Stages, form: (Option<u32>, ColourExports)) -> Stages {
    if let [(mesh, mesh_made), (pixel, pixel_made)] = stages.as_mut_slice()
        && mesh.stage == "mesh"
        && let Some([mesh_left, pixel_left]) =
            super::unread::paired([mesh, pixel], [mesh_made, pixel_made], form)
    {
        *mesh_made = mesh_left;
        *pixel_made = pixel_left;
    }
    stages
}

/// The graphics state `record`'s pipeline is made with: a quad-mask
/// variant's with every sample written, as the quad sample mask takes the
/// place of the pipeline's own; none for a record without one.
fn state_of(record: &Record) -> Option<Cow<'_, GraphicsState>> {
    let state = record.state()?;
    Some(if record.quad_mask() {
        Cow::Owned(GraphicsState {
            sample_mask: u32::MAX,
            ..state.clone()
        })
    } else {
        Cow::Borrowed(state)
    })
}

/// The root signature of `layout` made on `device`, with its serialized
/// bytes; the error and why, when refused.
fn root_signature(
    layout: &Layout,
    device: &ID3D12Device,
) -> Result<(ID3D12RootSignature, Vec<u8>), (String, &'static str)> {
    super::samplers::know(device, layout.samplers.iter().map(|sampler| &sampler.host));
    let bytes = layout
        .serialize()
        .map_err(|error| (error, "a root signature the serializer refuses"))?;
    let root = unsafe { device.CreateRootSignature(0, &bytes) }
        .map_err(|error| (error.message(), "a root signature the device refuses"))?;
    Ok((root, bytes))
}

/// The root signature's layout of `assembly` on `device`.
fn layout_of(assembly: &Assembly<'_>, device: &ID3D12Device) -> Layout {
    let shape = assembly.shape;
    let visibilities = [
        match shape {
            Shape::Compute => Visibility::All,
            Shape::Mesh => Visibility::Mesh,
            Shape::Vertex => Visibility::Vertex,
        },
        Visibility::Pixel,
    ];
    let programs: Vec<(Visibility, &HostProgram)> = visibilities
        .iter()
        .zip(&assembly.stages)
        .map(|(&visibility, (_, translation))| (visibility, &translation.program))
        .collect();
    root::layout(
        &programs,
        shape != Shape::Compute,
        root::direct(),
        anisotropic_point_mip(device),
    )
}

/// The places in the driver's table of `layout`'s static samplers, where
/// the list places them alike in every process; none without samplers or
/// where it does not.
fn sampler_places(layout: &Layout) -> Option<Vec<u32>> {
    if !layout.has_samplers() {
        return None;
    }
    super::samplers::primed_places(layout.samplers.iter().map(|sampler| &sampler.host))
}

/// Whether a pipeline whose static samplers hold `places` in the driver's
/// table, none where the list does not place them alike in every process,
/// goes around the library, as `RAVANA_LIBRARY_STATIC_SAMPLERS` says.
fn around_library(places: Option<&[u32]>) -> bool {
    match LIBRARY_SAMPLERS.get() {
        Some("1") => false,
        Some("0") => true,
        _ => places.is_none(),
    }
}

/// The serialized root signature `root` as a pipeline's name takes it:
/// followed by `places`, its static samplers' places in the driver's
/// table, which a pipeline built holds, so a pipeline kept is found again
/// only where they match; as it is without.
fn named_root(root: &[u8], places: Option<&[u32]>) -> Vec<u8> {
    let mut named = root.to_vec();
    if let Some(places) = places {
        named.extend(b"static sampler places");
        for place in places {
            named.extend(place.to_le_bytes());
        }
    }
    named
}

/// The host pipeline's own hash for `assembly`, as [`assemble`] names it on
/// `device`, a card that tests depth bounds when `depth_bounds`, with no
/// pipeline made: the kind, root signature, programs and state; why there
/// is none when the root signature does not serialize. A pipeline whose
/// stage completing rectangles the device refuses is named without it
/// when made, so its hash then differs.
fn assembly_key(
    assembly: &Assembly<'_>,
    device: &ID3D12Device,
    depth_bounds: bool,
) -> Result<String, &'static str> {
    let layout = layout_of(assembly, device);
    let root = named_root(
        &layout
            .serialize()
            .map_err(|_| "a root signature the serializer refuses")?,
        sampler_places(&layout).as_deref(),
    );
    let first = &assembly.codes[0][..];
    let pixel = assembly.codes.get(1).map(|code| &code[..]);
    let Some(state) = assembly.state else {
        return Ok(library::name("compute", &root, &[first], &[]));
    };
    let state = streamed(state, depth_bounds);
    let mut bytes = Vec::new();
    state.canonical(&mut bytes);
    let code: Vec<&[u8]> = [Some(first), pixel].into_iter().flatten().collect();
    if assembly.shape == Shape::Mesh {
        return Ok(library::name("mesh triangles", &root, &code, &bytes));
    }
    if state.topology == RECTANGLES
        && let Some(geometry) = geometry_stage(first, pixel)
    {
        let code: Vec<&[u8]> = [Some(first), pixel, Some(geometry.as_slice())]
            .into_iter()
            .flatten()
            .collect();
        return Ok(library::name("graphics rectangles", &root, &code, &bytes));
    }
    Ok(library::name("graphics", &root, &code, &bytes))
}

/// The host pipeline's own hash for `record`, as making it names it, with
/// no pipeline made, for marks a change to other programs leaves standing,
/// and the bytes of the programs it is made of, which say how long the
/// driver will take over it: its translations come from the cache or are
/// made now.
///
/// # Errors
///
/// Returns why it has none, as [`make`] would.
pub fn host_key(record: &Record) -> Result<(String, usize), Arc<str>> {
    if let Some(why) = record.left_out() {
        return Err(Arc::from(format!("never built, by choice: {why}")));
    }
    let (shape, first, pixel) = shape(record.stages()).map_err(Arc::from)?;
    let Some(host) = crate::host::host() else {
        return Err(Arc::from("no host graphics device"));
    };
    let made_with = state_of(record);
    let state = match (shape, made_with.as_deref()) {
        (Shape::Compute, _) => None,
        (_, Some(state)) => Some(state),
        (_, None) => return Err(Arc::from("a graphics pipeline made without its state")),
    };
    let stages = stages_of(record, first, pixel)?;
    let codes = codes_of(&stages)?;
    let assembly = Assembly {
        shape,
        stages,
        codes,
        state,
    };
    let bytes = assembly.codes.iter().map(|code| code.len()).sum();
    assembly_key(&assembly, host.device(), host.depth_bounds())
        .map(|key| (key, bytes))
        .map_err(Arc::from)
}

/// The host pipeline `assembly` makes on `device`, a card that tests depth
/// bounds when `depth_bounds`, through `library` when given; the error and
/// why, when the device refuses it.
fn assemble(
    assembly: &Assembly<'_>,
    device: &ID3D12Device,
    depth_bounds: bool,
    library: Option<&Library>,
) -> Result<HostPipeline, (String, &'static str)> {
    let shape = assembly.shape;
    let layout = layout_of(assembly, device);
    let (root, root_bytes) = root_signature(&layout, device)?;
    let device: ID3D12Device2 = device
        .cast()
        .map_err(|error| (error.message(), "a device without pipeline streams"))?;
    let places = sampler_places(&layout);
    let named = named_root(&root_bytes, places.as_deref());
    let parts = Parts {
        device: &device,
        library,
        root: &root,
        root_bytes: &named,
    };
    let samplers = layout.has_samplers() && around_library(places.as_deref());
    let first = &assembly.codes[0][..];
    let pixel = assembly.codes.get(1).map(|code| &code[..]);
    let (pipeline, rectangles, state, key) = library::marked(samplers, || match assembly.state {
        None => parts
            .compute(first)
            .map(|(pipeline, key)| (pipeline, false, None, key)),
        Some(state) => {
            let state = streamed(state, depth_bounds);
            parts
                .graphics(shape == Shape::Mesh, first, pixel, &state)
                .map(|(pipeline, rectangles, key)| (pipeline, rectangles, Some(state), key))
        }
    })
    .map_err(|error| (error.message(), "a pipeline the device refuses"))?;
    let name = assembly
        .stages
        .iter()
        .map(|(shader, _)| format!("{} {}", shader.stage, shader.short))
        .collect::<Vec<_>>()
        .join(", ");
    let _ = unsafe { pipeline.SetName(&HSTRING::from(name.as_str())) };
    let shorts: Vec<&str> = assembly
        .stages
        .iter()
        .map(|(shader, _)| shader.short.as_str())
        .collect();
    let composite = crate::upscale::hudless::composite(&shorts);
    let movie = crate::draw::canvas::movie(&shorts);
    let inputs = state.as_ref().map_or_else(Vec::new, inputs);
    let vertex_slots = inputs
        .iter()
        .fold(0_u32, |mask, input| mask | 1 << input.slot.min(LAST_SLOT));
    Ok(HostPipeline {
        compute: shape == Shape::Compute,
        mesh: shape == Shape::Mesh,
        pipeline,
        root,
        stages: assembly
            .stages
            .iter()
            .zip(layout.stages)
            .map(|((shader, translation), roots)| StageBinding {
                shader: Arc::clone(shader),
                plan: TablePlan::of(&translation.resources, &translation.program.views)
                    .given(&translation.program.listed)
                    .lists_read(translation.program.list_reads.as_deref())
                    .records(&translation.program.record_reads)
                    .images(&translation.program.image_reads),
                translation: Arc::clone(translation),
                roots,
            })
            .collect(),
        vertex_slots,
        inputs,
        rectangles,
        composite,
        movie,
        name,
        key,
        summary: state.as_ref().map_or_else(String::new, summary),
        folded: OnceLock::new(),
        runs: Default::default(),
    })
}

/// `state` as the stream takes it: blending adjusted for integer targets,
/// the depth, stencil and depth bounds tests off without a depth format,
/// and a depth bounds test the card lacks dropped, said the first few
/// times.
fn streamed(state: &GraphicsState, depth_bounds: bool) -> GraphicsState {
    let mut streamed = state.clone();
    streamed.blend = adjusted_blend(&state.blend, &state.targets, state.target_count);
    if state.depth_format == 0 {
        streamed.depth.DepthEnable = BOOL(0);
        streamed.depth.StencilEnable = BOOL(0);
        streamed.depth.DepthBoundsTestEnable = BOOL(0);
    }
    if state.depth_bounds() && !depth_bounds {
        streamed.depth.DepthBoundsTestEnable = BOOL(0);
        if DEPTH_BOUNDS_DROPPED.fetch_add(1, Ordering::Relaxed) < DEPTH_BOUNDS_SAID {
            tracing::warn!(target: "pipelines", "the card tests no depth bounds: a pipeline's draws pass at every depth");
        }
    }
    streamed
}

/// `blend` with blending off on every integer target among the first
/// `count` of `targets`, when one of them would blend: independent blend
/// turned on, target 0's description copied to all eight first where it
/// was off; else `blend` as it is.
pub fn adjusted_blend(
    blend: &D3D12_BLEND_DESC,
    targets: &[u32; 8],
    count: u32,
) -> D3D12_BLEND_DESC {
    let count = usize::try_from(count.min(8)).unwrap_or(8);
    let independent = blend.IndependentBlendEnable.as_bool();
    let blends = |index: usize| {
        let target = if independent { index } else { 0 };
        blend.RenderTarget[target].BlendEnable.as_bool()
    };
    let integer = |index: usize| INTEGER_FORMATS.contains(&targets[index]);
    if !(0..count).any(|index| integer(index) && blends(index)) {
        return *blend;
    }
    let mut adjusted = *blend;
    if !independent {
        adjusted.IndependentBlendEnable = BOOL(1);
        adjusted.RenderTarget = [blend.RenderTarget[0]; 8];
    }
    for index in (0..count).filter(|&index| integer(index)) {
        adjusted.RenderTarget[index].BlendEnable = BOOL(0);
    }
    adjusted
}

/// The inputs of `state` with their byte offsets worked out: an explicit
/// offset as given; an appended one at its slot's running end rounded up
/// to the smaller of 4 and its size (at least 1), saturating; each running
/// end then past the element.
pub fn inputs(state: &GraphicsState) -> Vec<Input> {
    let mut ends = [0_u32; LAST_SLOT as usize + 1];
    state
        .inputs
        .iter()
        .map(|input| {
            let size = element(input.format)
                .and_then(|(bytes, _)| u32::try_from(bytes).ok())
                .unwrap_or(0);
            let end = &mut ends[usize::try_from(input.slot.min(LAST_SLOT)).unwrap_or(0)];
            let offset = if input.offset == APPEND {
                let step = size.clamp(1, 4);
                end.checked_next_multiple_of(step).unwrap_or(u32::MAX)
            } else {
                input.offset
            };
            *end = offset.saturating_add(size);
            Input {
                slot: input.slot,
                offset,
                format: input.format,
                per_instance: input.per_instance(),
                step_rate: input.step_rate,
            }
        })
        .collect()
}

/// The depth, stencil, cull and blend state of `state` in one line.
fn summary(state: &GraphicsState) -> String {
    let depth = &state.depth;
    let tested = if depth.DepthEnable.as_bool() {
        format!(
            "depth {}{}",
            depth.DepthFunc.0,
            if depth.DepthWriteMask.0 == 0 {
                ""
            } else {
                " write"
            }
        )
    } else {
        String::from("no depth")
    };
    let stencil = if depth.StencilEnable.as_bool() {
        ", stencil"
    } else {
        ""
    };
    let blended = (0..usize::try_from(state.target_count.min(8)).unwrap_or(0))
        .filter(|&index| state.blend.RenderTarget[index].BlendEnable.as_bool())
        .count();
    format!(
        "{tested}{stencil}, cull {}, {blended} of {} targets blend",
        state.rasterizer.CullMode.0, state.target_count
    )
}

/// The description of `code` as a shader.
const fn bytecode(code: &[u8]) -> D3D12_SHADER_BYTECODE {
    D3D12_SHADER_BYTECODE {
        pShaderBytecode: code.as_ptr().cast(),
        BytecodeLength: code.len(),
    }
}

/// A pipeline state stream being written: each part a type, then its
/// value at the value's alignment, the part padded to eight bytes.
#[derive(Debug, Default)]
struct Stream {
    /// The parts, in words so the stream starts eight-byte aligned.
    words: Vec<u64>,
    /// Bytes written.
    len: usize,
    /// The input layouts its parts point into.
    layouts: Vec<Vec<D3D12_INPUT_ELEMENT_DESC>>,
}

impl Stream {
    /// Appends part `kind` holding `value`.
    fn push<T: Copy>(&mut self, kind: D3D12_PIPELINE_STATE_SUBOBJECT_TYPE, value: T) {
        let start = self.len.next_multiple_of(8);
        let at = (start + 4).next_multiple_of(align_of::<T>().max(4));
        let end = (at + size_of::<T>()).next_multiple_of(8);
        self.words.resize(end / 8, 0);
        let bytes = self.words.as_mut_ptr().cast::<u8>();
        unsafe {
            bytes
                .wrapping_add(start)
                .cast::<i32>()
                .write_unaligned(kind.0);
        }
        unsafe { bytes.wrapping_add(at).cast::<T>().write_unaligned(value) };
        self.len = end;
    }

    /// The stream's description; valid while the stream lives unchanged.
    fn desc(&mut self) -> D3D12_PIPELINE_STATE_STREAM_DESC {
        D3D12_PIPELINE_STATE_STREAM_DESC {
            SizeInBytes: self.len,
            pPipelineStateSubobjectStream: self.words.as_mut_ptr().cast(),
        }
    }
}

/// What making one pipeline shares.
struct Parts<'a> {
    /// The device.
    device: &'a ID3D12Device2,
    /// The run's library, if it has one.
    library: Option<&'a Library>,
    /// The root signature.
    root: &'a ID3D12RootSignature,
    /// The root signature's serialized bytes.
    root_bytes: &'a [u8],
}

impl Parts<'_> {
    /// The pipeline `name` of `stream`, through the library when there is
    /// one.
    fn load_or_make(
        &self,
        name: &str,
        stream: &mut Stream,
    ) -> windows::core::Result<ID3D12PipelineState> {
        let desc = stream.desc();
        match self.library {
            Some(library) => library.load_or_make(self.device, name, &desc),
            None => unsafe { self.device.CreatePipelineState(&raw const desc) },
        }
    }

    /// The compute pipeline of the PC program `code`, with the name it is
    /// kept under.
    fn compute(&self, code: &[u8]) -> windows::core::Result<(ID3D12PipelineState, String)> {
        let mut stream = Stream::default();
        stream.push(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,
            self.root.as_raw().cast_const(),
        );
        stream.push(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_CS, bytecode(code));
        let name = library::name("compute", self.root_bytes, &[code], &[]);
        self.load_or_make(&name, &mut stream)
            .map(|made| (made, name))
    }

    /// The graphics pipeline of the PC programs `first`, a mesh program
    /// when `mesh`, and `pixel`, with `state`; whether a geometry stage
    /// completes its rectangles; and the name it is kept under.
    fn graphics(
        &self,
        mesh: bool,
        first: &[u8],
        pixel: Option<&[u8]>,
        state: &GraphicsState,
    ) -> windows::core::Result<(ID3D12PipelineState, bool, String)> {
        let mut state_bytes = Vec::new();
        state.canonical(&mut state_bytes);
        if mesh {
            let mut stream = self.stream(state, (first, None, pixel), true);
            let code: Vec<&[u8]> = [Some(first), pixel].into_iter().flatten().collect();
            let name = library::name("mesh triangles", self.root_bytes, &code, &state_bytes);
            return self
                .load_or_make(&name, &mut stream)
                .map(|made| (made, false, name));
        }
        let geometry = (state.topology == RECTANGLES)
            .then(|| geometry_stage(first, pixel))
            .flatten();
        if let Some(geometry) = &geometry {
            let mut stream = self.stream(state, (first, Some(geometry), pixel), false);
            let code: Vec<&[u8]> = [Some(first), pixel, Some(geometry.as_slice())]
                .into_iter()
                .flatten()
                .collect();
            let name = library::name("graphics rectangles", self.root_bytes, &code, &state_bytes);
            match self.load_or_make(&name, &mut stream) {
                Ok(made) => return Ok((made, true, name)),
                Err(error) => {
                    tracing::warn!(target: "pipelines", %error, "a pipeline with the stage completing rectangles is refused: it is made without it");
                }
            }
        }
        let mut stream = self.stream(state, (first, None, pixel), false);
        let code: Vec<&[u8]> = [Some(first), pixel].into_iter().flatten().collect();
        let name = library::name("graphics", self.root_bytes, &code, &state_bytes);
        self.load_or_make(&name, &mut stream)
            .map(|made| (made, false, name))
    }

    /// The stream of a graphics pipeline of the programs `first`,
    /// `geometry` and `pixel` with `state`, `first` a mesh program when
    /// `mesh`: a mesh stream names triangles and no input layout.
    fn stream(
        &self,
        state: &GraphicsState,
        (first, geometry, pixel): (&[u8], Option<&Vec<u8>>, Option<&[u8]>),
        mesh: bool,
    ) -> Stream {
        let mut stream = Stream::default();
        stream.push(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,
            self.root.as_raw().cast_const(),
        );
        let first_type = if mesh {
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS
        } else {
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS
        };
        stream.push(first_type, bytecode(first));
        if let Some(geometry) = geometry {
            stream.push(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_GS, bytecode(geometry));
        }
        if let Some(pixel) = pixel {
            stream.push(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, bytecode(pixel));
        }
        stream.push(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, state.blend);
        stream.push(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK,
            state.sample_mask,
        );
        stream.push(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
            state.rasterizer,
        );
        stream.push(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1,
            state.depth,
        );
        let topology = if mesh || matches!(state.topology, RECTANGLES | QUADS) {
            TRIANGLES
        } else {
            state.topology
        };
        if !mesh {
            let layout = state.input_layout();
            stream.push(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_INPUT_LAYOUT,
                D3D12_INPUT_LAYOUT_DESC {
                    pInputElementDescs: layout.as_ptr(),
                    NumElements: u32::try_from(layout.len()).unwrap_or(0),
                },
            );
            stream.push(
                D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_IB_STRIP_CUT_VALUE,
                D3D12_INDEX_BUFFER_STRIP_CUT_VALUE(state.strip_cut.cast_signed()),
            );
            stream.layouts.push(layout);
        }
        stream.push(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
            D3D12_PRIMITIVE_TOPOLOGY_TYPE(topology.cast_signed()),
        );
        stream.push(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
            state.target_formats(),
        );
        stream.push(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT,
            DXGI_FORMAT(state.depth_format.cast_signed()),
        );
        stream.push(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC,
            DXGI_SAMPLE_DESC {
                Count: state.samples.0.max(1),
                Quality: state.samples.1,
            },
        );
        stream
    }
}

/// The translator's geometry stage completing the rectangles of the
/// vertex program `vertex` before `pixel`, signed for the card; none,
/// said, where the translator refuses it.
fn geometry_stage(vertex: &[u8], pixel: Option<&[u8]>) -> Option<Vec<u8>> {
    let passes = translation::translator()?
        .options()
        .switches
        .optimisation
        .passes();
    match rectangle_stage(vertex, pixel, passes) {
        Ok(finished) => Some(finished.container),
        Err(error) => {
            tracing::warn!(target: "pipelines", %error, "no stage completes a pipeline's rectangles: it is made without one");
            None
        }
    }
}

#[cfg(test)]
pub(crate) mod card_tests;

#[cfg(test)]
mod tests {
    use std::ffi::CString;

    use windows::Win32::Graphics::Direct3D12::{D3D12_BLEND_DESC, D3D12_BLEND_SRC_ALPHA};
    use windows::core::BOOL;

    use super::{adjusted_blend, around_library, inputs, named_root, shape, state_of, tally_place};
    use crate::pipeline::intern;
    use crate::pipeline::record::Record;
    use crate::pipeline::state::{GraphicsState, InputElement};

    /// A state whose inputs are appended elements of `formats`, then one
    /// at `explicit` of the last format when given.
    fn appended(formats: &[u32]) -> GraphicsState {
        GraphicsState {
            inputs: formats
                .iter()
                .map(|&format| InputElement {
                    name: CString::default(),
                    index: 0,
                    format,
                    slot: 0,
                    offset: u32::MAX,
                    class: 0,
                    step_rate: 0,
                })
                .collect(),
            ..GraphicsState::default()
        }
    }

    /// The offsets of the inputs of `state`.
    fn offsets(state: &GraphicsState) -> Vec<u32> {
        inputs(state).iter().map(|input| input.offset).collect()
    }

    /// A made compute pipeline counts by the lanes its program asks for, 64,
    /// 32 or none, a made graphics pipeline as graphics whatever it asks,
    /// and any refused pipeline as refused.
    #[test]
    fn pipelines_are_tallied() {
        use super::Shape::{Compute, Mesh, Vertex};
        assert_eq!(tally_place(Compute, Some(64), false), 0);
        assert_eq!(tally_place(Compute, Some(32), false), 1);
        assert_eq!(tally_place(Compute, None, false), 2);
        assert_eq!(tally_place(Mesh, None, false), 3);
        assert_eq!(tally_place(Vertex, Some(64), false), 3);
        assert_eq!(tally_place(Compute, Some(64), true), 4);
        assert_eq!(tally_place(Vertex, None, true), 4);
    }

    /// Spec 09 case 13: appended elements start at the running end rounded
    /// up to the smaller of 4 and their size; an explicit offset near
    /// 4 GiB followed by an appended one does not overflow.
    #[test]
    fn appends_inputs() {
        assert_eq!(offsets(&appended(&[49, 16])), [0, 4]);
        assert_eq!(offsets(&appended(&[61, 54, 61])), [0, 2, 4]);
        assert_eq!(offsets(&appended(&[28, 16, 6])), [0, 4, 12]);
        let mut near = appended(&[28, 28]);
        near.inputs[0].offset = u32::MAX - 2;
        assert_eq!(offsets(&near), [u32::MAX - 2, u32::MAX]);
        let mut slots = appended(&[28, 28]);
        slots.inputs[1].slot = 40;
        let made = inputs(&slots);
        assert_eq!((made[1].slot, made[1].offset), (40, 0));
    }

    /// Spec 09 case 14: with an integer target blending, independent
    /// blend comes on and only the integer target stops blending, its
    /// other fields kept; blend states without one are left as they are.
    #[test]
    fn integer_targets_do_not_blend() {
        let mut blend = D3D12_BLEND_DESC::default();
        blend.RenderTarget[0].BlendEnable = BOOL(1);
        blend.RenderTarget[0].SrcBlend = D3D12_BLEND_SRC_ALPHA;
        blend.RenderTarget[0].RenderTargetWriteMask = 0xF;
        let targets = [28, 10, 62, 0, 0, 0, 0, 0];
        for independent in [false, true] {
            let mut given = blend;
            if independent {
                given.IndependentBlendEnable = BOOL(1);
                given.RenderTarget = [blend.RenderTarget[0]; 8];
            }
            let adjusted = adjusted_blend(&given, &targets, 3);
            assert!(adjusted.IndependentBlendEnable.as_bool());
            assert!(adjusted.RenderTarget[0].BlendEnable.as_bool());
            assert!(adjusted.RenderTarget[1].BlendEnable.as_bool());
            assert!(!adjusted.RenderTarget[2].BlendEnable.as_bool());
            assert_eq!(adjusted.RenderTarget[2].SrcBlend, D3D12_BLEND_SRC_ALPHA);
            assert_eq!(adjusted.RenderTarget[2].RenderTargetWriteMask, 0xF);
        }
        let float = [28, 10, 0, 0, 0, 0, 0, 0];
        assert_eq!(adjusted_blend(&blend, &float, 2), blend);
        let past = [28, 10, 62, 0, 0, 0, 0, 0];
        assert_eq!(adjusted_blend(&blend, &past, 2), blend);
    }

    /// Spec 09 3.9 step 2 and 3: one compute shader is a compute pipeline;
    /// a mesh shader leads a graphics one before a vertex shader; no
    /// shader, or a stage not translated, is refused.
    #[test]
    fn shapes() {
        let compute = intern("compute", &[0xF1; 24]);
        let vertex = intern("vertex", &[0xF2; 24]);
        let pixel = intern("pixel", &[0xF3; 24]);
        let mesh = intern("mesh", &[0xF4; 24]);
        let hull = intern("hull", &[0xF5; 24]);
        assert!(
            shape(std::slice::from_ref(&compute))
                .is_ok_and(|(shape, _, pixel)| shape == super::Shape::Compute && pixel.is_none())
        );
        assert!(
            shape(&[vertex.clone(), pixel.clone()]).is_ok_and(|(shape, first, pixel)| {
                shape == super::Shape::Vertex && first.stage == "vertex" && pixel.is_some()
            })
        );
        assert!(
            shape(&[mesh, pixel.clone()]).is_ok_and(|(shape, _, _)| shape == super::Shape::Mesh)
        );
        assert_eq!(shape(&[]).err(), Some("no vertex or mesh shader"));
        assert_eq!(
            shape(std::slice::from_ref(&pixel)).err(),
            Some("no vertex or mesh shader")
        );
        assert_eq!(
            shape(&[vertex, hull, pixel]).err(),
            Some("only vertex, mesh, pixel and compute are translated")
        );
        assert!(shape(&[compute.clone(), compute]).is_err());
    }

    /// A root signature without static samplers is named as it is; with
    /// their places, the places follow it, so other places name another
    /// pipeline.
    #[test]
    fn sampler_places_name_their_pipelines() {
        let root = [1_u8, 2, 3];
        assert_eq!(named_root(&root, None), root);
        let placed = named_root(&root, Some(&[4, 0]));
        assert!(placed.starts_with(&root));
        assert!(placed.ends_with(&[4, 0, 0, 0, 0, 0, 0, 0]));
        assert_ne!(placed, named_root(&root, Some(&[0, 4])));
    }

    /// By default a pipeline whose samplers the list places alike in every
    /// process goes through the library and one it does not goes around.
    #[test]
    fn placed_samplers_go_through_the_library() {
        assert!(!around_library(Some(&[0, 1])));
        assert!(around_library(None));
    }

    /// A quad-mask variant's state writes every sample, as the quad sample
    /// mask takes the pipeline's own mask's place, the rest kept; the plain
    /// record keeps its own; a record without a state has none.
    #[test]
    fn variants_write_every_sample() {
        let state = GraphicsState {
            sample_mask: 0b0101,
            topology: 3,
            ..GraphicsState::default()
        };
        let record = Record::new(vec![intern("vertex", &[0xE1; 24])], Some(state.clone()));
        assert_eq!(state_of(&record).as_deref(), Some(&state));
        let masked = state_of(record.masked()).unwrap().into_owned();
        assert_eq!(masked.sample_mask, u32::MAX);
        let restored = GraphicsState {
            sample_mask: state.sample_mask,
            ..masked
        };
        assert_eq!(restored, state);
        assert!(state_of(&Record::new(Vec::new(), None)).is_none());
    }
}
