//! What the game's pipeline creation calls describe, read from its memory
//! during the call: the stages, the fixed-function state, and a key equal
//! for equal pipelines, so a pipeline created twice is built once.
//!
//! `DeserializeGraphicsPipelineStateX` (0x1c8) takes a root signature,
//! then pointer and size pairs: the register image, the metadata, and per
//! stage slot (PS VS GS ES HS LS FS) its code and metadata. The compute
//! form (0x218) has the register image, metadata and one stage. Both are
//! the pipeline pack's own bytes; each stage's metadata names its shader
//! container by digest. `CreatePipelineState` (0x2b0) takes a stream of
//! parts numbered as the PC numbers them but for amplification (23) and
//! mesh (24) programs; the other creation calls take the PC's
//! descriptions. Their programs are shader containers.

use std::ffi::{CStr, CString};
use std::sync::Arc;

use ravana_shader::native::Stage;
use ravana_shader::pack::stage_digest;

use crate::pipeline::program::{ComputeParts, Source, StageSource, digest_of, source_of};
use crate::pipeline::state::{
    self, GraphicsState, InputElement, Topology, blend_from_bytes, depth_from_bytes,
    rasterizer_from_bytes,
};
use crate::pipeline::why::Why;

/// A pipeline's identity.
pub(crate) type Key = [u8; 32];

/// The largest register image or metadata believed to occur.
const MOST_BLOB: usize = 1 << 16;

/// The largest native code or container believed to occur.
const MOST_CODE: usize = 64 << 20;

/// The largest pipeline state stream believed to occur.
const MOST_STREAM: usize = 1 << 16;

/// The most input elements a layout holds.
const MOST_INPUTS: usize = 32;

/// The longest semantic name read.
const MOST_NAME: usize = 256;

/// What a pipeline runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Kind {
    /// A compute program.
    Compute,
    /// A vertex program and maybe a pixel program.
    Vertex,
    /// A mesh program and maybe a pixel program.
    Mesh,
}

impl Kind {
    /// Its code in keys.
    const fn code(self) -> u8 {
        match self {
            Self::Compute => 0,
            Self::Vertex => 1,
            Self::Mesh => 2,
        }
    }
}

/// The device methods that make pipelines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Method {
    /// `CreateGraphicsPipelineState`.
    Graphics,
    /// `CreateComputePipelineState`.
    Compute,
    /// `DeserializeGraphicsPipelineStateX`.
    DeserializeGraphics,
    /// `CreateComputePipelineStateX`.
    ComputeX,
    /// `DeserializeComputePipelineStateX`.
    DeserializeCompute,
    /// `CreatePipelineState`.
    Stream,
    /// Device method 0x1b8: a pipeline made from another with parts of its
    /// state changed.
    Derived,
}

/// How many methods make pipelines.
pub(crate) const METHODS: usize = 7;

impl Method {
    /// Every method, in table order.
    pub(crate) const ALL: [Self; METHODS] = [
        Self::Graphics,
        Self::Compute,
        Self::DeserializeGraphics,
        Self::ComputeX,
        Self::DeserializeCompute,
        Self::Stream,
        Self::Derived,
    ];

    /// Its place in [`Method::ALL`].
    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Graphics => 0,
            Self::Compute => 1,
            Self::DeserializeGraphics => 2,
            Self::ComputeX => 3,
            Self::DeserializeCompute => 4,
            Self::Stream => 5,
            Self::Derived => 6,
        }
    }

    /// What its pipelines run, as far as the method alone says: compute
    /// for the compute methods, a vertex program otherwise.
    pub(crate) const fn runs(self) -> Kind {
        match self {
            Self::Compute | Self::ComputeX | Self::DeserializeCompute => Kind::Compute,
            Self::Graphics | Self::DeserializeGraphics | Self::Stream | Self::Derived => {
                Kind::Vertex
            }
        }
    }

    /// Its byte offset in the device's table.
    pub(crate) const fn slot(self) -> u32 {
        match self {
            Self::Graphics => 0x50,
            Self::Compute => 0x58,
            Self::DeserializeGraphics => 0x1c8,
            Self::ComputeX => 0x1f0,
            Self::DeserializeCompute => 0x218,
            Self::Stream => 0x2b0,
            Self::Derived => 0x1b8,
        }
    }
}

