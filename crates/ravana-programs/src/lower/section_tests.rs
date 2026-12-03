//! Whole-wave sections on WARP and the card: pixel programs' wave
//! reductions, as the console's compiler expands them, by DPP within
//! groups of 8 and rows of 16, a permlane across rows and lane reads
//! across halves, in console waves of 64 lanes and of 32. Every pixel
//! reads its host wave's reductions, by the saved mask or by its and with
//! the live mask, each agreeing with the counts of the wave's odd and even
//! columns its sums give, and in a branch, jumped over or masked in place,
//! only the branch's pixels count. Values leaving a section unreduced keep
//! each lane's own; a section storing inside, or taking lanes past the
//! saved mask, is refused.

use super::card::{DESCRIPTOR, gpus};
use super::pixels::{
    COLUMN, PLACE, WIDTH, lowered_stage, pixel_program, pixel_signatures, pixel_words, pixels_ran,
    validated_stage,
};
use super::section::UNFOLLOWED;
use crate::encode::{
    DPP, LITERAL, int, mubuf, sop1, sop2, sopp, vgpr, vop1, vop2, vop3, vop3_three, vopc,
};

/// The VGPR a pixel's column's parity is made in.
const PARITY: u32 = 5;

/// The VGPR 1 shifted left by the parity is made in.
const BIT: u32 = 6;

/// The VGPR that bit or 4 is made in.
const FOUR: u32 = 7;

/// The VGPR the parity negated is made in.
const NEGATED: u32 = 8;

/// The VGPR 1 less the parity is made in.
const EVEN: u32 = 9;

/// The VGPR a section works in.
const WORK: u32 = 10;

/// The VGPR a section's permlane reads into.
const ACROSS: u32 = 11;

/// The first of the VGPRs the results are moved to.
const RESULTS: u32 = 12;

/// The blocks of four results each pixel stores.
const BLOCKS: u32 = 3;

/// What the result VGPRs hold before any result is moved in.
const CLEAR: u32 = 7;

/// The SGPR pair a section saves `EXEC` in.
const SAVED: u32 = 20;

/// The SGPR the upper half's result is read into.
const UPPER: u32 = 22;

/// The SGPR pair the live mask is kept in.
const LIVE: u32 = 24;

/// The SGPR pair a term's mask is made in.
const MASK: u32 = 26;

/// The SGPR pair a branch saves `EXEC` in.
const OUTER: u32 = 28;

/// The first of the SGPRs the results are read into.
const READ: u32 = 30;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The SGPR code of `EXEC`'s low dword.
const EXEC_LOW: u32 = 126;

/// The source code that says a DPP8 dword follows.
const DPP8: u32 = 0xE9;

/// The DPP control reading each lane's mirror in its row of 16.
const ROW_MIRROR: u32 = 0x140;

/// The inline constant -1.
const MINUS_ONE: u32 = 193;

/// The reductions every pixel asks, as the instruction combining lanes,
/// the VGPR reduced and the identity: or of the parity's bit, and of it or
/// 4, exclusive or of the bit, the sums of the parity and of 1 less it,
/// the unsigned minimum and maximum of the parity, and the signed ones of
/// its negation.
const ASKED: [(&str, u32, u32); 9] = [
    ("v_or_b32", BIT, 0),
    ("v_and_b32", FOUR, u32::MAX),
    ("v_xor_b32", BIT, 0),
    ("v_add_nc_u32", PARITY, 0),
    ("v_add_nc_u32", EVEN, 0),
    ("v_min_u32", PARITY, u32::MAX),
    ("v_max_u32", PARITY, 0),
    ("v_min_i32", NEGATED, 0x7FFF_FFFF),
    ("v_max_i32", NEGATED, 0x8000_0000),
];

