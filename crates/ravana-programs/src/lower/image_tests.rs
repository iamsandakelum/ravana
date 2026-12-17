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
//! lands as it is. A store of floats to a texture of 16-bit floats rounds
//! them toward zero and holds those past the largest half at it, as the
//! console's halves do. What is refused gives its reason.

use ravana_d3d::{TexelFormat, TextureView};

use super::card::{
    Entry, HeapView, Held, LANES, LOADED, STORED, gpus, guard_channels, guarded_as_made,
    kept_as_made, kept_channels, lane_program, lanes_ran_in_heap, lowered, table_program,
    validated, validated_with,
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

/// Stores at a lane's texel of a four-float texture, read back: an
/// infinity joined with a NaN made in a branch the even lanes take, a
/// choice of the two by lane, a choice of the NaN and the integer -1, and
/// a word of packed light. Where the switches scrub them the joined and the
/// chosen floats land as 0, the -1, the NaN chosen beside it and the packed
/// word as made; where they do not, all land as made.
#[test]
fn image_stores_scrub_joined_and_chosen_floats() {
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
    let packed = PACKED_NAN[0] | PACKED_NAN[1];
    let body = [
        loaded(1),
        coordinates(),
        guard_channels(STORED, THIRD, LOADED + 1, PACKED_NAN),
        image("image_store", [STORED, AT, 0], [FLAT, 0xF], (false, false)).to_vec(),
        image(
            "image_load",
            [STORED + 4, AT, 0],
            [FLAT, 0xF],
            (false, false),
        )
        .to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED + 4], None);
    let native = table_program(&words, &entries, false);
    for scrub in [true, false] {
        let switches = LowerSwitches {
            nan_scrub: scrub,
            ..LowerSwitches::default()
        };
        let output = validated_with(&native, HostFacts::default(), switches);
        for mut gpu in gpus() {
            let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes(), 1), &views);
            for (got, lane) in ran.iter().zip(0..) {
                assert!(
                    guarded_as_made(got, lane, scrub, packed),
                    "lane {lane}, scrubbing {scrub}: {got:08x?}"
                );
            }
        }
    }
}

/// Stores at a lane's texel of a four-float texture, read back, of what
/// writes under the `EXEC` of the even lanes leave with no branch round
/// them: a NaN worked out over the integer -1, over an infinity, and moved
/// over -1, and a word of packed light. The lanes such a write skips keep
/// the old word, so -1 stays beside the NaN, scrubbing or not, and only the
/// NaN over the infinity, all float work, lands as 0 where the switches
/// scrub.
#[test]
fn image_stores_keep_what_masked_writes_leave() {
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
    let packed = PACKED_NAN[0] | PACKED_NAN[1];
    let body = [
        loaded(1),
        coordinates(),
        kept_channels(STORED, THIRD, LOADED + 1, PACKED_NAN),
        image("image_store", [STORED, AT, 0], [FLAT, 0xF], (false, false)).to_vec(),
        image(
            "image_load",
            [STORED + 4, AT, 0],
            [FLAT, 0xF],
            (false, false),
        )
        .to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED + 4], None);
    let native = table_program(&words, &entries, false);
    for scrub in [true, false] {
        let switches = LowerSwitches {
            nan_scrub: scrub,
            ..LowerSwitches::default()
        };
        let output = validated_with(&native, HostFacts::default(), switches);
        for mut gpu in gpus() {
            let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes(), 1), &views);
            for (got, lane) in ran.iter().zip(0..) {
                assert!(
                    kept_as_made(got, lane, scrub, packed),
                    "lane {lane}, scrubbing {scrub}: {got:08x?}"
                );
            }
        }
    }
}

