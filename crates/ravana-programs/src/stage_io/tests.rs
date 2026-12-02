//! The stage I/O behaviour cases, numbered after the spec's.

use std::collections::BTreeMap;

use super::{Attribute, Barycentric, Export, Interpolation, Io, Meaning, Target, raise};
use crate::encode::{
    attribute, built, code, exp, find, global, input, int, sop1, sop2, sopc, sopp, vgpr, vintrp,
    vop1, vop2, vop3, vop3_three, written,
};
use crate::front::FrontError;
use crate::front::ir::{Program, Site};
use crate::isa::effects::Register;
use crate::native::{
    self, Dispatch, Mesh, Output, PixelInput, Stage, StageIo, Usage, Vertex, VertexInput,
};

/// The inline constant 0.5.
const HALF: u32 = 240;

/// The export target of render target 0.
const COLOR: u32 = 0;

/// The export target of position 0.
const POSITION: u32 = 12;

/// The export target of the primitive.
const PRIMITIVE: u32 = 20;

/// The export target of parameter 0.
const PARAMETER: u32 = 32;

/// The source field of `off`: no scalar address.
const OFF: u32 = 125;

/// The program form of `words` and its stage I/O as `stage` with `io`.
fn raised(words: &[u32], stage: Stage, io: StageIo) -> (Program, Result<Io, FrontError>) {
    let native = native::Program {
        stage,
        wave64: false,
        vgprs: 64,
        sgprs: 106,
        lds_bytes: 0,
        layout: Vec::new(),
        bindings: Vec::new(),
        io,
        code: code(words),
    };
    let program = built(words, native.wave64, native.vgprs);
    let found = raise(&program, &native);
    (program, found)
}

/// The offset and reason of a refusal.
fn refusal(found: Result<Io, FrontError>) -> (u32, &'static str) {
    match found.unwrap_err() {
        FrontError::Refusal { offset, what } => (offset, what),
        FrontError::Isa { reason, .. } => panic!("invalid code: {reason}"),
    }
}

/// A pixel program's stage data with `input_address`, attribute 0 reading
/// generic row 1.
fn pixel(input_address: u32) -> StageIo {
    StageIo::Pixel {
        inputs: vec![PixelInput {
            usage: Usage::Generic,
            row: 1,
            mask: 0xF,
            attribute: 0,
            flat: false,
            half: false,
            packed: false,
            second_row: 0,
        }],
        input_address,
        shader_control: 0,
        patches: Vec::new(),
    }
}

/// A mesh program's stage data with `outputs`.
fn mesh(outputs: Vec<Output>) -> StageIo {
    StageIo::Mesh(Mesh {
        outputs,
        clip_control: 0,
        threads: 64,
        most_vertices: 64,
        most_primitives: 64,
        topology: 2,
        user_sgprs: 0,
    })
}

/// A vertex program's stage data with `inputs` and `outputs`.
fn vertex(inputs: Vec<VertexInput>, outputs: Vec<Output>) -> StageIo {
    StageIo::Vertex(Vertex {
        inputs,
        outputs,
        user_sgprs: 0,
        fetch: false,
        vgpr_components: 3,
        clip_control: 0,
    })
}

/// Generic row `row` exported as `parameter`.
const fn output(row: u8, parameter: u8) -> Output {
    Output {
        usage: Usage::Generic,
        row,
        parameter,
        half: false,
        packed: false,
    }
}

/// Channel `channel` of generic row 1, its high half when `high`.
const fn row_one(channel: u8, high: bool) -> Attribute {
    Attribute {
        usage: Usage::Generic,
        row: 1,
        channel,
        high,
    }
}

/// A weighted half of channel `channel` of generic row 1.
const fn weighted(channel: u8) -> Interpolation {
    Interpolation::Weighted {
        attribute: row_one(channel, false),
    }
}

