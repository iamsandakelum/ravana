//! The image tests, on WARP and on the card, lowered tidied and untidied,
//! the host's heap holding textures at the slots a descriptor table names.
//! Every lane must store what image loads read of a 2D texture and of a 2D
//! array at its texel: four channels, the channels a data mask names, four
//! channels as halves, at 16-bit coordinates and at a given level; what a
//! size query gives; and what stores of four channels wrote, floats and
//! halves widened, read back. Atomics on a lane's texel of a texture of
//! one 32-bit integer must return its old values, and a counter set by a
//! one-channel store between atomics must count on from what was stored.
//! A NaN or an infinity a float operation works out lands as 0 where the
//! switches scrub them, and a word of packed light whose bits read as a NaN
//! lands as it is. What is refused gives its reason.

use ravana_d3d::{TexelFormat, TextureView};

use super::card::{
    Entry, HeapView, Held, LANES, LOADED, STORED, gpus, lane_program, lanes_ran_in_heap, lowered,
    table_program, validated, validated_with,
};
use super::options::{HostFacts, LowerSwitches};
use crate::encode::{LITERAL, int, mimg, smem, sop1, vgpr, vop1, vop2};
use crate::native::ResourceKind;

/// The heap slot the table starts at.
const TABLE: u32 = 2;

/// The user data a program is given: the table's start in the heap, in
/// bytes of console descriptors, at user dword 6.
const USER_DATA: [u32; 8] = [0, 0, 0, 0, 0, 0, TABLE * 32, 0];

/// The SGPRs the table's address is built in.
const ADDRESS: u32 = 12;

/// The first SGPR the table's descriptors are loaded into, eight each.
const DESCRIPTORS: u32 = 16;

/// The VGPRs a lane's coordinates are made in: x, y, then a slice or a
/// level.
const AT: u32 = 14;

/// The VGPR a lane's 16-bit coordinates are packed in.
const PACKED: u32 = 17;

/// The third block of VGPRs stored.
const THIRD: u32 = 18;

/// The dimension of a 2D texture.
const FLAT: u32 = 1;

/// The dimension of a 2D array.
const ARRAY: u32 = 5;

/// The dimension of a cube.
const CUBE: u32 = 3;

/// The width and height of the textures.
const SIDE: u32 = 8;

/// The inline constant 1.0.
const INLINE_ONE: u32 = 242;

/// The inline constant 0.5.
const INLINE_HALF: u32 = 240;

/// The lanes' dwords: an index, the lane, and 0.
fn lanes() -> Vec<[u32; 4]> {
    (0..LANES).map(|lane| [lane * 5 + 1, lane, 0, 0]).collect()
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

/// The image instruction `name` of data VGPR `data` at address VGPR
/// `address` through the descriptor of entry `entry`: of dimension `dim`,
/// the channels `dmask` names, halves when `d16`, 16-bit addresses when
/// `a16`.
fn image(
    name: &str,
    [data, address, entry]: [u32; 3],
    [dim, dmask]: [u32; 2],
    (d16, a16): (bool, bool),
) -> [u32; 2] {
    let [head, tail] = mimg(name, data, address, DESCRIPTORS + 8 * entry, 0);
    [
        (head & !(0x7 << 3) & !(0xF << 8)) | (dim << 3) | (dmask << 8),
        tail | (u32::from(a16) << 30) | (u32::from(d16) << 31),
    ]
}

/// The words making a lane's x in VGPR 14 and y in VGPR 15 from its index
/// in its second dword.
fn coordinates() -> Vec<u32> {
    vec![
        vop2("v_and_b32", AT, int(SIDE - 1), LOADED + 1),
        vop2("v_lshrrev_b32", AT + 1, int(3), LOADED + 1),
    ]
}

/// Channel `channel` of texel (x, y) of layer `layer`: x + 8y + 64 layer
/// plus a quarter a channel.
fn channel(x: u32, y: u32, layer: u32, channel: u32) -> f32 {
    f32::from(u16::try_from(x + SIDE * y + SIDE * SIDE * layer).unwrap())
        + f32::from(u8::try_from(channel).unwrap()) * 0.25
}

/// The texels of `layers` layers of four-float texels, by `channel`.
fn texels(layers: u32) -> Vec<u8> {
    (0..layers)
        .flat_map(|layer| (0..SIDE).flat_map(move |y| (0..SIDE).map(move |x| (x, y, layer))))
        .flat_map(|(x, y, layer)| (0..4).map(move |index| channel(x, y, layer, index)))
        .flat_map(|value| value.to_bits().to_le_bytes())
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

/// Checks that every lane of a lane program running `body` through a
/// table of `entries`, the heap holding `views`, stores what `expected`
/// gives of its lane, VGPRs 6 to 13 and 18 to 21.
fn check(
    body: &[u32],
    entries: &[Entry],
    views: &[HeapView<'_>],
    expected: impl Fn(u32) -> [u32; 12],
) {
    let words = lane_program(body, &[STORED, STORED + 4, THIRD], None);
    let native = table_program(&words, entries, false);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes = lanes();
    for mut gpu in gpus() {
        let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes, 3), views);
        for (got, lane) in ran.iter().zip(0..) {
            assert_eq!(got.as_slice(), expected(lane).as_slice(), "lane {lane}");
        }
    }
}

/// A texture view of `layers` layers of [`texels`] at `slot`.
fn read_view(slot: u32, layers: u32, view: TextureView, texels: &[u8]) -> HeapView<'_> {
    HeapView {
        slot,
        writable: false,
        held: Held::Texture(TexelFormat::Rgba32Float, [SIDE, SIDE, layers], view, texels),
    }
}

