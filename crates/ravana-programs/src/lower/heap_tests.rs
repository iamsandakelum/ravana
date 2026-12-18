//! The tests of buffers reached through a descriptor table, on WARP and on
//! the card, lowered tidied and untidied, the host's heap holding the
//! views at the indices the table gives. Every lane must store what typed
//! loads of one to four channels read, of floats and of halves widened, at
//! the element its index gives; what a typed store of four channels wrote,
//! read back through the view for writing; what raw loads read of an entry
//! of elements, the index counted in their stride, and raw stores wrote;
//! and what scalar and buffer loads read of a constant buffer's rows, at
//! constant and computed bytes. A view picked from the heap is read by
//! index in the stride the host's table gives its slot, and 16-bit typed
//! loads and stores move halves two a dword. A `glc` load through a table
//! entry for writing makes that entry's view globally coherent. A scalar
//! load of eight dwords at a computed byte through a picked descriptor
//! reads the same with wide loads and with constant rows. What a
//! translation reads of its tables is noted where it is collected. Read
//! through lists, a table's entry is the heap slot its list's word names;
//! with lists by address a constant buffer a table holds is read as a root
//! constant view, alike, the entry named to the host, but for one also read
//! through a format; a buffer read raw keeps its view.

use ravana_d3d::{BufferView, TexelFormat};

use super::card::{
    DESCRIPTOR, Entry, Extra, HeapView, Held, LANES, LOADED, STORED, TABLE_SLOT, TABLE_WORD,
    UAV_VIEW, gpus, guard_channels, guarded_as_made, lane_program, lanes_ran_in_heap,
    lanes_ran_keeping, lanes_ran_listed, lanes_ran_rooted, lanes_ran_with_strides, lowered,
    table_program, validated_as, validated_in, validated_with, viewing,
};
use super::options::{HostFacts, LayerForms, LowerModes, LowerSwitches};
use super::reads::{IndexSource, PickedIndex, TableRead, ViewNeed, collected};
use super::word_views::word_view;
use crate::emit::binding::{HostWord, LISTS_SLOT, TABLE_CBVS, WordKind};
use crate::emit::switches::lower_switches;
use crate::encode::{LITERAL, int, mubuf, smem, smem_offset, sop1, sop2, sopp, vgpr, vop1, vop2};
use crate::native::ResourceKind;

/// The heap slot the table starts at.
const TABLE: u32 = 2;

/// The user data a program is given: the table's start in the heap, in
/// bytes of console descriptors, at user dword 6.
const USER_DATA: [u32; 8] = [0, 0, 0, 0, 0, 0, TABLE * 32, 0];

/// The SGPRs the table's address is built in.
const ADDRESS: u32 = 12;

/// The first SGPR the table's descriptors are loaded into, four each.
const LOADED_DESCRIPTORS: u32 = 16;

/// The VGPR a lane's index or byte is made in, past the VGPRs stored.
const INDEX: u32 = 14;

/// The bit of a buffer instruction that takes an index from its first
/// address VGPR.
const IDXEN: u32 = 1 << 13;

/// The bit of a buffer instruction that takes an offset from an address
/// VGPR.
const OFFEN: u32 = 1 << 12;

/// The lanes' dwords: an index, the lane, and 0.
fn lanes() -> Vec<[u32; 4]> {
    (0..LANES).map(|lane| [lane * 5 + 1, lane, 0, 0]).collect()
}

/// The words loading descriptors `count` entries of the table into s16 on,
/// four SGPRs each.
fn loaded(count: u32) -> Vec<u32> {
    let mut words = vec![
        sop1("s_mov_b32", ADDRESS, 6),
        sop1("s_mov_b32", ADDRESS + 1, int(0)),
    ];
    for entry in 0..count {
        words.extend(smem(
            "s_load_dwordx4",
            LOADED_DESCRIPTORS + 4 * entry,
            ADDRESS,
            32 * entry,
        ));
    }
    words
}

/// The buffer access `name` of VGPR `data` through the descriptor of
/// entry `entry`, its index in VGPR `index`.
fn indexed(name: &str, data: u32, index: u32, entry: u32) -> [u32; 2] {
    let [head, tail] = mubuf(name, data, index, LOADED_DESCRIPTORS + 4 * entry, int(0), 0);
    [(head & !OFFEN) | IDXEN, tail]
}

/// The buffer access `name` of VGPR `data` through the descriptor of
/// entry `entry`, at the immediate offset `offset` and the bytes VGPR
/// `at` holds when there is one.
fn at_byte(name: &str, data: u32, at: Option<u32>, entry: u32, offset: u32) -> [u32; 2] {
    let [head, tail] = mubuf(
        name,
        data,
        at.unwrap_or(0),
        LOADED_DESCRIPTORS + 4 * entry,
        int(0),
        offset,
    );
    match at {
        Some(_) => [head, tail],
        None => [head & !OFFEN, tail],
    }
}

/// Checks that every lane of a lane program running `body` through a
/// table of `entries`, the host's heap holding `views`, stores what
/// `expected` gives of its dwords, VGPRs 6 to 13.
fn check(
    body: &[u32],
    entries: &[Entry],
    views: &[HeapView<'_>],
    expected: impl Fn([u32; 4]) -> [u32; 8],
) {
    let words = lane_program(body, &[STORED, STORED + 4], None);
    let native = table_program(&words, entries, false);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes = lanes();
    for mut gpu in gpus() {
        let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes, 2), views);
        for (got, &lane) in ran.iter().zip(&lanes) {
            assert_eq!(got.as_slice(), expected(lane).as_slice(), "lane {lane:x?}");
        }
    }
}

/// The dwords of `count` elements of four floats: element e holds e, e +
/// 0.25, e + 0.5 and e + 0.75.
fn float_elements(count: u32) -> Vec<u32> {
    (0..count * 4)
        .map(|dword| {
            let element = f32::from(u16::try_from(dword / 4).unwrap());
            let quarter = f32::from(u16::try_from(dword % 4).unwrap()) * 0.25;
            (element + quarter).to_bits()
        })
        .collect()
}

/// The dwords of `count` elements of four halves: element e's channel c
/// holds the half e + c / 4.
fn half_elements(count: u32) -> Vec<u32> {
    let half = |element: u32, channel: u32| half_of(4 * element + channel);
    (0..count)
        .flat_map(|element| {
            [
                half(element, 0) | (half(element, 1) << 16),
                half(element, 2) | (half(element, 3) << 16),
            ]
        })
        .collect()
}

/// The bits of the half `quarters` / 4, below 512.
fn half_of(quarters: u32) -> u32 {
    if quarters == 0 {
        return 0;
    }
    let top = quarters.ilog2();
    ((top + 13) << 10) | ((quarters << (10 - top)) & 0x3FF)
}

/// The float a half's bits widen to.
fn widened(half: u32) -> u32 {
    let exponent = (half >> 10) & 0x1F;
    let mantissa = half & 0x3FF;
    if exponent == 0 && mantissa == 0 {
        return 0;
    }
    ((exponent + 112) << 23) | (mantissa << 13)
}

/// Typed loads of four channels of floats and one of halves widened, at
/// the element a lane's index picks, and a typed store of four channels
/// at the lane's element of a view for writing, read back two channels at
/// a time.
#[test]
fn typed_loads_and_stores_through_a_table() {
    let floats = float_elements(32);
    let halves = half_elements(32);
    let written = vec![0; 128];
    let views = [
        HeapView {
            slot: TABLE,
            writable: false,
            held: Held::Buffer(BufferView::Typed(TexelFormat::Rgba32Float), &floats),
        },
        HeapView {
            slot: TABLE + 1,
            writable: true,
            held: Held::Buffer(BufferView::Typed(TexelFormat::Rgba32Float), &written),
        },
        HeapView {
            slot: TABLE + 2,
            writable: false,
            held: Held::Buffer(BufferView::Typed(TexelFormat::Rgba16Float), &halves),
        },
    ];
    let entries = [
        (ResourceKind::Srv, 0, 0),
        (ResourceKind::Uav, 8, 0),
        (ResourceKind::Srv, 16, 0),
    ];
    let body = [
        loaded(3),
        vec![vop2("v_and_b32", INDEX, int(31), LOADED)],
        indexed("buffer_load_format_xyzw", STORED, INDEX, 0).to_vec(),
        indexed("buffer_store_format_xyzw", STORED, LOADED + 1, 1).to_vec(),
        indexed("buffer_load_format_xy", STORED + 5, LOADED + 1, 1).to_vec(),
        indexed("buffer_load_format_x", STORED + 7, INDEX, 2).to_vec(),
        vec![vop1("v_mov_b32", STORED + 4, vgpr(INDEX))],
    ]
    .concat();
    check(&body, &entries, &views, |[first, _, _, _]| {
        let element = usize::try_from(first & 31).unwrap();
        let channels = &floats[4 * element..4 * element + 4];
        let half = halves[2 * element] & 0xFFFF;
        [
            channels[0],
            channels[1],
            channels[2],
            channels[3],
            first & 31,
            channels[0],
            channels[1],
            widened(half),
        ]
    });
}

