//! The title's pipelines: each creation form, plain graphics, compute,
//! compute with the console's extensions and a stream of parts, hands the
//! title a pipeline object holding its root signature, the shaders of its
//! stages and the record its host pipeline is made from, a stream's
//! graphics state kept in it. Shaders are interned by the BLAKE3 hash of
//! their containers, so pipelines passing the same bytes share one, and
//! one translation. What builds and draws ask of a container is worked out
//! as its shader is made, and the container leaves memory once the book
//! holds it on disk, unless `RAVANA_CONTAINERS_ON_DISK=0`: a translation
//! made later reads it back on a pipeline builder's thread.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use ravana_programs::emit::exports::written_rows;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12DeviceChild, ID3D12Object, ID3D12Pageable, ID3D12PipelineState,
};
use windows::core::{GUID, Interface};

use crate::object::{self, Answers, E_INVALIDARG, Kind, Object, Table, unwritten_slots};

pub mod admission;
pub mod book;
pub mod build_queue;
pub mod builder;
pub mod built;
pub mod exports;
pub mod guard;
pub mod history;
pub mod host_build;
pub mod left_out;
pub mod library;
pub mod missed;
pub mod pack;
pub mod record;
pub mod replace;
pub mod root;
pub mod samplers;
pub mod scratch;
pub mod shipped;
pub mod state;
mod struck;
pub mod translation;
pub mod unread;
pub mod warm;

use record::Record;
use state::GraphicsState;

/// A stage's name by the stream's part type: vertex, pixel, domain, hull,
/// geometry, compute, then the console's amplification and mesh.
pub const STAGES: [(u32, &str); 8] = [
    (1, "vertex"),
    (2, "pixel"),
    (3, "domain"),
    (4, "hull"),
    (5, "geometry"),
    (6, "compute"),
    (23, "amplification"),
    (24, "mesh"),
];

/// The bytes of each part of a pipeline stream by its type, type and
/// padding included; types past these are the console's own.
pub const PART_BYTES: [u64; 25] = [
    16, 24, 24, 24, 24, 24, 24, 40, 336, 8, 48, 56, 24, 8, 8, 40, 8, 16, 8, 24, 8, 64, 32, 24, 24,
];

/// Whether a stream part of a type not known was said.
static UNKNOWN_PART_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a shader's container leaves memory once the book holds it on
/// disk, read back on a pipeline builder's thread when a translation needs
/// it: `RAVANA_CONTAINERS_ON_DISK`, on unless 0.
static ON_DISK: Flag = Flag::new("RAVANA_CONTAINERS_ON_DISK", Rule::OnUnlessZero);

/// `RAVANA_LAYER_PIPELINE_STACK`: `0` gives the threads that make
/// pipelines under the compatibility layer the stack threads have on
/// Windows.
static LAYER_PIPELINE_STACK: Flag = Flag::new("RAVANA_LAYER_PIPELINE_STACK", Rule::OnUnlessZero);

/// The stack of a thread that makes pipelines under the compatibility
/// layer: the D3D12-to-Vulkan layer translates each program on the thread
/// that makes its pipeline, and deep programs outrun the 2 MiB a thread
/// starts with.
const LAYER_STACK: usize = 64 << 20;

/// The stack a thread that makes pipelines is given, where it is not the
/// one threads start with: [`LAYER_STACK`] under the compatibility layer,
/// with `switch` on.
const fn pipeline_stack(layered: bool, switch: bool) -> Option<usize> {
    if layered && switch {
        Some(LAYER_STACK)
    } else {
        None
    }
}

/// A builder of a thread named `name` that makes pipelines: under the
/// compatibility layer with a stack of [`LAYER_STACK`], unless
/// `RAVANA_LAYER_PIPELINE_STACK` is `0`; on Windows as any thread.
pub(crate) fn pipeline_thread(name: String) -> std::thread::Builder {
    let builder = std::thread::Builder::new().name(name);
    match pipeline_stack(ravana_sys::layer::layered(), LAYER_PIPELINE_STACK.on()) {
        Some(bytes) => builder.stack_size(bytes),
        None => builder,
    }
}

