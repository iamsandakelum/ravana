//! The tests of graphics programs' inputs and exports, lowered tidied and
//! untidied and taken by the validator. A vertex program must take its
//! vertex id from an input the signature gets where it lacks it, export
//! its position and a parameter row, dropping the channels no element
//! covers. A pixel program must interpolate a pair the hardware takes with
//! loaded barycentrics and a provoking vertex's value, export a render
//! target, and discard the lanes a guarded last export leaves out. What is
//! refused gives its reason.

use super::LowerOutput;
use super::options::{HostFacts, LowerSwitches};
use super::{LowerInput, Refusal, lower_program};
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::dxil::tests::signed;
use crate::emit::console_signature::{ConsoleElement, ConsoleSignatures};
use crate::emit::switches::Optimisation;
use crate::encode::{LITERAL, code, exp, int, sop1, sopp, vgpr, vintrp, vop1, vopc};
use crate::native::{self, Mesh, Output, PixelInput, Stage, StageIo, Usage, Vertex};
use crate::prepare::prepare;

/// The export target of the first position.
const POSITION: u32 = 12;

/// The export target of the first parameter.
const PARAMETER: u32 = 32;

/// The export target of the second position.
const SECOND_POSITION: u32 = 13;

/// An element of one row at `row`, of `columns` floats.
fn element(name: &str, semantic: Semantic, row: u32, columns: u8) -> ConsoleElement {
    ConsoleElement {
        element: Element {
            name: name.to_owned(),
            index: 0,
            semantic,
            component: Component::F32,
            interpolation: Interpolation::Undefined,
            rows: 1,
            columns,
            start: Some((row, 0)),
            used: 0,
        },
        half: false,
    }
}

/// A vertex program running `words`, its outputs the parameter rows
/// `outputs` gives, each half where its flag says.
fn vertex_program(words: &[u32], outputs: &[(u8, bool)]) -> native::Program {
    native::Program {
        stage: Stage::Vs,
        wave64: true,
        vgprs: 16,
        sgprs: 16,
        lds_bytes: 0,
        layout: Vec::new(),
        bindings: Vec::new(),
        io: StageIo::Vertex(Vertex {
            inputs: Vec::new(),
            outputs: (0..)
                .zip(outputs)
                .map(|(parameter, &(row, half))| Output {
                    usage: Usage::Generic,
                    row,
                    parameter,
                    half,
                    packed: false,
                })
                .collect(),
            user_sgprs: 0,
            fetch: false,
            vgpr_components: 0,
            clip_control: 0,
        }),
        code: code(words),
    }
}

/// The signatures of a vertex program writing its position at row 0 and
/// two floats at row 1.
fn signatures() -> ConsoleSignatures {
    ConsoleSignatures {
        inputs: Vec::new(),
        outputs: vec![
            element("SV_Position", Semantic::Position, 0, 4),
            element("TEXCOORD", Semantic::Arbitrary, 1, 2),
        ],
        primitives: Vec::new(),
    }
}

/// `native` lowered with `signatures`, tidied or not.
fn lowered(
    native: &native::Program,
    signatures: &ConsoleSignatures,
    untidied: bool,
) -> Result<LowerOutput, Refusal> {
    let prepared = prepare(native).unwrap();
    let mut switches = LowerSwitches::default();
    if untidied {
        switches.optimisation = Optimisation::parse(Some("0"));
    }
    lower_program(&LowerInput {
        native,
        prepared: &prepared,
        signatures,
        host: HostFacts::default(),
        switches,
    })
}

/// The words exporting the vertex id as a float, then 0, 0 and 1, to
/// `target`, all four channels.
fn exported(target: u32) -> Vec<u32> {
    [
        vec![
            vop1("v_cvt_f32_u32", 1, vgpr(0)),
            vop1("v_mov_b32", 2, LITERAL),
            0,
            vop1("v_mov_b32", 3, LITERAL),
            0,
            vop1("v_mov_b32", 4, LITERAL),
            1.0_f32.to_bits(),
        ],
        exp(target, 0xF, [1, 2, 3, 4], target == POSITION, false).to_vec(),
    ]
    .concat()
}

