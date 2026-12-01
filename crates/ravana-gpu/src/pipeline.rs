//! Root signatures, pipeline states, query heaps and command signatures.
//! A pipeline state the game makes, by whichever method, stands for one of
//! Ravana's pipelines: equal descriptions share one, which workers build
//! off the game's threads while the call returns at once. The 32 bytes
//! after the header that the game's state flush copies into a list stay
//! zero; the pipeline follows them.

mod cache;
mod derive;
mod describe;
mod history;
mod keep;
mod library;
mod make;
#[cfg(test)]
mod pack_build;
mod played;
mod program;
mod pso;
mod recipe;
#[cfg(test)]
pub(crate) mod rect_tests;
mod root;
mod state;
mod stored;
mod warm;
mod why;
mod workers;

use std::ffi::c_void;
use std::sync::{Arc, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_SIGNATURE_DESC, D3D12_INDIRECT_ARGUMENT_DESC, D3D12_INDIRECT_ARGUMENT_TYPE,
    D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE, ID3D12CommandSignature, ID3D12PipelineState,
    ID3D12QueryHeap, ID3D12RootSignature,
};
use windows::core::{GUID, Interface};

use crate::object::{
    E_INVALIDARG, E_NOTIMPL, Kind, Object, PAGEABLE, SLOTS, Table, add_ref, hand_over, kind,
    missing_slots, query, release, table,
};

pub(crate) use self::describe::Kind as PipelineKind;
use self::describe::{Description, Method};
pub(crate) use self::make::{Pipeline, next_frame, take_frame_wait};
use self::program::Source;
pub(crate) use self::recipe::{RootInputs, SPILL_DWORDS, StageInfo};
pub(crate) use self::root::{ConsoleRoot, ORDERED, roots};
pub(crate) use self::state::Topology;
pub(crate) use self::warm::run as warm;
use self::why::Why;
pub(crate) use self::workers::built;

/// The root signature's method table.
static ROOT_TABLE: Table = Table(table(
    missing_slots!(kind::ROOT_SIGNATURE),
    query::<RootSignatureState> as *const (),
    add_ref::<RootSignatureState> as *const (),
    release::<RootSignatureState> as *const (),
));

/// The pipeline's method table.
static PIPELINE_TABLE: Table = Table({
    let mut slots: [*const (); SLOTS] = table(
        missing_slots!(kind::PIPELINE),
        query::<PipelineState> as *const (),
        add_ref::<PipelineState> as *const (),
        release::<PipelineState> as *const (),
    );
    slots[11] = information as *const ();
    slots
});

/// The query heap's method table.
static QUERY_TABLE: Table = Table(table(
    missing_slots!(kind::QUERY_HEAP),
    query::<QueryHeapState> as *const (),
    add_ref::<QueryHeapState> as *const (),
    release::<QueryHeapState> as *const (),
));

/// The command signature's method table.
static SIGNATURE_TABLE: Table = Table(table(
    missing_slots!(kind::COMMAND_SIGNATURE),
    query::<CommandSignatureState> as *const (),
    add_ref::<CommandSignatureState> as *const (),
    release::<CommandSignatureState> as *const (),
));

/// A root signature: its serialized form, and how it lays out a list's
/// root arguments.
#[derive(Debug)]
pub(crate) struct RootSignatureState {
    /// The serialized root signature.
    #[expect(dead_code, reason = "kept as the game gave it")]
    blob: Vec<u8>,
    /// The layout of its root arguments, when the blob is Ravana's record.
    root: Option<ConsoleRoot>,
}

impl Kind for RootSignatureState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        ID3D12RootSignature::IID,
    ];
}

/// A pipeline state.
#[repr(C)]
#[derive(Debug)]
pub(crate) struct PipelineState {
    /// The 32 bytes the game copies into a list, at offset 0x10.
    packet: [u32; 8],
    /// The pipeline it stands for, at offset 0x30.
    pipeline: Arc<Pipeline>,
}

impl Kind for PipelineState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        PAGEABLE[3],
        ID3D12PipelineState::IID,
    ];
}

