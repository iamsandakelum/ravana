//! Mesh outputs a pixel program never reads. The PC holds a mesh group's
//! outputs in 32 KiB: the components of its per-vertex outputs times its
//! most vertices and those of its per-primitive outputs times its most
//! primitives, each count rounded up to a multiple of 32, four bytes a
//! component. A mesh program past that, which the drivers take but the
//! validator refuses, is translated for a pipeline pairing it with a pixel
//! program without the arbitrary outputs whose semantic name and index no
//! input that pixel program reads has, and the pixel program without its
//! inputs of those names, which it never reads either, so the two still
//! link: every element kept keeps its row and columns. What a program
//! reads is what its translation's input signature marks as read.

use std::collections::BTreeSet;

use crate::container::{Container, Tag};
use crate::dxil::container::Kind;
use crate::dxil::signature::Semantic;
use crate::emit::console_signature::{self, ConsoleElement};
use crate::lower::options::LeftOut;
use crate::signature::Signature;

/// The bytes of outputs a host's mesh group holds.
pub const OUTPUT_BYTES: u32 = 32 * 1024;

/// The bytes of an output component.
const COMPONENT_BYTES: u32 = 4;

/// The multiple the validator rounds a mesh program's maxima up to.
const COUNT_STEP: u32 = 32;

/// Where the runtime information starts in the validation data, past the
/// word giving its size.
const INFO: usize = 4;

/// The runtime information's byte giving the program's kind.
const KIND: usize = 24;

/// The kind's code of a mesh program.
const MESH: u8 = 13;

/// Where the runtime information of a mesh program gives its most
/// vertices, then its most primitives, 16 bits each.
const COUNTS: [usize; 2] = [12, 14];

/// The channels of a signature element's mask.
const CHANNELS: u8 = 0x0F;

/// What a pipeline pairing a mesh program whose outputs pass the host's
/// 32 KiB with a pixel program leaves out of the two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unread {
    /// The mesh program's per-vertex and per-primitive outputs left out.
    pub mesh: LeftOut,
    /// The pixel program's inputs left out.
    pub pixel: LeftOut,
    /// The bytes of the mesh program's outputs translated whole.
    pub bytes: u32,
}

/// The bytes of a mesh group's outputs of `components` per-vertex and
/// per-primitive components, at most `counts` vertices and primitives, as
/// the validator counts them.
pub const fn output_size([vertex, primitive]: [u32; 2], [vertices, primitives]: [u32; 2]) -> u32 {
    COMPONENT_BYTES
        * (vertex * vertices.next_multiple_of(COUNT_STEP)
            + primitive * primitives.next_multiple_of(COUNT_STEP))
}

/// The bytes of the outputs of the PC mesh program in `container`, by its
/// signatures and the maxima its validation data gives; none for another
/// kind of program or a container that does not read.
pub fn output_bytes(container: &[u8]) -> Option<u32> {
    let container = Container::parse(container).ok()?;
    let info = container.part(Tag::PSV0)?.get(INFO..)?;
    if *info.get(KIND)? != MESH {
        return None;
    }
    let count = |at: usize| {
        let bytes: [u8; 2] = info.get(at..at + 2)?.try_into().ok()?;
        Some(u32::from(u16::from_le_bytes(bytes)))
    };
    let components = |tag: Tag| match container.part(tag) {
        None => Some(0),
        Some(part) => Signature::parse(part).ok().map(|signature| {
            signature
                .elements
                .iter()
                .map(|element| (element.mask & CHANNELS).count_ones())
                .sum()
        }),
    };
    Some(output_size(
        [components(Tag::OSG1)?, components(Tag::PSG1)?],
        [count(COUNTS[0])?, count(COUNTS[1])?],
    ))
}

/// The semantic names, in capitals, and indices of the inputs the PC
/// program in `container` reads; none where it does not read.
fn read_names(container: &[u8]) -> Option<BTreeSet<(String, u32)>> {
    let container = Container::parse(container).ok()?;
    let Some(part) = container.part(Tag::ISG1) else {
        return Some(BTreeSet::new());
    };
    let signature = Signature::parse(part).ok()?;
    Some(
        signature
            .elements
            .iter()
            .filter(|element| element.used & CHANNELS != 0)
            .map(|element| (element.name.to_ascii_uppercase(), element.index))
            .collect(),
    )
}

/// The semantic name, in capitals, and index of `console`.
fn named(console: &ConsoleElement) -> (String, u32) {
    (
        console.element.name.to_ascii_uppercase(),
        console.element.index,
    )
}

/// Whether `console` is an arbitrary element, no system value.
fn arbitrary(console: &ConsoleElement) -> bool {
    console.element.semantic == Semantic::Arbitrary
}

/// The mask of the elements of `list` that `left` leaves out, a bit each
/// by place; those past the last place a mask holds stay.
fn mask(list: &[ConsoleElement], left: impl Fn(&ConsoleElement) -> bool) -> u64 {
    (0..LeftOut::PLACES)
        .zip(list)
        .filter(|&(_, console)| left(console))
        .fold(0, |mask, (place, _)| mask | 1 << place)
}

/// The names of the elements of `list` that `mask` leaves out.
fn names_in(list: &[ConsoleElement], mask: u64) -> impl Iterator<Item = (String, u32)> {
    (0..)
        .zip(list)
        .filter(move |&(place, _)| LeftOut::leaves(mask, place))
        .map(|(_, console)| named(console))
}

/// What the pipeline pairing the mesh program of the console container
/// `mesh`, translated as `mesh_program`, with the pixel program of the
/// console container `pixel`, translated as `pixel_program`, leaves out:
/// where the mesh program's outputs pass the host's 32 KiB, its arbitrary
/// per-vertex and per-primitive outputs whose semantic name and index no
/// input the pixel program reads has, and the pixel program's arbitrary
/// inputs of those names and indices. An output whose name an input past
/// the last place a mask holds has stays, as the input would. None where
/// the outputs fit, the pixel program reads every one that could go, or a
/// container or its signatures do not read.
pub fn unread(
    mesh: &[u8],
    mesh_program: &[u8],
    pixel: &[u8],
    pixel_program: &[u8],
) -> Option<Unread> {
    let bytes = output_bytes(mesh_program)?;
    if bytes <= OUTPUT_BYTES {
        return None;
    }
    let mut kept = read_names(pixel_program)?;
    let written = console_signature::read(&Container::parse(mesh).ok()?, Kind::Mesh).ok()?;
    let taken = console_signature::read(&Container::parse(pixel).ok()?, Kind::Pixel).ok()?;
    kept.extend(
        taken
            .inputs
            .iter()
            .skip(LeftOut::PLACES)
            .filter(|console| arbitrary(console))
            .map(named),
    );
    let unread = |console: &ConsoleElement| arbitrary(console) && !kept.contains(&named(console));
    let elements = mask(&written.outputs, unread);
    let primitives = mask(&written.primitives, unread);
    if elements == 0 && primitives == 0 {
        return None;
    }
    let gone: BTreeSet<(String, u32)> = names_in(&written.outputs, elements)
        .chain(names_in(&written.primitives, primitives))
        .collect();
    let inputs = mask(&taken.inputs, |console| {
        arbitrary(console) && gone.contains(&named(console))
    });
    Some(Unread {
        mesh: LeftOut {
            elements,
            primitives,
        },
        pixel: LeftOut {
            elements: inputs,
            primitives: 0,
        },
        bytes,
    })
}

#[cfg(test)]
mod tests;