/// A vertex program exporting its position and a parameter row of which
/// the signature holds two channels: both take the validator, tidied and
/// untidied, and the vertex id comes from an input the signature gets.
#[test]
fn vertex_exports_position_and_parameters() {
    let words = [
        exported(PARAMETER),
        exported(POSITION),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let native = vertex_program(&words, &[(1, false)]);
    let signatures = signatures();
    for untidied in [false, true] {
        let output = lowered(&native, &signatures, untidied).unwrap();
        assert_eq!(
            signed(&output.finished.container),
            output.finished.container
        );
    }
}

/// What vertex exports refuse, by reason: positions past the first, a
/// parameter row no element covers, and a 16-bit output.
#[test]
fn refuses_vertex_exports_it_cannot_take() {
    let signatures = signatures();
    let cases = [
        (
            exported(SECOND_POSITION),
            &[(1, false)][..],
            "clip, cull or point-size exports",
        ),
        (
            exported(PARAMETER),
            &[(2, false)][..],
            "an output the signature lacks",
        ),
        (exported(PARAMETER), &[(1, true)][..], "a 16-bit output"),
    ];
    for (body, outputs, reason) in cases {
        let words = [body, exported(POSITION), vec![sopp("s_endpgm", 0)]].concat();
        let native = vertex_program(&words, outputs);
        let refusal = lowered(&native, &signatures, false).unwrap_err();
        assert_eq!(refusal.reason, reason);
    }
}

/// The export target of render target 0.
const TARGET: u32 = 0;

/// A pixel program running `words`, its barycentrics at the pixel's
/// centre in v0 and v1, reading attributes 0 and 1 at rows 1 and 2.
fn pixel_program(words: &[u32]) -> native::Program {
    let input = |attribute: u8| PixelInput {
        usage: Usage::Generic,
        row: attribute + 1,
        mask: 0xF,
        attribute,
        flat: false,
        half: false,
        packed: false,
        second_row: 0,
    };
    native::Program {
        stage: Stage::Ps,
        wave64: true,
        vgprs: 16,
        sgprs: 16,
        lds_bytes: 0,
        layout: Vec::new(),
        bindings: Vec::new(),
        io: StageIo::Pixel {
            inputs: vec![input(0), input(1)],
            input_address: 2,
            shader_control: 0,
            patches: Vec::new(),
        },
        code: code(words),
    }
}

/// The signatures of a pixel program reading `inputs` and writing render
/// target 0.
fn pixel_signatures(inputs: Vec<ConsoleElement>) -> ConsoleSignatures {
    ConsoleSignatures {
        inputs,
        outputs: vec![element("SV_Target", Semantic::Target, 0, 4)],
        primitives: Vec::new(),
    }
}

/// Two rows of four floats at rows 1 and 2, `TEXCOORD0` and `TEXCOORD1`.
fn two_rows() -> Vec<ConsoleElement> {
    let mut second = element("TEXCOORD", Semantic::Arbitrary, 2, 4);
    second.element.index = 1;
    vec![element("TEXCOORD", Semantic::Arbitrary, 1, 4), second]
}

/// The words interpolating attribute 0's x into v2 and moving attribute
/// 1's y at the provoking vertex into v3.
fn interpolated() -> Vec<u32> {
    vec![
        vintrp("v_interp_p1_f32", 2, 0, 0, 0),
        vintrp("v_interp_p2_f32", 2, 1, 0, 0),
        vintrp("v_interp_mov_f32", 3, 2, 1, 1),
    ]
}

/// A pixel program writing render target 0 from an interpolated channel
/// and a provoking vertex's, and one whose last export runs only where
/// the interpolated channel is above 0, discarding the other lanes: both
/// take the validator, tidied and untidied.
#[test]
fn pixel_interpolates_exports_and_discards() {
    let plain = [
        interpolated(),
        exp(TARGET, 0xF, [2, 3, 2, 3], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let guarded = [
        interpolated(),
        vec![vopc("v_cmpx_lt_f32", int(0), 2)],
        exp(TARGET, 0xF, [2, 3, 2, 3], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let signatures = pixel_signatures(two_rows());
    for words in [plain, guarded] {
        let native = pixel_program(&words);
        for untidied in [false, true] {
            let output = lowered(&native, &signatures, untidied).unwrap();
            assert_eq!(
                signed(&output.finished.container),
                output.finished.container
            );
        }
    }
}

/// What pixel programs refuse, by reason: two elements of one row
/// interpolated two ways, and a render target the signature lacks.
#[test]
fn refuses_pixel_programs_it_cannot_take() {
    let shared = vec![
        element("TEXCOORD", Semantic::Arbitrary, 1, 2),
        ConsoleElement {
            element: Element {
                start: Some((1, 2)),
                ..element("COLOR", Semantic::Arbitrary, 1, 2).element
            },
            half: false,
        },
    ];
    let mixed = [
        vec![
            vintrp("v_interp_p1_f32", 2, 0, 0, 0),
            vintrp("v_interp_p2_f32", 2, 1, 0, 0),
            vintrp("v_interp_mov_f32", 3, 2, 0, 2),
        ],
        exp(TARGET, 0xF, [2, 3, 2, 3], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let elsewhere = [
        interpolated(),
        exp(TARGET + 1, 0xF, [2, 3, 2, 3], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let cases = [
        (mixed, shared, "inputs of one row interpolated two ways"),
        (elsewhere, two_rows(), "an output the signature lacks"),
    ];
    for (words, inputs, reason) in cases {
        let refusal =
            lowered(&pixel_program(&words), &pixel_signatures(inputs), false).unwrap_err();
        assert_eq!(refusal.reason, reason);
    }
}

/// A vertex program reading back the first lane of a VGPR holding a value
/// alike in every lane, moved from an SGPR, takes the lane's own value
/// and needs no other lane: it takes the validator; one reading the first
/// lane of its vertex id is refused outside compute.
#[test]
fn first_lane_of_a_value_alike_in_every_lane() {
    let read = |source: u32| {
        [
            vec![
                sop1("s_mov_b32", 8, int(7)),
                vop1("v_mov_b32", 5, 8),
                vop1("v_readfirstlane_b32", 6, vgpr(source)),
                vop1("v_mov_b32", 7, 6),
            ],
            exp(PARAMETER, 0x3, [7, 7, 7, 7], false, false).to_vec(),
            exported(POSITION),
            vec![sopp("s_endpgm", 0)],
        ]
        .concat()
    };
    let signatures = signatures();
    let alike = vertex_program(&read(5), &[(1, false)]);
    let output = lowered(&alike, &signatures, false).unwrap();
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
    let varying = vertex_program(&read(0), &[(1, false)]);
    let refusal = lowered(&varying, &signatures, false).unwrap_err();
    assert_eq!(refusal.reason, "a cross-lane operation outside compute");
}

/// The export target of a mesh program's primitive.
const PRIMITIVE_TARGET: u32 = 20;

/// A mesh program of `threads` threads running `words`, writing at most
/// three vertices and one primitive, its parameter row 1.
fn mesh_program(words: &[u32], threads: u32) -> native::Program {
    native::Program {
        stage: Stage::Ms,
        wave64: false,
        vgprs: 16,
        sgprs: 16,
        lds_bytes: 0,
        layout: Vec::new(),
        bindings: Vec::new(),
        io: StageIo::Mesh(Mesh {
            outputs: vec![Output {
                usage: Usage::Generic,
                row: 1,
                parameter: 0,
                half: false,
                packed: false,
            }],
            clip_control: 0,
            threads,
            most_vertices: 3,
            most_primitives: 1,
            topology: 2,
            user_sgprs: 0,
        }),
        code: code(words),
    }
}

/// A mesh group of 32 threads, more than the three vertices and the one
/// primitive it writes, exporting each lane's position and parameter row
/// and a triangle of vertices 0, 1 and 2: its prologue sets the counts and
/// culls the primitive slot, and it takes the validator, tidied and
/// untidied.
#[test]
fn mesh_writes_vertices_and_a_primitive() {
    let words = [
        exported(PARAMETER),
        exported(POSITION),
        vec![vop1("v_mov_b32", 5, LITERAL), 1 << 10 | 2 << 20],
        exp(PRIMITIVE_TARGET, 0x1, [5, 5, 5, 5], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let native = mesh_program(&words, 32);
    let signatures = signatures();
    for untidied in [false, true] {
        let output = lowered(&native, &signatures, untidied).unwrap();
        assert_eq!(
            signed(&output.finished.container),
            output.finished.container
        );
    }
    let refusal = lowered(&mesh_program(&words, 256), &signatures, false).unwrap_err();
    assert_eq!(refusal.reason, "a mesh shader beyond the host's limits");
}