/// A query heap.
#[derive(Debug)]
pub(crate) struct QueryHeapState {
    /// Query type, count and node mask.
    desc: [u32; 3],
    /// The PC's query heap, made the first time a list uses it; `None`
    /// inside when the PC refused it.
    host: OnceLock<Option<ID3D12QueryHeap>>,
}

impl Kind for QueryHeapState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        PAGEABLE[3],
        ID3D12QueryHeap::IID,
    ];
}

/// A command signature.
#[derive(Debug)]
pub(crate) struct CommandSignatureState {
    /// Bytes per indirect command.
    stride: u32,
    /// What each command does, when it is one draw, dispatch or mesh
    /// dispatch and nothing else: the PC's argument type.
    kind: Option<u32>,
    /// The PC's command signature, made the first time a list uses it;
    /// `None` inside when the PC refused it.
    host: OnceLock<Option<ID3D12CommandSignature>>,
}

/// Argument types of indirect commands the PC runs as they are: draws,
/// indexed draws, dispatches and mesh dispatches.
const INDIRECT_KINDS: [u32; 4] = [0, 1, 2, 10];

/// The console's single-pass dispatch, which runs as a PC dispatch.
const SINGLE_PASS_DISPATCH: u32 = 105;

/// The PC argument type of indirect mesh dispatches.
pub(crate) const DISPATCH_MESH: u32 = 10;

/// Bytes of one indirect mesh dispatch's arguments.
const MESH_ARGUMENTS: u32 = 12;

/// The PC's command signature of commands of one argument of PC type
/// `kind`, `stride` bytes apart; `None` when the PC refuses it, which is
/// logged.
fn pc_signature(kind: u32, stride: u32) -> Option<ID3D12CommandSignature> {
    let device = crate::host::host()?.device();
    let argument = D3D12_INDIRECT_ARGUMENT_DESC {
        Type: D3D12_INDIRECT_ARGUMENT_TYPE(kind.cast_signed()),
        ..Default::default()
    };
    let desc = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: stride,
        NumArgumentDescs: 1,
        pArgumentDescs: &raw const argument,
        NodeMask: 0,
    };
    let mut made: Option<ID3D12CommandSignature> = None;
    unsafe { device.CreateCommandSignature(&raw const desc, None, &raw mut made) }
        .inspect_err(|error| {
            tracing::warn!(target: "d3d12", %error, kind, stride, "no PC command signature");
        })
        .ok()?;
    made
}

/// The PC's command signature behind the game's command signature
/// `object`, made the first time, with what its commands do (draw 0,
/// indexed draw 1, dispatch 2, mesh dispatch 10) and the bytes between
/// them. `None` for signatures that change root arguments, which contexts
/// made on the CPU cannot follow, and when the PC refuses it.
///
/// # Safety
///
/// `object` is null or a command signature Ravana made.
pub(crate) unsafe fn command_signature_of(
    object: *const c_void,
) -> Option<(ID3D12CommandSignature, u32, u32)> {
    if object.is_null() {
        return None;
    }
    let signature = unsafe { Object::<CommandSignatureState>::get(object) };
    let kind = signature.kind?;
    let host = signature
        .host
        .get_or_init(|| pc_signature(kind, signature.stride))
        .clone()?;
    Some((host, kind, signature.stride))
}

/// The PC's command signature of single indirect mesh dispatches, as
/// `DispatchMeshX` takes its group counts from memory; made the first
/// time.
pub(crate) fn mesh_signature() -> Option<ID3D12CommandSignature> {
    static MESH: OnceLock<Option<ID3D12CommandSignature>> = OnceLock::new();
    MESH.get_or_init(|| pc_signature(DISPATCH_MESH, MESH_ARGUMENTS))
        .clone()
}

impl Kind for CommandSignatureState {
    const IIDS: &'static [GUID] = &[
        PAGEABLE[0],
        PAGEABLE[1],
        PAGEABLE[2],
        PAGEABLE[3],
        ID3D12CommandSignature::IID,
    ];
}