/// A shader container the title passed, once per distinct one.
#[derive(Debug)]
pub struct Shader {
    /// Its stage.
    pub stage: &'static str,
    /// The first 16 hex digits of its hash.
    pub short: String,
    /// The BLAKE3 hash of its container, which it is interned under and
    /// the book holds the container by.
    pub hash: [u8; 32],
    /// What builds and draws ask of its container, worked out once.
    pub facts: Facts,
    /// Its container while held in memory; none once let go.
    held: Mutex<Option<Arc<[u8]>>>,
    /// Its translation, once made.
    pub translation: translation::Slot,
    /// Its forms for its pipelines, once made: a pixel shader's for their
    /// targets and quad masks, and a mesh or pixel shader's without what a
    /// pipeline's pixel shader never reads.
    pub forms: translation::Forms,
    /// The title program it is, for a compute container the fill light
    /// follows.
    pub fill_light: Option<crate::draw::fill_light::Program>,
}

/// What builds and draws ask of a shader's container, worked out when the
/// shader is made, so that nothing but a translation reads the container
/// once it has left memory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// The container's length in bytes.
    pub len: usize,
    /// The rows of the render targets a pixel program writes, by its
    /// output signature; none where the container or its signature does
    /// not read, or for another stage.
    pub target_rows: Option<Vec<u32>>,
    /// Whether a compute program keeps root parameters in a user table, as
    /// the ray-tracing structure builder's do.
    pub user_table: bool,
    /// A compute program's container from each `CS_` it holds, as the
    /// rules leaving pipelines out look for a program's name in it.
    pub names: Vec<Box<[u8]>>,
}

impl Facts {
    /// The facts of the container `bytes` of a shader of `stage`.
    fn of(stage: &str, bytes: &[u8]) -> Self {
        let compute = stage == "compute";
        Self {
            len: bytes.len(),
            target_rows: if stage == "pixel" {
                written_rows(bytes)
            } else {
                None
            },
            user_table: compute && builder::keeps_a_user_table(bytes),
            names: if compute {
                left_out::name_windows(bytes)
            } else {
                Vec::new()
            },
        }
    }
}

impl Shader {
    /// A shader of `stage` known by `short` whose container is `bytes`,
    /// held and counted, its facts worked out, a compute container known
    /// by the program names the fill light looks for, nothing translated
    /// yet.
    pub fn new(stage: &'static str, short: String, bytes: &[u8]) -> Self {
        let hash = *blake3::hash(bytes).as_bytes();
        Self::hashed(stage, short, hash, bytes)
    }

    /// [`Shader::new`] for a container whose hash `hash` is known.
    fn hashed(stage: &'static str, short: String, hash: [u8; 32], bytes: &[u8]) -> Self {
        let fill_light = (stage == "compute")
            .then(|| crate::draw::fill_light::program(bytes))
            .flatten();
        container_kept(bytes.len());
        Self {
            stage,
            short,
            hash,
            facts: Facts::of(stage, bytes),
            held: Mutex::new(Some(Arc::from(bytes))),
            translation: translation::Slot::default(),
            forms: translation::Forms::default(),
            fill_light,
        }
    }