/// The short key of the cascade shadows' tile classifier, whose flag
/// words lie in a view of one unsigned 32-bit channel.
const CLASSIFIER: u64 = 0x9991_E29F_EAA2_6E3E;

/// The table dword the one-word view test's view lies at, the one the
/// shadow tile classifier's lies at.
const WORD_DWORD: u32 = 480;

/// The words the one-word view test stores, one a lane: small numbers
/// whose bits read as subnormal floats, NaNs quiet and signalling with
/// payloads, infinities, signed zeros and other patterns.
const WORDS: [u32; 32] = [
    0,
    1,
    5,
    0xFF,
    0x007F_FFFF,
    0x8000_0000,
    0x8000_0001,
    0x7F80_0000,
    0xFF80_0000,
    0x7FC0_0000,
    0x7FC0_0001,
    0x7F80_0001,
    0x7FA0_0000,
    0xFFC0_0000,
    0xFFFF_FFFF,
    0xFFFF_0000,
    0x0000_FFFF,
    0x0040_0000,
    0x3F80_0000,
    0x4000_0000,
    0xDEAD_BEEF,
    0x1234_5678,
    0x0F0F_0F0F,
    0xF0F0_F0F0,
    0x7FFF_FFFF,
    0x0080_0000,
    0x00FF_FFFF,
    0x7F7F_FFFF,
    0xFF7F_FFFF,
    0x8000_FFFF,
    0x0001_0000,
    0x7F81_2345,
];

/// The words of the one-word view test, its view through the table in
/// user dword 6 at dword 480: the table's address, its descriptor, the
/// lane's index, a typed store of four channels of the lane's first
/// dwords, and loads of four channels and of one.
fn word_view_body() -> Vec<u32> {
    [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        smem(
            "s_load_dwordx4",
            LOADED_DESCRIPTORS,
            ADDRESS,
            4 * WORD_DWORD,
        )
        .to_vec(),
        vec![vop2("v_and_b32", INDEX, int(31), LOADED + 1)],
        indexed("buffer_store_format_xyzw", LOADED, INDEX, 0).to_vec(),
        indexed("buffer_load_format_xyzw", STORED, INDEX, 0).to_vec(),
        indexed("buffer_load_format_x", STORED + 4, INDEX, 0).to_vec(),
        vec![
            vop1("v_mov_b32", STORED + 5, vgpr(INDEX)),
            vop1("v_mov_b32", STORED + 6, int(0)),
            vop1("v_mov_b32", STORED + 7, int(0)),
        ],
    ]
    .concat()
}

/// A typed store of four channels and loads of four and of one through a
/// view of one unsigned 32-bit channel at dword 480 of a table, the
/// lowering told the view's place: each lane's word comes back bit for
/// bit, NaNs and subnormals included, and the channels past the first as
/// the format gives them, 0, 0 and 1. The shadow tile classifier's view
/// lies at that dword of the table in user data 4, so do the tile count's
/// and the tiled renderer's while their switch is on, and no other
/// program's is taken so.
#[test]
fn word_views_pass_words_bit_for_bit() {
    for more in [false, true] {
        assert_eq!(word_view(CLASSIFIER, more), Some((4, WORD_DWORD)));
        assert_eq!(word_view(0x3C19_6D81_ECA7_FF15, more), None);
    }
    for counted in [0xEAE3_498E_6553_AFA8, 0x191E_CAED_66EE_A3B1] {
        assert_eq!(word_view(counted, true), Some((4, WORD_DWORD)));
        assert_eq!(word_view(counted, false), None);
    }
    let written = vec![0; 32];
    let views = [HeapView {
        slot: TABLE + WORD_DWORD / 8,
        writable: true,
        held: Held::Buffer(BufferView::Typed(TexelFormat::R32Uint), &written),
    }];
    let words = lane_program(&word_view_body(), &[STORED, STORED + 4], None);
    let native = table_program(&words, &[(ResourceKind::Uav, WORD_DWORD, 0)], false);
    let modes = LowerModes {
        word_view: Some((TABLE_WORD, WORD_DWORD)),
        ..LowerModes::default()
    };
    let told = (HostFacts::default(), LowerSwitches::default());
    let output = validated_in(&native, told, modes);
    let lanes: Vec<[u32; 4]> = (0..LANES)
        .zip(WORDS)
        .map(|(lane, word)| [word, lane, 0, 0])
        .collect();
    for mut gpu in gpus() {
        let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes, 2), &views);
        for (got, &[word, lane, _, _]) in ran.iter().zip(&lanes) {
            let expected = [word, 0, 0, 1, word, lane, 0, 0];
            assert_eq!(got.as_slice(), expected.as_slice(), "lane {lane}");
        }
    }
}

/// The VGPRs the NaN guard's typed store test makes its floats in, past
/// the index.
const GUARD_TEMPS: u32 = 18;

/// A word of light packed as R9G9B9E5 whose bits read as a NaN, in two
/// parts an integer or puts together.
const PACKED_LIGHT: [u32; 2] = [0x7F85_0000, 0x0000_0100];

