//! The game's pipeline pack: every pipeline the console's driver built for
//! the game, serialized as the device's `Deserialize*PipelineStateX`
//! methods take it back. The game's shader archive holds it as a run of
//! zlib streams, each at a multiple of 16 bytes.
//!
//! ```text
//! header   0x80 B: "PS\0\x09", char[32] driver build, char[36] compiler,
//!          +0x48 u64 database fingerprint, +0x50 u32 graphics records,
//!          compute records, blobs, programs, blob bytes, program bytes
//! graphics 0x70 B: u64 key, u32 packet blob, u32 metadata blob, u64 vertex
//!          or mesh program hash, u64 pipeline hash, u64 depth-stencil,
//!          rasterizer and blend state hashes, 7 × {u32 program, u32
//!          metadata blob} in slot order PS VS GS ES HS LS fetch
//! compute  0x18 B: u64 program hash, u32 packet blob, u32 metadata blob,
//!          u32 program, u32 metadata blob
//! tables   blobs, then programs: u32 offset, u32 size each
//! data     blob bytes, then program bytes
//! ```
//!
//! Absent indices are `0xFFFFFFFF`. A stage's metadata ends in a record of
//! tag 0x43 whose 16 bytes are the digest in the `HASH` part of the shader
//! container the stage was compiled from.

use zlib_rs::{Inflate, InflateFlush, Status};

pub mod city;
pub mod derived;
pub mod description;
pub mod effects;
pub mod states;
pub mod stream;

use crate::{ShaderError, native, span, u32_at, u64_at};

/// The pack's first bytes.
pub const MAGIC: [u8; 4] = *b"PS\0\x09";

/// The header's size.
const HEADER: usize = 0x80;

/// A graphics record's size.
const GRAPHICS: usize = 0x70;

/// A compute record's size.
const COMPUTE: usize = 0x18;

/// An absent index.
const NONE: u32 = u32::MAX;

/// The most a stream of the archive's run inflates to.
const CHUNK: usize = 1 << 17;

/// The most the whole pack is believed to inflate to.
const LARGEST: usize = 1 << 30;

/// A metadata record's size.
const RECORD: usize = 32;

/// The tag of the record carrying the container's digest.
const DIGEST_TAG: u8 = 0x43;

/// A graphics record's stage slots, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Slot {
    /// The pixel program.
    Pixel,
    /// The vertex program.
    Vertex,
    /// The geometry slot, which holds mesh programs.
    Geometry,
    /// The export slot, never used.
    Export,
    /// The hull slot, never used.
    Hull,
    /// The local slot, never used.
    Local,
    /// The fetch program a vertex program calls.
    Fetch,
}

impl Slot {
    /// Every slot, in record order.
    pub const ALL: [Self; 7] = [
        Self::Pixel,
        Self::Vertex,
        Self::Geometry,
        Self::Export,
        Self::Hull,
        Self::Local,
        Self::Fetch,
    ];

    /// The slot's short name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pixel => "PS",
            Self::Vertex => "VS",
            Self::Geometry => "GS",
            Self::Export => "ES",
            Self::Hull => "HS",
            Self::Local => "LS",
            Self::Fetch => "FS",
        }
    }
}

/// The counts the header states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    /// Graphics records.
    pub graphics: usize,
    /// Compute records.
    pub compute: usize,
    /// Blobs.
    pub blobs: usize,
    /// Programs.
    pub programs: usize,
}

/// One table of `(offset, size)` entries into its data.
#[derive(Debug, Clone, Copy)]
struct Table<'a> {
    /// The entries.
    entries: &'a [u8],
    /// The data they point into.
    data: &'a [u8],
}

impl<'a> Table<'a> {
    /// Entry `index`, `None` when absent or out of reach.
    fn get(&self, index: u32) -> Option<&'a [u8]> {
        if index == NONE {
            return None;
        }
        let at = usize::try_from(index).ok()?.checked_mul(8)?;
        let offset = usize::try_from(u32_at(self.entries, at).ok()?).ok()?;
        let size = usize::try_from(u32_at(self.entries, at + 4).ok()?).ok()?;
        span(self.data, offset, size)
    }

    /// How many entries it has.
    fn len(&self) -> usize {
        self.entries.len() / 8
    }
}

