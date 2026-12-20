//! The last resort's forms, which the ladder takes only for a program every
//! other form refuses, on a host of 32-lane waves: a DPP read fetching
//! inactive lanes in a branch some lanes skip reads them as the host holds
//! them, while a permlane's fetch there stays refused; the LDS atomics of
//! such a branch count as writes alone, so the halves meet around it; a
//! whole-wave section the run does not follow, in a block every lane runs,
//! is not lowered as it stands; an SCC join of some lane of a mask in a
//! branch takes each lane's way in where no way in that brings it leaves a
//! branch each lane takes its own way, each named inexact where it is used;
//! a join of dwords read as a number, in waves of 32 whose host lanes are
//! the console's, takes a lane mask's ballot word; and with every stuck
//! program widened, a DPP fetch of inactive lanes never reaches the last
//! resort, its fetch reading them as the console holds them.

use super::card::{
    LANES, LOADED, STORED, UAV_VIEW, gpus_of_wave, lane_program, lanes_ran, ran, viewing,
};
use super::flow::{MASK_AS_DATA, PARTED_SCC};
use super::halves_tests::{
    EXEC_LOW, LANE, RESULTS, THREADS, VALUE, WAVE, below_sixteen, first_of, host, program, shared,
    words,
};
use super::options::{LowerModes, LowerSwitches};
use super::order::ATOMICS_AS_WRITES;
use super::section::{SECTION_LEFT, UNFOLLOWED};
use super::sections_tests::{ACROSS, WORK, reduction};
use super::shuffle::{FETCH_ELSEWHERE, OUTSIDE_BRANCH};
use super::{LowerInput, LowerOutput, Lowered, lower};
use crate::dxil::tests::signed;
use crate::emit::console_signature::ConsoleSignatures;
use crate::emit::ladder::{Ladder, Rung};
use crate::emit::switches::{LadderSwitches, WaveWide};
use crate::emit::translate::{HostProgram, Options};
use crate::encode::{DPP, int, sop1, sop2, sopc, sopp, vgpr, vop1, vop2, vop3, vop3_three, vopc};
use crate::lower::Refusal;
use crate::native;
use crate::prepare::prepare;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The SGPR a branch's `EXEC` is saved in.
const OUTER: u32 = 32;

/// The SGPR a mask is made in whose SCC says some lane of it is set.
const SAVED: u32 = 30;

/// The DPP dword of a quad permutation swapping each pair of lanes, read
/// from [`VALUE`], fetching inactive lanes, with bound control, every row
/// and bank writing.
const SWAPPED: u32 = VALUE | (0xB1 << 8) | (1 << 18) | (1 << 19) | (0xF << 24) | (0xF << 28);

/// The DPP dword of a quad permutation swapping each pair of lanes, read
/// from a lane program's second loaded dword, every row and bank writing.
const LANE_SWAP: u32 = (LOADED + 1) | (0xB1 << 8) | (0xF << 24) | (0xF << 28);

/// [`LANE_SWAP`] fetching inactive lanes.
const LANE_FETCH: u32 = LANE_SWAP | (1 << 18);

/// The short key of the distant shadows' temporal upsample, which takes
/// the last resort for its fetch of inactive lanes.
const DISTANT_UPSAMPLE: u64 = 0x1782_9AC7_1AAB_4E8D;

/// The VGPR a lane program makes before its branch and again in it.
const KEPT: u32 = STORED + 4;

/// The VGPR a lane program sets to 16 before its branch and to its
/// value's low bit in it.
const MARK: u32 = STORED + 5;

/// The `EXEC` masks of the quad reads: every lane, alternate lanes, three
/// lanes of each quad, the upper row of each quad, the lower half, a
/// scatter, the first lane, and none.
const QUAD_MASKS: [u32; 8] = [
    u32::MAX,
    0x5555_5555,
    0x7777_7777,
    0x3333_3333,
    0x0000_FFFF,
    0x0137_EC80,
    1,
    0,
];

/// The last resort's modes, its regions bounded where `bounded`.
fn last(bounded: bool) -> LowerModes {
    LowerModes {
        last_resort: true,
        bounded,
        ..LowerModes::default()
    }
}

