//! The tests of descriptor dwords read as numbers, on WARP and on the
//! card, lowered tidied and untidied, the host's heap holding the views at
//! the slots a descriptor table names. Every lane must store the GFX10
//! fields of a 2D texture's and a 2D array's descriptor rebuilt from the
//! host view, the first half of a texture's loaded alone, a null view's
//! zeros, the height a bit-field extract takes from them, and a raw
//! buffer's record count in elements of its stride; a texture's address
//! dword joined with a number at a branch reads as the number on its path
//! and as 0 on the address's, where its register is dead. On an AMD card a
//! buffer's size takes a handle of its own and stores the same. What is
//! refused gives its reason.

use ravana_d3d::{BufferView, TexelFormat, TextureView};

use super::card::{
    Entry, HeapView, Held, LANES, LOADED, STORED, gpus, gpus_of_wave, lane_program,
    lanes_ran_in_heap, lowered, table_program, validated_with,
};
use super::options::{AmdForms, HostFacts, LowerSwitches};
use super::sized::PRESENT;
use crate::emit::binding::{HostWord, WordKind};
use crate::encode::{LITERAL, int, mimg, mubuf, smem, sop1, sop2, sopc, sopp, vgpr, vop1};
use crate::native::ResourceKind;

/// The heap slot the table starts at.
const TABLE: u32 = 2;

/// The user data: the table's start in the heap, in bytes of console
/// descriptors, at user dword 6.
const USER_DATA: [u32; 8] = [0, 0, 0, 0, 0, 0, TABLE * 32, 0];

/// The SGPRs the table's address is built in.
const ADDRESS: u32 = 12;

/// The first SGPR the descriptors are loaded into, eight each.
const DESCRIPTORS: u32 = 16;

/// The SGPR a bit-field extract writes.
const EXTRACTED: u32 = 40;

/// The VGPRs a lane's texel is made in.
const AT: u32 = 14;

/// The second block of VGPRs stored.
const SECOND: u32 = STORED + 4;

/// The third block of VGPRs stored.
const THIRD: u32 = 18;

/// The width and height of the textures.
const SIDE: u32 = 8;

/// The levels of the textures.
const LEVELS: u32 = 4;

/// The dimension of a 2D texture.
const FLAT: u32 = 1;

/// The dimension of a 2D array.
const ARRAY: u32 = 5;

/// The texels of `layers` layers of each level, four floats a texel, all
/// 0.
fn levels(layers: u32) -> Vec<Vec<u8>> {
    (0..LEVELS)
        .map(|level| {
            let side = SIDE >> level;
            vec![0; usize::try_from(side * side * layers * 16).unwrap()]
        })
        .collect()
}

/// The words loading the descriptors of `count` entries of the table, eight
/// SGPRs each.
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

/// The words moving dwords 1 to 4 of entry `entry`'s descriptor into the
/// four VGPRs from `to`.
fn fields(entry: u32, to: u32) -> Vec<u32> {
    (0..4)
        .map(|dword| vop1("v_mov_b32", to + dword, DESCRIPTORS + 8 * entry + 1 + dword))
        .collect()
}

/// The image load of entry `entry` at the lane's texel into the VGPRs
/// from `data`, of dimension `dim`: the use that says what it is.
fn used_by_image(entry: u32, data: u32, dim: u32) -> Vec<u32> {
    let [head, tail] = mimg("image_load", data, AT, DESCRIPTORS + 8 * entry, 0);
    vec![
        (head & !(0x7 << 3) & !(0xF << 8)) | (dim << 3) | (0x1 << 8),
        tail,
    ]
}

/// The fields a 2D texture of `levels` levels, or a 2D array of `layers`
/// layers where `array`, of [`SIDE`] square, has in dwords 1 to 4.
fn image_fields(levels: u32, layers: u32, array: bool) -> [u32; 4] {
    let (w, h) = (SIDE - 1, SIDE - 1);
    let kind = if array { 13 } else { 9 };
    let depth = if array { layers - 1 } else { 0 };
    [
        (w << 30) | PRESENT,
        ((w >> 2) & 0x3FFF) | (h << 14),
        0xFAC | ((levels - 1) << 16) | (kind << 28),
        depth,
    ]
}

