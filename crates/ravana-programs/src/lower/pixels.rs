//! What the lowering's pixel card tests share: pixel programs drawn over a
//! target of 16 by 8 pixels by a lowered vertex program's triangle that
//! covers it, every pixel computing its column and row from its position
//! and storing blocks of four VGPRs at its place in a root view.

use ravana_d3d::{Gpu, GraphicsProgram, RootParameter as Root, RootView};

use super::LowerOutput;
use super::card::{
    Around, DESCRIPTOR, SLOT, USER_WORDS, VIEW_WORD, descriptor, dwords_of, filled, parameter,
};
use super::options::{HostFacts, LowerSwitches};
use super::{LowerInput, Refusal, lower_program};
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::dxil::tests::signed;
use crate::emit::binding::ROOT_SPACE;
use crate::emit::console_signature::{ConsoleElement, ConsoleSignatures};
use crate::encode::{code, exp, int, mubuf, sopk, sopp, vgpr, vop1, vop2, vop3_three, vopc};
use crate::native::{self, Binding, ResourceKind, RootKind, Stage, StageIo, Vertex};
use crate::prepare::prepare;

/// The target's width in pixels.
pub(super) const WIDTH: u32 = 16;

/// The target's height in pixels.
pub(super) const HEIGHT: u32 = 8;

/// The VGPR a pixel program finds its column in.
pub(super) const COLUMN: u32 = 2;

/// The VGPR a pixel program finds its row in.
pub(super) const ROW: u32 = 3;

/// The VGPR holding a pixel's byte offset into each block.
pub(super) const PLACE: u32 = 4;

/// The SGPR holding a block's byte offset.
const BLOCK_START: u32 = 12;

/// The bytes of a block: four dwords a pixel.
const BLOCK_BYTES: u32 = WIDTH * HEIGHT * 16;

/// `SPI_PS_INPUT_ADDR`'s bits of the position's x and y, loaded into v0
/// and v1.
const POSITION_INPUTS: u32 = 3 << 8;

/// The export target of render target 0.
const TARGET: u32 = 0;

/// The export target of the position.
const POSITION: u32 = 12;

/// The inline float constants -1.0 and 4.0.
const CORNERS: [u32; 2] = [0xF3, 0xF6];

/// The inline float constant 1.0.
const ONE: u32 = 0xF2;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// An element `name` of `semantic` at row 0, four floats.
pub(super) fn element(
    name: &str,
    semantic: Semantic,
    interpolation: Interpolation,
) -> ConsoleElement {
    ConsoleElement {
        element: Element {
            name: name.to_owned(),
            index: 0,
            semantic,
            component: Component::F32,
            interpolation,
            rows: 1,
            columns: 4,
            start: Some((0, 0)),
            used: 0,
        },
        half: false,
    }
}

/// The words of a pixel program putting its column and row in
/// [`COLUMN`] and [`ROW`], running `body`, storing the four VGPRs from
/// each of `stored` at its place in a block each, and exporting its column
/// to render target 0.
pub(super) fn pixel_words(body: &[u32], stored: &[u32]) -> Vec<u32> {
    let mut words = descriptor(Around::Plain);
    words.extend([
        vop1("v_cvt_u32_f32", COLUMN, vgpr(0)),
        vop1("v_cvt_u32_f32", ROW, vgpr(1)),
        vop2("v_mul_u32_u24", PLACE, int(WIDTH), ROW),
        vop2("v_add_nc_u32", PLACE, vgpr(PLACE), COLUMN),
        vop2("v_lshlrev_b32", PLACE, int(4), PLACE),
    ]);
    words.extend_from_slice(body);
    for (block, &first) in (0..).zip(stored) {
        let start = u16::try_from(block * BLOCK_BYTES).unwrap();
        words.push(sopk("s_movk_i32", BLOCK_START, start));
        words.extend(mubuf(
            "buffer_store_dwordx4",
            first,
            PLACE,
            DESCRIPTOR,
            BLOCK_START,
            0,
        ));
    }
    let column = u8::try_from(COLUMN).unwrap();
    words.extend(exp(TARGET, 0xF, [column; 4], true, false));
    words.push(sopp("s_endpgm", 0));
    words
}