/// What a creation call describes.
#[derive(Debug, Clone)]
pub(crate) struct Description {
    /// What the pipeline runs.
    pub(crate) kind: Kind,
    /// Its identity.
    pub(crate) key: Key,
    /// Its stages: the compute, vertex or mesh program, then any pixel
    /// program.
    pub(crate) stages: Vec<StageSource>,
    /// Its fixed-function state, for graphics pipelines.
    pub(crate) state: Option<GraphicsState>,
}

/// `size` bytes of the game's at `address`, `None` when null, empty or
/// larger than `most`.
///
/// # Safety
///
/// A non-null `address` holds `size` readable bytes.
unsafe fn bytes<'a>(address: u64, size: u64, most: usize) -> Option<&'a [u8]> {
    let size = usize::try_from(size)
        .ok()
        .filter(|&size| size > 0 && size <= most)?;
    let address = usize::try_from(address)
        .ok()
        .filter(|&address| address != 0)?;
    Some(unsafe { std::slice::from_raw_parts(std::ptr::with_exposed_provenance(address), size) })
}

/// The little-endian `u64` of `bytes` at `at`, 0 past the end.
fn long(bytes: &[u8], at: usize) -> u64 {
    bytes
        .get(at..at + 8)
        .and_then(|field| field.try_into().ok())
        .map_or(0, u64::from_le_bytes)
}

/// The little-endian `u32` of `bytes` at `at`, 0 past the end.
fn word(bytes: &[u8], at: usize) -> u32 {
    state::word(bytes, at).unwrap_or(0)
}

/// A key hasher fed with length-prefixed parts.
struct KeyHasher(blake3::Hasher);

impl KeyHasher {
    /// A hasher for keys of `domain`.
    fn new(domain: &[u8], kind: Kind) -> Self {
        let mut hasher = blake3::Hasher::new();
        hasher.update(domain);
        hasher.update(&[kind.code()]);
        Self(hasher)
    }

    /// Feeds `part`, its length first.
    fn part(&mut self, part: &[u8]) {
        self.0
            .update(&u64::try_from(part.len()).unwrap_or(u64::MAX).to_le_bytes());
        self.0.update(part);
    }

    /// The key.
    fn key(&self) -> Key {
        *self.0.finalize().as_bytes()
    }
}

/// The pointer and size pair of the description `words` at word `at`.
fn pair(words: &[u64], at: usize) -> (u64, u64) {
    (
        words.get(at).copied().unwrap_or(0),
        words.get(at + 1).copied().unwrap_or(0),
    )
}