/// Checks that every lane of `body` through a table of `entries`, the heap
/// holding `views`, stores `expected` from three blocks of VGPRs.
fn check(body: &[u32], entries: &[Entry], views: &[HeapView<'_>], expected: [u32; 12]) {
    let words = lane_program(body, &[STORED, SECOND, THIRD], None);
    let native = table_program(&words, entries, false);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [0, lane, 0, 0]).collect();
    for mut gpu in gpus() {
        let ran = lanes_ran_in_heap(&mut gpu, &output, &USER_DATA, (&lanes, 3), views);
        for (got, lane) in ran.iter().zip(0..) {
            assert_eq!(got.as_slice(), expected.as_slice(), "lane {lane}");
        }
    }
}

/// The sizes of a 2D texture of four levels and a 2D array of two layers,
/// their dwords 1 to 4 as an image load uses them, and the height a
/// bit-field extract of dword 2 takes.
#[test]
fn image_sizes_read_as_numbers() {
    let flat = levels(1);
    let layered = levels(2);
    let views = [
        HeapView {
            slot: TABLE,
            writable: false,
            held: Held::Levels(
                TexelFormat::Rgba32Float,
                [SIDE, SIDE, 1],
                TextureView::Single,
                &flat,
            ),
        },
        HeapView {
            slot: TABLE + 1,
            writable: false,
            held: Held::Levels(
                TexelFormat::Rgba32Float,
                [SIDE, SIDE, 2],
                TextureView::Array,
                &layered,
            ),
        },
    ];
    let entries = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 0)];
    let body = [
        loaded(2),
        vec![
            vop1("v_mov_b32", AT, int(0)),
            vop1("v_mov_b32", AT + 1, int(0)),
            vop1("v_mov_b32", AT + 2, int(0)),
        ],
        used_by_image(0, THIRD + 2, FLAT),
        used_by_image(1, THIRD + 3, ARRAY),
        fields(0, STORED),
        fields(1, SECOND),
        vec![
            sop2("s_bfe_u32", EXTRACTED, DESCRIPTORS + 2, LITERAL),
            0x0010_000E,
            sop2("s_add_u32", EXTRACTED, EXTRACTED, int(1)),
            vop1("v_mov_b32", THIRD, EXTRACTED),
            vop1("v_mov_b32", THIRD + 1, vgpr(LOADED)),
            vop1("v_mov_b32", THIRD + 2, int(0)),
            vop1("v_mov_b32", THIRD + 3, int(0)),
        ],
    ]
    .concat();
    let mut expected = [0; 12];
    expected[..4].copy_from_slice(&image_fields(LEVELS, 1, false));
    expected[4..8].copy_from_slice(&image_fields(LEVELS, 2, true));
    expected[8] = SIDE;
    check(&body, &entries, &views, expected);
}

/// A raw buffer's record count, read from dword 2 as a buffer load uses
/// it: its bytes over its table entry's stride of 16.
#[test]
fn buffer_record_count_read_as_a_number() {
    let dwords: Vec<u32> = (0..64).collect();
    let views = [HeapView {
        slot: TABLE,
        writable: false,
        held: Held::Buffer(BufferView::Raw, &dwords),
    }];
    let entries = [(ResourceKind::Srv, 0, 16)];
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        smem("s_load_dwordx4", DESCRIPTORS, ADDRESS, 0).to_vec(),
        mubuf("buffer_load_dword", THIRD, LOADED, DESCRIPTORS, int(0), 0).to_vec(),
        vec![
            vop1("v_mov_b32", STORED, DESCRIPTORS + 2),
            vop1("v_mov_b32", THIRD, int(0)),
        ],
    ]
    .concat();
    check(
        &body,
        &entries,
        &views,
        [16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    );
}