/// A pixel program in console waves of 64 lanes where `wave64`, else 32,
/// running `words`, reading its position and its root view's address in
/// s4 and s5 as a buffer for writing.
pub(super) fn pixel_program(words: &[u32], wave64: bool) -> native::Program {
    native::Program {
        stage: Stage::Ps,
        wave64,
        vgprs: 32,
        sgprs: 16,
        lds_bytes: 0,
        layout: vec![
            parameter(RootKind::Constants, 0, 4, 0),
            parameter(RootKind::Descriptor, VIEW_WORD, 2, SLOT),
        ],
        bindings: vec![Binding {
            kind: ResourceKind::Uav,
            root: RootKind::Descriptor,
            table_offset: 0,
            lower_bound: 0,
            stride: 1,
            descriptor_dwords: 4,
            user_data: VIEW_WORD,
            slot: SLOT,
        }],
        io: StageIo::Pixel {
            inputs: Vec::new(),
            input_address: POSITION_INPUTS,
            shader_control: 0,
            patches: Vec::new(),
        },
        code: code(words),
    }
}

/// The signatures of a pixel program reading its position and writing
/// render target 0.
pub(super) fn pixel_signatures() -> ConsoleSignatures {
    ConsoleSignatures {
        inputs: vec![element(
            "SV_Position",
            Semantic::Position,
            Interpolation::NoPerspective,
        )],
        outputs: vec![element(
            "SV_Target",
            Semantic::Target,
            Interpolation::Undefined,
        )],
        primitives: Vec::new(),
    }
}

/// `native` lowered with `signatures`, or why it is refused.
pub(super) fn lowered_stage(
    native: &native::Program,
    signatures: &ConsoleSignatures,
) -> Result<LowerOutput, Refusal> {
    let prepared = prepare(native).unwrap();
    lower_program(&LowerInput {
        program: 0,
        native,
        prepared: &prepared,
        signatures,
        host: HostFacts::default(),
        switches: LowerSwitches::default(),
        modes: crate::lower::options::LowerModes::default(),
    })
}

/// `native` lowered with `signatures`, tidied and untidied, each program
/// as the validator takes it; the tidied one.
pub(super) fn validated_stage(
    native: &native::Program,
    signatures: &ConsoleSignatures,
) -> LowerOutput {
    validated_stage_for(native, signatures, HostFacts::default())
}

/// As [`validated_stage`], for the host `host`.
pub(super) fn validated_stage_for(
    native: &native::Program,
    signatures: &ConsoleSignatures,
    host: HostFacts,
) -> LowerOutput {
    let prepared = prepare(native).unwrap();
    let mut tidied = None;
    for untidied in [true, false] {
        let mut switches = LowerSwitches::default();
        if untidied {
            switches.optimisation = crate::emit::switches::Optimisation::parse(Some("0"));
        }
        let output = lower_program(&LowerInput {
            program: 0,
            native,
            prepared: &prepared,
            signatures,
            host,
            switches,
            modes: crate::lower::options::LowerModes::default(),
        })
        .unwrap();
        assert_eq!(
            signed(&output.finished.container),
            output.finished.container
        );
        tidied = Some(output);
    }
    tidied.unwrap()
}

/// The vertex program whose triangle, of corners (-1, -1), (4, -1) and
/// (-1, 4) by its vertex id, covers the target.
fn covering() -> LowerOutput {
    covering_with(&[], Vec::new(), 0)
}

