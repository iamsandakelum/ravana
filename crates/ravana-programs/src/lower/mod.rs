//! The lowering: a console program the front end has readied, turned into
//! a DXIL program the PC's driver builds. The blocks are walked in reverse
//! postorder and each machine instruction emitted in turn. A register
//! dword is a 32-bit integer and SCC a bit; a lane mask exists only as the
//! lane boolean the lane form gives it; a value the program cannot have is
//! missing with a reason, which fails the program only where an effect or
//! a branch needs it. Every block branches per lane, and every loop but one
//! whose rounds its code states or a capped walk's counts its rounds so
//! that a lane leaves it at the stage's limit. A join is
//! made before the values flowing into it are known; when one of them
//! turns out to be missing and the join is read, the program is lowered
//! again with that join missing from the start. A mesh program refused
//! with the counts its request asks for, or with its outputs stored where
//! their values are made, is lowered again without them.

mod alike;
mod atomic;
#[cfg(test)]
mod atomic_tests;
mod attempt;
mod ballot;
#[cfg(test)]
mod bounded_tests;
mod buffer;
#[cfg(test)]
mod buffer_tests;
#[cfg(test)]
mod capped_tests;
#[cfg(test)]
pub(crate) mod card;
#[cfg(test)]
mod checks;
#[cfg(test)]
mod clip_tests;
mod compare;
#[cfg(test)]
mod compare_tests;
mod counted;
#[cfg(test)]
mod counted_tests;
mod cross;
#[cfg(test)]
mod cross_tests;
mod descriptor;
mod double;
#[cfg(test)]
mod double_tests;
#[cfg(test)]
mod early_depth_tests;
mod early_stores;
#[cfg(test)]
mod early_stores_tests;
mod events;
#[cfg(test)]
mod events_tests;
mod exact;
mod exchange;
#[cfg(test)]
mod exchange_tests;
#[cfg(test)]
mod exports_tests;
mod float;
#[cfg(test)]
mod float_tests;
mod flow;
#[cfg(test)]
mod flow_tests;
mod fold;
#[cfg(test)]
mod fold_tests;
mod format;
#[cfg(test)]
mod format_tests;
mod global;
#[cfg(test)]
mod global_tests;
mod gone;
mod group;
mod group_setup;
#[cfg(test)]
mod group_setup_tests;
mod half;
#[cfg(test)]
mod half_tests;
mod halves;
#[cfg(test)]
mod halves_tests;
#[cfg(test)]
mod heap_tests;
#[cfg(test)]
mod host_wave_tests;
mod image;
mod image_records;
#[cfg(test)]
mod image_records_tests;
#[cfg(test)]
mod image_tests;
mod inputs;
mod integer;
mod joined;
#[cfg(test)]
mod joined_tests;
mod kills;
#[cfg(test)]
mod kills_tests;
mod lanes;
#[cfg(test)]
mod last_resort_tests;
mod lds;
#[cfg(test)]
mod lds_tests;
mod lds_zero;
#[cfg(test)]
mod lds_zero_tests;
#[cfg(test)]
mod left_out_tests;
pub(crate) mod local;
#[cfg(test)]
mod loop_exit_tests;
mod mesh;
pub mod meshes;
mod minima;
#[cfg(test)]
mod minima_tests;
#[cfg(test)]
mod network_tests;
mod operand;
pub mod options;
mod order;
mod ordered;
#[cfg(test)]
mod ordered_tests;
mod origins;
mod own_bits;
#[cfg(test)]
mod own_bits_tests;
mod packed;
#[cfg(test)]
mod packed_tests;
mod partial;
mod pixel;
#[cfg(test)]
mod pixels;
mod quad;
mod quad_mask;
#[cfg(test)]
mod quad_mask_tests;
#[cfg(test)]
mod quad_tests;
mod query;
mod ray;
#[cfg(test)]
mod ray_tests;
pub mod reads;
mod reciprocal;
#[cfg(test)]
mod reciprocal_tests;
mod records;
#[cfg(test)]
mod records_tests;
mod request;
#[cfg(test)]
mod request_tests;
pub(crate) mod rounded_points;
mod rounds;
#[cfg(test)]
mod rounds_tests;
mod sample;
#[cfg(test)]
mod sample_tests;
mod scalar;
mod scrub;
pub(crate) mod section;
#[cfg(test)]
mod section_tests;
#[cfg(test)]
mod sections_tests;
mod shuffle;
#[cfg(test)]
mod shuffle_tests;
mod sized;
#[cfg(test)]
mod sized_tests;
#[cfg(test)]
mod skipped_tests;
mod slots;
#[cfg(test)]
mod slots_tests;
mod smem;
#[cfg(test)]
mod smem_tests;
mod split;
#[cfg(test)]
mod split_tests;
mod stage;
#[cfg(test)]
mod stage_tests;
#[cfg(test)]
mod stepped_tests;
mod steps;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod turns_tests;
mod vector;
#[cfg(test)]
mod vector_tests;
#[cfg(test)]
mod waterfall_tests;
#[cfg(test)]
mod wave_fence_tests;
mod weights;
#[cfg(test)]
mod widen_tests;
pub(crate) mod word_views;
mod zero_sign;
#[cfg(test)]
mod zero_tests;

