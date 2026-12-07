//! The cross-lane tests, on hosts whose waves have 32 lanes, as a console
//! wave does, lowered tidied and untidied: every lane must store what a
//! lane write left in it, the bits of a mask below it counted, and what
//! lane reads gave every lane: of a lane an SGPR or a constant names, of
//! the wave's first lane, and of the first lane `EXEC` holds after a
//! `v_cmpx`; and what lane masks read as numbers give: a compare's mask
//! moved to a VGPR and its bits counted, the SCC of a save of EXEC that
//! says whether some lane is set, and the saved EXEC. A program reading
//! other lanes asks for waves of 32 lanes; one in waves of 64 asks for 64,
//! or for halves of 32 on a host whose waves have 32. `EXEC` set from a
//! number or a constant gives each lane its own bit. A program in waves of
//! 32 lanes reading other lanes runs each console thread of its group once
//! whatever the group's shape, its host waves claiming their numbers where
//! the group has more than 32 threads. A loop serving the lanes of one key a
//! pass reads, in each pass, the first lane of that key.

use super::card::{
    Around, DESCRIPTOR, LANES, LOADED, STORED, UAV_VIEW, descriptor, gpus_of_wave, lane_program,
    lanes_ran, lowered_for, rows_ran, validated, validated_for, viewing,
};
use super::options::HostFacts;
use super::tests::walked_on;
use crate::encode::{
    LITERAL, int, mubuf, sop1, sop2, sopp, vgpr, vop1, vop2, vop3, vop3_carry, vop3_three, vopc,
};
use crate::native::{Dispatch, StageIo};

/// The inline constant -1.
const MINUS_ONE: u32 = 193;

/// The SGPR code of `exec_lo`.
const EXEC_LO: u32 = 126;

/// The SGPR EXEC is saved in.
const SAVED: u32 = 28;

/// The first SGPR the lane reads write.
const READS: u32 = 20;

/// The root constants: a lane to read, a value to write, a mask.
const CONSTANTS: [u32; 4] = [9, 0xABCD, 0xAAAA_AAAA, 0];

/// The lanes' dwords: an index, the lane, and 0.
fn lanes() -> Vec<[u32; 4]> {
    (0..LANES).map(|lane| [lane * 5 + 1, lane, 0, 0]).collect()
}

/// The words of the cross-lane body: a lane write and three counts of a
/// mask's bits below the lane into VGPRs 6 to 9, then four lane reads
/// into SGPRs 20 to 23, moved to VGPRs 10 to 13.
fn body() -> Vec<u32> {
    [
        vop3("v_writelane_b32", STORED, 1, int(7)).to_vec(),
        vop3("v_mbcnt_lo_u32_b32", STORED + 1, MINUS_ONE, int(0)).to_vec(),
        vop3("v_mbcnt_lo_u32_b32", STORED + 2, 2, int(5)).to_vec(),
        vop3(
            "v_mbcnt_hi_u32_b32",
            STORED + 3,
            MINUS_ONE,
            vgpr(STORED + 1),
        )
        .to_vec(),
        vop3("v_readlane_b32", READS, vgpr(LOADED), 0).to_vec(),
        vop3("v_readlane_b32", READS + 1, vgpr(LOADED + 1), int(5)).to_vec(),
        vec![
            vop1("v_readfirstlane_b32", READS + 2, vgpr(LOADED)),
            sop1("s_mov_b32", SAVED, EXEC_LO),
            vopc("v_cmpx_lt_u32", int(10), LOADED + 1),
            vop1("v_readfirstlane_b32", READS + 3, vgpr(LOADED)),
            sop1("s_mov_b32", EXEC_LO, SAVED),
        ],
        (0..4)
            .map(|read| vop1("v_mov_b32", STORED + 4 + read, READS + read))
            .collect(),
    ]
    .concat()
}