/// The reductions a branch's pixels ask: or of the parity's bit, and of
/// it or 4, the unsigned maximum of the parity and its sum.
const BRANCH_ASKED: [(&str, u32, u32); 4] = [
    ("v_or_b32", BIT, 0),
    ("v_and_b32", FOUR, u32::MAX),
    ("v_max_u32", PARITY, 0),
    ("v_add_nc_u32", PARITY, 0),
];

/// The mask a section's term takes its lanes by.
#[derive(Debug, Clone, Copy)]
enum Mask {
    /// The one the section saved.
    Saved,
    /// The saved one and the live one.
    Live,
    /// The live one alone, past the saved one.
    Past,
}

/// The DPP8 dword of source `source` reading lanes `selects` of its
/// group of 8.
fn eights(source: u32, selects: [u32; 8]) -> u32 {
    (0..)
        .zip(selects)
        .fold(source, |word, (place, select): (u32, u32)| {
            word | (select << (8 + 3 * place))
        })
}

/// The DPP dword of source `source` reading each lane's mirror in its row
/// of 16, every row and bank writing.
const fn mirrored(source: u32) -> u32 {
    source | (ROW_MIRROR << 8) | (1 << 19) | (0xF << 24) | (0xF << 28)
}

/// The source code of the constant `bits`, and the literal it needs.
const fn constant(bits: u32) -> (u32, Option<u32>) {
    match bits {
        0 => (int(0), None),
        u32::MAX => (MINUS_ONE, None),
        _ => (LITERAL, Some(bits)),
    }
}

/// The words of a section reducing `value`'s VGPR by `operation`, the
/// lanes `mask` leaves out taking `identity`, into the SGPR `read`, as the
/// console's compiler expands a wave reduction in waves of 64 lanes where
/// `wave64`, else 32.
fn reduction(
    operation: &str,
    value: u32,
    identity: u32,
    read: u32,
    (wave64, mask): (bool, Mask),
) -> Vec<u32> {
    let (save, and, restore) = if wave64 {
        ("s_or_saveexec_b64", "s_and_b64", "s_mov_b64")
    } else {
        ("s_or_saveexec_b32", "s_and_b32", "s_mov_b32")
    };
    let mut words = vec![sop1(save, SAVED, MINUS_ONE)];
    let by = match mask {
        Mask::Saved => SAVED,
        Mask::Live => {
            words.push(sop2(and, MASK, LIVE, SAVED));
            MASK
        }
        Mask::Past => LIVE,
    };
    let (code, literal) = constant(identity);
    words.extend(vop3_three("v_cndmask_b32", WORK, code, vgpr(value), by));
    words.extend(literal);
    for selects in [
        [1, 0, 3, 2, 5, 4, 7, 6],
        [2, 2, 0, 0, 6, 6, 4, 4],
        [4, 4, 4, 4, 0, 0, 0, 0],
    ] {
        words.extend([vop2(operation, WORK, DPP8, WORK), eights(WORK, selects)]);
    }
    words.extend([vop2(operation, WORK, DPP, WORK), mirrored(WORK)]);
    words.extend(vop3_three(
        "v_permlanex16_b32",
        ACROSS,
        vgpr(WORK),
        int(0),
        int(0),
    ));
    words.push(vop2(operation, WORK, vgpr(ACROSS), WORK));
    if wave64 {
        words.extend(vop3("v_readlane_b32", UPPER, vgpr(WORK), int(32)));
        words.push(vop2(operation, WORK, UPPER, WORK));
    }
    words.extend(vop3("v_readlane_b32", read, vgpr(WORK), int(0)));
    words.push(sop1(restore, EXEC_LOW, SAVED));
    words
}