/// Loads of a 2D texture: four channels, the first and third, four as
/// halves; and a size query of a 2D array.
#[test]
fn image_loads_and_sizes() {
    let flat = texels(1);
    let layered = texels(2);
    let views = [
        read_view(TABLE, 1, TextureView::Single, &flat),
        read_view(TABLE + 1, 2, TextureView::Array, &layered),
    ];
    let entries = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    let body = [
        loaded(2),
        coordinates(),
        vec![vop1("v_mov_b32", AT + 2, int(0))],
        image("image_load", [STORED, AT, 0], [FLAT, 0xF], (false, false)).to_vec(),
        image(
            "image_load",
            [STORED + 4, AT, 0],
            [FLAT, 0x5],
            (false, false),
        )
        .to_vec(),
        image(
            "image_load",
            [STORED + 6, AT, 0],
            [FLAT, 0xF],
            (true, false),
        )
        .to_vec(),
        image(
            "image_get_resinfo",
            [THIRD, AT + 2, 1],
            [ARRAY, 0xF],
            (false, false),
        )
        .to_vec(),
    ]
    .concat();
    check(&body, &entries, &views, |lane| {
        let (x, y) = (lane & 7, lane >> 3);
        let at = |index| channel(x, y, 0, index);
        [
            at(0).to_bits(),
            at(1).to_bits(),
            at(2).to_bits(),
            at(3).to_bits(),
            at(0).to_bits(),
            at(2).to_bits(),
            half(at(0)) | (half(at(1)) << 16),
            half(at(2)) | (half(at(3)) << 16),
            SIDE,
            SIDE,
            2,
            1,
        ]
    });
}

/// Loads of a 2D array at a lane's slice, of a 2D texture at 16-bit
/// coordinates, and of a 2D texture at level 0 given as an operand.
#[test]
fn image_loads_of_arrays_halves_and_levels() {
    let flat = texels(1);
    let layered = texels(2);
    let views = [
        read_view(TABLE, 1, TextureView::Single, &flat),
        read_view(TABLE + 1, 2, TextureView::Array, &layered),
    ];
    let entries = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    let body = [
        loaded(2),
        coordinates(),
        vec![
            vop1("v_mov_b32", AT + 2, int(0)),
            vop2("v_lshlrev_b32", PACKED, int(16), AT + 1),
            vop2("v_or_b32", PACKED, vgpr(PACKED), AT),
        ],
        image(
            "image_load_mip",
            [THIRD, AT, 0],
            [FLAT, 0xF],
            (false, false),
        )
        .to_vec(),
        image(
            "image_load",
            [STORED + 4, PACKED, 0],
            [FLAT, 0xF],
            (false, true),
        )
        .to_vec(),
        vec![vop2("v_and_b32", AT + 2, int(1), LOADED + 1)],
        image("image_load", [STORED, AT, 1], [ARRAY, 0xF], (false, false)).to_vec(),
    ]
    .concat();
    check(&body, &entries, &views, |lane| {
        let (x, y, slice) = (lane & 7, lane >> 3, lane & 1);
        let flat = |index| channel(x, y, 0, index).to_bits();
        let layer = |index| channel(x, y, slice, index).to_bits();
        [
            layer(0),
            layer(1),
            layer(2),
            layer(3),
            flat(0),
            flat(1),
            flat(2),
            flat(3),
            flat(0),
            flat(1),
            flat(2),
            flat(3),
        ]
    });
}