/// The covering vertex program with `after` exporting further positions
/// after the first, the corner's x in v1 and y in v2, and `outputs` in its
/// signature after the position, `clip_control` its distances.
pub(super) fn covering_with(
    after: &[u32],
    outputs: Vec<ConsoleElement>,
    clip_control: u32,
) -> LowerOutput {
    let mut words = Vec::new();
    for (corner, axis) in [(1, 1), (2, 2)] {
        words.push(vopc("v_cmp_eq_u32", int(corner), 0));
        words.extend(vop3_three(
            "v_cndmask_b32",
            axis,
            CORNERS[0],
            CORNERS[1],
            VCC_LOW,
        ));
    }
    words.extend([vop1("v_mov_b32", 3, int(0)), vop1("v_mov_b32", 4, ONE)]);
    words.extend(exp(POSITION, 0xF, [1, 2, 3, 4], after.is_empty(), false));
    words.extend_from_slice(after);
    words.push(sopp("s_endpgm", 0));
    let native = native::Program {
        stage: Stage::Vs,
        wave64: false,
        vgprs: 8,
        sgprs: 8,
        lds_bytes: 0,
        layout: Vec::new(),
        bindings: Vec::new(),
        io: StageIo::Vertex(Vertex {
            inputs: Vec::new(),
            outputs: Vec::new(),
            user_sgprs: 0,
            fetch: false,
            vgpr_components: 0,
            clip_control,
        }),
        code: code(&words),
    };
    let mut elements = vec![element(
        "SV_Position",
        Semantic::Position,
        Interpolation::NoPerspective,
    )];
    elements.extend(outputs);
    let signatures = ConsoleSignatures {
        inputs: Vec::new(),
        outputs: elements,
        primitives: Vec::new(),
    };
    validated_stage(&native, &signatures)
}

/// The dwords each pixel stores, row by row, `blocks` blocks of four,
/// when `output`'s pixel program is drawn over the target on `gpu`.
pub(super) fn pixels_ran(gpu: &mut Gpu, output: &LowerOutput, blocks: u32) -> Vec<Vec<u32>> {
    pixels_ran_after(gpu, (&covering(), output), blocks)
}

/// The dwords each pixel stores, row by row, `blocks` blocks of four,
/// when `pixel`'s program is drawn over the target on `gpu` after
/// `vertex`'s, 0 where no pixel is drawn.
pub(super) fn pixels_ran_after(
    gpu: &mut Gpu,
    (vertex, output): (&LowerOutput, &LowerOutput),
    blocks: u32,
) -> Vec<Vec<u32>> {
    pixels_ran_given(gpu, (vertex, output), blocks, &[0; USER_WORDS as usize])
}

/// As [`pixels_ran_after`], with `constants` as the root constants both
/// programs read.
pub(super) fn pixels_ran_given(
    gpu: &mut Gpu,
    (vertex, output): (&LowerOutput, &LowerOutput),
    blocks: u32,
    constants: &[u32; USER_WORDS as usize],
) -> Vec<Vec<u32>> {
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
    let program = GraphicsProgram::vertex(
        gpu,
        &signed(&vertex.finished.container),
        &signed(&output.finished.container),
        &[],
        &parameters,
        false,
    )
    .unwrap();
    let bytes = usize::try_from(blocks * BLOCK_BYTES).unwrap();
    let buffer = filled(gpu, &[], bytes);
    gpu.run(|commands| {
        commands.use_graphics(&program);
        commands.graphics_root_constants(0, constants);
        commands.graphics_root_uav(1, &buffer);
        commands.draw_triangles((&buffer, 0, &[]), 3, [WIDTH, HEIGHT]);
    })
    .unwrap();
    let dwords = dwords_of(&buffer, bytes);
    let block = (BLOCK_BYTES / 4) as usize;
    (0..(WIDTH * HEIGHT) as usize)
        .map(|pixel| {
            (0..blocks as usize)
                .flat_map(|index| {
                    let at = block * index + 4 * pixel;
                    dwords[at..at + 4].iter().copied()
                })
                .collect()
        })
        .collect()
}
