//! The PC programs of pipelines' stages. Each stage names a container by
//! the digest in its `HASH` part; the container's native program of that
//! stage is translated once, shared by every pipeline using it, and kept
//! on disk.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use ravana_shader::container::{Container, Tag};
use ravana_shader::dxil::container::Kind;
use ravana_shader::native::{self, Program, RootParameter, Stage, StageIo};
use ravana_shader::signature::{Signature, Signatures};
use ravana_shader::translate::{self, StaticSampler};
use ravana_shader::{isa, pack};

use crate::pipeline::why::Why;
use crate::pipeline::{cache, keep, library};

/// A stage's program translated for the PC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Translated {
    /// The PC program's container.
    pub(crate) dxil: Vec<u8>,
    /// Its kind.
    pub(crate) kind: Kind,
    /// The samplers it builds from constants, in context slot order.
    pub(crate) samplers: Vec<StaticSampler>,
    /// Where its root parameters arrive.
    pub(crate) layout: Vec<RootParameter>,
    /// Whether it reads its own code's address.
    pub(crate) reads_code: bool,
    /// The native code it reads by address; empty unless `reads_code`.
    pub(crate) code: Arc<[u8]>,
    /// The user-data dword its spilled root parameters start at, which a
    /// table in title memory holds from its first dword, the table's address
    /// in user-data dwords 0 and 1; 0 when it spills none.
    pub(crate) spill_from: u8,
    /// The console's thread-group size of a compute program, which turns a
    /// dispatch counted in threads into groups; zeros for other kinds.
    pub(crate) group: [u32; 3],
}

/// The parts of a compute pipeline the game passed, for a stage whose
/// container the archive lacks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ComputeParts {
    /// The dispatch registers.
    pub(crate) packet: Vec<u8>,
    /// The native code.
    pub(crate) code: Vec<u8>,
    /// The code's metadata.
    pub(crate) metadata: Vec<u8>,
}

/// Where a stage's container comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    /// The game's archive, by the stage's digest.
    Archive,
    /// A copy of the container the call passed.
    Passed(Arc<[u8]>),
}

/// A stage of a pipeline, before translation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StageSource {
    /// The hardware stage of the program wanted.
    pub(crate) stage: Stage,
    /// The digest of the container's `HASH` part.
    pub(crate) digest: [u8; 16],
    /// Where the container comes from.
    pub(crate) source: Source,
    /// For a deserialized compute stage, its own parts.
    pub(crate) fallback: Option<Arc<ComputeParts>>,
}

/// One translation shared between pipelines, made once.
type Shared = Arc<OnceLock<Result<Arc<Translated>, Why>>>;

/// Translations by container digest and stage.
type Programs = HashMap<([u8; 16], Stage), Shared>;

/// Every translation asked for this run.
static PROGRAMS: Mutex<Option<Programs>> = Mutex::new(None);

/// The translation of `source`'s program, made on first use: from disk
/// when kept, otherwise translated now and kept.
///
/// # Errors
///
/// Returns why the stage has no PC program.
pub(crate) fn translated(source: &StageSource) -> Result<Arc<Translated>, Why> {
    let shared = {
        let mut programs = PROGRAMS.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            programs
                .get_or_insert_with(HashMap::new)
                .entry((source.digest, source.stage))
                .or_default(),
        )
    };
    shared.get_or_init(|| make(source).map(Arc::new)).clone()
}