/// One stage of a record: its native code and its metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stage<'a> {
    /// The GFX10 code.
    pub code: &'a [u8],
    /// Its metadata; empty where the record has none.
    pub metadata: &'a [u8],
}

/// A graphics pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Graphics<'a> {
    /// The engine's own key.
    pub key: u64,
    /// The hash of the vertex or mesh program's shader.
    pub shader_hash: u64,
    /// The hash of the whole pipeline.
    pub pipeline_hash: u64,
    /// The hash of its depth-stencil state.
    pub depth_stencil_hash: u64,
    /// The hash of its rasterizer state.
    pub rasterizer_hash: u64,
    /// The hash of its blend state.
    pub blend_hash: u64,
    /// The register image.
    pub packet: &'a [u8],
    /// Formats, topology, samples and input layout.
    pub metadata: &'a [u8],
    /// The stages, in [`Slot::ALL`] order.
    pub stages: [Option<Stage<'a>>; 7],
}

/// A compute pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Compute<'a> {
    /// The hash of its program's shader.
    pub shader_hash: u64,
    /// The dispatch registers.
    pub packet: &'a [u8],
    /// The pipeline's metadata.
    pub metadata: &'a [u8],
    /// The program.
    pub stage: Stage<'a>,
}

/// A parsed pack, every table entry checked to lie in its data.
#[derive(Debug, Clone, Copy)]
pub struct Pack<'a> {
    /// The graphics records.
    graphics: &'a [u8],
    /// The compute records.
    compute: &'a [u8],
    /// The blob table.
    blobs: Table<'a>,
    /// The program table.
    programs: Table<'a>,
}

