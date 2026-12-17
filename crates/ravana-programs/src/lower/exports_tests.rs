//! The forms a pixel program's export takes for its render target's format.
//! A program carries a table of them, the console's code holding the form
//! of 16-bit floats, each rounded toward zero, as its compiler leaves it;
//! the form chosen for the target is patched in. Both the 16-bit floats
//! and the four 32-bit values take the validator, tidied and untidied, and
//! halves of another form are refused. On WARP and the card, values land in
//! a target of four 16-bit floats as the console lands them, rounded toward
//! zero and those past the largest half held at it, in a target of one
//! 32-bit float as they are, and in a target of four 8-bit normalized
//! channels at the step the console's half rounds to, one below the PC's
//! own rounding of the 32-bit value; a NaN or an infinity a program works
//! out lands as 0 in either form where the switches scrub them, as worked
//! out where they do not; and a target of small floats drawn with four
//! 32-bit values holds them as the console's 16-bit float form leaves
//! them, the PC's own conversion rounding toward zero and holding a value
//! past the largest its format holds at that largest, never making it
//! infinite.

use ravana_d3d::{Gpu, GraphicsProgram, RenderTarget, TexelFormat};

use super::LowerOutput;
use super::options::{HostFacts, LowerModes, LowerSwitches};
use super::pixels::{HEIGHT, WIDTH, covering_with, pixel_signatures, validated_stage};
use super::{LowerInput, lower_program};
use crate::dxil::tests::signed;
use crate::encode::{LITERAL, code, exp, int, sopp, vgpr, vop1, vop2};
use crate::native::{self, ColourExport, ColourExports, ExportPatch, Stage, StageIo};
use crate::prepare::prepare;

/// The values the program exports, as floats' bits: 70000, past the
/// largest half; 200.55 of 255, whose half rounded toward zero is 200.46 of
/// 255; 65520, halfway past the largest half; and 1.5, which a half holds.
const VALUES: [u32; 4] = [0x4788_B800, 0x3F49_5623, 0x477F_F000, 0x3FC0_0000];

/// `SPI_PS_INPUT_ADDR`'s bits of the position's x and y.
const POSITION_INPUTS: u32 = 3 << 8;

/// The largest half, 65504, as its bits.
const LARGEST_HALF: u16 = 0x7BFF;

/// 1.5 as a half's bits.
const ONE_AND_A_HALF: u16 = 0x3E00;

/// 200.55 of 255 rounded toward zero to a half, as its bits.
const CUT_HALF: u16 = 0x3A4A;

/// The 8-bit channels the console's halves round to: 70000, 65520 and 1.5
/// held at 255, 200.46 of 255 rounded to 200.
const CONSOLE_BYTES: [u8; 4] = [255, 200, 255, 255];

/// The 8-bit channels the PC's own rounding of the 32-bit values gives:
/// 200.55 of 255 to 201.
const PC_BYTES: [u8; 4] = [255, 201, 255, 255];

/// The inline constant 1.0.
const INLINE_ONE: u32 = 242;

/// The bits of infinity, minus infinity and 2.0.
const WORKED: [u32; 3] = [0x7F80_0000, 0xFF80_0000, 0x4000_0000];

/// 2.0 as a half's bits.
const TWO_HALF: u16 = 0x4000;

/// Values past what a small float holds, as floats' bits: 70000 and
/// -70000, past the largest half; 1 and three quarters of a half's step,
/// which rounding toward zero takes to 1 and rounding to nearest to the
/// next half; and infinity.
const PAST: [u32; 4] = [0x4788_B800, 0xC788_B800, 0x3F80_1800, 0x7F80_0000];

/// What a target of four 16-bit floats holds of [`PAST`], as halves' bits:
/// 65504, -65504, 1 and infinity.
const HELD_HALVES: [u16; 4] = [LARGEST_HALF, 0xFBFF, 0x3C00, 0x7C00];

/// 70000 in red, green and blue and 1.5 in alpha, as floats' bits.
const BRIGHT: [u32; 4] = [0x4788_B800, 0x4788_B800, 0x4788_B800, 0x3FC0_0000];

