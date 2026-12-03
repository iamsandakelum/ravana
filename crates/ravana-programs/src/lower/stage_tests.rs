//! The tests of graphics programs' inputs and exports, lowered tidied and
//! untidied and taken by the validator. A vertex program must take its
//! vertex id from an input the signature gets where it lacks it, export
//! its position and a parameter row, dropping the channels no element
//! covers; what is refused gives its reason.

use super::LowerOutput;
use super::options::{HostFacts, LowerSwitches};
use super::{LowerInput, Refusal, lower_program};
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::dxil::tests::signed;
use crate::emit::console_signature::{ConsoleElement, ConsoleSignatures};
use crate::emit::switches::Optimisation;
use crate::encode::{LITERAL, code, exp, sopp, vgpr, vop1};
use crate::native::{self, Output, Stage, StageIo, Usage, Vertex};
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