/// Starts what pipelines need before the game makes any: indexing the
/// game's shader containers.
pub(crate) fn prepare() {
    library::start();
    workers::start();
    let _ = std::thread::Builder::new()
        .name(String::from("ravana pipeline history"))
        .spawn(|| {
            let _ = history::WAITED.earlier_keys();
            let _ = history::USED.earlier_keys();
        });
}

/// The pipeline the game's pipeline state `object` stands for.
///
/// # Safety
///
/// `object` is null or a pipeline state Ravana made.
pub(crate) unsafe fn pipeline_of<'a>(object: *const c_void) -> Option<&'a Arc<Pipeline>> {
    (!object.is_null()).then(|| &unsafe { Object::<PipelineState>::get(object) }.pipeline)
}

/// How the game's root signature `object` lays out a list's root
/// arguments; `None` for one Ravana did not serialize.
///
/// # Safety
///
/// `object` is null or a root signature Ravana made.
pub(crate) unsafe fn console_root_of<'a>(object: *const c_void) -> Option<&'a ConsoleRoot> {
    if object.is_null() {
        return None;
    }
    unsafe { Object::<RootSignatureState>::get(object) }
        .root
        .as_ref()
}

/// `CreateRootSignature(nodes, blob, size, iid, out)`.
///
/// # Safety
///
/// `blob` is null or `size` readable bytes; `out` is null or room for a
/// pointer.
pub(crate) unsafe extern "system" fn create_root_signature(
    _device: *mut c_void,
    _nodes: u32,
    blob: *const u8,
    size: usize,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if blob.is_null() || size == 0 {
        return E_INVALIDARG;
    }
    let blob = unsafe { std::slice::from_raw_parts(blob, size) }.to_vec();
    let root = ConsoleRoot::parse(&blob);
    if root.is_none() {
        tracing::debug!(target: "pipelines", bytes = blob.len(), "a root signature Ravana did not serialize");
    }
    let object = Object::create(&ROOT_TABLE, RootSignatureState { blob, root });
    unsafe { hand_over::<RootSignatureState>(object, iid, out) }
}

/// Whether the console's ray-tracing structure builder runs: only with
/// `RAVANA_RT_BUILDER=1`. Its stages hung this card's GPU on the way into
/// the world, and they feed each other through memory, so they run all or
/// none; with it off the game's rays find the structures the game ships
/// and none it builds while it plays. Logged the first time a stage is
/// held back. Tests run every program that reads a spilled table, as they
/// test that reading itself.
pub(crate) fn builder_runs() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    static SAID: std::sync::Once = std::sync::Once::new();
    if cfg!(test) {
        return true;
    }
    let on = *ON.get_or_init(|| std::env::var("RAVANA_RT_BUILDER").as_deref() == Ok("1"));
    if !on {
        SAID.call_once(|| {
            tracing::info!(
                target: "pipelines",
                "the console's ray-tracing structure builder stays off; set RAVANA_RT_BUILDER=1 to run it"
            );
        });
    }
    on
}

/// The parts of program names or digests the comma-separated list in
/// environment variable `variable` holds, lowercased.
fn listed(variable: &str) -> Vec<String> {
    std::env::var(variable)
        .unwrap_or_default()
        .split(',')
        .map(|name| name.trim().to_ascii_lowercase())
        .filter(|name| !name.is_empty())
        .collect()
}

/// Whether `names`, parts of program names or digests, name the program
/// of `digest`.
fn names_program(names: &[String], digest: &[u8; 16]) -> bool {
    if names.is_empty() {
        return false;
    }
    let hex = cache::hex(digest);
    let name = program_name(digest)
        .unwrap_or_default()
        .to_ascii_lowercase();
    names
        .iter()
        .any(|wanted| hex.starts_with(wanted.as_str()) || name.contains(wanted.as_str()))
}

/// The programs left out unless `RAVANA_LEAVE_OUT` says otherwise: the
/// relocations the game works out on the card to compact one of its own
/// heaps, and the pass that mixes heat haze and in-scattered light into the
/// lit picture, which turns it black.
const LEFT_OUT: &str =
    "CS_DefragHeap_ComputeRelocations,CS_IndirectApplyDiffusionInScattering_HeatHaze";