    /// Its container's bytes while they are held in memory.
    pub fn held(&self) -> Option<Arc<[u8]>> {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Whether its container is held in memory.
    pub fn holds(&self) -> bool {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Its container: the bytes held, or read back from the book where they
    /// were let go; none where neither has them. A read back goes to the
    /// disk, so only a pipeline builder's thread asks for a container let
    /// go.
    pub fn container(&self) -> Option<Arc<[u8]>> {
        self.held()
            .or_else(|| book::read_back(&self.hash).map(Arc::from))
    }

    /// Lets its container go, the counts of what is held taken down:
    /// whether it was held.
    pub(crate) fn let_go(&self) -> bool {
        let gone = self
            .held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        gone.inspect(|bytes| container_let_go(bytes.len()))
            .is_some()
    }
}

/// The shaders by the BLAKE3 hash of their containers.
static SHADERS: LazyLock<Mutex<HashMap<[u8; 32], Arc<Shader>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The shaders whose containers wait for the book to hold them on disk
/// before they leave memory.
static WAITING: Mutex<Vec<Arc<Shader>>> = Mutex::new(Vec::new());

/// Lets go of the containers of the shaders waiting whose hashes the book
/// holds on disk, as `on_disk` tells, keeping the others waiting: the
/// number let go.
pub(crate) fn let_go_written(on_disk: impl Fn(&[u8; 32]) -> bool) -> usize {
    let mut waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut gone = 0;
    waiting.retain(|shader| {
        if !on_disk(&shader.hash) {
            return true;
        }
        gone += usize::from(shader.let_go());
        false
    });
    gone
}

/// Counts of what is held, as [`Kept`] has them in order: containers and
/// their bytes, translations and their programs' bytes.
#[derive(Debug)]
struct Counts([AtomicU64; 4]);

impl Counts {
    /// None held.
    const fn new() -> Self {
        Self([const { AtomicU64::new(0) }; 4])
    }

    /// One more held of the pair from `first`, `bytes` long.
    fn add(&self, first: usize, bytes: usize) {
        self.0[first].fetch_add(1, Ordering::Relaxed);
        self.0[first + 1].fetch_add(u64::try_from(bytes).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    /// One fewer held of the pair from `first`, `bytes` long.
    fn take(&self, first: usize, bytes: usize) {
        self.0[first].fetch_sub(1, Ordering::Relaxed);
        self.0[first + 1].fetch_sub(u64::try_from(bytes).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    /// What they count now.
    fn read(&self) -> Kept {
        let [containers, container_bytes, translations, translation_bytes] =
            self.0.each_ref().map(|count| count.load(Ordering::Relaxed));
        Kept {
            containers,
            container_bytes,
            translations,
            translation_bytes,
        }
    }
}

/// What the shader table keeps in memory.
static KEPT: Counts = Counts::new();

/// What the shader table keeps in memory: the containers made less those
/// let go once the book held them on disk, and the translations made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Kept {
    /// The shader containers whose bytes are held.
    pub containers: u64,
    /// Their bytes.
    pub container_bytes: u64,
    /// The translations whose PC programs are held, pixel programs' forms
    /// for their pipelines among them.
    pub translations: u64,
    /// The bytes of those programs.
    pub translation_bytes: u64,
}

/// What the shader table keeps in memory now.
pub fn kept() -> Kept {
    KEPT.read()
}

/// Counts a shader container of `bytes` as held.
pub(crate) fn container_kept(bytes: usize) {
    KEPT.add(0, bytes);
}

/// Counts a translation whose PC program is `bytes` long as held.
pub(crate) fn translation_kept(bytes: usize) {
    KEPT.add(2, bytes);
}

/// Counts a shader container of `bytes` as let go.
fn container_let_go(bytes: usize) {
    KEPT.take(0, bytes);
}

/// Counts a translation's PC program of `bytes` as let go.
pub(crate) fn translation_let_go(bytes: usize) {
    KEPT.take(2, bytes);
}

/// Every shader met so far.
fn shaders() -> Vec<Arc<Shader>> {
    SHADERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .values()
        .cloned()
        .collect()
}

/// The shader of `stage` whose container is `bytes`: the one already met
/// with the same bytes, else a new one, made by [`Shader::new`]; a new one
/// waits for the book to hold its container on disk to let it go, where
/// the book is kept and `RAVANA_CONTAINERS_ON_DISK` is not 0.
pub fn intern(stage: &'static str, bytes: &[u8]) -> Arc<Shader> {
    let hash = *blake3::hash(bytes).as_bytes();
    let mut shaders = SHADERS.lock().unwrap_or_else(PoisonError::into_inner);
    let shader = shaders.entry(hash).or_insert_with(|| {
        let short = blake3::Hash::from_bytes(hash).to_hex()[..16].to_string();
        let made = Arc::new(Shader::hashed(stage, short, hash, bytes));
        if ON_DISK.on() && book::kept() {
            WAITING
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(Arc::clone(&made));
        }
        made
    });
    Arc::clone(shader)
}

/// Whether a pipeline keeps what its binds ask of it: whether a stage of
/// it is a bake shader, worked out as it is made, and whether a list bound
/// it, looked at before it is marked: `RAVANA_PIPELINE_FACTS_KEPT`, on
/// unless 0.
static FACTS_KEPT: Flag = Flag::new("RAVANA_PIPELINE_FACTS_KEPT", Rule::OnUnlessZero);

#[cfg(test)]
thread_local! {
    /// What [`facts_kept`] says on this test thread; as the switch says
    /// where none.
    pub(crate) static FACTS_TESTED: std::cell::Cell<Option<bool>> =
        const { std::cell::Cell::new(None) };
}

/// Whether pipelines keep what their binds ask of them,
/// `RAVANA_PIPELINE_FACTS_KEPT`; in tests the test thread's word first.
pub fn facts_kept() -> bool {
    #[cfg(test)]
    if let Some(tested) = FACTS_TESTED.get() {
        return tested;
    }
    FACTS_KEPT.on()
}

/// A pipeline object: the 32 bytes the title may look at after the
/// header, which stay zero, then Ravana's fields.
#[repr(C)]
#[derive(Debug)]
pub struct Pipeline {
    /// What the title's code may read at 0x10: zeros.
    packet: [u64; 4],
    /// The title's root signature it was made with.
    root: usize,
    /// The shaders of its stages, in order.
    stages: Vec<Arc<Shader>>,
    /// Whether a list bound it yet.
    bound: AtomicBool,
    /// What its host pipeline is made from.
    record: Arc<Record>,
    /// Whether a stage of it is a bake shader.
    bake_stage: bool,
}

impl Answers for Pipeline {
    const KIND: Kind = Kind::Pipeline;
    const IDS: &'static [GUID] = &[
        ID3D12PipelineState::IID,
        ID3D12Pageable::IID,
        ID3D12DeviceChild::IID,
        ID3D12Object::IID,
    ];
}

impl Pipeline {
    /// A pipeline of `root` and `stages` made from `record`, not bound
    /// yet, whether a stage is a bake shader worked out.
    fn made(root: usize, stages: Vec<Arc<Shader>>, record: Arc<Record>) -> Self {
        let bake_stage = stages
            .iter()
            .any(|shader| crate::draw::bake::is_bake_shader(&shader.short));
        Self {
            packet: [0; 4],
            root,
            stages,
            bound: AtomicBool::new(false),
            record,
            bake_stage,
        }
    }

    /// The shaders of its stages.
    pub fn stages(&self) -> &[Arc<Shader>] {
        &self.stages
    }

    /// Whether a stage of it is a bake shader, as worked out when it was
    /// made.
    pub const fn bake_stage(&self) -> bool {
        self.bake_stage
    }

    /// The title's root signature it was made with.
    pub const fn root(&self) -> usize {
        self.root
    }

    /// Notes a list's first bind of it: true the first time. Where
    /// pipelines keep their facts, a bind after the first only looks, so
    /// the line holding the mark stays shared by the threads binding it.
    pub fn first_bind(&self) -> bool {
        if facts_kept() && self.bound.load(Ordering::Relaxed) {
            return false;
        }
        !self.bound.swap(true, Ordering::Relaxed)
    }

    /// What its host pipeline is made from.
    pub const fn record(&self) -> &Arc<Record> {
        &self.record
    }
}

/// The pipelines' table.
pub(crate) static TABLE: Table = Table({
    let mut slots = object::table(
        unwritten_slots!(Kind::Pipeline),
        object::query::<Pipeline> as *const (),
        object::release::<Pipeline> as *const (),
    );
    slots[7] = object::get_device::<Pipeline> as *const ();
    slots[11] = scratch::wave_scratch as *const ();
    slots
});

/// A shader's container as the title describes it: where and how long.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Bytecode {
    /// The container.
    pub at: *const u8,
    /// Its bytes.
    pub length: usize,
}

/// The shader of `stage` that `code` describes, none for no container.
///
/// # Safety
///
/// `code.at` is null or `code.length` readable bytes.
unsafe fn shader(stage: &'static str, code: Bytecode) -> Option<Arc<Shader>> {
    if code.at.is_null() || code.length == 0 {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(code.at, code.length) };
    Some(intern(stage, bytes))
}

/// Hands the title a pipeline of `root` and `stages` with `state` as
/// `iid`, its record made and started early where it should be.
///
/// # Safety
///
/// `iid` is null or an id; `out` is null or room for a pointer.
unsafe fn give(
    root: usize,
    stages: Vec<Arc<Shader>>,
    state: Option<GraphicsState>,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    let record = Arc::new(Record::new(stages.clone(), state));
    book::note(&record);
    builder::note(&record);
    build_queue::created(&record);
    let pipeline = Pipeline::made(root, stages, record);
    unsafe { object::give::<Pipeline>(Object::boxed(&TABLE, pipeline), iid, out) }
}

/// A title pipeline of `stages` whose record holds `made` as its result
/// from the start, for benches that run the title's calls through a list:
/// no build is asked for it, and binding it binds `made`. The caller
/// releases it.
#[cfg(test)]
pub(crate) fn made_for_bench(
    stages: Vec<Arc<Shader>>,
    made: Arc<host_build::HostPipeline>,
) -> *mut c_void {
    let record = Arc::new(Record::new(stages.clone(), None));
    record.publish(Ok(made));
    Object::boxed(&TABLE, Pipeline::made(0, stages, record))
}

/// A graphics description's root signature and its five containers:
/// vertex, pixel, domain, hull, geometry.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct GraphicsHead {
    /// The root signature.
    pub root: usize,
    /// The containers in that order.
    pub stages: [Bytecode; 5],
}

/// A compute description's root signature and container.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct ComputeHead {
    /// The root signature.
    pub root: usize,
    /// The container.
    pub stage: Bytecode,
}

/// `CreateGraphicsPipelineState(description, iid, out)`, device slot
/// 0x50: the five containers after the root signature interned; no
/// graphics state is kept.
///
/// # Safety
///
/// `description` is null or a graphics description; `iid` is null or an
/// id; `out` is null or room for a pointer.
pub unsafe extern "system" fn create_graphics(
    _device: *mut c_void,
    description: *const GraphicsHead,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if description.is_null() {
        return E_INVALIDARG;
    }
    let head = unsafe { description.read_unaligned() };
    let stages = head
        .stages
        .iter()
        .zip(STAGES)
        .filter_map(|(&code, (_, stage))| unsafe { shader(stage, code) })
        .collect();
    unsafe { give(head.root, stages, None, iid, out) }
}

/// `CreateComputePipelineState(description, iid, out)`, device slot 0x58.
///
/// # Safety
///
/// `description` is null or a compute description; `iid` is null or an
/// id; `out` is null or room for a pointer.
pub unsafe extern "system" fn create_compute(
    _device: *mut c_void,
    description: *const ComputeHead,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if description.is_null() {
        return E_INVALIDARG;
    }
    let head = unsafe { description.read_unaligned() };
    let stages = unsafe { shader("compute", head.stage) }
        .into_iter()
        .collect();
    unsafe { give(head.root, stages, None, iid, out) }
}

/// The compute form with the console's extensions, device slot 0x1f0:
/// `(description, extension count, extensions, iid, out)`; the
/// extensions, console shader settings, are not read.
///
/// # Safety
///
/// As [`create_compute`].
pub unsafe extern "system" fn create_compute_x(
    device: *mut c_void,
    description: *const ComputeHead,
    _count: u32,
    _extensions: *const c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    unsafe { create_compute(device, description, iid, out) }
}

/// A stream description: its bytes and where they are.
#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct StreamHead {
    /// The stream's bytes.
    pub size: usize,
    /// The stream.
    pub at: *const u8,
}

