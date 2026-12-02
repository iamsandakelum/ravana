//! The container the PC runtime takes a program in: the program part,
//! feature flags, signatures, pipeline state validation data and the
//! shader hash, under the digest the runtime checks.

use super::signature::{Element, Records, scalars, vectors};
use crate::container::Tag;

/// The shader model programs are written for: 6.6.
pub const MODEL: (u32, u32) = (6, 6);

/// The DXIL version of the shader model: 1.6.
const DXIL_VERSION: u32 = 1 << 8 | 6;

/// The size of the pipeline state validation's runtime information, as
/// validator 1.6 writes it.
const RUNTIME_INFO: usize = 48;

/// The `HASH` part: no shader hash, its flags and digest all zero.
pub const NO_HASH: [u8; 20] = [0; 20];

/// A kind of program.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// Pixel.
    Pixel,
    /// Vertex.
    Vertex,
    /// Geometry.
    Geometry,
    /// Compute.
    Compute,
    /// Mesh.
    Mesh,
}

impl Kind {
    /// The kind's code in the program header and validation data.
    const fn code(self) -> u32 {
        match self {
            Self::Pixel => 0,
            Self::Vertex => 1,
            Self::Geometry => 2,
            Self::Compute => 5,
            Self::Mesh => 13,
        }
    }

    /// The kind's name in the shader model metadata.
    pub const fn model_name(self) -> &'static str {
        match self {
            Self::Pixel => "ps",
            Self::Vertex => "vs",
            Self::Geometry => "gs",
            Self::Compute => "cs",
            Self::Mesh => "ms",
        }
    }
}

/// The program part: a header, then the bitcode.
pub fn program(kind: Kind, bitcode: &[u8]) -> Vec<u8> {
    let size = 24 + bitcode.len().next_multiple_of(4);
    let mut part = Vec::with_capacity(size);
    let version = kind.code() << 16 | MODEL.0 << 4 | MODEL.1;
    part.extend(version.to_le_bytes());
    part.extend(u32::try_from(size / 4).unwrap_or(u32::MAX).to_le_bytes());
    part.extend(b"DXIL");
    part.extend(DXIL_VERSION.to_le_bytes());
    part.extend(16_u32.to_le_bytes());
    part.extend(
        u32::try_from(bitcode.len())
            .unwrap_or(u32::MAX)
            .to_le_bytes(),
    );
    part.extend(bitcode);
    part.resize(size, 0);
    part
}

/// The `SFI0` part: the features a program needs.
pub fn features(flags: u64) -> Vec<u8> {
    flags.to_le_bytes().to_vec()
}

/// A signature with no elements.
pub fn empty_signature() -> Vec<u8> {
    let mut part = 0_u32.to_le_bytes().to_vec();
    part.extend(8_u32.to_le_bytes());
    part
}

/// A resource the program binds by register, as the validation data lists
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoundResource {
    /// The validation data's resource type: 2 constant buffer, 4 raw
    /// shader resource, 7 raw unordered access.
    pub class: u32,
    /// The register space.
    pub space: u32,
    /// The first register.
    pub lower: u32,
    /// The last register.
    pub upper: u32,
    /// The DXIL resource kind.
    pub kind: u32,
}

/// What the pipeline state validation data says of a program.
#[derive(Debug, Clone, Copy)]
pub struct Validation<'a> {
    /// The program's kind.
    pub kind: Kind,
    /// The thread-group size of compute and mesh programs.
    pub threads: [u32; 3],
    /// The wave size the program needs, if it needs one.
    pub wave_size: Option<u32>,
    /// The resources it binds by register.
    pub resources: &'a [BoundResource],
    /// Its input signature.
    pub inputs: &'a [Element],
    /// Its output signature.
    pub outputs: &'a [Element],
    /// A mesh program's primitive output signature.
    pub primitives: &'a [Element],
    /// For pixel programs, whether they write depth; for vertex programs,
    /// whether they write the position.
    pub writes_special: bool,
    /// For pixel programs, whether they run for each sample.
    pub sample_frequency: bool,
    /// For mesh programs, what the validation data says of them besides.
    pub mesh: Option<MeshValidation>,
    /// For geometry programs, the primitives they take and make.
    pub geometry: Option<GeometryValidation>,
}