/// On an AMD card a raw buffer's record count is read through a handle of
/// its own, its index apart from the loads' handle's: another program,
/// which stores the same count, over its entry's stride of 16, on WARP
/// and the card.
#[test]
fn buffer_record_count_through_a_handle_of_its_own() {
    let dwords: Vec<u32> = (0..64).collect();
    let views = [HeapView {
        slot: TABLE,
        writable: false,
        held: Held::Buffer(BufferView::Raw, &dwords),
    }];
    let entries = [(ResourceKind::Srv, 0, 16)];
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        smem("s_load_dwordx4", DESCRIPTORS, ADDRESS, 0).to_vec(),
        mubuf("buffer_load_dword", THIRD, LOADED, DESCRIPTORS, int(0), 0).to_vec(),
        vec![
            vop1("v_mov_b32", STORED, DESCRIPTORS + 2),
            vop1("v_mov_b32", THIRD, int(0)),
        ],
    ]
    .concat();
    let words = lane_program(&body, &[STORED, SECOND, THIRD], None);
    let native = table_program(&words, &entries, false);
    let plain = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let amd = HostFacts {
        amd: true,
        ..HostFacts::default()
    };
    let own = validated_with(&native, amd, LowerSwitches::default());
    assert_ne!(own.finished.container, plain.finished.container);
    let left = LowerSwitches {
        amd: AmdForms::ALL.without(AmdForms::SIZE_HANDLES),
        ..LowerSwitches::default()
    };
    let shared = validated_with(&native, amd, left);
    assert_eq!(shared.finished.container, plain.finished.container);
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [0, lane, 0, 0]).collect();
    for mut gpu in gpus() {
        let ran = lanes_ran_in_heap(&mut gpu, &own, &USER_DATA, (&lanes, 3), &views);
        for (got, lane) in ran.iter().zip(0..) {
            assert_eq!(got[0], 16, "lane {lane}");
        }
    }
}

/// The sizes of descriptors nothing uses: a 2D texture's dwords 1 to 3,
/// and a raw buffer's record count over its entry's stride of 16.
#[test]
fn sizes_of_descriptors_nothing_uses() {
    let flat = levels(1);
    let dwords: Vec<u32> = (0..64).collect();
    let views = [
        HeapView {
            slot: TABLE,
            writable: false,
            held: Held::Levels(
                TexelFormat::Rgba32Float,
                [SIDE, SIDE, 1],
                TextureView::Single,
                &flat,
            ),
        },
        HeapView {
            slot: TABLE + 1,
            writable: false,
            held: Held::Buffer(BufferView::Raw, &dwords),
        },
    ];
    let entries = [(ResourceKind::Srv, 0, 0), (ResourceKind::Srv, 8, 16)];
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        smem("s_load_dwordx8", DESCRIPTORS, ADDRESS, 0).to_vec(),
        smem("s_load_dwordx4", DESCRIPTORS + 8, ADDRESS, 32).to_vec(),
        (1..4)
            .map(|dword| vop1("v_mov_b32", STORED + dword - 1, DESCRIPTORS + dword))
            .collect(),
        vec![
            vop1("v_mov_b32", STORED + 3, DESCRIPTORS + 10),
            vop1("v_mov_b32", SECOND, int(0)),
            vop1("v_mov_b32", SECOND + 1, int(0)),
            vop1("v_mov_b32", SECOND + 2, int(0)),
            vop1("v_mov_b32", SECOND + 3, int(0)),
        ],
        (0..4)
            .map(|dword| vop1("v_mov_b32", THIRD + dword, int(0)))
            .collect(),
    ]
    .concat();
    let [first, second, third, _] = image_fields(LEVELS, 1, false);
    let mut expected = [0; 12];
    expected[..4].copy_from_slice(&[first, second, third, 16]);
    check(&body, &entries, &views, expected);
}