/// The words keeping the live mask, making each pixel's values from its
/// column's parity, and clearing the result VGPRs, in waves of 64 lanes
/// where `wave64`, else 32.
fn prelude(wave64: bool) -> Vec<u32> {
    let keep = if wave64 { "s_mov_b64" } else { "s_mov_b32" };
    let mut words = vec![
        sop1(keep, LIVE, EXEC_LOW),
        vop2("v_and_b32", PARITY, int(1), COLUMN),
    ];
    words.extend(vop3("v_lshlrev_b32", BIT, vgpr(PARITY), int(1)));
    words.extend([
        vop2("v_or_b32", FOUR, int(4), BIT),
        vop2("v_sub_nc_u32", NEGATED, int(0), PARITY),
        vop2("v_sub_nc_u32", EVEN, int(1), PARITY),
    ]);
    words.extend((0..BLOCKS * 4).map(|place| vop1("v_mov_b32", RESULTS + place, int(CLEAR))));
    words
}

/// The words of a section for each of `asked`, then each result moved to
/// a result VGPR in turn.
fn sections(asked: &[(&str, u32, u32)], form: (bool, Mask)) -> Vec<u32> {
    let mut words = Vec::new();
    for (place, &(operation, value, identity)) in (0..).zip(asked) {
        words.extend(reduction(operation, value, identity, READ + place, form));
    }
    for (place, _) in (0..).zip(asked) {
        words.push(vop1("v_mov_b32", RESULTS + place, READ + place));
    }
    words
}

/// The pixel program running `body` and storing the result VGPRs, in
/// waves of 64 lanes where `wave64`, else 32.
fn storing(body: &[u32], wave64: bool) -> crate::native::Program {
    let stored: Vec<u32> = (0..BLOCKS).map(|block| RESULTS + 4 * block).collect();
    pixel_program(&pixel_words(body, &stored), wave64)
}

/// The dwords each pixel stores when `body` runs, as both WARP and the
/// card give them.
fn ran(body: &[u32], wave64: bool) -> Vec<Vec<Vec<u32>>> {
    let output = validated_stage(&storing(body, wave64), &pixel_signatures());
    gpus()
        .into_iter()
        .map(|mut gpu| pixels_ran(&mut gpu, &output, BLOCKS))
        .collect()
}

/// What the reductions [`ASKED`] give over host lanes holding `odd`
/// pixels of odd columns and `even` of even ones: or and and of the bits
/// present, exclusive or of the counts' parities, the two counts, the
/// least and greatest parity, and the signed ones of its negation.
fn expected(odd: u32, even: u32) -> [u32; 9] {
    let (has_odd, has_even) = (odd > 0, even > 0);
    let present = u32::from(has_even) | (u32::from(has_odd) << 1);
    let alone = if has_odd && has_even { 0 } else { present };
    [
        present,
        4 | alone,
        (even & 1) | ((odd & 1) << 1),
        odd,
        even,
        u32::from(!has_even),
        u32::from(has_odd),
        if has_odd { u32::MAX } else { 0 },
        if has_even { 0 } else { u32::MAX },
    ]
}

/// Every reduction over each host wave's pixels, by the saved mask and by
/// its and with the live mask, agrees with the counts of the wave's odd and
/// even columns its two sums give, which count the pixel itself. The
/// card's waves hold whole rows; WARP's hold a quad, those along the
/// diagonal its clipping splits the covering triangle at holding the
/// pixels of one half only.
#[test]
fn pixels_reduce_over_their_waves() {
    for wave64 in [true, false] {
        for mask in [Mask::Saved, Mask::Live] {
            let mut body = prelude(wave64);
            body.extend(sections(&ASKED, (wave64, mask)));
            for pixels in ran(&body, wave64) {
                for (pixel, got) in (0..).zip(&pixels) {
                    let (odd, even) = (got[3], got[4]);
                    let own = if pixel % 2 == 1 { odd } else { even };
                    assert!(
                        own > 0 && odd + even <= 64,
                        "pixel {pixel}, wave64 {wave64}, {mask:?}: {odd} odd, {even} even"
                    );
                    assert_eq!(
                        got[..9],
                        expected(odd, even),
                        "pixel {pixel}, wave64 {wave64}, {mask:?}"
                    );
                }
            }
        }
    }
}