/// Typed stores at a lane's element of views for writing, read back: four
/// float channels, an infinity joined with a NaN made in a branch the even
/// lanes take, a choice of the two by lane, a choice of the NaN and the
/// integer -1, and a word of packed light; and four halves, an infinity and
/// a NaN a float conversion packs from worked-out floats and the same
/// halves as an integer constant. Where the switches scrub them the joined
/// and the chosen floats and the converted halves land as 0, the rest as
/// made; where they do not, everything lands as made. The host's tables
/// say both views are of a float format.
#[test]
fn typed_stores_scrub_worked_out_floats() {
    let floats = vec![0; 128];
    let halves = vec![0; 64];
    let views = [
        HeapView {
            slot: TABLE,
            writable: true,
            held: Held::Buffer(BufferView::Typed(TexelFormat::Rgba32Float), &floats),
        },
        HeapView {
            slot: TABLE + 1,
            writable: true,
            held: Held::Buffer(BufferView::Typed(TexelFormat::Rgba16Float), &halves),
        },
    ];
    let entries = [(ResourceKind::Uav, 0, 0), (ResourceKind::Uav, 8, 0)];
    let infinity = 0x7F80_0000;
    let body = [
        loaded(2),
        guard_channels(STORED, GUARD_TEMPS, LOADED + 1, PACKED_LIGHT),
        indexed("buffer_store_format_xyzw", STORED, LOADED + 1, 0).to_vec(),
        indexed("buffer_load_format_xyzw", STORED + 4, LOADED + 1, 0).to_vec(),
        vec![
            vop2(
                "v_cvt_pkrtz_f16_f32",
                STORED,
                vgpr(GUARD_TEMPS + 1),
                GUARD_TEMPS + 2,
            ),
            vop1("v_mov_b32", STORED + 1, LITERAL),
            0x7E00_7C00,
        ],
        indexed("buffer_store_format_d16_xyzw", STORED, LOADED + 1, 1).to_vec(),
        indexed("buffer_load_format_xyzw", STORED, LOADED + 1, 1).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let native = table_program(&words, &entries, false);
    let packed = PACKED_LIGHT[0] | PACKED_LIGHT[1];
    let strides = vec![0; 64];
    for scrub in [true, false] {
        let switches = LowerSwitches {
            nan_scrub: scrub,
            ..LowerSwitches::default()
        };
        let output = validated_with(&native, HostFacts::default(), switches);
        for mut gpu in gpus() {
            let ran = lanes_ran_with_strides(
                &mut gpu,
                &output,
                &USER_DATA,
                (&lanes(), 2),
                (&views, &strides),
            );
            for (got, lane) in ran.iter().zip(0..) {
                let nan = |dword: u32| f32::from_bits(dword).is_nan();
                let converted = if scrub {
                    got[0] == 0 && got[1] == 0
                } else {
                    got[0] == infinity && nan(got[1])
                };
                assert!(
                    converted
                        && got[2] == infinity
                        && nan(got[3])
                        && guarded_as_made(&got[4..8], lane, scrub, packed),
                    "lane {lane}, scrubbing {scrub}: {got:08x?}"
                );
            }
        }
    }
}

/// 16-bit typed loads of four channels and of one at the element a lane's
/// index picks of a view of halves, and a 16-bit typed store of four
/// channels at the lane's element of a view of halves for writing, read
/// back: each returns the halves themselves, two a dword, the last alone,
/// with the host's tables saying the views are of a float format.
#[test]
fn typed_halves_through_a_table() {
    let halves = half_elements(32);
    let written = vec![0; 64];
    let views = [
        HeapView {
            slot: TABLE,
            writable: false,
            held: Held::Buffer(BufferView::Typed(TexelFormat::Rgba16Float), &halves),
        },
        HeapView {
            slot: TABLE + 1,
            writable: true,
            held: Held::Buffer(BufferView::Typed(TexelFormat::Rgba16Float), &written),
        },
    ];
    let entries = [(ResourceKind::Srv, 0, 0), (ResourceKind::Uav, 8, 0)];
    let body = [
        loaded(2),
        vec![vop2("v_and_b32", INDEX, int(31), LOADED)],
        indexed("buffer_load_format_d16_xyzw", STORED, INDEX, 0).to_vec(),
        indexed("buffer_store_format_d16_xyzw", STORED, LOADED + 1, 1).to_vec(),
        indexed("buffer_load_format_d16_xyzw", STORED + 2, LOADED + 1, 1).to_vec(),
        indexed("buffer_load_format_d16_x", STORED + 4, INDEX, 0).to_vec(),
        (STORED + 5..STORED + 8)
            .map(|register| vop1("v_mov_b32", register, int(0)))
            .collect(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let native = table_program(&words, &entries, false);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes = lanes();
    let strides = vec![0; 64];
    for mut gpu in gpus() {
        let ran = lanes_ran_with_strides(
            &mut gpu,
            &output,
            &USER_DATA,
            (&lanes, 2),
            (&views, &strides),
        );
        for (got, &[first, _, _, _]) in ran.iter().zip(&lanes) {
            let element = usize::try_from(first & 31).unwrap();
            let [low, high] = [halves[2 * element], halves[2 * element + 1]];
            assert_eq!(
                got.as_slice(),
                [low, high, low, high, low & 0xFFFF, 0, 0, 0].as_slice(),
                "lane {first:x}"
            );
        }
    }
}

/// A `glc` dword load through a table entry of a raw view for writing
/// makes the view globally coherent, as other groups write what such a
/// program waits for: its program differs from the plain load's, and both
/// read the same dword.
#[test]
fn glc_loads_make_their_entries_coherent() {
    let dwords: Vec<u32> = (0..64).map(|dword| 0xD000_0000 | dword).collect();
    let views = [HeapView {
        slot: TABLE,
        writable: true,
        held: Held::Buffer(BufferView::Raw, &dwords),
    }];
    let entries = [(ResourceKind::Uav, 0, 0)];
    let lowered_with_glc = |glc: bool| {
        let [head, tail] = at_byte("buffer_load_dword", STORED, None, 0, 8);
        let body = [
            loaded(1),
            vec![head | (u32::from(glc) << 14), tail],
            (STORED + 1..STORED + 4)
                .map(|register| vop1("v_mov_b32", register, int(0)))
                .collect(),
        ]
        .concat();
        let words = lane_program(&body, &[STORED], None);
        let native = table_program(&words, &entries, false);
        validated_with(&native, HostFacts::default(), LowerSwitches::default())
    };
    let coherent = lowered_with_glc(true);
    let plain = lowered_with_glc(false);
    assert_ne!(coherent.finished.container, plain.finished.container);
    let lanes = lanes();
    for mut gpu in gpus() {
        for output in [&coherent, &plain] {
            let ran = lanes_ran_in_heap(&mut gpu, output, &USER_DATA, (&lanes, 1), &views);
            for got in ran {
                assert_eq!(got.as_slice(), [dwords[2], 0, 0, 0].as_slice());
            }
        }
    }
}

/// Raw loads of an entry of 16-byte elements, the index counted in that
/// stride, at an immediate offset; and raw stores at a lane's byte of a
/// view for writing, read back.
#[test]
fn raw_accesses_through_a_table() {
    let dwords: Vec<u32> = (0..64).map(|dword| 0x5EED_0000 | dword).collect();
    let written = vec![0; 64];
    let views = [
        HeapView {
            slot: TABLE,
            writable: false,
            held: Held::Buffer(BufferView::Raw, &dwords),
        },
        HeapView {
            slot: TABLE + 1,
            writable: true,
            held: Held::Buffer(BufferView::Raw, &written),
        },
    ];
    let entries = [(ResourceKind::Srv, 0, 16), (ResourceKind::Uav, 8, 0)];
    let body = [
        loaded(2),
        vec![
            vop2("v_and_b32", INDEX, int(7), LOADED),
            vop2("v_lshlrev_b32", INDEX + 1, int(2), LOADED + 1),
        ],
        indexed("buffer_load_dwordx2", STORED, INDEX, 0).to_vec(),
        at_byte("buffer_load_dwordx2", STORED + 2, None, 0, 0x24).to_vec(),
        at_byte("buffer_store_dword", LOADED, Some(INDEX + 1), 1, 0).to_vec(),
        at_byte("buffer_load_dword", STORED + 4, Some(INDEX + 1), 1, 0).to_vec(),
        vec![vop1("v_mov_b32", STORED + 5, vgpr(INDEX))],
    ]
    .concat();
    check(&body, &entries, &views, |[first, _, _, _]| {
        let element = usize::try_from(first & 7).unwrap();
        [
            dwords[4 * element],
            dwords[4 * element + 1],
            dwords[9],
            dwords[10],
            first,
            first & 7,
            0,
            0,
        ]
    });
}

/// Scalar loads of a constant buffer's rows at a constant byte, and
/// buffer loads of them at a byte a lane computes.
#[test]
fn constant_buffers_through_a_table() {
    let dwords: Vec<u32> = (0..64).map(|dword| 0xC0B0_0000 | dword).collect();
    let views = [HeapView {
        slot: TABLE,
        writable: false,
        held: Held::Buffer(BufferView::Constant, &dwords),
    }];
    let entries = [(ResourceKind::Cbv, 0, 0)];
    let body = [
        loaded(1),
        smem(
            "s_buffer_load_dwordx4",
            LOADED_DESCRIPTORS + 4,
            LOADED_DESCRIPTORS,
            0x14,
        )
        .to_vec(),
        (0..4)
            .map(|dword| vop1("v_mov_b32", STORED + dword, LOADED_DESCRIPTORS + 4 + dword))
            .collect(),
        vec![
            vop2("v_and_b32", INDEX, int(15), LOADED),
            vop2("v_lshlrev_b32", INDEX, int(2), INDEX),
        ],
        at_byte("buffer_load_dwordx2", STORED + 4, Some(INDEX), 0, 8).to_vec(),
    ]
    .concat();
    check(&body, &entries, &views, |[first, _, _, _]| {
        let dword = usize::try_from(first & 15).unwrap() + 2;
        [
            dwords[5],
            dwords[6],
            dwords[7],
            dwords[8],
            dwords[dword],
            dwords[dword + 1],
            0,
            0,
        ]
    });
}

/// What typed accesses refuse, by reason: a load or a store at an
/// immediate offset, a store of fewer than four channels, and an access
/// through a root view, which is raw.
#[test]
fn refuses_typed_accesses_it_does_not_take() {
    let entries = [(ResourceKind::Srv, 0, 0)];
    let [head, tail] = mubuf("buffer_load_format_x", STORED, 1, DESCRIPTOR, int(0), 0);
    let root = [head & !OFFEN, tail];
    let through_table = |access: [u32; 2]| {
        let body = [loaded(1), access.to_vec()].concat();
        table_program(&lane_program(&body, &[STORED], None), &entries, false)
    };
    let cases = [
        (
            through_table(at_byte("buffer_load_format_x", STORED, None, 0, 4)),
            "a typed buffer load at an offset",
        ),
        (
            through_table(at_byte("buffer_store_format_xyzw", STORED, None, 0, 16)),
            "a typed buffer store of some channels or at an offset",
        ),
        (
            through_table(indexed("buffer_store_format_xy", STORED, INDEX, 0)),
            "a typed buffer store of some channels or at an offset",
        ),
        (
            viewing(&lane_program(&root, &[STORED], None), UAV_VIEW, LANES),
            "a typed root view",
        ),
    ];
    for (native, reason) in cases {
        let refusal = lowered(&native, false).unwrap_err();
        assert_eq!(refusal.reason, reason);
    }
}

/// Raw loads by index through a descriptor picked from the heap at the
/// slot root constant 1 names: each lane reads its element, the index
/// counted in the stride the host's table gives that slot, 16 bytes or 8.
#[test]
fn raw_buffers_picked_from_the_heap_by_index() {
    let raw: Vec<u32> = (0..256).map(|dword| 0xC000_0000 | dword).collect();
    let views = [HeapView {
        slot: 5,
        writable: false,
        held: Held::Buffer(BufferView::Raw, &raw),
    }];
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        smem_offset("s_load_dwordx4", LOADED_DESCRIPTORS, ADDRESS, 0, 1).to_vec(),
        vec![vop1("v_mov_b32", INDEX, vgpr(LOADED + 1))],
        indexed("buffer_load_dwordx4", STORED, INDEX, 0).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &[], true);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes = lanes();
    for mut gpu in gpus() {
        for stride in [16, 8] {
            let mut strides = vec![0; 64];
            strides[5] = stride;
            let ran = lanes_ran_with_strides(
                &mut gpu,
                &output,
                &[0, 5 * 32],
                (&lanes, 1),
                (&views, &strides),
            );
            for (got, &[_, lane, _, _]) in ran.iter().zip(&lanes) {
                let first = (lane * stride / 4) as usize;
                assert_eq!(got.as_slice(), &raw[first..first + 4], "stride {stride}");
            }
        }
    }
}

/// A scalar buffer load through a descriptor picked from the heap at the
/// slot root constant 1 names: where the host's stride table gives that
/// slot a buffer view, its raw dwords; where it gives 0, the rows of the
/// constant buffer there.
#[test]
fn scalar_buffers_picked_from_the_heap() {
    let raw: Vec<u32> = (0..64).map(|dword| 0xA000_0000 | dword).collect();
    let rows: Vec<u32> = (0..64).map(|dword| 0xB000_0000 | dword).collect();
    let views = [
        HeapView {
            slot: 5,
            writable: false,
            held: Held::Buffer(BufferView::Raw, &raw),
        },
        HeapView {
            slot: 6,
            writable: false,
            held: Held::Buffer(BufferView::Constant, &rows),
        },
    ];
    let mut strides = vec![0; 64];
    strides[5] = 16;
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        smem_offset("s_load_dwordx4", LOADED_DESCRIPTORS, ADDRESS, 0, 1).to_vec(),
        smem(
            "s_buffer_load_dwordx4",
            LOADED_DESCRIPTORS + 4,
            LOADED_DESCRIPTORS,
            0x10,
        )
        .to_vec(),
        (0..4)
            .map(|dword| vop1("v_mov_b32", STORED + dword, LOADED_DESCRIPTORS + 4 + dword))
            .collect(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &[], true);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes = lanes();
    for mut gpu in gpus() {
        for (slot, dwords) in [(5, &raw), (6, &rows)] {
            let user_data = [0, slot * 32];
            let ran = lanes_ran_with_strides(
                &mut gpu,
                &output,
                &user_data,
                (&lanes, 1),
                (&views, &strides),
            );
            for got in ran {
                assert_eq!(got.as_slice(), &dwords[4..8], "slot {slot}");
            }
        }
    }
}

/// A scalar buffer load of eight dwords at the byte root constant 2 gives,
/// a dword past a row's start, through a descriptor picked from the heap
/// at the slot root constant 1 names: a buffer view's raw dwords and a
/// constant buffer's, read by default a dword a call and a row a dword,
/// with wide loads four dwords a call and with constant rows each row once
/// a load.
#[test]
fn scalar_buffers_picked_from_the_heap_at_a_computed_byte() {
    let raw: Vec<u32> = (0..64).map(|dword| 0xA100_0000 | dword).collect();
    let rows: Vec<u32> = (0..64).map(|dword| 0xB100_0000 | dword).collect();
    let views = [
        HeapView {
            slot: 5,
            writable: false,
            held: Held::Buffer(BufferView::Raw, &raw),
        },
        HeapView {
            slot: 6,
            writable: false,
            held: Held::Buffer(BufferView::Constant, &rows),
        },
    ];
    let mut strides = vec![0; 64];
    strides[5] = 16;
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        smem_offset("s_load_dwordx4", LOADED_DESCRIPTORS, ADDRESS, 0, 1).to_vec(),
        smem_offset(
            "s_buffer_load_dwordx8",
            LOADED_DESCRIPTORS + 4,
            LOADED_DESCRIPTORS,
            0,
            2,
        )
        .to_vec(),
        (0..8)
            .map(|dword| vop1("v_mov_b32", STORED + dword, LOADED_DESCRIPTORS + 4 + dword))
            .collect(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let native = table_program(&words, &[], true);
    let lanes = lanes();
    for name in ["", "RAVANA_WIDE_LOADS", "RAVANA_CONSTANT_ROWS"] {
        let switches = lower_switches(|asked| (asked == name).then(|| String::from("1")));
        let output = validated_with(&native, HostFacts::default(), switches);
        for mut gpu in gpus() {
            for (slot, dwords) in [(5, &raw), (6, &rows)] {
                let ran = lanes_ran_with_strides(
                    &mut gpu,
                    &output,
                    &[0, slot * 32, 0x24],
                    (&lanes, 2),
                    (&views, &strides),
                );
                for got in ran {
                    assert_eq!(got.as_slice(), &dwords[9..17], "slot {slot}, {name}");
                }
            }
        }
    }
}

/// What a translation reads of its tables is noted where collected: a
/// constant buffer at the table's first descriptor, read by scalar and by
/// buffer loads, once, by the table's root parameter and byte; and a
/// descriptor picked from the heap at a slot a root constant names as one
/// picked from the heap, with no place named, its index from that root
/// constant.
#[test]
fn notes_the_views_read_from_tables() {
    let constant = [
        loaded(1),
        smem(
            "s_buffer_load_dwordx4",
            LOADED_DESCRIPTORS + 4,
            LOADED_DESCRIPTORS,
            0x14,
        )
        .to_vec(),
        (0..4)
            .map(|dword| vop1("v_mov_b32", STORED + dword, LOADED_DESCRIPTORS + 4 + dword))
            .collect(),
    ]
    .concat();
    let words = lane_program(&constant, &[STORED, STORED + 4], None);
    let native = table_program(&words, &[(ResourceKind::Cbv, 0, 0)], false);
    let (made, reads) = collected(|| lowered(&native, false));
    assert!(made.is_ok());
    assert_eq!(reads.unseen, None);
    let expected = TableRead {
        table: Some(u32::from(TABLE_SLOT)),
        byte: 0,
        need: ViewNeed::Constant,
    };
    assert_eq!(reads.tables.into_iter().collect::<Vec<_>>(), [expected]);
    let picked = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        smem_offset("s_load_dwordx4", LOADED_DESCRIPTORS, ADDRESS, 0, 1).to_vec(),
        vec![vop1("v_mov_b32", INDEX, vgpr(LOADED + 1))],
        indexed("buffer_load_dwordx4", STORED, INDEX, 0).to_vec(),
    ]
    .concat();
    let words = lane_program(&picked, &[STORED], None);
    let native = table_program(&words, &[], true);
    let (made, reads) = collected(|| lowered(&native, false));
    assert!(made.is_ok());
    assert_eq!(reads.unseen, None);
    assert!(reads.tables.is_empty());
    assert_eq!(
        reads
            .picked
            .iter()
            .map(|read| read.table)
            .collect::<Vec<_>>(),
        [None]
    );
    let root = IndexSource::Root {
        parameter: 0,
        dword: 1,
    };
    assert_eq!(
        reads
            .picked
            .iter()
            .map(|read| read.index)
            .collect::<Vec<_>>(),
        [Some(PickedIndex {
            source: root,
            shift: 0
        })]
    );
}

/// A descriptor picked from a table at the byte a constant buffer's dword
/// gives, shifted left by 5, is noted with where its index comes from: the
/// constant buffer at the table's first descriptor, its dword 2, shifted
/// by 5; the constant buffer as read from the table.
#[test]
fn notes_where_a_picked_index_comes_from() {
    let picked = LOADED_DESCRIPTORS + 8;
    let index = LOADED_DESCRIPTORS + 4;
    let body = [
        loaded(1),
        smem("s_buffer_load_dword", index, LOADED_DESCRIPTORS, 8).to_vec(),
        vec![sop2("s_lshl_b32", index + 1, index, int(5))],
        smem_offset("s_load_dwordx4", picked, ADDRESS, 0, index + 1).to_vec(),
        vec![vop1("v_mov_b32", INDEX, vgpr(LOADED + 1))],
        indexed("buffer_load_dword", STORED, INDEX, 2).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &[(ResourceKind::Cbv, 0, 0)], false);
    let (made, reads) = collected(|| lowered(&native, false));
    assert!(made.is_ok());
    assert_eq!(reads.unseen, None);
    let table = Some(u32::from(TABLE_SLOT));
    let constants = TableRead {
        table,
        byte: 0,
        need: ViewNeed::Constant,
    };
    assert!(reads.tables.contains(&constants));
    let source = IndexSource::Constants {
        table,
        byte: 0,
        dword: 2,
    };
    assert_eq!(
        reads
            .picked
            .iter()
            .map(|read| (read.table, read.byte, read.index))
            .collect::<Vec<_>>(),
        [(table, 0, Some(PickedIndex { source, shift: 5 }))]
    );
}

/// The view heap's null slot in the tests of title slots past those the
/// host shows: the last of the test's heap.
const PAST_NULL: u32 = 47;

/// The title slots the host shows in those tests.
const PAST_TITLE: u32 = 32;

/// The host's facts in those tests: the null slot, and the title slots it
/// shows where `shown`, else none told.
fn past_facts(shown: bool) -> HostFacts {
    HostFacts {
        null_slot: PAST_NULL,
        title_slots: if shown { PAST_TITLE } else { 0 },
        ..HostFacts::default()
    }
}

/// The switches with each descriptor's handle made once where `once`, as
/// by default, else as before.
fn handles(once: bool) -> LowerSwitches {
    LowerSwitches {
        handles_once: once,
        ..LowerSwitches::default()
    }
}

/// Spec 05 3.11.2 with a title heap larger than the card's: a descriptor
/// picked from the heap at the slot root constant 1 names reads its own
/// view below the title slots the host shows, and at or past them, where
/// the host keeps slots of its own, the view of nothing at the first slot
/// past them, or with handles made as before the null slot's, the stride
/// following; past the heap it reads a view of nothing too. Told no title
/// slots, the program reads the slots past them as they are, and with
/// handles made once the null slot's past the heap, its stride with it.
#[test]
fn views_picked_past_the_title_slots_read_a_view_of_nothing() {
    let marked = |mark: u32| -> Vec<u32> { (0..256).map(|dword| mark | dword).collect() };
    let [own, ending, scratch, null] =
        [0xA000_0000, 0xE000_0000, 0xB000_0000, 0xC000_0000].map(marked);
    let views = [
        (5, &own),
        (PAST_TITLE, &ending),
        (40, &scratch),
        (PAST_NULL, &null),
    ]
    .map(|(slot, raw)| HeapView {
        slot,
        writable: false,
        held: Held::Buffer(BufferView::Raw, raw),
    });
    let mut strides = vec![0; 64];
    for slot in [5, PAST_TITLE, 40, PAST_NULL] {
        strides[usize::try_from(slot).unwrap()] = 16;
    }
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        smem_offset("s_load_dwordx4", LOADED_DESCRIPTORS, ADDRESS, 0, 1).to_vec(),
        vec![vop1("v_mov_b32", INDEX, vgpr(LOADED + 1))],
        indexed("buffer_load_dwordx4", STORED, INDEX, 0).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &[], true);
    let lanes = lanes();
    let cases = [
        (
            true,
            true,
            vec![
                (5, &own),
                (PAST_TITLE, &ending),
                (40, &ending),
                (60, &ending),
            ],
        ),
        (
            true,
            false,
            vec![(5, &own), (PAST_TITLE, &null), (40, &null), (60, &null)],
        ),
        (false, true, vec![(5, &own), (40, &scratch), (60, &null)]),
        (false, false, vec![(5, &own), (40, &scratch)]),
    ];
    for (shown, once, reads) in cases {
        let output = validated_with(&native, past_facts(shown), handles(once));
        for mut gpu in gpus() {
            for &(slot, read) in &reads {
                let ran = lanes_ran_with_strides(
                    &mut gpu,
                    &output,
                    &[0, slot * 32],
                    (&lanes, 1),
                    (&views, &strides),
                );
                for (got, &[_, lane, _, _]) in ran.iter().zip(&lanes) {
                    let first = usize::try_from(lane * 4).unwrap();
                    assert_eq!(
                        got.as_slice(),
                        &read[first..first + 4],
                        "slot {slot}, shown {shown}, once {once}"
                    );
                }
            }
        }
    }
}

/// Spec 05 3.11.2 for tables, their entries two slots apart: a table
/// starting among the title slots the host shows reads its own entries
/// below them, and for one at or past them the view of nothing at the
/// first slot past them, or with handles made as before the null slot's;
/// a table starting at or past them, as one made afresh in the host's own
/// slots does, reads its own entries there, and the null slot's past the
/// heap. Told no title slots, every entry in the heap is read as it is.
#[test]
fn tables_among_the_title_slots_read_a_view_of_nothing_past_them() {
    let elements = |shift: f32| -> Vec<u32> {
        float_elements(32)
            .into_iter()
            .map(|bits| (f32::from_bits(bits) + shift).to_bits())
            .collect()
    };
    let slots = [31, PAST_TITLE, 33, 40, 42, 46, PAST_NULL];
    let held = [100.0, 200.0, 300.0, 400.0, 500.0, 600.0, 700.0].map(elements);
    let views: Vec<HeapView<'_>> = slots
        .iter()
        .zip(&held)
        .map(|(&slot, dwords)| HeapView {
            slot,
            writable: false,
            held: Held::Buffer(BufferView::Typed(TexelFormat::Rgba32Float), dwords),
        })
        .collect();
    let entries = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 16, 0)];
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        smem("s_load_dwordx4", LOADED_DESCRIPTORS, ADDRESS, 0).to_vec(),
        smem("s_load_dwordx4", LOADED_DESCRIPTORS + 4, ADDRESS, 64).to_vec(),
        vec![vop2("v_and_b32", INDEX, int(31), LOADED)],
        indexed("buffer_load_format_xyzw", STORED, INDEX, 0).to_vec(),
        indexed("buffer_load_format_xyzw", STORED + 4, INDEX, 1).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let native = table_program(&words, &entries, false);
    let lanes = lanes();
    let [at_31, ending, at_33, at_40, at_42, at_46, null] = &held;
    let host = [(40, at_40, at_42), (46, at_46, null)];
    let cases = [
        (true, true, [(31, at_31, ending), host[0], host[1]]),
        (true, false, [(31, at_31, null), host[0], host[1]]),
        (false, true, [(31, at_31, at_33), host[0], host[1]]),
        (false, false, [(31, at_31, at_33), host[0], host[1]]),
    ];
    for (shown, once, tables) in cases {
        let output = validated_with(&native, past_facts(shown), handles(once));
        for mut gpu in gpus() {
            for &(start, first, second) in &tables {
                let mut user_data = USER_DATA;
                user_data[6] = start * 32;
                let ran = lanes_ran_in_heap(&mut gpu, &output, &user_data, (&lanes, 2), &views);
                for (got, &[index, _, _, _]) in ran.iter().zip(&lanes) {
                    let element = usize::try_from(index & 31).unwrap() * 4;
                    let mut wanted = first[element..element + 4].to_vec();
                    wanted.extend_from_slice(&second[element..element + 4]);
                    assert_eq!(
                        got.as_slice(),
                        wanted.as_slice(),
                        "table at {start}, shown {shown}, once {once}"
                    );
                }
            }
        }
    }
}