/// The first half of a 2D texture's descriptor nothing uses, four dwords
/// as the compiler loads them to take the sizes alone, dwords 1 to 3 read:
/// they hold the texture's fields as the whole descriptor's do, and a 1x1
/// texture's dword 1 is not 0, as programs tell a null descriptor by it;
/// where the slot holds no view, every dword read is 0, as the console's
/// null descriptor is.
#[test]
fn first_halves_of_texture_descriptors_and_null_views() {
    let flat = levels(1);
    let single = [vec![0; 16]];
    let views = [
        HeapView {
            slot: TABLE,
            writable: false,
            held: Held::Levels(
                TexelFormat::Rgba32Float,
                [SIDE, SIDE, 1],
                TextureView::Single,
                &flat,
            ),
        },
        HeapView {
            slot: TABLE + 1,
            writable: false,
            held: Held::Levels(
                TexelFormat::Rgba32Float,
                [1, 1, 1],
                TextureView::Single,
                &single,
            ),
        },
        HeapView {
            slot: TABLE + 2,
            writable: false,
            held: Held::Nothing,
        },
    ];
    let entries = [
        (ResourceKind::Srv, 0, 0),
        (ResourceKind::Srv, 8, 0),
        (ResourceKind::Srv, 16, 0),
    ];
    let moves = [
        (STORED, 1),
        (STORED + 1, 2),
        (STORED + 2, 3),
        (STORED + 3, 9),
        (SECOND, 10),
        (SECOND + 1, 11),
        (SECOND + 2, 17),
        (SECOND + 3, 19),
        (THIRD, 18),
    ];
    let body = [
        vec![
            sop1("s_mov_b32", ADDRESS, 6),
            sop1("s_mov_b32", ADDRESS + 1, int(0)),
        ],
        (0..3)
            .flat_map(|entry| {
                smem(
                    "s_load_dwordx4",
                    DESCRIPTORS + 8 * entry,
                    ADDRESS,
                    32 * entry,
                )
            })
            .collect(),
        moves
            .iter()
            .map(|&(to, dword)| vop1("v_mov_b32", to, DESCRIPTORS + dword))
            .collect(),
        (1..4)
            .map(|place| vop1("v_mov_b32", THIRD + place, int(0)))
            .collect(),
    ]
    .concat();
    let [first, second, third, _] = image_fields(LEVELS, 1, false);
    let small = [PRESENT, 0, 0xFAC | (9 << 28)];
    let expected = [
        first, second, third, small[0], small[1], small[2], 0, 0, 0, 0, 0, 0,
    ];
    check(&body, &entries, &views, expected);
}

/// A texture's address read as a number, which the host has no value
/// for where the texture is used, is refused; a texture's depth nothing
/// uses the descriptor to tell is read as the title wrote it into its
/// heap, at the table's title address the host gives.
#[test]
fn refuses_descriptor_dwords_without_a_value() {
    let entries = [(ResourceKind::Srv, 0, 0)];
    let used = [
        loaded(1),
        used_by_image(0, THIRD, FLAT),
        vec![vop1("v_mov_b32", STORED, DESCRIPTORS)],
    ]
    .concat();
    let words = lane_program(&used, &[STORED], None);
    let refusal = lowered(&table_program(&words, &entries, false), false).unwrap_err();
    assert_eq!(
        refusal.reason,
        "a descriptor's address or format read as data"
    );
    let unused = [loaded(1), vec![vop1("v_mov_b32", STORED, DESCRIPTORS + 4)]].concat();
    let words = lane_program(&unused, &[STORED], None);
    let output = lowered(&table_program(&words, &entries, false), false).unwrap();
    let kinds: Vec<WordKind> = output.user_data.iter().map(|word| word.kind).collect();
    for word in [HostWord::TableAddressLow, HostWord::TableAddressHigh] {
        assert!(kinds.contains(&WordKind::Host(word)), "{word:?}");
    }
}

