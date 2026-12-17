//! The tests of graphics programs' inputs and exports, lowered tidied and
//! untidied and taken by the validator. A vertex program must take its
//! vertex id from an input the signature gets where it lacks it, export
//! its position and a parameter row, dropping the channels no element
//! covers, and export 16-bit rows alone and packed two a dword. A pixel
//! program must interpolate a pair the hardware takes with loaded
//! barycentrics and a provoking vertex's value, 16-bit inputs among them,
//! export a render target, and discard the lanes a guarded last export
//! leaves out, count its host wave's lanes and the lanes below its own,
//! and sample through a table's texture at the level the quad's
//! derivatives give, with a bias and a comparison, and ask that level; its
//! front face is 1 or 0, and its colour exports go to the render targets
//! the signature holds, in row order. Halves it weighs itself, from
//! barycentrics it reads as data, and another vertex's value of an
//! interpolated row read the row per vertex. A mesh program's outputs past
//! the host's 32 KiB at its thread count keep those maxima and build a
//! pipeline on WARP and the card. What is refused gives its reason.

use ravana_d3d::GraphicsProgram;

use super::LowerOutput;
use super::card::{gpus, table_program};
use super::cross::MESH_FIRST_LANE;
use super::options::{HostFacts, LowerSwitches};
use super::{LowerInput, Refusal, lower_program};
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::dxil::tests::signed;
use crate::emit::console_signature::{ConsoleElement, ConsoleSignatures};
use crate::emit::switches::Optimisation;
use crate::encode::{
    DPP, LITERAL, attribute, code, ds, exp, int, mimg, smem, sop1, sop2, sopc, sopp, vgpr, vintrp,
    vop1, vop2, vop3, vop3_three, vopc,
};
use crate::native::{self, Mesh, Output, PixelInput, ResourceKind, Stage, StageIo, Usage, Vertex};
use crate::prepare::prepare;

/// The export target of the first position.
pub(super) const POSITION: u32 = 12;

/// The export target of the first parameter.
pub(super) const PARAMETER: u32 = 32;

/// The export target of the second position.
const SECOND_POSITION: u32 = 13;

/// An element of one row at `row`, of `columns` floats.
pub(super) fn element(name: &str, semantic: Semantic, row: u32, columns: u8) -> ConsoleElement {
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
    let outputs: Vec<(u8, bool, bool)> = outputs
        .iter()
        .map(|&(row, half)| (row, half, false))
        .collect();
    vertex_writing(words, &outputs)
}

/// A vertex program running `words`, its outputs the parameter rows
/// `outputs` gives, each half and packing two rows where its flags say.
fn vertex_writing(words: &[u32], outputs: &[(u8, bool, bool)]) -> native::Program {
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
                .map(|(parameter, &(row, half, packed))| Output {
                    usage: Usage::Generic,
                    row,
                    parameter,
                    half,
                    packed,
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
        program: 0,
        native,
        prepared: &prepared,
        signatures,
        host: HostFacts::default(),
        switches,
        modes: crate::lower::options::LowerModes::default(),
    })
}

