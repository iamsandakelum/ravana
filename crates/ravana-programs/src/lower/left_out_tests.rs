//! Signature elements a pipeline leaves out. A mesh program whose outputs
//! pass the host's 32 KiB, which the validator refuses, fits without the
//! rows its pixel program never reads and takes the validator, its exports
//! to them storing nothing; a packed 16-bit parameter whose first row is
//! left out still stores the halves of its second, and a row alone left
//! out stores nothing. A pixel program without an input it never reads
//! takes the validator, and one without an input it reads is refused. The
//! two left out so build a pipeline on WARP and the card, where the mesh
//! program left out beside the pixel program whole does not: the runtime
//! refuses a pixel program declaring an input the mesh program lacks, read
//! or not, so both are left out alike. On WARP and the card the pair left
//! out draws, texel for texel, what the pair whole draws, the rows its
//! pixel program reads each carrying values of its own.

use ravana_d3d::{Gpu, GraphicsProgram, RenderTarget, TexelFormat};

use super::card::gpus;
use super::options::{HostFacts, LeftOut, LowerModes, LowerSwitches};
use super::stage_tests::{
    PARAMETER, POSITION, PRIMITIVE_TARGET, TARGET, element, exported, half_element, mesh_of_rows,
    mesh_program, pixel_input, pixel_reading, pixel_signatures,
};
use super::{LowerInput, LowerOutput, Refusal, lower_program};
use crate::container::{Container, Tag};
use crate::dxil::signature::Semantic;
use crate::dxil::tests::signed;
use crate::emit::console_signature::{ConsoleElement, ConsoleSignatures};
use crate::emit::unread::{OUTPUT_BYTES, output_bytes};
use crate::encode::{
    LITERAL, code, exp, int, sop2, sopp, vgpr, vintrp, vop1, vop2, vop3, vop3_three, vopc,
};
use crate::native::{self, Output, StageIo, Usage};
use crate::prepare::prepare;
use crate::signature::{Signature, SignatureElement};

/// The validator's words for mesh outputs past its 32 KiB.
const PAST_CAP: &str = "vertex plus primitive output size is greater than 32768";

/// `native` lowered with `signatures`, the elements `left_out` names left
/// out, tidied.
fn lowered_without(
    native: &native::Program,
    signatures: &ConsoleSignatures,
    left_out: LeftOut,
) -> Result<LowerOutput, Refusal> {
    let prepared = prepare(native).unwrap();
    lower_program(&LowerInput {
        program: 0,
        native,
        prepared: &prepared,
        signatures,
        host: HostFacts::default(),
        switches: LowerSwitches {
            left_out,
            ..LowerSwitches::default()
        },
        modes: LowerModes::default(),
    })
}

/// The elements of the signature part `tag` of the PC program `output`
/// made.
fn declared(output: &LowerOutput, tag: Tag) -> Vec<SignatureElement> {
    let container = Container::parse(&output.finished.container).unwrap();
    Signature::parse(container.part(tag).unwrap())
        .unwrap()
        .elements
}

/// The names and indices of the elements of the signature part `tag` of
/// the PC program `output` made.
fn names(output: &LowerOutput, tag: Tag) -> Vec<(String, u32)> {
    declared(output, tag)
        .into_iter()
        .map(|element| (element.name, element.index))
        .collect()
}

/// The places `first` to `last` as a mask.
const fn places(first: u32, last: u32) -> u64 {
    (u64::MAX >> (63 - last)) & !((1 << first) - 1)
}

/// The words of a mesh program exporting `parameters` parameter rows, its
/// position and a primitive.
fn mesh_words(parameters: u32) -> Vec<u32> {
    let mut words = Vec::new();
    for parameter in 0..parameters {
        words.extend(exported(PARAMETER + parameter));
    }
    words.extend(exported(POSITION));
    words.extend([vop1("v_mov_b32", 7, LITERAL), 1 << 10 | 2 << 20]);
    words.extend(exp(PRIMITIVE_TARGET, 0x1, [7, 7, 7, 7], true, false));
    words.push(sopp("s_endpgm", 0));
    words
}