/// Whether the program of `digest` is left out, its draws and dispatches
/// dropped and its pipelines never built: [`LEFT_OUT`]'s, or those
/// `RAVANA_LEAVE_OUT` names instead, a comma-separated list of parts of
/// program names or digests (`none` for none), to find what a pass costs or
/// breaks; and those that shade the hits of rays that meet nothing
/// ([`shades_no_hits`]).
pub(crate) fn left_out(digest: &[u8; 16]) -> bool {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    names_program(
        NAMES.get_or_init(|| {
            if std::env::var_os("RAVANA_LEAVE_OUT").is_some() {
                listed("RAVANA_LEAVE_OUT")
                    .into_iter()
                    .filter(|name| name != "none")
                    .collect()
            } else {
                LEFT_OUT.split(',').map(str::to_ascii_lowercase).collect()
            }
        }),
        digest,
    ) || shades_no_hits(digest)
}

/// Whether the program of `digest` shades where rays hit the game's
/// ray-tracing structures while none are built, so every ray misses: the
/// `CS_RaytracingResolve` program of each material, a thousand or so, each
/// taking the driver seconds to build for nothing to shade.
/// `RAVANA_RT_RESOLVE=1` keeps them.
fn shades_no_hits(digest: &[u8; 16]) -> bool {
    static SKIPPED: OnceLock<bool> = OnceLock::new();
    let skipped = *SKIPPED.get_or_init(|| {
        !ravana_shader::rays_meet_structures()
            && std::env::var_os("RAVANA_RT_RESOLVE").is_none_or(|value| value != "1")
    });
    skipped && program_name(digest).is_some_and(|name| name.contains("CS_RaytracingResolve"))
}

/// Whether `RAVANA_DEPTH_ALWAYS`, a comma-separated list of parts of program
/// names or digests, names the program of `digest`: draws with it then pass
/// every depth, stencil and depth bounds test, to find whether those tests
/// or the program itself leave a pass's pixels unwritten.
pub(crate) fn depth_always(digest: &[u8; 16]) -> bool {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    names_program(NAMES.get_or_init(|| listed("RAVANA_DEPTH_ALWAYS")), digest)
}

/// Whether a captured frame copies what the program of `digest` drew or
/// wrote: every program's, unless `RAVANA_CAPTURE_ONLY` lists parts of
/// program names or digests, and then only those it names.
pub(crate) fn captured(digest: &[u8; 16]) -> bool {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    let names = NAMES.get_or_init(|| listed("RAVANA_CAPTURE_ONLY"));
    names.is_empty() || names_program(names, digest)
}

/// The name the game's shader archive gives the program of `digest`, once
/// the archive is read, when its record has one.
pub(crate) fn program_name(digest: &[u8; 16]) -> Option<&'static str> {
    library::ready()?.name(digest)
}

/// A pipeline state standing for `pipeline`, for tests of lists.
#[cfg(test)]
pub(crate) fn object_for_tests(pipeline: Arc<Pipeline>) -> *mut c_void {
    Object::create(
        &PIPELINE_TABLE,
        PipelineState {
            packet: [0; 8],
            pipeline,
        },
    )
}

/// A compute pipeline whose program ends at once and reads two root
/// constants of parameter 3 into its first user dwords, for tests of lists.
#[cfg(test)]
pub(crate) fn compute_pipeline_for_tests() -> Arc<Pipeline> {
    let description = Description {
        kind: describe::Kind::Compute,
        key: [0xC7; 32],
        stages: vec![program::StageSource {
            stage: ravana_shader::native::Stage::Cs,
            digest: [0x5B; 16],
            source: Source::Archive,
            fallback: Some(Arc::new(make::tests::compute_parts())),
        }],
        state: None,
    };
    make::intern(Method::DeserializeCompute, description).0
}

