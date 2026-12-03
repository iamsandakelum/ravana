//! A console program's signatures as the PC program declares them: each
//! element of the container's `ISG1`, `OSG1` and `PSG1` parts turned into
//! a PC element, with the interpolation a stage's values take unless told
//! otherwise and the modes the console's validation data records for a
//! vertex program's outputs.

use super::EmitError;
use crate::container::{Container, Tag};
use crate::dxil::container::Kind;
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::signature::{Signature, SignatureElement};
use crate::{ShaderError, span, u32_at};

/// The validation data's code of a vertex program.
const VERTEX_STAGE: u8 = 1;

/// The validation data's code of a mesh program.
const MESH_STAGE: u8 = 13;

/// The least runtime info that holds the stage and the element counts.
const LEAST_RUNTIME_INFO: usize = 36;

/// The least size of an element record.
const LEAST_RECORD: usize = 16;

/// The bit of a record's columns byte marking it allocated.
const ALLOCATED: u8 = 0x40;

/// The channel bits of a console element's mask.
const CHANNELS: u8 = 0x0F;

/// Validation data that ends before what it says it holds.
const TRUNCATED: ShaderError = ShaderError::Malformed("truncated vertex pipeline validation data");

/// A record giving an interpolation mode past the last.
const INVALID_MODE: ShaderError = ShaderError::Malformed("invalid vertex output interpolation");

/// An element of a console signature as the PC program declares it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsoleElement {
    /// The PC element, 32 bits a channel.
    pub element: Element,
    /// Whether the console holds it in 16 bits a channel, which the
    /// lowering packs and unpacks.
    pub half: bool,
}

/// A console program's signatures as the PC program declares them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConsoleSignatures {
    /// What it reads.
    pub inputs: Vec<ConsoleElement>,
    /// What it writes for each vertex or pixel.
    pub outputs: Vec<ConsoleElement>,
    /// What a mesh program writes for each primitive.
    pub primitives: Vec<ConsoleElement>,
}

/// The signatures of the program of `kind` in the console's `container`:
/// its parts' elements, none for a part it lacks; the default
/// interpolation on a pixel program's inputs and on other programs'
/// outputs; a vertex or mesh program's output modes from its validation
/// data;
/// positions read at the centroid by a pixel program writing conservative
/// depth; and the primitives, constant, without their id and cull flag.
///
/// # Errors
///
/// Returns why an element is refused, or why a part is malformed.
pub fn read(container: &Container<'_>, kind: Kind) -> Result<ConsoleSignatures, EmitError> {
    let mut inputs = elements(container.part(Tag::ISG1))?;
    let mut outputs = elements(container.part(Tag::OSG1))?;
    let defaulted = if kind == Kind::Pixel {
        &mut inputs
    } else {
        &mut outputs
    };
    for console in defaulted.iter_mut() {
        let element = &mut console.element;
        element.interpolation = default_interpolation(element.semantic, element.component);
    }
    if matches!(kind, Kind::Vertex | Kind::Mesh)
        && let Some(validation) = container.part(Tag::PSV0)
    {
        output_modes(validation, &mut outputs)?;
    }
    let conservative = outputs.iter().any(|console| {
        matches!(
            console.element.semantic,
            Semantic::DepthLessEqual | Semantic::DepthGreaterEqual
        )
    });
    if kind == Kind::Pixel && conservative {
        for console in &mut inputs {
            if console.element.semantic == Semantic::Position {
                console.element.interpolation = Interpolation::NoPerspectiveCentroid;
            }
        }
    }
    let mut primitives = elements(container.part(Tag::PSG1))?;
    primitives.retain(|console| {
        !matches!(
            console.element.semantic,
            Semantic::PrimitiveId | Semantic::CullPrimitive
        )
    });
    for console in &mut primitives {
        console.element.interpolation = Interpolation::Constant;
    }
    Ok(ConsoleSignatures {
        inputs,
        outputs,
        primitives,
    })
}

