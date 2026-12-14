//! The sample tests, on WARP and on the card, lowered tidied and untidied,
//! the host's heap holding textures at the slots a descriptor table names
//! and its sampler heap a point and a linear sampler. Every lane must store
//! what its samples give: through immediate samplers and heap samplers, at
//! level 0, at a level operand and at a bias, at the corners where a linear
//! filter blends four texels, with an offset, at 16-bit coordinates and as
//! halves; comparisons, gathers at level 0 and at a level by hand, the
//! latter past the level's edges too, through samplers that take the
//! border, wrap and mirror, a cube's faces, samples along gradients,
//! samples at the level a quad of four
//! lanes gives, with and without a bias, and alike where the coordinates are
//! made of thread ids, as a screen pass makes them, and where they are read
//! from lanes, samples through the heap sampler a
//! branch chose and through the immediate sampler a branch chose; and a
//! volume sampled at level 0 through a sampler that
//! filters linearly, by the host and by hand where the switch asks. What
//! is refused gives its reason. With the game's archive, the title's
//! programs that choose between two immediate samplers by a branch on a
//! constant take both.

use ravana_d3d::{SamplerState, TexelFormat, TextureView};

use super::LowerOutput;
use super::card::{
    Entry, HeapView, Held, LOADED, STORED, gpus, lane_program, lanes_ran_sampling, lowered,
    parameter, table_program, validated_in, validated_with,
};
use super::options::{HostFacts, LowerModes, LowerSwitches};
use crate::container::{Container, Tag};
use crate::emit::translate::translate;
use crate::encode::{LITERAL, int, mimg, smem, sop1, sopc, sopp, vgpr, vop1, vop2, vopc};
use crate::native::{self, Dispatch, ResourceKind, RootKind, StageIo};
use crate::replace::card::{card_options, console};

/// The title's programs whose sampler a branch on a constant picks, by
/// short key: the deferred textured pixels, ten; the lit ones, seven; the
/// reflection-mapped ones, seven; the mirror-reflected ones, seven; the
/// puddles' detection, six; the terrain's tessellation, two; the cascade
/// shadows' tessellation, one.
const CHOOSING_SAMPLERS: [u64; 40] = [
    0x0062_6745_1F43_E7DE,
    0x103E_E468_BB36_E9F7,
    0x45FA_7619_1E66_C3CE,
    0x481A_B63A_1473_061D,
    0x54FA_C5D3_E86F_9AA3,
    0x70B1_E733_C912_C8E9,
    0x7DA1_402A_BC1D_4AF4,
    0x9132_1F99_4843_5001,
    0xCE86_CDEE_A9F1_B2C7,
    0xF70D_4E2A_8EB3_54A6,
    0x17CB_5F10_75A0_0EF9,
    0x5FF5_FD06_11B0_44D1,
    0x70CB_520E_F827_5799,
    0x71F3_18DE_CC12_33B0,
    0xBB23_EAAC_564F_1D86,
    0xC8BF_259E_9873_6FAF,
    0xD7F8_7775_F42F_AB9F,
    0x36FC_FA1F_850B_DCF1,
    0x4336_A359_92D1_FA4B,
    0x5889_9977_D59E_95C9,
    0x676C_77FE_81C7_3CE6,
    0x8F08_7112_9B4F_3061,
    0xCBF2_F85A_3C0E_5043,
    0xE2F9_5452_ECAE_B5E6,
    0x0281_9821_9DB4_3888,
    0x3867_7130_6A52_6F9E,
    0x433F_B2AE_EC8A_63F2,
    0x4909_CCD6_9EF2_9DED,
    0x6C3A_24AB_3406_C760,
    0x95D1_4FAC_2A5B_5840,
    0xCBFE_BA8F_CE1D_D1AE,
    0x023E_53B0_8CE0_1357,
    0x5A94_C88F_2EE4_0BC8,
    0x86C2_1440_5BF2_2736,
    0xA7DC_32BF_2185_E215,
    0xBC78_A82B_A238_2A71,
    0xD54B_A0FF_001D_ABDD,
    0xEFCE_39EC_51C4_43C0,
    0xF4FD_42DC_10EB_D74D,
    0x925D_917C_E786_62EB,
];

/// The heap slot the table starts at.
const TABLE: u32 = 2;

/// The features part's flag for wave operations.
const WAVE_FEATURE: u64 = 0x4000;

/// The user data a program is given: the table's start in the heap, in
/// bytes of console descriptors, at user dword 6.
const USER_DATA: [u32; 8] = [0, 0, 0, 0, 0, 0, TABLE * 32, 0];

/// The SGPRs the table's address is built in.
const ADDRESS: u32 = 12;

/// The first SGPR the table's descriptors are loaded into, eight each.
const DESCRIPTORS: u32 = 16;

/// The SGPRs of the first sampler.
const FIRST_SAMPLER: u32 = 40;

/// The SGPRs of the second sampler.
const SECOND_SAMPLER: u32 = 44;

/// The SGPRs the sampler heap's address is built in.
const SAMPLER_ADDRESS: u32 = 48;

/// The user-data dword of the sampler heap.
const SAMPLER_WORD: u8 = 7;

/// The root parameter slot of the sampler heap.
const SAMPLER_SLOT: u8 = 3;

/// The VGPRs a sampling program has.
const VGPRS: u16 = 48;

/// The first VGPR addresses are made in.
const AT: u32 = 24;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The SGPR code of `EXEC`'s low dword.
const EXEC_LOW: u32 = 126;

/// The SGPR a narrowing of `EXEC` saves it in.
const SAVED_EXEC: u32 = 30;

/// The second block of VGPRs stored.
const SECOND: u32 = STORED + 4;

/// The third block of VGPRs stored.
const THIRD: u32 = 18;

/// The lane's x, in its second dword.
const X: u32 = LOADED + 1;

/// The lane's y, in its third dword.
const Y: u32 = LOADED + 2;

/// The dimension of a 2D texture.
const FLAT: u32 = 1;

/// The dimension of a 3D texture.
const VOLUME: u32 = 2;

/// The dimension of a cube.
const CUBE: u32 = 3;

/// The width and height of level 0 of the 2D textures.
const SIDE: u32 = 8;

/// The levels of the 2D texture.
const LEVELS: u32 = 4;

/// The width and height of level 0 of a cube's faces.
const FACE: u32 = 4;

/// The inline constant 0.5.
const INLINE_HALF: u32 = 240;

/// The inline constant 1.0.
const INLINE_ONE: u32 = 242;

/// The inline constant 2.0.
const INLINE_TWO: u32 = 244;

/// The words of an immediate sampler of point filters that clamps on
/// every axis, reads levels 0 to 15, and compares less-equal.
const POINT: [u32; 4] = [0x3092, 0x00F0_0000, 0x0400_0000, 0];

/// The same with linear filters within a level.
const LINEAR: [u32; 4] = [0x3092, 0x00F0_0000, 0x0450_0000, 0];

/// The host's sampler heap: a point and a linear sampler, both clamping.
const HEAP_SAMPLERS: [SamplerState; 2] = [
    SamplerState {
        linear: false,
        wrap: false,
        compare: false,
    },
    SamplerState {
        linear: true,
        wrap: false,
        compare: false,
    },
];

/// The float of the small integer `value`.
fn small(value: u32) -> f32 {
    f32::from(u16::try_from(value).unwrap())
}

/// Channel `channel` of texel (x, y) of level `level` of the 2D texture: a
/// hundred a level, x plus the level's width times y, and a quarter a
/// channel.
fn texel(level: u32, x: u32, y: u32, channel: u32) -> f32 {
    small(100 * level + x + (SIDE >> level) * y) + small(channel) * 0.25
}

