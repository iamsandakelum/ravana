//! The tests of loops whose rounds the code states: such a loop gets no
//! round counter and runs every round it states, past the stage's limit
//! too, on WARP and on the card, tidied and untidied; a loop whose bound
//! the data gives keeps its counter and stops at the limit, and so does a
//! loop stating more rounds than are followed; with `RAVANA_COUNTED_LOOPS`
//! at `0` every loop keeps its counter.

use super::card::{
    LANES, STORED, UAV_VIEW, gpus, lane_program, lanes_ran, validated_with, viewing,
};
use super::options::{HostFacts, LowerSwitches};
use super::rounds::stated_rounds;
use super::tests::walked_on;
use crate::emit::switches::{LoopLimit, lower_switches};
use crate::encode::{LITERAL, int, sop1, sop2, sopc, sopk, sopp, vop1, vop2};
use crate::native;

/// The SGPR counting rounds.
const ROUNDS: u32 = 30;

/// The rounds the stated loops make, past the limit the tests set.
const STATED: u32 = 40;

/// The rounds a loop makes at the limit the tests set.
const LIMIT: u32 = 16;

/// The root constants: the bound a data-bound loop reads in s3.
const CONSTANTS: [u32; 4] = [0, 0, 0, STATED];

/// The switches: a limit of [`LIMIT`] rounds, loops whose rounds the code
/// states without a counter where `counted`.
fn switches(counted: bool) -> LowerSwitches {
    LowerSwitches {
        loop_limit: LoopLimit::parse(Some(&LIMIT.to_string())),
        counted_loops: counted,
        ..LowerSwitches::default()
    }
}

/// A program counting its rounds into VGPR [`STORED`], its loop counter
/// set up by `start`, and stepped and tested by `closer` before the loop's
/// branch back while SCC is set.
fn looping(start: &[u32], closer: &[u32]) -> native::Program {
    let back = i16::try_from(closer.len() + 2).unwrap();
    let body = [
        start.to_vec(),
        vec![vop1("v_mov_b32", STORED, int(0))],
        vec![vop2("v_add_nc_u32", STORED, int(1), STORED)],
        closer.to_vec(),
        vec![sopp("s_cbranch_scc1", -back)],
    ]
    .concat();
    viewing(&lane_program(&body, &[STORED], None), UAV_VIEW, LANES)
}

/// Counts from 0 to [`STATED`] by an add and a compare with a constant.
fn counting_up() -> native::Program {
    looping(
        &[sop1("s_mov_b32", ROUNDS, int(0))],
        &[
            sop2("s_add_u32", ROUNDS, ROUNDS, int(1)),
            sopc("s_cmp_lt_u32", ROUNDS, int(STATED)),
        ],
    )
}

/// Counts down from [`STATED`] to 0 by 16-bit immediates.
fn counting_down() -> native::Program {
    looping(
        &[sopk("s_movk_i32", ROUNDS, u16::try_from(STATED).unwrap())],
        &[
            sopk("s_addk_i32", ROUNDS, 0xFFFF),
            sopk("s_cmpk_lg_u32", ROUNDS, 0),
        ],
    )
}

/// Counts from 0 to the bound in s3, which the data gives.
fn counting_to_data() -> native::Program {
    looping(
        &[sop1("s_mov_b32", ROUNDS, int(0))],
        &[
            sop2("s_add_u32", ROUNDS, ROUNDS, int(1)),
            sopc("s_cmp_lt_u32", ROUNDS, 3),
        ],
    )
}

/// Counts from 0 by 1 while below 2^31: more rounds than are followed.
fn counting_too_far() -> native::Program {
    looping(
        &[sop1("s_mov_b32", ROUNDS, int(0))],
        &[
            sop2("s_add_u32", ROUNDS, ROUNDS, int(1)),
            sopc("s_cmp_lt_u32", ROUNDS, LITERAL),
            0x8000_0000,
        ],
    )
}

/// Counts down from [`STATED`] by 3 until it meets 0, which it steps past.
fn stepping_past() -> native::Program {
    looping(
        &[sop1("s_mov_b32", ROUNDS, int(STATED))],
        &[
            sop2("s_sub_u32", ROUNDS, ROUNDS, int(3)),
            sopc("s_cmp_lg_u32", ROUNDS, int(0)),
        ],
    )
}

/// The rounds the code states for the one loop of `native`, and how many
/// round counters its lowering makes by default.
fn stated(native: &native::Program) -> (Option<u32>, usize) {
    walked_on(native, |_, attempt| {
        let ir = attempt.ir;
        let mut loops = (0..ir.blocks.len()).filter_map(|header| {
            let closer = ir.blocks[header]
                .predecessors
                .iter()
                .copied()
                .find(|&from| {
                    attempt.reached(from) && attempt.place[from] >= attempt.place[header]
                })?;
            Some(stated_rounds(ir, &attempt.defs, header, closer, |from| {
                attempt.reached(from)
            }))
        });
        let rounds = loops.next().unwrap();
        assert!(loops.next().is_none());
        (rounds, attempt.counters.len())
    })
}

/// The code states 40 rounds counting up by an add and down by 16-bit
/// immediates, and such loops get no counter; a bound the data gives, a
/// count past 2^20 rounds and one that steps past its end state none, and
/// keep theirs.
#[test]
fn finds_the_rounds_the_code_states() {
    assert_eq!(stated(&counting_up()), (Some(STATED), 0));
    assert_eq!(stated(&counting_down()), (Some(STATED), 0));
    assert_eq!(stated(&counting_to_data()), (None, 1));
    assert_eq!(stated(&counting_too_far()), (None, 1));
    assert_eq!(stated(&stepping_past()), (None, 1));
}

/// Every lane counts the 40 rounds a loop states, past a limit of 16, and
/// 16 with counted loops off; a loop bounded by the data stops at 16.
#[test]
fn stated_loops_run_every_round() {
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [lane, lane, 0, 0]).collect();
    let cases = [
        (counting_up(), true, STATED),
        (counting_down(), true, STATED),
        (counting_up(), false, LIMIT),
        (counting_down(), false, LIMIT),
        (counting_to_data(), true, LIMIT),
    ];
    for (native, counted, rounds) in &cases {
        let output = validated_with(native, HostFacts::default(), switches(*counted));
        for mut gpu in gpus() {
            let ran = lanes_ran(&mut gpu, &output, CONSTANTS, &lanes, 1);
            for (got, lane) in ran.iter().zip(0..) {
                assert_eq!(
                    got.as_slice(),
                    &[*rounds, 0, 0, 0],
                    "counted {counted}, lane {lane}"
                );
            }
        }
    }
}

/// Counted loops are on by default and off where `RAVANA_COUNTED_LOOPS`
/// is `0`.
#[test]
fn counted_loops_are_on_unless_switched_off() {
    assert!(LowerSwitches::default().counted_loops);
    assert!(lower_switches(|_| None).counted_loops);
    let off = lower_switches(|name| (name == "RAVANA_COUNTED_LOOPS").then(|| String::from("0")));
    assert!(!off.counted_loops);
}