/// The elements of the console signature part `part`, none when there is
/// no part.
///
/// # Errors
///
/// Returns why an element is refused, or why the part is malformed.
pub fn elements(part: Option<&[u8]>) -> Result<Vec<ConsoleElement>, EmitError> {
    let Some(part) = part else {
        return Ok(Vec::new());
    };
    Signature::parse(part)?
        .elements
        .iter()
        .map(element)
        .collect()
}

/// The PC element of the console's `console`, reading and writing no
/// channel and not interpolated until told. Its columns are its mask's
/// channels, at least one, from the lowest it has, at most the last.
///
/// # Errors
///
/// Returns why the element is refused: a minimum precision, a stream but
/// the first, a system value the PC does not declare this way, or a
/// component type unknown or of 64 bits.
pub fn element(console: &SignatureElement) -> Result<ConsoleElement, EmitError> {
    if console.precision != 0 {
        return Err(EmitError::Refused("a minimum-precision signature element"));
    }
    if console.stream != 0 {
        return Err(EmitError::Refused("a signature element of another stream"));
    }
    let semantic = Semantic::of_system_value(console.system_value)
        .ok_or(EmitError::Refused("a system value in the signature"))?;
    let component = if semantic == Semantic::IsFrontFace {
        Component::U32
    } else {
        match console.component {
            1 | 4 => Component::U32,
            2 | 5 => Component::I32,
            3 | 6 => Component::F32,
            7..=9 => return Err(EmitError::Refused("a 64-bit signature element")),
            _ => return Err(EmitError::Refused("a signature element of unknown type")),
        }
    };
    let mask = console.mask & CHANNELS;
    let first = u8::try_from(mask.trailing_zeros().min(3)).unwrap_or(3);
    let columns = u8::try_from(mask.count_ones().max(1)).unwrap_or(1);
    Ok(ConsoleElement {
        element: Element {
            name: console.name.clone(),
            index: console.index,
            semantic,
            component,
            interpolation: Interpolation::Undefined,
            rows: 1,
            columns,
            start: console.register.map(|row| (row, first)),
            used: 0,
        },
        half: matches!(console.component, 4..=6),
    })
}

/// The interpolation an element of `semantic` and `component` takes unless
/// told otherwise: positions in screen space, barycentrics and float
/// values, clip and cull distances perspective-correct, the front face
/// and integer values from one vertex, the rest none.
pub const fn default_interpolation(semantic: Semantic, component: Component) -> Interpolation {
    match (semantic, component) {
        (Semantic::Position, _) => Interpolation::NoPerspective,
        (Semantic::Barycentrics, _)
        | (Semantic::Arbitrary | Semantic::ClipDistance | Semantic::CullDistance, Component::F32) => {
            Interpolation::Linear
        }
        (Semantic::IsFrontFace, _) | (Semantic::Arbitrary, Component::I32 | Component::U32) => {
            Interpolation::Constant
        }
        _ => Interpolation::Undefined,
    }
}

/// Gives a console vertex or mesh program's `outputs` the interpolation
/// its validation data `validation` records: each allocated output
/// record's mode goes to the outputs of its kind on its rows that start at
/// its column and are as wide. Nothing changes unless the data is a vertex
/// or mesh program's with outputs.
///
/// # Errors
///
/// Returns why the validation data is malformed: it ends before what it
/// says it holds, or a record's mode is past the last.
pub fn output_modes(validation: &[u8], outputs: &mut [ConsoleElement]) -> Result<(), EmitError> {
    let word = |at: usize| {
        u32_at(validation, at)
            .ok()
            .and_then(|word| usize::try_from(word).ok())
            .ok_or(TRUNCATED)
    };
    let skip = |at: usize, bytes: Option<usize>| {
        bytes
            .and_then(|bytes| at.checked_add(bytes))
            .ok_or(TRUNCATED)
    };
    let size = word(0)?;
    let info = span(validation, 4, size).ok_or(TRUNCATED)?;
    let (Some(&stage), Some(&inputs), Some(&count)) = (info.get(24), info.get(28), info.get(29))
    else {
        return Ok(());
    };
    if size < LEAST_RUNTIME_INFO || !matches!(stage, VERTEX_STAGE | MESH_STAGE) || count == 0 {
        return Ok(());
    }
    let mut at = 4 + size;
    let resources = word(at)?;
    at += 4;
    if resources != 0 {
        let record = word(at)?;
        at = skip(at + 4, resources.checked_mul(record))?;
    }
    let strings = word(at)?;
    at = skip(at + 4, Some(strings))?;
    let indices = word(at)?;
    at = skip(at + 4, indices.checked_mul(4))?;
    let record = word(at)?;
    if record < LEAST_RECORD {
        return Err(TRUNCATED.into());
    }
    at += 4;
    for index in usize::from(inputs)..usize::from(inputs) + usize::from(count) {
        let start = skip(at, index.checked_mul(record))?;
        let entry = span(validation, start, record).ok_or(TRUNCATED)?;
        apply_record(entry, outputs)?;
    }
    Ok(())
}