/// Every lane stores what lane writes, counts and reads give it, on every
/// host whose waves can have 32 lanes.
#[test]
fn lanes_read_and_written() {
    let words = lane_program(&body(), &[STORED, STORED + 4], None);
    let native = viewing(&words, UAV_VIEW, LANES);
    let output = validated(&native);
    let lanes = lanes();
    let [lane_read, written, mask, _] = CONSTANTS;
    for mut gpu in gpus_of_wave(LANES) {
        let ran = lanes_ran(&mut gpu, &output, CONSTANTS, &lanes, 2);
        for (got, lane) in ran.iter().zip(0..) {
            let below = mask & ((1 << lane) - 1);
            let expected = [
                if lane == 7 { written } else { 0 },
                lane,
                below.count_ones() + 5,
                lane,
                lane_read * 5 + 1,
                5,
                1,
                11 * 5 + 1,
            ];
            assert_eq!(got.as_slice(), expected.as_slice(), "lane {lane}");
        }
    }
}

/// Lane masks read as numbers: the mask of the lanes above lane 10 moved
/// to a VGPR and its bits counted, an empty mask's count, the SCC of a
/// save of EXEC to those lanes, which says some lane is set, and the
/// saved EXEC, every lane; the same in every lane.
#[test]
fn masks_read_as_numbers() {
    let vcc = 106;
    let body = [
        vopc("v_cmp_lt_u32", int(10), LOADED + 1),
        vop1("v_mov_b32", STORED, vcc),
        sop1("s_bcnt1_i32_b32", READS, vcc),
        sop1("s_and_saveexec_b32", SAVED, vcc),
        sop2("s_cselect_b32", READS + 1, int(1), int(0)),
        sop1("s_mov_b32", EXEC_LO, SAVED),
        vop1("v_mov_b32", STORED + 1, READS),
        vop1("v_mov_b32", STORED + 2, READS + 1),
        vop1("v_mov_b32", STORED + 3, SAVED),
        vopc("v_cmp_lt_u32", int(40), LOADED + 1),
        sop1("s_bcnt1_i32_b32", READS + 2, vcc),
        vop1("v_mov_b32", STORED + 4, READS + 2),
    ];
    let words = lane_program(&body, &[STORED, STORED + 4], None);
    let native = viewing(&words, UAV_VIEW, LANES);
    let output = validated(&native);
    let lanes = lanes();
    for mut gpu in gpus_of_wave(LANES) {
        let ran = lanes_ran(&mut gpu, &output, CONSTANTS, &lanes, 2);
        for (got, lane) in ran.iter().zip(0..) {
            let expected = [0xFFFF_F800, 21, 1, u32::MAX, 0, 0, 0, 0];
            assert_eq!(got.as_slice(), expected.as_slice(), "lane {lane}");
        }
    }
}

/// The words of a body using masks held as numbers: `EXEC` set from root
/// constant 2, every other lane, then from a constant, the lanes below 16,
/// each guarding a move; a select of 1 or 2 and a sum of 0, 0 and a carry
/// in, both by root constant 2.
fn held() -> Vec<u32> {
    [
        vec![
            sop1("s_mov_b32", EXEC_LO, 2),
            vop1("v_mov_b32", STORED, int(1)),
            sop1("s_mov_b32", EXEC_LO, LITERAL),
            0xFFFF,
            vop1("v_mov_b32", STORED + 1, int(2)),
            sop1("s_mov_b32", EXEC_LO, MINUS_ONE),
        ],
        vop3_three("v_cndmask_b32", STORED + 2, int(1), int(2), 2).to_vec(),
        vop3_carry("v_add_co_ci_u32", STORED + 3, READS, [int(0), int(0), 2]).to_vec(),
    ]
    .concat()
}

