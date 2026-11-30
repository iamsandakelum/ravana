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
    /// Each register of 16-bit values starting a packed pair, and its
    /// partner if it has one.
    pub(super) pairs: Vec<(u32, Option<u32>)>,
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
            Kind::Vertex | Kind::Geometry => &[Semantic::Position],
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

/// The PC elements of a vertex program's inputs: values the program defines
/// keep the console's component type, which the input assembler converts
/// the vertex data to.
///
/// # Errors
///
/// Returns a [`Refusal`] for elements not translated yet.
pub(super) fn input_elements(signature: &Signature) -> Result<Vec<Element>, Refusal> {
    signature
        .elements
        .iter()
        .map(|console| {
            let mut mapped = element(console, Interpolation::Undefined)?;
            if mapped.semantic == Semantic::Arbitrary {
                mapped.component = match console.component {
                    1 => Component::U32,
                    2 => Component::I32,
                    3 => Component::F32,
                    _ => return Err(Refusal::Feature("vertex inputs other than 32-bit")),
                };
            }
            Ok(mapped)
        })
        .collect()
}

/// Whether the console element `console` holds 16-bit values.
pub(super) const fn is_half(console: &SignatureElement) -> bool {
    matches!(console.component, 4..=6)
}

/// Narrows the elements on registers of 16-bit values, two to a dword, to
/// the dwords they take: channel `c` sits in dword `c / 2`. Registers in
/// `unpacked`, one value to a dword, keep their columns. Elements sharing a
/// dword become the first of them, as the dword carries both.
///
/// # Errors
///
/// Returns a [`Refusal`] for a register mixing 16-bit and 32-bit values.
pub(super) fn pack_halves(
    elements: &mut Vec<Element>,
    console: &Signature,
    unpacked: &[u32],
) -> Result<(), Refusal> {
    let mut rows: Vec<u32> = Vec::new();
    for value in &console.elements {
        let Some(row) = value.register else {
            continue;
        };
        let mixed = console
            .elements
            .iter()
            .any(|other| other.register == Some(row) && is_half(other) != is_half(value));
        if is_half(value) && mixed {
            return Err(Refusal::Feature(
                "registers mixing 16-bit and 32-bit values",
            ));
        }
        if is_half(value) && !unpacked.contains(&row) && !rows.contains(&row) {
            rows.push(row);
        }
    }
    let mut kept: Vec<Element> = Vec::with_capacity(elements.len());
    for element in elements.drain(..) {
        let Some((row, column)) = element.start.filter(|(row, _)| rows.contains(row)) else {
            kept.push(element);
            continue;
        };
        let first = column / 2;
        let last = (column + element.columns.max(1) - 1) / 2;
        let sharing = kept.iter_mut().find(|earlier| {
            earlier.start.is_some_and(|(at, start)| {
                at == row && start <= last && first < start + earlier.columns
            })
        });
        if let Some(earlier) = sharing {
            let start = earlier.start.map_or(first, |(_, start)| start.min(first));
            let end = earlier
                .start
                .map_or(last, |(_, start)| (start + earlier.columns - 1).max(last));
            earlier.start = Some((row, start));
            earlier.columns = end - start + 1;
            continue;
        }
        kept.push(Element {
            start: Some((row, first)),
            columns: last - first + 1,
            ..element
        });
    }
    *elements = kept;
    Ok(())
}

/// The registers of 16-bit values in `console` that pack two to a
/// parameter, each with its partner: the console pairs them in order, two
/// by two, leaving out those in `unpacked`, one value to a dword. A last
/// one left over is alone.
pub(super) fn pairs(console: &Signature, unpacked: &[u32]) -> Vec<(u32, Option<u32>)> {
    let mut rows: Vec<u32> = console
        .elements
        .iter()
        .filter_map(|element| element.register.filter(|_| is_half(element)))
        .filter(|row| !unpacked.contains(row))
        .collect();
    rows.sort_unstable();
    rows.dedup();
    rows.chunks(2)
        .filter_map(|pair| match *pair {
            [first, second] => Some((first, Some(second))),
            [first] => Some((first, None)),
            _ => None,
        })
        .collect()
}

/// Where dword `dword` of a packed parameter sits among `elements`: in the
/// parameter's first register `register` while it has dwords, then in its
/// partner `partner`.
pub(super) fn packed_place(
    elements: &[Element],
    register: u32,
    partner: Option<u32>,
    dword: u8,
) -> Option<Place> {
    let first = row_dwords(elements, register);
    if dword < first {
        place(elements, register, dword)
    } else {
        place(elements, partner?, dword - first)
    }
}