/// Stores of halves at a lane's texel of a texture of 16-bit floats, read
/// back: an infinity and a NaN a float conversion packs from worked-out
/// floats, and the same halves as an integer constant. Where the switches
/// scrub them the converted halves land as 0 and the constant's as they
/// are; where they do not, all four land as made.
#[test]
fn half_image_stores_scrub_float_halves() {
    let blank = vec![0; 8 * 64];
    let views = [HeapView {
        slot: TABLE,
        writable: true,
        held: Held::Texture(
            TexelFormat::Rgba16Float,
            [SIDE, SIDE, 1],
            TextureView::Single,
            &blank,
        ),
    }];
    let entries = [(ResourceKind::Uav, 0, 0)];
    let [infinity, _] = INFINITIES;
    let body = [
        loaded(1),
        coordinates(),
        vec![
            vop1("v_mov_b32", THIRD, LITERAL),
            infinity,
            vop2("v_mul_f32", THIRD + 1, INLINE_ONE, THIRD),
            vop2("v_mul_f32", THIRD + 2, int(0), THIRD),
            vop2("v_cvt_pkrtz_f16_f32", STORED, vgpr(THIRD + 1), THIRD + 2),
            vop1("v_mov_b32", STORED + 1, LITERAL),
            0x7E00_7C00,
        ],
        image("image_store", [STORED, AT, 0], [FLAT, 0xF], (true, false)).to_vec(),
        image(
            "image_load",
            [STORED + 4, AT, 0],
            [FLAT, 0xF],
            (false, false),
        )
        .to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED + 4], None);
    let native = table_program(&words, &entries, false);
    for scrub in [true, false] {
        let switches = LowerSwitches {
            nan_scrub: scrub,
            ..LowerSwitches::default()
        };
        let output = validated_with(&native, HostFacts::default(), switches);
        for mut gpu in gpus() {
            let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes(), 1), &views);
            for got in &ran {
                let nan = |dword: u32| f32::from_bits(dword).is_nan();
                let converted = if scrub {
                    got[0] == 0 && got[1] == 0
                } else {
                    got[0] == infinity && nan(got[1])
                };
                assert!(
                    converted && got[2] == infinity && nan(got[3]),
                    "scrubbing {scrub}: {got:08x?}"
                );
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

/// A float format narrower than 32 bits that a typed store may write: its
/// exponent and mantissa bits, and whether it has a sign bit.
#[derive(Debug, Clone, Copy)]
struct Narrow {
    /// The exponent's bits.
    exponent: u32,
    /// The mantissa's bits.
    mantissa: u32,
    /// Whether it has a sign bit.
    signed: bool,
}

/// A 16-bit float (D3D11.3 functional spec 3.1.5).
const HALF_FLOAT: Narrow = Narrow {
    exponent: 5,
    mantissa: 10,
    signed: true,
};

/// An 11-bit float (D3D11.3 functional spec 3.1.6).
const ELEVEN_FLOAT: Narrow = Narrow {
    exponent: 5,
    mantissa: 6,
    signed: false,
};

/// A 10-bit float (D3D11.3 functional spec 3.1.6).
const TEN_FLOAT: Narrow = Narrow {
    exponent: 5,
    mantissa: 5,
    signed: false,
};

impl Narrow {
    /// The bits D3D's conversion from a 32-bit float gives `x` (D3D11.3
    /// functional spec 3.2.2): rounded toward zero, the largest finite value
    /// of its sign past the range, a NaN and an infinity kept, denormals
    /// kept, the sign kept where the format has one and anything below zero
    /// 0 where it has none.
    fn narrowed(self, x: f32) -> u32 {
        let bits = x.to_bits();
        let negative = bits >> 31 == 1;
        let infinity = ((1 << self.exponent) - 1) << self.mantissa;
        if x.is_nan() {
            return infinity | (1 << (self.mantissa - 1));
        }
        if negative && !self.signed {
            return 0;
        }
        let sign = if negative {
            1 << (self.exponent + self.mantissa)
        } else {
            0
        };
        if x.is_infinite() {
            return sign | infinity;
        }
        let field = (bits >> 23) & 0xFF;
        if field == 0 {
            return sign;
        }
        let excess = (1 << (self.exponent - 1)) - 1;
        let exponent = i32::try_from(field).unwrap() - 127;
        let significand = (1 << 23) | (bits & 0x7F_FFFF);
        if exponent > excess {
            return sign | (infinity - 1);
        }
        if exponent >= 1 - excess {
            let biased = u32::try_from(exponent + excess).unwrap();
            let kept = (significand >> (23 - self.mantissa)) & ((1 << self.mantissa) - 1);
            return sign | (biased << self.mantissa) | kept;
        }
        let shift = (1 - excess - i32::try_from(self.mantissa).unwrap()) - (exponent - 23);
        if shift >= 32 {
            return sign;
        }
        sign | (significand >> shift)
    }

    /// The bits round to nearest, ties to even, with infinity past the
    /// range, give `x`: the IEEE rule, to tell which way the card goes.
    fn nearest(self, x: f32) -> u32 {
        let down = self.narrowed(x);
        if x.is_nan() || x.is_infinite() || (x.to_bits() >> 31 == 1 && !self.signed) {
            return down;
        }
        let magnitude = f64::from(x.abs());
        let low = f64::from(self.widened(down)).abs();
        let up = (down & !(1 << (self.exponent + self.mantissa))) + 1;
        let high = f64::from(self.widened(up));
        let sign = down & (1 << (self.exponent + self.mantissa));
        let infinity = ((1 << self.exponent) - 1) << self.mantissa;
        if (down & !sign) == infinity - 1 && magnitude > low {
            let largest = f64::from(self.widened(infinity - 1));
            let step = largest - f64::from(self.widened(infinity - 2));
            return if magnitude >= largest + step / 2.0 {
                sign | infinity
            } else {
                down
            };
        }
        if magnitude - low > high - magnitude
            || ((magnitude - low).to_bits() == (high - magnitude).to_bits() && down & 1 == 1)
        {
            sign | up
        } else {
            down
        }
    }

    /// The 32-bit float the bits `narrow` of this format hold, exactly.
    fn widened(self, narrow: u32) -> f32 {
        let mantissa = narrow & ((1 << self.mantissa) - 1);
        let field = (narrow >> self.mantissa) & ((1 << self.exponent) - 1);
        let negative = self.signed && narrow >> (self.exponent + self.mantissa) & 1 == 1;
        let excess = (1 << (self.exponent - 1)) - 1;
        let magnitude = if field == (1 << self.exponent) - 1 {
            if mantissa == 0 {
                f32::INFINITY
            } else {
                f32::NAN
            }
        } else if field == 0 {
            f32::from(u16::try_from(mantissa).unwrap())
                * 2.0_f32.powi(1 - excess - i32::try_from(self.mantissa).unwrap())
        } else {
            (1.0 + f32::from(u16::try_from(mantissa).unwrap())
                / f32::from(u16::try_from(1 << self.mantissa).unwrap()))
                * 2.0_f32.powi(i32::try_from(field).unwrap() - excess)
        };
        if negative { -magnitude } else { magnitude }
    }
}

/// The floats the typed stores are held to: around each format's largest
/// value and past it, ties and near-ties between two values of each, the
/// formats' denormals, a NaN, the infinities, zeros and negatives; then
/// numbers of every size.
fn narrowing_values() -> Vec<f32> {
    let power = |exponent: i32| 2.0_f32.powi(exponent);
    let mut values = vec![
        65504.0,
        65519.996,
        65520.0,
        65535.996,
        65536.0,
        1e5,
        3.4e38,
        f32::MAX,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NAN,
        f32::from_bits(0xFFC0_0000),
        -65520.0,
        -1e5,
        -0.0,
        0.0,
        1.0,
        1.0 + power(-11),
        1.0 + 3.0 * power(-11),
        1.0 + power(-11) + power(-23),
        1.0 - power(-12),
        2049.0,
        2051.0,
        power(-15),
        power(-24),
        power(-25),
        1.5 * power(-24),
        power(-26),
        f32::from_bits(1),
        -power(-25),
        -1.5 * power(-24),
        6.1e-5,
        65024.0,
        65023.0,
        65280.0,
        64512.0,
        64000.0,
        1.0 + power(-7),
        1.0 + 3.0 * power(-7),
        1.0 + power(-6),
        1.0 + 3.0 * power(-6),
        power(-20),
        power(-19),
        power(-21),
        1.5 * power(-20),
        1.5 * power(-19),
        -1.0,
        -1e-30,
    ];
    let mut seed: u32 = 0x1234_5678;
    while values.len() < 4 * LANES as usize {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let exponent = (seed >> 24) % 48;
        let bits = ((exponent + 127 - 30) << 23) | (seed & 0x7F_FFFF) | (seed & 0x8000_0000);
        values.push(f32::from_bits(bits));
    }
    values
}

/// What each lane of [`narrowing_values`] stores to a texture of `format`,
/// whose channels are `channels`, reads back: the store's four floats, and
/// for each channel whether D3D's conversion and the nearest rounding give
/// what was read; the lanes where the read departs from D3D's rule, named.
fn narrowing_departures(
    format: TexelFormat,
    channels: [Option<Narrow>; 4],
    d16: bool,
) -> Vec<String> {
    let values = narrowing_values();
    let lanes: Vec<[u32; 4]> = values
        .chunks(4)
        .map(|four| {
            let dwords = four.iter().map(|value| value.to_bits());
            let mut lane = [0; 4];
            for (place, dword) in lane.iter_mut().zip(dwords) {
                *place = dword;
            }
            if d16 {
                let halves = lane.map(|dword| HALF_FLOAT.narrowed(f32::from_bits(dword)));
                [
                    halves[0] | (halves[1] << 16),
                    halves[2] | (halves[3] << 16),
                    0,
                    0,
                ]
            } else {
                lane
            }
        })
        .collect();
    let blank = vec![0; usize::try_from(format.bytes() * SIDE * SIDE).unwrap()];
    let views = [HeapView {
        slot: TABLE,
        writable: true,
        held: Held::Texture(format, [SIDE, SIDE, 1], TextureView::Single, &blank),
    }];
    let entries = [(ResourceKind::Uav, 0, 0)];
    let body = [
        loaded(1),
        vec![
            vop2("v_and_b32", AT, int(SIDE - 1), 0),
            vop2("v_lshrrev_b32", AT + 1, int(3), 0),
        ],
        image("image_store", [LOADED, AT, 0], [FLAT, 0xF], (d16, false)).to_vec(),
        image("image_load", [STORED, AT, 0], [FLAT, 0xF], (false, false)).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &entries, false);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let mut departures = Vec::new();
    for mut gpu in gpus() {
        let vendor = gpu.vendor().ok();
        let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes, 1), &views);
        for (lane, got) in ran.iter().enumerate() {
            for (channel, (&read, narrow)) in got.iter().zip(channels).enumerate() {
                let value = values[4 * lane + channel];
                let read_float = f32::from_bits(read);
                let Some(narrow) = narrow else {
                    let absent = if channel == 3 { 1.0_f32 } else { 0.0 };
                    if read != absent.to_bits() {
                        departures.push(format!("{vendor:?} {format:?} lane {lane} channel {channel}: absent read {read:08x}"));
                    }
                    continue;
                };
                let source = if d16 {
                    HALF_FLOAT.widened(HALF_FLOAT.narrowed(value))
                } else {
                    value
                };
                let rule = narrow.widened(narrow.narrowed(source));
                let near = narrow.widened(narrow.nearest(source));
                let same =
                    |want: f32| want.to_bits() == read || (want.is_nan() && read_float.is_nan());
                if !same(rule) {
                    departures.push(format!(
                        "{vendor:?} {format:?}{} lane {lane} channel {channel}: {:08x} ({value:e}) read {read:08x} ({read_float:e}), D3D {:08x}, nearest {:08x}{}",
                        if d16 { " d16" } else { "" },
                        value.to_bits(),
                        rule.to_bits(),
                        near.to_bits(),
                        if same(near) { " = nearest" } else { "" }
                    ));
                }
            }
        }
    }
    departures
}