/// What the pipeline state validation data says of a geometry program
/// beyond other programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GeometryValidation {
    /// The primitive it reads: 1 points, 2 lines, 3 triangles.
    pub input: u32,
    /// The topology it makes: 1 points, 3 line strips, 5 triangle strips.
    pub topology: u32,
    /// The streams it emits to, as a mask.
    pub streams: u32,
    /// The most vertices one invocation emits.
    pub vertices: u16,
}

/// What the pipeline state validation data says of a mesh program beyond
/// other programs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MeshValidation {
    /// The group-shared bytes it uses.
    pub group_shared: u32,
    /// The most vertices a group writes.
    pub vertices: u16,
    /// The most primitives a group writes.
    pub primitives: u16,
    /// The primitive topology: 1 lines, 2 triangles.
    pub topology: u8,
}

/// The `PSV0` part of a program.
pub fn validation(data: &Validation<'_>) -> Vec<u8> {
    let mut part = Vec::new();
    let push = |part: &mut Vec<u8>, value: u32| part.extend(value.to_le_bytes());
    let byte = |value: u32| u8::try_from(value).unwrap_or(u8::MAX);
    push(&mut part, u32::try_from(RUNTIME_INFO).unwrap_or(0));
    let mut info = [0_u8; RUNTIME_INFO];
    info[0] = u8::from(data.writes_special);
    info[1] = u8::from(data.kind == Kind::Pixel && data.sample_frequency);
    let (least, most) = data.wave_size.map_or((0, u32::MAX), |size| (size, size));
    info[16..20].copy_from_slice(&least.to_le_bytes());
    info[20..24].copy_from_slice(&most.to_le_bytes());
    info[24] = byte(data.kind.code());
    info[28] = byte(u32::try_from(data.inputs.len()).unwrap_or(0));
    info[29] = byte(u32::try_from(data.outputs.len()).unwrap_or(0));
    info[31] = byte(vectors(data.inputs));
    info[32] = byte(vectors(data.outputs));
    if let Some(geometry) = data.geometry {
        info[0..4].copy_from_slice(&geometry.input.to_le_bytes());
        info[4..8].copy_from_slice(&geometry.topology.to_le_bytes());
        info[8..12].copy_from_slice(&geometry.streams.to_le_bytes());
        info[12] = u8::from(data.writes_special);
        info[26..28].copy_from_slice(&geometry.vertices.to_le_bytes());
    }
    if let Some(mesh) = data.mesh {
        info[0..4].copy_from_slice(&mesh.group_shared.to_le_bytes());
        info[12..14].copy_from_slice(&mesh.vertices.to_le_bytes());
        info[14..16].copy_from_slice(&mesh.primitives.to_le_bytes());
        info[26] = byte(vectors(data.primitives));
        info[27] = mesh.topology;
        info[30] = byte(u32::try_from(data.primitives.len()).unwrap_or(0));
    }
    for (slot, threads) in info[36..48]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(data.threads)
    {
        slot.copy_from_slice(&threads.to_le_bytes());
    }
    let mut records = Records::new();
    records.add(data.inputs);
    records.add(data.outputs);
    records.add(data.primitives);
    part.extend(info);
    push(&mut part, u32::try_from(data.resources.len()).unwrap_or(0));
    if !data.resources.is_empty() {
        push(&mut part, 24);
        for resource in data.resources {
            for value in [
                resource.class,
                resource.space,
                resource.lower,
                resource.upper,
                resource.kind,
                0,
            ] {
                push(&mut part, value);
            }
        }
    }
    let mut strings = records.strings;
    strings.resize(strings.len().next_multiple_of(4), 0);
    push(&mut part, u32::try_from(strings.len()).unwrap_or(0));
    part.extend(strings);
    push(&mut part, u32::try_from(records.indices.len()).unwrap_or(0));
    for index in &records.indices {
        push(&mut part, *index);
    }
    if !records.elements.is_empty() {
        push(&mut part, 16);
        part.extend(&records.elements);
    }
    for mask in dependencies(data.inputs, data.outputs) {
        push(&mut part, mask);
    }
    part
}

/// The dependency table of a program reading `inputs` and writing
/// `outputs`: a row of masks for every input scalar its registers span,
/// as wide as its output registers. A used input scalar affects every used
/// output scalar; the rest affect none. Empty unless both have registers.
pub fn dependencies(inputs: &[Element], outputs: &[Element]) -> Vec<u32> {
    let rows = vectors(inputs) * 4;
    let words = (vectors(outputs) * 4).div_ceil(32);
    if rows == 0 || words == 0 {
        return Vec::new();
    }
    let (used_inputs, used_outputs) = (scalars(inputs), scalars(outputs));
    (0..rows)
        .flat_map(|row| masks(if row < used_inputs { used_outputs } else { 0 }, words))
        .collect()
}

