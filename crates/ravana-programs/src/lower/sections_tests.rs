//! Whole-wave sections of compute programs in console waves of 64 lanes,
//! run as two host waves of 32 on the card: reductions over the console
//! wave as its compiler expands them, by DPP8, a row mirror, a permlane
//! across rows and a lane read across halves, each half's combined with the
//! other's; prefix sums of each lane's lanes up to it and below it, made
//! with DPP row shifts, lane reads and `EXEC` narrowed to rows; a section
//! the run does not follow, in a block every lane runs, lowered as it is;
//! and a reduction where not every lane runs refused with its block needed.

use super::halves_tests::{
    EXEC_LOW, LANE, MINUS_ONE, RESULTS, THREADS, VALUE, WAVE, below_sixteen, first_of, host,
    program, stored, words,
};
use super::options::{LowerModes, LowerSwitches};
use super::{LowerInput, lower};
use crate::emit::console_signature::ConsoleSignatures;
use crate::encode::{LITERAL, int, sop1, vgpr, vop1, vop2, vop3, vop3_three};
use crate::prepare::prepare;

/// The SGPR pair a section saves `EXEC` in.
const SAVED: u32 = 30;

/// The VGPR a section works in.
const WORK: u32 = 16;

/// The VGPR a section's permlane reads into, or its own masked value is
/// kept in.
const ACROSS: u32 = 17;

/// The SGPR the upper half's value is read into.
const UPPER: u32 = 32;

/// The SGPR code of `EXEC`'s high dword.
const EXEC_HIGH: u32 = 127;

/// The source code that says a DPP8 dword follows.
const DPP8: u32 = 0xE9;

/// The source code that says a DPP dword follows.
const DPP: u32 = 0xFA;

/// The DPP control reading each lane's mirror in its row of 16.
const ROW_MIRROR: u32 = 0x140;

/// The DPP8 dword of source `source` reading lanes `selects` of its group
/// of 8.
fn eights(source: u32, selects: [u32; 8]) -> u32 {
    (0..)
        .zip(selects)
        .fold(source, |word, (place, select): (u32, u32)| {
            word | (select << (8 + 3 * place))
        })
}

/// The DPP dword of source `source` with control `ctrl`, with bound control
/// where `bound`, every row and bank writing.
const fn rows(source: u32, ctrl: u32, bound: bool) -> u32 {
    source | (ctrl << 8) | ((bound as u32) << 19) | (0xF << 24) | (0xF << 28)
}

/// The source code of the constant `bits`, and the literal it needs.
const fn constant(bits: u32) -> (u32, Option<u32>) {
    match bits {
        0 => (int(0), None),
        u32::MAX => (MINUS_ONE, None),
        _ => (LITERAL, Some(bits)),
    }
}

/// The words of a section reducing `value`'s VGPR by `operation` over every
/// lane of the console wave, the lanes `EXEC` left out taking `identity`,
/// into the SGPR `read`, as the console's compiler expands a wave reduction
/// of 64 lanes.
pub(super) fn reduction(operation: &str, value: u32, identity: u32, read: u32) -> Vec<u32> {
    let mut words = vec![sop1("s_or_saveexec_b64", SAVED, MINUS_ONE)];
    let (code, literal) = constant(identity);
    words.extend(vop3_three("v_cndmask_b32", WORK, code, vgpr(value), SAVED));
    words.extend(literal);
    for selects in [
        [1, 0, 3, 2, 5, 4, 7, 6],
        [2, 2, 0, 0, 6, 6, 4, 4],
        [4, 4, 4, 4, 0, 0, 0, 0],
    ] {
        words.extend([vop2(operation, WORK, DPP8, WORK), eights(WORK, selects)]);
    }
    words.extend([
        vop2(operation, WORK, DPP, WORK),
        rows(WORK, ROW_MIRROR, true),
    ]);
    words.extend(vop3_three(
        "v_permlanex16_b32",
        ACROSS,
        vgpr(WORK),
        int(0),
        int(0),
    ));
    words.push(vop2(operation, WORK, vgpr(ACROSS), WORK));
    words.extend(vop3("v_readlane_b32", UPPER, vgpr(WORK), int(32)));
    words.push(vop2(operation, WORK, UPPER, WORK));
    words.extend(vop3("v_readlane_b32", read, vgpr(WORK), int(0)));
    words.push(sop1("s_mov_b64", EXEC_LOW, SAVED));
    words
}

/// The values of the console wave's lanes holding `thread`: three times
/// each thread's id plus one.
fn values_of(thread: u32) -> impl Iterator<Item = u32> {
    let first = first_of(thread);
    (first..first + WAVE).map(|other| 3 * other + 1)
}

/// Spec 11 3.13.2: reductions over the console wave of 64 lanes, by sum,
/// or, unsigned maximum and minimum, each half's taken over its host wave
/// and combined with the other's, give every lane of both console waves of
/// the group its console wave's.
#[test]
fn halves_reduce_their_console_waves() {
    let asked = [
        ("v_add_nc_u32", 0),
        ("v_or_b32", 0),
        ("v_max_u32", 0),
        ("v_min_u32", u32::MAX),
    ];
    let mut body = Vec::new();
    for (place, &(operation, identity)) in (0..).zip(&asked) {
        body.extend(reduction(operation, VALUE, identity, 40 + place));
    }
    for place in 0..4 {
        body.push(vop1("v_mov_b32", RESULTS + place, 40 + place));
    }
    let native = program(&words(&body), THREADS, 0);
    for found in stored(&native, [0; 4]) {
        for (thread, got) in (0..THREADS).zip(found) {
            let sum = values_of(thread).fold(0_u32, u32::wrapping_add);
            let or = values_of(thread).fold(0, |all, value| all | value);
            let max = values_of(thread).max().unwrap_or(0);
            let min = values_of(thread).min().unwrap_or(0);
            assert_eq!(got, [sum, or, max, min], "thread {thread}");
        }
    }
}