/// The root signature, shaders and graphics state of the stream of
/// `bytes` at `at`: parts walked while 8 bytes remain, a part of a type
/// not known ending the walk with what was read, said once.
///
/// # Safety
///
/// `at` is `bytes` readable bytes, its parts' containers and what they
/// point to readable.
pub(crate) unsafe fn walk(at: *const u8, bytes: usize) -> (usize, Vec<Arc<Shader>>, GraphicsState) {
    let mut root = 0;
    let mut stages = Vec::new();
    let mut state = GraphicsState::default();
    let mut offset = 0_usize;
    while bytes.saturating_sub(offset) >= 8 {
        let part = at.wrapping_add(offset);
        let kind = unsafe { part.cast::<u32>().read_unaligned() };
        let Some(&size) = PART_BYTES.get(usize::try_from(kind).unwrap_or(usize::MAX)) else {
            if !UNKNOWN_PART_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", kind, "a pipeline stream has a part of a type Ravana does not know: the parts before it are kept");
            }
            break;
        };
        let size = usize::try_from(size).unwrap_or(usize::MAX);
        if bytes - offset < size {
            break;
        }
        if kind == 0 {
            root = unsafe { part.wrapping_add(8).cast::<usize>().read_unaligned() };
        } else if let Some(&(_, stage)) = STAGES.iter().find(|&&(number, _)| number == kind) {
            let code = unsafe { part.wrapping_add(8).cast::<Bytecode>().read_unaligned() };
            stages.extend(unsafe { shader(stage, code) });
        } else {
            unsafe { state.read(kind, part) };
        }
        offset += size;
    }
    (root, stages, state)
}