/// D3D11.3 functional spec 3.2.2, 3.1.5 and 3.1.6: typed stores of 32-bit
/// floats to 16-bit float textures of one, two and four channels and to an
/// 11/10-bit float one, and of halves to a 16-bit one, read back, give D3D's
/// conversion, which the console meets as a D3D12 device: rounded toward
/// zero, the largest finite value of the sign past the range and never an
/// infinity, a NaN and an infinity kept, denormals kept, and below zero 0
/// where the format has no sign; the host's own conversion gives it on
/// every card, so the translation stores the floats as they are. Each lane
/// departing is named.
#[test]
fn typed_stores_narrow_as_d3d_converts() {
    let formats = [
        (TexelFormat::R16Float, [Some(HALF_FLOAT), None, None, None]),
        (
            TexelFormat::Rg16Float,
            [Some(HALF_FLOAT), Some(HALF_FLOAT), None, None],
        ),
        (TexelFormat::Rgba16Float, [Some(HALF_FLOAT); 4]),
        (
            TexelFormat::R11g11b10Float,
            [
                Some(ELEVEN_FLOAT),
                Some(ELEVEN_FLOAT),
                Some(TEN_FLOAT),
                None,
            ],
        ),
    ];
    let mut departures = Vec::new();
    for (format, channels) in formats {
        departures.extend(narrowing_departures(format, channels, false));
    }
    departures.extend(narrowing_departures(
        TexelFormat::Rgba16Float,
        [Some(HALF_FLOAT); 4],
        true,
    ));
    assert!(departures.is_empty(), "{}", departures.join("\n"));
}