/// The levels of the 2D texture, four floats a texel.
fn levels() -> Vec<Vec<u8>> {
    (0..LEVELS)
        .map(|level| {
            let side = SIDE >> level;
            (0..side)
                .flat_map(|y| (0..side).map(move |x| (x, y)))
                .flat_map(|(x, y)| (0..4).map(move |channel| texel(level, x, y, channel)))
                .flat_map(|value| value.to_bits().to_le_bytes())
                .collect()
        })
        .collect()
}

/// Channel `channel` of the texel of level `level` at (x, y), clamped to
/// the level.
fn clamped(level: u32, x: i64, y: i64, channel: u32) -> f32 {
    let last = i64::from((SIDE >> level) - 1);
    let at = |value: i64| u32::try_from(value.clamp(0, last)).unwrap();
    texel(level, at(x), at(y), channel)
}

/// What a linear filter of level 0 gives at the corner before texel
/// (x, y), where it blends four texels equally.
fn blended(x: u32, y: u32, channel: u32) -> f32 {
    let (x, y) = (i64::from(x), i64::from(y));
    (clamped(0, x - 1, y - 1, channel)
        + clamped(0, x, y - 1, channel)
        + clamped(0, x - 1, y, channel)
        + clamped(0, x, y, channel))
        * 0.25
}

/// Channel `channel` of the texel of level `level` at (x, y), or the
/// border's 0 of transparent black past the level.
fn bordered(level: u32, x: i64, y: i64, channel: u32) -> f32 {
    let side = i64::from(SIDE >> level);
    match (u32::try_from(x), u32::try_from(y)) {
        (Ok(column), Ok(row)) if x < side && y < side => texel(level, column, row, channel),
        _ => 0.0,
    }
}

/// The four texels a gather of level `level` takes at the corner before
/// texel (x, y) of level 0, moved `offset` texels of the level: the lower
/// and upper texel on each axis, as (lower x, upper y), (upper x, upper
/// y), (upper x, lower y) and (lower x, lower y), each as `read` gives it.
fn footprint(
    level: u32,
    [x, y]: [u32; 2],
    [across, down]: [i64; 2],
    read: impl Fn(i64, i64) -> f32,
) -> [f32; 4] {
    let lower = |at: u32| (2 * i64::from(at) - (1 << level)).div_euclid(2 << level);
    let (left, top) = (lower(x) + across, lower(y) + down);
    [
        (left, top + 1),
        (left + 1, top + 1),
        (left + 1, top),
        (left, top),
    ]
    .map(|(column, row)| read(column, row))
}

/// Channel `channel` of the four texels a gather of level `level` gives at
/// the corner before texel (x, y) of level 0, clamped to the level.
fn gathered(level: u32, x: u32, y: u32, channel: u32) -> [f32; 4] {
    footprint(level, [x, y], [0, 0], |column, row| {
        clamped(level, column, row, channel)
    })
}

/// The value of texel (x, y) of face `face` of level `level` of the cube:
/// a hundred a level, sixteen a face, and x plus the level's width times
/// y.
fn cube_texel(level: u32, face: u32, x: u32, y: u32) -> f32 {
    small(100 * level + 16 * face + x + (FACE >> level) * y)
}

/// The levels of the cube, one float a texel, six faces a level.
fn cube_levels() -> Vec<Vec<u8>> {
    (0..2)
        .map(|level| {
            let side = FACE >> level;
            (0..6)
                .flat_map(|face| (0..side).flat_map(move |y| (0..side).map(move |x| (face, x, y))))
                .map(|(face, x, y)| cube_texel(level, face, x, y))
                .flat_map(|value| value.to_bits().to_le_bytes())
                .collect()
        })
        .collect()
}

/// The half of the float `x`, normal in both, exactly.
fn half(x: f32) -> u32 {
    let bits = x.to_bits();
    if bits == 0 {
        return 0;
    }
    ((((bits >> 23) & 0xFF) - 112) << 10) | ((bits >> 13) & 0x3FF)
}

/// The lanes of the 2D tests: the lane, its x and its y.
fn flat_lanes() -> Vec<[u32; 4]> {
    (0..32).map(|lane| [lane, lane & 7, lane >> 3, 0]).collect()
}

/// The words loading the eight-dword descriptors of `count` entries of the
/// table into s16 on.
fn loaded(count: u32) -> Vec<u32> {
    let mut words = vec![
        sop1("s_mov_b32", ADDRESS, 6),
        sop1("s_mov_b32", ADDRESS + 1, int(0)),
    ];
    for entry in 0..count {
        words.extend(smem(
            "s_load_dwordx8",
            DESCRIPTORS + 8 * entry,
            ADDRESS,
            32 * entry,
        ));
    }
    words
}

/// The words setting the four SGPRs from `first` to the sampler `words`.
fn immediate(first: u32, words: [u32; 4]) -> Vec<u32> {
    (first..)
        .zip(words)
        .flat_map(|(register, word)| [sop1("s_mov_b32", register, LITERAL), word])
        .collect()
}

/// The words loading the samplers at slots 0 and 1 of the sampler heap
/// into the first and second sampler's SGPRs.
fn from_heap() -> Vec<u32> {
    [
        vec![
            sop1("s_mov_b32", SAMPLER_ADDRESS, u32::from(SAMPLER_WORD)),
            sop1("s_mov_b32", SAMPLER_ADDRESS + 1, int(0)),
        ],
        smem("s_load_dwordx4", FIRST_SAMPLER, SAMPLER_ADDRESS, 0).to_vec(),
        smem("s_load_dwordx4", SECOND_SAMPLER, SAMPLER_ADDRESS, 16).to_vec(),
    ]
    .concat()
}

/// The words making in `register` the float (n + 0.5) / `side`, n the
/// integer in VGPR `from`: the centre of texel n of a level `side` wide.
fn centre(register: u32, from: u32, side: u32) -> Vec<u32> {
    vec![
        vop1("v_cvt_f32_u32", register, vgpr(from)),
        vop2("v_add_f32", register, INLINE_HALF, register),
        vop2("v_mul_f32", register, LITERAL, register),
        (1.0 / small(side)).to_bits(),
    ]
}

/// The words making in `register` the float n / `side`, n the integer in
/// VGPR `from`: the corner before texel n of a level `side` wide.
fn corner(register: u32, from: u32, side: u32) -> Vec<u32> {
    vec![
        vop1("v_cvt_f32_u32", register, vgpr(from)),
        vop2("v_mul_f32", register, LITERAL, register),
        (1.0 / small(side)).to_bits(),
    ]
}

/// The words setting VGPR `register` to `value`.
fn set(register: u32, value: u32) -> Vec<u32> {
    vec![vop1("v_mov_b32", register, LITERAL), value]
}

/// The sampling instruction `name` of data VGPR `data` at address VGPR
/// `address` through the descriptor of entry `entry` and the sampler in
/// the SGPRs from `sampler`: of dimension `dim`, the channels `dmask`
/// names, halves when `d16`, 16-bit addresses when `a16`.
fn sample(
    name: &str,
    [data, address, entry, sampler]: [u32; 4],
    [dim, dmask]: [u32; 2],
    (d16, a16): (bool, bool),
) -> Vec<u32> {
    let [head, tail] = mimg(name, data, address, DESCRIPTORS + 8 * entry, sampler);
    vec![
        (head & !(0x7 << 3) & !(0xF << 8)) | (dim << 3) | (dmask << 8),
        tail | (u32::from(a16) << 30) | (u32::from(d16) << 31),
    ]
}

/// A program of one wave of more VGPRs running `words` through a table of
/// `entries` at user dword 6 and the sampler heap at user dword 7.
fn sampling_program(words: &[u32], entries: &[Entry]) -> native::Program {
    let mut program = table_program(words, entries, false);
    program.layout.push(parameter(
        RootKind::SamplerHeap,
        SAMPLER_WORD,
        1,
        SAMPLER_SLOT,
    ));
    program.vgprs = VGPRS;
    program.io = StageIo::Compute(Dispatch {
        rsrc2: 8 << 1,
        threads: [32, 1, 1],
    });
    program
}