/// A 2D texture's address dword, which the host has no value for, joined
/// with 7 at a branch on root constant 0, the join read after: compiled
/// code joins numbers only with numbers, so the address's register is dead
/// on its path and the program lowers, each lane storing 7 where the
/// constant takes the branch that sets it and 0 where it does not.
#[test]
fn stale_dwords_meeting_numbers_read_as_0() {
    let flat = levels(1);
    let views = [HeapView {
        slot: TABLE,
        writable: false,
        held: Held::Levels(
            TexelFormat::Rgba32Float,
            [SIDE, SIDE, 1],
            TextureView::Single,
            &flat,
        ),
    }];
    let entries = [(ResourceKind::Srv, 0, 0)];
    let body = [
        loaded(1),
        vec![
            vop1("v_mov_b32", AT, int(0)),
            vop1("v_mov_b32", AT + 1, int(0)),
            vop1("v_mov_b32", AT + 2, int(0)),
        ],
        used_by_image(0, THIRD, FLAT),
        vec![
            sopc("s_cmp_eq_u32", 0, int(0)),
            sopp("s_cbranch_scc1", 1),
            sop1("s_mov_b32", DESCRIPTORS, int(7)),
            vop1("v_mov_b32", STORED, DESCRIPTORS),
        ],
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &entries, false);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [0, lane, 0, 0]).collect();
    for (constant, expected) in [(1, 7), (0, 0)] {
        let mut user_data = USER_DATA;
        user_data[0] = constant;
        for mut gpu in gpus() {
            let ran = lanes_ran_in_heap(&mut gpu, &output, &user_data, (&lanes, 1), &views);
            for (got, lane) in ran.iter().zip(0..) {
                assert_eq!(got[0], expected, "lane {lane}, constant {constant}");
            }
        }
    }
}

/// The SGPR code of `EXEC`'s low dword.
const EXEC_LOW: u32 = 126;

/// The SGPR `EXEC` is saved in around the mask's use.
const AROUND: u32 = 50;

/// A 2D texture's first dword taking the register a lane mask holds on the
/// other side of a branch on root constant 0, the join then narrowing
/// `EXEC`: compiled code joins masks only with masks, so the register is
/// dead as a mask on the path that loads the descriptor, and the program
/// lowers; where the constant skips the load every lane stores 1, and
/// where it takes the load, a path whose mask is dead, none does.
#[test]
fn stale_dwords_meeting_masks_are_dead() {
    let flat = levels(1);
    let views = [HeapView {
        slot: TABLE,
        writable: false,
        held: Held::Levels(
            TexelFormat::Rgba32Float,
            [SIDE, SIDE, 1],
            TextureView::Single,
            &flat,
        ),
    }];
    let entries = [(ResourceKind::Srv, 0, 0)];
    let skipped = [loaded(1), used_by_image(0, THIRD, FLAT)].concat();
    let body = [
        vec![
            sop1("s_mov_b32", DESCRIPTORS, EXEC_LOW),
            vop1("v_mov_b32", STORED, int(0)),
            vop1("v_mov_b32", AT, int(0)),
            vop1("v_mov_b32", AT + 1, int(0)),
            vop1("v_mov_b32", AT + 2, int(0)),
            sopc("s_cmp_eq_u32", 0, int(0)),
            sopp("s_cbranch_scc1", i16::try_from(skipped.len()).unwrap()),
        ],
        skipped,
        vec![
            sop1("s_and_saveexec_b32", AROUND, DESCRIPTORS),
            vop1("v_mov_b32", STORED, int(1)),
            sop1("s_mov_b32", EXEC_LOW, AROUND),
        ],
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = table_program(&words, &entries, false);
    let output = validated_with(&native, HostFacts::default(), LowerSwitches::default());
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [0, lane, 0, 0]).collect();
    for (constant, expected) in [(0, 1), (1, 0)] {
        let mut user_data = USER_DATA;
        user_data[0] = constant;
        for mut gpu in gpus_of_wave(32) {
            let ran = lanes_ran_in_heap(&mut gpu, &output, &user_data, (&lanes, 1), &views);
            for (got, lane) in ran.iter().zip(0..) {
                assert_eq!(got[0], expected, "lane {lane}, constant {constant}");
            }
        }
    }
}