/// The words exporting the vertex id as a float, then 0, 0 and 1, to
/// `target`, all four channels.
pub(super) fn exported(target: u32) -> Vec<u32> {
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

/// What vertex exports refuse, by reason: distances beside a render target
/// index, a parameter row no element covers, and dwords stored to an
/// output the console holds in 16 bits that the stage data gives 32.
#[test]
fn refuses_vertex_exports_it_cannot_take() {
    let mut narrow = signatures();
    narrow.outputs[1].half = true;
    let mut indexed = signatures();
    indexed.outputs.push(ConsoleElement {
        element: Element {
            component: Component::U32,
            ..element(
                "SV_RenderTargetArrayIndex",
                Semantic::RenderTargetArrayIndex,
                2,
                1,
            )
            .element
        },
        half: false,
    });
    let cases = [
        (
            exported(SECOND_POSITION),
            indexed,
            "clip, cull or point-size exports",
        ),
        (
            exported(PARAMETER),
            ConsoleSignatures {
                outputs: vec![element("SV_Position", Semantic::Position, 0, 4)],
                ..signatures()
            },
            "an output the signature lacks",
        ),
        (
            exported(PARAMETER),
            narrow,
            "a 16-bit output the stage data does not mark",
        ),
    ];
    for (body, signatures, reason) in cases {
        let words = [body, exported(POSITION), vec![sopp("s_endpgm", 0)]].concat();
        let native = vertex_program(&words, &[(1, false)]);
        let refusal = lowered(&native, &signatures, false).unwrap_err();
        assert_eq!(refusal.reason, reason);
    }
}

/// An element of one row at `row`, from column `column`, of `columns`
/// floats the console holds in 16 bits, its index four a row and one a
/// column.
pub(super) fn half_element(row: u32, column: u8, columns: u8) -> ConsoleElement {
    let mut element = element("TEXCOORD", Semantic::Arbitrary, row, columns);
    element.element.index = 4 * row + u32::from(column);
    element.element.start = Some((row, column));
    element.half = true;
    element
}

/// A vertex program exporting a 16-bit row alone and a parameter packing
/// two 16-bit rows a dword, an element behind another among them: both
/// take the validator, tidied and untidied.
#[test]
fn vertex_exports_halves() {
    let words = [
        exported(PARAMETER),
        exported(PARAMETER + 1),
        exported(POSITION),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let native = vertex_writing(&words, &[(1, true, false), (2, true, true)]);
    let signatures = ConsoleSignatures {
        outputs: vec![
            element("SV_Position", Semantic::Position, 0, 4),
            half_element(1, 0, 4),
            half_element(2, 0, 2),
            half_element(2, 2, 2),
            half_element(3, 0, 3),
        ],
        ..ConsoleSignatures::default()
    };
    for untidied in [false, true] {
        let output = lowered(&native, &signatures, untidied).unwrap();
        assert_eq!(
            signed(&output.finished.container),
            output.finished.container
        );
    }
}

/// The export target of render target 0.
pub(super) const TARGET: u32 = 0;

/// A pixel program's input of attribute `attribute` at row `row`, in 16
/// bits and packing two rows where the flags say.
pub(super) const fn pixel_input(attribute: u8, row: u8, half: bool, packed: bool) -> PixelInput {
    PixelInput {
        usage: Usage::Generic,
        row,
        mask: 0xF,
        attribute,
        flat: false,
        half,
        packed,
        second_row: row,
    }
}

/// A pixel program running `words`, its barycentrics at the pixel's
/// centre in v0 and v1, reading attributes 0 and 1 at rows 1 and 2.
fn pixel_program(words: &[u32]) -> native::Program {
    pixel_reading(
        words,
        vec![
            pixel_input(0, 1, false, false),
            pixel_input(1, 2, false, false),
        ],
    )
}

/// A pixel program running `words`, its barycentrics at the pixel's
/// centre in v0 and v1, reading `inputs`.
pub(super) fn pixel_reading(words: &[u32], inputs: Vec<PixelInput>) -> native::Program {
    native::Program {
        stage: Stage::Ps,
        wave64: true,
        vgprs: 16,
        sgprs: 16,
        lds_bytes: 0,
        layout: Vec::new(),
        bindings: Vec::new(),
        io: StageIo::Pixel {
            inputs,
            input_address: 2,
            shader_control: 0,
            patches: Vec::new(),
        },
        code: code(words),
    }
}

/// The signatures of a pixel program reading `inputs` and writing render
/// target 0.
pub(super) fn pixel_signatures(inputs: Vec<ConsoleElement>) -> ConsoleSignatures {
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

/// A pixel program whose row 3, which it never reads, holds a float and an
/// integer element: the float takes the integer's constant mode, so the
/// row interpolates alike and the program takes the validator, tidied and
/// untidied.
#[test]
fn settles_rows_nothing_reads() {
    let mut inputs = two_rows();
    let mut float = element("TEXCOORD", Semantic::Arbitrary, 3, 1);
    float.element.index = 2;
    let mut integer = element("TEXCOORD", Semantic::Arbitrary, 3, 1);
    integer.element.index = 3;
    integer.element.component = Component::U32;
    integer.element.start = Some((3, 1));
    inputs.extend([float, integer]);
    let words = [
        interpolated(),
        exp(TARGET, 0xF, [2, 3, 2, 3], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    for untidied in [false, true] {
        let output = lowered(
            &pixel_program(&words),
            &pixel_signatures(inputs.clone()),
            untidied,
        )
        .unwrap();
        assert_eq!(
            signed(&output.finished.container),
            output.finished.container
        );
    }
}

/// The `op_sel` bit of a long encoding's first word that writes a 16-bit
/// result to the destination's high half.
const HIGH_RESULT: u32 = 1 << 14;

/// The words interpolating attribute `attribute`'s `channel` in 16 bits,
/// its first half into v4 and its second into the low or high half of
/// `destination`.
fn interpolated_half(attribute_index: u32, channel: u32, destination: u32, high: bool) -> Vec<u32> {
    let [head, tail] = vop3_three(
        "v_interp_p2_f16",
        destination,
        attribute(attribute_index, channel, false),
        vgpr(1),
        vgpr(4),
    );
    let first = vop3(
        "v_interp_p1ll_f16",
        4,
        attribute(attribute_index, channel, false),
        vgpr(0),
    );
    let high = if high { HIGH_RESULT } else { 0 };
    [first.to_vec(), vec![head | high, tail]].concat()
}

/// A pixel program interpolating two channels of a 16-bit row alone into
/// the halves of one register and moving a packing parameter's dword at
/// the provoking vertex, then writing render target 0: it takes the
/// validator, tidied and untidied.
#[test]
fn pixel_interpolates_halves() {
    let words = [
        interpolated_half(0, 0, 2, false),
        interpolated_half(0, 1, 2, true),
        vec![vintrp("v_interp_mov_f32", 3, 2, 1, 1)],
        exp(TARGET, 0xF, [2, 3, 2, 3], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let native = pixel_reading(
        &words,
        vec![
            pixel_input(0, 1, true, false),
            pixel_input(1, 2, true, true),
        ],
    );
    let signatures = pixel_signatures(vec![
        half_element(1, 0, 4),
        half_element(2, 0, 4),
        half_element(3, 0, 2),
    ]);
    for untidied in [false, true] {
        let output = lowered(&native, &signatures, untidied).unwrap();
        assert_eq!(
            signed(&output.finished.container),
            output.finished.container
        );
    }
}

/// What 16-bit interpolation refuses, by reason: a 32-bit pair of a 16-bit
/// input, a 16-bit pair of a 32-bit input, and the high half of a row
/// alone, which no element holds.
#[test]
fn refuses_halves_it_cannot_take() {
    let program = |body: Vec<u32>, half: bool| {
        let words = [
            body,
            exp(TARGET, 0xF, [2, 2, 2, 2], true, false).to_vec(),
            vec![sopp("s_endpgm", 0)],
        ]
        .concat();
        pixel_reading(&words, vec![pixel_input(0, 1, half, false)])
    };
    let wide = vec![
        vintrp("v_interp_p1_f32", 2, 0, 0, 0),
        vintrp("v_interp_p2_f32", 2, 1, 0, 0),
    ];
    let mut high = interpolated_half(0, 0, 2, false);
    high[1] |= attribute(0, 0, true);
    high[3] |= attribute(0, 0, true);
    let cases = [
        (
            program(wide, true),
            half_element(1, 0, 4),
            "32-bit interpolation of a 16-bit input",
        ),
        (
            program(interpolated_half(0, 0, 2, false), false),
            element("TEXCOORD", Semantic::Arbitrary, 1, 4),
            "a 16-bit read of a 32-bit input",
        ),
        (
            program(high, true),
            half_element(1, 0, 4),
            "a packed input half no element holds",
        ),
    ];
    for (native, input, reason) in cases {
        let refusal = lowered(&native, &pixel_signatures(vec![input]), false).unwrap_err();
        assert_eq!(refusal.reason, reason);
    }
}

/// A vertex program reading back the first lane of a VGPR holding a value
/// alike in every lane, moved from an SGPR, takes the lane's own value
/// and needs no other lane; one reading the first lane of its vertex id
/// reads the host wave's first lane, its host wave standing for the
/// console's: both take the validator.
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
    let output = lowered(&varying, &signatures, false).unwrap();
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
}

/// A pixel program reading back the first lane of an interpolated value
/// under a guard, the lanes past the host wave's sixteenth, reads the first
/// lane of the guard's ballot, its helper lanes their own value: it takes
/// the validator, tidied and untidied.
#[test]
fn pixel_reads_the_host_waves_first_lane() {
    let words = [
        interpolated(),
        vop3("v_mbcnt_lo_u32_b32", 5, MINUS_ONE, int(0)).to_vec(),
        vop3("v_mbcnt_hi_u32_b32", 5, MINUS_ONE, vgpr(5)).to_vec(),
        vec![
            vopc("v_cmp_lt_u32", int(16), 5),
            sop1("s_and_saveexec_b64", 12, VCC_LOW),
            vop1("v_readfirstlane_b32", 14, vgpr(2)),
            vop1("v_mov_b32", 2, 14),
            sop2("s_or_b64", EXEC_LOW, EXEC_LOW, 12),
        ],
        exp(TARGET, 0xF, [2, 3, 2, 3], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let native = pixel_program(&words);
    let signatures = pixel_signatures(two_rows());
    for untidied in [false, true] {
        let output = lowered(&native, &signatures, untidied).unwrap();
        assert_eq!(
            signed(&output.finished.container),
            output.finished.container
        );
    }
}

/// The scalar code of `EXEC`'s low dword.
const EXEC_LOW: u32 = 126;

/// The scalar code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The inline constant -1.
const MINUS_ONE: u32 = 193;

/// The words counting the wave's lanes into s8 and the lanes below this
/// one in the mask `source` names into v5, both written to render target
/// 0 as floats.
fn counted(source: u32) -> Vec<u32> {
    [
        vec![sop1("s_bcnt1_i32_b64", 8, EXEC_LOW)],
        vop3("v_mbcnt_lo_u32_b32", 5, source, int(0)).to_vec(),
        vop3("v_mbcnt_hi_u32_b32", 5, source, vgpr(5)).to_vec(),
        vec![
            vop1("v_mov_b32", 6, 8),
            vop1("v_cvt_f32_u32", 5, vgpr(5)),
            vop1("v_cvt_f32_u32", 6, vgpr(6)),
        ],
        exp(TARGET, 0xF, [5, 6, 5, 6], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// A pixel program counting its wave's lanes and the lanes below its own,
/// in the mask -1 and in `EXEC`, takes the validator, tidied and untidied;
/// a count below the lane of a number laid out as the console's lanes is
/// refused, and so is a mesh program's count of its wave's lanes.
#[test]
fn pixel_counts_host_wave_lanes() {
    let pixel = pixel_signatures(two_rows());
    for source in [MINUS_ONE, EXEC_LOW] {
        let native = pixel_program(&counted(source));
        for untidied in [false, true] {
            let output = lowered(&native, &pixel, untidied).unwrap();
            assert_eq!(
                signed(&output.finished.container),
                output.finished.container
            );
        }
    }
    let laid_out = [vec![sop1("s_mov_b32", 9, int(15))], counted(9)].concat();
    let refusal = lowered(&pixel_program(&laid_out), &pixel, false).unwrap_err();
    assert_eq!(
        refusal.reason,
        "v_mbcnt of a mask that is no ballot (console lane layout)"
    );
    let mesh = [
        vec![
            sop1("s_bcnt1_i32_b64", 8, EXEC_LOW),
            vop1("v_mov_b32", 6, 8),
        ],
        exp(PARAMETER, 0xF, [6, 6, 6, 6], false, false).to_vec(),
        exported(POSITION),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let refusal = lowered(&mesh_program(&mesh, 32), &signatures(), false).unwrap_err();
    assert_eq!(refusal.reason, "a lane mask read as data");
}

/// The first SGPR of a pixel program's texture descriptor.
const TEXTURE: u32 = 16;

/// The first SGPR of a pixel program's immediate sampler.
const SAMPLER: u32 = 40;

/// The words of an immediate sampler filtering linearly.
const LINEAR: [u32; 4] = [0x3092, 0x00F0_0000, 0x0450_0000, 0];

/// The sampling instruction `name` of a 2D texture, data VGPR `data` at
/// address VGPR `address`, the channels `dmask` names, through the
/// texture and sampler a pixel program loads.
fn sampled(name: &str, data: u32, address: u32, dmask: u32) -> Vec<u32> {
    let [head, tail] = mimg(name, data, address, TEXTURE, SAMPLER);
    vec![
        (head & !(0x7 << 3) & !(0xF << 8)) | (1 << 3) | (dmask << 8),
        tail,
    ]
}

/// A pixel program sampling the 2D texture of a table's first entry,
/// loaded from user dword 6, through an immediate sampler, at an
/// interpolated channel and a provoking vertex's: at the level the quad's
/// derivatives give, with a bias of
/// 1, compared with 0.5, and asking that level clamped and not; it writes
/// render target 0 and takes the validator, tidied and untidied. A vertex
/// program asking the level is refused by the instruction's name.
#[test]
fn pixel_samples_at_derived_levels() {
    let body = |stage: Stage| {
        let ask = sampled("image_get_lod", 19, 2, 0x3);
        let mut words = vec![sop1("s_mov_b32", 12, 6), sop1("s_mov_b32", 13, int(0))];
        words.extend(smem("s_load_dwordx8", TEXTURE, 12, 0));
        words.extend(
            (SAMPLER..)
                .zip(LINEAR)
                .flat_map(|(register, word)| [sop1("s_mov_b32", register, LITERAL), word]),
        );
        if stage == Stage::Vs {
            return [
                words,
                ask,
                exp(PARAMETER, 0x1, [19, 19, 19, 19], false, false).to_vec(),
                exported(POSITION),
                vec![sopp("s_endpgm", 0)],
            ]
            .concat();
        }
        words.extend(interpolated());
        words.extend([
            vop1("v_mov_b32", 12, LITERAL),
            1.0_f32.to_bits(),
            vop1("v_mov_b32", 13, vgpr(2)),
            vop1("v_mov_b32", 14, vgpr(3)),
            vop1("v_mov_b32", 16, LITERAL),
            0.5_f32.to_bits(),
            vop1("v_mov_b32", 17, vgpr(2)),
            vop1("v_mov_b32", 18, vgpr(3)),
        ]);
        [
            words,
            sampled("image_sample", 4, 2, 0xF),
            sampled("image_sample_b", 8, 12, 0xF),
            sampled("image_sample_c", 15, 16, 0x1),
            ask,
            exp(TARGET, 0xF, [4, 8, 15, 19], true, false).to_vec(),
            vec![sopp("s_endpgm", 0)],
        ]
        .concat()
    };
    let table = |stage: Stage| {
        let mut program = table_program(&body(stage), &[(ResourceKind::Srv, 0, 0)], false);
        let shaped = match stage {
            Stage::Vs => vertex_program(&[], &[(1, false)]),
            _ => pixel_program(&[]),
        };
        program.stage = stage;
        program.vgprs = 24;
        program.io = shaped.io;
        program
    };
    let pixel = pixel_signatures(two_rows());
    for untidied in [false, true] {
        let output = lowered(&table(Stage::Ps), &pixel, untidied).unwrap();
        assert_eq!(
            signed(&output.finished.container),
            output.finished.container
        );
    }
    let refusal = lowered(&table(Stage::Vs), &signatures(), false).unwrap_err();
    assert_eq!(refusal.reason, "image_get_lod");
}

/// The inline constant 0.5.
const INLINE_HALF: u32 = 240;

/// A pixel program interpolating attribute 0's x with weights it makes
/// from its barycentrics, halved, attribute 1's x as the hardware does and
/// its value at vertex 1 less the provoking vertex's, and writing those
/// and its barycentrics read as data to render target 0: both rows are
/// read per vertex, and it takes the validator, tidied and untidied.
#[test]
fn pixel_weighs_halves_and_reads_vertices() {
    let words = [
        vec![
            vop2("v_mul_f32", 6, INLINE_HALF, 0),
            vop2("v_mul_f32", 7, INLINE_HALF, 1),
            vintrp("v_interp_p1_f32", 2, 6, 0, 0),
            vintrp("v_interp_p2_f32", 2, 7, 0, 0),
            vintrp("v_interp_p1_f32", 3, 0, 1, 0),
            vintrp("v_interp_p2_f32", 3, 1, 1, 0),
            vintrp("v_interp_mov_f32", 4, 0, 1, 0),
            vop1("v_mov_b32", 5, vgpr(1)),
        ],
        exp(TARGET, 0xF, [2, 3, 4, 5], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let native = pixel_program(&words);
    let signatures = pixel_signatures(two_rows());
    for untidied in [false, true] {
        let output = lowered(&native, &signatures, untidied).unwrap();
        assert_eq!(
            signed(&output.finished.container),
            output.finished.container
        );
    }
}

/// The bit of `SPI_PS_INPUT_ADDR` that loads the front face.
const FRONT_FACE: u32 = 1 << 12;

/// A pixel program writing 1.0 where its primitive faces the viewer and 0
/// where not, tested as the console's code tests it, to the render
/// targets of colour exports 1 and 0 under a signature holding targets 0
/// and 2: it takes the validator, tidied and untidied. A colour export 2
/// there is refused, as only two targets are held.
#[test]
fn pixel_front_face_and_compacted_targets() {
    let words = |second: u32| {
        [
            vec![
                vopc("v_cmp_ne_u32", int(0), 2),
                vop1("v_mov_b32", 4, 242),
                vop2("v_cndmask_b32", 3, int(0), 4),
            ],
            exp(TARGET + second, 0xF, [3, 3, 3, 3], false, false).to_vec(),
            exp(TARGET, 0xF, [3, 3, 3, 3], true, false).to_vec(),
            vec![sopp("s_endpgm", 0)],
        ]
        .concat()
    };
    let program = |second: u32| {
        let mut native = pixel_reading(&words(second), Vec::new());
        native.io = StageIo::Pixel {
            inputs: Vec::new(),
            input_address: 2 | FRONT_FACE,
            shader_control: 0,
            patches: Vec::new(),
        };
        native
    };
    let mut front = element("SV_IsFrontFace", Semantic::IsFrontFace, 0, 1);
    front.element.component = Component::U32;
    front.element.start = None;
    let signatures = ConsoleSignatures {
        inputs: vec![front],
        outputs: vec![
            element("SV_Target", Semantic::Target, 0, 4),
            ConsoleElement {
                element: Element {
                    index: 2,
                    ..element("SV_Target", Semantic::Target, 2, 4).element
                },
                half: false,
            },
        ],
        primitives: Vec::new(),
    };
    for untidied in [false, true] {
        let output = lowered(&program(1), &signatures, untidied).unwrap();
        assert_eq!(
            signed(&output.finished.container),
            output.finished.container
        );
    }
    let refusal = lowered(&program(2), &signatures, false).unwrap_err();
    assert_eq!(refusal.reason, "an output the signature lacks");
}

/// The export target of a mesh program's primitive.
pub(super) const PRIMITIVE_TARGET: u32 = 20;

/// A mesh program of `threads` threads running `words`, writing at most
/// three vertices and one primitive, its parameter row 1.
pub(super) fn mesh_program(words: &[u32], threads: u32) -> native::Program {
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

/// A mesh program's group shared memory is its record's size rounded up
/// to 1 KiB.
#[test]
fn mesh_group_memory_rounds_to_granules() {
    let mut native = mesh_program(&[], 32);
    for (recorded, allocated) in [(0, 0), (3072, 3072), (10_368, 11_264)] {
        native.lds_bytes = recorded;
        assert_eq!(native.lds_allocated(), allocated, "{recorded}");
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

/// A mesh group of two console waves of 64 lanes counting the lanes below
/// its own in -1 and in a number, both exact from the thread's place in
/// its console wave, and exporting the counts as a parameter row takes the
/// validator, tidied and untidied.
#[test]
fn mesh_counts_console_lanes() {
    let words = [
        vec![sop1("s_mov_b32", 9, LITERAL), 0x0F0F_0F0F],
        vop3("v_mbcnt_lo_u32_b32", 5, MINUS_ONE, int(0)).to_vec(),
        vop3("v_mbcnt_hi_u32_b32", 5, MINUS_ONE, vgpr(5)).to_vec(),
        vop3("v_mbcnt_lo_u32_b32", 6, 9, int(0)).to_vec(),
        vop3("v_mbcnt_hi_u32_b32", 6, 9, vgpr(6)).to_vec(),
        vec![
            vop1("v_cvt_f32_u32", 5, vgpr(5)),
            vop1("v_cvt_f32_u32", 6, vgpr(6)),
        ],
        exp(PARAMETER, 0xF, [5, 6, 5, 6], false, false).to_vec(),
        exported(POSITION),
        vec![vop1("v_mov_b32", 5, LITERAL), 1 << 10 | 2 << 20],
        exp(PRIMITIVE_TARGET, 0x1, [5, 5, 5, 5], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let mut native = mesh_program(&words, 128);
    native.wave64 = true;
    let signatures = signatures();
    for untidied in [false, true] {
        let output = lowered(&native, &signatures, untidied).unwrap();
        assert_eq!(
            signed(&output.finished.container),
            output.finished.container
        );
    }
}

/// The SGPR pair a mask set in every lane or none is made in.
const SELECT_MASK: u32 = 10;

/// The words of a mesh program putting its wave's index in s9 and running
/// `body`, then reading back the first lane of VGPR `source` and exporting
/// it as a parameter row, with its position and a triangle.
fn mesh_first_lane(body: Vec<u32>, source: u32) -> Vec<u32> {
    [
        vec![sop2("s_bfe_u32", 9, 3, LITERAL), 0x0004_0018],
        body,
        vec![
            vop1("v_readfirstlane_b32", 12, vgpr(source)),
            vop1("v_cvt_f32_u32", 6, 12),
        ],
        exp(PARAMETER, 0xF, [6, 6, 6, 6], false, false).to_vec(),
        exported(POSITION),
        vec![vop1("v_mov_b32", 7, LITERAL), 1 << 10 | 2 << 20],
        exp(PRIMITIVE_TARGET, 0x1, [7, 7, 7, 7], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// The words putting the console lane of a mesh program in VGPR 8.
fn mesh_lane() -> Vec<u32> {
    [
        vop3("v_mbcnt_lo_u32_b32", 8, MINUS_ONE, int(0)).to_vec(),
        vop3("v_mbcnt_hi_u32_b32", 8, MINUS_ONE, vgpr(8)).to_vec(),
    ]
    .concat()
}

/// A mesh program in console waves of 64 lanes reads back the first lane of
/// values alike in every lane as the lane's own: a select by a mask an SCC
/// sets in every lane or none, the group's input, the arms of a branch on
/// an SCC joined, and an accumulation into a value alike; these take the
/// validator. A select by a compare of the lane, the arms of a branch on it
/// joined, an accumulation into the lane and a sum reading it, read where
/// every thread runs once, take it too, exchanged through the memory the
/// group shares; a read inside the branch, which only some threads run,
/// takes the host wave's own first lane and says so among its inexact
/// forms.
#[test]
fn mesh_reads_first_lanes_of_values_alike_in_every_lane() {
    let alike = [
        (
            vec![
                sopc("s_cmp_eq_u32", 9, int(0)),
                sop2("s_cselect_b64", SELECT_MASK, EXEC_LOW, int(0)),
            ]
            .into_iter()
            .chain(vop3_three("v_cndmask_b32", 6, int(0), int(1), SELECT_MASK))
            .collect(),
            6,
        ),
        (Vec::new(), 5),
        (
            vec![
                sopc("s_cmp_eq_u32", 9, int(0)),
                sopp("s_cbranch_scc1", 2),
                vop1("v_mov_b32", 6, int(4)),
                sopp("s_branch", 1),
                vop1("v_mov_b32", 6, int(8)),
            ],
            6,
        ),
        (
            vec![vop1("v_mov_b32", 6, 9), vop2("v_fmac_f32", 6, 9, 6)],
            6,
        ),
    ];
    let signatures = signatures();
    for (body, source) in alike {
        let mut native = mesh_program(&mesh_first_lane(body, source), 128);
        native.wave64 = true;
        for untidied in [false, true] {
            let output = lowered(&native, &signatures, untidied).unwrap();
            assert_eq!(
                signed(&output.finished.container),
                output.finished.container
            );
        }
    }
    let varying = [
        [
            mesh_lane(),
            vec![
                vopc("v_cmp_eq_u32", int(0), 8),
                vop1("v_mov_b32", 7, int(1)),
                vop2("v_cndmask_b32", 6, int(0), 7),
            ],
        ]
        .concat(),
        [
            mesh_lane(),
            vec![
                vopc("v_cmp_gt_u32", int(16), 8),
                vop1("v_mov_b32", 6, int(4)),
                sop1("s_and_saveexec_b64", 12, VCC_LOW),
                sopp("s_cbranch_execz", 1),
                vop1("v_mov_b32", 6, int(8)),
                sop2("s_or_b64", EXEC_LOW, EXEC_LOW, 12),
            ],
        ]
        .concat(),
        [
            mesh_lane(),
            vec![vop1("v_mov_b32", 6, vgpr(8)), vop2("v_fmac_f32", 6, 9, 7)],
        ]
        .concat(),
        [
            mesh_lane(),
            vec![vop1("v_mov_b32", 6, vgpr(8)), vop2("v_add_f32", 6, 9, 6)],
        ]
        .concat(),
    ];
    for body in varying {
        let mut native = mesh_program(&mesh_first_lane(body, 6), 128);
        native.wave64 = true;
        for untidied in [false, true] {
            let output = lowered(&native, &signatures, untidied).unwrap();
            assert_eq!(
                signed(&output.finished.container),
                output.finished.container
            );
        }
    }
    let inside = [
        mesh_lane(),
        vec![
            vopc("v_cmp_gt_u32", int(16), 8),
            vop1("v_mov_b32", 6, int(4)),
            sop1("s_and_saveexec_b64", 12, VCC_LOW),
            sopp("s_cbranch_execz", 2),
            vop1("v_readfirstlane_b32", 14, vgpr(8)),
            vop1("v_mov_b32", 6, 14),
            sop2("s_or_b64", EXEC_LOW, EXEC_LOW, 12),
        ],
    ]
    .concat();
    let mut native = mesh_program(&mesh_first_lane(inside, 6), 128);
    native.wave64 = true;
    let output = lowered(&native, &signatures, false).unwrap();
    assert_eq!(output.finished.inexact, [MESH_FIRST_LANE]);
}

/// A mesh program in console waves of 64 lanes reading lane 2 of its
/// quad by a bitmask swizzle and swapping across X by a DPP quad
/// permutation takes the validator, tidied and untidied; a swizzle leaving
/// the quad is refused.
#[test]
fn mesh_reads_its_quads() {
    let words = |offset: u32| {
        [
            mesh_lane(),
            ds("ds_swizzle_b32", 6, 8, offset).to_vec(),
            vec![
                sopp("s_waitcnt", 0),
                vop1("v_mov_b32", 7, DPP),
                8 | (0xB1 << 8) | (1 << 18) | (1 << 19) | (0xF << 24) | (0xF << 28),
                vop1("v_cvt_f32_u32", 6, vgpr(6)),
                vop1("v_cvt_f32_u32", 7, vgpr(7)),
            ],
            exp(PARAMETER, 0xF, [6, 7, 6, 7], false, false).to_vec(),
            exported(POSITION),
            vec![vop1("v_mov_b32", 7, LITERAL), 1 << 10 | 2 << 20],
            exp(PRIMITIVE_TARGET, 0x1, [7, 7, 7, 7], true, false).to_vec(),
            vec![sopp("s_endpgm", 0)],
        ]
        .concat()
    };
    let signatures = signatures();
    let mut native = mesh_program(&words(0x1C | (2 << 5)), 128);
    native.wave64 = true;
    for untidied in [false, true] {
        let output = lowered(&native, &signatures, untidied).unwrap();
        assert_eq!(
            signed(&output.finished.container),
            output.finished.container
        );
    }
    let mut leaving = mesh_program(&words(0x1F | (4 << 10)), 128);
    leaving.wave64 = true;
    let refusal = lowered(&leaving, &signatures, false).unwrap_err();
    assert_eq!(refusal.reason, "a cross-lane operation outside compute");
}

/// A mesh program of 128 threads exporting its position and `rows`
/// parameter rows, its console maxima `most` vertices and primitives,
/// with its signatures.
pub(super) fn mesh_of_rows(rows: u32, most: u32) -> (native::Program, ConsoleSignatures) {
    let mut outputs = vec![element("SV_Position", Semantic::Position, 0, 4)];
    for row in 1..=rows {
        let mut parameter = element("TEXCOORD", Semantic::Arbitrary, row, 4);
        parameter.element.index = row;
        outputs.push(parameter);
    }
    let mut words = Vec::new();
    for row in 0..rows {
        words.extend(exp(PARAMETER + row, 0xF, [1, 1, 1, 1], false, false));
    }
    words.extend(exported(POSITION));
    words.extend([vop1("v_mov_b32", 7, LITERAL), 1 << 10 | 2 << 20]);
    words.extend(exp(PRIMITIVE_TARGET, 0x1, [7, 7, 7, 7], true, false));
    words.push(sopp("s_endpgm", 0));
    let mut native = mesh_program(&words, 128);
    native.wave64 = true;
    if let StageIo::Mesh(mesh) = &mut native.io {
        mesh.outputs = (1..=rows)
            .map(|row| Output {
                usage: Usage::Generic,
                row: u8::try_from(row).unwrap(),
                parameter: u8::try_from(row - 1).unwrap(),
                half: false,
                packed: false,
            })
            .collect();
        mesh.most_vertices = most;
        mesh.most_primitives = most;
    }
    let signatures = ConsoleSignatures {
        inputs: Vec::new(),
        outputs,
        primitives: Vec::new(),
    };
    (native, signatures)
}

/// A mesh program whose outputs pass 32 KiB at its console maxima of 256
/// but not at its 128 threads, as each lane writes only its own vertex and
/// primitive, takes the validator; one past 32 KiB even at 128 is lowered
/// with those maxima and its pipeline built on WARP and the card under
/// Ravana's own digest, as the drivers take it, and is refused with the
/// strict switch.
#[test]
fn mesh_outputs_past_32_kib() {
    let (fitting, signatures) = mesh_of_rows(10, 256);
    let output = lowered(&fitting, &signatures, false).unwrap();
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
    let (past, signatures) = mesh_of_rows(20, 128);
    let output = lowered(&past, &signatures, false).unwrap();
    let pixel = [
        exp(TARGET, 0xF, [1, 1, 1, 1], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let pixel = lowered(
        &pixel_reading(&pixel, Vec::new()),
        &pixel_signatures(Vec::new()),
        false,
    )
    .unwrap();
    for gpu in gpus() {
        GraphicsProgram::mesh(
            &gpu,
            &output.finished.container,
            &signed(&pixel.finished.container),
            &[],
            false,
        )
        .unwrap();
    }
    let prepared = prepare(&past).unwrap();
    let refusal = lower_program(&LowerInput {
        program: 0,
        native: &past,
        prepared: &prepared,
        signatures: &signatures,
        host: HostFacts::default(),
        switches: LowerSwitches {
            mesh_output_strict: true,
            ..LowerSwitches::default()
        },
        modes: crate::lower::options::LowerModes::default(),
    })
    .unwrap_err();
    assert_eq!(
        refusal.reason,
        "a mesh shader whose outputs pass the host's 32 KiB"
    );
}

/// A distance element `name` of `semantic` at row `row`, `columns`
/// floats, its index `index`.
fn distance(name: &str, semantic: Semantic, row: u32, columns: u8, index: u32) -> ConsoleElement {
    let mut console = element(name, semantic, row, columns);
    console.element.index = index;
    console.element.interpolation = Interpolation::Linear;
    console
}

/// The words exporting the vertex id as a float, then 0, 0 and 1, to the
/// first position, then v1 to v4 to the second as its distances.
fn with_distances() -> Vec<u32> {
    [
        vec![
            vop1("v_cvt_f32_u32", 1, vgpr(0)),
            vop1("v_mov_b32", 2, int(0)),
            vop1("v_mov_b32", 3, int(0)),
            vop1("v_mov_b32", 4, 0xF2),
        ],
        exp(POSITION, 0xF, [1, 2, 3, 4], false, false).to_vec(),
        exp(SECOND_POSITION, 0xF, [1, 2, 3, 4], true, false).to_vec(),
    ]
    .concat()
}

/// A mesh program's four clip distances in its second position, a vertex
/// program's two clip and two cull distances there, and a second position
/// with no distance element to take it, take the validator, tidied and
/// untidied; with the console's misc vector in the second position the
/// distances are refused.
#[test]
fn exports_clip_and_cull_distances() {
    let mut mesh_signatures = signatures();
    mesh_signatures
        .outputs
        .push(distance("SV_ClipDistance", Semantic::ClipDistance, 2, 4, 0));
    let mesh = [
        exported(PARAMETER),
        with_distances(),
        vec![vop1("v_mov_b32", 7, LITERAL), 1 << 10 | 2 << 20],
        exp(PRIMITIVE_TARGET, 0x1, [7, 7, 7, 7], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let mut mesh = mesh_program(&mesh, 64);
    if let StageIo::Mesh(outputs) = &mut mesh.io {
        outputs.clip_control = 0xF | 1 << 22;
    }
    let mut vertex_signatures = signatures();
    vertex_signatures.outputs.extend([
        distance("SV_ClipDistance", Semantic::ClipDistance, 2, 2, 0),
        distance("SV_CullDistance", Semantic::CullDistance, 3, 2, 0),
    ]);
    let vertex_words = [
        exported(PARAMETER),
        with_distances(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let mut vertex = vertex_program(&vertex_words, &[(1, false)]);
    if let StageIo::Vertex(outputs) = &mut vertex.io {
        outputs.clip_control = 0x3 | 0xC << 8 | 1 << 22;
    }
    let bare = vertex_program(&vertex_words, &[(1, false)]);
    for (native, signatures) in [
        (&mesh, &mesh_signatures),
        (&vertex, &vertex_signatures),
        (&bare, &signatures()),
    ] {
        for untidied in [false, true] {
            let output = lowered(native, signatures, untidied).unwrap();
            assert_eq!(
                signed(&output.finished.container),
                output.finished.container
            );
        }
    }
    if let StageIo::Vertex(outputs) = &mut vertex.io {
        outputs.clip_control |= 1 << 21;
    }
    let refusal = lowered(&vertex, &vertex_signatures, false).unwrap_err();
    assert_eq!(refusal.reason, "clip, cull or point-size exports");
}