/// The words of a pixel program writing render target 0 from attribute
/// 0's interpolated x.
fn pixel_words() -> Vec<u32> {
    [
        vec![
            vintrp("v_interp_p1_f32", 2, 0, 0, 0),
            vintrp("v_interp_p2_f32", 2, 1, 0, 0),
        ],
        exp(TARGET, 0xF, [2, 2, 2, 2], true, false).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// The pixel program of [`pixel_words`] reading attribute 0 at row 1, and
/// its signatures of `TEXCOORD1` to `TEXCOORD<rows>` at rows 1 on.
fn pixel_of_rows(rows: u32) -> (native::Program, ConsoleSignatures) {
    let inputs: Vec<ConsoleElement> = (1..=rows)
        .map(|row| {
            let mut input = element("TEXCOORD", Semantic::Arbitrary, row, 4);
            input.element.index = row;
            input
        })
        .collect();
    (
        pixel_reading(&pixel_words(), vec![pixel_input(0, 1, false, false)]),
        pixel_signatures(inputs),
    )
}

/// A mesh program of 128 threads writing its position and `TEXCOORD1` to
/// `TEXCOORD20`, 43,008 bytes of outputs, which the validator refuses,
/// comes to 22,528 bytes without `TEXCOORD11` to `TEXCOORD20` and takes the
/// validator, its output signature holding the position and `TEXCOORD1` to
/// `TEXCOORD10` at their own rows.
#[test]
fn leaves_out_mesh_outputs_past_32_kib() {
    let (past, signatures) = mesh_of_rows(20, 128);
    let whole = lowered_without(&past, &signatures, LeftOut::NONE).unwrap();
    assert_eq!(output_bytes(&whole.finished.container), Some(4 * 84 * 128));
    let refused = ravana_d3d::sign_dxil(&whole.finished.container)
        .unwrap()
        .unwrap_err();
    assert!(refused.contains(PAST_CAP), "{refused}");
    let left_out = LeftOut {
        elements: places(11, 20),
        ..LeftOut::NONE
    };
    let kept = lowered_without(&past, &signatures, left_out).unwrap();
    assert_eq!(signed(&kept.finished.container), kept.finished.container);
    let bytes = output_bytes(&kept.finished.container).unwrap();
    assert_eq!(bytes, 4 * 44 * 128);
    assert!(bytes <= OUTPUT_BYTES);
    let outputs = declared(&kept, Tag::OSG1);
    assert_eq!(outputs.len(), 11);
    for output in &outputs {
        assert!(output.index <= 10, "{output:?}");
        assert_eq!(output.register, Some(output.index), "{output:?}");
    }
}

/// A mesh program exporting a 16-bit row alone and a parameter packing two
/// 16-bit rows a dword takes the validator without the two elements of the
/// packing parameter's first row, its second row's element written in the
/// channels it is written in whole; without the row alone it takes the
/// validator too, and neither keeps what it leaves out.
#[test]
fn keeps_the_halves_of_rows_kept() {
    let mut native = mesh_program(&mesh_words(2), 128);
    native.wave64 = true;
    if let StageIo::Mesh(mesh) = &mut native.io {
        mesh.outputs = [(1, 0, false), (2, 1, true)]
            .into_iter()
            .map(|(row, parameter, packed)| Output {
                usage: Usage::Generic,
                row,
                parameter,
                half: true,
                packed,
            })
            .collect();
    }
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
    let unwritten = |output: &LowerOutput, index: u32| {
        declared(output, Tag::OSG1)
            .iter()
            .find(|element| element.index == index)
            .map(|element| element.used & element.mask)
    };
    let whole = lowered_without(&native, &signatures, LeftOut::NONE).unwrap();
    assert_eq!(signed(&whole.finished.container), whole.finished.container);
    let first_row = LeftOut {
        elements: places(2, 3),
        ..LeftOut::NONE
    };
    let packed = lowered_without(&native, &signatures, first_row).unwrap();
    assert_eq!(
        signed(&packed.finished.container),
        packed.finished.container
    );
    assert_eq!(
        names(&packed, Tag::OSG1)
            .iter()
            .map(|(_, index)| *index)
            .collect::<Vec<_>>(),
        [0, 4, 12]
    );
    assert_eq!(unwritten(&packed, 12), unwritten(&whole, 12));
    assert_eq!(unwritten(&packed, 12), Some(0));
    let alone = LeftOut {
        elements: places(1, 1),
        ..LeftOut::NONE
    };
    let without = lowered_without(&native, &signatures, alone).unwrap();
    assert_eq!(
        signed(&without.finished.container),
        without.finished.container
    );
    assert!(unwritten(&without, 4).is_none());
    assert_eq!(unwritten(&without, 12), unwritten(&whole, 12));
}

/// A pixel program reading `TEXCOORD1` of `TEXCOORD1` and `TEXCOORD2`
/// takes the validator without `TEXCOORD2`, its input signature then
/// holding `TEXCOORD1` alone, marked read; without `TEXCOORD1`, which it
/// reads, it is refused.
#[test]
fn leaves_out_pixel_inputs_never_read() {
    let (native, signatures) = pixel_of_rows(2);
    let unread = LeftOut {
        elements: places(1, 1),
        ..LeftOut::NONE
    };
    let kept = lowered_without(&native, &signatures, unread).unwrap();
    assert_eq!(signed(&kept.finished.container), kept.finished.container);
    let inputs = declared(&kept, Tag::ISG1);
    assert_eq!(inputs.len(), 1);
    assert_eq!((inputs[0].name.as_str(), inputs[0].index), ("TEXCOORD", 1));
    assert_ne!(inputs[0].used, 0);
    let read = LeftOut {
        elements: places(0, 0),
        ..LeftOut::NONE
    };
    let refusal = lowered_without(&native, &signatures, read).unwrap_err();
    assert_eq!(refusal.reason, "an input the signature lacks");
}

/// The mesh program of 20 rows without `TEXCOORD11` to `TEXCOORD20` and a
/// pixel program declaring `TEXCOORD1` to `TEXCOORD20`, reading the first,
/// without the same ten, build a pipeline on WARP and the card; with the
/// pixel program whole, declaring inputs it never reads that the mesh
/// program no longer writes, the runtime refuses the pipeline.
#[test]
fn the_pair_left_out_builds() {
    let (past, signatures) = mesh_of_rows(20, 128);
    let mesh = LeftOut {
        elements: places(11, 20),
        ..LeftOut::NONE
    };
    let mesh = signed(
        &lowered_without(&past, &signatures, mesh)
            .unwrap()
            .finished
            .container,
    );
    let (native, signatures) = pixel_of_rows(20);
    let pixel = LeftOut {
        elements: places(10, 19),
        ..LeftOut::NONE
    };
    let pixel = lowered_without(&native, &signatures, pixel).unwrap();
    assert_eq!(declared(&pixel, Tag::ISG1).len(), 10);
    let whole = lowered_without(&native, &signatures, LeftOut::NONE).unwrap();
    assert_eq!(declared(&whole, Tag::ISG1).len(), 20);
    for gpu in gpus() {
        GraphicsProgram::mesh(&gpu, &mesh, &signed(&pixel.finished.container), &[], false).unwrap();
        let refused =
            GraphicsProgram::mesh(&gpu, &mesh, &signed(&whole.finished.container), &[], false);
        assert!(refused.is_err());
    }
}

/// The side of the square target the pairs draw into, in pixels.
const SIDE: u32 = 16;

/// The rows the pixel program of [`drawing_pair`] reads, one channel each,
/// in its target's channels.
const READ_ROWS: [u32; 4] = [1, 3, 7, 19];

/// The value channel `channel` of parameter row `row` carries: four a
/// row, from 4.
fn carried(row: u32, channel: u32) -> f32 {
    f32::from(u16::try_from(4 * row + channel).unwrap())
}

/// The SGPR a mesh program finds its wave's index in, in bits 24 to 27.
const WAVE_INFO: u32 = 3;

/// The SGPR the wave's index is made in.
const WAVE: u32 = 6;

/// The VGPR the thread's lane in its wave is made in.
const LANE: u32 = 12;

/// The VGPR the thread's flat id in its group is made in.
const FLAT: u32 = 13;

/// The inline constant -1.
const MINUS_ONE: u32 = 193;

/// The words of a mesh program of 128 threads in waves of 64 lanes, the
/// first three by flat id writing a triangle over the whole target, -1 to
/// 4 on each axis, every one writing [`carried`] values to parameter rows
/// 1 to 20 and the triangle of its first three vertices.
fn drawing_mesh_words() -> Vec<u32> {
    let mut words = vec![sop2("s_bfe_u32", WAVE, WAVE_INFO, LITERAL), 0x0004_0018];
    words.extend(vop3("v_mbcnt_lo_u32_b32", LANE, MINUS_ONE, int(0)));
    words.extend(vop3("v_mbcnt_hi_u32_b32", LANE, MINUS_ONE, vgpr(LANE)));
    words.extend(vop3_three("v_lshl_add_u32", FLAT, WAVE, int(6), vgpr(LANE)));
    words.extend([
        vop1("v_mov_b32", 5, 0xF6),
        vopc("v_cmp_eq_u32", int(1), FLAT),
        vop2("v_cndmask_b32", 1, 0xF3, 5),
        vopc("v_cmp_eq_u32", int(2), FLAT),
        vop2("v_cndmask_b32", 2, 0xF3, 5),
        vop1("v_mov_b32", 3, int(0)),
        vop1("v_mov_b32", 4, 0xF2),
    ]);
    for row in 1..=20 {
        for channel in 0..4 {
            words.extend([
                vop1("v_mov_b32", 8 + channel, LITERAL),
                carried(row, channel).to_bits(),
            ]);
        }
        words.extend(exp(PARAMETER + row - 1, 0xF, [8, 9, 10, 11], false, false));
    }
    words.extend(exp(POSITION, 0xF, [1, 2, 3, 4], true, false));
    words.extend([vop1("v_mov_b32", 7, LITERAL), 1 << 10 | 2 << 20]);
    words.extend(exp(PRIMITIVE_TARGET, 0x1, [7, 7, 7, 7], true, false));
    words.push(sopp("s_endpgm", 0));
    words
}

/// The mesh program of 20 rows drawing over the target and a pixel program
/// declaring `TEXCOORD1` to `TEXCOORD20` that writes channel `n` of
/// [`READ_ROWS`]' `n`-th row, taken at the provoking vertex, to channel `n`
/// of its target, each with its signatures; outputs past 32 KiB.
fn drawing_pair() -> [(native::Program, ConsoleSignatures); 2] {
    let (mut mesh, mesh_signatures) = mesh_of_rows(20, 128);
    mesh.code = code(&drawing_mesh_words());
    let mut words: Vec<u32> = (0_u32..)
        .zip(READ_ROWS)
        .map(|(channel, _)| vintrp("v_interp_mov_f32", 2 + channel, 2, channel, channel))
        .collect();
    words.extend(exp(TARGET, 0xF, [2, 3, 4, 5], true, false));
    words.push(sopp("s_endpgm", 0));
    let inputs = (0_u8..)
        .zip(READ_ROWS)
        .map(|(attribute, row)| pixel_input(attribute, u8::try_from(row).unwrap(), false, false))
        .collect();
    let (_, pixel_signatures) = pixel_of_rows(20);
    [
        (mesh, mesh_signatures),
        (pixel_reading(&words, inputs), pixel_signatures),
    ]
}

/// The texels of a target of four 32-bit floats once the mesh program
/// `mesh` and the pixel program `pixel`, DXIL containers, draw one group
/// over it on `gpu`.
fn drawn(gpu: &mut Gpu, mesh: &[u8], pixel: &[u8]) -> Vec<u8> {
    let program =
        GraphicsProgram::mesh_into(gpu, [mesh, pixel], &[], TexelFormat::Rgba32Float).unwrap();
    let target = RenderTarget::new(gpu, TexelFormat::Rgba32Float, [SIDE, SIDE]).unwrap();
    gpu.run(|commands| {
        commands.use_graphics(&program);
        commands.dispatch_mesh_into(&target, [1, 1, 1], [SIDE, SIDE]);
    })
    .unwrap();
    target.texture().download(gpu).unwrap()
}

/// On WARP and the card the mesh program of 20 rows and its pixel program
/// reading rows 1, 3, 7 and 19, both without the even rows, so every row
/// kept past the first takes another element's place, draw texel for texel
/// what the two draw whole, the mesh program then past 32 KiB and under
/// Ravana's own digest, as the drivers take it, and every texel holds the
/// values of the rows read; both forms left out take the validator.
#[test]
fn the_pair_left_out_draws_as_whole() {
    let [(mesh, mesh_signatures), (pixel, pixel_signatures)] = drawing_pair();
    let even_rows = (1..=10).fold(0, |mask, row| mask | 1 << (2 * row));
    let even_inputs = (1..=10).fold(0, |mask, row| mask | 1 << (2 * row - 1));
    let forms = [
        (LeftOut::NONE, LeftOut::NONE),
        (
            LeftOut {
                elements: even_rows,
                primitives: 0,
            },
            LeftOut {
                elements: even_inputs,
                primitives: 0,
            },
        ),
    ];
    let made: Vec<[Vec<u8>; 2]> = forms
        .into_iter()
        .map(|(mesh_left, pixel_left)| {
            [
                lowered_without(&mesh, &mesh_signatures, mesh_left).unwrap(),
                lowered_without(&pixel, &pixel_signatures, pixel_left).unwrap(),
            ]
            .map(|output| output.finished.container)
        })
        .collect();
    let [whole, left] = [&made[0], &made[1]];
    assert!(output_bytes(&whole[0]).unwrap() > OUTPUT_BYTES);
    assert!(output_bytes(&left[0]).unwrap() <= OUTPUT_BYTES);
    assert_eq!(signed(&left[0]), left[0]);
    assert_eq!(signed(&left[1]), left[1]);
    assert_eq!(declared_in(&left[0], Tag::OSG1), 11);
    assert_eq!(declared_in(&left[1], Tag::ISG1), 10);
    let expected: Vec<u8> = (0_u32..)
        .zip(READ_ROWS)
        .flat_map(|(channel, row)| carried(row, channel).to_le_bytes())
        .collect();
    let mut drew = false;
    for mut gpu in [Gpu::warp(), Gpu::new()].into_iter().flatten() {
        let first = drawn(&mut gpu, &whole[0], &whole[1]);
        let second = drawn(&mut gpu, &left[0], &left[1]);
        assert_eq!(first.len(), (SIDE * SIDE * 16) as usize);
        assert_eq!(second, first);
        for texel in first.as_chunks::<16>().0 {
            assert_eq!(texel.as_slice(), expected.as_slice());
        }
        drew = true;
    }
    assert!(drew);
}

/// The elements of the signature part `tag` of the PC container
/// `container`, counted.
fn declared_in(container: &[u8], tag: Tag) -> usize {
    let container = Container::parse(container).unwrap();
    Signature::parse(container.part(tag).unwrap())
        .unwrap()
        .elements
        .len()
}
