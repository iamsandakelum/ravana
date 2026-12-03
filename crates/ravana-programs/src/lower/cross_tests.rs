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
//! number or a constant gives each lane its own bit.

use super::card::{
    LANES, LOADED, STORED, UAV_VIEW, gpus_of_wave, lane_program, lanes_ran, lowered_for, validated,
    viewing,
};
use super::options::HostFacts;
use super::tests::walked_on;
use crate::encode::{LITERAL, int, sop1, sop2, vgpr, vop1, vop3, vop3_carry, vop3_three, vopc};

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
