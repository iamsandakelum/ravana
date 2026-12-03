//! The image tests, on WARP and on the card, lowered tidied and untidied,
//! the host's heap holding textures at the slots a descriptor table names.
//! Every lane must store what image loads read of a 2D texture and of a 2D
//! array at its texel: four channels, the channels a data mask names, four
//! channels as halves, at 16-bit coordinates and at a given level; what a
//! size query gives; and what stores of four channels wrote, floats and
//! halves widened, read back. What is refused gives its reason.

use ravana_d3d::{TexelFormat, TextureView};

use super::card::{
    Entry, HeapView, Held, LANES, LOADED, STORED, gpus, lane_program, lanes_ran_in_heap, lowered,
    table_program, validated_with,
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

/// What images refuse, by reason: tfe, a store of some channels or to a
/// level, a load of a cube, and an instruction not taken yet by its name.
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
                (false, false),
            ),
            "image_atomic_add",
        ),
    ];
    for (access, reason) in cases {
        let body = [loaded(1), coordinates(), access.to_vec()].concat();
        let words = lane_program(&body, &[STORED], None);
        let refusal = lowered(&table_program(&words, &entries, false), false).unwrap_err();
        assert_eq!(refusal.reason, reason);
    }
}
