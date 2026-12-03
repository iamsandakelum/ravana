//! The lowering's quad reads, on WARP and the card: every pixel of a
//! drawn target holds its column and row, and must read those of the
//! pixel of its quad each DPP quad permutation and quad-local swizzle
//! names for its place in the quad; a swizzle under a guard must give 0
//! from a pixel the guard leaves out. A mesh program's quad-local swizzle
//! takes the validator, and one leaving the quad is refused.

use super::card::gpus;
use super::pixels::{
    COLUMN, HEIGHT, ROW, WIDTH, pixel_program, pixel_signatures, pixel_words, pixels_ran,
    validated_stage,
};
use crate::encode::{DPP, ds, int, sop1, sop2, sopp, vgpr, vop1, vop2, vopc};

/// The VGPR a pixel's own value is made in.
const OWN: u32 = 6;

/// The SGPR code of `EXEC`'s low dword.
const EXEC_LOW: u32 = 126;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The SGPR `EXEC` is saved in around a guarded swizzle.
const SAVED: u32 = 14;

/// The value of the pixel at `column` and `row`.
const fn own(column: u32, row: u32) -> u32 {
    column | (row << 8)
}

/// The words making a pixel's own value in [`OWN`].
fn owned() -> Vec<u32> {
    vec![
        vop2("v_lshlrev_b32", OWN, int(8), ROW),
        vop2("v_or_b32", OWN, vgpr(OWN), COLUMN),
    ]
}

/// The words of `v_mov_b32 destination, v[OWN]` through the DPP quad
/// permutation of lanes `lanes`, fetching inactive lanes and bound.
fn permuted(destination: u32, lanes: [u32; 4]) -> [u32; 2] {
    let ctrl = lanes
        .iter()
        .enumerate()
        .fold(0, |ctrl, (position, &lane)| ctrl | (lane << (2 * position)));
    [
        vop1("v_mov_b32", destination, DPP),
        OWN | (ctrl << 8) | (1 << 18) | (1 << 19) | (0xF << 24) | (0xF << 28),
    ]
}

/// The quad-mode swizzle offset reading lanes `lanes`.
fn quad_mode(lanes: [u32; 4]) -> u32 {
    lanes
        .iter()
        .enumerate()
        .fold(0x8000, |offset, (position, &lane)| {
            offset | (lane << (2 * position))
        })
}

/// The bitmask swizzle offset of `and`, `or` and `xor` masks.
const fn bitmask(and: u32, or: u32, xor: u32) -> u32 {
    and | (or << 5) | (xor << 10)
}

/// The value at the pixel of the quad of `column` and `row` that quad
/// position `position` names.
const fn at_position(column: u32, row: u32, position: u32) -> u32 {
    own((column & !1) | (position & 1), (row & !1) | (position >> 1))
}

/// The quad position of `column` and `row`: 0 top left, 1 top right, 2
/// bottom left, 3 bottom right.
const fn position(column: u32, row: u32) -> u32 {
    (column & 1) | ((row & 1) << 1)
}

/// The DPP permutations, by the lane each position reads: across X,
/// across Y, the diagonal, two reading by mixed distances, one lane for
/// all, and each its own.
const PERMUTATIONS: [[u32; 4]; 7] = [
    [1, 0, 3, 2],
    [2, 3, 0, 1],
    [3, 2, 1, 0],
    [1, 1, 3, 3],
    [2, 3, 2, 3],
    [0, 0, 0, 0],
    [0, 1, 2, 3],
];

/// The swizzles, by offset and the lane each position reads: quad modes
/// of one lane for all and of mixed distances, and bitmasks reading lane 2
/// and swapping across X.
const SWIZZLES: [(u32, [u32; 4]); 5] = [
    (0x8055, [1, 1, 1, 1]),
    (0x80AA, [2, 2, 2, 2]),
    (0x80F5, [1, 1, 3, 3]),
    (bitmask(0x1C, 2, 0), [2, 2, 2, 2]),
    (bitmask(0x1F, 0, 1), [1, 0, 3, 2]),
];

/// Every pixel, in waves of 64 and 32 lanes on the console, reads the
/// pixel of its quad each DPP quad permutation and quad-local swizzle
/// names for its place: by the read across X, across Y or the diagonal,
/// by a quad read of one lane, or by the reads its place picks among.
#[test]
fn pixels_read_their_quads() {
    let mut body = owned();
    let mut cases = Vec::new();
    for (register, lanes) in (OWN + 1..).zip(PERMUTATIONS) {
        body.extend(permuted(register, lanes));
        cases.push((register, lanes));
    }
    for (register, (offset, lanes)) in (OWN + 1 + 7..).zip(SWIZZLES) {
        body.extend(ds("ds_swizzle_b32", register, OWN, offset));
        cases.push((register, lanes));
    }
    body.push(sopp("s_waitcnt", 0));
    let stored = [OWN, OWN + 4, OWN + 8, OWN + 12];
    for wave64 in [true, false] {
        let native = pixel_program(&pixel_words(&body, &stored), wave64);
        let output = validated_stage(&native, &pixel_signatures());
        for mut gpu in gpus() {
            let ran = pixels_ran(&mut gpu, &output, 4);
            for (pixel, got) in (0..).zip(&ran) {
                let (column, row) = (pixel % WIDTH, pixel / WIDTH);
                assert_eq!(got[0], own(column, row), "own at {column}, {row}");
                for &(register, lanes) in &cases {
                    let index = (register - OWN) as usize;
                    let want = at_position(column, row, lanes[position(column, row) as usize]);
                    assert_eq!(
                        got[index], want,
                        "{lanes:?} of v{register} at {column}, {row}, wave64 {wave64}"
                    );
                }
            }
        }
    }
    assert_eq!(WIDTH * HEIGHT, 128);
}

/// Under a guard holding the left column of each quad, a swizzle reading
/// lane 0 gives each left pixel its quad's top left one, and one reading
/// lane 1 gives 0, as the guard leaves the right column out; the right
/// column keeps its old value, 0.
#[test]
fn guarded_swizzles_give_0_from_pixels_left_out() {
    let mut body = owned();
    body.extend([
        vop1("v_mov_b32", OWN + 1, int(0)),
        vop1("v_mov_b32", OWN + 2, int(0)),
        vop2("v_and_b32", OWN + 3, int(1), COLUMN),
        vopc("v_cmp_eq_u32", int(0), OWN + 3),
        sop1("s_and_saveexec_b64", SAVED, VCC_LOW),
    ]);
    body.extend(ds("ds_swizzle_b32", OWN + 1, OWN, quad_mode([0; 4])));
    body.extend(ds("ds_swizzle_b32", OWN + 2, OWN, quad_mode([1; 4])));
    body.extend([
        sopp("s_waitcnt", 0),
        sop2("s_or_b64", EXEC_LOW, EXEC_LOW, SAVED),
    ]);
    let native = pixel_program(&pixel_words(&body, &[OWN]), true);
    let output = validated_stage(&native, &pixel_signatures());
    for mut gpu in gpus() {
        let ran = pixels_ran(&mut gpu, &output, 1);
        for (pixel, got) in (0..).zip(&ran) {
            let (column, row) = (pixel % WIDTH, pixel / WIDTH);
            let left = column & 1 == 0;
            let first = if left { at_position(column, row, 0) } else { 0 };
            assert_eq!(got[..3], [own(column, row), first, 0], "at {column}, {row}");
        }
    }
}