/// The description of `DeserializeGraphicsPipelineStateX`'s `desc`.
///
/// # Errors
///
/// Returns why it is not taken; the game then makes the pipeline from its
/// shader containers instead.
///
/// # Safety
///
/// `desc` is the game's 0x108-byte description, its pairs naming its own
/// bytes.
pub(crate) unsafe fn deserialized_graphics(desc: *const u8) -> Result<Description, Why> {
    let words: [u64; 33] = unsafe { desc.cast::<[u64; 33]>().read_unaligned() };
    let (address, size) = pair(&words, 1);
    let packet =
        unsafe { bytes(address, size, MOST_BLOB) }.ok_or(Why::Described("no register image"))?;
    let (address, size) = pair(&words, 3);
    let metadata =
        unsafe { bytes(address, size, MOST_BLOB) }.ok_or(Why::Described("no metadata"))?;
    let mut digests = [None; 7];
    for (slot, digest) in digests.iter_mut().enumerate() {
        let (code, code_size) = pair(&words, 5 + 4 * slot);
        if code == 0 || code_size == 0 {
            continue;
        }
        let (address, size) = pair(&words, 7 + 4 * slot);
        let stage_metadata = unsafe { bytes(address, size, MOST_BLOB) }
            .ok_or(Why::Described("a stage without metadata"))?;
        *digest =
            Some(stage_digest(stage_metadata).ok_or(Why::Described("a stage without its digest"))?);
    }
    if digests[3..6].iter().any(Option::is_some) {
        return Err(Why::Described("tessellation or export programs"));
    }
    let (kind, main) = match (digests[2], digests[1]) {
        (Some(mesh), _) => (Kind::Mesh, StageSource::archive(Stage::Ms, mesh)),
        (None, Some(vertex)) => (Kind::Vertex, StageSource::archive(Stage::Vs, vertex)),
        (None, None) => return Err(Why::Described("no vertex or mesh program")),
    };
    let mut stages = vec![main];
    if let Some(pixel) = digests[0] {
        stages.push(StageSource::archive(Stage::Ps, pixel));
    }
    let state = state::from_registers(packet, metadata).map_err(Why::State)?;
    let mut hasher = KeyHasher::new(b"ravana-pso-1", kind);
    hasher.part(packet);
    hasher.part(metadata);
    for digest in digests {
        hasher.part(digest.as_ref().map_or(&[][..], |digest| &digest[..]));
    }
    Ok(Description {
        kind,
        key: hasher.key(),
        stages,
        state: Some(state),
    })
}

impl StageSource {
    /// A stage whose container the archive holds.
    fn archive(stage: Stage, digest: [u8; 16]) -> Self {
        Self {
            stage,
            digest,
            source: Source::Archive,
            fallback: None,
        }
    }
}

/// The description of `DeserializeComputePipelineStateX`'s `desc`.
///
/// # Errors
///
/// Returns why it is not taken; the game then makes the pipeline from its
/// shader container instead.
///
/// # Safety
///
/// `desc` is the game's description, its pairs naming its own bytes.
pub(crate) unsafe fn deserialized_compute(desc: *const u8) -> Result<Description, Why> {
    let words: [u64; 9] = unsafe { desc.cast::<[u64; 9]>().read_unaligned() };
    let read = |at: usize, most: usize| {
        let (address, size) = pair(&words, at);
        unsafe { bytes(address, size, most) }
    };
    let packet = read(1, MOST_BLOB).ok_or(Why::Described("no dispatch registers"))?;
    let metadata = read(3, MOST_BLOB).ok_or(Why::Described("no metadata"))?;
    let code = read(5, MOST_CODE).ok_or(Why::Described("no compute code"))?;
    let stage_metadata = read(7, MOST_BLOB).ok_or(Why::Described("no compute metadata"))?;
    let digest =
        stage_digest(stage_metadata).ok_or(Why::Described("a stage without its digest"))?;
    let fallback = Some(Arc::new(ComputeParts {
        packet: packet.to_vec(),
        code: code.to_vec(),
        metadata: stage_metadata.to_vec(),
    }));
    let mut hasher = KeyHasher::new(b"ravana-pso-1", Kind::Compute);
    hasher.part(packet);
    hasher.part(metadata);
    hasher.part(&digest);
    Ok(Description {
        kind: Kind::Compute,
        key: hasher.key(),
        stages: vec![StageSource {
            stage: Stage::Cs,
            digest,
            source: Source::Archive,
            fallback,
        }],
        state: None,
    })
}

/// The programs of a container-made pipeline, as shader containers.
#[derive(Debug, Default)]
struct Programs<'a> {
    /// The vertex program.
    vertex: Option<&'a [u8]>,
    /// The pixel program.
    pixel: Option<&'a [u8]>,
    /// The mesh program.
    mesh: Option<&'a [u8]>,
    /// The compute program.
    compute: Option<&'a [u8]>,
    /// Whether hull, domain, geometry or amplification programs are set.
    others: bool,
}

