//! Whole-wave sections of compute programs in console waves of 64 lanes,
//! run as two host waves of 32 on the card: reductions over the console
//! wave as its compiler expands them, by DPP8, a row mirror, a permlane
//! across rows and a lane read across halves, each half's combined with the
//! other's; prefix sums of each lane's lanes up to it and below it, made
//! with DPP row shifts, lane reads and `EXEC` narrowed to rows; a section
//! the run does not follow, in a block every lane runs, lowered as it is;
//! a section whose other values only joins nothing reads take, followed;
//! a reduction where not every lane runs refused with its block needed;
//! and a 16-bit wave sum lowered for a host whose waves have 64 lanes.

use super::card::{gpus_of_wave, ran, validated_for};
use super::checks::{half_nearest, widened};
use super::halves_tests::{
    EXEC_LOW, LANE, MINUS_ONE, RESULTS, THREADS, VALUE, WAVE, below_sixteen, first_of, host,
    program, stored, words,
};
use super::options::{HostFacts, LowerModes, LowerSwitches};
use super::{LowerInput, lower};
use crate::dxil::tests::signed;
use crate::emit::console_signature::ConsoleSignatures;
use crate::encode::{
    LITERAL, int, sop1, sopc, sopp, vgpr, vop1, vop2, vop3, vop3_carry, vop3_three, vopc,
};
use crate::prepare::prepare;

/// The SGPR pair a section saves `EXEC` in.
const SAVED: u32 = 30;

/// The VGPR a section works in.
pub(super) const WORK: u32 = 16;

