//! The lowering: a console program the front end has readied, turned into
//! a DXIL program the PC's driver builds. The blocks are walked in reverse
//! postorder and each machine instruction emitted in turn. A register
//! dword is a 32-bit integer and SCC a bit; a lane mask exists only as the
//! lane boolean the lane form gives it; a value the program cannot have is
//! missing with a reason, which fails the program only where an effect or
//! a branch needs it. Every block branches per lane, and every loop counts
//! its rounds so that a lane leaves it at the stage's limit. A join is
//! made before the values flowing into it are known; when one of them
//! turns out to be missing and the join is read, the program is lowered
//! again with that join missing from the start.

mod atomic;
#[cfg(test)]
mod atomic_tests;
mod attempt;
mod ballot;
mod buffer;
#[cfg(test)]
mod buffer_tests;
#[cfg(test)]
mod card;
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
mod exact;
mod exchange;
#[cfg(test)]
mod exchange_tests;
mod float;
#[cfg(test)]
mod float_tests;
mod flow;
mod format;
#[cfg(test)]
mod format_tests;
mod global;
#[cfg(test)]
mod global_tests;
mod half;
#[cfg(test)]
mod half_tests;
#[cfg(test)]
mod heap_tests;
#[cfg(test)]
mod host_wave_tests;
mod image;
#[cfg(test)]
mod image_tests;
mod inputs;
mod integer;
mod joined;
#[cfg(test)]
mod joined_tests;
mod lanes;
mod lds;
#[cfg(test)]
mod lds_tests;
mod mesh;
mod operand;
pub mod options;
mod ordered;
#[cfg(test)]
mod ordered_tests;
mod packed;
#[cfg(test)]
mod packed_tests;
mod pixel;
#[cfg(test)]
mod pixels;
mod quad;
#[cfg(test)]
mod quad_tests;
mod ray;
#[cfg(test)]
mod ray_tests;
mod sample;
#[cfg(test)]
mod sample_tests;
mod scalar;
mod section;
#[cfg(test)]
mod section_tests;
mod shuffle;
#[cfg(test)]
mod shuffle_tests;
mod sized;
#[cfg(test)]
mod sized_tests;
mod smem;
#[cfg(test)]
mod smem_tests;
mod stage;
#[cfg(test)]
mod stage_tests;
#[cfg(test)]
mod tests;
mod vector;
#[cfg(test)]
mod vector_tests;
#[cfg(test)]
mod waterfall_tests;
mod weights;

use std::collections::BTreeMap;

use attempt::{Attempt, Failure};
use options::{HostFacts, LowerSwitches};

use crate::emit::binding::UserWord;
use crate::emit::console_signature::ConsoleSignatures;
use crate::emit::program::Finished;
use crate::native;
use crate::prepare::Prepared;

/// Every form the lowering names as one some lane may see differ from the
/// console's, so a kept translation can name its forms again.
pub const INEXACT: &[&str] = &[cross::MESH_FIRST_LANE];

/// Why a program fails when a join it declared missing is found missing
/// again.
const UNSETTLED: &str = "a join that does not settle";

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

/// Lowers the program `input` names, again for each join found missing
/// late, until an attempt makes the program or fails for another reason.
///
/// # Errors
///
/// Returns the refusal of the first attempt that fails other than by a
/// join found missing, or "a join that does not settle" at offset 0 when
/// a join already declared missing is found missing again.
pub fn lower_program(input: &LowerInput<'_>) -> Result<LowerOutput, Refusal> {
    let mut missing = BTreeMap::new();
    let mut held = false;
    loop {
        let attempt = Attempt::new(input, &missing, held).map_err(Failure::Refused);
        match attempt.and_then(Attempt::run) {
            Ok(output) => return Ok(output),
            Err(Failure::Refused(refusal)) => return Err(refusal),
            Err(Failure::ConsoleLanes) => held = true,
            Err(Failure::Retry { join, reason }) => {
                if missing.insert(join, reason).is_some() {
                    return Err(Refusal {
                        offset: 0,
                        reason: UNSETTLED,
                    });
                }
            }
        }
    }
}