/// A compute pipeline whose program reads a root view at user data 16
/// and 16 root constants at user data 20 through its spill table, and
/// writes the constants where the view points, built; for tests of lists.
#[cfg(test)]
pub(crate) fn spilling_pipeline_for_tests() -> Arc<Pipeline> {
    let description = Description {
        kind: describe::Kind::Compute,
        key: [0xC9; 32],
        stages: vec![program::StageSource {
            stage: ravana_shader::native::Stage::Cs,
            digest: [0x5C; 16],
            source: Source::Archive,
            fallback: Some(Arc::new(make::tests::spilling_parts())),
        }],
        state: None,
    };
    let pipeline = make::intern(Method::DeserializeCompute, description).0;
    let built = pipeline.wait().as_ref().map(|built| built.stages.len());
    assert_eq!(built.ok(), Some(1), "the spilling pipeline builds");
    pipeline
}

/// The words of a console root signature: a table, then four constants,
/// then a root constant buffer view, then two constants.
#[cfg(test)]
pub(crate) fn root_words_for_tests() -> Vec<u32> {
    [
        vec![crate::signature::MAGIC, 2, 0, 4, 0],
        vec![0, 0, 0, 0, 0],
        vec![1, 0, 0, 0, 4],
        vec![2, 0, 0, 0, 0],
        vec![1, 0, 1, 0, 2],
    ]
    .concat()
}

/// The rectangle-list pipeline of the rectangle tests, built on `device`
/// with Ravana's root signatures and stages that read no root arguments.
#[cfg(test)]
pub(crate) fn rectangle_pipeline_for_tests(
    device: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
) -> Option<Arc<Pipeline>> {
    let roots = roots()?;
    let vertex = rect_tests::blit_vertex();
    let pixel = rect_tests::blit_pixel();
    let geometry =
        ravana_shader::translate::rectangles(&vertex, &rect_tests::passed(), Some(&pixel)).ok()?;
    let programs = pso::Programs {
        main: &vertex,
        kind: ravana_shader::dxil::container::Kind::Vertex,
        geometry: Some(&geometry),
        pixel: Some(&pixel),
    };
    let state = rect_tests::rectangle_state();
    let pipeline = pso::graphics(device, roots, programs, &state).ok()?;
    let built = make::Built {
        pipeline,
        stages: vec![
            StageInfo::plain(root::VERTEX),
            StageInfo::plain(root::PIXEL),
        ],
        topology: Topology::Rectangle,
        tests: None,
    };
    Some(Pipeline::ready(describe::Kind::Vertex, built))
}

/// Hands the game a pipeline state standing for `pipeline`.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
unsafe fn hand_out(pipeline: Arc<Pipeline>, iid: *const GUID, out: *mut *mut c_void) -> i32 {
    let object = Object::create(
        &PIPELINE_TABLE,
        PipelineState {
            packet: [0; 8],
            pipeline,
        },
    );
    unsafe { hand_over::<PipelineState>(object, iid, out) }
}

/// Hands the game the pipeline `description` gives, queued for building
/// when new, or one refused for why there is no description.
///
/// # Safety
///
/// `iid` is null or an interface id; `out` is null or room for a pointer.
unsafe fn create(
    method: Method,
    description: Result<Description, Why>,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let pipeline = match description {
        Ok(description) => {
            let (pipeline, new) = make::intern(method, description);
            workers::called(method, new);
            if new {
                workers::submit(Arc::clone(&pipeline));
            }
            pipeline
        }
        Err(why) => {
            workers::declined(method, &why);
            Pipeline::refused(method, method.runs(), why)
        }
    };
    unsafe { hand_out(pipeline, iid, out) }
}

/// Declines a deserialization the game can make another way, for `why`.
///
/// # Safety
///
/// `out` is null or room for a pointer.
unsafe fn decline(method: Method, why: &Why, out: *mut *mut c_void) -> i32 {
    workers::declined(method, why);
    if !out.is_null() {
        unsafe { out.write(std::ptr::null_mut()) };
    }
    E_NOTIMPL
}