/// Floats past the largest half and between two halves, as their bits:
/// 70000 and -70000; 1 and three quarters of a half's step, which rounding
/// toward zero takes to 1 and rounding to nearest to the next half; and
/// 65520, which rounding to nearest takes to infinity.
const PAST_HALVES: [u32; 4] = [0x4788_B800, 0xC788_B800, 0x3F80_1800, 0x477F_F000];

/// What a texture of 16-bit floats holds of [`PAST_HALVES`], read back as
/// floats: 65504, -65504, 1 and 65504.
const HELD_HALVES: [u32; 4] = [0x477F_E000, 0xC77F_E000, 0x3F80_0000, 0x477F_E000];

/// Stores of four 32-bit floats at a lane's texel of a texture of 16-bit
/// floats, read back, on WARP and the card: the store's own conversion
/// rounds toward zero, as the console's halves do, and holds a value past
/// the largest half at it, never making it infinite, so 70000 and -70000
/// land as 65504 and -65504, 65520 as 65504, and 1 and three quarters of a
/// half's step as 1.
#[test]
fn half_image_stores_hold_values_past_the_largest() {
    let blank = vec![0; 8 * 64];
    let views = [HeapView {
        slot: TABLE,
        writable: true,
        held: Held::Texture(
            TexelFormat::Rgba16Float,
            [SIDE, SIDE, 1],
            TextureView::Single,
            &blank,
        ),
    }];
    let entries = [(ResourceKind::Uav, 0, 0)];
    let moved = (THIRD..)
        .zip(PAST_HALVES)
        .flat_map(|(register, value)| [vop1("v_mov_b32", register, LITERAL), value]);
    let body = [
        loaded(1),
        coordinates(),
        moved.collect(),
        image("image_store", [THIRD, AT, 0], [FLAT, 0xF], (false, false)).to_vec(),
        image(
            "image_load",
            [STORED + 4, AT, 0],
            [FLAT, 0xF],
            (false, false),
        )
        .to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED + 4], None);
    let native = table_program(&words, &entries, false);
    let switches = LowerSwitches {
        nan_scrub: false,
        ..LowerSwitches::default()
    };
    let output = validated_with(&native, HostFacts::default(), switches);
    for mut gpu in gpus() {
        let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes(), 1), &views);
        for (got, lane) in ran.iter().zip(0..) {
            assert_eq!(got.as_slice(), HELD_HALVES.as_slice(), "lane {lane}");
        }
    }
}
