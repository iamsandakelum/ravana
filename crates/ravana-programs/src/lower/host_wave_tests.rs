//! Pixel programs' host waves standing for the console's, on WARP and the
//! card: a loop over the distinct values a wave's pixels hold, finding a
//! lane with `s_ff1_i32_b64` and reading it with `v_readlane_b32`, leaves
//! every pixel its own value, matched once.

use super::card::gpus;
use super::pixels::{
    COLUMN, WIDTH, pixel_program, pixel_signatures, pixel_words, pixels_ran, validated_stage,
};
use crate::encode::{int, sop1, sop2, sopc, sopp, vgpr, vop1, vop2, vop3, vopc};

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