/// Channel `channel` of texel (x, y) of level `level` of the texture of
/// three levels: x + 8y + 64 level plus a quarter a channel.
fn leveled(x: u32, y: u32, level: u32, channel: u32) -> f32 {
    f32::from(u16::try_from(x + SIDE * y + SIDE * SIDE * level).unwrap())
        + f32::from(u8::try_from(channel).unwrap()) * 0.25
}

/// The texels of the three levels of an 8x8 texture of four floats, by
/// [`leveled`].
fn three_levels() -> Vec<Vec<u8>> {
    (0..3)
        .map(|level| {
            let side = SIDE >> level;
            (0..side)
                .flat_map(|y| (0..side).map(move |x| (x, y)))
                .flat_map(|(x, y)| (0..4).map(move |index| leveled(x, y, level, index)))
                .flat_map(|value| value.to_bits().to_le_bytes())
                .collect()
        })
        .collect()
}

/// A texture of three levels through one descriptor, as the console's
/// level chains read one: a load without a level reads the view's first
/// level, and a load at a level operand of 1 or 2 reads that level, each
/// lane at its texel shifted down by the level, never a neighbouring one.
#[test]
fn image_loads_reach_each_level() {
    let levels = three_levels();
    let views = [HeapView {
        slot: TABLE,
        writable: false,
        held: Held::Levels(
            TexelFormat::Rgba32Float,
            [SIDE, SIDE, 1],
            TextureView::Single,
            &levels,
        ),
    }];
    let entries = [(ResourceKind::Srv, 0, 0)];
    let shifted = |level: u32| {
        vec![
            vop2("v_lshrrev_b32", AT, int(level), AT),
            vop2("v_lshrrev_b32", AT + 1, int(level), AT + 1),
            vop1("v_mov_b32", AT + 2, int(level)),
        ]
    };
    let body = [
        loaded(1),
        coordinates(),
        image("image_load", [STORED, AT, 0], [FLAT, 0xF], (false, false)).to_vec(),
        coordinates(),
        shifted(1),
        image(
            "image_load_mip",
            [STORED + 4, AT, 0],
            [FLAT, 0xF],
            (false, false),
        )
        .to_vec(),
        coordinates(),
        shifted(2),
        image(
            "image_load_mip",
            [THIRD, AT, 0],
            [FLAT, 0xF],
            (false, false),
        )
        .to_vec(),
    ]
    .concat();
    check(&body, &entries, &views, |lane| {
        let (x, y) = (lane & 7, lane >> 3);
        let at = |level: u32, index: u32| leveled(x >> level, y >> level, level, index).to_bits();
        [
            at(0, 0),
            at(0, 1),
            at(0, 2),
            at(0, 3),
            at(1, 0),
            at(1, 1),
            at(1, 2),
            at(1, 3),
            at(2, 0),
            at(2, 1),
            at(2, 2),
            at(2, 3),
        ]
    });
}