/// Why a program is refused whose stage data pairs 16-bit registers
/// otherwise than the console's compiler does everywhere in the game.
pub(super) const PAIRED_OTHERWISE: Refusal =
    Refusal::Feature("16-bit registers paired otherwise than in order");

/// The partner of packed register `register` among `pairs`, `None` when it
/// is alone.
///
/// # Errors
///
/// Returns [`PAIRED_OTHERWISE`] when `register` starts no pair.
pub(super) fn partner(pairs: &[(u32, Option<u32>)], register: u32) -> Result<Option<u32>, Refusal> {
    pairs
        .iter()
        .find(|&&(first, _)| first == register)
        .map(|&(_, second)| second)
        .ok_or(PAIRED_OTHERWISE)
}

/// Widens the last element of each pair's second register to the dwords of
/// a parameter of four its first register leaves. The console moves values
/// sharing a register with others to the end of a parameter with room, so a
/// parameter can carry more dwords than its two registers take; values pass
/// between stages as raw dwords, so they only need the same place on both.
pub(super) fn widen_partners(elements: &mut [Element], pairs: &[(u32, Option<u32>)]) {
    for &(first, second) in pairs {
        let Some(second) = second else {
            continue;
        };
        let wanted = 4_u8.saturating_sub(row_dwords(elements, first));
        if row_dwords(elements, second) >= wanted {
            continue;
        }
        let last = elements
            .iter_mut()
            .filter(|element| element.start.is_some_and(|(row, _)| row == second))
            .max_by_key(|element| element.start.map_or(0, |(_, column)| column));
        if let Some(element) = last {
            let start = element.start.map_or(0, |(_, column)| column);
            element.columns = wanted.saturating_sub(start).max(element.columns);
        }
    }
}

/// The dwords the elements at register `register` take, from the first.
pub(super) fn row_dwords(elements: &[Element], register: u32) -> u8 {
    elements
        .iter()
        .filter_map(|element| {
            element
                .start
                .filter(|&(row, _)| row == register)
                .map(|(_, column)| column + element.columns)
        })
        .max()
        .unwrap_or(0)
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
    use super::{Interface, element, elements, pack_halves, place, row_dwords};
    use crate::dxil::container::Kind;
    use crate::dxil::signature::{Interpolation, Semantic};
    use crate::signature::{Signature, SignatureElement};

    /// A pixel program writing a conservative depth writes depth.
    #[test]
    fn counts_conservative_depth() {
        let mut depth = console("SV_DepthLessEqual", 3, 0, 1);
        depth.system_value = 68;
        depth.register = None;
        let interface = Interface {
            inputs: Vec::new(),
            outputs: vec![element(&depth, Interpolation::Undefined).unwrap()],
            ..Interface::default()
        };
        assert!(interface.writes_special(Kind::Pixel));
        assert!(!interface.writes_special(Kind::Vertex));
    }

    /// A console element of `component` type at `register` with `mask`.
    fn console(name: &str, component: u32, register: u32, mask: u8) -> SignatureElement {
        SignatureElement {
            stream: 0,
            name: String::from(name),
            index: 0,
            system_value: 0,
            component,
            register: Some(register),
            mask,
            used: mask,
            precision: 0,
        }
    }

    /// 16-bit registers narrow to the dwords they take, elements sharing a
    /// dword merge, and 32-bit and unpacked registers keep their columns.
    #[test]
    fn packs_halves() {
        let signature = Signature {
            elements: vec![
                console("A", 6, 0, 0b0111),
                console("B", 6, 0, 0b1000),
                console("C", 6, 1, 0b0011),
                console("D", 6, 1, 0b1100),
                console("E", 3, 2, 0b1111),
                console("F", 6, 3, 0b1111),
            ],
        };
        let mut mapped = elements(&signature, Interpolation::Constant).unwrap();
        pack_halves(&mut mapped, &signature, &[3]).unwrap();
        let shapes: Vec<String> = mapped
            .iter()
            .map(|element| format!("{} {:?} {}", element.name, element.start, element.columns))
            .collect();
        assert_eq!(
            shapes,
            [
                "A Some((0, 0)) 2",
                "C Some((1, 0)) 1",
                "D Some((1, 1)) 1",
                "E Some((2, 0)) 4",
                "F Some((3, 0)) 4"
            ]
        );
        assert_eq!(
            [0, 1, 2, 3].map(|row| row_dwords(&mapped, row)),
            [2, 2, 4, 4]
        );
        let mixed = Signature {
            elements: vec![console("A", 6, 0, 0b0011), console("B", 3, 0, 0b1100)],
        };
        let mut mapped = elements(&mixed, Interpolation::Constant).unwrap();
        assert!(pack_halves(&mut mapped, &mixed, &[]).is_err());
    }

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
