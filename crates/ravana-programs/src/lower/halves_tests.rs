//! Console waves of 64 lanes run as two host waves of 32 on the card: the
//! halves exchange a named lane's value, the first lane's and the bits of
//! a mask counted over both, each lane counts the lanes of its console wave
//! below it, a saved EXEC kept in two VGPR lanes comes back to every lane,
//! a DPP row mask picks console rows, and a group of one console wave
//! sharing LDS meets before each access. A lane read where not every lane
//! runs is refused with its block needed; a program whose halves nothing
//! ties needs no wave size, and one whose LDS no meeting can order keeps
//! waves of 64. A group of 8 by 6 threads, a host wave of 32 and one of
//! 16, runs each of its console threads once; unless the switch is 0, a
//! program whose only first-lane read reads a value made of scalars keeps
//! its host lanes. On an AMD card whose waves have 64 lanes, a first-lane
//! read a program otherwise in the host's lanes makes asks for waves of 64.
//! A back-permute reads within its lane's own half, 0 from a lane outside
//! EXEC, beside a lane read that makes the halves exchange.

use super::card::{
    Around, DESCRIPTOR, UAV_VIEW, descriptor, gpus, gpus_of_wave, lowered_for, ran, rows_ran,
    validated_for, validated_with, viewing,
};
use super::halves::HALF_FIRST_LANE;
use super::options::{HostFacts, LowerModes, LowerSwitches};
use super::{LowerInput, lower};
use crate::emit::console_signature::ConsoleSignatures;
use crate::emit::switches::lower_switches;
use crate::encode::{
    LITERAL, ds, int, mubuf, sop1, sop2, sopc, sopp, vgpr, vop1, vop2, vop3, vop3_three, vopc,
};
use crate::native;
use crate::prepare::prepare;

/// The threads of a group of two console waves.
pub(super) const THREADS: u32 = 128;

/// The lanes of a console wave.
pub(super) const WAVE: u32 = 64;

/// The inline constant -1.
pub(super) const MINUS_ONE: u32 = 193;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The SGPR code of VCC's high dword.
const VCC_HIGH: u32 = 107;

/// The SGPR code of `EXEC`'s low dword.
pub(super) const EXEC_LOW: u32 = 126;

/// The source code of an operand read through DPP.
pub(super) const DPP: u32 = 250;

/// The VGPR a thread's value is made in.
pub(super) const VALUE: u32 = 6;

/// The VGPR a thread's byte offset into the results is made in.
pub(super) const PLACE: u32 = 7;

/// The VGPR a thread's console lane is made in.
pub(super) const LANE: u32 = 8;

/// The first of the four VGPRs a thread stores.
pub(super) const RESULTS: u32 = 10;

/// The host every test lowers for: waves of 32 lanes.
pub(super) fn host() -> HostFacts {
    HostFacts {
        widest_wave: 32,
        ..HostFacts::default()
    }
}