/// What a target of R11G11B10 floats holds of [`BRIGHT`]: 65024, the
/// largest 11-bit float, in red and green, and 64512, the largest 10-bit
/// one, in blue.
const HELD_PACKED: u32 = 0x7BF | (0x7BF << 11) | (0x3DF << 22);

/// The export code of `form`, four dwords: the console's two conversions
/// toward zero and an export of the halves they pack for 16-bit floats;
/// for halves of another form, the same export with the conversions left
/// out; else the four 32-bit values exported as they are.
fn form_code(form: ColourExport) -> Vec<u32> {
    let nop = sopp("s_nop", 0);
    let halves = exp(0, 0xF, [5, 6, 5, 5], true, true);
    match form {
        ColourExport::Float16 => [
            vec![
                vop2("v_cvt_pkrtz_f16_f32", 5, vgpr(1), 2),
                vop2("v_cvt_pkrtz_f16_f32", 6, vgpr(3), 4),
            ],
            halves.to_vec(),
        ]
        .concat(),
        form if form.halves() => [vec![nop, nop], halves.to_vec()].concat(),
        _ => [
            vec![nop, nop],
            exp(0, 0xF, [1, 2, 3, 4], true, false).to_vec(),
        ]
        .concat(),
    }
}

/// The words moving [`VALUES`] into v1 to v4.
fn moved() -> Vec<u32> {
    moved_of(VALUES)
}

/// The words moving `values`, floats' bits, into v1 to v4.
fn moved_of(values: [u32; 4]) -> Vec<u32> {
    (1..)
        .zip(values)
        .flat_map(|(register, value)| [vop1("v_mov_b32", register, LITERAL), value])
        .collect()
}

/// The words working out into v1 to v4, each by a float product: NaN, 0
/// times infinity; infinity and minus infinity, 1 times each; and 2.0.
fn worked_out() -> Vec<u32> {
    let [infinity, minus, two] = WORKED;
    let mut words = Vec::new();
    for (register, value) in [(1, infinity), (2, infinity), (3, minus), (4, two)] {
        words.extend([vop1("v_mov_b32", register, LITERAL), value]);
    }
    words.push(vop2("v_mul_f32", 1, int(0), 1));
    for register in 2..=4 {
        words.push(vop2("v_mul_f32", register, INLINE_ONE, register));
    }
    words
}

/// A pixel program running `prelude`, which leaves values in v1 to v4, and
/// exporting them to render target 0 in the form `chosen`, its table
/// holding every form and its code the form of 16-bit floats, which starts
/// where the prelude ends.
fn exporting(prelude: &[u32], chosen: ColourExport) -> native::Program {
    let mut words = prelude.to_vec();
    words.extend(form_code(ColourExport::Float16));
    words.push(sopp("s_endpgm", 0));
    let mut program = native::Program {
        stage: Stage::Ps,
        wave64: false,
        vgprs: 8,
        sgprs: 8,
        lds_bytes: 0,
        layout: Vec::new(),
        bindings: Vec::new(),
        io: StageIo::Pixel {
            inputs: Vec::new(),
            input_address: POSITION_INPUTS,
            shader_control: 0,
            patches: vec![ExportPatch {
                target: 0,
                offset: u32::try_from(prelude.len()).unwrap(),
                variants: ColourExport::ALL
                    .iter()
                    .map(|&form| form_code(form))
                    .collect(),
                chosen: ColourExport::Full32,
            }],
        },
        code: code(&words),
    };
    let mut exports = ColourExports::default();
    exports.0[0] = chosen;
    program.export_as(exports);
    program
}

/// The export as 16-bit floats and as four 32-bit values each take the
/// validator, tidied and untidied.
#[test]
fn both_forms_validate() {
    for form in [ColourExport::Float16, ColourExport::Full32] {
        let output = validated_stage(&exporting(&moved(), form), &pixel_signatures());
        assert_ne!(output.finished.container, [] as [u8; 0]);
    }
}

