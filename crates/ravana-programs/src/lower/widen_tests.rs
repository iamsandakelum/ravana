//! The ladder on the card, for compute programs in console waves of 64
//! lanes on a host whose waves have 32: a wave OR inside a branch some
//! lanes take, skipped where no lane is left, refused as lowered, is
//! translated without the skip, or with the branch taken by the whole
//! console wave where the skip is a branch on SCC; LDS exchanged between
//! the halves in a loop inside such a branch, which keeps waves of 64 as
//! lowered, translated with the branch taken by the whole console wave,
//! also where the console waves of a group take it each their own way,
//! their halves meeting on their own; two console waves of a group going
//! round a loop exchanging LDS their own number of times, lowered with its
//! back edge taken by each whole console wave and their halves meeting on
//! their own; a loop each lane leaves on its own, before a first-lane
//! read, translated with its branch taken by each host wave; and a loop
//! whose only way out lies in a block some lanes pass by each round,
//! widened as built, its head's branch taken with the wave, so the lanes
//! that leave early store what the console gives. With lane pairs first, a
//! stuck program no rule names and one refused for a scalar set in a
//! branch and read after it run two console lanes a host thread, and a
//! program widened first or one a built-in replacement stands in for does
//! not.

use std::collections::BTreeSet;

use super::card::{gpus_of_wave, ran};
use super::flow::SKIPPED_SCALAR;
use super::halves_tests::{
    DPP, EXEC_LOW, LANE, MINUS_ONE, RESULTS, THREADS, VALUE, WAVE, first_of, host, program, words,
};
use super::options::{HostFacts, LowerModes, LowerSwitches};
use super::sections_tests::{ACROSS, WORK, prefix_sums, reduction};
use super::{LowerInput, LowerOutput, lower};
use crate::dxil::tests::signed;
use crate::emit::console_signature::ConsoleSignatures;
use crate::emit::ladder::{LOCAL_APPROXIMATE, Ladder, Rung, WHOLE_WAVE, wide_skip_keys};
use crate::emit::switches::{LadderSwitches, LoopsWave, WaveForms, WaveLocal, WaveWide};
use crate::emit::translate::{HostProgram, Options};
use crate::encode::{
    LITERAL, ds, int, sop1, sop2, sopc, sopk, sopp, vgpr, vop1, vop2, vop3, vop3_three, vopc,
};
use crate::lanes::regions::{Regions, Variant};
use crate::lower::Refusal;
use crate::native;
use crate::prepare::{prepare, prepare_form};
use crate::replace::{NULL_SLOT, TITLE_SLOTS, built_in_for};

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The threads of a group of one console wave of 32 lanes.
const HALF_WAVE: u32 = 32;

/// The SGPR pair a branch saves `EXEC` in.
const BRANCH_SAVED: u32 = 24;

/// The SGPR pair a loop saves `EXEC` in.
const LOOP_SAVED: u32 = 26;

/// The SGPR a section's OR is read into.
const ORED: u32 = 40;

/// The VGPR holding the bit each lane gives the OR.
const BIT: u32 = 15;

/// The VGPR a loop counts in.
const COUNT: u32 = 14;

/// The VGPR holding the rounds less one a lane's loop goes.
const ROUNDS: u32 = 13;

/// The SGPR a first-lane read after the loop reads into.
const FIRST_READ: u32 = 21;

/// The VGPR holding the byte address of a thread's own LDS dword.
const OWN: u32 = 9;

/// The VGPR holding the byte address of the LDS dword of the thread 32
/// lanes away, in the other half.
const OTHER: u32 = 12;

/// The VGPR an LDS read reads into.
const GOT: u32 = 18;

/// The SGPR a loop counts its rounds down in.
const COUNTDOWN: u32 = 20;

/// The rounds of the loop exchanging LDS.
const ROUNDS_LEFT: u16 = 4;

/// The first of the two SGPRs holding a permlane's selectors.
const SELECTOR: u32 = 30;

/// The SGPR pair a lane mask is kept in from one block to a later one.
const KEPT: u32 = 28;

/// The SGPR a count of a mask's lanes is made in.
const COUNTED: u32 = 34;

/// The SGPR the first lane of the starting mask is found in.
const FIRST_LANE: u32 = 36;

/// The `op_sel` bits of a permlane fetching inactive lanes, the
/// destination's half select set too, as the console's code sets it.
const FETCH_INACTIVE: u32 = 0b1001 << 11;

/// The words of a DS instruction `name` of data `data` at the address in
/// `address`, its result in `destination`.
fn shared(name: &str, destination: u32, address: u32, data: u32) -> [u32; 2] {
    let [first, _] = ds(name, 0, 0, 0);
    [first, address | (data << 8) | (destination << 24)]
}

/// The words of a program in which every lane writes its value at its LDS
/// dword; the lanes below `s0`, by their thread's id where `by_thread`,
/// else by their console lane, in a branch skipped on the SCC of its
/// `s_and_saveexec_b64`, four times write their value and add the value
/// at the dword 32 lanes away to it; and then every lane writes its value
/// and stores the one 32 lanes away beside its own.
fn exchanging_below(by_thread: bool) -> Vec<u32> {
    let tested = if by_thread { 0 } else { LANE };
    let rounds = [
        shared("ds_write_b32", 0, OWN, VALUE).to_vec(),
        shared("ds_read_b32", GOT, OTHER, 0).to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            vop2("v_add_nc_u32", VALUE, vgpr(GOT), VALUE),
            sop2("s_sub_u32", COUNTDOWN, COUNTDOWN, int(1)),
            sopc("s_cmp_lg_u32", COUNTDOWN, int(0)),
        ],
    ]
    .concat();
    let back = -i16::try_from(rounds.len() + 1).unwrap();
    let inside = [
        vec![sopk("s_movk_i32", COUNTDOWN, ROUNDS_LEFT)],
        rounds,
        vec![sopp("s_cbranch_scc1", back)],
    ]
    .concat();
    [
        vec![
            vop2("v_lshlrev_b32", OWN, int(2), 0),
            vop2("v_xor_b32", OTHER, LITERAL, 0),
            32,
            vop2("v_lshlrev_b32", OTHER, int(2), OTHER),
        ],
        shared("ds_write_b32", 0, OWN, VALUE).to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            vopc("v_cmp_gt_u32", 0, tested),
            sop1("s_and_saveexec_b64", BRANCH_SAVED, VCC_LOW),
            sopp("s_cbranch_scc0", i16::try_from(inside.len()).unwrap()),
        ],
        inside,
        vec![sop2("s_or_b64", EXEC_LOW, EXEC_LOW, BRANCH_SAVED)],
        shared("ds_write_b32", 0, OWN, VALUE).to_vec(),
        shared("ds_read_b32", RESULTS, OTHER, 0).to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            vop1("v_mov_b32", RESULTS + 1, vgpr(VALUE)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
    ]
    .concat()
}

/// What each lane of a console wave stores as [`exchanging_below`] runs
/// with `below` lanes in the branch, as the console's lockstep gives it:
/// its partner's value and its own.
fn exchanged(below: u32) -> Vec<[u32; 2]> {
    let mut values: Vec<u32> = (0..WAVE).map(|lane| 3 * lane + 1).collect();
    let mut shared = values.clone();
    for _ in 0..ROUNDS_LEFT {
        for lane in 0..WAVE.min(below) {
            shared[lane as usize] = values[lane as usize];
        }
        let read: Vec<u32> = (0..WAVE).map(|lane| shared[(lane ^ 32) as usize]).collect();
        for lane in 0..WAVE.min(below) {
            let at = lane as usize;
            values[at] = values[at].wrapping_add(read[at]);
        }
    }
    (0..WAVE)
        .map(|lane| [values[(lane ^ 32) as usize], values[lane as usize]])
        .collect()
}

/// Spec 12 8.10.10: LDS exchanged between the halves in a loop inside a
/// branch some lanes skip, then used after it, needs waves of 64 as
/// lowered, the loop's blocks needed; the one branch around them is the
/// skip, not the loop's own branch on SCC; widened with lane pairs first
/// off, and run two console lanes a host thread with them on, the program
/// needs waves of 32, and each lane stores what the console's lockstep
/// gives, for 0, 10, 32, 40 and 64 lanes in the branch.
#[test]
fn widens_lds_exchanged_in_a_branch() {
    let native = program(&words(&exchanging_below(false)), WAVE, 4 * WAVE);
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
    assert_eq!(lowered.outcome.unwrap().finished.wave_size, Some(64));
    assert!(!lowered.needs.is_empty());
    let program = &prepared.program;
    let branching = program
        .blocks
        .iter()
        .position(|block| {
            block
                .ops
                .iter()
                .any(|op| op.machine.name() == "s_and_saveexec_b64")
        })
        .unwrap();
    let regions = Regions::of(program, &prepared.lanes, Variant::default()).unwrap();
    assert_eq!(regions.around(&lowered.needs, &prepared.lanes), [branching]);
    for (pairs_first, form) in [(false, Rung::Widened), (true, Rung::LanePairs)] {
        let ladder = LadderSwitches {
            local: WaveLocal::Off,
            wide: WaveWide::Every,
            deep_skips: false,
            pairs_first,
            ..LadderSwitches::default()
        };
        let (made, rung) = laddered(&native, ladder);
        assert_eq!(rung, form);
        let made = made.unwrap();
        assert_eq!(made.finished.wave_size, Some(32));
        for below in [0, 10, 32, 40, 64] {
            let expected = exchanged(below);
            for found in stored_by(&made, WAVE, below) {
                for (thread, got) in (0..WAVE).zip(found) {
                    let [partner, own] = expected[thread as usize];
                    assert_eq!(
                        got,
                        [partner, own, 0, 0],
                        "{form:?}, thread {thread}, below {below}"
                    );
                }
            }
        }
    }
}

