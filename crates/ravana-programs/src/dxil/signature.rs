//! Signatures as a PC program declares them, from one list of elements:
//! the elements in the entry point's metadata, the container's signature
//! parts, and their records in the pipeline state validation data.

use super::module::{Metadata, Module};

/// How an input is interpolated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Interpolation {
    /// Not at all: outputs and values other than pixel inputs.
    Undefined = 0,
    /// One vertex's value.
    Constant = 1,
    /// Perspective-correct.
    Linear = 2,
    /// Perspective-correct at the centroid.
    LinearCentroid = 3,
    /// In screen space.
    NoPerspective = 4,
    /// In screen space at the centroid.
    NoPerspectiveCentroid = 5,
    /// Perspective-correct at each sample.
    LinearSample = 6,
    /// In screen space at each sample.
    NoPerspectiveSample = 7,
}

impl Interpolation {
    /// Every mode, in the order of their codes.
    const ALL: [Self; 8] = [
        Self::Undefined,
        Self::Constant,
        Self::Linear,
        Self::LinearCentroid,
        Self::NoPerspective,
        Self::NoPerspectiveCentroid,
        Self::LinearSample,
        Self::NoPerspectiveSample,
    ];

    /// The mode of code `code`, none past the last.
    pub fn of_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }
}

/// What an element is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Semantic {
    /// A value the programs define.
    Arbitrary = 0,
    /// The vertex's index.
    VertexId = 1,
    /// The instance's index.
    InstanceId = 2,
    /// The position.
    Position = 3,
    /// The render target array slice.
    RenderTargetArrayIndex = 4,
    /// The viewport.
    ViewportArrayIndex = 5,
    /// Clip distances.
    ClipDistance = 6,
    /// Cull distances.
    CullDistance = 7,
    /// The primitive's index.
    PrimitiveId = 10,
    /// The sample's index.
    SampleIndex = 12,
    /// Whether the primitive faces the viewer.
    IsFrontFace = 13,
    /// The coverage mask.
    Coverage = 14,
    /// Whether the pixel is fully covered.
    InnerCoverage = 15,
    /// A render target.
    Target = 16,
    /// The depth.
    Depth = 17,
    /// The depth, promised not to be nearer than the rasterised one.
    DepthLessEqual = 18,
    /// The depth, promised not to be farther than the rasterised one.
    DepthGreaterEqual = 19,
    /// The stencil reference.
    StencilRef = 20,
    /// The pixel's barycentric coordinates.
    Barycentrics = 28,
    /// Whether to cull the primitive.
    CullPrimitive = 30,
}

impl Semantic {
    /// Every semantic.
    const ALL: [Self; 20] = [
        Self::Arbitrary,
        Self::VertexId,
        Self::InstanceId,
        Self::Position,
        Self::RenderTargetArrayIndex,
        Self::ViewportArrayIndex,
        Self::ClipDistance,
        Self::CullDistance,
        Self::PrimitiveId,
        Self::SampleIndex,
        Self::IsFrontFace,
        Self::Coverage,
        Self::InnerCoverage,
        Self::Target,
        Self::Depth,
        Self::DepthLessEqual,
        Self::DepthGreaterEqual,
        Self::StencilRef,
        Self::Barycentrics,
        Self::CullPrimitive,
    ];

    /// The semantic of the signature parts' system value code `value`.
    pub fn of_system_value(value: u32) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|semantic| semantic.system_value() == value)
    }

    /// The system value code the signature parts use.
    const fn system_value(self) -> u32 {
        match self {
            Self::Arbitrary => 0,
            Self::Position => 1,
            Self::ClipDistance => 2,
            Self::CullDistance => 3,
            Self::RenderTargetArrayIndex => 4,
            Self::ViewportArrayIndex => 5,
            Self::VertexId => 6,
            Self::PrimitiveId => 7,
            Self::InstanceId => 8,
            Self::IsFrontFace => 9,
            Self::SampleIndex => 10,
            Self::Barycentrics => 23,
            Self::CullPrimitive => 25,
            Self::Target => 64,
            Self::Depth => 65,
            Self::Coverage => 66,
            Self::DepthGreaterEqual => 67,
            Self::DepthLessEqual => 68,
            Self::StencilRef => 69,
            Self::InnerCoverage => 70,
        }
    }

    /// Whether its elements are named in the validation data's strings.
    const fn named(self) -> bool {
        matches!(self, Self::Arbitrary)
    }
}

