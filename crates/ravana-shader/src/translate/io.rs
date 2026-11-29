//! A graphics program's interface: its PC signatures, made from the console
//! container's so stages link as the game's do, and where each console
//! register and channel sits in them.

use super::Refusal;
use crate::dxil::container::Kind;
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::signature::{Signature, SignatureElement};

/// Where a console register's channel sits in a PC signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Place {
    /// The element's index in its signature.
    pub(super) element: u32,
    /// The column within the element.
    pub(super) column: u8,
}

/// The PC signatures of a graphics program.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Interface {
    /// What it reads.
    pub(super) inputs: Vec<Element>,
    /// What it writes.
    pub(super) outputs: Vec<Element>,
}

impl Interface {
    /// For pixel programs, whether they write depth, conservatively or
    /// not; for vertex programs, whether they write the position.
    pub(super) fn writes_special(&self, kind: Kind) -> bool {
        let wanted: &[Semantic] = match kind {
            Kind::Pixel => &[
                Semantic::Depth,
                Semantic::DepthLessEqual,
                Semantic::DepthGreaterEqual,
            ],
            Kind::Vertex => &[Semantic::Position],
            _ => return false,
        };
        self.outputs
            .iter()
            .any(|element| wanted.contains(&element.semantic))
    }

    /// Whether a pixel program runs for each sample: it reads an input
    /// interpolated at samples, or the sample index.
    pub(super) fn per_sample(&self) -> bool {
        self.inputs.iter().any(|element| {
            matches!(
                element.interpolation,
                Interpolation::LinearSample | Interpolation::NoPerspectiveSample
            ) || element.semantic == Semantic::SampleIndex
        })
    }
}

/// The semantic of the console's system value code `code`.
const fn semantic(code: u32) -> Option<Semantic> {
    Some(match code {
        0 => Semantic::Arbitrary,
        1 => Semantic::Position,
        2 => Semantic::ClipDistance,
        3 => Semantic::CullDistance,
        4 => Semantic::RenderTargetArrayIndex,
        5 => Semantic::ViewportArrayIndex,
        6 => Semantic::VertexId,
        7 => Semantic::PrimitiveId,
        8 => Semantic::InstanceId,
        9 => Semantic::IsFrontFace,
        10 => Semantic::SampleIndex,
        23 => Semantic::Barycentrics,
        25 => Semantic::CullPrimitive,
        64 => Semantic::Target,
        65 => Semantic::Depth,
        66 => Semantic::Coverage,
        67 => Semantic::DepthGreaterEqual,
        68 => Semantic::DepthLessEqual,
        69 => Semantic::StencilRef,
        _ => return None,
    })
}

/// The component type a system value of the console's code `code` gets:
/// 16-bit types widen to their 32-bit kind.
const fn component(code: u32) -> Option<Component> {
    Some(match code {
        1 | 4 => Component::U32,
        2 | 5 => Component::I32,
        3 | 6 => Component::F32,
        _ => return None,
    })
}

/// The PC element for the console element `console`, interpolated as
/// `interpolation`. Values the programs define travel as raw 32-bit
/// unsigned bits, whatever the console declares: pixel programs read them
/// per vertex and never let the PC interpolate them, so packed 16-bit pairs
/// and floats pass between stages unchanged.
///
/// # Errors
///
/// Returns a [`Refusal`] for system values and component types not
/// translated yet.
pub(super) fn element(
    console: &SignatureElement,
    interpolation: Interpolation,
) -> Result<Element, Refusal> {
    let semantic = semantic(console.system_value).ok_or(Refusal::Feature("this system value"))?;
    let component = if semantic == Semantic::Arbitrary {
        Component::U32
    } else {
        component(console.component).ok_or(Refusal::Feature("64-bit signature elements"))?
    };
    let mask = console.mask & 0xF;
    let first = u8::try_from(mask.trailing_zeros().min(3)).unwrap_or(0);
    let last = u8::try_from(7_u32.saturating_sub(mask.leading_zeros()).min(3)).unwrap_or(3);
    let columns = if mask == 0 { 1 } else { last - first + 1 };
    let interpolation = match semantic {
        Semantic::Arbitrary | Semantic::ClipDistance | Semantic::CullDistance => interpolation,
        Semantic::Position if interpolation != Interpolation::Undefined => {
            Interpolation::NoPerspective
        }
        _ if interpolation != Interpolation::Undefined => Interpolation::Constant,
        _ => Interpolation::Undefined,
    };
    Ok(Element {
        name: console.name.clone(),
        index: console.index,
        semantic,
        component,
        interpolation,
        rows: 1,
        columns,
        start: console.register.map(|register| (register, first)),
        used: 0,
    })
}

/// The PC elements of `signature`, all interpolated as `interpolation`.
///
/// # Errors
///
/// Returns a [`Refusal`] for elements not translated yet.
pub(super) fn elements(
    signature: &Signature,
    interpolation: Interpolation,
) -> Result<Vec<Element>, Refusal> {
    signature
        .elements
        .iter()
        .map(|console| element(console, interpolation))
        .collect()
}

/// The row after the last allocated one of `elements`.
pub(super) fn free_row(elements: &[Element]) -> u32 {
    crate::dxil::signature::vectors(elements)
}

/// Where channel `channel` of register `register` sits among `elements`.
pub(super) fn place(elements: &[Element], register: u32, channel: u8) -> Option<Place> {
    let (index, element) = (0_u32..).zip(elements).find(|(_, element)| {
        element.start.is_some_and(|(row, column)| {
            row == register && channel >= column && channel < column + element.columns
        })
    })?;
    let (_, column) = element.start?;
    Some(Place {
        element: index,
        column: channel - column,
    })
}

/// The index of the first element of `semantic` with semantic index
/// `index`.
pub(super) fn find(elements: &[Element], semantic: Semantic, index: u32) -> Option<u32> {
    (0_u32..)
        .zip(elements)
        .find(|(_, element)| element.semantic == semantic && element.index == index)
        .map(|(at, _)| at)
}

#[cfg(test)]
mod tests {
    use super::{element, place};
    use crate::dxil::signature::{Interpolation, Semantic};
    use crate::signature::SignatureElement;

    /// A console element's register, columns and kind carry over.
    #[test]
    fn maps_elements() {
        let console = SignatureElement {
            stream: 0,
            name: String::from("TEXCOORD"),
            index: 3,
            system_value: 0,
            component: 3,
            register: Some(2),
            mask: 0b1100,
            used: 0b1100,
            precision: 0,
        };
        let mapped = element(&console, Interpolation::Constant).unwrap();
        assert_eq!(
            (mapped.start, mapped.columns, mapped.semantic),
            (Some((2, 2)), 2, Semantic::Arbitrary)
        );
        let elements = [mapped];
        assert_eq!(place(&elements, 2, 3).map(|found| found.column), Some(1));
        assert!(place(&elements, 2, 1).is_none());
    }
}