/// Masks held as numbers: each lane writes where its own bit of `EXEC` is
/// set and keeps its old value elsewhere, a select picks by its own bit of
/// root constant 2 and a carry in is that bit, the host lanes made the
/// console's.
#[test]
fn masks_held_as_numbers() {
    let words = lane_program(&held(), &[STORED], None);
    let native = viewing(&words, UAV_VIEW, LANES);
    let output = validated(&native);
    let lanes = lanes();
    for mut gpu in gpus_of_wave(LANES) {
        let ran = lanes_ran(&mut gpu, &output, CONSTANTS, &lanes, 1);
        for (got, lane) in ran.iter().zip(0_u32..) {
            let odd = lane & 1;
            let expected = [odd, if lane < 16 { 2 } else { 0 }, 1 + odd, odd];
            assert_eq!(got.as_slice(), expected.as_slice(), "lane {lane}");
        }
    }
}

/// The wave sizes a program in waves of 64 lanes lowers to: on a host
/// whose waves are unknown, 64; on one whose waves have 32, 32, in halves.
fn wave_sizes(native: &crate::native::Program) -> [Option<u32>; 2] {
    let narrow = HostFacts {
        widest_wave: 32,
        ..HostFacts::default()
    };
    [HostFacts::default(), narrow]
        .map(|host| lowered_for(native, false, host).unwrap().finished.wave_size)
}

