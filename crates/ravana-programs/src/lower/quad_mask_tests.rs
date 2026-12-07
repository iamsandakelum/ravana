//! A pixel program's quad-mask form, through a whole lowering: it reads the
//! quad-mask word and never asks for the early depth test; a program
//! reading no position is refused until it is given one; and on WARP and
//! the card two draws over the same pixels with complementary masks write
//! each pixel once, by the draw whose mask keeps its place in its quad,
//! while a program given the position in the row the vertex program writes
//! it keeps as many pixels as its mask says, and one given it in another
//! row is refused by the host.

use ravana_d3d::{Gpu, GraphicsProgram, RootParameter as Root, RootView};

use super::card::{Around, DESCRIPTOR, SLOT, USER_WORDS, descriptor, dwords_of, filled, gpus};
use super::options::{HostFacts, LowerModes, LowerSwitches};
use super::pixels::{
    COLUMN, HEIGHT, PLACE, ROW, WIDTH, covering_with, element, pixel_program, pixel_signatures,
};
use super::quad_mask::NO_POSITION;
use super::{LowerInput, LowerOutput, Refusal, lower_program};
use crate::container::{Container, Tag};
use crate::dxil::signature::{Interpolation, Semantic};
use crate::dxil::tests::signed;
use crate::emit::binding::{HostWord, ROOT_SPACE, WordKind};
use crate::emit::console_signature::{ConsoleSignatures, elements};
use crate::emit::quad_mask::{POSITION_TAKEN, give_position};
use crate::encode::{exp, int, mubuf, sopp, vgpr, vop1, vop2};
use crate::native::{self, StageIo};
use crate::prepare::prepare;

/// The first of the four VGPRs a numbered draw's pixel stores.
const NUMBERED: u32 = 8;

/// The SGPR holding a draw's number, its first root constant.
const NUMBER: u32 = 0;

/// The SGPR holding the byte offset a draw stores at, its second root
/// constant.
const OFFSET: u32 = 1;

/// The quads of the target.
const QUADS: u32 = (WIDTH / 2) * (HEIGHT / 2);

/// The bytes of a block a draw stores into: four dwords a pixel.
const BLOCK: u32 = WIDTH * HEIGHT * 16;

/// The pairs of complementary pixel masks the draws take: one pixel and
/// three, the two diagonals, three and one, none and all.
const PAIRS: [(u32, u32); 4] = [
    (0b0001, 0b1110),
    (0b0110, 0b1001),
    (0b0111, 0b1000),
    (0, 0b1111),
];

/// `native` lowered with `signatures` in its quad-mask form for a position
/// in `row`, the early-depth switch `early` on or off.
fn quad_lowered(
    native: &native::Program,
    signatures: &ConsoleSignatures,
    row: u32,
    early: bool,
) -> Result<LowerOutput, Refusal> {
    let prepared = prepare(native).unwrap();
    lower_program(&LowerInput {
        program: 0,
        native,
        prepared: &prepared,
        signatures,
        host: HostFacts::default(),
        switches: LowerSwitches {
            quad_mask: Some(row),
            early_depth: early,
            ..LowerSwitches::default()
        },
        modes: LowerModes::default(),
    })
}

/// As [`quad_lowered`] with the early-depth switch on, the program as the
/// validator takes it.
fn validated(native: &native::Program, signatures: &ConsoleSignatures, row: u32) -> LowerOutput {
    let output = quad_lowered(native, signatures, row, true).unwrap();
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
    output
}

/// The user word the quad-mask word of `output` is read from.
fn mask_word(output: &LowerOutput) -> usize {
    let word = output
        .user_data
        .iter()
        .find(|word| word.kind == WordKind::Host(HostWord::QuadMask))
        .unwrap();
    usize::try_from(word.index).unwrap()
}

/// A pixel program storing its draw's number twice, then its column and
/// row, at its place in the block its draw's offset names, whose
/// `DB_SHADER_CONTROL` is `control`.
fn numbered(control: u32) -> native::Program {
    let mut words = descriptor(Around::Plain);
    words.extend([
        vop1("v_cvt_u32_f32", COLUMN, vgpr(0)),
        vop1("v_cvt_u32_f32", ROW, vgpr(1)),
        vop2("v_mul_u32_u24", PLACE, int(WIDTH), ROW),
        vop2("v_add_nc_u32", PLACE, vgpr(PLACE), COLUMN),
        vop2("v_lshlrev_b32", PLACE, int(4), PLACE),
        vop1("v_mov_b32", NUMBERED, NUMBER),
        vop1("v_mov_b32", NUMBERED + 1, NUMBER),
        vop1("v_mov_b32", NUMBERED + 2, vgpr(COLUMN)),
        vop1("v_mov_b32", NUMBERED + 3, vgpr(ROW)),
    ]);
    words.extend(mubuf(
        "buffer_store_dwordx4",
        NUMBERED,
        PLACE,
        DESCRIPTOR,
        OFFSET,
        0,
    ));
    let stored = u8::try_from(NUMBERED).unwrap();
    words.extend(exp(0, 0xF, [stored; 4], true, false));
    words.push(sopp("s_endpgm", 0));
    let mut native = pixel_program(&words, false);
    if let StageIo::Pixel { shader_control, .. } = &mut native.io {
        *shader_control = control;
    }
    native
}