/// The description of a deserialized pipeline, its stages checked
/// against the index of the game's containers once that is made: one
/// whose container the archive lacks is declined, so the game passes the
/// container itself; a compute stage keeps its own parts only while that
/// is not known.
fn checked(description: Result<Description, Why>) -> Result<Description, Why> {
    let mut description = description?;
    if let Some(library) = library::ready() {
        if let Some(missing) = description
            .stages
            .iter()
            .find(|stage| stage.source == Source::Archive && !library.contains(&stage.digest))
        {
            return Err(Why::Container(missing.stage));
        }
        for stage in &mut description.stages {
            stage.fallback = None;
        }
    }
    Ok(description)
}

/// `DeserializeGraphicsPipelineStateX(desc, iid, out)`: a graphics
/// pipeline from the pipeline pack's own parts. One Ravana cannot take is
/// declined, and the game then makes it from its shader containers with
/// `CreatePipelineState`.
///
/// # Safety
///
/// `desc` is null or the game's description; `out` is null or room for a
/// pointer.
pub(crate) unsafe extern "system" fn deserialize_graphics(
    _device: *mut c_void,
    desc: *const u8,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let _timer = workers::CallTimer::start();
    let method = Method::DeserializeGraphics;
    if desc.is_null() {
        return unsafe { decline(method, &Why::Described("no description"), out) };
    }
    match checked(unsafe { describe::deserialized_graphics(desc) }) {
        Ok(description) => unsafe { create(method, Ok(description), iid, out) },
        Err(why) => unsafe { decline(method, &why, out) },
    }
}

/// `DeserializeComputePipelineStateX(desc, iid, out)`: a compute pipeline
/// from the pipeline pack's own parts. One Ravana cannot take is
/// declined, and the game then makes it from its shader container with
/// `CreateComputePipelineStateX`.
///
/// # Safety
///
/// `desc` is null or the game's description; `out` is null or room for a
/// pointer.
pub(crate) unsafe extern "system" fn deserialize_compute(
    _device: *mut c_void,
    desc: *const u8,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let _timer = workers::CallTimer::start();
    let method = Method::DeserializeCompute;
    if desc.is_null() {
        return unsafe { decline(method, &Why::Described("no description"), out) };
    }
    match checked(unsafe { describe::deserialized_compute(desc) }) {
        Ok(description) => unsafe { create(method, Ok(description), iid, out) },
        Err(why) => unsafe { decline(method, &why, out) },
    }
}

/// `CreateGraphicsPipelineState(desc, iid, out)`.
///
/// # Safety
///
/// `desc` is null or the game's description; `out` is null or room for a
/// pointer.
pub(crate) unsafe extern "system" fn create_graphics(
    _device: *mut c_void,
    desc: *const u8,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let _timer = workers::CallTimer::start();
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let description = unsafe { describe::graphics(desc) };
    unsafe { create(Method::Graphics, description, iid, out) }
}

/// `CreateComputePipelineState(desc, iid, out)`.
///
/// # Safety
///
/// `desc` is null or the game's description; `out` is null or room for a
/// pointer.
pub(crate) unsafe extern "system" fn create_compute(
    _device: *mut c_void,
    desc: *const u8,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let _timer = workers::CallTimer::start();
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let description = unsafe { describe::compute(desc) };
    unsafe { create(Method::Compute, description, iid, out) }
}

/// `CreateComputePipelineStateX(desc, extension count, extensions, iid,
/// out)`: the PC's compute description; the console's extensions are not
/// needed.
///
/// # Safety
///
/// `desc` is null or the game's description; `out` is null or room for a
/// pointer.
pub(crate) unsafe extern "system" fn create_compute_x(
    _device: *mut c_void,
    desc: *const u8,
    _extension_count: u32,
    _extensions: *const c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let _timer = workers::CallTimer::start();
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let description = unsafe { describe::compute(desc) };
    unsafe { create(Method::ComputeX, description, iid, out) }
}

/// `CreatePipelineState(stream desc, iid, out)`.
///
/// # Safety
///
/// `desc` is null or the game's description; `out` is null or room for a
/// pointer.
pub(crate) unsafe extern "system" fn create_stream(
    _device: *mut c_void,
    desc: *const u8,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let _timer = workers::CallTimer::start();
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let description = unsafe { describe::stream(desc) };
    unsafe { create(Method::Stream, description, iid, out) }
}