/// Reductions in a branch of the even columns, jumped over by the odd
/// ones or masked in place, count the even columns only: or 1, and 5,
/// maximum 0 and sum 0; the odd columns keep their cleared results.
#[test]
fn branches_reduce_over_their_own_pixels() {
    for wave64 in [true, false] {
        let (save, restore) = if wave64 {
            ("s_and_saveexec_b64", "s_or_b64")
        } else {
            ("s_and_saveexec_b32", "s_or_b32")
        };
        for mask in [Mask::Saved, Mask::Live] {
            for jumps in [true, false] {
                let inner = sections(&BRANCH_ASKED, (wave64, mask));
                let mut body = prelude(wave64);
                body.extend([
                    vopc("v_cmp_eq_u32", int(0), PARITY),
                    sop1(save, OUTER, VCC_LOW),
                ]);
                if jumps {
                    body.push(sopp("s_cbranch_execz", i16::try_from(inner.len()).unwrap()));
                }
                body.extend(inner);
                body.push(sop2(restore, EXEC_LOW, EXEC_LOW, OUTER));
                for pixels in ran(&body, wave64) {
                    for (pixel, got) in (0_u32..).zip(&pixels) {
                        let expected = if pixel.is_multiple_of(2) {
                            [1, 5, 0, 0]
                        } else {
                            [CLEAR; 4]
                        };
                        assert_eq!(
                            got[..4],
                            expected,
                            "pixel {pixel}, wave64 {wave64}, {mask:?}, jumps {jumps}"
                        );
                    }
                }
            }
        }
    }
}

/// A section's values that no lane combines leave it as each lane holds
/// them: its own masked bit, a constant and its own column.
#[test]
fn values_leave_sections_as_they_are() {
    for wave64 in [true, false] {
        let (save, restore) = if wave64 {
            ("s_or_saveexec_b64", "s_mov_b64")
        } else {
            ("s_or_saveexec_b32", "s_mov_b32")
        };
        let mut body = prelude(wave64);
        body.push(sop1(save, SAVED, MINUS_ONE));
        body.extend(vop3_three(
            "v_cndmask_b32",
            RESULTS,
            int(0),
            vgpr(BIT),
            SAVED,
        ));
        body.extend([
            vop1("v_mov_b32", RESULTS + 1, int(5)),
            vop1("v_mov_b32", RESULTS + 2, vgpr(COLUMN)),
            sop1(restore, EXEC_LOW, SAVED),
        ]);
        for pixels in ran(&body, wave64) {
            for (pixel, got) in (0..).zip(&pixels) {
                let column = pixel % WIDTH;
                assert_eq!(
                    got[..4],
                    [1 << (column & 1), 5, column, CLEAR],
                    "pixel {pixel}, wave64 {wave64}"
                );
            }
        }
    }
}

/// A section storing inside is refused: the store would run in every lane
/// of the console's wave.
#[test]
fn refuses_sections_storing_inside() {
    let mut section = reduction("v_or_b32", BIT, 0, READ, (true, Mask::Saved));
    let at = section.len() - 1;
    section.splice(
        at..at,
        mubuf("buffer_store_dword", BIT, PLACE, DESCRIPTOR, int(0), 0),
    );
    let mut body = prelude(true);
    body.extend(section);
    body.push(vop1("v_mov_b32", RESULTS, READ));
    let refusal = lowered_stage(&storing(&body, true), &pixel_signatures()).unwrap_err();
    assert_eq!(refusal.reason, UNFOLLOWED);
}

/// A term by a mask past the saved one is refused: lanes outside the saved
/// mask run elsewhere on the host, where the console's section would take
/// their values.
#[test]
fn refuses_terms_past_the_saved_mask() {
    let mut body = prelude(true);
    body.extend(sections(&ASKED[..1], (true, Mask::Past)));
    let refusal = lowered_stage(&storing(&body, true), &pixel_signatures()).unwrap_err();
    assert_eq!(refusal.reason, UNFOLLOWED);
}