/// Halves of a form other than 16-bit floats are refused at the export,
/// as is a compressed export for which four 32-bit values are chosen.
#[test]
fn refuses_halves_of_other_forms() {
    let mut patchless = exporting(&moved(), ColourExport::Float16);
    if let StageIo::Pixel { patches, .. } = &mut patchless.io {
        patches.clear();
    }
    for native in [exporting(&moved(), ColourExport::Unorm16), patchless] {
        let prepared = prepare(&native).unwrap();
        let refusal = lower_program(&LowerInput {
            native: &native,
            prepared: &prepared,
            signatures: &pixel_signatures(),
            host: HostFacts::default(),
            switches: LowerSwitches::default(),
            modes: LowerModes::default(),
            program: 0,
        })
        .unwrap_err();
        assert_eq!(refusal.reason, "a compressed export");
    }
}

/// The halves of each texel of the four-channel 16-bit float target
/// `texels`.
fn halves(texels: &[u8]) -> Vec<[u16; 4]> {
    texels
        .as_chunks::<8>()
        .0
        .iter()
        .map(|texel| {
            std::array::from_fn(|at| u16::from_le_bytes([texel[2 * at], texel[2 * at + 1]]))
        })
        .collect()
}

/// The floats of each texel of the four-channel 32-bit float target
/// `texels`, as bits.
fn floats(texels: &[u8]) -> Vec<[u32; 4]> {
    texels
        .as_chunks::<16>()
        .0
        .iter()
        .map(|texel| {
            std::array::from_fn(|at| {
                u32::from_le_bytes([
                    texel[4 * at],
                    texel[4 * at + 1],
                    texel[4 * at + 2],
                    texel[4 * at + 3],
                ])
            })
        })
        .collect()
}

/// `native` lowered tidied with `switches`, as the validator takes it.
fn lowered_with(native: &native::Program, switches: LowerSwitches) -> LowerOutput {
    let prepared = prepare(native).unwrap();
    let output = lower_program(&LowerInput {
        native,
        prepared: &prepared,
        signatures: &pixel_signatures(),
        host: HostFacts::default(),
        switches,
        modes: LowerModes::default(),
        program: 0,
    })
    .unwrap();
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
    output
}

/// What each texel of a target of `format` holds once the program
/// exporting what `prelude` leaves in `form` has drawn over it on `gpu`,
/// lowered with `switches`.
fn drawn(
    gpu: &mut Gpu,
    (prelude, form, switches): (&[u32], ColourExport, LowerSwitches),
    format: TexelFormat,
) -> Vec<u8> {
    let vertex = covering_with(&[], Vec::new(), 0);
    let pixel = lowered_with(&exporting(prelude, form), switches);
    let program = GraphicsProgram::vertex_into(
        gpu,
        [
            &signed(&vertex.finished.container),
            &signed(&pixel.finished.container),
        ],
        &[],
        format,
    )
    .unwrap();
    let target = RenderTarget::new(gpu, format, [WIDTH, HEIGHT]).unwrap();
    gpu.run(|commands| {
        commands.use_graphics(&program);
        commands.draw_triangles_into(&target, 3, [WIDTH, HEIGHT]);
    })
    .unwrap();
    target.texture().download(gpu).unwrap()
}

/// On WARP and the card, in every pixel: a target of four 16-bit floats
/// drawn with the 16-bit float form holds what the console's rounding
/// toward zero makes of the values, 65504 for 70000 and 65520, the cut
/// half of 200.55 of 255 and 1.5 as it is; a target of one 32-bit float
/// drawn with four 32-bit values holds 70000 exactly; and a target of four
/// 8-bit normalized channels holds 200 for 200.55 of 255 drawn with the
/// 16-bit float form, as the console's colour block rounds the cut half,
/// where four 32-bit values, which the PC rounds itself, give 201.
#[test]
fn halves_land_as_the_console_rounds_them() {
    let mut ran = false;
    for mut gpu in [Gpu::warp(), Gpu::new()].into_iter().flatten() {
        let plain = LowerSwitches::default();
        let wide = drawn(
            &mut gpu,
            (&moved(), ColourExport::Float16, plain),
            TexelFormat::Rgba16Float,
        );
        let texels = halves(&wide);
        assert_eq!(texels.len(), (WIDTH * HEIGHT) as usize);
        for texel in texels {
            assert_eq!(
                texel,
                [LARGEST_HALF, CUT_HALF, LARGEST_HALF, ONE_AND_A_HALF]
            );
        }
        let single = drawn(
            &mut gpu,
            (&moved(), ColourExport::Full32, plain),
            TexelFormat::R32Float,
        );
        for texel in single.as_chunks::<4>().0 {
            assert_eq!(*texel, VALUES[0].to_le_bytes());
        }
        for (form, bytes) in [
            (ColourExport::Float16, CONSOLE_BYTES),
            (ColourExport::Full32, PC_BYTES),
        ] {
            let narrow = drawn(&mut gpu, (&moved(), form, plain), TexelFormat::Rgba8Unorm);
            for texel in narrow.as_chunks::<4>().0 {
                assert_eq!(*texel, bytes);
            }
        }
        ran = true;
    }
    assert!(ran);
}