/// The points the hand-filter test samples the volume at.
const GRADED_POINTS: [[f32; 3]; 4] = [
    [0.3, 0.55, 0.8],
    [0.125, 0.125, 0.125],
    [0.01, 0.99, 0.5],
    [0.7, 0.2, 0.33],
];

/// The side of the hand-filter test's volume.
const GRADED_SIDE: u32 = 4;

/// The texels of the hand-filter test's volume, four floats each: texel
/// (x, y, z) holds (x, 10y, 100z, 1).
fn graded() -> Vec<u8> {
    (0..GRADED_SIDE)
        .flat_map(|z| (0..GRADED_SIDE).flat_map(move |y| (0..GRADED_SIDE).map(move |x| [x, y, z])))
        .flat_map(|[x, y, z]| [x, 10 * y, 100 * z, 1].map(small))
        .flat_map(f32::to_le_bytes)
        .collect()
}

/// The trilinear value at `point` of channel `channel` of [`graded`]: as
/// the texels grow linearly along each axis, the channel's scale times the
/// coordinate in texels less half a texel, clamped into the volume.
fn trilinear(point: [f32; 3], channel: usize) -> f32 {
    let side = small(GRADED_SIDE);
    let along = |axis: usize| (point[axis] * side - 0.5).clamp(0.0, side - 1.0);
    match channel {
        0 => along(0),
        1 => 10.0 * along(1),
        2 => 100.0 * along(2),
        _ => 1.0,
    }
}

