//! Pixel programs' host waves standing for the console's, on WARP and the
//! card: a loop over the distinct values a wave's pixels hold, finding a
//! lane with `s_ff1_i32_b64` and reading it with `v_readlane_b32`, leaves
//! every pixel its own value, matched once; a program in waves of 32 lanes
//! takes a constant set of lanes by the host lane's own bit; a mask meeting
//! a number at a join that no ballot read takes is dead on its path; and
//! the loop of a program in waves of 32 lowered for an AMD card, reading
//! its half of a host wave of 64, leaves each pixel its own value too.

use super::card::{gpus, gpus_of_wave};
use super::options::HostFacts;
use super::pixels::{
    COLUMN, WIDTH, pixel_program, pixel_signatures, pixel_words, pixels_ran, validated_stage,
    validated_stage_for,
};
use crate::encode::{LITERAL, int, sop1, sop2, sopc, sopp, vgpr, vop1, vop2, vop3, vopc};
use crate::lower::LowerOutput;

/// The VGPR a pixel's value is made in.
const VALUE: u32 = 7;

/// The SGPR pair holding the lanes still to visit.
const REMAINING: u32 = 20;

/// The SGPR the lane found is put in.
const FOUND: u32 = 22;

/// The SGPR the value read is put in.
const READ: u32 = 23;

/// The SGPR pair `EXEC` is saved in.
const SAVED: u32 = 24;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The SGPR code of `EXEC`'s low dword.
const EXEC_LOW: u32 = 126;

/// Every pixel's value is its column's low two bits; a loop over the
/// lanes still to visit reads the value of the first, gives it to every
/// lane holding the same and counts the visit, until no lane is left:
/// each pixel ends with its own value, visited once.
#[test]
fn pixels_loop_over_their_waves_values() {
    let pass = [
        vec![sop1("s_ff1_i32_b64", FOUND, REMAINING)],
        vop3("v_readlane_b32", READ, vgpr(VALUE), FOUND).to_vec(),
        vec![
            vopc("v_cmp_eq_u32", READ, VALUE),
            sop2("s_and_b64", VCC_LOW, VCC_LOW, REMAINING),
            sop1("s_and_saveexec_b64", SAVED, VCC_LOW),
            vop1("v_mov_b32", VALUE + 1, READ),
            vop2("v_add_nc_u32", VALUE + 2, int(1), VALUE + 2),
            sop1("s_mov_b64", EXEC_LOW, SAVED),
            sop2("s_andn2_b64", REMAINING, REMAINING, VCC_LOW),
            sopc("s_cmp_lg_u64", REMAINING, int(0)),
        ],
    ]
    .concat();
    let back = -i16::try_from(pass.len() + 1).unwrap();
    let body = [
        vec![
            vop2("v_and_b32", VALUE, int(3), COLUMN),
            vop1("v_mov_b32", VALUE + 1, int(0)),
            vop1("v_mov_b32", VALUE + 2, int(0)),
            sop1("s_mov_b64", REMAINING, EXEC_LOW),
        ],
        pass,
        vec![sopp("s_cbranch_scc1", back)],
    ]
    .concat();
    let native = pixel_program(&pixel_words(&body, &[VALUE]), true);
    let output = validated_stage(&native, &pixel_signatures());
    for mut gpu in gpus() {
        let ran = pixels_ran(&mut gpu, &output, 1);
        for (pixel, got) in (0..).zip(&ran) {
            let value = (pixel % WIDTH) & 3;
            assert_eq!(got[..3], [value, value, 1], "pixel {pixel}");
        }
    }
}

/// A pixel program in waves of 32 lanes narrowing `EXEC` by the constant
/// lane set of the even lanes, on a host whose waves have 32: the even
/// lanes of a quad are its left pixels, so every pixel of an even column
/// stores 1 and every other 0.
#[test]
fn pixels_take_constant_lane_sets_by_their_lanes() {
    let body = [
        vop1("v_mov_b32", VALUE, int(0)),
        sop1("s_mov_b32", REMAINING, LITERAL),
        0x5555_5555,
        sop1("s_and_saveexec_b32", SAVED, REMAINING),
        vop1("v_mov_b32", VALUE, int(1)),
        sop1("s_mov_b32", EXEC_LOW, SAVED),
    ];
    let native = pixel_program(&pixel_words(&body, &[VALUE]), false);
    let host = HostFacts {
        widest_wave: 32,
        ..HostFacts::default()
    };
    let output = validated_stage_for(&native, &pixel_signatures(), host);
    for mut gpu in gpus_of_wave(32) {
        let ran = pixels_ran(&mut gpu, &output, 1);
        for (pixel, got) in (0..).zip(&ran) {
            let expected = u32::from((pixel % WIDTH).is_multiple_of(2));
            assert_eq!(got[0], expected, "pixel {pixel}");
        }
    }
}