/// `words` masks with the first `bits` bits set.
pub(crate) fn masks(bits: u32, words: u32) -> impl Iterator<Item = u32> {
    (0..words).map(move |word| match bits.saturating_sub(word * 32) {
        0 => 0,
        set @ 1..32 => (1 << set) - 1,
        _ => u32::MAX,
    })
}

/// The container of `parts`, in order, under its hash.
pub fn build(parts: &[(Tag, &[u8])]) -> Vec<u8> {
    let table = 0x20 + 4 * parts.len();
    let total = table + parts.iter().map(|(_, data)| 8 + data.len()).sum::<usize>();
    let word = |value: usize| u32::try_from(value).unwrap_or(u32::MAX).to_le_bytes();
    let mut out = Vec::with_capacity(total);
    out.extend(b"DXBC");
    out.extend([0; 16]);
    out.extend(1_u16.to_le_bytes());
    out.extend(0_u16.to_le_bytes());
    out.extend(word(total));
    out.extend(word(parts.len()));
    let mut offset = table;
    for (_, data) in parts {
        out.extend(word(offset));
        offset += 8 + data.len();
    }
    for (tag, data) in parts {
        out.extend(tag.0);
        out.extend(word(data.len()));
        out.extend(*data);
    }
    let digest = hash(&out[20..]);
    out[4..20].copy_from_slice(&digest);
    out
}