/// Programs translated this run, taken from disk, and refused.
static COUNTS: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// Programs translated this run, taken from disk, and refused by the
/// translator, now or before.
pub(crate) fn counts() -> [u64; 3] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// Translates `source`'s program, or takes its kept translation.
fn make(source: &StageSource) -> Result<Translated, Why> {
    keep::stage(source);
    if let Some(kept) = cache::load(&source.digest, source.stage) {
        COUNTS[1].fetch_add(1, Ordering::Relaxed);
        if kept.is_err() {
            COUNTS[2].fetch_add(1, Ordering::Relaxed);
        }
        return kept.map_err(Why::Translation);
    }
    let (program, signatures) = program_of(source)?;
    let result = translate::translate(&program, &signatures)
        .map(|translation| {
            if !translation.endless.is_empty() {
                tracing::warn!(target: "pipelines", program = format_args!("{:032x}", u128::from_be_bytes(source.digest)), at = ?translation.endless, "a program's code goes round a loop forever on one path, which would hang the console; the PC ends it there");
            }
            let reads_code = reads_code(&program);
            Translated {
                dxil: translation.container,
                kind: translation.kind,
                samplers: translation.samplers,
                layout: program.layout.clone(),
                reads_code,
                code: if reads_code {
                    Arc::from(program.code.as_slice())
                } else {
                    Arc::from(Vec::new())
                },
                spill_from: spill_from(&program),
                group: match &program.io {
                    StageIo::Compute(dispatch) => dispatch.threads,
                    _ => [0; 3],
                },
            }
        })
        .map_err(|refusal| refusal.to_string());
    cache::store(&source.digest, source.stage, &result);
    COUNTS[if result.is_ok() { 0 } else { 2 }].fetch_add(1, Ordering::Relaxed);
    result.map_err(Why::Translation)
}

/// The user-data dword `program`'s spilled root parameters start at: its
/// stage's user-data registers, 16 for compute and 32 for the others, when
/// a parameter lies at or past them and the registers it starts with hold
/// the table's address; 0 otherwise.
fn spill_from(program: &Program) -> u8 {
    let (registers, held) = match &program.io {
        StageIo::Compute(dispatch) => (16, Some(dispatch.user_sgprs())),
        StageIo::Vertex(vertex) => (32, Some(vertex.user_sgprs)),
        StageIo::Mesh(mesh) => (32, Some(mesh.user_sgprs)),
        _ => (32, None),
    };
    let spills = program
        .layout
        .iter()
        .any(|parameter| parameter.dwords > 0 && parameter.user_data >= registers);
    if spills && held.is_none_or(|held| held >= 2) {
        registers
    } else {
        0
    }
}

/// Whether `program` reads its own code's address: through
/// `s_getpc_b64`, or the fetch call that leaves it in `s[4:5]`.
fn reads_code(program: &Program) -> bool {
    isa::decode(&program.patched_code()).is_ok_and(|instructions| {
        instructions.iter().any(|instruction| {
            instruction
                .op()
                .is_some_and(|op| matches!(op.name, "s_getpc_b64" | "s_swappc_b64"))
        })
    })
}

/// The signatures a container's parts hold, empty where it has none.
///
/// # Errors
///
/// Returns why a signature part does not read.
fn signatures_of(container: &Container<'_>) -> Result<Signatures, Why> {
    let read = |tag: Tag| -> Result<Signature, Why> {
        container
            .part(tag)
            .map(Signature::parse)
            .transpose()
            .map(Option::unwrap_or_default)
            .map_err(|error| Why::Program(error.to_string()))
    };
    Ok(Signatures {
        input: read(Tag::ISG1)?,
        output: read(Tag::OSG1)?,
        primitive: read(Tag::PSG1)?,
    })
}

/// The console output signature of `source`'s stage, from its container.
///
/// # Errors
///
/// Returns why the container or its program does not read.
pub(crate) fn outputs(source: &StageSource) -> Result<Signature, Why> {
    program_of(source).map(|(_, signatures)| signatures.output)
}

/// The native program of `source`'s stage and its container's signatures.
///
/// # Errors
///
/// Returns why there is none.
fn program_of(source: &StageSource) -> Result<(Program, Signatures), Why> {
    let bytes: Cow<'_, [u8]> = match &source.source {
        Source::Passed(bytes) => Cow::Borrowed(bytes),
        Source::Archive => {
            match library::wait().and_then(|library| library.container(&source.digest)) {
                Some(Ok(bytes)) => Cow::Owned(bytes),
                Some(Err(error)) => return Err(Why::Program(error.to_string())),
                None => return fallback(source),
            }
        }
    };
    let container = Container::parse(&bytes).map_err(|error| Why::Program(error.to_string()))?;
    let signatures = signatures_of(&container)?;
    let part = [Tag::DXIL, Tag::STAT, Tag::ACCC]
        .into_iter()
        .find_map(|tag| container.part(tag))
        .ok_or(Why::Program(String::from("a container without a program")))?;
    let program = native::programs(part)
        .map_err(|error| Why::Program(error.to_string()))?
        .into_iter()
        .find(|program| program.stage == source.stage)
        .ok_or_else(|| {
            Why::Program(format!(
                "a container without a {} program",
                source.stage.name()
            ))
        })?;
    Ok((program, signatures))
}