/// Device method 0x1b8 `(base, count, parts, iid, out)`: the pipeline
/// state of pipeline `base` with `count` parts of its fixed-function state
/// changed, each 332 bytes at `parts`.
///
/// # Safety
///
/// `base` is null or a pipeline state of Ravana's; `parts` is null or
/// points to `count` parts; `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn derive(
    _device: *mut c_void,
    base: *const c_void,
    count: u32,
    parts: *const u8,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let _timer = workers::CallTimer::start();
    let Some(base) = (unsafe { pipeline_of(base) }) else {
        return E_INVALIDARG;
    };
    let count = usize::try_from(count).unwrap_or(0).min(derive::MOST_PARTS);
    if count > 0 && parts.is_null() {
        return E_INVALIDARG;
    }
    let bytes = if count == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(parts, count * derive::PART) }
    };
    let description = base
        .description()
        .ok_or(Why::Described(
            "a derived pipeline of a pipeline never built",
        ))
        .and_then(|description| derive::derived(description, bytes));
    if let Ok(description) = &description {
        played::note(&description.key, base.key(), bytes);
    }
    unsafe { create(Method::Derived, description, iid, out) }
}

/// The pipeline's `GetInformationX(kind, options, blob)`: the console
/// driver's facts about its native programs, which a PC pipeline has
/// none of; the blob is cleared.
///
/// # Safety
///
/// `blob` is null or room for a pointer.
unsafe extern "system" fn information(
    _this: *mut c_void,
    _kind: u32,
    _options: u64,
    blob: *mut *mut c_void,
) -> i32 {
    if !blob.is_null() {
        unsafe { blob.write(std::ptr::null_mut()) };
    }
    E_NOTIMPL
}

/// `CreateQueryHeap(desc, iid, out)`.
///
/// # Safety
///
/// `desc` is null or a description; `out` is null or room for a pointer.
pub(crate) unsafe extern "system" fn create_query_heap(
    _device: *mut c_void,
    desc: *const [u32; 3],
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let desc = unsafe { desc.read_unaligned() };
    let heap = Object::create(
        &QUERY_TABLE,
        QueryHeapState {
            desc,
            host: OnceLock::new(),
        },
    );
    unsafe { hand_over::<QueryHeapState>(heap, iid, out) }
}

/// The PC's query heap behind the game's query heap `object`, made the
/// first time with the same type and count; `None` when there is none.
///
/// # Safety
///
/// `object` is null or a query heap Ravana made.
pub(crate) unsafe fn query_heap_of(object: *const c_void) -> Option<ID3D12QueryHeap> {
    if object.is_null() {
        return None;
    }
    let heap = unsafe { Object::<QueryHeapState>::get(object) };
    heap.host
        .get_or_init(|| {
            let device = crate::host::host()?.device();
            let desc = D3D12_QUERY_HEAP_DESC {
                Type: D3D12_QUERY_HEAP_TYPE(heap.desc[0].cast_signed()),
                Count: heap.desc[1].max(1),
                NodeMask: 0,
            };
            let mut made: Option<ID3D12QueryHeap> = None;
            unsafe { device.CreateQueryHeap(&raw const desc, &raw mut made) }
                .inspect_err(|error| {
                    tracing::warn!(target: "d3d12", %error, kind = heap.desc[0], count = heap.desc[1], "no PC query heap");
                })
                .ok()?;
            made
        })
        .clone()
}

