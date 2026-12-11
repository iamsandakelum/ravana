//! The node fields the screen probes' bounded walks read, against the
//! console's own code: every listed load of those walks, in their bodies
//! and after them, reads the field the table names it for, by the byte its
//! address is formed with.

use super::table::TABLE;
use super::{NodeField, key};
use crate::container::{Container, Tag};
use crate::isa::fields::{Field, fields};
use crate::isa::{Instruction, decode};
use crate::native;

/// The screen probes' programs whose walks culling back faces step
/// bounded: the one with a far structure and the one without.
const SCREEN_PROBES: [u64; 2] = [0xf22a_76fc_b967_ee59, 0x9ac4_b1d1_24bf_5473];

/// The instructions a load's address is followed back through at most.
const LOOK_BACK: usize = 24;

/// What a load's address names, as the console's code forms it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Addressed {
    /// A byte of the instance's node: the byte OR'd into the instance's
    /// address, made from its pointer shifted left 6 and the structure's
    /// base, or OR'd into that base.
    Instance(u32),
    /// A byte of the triangle's node: the byte OR'd into the triangle's
    /// address, made from a loaded base shifted left 8 and the triangle's
    /// pointer.
    Triangle(u32),
    /// The triangle's primitive, at +52 or +56 by the pointer's kind: the
    /// address takes 52, or the kind times 4 plus 52, added.
    Primitive,
}

/// What a load of `field` addresses.
fn addressed_for(field: NodeField) -> Vec<Addressed> {
    match field {
        NodeField::InstanceId => vec![Addressed::Instance(48)],
        NodeField::Contribution => vec![Addressed::Instance(52)],
        NodeField::Base => vec![Addressed::Instance(56), Addressed::Instance(60)],
        NodeField::InstanceIndex => vec![Addressed::Instance(112)],
        NodeField::Geometry => vec![Addressed::Triangle(48)],
        NodeField::Primitive => vec![Addressed::Primitive],
        _ => Vec::new(),
    }
}

/// The value of a source `field` that is a constant: an inline integer or
/// the literal.
fn constant(field: Field) -> Option<u32> {
    match field {
        Field::Inline(code @ 128..=192) => Some(u32::from(code) - 128),
        Field::Literal(value) => Some(value),
        _ => None,
    }
}

/// The first register of a vector `field`.
fn vector(field: Field) -> Option<u8> {
    match field {
        Field::Vector { register, .. } => Some(register),
        _ => None,
    }
}

/// Whether `instruction` writes the VGPR `register`.
fn writes_vector(instruction: &Instruction, register: u8) -> bool {
    matches!(
        fields(instruction, false).destination,
        Some(Field::Vector { register: first, dwords })
            if (first..first.saturating_add(dwords)).contains(&register)
    )
}

/// Whether `instruction` writes the SGPR `code`.
fn writes_scalar(instruction: &Instruction, code: u8) -> bool {
    matches!(
        fields(instruction, false).destination,
        Some(Field::Scalar { code: first, dwords })
            if (first..first.saturating_add(dwords)).contains(&code)
    )
}

/// The place of the last instruction before `place` in `code` that writes
/// the VGPR `register`, within [`LOOK_BACK`] instructions.
fn vector_writer(code: &[Instruction], place: usize, register: u8) -> Option<usize> {
    (place.saturating_sub(LOOK_BACK)..place)
        .rev()
        .find(|&before| writes_vector(&code[before], register))
}

/// Whether the VGPR `register`, as the code before `place` leaves it, is a
/// base a load read, shifted left 8 as a 64-bit value: the triangle's
/// bottom level, where an instance's address shifts the structure's base
/// its view gives.
fn loaded_base(code: &[Instruction], place: usize, register: u8) -> bool {
    vector_writer(code, place, register).is_some_and(|writer| {
        let shift = fields(&code[writer], false);
        code[writer].name() == "v_lshlrev_b64"
            && shift.sources[0].and_then(constant) == Some(8)
            && shift.sources[1]
                .and_then(vector)
                .and_then(|base| vector_writer(code, writer, base))
                .is_some_and(|load| code[load].name() == "global_load_dword")
    })
}

/// Whether the VGPR `register`, as the code before `place` leaves it, takes
/// a byte chosen between 52 and another, as the primitive's is by the
/// pointer's kind, through at most `sums` sums.
fn chosen_byte(code: &[Instruction], place: usize, register: u8, sums: u8) -> bool {
    let Some(writer) = vector_writer(code, place, register) else {
        return false;
    };
    let formed = fields(&code[writer], false);
    match code[writer].name() {
        "v_cndmask_b32" => formed.sources().filter_map(constant).any(|byte| byte == 52),
        "v_add_co_u32" if sums > 0 => formed
            .sources()
            .filter_map(vector)
            .any(|part| chosen_byte(code, writer, part, sums - 1)),
        _ => false,
    }
}