/// The program a bytecode description of the game's at `at` in `bytes`
/// names.
///
/// # Safety
///
/// The description's pointer, when not null, holds its size in bytes.
unsafe fn program<'a>(bytes: &[u8], at: usize) -> Option<&'a [u8]> {
    unsafe { self::bytes(long(bytes, at), long(bytes, at + 8), MOST_CODE) }
}

/// The description of a container-made pipeline of `programs` and
/// `state`.
///
/// # Errors
///
/// Returns why it cannot be built.
fn container_made(
    programs: &Programs<'_>,
    state: Option<GraphicsState>,
) -> Result<Description, Why> {
    if programs.others {
        return Err(Why::Described(
            "hull, domain, geometry or amplification programs",
        ));
    }
    let (kind, main, main_stage) = match (programs.compute, programs.mesh, programs.vertex) {
        (Some(compute), _, _) => (Kind::Compute, compute, Stage::Cs),
        (None, Some(mesh), _) => (Kind::Mesh, mesh, Stage::Ms),
        (None, None, Some(vertex)) => (Kind::Vertex, vertex, Stage::Vs),
        (None, None, None) => return Err(Why::Described("no program")),
    };
    let mut hasher = KeyHasher::new(b"ravana-pso-c1", kind);
    let mut stages = Vec::new();
    let pixel = programs.pixel.filter(|_| kind != Kind::Compute);
    for (bytes, stage) in [(Some(main), main_stage), (pixel, Stage::Ps)] {
        let Some(bytes) = bytes else {
            continue;
        };
        let digest = digest_of(bytes);
        hasher.part(&digest);
        hasher.part(&u64::try_from(bytes.len()).unwrap_or(0).to_le_bytes());
        stages.push(StageSource {
            stage,
            digest,
            source: source_of(bytes, digest),
            fallback: None,
        });
    }
    let state = if kind == Kind::Compute { None } else { state };
    if let Some(state) = &state {
        let mut canonical = Vec::with_capacity(1024);
        state.canonical(&mut canonical);
        hasher.part(&canonical);
    }
    Ok(Description {
        kind,
        key: hasher.key(),
        stages,
        state,
    })
}

/// The description of `CreateComputePipelineState`'s or
/// `CreateComputePipelineStateX`'s `desc`: a root signature, then the
/// compute program's bytecode.
///
/// # Errors
///
/// Returns why it cannot be built.
///
/// # Safety
///
/// `desc` is the game's description, its bytecode naming its own bytes.
pub(crate) unsafe fn compute(desc: *const u8) -> Result<Description, Why> {
    let head: [u8; 24] = unsafe { desc.cast::<[u8; 24]>().read_unaligned() };
    let programs = Programs {
        compute: unsafe { program(&head, 8) },
        ..Programs::default()
    };
    container_made(&programs, None)
}

/// A semantic name of the game's at `address`.
///
/// # Safety
///
/// `address` is null or a NUL-terminated string.
unsafe fn name(address: u64) -> Option<CString> {
    let address = usize::try_from(address)
        .ok()
        .filter(|&address| address != 0)?;
    let start: *const u8 = std::ptr::with_exposed_provenance(address);
    let length = (0..MOST_NAME).find(|&offset| {
        let at = unsafe { start.add(offset) };
        let byte = unsafe { at.read() };
        byte == 0
    })?;
    let bytes = unsafe { std::slice::from_raw_parts(start, length + 1) };
    CStr::from_bytes_with_nul(bytes).ok().map(CStr::to_owned)
}