/// `CreatePipelineState(stream description, iid, out)`, device slot
/// 0x2b0: invalid without a description or a stream.
///
/// # Safety
///
/// `description` is null or a stream description; `iid` is null or an
/// id; `out` is null or room for a pointer.
pub unsafe extern "system" fn create_stream(
    _device: *mut c_void,
    description: *const StreamHead,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> i32 {
    if description.is_null() {
        return E_INVALIDARG;
    }
    let head = unsafe { description.read_unaligned() };
    if head.at.is_null() {
        return E_INVALIDARG;
    }
    let (root, stages, state) = unsafe { walk(head.at, head.size) };
    unsafe { give(root, stages, Some(state), iid, out) }
}

#[cfg(test)]
mod stack_tests {
    use super::{LAYER_STACK, pipeline_stack};

    /// Threads that make pipelines take the larger stack under the
    /// compatibility layer with the switch on, and the one threads start
    /// with elsewhere.
    #[test]
    fn the_layer_gives_pipeline_threads_room() {
        assert_eq!(pipeline_stack(true, true), Some(LAYER_STACK));
        assert_eq!(pipeline_stack(true, false), None);
        assert_eq!(pipeline_stack(false, true), None);
    }
}

#[cfg(test)]
mod kept_tests {
    use std::sync::{Arc, PoisonError};

    use super::{Counts, Kept, Shader, WAITING, book, intern, let_go_written};

    /// Containers and translations count in as they are held and out as
    /// they are let go, their bytes with them.
    #[test]
    fn counts_what_is_held() {
        let counts = Counts::new();
        counts.add(0, 10);
        counts.add(0, 6);
        counts.add(2, 5);
        counts.take(0, 10);
        assert_eq!(
            counts.read(),
            Kept {
                containers: 1,
                container_bytes: 6,
                translations: 1,
                translation_bytes: 5,
            }
        );
    }

    /// A container met again is the same shader, its facts worked out once
    /// with its length.
    #[test]
    fn a_container_met_again_is_the_same_shader() {
        let bytes: Vec<u8> = (0..4_096_u32)
            .map(|at| u8::try_from(at % 251).unwrap_or(0))
            .chain(*b"a container met twice")
            .collect();
        let first = intern("pixel", &bytes);
        assert!(Arc::ptr_eq(&first, &intern("pixel", &bytes)));
        assert_eq!(first.facts.len, bytes.len());
        assert_eq!(first.held().as_deref(), Some(bytes.as_slice()));
    }

    /// A shader waiting for the book lets its container go once the book
    /// holds it on disk, and not before; let go, its container is read
    /// back from where the book holds it, whole, and stays out of memory,
    /// its facts as they were.
    #[test]
    fn a_container_let_go_is_read_back() {
        let bytes: Vec<u8> = b"CS_Read_Back_Program "
            .iter()
            .copied()
            .chain((0..512_u32).map(|at| u8::try_from(at % 241).unwrap_or(0)))
            .collect();
        let shader = Arc::new(Shader::new(
            "compute",
            String::from("0123456789abcdef"),
            &bytes,
        ));
        let facts = shader.facts.clone();
        WAITING
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Arc::clone(&shader));
        assert_eq!(let_go_written(|_| false), 0);
        assert!(shader.holds());
        let folder = std::env::temp_dir().join(format!(
            "ravana-let-go-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join(book::SHADERS);
        let mut written = vec![0_u8; 100];
        written.extend_from_slice(&bytes);
        std::fs::write(&file, &written).unwrap();
        book::lies_at(&file, shader.hash, 100, u32::try_from(bytes.len()).unwrap());
        assert_eq!(let_go_written(|hash| *hash == shader.hash), 1);
        assert!(!shader.holds());
        assert!(!shader.let_go());
        assert_eq!(shader.container().as_deref(), Some(bytes.as_slice()));
        assert!(!shader.holds());
        assert_eq!(shader.facts, facts);
        assert_eq!(shader.facts.names.len(), 1);
        let _ = std::fs::remove_dir_all(&folder);
    }
}

#[cfg(test)]
mod facts_tests {
    use std::sync::Arc;

    use super::{FACTS_TESTED, Pipeline, Shader};
    use crate::draw::bake::{BAKE_SHADERS, bakes_with};
    use crate::pipeline::record::Record;

    /// A pipeline of a vertex stage and a pixel stage whose short hash is
    /// `pixel`.
    fn pipeline(pixel: &str) -> Pipeline {
        let stages = vec![
            Arc::new(Shader::hashed(
                "vertex",
                "0123456789abcdef".to_owned(),
                [1; 32],
                &[],
            )),
            Arc::new(Shader::hashed("pixel", pixel.to_owned(), [2; 32], &[])),
        ];
        let record = Arc::new(Record::new(stages.clone(), None));
        Pipeline::made(0, stages, record)
    }

    /// A pipeline with a bake shader's stage bakes and one without does
    /// not, kept as made and compared at the bind alike; a list's first
    /// bind of it is told once, kept or not.
    #[test]
    fn kept_facts_answer_as_the_binds_did() {
        for kept in [false, true] {
            FACTS_TESTED.set(Some(kept));
            let baking = pipeline(BAKE_SHADERS[4]);
            let plain = pipeline("fedcba9876543210");
            assert!(baking.bake_stage() && !plain.bake_stage());
            assert!(bakes_with(&baking) && !bakes_with(&plain), "kept {kept}");
            assert!(plain.first_bind());
            assert!(!plain.first_bind() && !plain.first_bind());
        }
        FACTS_TESTED.set(None);
    }

    /// A bench, with `--ignored --nocapture` in release: a million binds'
    /// asks whether a pipeline of two stages bakes, kept and compared at
    /// the bind in turn, five rounds each; the nanoseconds an ask took at
    /// the median round of each way.
    #[test]
    #[ignore = "a bench: run with --ignored --nocapture, in release"]
    #[expect(clippy::print_stdout, reason = "a bench tells its times")]
    fn kept_facts_bench() {
        let plain = pipeline("fedcba9876543210");
        let mut taken = [Vec::new(), Vec::new()];
        for round in 0..10 {
            let kept = round % 2 == 1;
            FACTS_TESTED.set(Some(kept));
            let began = std::time::Instant::now();
            let mut baking = 0_u32;
            for _ in 0..1_000_000 {
                baking += u32::from(bakes_with(std::hint::black_box(&plain)));
                baking += u32::from(std::hint::black_box(&plain).first_bind());
            }
            std::hint::black_box(baking);
            taken[usize::from(kept)].push(began.elapsed().as_secs_f64() * 1e3);
        }
        FACTS_TESTED.set(None);
        for times in &mut taken {
            times.sort_by(f64::total_cmp);
        }
        println!(
            "a bind's asks of its pipeline: {:.1} ns compared at the bind, {:.1} ns kept",
            taken[0][2], taken[1][2]
        );
    }
}