impl<'a> Pack<'a> {
    /// Parses the inflated pack `data`.
    ///
    /// # Errors
    ///
    /// Returns [`ShaderError::Malformed`] when the data is not a pack or
    /// refers outside itself.
    pub fn parse(data: &'a [u8]) -> Result<Self, ShaderError> {
        if !data.starts_with(&MAGIC) {
            return Err(ShaderError::Malformed("not a pipeline pack"));
        }
        let count = |at: usize| -> Result<usize, ShaderError> {
            usize::try_from(u32_at(data, at)?)
                .map_err(|_| ShaderError::Malformed("a pack count is out of reach"))
        };
        let mut at = HEADER;
        let mut take = |len: Option<usize>| -> Result<&'a [u8], ShaderError> {
            let part = len
                .and_then(|len| span(data, at, len))
                .ok_or(ShaderError::Malformed("the pack is cut short"))?;
            at += part.len();
            Ok(part)
        };
        let graphics = take(count(0x50)?.checked_mul(GRAPHICS))?;
        let compute = take(count(0x54)?.checked_mul(COMPUTE))?;
        let blob_entries = take(count(0x58)?.checked_mul(8))?;
        let program_entries = take(count(0x5c)?.checked_mul(8))?;
        let blob_data = take(Some(count(0x60)?))?;
        let program_data = take(Some(count(0x64)?))?;
        let pack = Self {
            graphics,
            compute,
            blobs: Table {
                entries: blob_entries,
                data: blob_data,
            },
            programs: Table {
                entries: program_entries,
                data: program_data,
            },
        };
        pack.check()?;
        Ok(pack)
    }

    /// Checks that every table entry and record index is in reach, so the
    /// iterators never meet a broken one.
    fn check(&self) -> Result<(), ShaderError> {
        let within = |table: &Table<'_>| {
            (0..table.len()).all(|index| {
                u32::try_from(index)
                    .ok()
                    .and_then(|index| table.get(index))
                    .is_some()
            })
        };
        if !within(&self.blobs) || !within(&self.programs) {
            return Err(ShaderError::Malformed("a pack table points past its data"));
        }
        let blob = |index: u32| self.blobs.get(index).is_some();
        let optional_blob = |index: u32| index == NONE || blob(index);
        let program = |index: u32| index == NONE || self.programs.get(index).is_some();
        for record in self.graphics.as_chunks::<GRAPHICS>().0 {
            let word = |at: usize| u32_at(record, at).unwrap_or(0);
            let stages = (0..7)
                .all(|slot| program(word(0x38 + 8 * slot)) && optional_blob(word(0x3c + 8 * slot)));
            if !blob(word(8)) || !blob(word(12)) || !stages {
                return Err(ShaderError::Malformed(
                    "a graphics record points past the pack",
                ));
            }
        }
        for record in self.compute.as_chunks::<COMPUTE>().0 {
            let word = |at: usize| u32_at(record, at).unwrap_or(0);
            let present = self.programs.get(word(16)).is_some();
            if !blob(word(8)) || !blob(word(12)) || !present || !optional_blob(word(20)) {
                return Err(ShaderError::Malformed(
                    "a compute record points past the pack",
                ));
            }
        }
        Ok(())
    }

    /// The counts of records and table entries.
    pub fn counts(&self) -> Counts {
        Counts {
            graphics: self.graphics.len() / GRAPHICS,
            compute: self.compute.len() / COMPUTE,
            blobs: self.blobs.len(),
            programs: self.programs.len(),
        }
    }

    /// The stage at program `program` with metadata blob `metadata`.
    fn stage(&self, program: u32, metadata: u32) -> Option<Stage<'a>> {
        Some(Stage {
            code: self.programs.get(program)?,
            metadata: self.blobs.get(metadata).unwrap_or_default(),
        })
    }

    /// Every graphics record, in pack order.
    pub fn graphics(&self) -> impl Iterator<Item = Graphics<'a>> + '_ {
        self.graphics
            .as_chunks::<GRAPHICS>()
            .0
            .iter()
            .map(|record| {
                let word = |at: usize| u32_at(record, at).unwrap_or(NONE);
                let long = |at: usize| u64_at(record, at).unwrap_or(0);
                Graphics {
                    key: long(0),
                    shader_hash: long(0x10),
                    pipeline_hash: long(0x18),
                    depth_stencil_hash: long(0x20),
                    rasterizer_hash: long(0x28),
                    blend_hash: long(0x30),
                    packet: self.blobs.get(word(8)).unwrap_or_default(),
                    metadata: self.blobs.get(word(12)).unwrap_or_default(),
                    stages: std::array::from_fn(|slot| {
                        self.stage(word(0x38 + 8 * slot), word(0x3c + 8 * slot))
                    }),
                }
            })
    }

    /// Every compute record, in pack order.
    pub fn compute(&self) -> impl Iterator<Item = Compute<'a>> + '_ {
        self.compute.as_chunks::<COMPUTE>().0.iter().map(|record| {
            let word = |at: usize| u32_at(record, at).unwrap_or(NONE);
            Compute {
                shader_hash: u64_at(record, 0).unwrap_or(0),
                packet: self.blobs.get(word(8)).unwrap_or_default(),
                metadata: self.blobs.get(word(12)).unwrap_or_default(),
                stage: self.stage(word(16), word(20)).unwrap_or(Stage {
                    code: &[],
                    metadata: &[],
                }),
            }
        })
    }
}

/// The 16-byte digest a stage's metadata ends with: the `HASH` digest of
/// the shader container the stage was compiled from. Graphics stage
/// metadata has a 16-byte header (version 2), compute metadata a 24-byte
/// one (0x403); 32-byte records follow.
pub fn stage_digest(metadata: &[u8]) -> Option<[u8; 16]> {
    let start = match u32_at(metadata, 0).ok()? {
        2 => 0x10,
        0x403 => 0x18,
        _ => return None,
    };
    metadata
        .get(start..)?
        .as_chunks::<RECORD>()
        .0
        .iter()
        .find(|record| record[0] == DIGEST_TAG)
        .and_then(|record| record.get(4..20))
        .and_then(|digest| digest.try_into().ok())
}