/// A pixel program counting its host wave's lanes, which reads `EXEC` as a
/// ballot, then joining the mask of its columns below 2 with that count at
/// a branch on it, the join read as a plain number: compiled code joins
/// numbers only with numbers, so the mask's register is dead on the path
/// every wave with lanes takes, and every pixel stores 0.
#[test]
fn pixels_take_masks_meeting_numbers_as_dead() {
    let body = [
        vopc("v_cmp_gt_u32", int(2), COLUMN),
        sop1("s_mov_b64", REMAINING, VCC_LOW),
        sop1("s_bcnt1_i32_b64", FOUND, EXEC_LOW),
        sopc("s_cmp_lg_u32", FOUND, int(0)),
        sopp("s_cbranch_scc1", 1),
        sop1("s_mov_b32", REMAINING, FOUND),
        vop1("v_mov_b32", VALUE, REMAINING),
    ];
    let native = pixel_program(&pixel_words(&body, &[VALUE]), true);
    let output = validated_stage(&native, &pixel_signatures());
    for mut gpu in gpus() {
        let ran = pixels_ran(&mut gpu, &output, 1);
        for (pixel, got) in (0..).zip(&ran) {
            assert_eq!(got[0], 0, "pixel {pixel}");
        }
    }
}

/// The loop over the distinct values of a wave's pixels, in a program in
/// waves of 32 lanes lowered for an AMD card whose waves have 64, each half
/// of a host wave read as a console wave of its own: another program from
/// the one a card of 32 lanes takes, which, on WARP and the card, whose
/// waves have fewer lanes, leaves every pixel its own value, matched once.
#[test]
fn halves_of_wide_waves_loop_over_their_values() {
    let pass = [
        vec![sop1("s_ff1_i32_b32", FOUND, REMAINING)],
        vop3("v_readlane_b32", READ, vgpr(VALUE), FOUND).to_vec(),
        vec![
            vopc("v_cmp_eq_u32", READ, VALUE),
            sop2("s_and_b32", VCC_LOW, VCC_LOW, REMAINING),
            sop1("s_and_saveexec_b32", SAVED, VCC_LOW),
            vop1("v_mov_b32", VALUE + 1, READ),
            vop2("v_add_nc_u32", VALUE + 2, int(1), VALUE + 2),
            sop1("s_mov_b32", EXEC_LOW, SAVED),
            sop2("s_andn2_b32", REMAINING, REMAINING, VCC_LOW),
            sopc("s_cmp_lg_u32", REMAINING, int(0)),
        ],
    ]
    .concat();
    let back = -i16::try_from(pass.len() + 1).unwrap();
    let body = [
        vec![
            vop2("v_and_b32", VALUE, int(3), COLUMN),
            vop1("v_mov_b32", VALUE + 1, int(0)),
            vop1("v_mov_b32", VALUE + 2, int(0)),
            sop1("s_mov_b32", REMAINING, EXEC_LOW),
        ],
        pass,
        vec![sopp("s_cbranch_scc1", back)],
    ]
    .concat();
    let native = pixel_program(&pixel_words(&body, &[VALUE]), false);
    let amd = HostFacts {
        widest_wave: 64,
        amd: true,
        ..HostFacts::default()
    };
    let halves: LowerOutput = validated_stage_for(&native, &pixel_signatures(), amd);
    let plain = validated_stage(&native, &pixel_signatures());
    assert_ne!(halves.finished.container, plain.finished.container);
    for mut gpu in gpus() {
        let ran = pixels_ran(&mut gpu, &halves, 1);
        for (pixel, got) in (0..).zip(&ran) {
            let value = (pixel % WIDTH) & 3;
            assert_eq!(got[..3], [value, value, 1], "pixel {pixel}");
        }
    }
}