/// On WARP and the card, in every pixel: a NaN and two infinities a
/// program works out land as 0 where the switches scrub them, in a target
/// of four 32-bit floats and in one of four 16-bit floats alike, 2.0
/// beside them as it is; where they do not, the target of 32-bit floats
/// holds them as worked out.
#[test]
fn colours_scrub_worked_out_floats() {
    let mut ran = false;
    let [infinity, minus, two] = WORKED;
    for mut gpu in [Gpu::warp(), Gpu::new()].into_iter().flatten() {
        for scrub in [true, false] {
            let switches = LowerSwitches {
                nan_scrub: scrub,
                ..LowerSwitches::default()
            };
            let wide = drawn(
                &mut gpu,
                (&worked_out(), ColourExport::Full32, switches),
                TexelFormat::Rgba32Float,
            );
            for texel in floats(&wide) {
                if scrub {
                    assert_eq!(texel, [0, 0, 0, two]);
                } else {
                    assert!(f32::from_bits(texel[0]).is_nan());
                    assert_eq!(texel[1..], [infinity, minus, two]);
                }
            }
        }
        let halved = drawn(
            &mut gpu,
            (
                &worked_out(),
                ColourExport::Float16,
                LowerSwitches::default(),
            ),
            TexelFormat::Rgba16Float,
        );
        for texel in halves(&halved) {
            assert_eq!(texel, [0, 0, 0, TWO_HALF]);
        }
        ran = true;
    }
    assert!(ran);
}

/// On WARP and the card, in every pixel, a target's own conversion holds a
/// value past the largest its small float format holds at that largest and
/// rounds toward zero, as the console's 16-bit float form does, so a
/// target of small floats needs no form of its own for them: a target of
/// four 16-bit floats drawn with four 32-bit values holds 70000 and -70000
/// at 65504 and -65504, 1 and three quarters of a half's step at 1, and an
/// infinity as it is; a target of R11G11B10 floats drawn with 70000 in red,
/// green and blue holds 65024 in red and green and 64512 in blue, from four
/// 32-bit values and from the 16-bit float form's 65504 alike.
#[test]
fn small_float_targets_hold_values_past_their_largest() {
    let mut ran = false;
    let switches = LowerSwitches {
        nan_scrub: false,
        ..LowerSwitches::default()
    };
    for mut gpu in [Gpu::warp(), Gpu::new()].into_iter().flatten() {
        let wide = drawn(
            &mut gpu,
            (&moved_of(PAST), ColourExport::Full32, switches),
            TexelFormat::Rgba16Float,
        );
        let texels = halves(&wide);
        assert_eq!(texels.len(), (WIDTH * HEIGHT) as usize);
        for texel in texels {
            assert_eq!(texel, HELD_HALVES);
        }
        for form in [ColourExport::Full32, ColourExport::Float16] {
            let packed = drawn(
                &mut gpu,
                (&moved_of(BRIGHT), form, switches),
                TexelFormat::R11g11b10Float,
            );
            for texel in packed.as_chunks::<4>().0 {
                assert_eq!(u32::from_le_bytes(*texel), HELD_PACKED, "{form:?}");
            }
        }
        ran = true;
    }
    assert!(ran);
}