/// The native program a compute pipeline's own parts describe: its
/// dispatch registers `packet`, its `code` and the code's `metadata`. For
/// stages whose container the archive lacks; they make the `FSPX` part a
/// container carries such a program in.
///
/// # Errors
///
/// Returns a [`ShaderError`] when the parts do not read as a program.
pub fn compute_program(
    packet: &[u8],
    code: &[u8],
    metadata: &[u8],
) -> Result<native::Program, ShaderError> {
    native::programs(&compute_part(packet, code, metadata)?)?
        .into_iter()
        .next()
        .ok_or(ShaderError::Malformed("compute parts hold no program"))
}

/// The `FSPX` part a compute pipeline's own parts make, as a container
/// would carry their program: its dispatch registers `packet`, its `code`
/// and the code's `metadata`.
///
/// # Errors
///
/// Returns a [`ShaderError`] when the metadata does not read or the code
/// is shorter than it says.
pub fn compute_part(packet: &[u8], code: &[u8], metadata: &[u8]) -> Result<Vec<u8>, ShaderError> {
    let dwords = usize::try_from(u32_at(metadata, 8)?)
        .map_err(|_| ShaderError::Malformed("compute code is out of reach"))?;
    let code = dwords
        .checked_mul(4)
        .and_then(|len| code.get(..len))
        .ok_or(ShaderError::Malformed(
            "compute code is shorter than its metadata says",
        ))?;
    let entries = [(0_u32, packet), (6, code), (7, metadata)];
    let table = 0x10 + 16 * entries.len();
    let mut part = b"FSPX".to_vec();
    part.extend(1_u32.to_le_bytes());
    part.extend(3_u32.to_le_bytes());
    part.extend(0_u32.to_le_bytes());
    let mut offset = table;
    for (kind, data) in entries {
        for value in [kind, to_u32(offset)?, to_u32(data.len())?, 0] {
            part.extend(value.to_le_bytes());
        }
        offset += data.len();
    }
    for (_, data) in entries {
        part.extend_from_slice(data);
    }
    let size = to_u32(part.len())?;
    part[12..16].copy_from_slice(&size.to_le_bytes());
    Ok(part)
}

/// `value` as a `u32`.
fn to_u32(value: usize) -> Result<u32, ShaderError> {
    u32::try_from(value).map_err(|_| ShaderError::Malformed("compute parts are too large"))
}

/// One zlib stream of `file` at `at`: what it inflates to, and how many
/// bytes it takes; `None` unless it ends within [`CHUNK`] bytes of output.
fn stream_at(file: &[u8], at: usize, out: &mut [u8]) -> Option<(usize, usize)> {
    let mut inflate = Inflate::new(true, 15);
    let status = inflate
        .decompress(file.get(at..)?, out, InflateFlush::NoFlush)
        .ok()?;
    (status == Status::StreamEnd).then(|| {
        (
            usize::try_from(inflate.total_out()).unwrap_or(0),
            usize::try_from(inflate.total_in()).unwrap_or(0),
        )
    })
}

/// Whether a zlib stream that inflates to the pack's magic starts at `at`.
fn pack_starts_at(file: &[u8], at: usize) -> bool {
    let header = match (file.get(at), file.get(at + 1)) {
        (Some(&first), Some(&second)) => {
            first == 0x78 && second & 0x20 == 0 && u16::from_be_bytes([first, second]) % 31 == 0
        }
        _ => false,
    };
    if !header {
        return false;
    }
    let mut start = [0_u8; 4];
    let mut inflate = Inflate::new(true, 15);
    let inflated = file.get(at..).and_then(|input| {
        inflate
            .decompress(input, &mut start, InflateFlush::NoFlush)
            .ok()
    });
    inflated.is_some() && inflate.total_out() == 4 && start == MAGIC
}

/// The size the pack's header promises, once the header is whole.
fn promised(pack: &[u8]) -> Option<usize> {
    let count = |at: usize| u32_at(pack, at).ok().and_then(|v| usize::try_from(v).ok());
    let tables = count(0x50)?
        .checked_mul(GRAPHICS)?
        .checked_add(count(0x54)?.checked_mul(COMPUTE)?)?
        .checked_add(count(0x58)?.checked_add(count(0x5c)?)?.checked_mul(8)?)?;
    HEADER
        .checked_add(tables)?
        .checked_add(count(0x60)?)?
        .checked_add(count(0x64)?)
}