use std::collections::{BTreeMap, BTreeSet};

use attempt::{Attempt, Failure};
use gone::Marked;
use meshes::{CountsSet, FELL_BACK, MeshMade};
use options::{HostFacts, LowerModes, LowerSwitches};
pub(crate) use ray::{shadow_rays, unbuilt_root};

use crate::emit::binding::{StructureView, UserWord};
use crate::emit::console_signature::ConsoleSignatures;
use crate::emit::program::Finished;
use crate::native;
use crate::prepare::Prepared;

/// Every form the lowering names as one some lane may see differ from the
/// console's, so a kept translation can name its forms again.
pub const INEXACT: &[&str] = &[
    cross::MESH_FIRST_LANE,
    ballot::MESH_ALIKE_TEST,
    shuffle::FETCH_ELSEWHERE,
    order::ATOMICS_AS_WRITES,
    section::SECTION_LEFT,
    flow::PARTED_SCC,
    halves::HALF_FIRST_LANE,
    crate::emit::ladder::LOCAL_APPROXIMATE,
    crate::emit::ladder::ANY_MASK,
    halves::COUNTERS_EITHER_ORDER,
    flow::SKIPPED_SCALAR,
];

/// Why a program fails when a join it declared missing is found missing
/// again.
const UNSETTLED: &str = "a join that does not settle";

/// The end of the reasons of refusals that needed every lane of a console
/// wave where not every lane runs.
const NOT_EVERY_LANE: &str = "where not every lane runs";

/// What one lowering takes.
#[derive(Debug, Clone, Copy)]
pub struct LowerInput<'a> {
    /// The native program.
    pub native: &'a native::Program,
    /// What the front end made of it.
    pub prepared: &'a Prepared,
    /// The console signatures of its container, as the PC program declares
    /// them.
    pub signatures: &'a ConsoleSignatures,
    /// The host it is lowered for.
    pub host: HostFacts,
    /// The switches in force.
    pub switches: LowerSwitches,
    /// The modes the driver lowers it in.
    pub modes: LowerModes,
    /// The program's key, the first eight bytes of its container's BLAKE3
    /// hash, as logs name programs and its reports carry it.
    pub program: u64,
}

/// A lowered program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LowerOutput {
    /// The program and what the host binds for it.
    pub finished: Finished,
    /// The words of user data it reads, by index.
    pub user_data: Vec<UserWord>,
    /// The four words of each immediate sampler, by slot; which compare,
    /// the finished program says.
    pub samplers: Vec<[u32; 4]>,
    /// The structure views its ray queries trace, by register.
    pub structures: Vec<StructureView>,
    /// The entries of its tables, by root slot and number, whose constant
    /// buffers it reads as root constant views
    /// ([`HostFacts::lists_by_address`]), the `k`-th at register
    /// [`crate::emit::binding::TABLE_CBVS`] plus `k`.
    pub listed: Vec<(u8, u32)>,
    /// The entries of its tables, by root slot and number, sorted, whose
    /// word in their table's list ([`HostFacts::table_lists`]) its code
    /// reads, each a load naming its place outright; a word the finished
    /// program no longer reads may stay among them.
    pub list_reads: Vec<(u8, u32)>,
    /// The entries of its tables, by root slot and number, sorted, whose
    /// buffers it reads through their records
    /// ([`HostFacts::buffer_records`]) at a place it names outright and
    /// whose views it reads nowhere else: a list word of one is read only
    /// where its record does not read by address.
    pub record_reads: Vec<(u8, u32)>,
    /// The entries of its tables, by root slot and number, sorted, whose
    /// textures it reads through their records
    /// ([`HostFacts::image_records`]) at a place it names outright and
    /// whose views it reads nowhere else: a list word of one is read only
    /// where its record names no view.
    pub image_reads: Vec<(u8, u32)>,
    /// What it made of a mesh program's counts and outputs.
    pub mesh: MeshMade,
}

/// Why a program cannot be lowered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("refused at byte {offset:#x}: {reason}")]
pub struct Refusal {
    /// The byte offset of the instruction that needed what the program
    /// cannot have; 0 for the program as a whole.
    pub offset: u32,
    /// Why.
    pub reason: &'static str,
}