/// Tables read through lists: a view of a table read at a place the program
/// names outright is the heap slot its word in the lists the host binds
/// names, at the place the table's list word gives in steps of 32 plus the
/// entry's, whatever the title slots the host shows, as the host made every
/// word; a word at or past the null slot reads the null slot's view. The
/// list form declares the lists' root view and reads the list word, not the
/// table word, and names the two words it reads; the plain form does
/// neither and names none.
#[test]
fn tables_read_through_lists_read_the_slots_their_words_name() {
    let elements = |shift: f32| -> Vec<u32> {
        float_elements(32)
            .into_iter()
            .map(|bits| (f32::from_bits(bits) + shift).to_bits())
            .collect()
    };
    let held = [100.0, 200.0, 300.0, 400.0].map(elements);
    let views: Vec<HeapView<'_>> = [31, 40, 41, PAST_NULL]
        .iter()
        .zip(&held)
        .map(|(&slot, dwords)| HeapView {
            slot,
            writable: false,
            held: Held::Buffer(BufferView::Typed(TexelFormat::Rgba32Float), dwords),
        })
        .collect();
    let entries = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    let body = [
        loaded(2),
        vec![vop2("v_and_b32", INDEX, int(31), LOADED)],
        indexed("buffer_load_format_xyzw", STORED, INDEX, 0).to_vec(),
        indexed("buffer_load_format_xyzw", STORED + 4, INDEX, 1).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let native = table_program(&words, &entries, false);
    let listed = HostFacts {
        table_lists: true,
        ..past_facts(true)
    };
    let output = validated_with(&native, listed, LowerSwitches::default());
    let plain = validated_with(&native, past_facts(true), LowerSwitches::default());
    let list_word = output
        .user_data
        .iter()
        .find(|word| word.kind == WordKind::Host(HostWord::TableList))
        .map(|word| usize::try_from(word.index).unwrap());
    let table_words = |words: &[crate::emit::binding::UserWord]| {
        words
            .iter()
            .filter(|word| word.kind == WordKind::Table)
            .count()
    };
    assert!(output.finished.root_srvs.contains(&LISTS_SLOT));
    assert!(!plain.finished.root_srvs.contains(&LISTS_SLOT));
    assert_eq!(table_words(&output.user_data), 0);
    assert_eq!(table_words(&plain.user_data), 1);
    assert_eq!(output.list_reads, [(TABLE_SLOT, 0), (TABLE_SLOT, 1)]);
    assert_eq!(plain.list_reads, []);
    let list_word = list_word.expect("the list form reads the table's list word");
    let lanes = lanes();
    let [at_31, at_40, at_41, at_null] = &held;
    let lists = [0, 40, 31, 999, 41];
    for mut gpu in gpus() {
        for &(place, first, second) in &[(1, at_40, at_31), (3, at_null, at_41)] {
            let mut user_data = vec![0; list_word + 1];
            user_data[list_word] = place * 32;
            let ran =
                lanes_ran_listed(&mut gpu, &output, &user_data, (&lanes, 2), (&views, &lists));
            for (got, &[index, _, _, _]) in ran.iter().zip(&lanes) {
                let element = usize::try_from(index & 31).unwrap() * 4;
                let mut wanted = first[element..element + 4].to_vec();
                wanted.extend_from_slice(&second[element..element + 4]);
                assert_eq!(got.as_slice(), wanted.as_slice(), "list at {place}");
            }
        }
    }
}
/// Tables read through lists: a read at a place the program names outright
/// past the last descriptor the program's bindings declare in the table is
/// read the plain way, at the table's place in the heap through its table
/// word, as the host's list of a table holds only the declared descriptors;
/// the declared descriptor of the same table is read through the list, the
/// one word the program names among those it reads.
#[test]
fn reads_past_the_declared_descriptors_keep_the_table_word() {
    let elements = |shift: f32| -> Vec<u32> {
        float_elements(32)
            .into_iter()
            .map(|bits| (f32::from_bits(bits) + shift).to_bits())
            .collect()
    };
    let held = [100.0, 200.0].map(elements);
    let views: Vec<HeapView<'_>> = [11, 40]
        .iter()
        .zip(&held)
        .map(|(&slot, dwords)| HeapView {
            slot,
            writable: false,
            held: Held::Buffer(BufferView::Typed(TexelFormat::Rgba32Float), dwords),
        })
        .collect();
    let entries = [(ResourceKind::Srv, 0, 0)];
    let body = [
        loaded(2),
        vec![vop2("v_and_b32", INDEX, int(31), LOADED)],
        indexed("buffer_load_format_xyzw", STORED, INDEX, 0).to_vec(),
        indexed("buffer_load_format_xyzw", STORED + 4, INDEX, 1).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let native = table_program(&words, &entries, false);
    let facts = HostFacts {
        table_lists: true,
        ..past_facts(true)
    };
    let output = validated_with(&native, facts, LowerSwitches::default());
    let found = |kind: WordKind| {
        output
            .user_data
            .iter()
            .find(|word| word.kind == kind)
            .map(|word| usize::try_from(word.index).unwrap())
    };
    assert!(output.finished.root_srvs.contains(&LISTS_SLOT));
    assert_eq!(found(WordKind::Table), Some(6));
    assert_eq!(output.list_reads, [(TABLE_SLOT, 0)]);
    let list_word = found(WordKind::Host(HostWord::TableList))
        .expect("the declared descriptor is read through the list");
    let lanes = lanes();
    let [at_11, at_40] = &held;
    let mut user_data = vec![0; (list_word + 1).max(USER_DATA.len())];
    user_data[6] = 10 * 32;
    user_data[list_word] = 32;
    for mut gpu in gpus() {
        let ran = lanes_ran_listed(
            &mut gpu,
            &output,
            &user_data,
            (&lanes, 2),
            (&views, &[0, 40]),
        );
        for (got, &[index, _, _, _]) in ran.iter().zip(&lanes) {
            let element = usize::try_from(index & 31).unwrap() * 4;
            let mut wanted = at_40[element..element + 4].to_vec();
            wanted.extend_from_slice(&at_11[element..element + 4]);
            assert_eq!(got.as_slice(), wanted.as_slice());
        }
    }
}

/// Tables read through lists: the words a program names among those it
/// reads are the places it loads a descriptor from outright, a place
/// between those its bindings declare too, which the host's list of the
/// table must then hold; a declared place it never loads is not named.
/// Made once and as before alike.
#[test]
fn list_reads_name_every_word_the_program_reads() {
    let entries = [
        (ResourceKind::Srv, 0, 0),
        (ResourceKind::Srv, 16, 0),
        (ResourceKind::Srv, 32, 0),
    ];
    let body = [
        loaded(3),
        vec![vop2("v_and_b32", INDEX, int(31), LOADED)],
        indexed("buffer_load_format_xyzw", STORED, INDEX, 0).to_vec(),
        indexed("buffer_load_format_xyzw", STORED + 4, INDEX, 1).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let native = table_program(&words, &entries, false);
    let facts = HostFacts {
        table_lists: true,
        ..past_facts(true)
    };
    for once in [true, false] {
        let output = validated_with(&native, facts, handles(once));
        assert_eq!(
            output.list_reads,
            [(TABLE_SLOT, 0), (TABLE_SLOT, 1)],
            "handles made once: {once}"
        );
    }
}

/// With the host taking reports from title slot 24 on, a program picking
/// a view from the heap at or past it counts its lanes, by wave, at its
/// key's place in the raw view below the null slot, those past the title
/// slots kept apart, and leaves its key beside them, the rest of the view
/// untouched; a view picked below it is not counted, and one between it
/// and the title slots kept is read as it is. A view past them reads the
/// view of nothing at the first slot past them, or with handles made as
/// before the null slot's, and counts the same.
#[test]
fn views_picked_past_the_first_reported_slot_are_counted() {
    use crate::emit::binding::{REPORT_BYTES, REPORTS};
    const KEY: u64 = 0x0123_4567_89AB_CDEF;
    let marked = |mark: u32| -> Vec<u32> { (0..256).map(|dword| mark | dword).collect() };
    let [own, between, ending, scratch, null] = [
        0xA000_0000,
        0xD000_0000,
        0xE000_0000,
        0xB000_0000,
        0xC000_0000,
    ]
    .map(marked);
    let report = vec![0; usize::try_from(REPORTS * REPORT_BYTES / 4).unwrap()];
    let place = usize::try_from(KEY % u64::from(REPORTS) * u64::from(REPORT_BYTES / 4)).unwrap();
    let key = [KEY & u64::from(u32::MAX), KEY >> 32].map(|half| u32::try_from(half).unwrap());
    let mut views: Vec<HeapView<'_>> = [
        (5, &own),
        (25, &between),
        (PAST_TITLE, &ending),
        (40, &scratch),
        (PAST_NULL, &null),
    ]
    .map(|(slot, raw)| HeapView {
        slot,
        writable: false,
        held: Held::Buffer(BufferView::Raw, raw),
    })
    .to_vec();
    views.push(HeapView {
        slot: PAST_NULL - 1,
        writable: true,
        held: Held::Buffer(BufferView::Raw, &report),
    });
    let mut strides = vec![0; 64];
    for slot in [5, 25, PAST_TITLE, 40, PAST_NULL] {
        strides[usize::try_from(slot).unwrap()] = 16;
    }
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        smem_offset("s_load_dwordx4", LOADED_DESCRIPTORS, ADDRESS, 0, 1).to_vec(),
        vec![vop1("v_mov_b32", INDEX, vgpr(LOADED + 1))],
        indexed("buffer_load_dwordx4", STORED, INDEX, 0).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &[], true);
    let facts = HostFacts {
        report_from: 24,
        ..past_facts(true)
    };
    let lanes = lanes();
    let every = u32::try_from(lanes.len()).unwrap();
    for (once, past) in [(true, &ending), (false, &null)] {
        let output = validated_as(&native, (facts, handles(once)), KEY);
        let cases = [
            (5, &own, [0; 4]),
            (25, &between, [every, 0, key[0], key[1]]),
            (40, past, [every, every, key[0], key[1]]),
        ];
        for mut gpu in gpus() {
            for &(slot, read, wanted) in &cases {
                let (ran, held) = lanes_ran_keeping(
                    &mut gpu,
                    &output,
                    &[0, slot * 32],
                    &lanes,
                    (&views, &strides),
                );
                for (got, &[_, lane, _, _]) in ran.iter().zip(&lanes) {
                    let first = usize::try_from(lane * 4).unwrap();
                    assert_eq!(
                        got.as_slice(),
                        &read[first..first + 4],
                        "slot {slot}, once {once}"
                    );
                }
                let reported = held.last().unwrap();
                assert_eq!(
                    &reported[place..place + 4],
                    &wanted,
                    "slot {slot}, once {once}"
                );
                let untouched = reported[..place]
                    .iter()
                    .chain(&reported[place + 4..])
                    .all(|&dword| dword == 0);
                assert!(untouched, "slot {slot}, once {once}");
            }
        }
    }
}

/// A program reports the views it picks only where writing a view of its
/// own leaves when depth is tested as it was: any but a pixel program
/// whose test is not given before it.
#[test]
fn reports_keep_to_programs_that_may_write_views() {
    use crate::emit::program::{Program, Shape};
    let shapes = [
        (Shape::Vertex, true),
        (
            Shape::Compute {
                threads: [64, 1, 1],
            },
            true,
        ),
        (Shape::Pixel { early_depth: true }, true),
        (Shape::Pixel { early_depth: false }, false),
    ];
    for (shape, reports) in shapes {
        assert_eq!(Program::new(shape, 0).reports_views(), reports, "{shape:?}");
    }
}

/// A constant buffer at a table's first entry read through its list:
/// scalar loads of four dwords at bytes 0x14 and 0x104 and a buffer load of
/// two at the byte each lane computes, up to 260. With lists by address the
/// program reads it as a root constant view, at register
/// [`TABLE_CBVS`], names the entry, and reads no list nor table word; run
/// with the constants bound there it reads what the same program reading
/// them through the list's view of them reads, on WARP and the card.
#[test]
fn constant_buffers_tables_hold_are_read_as_root_views() {
    let constants: Vec<u32> = (0..128).map(|dword| 0xC0B0_0000 | dword).collect();
    let [head, tail] = at_byte("buffer_load_dwordx2", STORED + 8, Some(INDEX), 0, 8);
    let scalar = |at: u32, block: u32| {
        let loaded = LOADED_DESCRIPTORS + 4 + 4 * block;
        [
            smem("s_buffer_load_dwordx4", loaded, LOADED_DESCRIPTORS, at).to_vec(),
            (0..4)
                .map(|dword| vop1("v_mov_b32", STORED + 4 * block + dword, loaded + dword))
                .collect(),
        ]
        .concat()
    };
    let body = [
        loaded(1),
        scalar(0x14, 0),
        scalar(0x104, 1),
        vec![
            vop2("v_and_b32", INDEX, int(63), LOADED),
            vop2("v_lshlrev_b32", INDEX, int(2), INDEX),
            head,
            tail,
        ],
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4, STORED + 8], None);
    let native = table_program(&words, &[(ResourceKind::Cbv, 0, 0)], false);
    let lists = HostFacts {
        table_lists: true,
        ..HostFacts::default()
    };
    let rooted = validated_with(
        &native,
        HostFacts {
            lists_by_address: true,
            ..lists
        },
        LowerSwitches::default(),
    );
    let viewed = validated_with(&native, lists, LowerSwitches::default());
    assert_eq!(rooted.listed, [(TABLE_SLOT, 0)]);
    assert_eq!(rooted.finished.root_cbvs, [TABLE_CBVS]);
    assert!(!rooted.finished.root_srvs.contains(&LISTS_SLOT));
    assert!(!rooted.user_data.iter().any(|word| matches!(
        word.kind,
        WordKind::Table | WordKind::Host(HostWord::TableList)
    )));
    assert!(viewed.listed.is_empty() && viewed.finished.root_cbvs.is_empty());
    let list_word = viewed
        .user_data
        .iter()
        .find(|word| word.kind == WordKind::Host(HostWord::TableList))
        .map(|word| usize::try_from(word.index).unwrap())
        .unwrap();
    let mut user_data = vec![0; list_word + 1];
    user_data[list_word] = 32;
    let views = [HeapView {
        slot: 40,
        writable: false,
        held: Held::Buffer(BufferView::Constant, &constants),
    }];
    let extras = [Extra {
        kind: ResourceKind::Cbv,
        slot: u8::try_from(TABLE_CBVS).unwrap(),
        user_data: 0,
        dwords: &constants,
    }];
    let read = |byte: u32| constants[usize::try_from(byte / 4).unwrap()];
    let lanes = lanes();
    for mut gpu in gpus() {
        let through_root = lanes_ran_rooted(&mut gpu, &rooted, &user_data, (&lanes, 3), &extras);
        let through_list = lanes_ran_listed(
            &mut gpu,
            &viewed,
            &user_data,
            (&lanes, 3),
            (&views, &[0, 40]),
        );
        for ((root, list), lane) in through_root.iter().zip(&through_list).zip(&lanes) {
            let byte = (lane[0] & 63) * 4 + 8;
            let wanted = [
                read(0x14),
                read(0x18),
                read(0x1C),
                read(0x20),
                read(0x104),
                read(0x108),
                read(0x10C),
                read(0x110),
                read(byte),
                read(byte + 4),
                0,
                0,
            ];
            assert_eq!(root.as_slice(), wanted.as_slice(), "root, lane {lane:?}");
            assert_eq!(list.as_slice(), wanted.as_slice(), "list, lane {lane:?}");
        }
    }
}