/// `native` lowered for a host of 32-lane waves in `modes`.
fn lowered_in(native: &native::Program, modes: LowerModes) -> Lowered {
    let prepared = prepare(native).unwrap();
    lower(&LowerInput {
        program: 0,
        native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host: host(),
        switches: LowerSwitches::default(),
        modes,
    })
}

/// `native` on the ladder for a host of 32-lane waves, its switches the
/// default.
fn laddered(native: &native::Program) -> (Result<HostProgram, Refusal>, Rung) {
    laddered_keyed(native, LadderSwitches::default(), 0)
}

/// `native`, whose container's short key is `key`, on the ladder for a
/// host of 32-lane waves with the ladder's switches `ladder`.
fn laddered_keyed(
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

/// The lowering output of the ladder's translation `made`, checked as the
/// validator takes it.
fn output_of(made: &HostProgram) -> LowerOutput {
    assert_eq!(signed(&made.finished.container), made.finished.container);
    LowerOutput {
        finished: made.finished.clone(),
        user_data: made.user_words.clone(),
        samplers: made.sampler_words.clone(),
        structures: made.structures.clone(),
        listed: Vec::new(),
        list_reads: Vec::new(),
        record_reads: Vec::new(),
        image_reads: Vec::new(),
        mesh: crate::lower::meshes::MeshMade::default(),
    }
}

/// The words zeroing the four VGPRs a thread stores, then `rest`.
fn zeroed(rest: &[u32]) -> Vec<u32> {
    [
        vec![
            vop1("v_mov_b32", RESULTS, int(0)),
            vop1("v_mov_b32", RESULTS + 1, int(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
        rest.to_vec(),
    ]
    .concat()
}

/// The words of the swap of [`SWAPPED`] into [`RESULTS`].
fn swap() -> [u32; 2] {
    [vop1("v_mov_b32", RESULTS, DPP), SWAPPED]
}

/// The four dwords each thread of one group of [`THREADS`] stores when
/// `output`'s program runs on the card, after the validator takes it.
fn stored_by(output: &LowerOutput) -> Vec<Vec<[u32; 4]>> {
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
    let start = vec![0; 4 * THREADS as usize];
    gpus_of_wave(32)
        .into_iter()
        .map(|mut gpu| {
            ran(&mut gpu, output, &[0; 8], &start)
                .chunks(4)
                .map(|chunk| [chunk[0], chunk[1], chunk[2], chunk[3]])
                .collect()
        })
        .collect()
}

/// A DPP quad permutation fetching inactive lanes in a branch only the
/// lanes below 16 of each console wave take is refused, as those lanes may
/// run elsewhere; in the last resort it reads them as the host holds them,
/// named inexact, and on the card each lane of the branch, its whole quad
/// running there, takes its neighbour's value, every other lane 0. A
/// permlane fetching inactive lanes there stays refused in the last resort.
#[test]
fn dpp_fetches_in_a_branch_read_the_host_lanes() {
    let native = program(&words(&zeroed(&below_sixteen(&swap()))), THREADS, 0);
    let refusal = lowered_in(&native, LowerModes::default())
        .outcome
        .unwrap_err();
    assert_eq!(refusal.reason, OUTSIDE_BRANCH);
    let output = lowered_in(&native, last(false)).outcome.unwrap();
    assert_eq!(output.finished.inexact, [FETCH_ELSEWHERE]);
    assert_eq!(output.finished.wave_size, Some(32));
    for found in stored_by(&output) {
        for (thread, got) in (0..THREADS).zip(found) {
            let expected = if thread % WAVE < 16 {
                3 * (thread ^ 1) + 1
            } else {
                0
            };
            assert_eq!(got[0], expected, "thread {thread}");
        }
    }
    let [head, tail] = vop3_three("v_permlane16_b32", RESULTS, vgpr(VALUE), 2, 3);
    let fetch = [head | (0b1001 << 11), tail];
    let permlane = program(&words(&zeroed(&below_sixteen(&fetch))), THREADS, 0);
    let refusal = lowered_in(&permlane, last(false)).outcome.unwrap_err();
    assert_eq!(refusal.reason, OUTSIDE_BRANCH);
}

/// A group of one console wave that adds to LDS and writes it in a branch
/// some lanes skip cannot be met around while the atomic counts as a read:
/// it keeps waves of 64 lanes, the branch's block needed. In the last
/// resort the atomic counts as a write alone, and the halves meet around
/// the branch in waves of 32, named inexact.
#[test]
fn lds_atomics_count_as_writes() {
    let inside = [
        shared("ds_add_u32", 0, 9, VALUE),
        shared("ds_write_b32", 0, 12, VALUE),
    ]
    .concat();
    let body = [
        vec![
            vop2("v_lshlrev_b32", 9, int(2), 0),
            vop2("v_xor_b32", 12, int(4), 9),
        ],
        zeroed(&below_sixteen(&inside)),
    ]
    .concat();
    let native = program(&words(&body), WAVE, 4 * WAVE);
    let kept = lowered_in(&native, LowerModes::default());
    assert_eq!(kept.outcome.unwrap().finished.wave_size, Some(64));
    assert!(!kept.needs.is_empty());
    let output = lowered_in(&native, last(false)).outcome.unwrap();
    assert_eq!(output.finished.wave_size, Some(32));
    assert_eq!(output.finished.inexact, [ATOMICS_AS_WRITES]);
}

/// A section whose reduction is then tripled by a product the run does not
/// follow, in a block every lane runs, is lowered as it stands; in the last
/// resort it is not, and the program reading the tripled value is refused
/// for the step the run does not follow.
#[test]
fn sections_stand_only_outside_the_last_resort() {
    let mut body = reduction("v_or_b32", VALUE, 0, 40);
    let restore = body.pop().unwrap_or_default();
    body.extend(vop3("v_mul_lo_u32", WORK, vgpr(WORK), int(3)));
    body.extend(vop3("v_readlane_b32", 40, vgpr(WORK), int(0)));
    body.push(restore);
    body.extend(zeroed(&[vop1("v_mov_b32", RESULTS, 40)]));
    let native = program(&words(&body), THREADS, 0);
    assert!(lowered_in(&native, LowerModes::default()).outcome.is_ok());
    let refusal = lowered_in(&native, last(false)).outcome.unwrap_err();
    assert_eq!(refusal.reason, UNFOLLOWED);
}

/// A section whose product the run does not follow is only kept, by a
/// write the lanes below 16 make under `EXEC` narrowed in the same block,
/// beside a reduction the run follows: lowered as it stands, nothing is
/// named inexact; in the last resort the section is not lowered as it
/// stands, named inexact, every lane takes its console wave's or, and the
/// lanes the write leaves out keep 0 for the product, the others 5.
#[test]
fn sections_left_keep_zero_for_their_unfollowed_values() {
    let mut body = reduction("v_or_b32", VALUE, 0, 40);
    let restore = body.pop().unwrap_or_default();
    body.extend(vop3("v_mul_lo_u32", ACROSS, vgpr(VALUE), int(3)));
    body.push(restore);
    body.extend([
        vopc("v_cmp_gt_u32", int(16), LANE),
        sop1("s_and_saveexec_b64", 24, VCC_LOW),
        vop1("v_mov_b32", ACROSS, int(5)),
        sop2("s_or_b64", EXEC_LOW, EXEC_LOW, 24),
    ]);
    body.extend([
        vop1("v_mov_b32", RESULTS, 40),
        vop1("v_mov_b32", RESULTS + 1, vgpr(ACROSS)),
        vop1("v_mov_b32", RESULTS + 2, int(0)),
        vop1("v_mov_b32", RESULTS + 3, int(0)),
    ]);
    let native = program(&words(&body), THREADS, 0);
    let standing = lowered_in(&native, LowerModes::default()).outcome.unwrap();
    assert_eq!(standing.finished.inexact, [] as [&str; 0]);
    let output = lowered_in(&native, last(false)).outcome.unwrap();
    assert_eq!(output.finished.inexact, [SECTION_LEFT]);
    for found in stored_by(&output) {
        for (thread, got) in (0..THREADS).zip(found) {
            let first = first_of(thread);
            let or = (first..first + WAVE).fold(0, |all, other| all | (3 * other + 1));
            let kept = if thread % WAVE < 16 { 5 } else { 0 };
            assert_eq!(got[..2], [or, kept], "thread {thread}");
        }
    }
}

/// A lane program of a wave of 32 that swaps each pair of lanes' second
/// loaded dwords into [`STORED`] through DPP, fetching inactive lanes:
/// inside a branch the lanes below 16 take where `inside`, else after it.
fn fetching(inside: bool) -> native::Program {
    let fetch = [vop1("v_mov_b32", STORED, DPP), LANE_FETCH];
    let branch = |inner: &[u32]| {
        [
            vec![
                sop1("s_mov_b32", OUTER, EXEC_LOW),
                vopc("v_cmpx_gt_u32", int(16), LOADED + 1),
                sopp("s_cbranch_execz", i16::try_from(inner.len()).unwrap()),
            ],
            inner.to_vec(),
            vec![sop1("s_mov_b32", EXEC_LOW, OUTER)],
        ]
        .concat()
    };
    let body = if inside {
        branch(&fetch)
    } else {
        [
            branch(&[vop1("v_mov_b32", STORED + 1, int(1))]),
            fetch.to_vec(),
        ]
        .concat()
    };
    viewing(&lane_program(&body, &[STORED], None), UAV_VIEW, LANES)
}

/// The ladder takes the last resort only after every other form refuses: a
/// wave of 32 fetching inactive lanes through DPP in a branch some lanes
/// skip, refused as built and with no other form to try, lowers in it on
/// the first rung, named inexact; the same fetch after the branch, where
/// every lane runs, lowers on the first rung as before, no form named
/// inexact; and console waves of 64 fetching in such a branch lower without
/// their skips, every lane running the fetch, before the last resort is
/// tried, no form named inexact.
#[test]
fn the_ladder_takes_the_last_resort_last() {
    let (made, rung) = laddered(&fetching(true));
    assert_eq!(made.unwrap().finished.inexact, [FETCH_ELSEWHERE]);
    assert_eq!(rung, Rung::Plain);
    let (made, rung) = laddered(&fetching(false));
    assert_eq!(made.unwrap().finished.inexact, [] as [&str; 0]);
    assert_eq!(rung, Rung::Plain);
    let halves = program(&words(&zeroed(&below_sixteen(&swap()))), THREADS, 0);
    let (made, rung) = laddered(&halves);
    assert_eq!(made.unwrap().finished.inexact, [] as [&str; 0]);
    assert_eq!(rung, Rung::Skips);
}

/// A wave of 32 swaps each pair of lanes' second loaded dwords through DPP
/// into its second stored dword, so its host lanes are the console's. Its
/// lanes below root constant 0 take a branch, in which they go on to a
/// join with the SCC set where root constant 1 is 0, and else with the SCC
/// saying whether some lane among them is from 8 up; at the join they
/// store 1 unless the SCC is set. The join lies in the branch's region, so
/// it is missing for a lane mask read as data, in the last resort's forms
/// too; with them and bounded regions, the way in that brings the SCC of
/// some lane leaving no branch each lane takes its own way, it takes each
/// lane's way in, named inexact: on the card every lane stores what the
/// console does.
#[test]
fn scc_joins_in_a_branch_take_each_lanes_way_in() {
    let body = [
        vop1("v_mov_b32", STORED, int(0)),
        vop1("v_mov_b32", STORED + 1, DPP),
        LANE_SWAP,
        sop1("s_mov_b32", OUTER, EXEC_LOW),
        vopc("v_cmpx_gt_u32", 0, LOADED + 1),
        sopp("s_cbranch_execz", 6),
        sopc("s_cmp_eq_u32", 1, int(0)),
        sopp("s_cbranch_scc1", 2),
        vopc("v_cmp_lt_u32", int(7), LOADED + 1),
        sop2("s_and_b32", SAVED, VCC_LOW, EXEC_LOW),
        sopp("s_cbranch_scc1", 1),
        vop1("v_mov_b32", STORED, int(1)),
        sop1("s_mov_b32", EXEC_LOW, OUTER),
    ];
    let native = viewing(&lane_program(&body, &[STORED], None), UAV_VIEW, LANES);
    for modes in [LowerModes::default(), last(false)] {
        let refusal = lowered_in(&native, modes).outcome.unwrap_err();
        assert_eq!(refusal.reason, MASK_AS_DATA);
    }
    let output = lowered_in(&native, last(true)).outcome.unwrap();
    assert_eq!(output.finished.inexact, [PARTED_SCC]);
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [0, lane, 0, 0]).collect();
    for below in [0, 4, 8, 9, 31] {
        for asked in [0, 1] {
            for mut gpu in gpus_of_wave(32) {
                let ran = lanes_ran(&mut gpu, &output, [below, asked, 0, 0], &lanes, 1);
                for (got, lane) in ran.iter().zip(0..) {
                    let expected = u32::from(lane < below && asked != 0 && below <= 8);
                    assert_eq!(
                        got[..2],
                        [expected, lane ^ 1],
                        "lane {lane}, below {below}, asked {asked}"
                    );
                }
            }
        }
    }
}

/// A wave of 32 swaps each pair of lanes' second loaded dwords through DPP
/// into its second stored dword, so its host lanes are the console's; it
/// holds in VCC the mask of its lanes below 16 on one way and 7 on the
/// other, by root constant 0, and stores VCC's low dword after the join.
/// The join's mask is missing for a lane mask read as data; in the last
/// resort it takes the mask's ballot word where the mask was written: on
/// the card every lane stores 0xFFFF, or 7 when the constant is 0, beside
/// its neighbour's lane.
#[test]
fn joined_masks_read_as_numbers_take_their_ballot() {
    let body = [
        vop1("v_mov_b32", STORED, int(0)),
        vop1("v_mov_b32", STORED + 1, DPP),
        LANE_SWAP,
        sopc("s_cmp_eq_u32", 0, int(0)),
        sopp("s_cbranch_scc1", 2),
        vopc("v_cmp_gt_u32", int(16), LOADED + 1),
        sopp("s_branch", 1),
        sop1("s_mov_b32", VCC_LOW, int(7)),
        vop1("v_mov_b32", STORED, VCC_LOW),
    ];
    let native = viewing(&lane_program(&body, &[STORED], None), UAV_VIEW, LANES);
    let refusal = lowered_in(&native, LowerModes::default())
        .outcome
        .unwrap_err();
    assert_eq!(refusal.reason, MASK_AS_DATA);
    let output = lowered_in(&native, last(false)).outcome.unwrap();
    assert_eq!(
        signed(&output.finished.container),
        output.finished.container
    );
    let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [0, lane, 0, 0]).collect();
    for (constant, expected) in [(0, 7), (1, 0xFFFF)] {
        for mut gpu in gpus_of_wave(32) {
            let ran = lanes_ran(&mut gpu, &output, [constant, 0, 0, 0], &lanes, 1);
            for (got, lane) in ran.iter().zip(0..) {
                assert_eq!(
                    got[..2],
                    [expected, lane ^ 1],
                    "lane {lane}, constant {constant}"
                );
            }
        }
    }
}

/// The DPP dword of quad permutation `pattern` read from VGPR `source`,
/// fetching inactive lanes, with bound control, every row and bank
/// writing.
const fn quad(source: u32, pattern: u32) -> u32 {
    source | (pattern << 8) | (1 << 18) | (1 << 19) | (0xF << 24) | (0xF << 28)
}

/// A lane program of a wave of 32 that reads its quad neighbours through
/// DPP, fetching inactive lanes, in a branch the lanes whose second dword
/// is set take, as the distant shadows' temporal upsample reads the cells
/// around each traced one: each lane makes [`KEPT`] five times its value
/// and [`MARK`] 16; in the branch it makes [`KEPT`] three times its value
/// and [`MARK`] its value's low bit, then stores its horizontal
/// neighbour's value, its diagonal and vertical neighbours' [`KEPT`], and
/// the OR of its own [`MARK`] and its horizontal neighbour's.
fn quad_reads() -> native::Program {
    let inside = [
        vop2("v_mul_u32_u24", KEPT, int(3), LOADED),
        vop2("v_and_b32", MARK, int(1), LOADED),
        vop1("v_mov_b32", STORED, DPP),
        quad(LOADED, 0xB1),
        vop1("v_mov_b32", STORED + 1, DPP),
        quad(KEPT, 0x1B),
        vop1("v_mov_b32", STORED + 2, DPP),
        quad(KEPT, 0x4E),
        vop2("v_or_b32", STORED + 3, DPP, MARK),
        quad(MARK, 0xB1),
    ];
    let body = [
        vec![
            vop2("v_mul_u32_u24", KEPT, int(5), LOADED),
            vop1("v_mov_b32", MARK, int(16)),
            sop1("s_mov_b32", OUTER, EXEC_LOW),
            vopc("v_cmpx_ne_u32", int(0), LOADED + 1),
            sopp("s_cbranch_execz", i16::try_from(inside.len()).unwrap()),
        ],
        inside.to_vec(),
        vec![sop1("s_mov_b32", EXEC_LOW, OUTER)],
    ]
    .concat();
    viewing(&lane_program(&body, &[STORED], None), UAV_VIEW, LANES)
}

/// What lane `lane` of `lanes` stores on the console when it runs
/// [`quad_reads`]: outside the branch, the fourth dword it holds in all
/// four; in it, its horizontal neighbour's value, its diagonal and
/// vertical neighbours' [`KEPT`], and the OR of its own and its horizontal
/// neighbour's [`MARK`], a neighbour outside the branch holding what it
/// made before it.
fn read_as_the_console(lanes: &[[u32; 4]], lane: usize) -> [u32; 4] {
    let [_, flag, _, old] = lanes[lane];
    if flag == 0 {
        return [old; 4];
    }
    let inside = |other: usize| lanes[other][1] != 0;
    let value = |other: usize| lanes[other][0];
    let kept = |other: usize| {
        if inside(other) {
            3 * value(other)
        } else {
            5 * value(other)
        }
    };
    let mark = |other: usize| {
        if inside(other) { value(other) & 1 } else { 16 }
    };
    [
        value(lane ^ 1),
        kept(lane ^ 3),
        kept(lane ^ 2),
        mark(lane ^ 1) | mark(lane),
    ]
}

/// A wave of 32 that reads its quad neighbours through DPP, fetching
/// inactive lanes, in a branch some lanes skip, as the distant shadows'
/// temporal upsample reads the cells around each traced one: with every
/// stuck program widened, the ladder widens it for the fetch, nothing named
/// inexact, and on the card each lane of the branch reads a neighbour
/// outside it as the console holds it, with what that neighbour made before
/// the branch, under every mask; in the default order, keyed as the
/// upsample or as another program, or with widening switched off, it
/// lowers in the last resort, named inexact.
#[test]
fn widened_fetches_read_quad_lanes_outside_their_branch_as_the_console_holds_them() {
    let native = quad_reads();
    let off = LadderSwitches {
        wide: WaveWide::Never,
        ..LadderSwitches::default()
    };
    let every = LadderSwitches {
        wide: WaveWide::Every,
        ..LadderSwitches::default()
    };
    for (ladder, key) in [
        (LadderSwitches::default(), 0),
        (LadderSwitches::default(), DISTANT_UPSAMPLE),
        (off, DISTANT_UPSAMPLE),
    ] {
        let (made, rung) = laddered_keyed(&native, ladder, key);
        assert_eq!(made.unwrap().finished.inexact, [FETCH_ELSEWHERE]);
        assert_eq!(rung, Rung::Plain);
    }
    let (made, rung) = laddered_keyed(&native, every, DISTANT_UPSAMPLE);
    let made = made.unwrap();
    assert_eq!(rung, Rung::FetchWidened);
    assert_eq!(made.finished.inexact, [] as [&str; 0]);
    let output = output_of(&made);
    for mut gpu in gpus_of_wave(LANES) {
        for mask in QUAD_MASKS {
            let lanes: Vec<[u32; 4]> = (0..LANES)
                .map(|lane| [1000 + 7 * lane, (mask >> lane) & 1, 0, 0xDEAD_0000 | lane])
                .collect();
            let ran = lanes_ran(&mut gpu, &output, [0; 4], &lanes, 1);
            for (lane, got) in ran.iter().enumerate() {
                assert_eq!(
                    got.as_slice(),
                    read_as_the_console(&lanes, lane).as_slice(),
                    "EXEC {mask:#010x}, lane {lane}"
                );
            }
        }
    }
}