impl Refusal {
    /// Whether code needed every lane of a console wave where they do not
    /// all run: a block taken by the whole wave might give them.
    pub fn needs_every_lane(&self) -> bool {
        self.reason.ends_with(NOT_EVERY_LANE) || self.exact_only() || self.outside_branch()
    }

    /// Whether inactive lanes were fetched where not every lane of the wave
    /// runs, which a block taken by the whole wave gives.
    pub fn outside_branch(&self) -> bool {
        self.reason == shuffle::OUTSIDE_BRANCH
    }

    /// Whether a mask holding lanes that run elsewhere was read as a
    /// number, which only an exact form can give.
    pub fn exact_only(&self) -> bool {
        self.reason == ballot::ELSEWHERE
    }

    /// Whether a lane mask was read as a number where it cannot be one.
    pub fn mask_as_data(&self) -> bool {
        self.reason == flow::MASK_AS_DATA
    }

    /// Whether a lane mask was exchanged between halves where not every
    /// lane runs.
    pub fn divergent_exchange(&self) -> bool {
        self.reason == ballot::DIVERGENT
    }

    /// Whether the first half of an interpolation was read as data, which
    /// the whole interpolation it starts may give.
    pub fn first_half(&self) -> bool {
        self.reason == pixel::FIRST_HALF
    }
}

/// What lowering a program came to: the program or why not, and the
/// blocks where code needed every lane of a console wave of 64 and did not
/// have them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lowered {
    /// The program, or why not.
    pub outcome: Result<LowerOutput, Refusal>,
    /// The blocks that needed every lane, by index.
    pub needs: BTreeSet<usize>,
}

/// Lowers the program `input` names, again for each join found missing
/// late, and again with the entries of its tables read by address in one
/// place and as views in another read as views everywhere, until an
/// attempt makes the program or fails for another reason.
///
/// # Errors
///
/// Returns the refusal of the first attempt that fails other than by a
/// join found missing, or "a join that does not settle" at offset 0 when
/// a join already declared missing is found missing again.
pub fn lower_program(input: &LowerInput<'_>) -> Result<LowerOutput, Refusal> {
    lower(input).outcome
}

/// Lowers the program `input` names as [`lower_program`] does, with the
/// blocks its attempts needed every lane in.
pub fn lower(input: &LowerInput<'_>) -> Lowered {
    let mut missing = BTreeMap::new();
    let mut held = false;
    let mut needs = BTreeSet::new();
    let mut marked = Marked::default();
    let mut excluded = BTreeSet::new();
    loop {
        let (outcome, needed) = match Attempt::new(input, &missing, held) {
            Ok(mut attempt) => {
                attempt.marks.marked = marked.clone();
                attempt.listed.excluded.clone_from(&excluded);
                attempt.zero_shared();
                attempt.run()
            }
            Err((refusal, needed)) => (Err(Failure::Refused(refusal)), needed),
        };
        needs.extend(needed);
        let outcome = match outcome {
            Ok(output) => Ok(output),
            Err(Failure::Refused(refusal)) => Err(refusal),
            Err(Failure::ConsoleLanes) => {
                held = true;
                continue;
            }
            Err(Failure::Marks(more)) => {
                if marked.learn(more) {
                    continue;
                }
                Err(Refusal {
                    offset: 0,
                    reason: UNSETTLED,
                })
            }
            Err(Failure::Retry { join, reason }) => {
                if missing.insert(join, reason).is_none() {
                    continue;
                }
                Err(Refusal {
                    offset: 0,
                    reason: UNSETTLED,
                })
            }
            Err(Failure::Listed(both)) => {
                if !both.is_subset(&excluded) {
                    excluded.extend(both);
                    continue;
                }
                Err(Refusal {
                    offset: 0,
                    reason: UNSETTLED,
                })
            }
            Err(Failure::MeshForms { counts }) => return plainer(input, counts),
        };
        return Lowered { outcome, needs };
    }
}

/// The mesh program `input` names lowered afresh without the counts its
/// request asks for where `counts`, else without its outputs stored where
/// their values are made, as an attempt with them was refused; the counts
/// it falls back from named so.
fn plainer(input: &LowerInput<'_>, counts: bool) -> Lowered {
    let mut switches = input.switches;
    if counts {
        switches.mesh_counts = false;
    } else {
        switches.early_stores = false;
    }
    let mut lowered = lower(&LowerInput { switches, ..*input });
    if let Ok(output) = &mut lowered.outcome
        && counts
    {
        output.mesh.counts = Some(CountsSet::Maxima(FELL_BACK));
    }
    lowered
}
