//! Pipelines as Ravana keeps them: one per key, whichever call and however
//! often the game made it. A worker builds each from its description: the
//! stages' programs translated, the PC pipeline made, and what each
//! stage's context needs at a draw or dispatch.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_shader::dxil::container::Kind as ProgramKind;
use windows::Win32::Graphics::Direct3D12::ID3D12PipelineState;

use crate::pipeline::describe::{Description, Key, Kind, Method};
use crate::pipeline::program::{self, Translated};
use crate::pipeline::recipe::{Recipe, StageInfo, tail};
use crate::pipeline::state::Topology;
use crate::pipeline::why::Why;
use crate::pipeline::{pso, root, workers};

/// A built pipeline: what draws and dispatches need of it.
#[derive(Debug)]
pub(crate) struct Built {
    /// The PC pipeline.
    pub(crate) pipeline: ID3D12PipelineState,
    /// Its stages, in the order of the description: the compute, vertex
    /// or mesh program, then any pixel program.
    pub(crate) stages: Vec<StageInfo>,
    /// The primitives it draws.
    pub(crate) topology: Topology,
}

/// How long the parts of a build took.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Timing {
    /// Translating or loading the programs.
    pub(crate) programs: Duration,
    /// Making the PC pipeline.
    pub(crate) pipeline: Duration,
}

/// Microseconds draws and dispatches have waited for pipelines since the
/// last [`take_frame_wait`].
static FRAME_WAIT: AtomicU64 = AtomicU64::new(0);

/// The microseconds draws and dispatches waited for pipelines since the
/// last call: a frame's, called once a frame.
pub(crate) fn take_frame_wait() -> u64 {
    FRAME_WAIT.swap(0, Ordering::Relaxed)
}

/// A pipeline the game made.
#[derive(Debug)]
pub(crate) struct Pipeline {
    /// What it runs.
    kind: Kind,
    /// Its identity.
    key: Key,
    /// The method that first made it.
    method: Method,
    /// What it is built from, kept so pipelines can be made from it with
    /// parts of its state changed; `None` for pipelines never built.
    description: Option<Arc<Description>>,
    /// The built pipeline, or why there is none.
    built: OnceLock<Result<Built, Why>>,
    /// Whether a worker has taken it.
    taken: AtomicBool,
    /// Whether a draw or dispatch waits for it.
    wanted: AtomicBool,
}

impl Pipeline {
    /// A pipeline of `description` that `method` made.
    fn new(method: Method, description: Description) -> Self {
        Self {
            kind: description.kind,
            key: description.key,
            method,
            description: Some(Arc::new(description)),
            built: OnceLock::new(),
            taken: AtomicBool::new(false),
            wanted: AtomicBool::new(false),
        }
    }

    /// A pipeline `method` made that is never built, for `why`.
    pub(crate) fn refused(method: Method, kind: Kind, why: Why) -> Arc<Self> {
        let pipeline = Self {
            kind,
            key: [0; 32],
            method,
            description: None,
            built: OnceLock::new(),
            taken: AtomicBool::new(true),
            wanted: AtomicBool::new(false),
        };
        let _ = pipeline.built.set(Err(why));
        Arc::new(pipeline)
    }

    /// A pipeline of `kind` built already as `built`, for tests.
    #[cfg(test)]
    pub(crate) fn ready(kind: Kind, built: Built) -> Arc<Self> {
        let pipeline = Self {
            kind,
            key: [0x7E; 32],
            method: Method::Graphics,
            description: None,
            built: OnceLock::new(),
            taken: AtomicBool::new(true),
            wanted: AtomicBool::new(false),
        };
        let _ = pipeline.built.set(Ok(built));
        Arc::new(pipeline)
    }

    /// What it runs.
    pub(crate) const fn kind(&self) -> Kind {
        self.kind
    }

    /// Its identity.
    pub(crate) const fn key(&self) -> &Key {
        &self.key
    }

    /// The method that first made it.
    pub(crate) const fn method(&self) -> Method {
        self.method
    }

    /// The built pipeline or why there is none, if a worker is done with
    /// it; never waits.
    pub(crate) fn built(&self) -> Option<&Result<Built, Why>> {
        self.built.get()
    }

    /// The built pipeline or why there is none, waiting for a worker to
    /// finish it first, ahead of every pipeline nothing waits for.
    #[cfg(test)]
    pub(crate) fn wait(self: &Arc<Self>) -> &Result<Built, Why> {
        if let Some(built) = self.built.get() {
            return built;
        }
        if !self.wanted.swap(true, Ordering::AcqRel) {
            workers::want(self);
        }
        self.built.wait()
    }