/// The input layout of the game's `count` elements at `address`.
///
/// # Errors
///
/// Returns why it does not read.
///
/// # Safety
///
/// `address` holds `count` element descriptions of 32 bytes.
unsafe fn layout(address: u64, count: u64) -> Result<Vec<InputElement>, Why> {
    let count = usize::try_from(count).unwrap_or(usize::MAX);
    if count == 0 {
        return Ok(Vec::new());
    }
    if count > MOST_INPUTS {
        return Err(Why::Described("too many input elements"));
    }
    let elements = unsafe { bytes(address, u64::try_from(count * 32).unwrap_or(0), MOST_BLOB) }
        .ok_or(Why::Described("an input layout it cannot read"))?;
    elements
        .as_chunks::<32>()
        .0
        .iter()
        .map(|element| {
            Ok(InputElement {
                name: unsafe { name(long(element, 0)) }
                    .ok_or(Why::Described("an input element without a name"))?,
                index: word(element, 8),
                format: word(element, 12),
                slot: word(element, 16),
                offset: word(element, 20),
                per_instance: word(element, 24) == 1,
                step_rate: word(element, 28),
            })
        })
        .collect()
}

/// The size of a stream part of type `kind`, its type included, and where
/// its value starts; `None` for a type not known.
const fn stream_part(kind: u32) -> Option<(usize, usize)> {
    Some(match kind {
        0 => (16, 8),
        1..=6 | 12 | 19 | 23 | 24 => (24, 8),
        7 => (40, 8),
        8 => (336, 4),
        9 | 13 | 14 | 16 | 18 | 20 => (8, 4),
        10 => (48, 4),
        11 => (56, 4),
        15 => (40, 4),
        17 => (16, 4),
        21 => (64, 4),
        22 => (32, 8),
        _ => return None,
    })
}

/// The description of `CreatePipelineState`'s `desc`: a stream size and a
/// pointer to the stream.
///
/// # Errors
///
/// Returns why it cannot be built.
///
/// # Safety
///
/// `desc` is the game's description, its stream and every pointer in it
/// naming the game's own bytes.
pub(crate) unsafe fn stream(desc: *const u8) -> Result<Description, Why> {
    let head: [u64; 2] = unsafe { desc.cast::<[u64; 2]>().read_unaligned() };
    let stream =
        unsafe { bytes(head[1], head[0], MOST_STREAM) }.ok_or(Why::Described("an empty stream"))?;
    let mut programs = Programs::default();
    let mut state = GraphicsState::default();
    let mut at = 0;
    while at + 8 <= stream.len() {
        let kind = word(stream, at);
        let (size, value) = stream_part(kind).ok_or(Why::Described("a stream part not known"))?;
        let part = stream
            .get(at..at + size)
            .ok_or(Why::Described("a stream cut short"))?;
        let value = &part[value..];
        match kind {
            1 => programs.vertex = unsafe { program(value, 0) },
            2 => programs.pixel = unsafe { program(value, 0) },
            3..=5 | 23 => programs.others |= unsafe { program(value, 0) }.is_some(),
            6 => programs.compute = unsafe { program(value, 0) },
            24 => programs.mesh = unsafe { program(value, 0) },
            7 if word(value, 8) != 0 => return Err(Why::Described("stream output")),
            22 if word(value, 0) != 0 => return Err(Why::Described("view instancing")),
            _ => unsafe { read_part(&mut state, kind, value) }?,
        }
        at += size;
    }
    container_made(&programs, Some(state))
}

/// Takes stream part `kind`, whose value is `value`, into `state`.
///
/// # Errors
///
/// Returns why it does not read.
///
/// # Safety
///
/// Pointers in `value` name the game's own bytes.
unsafe fn read_part(state: &mut GraphicsState, kind: u32, value: &[u8]) -> Result<(), Why> {
    let unread = Why::Described("a stream part it cannot read");
    match kind {
        8 => state.blend = blend_from_bytes(value).ok_or(unread)?,
        9 => state.sample_mask = word(value, 0),
        10 => state.rasterizer = rasterizer_from_bytes(value).ok_or(unread)?,
        11 => state.depth = depth_from_bytes(value, false).ok_or(unread)?,
        21 => state.depth = depth_from_bytes(value, true).ok_or(unread)?,
        12 => state.inputs = unsafe { layout(long(value, 0), u64::from(word(value, 8))) }?,
        13 => state.strip_cut = word(value, 0),
        14 => state.topology = Topology::from_raw(word(value, 0)),
        15 => {
            for (index, target) in state.targets.iter_mut().enumerate() {
                *target = word(value, 4 * index);
            }
            state.target_count = word(value, 32).min(8);
        }
        16 => state.depth_format = word(value, 0),
        17 => state.samples = (word(value, 0), word(value, 4)),
        _ => {}
    }
    Ok(())
}