/// The constant the register `field` holds OR'd in, as the code before
/// `place` leaves it: the byte an instance's address takes in a sum.
fn ored_byte(code: &[Instruction], place: usize, field: Field) -> Option<u32> {
    let window = place.saturating_sub(LOOK_BACK)..place;
    let (writer, name) = match field {
        Field::Vector { register, .. } => (vector_writer(code, place, register)?, "v_or_b32"),
        Field::Scalar { code: scalar, .. } => (
            window
                .rev()
                .find(|&before| writes_scalar(&code[before], scalar))?,
            "s_or_b32",
        ),
        _ => return None,
    };
    (code[writer].name() == name)
        .then(|| fields(&code[writer], false).sources().find_map(constant))
        .flatten()
}

/// What the load at `place` of `code` addresses, its address's low register
/// followed back: an OR of a constant into an address made just before
/// from a loaded base shifted left 8 ([`loaded_base`]) is a triangle's
/// byte, into any other,
/// the instance's address however far back it was made, an instance's; a
/// sum taking 52 or the kind times 4 plus 52, chosen between, the
/// primitive; a sum with a constant OR'd into one of its parts an
/// instance's byte. None where it is formed otherwise.
fn addressed(code: &[Instruction], place: usize) -> Option<Addressed> {
    let load = fields(&code[place], false);
    let address = load.memory?.address[0].and_then(vector)?;
    let writer = vector_writer(code, place, address)?;
    let formed = fields(&code[writer], false);
    match code[writer].name() {
        "v_or_b32" => {
            let byte = formed.sources().find_map(constant)?;
            let base = formed.sources().find_map(vector)?;
            let triangle = vector_writer(code, writer, base).is_some_and(|sum| {
                code[sum].name() == "v_add_co_u32"
                    && fields(&code[sum], false)
                        .sources()
                        .filter_map(vector)
                        .any(|part| loaded_base(code, sum, part))
            });
            Some(if triangle {
                Addressed::Triangle(byte)
            } else {
                Addressed::Instance(byte)
            })
        }
        "v_add_co_u32" => {
            if formed
                .sources()
                .filter_map(vector)
                .any(|part| chosen_byte(code, writer, part, 2))
            {
                return Some(Addressed::Primitive);
            }
            formed
                .sources()
                .find_map(|part| ored_byte(code, writer, part))
                .map(Addressed::Instance)
        }
        _ => None,
    }
}

/// The console code of the compute program in the archive record `data`.
fn console_code(data: &[u8]) -> Vec<u8> {
    let container = Container::parse(data).unwrap();
    let part = container
        .part(Tag::DXIL)
        .or_else(|| container.part(Tag::ACCC))
        .unwrap();
    native::programs(part)
        .unwrap()
        .into_iter()
        .find(|program| program.stage == native::Stage::Cs)
        .unwrap()
        .code
}

/// Every listed load of the screen probes' walks that cull back faces and
/// step bounded, in their bodies and after them, reads the field the table
/// names it for, as the console's code forms its address: the instance's
/// id at +48, contribution at +52, base at +56 or +60 and index at +112,
/// the triangle's geometry at +48 from the loaded base, and its primitive
/// at +52 or +56 by the pointer's kind. Read from the game's archive;
/// skipped without `RAVANA_GAME_DIR`.
#[test]
fn the_screen_probes_walks_read_their_listed_fields() {
    let Some(archive) = crate::pack::tests::game_archive() else {
        return;
    };
    let found: std::collections::BTreeMap<u64, Vec<u8>> = crate::archive::records(&archive)
        .filter_map(|record| record.unpack().ok())
        .map(|data| (key(&data), data))
        .filter(|(short, _)| SCREEN_PROBES.contains(short))
        .collect();
    assert_eq!(found.len(), SCREEN_PROBES.len());
    let mut checked = 0;
    for (short, data) in found {
        let code = decode(&console_code(&data)).unwrap();
        let listed = TABLE.iter().find(|entry| entry.key == short).unwrap();
        let bounded = listed
            .walks
            .iter()
            .filter(|walked| walked.flags == super::CULL_BACK_FACING_TRIANGLES);
        for walked in bounded {
            let body = walked.body.iter().flat_map(|body| body.loads.iter());
            for &(offset, field) in walked.loads.iter().chain(body) {
                let place = code
                    .iter()
                    .position(|instruction| instruction.offset == offset)
                    .unwrap();
                let read = addressed(&code, place);
                assert!(
                    read.is_some_and(|read| addressed_for(field).contains(&read)),
                    "{short:016x} {offset:#x}: {field:?} listed, {read:?} read"
                );
                checked += 1;
            }
        }
    }
    assert_eq!(checked, 8 + 4 + 8 + 7 + 4 + 8 + 7);
}