    /// The built pipeline or why there is none, waiting up to `timeout`
    /// for a worker to finish it, ahead of every pipeline nothing waits
    /// for; `None` when it is still being built then. The time waited
    /// counts towards the frame's.
    pub(crate) fn wait_for(self: &Arc<Self>, timeout: Duration) -> Option<&Result<Built, Why>> {
        if let Some(built) = self.built.get() {
            return Some(built);
        }
        if !self.wanted.swap(true, Ordering::AcqRel) {
            workers::want(self);
        }
        let started = Instant::now();
        let mut pause = Duration::from_micros(50);
        let built = loop {
            if let Some(built) = self.built.get() {
                break Some(built);
            }
            if started.elapsed() >= timeout {
                break None;
            }
            std::thread::sleep(pause);
            pause = (pause * 2).min(Duration::from_millis(2));
        };
        let waited = u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX);
        FRAME_WAIT.fetch_add(waited, Ordering::Relaxed);
        built
    }

    /// Whether a draw or dispatch waits for it.
    pub(crate) fn is_wanted(&self) -> bool {
        self.wanted.load(Ordering::Acquire)
    }

    /// Takes it for building; `None` when a worker has it already.
    pub(crate) fn take(&self) -> Option<Arc<Description>> {
        if self.taken.swap(true, Ordering::AcqRel) {
            return None;
        }
        self.description.clone()
    }

    /// What it is built from, if it is built at all.
    pub(crate) fn description(&self) -> Option<&Description> {
        self.description.as_deref()
    }

    /// Builds it from `description`, taken by [`Pipeline::take`]; how long
    /// it took.
    pub(crate) fn build(&self, description: &Description) -> Timing {
        let mut timing = Timing::default();
        let result = build(description, &mut timing);
        let _ = self.built.set(result);
        timing
    }
}

/// Builds the PC pipeline of `description`, timing its parts in `timing`.
///
/// # Errors
///
/// Returns why there is none.
fn build(description: &Description, timing: &mut Timing) -> Result<Built, Why> {
    let started = Instant::now();
    let translated = description
        .stages
        .iter()
        .map(program::translated)
        .collect::<Result<Vec<_>, _>>();
    timing.programs = started.elapsed();
    let translated = translated?;
    let started = Instant::now();
    let geometry = rectangles(description, &translated);
    timing.programs += started.elapsed();
    let geometry = geometry?;
    let host = crate::host::host().ok_or(Why::Device)?;
    let roots = root::roots().ok_or(Why::Device)?;
    let first = translated.first().ok_or(Why::Described("no program"))?;
    let parameters = match description.kind {
        Kind::Compute => expect(first, ProgramKind::Compute, &[root::COMPUTE])?,
        Kind::Vertex => expect(first, ProgramKind::Vertex, &[root::VERTEX, root::PIXEL])?,
        Kind::Mesh => expect(first, ProgramKind::Mesh, &[root::MESH, root::PIXEL])?,
    };
    if let Some(pixel) = translated.get(1)
        && pixel.kind != ProgramKind::Pixel
    {
        return Err(Why::Program(String::from("a pixel stage of another kind")));
    }
    let started = Instant::now();
    let made = match (&description.state, description.kind) {
        (_, Kind::Compute) => pso::compute(host.device(), roots, &first.dxil),
        (Some(state), _) => pso::graphics(
            host.device(),
            roots,
            pso::Programs {
                main: &first.dxil,
                kind: first.kind,
                geometry: geometry.as_deref(),
                pixel: translated.get(1).map(|pixel| pixel.dxil.as_slice()),
            },
            state,
        ),
        (None, _) => Err(Why::Described("no fixed-function state")),
    };
    timing.pipeline = started.elapsed();
    let pipeline = made?;
    let stages = translated
        .iter()
        .zip(parameters)
        .zip(&description.stages)
        .map(|((translated, &parameter), source)| stage_info(translated, parameter, source.digest))
        .collect();
    Ok(Built {
        pipeline,
        stages,
        topology: description
            .state
            .as_ref()
            .map_or(Topology::Undefined, |state| state.topology),
    })
}

/// The geometry program completing the rectangles of a vertex pipeline
/// drawing rectangle lists, from its stages' programs `translated`; none
/// for other pipelines.
///
/// # Errors
///
/// Returns why there is none for a pipeline that needs one.
fn rectangles(
    description: &Description,
    translated: &[Arc<Translated>],
) -> Result<Option<Vec<u8>>, Why> {
    let drawn = description
        .state
        .as_ref()
        .is_some_and(|state| state.topology == Topology::Rectangle);
    if description.kind != Kind::Vertex || !drawn {
        return Ok(None);
    }
    let (Some(source), Some(vertex)) = (description.stages.first(), translated.first()) else {
        return Err(Why::Described("no program"));
    };
    let console = program::outputs(source)?;
    let pixel = translated.get(1).map(|pixel| pixel.dxil.as_slice());
    ravana_shader::translate::rectangles(&vertex.dxil, &console, pixel)
        .map(Some)
        .map_err(|refusal| Why::Translation(refusal.to_string()))
}

