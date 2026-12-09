//! The local data share tests, a group of one 32-lane wave with 512 bytes
//! of LDS, lowered tidied and untidied. On WARP and on the card every lane
//! must store what it reads of the dwords the group wrote before a
//! barrier: its neighbour's dword, pairs at two offsets and 64 dwords
//! apart, a 128-bit read; bytes and halves read whole, signed and into
//! either half; what each atomic returns and makes on a dword of its own,
//! a compare-store, and a counter every lane adds to; float maxima and
//! minima as the console picks them; 0 for reads past the LDS, where writes
//! are dropped. On hosts of 32-lane waves, what swizzles and back-permutes
//! read of other lanes.

use super::card::{
    Around, DESCRIPTOR, LANES, LOADED, STORED, UAV_VIEW, descriptor, gpus, gpus_of_wave,
    lane_program, lanes_ran, lowered, lowered_with, ran, validated, validated_with, viewing,
};
use super::global_tests::{console_pick, pick_cases};
use super::options::{HostFacts, LowerSwitches};
use crate::emit::switches::lower_switches;
use crate::encode::{LITERAL, ds, int, mubuf, sopp, vgpr, vop1, vop2, vopc};
use crate::native;

/// The bytes of LDS the program has.
const LDS_BYTES: u32 = 512;

/// The second block of VGPRs stored.
const SECOND: u32 = STORED + 4;

/// The bytes of group memory the shadow-mask denoiser's record names,
/// short of the 512-byte granule the console allocates and its code
/// reaches into.
const RECORDED: u32 = 88;

/// The third block of VGPRs stored.
const THIRD: u32 = 16;

/// The VGPR a lane's byte is made in.
const BYTE: u32 = 20;

/// The VGPR a second byte is made in.
const OTHER: u32 = 21;

/// The VGPR of the lane's value.
const VALUE: u32 = LOADED + 1;

/// The VGPR of the lane's data.
const DATA: u32 = LOADED + 2;

/// The DS instruction `name` into `destination` where it returns, at
/// address VGPR `address`, of data VGPRs `data`, at `offset`, a second
/// offset in its high byte.
fn data_share(
    name: &str,
    [destination, address]: [u32; 2],
    data: [u32; 2],
    offset: u32,
) -> Vec<u32> {
    let [head, tail] = ds(name, destination, address, offset);
    vec![head, tail | (data[0] << 8) | (data[1] << 16)]
}

/// The value of lane `lane`, modulo the wave.
const fn value(lane: u32) -> u32 {
    (lane % LANES).wrapping_mul(0x9E37_79B9) ^ 0x0F0F_8F8F
}

/// The data of lane `lane`.
const fn data(lane: u32) -> u32 {
    lane.wrapping_mul(0x85EB_CA6B).rotate_left(11)
}

/// The lanes: the lane, its value, its data, and 0.
fn lanes() -> Vec<[u32; 4]> {
    (0..LANES)
        .map(|lane| [lane, value(lane), data(lane), 0])
        .collect()
}

/// The words making a lane's dword byte, its lane times 4.
fn byte_of_lane() -> u32 {
    vop2("v_lshlrev_b32", BYTE, int(2), LOADED)
}

/// Checks that every lane of `body`, the blocks from `stored` stored,
/// stores what `expected` gives of its lane, on `gpus`.
fn check(
    body: &[u32],
    stored: &[u32],
    gpus: Vec<ravana_d3d::Gpu>,
    expected: impl Fn(u32) -> Vec<u32>,
) {
    let output = validated(&program(body, stored));
    let lanes = lanes();
    for mut gpu in gpus {
        let ran = lanes_ran(&mut gpu, &output, [0; 4], &lanes, stored.len());
        for (got, lane) in ran.iter().zip(0..) {
            assert_eq!(got, &expected(lane), "lane {lane}");
        }
    }
}

/// The lane program of `body`, storing the blocks from `stored`, with
/// the LDS.
fn program(body: &[u32], stored: &[u32]) -> native::Program {
    let words = lane_program(body, stored, None);
    let mut program = viewing(&words, UAV_VIEW, LANES);
    program.lds_bytes = LDS_BYTES;
    program
}