/// A sample at level 0 of a 4×4×4 volume through the colour-grading
/// sampler, linear and clamping with point levels, at four points: with
/// the switch the program differs and is larger, its static sampler the
/// same, and both forms give the trilinear value within 1% of 1 + its
/// size, on WARP and on the card.
#[test]
fn volumes_filtered_by_hand() {
    let texels = graded();
    let views = [HeapView {
        slot: TABLE,
        writable: false,
        held: Held::Texture(
            TexelFormat::Rgba32Float,
            [GRADED_SIDE; 3],
            TextureView::Volume,
            &texels,
        ),
    }];
    let body = [
        loaded(1),
        immediate(FIRST_SAMPLER, LINEAR),
        sample(
            "image_sample_lz",
            [STORED, LOADED + 1, 0, FIRST_SAMPLER],
            [VOLUME, 0xF],
            (false, false),
        ),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = sampling_program(&words, &[(ResourceKind::Srv, 0, 0)]);
    let plain = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let by_hand = validated_with(
        &native,
        HostFacts::default(),
        LowerSwitches {
            filter_3d: true,
            ..LowerSwitches::default()
        },
    );
    assert_ne!(plain.finished.container, by_hand.finished.container);
    assert!(by_hand.finished.container.len() > plain.finished.container.len());
    assert_eq!(plain.samplers, by_hand.samplers);
    let lanes: Vec<[u32; 4]> = (0..32_usize)
        .map(|lane| {
            let [x, y, z] = GRADED_POINTS[lane % 4];
            [
                u32::try_from(lane).unwrap(),
                x.to_bits(),
                y.to_bits(),
                z.to_bits(),
            ]
        })
        .collect();
    for mut gpu in gpus() {
        for output in [&plain, &by_hand] {
            let ran = lanes_ran_sampling(&mut gpu, output, &USER_DATA, (&lanes, 1), (&views, &[]));
            for (got, lane) in ran.iter().zip(0_usize..) {
                let point = GRADED_POINTS[lane % 4];
                for (channel, &bits) in got.iter().enumerate() {
                    let value = f32::from_bits(bits);
                    let wanted = trilinear(point, channel);
                    assert!(
                        (value - wanted).abs() <= 0.01 * (1.0 + wanted.abs()),
                        "lane {lane} channel {channel}: {value} for {wanted}"
                    );
                }
            }
        }
    }
}

/// Checks that every lane of a lane program running `body` through a table
/// of `entries`, the heap holding `views` and the sampler heap `samplers`,
/// stores from the blocks of VGPRs `stored` what `expected` gives of its
/// dwords; the program lowered.
fn check(
    body: &[u32],
    (entries, views): (&[Entry], &[HeapView<'_>]),
    samplers: &[SamplerState],
    (lanes, stored): (&[[u32; 4]], &[u32]),
    expected: impl Fn([u32; 4]) -> Vec<u32>,
) -> LowerOutput {
    let words = lane_program(body, stored, None);
    let native = sampling_program(&words, entries);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    for mut gpu in gpus() {
        let ran = lanes_ran_sampling(
            &mut gpu,
            &output,
            &USER_DATA,
            (lanes, stored.len()),
            (views, samplers),
        );
        for (got, lane) in ran.iter().zip(lanes) {
            assert_eq!(got.as_slice(), expected(*lane).as_slice(), "lane {lane:?}");
        }
    }
    output
}

/// The view at `slot` of a texture of `format` of these `levels`, the
/// first `side` square, of `layers` layers.
fn view(
    slot: u32,
    format: TexelFormat,
    [side, layers]: [u32; 2],
    seen: TextureView,
    levels: &[Vec<u8>],
) -> HeapView<'_> {
    HeapView {
        slot,
        writable: false,
        held: Held::Levels(format, [side, side, layers], seen, levels),
    }
}

/// Bits of each of `values`.
fn bits(values: impl IntoIterator<Item = f32>) -> Vec<u32> {
    values.into_iter().map(f32::to_bits).collect()
}

/// Samples through immediate samplers: points at texel centres at level 0
/// and at level 1 given as an operand, and a linear filter at the corners
/// between texels; one slot a sampler.
#[test]
fn samples_through_immediate_samplers() {
    let levels = levels();
    let views = [view(
        TABLE,
        TexelFormat::Rgba32Float,
        [SIDE, 1],
        TextureView::Single,
        &levels,
    )];
    let body = [
        loaded(1),
        immediate(FIRST_SAMPLER, POINT),
        immediate(SECOND_SAMPLER, LINEAR),
        centre(AT, X, SIDE),
        centre(AT + 1, Y, SIDE),
        vec![vop1("v_mov_b32", AT + 2, INLINE_ONE)],
        corner(AT + 4, X, SIDE),
        corner(AT + 5, Y, SIDE),
        sample(
            "image_sample_lz",
            [STORED, AT, 0, FIRST_SAMPLER],
            [FLAT, 0xF],
            (false, false),
        ),
        sample(
            "image_sample_l",
            [SECOND, AT, 0, FIRST_SAMPLER],
            [FLAT, 0xF],
            (false, false),
        ),
        sample(
            "image_sample_lz",
            [THIRD, AT + 4, 0, SECOND_SAMPLER],
            [FLAT, 0xF],
            (false, false),
        ),
    ]
    .concat();
    let entries = [(ResourceKind::Srv, 0, 0)];
    let output = check(
        &body,
        (&entries, &views),
        &[],
        (&flat_lanes(), &[STORED, SECOND, THIRD]),
        |[_, x, y, _]| {
            let mut stored = bits((0..4).map(|channel| texel(0, x, y, channel)));
            stored.extend(bits((0..4).map(|channel| texel(1, x / 2, y / 2, channel))));
            stored.extend(bits((0..4).map(|channel| blended(x, y, channel))));
            stored
        },
    );
    assert_eq!(output.samplers, [POINT, LINEAR]);
    assert_eq!(output.finished.comparisons, 0);
}

/// Samples with an offset of one across and one up, at 16-bit coordinates,
/// and as halves.
#[test]
fn samples_with_offsets_and_halves() {
    let levels = levels();
    let views = [view(
        TABLE,
        TexelFormat::Rgba32Float,
        [SIDE, 1],
        TextureView::Single,
        &levels,
    )];
    let body = [
        loaded(1),
        immediate(FIRST_SAMPLER, POINT),
        set(AT, 0x3F01),
        centre(AT + 1, X, SIDE),
        centre(AT + 2, Y, SIDE),
        vec![
            vop1("v_cvt_f16_f32", AT + 4, vgpr(AT + 1)),
            vop1("v_cvt_f16_f32", AT + 5, vgpr(AT + 2)),
            vop2("v_lshlrev_b32", AT + 5, int(16), AT + 5),
            vop2("v_or_b32", AT + 6, vgpr(AT + 4), AT + 5),
            vop1("v_mov_b32", THIRD + 2, int(0)),
            vop1("v_mov_b32", THIRD + 3, int(0)),
        ],
        sample(
            "image_sample_lz_o",
            [STORED, AT, 0, FIRST_SAMPLER],
            [FLAT, 0xF],
            (false, false),
        ),
        sample(
            "image_sample_lz",
            [SECOND, AT + 6, 0, FIRST_SAMPLER],
            [FLAT, 0xF],
            (false, true),
        ),
        sample(
            "image_sample_lz",
            [THIRD, AT + 1, 0, FIRST_SAMPLER],
            [FLAT, 0xF],
            (true, false),
        ),
    ]
    .concat();
    let entries = [(ResourceKind::Srv, 0, 0)];
    check(
        &body,
        (&entries, &views),
        &[],
        (&flat_lanes(), &[STORED, SECOND, THIRD]),
        |[_, x, y, _]| {
            let (column, row) = (i64::from(x) + 1, i64::from(y) - 1);
            let mut stored = bits((0..4).map(|channel| clamped(0, column, row, channel)));
            stored.extend(bits((0..4).map(|channel| texel(0, x, y, channel))));
            let at = |channel| half(texel(0, x, y, channel));
            stored.extend([at(0) | (at(1) << 16), at(2) | (at(3) << 16), 0, 0]);
            stored
        },
    );
}

/// Spec 11 3.19.5 step 8 (amended 2026-12-04): with `EXEC` narrowed to the
/// lanes whose x is below 4 and no branch, the offset word moved in under
/// it is read as those lanes read it, so they sample one across and one
/// up while the others keep their words.
#[test]
fn samples_with_an_offset_moved_in_under_a_narrowed_exec() {
    let levels = levels();
    let views = [view(
        TABLE,
        TexelFormat::Rgba32Float,
        [SIDE, 1],
        TextureView::Single,
        &levels,
    )];
    let body = [
        loaded(1),
        immediate(FIRST_SAMPLER, POINT),
        vec![
            vopc("v_cmp_gt_u32", int(4), X),
            sop1("s_and_saveexec_b32", SAVED_EXEC, VCC_LOW),
        ],
        set(AT, 0x3F01),
        centre(AT + 1, X, SIDE),
        centre(AT + 2, Y, SIDE),
        sample(
            "image_sample_lz_o",
            [STORED, AT, 0, FIRST_SAMPLER],
            [FLAT, 0xF],
            (false, false),
        ),
        vec![sop1("s_mov_b32", EXEC_LOW, SAVED_EXEC)],
    ]
    .concat();
    let entries = [(ResourceKind::Srv, 0, 0)];
    check(
        &body,
        (&entries, &views),
        &[],
        (&flat_lanes(), &[STORED]),
        |[_, x, y, _]| {
            if x < 4 {
                let (column, row) = (i64::from(x) + 1, i64::from(y) - 1);
                bits((0..4).map(|channel| clamped(0, column, row, channel)))
            } else {
                vec![0; 4]
            }
        },
    );
}

/// Samples through samplers the program loads from the host's sampler
/// heap: a point and a linear one, at centres and at corners.
#[test]
fn samples_through_heap_samplers() {
    let levels = levels();
    let views = [view(
        TABLE,
        TexelFormat::Rgba32Float,
        [SIDE, 1],
        TextureView::Single,
        &levels,
    )];
    let body = [
        loaded(1),
        from_heap(),
        centre(AT, X, SIDE),
        centre(AT + 1, Y, SIDE),
        corner(AT + 4, X, SIDE),
        corner(AT + 5, Y, SIDE),
        sample(
            "image_sample_lz",
            [STORED, AT, 0, FIRST_SAMPLER],
            [FLAT, 0xF],
            (false, false),
        ),
        sample(
            "image_sample_lz",
            [SECOND, AT + 4, 0, SECOND_SAMPLER],
            [FLAT, 0xF],
            (false, false),
        ),
        sample(
            "image_sample_lz",
            [THIRD, AT, 0, SECOND_SAMPLER],
            [FLAT, 0xF],
            (false, false),
        ),
    ]
    .concat();
    let entries = [(ResourceKind::Srv, 0, 0)];
    let output = check(
        &body,
        (&entries, &views),
        &HEAP_SAMPLERS,
        (&flat_lanes(), &[STORED, SECOND, THIRD]),
        |[_, x, y, _]| {
            let mut stored = bits((0..4).map(|channel| texel(0, x, y, channel)));
            stored.extend(bits((0..4).map(|channel| blended(x, y, channel))));
            stored.extend(bits((0..4).map(|channel| texel(0, x, y, channel))));
            stored
        },
    );
    assert_eq!(output.samplers.len(), 0);
}

/// The SGPRs the first lane's copy of a sampler is read back into.
const PICKED_SAMPLER: u32 = 52;

/// The first heap sampler copied into VGPRs by every lane and read back by
/// the first lane for the sample, as the console's compiler does with a
/// sampler loaded on both sides of a branch: the sample is the point
/// sampler's at texel centres, and each copied dword read as a number is
/// its place, the sampler load's dword offset, 0, plus its own.
#[test]
fn samples_through_a_sampler_every_lane_copied() {
    let levels = levels();
    let views = [view(
        TABLE,
        TexelFormat::Rgba32Float,
        [SIDE, 1],
        TextureView::Single,
        &levels,
    )];
    let body = [
        loaded(1),
        from_heap(),
        centre(AT, X, SIDE),
        centre(AT + 1, Y, SIDE),
        (0..4)
            .map(|dword| vop1("v_mov_b32", SECOND + dword, FIRST_SAMPLER + dword))
            .collect(),
        (0..4)
            .map(|dword| {
                vop1(
                    "v_readfirstlane_b32",
                    PICKED_SAMPLER + dword,
                    vgpr(SECOND + dword),
                )
            })
            .collect(),
        sample(
            "image_sample_lz",
            [STORED, AT, 0, PICKED_SAMPLER],
            [FLAT, 0xF],
            (false, false),
        ),
    ]
    .concat();
    let entries = [(ResourceKind::Srv, 0, 0)];
    check(
        &body,
        (&entries, &views),
        &HEAP_SAMPLERS,
        (&flat_lanes(), &[STORED, SECOND]),
        |[_, x, y, _]| {
            let mut stored = bits((0..4).map(|channel| texel(0, x, y, channel)));
            stored.extend(0..4);
            stored
        },
    );
}

/// A heap sampler's first dword joined with 7 at a branch on root constant
/// 0, the join read after the sample: compiled code joins numbers only
/// with numbers, so the sampler's register is dead on its path and the
/// program lowers, each lane storing 7 where the constant takes the branch
/// that sets it and 0 where it does not, beside the point sample.
#[test]
fn sampler_dwords_meeting_numbers_read_as_0() {
    let levels = levels();
    let views = [view(
        TABLE,
        TexelFormat::Rgba32Float,
        [SIDE, 1],
        TextureView::Single,
        &levels,
    )];
    let body = [
        loaded(1),
        from_heap(),
        centre(AT, X, SIDE),
        centre(AT + 1, Y, SIDE),
        sample(
            "image_sample_lz",
            [STORED, AT, 0, FIRST_SAMPLER],
            [FLAT, 0xF],
            (false, false),
        ),
        vec![
            sopc("s_cmp_eq_u32", 0, int(0)),
            sopp("s_cbranch_scc1", 1),
            sop1("s_mov_b32", FIRST_SAMPLER, int(7)),
            vop1("v_mov_b32", SECOND, FIRST_SAMPLER),
        ],
    ]
    .concat();
    let entries = [(ResourceKind::Srv, 0, 0)];
    let words = lane_program(&body, &[STORED, SECOND], None);
    let native = sampling_program(&words, &entries);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes = flat_lanes();
    for (constant, expected) in [(1, 7), (0, 0)] {
        let mut user_data = USER_DATA;
        user_data[0] = constant;
        for mut gpu in gpus() {
            let ran = lanes_ran_sampling(
                &mut gpu,
                &output,
                &user_data,
                (&lanes, 2),
                (&views, &HEAP_SAMPLERS),
            );
            for (got, &[_, x, y, _]) in ran.iter().zip(&lanes) {
                let mut stored = bits((0..4).map(|channel| texel(0, x, y, channel)));
                stored.extend([expected, 0, 0, 0]);
                assert_eq!(got.as_slice(), stored.as_slice(), "constant {constant}");
            }
        }
    }
}

/// A comparison with a quarter at texel centres of a texture of depths,
/// gathers of the first channel at level 0 and of the second at level 1 by
/// hand, at the corners between texels; one sampler compared and plain
/// takes two slots of the same words.
#[test]
fn compares_and_gathers() {
    let levels = levels();
    let depths: Vec<u8> = (0..SIDE * SIDE)
        .flat_map(|texel| (small(texel) / 64.0).to_bits().to_le_bytes())
        .collect();
    let depth_levels = [depths];
    let views = [
        view(
            TABLE,
            TexelFormat::R32Float,
            [SIDE, 1],
            TextureView::Single,
            &depth_levels,
        ),
        view(
            TABLE + 1,
            TexelFormat::Rgba32Float,
            [SIDE, 1],
            TextureView::Single,
            &levels,
        ),
    ];
    let body = [
        loaded(2),
        immediate(FIRST_SAMPLER, POINT),
        set(AT, 0.25_f32.to_bits()),
        centre(AT + 1, X, SIDE),
        centre(AT + 2, Y, SIDE),
        corner(AT + 4, X, SIDE),
        corner(AT + 5, Y, SIDE),
        vec![vop1("v_mov_b32", AT + 6, INLINE_ONE)],
        sample(
            "image_sample_c_lz",
            [STORED, AT, 0, FIRST_SAMPLER],
            [FLAT, 0x1],
            (false, false),
        ),
        sample(
            "image_gather4_lz",
            [SECOND, AT + 4, 1, FIRST_SAMPLER],
            [FLAT, 0x1],
            (false, false),
        ),
        sample(
            "image_gather4_l",
            [THIRD, AT + 4, 1, FIRST_SAMPLER],
            [FLAT, 0x2],
            (false, false),
        ),
    ]
    .concat();
    let entries = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    let output = check(
        &body,
        (&entries, &views),
        &[],
        (&flat_lanes(), &[STORED, SECOND, THIRD]),
        |[lane, x, y, _]| {
            let passed = if 0.25 <= small(lane) / 64.0 { 1.0 } else { 0.0 };
            let mut stored = vec![f32::to_bits(passed), 0, 0, 0];
            stored.extend(bits(gathered(0, x, y, 0)));
            stored.extend(bits(gathered(1, x, y, 1)));
            stored
        },
    );
    assert_eq!(output.samplers, [POINT, POINT]);
    assert_eq!(output.finished.comparisons, 1);
}

/// The words of the immediate sampler the title's meshlet culling
/// (`CS_BatchCullMeshlets` and its kin) gathers its depth pyramid through:
/// linear filters and levels, levels 0 to 12, the border on every axis,
/// transparent black.
const CULLING: [u32; 4] = [0x1B6, 0x00C0_0000, 0x1850_0000, 0];

/// The words of an immediate sampler that wraps across, mirrors down and
/// clamps in depth.
const WRAPPED: [u32; 4] = [0x3088, 0x00F0_0000, 0x0450_0000, 0];

/// The words of an immediate sampler that mirrors once across, takes the
/// border down, clamps in depth, and whose border is opaque white.
const ONCE: [u32; 4] = [0x30B3, 0x00F0_0000, 0x0450_0000, 0x8000_0000];

/// The texel a wrap gives of texel `at` of a level `side` wide.
fn wrap(at: i64, side: i64) -> i64 {
    at.rem_euclid(side)
}

/// The texel a mirror gives of texel `at` of a level `side` wide.
fn mirror(at: i64, side: i64) -> i64 {
    let turn = at.rem_euclid(2 * side);
    if turn < side {
        turn
    } else {
        2 * side - 1 - turn
    }
}

/// The texel a mirror once gives of texel `at` of a level `side` wide.
fn mirror_once(at: i64, side: i64) -> i64 {
    let turned = if at < 0 { -at - 1 } else { at };
    turned.min(side - 1)
}

/// The words of a program gathering, at the corners before each lane's
/// texel of level 0, channel 0 at level 1 into the stored block and
/// channel 1 at level `moved_level`, moved by the offset word `offset`,
/// into the second block, both through `first`; and with `second`,
/// channel 2 at level 1 into the third block through it.
fn edge_gathers(
    first: [u32; 4],
    (offset, moved_level): (u32, u32),
    second: Option<[u32; 4]>,
) -> Vec<u32> {
    let mut body = [
        loaded(1),
        immediate(FIRST_SAMPLER, first),
        corner(AT + 4, X, SIDE),
        corner(AT + 5, Y, SIDE),
        vec![vop1("v_mov_b32", AT + 6, INLINE_ONE)],
        set(AT + 8, offset),
        vec![
            vop1("v_mov_b32", AT + 9, vgpr(AT + 4)),
            vop1("v_mov_b32", AT + 10, vgpr(AT + 5)),
        ],
        set(AT + 11, small(moved_level).to_bits()),
        sample(
            "image_gather4_l",
            [STORED, AT + 4, 0, FIRST_SAMPLER],
            [FLAT, 0x1],
            (false, false),
        ),
        sample(
            "image_gather4_l_o",
            [SECOND, AT + 8, 0, FIRST_SAMPLER],
            [FLAT, 0x2],
            (false, false),
        ),
    ]
    .concat();
    if let Some(words) = second {
        body.extend(immediate(SECOND_SAMPLER, words));
        body.extend(sample(
            "image_gather4_l",
            [THIRD, AT + 4, 0, SECOND_SAMPLER],
            [FLAT, 0x4],
            (false, false),
        ));
    }
    body
}

/// Gathers at a level by hand through the immediate sampler of the
/// title's meshlet culling: at the corners before the texels of level 0,
/// at level 1 and, moved two texels on each axis, at level 0, each texel
/// past the level's edge gives the border's 0 as the console's sampler
/// gives it, every other its texel, on WARP and on the card. The culling
/// keeps a meshlet whose block of the pyramid runs past the screen's edge
/// so; clamped into the level, the block read the edge's depths there, as
/// it still does with `RAVANA_GATHER_EDGES` at 0.
#[test]
fn level_gathers_read_the_border_past_the_edges() {
    let levels = levels();
    let views = [view(
        TABLE,
        TexelFormat::Rgba32Float,
        [SIDE, 1],
        TextureView::Single,
        &levels,
    )];
    let body = edge_gathers(CULLING, (0x202, 0), None);
    let output = check(
        &body,
        (&[(ResourceKind::Srv, 0, 0)], &views),
        &[],
        (&flat_lanes(), &[STORED, SECOND]),
        |[_, x, y, _]| {
            let mut stored = bits(footprint(1, [x, y], [0, 0], |column, row| {
                bordered(1, column, row, 0)
            }));
            stored.extend(bits(footprint(0, [x, y], [2, 2], |column, row| {
                bordered(0, column, row, 1)
            })));
            stored
        },
    );
    assert_eq!(output.samplers, [CULLING]);
    let stored = [STORED, SECOND];
    let native = sampling_program(
        &lane_program(&body, &stored, None),
        &[(ResourceKind::Srv, 0, 0)],
    );
    let clamping = validated_with(
        &native,
        HostFacts::default(),
        LowerSwitches {
            gather_edges: false,
            ..LowerSwitches::default()
        },
    );
    let lanes = flat_lanes();
    for mut gpu in gpus() {
        let ran = lanes_ran_sampling(
            &mut gpu,
            &clamping,
            &USER_DATA,
            (&lanes, stored.len()),
            (&views, &[]),
        );
        for (got, &[_, x, y, _]) in ran.iter().zip(&lanes) {
            let mut kept = bits(gathered(1, x, y, 0));
            kept.extend(bits(footprint(0, [x, y], [2, 2], |column, row| {
                clamped(0, column, row, 1)
            })));
            assert_eq!(got.as_slice(), kept.as_slice(), "clamped at ({x}, {y})");
        }
    }
}

/// Gathers at a level by hand past the level's edges through immediate
/// samplers that wrap across and mirror down, at level 1 and moved two
/// texels on each axis, and that mirror once across and take an opaque
/// white border down, on WARP and on the card.
#[test]
fn level_gathers_address_past_the_edges() {
    let levels = levels();
    let views = [view(
        TABLE,
        TexelFormat::Rgba32Float,
        [SIDE, 1],
        TextureView::Single,
        &levels,
    )];
    let side = i64::from(SIDE >> 1);
    let at = |column: i64, row: i64, channel: u32| {
        texel(
            1,
            u32::try_from(column).unwrap(),
            u32::try_from(row).unwrap(),
            channel,
        )
    };
    let body = edge_gathers(WRAPPED, (0x202, 1), Some(ONCE));
    check(
        &body,
        (&[(ResourceKind::Srv, 0, 0)], &views),
        &[],
        (&flat_lanes(), &[STORED, SECOND, THIRD]),
        |[_, x, y, _]| {
            let wrapped =
                |channel| move |column, row| at(wrap(column, side), mirror(row, side), channel);
            let mut stored = bits(footprint(1, [x, y], [0, 0], wrapped(0)));
            stored.extend(bits(footprint(1, [x, y], [2, 2], wrapped(1))));
            stored.extend(bits(footprint(1, [x, y], [0, 0], |column, row| {
                if (0..side).contains(&row) {
                    at(mirror_once(column, side), row, 2)
                } else {
                    1.0
                }
            })));
            stored
        },
    );
}

/// Samples of a cube at a texel of each face, at level 0 and along face
/// gradients two texels long, which pick level 1.
#[test]
fn samples_cube_faces() {
    let levels = cube_levels();
    let views = [view(
        TABLE,
        TexelFormat::R32Float,
        [FACE, 6],
        TextureView::Cube,
        &levels,
    )];
    let lanes: Vec<[u32; 4]> = (0..32)
        .map(|lane| [lane % 6, lane % 4, (lane / 4) % 4, 0])
        .collect();
    let face_coordinate = |register, from| {
        [
            centre(register, from, FACE),
            vec![vop2("v_add_f32", register, INLINE_ONE, register)],
        ]
        .concat()
    };
    let body = [
        loaded(1),
        immediate(FIRST_SAMPLER, POINT),
        face_coordinate(AT, X),
        face_coordinate(AT + 1, Y),
        vec![vop1("v_cvt_f32_u32", AT + 2, vgpr(LOADED))],
        set(AT + 4, 0.5_f32.to_bits()),
        vec![
            vop1("v_mov_b32", AT + 5, int(0)),
            vop1("v_mov_b32", AT + 6, int(0)),
        ],
        set(AT + 7, 0.5_f32.to_bits()),
        vec![
            vop1("v_mov_b32", AT + 8, vgpr(AT)),
            vop1("v_mov_b32", AT + 9, vgpr(AT + 1)),
            vop1("v_mov_b32", AT + 10, vgpr(AT + 2)),
        ],
        (1..4)
            .map(|register| vop1("v_mov_b32", SECOND + register, int(0)))
            .collect(),
        sample(
            "image_sample_lz",
            [STORED, AT, 0, FIRST_SAMPLER],
            [CUBE, 0x1],
            (false, false),
        ),
        sample(
            "image_sample_d",
            [SECOND, AT + 4, 0, FIRST_SAMPLER],
            [CUBE, 0x1],
            (false, false),
        ),
    ]
    .concat();
    let entries = [(ResourceKind::Srv, 0, 0)];
    check(
        &body,
        (&entries, &views),
        &[],
        (&lanes, &[STORED, SECOND]),
        |[face, x, y, _]| {
            vec![
                cube_texel(0, face, x, y).to_bits(),
                0,
                0,
                0,
                cube_texel(1, face, x / 2, y / 2).to_bits(),
                0,
                0,
                0,
            ]
        },
    );
}

/// Samples of a 2D texture along gradients two texels long, at level 1;
/// the same clamped at level 2; and at a bias of 1 over the level its quad
/// of lanes gives, whose lanes stand on one row a texel apart, so its x and
/// y gradients are one and two texels long: level 1, and 2 with the bias.
#[test]
fn samples_along_gradients_and_biases() {
    let levels = levels();
    let views = [view(
        TABLE,
        TexelFormat::Rgba32Float,
        [SIDE, 1],
        TextureView::Single,
        &levels,
    )];
    let quarter = 0.25_f32.to_bits();
    let body = [
        loaded(1),
        immediate(FIRST_SAMPLER, POINT),
        set(AT, quarter),
        vec![
            vop1("v_mov_b32", AT + 1, int(0)),
            vop1("v_mov_b32", AT + 2, int(0)),
        ],
        set(AT + 3, quarter),
        centre(AT + 4, X, SIDE),
        centre(AT + 5, Y, SIDE),
        vec![
            vop1("v_mov_b32", AT + 6, INLINE_TWO),
            vop1("v_mov_b32", AT + 8, INLINE_ONE),
            vop1("v_mov_b32", AT + 9, vgpr(AT + 4)),
            vop1("v_mov_b32", AT + 10, vgpr(AT + 5)),
        ],
        sample(
            "image_sample_d",
            [STORED, AT, 0, FIRST_SAMPLER],
            [FLAT, 0xF],
            (false, false),
        ),
        sample(
            "image_sample_d_cl",
            [SECOND, AT, 0, FIRST_SAMPLER],
            [FLAT, 0xF],
            (false, false),
        ),
        sample(
            "image_sample_b",
            [THIRD, AT + 8, 0, FIRST_SAMPLER],
            [FLAT, 0xF],
            (false, false),
        ),
    ]
    .concat();
    let entries = [(ResourceKind::Srv, 0, 0)];
    check(
        &body,
        (&entries, &views),
        &[],
        (&flat_lanes(), &[STORED, SECOND, THIRD]),
        |[_, x, y, _]| {
            let mut stored = bits((0..4).map(|channel| texel(1, x / 2, y / 2, channel)));
            stored.extend(bits((0..4).map(|channel| texel(2, x / 4, y / 4, channel))));
            stored.extend(bits((0..4).map(|channel| texel(2, x / 4, y / 4, channel))));
            stored
        },
    );
}

/// The lanes of the quad test: the lane, its texel's x and its y. The lanes
/// of each quad of four stand on a square two texels across, the quad's
/// first at the quad's place in rows of four.
fn quad_lanes() -> Vec<[u32; 4]> {
    (0..32)
        .map(|lane| {
            let (quad, place) = (lane / 4, lane % 4);
            [
                lane,
                quad % 4 + 2 * (place & 1),
                quad / 4 + 2 * (place >> 1),
                0,
            ]
        })
        .collect()
}

/// Samples of a 2D texture without a level, at the centre of each lane's
/// texel: its quad of lanes stands on a square two texels across, so the
/// console's level is 1, the level of the gradients across the quad, where
/// level 0 would read each lane's own texel.
#[test]
fn samples_at_the_level_a_quad_of_lanes_gives() {
    let levels = levels();
    let views = [view(
        TABLE,
        TexelFormat::Rgba32Float,
        [SIDE, 1],
        TextureView::Single,
        &levels,
    )];
    let body = [
        loaded(1),
        immediate(FIRST_SAMPLER, POINT),
        centre(AT, X, SIDE),
        centre(AT + 1, Y, SIDE),
        sample(
            "image_sample",
            [STORED, AT, 0, FIRST_SAMPLER],
            [FLAT, 0xF],
            (false, false),
        ),
    ]
    .concat();
    let entries = [(ResourceKind::Srv, 0, 0)];
    check(
        &body,
        (&entries, &views),
        &[],
        (&quad_lanes(), &[STORED]),
        |[_, x, y, _]| bits((0..4).map(|channel| texel(1, x / 2, y / 2, channel))),
    );
}

/// A uniform branch sets the point sampler's words where the choice in
/// user dword 0 is 0, else the linear one's, and each lane samples the
/// corner before its texel through the immediate sampler it chose, under
/// each choice: a chain over the two static samplers. The same words on
/// both paths make one static sampler.
#[test]
fn samples_through_an_immediate_sampler_a_branch_chose() {
    let levels = levels();
    let views = [view(
        TABLE,
        TexelFormat::Rgba32Float,
        [SIDE, 1],
        TextureView::Single,
        &levels,
    )];
    let body = |second: [u32; 4]| {
        [
            loaded(1),
            corner(AT, X, SIDE),
            corner(AT + 1, Y, SIDE),
            vec![sopc("s_cmp_eq_u32", 0, int(0)), sopp("s_cbranch_scc0", 9)],
            immediate(FIRST_SAMPLER, POINT),
            vec![sopp("s_branch", 8)],
            immediate(FIRST_SAMPLER, second),
            sample(
                "image_sample_lz",
                [STORED, AT, 0, FIRST_SAMPLER],
                [FLAT, 0xF],
                (false, false),
            ),
        ]
        .concat()
    };
    let entries = [(ResourceKind::Srv, 0, 0)];
    let same = sampling_program(&lane_program(&body(POINT), &[STORED], None), &entries);
    let output = validated_with(&same, HostFacts::default(), LowerSwitches::default());
    assert_eq!(output.samplers.len(), 1);
    let native = sampling_program(&lane_program(&body(LINEAR), &[STORED], None), &entries);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    assert_eq!(output.samplers.len(), 2);
    let lanes = flat_lanes();
    for mut gpu in gpus() {
        for choice in [0, 1] {
            let mut user_data = USER_DATA;
            user_data[0] = choice;
            let ran = lanes_ran_sampling(&mut gpu, &output, &user_data, (&lanes, 1), (&views, &[]));
            for (got, &[_, x, y, _]) in ran.iter().zip(&lanes) {
                let want = bits((0..4).map(|channel| {
                    if choice == 0 {
                        texel(0, x, y, channel)
                    } else {
                        blended(x, y, channel)
                    }
                }));
                assert_eq!(
                    got.as_slice(),
                    want.as_slice(),
                    "choice {choice} at {x}, {y}"
                );
            }
        }
    }
}

/// The title's programs whose sampler a branch on a constant picks: where
/// the constant is 1.0 a sampler clamping every axis to the last texel,
/// else one wrapping, its other three words alike, chosen before each of
/// 101 samples in all, some with the texture's descriptor loaded in each
/// arm too: the deferred, lit and reflection-mapped textured pixels, the
/// mirror-reflected ones, the puddles' detection, the terrain's and the
/// cascade shadows' tessellation. Each translates with both samplers among
/// its static samplers, as a choice among immediate samplers samples
/// through each in its arm. Skipped without `RAVANA_GAME_DIR`.
#[test]
fn title_programs_choosing_their_sampler_by_a_branch_take_both() {
    let clamped = [0x92, 0x00C0_0000, 0x1850_0000, 0];
    let wrapped = [0, 0x00C0_0000, 0x1850_0000, 0];
    for key in CHOOSING_SAMPLERS {
        let Some(container) = console(&format!("{key:016x}")) else {
            return;
        };
        let program = translate(&container, &card_options())
            .unwrap_or_else(|error| panic!("{key:016x} does not translate: {error}"));
        for words in [clamped, wrapped] {
            assert!(
                program.sampler_words.contains(&words),
                "{key:016x}: {:x?}",
                program.sampler_words
            );
        }
    }
}

/// A uniform branch loads the heap's point sampler where the choice in
/// user dword 0 is 0, else its linear one, and each lane samples the corner
/// before its texel through it, under each choice.
#[test]
fn samples_through_a_sampler_a_branch_chose() {
    let levels = levels();
    let views = [view(
        TABLE,
        TexelFormat::Rgba32Float,
        [SIDE, 1],
        TextureView::Single,
        &levels,
    )];
    let body = [
        loaded(1),
        vec![
            sop1("s_mov_b32", SAMPLER_ADDRESS, u32::from(SAMPLER_WORD)),
            sop1("s_mov_b32", SAMPLER_ADDRESS + 1, int(0)),
        ],
        corner(AT, X, SIDE),
        corner(AT + 1, Y, SIDE),
        vec![sopc("s_cmp_eq_u32", 0, int(0)), sopp("s_cbranch_scc0", 3)],
        smem("s_load_dwordx4", FIRST_SAMPLER, SAMPLER_ADDRESS, 0).to_vec(),
        vec![sopp("s_branch", 2)],
        smem("s_load_dwordx4", FIRST_SAMPLER, SAMPLER_ADDRESS, 16).to_vec(),
        sample(
            "image_sample_lz",
            [STORED, AT, 0, FIRST_SAMPLER],
            [FLAT, 0xF],
            (false, false),
        ),
    ]
    .concat();
    let entries = [(ResourceKind::Srv, 0, 0)];
    let words = lane_program(&body, &[STORED], None);
    let native = sampling_program(&words, &entries);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes = flat_lanes();
    for mut gpu in gpus() {
        for choice in [0, 1] {
            let mut user_data = USER_DATA;
            user_data[0] = choice;
            let ran = lanes_ran_sampling(
                &mut gpu,
                &output,
                &user_data,
                (&lanes, 1),
                (&views, &HEAP_SAMPLERS),
            );
            for (got, &[_, x, y, _]) in ran.iter().zip(&lanes) {
                let want = bits((0..4).map(|channel| {
                    if choice == 0 {
                        texel(0, x, y, channel)
                    } else {
                        blended(x, y, channel)
                    }
                }));
                assert_eq!(got, &want, "choice {choice}, texel ({x}, {y})");
            }
        }
    }
}

/// What samples refuse, by reason: sampling a view for writing, a
/// comparison and a gather of several channels, a gather at an implicit
/// level and of a 3D image, an offset computed at run time, a cube at texel
/// coordinates, and forms a compute program cannot take by their names.
#[test]
fn refuses_samples_it_cannot_take() {
    let read = [(ResourceKind::Srv, 0, 0)];
    let written = [(ResourceKind::Uav, 0, 0)];
    let plain = |name, dim, dmask| {
        sample(
            name,
            [STORED, AT, 0, FIRST_SAMPLER],
            [dim, dmask],
            (false, false),
        )
    };
    let unorm = {
        let mut words = plain("image_sample_lz", CUBE, 0x1);
        words[0] |= 1 << 12;
        words
    };
    let cases: [(&[Entry], Vec<u32>, &str); 9] = [
        (
            &written,
            plain("image_sample_lz", FLAT, 0xF),
            "sampling a UAV",
        ),
        (
            &read,
            plain("image_sample_c_lz", FLAT, 0x3),
            "a comparison sample of 16-bit coordinates or several channels",
        ),
        (
            &read,
            plain("image_gather4_lz", FLAT, 0x3),
            "a gather of several channels",
        ),
        (
            &read,
            plain("image_gather4", FLAT, 0x1),
            "a gather with implicit level",
        ),
        (
            &read,
            plain("image_gather4_lz", VOLUME, 0x1),
            "a gather of a 1D or 3D image",
        ),
        (
            &read,
            [
                vec![vop1("v_mov_b32", AT, vgpr(X))],
                plain("image_sample_lz_o", FLAT, 0xF),
            ]
            .concat(),
            "a sample offset outside -8..7 or computed",
        ),
        (
            &read,
            unorm,
            "a cube sample with texel coordinates or a level query",
        ),
        (&read, plain("image_sample_c", FLAT, 0x1), "image_sample_c"),
        (
            &read,
            plain("image_gather4_b", FLAT, 0x1),
            "image_gather4_b",
        ),
    ];
    for (entries, access, reason) in cases {
        let body = [loaded(1), immediate(FIRST_SAMPLER, POINT), access].concat();
        let words = lane_program(&body, &[STORED], None);
        let refusal = lowered(&sampling_program(&words, entries), false).unwrap_err();
        assert_eq!(refusal.reason, reason);
    }
}

/// The words making in VGPR `register` the float (n + 0.5) / `side`, n the
/// integer in VGPR `from`, and in the next VGPR the centre of the first row,
/// a value alike in every lane.
fn screen_coordinates(register: u32, from: u32, side: u32) -> Vec<u32> {
    let mut words = centre(register, from, side);
    words.extend(set(register + 1, (0.5 / small(side)).to_bits()));
    words
}

/// A screen pass's samples without a level: each lane's x is its thread id,
/// so its coordinate is made of thread ids and its gradients are worked out
/// as it is lowered, with no wave operation, and the same coordinate made of
/// each lane's own loaded x, whose gradients are read across the wave,
/// sample the same level: in a row of 32 a quad's lanes stand a texel apart
/// beside and two below, so level 1, where level 0 would read each lane's
/// own texel.
#[test]
fn screen_samples_take_the_level_their_lanes_would() {
    let levels = levels();
    let views = [view(
        TABLE,
        TexelFormat::Rgba32Float,
        [SIDE, 1],
        TextureView::Single,
        &levels,
    )];
    let lanes: Vec<[u32; 4]> = (0..32).map(|lane| [lane, lane, 0, 0]).collect();
    let entries = [(ResourceKind::Srv, 0, 0)];
    for (from, read) in [(0, false), (X, true)] {
        let body = [
            loaded(1),
            immediate(FIRST_SAMPLER, POINT),
            screen_coordinates(AT, from, SIDE),
            sample(
                "image_sample",
                [STORED, AT, 0, FIRST_SAMPLER],
                [FLAT, 0xF],
                (false, false),
            ),
        ]
        .concat();
        let output = check(
            &body,
            (&entries, &views),
            &[],
            (&lanes, &[STORED]),
            |[lane, _, _, _]| bits((0..4).map(|channel| texel(1, (lane / 2).min(3), 0, channel))),
        );
        assert_eq!(uses_waves(&output), read, "coordinates from v{from}");
    }
}

/// Whether the finished program `output` uses wave operations, as its
/// features part says.
fn uses_waves(output: &LowerOutput) -> bool {
    let container = Container::parse(&output.finished.container).unwrap();
    let features = container.part(Tag::SFI0).unwrap();
    let flags = u64::from_le_bytes(features[..8].try_into().unwrap());
    flags & WAVE_FEATURE != 0
}

/// The width of the row the rounded point samples read: level 3 of the sun
/// shadow's minimum and maximum pyramid at the medium setting, 1,280
/// texels wide at level 0.
const ROW: u32 = 160;

/// The words of the pyramid's immediate sampler: points within and
/// between levels, clamping, its truncation bit clear, so the console
/// rounds.
const ROUNDING: [u32; 4] = [0x92, 0x00C0_0000, 0x1400_0000, 0];

/// What each lane `n` of [`ROW`] reads at `n` times the reciprocal of
/// [`ROW`], as the pyramid makes its coordinates, from a row whose texel
/// `n` holds `n`, through [`ROUNDING`], on each card, the program lowered
/// with its point samples moved where `rounded`.
fn row_read(rounded: bool) -> Vec<Vec<u32>> {
    let texels: Vec<u8> = (0..ROW)
        .flat_map(|texel| small(texel).to_le_bytes())
        .collect();
    let views = [HeapView {
        slot: TABLE,
        writable: false,
        held: Held::Texture(
            TexelFormat::R32Float,
            [ROW, 1, 1],
            TextureView::Single,
            &texels,
        ),
    }];
    let body = [
        loaded(1),
        immediate(FIRST_SAMPLER, ROUNDING),
        vec![
            vop1("v_cvt_f32_u32", AT, vgpr(LOADED)),
            vop1("v_mov_b32", AT + 3, LITERAL),
            small(ROW).to_bits(),
            vop1("v_rcp_iflag_f32", AT + 3, vgpr(AT + 3)),
            vop2("v_mul_legacy_f32", AT, vgpr(AT + 3), AT),
            vop1("v_mov_b32", AT + 1, INLINE_HALF),
            vop1("v_mov_b32", AT + 2, int(0)),
        ],
        sample(
            "image_sample_l",
            [STORED, AT, 0, FIRST_SAMPLER],
            [FLAT, 0x1],
            (false, false),
        ),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = sampling_program(&words, &[(ResourceKind::Srv, 0, 0)]);
    let output = validated_in(
        &native,
        (HostFacts::default(), LowerSwitches::default()),
        LowerModes {
            rounded_points: rounded,
            ..LowerModes::default()
        },
    );
    let lanes: Vec<[u32; 4]> = (0..ROW).map(|lane| [lane, 0, 0, 0]).collect();
    gpus()
        .into_iter()
        .map(|mut gpu| {
            lanes_ran_sampling(&mut gpu, &output, &USER_DATA, (&lanes, 1), (&views, &[]))
                .iter()
                .map(|got| got[0])
                .collect()
        })
        .collect()
}

/// A point sample through a sampler of the console that rounds, at `n`
/// times the reciprocal of a width of 160, reads texel `n` on every card
/// with the samples moved, as the console reads it; truncated, coordinates
/// a few steps of a float below their texel's edge read the texel before
/// it on the card.
#[test]
fn rounded_point_samples_read_the_consoles_texel() {
    let wanted: Vec<u32> = (0..ROW).map(|texel| small(texel).to_bits()).collect();
    for read in row_read(true) {
        assert_eq!(read, wanted);
    }
    let truncated = row_read(false);
    for read in &truncated {
        for (lane, &got) in read.iter().enumerate() {
            let before = lane.checked_sub(1).map(|texel| wanted[texel]);
            assert!(
                got == wanted[lane] || Some(got) == before,
                "lane {lane}: a truncated sample reads its texel or the one before"
            );
        }
    }
    let card = truncated.last().unwrap();
    let before = card
        .iter()
        .zip(&wanted)
        .filter(|(got, texel)| got != texel)
        .count();
    assert!(before > 0, "the card truncates a coordinate below its edge");
}
