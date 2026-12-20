//! The halves of a console wave alone in its group taking turns at its
//! LDS counters, on the card: each lane adds 1 to two counters, the lower
//! half's addend loaded from memory before the first and the upper half's
//! before the second, as the particles' visibility pass loads what its
//! lanes add. The console's wave reaches both counters in one order, its
//! lower lanes first, so each lane's two places are of one rank and the
//! lower half holds the 32 lowest places of each. With the turns every run
//! gives that; two host waves racing instead reach a counter in whatever
//! order the card lets them past their meeting, the half waiting on its
//! load last, and can reach the two in different orders, giving a lane
//! places of two ranks, as the visibility pass paired one emitter's place
//! in its list with another's prefix of particles.

use super::card::{DESCRIPTOR, gpus_of_wave, ran};
use super::halves_tests::{EXEC_LOW, LANE, PLACE, RESULTS, WAVE, host, program, words};
use super::options::{LowerModes, LowerSwitches};
use super::{LowerOutput, Refusal};
use crate::dxil::tests::signed;
use crate::emit::console_signature::ConsoleSignatures;
use crate::emit::ladder::{Ladder, Rung};
use crate::emit::switches::LadderSwitches;
use crate::emit::translate::{HostProgram, Options};
use crate::encode::{ds, int, mubuf, sop1, sop2, sopp, vgpr, vop1, vopc};
use crate::native;
use crate::prepare::prepare;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The SGPR pair a branch saves `EXEC` in.
const SAVED: u32 = 26;

/// The VGPR holding the counters' LDS byte address, 0.
const ADDRESS: u32 = 20;

/// The VGPR holding what a lane adds: 1, loaded from memory by the half
/// that waits.
const ADDEND: u32 = 21;

/// The byte offset of the second counter.
const SECOND: u32 = 4;

/// The lanes of a half.
const HALF: u32 = 32;

/// The runs each form makes on each card.
const RUNS: usize = 20;

/// The words of `ds_add_rtn_u32` of `data` at the address in `address`
/// plus `offset`, its old value in `destination`.
fn counter(destination: u32, address: u32, data: u32, offset: u32) -> [u32; 2] {
    let [first, _] = ds("ds_add_rtn_u32", 0, 0, offset);
    [first, address | (data << 8) | (destination << 24)]
}

/// The words making each lane's addend 1: the lanes `compare` of 32 and
/// the console lane hold load it from their place in the results, which
/// hold 1 before the run; the others move it.
fn addend(compare: &str) -> Vec<u32> {
    [
        vec![
            vop1("v_mov_b32", ADDEND, int(1)),
            vopc(compare, int(HALF), LANE),
            sop1("s_and_saveexec_b64", SAVED, VCC_LOW),
            sopp("s_cbranch_execz", 2),
        ],
        mubuf("buffer_load_dword", ADDEND, PLACE, DESCRIPTOR, int(0), 0).to_vec(),
        vec![
            sop2("s_or_b64", EXEC_LOW, EXEC_LOW, SAVED),
            sopp("s_waitcnt", 0),
        ],
    ]
    .concat()
}

/// A console wave alone in its group: the lower half loads its addend and
/// every lane adds it to the first counter, then the upper half loads its
/// addend and every lane adds it to the second; each thread stores its
/// console lane and the two old values.
fn counting() -> native::Program {
    let body = [
        vec![vop1("v_mov_b32", ADDRESS, int(0))],
        addend("v_cmp_gt_u32"),
        counter(RESULTS + 1, ADDRESS, ADDEND, 0).to_vec(),
        vec![sopp("s_waitcnt", 0)],
        addend("v_cmp_le_u32"),
        counter(RESULTS + 2, ADDRESS, ADDEND, SECOND).to_vec(),
        vec![
            sopp("s_waitcnt", 0),
            vop1("v_mov_b32", RESULTS, vgpr(LANE)),
            vop1("v_mov_b32", RESULTS + 3, int(0)),
        ],
    ]
    .concat();
    program(&words(&body), WAVE, 8)
}

/// The ladder's program of `native` lowered with `switches`, on a host
/// whose waves have 32 lanes.
fn laddered(native: &native::Program, switches: LowerSwitches) -> HostProgram {
    let options = Options {
        host: host(),
        switches,
        ladder: LadderSwitches::default(),
    };
    let prepared = prepare(native).unwrap();
    let (made, _): (Result<HostProgram, Refusal>, Rung) = Ladder {
        native,
        signatures: &ConsoleSignatures::default(),
        options: &options,
        digest: [0; 16],
        key: 0,
        accc_only: false,
        modes: LowerModes::default(),
    }
    .run(&prepared);
    made.unwrap()
}