/// Each lane writes its value at its dword and 32 on, and its lane 64 on
/// by a stride-64 pair; after a barrier it reads its neighbour's dword, a
/// pair 2 and 5 dwords on, its quad's four dwords at once, and the pair 64
/// dwords apart.
#[test]
fn dwords_written_then_read_after_a_barrier() {
    let body = [
        vec![
            byte_of_lane(),
            vop2("v_add_nc_u32", OTHER, int(4), BYTE),
            vop2("v_and_b32", OTHER, LITERAL, OTHER),
            0x7F,
            vop1("v_mov_b32", THIRD + 2, int(0)),
            vop1("v_mov_b32", THIRD + 3, int(0)),
        ],
        data_share("ds_write2_b32", [0, BYTE], [VALUE, VALUE], 32 << 8),
        data_share("ds_write2st64_b32", [0, BYTE], [LOADED, VALUE], 1),
        vec![sopp("s_barrier", 0)],
        data_share("ds_read_b32", [STORED, OTHER], [0, 0], 0),
        data_share("ds_read2_b32", [STORED + 1, BYTE], [0, 0], 2 | (5 << 8)),
        vec![vop2("v_and_b32", OTHER, LITERAL, BYTE), !0xF],
        data_share("ds_read_b128", [SECOND, OTHER], [0, 0], 0),
        data_share("ds_read2st64_b32", [THIRD, BYTE], [0, 0], 1),
    ]
    .concat();
    check(&body, &[STORED, SECOND, THIRD], gpus(), |lane| {
        let quad = lane & !3;
        vec![
            value(lane + 1),
            value(lane + 2),
            value(lane + 5),
            0,
            value(quad),
            value(quad + 1),
            value(quad + 2),
            value(quad + 3),
            lane,
            value(lane),
            0,
            0,
        ]
    });
}

/// Each lane writes its lane as the byte at its lane, its value's low and
/// high halves as halves 64 and 192 bytes on, and its value's low byte at
/// 256 on; after a barrier it reads the byte, the low half signed, the
/// high half into a dword's high half and the signed byte into its low
/// half.
#[test]
fn bytes_and_halves() {
    let body = [
        vec![
            vop2("v_lshlrev_b32", OTHER, int(1), LOADED),
            vop1("v_mov_b32", STORED + 2, LITERAL),
            0x1234_5678,
            vop1("v_mov_b32", STORED + 3, LITERAL),
            0xABCD_0000,
        ],
        data_share("ds_write_b8", [0, LOADED], [LOADED, 0], 0),
        data_share("ds_write_b16", [0, OTHER], [VALUE, 0], 64),
        data_share("ds_write_b16_d16_hi", [0, OTHER], [VALUE, 0], 192),
        data_share("ds_write_b8", [0, LOADED], [VALUE, 0], 256),
        vec![sopp("s_barrier", 0)],
        data_share("ds_read_u8", [STORED, LOADED], [0, 0], 0),
        data_share("ds_read_i16", [STORED + 1, OTHER], [0, 0], 64),
        data_share("ds_read_u16_d16_hi", [STORED + 2, OTHER], [0, 0], 192),
        data_share("ds_read_i8_d16", [STORED + 3, LOADED], [0, 0], 256),
    ]
    .concat();
    check(&body, &[STORED], gpus(), |lane| {
        let own = value(lane);
        let [first, second, ..] = own.to_le_bytes();
        let low = i32::from(i16::from_le_bytes([first, second]));
        let byte = i32::from(i8::from_le_bytes([first]));
        vec![
            lane,
            low.cast_unsigned(),
            0x5678 | (own & 0xFFFF_0000),
            0xABCD_0000 | (byte.cast_unsigned() & 0xFFFF),
        ]
    });
}

/// What an LDS atomic makes of the old dword and the data.
type Made = fn(u32, u32) -> u32;

