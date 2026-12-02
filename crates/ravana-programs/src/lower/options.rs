//! What a lowering is told besides the program: facts about the host it is
//! for and the switches in force, each read once by the caller.

use crate::emit::switches::{LoopLimit, Optimisation};

/// Facts about the host a program is lowered for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct HostFacts {
    /// The view heap's slot of a view of nothing, which view indices past
    /// the heap read; 0 for none.
    pub null_slot: u32,
}

/// The switches a lowering reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LowerSwitches {
    /// The clean-up passes and the lowering's shortcuts.
    pub optimisation: Optimisation,
    /// How many rounds a lane runs a loop from each entry.
    pub loop_limit: LoopLimit,
    /// Whether every join feeding a join an instruction reads must have a
    /// value too, not only the joins read.
    pub strict_joins: bool,
}

impl Default for LowerSwitches {
    fn default() -> Self {
        Self {
            optimisation: Optimisation::DEFAULT,
            loop_limit: LoopLimit::DEFAULT,
            strict_joins: false,
        }
    }
}