/// A pixel program reading no position, nor anything else, that adds 1
/// to the dword its draw's offset names.
fn counting() -> native::Program {
    let mut words = descriptor(Around::Plain);
    words.extend([
        vop1("v_mov_b32", NUMBERED, int(1)),
        vop1("v_mov_b32", NUMBERED + 1, int(0)),
    ]);
    words.extend(mubuf(
        "buffer_atomic_add",
        NUMBERED,
        NUMBERED + 1,
        DESCRIPTOR,
        OFFSET,
        0,
    ));
    let stored = u8::try_from(NUMBERED).unwrap();
    words.extend(exp(0, 0xF, [stored; 4], true, false));
    words.push(sopp("s_endpgm", 0));
    let mut native = pixel_program(&words, false);
    if let StageIo::Pixel { input_address, .. } = &mut native.io {
        *input_address = 0;
    }
    native
}

/// The signatures of a pixel program reading nothing and writing render
/// target 0.
fn unpositioned() -> ConsoleSignatures {
    ConsoleSignatures {
        inputs: Vec::new(),
        outputs: vec![element(
            "SV_Target",
            Semantic::Target,
            Interpolation::Undefined,
        )],
        primitives: Vec::new(),
    }
}

/// The pipeline of `vertex`'s program and `pixel`'s on `gpu`, its user
/// data the first root parameter and its view the second; the host's
/// refusal where it refuses it.
fn pipeline(
    gpu: &Gpu,
    (vertex, pixel): (&LowerOutput, &LowerOutput),
) -> Result<GraphicsProgram, ravana_d3d::D3dError> {
    let parameters = [
        Root::Constants {
            register: 0,
            count: USER_WORDS,
        },
        Root::View {
            kind: RootView::Uav,
            register: u32::from(SLOT),
            space: ROOT_SPACE,
        },
    ];
    GraphicsProgram::vertex(
        gpu,
        &signed(&vertex.finished.container),
        &signed(&pixel.finished.container),
        &[],
        &parameters,
        false,
    )
}

/// The `bytes` of a buffer once `program` draws `pixel`'s program over the
/// target on `gpu` once for each of `draws`, each a draw's number, the
/// offset it stores at and its pixel mask, put in its root constants.
fn drawn(
    gpu: &mut Gpu,
    (program, pixel): (&GraphicsProgram, &LowerOutput),
    draws: &[(u32, u32, u32)],
    bytes: usize,
) -> Vec<u32> {
    let buffer = filled(gpu, &[], bytes);
    let word = mask_word(pixel);
    gpu.run(|commands| {
        commands.use_graphics(program);
        commands.graphics_root_uav(1, &buffer);
        for &(number, offset, mask) in draws {
            let mut constants = [0; USER_WORDS as usize];
            constants[usize::try_from(NUMBER).unwrap()] = number;
            constants[usize::try_from(OFFSET).unwrap()] = offset;
            constants[word] = mask;
            commands.graphics_root_constants(0, &constants);
            commands.draw_triangles((&buffer, 0, &[]), 3, [WIDTH, HEIGHT]);
        }
    })
    .unwrap();
    dwords_of(&buffer, bytes)
}

/// The quad-mask form reads the quad-mask word, which the plain form does
/// not, and is never given the early depth test: with `DB_SHADER_CONTROL`
/// 0x1450, which asks for it, the form is the same with the early-depth
/// switch on and off, and validates.
#[test]
fn reads_the_mask_and_tests_depth_late() {
    let native = numbered(0x1450);
    let signatures = pixel_signatures();
    let on = validated(&native, &signatures, 0);
    let off = quad_lowered(&native, &signatures, 0, false).unwrap();
    assert_eq!(on.finished.container, off.finished.container);
    assert!(mask_word(&on) >= 6);
    let prepared = prepare(&native).unwrap();
    let plain = lower_program(&LowerInput {
        program: 0,
        native: &native,
        prepared: &prepared,
        signatures: &signatures,
        host: HostFacts::default(),
        switches: LowerSwitches::default(),
        modes: LowerModes::default(),
    })
    .unwrap();
    assert!(
        plain
            .user_data
            .iter()
            .all(|word| word.kind != WordKind::Host(HostWord::QuadMask))
    );
}