/// The hash the runtime checks: MD5 over the container from its version
/// on, with the bit count moved to the front of the last block and the
/// byte count, doubled and odd, ending it.
pub fn hash(data: &[u8]) -> [u8; 16] {
    let bits = u32::try_from(data.len())
        .unwrap_or(u32::MAX)
        .wrapping_mul(8);
    let tail_mark = u32::try_from(data.len())
        .unwrap_or(u32::MAX)
        .wrapping_mul(2)
        | 1;
    let (blocks, rest) = data.as_chunks::<64>();
    let mut state = [0x6745_2301_u32, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476];
    for block in blocks {
        digest_block(&mut state, block);
    }
    let mut tail = Vec::with_capacity(128);
    if rest.len() < 56 {
        tail.extend(bits.to_le_bytes());
        tail.extend(rest);
        tail.push(0x80);
        tail.resize(60, 0);
    } else {
        tail.extend(rest);
        tail.push(0x80);
        tail.resize(64, 0);
        tail.extend(bits.to_le_bytes());
        tail.resize(124, 0);
    }
    tail.extend(tail_mark.to_le_bytes());
    for block in tail.as_chunks::<64>().0 {
        digest_block(&mut state, block);
    }
    let mut out = [0; 16];
    for (slot, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(state) {
        slot.copy_from_slice(&word.to_le_bytes());
    }
    out
}

/// The shifts of MD5's rounds.
const SHIFTS: [u32; 16] = [7, 12, 17, 22, 5, 9, 14, 20, 4, 11, 16, 23, 6, 10, 15, 21];

/// MD5's additive constants: the integer parts of |sin(i + 1)| × 2^32.
const SINES: [u32; 64] = [
    0xD76A_A478,
    0xE8C7_B756,
    0x2420_70DB,
    0xC1BD_CEEE,
    0xF57C_0FAF,
    0x4787_C62A,
    0xA830_4613,
    0xFD46_9501,
    0x6980_98D8,
    0x8B44_F7AF,
    0xFFFF_5BB1,
    0x895C_D7BE,
    0x6B90_1122,
    0xFD98_7193,
    0xA679_438E,
    0x49B4_0821,
    0xF61E_2562,
    0xC040_B340,
    0x265E_5A51,
    0xE9B6_C7AA,
    0xD62F_105D,
    0x0244_1453,
    0xD8A1_E681,
    0xE7D3_FBC8,
    0x21E1_CDE6,
    0xC337_07D6,
    0xF4D5_0D87,
    0x455A_14ED,
    0xA9E3_E905,
    0xFCEF_A3F8,
    0x676F_02D9,
    0x8D2A_4C8A,
    0xFFFA_3942,
    0x8771_F681,
    0x6D9D_6122,
    0xFDE5_380C,
    0xA4BE_EA44,
    0x4BDE_CFA9,
    0xF6BB_4B60,
    0xBEBF_BC70,
    0x289B_7EC6,
    0xEAA1_27FA,
    0xD4EF_3085,
    0x0488_1D05,
    0xD9D4_D039,
    0xE6DB_99E5,
    0x1FA2_7CF8,
    0xC4AC_5665,
    0xF429_2244,
    0x432A_FF97,
    0xAB94_23A7,
    0xFC93_A039,
    0x655B_59C3,
    0x8F0C_CC92,
    0xFFEF_F47D,
    0x8584_5DD1,
    0x6FA8_7E4F,
    0xFE2C_E6E0,
    0xA301_4314,
    0x4E08_11A1,
    0xF753_7E82,
    0xBD3A_F235,
    0x2AD7_D2BB,
    0xEB86_D391,
];

/// Folds one 64-byte block into the MD5 state.
fn digest_block(state: &mut [u32; 4], block: &[u8; 64]) {
    let mut words = [0_u32; 16];
    for (word, bytes) in words.iter_mut().zip(block.as_chunks::<4>().0) {
        *word = u32::from_le_bytes(*bytes);
    }
    let [mut a, mut b, mut c, mut d] = *state;
    for (round, &sine) in SINES.iter().enumerate() {
        let (mixed, pick) = match round / 16 {
            0 => ((b & c) | (!b & d), round),
            1 => ((d & b) | (!d & c), (5 * round + 1) % 16),
            2 => (b ^ c ^ d, (3 * round + 5) % 16),
            _ => (c ^ (b | !d), (7 * round) % 16),
        };
        let turned = a
            .wrapping_add(mixed)
            .wrapping_add(sine)
            .wrapping_add(words[pick])
            .rotate_left(SHIFTS[(round / 16) * 4 + round % 4]);
        (a, b, c, d) = (d, b.wrapping_add(turned), b, c);
    }
    for (word, value) in state.iter_mut().zip([a, b, c, d]) {
        *word = word.wrapping_add(value);
    }
}

#[cfg(test)]
mod tests {
    use super::{dependencies, digest_block, hash};
    use crate::dxil::signature::{Component, Element, Interpolation, Semantic};

    /// An element named `name` at `row` from `column`, `columns` wide.
    fn element(name: &str, row: u32, column: u8, columns: u8) -> Element {
        Element {
            name: name.to_owned(),
            index: row,
            semantic: Semantic::Arbitrary,
            component: Component::F32,
            interpolation: Interpolation::Linear,
            rows: 1,
            columns,
            start: Some((row, column)),
            used: (1 << columns) - 1,
        }
    }

    /// A row for every input scalar the registers span, as wide as the
    /// output registers; the used inputs affect the used outputs and the
    /// rest nothing.
    #[test]
    fn marks_used_dependencies() {
        let inputs = [element("A", 0, 0, 2), element("B", 1, 0, 1)];
        let outputs = [element("C", 0, 0, 4), element("D", 1, 0, 2)];
        let table = dependencies(&inputs, &outputs);
        assert_eq!(table, [0x3F, 0x3F, 0x3F, 0x3F, 0x3F, 0, 0, 0]);
        let mut wide: Vec<Element> = (0..9).map(|row| element("E", row, 0, 4)).collect();
        wide[8].columns = 1;
        let table = dependencies(&inputs[..1], &wide);
        assert_eq!(table.len(), 4 * 2);
        assert_eq!(table[..4], [u32::MAX, 1, u32::MAX, 1]);
        assert_eq!(table[4..], [0; 4]);
        assert_eq!(dependencies(&[], &outputs), []);
        assert_eq!(dependencies(&inputs, &[]), []);
    }

    /// The block function is MD5's: "abc" with standard padding.
    #[test]
    fn digests_like_md5() {
        let mut block = [0_u8; 64];
        block[..3].copy_from_slice(b"abc");
        block[3] = 0x80;
        block[56] = 24;
        let mut state = [0x6745_2301_u32, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476];
        digest_block(&mut state, &block);
        let digest: Vec<u8> = state.iter().flat_map(|word| word.to_le_bytes()).collect();
        assert_eq!(
            digest,
            [
                0x90, 0x01, 0x50, 0x98, 0x3C, 0xD2, 0x4F, 0xB0, 0xD6, 0x96, 0x3F, 0x7D, 0x28, 0xE1,
                0x7F, 0x72
            ]
        );
        assert_ne!(hash(b"abc"), hash(b"abd"));
    }
}
