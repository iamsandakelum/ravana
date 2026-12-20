//! Joins of an SCC saying some lane of a mask is set, on the card. A
//! compute program of 32 lanes takes the lanes below root constant 0 with
//! `s_and_saveexec_b32`, skips a compare of the constant with 8 when no lane
//! is left, straight to the join or through a block of its own, and stores
//! 1 unless the SCC joined after the skip is set; or it compares root
//! constant 1 with 0 first, takes the lanes below root constant 0 with
//! `v_cmpx_gt_u32`, and skips an `s_and_b32` of the lanes below root
//! constant 2 with them, so the join takes the compare's SCC over the skip.
//! As lowered, a lane outside the mask takes the skip on its own while its
//! wave runs the masked code, so the join is missing and every block coming
//! into it is needed; the one branch around them is the skip, which the
//! ladder takes by the whole wave, and every lane then stores what the
//! console gives.

use std::collections::BTreeSet;

use super::card::{
    LANES, LOADED, STORED, UAV_VIEW, gpus_of_wave, lane_program, lanes_ran, viewing,
};
use super::options::{HostFacts, LowerModes, LowerSwitches};
use super::{LowerInput, LowerOutput, lower};
use crate::dxil::tests::signed;
use crate::emit::console_signature::ConsoleSignatures;
use crate::emit::ladder::{Ladder, Rung};
use crate::emit::switches::{LadderSwitches, WaveWide};
use crate::emit::translate::Options;
use crate::encode::{int, sop1, sop2, sopc, sopp, vop1, vopc};
use crate::lanes::regions::{Regions, Variant};
use crate::native;
use crate::prepare::prepare;

/// The SGPR code of VCC's low dword.
const VCC_LOW: u32 = 106;

/// The SGPR code of `EXEC`'s low dword.
const EXEC_LOW: u32 = 126;

/// The SGPR `EXEC` is saved in.
const SAVED: u32 = 30;

/// The SGPR the skip's own block writes, leaving SCC as it was.
const MOVED: u32 = 40;

/// The SGPR the skipped `s_and_b32` writes.
const ANDED: u32 = 31;

/// Where the skip goes and what the join takes over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// From the `s_and_saveexec_b32`'s block straight to the join, its SCC.
    Straight,
    /// Through a block of its own to the join, the same SCC.
    Through,
    /// From the `v_cmpx_gt_u32`'s block to the join, the compare's SCC.
    Carried,
}

impl Shape {
    /// The instruction ending the block the skip leaves from.
    const fn skipping(self) -> &'static str {
        match self {
            Self::Straight | Self::Through => "s_and_saveexec_b32",
            Self::Carried => "v_cmpx_gt_u32",
        }
    }

    /// The root constants 0 to 2 the card runs it with, and what every
    /// lane stores as on the console.
    const fn runs(self) -> [([u32; 3], u32); 4] {
        match self {
            Self::Straight | Self::Through => [
                ([0, 0, 0], 1),
                ([8, 0, 0], 0),
                ([4, 0, 0], 1),
                ([31, 0, 0], 1),
            ],
            Self::Carried => [
                ([4, 0, 0], 1),
                ([0, 0, 0], 0),
                ([0, 1, 0], 1),
                ([4, 0, 8], 0),
            ],
        }
    }
}

/// The host: waves of 32 lanes.
fn host() -> HostFacts {
    HostFacts {
        widest_wave: 32,
        ..HostFacts::default()
    }
}

/// The program of `shape`, then the store of 1 skipped on the joined SCC.
fn skipping(shape: Shape) -> native::Program {
    let head = match shape {
        Shape::Straight => vec![
            vopc("v_cmp_gt_u32", 0, LOADED + 1),
            sop1("s_and_saveexec_b32", SAVED, VCC_LOW),
            sopp("s_cbranch_execz", 1),
            sopc("s_cmp_eq_u32", 0, int(8)),
        ],
        Shape::Through => vec![
            vopc("v_cmp_gt_u32", 0, LOADED + 1),
            sop1("s_and_saveexec_b32", SAVED, VCC_LOW),
            sopp("s_cbranch_execz", 2),
            sopc("s_cmp_eq_u32", 0, int(8)),
            sopp("s_branch", 1),
            sop1("s_mov_b32", MOVED, int(0)),
        ],
        Shape::Carried => vec![
            sopc("s_cmp_eq_u32", 1, int(0)),
            sop1("s_mov_b32", SAVED, EXEC_LOW),
            vopc("v_cmpx_gt_u32", 0, LOADED + 1),
            sopp("s_cbranch_execz", 2),
            vopc("v_cmp_gt_u32", 2, LOADED + 1),
            sop2("s_and_b32", ANDED, EXEC_LOW, VCC_LOW),
        ],
    };
    let body = [
        vec![vop1("v_mov_b32", STORED, int(0))],
        head,
        vec![
            sop1("s_mov_b32", EXEC_LOW, SAVED),
            sopp("s_cbranch_scc1", 1),
            vop1("v_mov_b32", STORED, int(1)),
        ],
    ]
    .concat();
    viewing(&lane_program(&body, &[STORED], None), UAV_VIEW, LANES)
}