/// The root parameters of a pipeline whose first program is
/// `translated`, which must be of `kind`.
///
/// # Errors
///
/// Returns why not when it is of another kind.
fn expect<'a>(
    translated: &Translated,
    kind: ProgramKind,
    parameters: &'a [u32],
) -> Result<&'a [u32], Why> {
    if translated.kind == kind {
        Ok(parameters)
    } else {
        Err(Why::Program(String::from("a program of another kind")))
    }
}

/// What a stage's context needs, for `translated`, the program of the
/// container of `digest`, bound at root parameter `parameter`.
fn stage_info(translated: &Translated, parameter: u32, digest: [u8; 16]) -> StageInfo {
    let (recipe, skipped) = Recipe::of(&translated.layout, translated.spill_from);
    if !skipped.is_empty() {
        workers::note_skipped(&skipped, &digest);
    }
    StageInfo {
        parameter,
        recipe,
        tail: tail(&translated.samplers, |sampler| {
            crate::sampler::static_index(sampler.words, sampler.compare)
        }),
        reads_code: translated.reads_code,
        code: Arc::clone(&translated.code),
        code_address: OnceLock::new(),
        digest,
        layout: Arc::from(translated.layout.as_slice()),
    }
}

/// A hasher for keys, which are already hashes: their first eight bytes.
#[derive(Debug, Default)]
struct KeyHash(u64);

impl Hasher for KeyHash {
    /// The hash.
    fn finish(&self) -> u64 {
        self.0
    }

    /// Takes the first eight bytes written.
    fn write(&mut self, bytes: &[u8]) {
        if let Some(first) = bytes.first_chunk::<8>() {
            self.0 = u64::from_le_bytes(*first);
        }
    }
}

/// The pipelines of one shard of keys.
type Shard = Mutex<Option<HashMap<Key, Arc<Pipeline>, BuildHasherDefault<KeyHash>>>>;

/// Every pipeline made, by key, in shards so threads making pipelines
/// at once rarely wait on each other.
static REGISTRY: [Shard; 64] = [const { Mutex::new(None) }; 64];

/// The pipeline of `description`, which `method` made: the one made
/// before under its key, or a new one queued for building. Whether it is
/// new.
pub(crate) fn intern(method: Method, description: Description) -> (Arc<Pipeline>, bool) {
    let key = description.key;
    let shard = &REGISTRY[usize::from(key[8] & 63)];
    let mut pipelines = shard.lock().unwrap_or_else(PoisonError::into_inner);
    let pipelines = pipelines.get_or_insert_with(HashMap::default);
    if let Some(pipeline) = pipelines.get(&key) {
        return (Arc::clone(pipeline), false);
    }
    let pipeline = Arc::new(Pipeline::new(method, description));
    pipelines.insert(key, Arc::clone(&pipeline));
    (pipeline, true)
}