/// The program of a compute stage made from the parts the game passed,
/// for a container the archive lacks.
///
/// # Errors
///
/// Returns why there is none.
fn fallback(source: &StageSource) -> Result<(Program, Signatures), Why> {
    let parts = source
        .fallback
        .as_ref()
        .ok_or(Why::Container(source.stage))?;
    let program = pack::compute_program(&parts.packet, &parts.code, &parts.metadata)
        .map_err(|error| Why::Program(error.to_string()))?;
    Ok((program, Signatures::default()))
}

/// The digest of the container `bytes`: its `HASH` part's, or for a
/// container without one the first 16 bytes of its BLAKE3 hash.
pub(crate) fn digest_of(bytes: &[u8]) -> [u8; 16] {
    if let Some(Ok(digest)) = ravana_shader::container::hash_in_prefix(bytes) {
        return digest;
    }
    let hash = blake3::hash(bytes);
    let mut digest = [0; 16];
    digest.copy_from_slice(&hash.as_bytes()[..16]);
    digest
}

/// Copies of passed containers by digest and size, held weakly.
type Copies = HashMap<([u8; 16], usize), std::sync::Weak<[u8]>>;

/// Copies of passed containers the archive lacks, shared while some
/// pipeline still holds them.
static PASSED: Mutex<Option<Copies>> = Mutex::new(None);

/// Where the container `bytes`, of digest `digest`, will be read from: the
/// archive when it is indexed and holds it, otherwise a copy shared with
/// every other pipeline passing the same container.
pub(crate) fn source_of(bytes: &[u8], digest: [u8; 16]) -> Source {
    if library::ready().is_some_and(|library| library.contains(&digest)) {
        return Source::Archive;
    }
    let mut passed = PASSED.lock().unwrap_or_else(PoisonError::into_inner);
    let passed = passed.get_or_insert_with(HashMap::new);
    if let Some(shared) = passed
        .get(&(digest, bytes.len()))
        .and_then(std::sync::Weak::upgrade)
    {
        return Source::Passed(shared);
    }
    let shared: Arc<[u8]> = Arc::from(bytes);
    passed.retain(|_, weak| weak.strong_count() > 0);
    passed.insert((digest, bytes.len()), Arc::downgrade(&shared));
    Source::Passed(shared)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ravana_shader::native::Stage;

    use super::{ComputeParts, Source, StageSource, digest_of, source_of, translated};
    use crate::pipeline::why::Why;

    /// Containers passed twice share one copy; a stage without container
    /// or parts is refused for want of its container.
    #[test]
    fn shares_and_refuses() {
        let bytes = vec![7_u8; 300];
        let digest = digest_of(&bytes);
        let (Source::Passed(first), Source::Passed(second)) =
            (source_of(&bytes, digest), source_of(&bytes, digest))
        else {
            panic!("a container the archive lacks is copied");
        };
        assert!(Arc::ptr_eq(&first, &second));
        let missing = StageSource {
            stage: Stage::Cs,
            digest: [0xEE; 16],
            source: Source::Passed(Arc::from(vec![0_u8; 4])),
            fallback: None,
        };
        assert!(matches!(translated(&missing), Err(Why::Program(_))));
        let parts = StageSource {
            fallback: Some(Arc::new(ComputeParts {
                packet: vec![0; 4],
                code: Vec::new(),
                metadata: Vec::new(),
            })),
            ..missing
        };
        assert!(translated(&parts).is_err());
    }
}