/// The switches without the turns.
fn racing() -> LowerSwitches {
    LowerSwitches {
        counter_turns: false,
        ..LowerSwitches::default()
    }
}

/// What each thread of the group stores in each of [`RUNS`] runs on each
/// card whose waves have 32 lanes, as `made` runs it, the results holding
/// 1 before each: its console lane and its two old values.
fn stored(made: &HostProgram) -> Vec<Vec<[u32; 3]>> {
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
    let start = vec![1; 4 * WAVE as usize];
    gpus_of_wave(32)
        .into_iter()
        .flat_map(|mut gpu| {
            (0..RUNS)
                .map(|_| {
                    ran(&mut gpu, &output, &[0; 8], &start)
                        .chunks(4)
                        .map(|chunk| [chunk[0], chunk[1], chunk[2]])
                        .collect()
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Each lane's rank among the 64 old values of one counter, from the
/// value the counter held before the first lane's add: the old values are
/// 64 in a row from it, wrapping, whatever the group's memory held.
fn ranks(olds: &[u32]) -> Vec<u32> {
    let start = olds
        .iter()
        .copied()
        .find(|&old| !olds.contains(&old.wrapping_sub(1)))
        .unwrap();
    let ranks: Vec<u32> = olds.iter().map(|&old| old.wrapping_sub(start)).collect();
    let mut sorted = ranks.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, (0..WAVE).collect::<Vec<_>>(), "olds {olds:x?}");
    ranks
}

/// Each console lane's ranks at the two counters, by console lane.
fn both_ranks(found: &[[u32; 3]]) -> Vec<(u32, u32)> {
    let first = ranks(&found.iter().map(|got| got[1]).collect::<Vec<_>>());
    let second = ranks(&found.iter().map(|got| got[2]).collect::<Vec<_>>());
    let mut by_lane = vec![(0, 0); WAVE as usize];
    for ((got, first), second) in found.iter().zip(first).zip(second) {
        by_lane[got[0] as usize] = (first, second);
    }
    by_lane
}

/// Whether every lane's two places are of one rank, the lower half's
/// below 32: the console's order.
fn console_order(ranks: &[(u32, u32)]) -> bool {
    (0..WAVE)
        .zip(ranks)
        .all(|(lane, &(first, second))| first == second && (first < HALF) == (lane < HALF))
}

/// With the turns every run on the card gives every lane places of one
/// rank at the two counters, the lower half's the lowest, though each half
/// waits on its load before one of them; without them some run gives the
/// halves another order, the program otherwise the same.
#[test]
fn halves_take_turns_at_the_counters() {
    let native = counting();
    let taking = laddered(&native, LowerSwitches::default());
    assert_eq!(taking.finished.wave_size, Some(32));
    assert!(
        taking.finished.inexact.is_empty(),
        "{:?}",
        taking.finished.inexact
    );
    let raced = laddered(&native, racing());
    assert_ne!(taking.finished.container, raced.finished.container);
    for found in stored(&taking) {
        assert!(console_order(&both_ranks(&found)), "{found:?}");
    }
    let runs = stored(&raced);
    if !runs.is_empty() {
        assert!(
            runs.iter().any(|found| !console_order(&both_ranks(found))),
            "no run without the turns left the console's order"
        );
    }
}

/// A console wave alone in its group with one counter, or the program's
/// two counters in a group of two console waves, take no turns: the same
/// program with the switch on and off.
#[test]
fn one_counter_or_two_waves_take_no_turns() {
    let one = [
        vec![
            vop1("v_mov_b32", ADDRESS, int(0)),
            vop1("v_mov_b32", ADDEND, int(1)),
        ],
        counter(RESULTS + 1, ADDRESS, ADDEND, 0).to_vec(),
        vec![sopp("s_waitcnt", 0), vop1("v_mov_b32", RESULTS, vgpr(LANE))],
    ]
    .concat();
    let alone = program(&words(&one), WAVE, 8);
    assert_eq!(
        laddered(&alone, LowerSwitches::default())
            .finished
            .container,
        laddered(&alone, racing()).finished.container
    );
    let mut two_waves = counting();
    if let native::StageIo::Compute(dispatch) = &mut two_waves.io {
        dispatch.threads = [2 * WAVE, 1, 1];
    }
    assert_eq!(
        laddered(&two_waves, LowerSwitches::default())
            .finished
            .container,
        laddered(&two_waves, racing()).finished.container
    );
}
