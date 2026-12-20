//! A scalar a region skipped where no lane is in `EXEC` writes, on the
//! card: a compute program of 64 threads sets an SGPR to 1 and copies it,
//! then under `EXEC` narrowed to some threads, in a region
//! `s_cbranch_execz` skips, sets it, and every lane stores it once `EXEC`
//! is back. The console runs the region's scalar code for the whole wave
//! once one lane is in `EXEC`, so every lane of a wave a thread ran the
//! region in stores what it set; taking the skip lane by lane, the other
//! lanes of that wave kept 1. In waves of 32 lanes, as the PC's, the join
//! reads the value of a lane that came the wave's way; in waves of 64, run
//! as two PC waves, the branch around the region is taken by the whole
//! console wave. Where the region sets the SGPR to what it holds, from its
//! copy or as the same constant again, nothing changes.

use super::card::{Around, DESCRIPTOR, UAV_VIEW, descriptor, gpus_of_wave, ran, viewing};
use super::halves_tests::{RESULTS, host};
use super::options::{LowerModes, LowerSwitches};
use super::{LowerOutput, Refusal};
use crate::dxil::tests::signed;
use crate::emit::console_signature::ConsoleSignatures;
use crate::emit::ladder::{Ladder, Rung};
use crate::emit::switches::LadderSwitches;
use crate::emit::translate::{HostProgram, Options};
use crate::encode::{int, mubuf, sop1, sop2, sopp, vgpr, vop1, vop2, vopc};
use crate::native;
use crate::prepare::prepare;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The SGPR code of `EXEC`'s low dword.
const EXEC_LOW: u32 = 126;

/// The SGPR the region sets.
const SET: u32 = 16;

/// The SGPR the set value is copied to before the region.
const COPY: u32 = 17;

/// The SGPRs `EXEC` is saved in around the region.
const SAVED: u32 = 20;

/// The SGPRs `EXEC` is saved in around the inner region.
const INNER: u32 = 22;

/// The VGPR a thread's byte offset into the results is made in.
const PLACE: u32 = 7;

/// The threads of the group.
const THREADS: u32 = 64;

/// The lanes of a wave of 32.
const WAVE: u32 = 32;

/// The threads under 16 enter the outer of the nested regions.
const OUTER: u32 = 16;

/// `EXEC` saved into `saved` and narrowed to VCC's lanes, in waves of 64
/// lanes where `wide`.
fn narrowed(saved: u32, wide: bool) -> u32 {
    let name = if wide {
        "s_and_saveexec_b64"
    } else {
        "s_and_saveexec_b32"
    };
    sop1(name, saved, VCC_LOW)
}

/// A region the thread of id `s0` runs alone, setting the SGPR from
/// `source`.
fn single(source: u32, wide: bool) -> Vec<u32> {
    vec![
        vopc("v_cmp_eq_u32", 0, 0),
        narrowed(SAVED, wide),
        sopp("s_cbranch_execz", 1),
        sop1("s_mov_b32", SET, source),
    ]
}

/// Two regions skipped to one join: the threads under 16 set the SGPR to
/// 2, and of them the thread of id `s0` sets it to 3.
fn nested() -> Vec<u32> {
    vec![
        vopc("v_cmp_gt_u32", int(OUTER), 0),
        narrowed(SAVED, false),
        sopp("s_cbranch_execz", 5),
        sop1("s_mov_b32", SET, int(2)),
        vopc("v_cmp_eq_u32", 0, 0),
        narrowed(INNER, false),
        sopp("s_cbranch_execz", 1),
        sop1("s_mov_b32", SET, int(3)),
    ]
}