/// The atomics that return, each with what it makes.
const ATOMICS: [(&str, Made); 10] = [
    ("ds_add_rtn_u32", u32::wrapping_add),
    ("ds_sub_rtn_u32", u32::wrapping_sub),
    ("ds_and_rtn_b32", |old, data| old & data),
    ("ds_or_rtn_b32", |old, data| old | data),
    ("ds_xor_rtn_b32", |old, data| old ^ data),
    ("ds_min_rtn_i32", |old, data| {
        old.cast_signed().min(data.cast_signed()).cast_unsigned()
    }),
    ("ds_max_rtn_i32", |old, data| {
        old.cast_signed().max(data.cast_signed()).cast_unsigned()
    }),
    ("ds_min_rtn_u32", u32::min),
    ("ds_max_rtn_u32", u32::max),
    ("ds_wrxchg_rtn_b32", |_, data| data),
];

/// Each atomic on a dword of the lane's own, its value there first,
/// returns the value, and a read after it gives what it made.
#[test]
fn atomics_return_and_make_their_values() {
    for (name, made) in ATOMICS {
        let body = [
            vec![byte_of_lane()],
            data_share("ds_write_b32", [0, BYTE], [VALUE, 0], 0),
            data_share(name, [STORED, BYTE], [DATA, 0], 0),
            data_share("ds_read_b32", [STORED + 1, BYTE], [0, 0], 0),
        ]
        .concat();
        check(&body, &[STORED], gpus(), |lane| {
            vec![value(lane), made(value(lane), data(lane)), 0, 0]
        });
    }
}

/// A compare-store with the lane's value as the comparand in even lanes
/// and its data in odd ones puts the data in where it matches; a counter
/// every lane adds 1 to returns each count once.
#[test]
fn compare_store_and_a_counter() {
    let body = [
        vec![
            byte_of_lane(),
            vop2("v_and_b32", OTHER, int(1), LOADED),
            vopc("v_cmp_eq_u32", int(0), OTHER),
            vop2("v_cndmask_b32", OTHER, vgpr(DATA), VALUE),
            vop1("v_mov_b32", STORED + 2, int(0)),
            vop1("v_mov_b32", STORED + 3, int(1)),
        ],
        data_share("ds_write_b32", [0, BYTE], [VALUE, 0], 0),
        data_share("ds_write_b32", [0, STORED + 2], [STORED + 2, 0], 256),
        vec![sopp("s_barrier", 0)],
        data_share("ds_cmpst_rtn_b32", [STORED, BYTE], [OTHER, DATA], 0),
        data_share("ds_read_b32", [STORED + 1, BYTE], [0, 0], 0),
        data_share(
            "ds_add_rtn_u32",
            [STORED + 2, STORED + 2],
            [STORED + 3, 0],
            256,
        ),
        vec![vop1("v_mov_b32", STORED + 3, int(0))],
    ]
    .concat();
    let output = validated(&program(&body, &[STORED]));
    let lanes = lanes();
    for mut gpu in gpus() {
        let ran = lanes_ran(&mut gpu, &output, [0; 4], &lanes, 1);
        let mut counts = Vec::new();
        for (got, lane) in ran.iter().zip(0..) {
            let comparand = if lane & 1 == 0 {
                value(lane)
            } else {
                data(lane)
            };
            let made = if comparand == value(lane) {
                data(lane)
            } else {
                value(lane)
            };
            assert_eq!(got[..2], [value(lane), made], "lane {lane}");
            counts.push(got[2]);
        }
        counts.sort_unstable();
        assert_eq!(counts, (0..LANES).collect::<Vec<_>>());
    }
}

/// Reads past the LDS give 0, a 64-bit read across its end its last dword
/// then 0, and a write past it is dropped.
#[test]
fn accesses_past_the_end() {
    let body = [
        vec![
            byte_of_lane(),
            vop1("v_mov_b32", OTHER, LITERAL),
            LDS_BYTES - 4,
        ],
        data_share("ds_write_b32", [0, OTHER], [VALUE, 0], 0),
        data_share("ds_write_b32", [0, BYTE], [VALUE, 0], LDS_BYTES),
        vec![sopp("s_barrier", 0)],
        data_share("ds_read_b32", [STORED, BYTE], [0, 0], LDS_BYTES),
        data_share("ds_read_b64", [STORED + 1, OTHER], [0, 0], 0),
    ]
    .concat();
    let output = validated(&program(&body, &[STORED]));
    let lanes = lanes();
    for mut gpu in gpus() {
        let ran = lanes_ran(&mut gpu, &output, [0; 4], &lanes, 1);
        let last = ran[0][1];
        assert!(lanes.iter().any(|lane| lane[1] == last));
        for (got, lane) in ran.iter().zip(0..) {
            assert_eq!(got, &[0, last, 0, 0], "lane {lane}");
        }
    }
}