/// The VGPR a section's permlane reads into, or its own masked value is
/// kept in.
pub(super) const ACROSS: u32 = 17;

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
pub(super) const fn rows(source: u32, ctrl: u32, bound: bool) -> u32 {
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
pub(super) fn prefix_sums(value: u32) -> Vec<u32> {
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

/// A reduction in a branch every lane takes alike, whose sums within rows
/// and across them only joins nothing reads take after the branch, the
/// permlane's register written over whole there, is followed: in the last
/// resort the program lowers with nothing named inexact, validates, and
/// every lane stores its console wave's or; counting every join, it is not
/// followed and named inexact.
#[test]
fn joins_nothing_reads_take_nothing_out_of_a_section() {
    let section = reduction("v_or_b32", VALUE, 0, 40);
    let skip = i16::try_from(section.len()).unwrap();
    let body = [
        vec![
            vop1("v_mov_b32", ACROSS, int(0)),
            sopc("s_cmp_eq_u32", 0, 0),
            sopp("s_cbranch_scc0", skip),
        ],
        section,
        vec![
            vop1("v_mov_b32", ACROSS, int(0)),
            vop1("v_mov_b32", RESULTS, 40),
            vop1("v_mov_b32", RESULTS + 1, int(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
    ]
    .concat();
    let native = program(&words(&body), THREADS, 0);
    let prepared = prepare(&native).unwrap();
    let lowered = lower(&LowerInput {
        program: 0,
        native: &native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host: host(),
        switches: LowerSwitches::default(),
        modes: LowerModes {
            last_resort: true,
            ..LowerModes::default()
        },
    });
    let output = lowered.outcome.unwrap();
    assert_eq!(output.finished.inexact, [] as [&str; 0]);
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
    for mut gpu in gpus_of_wave(32) {
        let dwords = ran(&mut gpu, &output, &[0; 8], &vec![0; 4 * THREADS as usize]);
        for (thread, got) in (0..THREADS).zip(dwords.chunks(4)) {
            let or = values_of(thread).fold(0, |all, value| all | value);
            assert_eq!(got, [or, 0, 0, 0], "thread {thread}");
        }
    }
    let every_join = lower(&LowerInput {
        program: 0,
        native: &native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host: host(),
        switches: LowerSwitches {
            section_joins: false,
            ..LowerSwitches::default()
        },
        modes: LowerModes {
            last_resort: true,
            ..LowerModes::default()
        },
    });
    assert_eq!(
        every_join.outcome.unwrap().finished.inexact,
        [
            "values of a whole-wave section the run does not follow, 0 where a later write keeps them"
        ]
    );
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
        program: 0,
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

/// The VGPR the high dwords of a 64-bit sum are made in.
const WORK_HIGH: u32 = 18;

/// The VGPRs DPP and permlane reads of a 64-bit sum's dwords go to.
const MOVED: [u32; 2] = [19, 20];

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The words adding the 64-bit values whose dwords `low` and `high` hold
/// into those of [`WORK`] and [`WORK_HIGH`], low dwords first, the high
/// ones taking their carry.
fn wide_add(low: u32, high: u32) -> Vec<u32> {
    [
        vop3_carry("v_add_co_u32", WORK, VCC_LOW, [low, vgpr(WORK), 0]).to_vec(),
        vec![vop2("v_add_co_ci_u32", WORK_HIGH, high, WORK_HIGH)],
    ]
    .concat()
}

/// The words of a section summing the 64-bit values whose dwords the
/// VGPRs `low` and `high` hold over every lane of the console wave, the
/// lanes `EXEC` left out taking 0, into the SGPRs from `read`, as the
/// console's compiler expands a 64-bit wave sum: DPP moves of both dwords,
/// then the two adds, the low one's carry into the high.
fn wide_reduction(low: u32, high: u32, read: u32) -> Vec<u32> {
    let mut words = vec![sop1("s_or_saveexec_b64", SAVED, MINUS_ONE)];
    words.extend(vop3_three("v_cndmask_b32", WORK, int(0), vgpr(low), SAVED));
    words.extend(vop3_three(
        "v_cndmask_b32",
        WORK_HIGH,
        int(0),
        vgpr(high),
        SAVED,
    ));
    let moves = [
        (
            DPP8,
            eights(WORK, [1, 0, 3, 2, 5, 4, 7, 6]),
            eights(WORK_HIGH, [1, 0, 3, 2, 5, 4, 7, 6]),
        ),
        (
            DPP8,
            eights(WORK, [2, 2, 0, 0, 6, 6, 4, 4]),
            eights(WORK_HIGH, [2, 2, 0, 0, 6, 6, 4, 4]),
        ),
        (
            DPP8,
            eights(WORK, [4, 4, 4, 4, 0, 0, 0, 0]),
            eights(WORK_HIGH, [4, 4, 4, 4, 0, 0, 0, 0]),
        ),
        (
            DPP,
            rows(WORK, ROW_MIRROR, true),
            rows(WORK_HIGH, ROW_MIRROR, true),
        ),
    ];
    for (code, first, second) in moves {
        words.extend([
            vop1("v_mov_b32", MOVED[0], code),
            first,
            vop1("v_mov_b32", MOVED[1], code),
            second,
        ]);
        words.extend(wide_add(vgpr(MOVED[0]), vgpr(MOVED[1])));
    }
    words.extend(vop3_three(
        "v_permlanex16_b32",
        MOVED[0],
        vgpr(WORK),
        int(0),
        int(0),
    ));
    words.extend(vop3_three(
        "v_permlanex16_b32",
        MOVED[1],
        vgpr(WORK_HIGH),
        int(0),
        int(0),
    ));
    words.extend(wide_add(vgpr(MOVED[0]), vgpr(MOVED[1])));
    words.extend(vop3("v_readlane_b32", UPPER, vgpr(WORK), int(32)));
    words.extend(vop3("v_readlane_b32", UPPER + 1, vgpr(WORK_HIGH), int(32)));
    words.extend(vop3_carry(
        "v_add_co_u32",
        WORK,
        VCC_LOW,
        [UPPER, vgpr(WORK), 0],
    ));
    words.push(vop2("v_add_co_ci_u32", WORK_HIGH, UPPER + 1, WORK_HIGH));
    words.extend(vop3("v_readlane_b32", read, vgpr(WORK), int(0)));
    words.extend(vop3("v_readlane_b32", read + 1, vgpr(WORK_HIGH), int(0)));
    words.push(sop1("s_mov_b64", EXEC_LOW, SAVED));
    words
}

/// Spec 12 3.19 and spec 11 3.13.2, the 64-bit integer sum (addendum of
/// 2026-12-04): each thread's 64-bit value, its id in the high dword and
/// 0xFFFFFF00 plus its id in the low, summed over the console wave of 64
/// lanes as its compiler expands it, gives every lane of both console
/// waves of the group its console wave's sum in both dwords, the halves'
/// high dwords combined with the carries of their low ones.
#[test]
fn halves_sum_64_bit_values() {
    let body = [
        vec![
            vop1("v_mov_b32", 14, vgpr(0)),
            vop2("v_add_nc_u32", 15, LITERAL, 0),
            0xFFFF_FF00,
        ],
        wide_reduction(15, 14, 40),
        vec![
            vop1("v_mov_b32", RESULTS, 40),
            vop1("v_mov_b32", RESULTS + 1, 41),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
    ]
    .concat();
    let native = program(&words(&body), THREADS, 0);
    for found in stored(&native, [0; 4]) {
        for (thread, got) in (0..THREADS).zip(found) {
            let first = first_of(thread);
            let sum = (first..first + WAVE).fold(0_u64, |sum, other| {
                sum.wrapping_add(
                    (u64::from(other) << 32) | u64::from(0xFFFF_FF00_u32.wrapping_add(other)),
                )
            });
            let expected = [
                u32::try_from(sum & 0xFFFF_FFFF).unwrap(),
                u32::try_from(sum >> 32).unwrap(),
                0,
                0,
            ];
            assert_eq!(got, expected, "thread {thread}");
        }
    }
}

/// The words of a section summing the 16-bit floats in the low halves of
/// `value`'s VGPR over every lane of the console wave into the SGPR
/// `read`, as the console's compiler expands a 16-bit wave sum: quad
/// swaps of pairs and of pairs of pairs, a half-row and a row mirror, a
/// permlane across rows and a lane read across halves, each `v_add_f16`
/// rounding.
fn half_reduction(value: u32, read: u32) -> Vec<u32> {
    let mut words = vec![sop1("s_or_saveexec_b64", SAVED, MINUS_ONE)];
    words.extend(vop3_three(
        "v_cndmask_b32",
        WORK,
        int(0),
        vgpr(value),
        SAVED,
    ));
    for ctrl in [0xB1, 0x4E, 0x141, ROW_MIRROR] {
        words.extend([vop2("v_add_f16", WORK, DPP, WORK), rows(WORK, ctrl, false)]);
    }
    words.extend(vop3_three(
        "v_permlanex16_b32",
        ACROSS,
        vgpr(WORK),
        int(0),
        int(0),
    ));
    words.push(vop2("v_add_f16", WORK, vgpr(ACROSS), WORK));
    words.extend(vop3("v_readlane_b32", UPPER, vgpr(WORK), int(32)));
    words.push(vop2("v_add_f16", WORK, UPPER, WORK));
    words.extend(vop3("v_readlane_b32", read, vgpr(WORK), int(0)));
    words.push(sop1("s_mov_b64", EXEC_LOW, SAVED));
    words
}

/// The 16-bit float sum of `a` and `b`, as halves' bits, rounded to the
/// nearest even.
fn half_added(a: u32, b: u32) -> u32 {
    half_nearest(widened(a) + widened(b))
}

/// Spec 12 8.10.1: a 16-bit wave sum of 64 terms 0x3C00 + 37t, as its
/// compiler expands it, gives every lane of each console wave of the group
/// the console's balanced tree in lane order, each step rounded, which is
/// not the sum taken in lane order.
#[test]
fn halves_sum_16_bit_floats_as_a_tree() {
    let body = [
        vec![
            vop2("v_mul_u32_u24", 14, int(37), LANE),
            vop2("v_add_nc_u32", 14, LITERAL, 14),
            0x3C00,
        ],
        half_reduction(14, 40),
        vec![
            vop1("v_mov_b32", RESULTS, 40),
            vop1("v_mov_b32", RESULTS + 1, int(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
    ]
    .concat();
    let mut level: Vec<u32> = (0..WAVE).map(|lane| 0x3C00 + 37 * lane).collect();
    let in_order = level.iter().fold(0, |sum, &term| half_added(sum, term));
    while level.len() > 1 {
        level = level
            .chunks(2)
            .map(|pair| half_added(pair[0], pair[1]))
            .collect();
    }
    let tree = level[0];
    assert_ne!(tree, in_order);
    let native = program(&words(&body), THREADS, 0);
    for found in stored(&native, [0; 4]) {
        for (thread, got) in (0..THREADS).zip(found) {
            assert_eq!(got, [tree, 0, 0, 0], "thread {thread}");
        }
    }
}

/// The VGPR pair a section's 64-bit float sum works in.
const DOUBLE: u32 = 20;

/// The VGPR pair DPP and permlane reads of a 64-bit float sum go to.
const DOUBLE_MOVED: u32 = 22;

/// The words of a section summing the doubles whose dwords the VGPRs `low`
/// and `high` hold over every lane of the console wave, the lanes `EXEC`
/// left out taking 0 from VGPRs the section clears first, into the SGPRs
/// from `read`, as the console's compiler expands a 64-bit float wave sum:
/// DPP moves of both dwords, each pair then added as doubles.
fn double_reduction(low: u32, high: u32, read: u32) -> Vec<u32> {
    let mut words = vec![
        sop1("s_or_saveexec_b64", SAVED, MINUS_ONE),
        vop1("v_mov_b32", DOUBLE, int(0)),
        vop1("v_mov_b32", DOUBLE + 1, int(0)),
    ];
    words.extend(vop3_three(
        "v_cndmask_b32",
        DOUBLE,
        vgpr(DOUBLE),
        vgpr(low),
        SAVED,
    ));
    words.extend(vop3_three(
        "v_cndmask_b32",
        DOUBLE + 1,
        vgpr(DOUBLE + 1),
        vgpr(high),
        SAVED,
    ));
    let moves = [
        (
            DPP8,
            eights(DOUBLE, [1, 0, 3, 2, 5, 4, 7, 6]),
            eights(DOUBLE + 1, [1, 0, 3, 2, 5, 4, 7, 6]),
        ),
        (
            DPP8,
            eights(DOUBLE, [2, 2, 0, 0, 6, 6, 4, 4]),
            eights(DOUBLE + 1, [2, 2, 0, 0, 6, 6, 4, 4]),
        ),
        (
            DPP8,
            eights(DOUBLE, [4, 4, 4, 4, 0, 0, 0, 0]),
            eights(DOUBLE + 1, [4, 4, 4, 4, 0, 0, 0, 0]),
        ),
        (
            DPP,
            rows(DOUBLE, ROW_MIRROR, true),
            rows(DOUBLE + 1, ROW_MIRROR, true),
        ),
    ];
    for (code, first, second) in moves {
        words.extend([
            vop1("v_mov_b32", DOUBLE_MOVED, code),
            first,
            vop1("v_mov_b32", DOUBLE_MOVED + 1, code),
            second,
        ]);
        words.extend(vop3("v_add_f64", DOUBLE, vgpr(DOUBLE_MOVED), vgpr(DOUBLE)));
    }
    for at in [0, 1] {
        words.extend(vop3_three(
            "v_permlanex16_b32",
            DOUBLE_MOVED + at,
            vgpr(DOUBLE + at),
            int(0),
            int(0),
        ));
    }
    words.extend(vop3("v_add_f64", DOUBLE, vgpr(DOUBLE_MOVED), vgpr(DOUBLE)));
    words.extend(vop3("v_readlane_b32", UPPER, vgpr(DOUBLE), int(32)));
    words.extend(vop3("v_readlane_b32", UPPER + 1, vgpr(DOUBLE + 1), int(32)));
    words.extend(vop3("v_add_f64", DOUBLE, UPPER, vgpr(DOUBLE)));
    words.extend(vop3("v_readlane_b32", read, vgpr(DOUBLE), int(0)));
    words.extend(vop3("v_readlane_b32", read + 1, vgpr(DOUBLE + 1), int(0)));
    words.push(sop1("s_mov_b64", EXEC_LOW, SAVED));
    words
}

/// Spec 12 3.19 and spec 11 3.13.2, the 64-bit float sum: the lanes below
/// 6 of each console wave put in 2.5 and the rest nothing, summed over the
/// console wave of 64 lanes as its compiler expands it and made a float,
/// give every lane of both console waves of the group 15; -1.5 from the
/// lanes below 3 gives -4.5.
#[test]
fn halves_sum_doubles() {
    for (below, high, sum) in [(6, 0x4004_0000, 15.0_f32), (3, 0xBFF8_0000, -4.5)] {
        let body = [
            vec![
                vop1("v_mov_b32", 14, int(0)),
                vop1("v_mov_b32", 15, LITERAL),
                high,
                vopc("v_cmpx_gt_u32", int(below), LANE),
            ],
            double_reduction(14, 15, 40),
            vec![
                sop1("s_mov_b64", EXEC_LOW, MINUS_ONE),
                vop1("v_cvt_f32_f64", RESULTS, 40),
                vop1("v_mov_b32", RESULTS + 1, int(0)),
                vop1("v_mov_b32", RESULTS + 2, int(0)),
                vop1("v_mov_b32", RESULTS + 3, int(0)),
            ],
        ]
        .concat();
        let native = program(&words(&body), THREADS, 0);
        for found in stored(&native, [0; 4]) {
            for (thread, got) in (0..THREADS).zip(found) {
                assert_eq!(
                    got,
                    [sum.to_bits(), 0, 0, 0],
                    "thread {thread}, below {below}"
                );
            }
        }
    }
}

/// On a host whose waves have 64 lanes, as an AMD card's, a 16-bit wave
/// sum of a console wave of 64 that a host wave runs whole lowers, where
/// every lane runs and in a branch some lanes skip, the program asking
/// for waves of 64 and passing the validator, where it was refused; no
/// card here runs waves of 64.
#[test]
fn whole_waves_sum_16_bit_floats() {
    let summed = [
        vec![
            vop2("v_mul_u32_u24", 14, int(37), LANE),
            vop2("v_add_nc_u32", 14, LITERAL, 14),
            0x3C00,
        ],
        half_reduction(14, 40),
        vec![vop1("v_mov_b32", RESULTS, 40)],
    ]
    .concat();
    let skipped = [
        vec![vop1("v_mov_b32", RESULTS, int(0))],
        below_sixteen(&summed),
    ]
    .concat();
    let wide = HostFacts {
        widest_wave: 64,
        amd: true,
        ..HostFacts::default()
    };
    for body in [summed, skipped] {
        let native = program(&words(&body), THREADS, 0);
        let output = validated_for(&native, wide);
        assert_eq!(output.finished.wave_size, Some(64));
    }
}