/// The description of `CreateGraphicsPipelineState`'s `desc`, the PC's
/// graphics pipeline description.
///
/// # Errors
///
/// Returns why it cannot be built.
///
/// # Safety
///
/// `desc` is the game's 0x290-byte description, its pointers naming its
/// own bytes.
pub(crate) unsafe fn graphics(desc: *const u8) -> Result<Description, Why> {
    let bytes: [u8; 0x290] = unsafe { desc.cast::<[u8; 0x290]>().read_unaligned() };
    let programs = Programs {
        vertex: unsafe { program(&bytes, 0x08) },
        pixel: unsafe { program(&bytes, 0x18) },
        others: [0x28, 0x38, 0x48]
            .into_iter()
            .any(|at| unsafe { program(&bytes, at) }.is_some()),
        ..Programs::default()
    };
    if word(&bytes, 0x60) != 0 {
        return Err(Why::Described("stream output"));
    }
    let unread = Why::Described("a description it cannot read");
    let mut state = GraphicsState {
        blend: blend_from_bytes(&bytes[0x78..0x1c0]).ok_or(unread.clone())?,
        sample_mask: word(&bytes, 0x1c0),
        rasterizer: rasterizer_from_bytes(&bytes[0x1c4..0x1f0]).ok_or(unread.clone())?,
        depth: depth_from_bytes(&bytes[0x1f0..0x224], false).ok_or(unread)?,
        inputs: unsafe { layout(long(&bytes, 0x228), u64::from(word(&bytes, 0x230))) }?,
        strip_cut: word(&bytes, 0x238),
        topology: Topology::from_raw(word(&bytes, 0x23c)),
        target_count: word(&bytes, 0x240).min(8),
        depth_format: word(&bytes, 0x264),
        samples: (word(&bytes, 0x268), word(&bytes, 0x26c)),
        ..GraphicsState::default()
    };
    for (index, target) in state.targets.iter_mut().enumerate() {
        *target = word(&bytes, 0x244 + 4 * index);
    }
    container_made(&programs, Some(state))
}

#[cfg(test)]
mod tests {
    use super::{Kind, deserialized_graphics, stream};
    use crate::pipeline::state::tests::{metadata, packet};
    use crate::pipeline::why::Why;

    /// Graphics stage metadata whose digest record names `digest`.
    pub(crate) fn stage_metadata(digest: [u8; 16]) -> Vec<u8> {
        let mut out: Vec<u8> = [2_u32, 0x24, 16, 0x40]
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        let mut record = vec![0x43_u8, 0, 0, 0];
        record.extend(digest);
        record.resize(32, 0);
        out.extend(record);
        out
    }

    /// A 0x1c8 description of `packet`, `metadata` and the pixel and
    /// vertex stages of digests `pixel` and `vertex`.
    fn description(packet: &[u8], metadata: &[u8], stages: &[(usize, &[u8], &[u8])]) -> [u64; 33] {
        let mut words = [0_u64; 33];
        words[1] = packet.as_ptr() as u64;
        words[2] = packet.len() as u64;
        words[3] = metadata.as_ptr() as u64;
        words[4] = metadata.len() as u64;
        for &(slot, code, stage_metadata) in stages {
            words[5 + 4 * slot] = code.as_ptr() as u64;
            words[6 + 4 * slot] = code.len() as u64;
            words[7 + 4 * slot] = stage_metadata.as_ptr() as u64;
            words[8 + 4 * slot] = stage_metadata.len() as u64;
        }
        words
    }

