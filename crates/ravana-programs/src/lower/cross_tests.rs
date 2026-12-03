//! The cross-lane tests, on hosts whose waves have 32 lanes, as a console
//! wave does, lowered tidied and untidied: every lane must store what a
//! lane write left in it, the bits of a mask below it counted, and what
//! lane reads gave every lane: of a lane an SGPR or a constant names, of
//! the wave's first lane, and of the first lane `EXEC` holds after a
//! `v_cmpx`; and what lane masks read as numbers give: a compare's mask
//! moved to a VGPR and its bits counted, the SCC of a save of EXEC that
//! says whether some lane is set, and the saved EXEC. A program reading
//! other lanes asks for waves of 32 lanes; one in waves of 64 is refused
//! until the halves exchange.

use super::card::{
    LANES, LOADED, STORED, UAV_VIEW, gpus_of_wave, lane_program, lanes_ran, lowered, validated,
    viewing,
};
use super::tests::walked_on;
use crate::encode::{int, sop1, sop2, vgpr, vop1, vop3, vopc};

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

/// A lane read of a program in waves of 64 lanes is refused until the
/// halves exchange.
#[test]
fn refuses_lane_reads_in_waves_of_64() {
    let words = lane_program(&body(), &[STORED, STORED + 4], None);
    let mut native = viewing(&words, UAV_VIEW, 2 * LANES);
    native.wave64 = true;
    let refusal = lowered(&native, false).unwrap_err();
    assert_eq!(refusal.reason, "a cross-lane operation in a wave of 64");
}