/// An element's component type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Component {
    /// A signed 32-bit integer.
    I32,
    /// An unsigned 32-bit integer.
    U32,
    /// A 32-bit float.
    F32,
}

impl Component {
    /// Its code in the metadata.
    const fn metadata(self) -> u8 {
        match self {
            Self::I32 => 4,
            Self::U32 => 5,
            Self::F32 => 9,
        }
    }

    /// Its code in the signature parts and validation data.
    const fn part(self) -> u8 {
        match self {
            Self::U32 => 1,
            Self::I32 => 2,
            Self::F32 => 3,
        }
    }
}

/// An element of a PC program's signature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    /// The semantic name.
    pub name: String,
    /// The semantic index of the first row.
    pub index: u32,
    /// What it is.
    pub semantic: Semantic,
    /// Its component type.
    pub component: Component,
    /// How it is interpolated.
    pub interpolation: Interpolation,
    /// Its rows.
    pub rows: u32,
    /// Its columns.
    pub columns: u8,
    /// Its first register and column, when it has a register.
    pub start: Option<(u32, u8)>,
    /// The columns read or written, from the first.
    pub used: u8,
}

impl Element {
    /// The channel mask of its register.
    const fn mask(&self) -> u8 {
        let start = match self.start {
            Some((_, column)) => column,
            None => 0,
        };
        ((1 << self.columns) - 1) << start
    }
}

/// The registers a signature's allocated elements span.
pub fn vectors(elements: &[Element]) -> u32 {
    elements
        .iter()
        .filter_map(|element| element.start.map(|(row, _)| row + element.rows))
        .max()
        .unwrap_or(0)
}

/// The scalars a signature's allocated elements span, counted to the last
/// column the last of them uses.
pub fn scalars(elements: &[Element]) -> u32 {
    elements
        .iter()
        .filter_map(|element| {
            element.start.map(|(row, column)| {
                (row + element.rows.max(1) - 1) * 4 + u32::from(column) + u32::from(element.columns)
            })
        })
        .max()
        .unwrap_or(0)
}

impl Module {
    /// The metadata list of `elements`.
    pub fn signature_metadata(&mut self, elements: &[Element]) -> Option<Metadata> {
        if elements.is_empty() {
            return None;
        }
        let nodes: Vec<Option<Metadata>> = (0_u32..)
            .zip(elements)
            .map(|(id, element)| Some(self.element_metadata(id, element)))
            .collect();
        Some(self.md_node(&nodes))
    }

    /// The metadata of `element`, number `id`.
    fn element_metadata(&mut self, id: u32, element: &Element) -> Metadata {
        let byte = self.int(8);
        let int = self.int(32);
        let small = |module: &mut Self, value: u8| {
            let constant = module.int_constant(byte, i64::from(value));
            module.md_value(constant)
        };
        let indices: Vec<Option<Metadata>> = (0..element.rows)
            .map(|row| Some(self.md_i32(element.index + row)))
            .collect();
        let indices = self.md_node(&indices);
        let (row, column) = element.start.map_or((-1, -1), |(row, column)| {
            (i64::from(row), i64::from(column))
        });
        let row = self.int_constant(int, row);
        let row = self.md_value(row);
        let column = self.int_constant(byte, column);
        let column = self.md_value(column);
        let usage = (element.used != 0).then(|| {
            let tag = self.md_i32(3);
            let mask = self.md_i32(u32::from(element.used));
            self.md_node(&[Some(tag), Some(mask)])
        });
        let fields = [
            Some(self.md_i32(id)),
            Some(self.md_string(&element.name)),
            Some(small(self, element.component.metadata())),
            Some(small(self, element.semantic as u8)),
            Some(indices),
            Some(small(self, element.interpolation as u8)),
            Some(self.md_i32(element.rows)),
            Some(small(self, element.columns)),
            Some(row),
            Some(column),
            usage,
        ];
        self.md_node(&fields)
    }
}