/// A program reading no position is refused in the quad-mask form until
/// it is given one; given one in row 2 its signature reads it there; a
/// row another input holds is refused.
#[test]
fn takes_the_position_it_is_given() {
    let native = counting();
    assert_eq!(
        quad_lowered(&native, &unpositioned(), 0, true).err(),
        Some(Refusal {
            offset: 0,
            reason: NO_POSITION
        })
    );
    let mut signatures = unpositioned();
    give_position(&mut signatures, 2).unwrap();
    let output = validated(&native, &signatures, 2);
    let container = Container::parse(&output.finished.container).unwrap();
    let inputs = elements(container.part(Tag::ISG1)).unwrap();
    let position = inputs
        .iter()
        .find(|input| input.element.semantic == Semantic::Position)
        .unwrap();
    assert_eq!(position.element.start, Some((2, 0)));
    let mut taken = pixel_signatures();
    taken.inputs[0].element.semantic = Semantic::Arbitrary;
    taken.inputs[0].element.name = String::from("TEXCOORD");
    assert_eq!(give_position(&mut taken, 0), Err(POSITION_TAKEN));
    let mut kept = pixel_signatures();
    give_position(&mut kept, 3).unwrap();
    assert_eq!(kept, pixel_signatures());
}

/// Two draws over every pixel of the target, the second over the first,
/// with complementary quad masks, as the title draws the level of detail
/// it fades out and the one it fades in: each pixel is written once, by
/// the draw whose mask holds bit `(x & 1) | (y & 1) << 1`, with that
/// draw's number and the pixel's column and row, and the other draw's
/// block stays empty there; for one pixel of four and three, both
/// diagonals, and none and all, on WARP and the card.
#[test]
fn complementary_masks_cover_each_pixel_once() {
    let pixel = validated(&numbered(0), &pixel_signatures(), 0);
    let vertex = covering_with(&[], Vec::new(), 0);
    let bytes = usize::try_from(2 * BLOCK).unwrap();
    let mut ran = false;
    for mut gpu in gpus() {
        let program = pipeline(&gpu, (&vertex, &pixel)).unwrap();
        for (first, second) in PAIRS {
            let draws = [(1, 0, first), (2, BLOCK, second)];
            let dwords = drawn(&mut gpu, (&program, &pixel), &draws, bytes);
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    let place = (x & 1) | (y & 1) << 1;
                    let pixel_at = usize::try_from(4 * (y * WIDTH + x)).unwrap();
                    let mut writers = 0;
                    for (number, offset, mask) in draws {
                        let at = usize::try_from(offset / 4).unwrap() + pixel_at;
                        let stored = &dwords[at..at + 4];
                        if mask >> place & 1 == 1 {
                            assert_eq!(stored, [number, number, x, y], "{first:04b} at {x}, {y}");
                            writers += 1;
                        } else {
                            assert_eq!(stored, [0; 4], "{first:04b} at {x}, {y}");
                        }
                    }
                    assert_eq!(writers, 1);
                }
            }
        }
        ran = true;
    }
    assert!(ran);
}

/// A program reading no position, given it in row 0 where the vertex
/// program writes it, adds 1 for each pixel its mask keeps, a quad's worth
/// of pixels for each bit, two draws with complementary masks keeping
/// every pixel between them; given it in row 1 the host refuses the
/// pipeline, on WARP and the card.
#[test]
fn a_position_given_in_its_row_counts_the_pixels_kept() {
    let native = counting();
    let mut signatures = unpositioned();
    give_position(&mut signatures, 0).unwrap();
    let pixel = validated(&native, &signatures, 0);
    let mut elsewhere = unpositioned();
    give_position(&mut elsewhere, 1).unwrap();
    let misplaced = validated(&native, &elsewhere, 1);
    let vertex = covering_with(&[], Vec::new(), 0);
    let mut ran = false;
    for mut gpu in gpus() {
        assert!(pipeline(&gpu, (&vertex, &misplaced)).is_err());
        let program = pipeline(&gpu, (&vertex, &pixel)).unwrap();
        for (first, second) in PAIRS {
            let draws = [(0, 0, first), (0, 4, second)];
            let dwords = drawn(&mut gpu, (&program, &pixel), &draws, 16);
            assert_eq!(
                dwords[..2],
                [QUADS * first.count_ones(), QUADS * second.count_ones()],
                "{first:04b}"
            );
            assert_eq!(dwords[0] + dwords[1], WIDTH * HEIGHT);
        }
        ran = true;
    }
    assert!(ran);
}
