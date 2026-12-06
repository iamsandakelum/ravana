//! A graphics entry of the shader pack as the creation stream the title
//! hands the device when it makes that pipeline at run time (0x2B0 bytes),
//! so the stream's reader is the same for both: the root signature, five
//! shader slots (the first a vertex or mesh shader), blend, sample mask,
//! rasteriser, depth-stencil with the bounds test, samples, input layout,
//! topology, target formats and depth format. Its pointers name the
//! containers given and the input elements it holds.

use super::description::{depth_targets_topology, input_layout, samples, target_formats};
use super::states::{Named, blend_desc, depth_stencil_desc, rasterizer_desc};
use super::{Graphics, Slot, stage_digest};

/// The stream's bytes.
pub const BYTES: usize = 0x2B0;

/// Each part's place and type, after the root signature's at 0.
const PARTS: [(usize, u32); 14] = [
    (0x10, 1),
    (0x28, 2),
    (0x40, 3),
    (0x58, 4),
    (0x70, 5),
    (0x88, 8),
    (0x1D8, 9),
    (0x1E0, 10),
    (0x210, 21),
    (0x250, 17),
    (0x260, 12),
    (0x278, 14),
    (0x280, 15),
    (0x2A8, 16),
];

/// The type of a mesh shader's part, in the first slot's place.
const MESH: u32 = 24;

/// The sample counts the title makes; any other is made as one.
const COUNTS: [u32; 5] = [1, 2, 4, 8, 16];

/// Why an entry gives no stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Unnamed {
    /// Its depth-stencil state's description was not found.
    DepthStencil,
    /// Its rasteriser's.
    Rasterizer,
    /// Its blend's.
    Blend,
    /// Its metadata does not read as a description.
    Metadata,
}

/// A creation stream and what its pointers name.
#[derive(Debug)]
pub struct Stream<'a> {
    /// Its bytes.
    bytes: Vec<u8>,
    /// The input elements its layout part points at.
    _elements: Vec<[u8; 32]>,
    /// The semantics' names the elements point at, each with its NUL.
    _names: Vec<Vec<u8>>,
    /// The containers its shader parts point at.
    _shaders: std::marker::PhantomData<&'a [u8]>,
}

impl Stream<'_> {
    /// Its bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

/// The containers a record's stream takes, by the digests their stages'
/// metadata end with: the vertex program's, or the mesh program's in the
/// geometry slot, and the pixel program's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Digests {
    /// The first shader's container; none where the record has no stage
    /// for it or its metadata no digest.
    pub first: Option<[u8; 16]>,
    /// Whether the first is a mesh program.
    pub mesh: bool,
    /// The pixel shader's container; none for a record without one.
    pub pixel: Option<[u8; 16]>,
}

/// The digests of `record`'s containers.
pub fn digests(record: &Graphics<'_>) -> Digests {
    let digest = |slot: Slot| {
        Slot::ALL
            .iter()
            .zip(&record.stages)
            .find(|&(&each, _)| each == slot)
            .and_then(|(_, stage)| stage.as_ref())
            .and_then(|stage| stage_digest(stage.metadata))
    };
    let vertex = digest(Slot::Vertex);
    Digests {
        first: vertex.or_else(|| digest(Slot::Geometry)),
        mesh: vertex.is_none(),
        pixel: digest(Slot::Pixel),
    }
}

/// The address of `bytes` as the stream holds it.
fn address(bytes: &[u8]) -> u64 {
    u64::try_from(bytes.as_ptr().expose_provenance()).unwrap_or(0)
}

/// A length as the stream holds it.
fn length(len: usize) -> u64 {
    u64::try_from(len).unwrap_or(u64::MAX)
}

/// The stream the title makes for `entry`, its states from `named`, with
/// the vertex (or mesh, when `mesh`) container `first` and the pixel
/// container `pixel`.
///
/// # Errors
///
/// Which of the entry's states has no description found, or that its
/// metadata does not read.
pub fn stream<'a>(
    entry: &Graphics<'_>,
    named: &Named,
    first: &'a [u8],
    mesh: bool,
    pixel: Option<&'a [u8]>,
) -> Result<Stream<'a>, Unnamed> {
    let depth = named
        .depth
        .get(&entry.depth_stencil_hash)
        .ok_or(Unnamed::DepthStencil)?;
    let raster = named
        .raster
        .get(&entry.rasterizer_hash)
        .ok_or(Unnamed::Rasterizer)?;
    let blend = named.blend.get(&entry.blend_hash).ok_or(Unnamed::Blend)?;
    let (Some(formats), Some((depth_format, _, topology)), Some((_, count, quality)), Some(inputs)) = (
        target_formats(entry),
        depth_targets_topology(entry),
        samples(entry),
        input_layout(entry),
    ) else {
        return Err(Unnamed::Metadata);
    };
    let mut bytes = vec![0_u8; BYTES];
    let put = |bytes: &mut Vec<u8>, at: usize, value: u32| {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    };
    let put_long = |bytes: &mut Vec<u8>, at: usize, value: u64| {
        bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
    };
    for (at, kind) in PARTS {
        put(&mut bytes, at, if at == 0x10 && mesh { MESH } else { kind });
    }
    put_long(&mut bytes, 0x18, address(first));
    put_long(&mut bytes, 0x20, length(first.len()));
    if let Some(pixel) = pixel {
        put_long(&mut bytes, 0x30, address(pixel));
        put_long(&mut bytes, 0x38, length(pixel.len()));
    }
    bytes[0x8C..0x1D4].copy_from_slice(&blend_desc(blend));
    put(&mut bytes, 0x1DC, u32::MAX);
    bytes[0x1E4..0x210].copy_from_slice(&rasterizer_desc(raster));
    bytes[0x214..0x24C].copy_from_slice(&depth_stencil_desc(depth));
    let (count, quality) = if COUNTS.contains(&count) {
        (count, quality)
    } else {
        (1, 0)
    };
    put(&mut bytes, 0x254, count);
    put(&mut bytes, 0x258, quality);
    let semantics: Vec<Vec<u8>> = inputs
        .iter()
        .map(|element| [element.semantic, &[0]].concat())
        .collect();
    let elements: Vec<[u8; 32]> = inputs
        .iter()
        .zip(&semantics)
        .map(|(element, name)| {
            let mut described = [0_u8; 32];
            described[..8].copy_from_slice(&address(name).to_le_bytes());
            let words = [
                element.index,
                element.format,
                element.slot,
                element.offset,
                element.class,
                element.step_rate,
            ];
            for (place, value) in words.iter().enumerate() {
                described[8 + 4 * place..12 + 4 * place].copy_from_slice(&value.to_le_bytes());
            }
            described
        })
        .collect();
    if !elements.is_empty() {
        put_long(
            &mut bytes,
            0x268,
            u64::try_from(elements.as_ptr().expose_provenance()).unwrap_or(0),
        );
        put(
            &mut bytes,
            0x270,
            u32::try_from(elements.len()).unwrap_or(u32::MAX),
        );
    }
    put(&mut bytes, 0x27C, u32::from(topology));
    for (place, &format) in formats.iter().enumerate() {
        put(&mut bytes, 0x284 + 4 * place, u32::from(format));
    }
    let targets = formats
        .iter()
        .rposition(|&format| format != 0)
        .map_or(0, |place| place + 1);
    put(&mut bytes, 0x2A4, u32::try_from(targets).unwrap_or(0));
    put(&mut bytes, 0x2AC, u32::from(depth_format));
    Ok(Stream {
        bytes,
        _elements: elements,
        _names: semantics,
        _shaders: std::marker::PhantomData,
    })
}