/// A view a table's list gives that the program reads raw is read through
/// the view its list's word names, and named to the host as read by offset
/// nowhere: lists give constant buffers alone by offset.
#[test]
fn buffers_read_raw_are_read_through_their_views() {
    let [head, tail] = at_byte("buffer_load_dwordx2", STORED + 4, Some(INDEX), 0, 8);
    let body = [
        loaded(1),
        smem(
            "s_buffer_load_dwordx4",
            LOADED_DESCRIPTORS + 4,
            LOADED_DESCRIPTORS,
            0x14,
        )
        .to_vec(),
        (0..4)
            .map(|dword| vop1("v_mov_b32", STORED + dword, LOADED_DESCRIPTORS + 4 + dword))
            .collect(),
        vec![vop2("v_and_b32", INDEX, int(15), LOADED), head, tail],
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let native = table_program(&words, &[(ResourceKind::Srv, 0, 0)], false);
    let by_address = HostFacts {
        table_lists: true,
        lists_by_address: true,
        ..HostFacts::default()
    };
    let output = validated_with(&native, by_address, LowerSwitches::default());
    let plain = validated_with(
        &native,
        HostFacts {
            table_lists: true,
            ..HostFacts::default()
        },
        LowerSwitches::default(),
    );
    assert_eq!(output.listed, []);
    assert_eq!(output.finished.container, plain.finished.container);
}

/// A constant buffer a table's list gives that the program reads in dwords
/// and also through a format is read through the view its list's word
/// names everywhere, and named to the host as read by offset nowhere.
#[test]
fn entries_also_read_through_a_format_are_read_as_views() {
    let [head, tail] = indexed("buffer_load_format_x", STORED + 4, INDEX, 0);
    let body = [
        loaded(1),
        smem(
            "s_buffer_load_dwordx4",
            LOADED_DESCRIPTORS + 4,
            LOADED_DESCRIPTORS,
            0x14,
        )
        .to_vec(),
        (0..4)
            .map(|dword| vop1("v_mov_b32", STORED + dword, LOADED_DESCRIPTORS + 4 + dword))
            .collect(),
        vec![vop2("v_and_b32", INDEX, int(15), LOADED), head, tail],
    ]
    .concat();
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let native = table_program(&words, &[(ResourceKind::Cbv, 0, 0)], false);
    let facts = HostFacts {
        table_lists: true,
        lists_by_address: true,
        ..HostFacts::default()
    };
    let output = validated_with(&native, facts, LowerSwitches::default());
    let plain = validated_with(
        &native,
        HostFacts {
            table_lists: true,
            ..HostFacts::default()
        },
        LowerSwitches::default(),
    );
    assert_eq!(output.listed, [] as [(u8, u32); 0]);
    assert_eq!(output.finished.container, plain.finished.container);
}

/// The switches with the AMD form `name` left out, as its switch at `0`
/// leaves it.
fn without(name: &'static str) -> LowerSwitches {
    lower_switches(|asked| (asked == name).then(|| String::from("0")))
}

/// Under the compatibility layer, an AMD card's compute program that
/// writes memory, meets its group at a barrier and reads through a view
/// for writing it never writes through is stored through that view once,
/// past its last element: its translation differs from the one for AMD's
/// own driver, which `RAVANA_AMD_WRITTEN_VIEWS=0` keeps under the layer
/// too, and another card's under the layer is its plain one, the layer's
/// own forms, which every card takes there, left out. Both AMD forms read
/// what the view holds on WARP and the card, the store past the end
/// changing nothing.
#[test]
fn coherent_views_only_read_are_written_too() {
    let dwords: Vec<u32> = (0..64).map(|dword| 0xD000_0000 | dword).collect();
    let written = vec![0; 64];
    let views = [
        HeapView {
            slot: TABLE,
            writable: true,
            held: Held::Buffer(BufferView::Raw, &dwords),
        },
        HeapView {
            slot: TABLE + 1,
            writable: true,
            held: Held::Buffer(BufferView::Raw, &written),
        },
    ];
    let entries = [(ResourceKind::Uav, 0, 0), (ResourceKind::Uav, 8, 0)];
    let body = [
        loaded(2),
        at_byte("buffer_store_dword", LOADED, None, 1, 0).to_vec(),
        vec![sopp("s_barrier", 0)],
        at_byte("buffer_load_dword", STORED, None, 0, 8).to_vec(),
        (STORED + 1..STORED + 4)
            .map(|register| vop1("v_mov_b32", register, int(0)))
            .collect(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &entries, false);
    let lowered = |amd: bool, layered: bool, switches: LowerSwitches| {
        let facts = HostFacts {
            amd,
            layered,
            ..HostFacts::default()
        };
        validated_with(&native, facts, switches)
    };
    let formless = |switches: LowerSwitches| LowerSwitches {
        layer: LayerForms::NONE,
        ..switches
    };
    let layer = lowered(true, true, formless(LowerSwitches::default()));
    let own = lowered(true, false, LowerSwitches::default());
    let off = lowered(true, true, formless(without("RAVANA_AMD_WRITTEN_VIEWS")));
    let other = lowered(false, true, formless(LowerSwitches::default()));
    let plain = lowered(false, false, LowerSwitches::default());
    assert_ne!(layer.finished.container, own.finished.container);
    assert_eq!(off.finished.container, own.finished.container);
    assert_eq!(other.finished.container, plain.finished.container);
    let lanes = lanes();
    for mut gpu in gpus() {
        for output in [&layer, &own] {
            let ran = lanes_ran_in_heap(&mut gpu, output, &USER_DATA, (&lanes, 1), &views);
            for got in ran {
                assert_eq!(got.as_slice(), [dwords[2], 0, 0, 0].as_slice());
            }
        }
    }
}

/// On an AMD card a raw load by index through a descriptor picked from the
/// heap reads the view of nothing where the host's stride table gives its
/// slot 0, as for a texture's slot: zeros. Where the word gives a stride,
/// or marks a constant buffer's slot with no stride, the slot is read as
/// it is. Other cards, and `RAVANA_AMD_BUFFER_SLOTS=0`, keep the plain
/// form, and a view a table holds is read as it is on every card.
#[test]
fn buffers_are_read_only_from_buffer_slots() {
    let raw: Vec<u32> = (0..256).map(|dword| 0xC000_0000 | dword).collect();
    let null_slot = 63;
    let views = [
        HeapView {
            slot: 5,
            writable: false,
            held: Held::Buffer(BufferView::Raw, &raw),
        },
        HeapView {
            slot: null_slot,
            writable: false,
            held: Held::Nothing,
        },
    ];
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        smem_offset("s_load_dwordx4", LOADED_DESCRIPTORS, ADDRESS, 0, 1).to_vec(),
        vec![vop1("v_mov_b32", INDEX, vgpr(LOADED + 1))],
        indexed("buffer_load_dwordx4", STORED, INDEX, 0).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &[], true);
    let lowered = |amd: bool, switches: LowerSwitches| {
        let facts = HostFacts {
            null_slot,
            amd,
            ..HostFacts::default()
        };
        validated_with(&native, facts, switches)
    };
    let amd = lowered(true, LowerSwitches::default());
    let own = lowered(true, without("RAVANA_AMD_BUFFER_SLOTS"));
    let other = lowered(false, LowerSwitches::default());
    assert_ne!(amd.finished.container, own.finished.container);
    assert_ne!(amd.finished.container, other.finished.container);
    let held = [
        loaded(1),
        at_byte("buffer_load_dword", STORED, None, 0, 8).to_vec(),
    ]
    .concat();
    let held = table_program(
        &lane_program(&held, &[STORED], None),
        &[(ResourceKind::Srv, 0, 0)],
        false,
    );
    let tabled = |switches: LowerSwitches| {
        let facts = HostFacts {
            null_slot,
            amd: true,
            ..HostFacts::default()
        };
        validated_with(&held, facts, switches).finished.container
    };
    assert_eq!(
        tabled(LowerSwitches::default()),
        tabled(without("RAVANA_AMD_BUFFER_SLOTS"))
    );
    let lanes = lanes();
    for mut gpu in gpus() {
        for (word, read) in [(16, true), (1 << 30, true), (0, false)] {
            let mut strides = vec![0; 64];
            strides[5] = word;
            let ran = lanes_ran_with_strides(
                &mut gpu,
                &amd,
                &[0, 5 * 32],
                (&lanes, 1),
                (&views, &strides),
            );
            for (got, &[_, lane, _, _]) in ran.iter().zip(&lanes) {
                let first = (lane * (word & ((1 << 30) - 1)) / 4) as usize;
                let expected = if read {
                    raw[first..first + 4].to_vec()
                } else {
                    vec![0; 4]
                };
                assert_eq!(got, &expected, "word {word:#x} lane {lane}");
            }
        }
    }
}

/// The program whose heap indices an RX 6000 card's driver needs marked as
/// differing between lanes.
const PER_LANE_PROGRAM: u64 = 0x3E28_EBD6_128B_D351;

/// A program no switch names.
const UNNAMED_PROGRAM: u64 = 0x0123_4567_89AB_CDEF;

/// On an AMD card of RDNA 2 the program `RAVANA_AMD_PER_LANE_HEAPS` names by
/// default marks its heap index, alike in every lane, as differing between
/// lanes: another translation. On RDNA 3, as another program, with the
/// switch at `none` and on another card it keeps the plain one. On WARP
/// and the card both forms read the buffer the slot holds.
#[test]
fn named_programs_mark_heap_indices_per_lane_on_rdna_2() {
    let raw: Vec<u32> = (0..256).map(|dword| 0xC000_0000 | dword).collect();
    let null_slot = 63;
    let views = [
        HeapView {
            slot: 5,
            writable: false,
            held: Held::Buffer(BufferView::Raw, &raw),
        },
        HeapView {
            slot: null_slot,
            writable: false,
            held: Held::Nothing,
        },
    ];
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        smem_offset("s_load_dwordx4", LOADED_DESCRIPTORS, ADDRESS, 0, 1).to_vec(),
        vec![vop1("v_mov_b32", INDEX, vgpr(LOADED + 1))],
        indexed("buffer_load_dwordx4", STORED, INDEX, 0).to_vec(),
    ]
    .concat();
    let native = table_program(&lane_program(&body, &[STORED], None), &[], true);
    let lowered = |amd: bool, rdna: u8, program: u64, switches: LowerSwitches| {
        let facts = HostFacts {
            null_slot,
            amd,
            rdna,
            ..HostFacts::default()
        };
        validated_as(&native, (facts, switches), program)
            .finished
            .container
    };
    let default = LowerSwitches::default;
    let per_lane = lowered(true, 2, PER_LANE_PROGRAM, default());
    let plain = lowered(true, 2, UNNAMED_PROGRAM, default());
    assert_ne!(per_lane, plain);
    assert_eq!(lowered(true, 3, PER_LANE_PROGRAM, default()), plain);
    let none =
        lower_switches(|name| (name == "RAVANA_AMD_PER_LANE_HEAPS").then(|| String::from("none")));
    assert_eq!(lowered(true, 2, PER_LANE_PROGRAM, none), plain);
    assert_eq!(
        lowered(false, 2, PER_LANE_PROGRAM, default()),
        lowered(false, 2, UNNAMED_PROGRAM, default())
    );
    let facts = HostFacts {
        null_slot,
        amd: true,
        rdna: 2,
        ..HostFacts::default()
    };
    let outputs = [
        validated_as(&native, (facts, default()), PER_LANE_PROGRAM),
        validated_as(&native, (facts, default()), UNNAMED_PROGRAM),
    ];
    let lanes = lanes();
    let mut strides = vec![0; 64];
    strides[5] = 16;
    for mut gpu in gpus() {
        for output in &outputs {
            let ran = lanes_ran_with_strides(
                &mut gpu,
                output,
                &[0, 5 * 32],
                (&lanes, 1),
                (&views, &strides),
            );
            for (got, &[_, lane, _, _]) in ran.iter().zip(&lanes) {
                let first = (lane * 4) as usize;
                assert_eq!(got, &raw[first..first + 4], "lane {lane}");
            }
        }
    }
}