    /// Equal descriptions give equal keys; another register image another
    /// key; missing stages and unexpressible state are refused.
    #[test]
    fn keys_deserialized_pipelines() {
        let image = packet(&[]);
        let meta = metadata();
        let code = [0_u8; 64];
        let pixel = stage_metadata([1; 16]);
        let vertex = stage_metadata([2; 16]);
        let stages = [(0, &code[..], &pixel[..]), (1, &code[..], &vertex[..])];
        let words = description(&image, &meta, &stages);
        let first = unsafe { deserialized_graphics(words.as_ptr().cast()) }.unwrap();
        let again = unsafe { deserialized_graphics(words.as_ptr().cast()) }.unwrap();
        assert_eq!(first.kind, Kind::Vertex);
        assert_eq!(first.key, again.key);
        assert_eq!(first.stages.len(), 2);
        assert_eq!(first.stages[1].digest, [1; 16]);
        let other = packet(&[(0x2c, 2)]);
        let words = description(&other, &meta, &stages);
        let second = unsafe { deserialized_graphics(words.as_ptr().cast()) }.unwrap();
        assert_ne!(first.key, second.key);
        let words = description(&image, &meta, &stages[..1]);
        assert_eq!(
            unsafe { deserialized_graphics(words.as_ptr().cast()) }.err(),
            Some(Why::Described("no vertex or mesh program"))
        );
        let culled = packet(&[(0x2c, 3)]);
        let words = description(&culled, &meta, &stages);
        assert_eq!(
            unsafe { deserialized_graphics(words.as_ptr().cast()) }.err(),
            Some(Why::State("both faces culled"))
        );
    }

    /// A stream of a vertex and a pixel container and state parts reads,
    /// and the same stream twice gives one key.
    #[test]
    fn reads_streams() {
        let vertex = [1_u8; 100];
        let pixel = [2_u8; 120];
        let mut bytes = vec![0_u8; 0x2b0];
        let mut put = |at: usize, value: u64, wide: bool| {
            if wide {
                bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
            } else {
                bytes[at..at + 4].copy_from_slice(&u32::try_from(value).unwrap().to_le_bytes());
            }
        };
        for (at, kind) in [
            (0x00, 0),
            (0x10, 1),
            (0x28, 2),
            (0x40, 3),
            (0x58, 4),
            (0x70, 5),
            (0x88, 8),
            (0x1d8, 9),
            (0x1e0, 10),
            (0x210, 21),
            (0x250, 17),
            (0x260, 12),
            (0x278, 14),
            (0x280, 15),
            (0x2a8, 16),
        ] {
            put(at, kind, false);
        }
        put(0x18, vertex.as_ptr() as u64, true);
        put(0x20, vertex.len() as u64, true);
        put(0x30, pixel.as_ptr() as u64, true);
        put(0x38, pixel.len() as u64, true);
        put(0x1dc, u64::from(u32::MAX), false);
        put(0x1e4, 3, false);
        put(0x1e8, 1, false);
        put(0x254, 1, false);
        put(0x27c, 3, false);
        put(0x284, 28, false);
        put(0x2a4, 1, false);
        let head = [bytes.len() as u64, bytes.as_ptr() as u64];
        let first = unsafe { stream(head.as_ptr().cast()) }.unwrap();
        let again = unsafe { stream(head.as_ptr().cast()) }.unwrap();
        assert_eq!(first.kind, Kind::Vertex);
        assert_eq!(first.key, again.key);
        assert_eq!(first.stages.len(), 2);
        let state = first.state.unwrap();
        assert_eq!((state.targets[0], state.target_count), (28, 1));
        assert_eq!(state.samples, (1, 0));
        bytes[0x284] = 10;
        let head = [bytes.len() as u64, bytes.as_ptr() as u64];
        let changed = unsafe { stream(head.as_ptr().cast()) }.unwrap();
        assert_ne!(changed.key, first.key);
    }
}