/// `CreateCommandSignature(desc, root signature, iid, out)`.
///
/// # Safety
///
/// `desc` is null or a description, whose first field is the stride; `out`
/// is null or room for a pointer.
pub(crate) unsafe extern "system" fn create_command_signature(
    _device: *mut c_void,
    desc: *const u32,
    _root: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if desc.is_null() {
        return E_INVALIDARG;
    }
    let stride = unsafe { desc.read_unaligned() };
    let count = unsafe { desc.wrapping_add(1).read_unaligned() };
    let arguments = unsafe {
        desc.cast::<u8>()
            .wrapping_add(8)
            .cast::<u64>()
            .read_unaligned()
    };
    let kinds: Vec<u32> = (0..usize::try_from(count.min(16)).unwrap_or(0))
        .filter_map(|index| {
            let at = usize::try_from(arguments).ok()?.checked_add(index * 16)?;
            (at != 0)
                .then(|| unsafe { std::ptr::with_exposed_provenance::<u32>(at).read_unaligned() })
        })
        .collect();
    let kind = match kinds.as_slice() {
        [SINGLE_PASS_DISPATCH] => Some(2),
        &[kind] if INDIRECT_KINDS.contains(&kind) => Some(kind),
        _ => {
            tracing::info!(target: "d3d12", ?kinds, stride, "a command signature Ravana does not run: indirect commands of it are dropped");
            None
        }
    };
    let signature = Object::create(
        &SIGNATURE_TABLE,
        CommandSignatureState {
            stride,
            kind,
            host: OnceLock::new(),
        },
    );
    unsafe { hand_over::<CommandSignatureState>(signature, iid, out) }
}

#[cfg(test)]
mod tests {
    use std::ffi::c_void;
    use std::sync::Arc;

    use windows::Win32::Graphics::Direct3D12::{ID3D12PipelineState, ID3D12RootSignature};
    use windows::core::Interface;

    use super::{
        PipelineState, RootSignatureState, console_root_of, create_compute_x,
        create_root_signature, pipeline_of,
    };
    use crate::signature::MAGIC;

    /// A root signature the game serialized through Ravana tells how it
    /// lays out root arguments; another kind of blob does not.
    #[test]
    fn root_signatures_keep_their_layout() {
        let words: Vec<u32> = [
            vec![MAGIC, 2, 0, 2, 0],
            vec![1, 0, 0, 0, 3],
            vec![2, 0, 1, 0, 0],
        ]
        .concat();
        let record: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let foreign = b"DXBC and more bytes".to_vec();
        let iid = ID3D12RootSignature::IID;
        let mut layouts = Vec::new();
        for blob in [&record, &foreign] {
            let mut object: *mut c_void = std::ptr::null_mut();
            let result = unsafe {
                create_root_signature(
                    std::ptr::null_mut(),
                    0,
                    blob.as_ptr(),
                    blob.len(),
                    &raw const iid,
                    &raw mut object,
                )
            };
            assert_eq!(result, 0);
            layouts.push(unsafe { console_root_of(object) }.cloned());
            unsafe { crate::object::release::<RootSignatureState>(object) };
        }
        let root = layouts[0].clone().unwrap();
        assert_eq!(root.count(), 2);
        assert_eq!(root.param(0).map(|param| param.constants), Some(3));
        assert_eq!(layouts[1], None);
    }

    /// The packet the game copies follows the header, and the pipeline
    /// follows the packet.
    #[test]
    fn packet_follows_the_header() {
        assert_eq!(16 + std::mem::offset_of!(PipelineState, packet), 0x10);
        assert_eq!(16 + std::mem::offset_of!(PipelineState, pipeline), 0x30);
    }

    /// A compute pipeline of a container the call passes is handed out at
    /// once; the same description twice stands for one pipeline.
    #[test]
    fn hands_out_pipelines() {
        let container = [0x42_u8; 64];
        let desc = [0_u64, container.as_ptr() as u64, container.len() as u64];
        let iid = ID3D12PipelineState::IID;
        let mut first: *mut c_void = std::ptr::null_mut();
        let mut second: *mut c_void = std::ptr::null_mut();
        for out in [&raw mut first, &raw mut second] {
            let result = unsafe {
                create_compute_x(
                    std::ptr::null_mut(),
                    desc.as_ptr().cast(),
                    0,
                    std::ptr::null(),
                    &raw const iid,
                    out,
                )
            };
            assert_eq!(result, 0);
        }
        assert_ne!(first, second);
        let one = unsafe { pipeline_of(first) }.unwrap();
        let other = unsafe { pipeline_of(second) }.unwrap();
        assert!(Arc::ptr_eq(one, other));
        for object in [first, second] {
            unsafe { crate::object::release::<PipelineState>(object) };
        }
    }
}