/// Stores of four float channels and of four halves at a lane's texel of
/// a texture for writing, each read back.
#[test]
fn image_stores() {
    let blank = vec![0; 16 * 64];
    let views = [HeapView {
        slot: TABLE,
        writable: true,
        held: Held::Texture(
            TexelFormat::Rgba32Float,
            [SIDE, SIDE, 1],
            TextureView::Single,
            &blank,
        ),
    }];
    let entries = [(ResourceKind::Uav, 0, 0)];
    let body = [
        loaded(1),
        coordinates(),
        vec![
            vop1("v_cvt_f32_u32", STORED, vgpr(LOADED)),
            vop1("v_cvt_f32_u32", STORED + 1, vgpr(LOADED + 1)),
            vop1("v_mov_b32", STORED + 2, INLINE_ONE),
            vop1("v_mov_b32", STORED + 3, INLINE_HALF),
        ],
        image("image_store", [STORED, AT, 0], [FLAT, 0xF], (false, false)).to_vec(),
        image(
            "image_load",
            [STORED + 4, AT, 0],
            [FLAT, 0xF],
            (false, false),
        )
        .to_vec(),
        vec![
            vop2("v_add_nc_u32", AT + 1, int(4), AT + 1),
            vop1("v_mov_b32", THIRD, LITERAL),
            0x4100_3C00,
            vop1("v_mov_b32", THIRD + 1, LITERAL),
            0x3800_4400,
        ],
        image("image_store", [THIRD, AT, 0], [FLAT, 0xF], (true, false)).to_vec(),
        image("image_load", [THIRD, AT, 0], [FLAT, 0xF], (false, false)).to_vec(),
    ]
    .concat();
    check(&body, &entries, &views, |lane| {
        let first = f32::from(u16::try_from(lane * 5 + 1).unwrap()).to_bits();
        let second = f32::from(u16::try_from(lane).unwrap()).to_bits();
        let (one, half) = (1.0_f32.to_bits(), 0.5_f32.to_bits());
        [
            first,
            second,
            one,
            half,
            first,
            second,
            one,
            half,
            one,
            2.5_f32.to_bits(),
            4.0_f32.to_bits(),
            half,
        ]
    });
}

/// `access` returning the old value: with `glc`.
const fn returning([head, tail]: [u32; 2]) -> [u32; 2] {
    [head | (1 << 13), tail]
}

/// The words setting VGPRs 6 to 13 and 18 to 21 to `values`, in that
/// order, each an inline integer.
fn set(values: [u32; 12]) -> Vec<u32> {
    (STORED..STORED + 8)
        .chain(THIRD..THIRD + 4)
        .zip(values)
        .map(|(register, value)| vop1("v_mov_b32", register, int(value)))
        .collect()
}

/// A writable texture of one 32-bit integer a texel at slot [`TABLE`],
/// holding `texels`.
fn counters(texels: &[u8]) -> [HeapView<'_>; 1] {
    [HeapView {
        slot: TABLE,
        writable: true,
        held: Held::Texture(
            TexelFormat::R32Uint,
            [SIDE, SIDE, 1],
            TextureView::Single,
            texels,
        ),
    }]
}

/// Atomics on a lane's texel of a texture of one 32-bit integer, its
/// texel holding 100 plus its index, each returning the texel's old
/// value: a sum of the lane, a maximum of 1000, an or of 0 reading it, a
/// difference of 5, a compare-swap that swaps 995 for 7, one whose
/// comparand 1 misses, and an or of 0 reading the 7.
#[test]
fn image_atomics() {
    let texels: Vec<u8> = (0..SIDE * SIDE)
        .flat_map(|texel| (100 + texel).to_le_bytes())
        .collect();
    let entries = [(ResourceKind::Uav, 0, 0)];
    let atomic = |name: &str, data: u32, dmask: u32| {
        returning(image(name, [data, AT, 0], [FLAT, dmask], (false, false))).to_vec()
    };
    let body = [
        loaded(1),
        coordinates(),
        set([0, 0, 0, 5, 7, 0, 9, 1, 0, 0, 0, 0]),
        vec![
            vop1("v_mov_b32", STORED, vgpr(LOADED + 1)),
            vop1("v_mov_b32", STORED + 1, LITERAL),
            1000,
            vop1("v_mov_b32", STORED + 5, LITERAL),
            995,
        ],
        atomic("image_atomic_add", STORED, 1),
        atomic("image_atomic_umax", STORED + 1, 1),
        atomic("image_atomic_or", STORED + 2, 1),
        atomic("image_atomic_sub", STORED + 3, 1),
        atomic("image_atomic_cmpswap", STORED + 4, 3),
        atomic("image_atomic_cmpswap", STORED + 6, 3),
        atomic("image_atomic_or", THIRD, 1),
    ]
    .concat();
    check(&body, &entries, &counters(&texels), |lane| {
        [
            100 + lane,
            100 + 2 * lane,
            1000,
            1000,
            995,
            995,
            7,
            1,
            7,
            0,
            0,
            0,
        ]
    });
}

