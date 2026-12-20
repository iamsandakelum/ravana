//! The console's quad sample mask on the host. The console limits a draw
//! to some pixels of each 2 by 2 quad, which the title does to fade one
//! level of an object's detail into the next and to fade things in and
//! out; the host has no such state, so such a draw takes a pixel program
//! that discards the pixels the mask leaves out, by their place in their
//! quad, as the host word [`HostWord::QuadMask`] gives them. A pixel
//! program takes its quad-mask form; a pipeline without one takes the
//! pixel stage [`mask_stage`] makes. The host links a pixel program's
//! position only in the row the stage before writes it, so a program whose
//! signature has none is given one in that row.

use super::binding::{HostWord, UserWord, WordKind};
use super::console_signature::{ConsoleElement, ConsoleSignatures, elements};
use super::program::{Finished, Program, Shape};
use super::translate::HostProgram;
use crate::container::{Container, Tag};
use crate::dxil::Passes;
use crate::dxil::container::Kind;
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};

/// Why a pixel program's quad-mask form is refused when the row the stage
/// before writes its position in holds another of its inputs.
pub const POSITION_TAKEN: &str = "a quad-mask form whose position row holds another input";

/// The pixel's position as a pixel program reads it, in `row`.
fn position(row: u32) -> Element {
    Element {
        name: String::from("SV_Position"),
        index: 0,
        semantic: Semantic::Position,
        component: Component::F32,
        interpolation: Interpolation::NoPerspective,
        rows: 1,
        columns: 4,
        start: Some((row, 0)),
        used: 0,
    }
}

/// Gives the pixel program of `signatures` its position in `row`, where
/// the stage before writes it, when it reads none; one it has stays as it
/// is.
///
/// # Errors
///
/// Refuses a program with another input in `row`.
pub fn give_position(signatures: &mut ConsoleSignatures, row: u32) -> Result<(), &'static str> {
    let inputs = &mut signatures.inputs;
    if inputs
        .iter()
        .any(|input| input.element.semantic == Semantic::Position)
    {
        return Ok(());
    }
    let taken = inputs.iter().any(|input| {
        input
            .element
            .start
            .is_some_and(|(first, _)| (first..first + input.element.rows).contains(&row))
    });
    if taken {
        return Err(POSITION_TAKEN);
    }
    inputs.push(ConsoleElement {
        element: position(row),
        half: false,
    });
    Ok(())
}

/// The row the host program in `container` writes its position in: a
/// vertex or mesh program's, as its output signature declares it; none
/// where it declares none in a row or the container does not read.
pub fn position_row(container: &[u8]) -> Option<u32> {
    let container = Container::parse(container).ok()?;
    elements(container.part(Tag::OSG1))
        .ok()?
        .iter()
        .find(|output| output.element.semantic == Semantic::Position)
        .and_then(|output| output.element.start)
        .map(|(row, _)| row)
}

/// The user word the stage reads the host's zero word as, where it hides
/// the mask's row ([`HostWord::Zero`]).
const ZERO_INDEX: u32 = 1;

/// The pixel stage of a pipeline without one, for its draws the console
/// limits to some pixels of each quad: it reads the position the stage
/// before writes in `row`, discards each pixel the host word leaves out
/// and writes nothing, so what the draw leaves is the depth and stencil of
/// the pixels kept. Where `hide`, as for every pixel program on a card
/// whose driver hands some reads of a root constant at a row it knows an
/// earlier draw's value, it reads the mask at its row plus the host's zero
/// word, user word 1, so the driver cannot know the row when it builds the
/// pipeline.
pub fn mask_stage(row: u32, hide: bool) -> HostProgram {
    let mut program = Program::new(Shape::Pixel { early_depth: false }, 0);
    program.inputs = vec![position(row)];
    let entry = program.entry;
    let mask = if hide {
        let zero = program.user_word(ZERO_INDEX);
        program.user_word_hidden(0, zero)
    } else {
        program.user_word(0)
    };
    program.discard_outside_quad(entry, 0, mask);
    program.module.ret(entry);
    let finished: Finished = program.finish(Passes::ALL);
    let mut user_words = vec![UserWord {
        index: 0,
        slot: 0,
        kind: WordKind::Host(HostWord::QuadMask),
        dword: 0,
    }];
    if hide {
        user_words.push(UserWord {
            index: ZERO_INDEX,
            slot: 0,
            kind: WordKind::Host(HostWord::Zero),
            dword: 0,
        });
    }
    HostProgram {
        kind: Kind::Pixel,
        finished,
        user_words,
        sampler_words: Vec::new(),
        static_samplers: Vec::new(),
        views: Vec::new(),
        structures: Vec::new(),
        lift: None,
        listed: Vec::new(),
        list_reads: Some(Vec::new()),
        record_reads: Vec::new(),
        image_reads: Vec::new(),
        effects: None,
    }
}

#[cfg(test)]
mod tests;