/// Swizzles in quads and by masks, and a back-permute 3 lanes on, read
/// other lanes' values.
#[test]
fn swizzles_and_back_permutes() {
    let quads = 0x8000 | 0x1B;
    let masks = 0x1F | (0x10 << 10);
    let body = [
        data_share("ds_swizzle_b32", [STORED, VALUE], [0, 0], quads),
        data_share("ds_swizzle_b32", [STORED + 1, VALUE], [0, 0], masks),
        vec![
            vop2("v_add_nc_u32", OTHER, int(3), LOADED),
            vop2("v_lshlrev_b32", OTHER, int(2), OTHER),
        ],
        data_share("ds_bpermute_b32", [STORED + 2, OTHER], [VALUE, 0], 0),
    ]
    .concat();
    check(&body, &[STORED], gpus_of_wave(LANES), |lane| {
        vec![
            value((lane & !3) | (3 - (lane & 3))),
            value(lane ^ 16),
            value(lane + 3),
            0,
        ]
    });
}

/// What the LDS refuses, by reason: an access of a program without LDS,
/// and an operation the lowering does not take.
#[test]
fn refuses_what_it_does_not_take() {
    let read = data_share("ds_read_b32", [STORED, LOADED], [0, 0], 0);
    let words = lane_program(&read, &[STORED], None);
    let refusal = lowered(&viewing(&words, UAV_VIEW, LANES), false).unwrap_err();
    assert_eq!(refusal.reason, "LDS the program does not allocate");
    let increment = data_share("ds_inc_rtn_u32", [STORED, LOADED], [VALUE, 0], 0);
    let refusal = lowered(&program(&increment, &[STORED]), false).unwrap_err();
    assert_eq!(refusal.reason, "an LDS operation");
}

/// Spec 11 3.21.6: a float maximum and a minimum returning, each lane on a
/// dword of its own holding the case's first value, with the second as
/// data, return the dword seen and leave the console's pick, for ordered
/// pairs both ways, signed zeros, infinities, quiet and signalling NaNs in
/// either place and subnormals.
#[test]
fn float_extremes_pick_as_the_console() {
    let cases = pick_cases();
    let body = [
        vec![byte_of_lane()],
        data_share("ds_write_b32", [0, BYTE], [VALUE, 0], 0),
        data_share("ds_write_b32", [0, BYTE], [VALUE, 0], 128),
        data_share("ds_max_rtn_f32", [STORED, BYTE], [DATA, 0], 0),
        data_share("ds_read_b32", [STORED + 1, BYTE], [0, 0], 0),
        data_share("ds_min_rtn_f32", [STORED + 2, BYTE], [DATA, 0], 128),
        data_share("ds_read_b32", [STORED + 3, BYTE], [0, 0], 128),
    ]
    .concat();
    let output = validated(&program(&body, &[STORED]));
    let lanes: Vec<[u32; 4]> = (0..LANES)
        .zip(&cases)
        .map(|(lane, &(seen, data))| [lane, seen, data, 0])
        .collect();
    for mut gpu in gpus() {
        let ran = lanes_ran(&mut gpu, &output, [0; 4], &lanes, 1);
        for (lane, (got, &(seen, data))) in ran.iter().zip(&cases).enumerate() {
            let expected = [
                seen,
                console_pick(seen, data, true),
                seen,
                console_pick(seen, data, false),
            ];
            assert_eq!(
                got.as_slice(),
                expected.as_slice(),
                "lane {lane}: {seen:#x} and {data:#x}"
            );
        }
    }
}

/// The threads of the group whose float maxima and minima meet on one
/// dword: two host waves of 32.
const MEETING_THREADS: u32 = 64;