/// The words of a compute program in console waves of 64 lanes: its
/// descriptor, its value three times its thread id plus one, its console
/// lane, `body`, then a store of the four VGPRs from [`RESULTS`] at its
/// thread's offset.
pub(super) fn words(body: &[u32]) -> Vec<u32> {
    [
        descriptor(Around::Plain),
        vec![
            vop2("v_mul_u32_u24", VALUE, int(3), 0),
            vop2("v_add_nc_u32", VALUE, int(1), VALUE),
            vop2("v_lshlrev_b32", PLACE, int(4), 0),
        ],
        vop3("v_mbcnt_lo_u32_b32", LANE, MINUS_ONE, int(0)).to_vec(),
        vop3("v_mbcnt_hi_u32_b32", LANE, MINUS_ONE, vgpr(LANE)).to_vec(),
        body.to_vec(),
        mubuf(
            "buffer_store_dwordx4",
            RESULTS,
            PLACE,
            DESCRIPTOR,
            int(0),
            0,
        )
        .to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// The program of `words` in a group of `threads` threads in console waves
/// of 64 lanes, sharing `lds` bytes.
pub(super) fn program(words: &[u32], threads: u32, lds: u32) -> native::Program {
    let mut native = viewing(words, UAV_VIEW, threads);
    native.wave64 = true;
    native.lds_bytes = lds;
    native
}

/// The four dwords each thread of one group of `native` stores with root
/// constants `constants`, as the card gives them.
pub(super) fn stored(native: &native::Program, constants: [u32; 4]) -> Vec<Vec<[u32; 4]>> {
    let output = validated_for(native, host());
    let threads = match &native.io {
        native::StageIo::Compute(dispatch) => dispatch.threads[0],
        _ => 0,
    };
    let start = vec![0; 4 * threads as usize];
    let mut user_data = [0; 8];
    user_data[..4].copy_from_slice(&constants);
    gpus_of_wave(32)
        .into_iter()
        .map(|mut gpu| {
            let dwords = ran(&mut gpu, &output, &user_data, &start);
            dwords
                .chunks(4)
                .map(|chunk| [chunk[0], chunk[1], chunk[2], chunk[3]])
                .collect()
        })
        .collect()
}

/// The first thread of `thread`'s console wave.
pub(super) const fn first_of(thread: u32) -> u32 {
    thread & !(WAVE - 1)
}

/// Spec 11 8.9: in a block every lane runs, a lane read passes the named
/// lane's value between the two host waves through LDS and both read it;
/// so does the first lane's, and the lanes of `EXEC` counted as a number
/// are the console wave's 64; each lane counts its console lane.
#[test]
fn halves_read_each_others_lanes() {
    let body = [
        vec![vop1("v_readfirstlane_b32", 21, vgpr(VALUE))],
        vop3("v_readlane_b32", 22, vgpr(VALUE), int(37)).to_vec(),
        vec![
            sop1("s_bcnt1_i32_b64", 23, EXEC_LOW),
            vop1("v_mov_b32", RESULTS, 21),
            vop1("v_mov_b32", RESULTS + 1, 22),
            vop1("v_mov_b32", RESULTS + 2, vgpr(LANE)),
            vop1("v_mov_b32", RESULTS + 3, 23),
        ],
    ]
    .concat();
    let native = program(&words(&body), THREADS, 0);
    let output = lowered_for(&native, false, host()).unwrap();
    assert_eq!(output.finished.wave_size, Some(32));
    for found in stored(&native, [0; 4]) {
        for (thread, got) in (0..THREADS).zip(found) {
            let first = first_of(thread);
            assert_eq!(
                got,
                [3 * first + 1, 3 * (first + 37) + 1, thread % WAVE, WAVE],
                "thread {thread}"
            );
        }
    }
}

/// The four dwords each thread of one group of `native`, lowered with
/// `switches`, stores with `s0` as its first root constant, as the card
/// gives them.
fn stored_with(native: &native::Program, switches: LowerSwitches, s0: u32) -> Vec<Vec<[u32; 4]>> {
    let output = validated_with(native, host(), switches);
    let start = vec![0; 4 * THREADS as usize];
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

/// A first-lane read under `EXEC` narrowed to the console lanes from `s0`
/// on, in a block every lane runs, reads the first of them, in either
/// half; with no lane in `EXEC` it reads the console wave's lane 0, as the
/// console does, where without the switch it read lane 32, the upper
/// half's first.
#[test]
fn a_first_lane_read_with_no_lane_reads_lane_0() {
    let body = [
        vopc("v_cmp_le_u32", 0, LANE),
        sop1("s_and_saveexec_b64", 20, VCC_LOW),
        vop1("v_readfirstlane_b32", 22, vgpr(VALUE)),
        sop1("s_mov_b64", EXEC_LOW, 20),
        vop1("v_mov_b32", RESULTS, 22),
        vop1("v_mov_b32", RESULTS + 1, int(0)),
        vop1("v_mov_b32", RESULTS + 2, int(0)),
        vop1("v_mov_b32", RESULTS + 3, int(0)),
    ];
    let native = program(&words(&body), THREADS, 0);
    let read = |thread: u32, s0: u32| {
        let first = first_of(thread) + s0.min(WAVE) % WAVE;
        3 * first + 1
    };
    for s0 in [0, 10, 40, 64] {
        for found in stored_with(&native, LowerSwitches::default(), s0) {
            for (thread, got) in (0..THREADS).zip(found) {
                assert_eq!(got[0], read(thread, s0), "thread {thread}, s0 {s0}");
            }
        }
    }
    let before = LowerSwitches {
        first_lane_empty: false,
        ..LowerSwitches::default()
    };
    for found in stored_with(&native, before, WAVE) {
        for (thread, got) in (0..THREADS).zip(found) {
            assert_eq!(got[0], 3 * (first_of(thread) + 32) + 1, "thread {thread}");
        }
    }
}

/// A back-permute into `destination` of [`VALUE`] in the lane VGPR
/// `address` names in bytes.
fn back_permute(destination: u32, address: u32) -> Vec<u32> {
    let [head, tail] = ds("ds_bpermute_b32", destination, address, 0);
    vec![head, tail | (VALUE << 8)]
}

/// A back-permute in a console wave of 64 reads within its lane's own
/// half, as RDNA2 permutes: 40 lanes on is 8 lanes on in the half, and
/// under `EXEC` a lane outside it gives 0. A lane read that makes the
/// halves exchange does not keep it from lowering in two host waves, on
/// the card; for a host of 64-lane waves it lowers and validates.
#[test]
fn back_permutes_read_within_their_half() {
    let inside = [
        vec![
            vop2("v_add_nc_u32", 21, int(2), LANE),
            vop2("v_lshlrev_b32", 21, int(2), 21),
        ],
        back_permute(RESULTS + 1, 21),
    ]
    .concat();
    let body = [
        vec![
            vop2("v_add_nc_u32", 20, int(40), LANE),
            vop2("v_lshlrev_b32", 20, int(2), 20),
        ],
        back_permute(RESULTS, 20),
        vop3("v_readlane_b32", 22, vgpr(VALUE), int(37)).to_vec(),
        vec![
            vop1("v_mov_b32", RESULTS + 2, 22),
            vop1("v_mov_b32", RESULTS + 1, int(7)),
            vop1("v_mov_b32", RESULTS + 3, vgpr(LANE)),
            vop2("v_and_b32", 23, int(4), LANE),
            vopc("v_cmp_eq_u32", int(0), 23),
            sop1("s_and_saveexec_b64", 24, VCC_LOW),
            sopp("s_cbranch_execz", i16::try_from(inside.len()).unwrap()),
        ],
        inside,
        vec![sop2("s_or_b64", EXEC_LOW, EXEC_LOW, 24)],
    ]
    .concat();
    let native = program(&words(&body), THREADS, 0);
    let output = lowered_for(&native, false, host()).unwrap();
    assert_eq!(output.finished.wave_size, Some(32));
    let wide = HostFacts {
        widest_wave: WAVE,
        ..host()
    };
    assert_eq!(validated_for(&native, wide).finished.wave_size, Some(WAVE));
    let value = |thread: u32| 3 * thread + 1;
    for found in stored(&native, [0; 4]) {
        for (thread, got) in (0..THREADS).zip(found) {
            let first = first_of(thread);
            let lane = thread % WAVE;
            let half = lane & 32;
            let far = half | ((lane + 40) & 31);
            let near = half | ((lane + 2) & 31);
            let guarded = if lane & 4 != 0 {
                7
            } else if near & 4 != 0 {
                0
            } else {
                value(first + near)
            };
            assert_eq!(
                got,
                [value(first + far), guarded, value(first + 37), lane],
                "thread {thread}"
            );
        }
    }
}

/// The words of a branch the lanes of each console wave below 16 take,
/// running `inside`.
pub(super) fn below_sixteen(inside: &[u32]) -> Vec<u32> {
    [
        vec![
            vopc("v_cmp_gt_u32", int(16), LANE),
            sop1("s_and_saveexec_b64", 24, VCC_LOW),
            sopp("s_cbranch_execz", i16::try_from(inside.len()).unwrap()),
        ],
        inside.to_vec(),
        vec![sop2("s_or_b64", EXEC_LOW, EXEC_LOW, 24)],
    ]
    .concat()
}

/// Spec 11 8.9: the same lane read in a block not every lane runs is
/// refused, "a lane read where not every lane runs", and its block goes
/// into the needs list.
#[test]
fn refuses_lane_reads_where_not_every_lane_runs() {
    let inside = [
        vop3("v_readlane_b32", 22, vgpr(VALUE), int(5)).to_vec(),
        vec![vop1("v_mov_b32", RESULTS, 22)],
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
    assert_eq!(refusal.reason, "a lane read where not every lane runs");
    assert!(refusal.needs_every_lane());
    let reading = prepared
        .program
        .blocks
        .iter()
        .position(|block| {
            block
                .ops
                .iter()
                .any(|op| op.machine.name() == "v_readlane_b32")
        })
        .unwrap();
    assert!(lowered.needs.contains(&reading), "{:?}", lowered.needs);
}

/// Spec 11 8.9: a program whose halves nothing ties, with no LDS, needs no
/// wave size and runs in host waves of any size, on WARP and the card.
#[test]
fn halves_nothing_ties_run_anywhere() {
    let plain = program(
        &[
            descriptor(Around::Plain),
            vec![
                vop2("v_mul_u32_u24", VALUE, int(3), 0),
                vop2("v_add_nc_u32", RESULTS, int(1), VALUE),
                vop2("v_lshlrev_b32", PLACE, int(4), 0),
            ],
            mubuf(
                "buffer_store_dwordx4",
                RESULTS,
                PLACE,
                DESCRIPTOR,
                int(0),
                0,
            )
            .to_vec(),
            vec![sopp("s_endpgm", 0)],
        ]
        .concat(),
        THREADS,
        0,
    );
    let output = validated_for(&plain, host());
    assert_eq!(output.finished.wave_size, None);
    let start = vec![0; 4 * THREADS as usize];
    for mut gpu in gpus() {
        let dwords = ran(&mut gpu, &output, &[0; 8], &start);
        for (thread, got) in (0..THREADS).zip(dwords.chunks(4)) {
            assert_eq!(got[0], 3 * thread + 1, "thread {thread}");
        }
    }
}

/// The lanes of a compare's mask counted as a number, and the SCC that
/// says some lane of it is set, are the console wave's: with lanes below
/// `s0` set, every lane of both console waves counts `s0` of them, capped
/// at 64, and sees some lane set unless `s0` is 0.
#[test]
fn halves_count_their_console_waves_lanes() {
    let body = vec![
        vopc("v_cmp_gt_u32", 0, LANE),
        sop1("s_bcnt1_i32_b64", 20, VCC_LOW),
        sop2("s_and_b64", 26, VCC_LOW, EXEC_LOW),
        sop2("s_cselect_b32", 21, int(1), int(0)),
        vop1("v_mov_b32", RESULTS, 20),
        vop1("v_mov_b32", RESULTS + 1, 21),
        vop1("v_mov_b32", RESULTS + 2, int(0)),
        vop1("v_mov_b32", RESULTS + 3, int(0)),
    ];
    let native = program(&words(&body), THREADS, 0);
    for below in [0, 10, 32, 40, 64] {
        for found in stored(&native, [below, 0, 0, 0]) {
            for (thread, got) in (0..THREADS).zip(found) {
                assert_eq!(
                    got,
                    [below, u32::from(below > 0), 0, 0],
                    "thread {thread}, below {below}"
                );
            }
        }
    }
}

/// Spec 12 8.10.13: a saved mask of the lanes below `s0`, kept in two VGPR
/// lanes by lane writes and taken back by lane reads into `EXEC`, holds for
/// every lane: the high dword lies in the lower host wave and the upper one
/// takes its bits from it. Every lane below `s0` stores 1, for `s0` 0, 10,
/// 32, 40 and 64.
#[test]
fn a_saved_exec_kept_in_lanes_comes_back() {
    let body = [
        vec![vopc("v_cmp_gt_u32", 0, LANE)],
        vop3("v_writelane_b32", 14, VCC_LOW, int(0)).to_vec(),
        vop3("v_writelane_b32", 14, VCC_HIGH, int(1)).to_vec(),
        vec![vop1("v_mov_b32", RESULTS, int(0))],
        vop3("v_readlane_b32", 28, vgpr(14), int(0)).to_vec(),
        vop3("v_readlane_b32", 29, vgpr(14), int(1)).to_vec(),
        vec![
            sop1("s_mov_b64", EXEC_LOW, 28),
            vop1("v_mov_b32", RESULTS, int(1)),
            sop1("s_mov_b64", EXEC_LOW, MINUS_ONE),
            vop1("v_mov_b32", RESULTS + 1, int(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
    ]
    .concat();
    let native = program(&words(&body), THREADS, 0);
    for below in [0, 10, 32, 40, 64] {
        for found in stored(&native, [below, 0, 0, 0]) {
            for (thread, got) in (0..THREADS).zip(found) {
                let expected = u32::from(thread % WAVE < below);
                assert_eq!(got[0], expected, "thread {thread}, below {below}");
            }
        }
    }
}

/// A DPP shift right by one within rows, its row mask letting rows 0 and 2
/// of each console wave write, picks rows by the console lane: in those
/// rows each lane but a row's first reads its neighbour's console lane, in
/// the others every lane keeps 100 plus its own.
#[test]
fn dpp_row_masks_pick_console_rows() {
    let shifted = LANE | (0x111 << 8) | (0xF << 24) | (0b0101 << 28);
    let body = [
        vop2("v_add_nc_u32", RESULTS, LITERAL, LANE),
        100,
        vop1("v_mov_b32", RESULTS, DPP),
        shifted,
        vop1("v_mov_b32", RESULTS + 1, int(0)),
        vop1("v_mov_b32", RESULTS + 2, int(0)),
        vop1("v_mov_b32", RESULTS + 3, int(0)),
    ];
    let native = program(&words(&body), THREADS, 0);
    for found in stored(&native, [0; 4]) {
        for (thread, got) in (0..THREADS).zip(found) {
            let lane = thread % WAVE;
            let row = lane / 16;
            let expected = if (row == 0 || row == 2) && !lane.is_multiple_of(16) {
                lane - 1
            } else {
                100 + lane
            };
            assert_eq!(got[0], expected, "thread {thread}");
        }
    }
}

/// The words of a DS instruction `name` of data `data` at the address in
/// `address`, its result in `destination`.
pub(super) fn shared(name: &str, destination: u32, address: u32, data: u32) -> [u32; 2] {
    let [first, _] = ds(name, 0, 0, 0);
    [first, address | (data << 8) | (destination << 24)]
}

/// A group of one console wave sharing LDS meets before each access: each
/// thread writes its value at its dword and reads the dword of the thread
/// 32 lanes away, in the other half, which the console's lockstep has
/// written already: every lane reads its partner's value.
#[test]
fn one_wave_sharing_lds_meets_before_each_access() {
    let body = [
        vec![vop2("v_lshlrev_b32", 9, int(2), 0)],
        shared("ds_write_b32", 0, 9, VALUE).to_vec(),
        vec![
            vop2("v_xor_b32", 12, LITERAL, 0),
            32,
            vop2("v_lshlrev_b32", 12, int(2), 12),
        ],
        shared("ds_read_b32", RESULTS, 12, 0).to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            vop1("v_mov_b32", RESULTS + 1, int(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
    ]
    .concat();
    let native = program(&words(&body), WAVE, 4 * WAVE);
    let output = lowered_for(&native, false, host()).unwrap();
    assert_eq!(output.finished.wave_size, Some(32));
    for found in stored(&native, [0; 4]) {
        for (thread, got) in (0..WAVE).zip(found) {
            assert_eq!(got[0], 3 * (thread ^ 32) + 1, "thread {thread}");
        }
    }
}

/// A group of one console wave that writes and reads LDS in a branch some
/// lanes skip cannot meet inside it: it keeps waves of 64 lanes, and the
/// branch's block is needed.
#[test]
fn lds_no_meeting_orders_keeps_waves_of_64() {
    let inside = [
        shared("ds_write_b32", 0, 9, VALUE).to_vec(),
        shared("ds_read_b32", RESULTS, 12, 0).to_vec(),
    ]
    .concat();
    let body = [
        vec![
            vop2("v_lshlrev_b32", 9, int(2), 0),
            vop2("v_xor_b32", 12, int(4), 9),
            vop1("v_mov_b32", RESULTS, int(0)),
            vop1("v_mov_b32", RESULTS + 1, int(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
        below_sixteen(&inside),
    ]
    .concat();
    let native = program(&words(&body), WAVE, 4 * WAVE);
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
    let output = lowered.outcome.unwrap();
    assert_eq!(output.finished.wave_size, Some(64));
    assert!(!lowered.needs.is_empty());
}

/// Spec 11 8.6: a permlane fetching inactive lanes inside a branch some
/// lanes skip is refused, "a permlane fetch from lanes outside the host
/// branch", as those lanes run elsewhere; after the branch, where every
/// lane of the console wave runs again, it lowers.
#[test]
fn permlanes_fetch_inactive_lanes_only_where_every_lane_runs() {
    let [head, tail] = vop3_three("v_permlane16_b32", RESULTS, vgpr(VALUE), 2, 3);
    let fetch = vec![head | (0b1001 << 11), tail];
    let inside = [
        vec![vop1("v_mov_b32", RESULTS, int(0))],
        below_sixteen(&fetch),
    ]
    .concat();
    let refusal = lowered_for(&program(&words(&inside), THREADS, 0), false, host()).unwrap_err();
    assert_eq!(
        refusal.reason,
        "a permlane fetch from lanes outside the host branch"
    );
    let after = [below_sixteen(&[vop1("v_mov_b32", 12, int(1))]), fetch].concat();
    let output = lowered_for(&program(&words(&after), THREADS, 0), false, host()).unwrap();
    assert_eq!(output.finished.wave_size, Some(32));
}

/// The words of a compute program in console waves of 64 lanes reading no
/// lane but by `body`: its descriptor, its value three times its thread id
/// plus one, `body`, then a store of the four VGPRs from [`RESULTS`].
fn plain_words(body: &[u32]) -> Vec<u32> {
    [
        descriptor(Around::Plain),
        vec![
            vop2("v_mul_u32_u24", VALUE, int(3), 0),
            vop2("v_add_nc_u32", VALUE, int(1), VALUE),
            vop2("v_lshlrev_b32", PLACE, int(4), 0),
            vop1("v_mov_b32", RESULTS, int(0)),
            vop1("v_mov_b32", RESULTS + 1, int(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
        body.to_vec(),
        mubuf(
            "buffer_store_dwordx4",
            RESULTS,
            PLACE,
            DESCRIPTOR,
            int(0),
            0,
        )
        .to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// A compute program in console waves of 64 whose only read of other lanes
/// is a first-lane read of each thread's value, in a block every lane
/// runs, takes its console's lanes: every lane reads its console wave's
/// first lane's value, the halves exchanging theirs, and the program names
/// no inexact form. The same read in a branch only the threads below 16
/// take keeps each host wave's own first lane there, named inexact.
#[test]
fn first_lane_reads_tie_the_halves() {
    let read = [
        vop1("v_readfirstlane_b32", 21, vgpr(VALUE)),
        vop1("v_mov_b32", RESULTS, 21),
    ];
    let native = program(&plain_words(&read), THREADS, 0);
    let output = lowered_for(&native, false, host()).unwrap();
    assert_eq!(output.finished.inexact, [] as [&str; 0]);
    assert_eq!(output.finished.wave_size, Some(32));
    for found in stored(&native, [0; 4]) {
        for (thread, got) in (0..THREADS).zip(found) {
            assert_eq!(got[0], 3 * first_of(thread) + 1, "thread {thread}");
        }
    }
    let branched = [
        vec![
            vopc("v_cmp_gt_u32", int(16), 0),
            sop1("s_and_saveexec_b64", 24, VCC_LOW),
            sopp("s_cbranch_execz", 2),
        ],
        read.to_vec(),
        vec![sop2("s_or_b64", EXEC_LOW, EXEC_LOW, 24)],
    ]
    .concat();
    let native = program(&plain_words(&branched), THREADS, 0);
    let output = lowered_for(&native, false, host()).unwrap();
    assert_eq!(output.finished.inexact, [HALF_FIRST_LANE]);
}

/// On an AMD card whose waves have 64 lanes, the same first-lane read in a
/// branch asks for waves of 64, where the host's first lane is the console
/// wave's, and names no inexact form; on such a host of another maker, or
/// with the form's switch off, the driver keeps its choice of wave and the
/// read is named inexact.
#[test]
fn an_amd_card_reads_first_lanes_of_whole_waves() {
    let read = [
        vop1("v_readfirstlane_b32", 21, vgpr(VALUE)),
        vop1("v_mov_b32", RESULTS, 21),
    ];
    let branched = [
        vec![
            vopc("v_cmp_gt_u32", int(16), 0),
            sop1("s_and_saveexec_b64", 24, VCC_LOW),
            sopp("s_cbranch_execz", 2),
        ],
        read.to_vec(),
        vec![sop2("s_or_b64", EXEC_LOW, EXEC_LOW, 24)],
    ]
    .concat();
    let native = program(&plain_words(&branched), THREADS, 0);
    let amd = HostFacts {
        widest_wave: 64,
        amd: true,
        ..HostFacts::default()
    };
    let whole = validated_for(&native, amd);
    assert_eq!(whole.finished.inexact, [] as [&str; 0]);
    assert_eq!(whole.finished.wave_size, Some(64));
    let other = HostFacts { amd: false, ..amd };
    let left = lowered_for(&native, false, other).unwrap();
    assert_eq!(left.finished.inexact, [HALF_FIRST_LANE]);
    assert_eq!(left.finished.wave_size, None);
}

/// The byte the append's counter lies at in the root view, past the four
/// dwords each thread stores.
const COUNTER: u32 = 16 * THREADS;

/// The counter's value before the group runs.
const COUNTER_START: u32 = 1000;

/// The bytes each appending lane takes.
const TAKEN: u32 = 4;

/// The words of a DPP8 add of `register` to itself, lane `n` of each group
/// of eight adding lane `selects[n]`'s value.
fn dpp8_add(register: u32, selects: [u32; 8]) -> [u32; 2] {
    let picked = (0..8).fold(0, |word, lane| word | (selects[lane] << (8 + 3 * lane)));
    [
        vop2("v_add_nc_u32", register, 0xE9, register),
        register | picked,
    ]
}

/// The words of a DPP16 add of `register` to itself through `control`
/// within each row, with every row and bank writing; `bound` reads 0 from
/// a lane outside the row.
fn dpp_add(register: u32, control: u32, bound: bool) -> [u32; 2] {
    [
        vop2("v_add_nc_u32", register, DPP, register),
        register | (control << 8) | (u32::from(bound) << 19) | (0xF << 24) | (0xF << 28),
    ]
}

/// The words the console's compiler makes for an append of [`TAKEN`]
/// bytes a lane by the lanes of each console wave whose lane times 13,
/// modulo 64, lies below `s0`, or with `s1` set whose lane counted down
/// from 63 does, the upper lanes alone for a count up to 32: the sum over
/// every lane of the wave by DPP8,
/// a row mirror, a cross-row permute and lane reads 32 and 0; one atomic
/// add of that sum by the first lane the wave holds, its old value read
/// from that lane as the base; and an exclusive count of the lanes below
/// by DPP row shifts within rows, a cross-row permute in the upper rows
/// and lane 31's total added to the upper half. Each appending lane keeps
/// its slot, the base, the sum and 1. The branches that skip the append
/// and the atomic where no lane is left are not there, as in the form
/// without skips the ladder gives the tile classification's programs.
fn append_words() -> Vec<u32> {
    let atomic = {
        let [head, tail] = mubuf("buffer_atomic_add", 18, 19, DESCRIPTOR, int(0), 0);
        [head | (1 << 14), tail]
    };
    let across = |source: u32, select: u32, fetch: bool| {
        let [head, tail] = vop3_three("v_permlanex16_b32", 20, vgpr(source), select, select);
        [if fetch { head | (0b1001 << 11) } else { head }, tail]
    };
    let inside = [
        vec![
            vop1("v_mov_b32", 15, int(TAKEN)),
            sop1("s_or_saveexec_b64", 26, MINUS_ONE),
        ],
        vop3_three("v_cndmask_b32", 16, int(0), vgpr(15), 26).to_vec(),
        dpp8_add(16, [1, 0, 3, 2, 5, 4, 7, 6]).to_vec(),
        dpp8_add(16, [2, 2, 0, 0, 6, 6, 4, 4]).to_vec(),
        dpp8_add(16, [4, 4, 4, 4, 0, 0, 0, 0]).to_vec(),
        dpp_add(16, 0x140, true).to_vec(),
        across(16, int(0), false).to_vec(),
        vec![vop2("v_add_nc_u32", 16, vgpr(20), 16)],
        vop3("v_readlane_b32", 28, vgpr(16), int(32)).to_vec(),
        vec![vop2("v_add_nc_u32", 16, 28, 16)],
        vop3("v_readlane_b32", 28, vgpr(16), int(0)).to_vec(),
        vec![sop1("s_mov_b64", EXEC_LOW, 26)],
        vop3("v_mbcnt_lo_u32_b32", 17, MINUS_ONE, int(0)).to_vec(),
        vec![
            sop1("s_ff1_i32_b64", 29, EXEC_LOW),
            sop1("s_mov_b64", 26, EXEC_LOW),
        ],
        vop3("v_mbcnt_hi_u32_b32", 17, MINUS_ONE, vgpr(17)).to_vec(),
        vec![
            vop1("v_mov_b32", 18, int(0)),
            vopc("v_cmpx_eq_i32", 29, 17),
            vop1("v_mov_b32", 18, 28),
            vop1("v_mov_b32", 19, LITERAL),
            COUNTER,
        ],
        atomic.to_vec(),
        vec![
            sop1("s_mov_b64", EXEC_LOW, 26),
            sopp("s_waitcnt", 0x3F70),
            vop1("v_readfirstlane_b32", 30, vgpr(18)),
            sop1("s_or_saveexec_b64", 26, MINUS_ONE),
        ],
        vop3_three("v_cndmask_b32", 16, int(0), vgpr(15), 26).to_vec(),
        vec![vop1("v_mov_b32", 17, vgpr(16))],
        dpp_add(17, 0x111, true).to_vec(),
        dpp_add(17, 0x112, false).to_vec(),
        dpp_add(17, 0x114, false).to_vec(),
        dpp_add(17, 0x118, false).to_vec(),
        vec![
            sop1("s_mov_b32", EXEC_LOW, LITERAL),
            0xFFFF_0000,
            sop1("s_mov_b32", EXEC_LOW + 1, LITERAL),
            0xFFFF_0000,
        ],
        across(17, MINUS_ONE, true).to_vec(),
        vec![vop2("v_add_nc_u32", 17, vgpr(20), 17)],
        vop3("v_readlane_b32", 31, vgpr(17), int(31)).to_vec(),
        vec![
            sop1("s_mov_b32", EXEC_LOW, int(0)),
            sop1("s_mov_b32", EXEC_LOW + 1, MINUS_ONE),
            vop2("v_add_nc_u32", 17, 31, 17),
            sop1("s_mov_b32", EXEC_LOW, MINUS_ONE),
            sop1("s_mov_b32", EXEC_LOW + 1, MINUS_ONE),
            vop2("v_sub_nc_u32", 17, vgpr(17), 16),
            sop1("s_mov_b64", EXEC_LOW, 26),
            vop2("v_add_nc_u32", RESULTS, 30, 17),
            vop1("v_mov_b32", RESULTS + 1, 30),
            vop1("v_mov_b32", RESULTS + 2, 28),
            vop1("v_mov_b32", RESULTS + 3, int(1)),
        ],
    ]
    .concat();
    [
        vec![
            vop2("v_mul_u32_u24", 14, int(13), LANE),
            vop2("v_and_b32", 14, int(63), 14),
            vop2("v_sub_nc_u32", 21, int(63), LANE),
            sopc("s_cmp_eq_u32", 1, int(0)),
            sop2("s_cselect_b64", 22, MINUS_ONE, int(0)),
        ],
        vop3_three("v_cndmask_b32", 14, vgpr(21), vgpr(14), 22).to_vec(),
        vec![
            vopc("v_cmp_gt_u32", 0, 14),
            vop1("v_mov_b32", RESULTS, int(0)),
            vop1("v_mov_b32", RESULTS + 1, int(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
            sop1("s_and_saveexec_b64", 24, VCC_LOW),
        ],
        inside,
        vec![sop2("s_or_b64", EXEC_LOW, EXEC_LOW, 24)],
    ]
    .concat()
}

/// The console's wave-aggregated append, as the depth of field's tile
/// classification appends its tiles, in a group of two console waves of
/// 64 lanes run as four host waves of 32: for each count of appending
/// lanes a wave from 0 to 64, every appending lane of each console wave
/// gets a slot of its own after the one base its wave took, the slots of
/// both waves together fill the counter's advance with none twice and
/// none missing, each lane reads its wave's base and sum, and the counter
/// moves by both sums; lanes that do not append keep nothing.
#[test]
fn appends_give_every_lane_of_a_console_wave_its_own_slot() {
    let native = program(&words(&append_words()), THREADS, 0);
    let output = validated_for(&native, host());
    assert_eq!(output.finished.inexact, [] as [&str; 0]);
    let appends = |lane: u32, below: u32, upper: bool| {
        if upper {
            WAVE - 1 - lane < below
        } else {
            (lane * 13) % WAVE < below
        }
    };
    let cases = [0, 1, 5, 31, 32, 33, 40, 63, 64]
        .into_iter()
        .flat_map(|below| [(below, false), (below, true)]);
    for (below, upper) in cases {
        let mut start = vec![0; 4 * THREADS as usize + 4];
        start[(COUNTER / 4) as usize] = COUNTER_START;
        let mut user_data = [0; 8];
        user_data[0] = below;
        user_data[1] = u32::from(upper);
        for mut gpu in gpus_of_wave(32) {
            let dwords = ran(&mut gpu, &output, &user_data, &start);
            let advance = 2 * TAKEN * below;
            assert_eq!(
                dwords[(COUNTER / 4) as usize],
                COUNTER_START + advance,
                "below {below}"
            );
            let mut slots = Vec::new();
            for thread in 0..THREADS {
                let got = &dwords[4 * thread as usize..4 * thread as usize + 4];
                let lane = thread % WAVE;
                if !appends(lane, below, upper) {
                    assert_eq!(got, [0, 0, 0, 0], "thread {thread}, below {below}");
                    continue;
                }
                let earlier = (0..lane)
                    .filter(|&other| appends(other, below, upper))
                    .count();
                let base = got[1];
                assert!(
                    base == COUNTER_START || base == COUNTER_START + TAKEN * below,
                    "thread {thread}, below {below}, base {base}"
                );
                assert_eq!(
                    got,
                    [
                        base + TAKEN * u32::try_from(earlier).unwrap(),
                        base,
                        TAKEN * below,
                        1
                    ],
                    "thread {thread}, below {below}"
                );
                slots.push(got[0]);
            }
            slots.sort_unstable();
            let expected: Vec<u32> = (0..2 * below)
                .map(|index| COUNTER_START + TAKEN * index)
                .collect();
            assert_eq!(slots, expected, "below {below}");
        }
    }
}

/// The group of the shadow tiles' classification: 8 by 6 threads, one
/// console wave of 48 lanes, run as a host wave of 32 and one of 16.
const TILES: [u32; 3] = [8, 6, 1];

/// The groups the test of a partial host wave dispatches.
const TILE_GROUPS: u32 = 256;

/// The words of a program in console waves of 64 lanes in a group of
/// [`TILES`], its thread id's x in v0 and y in v1 and its group's x in
/// s6, reading its console wave's first lane so that it runs in halves:
/// each thread stores its group and flat id at the slot they give, adds 1
/// to the slot's count and stores the first lane's flat id after it.
fn tile_words() -> Vec<u32> {
    [
        descriptor(Around::Plain),
        vec![
            vop2("v_lshlrev_b32", 14, int(3), 1),
            vop2("v_add_nc_u32", 14, vgpr(0), 14),
            vop1("v_mov_b32", 15, 6),
            vop2("v_mul_u32_u24", 15, int(48), 15),
            vop2("v_add_nc_u32", 15, vgpr(14), 15),
            vop2("v_lshlrev_b32", PLACE, int(4), 15),
            vop1("v_readfirstlane_b32", 21, vgpr(14)),
            vop1("v_mov_b32", RESULTS, 6),
            vop1("v_mov_b32", RESULTS + 1, vgpr(14)),
            vop1("v_mov_b32", RESULTS + 2, int(1)),
            vop1("v_mov_b32", RESULTS + 3, 21),
        ],
        mubuf(
            "buffer_store_dwordx2",
            RESULTS,
            PLACE,
            DESCRIPTOR,
            int(0),
            0,
        )
        .to_vec(),
        mubuf(
            "buffer_atomic_add",
            RESULTS + 2,
            PLACE,
            DESCRIPTOR,
            int(0),
            8,
        )
        .to_vec(),
        mubuf(
            "buffer_store_dword",
            RESULTS + 3,
            PLACE,
            DESCRIPTOR,
            int(0),
            12,
        )
        .to_vec(),
        vec![sopp("s_endpgm", 0)],
    ]
    .concat()
}

/// A group whose threads are more than 32 and not a whole number of 32,
/// the 8 by 6 of the shadow tiles' classification, runs in halves as a
/// host wave of 32 and one of 16: the partial host wave takes the last
/// console threads instead of claiming 32 it cannot fill, so over 256
/// groups each of the 48 console threads of every group runs exactly
/// once, storing its group and flat id at its own slot, counting itself
/// once and reading its console wave's first lane as thread 0.
#[test]
fn partial_host_waves_take_the_last_console_threads() {
    let mut native = program(&tile_words(), TILES[0] * TILES[1], 0);
    native.io = native::StageIo::Compute(native::Dispatch {
        rsrc2: (6 << 1) | (1 << 7) | (1 << 11),
        threads: TILES,
    });
    let output = validated_for(&native, host());
    assert_eq!(output.finished.wave_size, Some(32));
    let threads = TILES[0] * TILES[1];
    let start = vec![0; 4 * (threads * TILE_GROUPS) as usize];
    for mut gpu in gpus_of_wave(32) {
        let dwords = rows_ran(&mut gpu, &output, &[0; 8], &start, (TILE_GROUPS, 1));
        for (slot, got) in (0..).zip(dwords.chunks(4)) {
            let (group, thread) = (slot / threads, slot % threads);
            assert_eq!(got, [group, thread, 1, 0], "group {group}, thread {thread}");
        }
    }
}

/// The words of [`tile_words`] with the first-lane read taking a value
/// made of root constant 0 alone: s0 plus 5, times 4, in a VGPR.
fn alike_tile_words() -> Vec<u32> {
    let words = tile_words();
    let read = vop1("v_readfirstlane_b32", 21, vgpr(14));
    let at = words.iter().position(|&word| word == read).unwrap();
    [
        &words[..at],
        &[
            vop1("v_mov_b32", 16, 0),
            vop2("v_add_nc_u32", 16, int(5), 16),
            vop2("v_lshlrev_b32", 16, int(2), 16),
            vop1("v_readfirstlane_b32", 21, vgpr(16)),
        ],
        &words[at + 1..],
    ]
    .concat()
}

/// By default, a program in console waves of 64 lanes in a group of 8 by 6
/// whose only read of other lanes is a first-lane read of a value made of a
/// root constant keeps its host lanes: it needs no wave size and no
/// counter, and each console thread of every group runs once, reading the
/// value the constant makes. With the switch at 0 it runs in halves.
#[test]
fn first_lane_reads_of_values_made_of_scalars_keep_host_lanes() {
    let mut native = program(&alike_tile_words(), TILES[0] * TILES[1], 0);
    native.io = native::StageIo::Compute(native::Dispatch {
        rsrc2: (6 << 1) | (1 << 7) | (1 << 11),
        threads: TILES,
    });
    let off = lower_switches(|name| (name == "RAVANA_FIRSTLANE_ALIKE").then(|| String::from("0")));
    let halves = validated_with(&native, host(), off);
    assert_eq!(halves.finished.wave_size, Some(32));
    let output = validated_for(&native, host());
    assert_eq!(output.finished.wave_size, None);
    let threads = TILES[0] * TILES[1];
    let start = vec![0; 4 * (threads * TILE_GROUPS) as usize];
    let mut user_data = [0; 8];
    user_data[0] = 9;
    for mut gpu in gpus() {
        let dwords = rows_ran(&mut gpu, &output, &user_data, &start, (TILE_GROUPS, 1));
        for (slot, got) in (0..).zip(dwords.chunks(4)) {
            let (group, thread) = (slot / threads, slot % threads);
            assert_eq!(
                got,
                [group, thread, 1, 56],
                "group {group}, thread {thread}"
            );
        }
    }
}

/// The byte a looped append's count lands at, past its slots.
const LOOPED_COUNT_AT: u32 = 4000;

/// The index each lane of a looped append walks below, from its thread id,
/// a group's threads apart.
const LOOPED_LIMIT: u32 = 300;

/// The words of a looped append, as the triangle collections append their
/// visible triangles: the first thread zeroes a counter in LDS; after a
/// barrier each lane walks indices from its thread id, a group's threads
/// apart, while they are below [`LOOPED_LIMIT`], the loop's lanes kept in a
/// mask of their own that each round drops those done, `EXEC` saved around
/// the round; each round the wave appends the indices that are not
/// multiples of 4, its first lane adding their count to the counter with
/// return and each of them storing its index at the base plus its place
/// among them; after another barrier the first thread stores the counter
/// at [`LOOPED_COUNT_AT`].
pub(super) fn looped_appends() -> Vec<u32> {
    let head = [
        descriptor(Around::Plain),
        vec![
            vopc("v_cmp_eq_u32", int(0), 0),
            sop1("s_and_saveexec_b64", 2, VCC_LOW),
            vop1("v_mov_b32", 1, int(0)),
        ],
        shared("ds_write_b32", 0, 1, 1).to_vec(),
        vec![
            sop1("s_mov_b64", EXEC_LOW, 2),
            sopp("s_waitcnt", 0),
            sopp("s_barrier", 0),
            sop1("s_mov_b64", 4, EXEC_LOW),
            vop1("v_mov_b32", 9, vgpr(0)),
            sop1("s_mov_b64", 14, EXEC_LOW),
            sopp("s_branch", 1),
        ],
    ]
    .concat();
    let latch = sop2("s_and_b64", EXEC_LOW, 26, 14);
    let body = [
        vec![
            vop2("v_and_b32", 10, int(3), 9),
            vopc("v_cmp_ne_u32", int(0), 10),
            sop2("s_and_b64", 16, VCC_LOW, EXEC_LOW),
        ],
        vop3("v_mbcnt_lo_u32_b32", 11, 16, int(0)).to_vec(),
        vop3("v_mbcnt_hi_u32_b32", 11, 17, vgpr(11)).to_vec(),
        vec![
            sop1("s_bcnt1_i32_b64", 18, 16),
            sop1("s_ff1_i32_b64", 19, EXEC_LOW),
        ],
        vop3("v_mbcnt_lo_u32_b32", 12, MINUS_ONE, int(0)).to_vec(),
        vop3("v_mbcnt_hi_u32_b32", 12, MINUS_ONE, vgpr(12)).to_vec(),
        vec![
            sop1("s_mov_b64", 20, EXEC_LOW),
            vop1("v_mov_b32", 13, int(0)),
            vopc("v_cmpx_eq_u32", 19, 12),
            vop1("v_mov_b32", 15, 18),
        ],
        shared("ds_add_rtn_u32", 13, 13, 15).to_vec(),
        vec![
            sop1("s_mov_b64", EXEC_LOW, 20),
            sopp("s_waitcnt", 0),
            vop1("v_readfirstlane_b32", 22, vgpr(13)),
            sop1("s_and_saveexec_b64", 24, VCC_LOW),
            vop2("v_add_nc_u32", 16, 22, 11),
            vop2("v_lshlrev_b32", 16, int(2), 16),
        ],
        mubuf("buffer_store_dword", 9, 16, DESCRIPTOR, int(0), 0).to_vec(),
        vec![
            sop1("s_mov_b64", EXEC_LOW, 24),
            vop2("v_add_nc_u32", 9, LITERAL, 9),
            THREADS,
            sop1("s_mov_b64", 26, EXEC_LOW),
            vopc("v_cmpx_le_u32", LITERAL, 9),
            LOOPED_LIMIT,
            sop2("s_andn2_b64", 14, 14, EXEC_LOW),
        ],
    ]
    .concat();
    let back = -i16::try_from(body.len() + 2).unwrap();
    let tail = [
        vec![
            sopp("s_cbranch_scc1", back),
            sop1("s_mov_b64", EXEC_LOW, 4),
            sopp("s_waitcnt", 0),
            sopp("s_barrier", 0),
            vopc("v_cmp_eq_u32", int(0), 0),
            sop1("s_and_saveexec_b64", 2, VCC_LOW),
            vop1("v_mov_b32", 1, int(0)),
        ],
        shared("ds_read_b32", 17, 1, 0).to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            vop1("v_mov_b32", 18, LITERAL),
            LOOPED_COUNT_AT,
        ],
        mubuf("buffer_store_dword", 17, 18, DESCRIPTOR, int(0), 0).to_vec(),
        vec![sop1("s_mov_b64", EXEC_LOW, 2), sopp("s_endpgm", 0)],
    ]
    .concat();
    [head, vec![latch], body, tail].concat()
}

/// A looped append in local waves whose group's own barriers order its
/// LDS, as the triangle collections run, on a card of 32 lanes: every index
/// below the limit that is not a multiple of 4 is stored once, below the
/// counter, which holds their number; the halves of each console wave
/// reserve their own slots, and lanes leave the loop in different rounds.
#[test]
fn looped_appends_in_local_waves_with_their_own_barriers_store_each_kept_index_once() {
    let native = program(&looped_appends(), THREADS, 4);
    let prepared = prepare(&native).unwrap();
    let output = lower(&LowerInput {
        program: 0,
        native: &native,
        prepared: &prepared,
        signatures: &ConsoleSignatures::default(),
        host: host(),
        switches: LowerSwitches::default(),
        modes: LowerModes {
            local: true,
            own_barriers: Some(1),
            ..LowerModes::default()
        },
    })
    .outcome
    .unwrap();
    assert_ne!(output.finished.wave_size, Some(64));
    assert_eq!(output.finished.inexact, [] as [&str; 0]);
    let kept: Vec<u32> = (0..LOOPED_LIMIT).filter(|index| index % 4 != 0).collect();
    let count = u32::try_from(kept.len()).unwrap();
    let cards = gpus_of_wave(32);
    assert!(!cards.is_empty());
    for mut gpu in cards {
        let dwords = ran(&mut gpu, &output, &[0; 8], &vec![0; 1024]);
        assert_eq!(dwords[(LOOPED_COUNT_AT / 4) as usize], count);
        let mut stored = dwords[..kept.len()].to_vec();
        stored.sort_unstable();
        assert_eq!(stored, kept);
    }
}