/// The program: the SGPR set to 1 and copied, then `region`, then stored
/// by every thread with its id once `EXEC` is back; in waves of 64 lanes
/// where `wide`.
fn program(region: &[u32], wide: bool) -> native::Program {
    let restore = if wide { "s_or_b64" } else { "s_or_b32" };
    let words = [
        descriptor(Around::Plain),
        vec![
            vop2("v_lshlrev_b32", PLACE, int(4), 0),
            sop1("s_mov_b32", SET, int(1)),
            sop1("s_mov_b32", COPY, SET),
        ],
        region.to_vec(),
        vec![
            sop2(restore, EXEC_LOW, EXEC_LOW, SAVED),
            vop1("v_mov_b32", RESULTS, SET),
            vop1("v_mov_b32", RESULTS + 1, vgpr(0)),
            vop1("v_mov_b32", RESULTS + 2, int(0)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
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
    .concat();
    let mut native = viewing(&words, UAV_VIEW, THREADS);
    native.wave64 = wide;
    native
}

/// The ladder's program of `native` lowered with `switches`, on a host
/// whose waves have 32 lanes, and its rung.
fn laddered(native: &native::Program, switches: LowerSwitches) -> (HostProgram, Rung) {
    let options = Options {
        host: host(),
        switches,
        ladder: LadderSwitches::default(),
    };
    let prepared = prepare(native).unwrap();
    let (made, rung): (Result<HostProgram, Refusal>, Rung) = Ladder {
        native,
        signatures: &ConsoleSignatures::default(),
        options: &options,
        digest: [0; 16],
        key: 0,
        accc_only: false,
        modes: LowerModes::default(),
    }
    .run(&prepared);
    (made.unwrap(), rung)
}

/// The switches with the skipped scalars taken lane by lane, as before.
fn lane_by_lane() -> LowerSwitches {
    LowerSwitches {
        skipped_scalars: false,
        ..LowerSwitches::default()
    }
}

/// What each thread stores, the SGPR and its id, on each card whose waves
/// have 32 lanes, with `s0` as its first root constant.
fn stored(made: &HostProgram, s0: u32) -> Vec<Vec<[u32; 2]>> {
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
    let start = vec![0; 4 * THREADS as usize];
    let mut user_data = [0; 8];
    user_data[0] = s0;
    gpus_of_wave(32)
        .into_iter()
        .map(|mut gpu| {
            ran(&mut gpu, &output, &user_data, &start)
                .chunks(4)
                .map(|chunk| [chunk[0], chunk[1]])
                .collect()
        })
        .collect()
}

/// Asserts every thread of `made` stores what `wanted` gives for its id
/// with `s0` as the root constant, on every card.
fn stores(made: &HostProgram, s0: u32, wanted: impl Fn(u32) -> u32) {
    for found in stored(made, s0) {
        for (thread, got) in (0..THREADS).zip(found) {
            assert_eq!(got, [wanted(thread), thread], "thread {thread}, s0 {s0}");
        }
    }
}

/// In waves of 32 lanes, every lane of the wave holding the thread `s0`
/// names stores the region's 2, and the other wave's lanes 1, for a thread
/// in either wave and for none, with the program kept plain and exact;
/// with the switch off, only that thread stored 2.
#[test]
fn a_scalar_a_skipped_region_writes_is_the_waves() {
    let native = program(&single(int(2), false), false);
    let (made, rung) = laddered(&native, LowerSwitches::default());
    assert_eq!(rung, Rung::Plain);
    assert!(
        made.finished.inexact.is_empty(),
        "{:?}",
        made.finished.inexact
    );
    for s0 in [0, 5, 33, 255] {
        stores(
            &made,
            s0,
            |thread| if thread / WAVE == s0 / WAVE { 2 } else { 1 },
        );
    }
    let (before, _) = laddered(&native, lane_by_lane());
    stores(&before, 5, |thread| if thread == 5 { 2 } else { 1 });
}

/// Two regions skipped to one join: the lower wave, whose threads under 16
/// ran the outer region, stores 3 where `s0` names one of them and 2
/// otherwise, and the upper wave, where no thread ran it, 1; with the
/// switch off, each thread stored what its own way set.
#[test]
fn nested_skips_join_as_the_wave_came() {
    let native = program(&nested(), false);
    let (made, rung) = laddered(&native, LowerSwitches::default());
    assert_eq!(rung, Rung::Plain);
    assert!(
        made.finished.inexact.is_empty(),
        "{:?}",
        made.finished.inexact
    );
    for s0 in [3, 20, 40] {
        let lower = if s0 < OUTER { 3 } else { 2 };
        stores(&made, s0, |thread| if thread < WAVE { lower } else { 1 });
    }
    let (before, _) = laddered(&native, lane_by_lane());
    stores(&before, 3, |thread| match thread {
        3 => 3,
        _ if thread < OUTER => 2,
        _ => 1,
    });
}

/// In waves of 64 lanes run as two PC waves, every lane of the console
/// wave stores the region's 2 once any thread ran it, the branch around
/// the region taken by the whole console wave, and 1 where none did; with
/// the switch off, only that thread stored 2.
#[test]
fn halves_take_a_skipped_region_as_their_wave() {
    let native = program(&single(int(2), true), true);
    let (made, rung) = laddered(&native, LowerSwitches::default());
    assert_ne!(rung, Rung::Plain);
    assert!(
        made.finished.inexact.is_empty(),
        "{:?}",
        made.finished.inexact
    );
    for s0 in [0, 33, 255] {
        stores(&made, s0, |_| if s0 < THREADS { 2 } else { 1 });
    }
    let (before, _) = laddered(&native, lane_by_lane());
    stores(&before, 33, |thread| if thread == 33 { 2 } else { 1 });
}

/// A region that sets the SGPR to what it already holds, from its copy or
/// as the same constant again, translates as it did with the switch off,
/// and every lane stores 1.
#[test]
fn a_scalar_a_skipped_region_sets_again_keeps_the_lanes() {
    for source in [COPY, int(1)] {
        let native = program(&single(source, false), false);
        let (made, rung) = laddered(&native, LowerSwitches::default());
        let (before, _) = laddered(&native, lane_by_lane());
        assert_eq!(rung, Rung::Plain, "source {source}");
        assert_eq!(
            made.finished.container, before.finished.container,
            "source {source}"
        );
        stores(&made, 5, |_| 1);
    }
}