/// Case 36: a first and a second half of attribute 0's x with input address
/// 2, then an export: v0 and v1 are the perspective-centre weights, v3
/// means nothing, the pair is interpolated and the export goes to colour 0.
#[test]
fn pairs_halves() {
    let words = [
        &[
            vintrp("v_interp_p1_f32", 2, 0, 0, 0),
            vintrp("v_interp_p2_f32", 2, 1, 0, 0),
        ][..],
        &exp(COLOR, 0b11, [2, 3, 0, 0], true, false),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (program, io) = raised(&words, Stage::Ps, pixel(2));
    let io = io.unwrap();
    let first = Site { block: 0, op: 0 };
    let second = Site { block: 0, op: 1 };
    let center = |index| Meaning::Barycentric {
        kind: Barycentric::PerspectiveCenter,
        index,
    };
    let at = |vgpr| input(&program, Register::vector(vgpr));
    assert_eq!(
        io.inputs,
        BTreeMap::from([(at(0), center(0)), (at(1), center(1))])
    );
    assert_eq!(
        io.interpolations,
        BTreeMap::from([(
            second,
            Interpolation::Interpolated {
                attribute: row_one(0, false),
                kind: Barycentric::PerspectiveCenter,
                first: vec![first],
            }
        )])
    );
    assert_eq!(
        io.exports,
        [Export {
            site: Site { block: 0, op: 2 },
            target: Target::Color(0),
            channels: [
                Some(written(&program, second, Register::vector(2))),
                Some(at(3)),
                None,
                None,
            ],
            compressed: false,
            done: true,
        }]
    );
    assert_eq!(io.initialized_sgprs, None);
}

/// Case 37: a second half alone, and a first half of attribute 1, which the
/// stage data does not list, are refused.
#[test]
fn refuses_lone_and_unlisted_halves() {
    let lone = [vintrp("v_interp_p2_f32", 2, 1, 0, 0), sopp("s_endpgm", 0)];
    let (_, io) = raised(&lone, Stage::Ps, pixel(2));
    assert_eq!(refusal(io), (0, "without its first half"));
    let unlisted = [vintrp("v_interp_p1_f32", 2, 0, 1, 0), sopp("s_endpgm", 0)];
    let (_, io) = raised(&unlisted, Stage::Ps, pixel(2));
    assert_eq!(
        refusal(io),
        (0, "an interpolated attribute the stage data does not list")
    );
}

/// Case 38: a first half whose i the program computes leaves both halves
/// weighted.
#[test]
fn weights_computed_barycentrics() {
    let words = [
        &[
            vop2("v_mul_f32", 3, HALF, 0),
            vintrp("v_interp_p1_f32", 2, 3, 0, 0),
            vintrp("v_interp_p2_f32", 2, 1, 0, 0),
        ][..],
        &exp(COLOR, 1, [2, 0, 0, 0], true, false),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (_, io) = raised(&words, Stage::Ps, pixel(2));
    assert_eq!(
        io.unwrap().interpolations,
        BTreeMap::from([
            (Site { block: 0, op: 1 }, weighted(0)),
            (Site { block: 0, op: 2 }, weighted(0)),
        ])
    );
}

/// Case 39: first halves on the two arms of a branch, joined and exported
/// with no second half, are each weighted.
#[test]
fn weights_joined_first_halves() {
    let words = [
        &[
            sopc("s_cmp_eq_u32", 0, int(0)),
            sopp("s_cbranch_scc0", 2),
            vintrp("v_interp_p1_f32", 2, 0, 0, 0),
            sopp("s_branch", 1),
            vintrp("v_interp_p1_f32", 2, 0, 0, 1),
        ][..],
        &exp(COLOR, 1, [2, 0, 0, 0], true, false),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (program, io) = raised(&words, Stage::Ps, pixel(2));
    assert_eq!(
        io.unwrap().interpolations,
        BTreeMap::from([
            (find(&program, "v_interp_p1_f32", 0), weighted(0)),
            (find(&program, "v_interp_p1_f32", 1), weighted(1)),
        ])
    );
}

/// Case 40: a lone `v_interp_p1ll_f16` of attribute 0's high x, exported,
/// is weighted.
#[test]
fn weights_lone_half_precision_first_half() {
    let words = [
        &vop3("v_interp_p1ll_f16", 2, attribute(0, 0, true), vgpr(0))[..],
        &exp(COLOR, 1, [2, 0, 0, 0], true, false),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (_, io) = raised(&words, Stage::Ps, pixel(2));
    assert_eq!(
        io.unwrap().interpolations,
        BTreeMap::from([(
            Site { block: 0, op: 0 },
            Interpolation::Weighted {
                attribute: row_one(0, true),
            }
        )])
    );
}

/// Case 41: a mesh program reading its group input through
/// `v_readfirstlane_b32`, or only after overwriting it on every way lanes
/// take, is accepted; one reading it in each lane is refused at the read.
#[test]
fn checks_mesh_group_reads() {
    let words = [
        &[
            vop1("v_readfirstlane_b32", 2, vgpr(5)),
            sop2("s_lshr_b32", 4, 3, int(24)),
        ][..],
        &exp(PRIMITIVE, 1, [0, 0, 0, 0], true, false),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (program, io) = raised(&words, Stage::Ms, mesh(Vec::new()));
    let io = io.unwrap();
    assert_eq!(
        io.inputs,
        BTreeMap::from([
            (input(&program, Register::vector(5)), Meaning::MeshGroup),
            (input(&program, Register::scalar(3)), Meaning::WaveIndex),
        ])
    );
    assert_eq!(io.exports[0].target, Target::Primitive);
    let end = sopp("s_endpgm", 0);
    let refused: [(Vec<u32>, u32); 6] = [
        (vec![vop1("v_mov_b32", 1, vgpr(5)), end], 0),
        (vec![vop2("v_add_nc_u32", 5, vgpr(5), 1), end], 0),
        (vec![vop1("v_cvt_f32_u32", 5, vgpr(5)), end], 0),
        (
            [&global("global_load_dword", 1, 5, OFF, 0)[..], &[end]].concat(),
            0,
        ),
        (vec![vop1("v_swaprel_b32", 5, vgpr(1)), end], 0),
        (
            vec![
                sopc("s_cmp_eq_u32", 0, int(0)),
                sopp("s_cbranch_scc0", 1),
                vop1("v_mov_b32", 5, int(0)),
                vop1("v_mov_b32", 1, vgpr(5)),
                end,
            ],
            12,
        ),
    ];
    for (words, offset) in refused {
        let (_, io) = raised(&words, Stage::Ms, mesh(Vec::new()));
        assert_eq!(refusal(io), (offset, "the mesh group input read per lane"));
    }
    let accepted = [
        vec![
            vop1("v_mov_b32", 5, int(0)),
            vop1("v_mov_b32", 1, vgpr(5)),
            end,
        ],
        vec![
            sopp("s_cbranch_execz", 1),
            vop1("v_mov_b32", 5, int(0)),
            sopp("s_cbranch_execz", 1),
            vop1("v_mov_b32", 1, vgpr(5)),
            end,
        ],
    ];
    for words in accepted {
        let (_, io) = raised(&words, Stage::Ms, mesh(Vec::new()));
        assert!(io.is_ok());
    }
}

/// Case 42: input address bits 5, 8 and 9 load the linear-centre weights
/// into v0 and v1 and the position's x and y into v2 and v3.
#[test]
fn assigns_pixel_inputs() {
    let words = [
        &exp(COLOR, 0xF, [0, 1, 2, 3], true, false)[..],
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (program, io) = raised(&words, Stage::Ps, pixel((1 << 5) | (1 << 8) | (1 << 9)));
    let linear = |index| Meaning::Barycentric {
        kind: Barycentric::LinearCenter,
        index,
    };
    let at = |vgpr| input(&program, Register::vector(vgpr));
    assert_eq!(
        io.unwrap().inputs,
        BTreeMap::from([
            (at(0), linear(0)),
            (at(1), linear(1)),
            (at(2), Meaning::Position(0)),
            (at(3), Meaning::Position(1)),
        ])
    );
}

/// A vertex program finds its ids and each channel of its attributes; where
/// a channel lands on an id's register the id wins.
#[test]
fn assigns_vertex_inputs() {
    let words = [
        &exp(POSITION, 0xF, [0, 3, 4, 6], true, false)[..],
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let inputs = vec![VertexInput {
        usage: Usage::Generic,
        row: 2,
        mask: 0b1011,
        vgpr: 3,
    }];
    let (program, io) = raised(&words, Stage::Vs, vertex(inputs, Vec::new()));
    let io = io.unwrap();
    let at = |vgpr| input(&program, Register::vector(vgpr));
    let channel = |channel| Meaning::Attribute {
        usage: Usage::Generic,
        row: 2,
        channel,
    };
    assert_eq!(
        io.inputs,
        BTreeMap::from([
            (at(0), Meaning::VertexId),
            (at(3), Meaning::InstanceId),
            (at(4), channel(1)),
            (at(6), channel(3)),
        ])
    );
    assert_eq!(io.exports[0].target, Target::Position(0));
}

/// A compute program finds its thread id from v0 and its group id and
/// group info after its user SGPRs, and counts the SGPRs the hardware
/// sets, the scratch offset among them.
#[test]
fn assigns_compute_inputs() {
    let words = [
        vop2("v_add_nc_u32", 0, vgpr(0), 1),
        sop2("s_add_u32", 5, 2, 3),
        sop1("s_mov_b32", 6, 4),
        sopp("s_endpgm", 0),
    ];
    let dispatch = Dispatch {
        rsrc2: 1 | (2 << 1) | (1 << 7) | (1 << 9) | (1 << 10) | (1 << 11),
        threads: [64, 1, 1],
    };
    let (program, io) = raised(&words, Stage::Cs, StageIo::Compute(dispatch));
    let io = io.unwrap();
    let vector = |vgpr| input(&program, Register::vector(vgpr));
    let scalar = |sgpr| input(&program, Register::scalar(sgpr));
    assert_eq!(
        io.inputs,
        BTreeMap::from([
            (vector(0), Meaning::ThreadId(0)),
            (vector(1), Meaning::ThreadId(1)),
            (scalar(2), Meaning::GroupId(0)),
            (scalar(3), Meaning::GroupId(2)),
            (scalar(4), Meaning::GroupInfo),
        ])
    );
    assert_eq!(io.initialized_sgprs, Some(6));
}

/// Parameter exports find their output by parameter number, per-primitive
/// ones by bit 7; a program without outputs still exports parameter 0,
/// which nothing reads.
#[test]
fn finds_parameter_outputs() {
    let words = [
        &exp(PARAMETER, 1, [0, 0, 0, 0], false, false)[..],
        &exp(PARAMETER + 1, 1, [1, 0, 0, 0], true, false),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let outputs = vec![output(0, 0), output(1, 0x81)];
    let (_, io) = raised(&words, Stage::Ms, mesh(outputs.clone()));
    let targets: Vec<Target> = io.unwrap().exports.iter().map(|out| out.target).collect();
    assert_eq!(
        targets,
        [
            Target::Parameter(outputs[0]),
            Target::PrimitiveOutput(outputs[1])
        ]
    );
    let unread = [
        &exp(PARAMETER, 1, [0, 0, 0, 0], true, false)[..],
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (_, io) = raised(&unread, Stage::Vs, vertex(Vec::new(), Vec::new()));
    assert_eq!(io.unwrap().exports[0].target, Target::Unread);
}

/// A compressed export keeps its flag, each channel reading the half of
/// the VGPR it comes from.
#[test]
fn keeps_compressed_exports() {
    let words = [
        &exp(COLOR + 1, 0xF, [4, 5, 0, 0], true, true)[..],
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (program, io) = raised(&words, Stage::Ps, pixel(2));
    let at = |vgpr| Some(input(&program, Register::vector(vgpr)));
    let export = &io.unwrap().exports[0];
    assert_eq!(export.target, Target::Color(1));
    assert!(export.compressed);
    assert_eq!(export.channels, [at(4), at(4), at(5), at(5)]);
}

/// Parameters the stage data does not list and targets no stage exports to
/// are refused.
#[test]
fn refuses_unlisted_exports() {
    let unlisted = [
        &exp(PARAMETER + 2, 1, [0, 0, 0, 0], true, false)[..],
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (_, io) = raised(&unlisted, Stage::Ms, mesh(vec![output(0, 0)]));
    assert_eq!(
        refusal(io),
        (0, "a parameter export the stage data does not list")
    );
    let target = [
        &exp(10, 1, [0, 0, 0, 0], true, false)[..],
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (_, io) = raised(&target, Stage::Ps, pixel(2));
    assert_eq!(refusal(io), (0, "an export target"));
}

/// `v_interp_mov_f32` reads one vertex; a vertex past P0 and a form the
/// stage I/O does not take are refused.
#[test]
fn reads_vertices() {
    let words = [vintrp("v_interp_mov_f32", 2, 2, 0, 2), sopp("s_endpgm", 0)];
    let (_, io) = raised(&words, Stage::Ps, pixel(2));
    assert_eq!(
        io.unwrap().interpolations,
        BTreeMap::from([(
            Site { block: 0, op: 0 },
            Interpolation::Vertex {
                attribute: row_one(2, false),
                vertex: 2,
            }
        )])
    );
    let past = [vintrp("v_interp_mov_f32", 2, 3, 0, 2), sopp("s_endpgm", 0)];
    let (_, io) = raised(&past, Stage::Ps, pixel(2));
    assert_eq!(refusal(io), (0, "an interpolation form"));
    let form = [
        &vop3_three(
            "v_interp_p1lv_f16",
            2,
            attribute(0, 0, false),
            vgpr(0),
            vgpr(1),
        )[..],
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (_, io) = raised(&form, Stage::Ps, pixel(2));
    assert_eq!(refusal(io), (0, "an interpolation form"));
}

/// A `v_interp_p2_f16` pairs with the first half its third source comes
/// from.
#[test]
fn pairs_half_precision_halves() {
    let words = [
        &vop3("v_interp_p1ll_f16", 2, attribute(0, 1, false), vgpr(0))[..],
        &vop3_three(
            "v_interp_p2_f16",
            3,
            attribute(0, 1, false),
            vgpr(1),
            vgpr(2),
        ),
        &exp(COLOR, 1, [3, 0, 0, 0], true, false),
        &[sopp("s_endpgm", 0)],
    ]
    .concat();
    let (_, io) = raised(&words, Stage::Ps, pixel(2));
    assert_eq!(
        io.unwrap().interpolations,
        BTreeMap::from([(
            Site { block: 0, op: 1 },
            Interpolation::Interpolated {
                attribute: row_one(1, false),
                kind: Barycentric::PerspectiveCenter,
                first: vec![Site { block: 0, op: 0 }],
            }
        )])
    );
}

/// Halves of different channels are refused at the second.
#[test]
fn refuses_mixed_halves() {
    let words = [
        vintrp("v_interp_p1_f32", 2, 0, 0, 0),
        vintrp("v_interp_p2_f32", 2, 1, 0, 1),
        sopp("s_endpgm", 0),
    ];
    let (_, io) = raised(&words, Stage::Ps, pixel(2));
    assert_eq!(refusal(io), (4, "halves of different attributes"));
}

/// A stage that does not take part in translation has no I/O.
#[test]
fn refuses_stages_without_io() {
    let (_, io) = raised(&[sopp("s_endpgm", 0)], Stage::Gs, StageIo::None);
    assert_eq!(refusal(io), (0, "I/O of this stage"));
}
