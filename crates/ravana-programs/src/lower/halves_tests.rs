//! Console waves of 64 lanes run as two host waves of 32 on the card: the
//! halves exchange a named lane's value, the first lane's and the bits of
//! a mask counted over both, each lane counts the lanes of its console wave
//! below it, a saved EXEC kept in two VGPR lanes comes back to every lane,
//! a DPP row mask picks console rows, and a group of one console wave
//! sharing LDS meets before each access. A lane read where not every lane
//! runs is refused with its block needed; a program whose halves nothing
//! ties needs no wave size, and one whose LDS no meeting can order keeps
//! waves of 64.

use super::card::{
    Around, DESCRIPTOR, UAV_VIEW, descriptor, gpus, gpus_of_wave, lowered_for, ran, validated_for,
    viewing,
};
use super::halves::HALF_FIRST_LANE;
use super::options::{HostFacts, LowerModes, LowerSwitches};
use super::{LowerInput, lower};
use crate::emit::console_signature::ConsoleSignatures;
use crate::encode::{
    LITERAL, ds, int, mubuf, sop1, sop2, sopp, vgpr, vop1, vop2, vop3, vop3_three, vopc,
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