/// The words of a section making the sum of `value` over each lane's lanes
/// up to it, into [`WORK`], and below it, into [`ACROSS`]: sums within rows
/// of 16 by DPP shifts right of 1, 2, 4 and 8 with bound control, then each
/// row's lanes given the rows below by lane reads, `EXEC` narrowed to row 1,
/// to row 3, then to the upper 32 lanes; the lane's own value taken off.
fn prefix_sums(value: u32) -> Vec<u32> {
    let mut words = vec![sop1("s_or_saveexec_b64", SAVED, MINUS_ONE)];
    words.extend(vop3_three(
        "v_cndmask_b32",
        ACROSS,
        int(0),
        vgpr(value),
        SAVED,
    ));
    words.push(vop1("v_mov_b32", WORK, vgpr(ACROSS)));
    for shift in [1, 2, 4, 8] {
        words.extend([
            vop2("v_add_nc_u32", WORK, DPP, WORK),
            rows(WORK, 0x110 | shift, true),
        ]);
    }
    words.extend(vop3("v_readlane_b32", 40, vgpr(WORK), int(15)));
    words.extend(vop3("v_readlane_b32", 41, vgpr(WORK), int(47)));
    words.extend([sop1("s_mov_b64", EXEC_LOW, LITERAL), 0xFFFF_0000]);
    words.push(vop2("v_add_nc_u32", WORK, 40, WORK));
    words.extend([
        sop1("s_mov_b32", EXEC_LOW, int(0)),
        sop1("s_mov_b32", EXEC_HIGH, LITERAL),
        0xFFFF_0000,
    ]);
    words.push(vop2("v_add_nc_u32", WORK, 41, WORK));
    words.extend(vop3("v_readlane_b32", 42, vgpr(WORK), int(31)));
    words.push(sop1("s_mov_b32", EXEC_HIGH, MINUS_ONE));
    words.push(vop2("v_add_nc_u32", WORK, 42, WORK));
    words.push(sop1("s_mov_b64", EXEC_LOW, MINUS_ONE));
    words.push(vop2("v_sub_nc_u32", ACROSS, vgpr(WORK), ACROSS));
    words.push(sop1("s_mov_b64", EXEC_LOW, SAVED));
    words
}

/// Spec 11 3.13.2 and spec 12 8.8.4: the sum of each lane's value over the
/// lanes of its console wave up to it, and below it, made with `EXEC`
/// narrowed to rows inside the section, are prefix sums: each host wave
/// takes its own, and the upper half's lanes add the lower half's total.
#[test]
fn halves_sum_below_each_lane() {
    let body = [
        prefix_sums(VALUE),
        vec![
            vop1("v_mov_b32", RESULTS, vgpr(WORK)),
            vop1("v_mov_b32", RESULTS + 1, vgpr(ACROSS)),
            vop1("v_mov_b32", RESULTS + 2, vgpr(LANE)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
    ]
    .concat();
    let native = program(&words(&body), THREADS, 0);
    for found in stored(&native, [0; 4]) {
        for (thread, got) in (0..THREADS).zip(found) {
            let lane = thread % WAVE;
            let below: u32 = values_of(thread).take(lane as usize).sum();
            let value = 3 * thread + 1;
            assert_eq!(got, [below + value, below, lane, 0], "thread {thread}");
        }
    }
}

/// A section whose reduction is then tripled by a product the run does not
/// follow, in a block every lane runs, is lowered as it is: each step on
/// the host lanes, the lane read across halves exchanged, giving every lane
/// three times its console wave's or.
#[test]
fn sections_the_run_does_not_follow_lower_as_they_are() {
    let mut body = reduction("v_or_b32", VALUE, 0, 40);
    let restore = body.pop().unwrap_or_default();
    body.extend(vop3("v_mul_lo_u32", WORK, vgpr(WORK), int(3)));
    body.extend(vop3("v_readlane_b32", 40, vgpr(WORK), int(0)));
    body.push(restore);
    body.extend([
        vop1("v_mov_b32", RESULTS, 40),
        vop1("v_mov_b32", RESULTS + 1, int(0)),
        vop1("v_mov_b32", RESULTS + 2, int(0)),
        vop1("v_mov_b32", RESULTS + 3, int(0)),
    ]);
    let native = program(&words(&body), THREADS, 0);
    for found in stored(&native, [0; 4]) {
        for (thread, got) in (0..THREADS).zip(found) {
            let or = values_of(thread).fold(0, |all, value| all | value);
            assert_eq!(got[0], 3 * or, "thread {thread}");
        }
    }
}

/// Spec 11 3.13.2: a reduction in a branch some lanes of each console wave
/// skip is refused, "a wave reduction where not every lane runs", as the
/// halves cannot exchange there, and the branch's block is needed.
#[test]
fn refuses_reductions_where_not_every_lane_runs() {
    let inside = [
        reduction("v_or_b32", VALUE, 0, 40),
        vec![vop1("v_mov_b32", RESULTS, 40)],
    ]
    .concat();
    let body = [
        vec![vop1("v_mov_b32", RESULTS, int(0))],
        below_sixteen(&inside),
    ]
    .concat();
    let native = program(&words(&body), THREADS, 0);
    let prepared = prepare(&native).unwrap();
    let lowered = lower(&LowerInput {
        native: &native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host: host(),
        switches: LowerSwitches::default(),
        modes: LowerModes::default(),
    });
    let refusal = lowered.outcome.unwrap_err();
    assert_eq!(refusal.reason, "a wave reduction where not every lane runs");
    assert!(!lowered.needs.is_empty());
}