/// The graphics and compute records of the pack that `header`, its first
/// bytes, begins.
///
/// # Errors
///
/// Returns [`ShaderError::Malformed`] when `header` is not a pack's.
pub fn record_counts(header: &[u8]) -> Result<(usize, usize), ShaderError> {
    if !header.starts_with(&MAGIC) {
        return Err(ShaderError::Malformed("not a pipeline pack"));
    }
    let count = |at: usize| -> Result<usize, ShaderError> {
        usize::try_from(u32_at(header, at)?)
            .map_err(|_| ShaderError::Malformed("a pack count is out of reach"))
    };
    Ok((count(0x50)?, count(0x54)?))
}

/// The pack inside the archive `file`, inflated; `file` itself when it is
/// already a pack.
///
/// # Errors
///
/// Returns [`ShaderError::Malformed`] when no pack is found or its streams
/// end before the size its header states.
pub fn find(file: &[u8]) -> Result<Vec<u8>, ShaderError> {
    if file.starts_with(&MAGIC) {
        return Ok(file.to_vec());
    }
    let mut chunk = vec![0_u8; CHUNK];
    let mut at = (0..file.len())
        .step_by(16)
        .find(|&at| pack_starts_at(file, at))
        .ok_or(ShaderError::Malformed("no pipeline pack found"))?;
    let mut pack = Vec::new();
    loop {
        at = at.next_multiple_of(16);
        let (made, used) = stream_at(file, at, &mut chunk).ok_or(ShaderError::Malformed(
            "the pipeline pack's streams end early",
        ))?;
        pack.extend_from_slice(chunk.get(..made).unwrap_or_default());
        at += used;
        if let Some(total) = promised(&pack).filter(|&total| pack.len() >= total) {
            if total > LARGEST || pack.len() != total {
                return Err(ShaderError::Malformed("the pipeline pack's size disagrees"));
            }
            return Ok(pack);
        }
        if pack.len() > LARGEST {
            return Err(ShaderError::Malformed("the pipeline pack is too large"));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use zlib_rs::{DeflateConfig, ReturnCode, compress_bound, compress_slice};

    use super::{
        GRAPHICS, HEADER, MAGIC, Pack, ShaderError, Slot, compute_program, find, record_counts,
        stage_digest,
    };
    use crate::native::{Stage, StageIo};

    /// `words` as little-endian bytes.
    fn words(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|word| word.to_le_bytes()).collect()
    }

    /// Graphics stage metadata ending in a digest record of `digest`.
    pub(crate) fn graphics_metadata(digest: [u8; 16]) -> Vec<u8> {
        let mut out = words(&[2, 0x44, 4, 0x0000_0040]);
        let mut resource = vec![0_u8; 32];
        resource[0] = 0x41;
        out.extend(resource);
        let mut record = vec![0x43_u8, 0, 0, 0];
        record.extend(digest);
        record.resize(32, 0);
        out.extend(record);
        out
    }

    /// Compute stage metadata ending in a digest record of `digest`.
    fn compute_metadata(digest: [u8; 16]) -> Vec<u8> {
        let mut out = words(&[0x403, 0x2c, 1, 0, 0, 0x40]);
        let mut record = vec![0x43_u8, 0, 0, 0];
        record.extend(digest);
        record.resize(32, 0);
        out.extend(record);
        out
    }

    /// A pack of one graphics record (PS and VS) and one compute record.
    pub(crate) fn pack_bytes() -> Vec<u8> {
        let programs: [Vec<u8>; 3] = [vec![1; 64], vec![2; 64], vec![3; 64]];
        let blobs: [Vec<u8>; 6] = [
            b"packet".to_vec(),
            b"metadata".to_vec(),
            graphics_metadata([7; 16]),
            graphics_metadata([8; 16]),
            vec![4; 28],
            compute_metadata([9; 16]),
        ];
        let mut out = MAGIC.to_vec();
        out.resize(HEADER, 0);
        let blob_bytes: usize = blobs.iter().map(Vec::len).sum();
        let counts = [1, 1, 6, 3, u32::try_from(blob_bytes).unwrap(), 0x300];
        out[0x50..0x68].copy_from_slice(&words(&counts));
        out.extend(0x1111_u64.to_le_bytes());
        out.extend(words(&[0, 1]));
        for hash in 1..=5_u64 {
            out.extend(hash.to_le_bytes());
        }
        out.extend(words(&[0, 2, 1, 3]));
        out.extend(words(&[u32::MAX; 10]));
        out.extend(0x2222_u64.to_le_bytes());
        out.extend(words(&[4, 1, 2, 5]));
        let mut offset = 0;
        for blob in &blobs {
            out.extend(words(&[offset, u32::try_from(blob.len()).unwrap()]));
            offset += u32::try_from(blob.len()).unwrap();
        }
        for index in 0..3_u32 {
            out.extend(words(&[index * 0x100, 64]));
        }
        for blob in &blobs {
            out.extend(blob);
        }
        let base = out.len();
        for (index, program) in programs.iter().enumerate() {
            out.resize(base + index * 0x100, 0);
            out.extend(program);
        }
        out.resize(base + 0x300, 0);
        out
    }

    /// Records, stages and digests read back.
    #[test]
    fn reads_records() {
        let bytes = pack_bytes();
        let pack = Pack::parse(&bytes).unwrap();
        assert_eq!(pack.counts().graphics, 1);
        assert_eq!(pack.counts().compute, 1);
        let graphics: Vec<_> = pack.graphics().collect();
        assert_eq!(graphics[0].key, 0x1111);
        assert_eq!(graphics[0].blend_hash, 5);
        assert_eq!(graphics[0].packet, b"packet");
        let pixel = graphics[0].stages[0].unwrap();
        assert_eq!(pixel.code, &[1; 64][..]);
        assert_eq!(stage_digest(pixel.metadata), Some([7; 16]));
        let vertex = graphics[0].stages[1].unwrap();
        assert_eq!(stage_digest(vertex.metadata), Some([8; 16]));
        assert!(graphics[0].stages[2..].iter().all(Option::is_none));
        let compute: Vec<_> = pack.compute().collect();
        assert_eq!(compute[0].shader_hash, 0x2222);
        assert_eq!(compute[0].packet.len(), 28);
        assert_eq!(stage_digest(compute[0].stage.metadata), Some([9; 16]));
        assert_eq!(Slot::ALL[2].name(), "GS");
    }

    /// Damaged packs are refused without panicking.
    #[test]
    fn refuses_damage() {
        let bytes = pack_bytes();
        for len in 0..bytes.len() {
            assert!(Pack::parse(&bytes[..len]).is_err());
        }
        let mut bad = bytes.clone();
        bad[HEADER + 0x38..HEADER + 0x3c].copy_from_slice(&9_u32.to_le_bytes());
        assert!(Pack::parse(&bad).is_err());
        let mut bad = bytes;
        let table = HEADER + GRAPHICS + 0x18;
        bad[table + 4..table + 8].copy_from_slice(&0xFFFF_u32.to_le_bytes());
        assert!(Pack::parse(&bad).is_err());
        assert_eq!(stage_digest(&[0; 8]), None);
    }

    /// `data` as a zlib stream.
    fn zlib(data: &[u8]) -> Vec<u8> {
        let mut out = vec![0; compress_bound(data.len())];
        let (stream, code) = compress_slice(&mut out, data, DeflateConfig::new(6));
        assert_eq!(code, ReturnCode::Ok);
        stream.to_vec()
    }

    /// A pack split over aligned zlib streams among other data is found
    /// whole; a cut one is refused.
    #[test]
    fn finds_the_pack_in_an_archive() {
        let pack = pack_bytes();
        let mut archive = vec![0x5A_u8; 0x103];
        archive.extend(zlib(b"another stream"));
        for part in pack.chunks(100) {
            archive.resize(archive.len().next_multiple_of(16), 0);
            archive.extend(zlib(part));
        }
        archive.extend([0; 40]);
        assert_eq!(find(&archive).unwrap(), pack);
        assert_eq!(find(&pack).unwrap(), pack);
        assert_eq!(
            find(&archive[..archive.len() - 200]),
            Err(ShaderError::Malformed(
                "the pipeline pack's streams end early"
            ))
        );
    }

    /// A compute pipeline's own parts read as its program: thread group,
    /// wave size, code trimmed to what its metadata counts.
    #[test]
    fn compute_parts_read_as_a_program() {
        let mut packet = vec![0_u8; 0x1c];
        packet[0x0c..0x12].copy_from_slice(&[64, 0, 1, 0, 1, 0]);
        packet[0x12] = 1 << 4;
        packet[0x18..0x1c].copy_from_slice(&(2_u32 << 1).to_le_bytes());
        let code = [0x00_u8, 0x00, 0x81, 0xBF, 0, 0, 0, 0];
        let mut metadata = words(&[0x403, 0x2c, 1, 0, 0, 0x40]);
        let mut record = vec![0x43_u8, 0, 0, 0];
        record.resize(32, 0);
        metadata.extend(record);
        let program = compute_program(&packet, &code, &metadata).unwrap();
        assert_eq!(program.stage, Stage::Cs);
        assert!(!program.wave64);
        assert_eq!(program.code, &code[..4]);
        let StageIo::Compute(dispatch) = program.io else {
            panic!("a compute program has dispatch settings");
        };
        assert_eq!(dispatch.threads, [64, 1, 1]);
        assert_eq!(dispatch.user_sgprs(), 2);
        assert!(compute_program(&packet, &code[..2], &metadata).is_err());
    }

    /// The game's shader archive, when `RAVANA_GAME_DIR` names the dump.
    pub(crate) fn game_archive() -> Option<Vec<u8>> {
        let directory = std::env::var_os("RAVANA_GAME_DIR")?;
        std::fs::read(std::path::Path::new(&directory).join("shaders.rpf")).ok()
    }

    /// The game's pack holds the counts the survey found.
    #[test]
    fn pack_reads() {
        let Some(archive) = game_archive() else {
            return;
        };
        let pack = find(&archive).unwrap();
        assert_eq!(pack.len(), 275_540_780);
        let counts = Pack::parse(&pack).unwrap().counts();
        assert_eq!(
            (
                counts.graphics,
                counts.compute,
                counts.blobs,
                counts.programs
            ),
            (25_471, 2_693, 54_576, 21_522)
        );
    }

    /// Almost every stage of the game's pack names a container of the
    /// archive by its digest: at least the survey's counts.
    #[test]
    fn pack_stages_find_containers() {
        let Some(archive) = game_archive() else {
            return;
        };
        let digests: std::collections::HashSet<[u8; 16]> = crate::archive::records(&archive)
            .filter_map(|record| record.hash_digest())
            .collect();
        let bytes = find(&archive).unwrap();
        let pack = Pack::parse(&bytes).unwrap();
        let mut found = [[0_usize; 2]; 4];
        let mut tally = |index: usize, metadata: &[u8]| {
            let known = stage_digest(metadata).is_some_and(|digest| digests.contains(&digest));
            found[index][usize::from(known)] += 1;
        };
        for record in pack.compute() {
            tally(0, record.stage.metadata);
        }
        for record in pack.graphics() {
            for (index, stage) in [(1, 0), (2, 1), (3, 2)] {
                if let Some(stage) = record.stages[stage] {
                    tally(index, stage.metadata);
                }
            }
        }
        let wanted = [2_689, 24_090, 13_388, 12_062];
        for (index, minimum) in wanted.into_iter().enumerate() {
            assert!(found[index][1] >= minimum, "{index}: {:?}", found[index]);
        }
    }

    /// A pack's first bytes count its records; other bytes are refused.
    #[test]
    fn counts_records_from_the_header() {
        let mut header = vec![0_u8; HEADER];
        header[..4].copy_from_slice(&MAGIC);
        header[0x50..0x54].copy_from_slice(&3_u32.to_le_bytes());
        header[0x54..0x58].copy_from_slice(&2_u32.to_le_bytes());
        assert_eq!(record_counts(&header).unwrap(), (3, 2));
        assert!(record_counts(&header[..0x52]).is_err());
        assert!(record_counts(b"RPF7").is_err());
    }
}