/// A counter: a lane adds 3 to its texel, sets it to 9 by a store of one
/// channel, a dword or a 16-bit constant, then adds 1, which returns 9,
/// and an or of 0 reads 10.
#[test]
fn counter_textures() {
    let blank = vec![0; 4 * 64];
    let entries = [(ResourceKind::Uav, 0, 0)];
    for d16 in [false, true] {
        let body = [
            loaded(1),
            coordinates(),
            set([3, 9, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            image(
                "image_atomic_add",
                [STORED, AT, 0],
                [FLAT, 1],
                (false, false),
            )
            .to_vec(),
            image("image_store", [STORED + 1, AT, 0], [FLAT, 1], (d16, false)).to_vec(),
            returning(image(
                "image_atomic_add",
                [STORED + 2, AT, 0],
                [FLAT, 1],
                (false, false),
            ))
            .to_vec(),
            returning(image(
                "image_atomic_or",
                [STORED + 3, AT, 0],
                [FLAT, 1],
                (false, false),
            ))
            .to_vec(),
        ]
        .concat();
        check(&body, &entries, &counters(&blank), |_| {
            [3, 9, 9, 10, 0, 0, 0, 0, 0, 0, 0, 0]
        });
    }
}

/// A 64-bit maximum and compare-swap on a texture of one 64-bit integer
/// take the validator.
#[test]
fn wide_image_atomics() {
    let entries = [(ResourceKind::Uav, 0, 0)];
    let body = [
        loaded(1),
        coordinates(),
        set([1, 2, 3, 4, 0, 0, 0, 0, 0, 0, 0, 0]),
        returning(image(
            "image_atomic_umax",
            [STORED, AT, 0],
            [FLAT, 3],
            (false, false),
        ))
        .to_vec(),
        returning(image(
            "image_atomic_cmpswap",
            [STORED, AT, 0],
            [FLAT, 15],
            (false, false),
        ))
        .to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    validated(&table_program(&words, &entries, false));
}

/// What images refuse, by reason: tfe, a store of some channels or to a
/// level, a load of a cube, image atomics of 16-bit data or a data mask
/// of neither width, a counter's 16-bit store of a value not constant,
/// and a counter's store of two channels.
#[test]
fn refuses_images_it_does_not_take() {
    let entries = [(ResourceKind::Uav, 0, 0)];
    let [head, tail] = image("image_load", [STORED, AT, 0], [FLAT, 0xF], (false, false));
    let cases = [
        ([head | (1 << 16), tail], "an image access with tfe or lwe"),
        (
            image("image_store", [STORED, AT, 0], [FLAT, 0x3], (false, false)),
            "an image store of some channels",
        ),
        (
            image(
                "image_store_mip",
                [STORED, AT, 0],
                [FLAT, 0xF],
                (false, false),
            ),
            "an image store to a mip level",
        ),
        (
            image("image_load", [STORED, AT, 0], [CUBE, 0xF], (false, false)),
            "an image dimension (cube loads or MSAA)",
        ),
        (
            image(
                "image_atomic_add",
                [STORED, AT, 0],
                [FLAT, 0x1],
                (true, false),
            ),
            "a 16-bit image atomic",
        ),
        (
            image(
                "image_atomic_add",
                [STORED, AT, 0],
                [FLAT, 0x2],
                (false, false),
            ),
            "an image atomic data mask",
        ),
    ];
    for (access, reason) in cases {
        let body = [loaded(1), coordinates(), access.to_vec()].concat();
        let words = lane_program(&body, &[STORED], None);
        let refusal = lowered(&table_program(&words, &entries, false), false).unwrap_err();
        assert_eq!(refusal.reason, reason);
    }
    let counted = image(
        "image_atomic_add",
        [STORED, AT, 0],
        [FLAT, 1],
        (false, false),
    );
    let cases = [
        (
            vop1("v_mov_b32", STORED + 1, vgpr(LOADED + 1)),
            (1, true),
            "a 16-bit image store of one channel",
        ),
        (
            vop1("v_mov_b32", STORED + 1, int(9)),
            (3, false),
            "an image store of some channels",
        ),
    ];
    for (value, (dmask, d16), reason) in cases {
        let body = [
            loaded(1),
            coordinates(),
            vec![value],
            counted.to_vec(),
            image(
                "image_store",
                [STORED + 1, AT, 0],
                [FLAT, dmask],
                (d16, false),
            )
            .to_vec(),
        ]
        .concat();
        let words = lane_program(&body, &[STORED], None);
        let refusal = lowered(&table_program(&words, &entries, false), false).unwrap_err();
        assert_eq!(refusal.reason, reason);
    }
}

/// A first-lane read, in a branch the lanes below 20 of each console wave
/// of 64 take, of a texel loaded at coordinates made of constants: every
/// lane present holds the same texel, so each takes its own and nothing is
/// named inexact, where it took the host wave's own first lane, named so.
#[test]
fn first_lane_of_a_texel_at_alike_coordinates_is_its_own() {
    use super::halves_tests::{EXEC_LOW, LANE, RESULTS, THREADS, host, words};
    use super::{LowerInput, lower};
    use crate::dxil::tests::signed;
    use crate::emit::console_signature::ConsoleSignatures;
    use crate::encode::{sopp, vopc};
    use crate::native::{Dispatch, StageIo};
    use crate::prepare::prepare;
    let inside = [
        vec![
            vop1("v_mov_b32", AT, int(0)),
            vop1("v_mov_b32", AT + 1, int(0)),
        ],
        image("image_load", [THIRD, AT, 0], [FLAT, 0x1], (false, false)).to_vec(),
        vec![
            sopp("s_waitcnt", 0x3F70),
            vop1("v_readfirstlane_b32", 40, vgpr(THIRD)),
            vop1("v_mov_b32", RESULTS, 40),
        ],
    ]
    .concat();
    let skip = i16::try_from(inside.len()).unwrap();
    let body = [
        loaded(1),
        vec![
            vop1("v_mov_b32", RESULTS, int(0)),
            vopc("v_cmp_gt_u32", int(20), LANE),
            sop1("s_and_saveexec_b64", 30, 106),
            sopp("s_cbranch_execz", skip),
        ],
        inside,
        vec![
            sop1("s_mov_b64", EXEC_LOW, 30),
            vop1("v_mov_b32", RESULTS + 1, int(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
    ]
    .concat();
    let mut native = table_program(&words(&body), &[(ResourceKind::Srv, 0, 0)], false);
    native.wave64 = true;
    native.io = StageIo::Compute(Dispatch {
        rsrc2: 7 << 1,
        threads: [THREADS, 1, 1],
    });
    let prepared = prepare(&native).unwrap();
    let made = lower(&LowerInput {
        program: 0,
        native: &native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host: host(),
        switches: LowerSwitches::default(),
        modes: super::options::LowerModes::default(),
    });
    let output = made.outcome.unwrap();
    assert_eq!(output.finished.inexact, [] as [&str; 0]);
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
}

/// The bits of infinity and of minus infinity.
const INFINITIES: [u32; 2] = [0x7F80_0000, 0xFF80_0000];

/// A word of light packed as R9G9B9E5, exponent 15 and blue's top four
/// bits set, whose bits read as a NaN, in two parts put together by an
/// integer or.
const PACKED_NAN: [u32; 2] = [0x7F85_0000, 0x0000_0100];

/// The words putting [`PACKED_NAN`] together in `register` with integer
/// moves and an or, as a program packs light.
fn packed_nan(register: u32) -> Vec<u32> {
    let [high, low] = PACKED_NAN;
    vec![
        vop1("v_mov_b32", register, LITERAL),
        high,
        vop2("v_or_b32", register, LITERAL, register),
        low,
    ]
}

/// Stores at a lane's texel of a four-float texture, read back: a NaN
/// from 0 times infinity, and infinity and minus infinity from 1 times
/// each, worked out by float products, beside a word of packed light whose
/// bits read as a NaN, put together by integer operations. Where the
/// switches scrub them the worked-out NaN and infinities land as 0 and the
/// packed word as it is; where they do not, all of them land as made.
#[test]
fn image_stores_scrub_worked_out_floats() {
    let blank = vec![0; 16 * 64];
    let views = [HeapView {
        slot: TABLE,
        writable: true,
        held: Held::Texture(
            TexelFormat::Rgba32Float,
            [SIDE, SIDE, 1],
            TextureView::Single,
            &blank,
        ),
    }];
    let entries = [(ResourceKind::Uav, 0, 0)];
    let [infinity, minus] = INFINITIES;
    let packed = PACKED_NAN[0] | PACKED_NAN[1];
    let body = [
        loaded(1),
        coordinates(),
        vec![
            vop1("v_mov_b32", STORED, LITERAL),
            infinity,
            vop2("v_mul_f32", STORED, int(0), STORED),
            vop1("v_mov_b32", STORED + 1, LITERAL),
            infinity,
            vop2("v_mul_f32", STORED + 1, INLINE_ONE, STORED + 1),
            vop1("v_mov_b32", STORED + 2, LITERAL),
            minus,
            vop2("v_mul_f32", STORED + 2, INLINE_ONE, STORED + 2),
        ],
        packed_nan(STORED + 3),
        image("image_store", [STORED, AT, 0], [FLAT, 0xF], (false, false)).to_vec(),
        image(
            "image_load",
            [STORED + 4, AT, 0],
            [FLAT, 0xF],
            (false, false),
        )
        .to_vec(),
        set_zero(&[STORED, THIRD, THIRD + 1, THIRD + 2, THIRD + 3]),
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4, THIRD], None);
    let native = table_program(&words, &entries, false);
    for scrub in [true, false] {
        let switches = LowerSwitches {
            nan_scrub: scrub,
            ..LowerSwitches::default()
        };
        let output = validated_with(&native, HostFacts::default(), switches);
        for mut gpu in gpus() {
            let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes(), 3), &views);
            for got in &ran {
                let stored = &got[4..8];
                if scrub {
                    assert_eq!(stored, [0, 0, 0, packed]);
                } else {
                    assert!(f32::from_bits(stored[0]).is_nan());
                    assert_eq!(stored[1..], [infinity, minus, packed]);
                }
            }
        }
    }
}

/// The words setting each of `registers` to 0.
fn set_zero(registers: &[u32]) -> Vec<u32> {
    registers
        .iter()
        .map(|&register| vop1("v_mov_b32", register, int(0)))
        .collect()
}

/// A word of packed light whose bits read as a NaN, put together by
/// integer operations and stored to all four channels of a lane's texel of
/// a texture of one 32-bit integer, as the game packs light, reads back as
/// it was, the switches scrubbing.
#[test]
fn packed_light_keeps_its_bits() {
    let blank = vec![0; 4 * 64];
    let entries = [(ResourceKind::Uav, 0, 0)];
    let packed = PACKED_NAN[0] | PACKED_NAN[1];
    let body = [
        loaded(1),
        coordinates(),
        packed_nan(STORED),
        vec![
            vop1("v_mov_b32", STORED + 1, vgpr(STORED)),
            vop1("v_mov_b32", STORED + 2, vgpr(STORED)),
            vop1("v_mov_b32", STORED + 3, vgpr(STORED)),
        ],
        image("image_store", [STORED, AT, 0], [FLAT, 0xF], (false, false)).to_vec(),
        image(
            "image_load",
            [STORED + 4, AT, 0],
            [FLAT, 0x1],
            (false, false),
        )
        .to_vec(),
        set_zero(&[
            STORED + 5,
            STORED + 6,
            STORED + 7,
            THIRD,
            THIRD + 1,
            THIRD + 2,
            THIRD + 3,
        ]),
    ]
    .concat();
    check(&body, &entries, &counters(&blank), |_| {
        [packed, packed, packed, packed, packed, 0, 0, 0, 0, 0, 0, 0]
    });
}