/// The `ISG1`, `OSG1` or `PSG1` part of `elements` as validator 1.6
/// writes it: each value the programs define names itself, a system value
/// shares the name of the first of its kind, and the names follow the
/// elements unpadded. Elements are sorted by register (unallocated last)
/// and then by name; for `inputs`, the used mask is the channels read,
/// else those never written.
pub fn part(elements: &[Element], inputs: bool) -> Vec<u8> {
    let mut names: Vec<u8> = Vec::new();
    let mut name_offsets: Vec<usize> = Vec::with_capacity(elements.len());
    let table = 8 + 32 * elements.len();
    for (at, element) in elements.iter().enumerate() {
        let shared = elements[..at]
            .iter()
            .position(|earlier| {
                element.semantic != Semantic::Arbitrary && earlier.semantic == element.semantic
            })
            .map(|earlier| name_offsets[earlier]);
        let offset = shared.unwrap_or_else(|| {
            let offset = table + names.len();
            names.extend(element.name.bytes().chain([0]));
            offset
        });
        name_offsets.push(offset);
    }
    let mut order: Vec<usize> = (0..elements.len()).collect();
    order.sort_by_key(|&at| {
        let element = &elements[at];
        (
            element.start.map_or(u32::MAX, |(row, _)| row),
            name_offsets[at],
            at,
        )
    });
    let mut out = Vec::with_capacity(table + names.len());
    let word = |out: &mut Vec<u8>, value: u32| out.extend(value.to_le_bytes());
    word(&mut out, u32::try_from(elements.len()).unwrap_or(0));
    word(&mut out, 8);
    for at in order {
        let element = &elements[at];
        let mask = element.mask();
        let start_column = element.start.map_or(0, |(_, column)| column);
        let used = (element.used << start_column) & 0xF;
        let second = if inputs { used } else { !used & 0xF };
        word(&mut out, 0);
        word(&mut out, u32::try_from(name_offsets[at]).unwrap_or(0));
        word(&mut out, element.index);
        word(&mut out, element.semantic.system_value());
        word(&mut out, u32::from(element.component.part()));
        word(&mut out, element.start.map_or(u32::MAX, |(row, _)| row));
        out.extend([mask, second, 0, 0]);
        word(&mut out, 0);
    }
    out.extend(names);
    out
}

/// The validation data's tables for `elements` of every signature in
/// order: the string table, the semantic index table, and the element
/// records.
#[derive(Debug, Default)]
pub(crate) struct Records {
    /// The strings, starting with the empty one; a name may be the tail
    /// of another.
    pub(crate) strings: Vec<u8>,
    /// The semantic indices.
    pub(crate) indices: Vec<u32>,
    /// The 16-byte element records.
    pub(crate) elements: Vec<u8>,
}

impl Records {
    /// Records for nothing yet.
    pub(crate) fn new() -> Self {
        Self {
            strings: vec![0],
            ..Self::default()
        }
    }

    /// The offset of `name` in the strings, found anywhere in them or
    /// added at their end.
    fn string(&mut self, name: &str) -> u32 {
        let wanted: Vec<u8> = name.bytes().chain([0]).collect();
        let found = self
            .strings
            .windows(wanted.len())
            .position(|window| window == wanted.as_slice());
        let at = found.unwrap_or_else(|| {
            self.strings.extend(&wanted);
            self.strings.len() - wanted.len()
        });
        u32::try_from(at).unwrap_or(0)
    }