/// Spec 12 8.11, the float maximum and minimum are atomic across 64
/// threads: every thread of a group of two waves puts its own value, 1.5
/// times its id less 10, into one dword by a maximum and another by a
/// minimum, neither returning, after the dwords are set to -100 and 100;
/// after a barrier every thread reads the greatest and the least.
#[test]
fn float_extremes_meet_on_one_dword() {
    let words = [
        descriptor(Around::Plain),
        vec![
            vop1("v_cvt_f32_u32", BYTE, vgpr(0)),
            vop2("v_mul_f32", BYTE, LITERAL, BYTE),
            1.5_f32.to_bits(),
            vop2("v_add_f32", BYTE, LITERAL, BYTE),
            (-10.0_f32).to_bits(),
            vop1("v_mov_b32", OTHER, int(0)),
            vop1("v_mov_b32", STORED, LITERAL),
            (-100.0_f32).to_bits(),
            vop1("v_mov_b32", STORED + 1, LITERAL),
            100.0_f32.to_bits(),
        ],
        data_share("ds_write_b32", [0, OTHER], [STORED, 0], 0),
        data_share("ds_write_b32", [0, OTHER], [STORED + 1, 0], 4),
        vec![sopp("s_barrier", 0)],
        data_share("ds_max_f32", [0, OTHER], [BYTE, 0], 0),
        data_share("ds_min_f32", [0, OTHER], [BYTE, 0], 4),
        vec![sopp("s_barrier", 0)],
        data_share("ds_read2_b32", [STORED, OTHER], [0, 0], 1 << 8),
        vec![vop2("v_lshlrev_b32", OTHER, int(3), 0)],
        mubuf("buffer_store_dwordx2", STORED, OTHER, DESCRIPTOR, int(0), 0).to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat();
    let mut native = viewing(&words, UAV_VIEW, MEETING_THREADS);
    native.lds_bytes = LDS_BYTES;
    let output = validated(&native);
    let values: Vec<f32> = (0..MEETING_THREADS)
        .map(|thread| f32::from(u16::try_from(thread).unwrap()) * 1.5 - 10.0)
        .collect();
    let greatest = values.iter().copied().fold(-100.0_f32, f32::max);
    let least = values.iter().copied().fold(100.0_f32, f32::min);
    let start = vec![0; 2 * MEETING_THREADS as usize];
    for mut gpu in gpus() {
        let after = ran(&mut gpu, &output, &[0; 8], &start);
        for (thread, pair) in after.chunks(2).enumerate() {
            assert_eq!(
                pair,
                [greatest.to_bits(), least.to_bits()],
                "thread {thread}"
            );
        }
    }
}

/// The switches with LDS places known inside going untested where
/// `known`.
fn knowing(known: bool) -> LowerSwitches {
    LowerSwitches {
        lds_inside: known,
        ..LowerSwitches::default()
    }
}

/// Each lane writes its value at its thread's dword and its data 32
/// dwords on, places made from its thread's id, and after a barrier reads
/// its neighbour's value and data, wrapping round the wave, and its own
/// pair: every place known inside the LDS.
fn known_places() -> Vec<u32> {
    [
        vec![
            vop2("v_lshlrev_b32", BYTE, int(2), 0),
            vop2("v_add_nc_u32", OTHER, int(4), BYTE),
            vop2("v_and_b32", OTHER, LITERAL, OTHER),
            0x7F,
        ],
        data_share("ds_write_b32", [0, BYTE], [VALUE, 0], 0),
        data_share("ds_write_b32", [0, BYTE], [DATA, 0], 128),
        vec![sopp("s_barrier", 0)],
        data_share("ds_read_b32", [STORED, OTHER], [0, 0], 0),
        data_share("ds_read2_b32", [STORED + 1, BYTE], [0, 0], 32 << 8),
        data_share("ds_read_b32", [STORED + 3, OTHER], [0, 0], 128),
    ]
    .concat()
}

/// Places known inside the LDS read and write as tested ones do, on WARP
/// and the card, and make a smaller program.
#[test]
fn places_known_inside_go_untested() {
    let native = program(&known_places(), &[STORED]);
    let lanes = lanes();
    for known in [true, false] {
        let output = validated_with(&native, HostFacts::default(), knowing(known));
        for mut gpu in gpus() {
            let ran = lanes_ran(&mut gpu, &output, [0; 4], &lanes, 1);
            for (got, lane) in ran.iter().zip(0..) {
                let next = (lane + 1) % LANES;
                assert_eq!(
                    got,
                    &[value(next), value(lane), data(lane), data(next)],
                    "known {known}, lane {lane}"
                );
            }
        }
    }
    let size = |known| {
        lowered_with(&native, false, HostFacts::default(), knowing(known))
            .unwrap()
            .finished
            .container
            .len()
    };
    assert!(size(true) < size(false), "{} {}", size(true), size(false));
}

/// Places known inside go untested unless `RAVANA_LDS_INSIDE` is `0`.
#[test]
fn known_places_are_on_unless_switched_off() {
    assert!(LowerSwitches::default().lds_inside);
    assert!(lower_switches(|_| None).lds_inside);
    let off = lower_switches(|name| (name == "RAVANA_LDS_INSIDE").then(|| String::from("0")));
    assert!(!off.lds_inside);
}

/// A compute program's group memory is its allocation in 512-byte
/// granules, never less than its record names.
#[test]
fn allocations_round_to_granules() {
    let mut native = program(&[], &[STORED]);
    let cases = [
        (0, 0),
        (RECORDED, LDS_BYTES),
        (LDS_BYTES, LDS_BYTES),
        (513, 1024),
    ];
    for (recorded, allocated) in cases {
        native.lds_bytes = recorded;
        assert_eq!(native.lds_allocated(), allocated, "{recorded}");
    }
}

/// A compute program whose record names fewer bytes of group memory than
/// the console allocates, 88 as the shadow-mask denoiser's: each lane
/// writes its value 88 bytes in plus its dword, past the record's bytes but
/// inside the 512-byte granule, and after a barrier reads its own and its
/// neighbour's back, and its own 512 bytes in, past the allocation, as 0;
/// with the switch off every place past the record's bytes reads 0 and
/// takes no write, as before.
#[test]
fn group_memory_reaches_the_allocation() {
    let body = [
        vec![
            byte_of_lane(),
            vop2("v_add_nc_u32", OTHER, int(4), BYTE),
            vop2("v_and_b32", OTHER, LITERAL, OTHER),
            0x7F,
        ],
        data_share("ds_write_b32", [0, BYTE], [VALUE, 0], RECORDED),
        vec![sopp("s_barrier", 0)],
        data_share("ds_read_b32", [STORED, BYTE], [0, 0], RECORDED),
        data_share("ds_read_b32", [STORED + 1, OTHER], [0, 0], RECORDED),
        data_share("ds_read_b32", [STORED + 2, BYTE], [0, 0], LDS_BYTES),
    ]
    .concat();
    let mut native = program(&body, &[STORED]);
    native.lds_bytes = RECORDED;
    let lanes = lanes();
    for allocated in [true, false] {
        let switches = LowerSwitches {
            lds_allocation: allocated,
            ..LowerSwitches::default()
        };
        let output = validated_with(&native, HostFacts::default(), switches);
        for mut gpu in gpus() {
            let ran = lanes_ran(&mut gpu, &output, [0; 4], &lanes, 1);
            for (got, lane) in ran.iter().zip(0..) {
                let next = (lane + 1) % LANES;
                let want = if allocated {
                    [value(lane), value(next), 0, 0]
                } else {
                    [0; 4]
                };
                assert_eq!(got, &want, "allocated {allocated}, lane {lane}");
            }
        }
    }
}

/// Group memory reaches the console's allocation unless
/// `RAVANA_LDS_ALLOCATION` is `0`.
#[test]
fn allocation_reach_is_on_unless_switched_off() {
    assert!(LowerSwitches::default().lds_allocation);
    assert!(lower_switches(|_| None).lds_allocation);
    let off = lower_switches(|name| (name == "RAVANA_LDS_ALLOCATION").then(|| String::from("0")));
    assert!(!off.lds_allocation);
}
