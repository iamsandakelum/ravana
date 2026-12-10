//! The title's pipelines: each creation form, plain graphics, compute,
//! compute with the console's extensions and a stream of parts, hands the
//! title a pipeline object holding its root signature, the shaders of its
//! stages and the record its host pipeline is made from, a stream's
//! graphics state kept in it. Shaders are interned by the BLAKE3 hash of
//! their containers, so pipelines passing the same bytes share one, and
//! one translation.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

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
pub mod pack;
pub mod record;
pub mod replace;
pub mod root;
pub mod samplers;
pub mod scratch;
pub mod shipped;
pub mod state;
pub mod translation;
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

/// A shader container the title passed, once per distinct one.
#[derive(Debug)]
pub struct Shader {
    /// Its stage.
    pub stage: &'static str,
    /// The first 16 hex digits of its hash.
    pub short: String,
    /// The container.
    pub bytes: Vec<u8>,
    /// Its translation, once made.
    pub translation: translation::Slot,
    /// A pixel shader's forms for its pipelines, once made.
    pub forms: translation::Forms,
    /// The title program it is, for a compute container the fill light
    /// follows.
    pub fill_light: Option<crate::draw::fill_light::Program>,
}

/// The shaders by the BLAKE3 hash of their containers.
static SHADERS: LazyLock<Mutex<HashMap<[u8; 32], Arc<Shader>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// What the shader table keeps in memory, as [`Kept`] has it in order:
/// the containers whose bytes it holds and their bytes, the translations
/// whose PC programs it holds and their programs' bytes.
static KEPT: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// What the shader table keeps in memory: nothing of it is let go, so
/// each count is what the run met.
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
    let [containers, container_bytes, translations, translation_bytes] =
        KEPT.each_ref().map(|count| count.load(Ordering::Relaxed));
    Kept {
        containers,
        container_bytes,
        translations,
        translation_bytes,
    }
}

/// Counts one more held of the pair of [`KEPT`] from `first`, `bytes` long.
fn count_kept(first: usize, bytes: usize) {
    KEPT[first].fetch_add(1, Ordering::Relaxed);
    KEPT[first + 1].fetch_add(u64::try_from(bytes).unwrap_or(u64::MAX), Ordering::Relaxed);
}

/// Counts a shader container of `bytes` as held.
pub(crate) fn container_kept(bytes: usize) {
    count_kept(0, bytes);
}

/// Counts a translation whose PC program is `bytes` long as held.
pub(crate) fn translation_kept(bytes: usize) {
    count_kept(2, bytes);
}

/// The shader of `stage` whose container is `bytes`: the one already met
/// with the same bytes, else a new one, a compute container known by the
/// program names the fill light looks for.
pub fn intern(stage: &'static str, bytes: &[u8]) -> Arc<Shader> {
    let hash = *blake3::hash(bytes).as_bytes();
    let mut shaders = SHADERS.lock().unwrap_or_else(PoisonError::into_inner);
    let shader = shaders.entry(hash).or_insert_with(|| {
        let short = blake3::Hash::from_bytes(hash).to_hex()[..16].to_string();
        let fill_light = (stage == "compute")
            .then(|| crate::draw::fill_light::program(bytes))
            .flatten();
        container_kept(bytes.len());
        Arc::new(Shader {
            stage,
            short,
            bytes: bytes.to_vec(),
            translation: translation::Slot::default(),
            forms: translation::Forms::default(),
            fill_light,
        })
    });
    Arc::clone(shader)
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
    /// The shaders of its stages.
    pub fn stages(&self) -> &[Arc<Shader>] {
        &self.stages
    }

    /// The title's root signature it was made with.
    pub const fn root(&self) -> usize {
        self.root
    }

    /// Notes a list's first bind of it: true the first time.
    pub fn first_bind(&self) -> bool {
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
    let pipeline = Pipeline {
        packet: [0; 4],
        root,
        stages,
        bound: AtomicBool::new(false),
        record,
    };
    unsafe { object::give::<Pipeline>(Object::boxed(&TABLE, pipeline), iid, out) }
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
mod kept_tests {
    use std::sync::Arc;

    use super::{intern, kept};

    /// A container met for the first time is counted as held, with its
    /// bytes, and met again it is the same shader.
    #[test]
    fn a_new_container_is_counted_held() {
        let bytes: Vec<u8> = (0..4_096_u32)
            .map(|at| u8::try_from(at % 251).unwrap_or(0))
            .chain(*b"a container counted once")
            .collect();
        let before = kept();
        let first = intern("pixel", &bytes);
        let after = kept();
        assert!(after.containers > before.containers);
        assert!(after.container_bytes >= before.container_bytes + bytes.len() as u64);
        assert!(Arc::ptr_eq(&first, &intern("pixel", &bytes)));
    }
}