/// Gives `outputs` the mode of the output record `entry`, of at least
/// [`LEAST_RECORD`] bytes, when it is allocated.
///
/// # Errors
///
/// Returns [`INVALID_MODE`] for a mode past the last.
fn apply_record(entry: &[u8], outputs: &mut [ConsoleElement]) -> Result<(), EmitError> {
    let [
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        _,
        rows,
        first_row,
        packed,
        kind,
        _,
        mode,
        ..,
    ] = *entry
    else {
        return Err(TRUNCATED.into());
    };
    if packed & ALLOCATED == 0 {
        return Ok(());
    }
    let mode = Interpolation::of_code(mode).ok_or(INVALID_MODE)?;
    let rows = u32::from(first_row)..u32::from(first_row) + u32::from(rows);
    let column = (packed >> 4) & 3;
    let columns = packed & 15;
    for console in outputs {
        let element = &mut console.element;
        let placed = element
            .start
            .is_some_and(|(row, first)| rows.contains(&row) && first == column);
        if placed && element.columns == columns && element.semantic as u8 == kind {
            element.interpolation = mode;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        ConsoleElement, ConsoleSignatures, default_interpolation, element, elements, output_modes,
        read,
    };
    use crate::container::{Container, Tag};
    use crate::dxil::container::{self, Kind, NO_HASH, Validation};
    use crate::dxil::signature::{self, Component, Element, Interpolation, Semantic};
    use crate::emit::EmitError;
    use crate::signature::SignatureElement;

    /// A console element of `system_value` and `component` at `register`
    /// over `mask`, of the first stream and no minimum precision.
    fn console(system_value: u32, component: u32, register: u32, mask: u8) -> SignatureElement {
        SignatureElement {
            stream: 0,
            name: "VALUE".to_owned(),
            index: 0,
            system_value,
            component,
            register: (register != u32::MAX).then_some(register),
            mask,
            used: 0,
            precision: 0,
        }
    }

    /// A PC element `name` of `semantic`, `component` and `interpolation`
    /// over `columns` from `column` of `row`, all used.
    fn written(
        name: &str,
        semantic: Semantic,
        component: Component,
        interpolation: Interpolation,
        (row, column): (u32, u8),
        columns: u8,
    ) -> Element {
        Element {
            name: name.to_owned(),
            index: 0,
            semantic,
            component,
            interpolation,
            rows: 1,
            columns,
            start: Some((row, column)),
            used: ((1 << columns) - 1) << column,
        }
    }

    /// The validation data of a program of `kind` with `inputs` and
    /// `outputs`.
    fn validation(kind: Kind, inputs: &[Element], outputs: &[Element]) -> Vec<u8> {
        container::validation(&Validation {
            kind,
            threads: [0; 3],
            wave_size: None,
            resources: &[],
            inputs,
            outputs,
            primitives: &[],
            writes_special: false,
            sample_frequency: false,
            mesh: None,
            geometry: None,
        })
    }

    /// The interpolation modes of `elements`.
    fn modes(elements: &[ConsoleElement]) -> Vec<Interpolation> {
        elements
            .iter()
            .map(|console| console.element.interpolation)
            .collect()
    }

    /// What the PC does not declare as the console does is refused, each
    /// with its reason.
    #[test]
    fn refuses_what_the_pc_does_not_declare() {
        let refusal = |console: &SignatureElement| match element(console) {
            Err(EmitError::Refused(reason)) => reason,
            other => panic!("not refused: {other:?}"),
        };
        let mut precise = console(0, 3, 0, 0xF);
        precise.precision = 1;
        assert_eq!(refusal(&precise), "a minimum-precision signature element");
        let mut streamed = console(0, 3, 0, 0xF);
        streamed.stream = 1;
        assert_eq!(refusal(&streamed), "a signature element of another stream");
        for system_value in [11, 22, 24, 71] {
            assert_eq!(
                refusal(&console(system_value, 3, 0, 1)),
                "a system value in the signature"
            );
        }
        for component in [7, 8, 9] {
            assert_eq!(
                refusal(&console(0, component, 0, 1)),
                "a 64-bit signature element"
            );
        }
        for component in [0, 10] {
            assert_eq!(
                refusal(&console(0, component, 0, 1)),
                "a signature element of unknown type"
            );
        }
    }

    /// Component types, 16-bit ones held as 32-bit halves, the front face
    /// always unsigned, rows, columns from the mask and the inner coverage
    /// read as the console gives them.
    #[test]
    fn reads_console_elements() {
        let convert = |console: SignatureElement| element(&console).unwrap();
        let types: Vec<(Component, bool)> = (1..=6)
            .map(|component| {
                let converted = convert(console(0, component, 0, 1));
                (converted.element.component, converted.half)
            })
            .collect();
        assert_eq!(
            types,
            [
                (Component::U32, false),
                (Component::I32, false),
                (Component::F32, false),
                (Component::U32, true),
                (Component::I32, true),
                (Component::F32, true),
            ]
        );
        assert_eq!(
            convert(console(9, 3, 0, 1)).element.component,
            Component::U32
        );
        assert_eq!(
            convert(console(9, 0, 0, 1)).element.component,
            Component::U32
        );
        let coverage = convert(console(70, 1, u32::MAX, 1)).element;
        assert_eq!(
            (coverage.semantic, coverage.start),
            (Semantic::InnerCoverage, None)
        );
        let placed: Vec<(Option<(u32, u8)>, u8)> = [0b1100, 0, 0b0101, 0b1000, 0xF0, 0xFF]
            .map(|mask| {
                let converted = convert(console(0, 3, 5, mask)).element;
                (converted.start, converted.columns)
            })
            .into();
        assert_eq!(
            placed,
            [
                (Some((5, 2)), 2),
                (Some((5, 3)), 1),
                (Some((5, 0)), 2),
                (Some((5, 3)), 1),
                (Some((5, 3)), 1),
                (Some((5, 0)), 4),
            ]
        );
        let position = convert(console(1, 3, 0, 0xF)).element;
        assert_eq!(
            (
                position.semantic,
                position.interpolation,
                position.used,
                position.rows
            ),
            (Semantic::Position, Interpolation::Undefined, 0, 1)
        );
    }

    /// Positions are in screen space; barycentrics, float values and
    /// distances perspective-correct; the front face and integer values
    /// constant; the rest not interpolated.
    #[test]
    fn defaults_interpolation() {
        let cases = [
            (
                Semantic::Position,
                Component::F32,
                Interpolation::NoPerspective,
            ),
            (
                Semantic::IsFrontFace,
                Component::U32,
                Interpolation::Constant,
            ),
            (
                Semantic::Barycentrics,
                Component::F32,
                Interpolation::Linear,
            ),
            (Semantic::Arbitrary, Component::F32, Interpolation::Linear),
            (
                Semantic::ClipDistance,
                Component::F32,
                Interpolation::Linear,
            ),
            (
                Semantic::CullDistance,
                Component::F32,
                Interpolation::Linear,
            ),
            (Semantic::Arbitrary, Component::U32, Interpolation::Constant),
            (Semantic::Arbitrary, Component::I32, Interpolation::Constant),
            (
                Semantic::ClipDistance,
                Component::U32,
                Interpolation::Undefined,
            ),
            (Semantic::Target, Component::F32, Interpolation::Undefined),
            (
                Semantic::SampleIndex,
                Component::U32,
                Interpolation::Undefined,
            ),
            (
                Semantic::PrimitiveId,
                Component::U32,
                Interpolation::Undefined,
            ),
        ];
        for (semantic, component, mode) in cases {
            assert_eq!(
                default_interpolation(semantic, component),
                mode,
                "{semantic:?} {component:?}"
            );
        }
    }

    /// Elements written with packed columns read back in row order with
    /// their names and places; the validation data gives an integer, a
    /// flat float and a smooth float their modes back; data one byte short
    /// is refused.
    #[test]
    fn round_trips_containers() {
        let outputs = [
            written(
                "SV_Position",
                Semantic::Position,
                Component::F32,
                Interpolation::NoPerspective,
                (0, 0),
                4,
            ),
            written(
                "SMOOTH",
                Semantic::Arbitrary,
                Component::F32,
                Interpolation::Linear,
                (2, 0),
                3,
            ),
            written(
                "COUNT",
                Semantic::Arbitrary,
                Component::U32,
                Interpolation::Constant,
                (1, 0),
                2,
            ),
            written(
                "FLAT",
                Semantic::Arbitrary,
                Component::F32,
                Interpolation::Constant,
                (1, 2),
                2,
            ),
        ];
        let part = signature::part(&outputs, false);
        let mut read = elements(Some(&part)).unwrap();
        let names: Vec<&str> = read
            .iter()
            .map(|console| console.element.name.as_str())
            .collect();
        assert_eq!(names, ["SV_Position", "COUNT", "FLAT", "SMOOTH"]);
        let places: Vec<(Option<(u32, u8)>, u8)> = read
            .iter()
            .map(|console| (console.element.start, console.element.columns))
            .collect();
        assert_eq!(
            places,
            [
                (Some((0, 0)), 4),
                (Some((1, 0)), 2),
                (Some((1, 2)), 2),
                (Some((2, 0)), 3)
            ]
        );
        for console in &mut read {
            let element = &mut console.element;
            element.interpolation = default_interpolation(element.semantic, element.component);
        }
        let data = validation(Kind::Vertex, &[], &outputs);
        output_modes(&data, &mut read).unwrap();
        assert_eq!(
            modes(&read),
            [
                Interpolation::NoPerspective,
                Interpolation::Constant,
                Interpolation::Constant,
                Interpolation::Linear
            ]
        );
        assert_eq!(
            output_modes(&data[..data.len() - 1], &mut read),
            Err(EmitError::Malformed(super::TRUNCATED))
        );
        let mut wrong = data;
        let last = wrong.len() - 16;
        wrong[last + 13] = 8;
        assert_eq!(
            output_modes(&wrong, &mut read),
            Err(EmitError::Malformed(super::INVALID_MODE))
        );
        let pixel = validation(Kind::Pixel, &[], &outputs);
        let mut untouched = elements(Some(&part)).unwrap();
        output_modes(&pixel, &mut untouched).unwrap();
        assert_eq!(modes(&untouched), [Interpolation::Undefined; 4]);
    }

    /// A console container of `parts`.
    fn console_container(parts: &[(Tag, &[u8])]) -> Vec<u8> {
        let mut all = parts.to_vec();
        all.push((Tag::HASH, NO_HASH.as_slice()));
        container::build(&all)
    }

    /// The signatures of the program of `kind` in a container of `parts`.
    fn signatures(kind: Kind, parts: &[(Tag, &[u8])]) -> ConsoleSignatures {
        let bytes = console_container(parts);
        read(&Container::parse(&bytes).unwrap(), kind).unwrap()
    }

    /// A vertex program's position and a flat value.
    fn vertex_outputs() -> [Element; 2] {
        [
            written(
                "SV_Position",
                Semantic::Position,
                Component::F32,
                Interpolation::NoPerspective,
                (0, 0),
                4,
            ),
            written(
                "FLAT",
                Semantic::Arbitrary,
                Component::F32,
                Interpolation::Constant,
                (1, 0),
                4,
            ),
        ]
    }

    /// A vertex program's outputs take the modes of its validation data, a
    /// pixel program writing conservative depth reads its position at the
    /// centroid, and only a pixel program's inputs are defaulted.
    #[test]
    fn reads_vertex_and_pixel_signatures() {
        let vertex_outputs = vertex_outputs();
        let outputs = signature::part(&vertex_outputs, false);
        let data = validation(Kind::Vertex, &[], &vertex_outputs);
        let vertex = signatures(Kind::Vertex, &[(Tag::OSG1, &outputs), (Tag::PSV0, &data)]);
        assert_eq!(
            modes(&vertex.outputs),
            [Interpolation::NoPerspective, Interpolation::Constant]
        );
        let unrecorded = signatures(Kind::Vertex, &[(Tag::OSG1, &outputs)]);
        assert_eq!(
            modes(&unrecorded.outputs),
            [Interpolation::NoPerspective, Interpolation::Linear]
        );
        let inputs = signature::part(&vertex_outputs, true);
        let depth = Element {
            start: None,
            ..written(
                "SV_DepthLessEqual",
                Semantic::DepthLessEqual,
                Component::F32,
                Interpolation::Undefined,
                (0, 0),
                1,
            )
        };
        let conservative = signature::part(&[depth], false);
        let pixel = signatures(
            Kind::Pixel,
            &[(Tag::ISG1, &inputs), (Tag::OSG1, &conservative)],
        );
        assert_eq!(
            modes(&pixel.inputs),
            [Interpolation::NoPerspectiveCentroid, Interpolation::Linear]
        );
        assert_eq!(modes(&pixel.outputs), [Interpolation::Undefined]);
        let plain = signatures(Kind::Pixel, &[(Tag::ISG1, &inputs)]);
        assert_eq!(
            modes(&plain.inputs),
            [Interpolation::NoPerspective, Interpolation::Linear]
        );
        let bytes = console_container(&[(Tag::OSG1, &outputs[..12])]);
        assert!(matches!(
            read(&Container::parse(&bytes).unwrap(), Kind::Vertex),
            Err(EmitError::Malformed(_))
        ));
    }

    /// A mesh program's primitives are constant without their id and cull
    /// flag, and its outputs defaulted; a compute program has none.
    #[test]
    fn reads_mesh_signatures() {
        let outputs = signature::part(&vertex_outputs(), false);
        let per_primitive = [
            written(
                "SV_PrimitiveID",
                Semantic::PrimitiveId,
                Component::U32,
                Interpolation::Undefined,
                (0, 0),
                1,
            ),
            written(
                "SV_CullPrimitive",
                Semantic::CullPrimitive,
                Component::U32,
                Interpolation::Undefined,
                (0, 1),
                1,
            ),
            written(
                "LAYER",
                Semantic::Arbitrary,
                Component::F32,
                Interpolation::Undefined,
                (1, 0),
                2,
            ),
        ];
        let primitives = signature::part(&per_primitive, false);
        let mesh = signatures(
            Kind::Mesh,
            &[(Tag::OSG1, &outputs), (Tag::PSG1, &primitives)],
        );
        let names: Vec<&str> = mesh
            .primitives
            .iter()
            .map(|console| console.element.name.as_str())
            .collect();
        assert_eq!(names, ["LAYER"]);
        assert_eq!(modes(&mesh.primitives), [Interpolation::Constant]);
        assert_eq!(
            modes(&mesh.outputs),
            [Interpolation::NoPerspective, Interpolation::Linear]
        );
        assert_eq!(signatures(Kind::Compute, &[]), ConsoleSignatures::default());
    }
}