/// How many pipelines have been made, all keys.
pub(crate) fn count() -> usize {
    REGISTRY
        .iter()
        .map(|shard| {
            shard
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .map_or(0, HashMap::len)
        })
        .sum()
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use ravana_shader::native::Stage;

    use super::intern;
    use crate::pipeline::describe::{Description, Kind, Method};
    use crate::pipeline::program::{ComputeParts, Source, StageSource};
    use crate::pipeline::recipe::tests::console_root;
    use crate::pipeline::recipe::{Op, RootInputs};
    use crate::pipeline::root;
    use crate::pipeline::state::Topology;

    /// A compute program's parts: 64 threads a group in waves of 32, two
    /// user registers holding root constants of parameter 3, and code that
    /// only ends.
    pub(crate) fn compute_parts() -> ComputeParts {
        let mut packet = vec![0_u8; 0x1c];
        packet[0x0c..0x12].copy_from_slice(&[64, 0, 1, 0, 1, 0]);
        packet[0x12] = 1 << 4;
        packet[0x18..0x1c].copy_from_slice(&(2_u32 << 1).to_le_bytes());
        let code = 0xBF81_0000_u32.to_le_bytes().to_vec();
        let mut metadata: Vec<u8> = [0x403_u32, 0x4c, 1, 0, 0, 0x40]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        let mut resource = vec![0_u8; 32];
        resource[0] = 0x41;
        resource[4] = 2;
        resource[0x14] = 2;
        resource[0x16] = 3;
        metadata.extend(resource);
        let mut digest = vec![0x43_u8, 0, 0, 0];
        digest.resize(32, 0);
        metadata.extend(digest);
        ComputeParts {
            packet,
            code,
            metadata,
        }
    }

    /// A metadata record of a resource of `kind` (0 view, 2 constants, 3
    /// writable view) reaching the program as root kind `root` (0
    /// constants, 1 descriptor) of `dwords` dwords at user-data dword
    /// `user`, from root slot `slot`.
    fn resource(kind: u8, root: u8, dwords: u8, user: u8, slot: u8) -> Vec<u8> {
        let mut record = vec![0_u8; 32];
        record[0] = 0x41;
        record[4] = kind;
        record[5] = root;
        record[0x14] = dwords;
        record[0x15] = user;
        record[0x16] = slot;
        record
    }

    /// A compute program's parts, in one wave of 32, that reads a root
    /// view at user data 16 and 16 root constants at user data 20 as the
    /// console's driver spills them, from the table whose address its
    /// first two user registers hold, and writes the constants where the
    /// view points.
    pub(crate) fn spilling_parts() -> ComputeParts {
        let mut packet = vec![0_u8; 0x1c];
        packet[0x0c..0x12].copy_from_slice(&[32, 0, 1, 0, 1, 0]);
        packet[0x12] = 1 << 4;
        packet[0x18..0x1c].copy_from_slice(&(4_u32 << 1).to_le_bytes());
        let mut words: Vec<u32> = vec![
            0x8703_FF01,
            0x0000_00FF,
            0xBE82_0300,
            0xF404_0101,
            0xFA00_0000,
            0xF410_0201,
            0xFA00_0010,
            0xBF8C_C07F,
            0x7E04_0280,
        ];
        for index in 0..16 {
            words.extend([0x7E02_0208 + index, 0xDC70_8000 + 4 * index, 0x0004_0102]);
        }
        words.push(0xBF81_0000);
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let dwords = u32::try_from(words.len()).unwrap();
        let mut metadata: Vec<u8> = [0x403_u32, 0x4c, dwords, 0, 0, 0x40]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        metadata.extend(resource(3, 1, 4, 16, 0));
        metadata.extend(resource(2, 0, 16, 20, 1));
        let mut digest = vec![0x43_u8, 0, 0, 0];
        digest.resize(32, 0);
        metadata.extend(digest);
        ComputeParts {
            packet,
            code,
            metadata,
        }
    }

    /// A compute pipeline made from a stage's own parts is built by a
    /// worker when a dispatch waits for it, with what its context needs.
    /// Skipped without a Direct3D 12 device.
    #[test]
    fn builds_compute_pipelines() {
        let Some(_card) = crate::host::card() else {
            return;
        };
        let key = [0xC5; 32];
        let description = Description {
            kind: Kind::Compute,
            key,
            stages: vec![StageSource {
                stage: Stage::Cs,
                digest: [0x5A; 16],
                source: Source::Archive,
                fallback: Some(Arc::new(compute_parts())),
            }],
            state: None,
        };
        let (pipeline, new) = intern(Method::DeserializeCompute, description.clone());
        assert!(new);
        let (again, new) = intern(Method::DeserializeCompute, description);
        assert!(!new && Arc::ptr_eq(&pipeline, &again));
        let built = pipeline.wait().as_ref().unwrap();
        assert_eq!((pipeline.kind(), pipeline.key()), (Kind::Compute, &key));
        assert!(pipeline.built().is_some());
        assert_eq!(built.topology, Topology::Undefined);
        assert!(unsafe { built.pipeline.GetCachedBlob() }.is_ok());
        let stage = &built.stages[0];
        assert_eq!(stage.parameter, root::COMPUTE);
        assert_eq!(stage.code.len(), 0);
        assert_eq!(
            stage.recipe.ops(),
            &[Op::Constants {
                user: 0,
                slot: 3,
                offset: 0,
                count: 2
            }]
        );
        let root = console_root();
        let mut constants = [0_u32; 64];
        constants[4] = 0xAB;
        constants[5] = 0xCD;
        let inputs = RootInputs {
            root: &root,
            arguments: &[0; 64],
            constants: &constants,
            view_heap: 0,
            sampler_heap: 0,
        };
        let context = stage.context(&inputs, 0, 0);
        assert_eq!(&context[..2], &[0xAB, 0xCD]);
        assert_eq!(context[32], 1);
    }
}