/// The words of a branch the lanes below `s0` take, skipped by
/// `s_cbranch_execz` or, where `on_scc`, by `s_cbranch_scc0` on the SCC of
/// its `s_and_saveexec_b64`, inside which each lane's bit, 1 shifted by
/// half its console lane, goes into an OR over the console wave, which
/// is stored.
fn ored_below(on_scc: bool) -> Vec<u32> {
    let inside = [
        reduction("v_or_b32", BIT, 0, ORED),
        vec![vop1("v_mov_b32", RESULTS, ORED)],
    ]
    .concat();
    let skip = if on_scc {
        "s_cbranch_scc0"
    } else {
        "s_cbranch_execz"
    };
    [
        vec![
            vop2("v_lshrrev_b32", COUNT, int(1), LANE),
            vop1("v_mov_b32", BIT, int(1)),
            vop2("v_lshlrev_b32", BIT, vgpr(COUNT), BIT),
            vop1("v_mov_b32", RESULTS, int(0)),
            vop1("v_mov_b32", RESULTS + 1, int(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
            vopc("v_cmp_gt_u32", 0, LANE),
            sop1("s_and_saveexec_b64", BRANCH_SAVED, VCC_LOW),
            sopp(skip, i16::try_from(inside.len()).unwrap()),
        ],
        inside,
        vec![sop2("s_or_b64", EXEC_LOW, EXEC_LOW, BRANCH_SAVED)],
    ]
    .concat()
}

/// The OR each lane below `below` of a console wave stores: its bits for
/// half the lanes there, rounded up.
fn ored(below: u32) -> u32 {
    let bits = below.min(WAVE).div_ceil(2);
    if bits >= 32 {
        u32::MAX
    } else {
        (1 << bits) - 1
    }
}

/// The ladder's result for `native` with the ladder's switches `ladder`,
/// on a host whose waves have 32 lanes.
fn laddered(
    native: &native::Program,
    ladder: LadderSwitches,
) -> (Result<HostProgram, Refusal>, Rung) {
    laddered_as(native, ladder, [0; 16])
}

/// The short key of the sky probe fallback, a program the default order
/// widens first.
const SKY_PROBE: u64 = 0xB795_3A05_B189_DFC1;

/// The short key of a tiled shadow renderer, a program lane pairs run two
/// console lanes a host thread.
const PAIRED: u64 = 0x804B_342C_B4B9_D1E9;

/// The short key of a tree cull, a program whose stripped forms the
/// switch's marks keep marks in; it runs two console lanes a host thread
/// under more lane pairs, which the tests of marks switch off.
const MARKED: u64 = 0x5567_9A05_4764_9D0B;

/// The ladder's result for `native`, whose container's short key is `key`,
/// with the ladder's switches `ladder`, on a host whose waves have 32
/// lanes.
pub(super) fn laddered_keyed(
    native: &native::Program,
    ladder: LadderSwitches,
    key: u64,
) -> (Result<HostProgram, Refusal>, Rung) {
    let options = Options {
        host: host(),
        switches: LowerSwitches::default(),
        ladder,
    };
    let prepared = prepare(native).unwrap();
    Ladder {
        native,
        signatures: &ConsoleSignatures::default(),
        options: &options,
        digest: [0; 16],
        key,
        accc_only: false,
        modes: LowerModes::default(),
    }
    .run(&prepared)
}

/// The ladder's result for `native`, whose container's digest is `digest`,
/// with the ladder's switches `ladder`, on a host whose waves have 32
/// lanes.
fn laddered_as(
    native: &native::Program,
    ladder: LadderSwitches,
    digest: [u8; 16],
) -> (Result<HostProgram, Refusal>, Rung) {
    let options = Options {
        host: host(),
        switches: LowerSwitches::default(),
        ladder,
    };
    let prepared = prepare(native).unwrap();
    Ladder {
        native,
        signatures: &ConsoleSignatures::default(),
        options: &options,
        digest,
        key: 0,
        accc_only: false,
        modes: LowerModes::default(),
    }
    .run(&prepared)
}

/// The four dwords each thread of one group of `native`, as `made`
/// translates it, stores with `s0` as its first root constant, as the card
/// gives them; the program validated first.
fn stored_by(made: &HostProgram, threads: u32, s0: u32) -> Vec<Vec<[u32; 4]>> {
    assert_eq!(signed(&made.finished.container), made.finished.container);
    let output = LowerOutput {
        finished: made.finished.clone(),
        user_data: made.user_words.clone(),
        samplers: made.sampler_words.clone(),
        structures: made.structures.clone(),
        listed: Vec::new(),
        list_reads: Vec::new(),
        record_reads: Vec::new(),
        image_reads: Vec::new(),
        mesh: crate::lower::meshes::MeshMade::default(),
    };
    let start = vec![0; 4 * threads as usize];
    let mut user_data = [0; 8];
    user_data[0] = s0;
    gpus_of_wave(32)
        .into_iter()
        .map(|mut gpu| {
            ran(&mut gpu, &output, &user_data, &start)
                .chunks(4)
                .map(|chunk| [chunk[0], chunk[1], chunk[2], chunk[3]])
                .collect()
        })
        .collect()
}

/// Asserts that each thread of a group of one console wave running `made`
/// stores the OR of the bits below `s0` where it is below `s0`, else 0, for
/// `s0` 0, 1, 10, 33, 40 and 64.
fn ors_below(made: &HostProgram) {
    for below in [0, 1, 10, 33, 40, 64] {
        for found in stored_by(made, WAVE, below) {
            for (thread, got) in (0..WAVE).zip(found) {
                let expected = if thread < below { ored(below) } else { 0 };
                assert_eq!(got, [expected, 0, 0, 0], "thread {thread}, below {below}");
            }
        }
    }
}

/// Spec 12 8.10.6: a wave OR inside `if (t < s0)`, skipped by a branch on
/// the SCC of the branch's `s_and_saveexec_b64`, is refused as lowered,
/// "a wave reduction where not every lane runs", its block needed; the
/// branches around the needs are exactly that branch; the ladder, widening
/// every program and without local waves, takes it by the whole console
/// wave with lane pairs first off, and runs it two console lanes a host
/// thread with them on, and the program then needs waves of 32 and gives
/// for 64, 40, 33, 10 and 1 threads in the branch 0xFFFFFFFF, 0x000FFFFF,
/// 0x0001FFFF, 0x1F and 1, and 0 outside.
#[test]
fn widens_a_wave_or_in_a_branch() {
    let native = program(&words(&ored_below(true)), WAVE, 0);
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
    let program = &prepared.program;
    let ors = program
        .blocks
        .iter()
        .position(|block| {
            block
                .ops
                .iter()
                .any(|op| op.machine.name() == "v_permlanex16_b32")
        })
        .unwrap();
    assert_eq!(lowered.needs, BTreeSet::from([ors]));
    let branching = program
        .blocks
        .iter()
        .position(|block| {
            block
                .ops
                .iter()
                .any(|op| op.machine.name() == "s_and_saveexec_b64")
        })
        .unwrap();
    let regions = Regions::of(program, &prepared.lanes, Variant::default()).unwrap();
    assert_eq!(regions.around(&lowered.needs, &prepared.lanes), [branching]);
    for (pairs_first, form) in [(false, Rung::Widened), (true, Rung::LanePairs)] {
        let ladder = LadderSwitches {
            local: WaveLocal::Off,
            wide: WaveWide::Every,
            deep_skips: false,
            pairs_first,
            ..LadderSwitches::default()
        };
        let (made, rung) = laddered(&native, ladder);
        assert_eq!(rung, form);
        let made = made.unwrap();
        assert_eq!(made.finished.wave_size, Some(32));
        ors_below(&made);
    }
}

/// Spec 12 8.10.6: the same OR skipped by `s_cbranch_execz` is translated
/// without the skip, its lanes outside the branch walking the region with
/// `EXEC` clear, so every lane runs it and the halves exchange; the values
/// are the same.
#[test]
fn drops_the_skip_around_a_wave_or() {
    let native = program(&words(&ored_below(false)), WAVE, 0);
    let (made, rung) = laddered(&native, LadderSwitches::default());
    assert_eq!(rung, Rung::Skips);
    let made = made.unwrap();
    assert_eq!(made.finished.wave_size, Some(32));
    ors_below(&made);
}

/// Spec 12 3.5: a loop each lane leaves after its console lane modulo 8
/// rounds plus one, before a first-lane read the halves exchange, is
/// translated with the loop's branch taken by each host wave, needing
/// waves of 32: every thread of both console waves counts its own rounds
/// and reads its console wave's first lane's value.
#[test]
fn takes_loops_by_each_host_wave() {
    let looped = [
        vop2("v_and_b32", ROUNDS, int(7), LANE),
        vop1("v_mov_b32", COUNT, int(0)),
        sop1("s_mov_b64", LOOP_SAVED, EXEC_LOW),
        vop2("v_add_nc_u32", COUNT, int(1), COUNT),
        vopc("v_cmp_le_u32", vgpr(COUNT), ROUNDS),
        sop2("s_and_b64", EXEC_LOW, EXEC_LOW, VCC_LOW),
        sopp("s_cbranch_execnz", -4),
        sop1("s_mov_b64", EXEC_LOW, LOOP_SAVED),
        vop1("v_readfirstlane_b32", FIRST_READ, vgpr(VALUE)),
        vop1("v_mov_b32", RESULTS, vgpr(COUNT)),
        vop1("v_mov_b32", RESULTS + 1, FIRST_READ),
        vop1("v_mov_b32", RESULTS + 2, int(0)),
        vop1("v_mov_b32", RESULTS + 3, int(0)),
    ];
    let native = program(&words(&looped), THREADS, 0);
    let (made, rung) = laddered(&native, LadderSwitches::default());
    assert_eq!(rung, Rung::LoopWide);
    let made = made.unwrap();
    assert_eq!(made.finished.wave_size, Some(32));
    for found in stored_by(&made, THREADS, 0) {
        for (thread, got) in (0..THREADS).zip(found) {
            let rounds = (thread % WAVE) % 8 + 1;
            let first = first_of(thread);
            assert_eq!(got, [rounds, 3 * first + 1, 0, 0], "thread {thread}");
        }
    }
}

/// What each thread of a group of `threads` stores as [`exchanging_below`]
/// runs with the threads below `below` in the branch, the branch testing
/// the thread's id where `by_thread`, else its console lane, as the
/// console's lockstep gives it for each console wave: its partner's value
/// and its own.
fn exchanged_in(threads: u32, below: u32, by_thread: bool) -> Vec<[u32; 2]> {
    let mut stored = Vec::new();
    for first in (0..threads).step_by(WAVE as usize) {
        let inside = |lane: u32| {
            let tested = if by_thread { first + lane } else { lane };
            tested < below
        };
        let mut values: Vec<u32> = (0..WAVE).map(|lane| 3 * (first + lane) + 1).collect();
        let mut shared = values.clone();
        for _ in 0..ROUNDS_LEFT {
            for lane in (0..WAVE).filter(|&lane| inside(lane)) {
                shared[lane as usize] = values[lane as usize];
            }
            let read: Vec<u32> = (0..WAVE).map(|lane| shared[(lane ^ 32) as usize]).collect();
            for lane in (0..WAVE).filter(|&lane| inside(lane)) {
                let at = lane as usize;
                values[at] = values[at].wrapping_add(read[at]);
            }
        }
        stored.extend((0..WAVE).map(|lane| [values[(lane ^ 32) as usize], values[lane as usize]]));
    }
    stored
}

/// Spec 11 3.14.5 and spec 12 3.7 step 2: in a group of two console
/// waves, LDS exchanged between the halves in a loop inside a branch on
/// the thread's id, which each console wave takes its own way, needs waves
/// of 64 as lowered; with lane pairs first off the ladder widens the branch
/// with each console wave's halves meeting on their own, as a meeting of
/// the whole group inside it would wait for threads that took the other
/// way, and with them on it runs two console lanes a host thread; the
/// program then needs waves of 32, and each thread stores what the
/// console's lockstep gives, for 0, 40, 64, 100 and 128 threads in the
/// branch.
#[test]
fn widens_branches_each_console_wave_takes_its_own_way() {
    let native = program(&words(&exchanging_below(true)), THREADS, 4 * THREADS);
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
    assert_eq!(lowered.outcome.unwrap().finished.wave_size, Some(64));
    for (pairs_first, form) in [(false, Rung::Widened), (true, Rung::LanePairs)] {
        let ladder = LadderSwitches {
            local: WaveLocal::Off,
            wide: WaveWide::Every,
            deep_skips: false,
            pairs_first,
            ..LadderSwitches::default()
        };
        let (made, rung) = laddered(&native, ladder);
        assert_eq!(rung, form);
        let made = made.unwrap();
        assert_eq!(made.finished.wave_size, Some(32));
        for below in [0, 40, 64, 100, 128] {
            let expected = exchanged_in(THREADS, below, true);
            for found in stored_by(&made, THREADS, below) {
                for (thread, got) in (0..THREADS).zip(found) {
                    let [partner, own] = expected[thread as usize];
                    assert_eq!(
                        got,
                        [partner, own, 0, 0],
                        "{form:?}, thread {thread}, below {below}"
                    );
                }
            }
        }
    }
}

/// The words of a program each console wave of a group of two runs round
/// a loop 4 times, or 8 for the second, each lane leaving on its own: each
/// round every lane writes its value, `s0` added to it at the start, at its
/// LDS dword and adds the value at the dword 32 lanes away, in the other
/// half; then every lane stores its value and its rounds.
fn rounds_by_wave() -> Vec<u32> {
    let rounds = [
        shared("ds_write_b32", 0, OWN, VALUE).to_vec(),
        shared("ds_read_b32", GOT, OTHER, 0).to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            vop2("v_add_nc_u32", VALUE, vgpr(GOT), VALUE),
            vop2("v_add_nc_u32", COUNT, int(1), COUNT),
            vopc("v_cmp_lt_u32", vgpr(COUNT), ROUNDS),
            sop2("s_and_b64", EXEC_LOW, EXEC_LOW, VCC_LOW),
        ],
    ]
    .concat();
    let back = -i16::try_from(rounds.len() + 1).unwrap();
    [
        vec![
            vop2("v_lshlrev_b32", OWN, int(2), 0),
            vop2("v_xor_b32", OTHER, LITERAL, 0),
            32,
            vop2("v_lshlrev_b32", OTHER, int(2), OTHER),
            vop2("v_add_nc_u32", VALUE, 0, VALUE),
            vop2("v_lshrrev_b32", ROUNDS, int(6), 0),
            vop1("v_mov_b32", GOT, int(4)),
            vop2("v_lshlrev_b32", ROUNDS, vgpr(ROUNDS), GOT),
            vop1("v_mov_b32", COUNT, int(0)),
            sop1("s_mov_b64", LOOP_SAVED, EXEC_LOW),
        ],
        rounds,
        vec![
            sopp("s_cbranch_execnz", back),
            sop1("s_mov_b64", EXEC_LOW, LOOP_SAVED),
            vop1("v_mov_b32", RESULTS, vgpr(VALUE)),
            vop1("v_mov_b32", RESULTS + 1, vgpr(COUNT)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
    ]
    .concat()
}

/// Spec 12 8.10.11: two console waves of a group of 128 going round a loop
/// 4 and 8 times, exchanging LDS between their halves each round: with
/// each console wave's halves meeting on their own the loop's back edge is
/// the branch around the blocks needed; with it taken by each whole console
/// wave the program needs waves of 32 and no block, validates, and each
/// lane stores what the console gives, for `s0` 0, 1000 and 0xFFFFFF00.
#[test]
fn loops_each_console_wave_goes_round_its_own_times() {
    let native = program(&words(&rounds_by_wave()), THREADS, 4 * THREADS);
    let prepared = prepare(&native).unwrap();
    let pairs = LowerModes {
        pairs: true,
        ..LowerModes::default()
    };
    let lowered = |prepared: &crate::prepare::Prepared| {
        lower(&LowerInput {
            program: 0,
            native: &native,
            prepared,
            signatures: &ConsoleSignatures::default(),
            host: host(),
            switches: LowerSwitches::default(),
            modes: pairs,
        })
    };
    let first = lowered(&prepared);
    let latch = prepared
        .program
        .blocks
        .iter()
        .position(|block| {
            block
                .ops
                .iter()
                .any(|op| op.machine.name() == "s_cbranch_execnz")
        })
        .unwrap();
    let variant = Variant {
        pairs: true,
        ..Variant::default()
    };
    let regions = Regions::of(&prepared.program, &prepared.lanes, variant).unwrap();
    assert_eq!(regions.around(&first.needs, &prepared.lanes), [latch]);
    let wide = BTreeSet::from([latch]);
    let widened = prepare_form(&native, prepared.program.clone(), &wide, &BTreeSet::new()).unwrap();
    let made = lowered(&widened);
    assert!(made.needs.is_empty());
    let output = made.outcome.unwrap();
    assert_eq!(output.finished.wave_size, Some(32));
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
    for start in [0_u32, 1000, 0xFFFF_FF00] {
        let mut user_data = [0; 8];
        user_data[0] = start;
        for mut gpu in gpus_of_wave(32) {
            let dwords = ran(
                &mut gpu,
                &output,
                &user_data,
                &vec![0; 4 * THREADS as usize],
            );
            for (thread, got) in (0..THREADS).zip(dwords.chunks(4)) {
                let lower = thread & !32;
                let [a, b] = [lower, lower | 32].map(|at| (3 * at + 1).wrapping_add(start));
                let rounds = 4 << (thread / WAVE);
                let doubled = a.wrapping_add(b).wrapping_mul(1 << (rounds - 1));
                assert_eq!(got, [doubled, rounds, 0, 0], "thread {thread}, s0 {start}");
            }
        }
    }
}

/// The words of a program in which the lanes below 20 of each console wave
/// set a mask, a branch on an SCC every lane holds alike ends the block,
/// and a block after it counts the mask's lanes, which every lane stores.
fn counted_later() -> Vec<u32> {
    vec![
        vopc("v_cmp_gt_u32", int(20), LANE),
        sop1("s_mov_b64", KEPT, VCC_LOW),
        sopc("s_cmp_eq_u32", 0, 0),
        sopp("s_cbranch_scc0", 1),
        vop1("v_mov_b32", RESULTS + 1, int(0)),
        sop1("s_bcnt1_i32_b64", COUNTED, KEPT),
        vop1("v_mov_b32", RESULTS, COUNTED),
        vop1("v_mov_b32", RESULTS + 1, int(0)),
        vop1("v_mov_b32", RESULTS + 2, int(0)),
        vop1("v_mov_b32", RESULTS + 3, int(0)),
    ]
}

/// A count of a mask's lanes in a block after the one that set it, in a
/// group of two console waves whose halves meet on their own: the mask is
/// exchanged at the end of its own block, where a meeting can still start
/// new blocks, so the program lowers, validates, and every lane stores the
/// count of the lanes below 20 of its console wave.
#[test]
fn counts_a_mask_set_in_an_earlier_block() {
    let native = program(&words(&counted_later()), THREADS, 0);
    let prepared = prepare(&native).unwrap();
    let made = lower(&LowerInput {
        program: 0,
        native: &native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host: host(),
        switches: LowerSwitches::default(),
        modes: LowerModes {
            pairs: true,
            ..LowerModes::default()
        },
    });
    let output = made.outcome.unwrap();
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
    for mut gpu in gpus_of_wave(32) {
        let dwords = ran(&mut gpu, &output, &[0; 8], &vec![0; 4 * THREADS as usize]);
        for (thread, got) in (0..THREADS).zip(dwords.chunks(4)) {
            assert_eq!(got, [20, 0, 0, 0], "thread {thread}");
        }
    }
}

/// The words of a program whose first instruction finds the first lane its
/// console wave runs in the mask it starts with, and every lane stores 1
/// where it is that lane, else 0.
fn first_of_start() -> Vec<u32> {
    vec![
        sop1("s_ff1_i32_b64", FIRST_LANE, EXEC_LOW),
        vopc("v_cmp_eq_u32", FIRST_LANE, LANE),
        vop1("v_mov_b32", RESULTS + 1, int(1)),
        vop2("v_cndmask_b32", RESULTS, int(0), RESULTS + 1),
        vop1("v_mov_b32", RESULTS + 1, int(0)),
        vop1("v_mov_b32", RESULTS + 2, int(0)),
        vop1("v_mov_b32", RESULTS + 3, int(0)),
    ]
}

/// The first lane of the mask a console wave starts with, found in the
/// program's first block, in a group of two console waves whose halves meet
/// on their own: the mask, an input, is exchanged where it is read, so the
/// program lowers, validates, and the first lane of each console wave alone
/// stores 1.
#[test]
fn finds_the_first_lane_of_the_starting_mask() {
    let native = program(&words(&first_of_start()), THREADS, 0);
    let prepared = prepare(&native).unwrap();
    let made = lower(&LowerInput {
        program: 0,
        native: &native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host: host(),
        switches: LowerSwitches::default(),
        modes: LowerModes {
            pairs: true,
            ..LowerModes::default()
        },
    });
    let output = made.outcome.unwrap();
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
    for mut gpu in gpus_of_wave(32) {
        let dwords = ran(&mut gpu, &output, &[0; 8], &vec![0; 4 * THREADS as usize]);
        for (thread, got) in (0..THREADS).zip(dwords.chunks(4)) {
            let first = u32::from(thread % WAVE == 0);
            assert_eq!(got, [first, 0, 0, 0], "thread {thread}");
        }
    }
    let refused = lower(&LowerInput {
        program: 0,
        native: &native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host: host(),
        switches: LowerSwitches {
            start_masks: false,
            ..LowerSwitches::default()
        },
        modes: LowerModes {
            pairs: true,
            ..LowerModes::default()
        },
    });
    assert_eq!(
        refused.outcome.unwrap_err().reason,
        "a lane mask exchanged after its block, in a group of several console waves"
    );
}

/// The short keys `RAVANA_WAVE_WIDE_SKIP` names: sixteen hex digits each,
/// commas and spaces between, anything else left out.
#[test]
fn wide_skip_names_short_keys() {
    assert_eq!(
        wide_skip_keys(Some("0123456789abcdef, FEDCBA9876543210,xyz,1234")),
        [0x0123_4567_89AB_CDEF, 0xFEDC_BA98_7654_3210]
    );
    assert_eq!(wide_skip_keys(None), [] as [u64; 0]);
}

/// The words of a branch the lanes below 16 of each console wave take, in
/// waves of 64 lanes where `wave64`, else of 32, skipped by
/// `s_cbranch_execz` or, where `on_scc`, by `s_cbranch_scc0` on the SCC of
/// its saveexec, inside which a permlane across rows fetching inactive
/// lanes reads into the first result the value of the lane the reversed
/// selectors pick in the other row.
fn fetched_below_sixteen(wave64: bool, on_scc: bool) -> Vec<u32> {
    let [head, tail] = vop3_three(
        "v_permlanex16_b32",
        RESULTS,
        vgpr(VALUE),
        SELECTOR,
        SELECTOR + 1,
    );
    let (saved, joined) = if wave64 {
        ("s_and_saveexec_b64", "s_or_b64")
    } else {
        ("s_and_saveexec_b32", "s_or_b32")
    };
    let skip = if on_scc {
        "s_cbranch_scc0"
    } else {
        "s_cbranch_execz"
    };
    vec![
        sop1("s_mov_b32", SELECTOR, LITERAL),
        0x89AB_CDEF,
        sop1("s_mov_b32", SELECTOR + 1, LITERAL),
        0x0123_4567,
        vop1("v_mov_b32", RESULTS, int(0)),
        vop1("v_mov_b32", RESULTS + 1, int(0)),
        vop1("v_mov_b32", RESULTS + 2, int(0)),
        vop1("v_mov_b32", RESULTS + 3, int(0)),
        vopc("v_cmp_gt_u32", int(16), LANE),
        sop1(saved, BRANCH_SAVED, VCC_LOW),
        sopp(skip, 2),
        head | FETCH_INACTIVE,
        tail,
        sop2(joined, EXEC_LOW, EXEC_LOW, BRANCH_SAVED),
    ]
}

/// What thread `thread` stores running [`fetched_below_sixteen`] in console
/// waves of `wave` lanes: below lane 16, the value of the lane of its wave
/// 31 less its own, which runs outside the branch; else nothing.
fn fetched(thread: u32, wave: u32) -> [u32; 4] {
    let lane = thread % wave;
    if lane >= 16 {
        return [0; 4];
    }
    [3 * (thread - lane + 31 - lane) + 1, 0, 0, 0]
}

/// A permlane across rows fetching inactive lanes inside a branch the
/// lanes below 16 take is refused as lowered, its block needed; with every
/// stuck program widened the ladder takes it, in console waves of 64 by
/// dropping the execz skip or widening the branch skipped on SCC, in
/// console waves of 32 by widening it for the fetch; every lane below 16
/// then stores the value of the lane the selectors pick in the other row,
/// where no lane runs the branch. By default with lane pairs first off, as
/// none of them is a scene kernel, only the one in console waves of 64
/// skipped on SCC is widened, as built, its other forms all inexact; the
/// others are not. With them on, that one runs two console lanes a host
/// thread instead, and stores the same.
#[test]
fn fetches_inactive_lanes_in_a_branch_taken_whole() {
    let every = LadderSwitches {
        wide: WaveWide::Every,
        ..without_pairs_first()
    };
    for (wave64, on_scc, rung, widened) in [
        (true, false, Rung::Skips, false),
        (true, true, Rung::Widened, true),
        (false, false, Rung::FetchWidened, false),
        (false, true, Rung::FetchWidened, false),
    ] {
        let wave = if wave64 { WAVE } else { WAVE / 2 };
        let case = format!("wave64 {wave64}, on SCC {on_scc}");
        let mut native = program(&words(&fetched_below_sixteen(wave64, on_scc)), wave, 0);
        native.wave64 = wave64;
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
        assert!(refusal.outside_branch(), "{case}: {}", refusal.reason);
        assert!(!lowered.needs.is_empty(), "{case}");
        let (_, by_default) = laddered(&native, without_pairs_first());
        assert_eq!(
            matches!(by_default, Rung::Widened | Rung::FetchWidened),
            widened,
            "{case}: {by_default:?}"
        );
        let (paired, with_pairs) = laddered(&native, LadderSwitches::default());
        assert_eq!(
            with_pairs == Rung::LanePairs,
            widened,
            "{case}: {with_pairs:?}"
        );
        let (made, got) = laddered(&native, every);
        assert_eq!(got, rung, "{case}");
        let made = made.unwrap();
        let forms = if widened {
            vec![made, paired.unwrap()]
        } else {
            vec![made]
        };
        for made in forms {
            assert_eq!(made.finished.wave_size, Some(32), "{case}");
            for found in stored_by(&made, wave, 0) {
                for (thread, got) in (0..wave).zip(found) {
                    assert_eq!(got, fetched(thread, wave), "thread {thread}, {case}");
                }
            }
        }
    }
}

/// Where only programs reading a lane mask as data are widened, a fetch of
/// inactive lanes in a branch of console waves of 32 stays refused.
#[test]
fn widens_fetches_only_where_every_stuck_program_is() {
    let mut native = program(&words(&fetched_below_sixteen(false, false)), WAVE / 2, 0);
    native.wave64 = false;
    let ladder = LadderSwitches {
        wide: WaveWide::MaskOnly,
        ..LadderSwitches::default()
    };
    let (made, rung) = laddered(&native, ladder);
    assert!(made.unwrap_err().outside_branch());
    assert_eq!(rung, Rung::Plain);
}

/// Spec 12 3.7 with pair meetings: the wave OR in a branch the lanes below
/// `s0` take, skipped on SCC, in a group of two console waves, widened with
/// lane pairs first off, so that each console wave's halves meet on their
/// own: every lane below `s0` of each console wave stores the OR of its
/// console wave's bits there.
#[test]
fn widens_a_wave_or_in_a_branch_of_two_console_waves() {
    let native = program(&words(&ored_below(true)), THREADS, 0);
    let ladder = LadderSwitches {
        local: WaveLocal::Off,
        wide: WaveWide::Every,
        deep_skips: false,
        pairs_first: false,
        ..LadderSwitches::default()
    };
    let (made, rung) = laddered(&native, ladder);
    assert_eq!(rung, Rung::Widened);
    let made = made.unwrap();
    for below in [1, 10, 33, 40, 64] {
        for found in stored_by(&made, THREADS, below) {
            for (thread, got) in (0..THREADS).zip(found) {
                let lane = thread % WAVE;
                let expected = if lane < below { ored(below) } else { 0 };
                assert_eq!(got, [expected, 0, 0, 0], "thread {thread}, below {below}");
            }
        }
    }
}

/// The words of a branch the lanes below `s0` take, skipped where none is
/// left, setting SCC to whether `s1` is 7 inside, `EXEC` put back by a move
/// that leaves SCC as it is, and a branch on SCC after the join storing 2
/// where taken, else 1.
fn scc_after_a_branch() -> Vec<u32> {
    vec![
        vopc("v_cmp_gt_u32", 0, LANE),
        sop1("s_and_saveexec_b32", BRANCH_SAVED, VCC_LOW),
        sopp("s_cbranch_execz", 1),
        sopc("s_cmp_eq_u32", 1, int(7)),
        sop1("s_mov_b32", EXEC_LOW, BRANCH_SAVED),
        sopp("s_cbranch_scc1", 2),
        vop1("v_mov_b32", RESULTS, int(1)),
        sopp("s_branch", 1),
        vop1("v_mov_b32", RESULTS, int(2)),
        vop1("v_mov_b32", RESULTS + 1, int(0)),
        vop1("v_mov_b32", RESULTS + 2, int(0)),
        vop1("v_mov_b32", RESULTS + 3, int(0)),
    ]
}

/// Spec 12 8.10.8: `if (t < s0) { SCC = (s1 == 7) }` with a branch on SCC
/// after the join, in console waves of 32 lanes, is refused as lowered, "a
/// lane mask read as data"; the ladder widens it at the skip, and every
/// lane stores, for (lanes inside, s1), (0, 7) 1, (10, 7) 2, (10, 3) 1,
/// (32, 3) 1 and (32, 7) 2.
#[test]
fn widens_an_scc_set_in_a_branch() {
    let mut native = program(&words(&scc_after_a_branch()), HALF_WAVE, 0);
    native.wave64 = false;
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
    assert_eq!(
        lowered.outcome.unwrap_err().reason,
        "a lane mask read as data"
    );
    let (made, rung) = laddered(&native, LadderSwitches::default());
    assert_eq!(rung, Rung::MaskWidened);
    let made = made.unwrap();
    assert_eq!(signed(&made.finished.container), made.finished.container);
    let output = LowerOutput {
        finished: made.finished.clone(),
        user_data: made.user_words.clone(),
        samplers: made.sampler_words.clone(),
        structures: made.structures.clone(),
        listed: Vec::new(),
        list_reads: Vec::new(),
        record_reads: Vec::new(),
        image_reads: Vec::new(),
        mesh: crate::lower::meshes::MeshMade::default(),
    };
    for (below, value, expected) in [(0, 7, 1), (10, 7, 2), (10, 3, 1), (32, 3, 1), (32, 7, 2)] {
        let mut user_data = [0; 8];
        user_data[0] = below;
        user_data[1] = value;
        for mut gpu in gpus_of_wave(32) {
            let start = vec![0; 4 * HALF_WAVE as usize];
            let dwords = ran(&mut gpu, &output, &user_data, &start);
            for (thread, got) in (0..HALF_WAVE).zip(dwords.chunks(4)) {
                assert_eq!(
                    got,
                    [expected, 0, 0, 0],
                    "thread {thread}, s0 {below}, s1 {value}"
                );
            }
        }
    }
}

/// With lane pairs first off, a program whose console wave is its unit of
/// work is widened as it was built before any other rung: in the default
/// order where its short key is ruled so, and in the earlier order,
/// `scenes`, where its digest is in the whole-wave table, so the wave OR in
/// a branch of each of a group's two console waves takes every lane of its
/// console wave, as on the console. In the earlier order the same program
/// by another digest is widened as built too, before the forms of local
/// waves that would leave each half on its own; in the default order,
/// ruled by nothing, it takes those forms before any widening; and with the
/// switch at `never` it is not widened either.
#[test]
fn widens_programs_whose_console_wave_is_their_unit_of_work_first() {
    let native = program(&words(&ored_below(true)), THREADS, 0);
    let unpaired = without_pairs_first();
    let scenes = LadderSwitches {
        wide: WaveWide::Scenes,
        ..unpaired
    };
    let (ruled, by_key) = laddered_keyed(&native, unpaired, SKY_PROBE);
    assert_eq!(by_key, Rung::Widened);
    let (made, rung) = laddered_as(&native, scenes, WHOLE_WAVE[0]);
    assert_eq!(rung, Rung::Widened);
    for made in [made.unwrap(), ruled.unwrap()] {
        assert_eq!(made.finished.inexact, [] as [&str; 0]);
        for below in [1, 10, 33, 40, 64] {
            for found in stored_by(&made, THREADS, below) {
                for (thread, got) in (0..THREADS).zip(found) {
                    let lane = thread % WAVE;
                    let expected = if lane < below { ored(below) } else { 0 };
                    assert_eq!(got, [expected, 0, 0, 0], "thread {thread}, below {below}");
                }
            }
        }
    }
    let (elsewhere, other) = laddered(&native, scenes);
    assert_eq!(other, Rung::Widened);
    assert_eq!(elsewhere.unwrap().finished.inexact, [] as [&str; 0]);
    let (_, unruled) = laddered(&native, unpaired);
    assert_ne!(unruled, Rung::Widened);
    let never = LadderSwitches {
        wide: WaveWide::Never,
        ..unpaired
    };
    let (_, unwidened) = laddered_as(&native, never, WHOLE_WAVE[0]);
    assert_ne!(unwidened, Rung::Widened);
}

/// Unless lane pairs are switched off, a program ruled to run two console
/// lanes a host thread, a wave OR inside a branch the lanes below `s0`
/// take, does so before any other form, needing waves of 32, in a group of
/// one console wave and of two: each thread stores the OR of its console
/// wave's bits below `s0` where its console lane is below `s0`, else 0,
/// for `s0` 0, 1, 10, 33, 40 and 64. With them off it is widened first.
#[test]
fn runs_ruled_programs_two_console_lanes_a_host_thread() {
    let ladder = LadderSwitches::default();
    let native = program(&words(&ored_below(true)), WAVE, 0);
    let (made, rung) = laddered_keyed(&native, ladder, PAIRED);
    assert_eq!(rung, Rung::LanePairs);
    let made = made.unwrap();
    assert_eq!(made.finished.wave_size, Some(32));
    ors_below(&made);
    let unpaired = LadderSwitches {
        lane_pairs: false,
        ..ladder
    };
    let (_, unswitched) = laddered_keyed(&native, unpaired, PAIRED);
    assert_eq!(unswitched, Rung::Widened);
    let group = program(&words(&ored_below(true)), THREADS, 0);
    let (made, rung) = laddered_keyed(&group, ladder, PAIRED);
    assert_eq!(rung, Rung::LanePairs);
    let made = made.unwrap();
    assert_eq!(made.finished.wave_size, Some(32));
    for below in [0, 1, 10, 33, 40, 64] {
        for found in stored_by(&made, THREADS, below) {
            for (thread, got) in (0..THREADS).zip(found) {
                let expected = if thread % WAVE < below {
                    ored(below)
                } else {
                    0
                };
                assert_eq!(got, [expected, 0, 0, 0], "thread {thread}, below {below}");
            }
        }
    }
}

/// A ruled program sharing memory runs two console lanes a host thread
/// too: each lane writes its value at its own dword, the group meets, and
/// each reads the value of the lane 32 away, besides a wave OR inside a
/// branch, in a group of one console wave and of two; each thread stores
/// the OR as before and its partner's value. With lane pairs off it takes
/// another form.
#[test]
fn runs_ruled_programs_sharing_memory_two_console_lanes_a_host_thread() {
    let body = [
        vec![
            vop2("v_lshlrev_b32", OWN, int(2), 0),
            vop2("v_xor_b32", OTHER, LITERAL, 0),
            32,
            vop2("v_lshlrev_b32", OTHER, int(2), OTHER),
        ],
        shared("ds_write_b32", 0, OWN, VALUE).to_vec(),
        vec![sopp("s_waitcnt", 0), sopp("s_barrier", 0)],
        shared("ds_read_b32", GOT, OTHER, 0).to_vec(),
        vec![sopp("s_waitcnt", 0)],
        ored_below(true),
        vec![vop1("v_mov_b32", RESULTS + 1, vgpr(GOT))],
    ]
    .concat();
    for threads in [WAVE, THREADS] {
        let native = program(&words(&body), threads, 4 * threads);
        let (made, rung) = laddered_keyed(&native, LadderSwitches::default(), PAIRED);
        assert_eq!(rung, Rung::LanePairs, "{threads} threads");
        let made = made.unwrap();
        assert_eq!(made.finished.wave_size, Some(32));
        for below in [0, 1, 10, 33, 40, 64] {
            for found in stored_by(&made, threads, below) {
                for (thread, got) in (0..threads).zip(found) {
                    let ors = if thread % WAVE < below {
                        ored(below)
                    } else {
                        0
                    };
                    let partner = 3 * (thread ^ 32) + 1;
                    assert_eq!(
                        got,
                        [ors, partner, 0, 0],
                        "thread {thread}, below {below}, {threads} threads"
                    );
                }
            }
        }
        let unpaired = LadderSwitches {
            lane_pairs: false,
            ..LadderSwitches::default()
        };
        let (_, rung) = laddered_keyed(&native, unpaired, PAIRED);
        assert_ne!(rung, Rung::LanePairs, "{threads} threads");
    }
}

/// The ladder's switches with lane pairs first off.
fn without_pairs_first() -> LadderSwitches {
    LadderSwitches {
        pairs_first: false,
        ..LadderSwitches::default()
    }
}

/// Asserts that each thread of a group of `threads` running `made` stores
/// the OR of its console wave's bits below `s0` where its console lane is
/// below `s0`, else 0, for `s0` 0, 1, 10, 33, 40 and 64.
fn ors_below_in(made: &HostProgram, threads: u32) {
    for below in [0, 1, 10, 33, 40, 64] {
        for found in stored_by(made, threads, below) {
            for (thread, got) in (0..threads).zip(found) {
                let expected = if thread % WAVE < below {
                    ored(below)
                } else {
                    0
                };
                assert_eq!(got, [expected, 0, 0, 0], "thread {thread}, below {below}");
            }
        }
    }
}

/// Under lane pairs first as without them, a program the default order
/// widens first, a wave OR inside a branch the lanes below `s0` take, is
/// widened as built before any other form, exact and needing waves of 32,
/// in a group of one console wave and of two, and stores what the console
/// does, where the same program no rule names runs two console lanes a
/// host thread.
#[test]
fn keeps_programs_widened_first_widened() {
    for threads in [WAVE, THREADS] {
        let native = program(&words(&ored_below(true)), threads, 0);
        for ladder in [LadderSwitches::default(), without_pairs_first()] {
            let (made, rung) = laddered_keyed(&native, ladder, SKY_PROBE);
            assert_eq!(rung, Rung::Widened, "{threads} threads");
            let made = made.unwrap();
            assert_eq!(made.finished.wave_size, Some(32));
            assert_eq!(made.finished.inexact, [] as [&str; 0]);
            ors_below_in(&made, threads);
        }
        let (_, unruled) = laddered_keyed(&native, LadderSwitches::default(), 0);
        assert_eq!(unruled, Rung::LanePairs, "{threads} threads");
    }
}

/// Unless lane pairs first are switched off, a stuck program no rule or
/// list names, the same OR, runs two console lanes a host thread once its
/// exact forms are refused, before the forms that may give a lane
/// otherwise than the console: exact, in a group of one console wave and
/// of two, where with them off it takes local waves without the
/// allocation idiom proven, each half answering for its own lanes.
#[test]
fn runs_stuck_programs_two_console_lanes_a_host_thread_before_inexact_forms() {
    for threads in [WAVE, THREADS] {
        let native = program(&words(&ored_below(true)), threads, 0);
        let (made, rung) = laddered_keyed(&native, LadderSwitches::default(), 0);
        assert_eq!(rung, Rung::LanePairs, "{threads} threads");
        let made = made.unwrap();
        assert_eq!(made.finished.wave_size, Some(32));
        assert_eq!(made.finished.inexact, [] as [&str; 0]);
        ors_below_in(&made, threads);
        let (unpaired, rung) = laddered_keyed(&native, without_pairs_first(), 0);
        assert_eq!(rung, Rung::LocalApproximate, "{threads} threads");
        assert_eq!(unpaired.unwrap().finished.inexact, [LOCAL_APPROXIMATE]);
    }
}

/// The SGPR a branch some lanes take sets, read after it.
const SET: u32 = 38;

/// The words of a branch the lanes below `s0` take, skipped where none is
/// left, writing 2 to an SGPR that holds 1 before it, which every lane
/// stores after the join: the console's wave runs the branch's scalar code
/// once any of its lanes takes it, so every lane of a console wave with a
/// lane below `s0` stores 2, and every lane of one without stores 1.
fn scalar_set_in_a_branch() -> Vec<u32> {
    vec![
        sop1("s_mov_b32", SET, int(1)),
        vopc("v_cmp_gt_u32", 0, LANE),
        sop1("s_and_saveexec_b64", BRANCH_SAVED, VCC_LOW),
        sopp("s_cbranch_execz", 1),
        sop1("s_mov_b32", SET, int(2)),
        sop2("s_or_b64", EXEC_LOW, EXEC_LOW, BRANCH_SAVED),
        vop1("v_mov_b32", RESULTS, SET),
        vop1("v_mov_b32", RESULTS + 1, int(0)),
        vop1("v_mov_b32", RESULTS + 2, int(0)),
        vop1("v_mov_b32", RESULTS + 3, int(0)),
    ]
}

/// Unless lane pairs first are switched off, a program refused for a
/// lane mask read as data, an SGPR set in a branch the lanes below `s0`
/// take and read after it, runs two console lanes a host thread rather
/// than being widened around the branch: exact, in a group of one console
/// wave and of two, every lane storing 2 where its console wave has a
/// lane below `s0`, the lanes of the half with none among them, else 1.
/// With them off it is widened for the mask in a group of one console
/// wave, as before, and in a group of two, which that widening refuses,
/// it takes the last resort's form, each lane joining the SGPR by its own
/// way, named inexact.
#[test]
fn runs_programs_refused_for_a_mask_two_console_lanes_a_host_thread() {
    for threads in [WAVE, THREADS] {
        let native = program(&words(&scalar_set_in_a_branch()), threads, 0);
        let (made, rung) = laddered_keyed(&native, LadderSwitches::default(), 0);
        assert_eq!(rung, Rung::LanePairs, "{threads} threads");
        let made = made.unwrap();
        assert_eq!(made.finished.wave_size, Some(32));
        assert_eq!(made.finished.inexact, [] as [&str; 0]);
        for below in [0, 1, 10, 33, 64] {
            let expected = if below > 0 { 2 } else { 1 };
            for found in stored_by(&made, threads, below) {
                for (thread, got) in (0..threads).zip(found) {
                    assert_eq!(got, [expected, 0, 0, 0], "thread {thread}, below {below}");
                }
            }
        }
    }
    let native = program(&words(&scalar_set_in_a_branch()), WAVE, 0);
    let (_, rung) = laddered_keyed(&native, without_pairs_first(), 0);
    assert_eq!(rung, Rung::MaskWidened);
    let group = program(&words(&scalar_set_in_a_branch()), THREADS, 0);
    let (made, rung) = laddered_keyed(&group, without_pairs_first(), 0);
    assert_eq!(rung, Rung::Plain);
    assert_eq!(made.unwrap().finished.inexact, [SKIPPED_SCALAR]);
}

/// The short key of a decal resolve, a program the default order widens
/// after its exact forms and a built-in replacement is written for.
const RESOLVE: u64 = 0xC418_3D3C_BEE2_8E8E;

/// A stuck program a built-in replacement is written for keeps its own
/// forms under lane pairs first on a host that takes the replacements, as
/// a replacement runs only in the group of threads of the translation it
/// stands in for: the wave OR keyed as the decal resolve is widened after
/// its exact forms there, and runs two console lanes a host thread on a
/// host of another view heap, which takes none; a program no replacement
/// is written for runs so on either.
#[test]
fn keeps_programs_built_in_replacements_stand_in_for_in_their_forms() {
    let native = program(&words(&ored_below(true)), WAVE, 0);
    let taking = HostFacts {
        null_slot: NULL_SLOT,
        title_slots: TITLE_SLOTS,
        ..host()
    };
    let options = Options {
        host: taking,
        switches: LowerSwitches::default(),
        ladder: LadderSwitches::default(),
    };
    assert!(built_in_for(&options, &format!("{RESOLVE:016x}")));
    let (_, kept) = laddered_for(&native, RESOLVE, taking);
    assert_eq!(kept, Rung::Widened);
    let (_, elsewhere) = laddered_for(&native, RESOLVE, host());
    assert_eq!(elsewhere, Rung::LanePairs);
    let (_, other) = laddered_for(&native, 0, taking);
    assert_eq!(other, Rung::LanePairs);
}

/// The short key of the sun's tiled cascade shadow renderer, ruled to run
/// two console lanes a host thread and widened first, which a built-in
/// replacement is written for under a switch of its own.
const CASCADES: u64 = 0x191E_CAED_66EE_A3B1;

/// A program ruled to run two console lanes a host thread keeps the form
/// of a host thread a console lane on a host that takes the built-in
/// replacement written for it, as the replacement runs only in its
/// translation's group of threads: the wave OR keyed as the sun's cascade
/// renderer is widened there while its switch is on, and runs two console
/// lanes a host thread with the switch off and on a host of another view
/// heap, which takes none.
#[test]
fn a_replaced_program_ruled_to_lane_pairs_keeps_a_thread_a_lane() {
    let native = program(&words(&ored_below(true)), WAVE, 0);
    let taking = HostFacts {
        null_slot: NULL_SLOT,
        title_slots: TITLE_SLOTS,
        ..host()
    };
    let switched = |on: bool| LadderSwitches {
        cascade_lanes: on,
        ..LadderSwitches::default()
    };
    let (_, kept) = laddered_with(&native, CASCADES, taking, switched(true));
    assert_eq!(kept, Rung::Widened);
    let (_, off) = laddered_with(&native, CASCADES, taking, switched(false));
    assert_eq!(off, Rung::LanePairs);
    let (_, elsewhere) = laddered_with(&native, CASCADES, host(), switched(true));
    assert_eq!(elsewhere, Rung::LanePairs);
}

/// The ladder's result for `native`, whose container's short key is `key`,
/// with the ladder's default switches, on the host `host`.
fn laddered_for(
    native: &native::Program,
    key: u64,
    host: HostFacts,
) -> (Result<HostProgram, Refusal>, Rung) {
    laddered_with(native, key, host, LadderSwitches::default())
}

/// The ladder's result for `native`, whose container's short key is `key`,
/// with the ladder's switches `ladder`, on the host `host`.
fn laddered_with(
    native: &native::Program,
    key: u64,
    host: HostFacts,
    ladder: LadderSwitches,
) -> (Result<HostProgram, Refusal>, Rung) {
    let options = Options {
        host,
        switches: LowerSwitches::default(),
        ladder,
    };
    let prepared = prepare(native).unwrap();
    Ladder {
        native,
        signatures: &ConsoleSignatures::default(),
        options: &options,
        digest: [0; 16],
        key,
        accc_only: false,
        modes: LowerModes::default(),
    }
    .run(&prepared)
}

/// With the switch's marks, a program ruled to keep them, a wave OR inside
/// a branch skipped by `s_cbranch_execz`, is translated without the skip,
/// kept as a mark: as the region holds the halves' exchange, the group
/// answers whether a lane is left there, each console wave for itself in a
/// group of two, and a wave with none walks the region storing nothing;
/// each thread stores the OR of its console wave's bits below `s0` where
/// its console lane is below `s0`, else 0, in a group of one console wave
/// and of two.
#[test]
fn walks_skips_kept_as_marks_inert() {
    let ladder = LadderSwitches {
        forms: WaveForms {
            marks: true,
            ..WaveForms::NONE
        },
        more_pairs: false,
        ..LadderSwitches::default()
    };
    let native = program(&words(&ored_below(false)), WAVE, 0);
    let (made, rung) = laddered_keyed(&native, ladder, MARKED);
    assert_eq!(rung, Rung::Skips);
    let made = made.unwrap();
    assert_eq!(made.finished.wave_size, Some(32));
    ors_below(&made);
    let group = program(&words(&ored_below(false)), THREADS, 0);
    let (made, rung) = laddered_keyed(&group, ladder, MARKED);
    assert_eq!(rung, Rung::Skips);
    let made = made.unwrap();
    for below in [0, 1, 10, 33, 40, 64] {
        for found in stored_by(&made, THREADS, below) {
            for (thread, got) in (0..THREADS).zip(found) {
                let expected = if thread % WAVE < below {
                    ored(below)
                } else {
                    0
                };
                assert_eq!(got, [expected, 0, 0, 0], "thread {thread}, below {below}");
            }
        }
    }
}

/// The VGPR holding the items a lane has left in its word.
const ITEMS: u32 = 16;

/// The VGPR counting the words a lane has moved on.
const WORDS_MOVED: u32 = 17;

/// The VGPR counting the items a lane has worked.
const WORKED: u32 = 19;

/// The VGPR adding up the first lane's value each round a lane walks.
const SEEN: u32 = 20;

/// The SGPR pair holding the lanes still walking the loop.
const WALKING: u32 = 42;

/// The SGPR pair keeping `EXEC` at the head of each round.
const ROUND: u32 = 44;

/// The SGPR pair keeping the lanes that move on, before those done leave.
const MOVING: u32 = 46;

/// The SGPR the first lane's value is read into each round.
const FIRST_SEEN: u32 = 48;

/// The words of a program walking a loop as the console's compiler
/// flattens two nested ones, as the vectorized decal resolve does: `EXEC`
/// is kept before the loop and the lanes still walking in [`WALKING`];
/// each round the head keeps `EXEC`, every lane walking adds the first
/// lane's value, and the lanes with no item left go to the block that
/// moves them on, the others to the worker; the mover counts a word,
/// drops the lanes past their second word, leaves the loop once no lane of
/// the console wave walks and else goes on to the worker; the worker works
/// one item and goes back to the head. A lane's items are its console lane
/// modulo 4, so its lanes leave in four different rounds. After the loop
/// `EXEC` is given back and every lane stores its items worked, its words
/// moved, what it added up and 1.
fn walking_rounds() -> Vec<u32> {
    vec![
        vop2("v_and_b32", ITEMS, int(3), LANE),
        vop1("v_mov_b32", WORDS_MOVED, int(0)),
        vop1("v_mov_b32", WORKED, int(0)),
        vop1("v_mov_b32", SEEN, int(0)),
        sop1("s_mov_b64", LOOP_SAVED, EXEC_LOW),
        sop1("s_mov_b64", WALKING, EXEC_LOW),
        sopp("s_branch", 1),
        sop2("s_and_b64", EXEC_LOW, ROUND, WALKING),
        sop1("s_mov_b64", ROUND, EXEC_LOW),
        vop1("v_readfirstlane_b32", FIRST_SEEN, vgpr(VALUE)),
        vop2("v_add_nc_u32", SEEN, FIRST_SEEN, SEEN),
        vopc("v_cmpx_eq_u32", int(0), ITEMS),
        sopp("s_cbranch_execz", 1),
        sopp("s_branch", 6),
        sop2("s_andn2_b64", EXEC_LOW, ROUND, EXEC_LOW),
        sop2("s_and_b64", EXEC_LOW, EXEC_LOW, WALKING),
        sopp("s_cbranch_execz", -10),
        vop2("v_add_nc_u32", ITEMS, MINUS_ONE, ITEMS),
        vop2("v_add_nc_u32", WORKED, int(1), WORKED),
        sopp("s_branch", -13),
        vop2("v_add_nc_u32", WORDS_MOVED, int(1), WORDS_MOVED),
        sop1("s_mov_b64", MOVING, EXEC_LOW),
        vopc("v_cmpx_lt_u32", int(1), WORDS_MOVED),
        sop2("s_andn2_b64", WALKING, WALKING, EXEC_LOW),
        sopp("s_cbranch_scc0", 2),
        sop2("s_and_b64", EXEC_LOW, MOVING, WALKING),
        sopp("s_branch", -13),
        sop1("s_mov_b64", EXEC_LOW, LOOP_SAVED),
        vop1("v_mov_b32", RESULTS, vgpr(WORKED)),
        vop1("v_mov_b32", RESULTS + 1, vgpr(WORDS_MOVED)),
        vop1("v_mov_b32", RESULTS + 2, vgpr(SEEN)),
        vop1("v_mov_b32", RESULTS + 3, int(1)),
    ]
}

/// What each thread of a group of `threads` stores as [`walking_rounds`]
/// runs, as the console's lockstep gives it for each console wave: every
/// lane walks with its wave until the wave's last lane leaves, its own
/// rounds counted while it is in `EXEC`.
fn walked(threads: u32) -> Vec<[u32; 4]> {
    let mut stored = Vec::new();
    for first in (0..threads).step_by(WAVE as usize) {
        let lanes = WAVE as usize;
        let mut items: Vec<u32> = (0..WAVE).map(|lane| lane % 4).collect();
        let mut moved = vec![0_u32; lanes];
        let mut worked = vec![0_u32; lanes];
        let mut seen = vec![0_u32; lanes];
        let mut walking = vec![true; lanes];
        while let Some(lowest) = walking.iter().position(|&walks| walks) {
            let round: Vec<usize> = (0..lanes).filter(|&lane| walking[lane]).collect();
            let read = 3 * (first + u32::try_from(lowest).unwrap()) + 1;
            for &lane in &round {
                seen[lane] = seen[lane].wrapping_add(read);
                if items[lane] == 0 {
                    moved[lane] += 1;
                    walking[lane] = moved[lane] < 2;
                } else {
                    items[lane] -= 1;
                    worked[lane] += 1;
                }
            }
        }
        stored.extend((0..lanes).map(|lane| [worked[lane], moved[lane], seen[lane], 1]));
    }
    stored
}

/// A loop whose only way out lies in a block the lanes with items left
/// pass by each round, before which the halves exchange a first lane every
/// round, widened as the ladder widens a program as built, in a group of
/// one console wave and of two whose halves meet on their own: the branch
/// around the first-lane read is the way out, taken by the whole console
/// wave, and with it the head's branch, round which a lane done walking
/// would otherwise go every round, out of `EXEC`, until the loop's limit
/// cut it off and it stored nothing. Every lane stores what the console
/// gives, the lanes that leave early too.
#[test]
fn lanes_that_leave_a_loop_early_go_with_their_wave() {
    for (threads, pairs) in [(WAVE, false), (THREADS, true)] {
        let native = program(&words(&walking_rounds()), threads, 0);
        let built = prepare(&native).unwrap().program;
        let head = built
            .blocks
            .iter()
            .position(|block| {
                block
                    .ops
                    .iter()
                    .any(|op| op.machine.name() == "v_cmpx_eq_u32")
            })
            .unwrap();
        let modes = LowerModes {
            pairs,
            ..LowerModes::default()
        };
        let variant = Variant {
            pairs,
            ..Variant::default()
        };
        let mut wide = BTreeSet::new();
        let output = loop {
            let prepared = prepare_form(&native, built.clone(), &wide, &BTreeSet::new()).unwrap();
            let lowered = lower(&LowerInput {
                program: 0,
                native: &native,
                prepared: &prepared,
                signatures: &ConsoleSignatures::default(),
                host: host(),
                switches: LowerSwitches::default(),
                modes,
            });
            if lowered.needs.is_empty() {
                assert!(prepared.lanes.wide.contains(&head), "{threads} threads");
                break lowered.outcome.unwrap();
            }
            let around = Regions::of(&prepared.program, &prepared.lanes, variant)
                .unwrap()
                .around(&lowered.needs, &prepared.lanes);
            assert!(
                around.iter().any(|block| !wide.contains(block)),
                "{threads} threads"
            );
            wide.extend(around);
        };
        assert_eq!(output.finished.wave_size, Some(32));
        assert_eq!(
            signed(&output.finished.container),
            output.finished.container
        );
        let expected = walked(threads);
        for mut gpu in gpus_of_wave(32) {
            let dwords = ran(&mut gpu, &output, &[0; 8], &vec![0; 4 * threads as usize]);
            for (thread, got) in (0..threads).zip(dwords.chunks(4)) {
                let want = expected[thread as usize];
                assert_eq!(got, want, "thread {thread} of {threads}");
            }
        }
    }
}

/// The DPP dword of source `source` shifting each row of 16 lanes right by
/// one, writing rows 0 and 2 alone and in them banks 0 and 1 alone, with
/// no bound control: a lane whose source falls outside its row keeps its
/// value.
const fn loose_shift(source: u32) -> u32 {
    source | (0x111 << 8) | (0b0011 << 24) | (0b0101 << 28)
}

/// The SGPR a crossing body's wave values are read into.
const CROSS_READ: u32 = 44;

/// The SGPR a second wave value is read into.
const CROSS_SECOND: u32 = 45;

/// The SGPR lane 0's value is read into.
const LANE_ZERO: u32 = 46;

/// The SGPR lane 32's value is read into.
const LANE_HALF: u32 = 47;

/// The SGPR of a permlane's selects for lanes 0 to 7 of each row.
const SELECTS_LOW: u32 = 48;

/// The SGPR of a permlane's selects for lanes 8 to 15 of each row.
const SELECTS_HIGH: u32 = 49;

/// The selects of lanes 0 to 7 of each row: each reads lane 7 less its
/// own of the other row.
const SELECTED_LOW: u32 = 0x0123_4567;

/// The selects of lanes 8 to 15: each reads lane 23 less its own.
const SELECTED_HIGH: u32 = 0x89AB_CDEF;

/// The lane the crossing body writes lane 0's value to.
const WRITTEN_LANE: u32 = 37;

/// The words of `inside` in a branch the lanes below `s0` take, skipped
/// by `s_cbranch_execz` where no lane is left, so the plain form refuses
/// the wave operations in it and the ladder climbs.
fn below_s0(inside: &[u32]) -> Vec<u32> {
    [
        vec![
            vopc("v_cmp_gt_u32", 0, LANE),
            sop1("s_and_saveexec_b64", BRANCH_SAVED, VCC_LOW),
            sopp("s_cbranch_execz", i16::try_from(inside.len()).unwrap()),
        ],
        inside.to_vec(),
        vec![sop2("s_or_b64", EXEC_LOW, EXEC_LOW, BRANCH_SAVED)],
    ]
    .concat()
}

/// The words of a body with, in a branch the lanes below `s0` take, a
/// loose DPP row shift of each lane's value over its lane marked in v18,
/// and the sum of the values over the console wave into v21; then, every
/// lane running again, a permlane across rows of the values with their
/// own selects into v19, and the values with lane 0's written to lane
/// [`WRITTEN_LANE`] and lane 32's added into v20. The four are stored.
fn crossing() -> Vec<u32> {
    let inside = [
        vec![vop1("v_mov_b32", 18, DPP), loose_shift(VALUE)],
        reduction("v_add_nc_u32", VALUE, 0, CROSS_READ),
        vec![vop1("v_mov_b32", 21, CROSS_READ)],
    ]
    .concat();
    [
        vec![
            vop2("v_or_b32", 18, LITERAL, LANE),
            0xA000_0000,
            vop1("v_mov_b32", 21, int(0)),
        ],
        below_s0(&inside),
        vec![
            sop1("s_mov_b32", SELECTS_LOW, LITERAL),
            SELECTED_LOW,
            sop1("s_mov_b32", SELECTS_HIGH, LITERAL),
            SELECTED_HIGH,
        ],
        vop3_three(
            "v_permlanex16_b32",
            19,
            vgpr(VALUE),
            SELECTS_LOW,
            SELECTS_HIGH,
        )
        .to_vec(),
        vop3("v_readlane_b32", LANE_ZERO, vgpr(VALUE), int(0)).to_vec(),
        vop3("v_readlane_b32", LANE_HALF, vgpr(VALUE), int(32)).to_vec(),
        vec![vop1("v_mov_b32", 20, vgpr(VALUE))],
        vop3("v_writelane_b32", 20, LANE_ZERO, int(WRITTEN_LANE)).to_vec(),
        vec![
            vop2("v_add_nc_u32", 20, LANE_HALF, 20),
            vop1("v_mov_b32", RESULTS, vgpr(18)),
            vop1("v_mov_b32", RESULTS + 1, vgpr(19)),
            vop1("v_mov_b32", RESULTS + 2, vgpr(20)),
            vop1("v_mov_b32", RESULTS + 3, vgpr(21)),
        ],
    ]
    .concat()
}

/// The value of lane `lane` of the console wave whose first thread is
/// `first`: three times its thread id plus one.
const fn lane_value(first: u32, lane: u32) -> u32 {
    3 * (first + lane) + 1
}

/// The selected lane of the other row for lane `within` of its row.
const fn selected(within: u32) -> u32 {
    let word = if within < 8 {
        SELECTED_LOW
    } else {
        SELECTED_HIGH
    };
    (word >> (4 * (within % 8))) & 0xF
}

/// What thread `thread` of a group stores running [`crossing`] with `s0`,
/// as the console's 64 lanes make it.
fn crossed(thread: u32, s0: u32) -> [u32; 4] {
    let first = first_of(thread);
    let lane = thread - first;
    let (row, within) = (lane / 16, lane % 16);
    let active = lane < s0;
    let written = (0b0101 >> row) & 1 == 1 && (0b0011 >> (within / 4)) & 1 == 1;
    let shifted = if active && written && within > 0 {
        lane_value(first, lane - 1)
    } else {
        0xA000_0000 | lane
    };
    let across = lane_value(first, (row ^ 1) * 16 + selected(within));
    let own = if lane == WRITTEN_LANE {
        lane_value(first, 0)
    } else {
        lane_value(first, lane)
    };
    let sum = if active {
        (0..s0.min(WAVE))
            .map(|other| lane_value(first, other))
            .fold(0, u32::wrapping_add)
    } else {
        0
    };
    [
        shifted,
        across,
        own.wrapping_add(lane_value(first, 32)),
        sum,
    ]
}

/// The words of a body with, in a branch the lanes below `s0` take, the
/// sums of each lane's value over its lanes up to it and below it, and
/// the greatest value and the OR of the values over the console wave, the
/// lanes left out taking 0 in each. The four are stored.
fn summed() -> Vec<u32> {
    let inside = [
        prefix_sums(VALUE),
        vec![
            vop1("v_mov_b32", RESULTS, vgpr(WORK)),
            vop1("v_mov_b32", RESULTS + 1, vgpr(ACROSS)),
        ],
        reduction("v_max_u32", VALUE, 0, CROSS_READ),
        vec![vop1("v_mov_b32", RESULTS + 2, CROSS_READ)],
        reduction("v_or_b32", VALUE, 0, CROSS_SECOND),
        vec![vop1("v_mov_b32", RESULTS + 3, CROSS_SECOND)],
    ]
    .concat();
    [
        vec![
            vop1("v_mov_b32", RESULTS, int(0)),
            vop1("v_mov_b32", RESULTS + 1, int(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
        below_s0(&inside),
    ]
    .concat()
}

/// What thread `thread` stores running [`summed`] with `s0`.
fn sums(thread: u32, s0: u32) -> [u32; 4] {
    let first = first_of(thread);
    let lane = thread - first;
    if lane >= s0 {
        return [0; 4];
    }
    let up_to = (0..=lane)
        .map(|other| lane_value(first, other))
        .fold(0, u32::wrapping_add);
    let running = || (0..s0.min(WAVE)).map(|other| lane_value(first, other));
    [
        up_to,
        up_to.wrapping_sub(lane_value(first, lane)),
        running().max().unwrap_or(0),
        running().fold(0, |all, value| all | value),
    ]
}

/// The bits of negative infinity, the identity of a greatest value.
const NEGATIVE_INFINITY: u32 = 0xFF80_0000;

/// The bits of positive infinity, the identity of a least value.
const POSITIVE_INFINITY: u32 = 0x7F80_0000;

/// The words of a body with, in a branch the lanes below `s0` take, the
/// greatest and least of each lane's value as a float over the console
/// wave, the lanes left out taking the infinities, by the DPP rows, the
/// row mirror, the permlane and the lane read of lane 32 a console
/// compiler expands them to. The two are stored, then 0 twice.
fn floated() -> Vec<u32> {
    let inside = [
        reduction("v_max_f32", 14, NEGATIVE_INFINITY, CROSS_READ),
        vec![vop1("v_mov_b32", RESULTS, CROSS_READ)],
        reduction("v_min_f32", 14, POSITIVE_INFINITY, CROSS_SECOND),
        vec![vop1("v_mov_b32", RESULTS + 1, CROSS_SECOND)],
    ]
    .concat();
    [
        vec![
            vop1("v_mov_b32", RESULTS, int(0)),
            vop1("v_mov_b32", RESULTS + 1, int(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
            vop1("v_cvt_f32_u32", 14, vgpr(VALUE)),
        ],
        below_s0(&inside),
    ]
    .concat()
}

/// What thread `thread` stores running [`floated`] with `s0`.
fn floats(thread: u32, s0: u32) -> [u32; 4] {
    let first = first_of(thread);
    let lane = thread - first;
    if lane >= s0 {
        return [0; 4];
    }
    #[expect(clippy::cast_precision_loss, reason = "the values are below 2^24")]
    let running = || (0..s0.min(WAVE)).map(|other| lane_value(first, other) as f32);
    let greatest = running().fold(f32::NEG_INFINITY, f32::max);
    let least = running().fold(f32::INFINITY, f32::min);
    [greatest.to_bits(), least.to_bits(), 0, 0]
}

/// What each thread of a group stores running a body with `s0`, as the
/// console's 64 lanes make it.
type Expected = fn(u32, u32) -> [u32; 4];

/// The ladder's result for `native`, whose container's short key is `key`,
/// with the ladder's switches `ladder`, on a host whose waves have 32 lanes
/// and whose own float operations stand for the float forms `forms`.
fn laddered_on(
    native: &native::Program,
    ladder: LadderSwitches,
    key: u64,
    forms: u32,
) -> (Result<HostProgram, Refusal>, Rung) {
    let options = Options {
        host: HostFacts {
            float_forms: forms,
            ..host()
        },
        switches: LowerSwitches::default(),
        ladder,
    };
    let prepared = prepare(native).unwrap();
    Ladder {
        native,
        signatures: &ConsoleSignatures::default(),
        options: &options,
        digest: [0; 16],
        key,
        accc_only: false,
        modes: LowerModes::default(),
    }
    .run(&prepared)
}

/// A program ruled to run two console lanes a host thread moves values
/// between lanes as the console's 64 lanes do, in a group of two console
/// waves whose values differ in every lane, in a branch the lanes below
/// `s0` take for `s0` 64, 40, 33, 17 and 1: a loose DPP row shift,
/// wave sums, greatest values and ORs, prefix sums made with row shifts,
/// lane reads and `EXEC` narrowed to rows, float greatest and least values,
/// a permlane across rows with its own selects, lane reads of lanes 0 and
/// 32 and a lane write, each held to what the CPU works out for 64 lanes.
/// The widened form gives the same, with the host's float forms and
/// without.
#[test]
fn pairs_move_values_between_lanes_as_the_console_does() {
    let bodies: [(Vec<u32>, Expected); 3] =
        [(crossing(), crossed), (summed(), sums), (floated(), floats)];
    let unpaired = LadderSwitches {
        lane_pairs: false,
        ..LadderSwitches::default()
    };
    for (body, expected) in bodies {
        let native = program(&words(&body), THREADS, 0);
        for forms in [0, 0x17] {
            let (paired, rung) = laddered_on(&native, LadderSwitches::default(), PAIRED, forms);
            assert_eq!(rung, Rung::LanePairs, "forms {forms:#x}");
            let (widened, rung) = laddered_on(&native, unpaired, PAIRED, forms);
            assert_eq!(rung, Rung::Widened, "forms {forms:#x}");
            for (made, form) in [(paired.unwrap(), "paired"), (widened.unwrap(), "widened")] {
                for s0 in [64, 40, 33, 17, 1] {
                    for found in stored_by(&made, THREADS, s0) {
                        for (thread, got) in (0..THREADS).zip(found) {
                            assert_eq!(
                                got,
                                expected(thread, s0),
                                "{form}, forms {forms:#x}, thread {thread}, s0 {s0}"
                            );
                        }
                    }
                }
            }
        }
    }
}

/// The VGPR holding the byte of the first of the two LDS dwords the update
/// test shares.
const FIRST_PLACE: u32 = 24;

/// The VGPR holding the byte of the second of them.
const SECOND_PLACE: u32 = 25;

/// The VGPR holding what thread 0 writes at the first.
const ORED_START: u32 = 26;

/// The VGPR holding what thread 0 writes at the second.
const LEAST_START: u32 = 27;

/// The SGPR the update test reads lane 33's value into.
const LANE_READ: u32 = 50;

/// What thread 0 writes at the first dword the update test shares.
const ORED_FROM: u32 = 0x100;

/// What thread 0 writes at the second.
const LEAST_FROM: u32 = 0x7FFF_FFFF;

/// The words of a body in which thread 0 alone writes [`ORED_FROM`] and
/// [`LEAST_FROM`] at the first two LDS dwords, the group meets, the lanes
/// below `s0` OR their values into the first and keep the least of theirs
/// in the second with no value returned, the group meets again, and every
/// lane reads both dwords and the value of lane 33 of its console wave.
fn updating_below() -> Vec<u32> {
    let placed = [
        shared("ds_write_b32", 0, FIRST_PLACE, ORED_START).to_vec(),
        shared("ds_write_b32", 0, SECOND_PLACE, LEAST_START).to_vec(),
    ]
    .concat();
    let inside = [
        shared("ds_or_b32", 0, FIRST_PLACE, VALUE).to_vec(),
        shared("ds_min_u32", 0, SECOND_PLACE, VALUE).to_vec(),
    ]
    .concat();
    [
        vec![
            vop1("v_mov_b32", FIRST_PLACE, int(0)),
            vop1("v_mov_b32", SECOND_PLACE, int(4)),
            vop1("v_mov_b32", ORED_START, LITERAL),
            ORED_FROM,
            vop1("v_mov_b32", LEAST_START, LITERAL),
            LEAST_FROM,
            vopc("v_cmp_eq_u32", int(0), 0),
            sop1("s_and_saveexec_b64", BRANCH_SAVED, VCC_LOW),
            sopp("s_cbranch_execz", i16::try_from(placed.len()).unwrap()),
        ],
        placed,
        vec![
            sop2("s_or_b64", EXEC_LOW, EXEC_LOW, BRANCH_SAVED),
            sopp("s_waitcnt", 0),
            sopp("s_barrier", 0),
        ],
        below_s0(&inside),
        vec![sopp("s_waitcnt", 0), sopp("s_barrier", 0)],
        shared("ds_read_b32", RESULTS, FIRST_PLACE, 0).to_vec(),
        shared("ds_read_b32", RESULTS + 1, SECOND_PLACE, 0).to_vec(),
        vop3("v_readlane_b32", LANE_READ, vgpr(VALUE), int(33)).to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            vop1("v_mov_b32", RESULTS + 2, LANE_READ),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
    ]
    .concat()
}

/// What thread `thread` stores running [`updating_below`] with `s0`: the
/// bitwise or of [`ORED_FROM`] and the values of the lanes below
/// `s0` of both console waves, the least of [`LEAST_FROM`] and those
/// values, and the value of lane 33 of its console wave.
fn updated(thread: u32, s0: u32) -> [u32; 4] {
    let below: Vec<u32> = (0..THREADS)
        .filter(|lane| lane % WAVE < s0)
        .map(|lane| 3 * lane + 1)
        .collect();
    let ored = below.iter().fold(ORED_FROM, |ored, value| ored | value);
    let least = below.iter().copied().fold(LEAST_FROM, u32::min);
    [ored, least, 3 * (thread / WAVE * WAVE + 33) + 1, 0]
}

/// A program ruled to run two console lanes a host thread updates and
/// writes the group's memory in branches lanes take alone as the console's
/// waves do, in a group of two console waves: thread 0 alone writes the
/// first two dwords, and the lanes below `s0`, for `s0` 64, 40, 33, 17, 1
/// and 0, OR their values into the first and keep the least of theirs in
/// the second with no value returned; each lane then reads both, held to
/// what the CPU works out, paired and widened alike.
#[test]
fn pairs_update_and_place_the_groups_memory_as_the_console_does() {
    let native = program(&words(&updating_below()), THREADS, 8);
    let unpaired = LadderSwitches {
        lane_pairs: false,
        ..LadderSwitches::default()
    };
    let (paired, rung) = laddered_keyed(&native, LadderSwitches::default(), PAIRED);
    assert_eq!(rung, Rung::LanePairs);
    let (widened, rung) = laddered_keyed(&native, unpaired, PAIRED);
    assert_eq!(rung, Rung::Widened);
    for (made, form) in [(paired.unwrap(), "paired"), (widened.unwrap(), "widened")] {
        for s0 in [64, 40, 33, 17, 1, 0] {
            for found in stored_by(&made, THREADS, s0) {
                for (thread, got) in (0..THREADS).zip(found) {
                    assert_eq!(got, updated(thread, s0), "{form}, thread {thread}, s0 {s0}");
                }
            }
        }
    }
}

/// The SGPR a lane-read waterfall reads its pass's lane into.
const PASS_LANE: u32 = 16;

/// The SGPR pair a lane-read waterfall keeps its lanes still to serve in.
const UNSERVED: u32 = 6;

/// The VGPR holding the console lane each lane reads.
const WANTED: u32 = 17;

/// The VGPR a lane-read waterfall leaves each lane's read in.
const READ: u32 = 19;

/// The short key of the shadow mask's Poisson-disc denoise, a program run
/// two console lanes a host thread under the switch for more lane pairs.
const DENOISE: u64 = 0xB1EB_5DB3_61C1_0621;

/// The console lanes past its own a lane of a lane-read waterfall reads,
/// in its console wave: its own, the next, the one in the other half and
/// one past it.
const TURNS: [u32; 4] = [0, 1, 32, 40];

/// The console compiler's loop that reads a VGPR at a lane each lane
/// names: each pass takes the first lane's wanted lane, reads `VALUE`
/// there into the lanes that want it and takes them out, until no lane is
/// left. Each lane wants the lane `turn` places past its own in its
/// console wave.
fn lane_read_waterfall(turn: u32) -> Vec<u32> {
    let mut words = vec![
        vop2("v_add_nc_u32", WANTED, int(turn), LANE),
        vop2("v_and_b32", WANTED, int(63), WANTED),
        sop1("s_mov_b64", LOOP_SAVED, EXEC_LOW),
        sop1("s_mov_b64", UNSERVED, EXEC_LOW),
        vop1("v_readfirstlane_b32", PASS_LANE, vgpr(WANTED)),
        vopc("v_cmpx_eq_u32", PASS_LANE, WANTED),
    ];
    words.extend(vop3("v_readlane_b32", PASS_LANE, vgpr(VALUE), PASS_LANE));
    words.extend([
        vop1("v_mov_b32", READ, PASS_LANE),
        sop1("s_andn2_wrexec_b64", UNSERVED, UNSERVED),
        sopp("s_cbranch_execnz", -7),
        sop1("s_mov_b64", EXEC_LOW, LOOP_SAVED),
        vop1("v_mov_b32", RESULTS, vgpr(READ)),
        vop1("v_mov_b32", RESULTS + 1, vgpr(WANTED)),
        vop1("v_mov_b32", RESULTS + 2, int(0)),
        vop1("v_mov_b32", RESULTS + 3, int(0)),
    ]);
    words
}

/// Holds what each thread of `made` stores to the console's lane-read
/// waterfall of `turn`: the value of the lane it names and that lane.
fn reads_each_lane(made: &HostProgram, turn: u32, rung: Rung) {
    for found in stored_by(made, THREADS, 0) {
        for (thread, got) in (0..THREADS).zip(found) {
            let first = first_of(thread);
            let wanted = (thread - first + turn) % WAVE;
            assert_eq!(
                got,
                [3 * (first + wanted) + 1, wanted, 0, 0],
                "turn {turn}, {rung:?}, thread {thread}"
            );
        }
    }
}

/// A loop reading a VGPR at a lane each lane names, the console compiler's
/// waterfall, reads other lanes in the block that closes it, which each
/// lane leaves on its own: the two halves of a console wave serve their
/// lanes at different rounds, so they cannot meet there, and every exact
/// form that would is refused, needing every lane. Widened, the loop goes
/// round with its whole console wave; in lane pairs, with the host wave
/// that holds it, as the denoise those take or, under lane pairs first,
/// as a program no list names; either way every lane reads the value of
/// the lane it names, in its own half or the other, with the loops'
/// branches taken by each host wave tried or not.
#[test]
fn lane_read_waterfalls_give_each_lane_its_lane() {
    for turn in TURNS {
        let native = program(&words(&lane_read_waterfall(turn)), THREADS, 0);
        for loops in [LoopsWave::Never, LoopsWave::Halves] {
            let exact_only = LadderSwitches {
                loops,
                local: WaveLocal::Off,
                wide: WaveWide::Never,
                ..without_pairs_first()
            };
            let (refused, _) = laddered(&native, exact_only);
            assert!(
                refused.is_err_and(|refusal| refusal.needs_every_lane()),
                "turn {turn}"
            );
            let widening = LadderSwitches {
                loops,
                wide: WaveWide::Every,
                ..without_pairs_first()
            };
            let (made, rung) = laddered(&native, widening);
            assert_eq!(rung, Rung::Widened, "turn {turn}");
            reads_each_lane(&made.unwrap(), turn, rung);
            let paired = LadderSwitches {
                loops,
                ..LadderSwitches::default()
            };
            for key in [DENOISE, 0] {
                let (made, rung) = laddered_keyed(&native, paired, key);
                assert_eq!(rung, Rung::LanePairs, "turn {turn}, key {key:016x}");
                reads_each_lane(&made.unwrap(), turn, rung);
            }
        }
    }
}