/// A mask held as a number in a program in waves of 64 lanes gives each
/// lane its own bit of it, its host lanes the console's: `EXEC` set from
/// root constants 2 and 3 and a select by them, in waves of 64 lanes where
/// the host's are unknown, in halves of 32 where they have 32.
#[test]
fn masks_held_as_numbers_in_waves_of_64() {
    let body = [
        vec![
            sop1("s_mov_b64", EXEC_LO, 2),
            vop1("v_mov_b32", STORED, int(1)),
            sop1("s_mov_b64", EXEC_LO, MINUS_ONE),
        ],
        vop3_three("v_cndmask_b32", STORED + 1, int(1), int(2), 2).to_vec(),
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let mut native = viewing(&words, UAV_VIEW, 2 * LANES);
    native.wave64 = true;
    assert_eq!(wave_sizes(&native), [Some(64), Some(32)]);
}

/// A program reading other lanes asks for waves of 32 lanes; one that
/// does not asks for none.
#[test]
fn reading_other_lanes_asks_for_waves_of_32() {
    let reading = viewing(&lane_program(&body(), &[STORED], None), UAV_VIEW, LANES);
    let plain = viewing(&lane_program(&[], &[STORED], None), UAV_VIEW, LANES);
    assert_eq!(
        walked_on(&reading, |_, attempt| attempt.out.wave_size),
        Some(32)
    );
    assert_eq!(walked_on(&plain, |_, attempt| attempt.out.wave_size), None);
}

/// Lane reads of a program in waves of 64 lanes lower in waves of 64 lanes
/// where the host's are unknown, and in halves of 32 that exchange where
/// they have 32.
#[test]
fn lane_reads_in_waves_of_64() {
    let body = [
        vop3("v_readlane_b32", READS, vgpr(LOADED), int(37)).to_vec(),
        vop3("v_mbcnt_lo_u32_b32", STORED, MINUS_ONE, int(0)).to_vec(),
        vop3("v_mbcnt_hi_u32_b32", STORED, MINUS_ONE, vgpr(STORED)).to_vec(),
        vec![
            vop1("v_readfirstlane_b32", READS + 1, vgpr(LOADED)),
            vop1("v_mov_b32", STORED + 1, READS),
            vop1("v_mov_b32", STORED + 2, READS + 1),
        ],
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let mut native = viewing(&words, UAV_VIEW, 2 * LANES);
    native.wave64 = true;
    assert_eq!(wave_sizes(&native), [Some(64), Some(32)]);
}

/// The group shapes a program in waves of 32 lanes reading other lanes is
/// numbered in: two rows of 32, the water patches' 28 by 36 and 28 by 9,
/// host waves of 16 and 28 left over, 64 by 9, squares of 8 and 16, two
/// columns of 32, a column of 64 along Z, a cube of 4, and 9 by 9, a host
/// wave of 17 left over.
const SHAPES: [[u32; 3]; 10] = [
    [32, 2, 1],
    [28, 36, 1],
    [28, 9, 1],
    [64, 9, 1],
    [8, 8, 1],
    [16, 16, 1],
    [2, 32, 1],
    [1, 1, 64],
    [4, 4, 4],
    [9, 9, 1],
];

/// The groups each shape's test dispatches.
const SHAPE_GROUPS: u32 = 64;

/// The VGPR a thread's flat id is made in.
const FLAT: u32 = 14;

/// The VGPR a thread's slot is made in.
const SLOT: u32 = 15;

/// The VGPR a thread's byte offset into the results is made in.
const PLACE: u32 = 7;

/// The first of the four VGPRs a thread stores.
const RESULTS: u32 = 10;

/// The SGPR lane 0's flat id is read into.
const FIRST: u32 = 21;

/// The words of a program in waves of 32 lanes in a group of `shape`, its
/// thread id's x, y and z in v0 to v2 and its group's x in s6: each thread
/// makes its flat id, reads lane 0's with `v_readlane_b32`, which keeps its
/// console's lanes, and at the slot its group and flat id give stores its
/// group and flat id, adds 1 to the slot's count and stores the flat id
/// lane 0 holds after it.
fn numbered_words([width, height, depth]: [u32; 3]) -> Vec<u32> {
    [
        descriptor(Around::Plain),
        vec![
            vop2("v_mul_u32_u24", FLAT, LITERAL, 1),
            width,
            vop2("v_add_nc_u32", FLAT, vgpr(0), FLAT),
            vop2("v_mul_u32_u24", SLOT, LITERAL, 2),
            width * height,
            vop2("v_add_nc_u32", FLAT, vgpr(SLOT), FLAT),
            vop1("v_mov_b32", SLOT, 6),
            vop2("v_mul_u32_u24", SLOT, LITERAL, SLOT),
            width * height * depth,
            vop2("v_add_nc_u32", SLOT, vgpr(FLAT), SLOT),
            vop2("v_lshlrev_b32", PLACE, int(4), SLOT),
        ],
        vop3("v_readlane_b32", FIRST, vgpr(FLAT), int(0)).to_vec(),
        vec![
            vop1("v_mov_b32", RESULTS, 6),
            vop1("v_mov_b32", RESULTS + 1, vgpr(FLAT)),
            vop1("v_mov_b32", RESULTS + 2, int(1)),
            vop1("v_mov_b32", RESULTS + 3, FIRST),
        ],
        mubuf(
            "buffer_store_dwordx2",
            RESULTS,
            PLACE,
            DESCRIPTOR,
            int(0),
            0,
        )
        .to_vec(),
        mubuf(
            "buffer_atomic_add",
            RESULTS + 2,
            PLACE,
            DESCRIPTOR,
            int(0),
            8,
        )
        .to_vec(),
        mubuf(
            "buffer_store_dword",
            RESULTS + 3,
            PLACE,
            DESCRIPTOR,
            int(0),
            12,
        )
        .to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// The program of [`numbered_words`] in a group of `shape`.
fn numbered(shape: [u32; 3]) -> crate::native::Program {
    let threads = shape.iter().product();
    let mut native = viewing(&numbered_words(shape), UAV_VIEW, threads);
    native.io = StageIo::Compute(Dispatch {
        rsrc2: (6 << 1) | (1 << 7) | (2 << 11),
        threads: shape,
    });
    native
}

/// The times each console thread of the first group of a run of `threads`
/// a group counted itself, a digit each, `width` to a row, rows parted by
/// a slash: where the numbering goes wrong, which threads ran twice and
/// which never.
fn first_counts(dwords: &[u32], threads: u32, width: u32) -> String {
    (0..threads)
        .map(|thread| {
            let count = dwords.get(4 * thread as usize + 2).copied().unwrap_or(0);
            let digit = char::from_digit(count.min(9), 10).unwrap_or('?');
            if thread > 0 && thread % width == 0 {
                format!("/{digit}")
            } else {
                digit.to_string()
            }
        })
        .collect()
}

/// Spec 11 3.14.2: a host need not give a host wave a run of flat ids
/// starting at a multiple of 32, so a program in waves of 32 lanes reading
/// other lanes whose group has more than 32 threads has its host waves
/// claim their console thread numbers from a counter the group shares, a
/// partial host wave taking the last; one of a single host wave keeps its
/// flat ids and shares nothing. With first-lane reads of alike values taken
/// as their own, as a lane read still keeps the console's lanes, every
/// console thread of every group of every shape runs exactly once on the
/// card, storing its group and flat id at its own slot, counting itself
/// once and reading the first thread of its console wave in lane 0.
#[test]
fn host_waves_claim_their_console_threads_in_every_shape() {
    let narrow = HostFacts {
        widest_wave: 32,
        ..HostFacts::default()
    };
    let mut wrong = Vec::new();
    for shape in SHAPES {
        let output = validated_for(&numbered(shape), narrow);
        assert_eq!(output.finished.wave_size, Some(32), "{shape:?}");
        let threads: u32 = shape.iter().product();
        let start = vec![0; 4 * (threads * SHAPE_GROUPS) as usize];
        for mut gpu in gpus_of_wave(32) {
            let dwords = rows_ran(&mut gpu, &output, &[0; 8], &start, (SHAPE_GROUPS, 1));
            let missed = (0..)
                .zip(dwords.chunks(4))
                .filter(|&(slot, got)| {
                    let (group, thread) = (slot / threads, slot % threads);
                    got != [group, thread, 1, thread & !31]
                })
                .count();
            if missed > 0 {
                wrong.push(format!(
                    "{shape:?}: {missed} of {} slots, first group {}",
                    threads * SHAPE_GROUPS,
                    first_counts(&dwords, threads, shape[0])
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    let claims = |shape| {
        walked_on(&numbered(shape), |_, attempt| {
            (attempt.bases.is_some(), attempt.out.shared_dwords())
        })
    };
    assert_eq!(claims([8, 4, 1]), (false, 0));
    for shape in SHAPES {
        assert_eq!(claims(shape), (true, 1), "{shape:?}");
    }
}

/// The lanes of one key a pass, as the lift's loop over a body's candidate
/// instances runs it: each pass reads the first remaining lane's key, keeps
/// the lanes holding it, and in them reads the first lane's value, so that
/// every lane stores the value of its own key's first lane, on WARP and on
/// the card; the loop ends once no lane is left, and EXEC comes back whole.
#[test]
fn lanes_are_served_one_key_a_pass() {
    let (entering, left, key, value) = (30, 31, 32, 33);
    let pass = vec![
        vop1("v_readfirstlane_b32", key, vgpr(LOADED)),
        sop1("s_mov_b32", left, EXEC_LO),
        vopc("v_cmpx_eq_u32", key, LOADED),
        vop1("v_readfirstlane_b32", value, vgpr(LOADED + 1)),
        vop1("v_mov_b32", STORED, value),
        sop2("s_andn2_b32", EXEC_LO, left, EXEC_LO),
    ];
    let back = -i16::try_from(pass.len() + 1).unwrap();
    let body = [
        vec![sop1("s_mov_b32", entering, EXEC_LO)],
        pass,
        vec![
            sopp("s_cbranch_execnz", back),
            sop1("s_mov_b32", EXEC_LO, entering),
            vop1("v_mov_b32", STORED + 1, vgpr(LOADED)),
        ],
    ]
    .concat();
    let words = lane_program(&body, &[STORED], None);
    let native = viewing(&words, UAV_VIEW, LANES);
    let output = validated(&native);
    let lanes: Vec<[u32; 4]> = (0..LANES)
        .map(|lane| [lane % 3, lane * 10 + 1, 0, 0])
        .collect();
    for mut gpu in gpus_of_wave(LANES) {
        let ran = lanes_ran(&mut gpu, &output, CONSTANTS, &lanes, 1);
        for (got, lane) in ran.iter().zip(0..) {
            let key = lane % 3;
            assert_eq!(got.as_slice(), [key * 10 + 1, key, 0, 0], "lane {lane}");
        }
    }
}