/// Every shape.
const SHAPES: [Shape; 3] = [Shape::Straight, Shape::Through, Shape::Carried];

/// Spec 11 3.25.5 3.5: lowered as it is, the join is missing for "a lane
/// mask read as data", and every block coming into it is needed; the
/// branch around them is the skip.
#[test]
fn joins_after_a_branch_each_lane_takes_need_every_way_in() {
    for shape in SHAPES {
        let native = skipping(shape);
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
        assert_eq!(refusal.reason, "a lane mask read as data", "{shape:?}");
        let program = &prepared.program;
        let block_of = |name: &str| {
            program
                .blocks
                .iter()
                .position(|block| block.ops.iter().any(|op| op.machine.name() == name))
                .unwrap()
        };
        let join = block_of("s_cbranch_scc1");
        let ways_in: BTreeSet<usize> = program.blocks[join].predecessors.iter().copied().collect();
        assert_eq!(lowered.needs, ways_in, "{shape:?}");
        let regions = Regions::of(program, &prepared.lanes, Variant::default()).unwrap();
        assert_eq!(
            regions.around(&lowered.needs, &prepared.lanes),
            [block_of(shape.skipping())],
            "{shape:?}"
        );
    }
}

/// Spec 12 3.4 step 4: the ladder widens each program around the needed
/// blocks, and with the skip taken by the whole wave every lane stores
/// what the console does, where the lanes outside the mask run the masked
/// code with the rest of their wave; the ladder's switch at "0" leaves the
/// refusal.
#[test]
fn widens_the_skip_before_a_join_of_some_lane() {
    for shape in SHAPES {
        let native = skipping(shape);
        let prepared = prepare(&native).unwrap();
        let ladder = |wide| {
            let options = Options {
                host: host(),
                switches: LowerSwitches::default(),
                ladder: LadderSwitches {
                    wide,
                    ..LadderSwitches::default()
                },
            };
            Ladder {
                native: &native,
                signatures: &ConsoleSignatures::default(),
                options: &options,
                digest: [0; 16],
                key: 0,
                accc_only: false,
                modes: LowerModes::default(),
            }
            .run(&prepared)
        };
        let (never, _) = ladder(WaveWide::Never);
        assert_eq!(never.unwrap_err().reason, "a lane mask read as data");
        let (made, rung) = ladder(WaveWide::Every);
        assert_eq!(rung, Rung::MaskWidened, "{shape:?}");
        let made = made.unwrap();
        assert_eq!(signed(&made.finished.container), made.finished.container);
        let output = LowerOutput {
            finished: made.finished.clone(),
            user_data: made.user_words.clone(),
            samplers: made.sampler_words.clone(),
            structures: made.structures.clone(),
            listed: made.listed.clone(),
            list_reads: made.list_reads.clone().unwrap_or_default(),
            record_reads: made.record_reads.clone(),
            image_reads: made.image_reads.clone(),
            mesh: crate::lower::meshes::MeshMade::default(),
        };
        let lanes: Vec<[u32; 4]> = (0..LANES).map(|lane| [0, lane, 0, 0]).collect();
        for ([first, second, third], expected) in shape.runs() {
            for mut gpu in gpus_of_wave(32) {
                let constants = [first, second, third, 0];
                let ran = lanes_ran(&mut gpu, &output, constants, &lanes, 1);
                for (got, lane) in ran.iter().zip(0..) {
                    assert_eq!(
                        got[0], expected,
                        "lane {lane}, constants {constants:?}, {shape:?}"
                    );
                }
            }
        }
    }
}