    /// Adds the records of `elements`.
    pub(crate) fn add(&mut self, elements: &[Element]) {
        for element in elements {
            let name = if element.semantic.named() {
                self.string(&element.name)
            } else {
                0
            };
            let wanted: Vec<u32> = (0..element.rows).map(|row| element.index + row).collect();
            let found = self
                .indices
                .windows(wanted.len())
                .position(|window| window == wanted.as_slice());
            let index = found.unwrap_or_else(|| {
                self.indices.extend(&wanted);
                self.indices.len() - wanted.len()
            });
            let (row, column, allocated) = element.start.map_or((0, 0, 0), |(row, column)| {
                (u8::try_from(row).unwrap_or(0), column, 0x40)
            });
            self.elements.extend(name.to_le_bytes());
            self.elements
                .extend(u32::try_from(index).unwrap_or(0).to_le_bytes());
            self.elements.extend([
                u8::try_from(element.rows).unwrap_or(1),
                row,
                element.columns | column << 4 | allocated,
                element.semantic as u8,
                element.component.part(),
                element.interpolation as u8,
                0,
                0,
            ]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Component, Element, Interpolation, Semantic, part, scalars, vectors};
    use crate::signature::Signature;

    /// Every semantic and mode is found by its own code, and no code
    /// names two of them.
    #[test]
    fn finds_codes() {
        for semantic in Semantic::ALL {
            assert_eq!(
                Semantic::of_system_value(semantic.system_value()),
                Some(semantic)
            );
        }
        let found = (0..=255).filter_map(Semantic::of_system_value).count();
        assert_eq!(found, Semantic::ALL.len());
        assert_eq!(Semantic::of_system_value(70), Some(Semantic::InnerCoverage));
        assert_eq!(Semantic::of_system_value(11), None);
        for (code, mode) in (0..).zip(Interpolation::ALL) {
            assert_eq!(mode as u8, code);
            assert_eq!(Interpolation::of_code(code), Some(mode));
        }
        assert_eq!(Interpolation::of_code(8), None);
    }

    /// Validator 1.6's names: a value the programs define has its own
    /// copy of its name, a system value shares the first of its kind's,
    /// and nothing pads them.
    #[test]
    fn names_as_validator_one_six() {
        let element = |name: &str, semantic, row| Element {
            name: name.to_owned(),
            index: row,
            semantic,
            component: Component::F32,
            interpolation: Interpolation::Undefined,
            rows: 1,
            columns: 4,
            start: Some((row, 0)),
            used: 0xF,
        };
        let elements = [
            element("SV_Target", Semantic::Target, 0),
            element("COLOR", Semantic::Arbitrary, 1),
            element("SV_Target", Semantic::Target, 2),
            element("COLOR", Semantic::Arbitrary, 3),
        ];
        let bytes = part(&elements, false);
        let offset = |at: usize| {
            let field = 8 + 32 * at + 4;
            u32::from_le_bytes(bytes[field..field + 4].try_into().unwrap())
        };
        assert_eq!(offset(0), offset(2));
        assert_ne!(offset(1), offset(3));
        assert_eq!(offset(3), offset(1) + 6);
        assert_eq!(bytes.len(), 8 + 32 * 4 + "SV_Target\0COLOR\0COLOR\0".len());
        assert_eq!(scalars(&elements), 16);
    }

    /// A part reads back as the elements it was made from, sorted by
    /// register and with shared names.
    #[test]
    fn writes_parts() {
        let element = |name: &str, index, start: Option<(u32, u8)>, columns| Element {
            name: name.to_owned(),
            index,
            semantic: if name == "SV_Position" {
                Semantic::Position
            } else {
                Semantic::Arbitrary
            },
            component: Component::F32,
            interpolation: Interpolation::Constant,
            rows: 1,
            columns,
            start,
            used: (1 << columns) - 1,
        };
        let elements = [
            element("TEXCOORD", 1, Some((2, 0)), 4),
            element("SV_Position", 0, Some((0, 0)), 4),
            element("TEXCOORD", 0, Some((1, 0)), 2),
        ];
        let bytes = part(&elements, true);
        let read = Signature::parse(&bytes).unwrap();
        let names: Vec<(&str, u32, Option<u32>)> = read
            .elements
            .iter()
            .map(|element| (element.name.as_str(), element.index, element.register))
            .collect();
        assert_eq!(
            names,
            [
                ("SV_Position", 0, Some(0)),
                ("TEXCOORD", 0, Some(1)),
                ("TEXCOORD", 1, Some(2))
            ]
        );
        assert_eq!(read.elements[1].mask, 0x3);
        assert_eq!(vectors(&elements), 3);
    }
}
