//! Dispatches counted in threads. The structure builder's one-dimensional
//! programs are dispatched by a count of threads whose last group may be
//! partial, and their lanes past the count must not run, as they count the
//! lanes of a wave and store. The host dispatches whole groups, so such a
//! program begins by working out its thread's place along X from the host
//! word that holds the count, and leaves at once past it.

use super::attempt::Attempt;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Predicate};
use crate::emit::binding::HostWord;
use crate::front::ir::Program;
use crate::front::user_table;
use crate::native::{self, Stage, StageIo};

/// The lanes of a console wave the host runs as one wave only where its
/// waves are as wide.
const WIDE: u32 = 64;

/// The group width of `native`, whose program form is `ir`, when it is
/// dispatched by a count of threads on a host whose widest wave has
/// `widest` lanes: a compute program whose group is wider than one thread
/// along X and one thread along Y and Z, with a spilled user-data table,
/// not in console waves of 64 on a host of narrower waves, whose two host
/// waves exchange and take every lane, and without `s_barrier`, as a
/// group's barrier would wait for lanes that left; none for any other.
pub(super) fn counted_width(native: &native::Program, ir: &Program, widest: u32) -> Option<u32> {
    let StageIo::Compute(dispatch) = &native.io else {
        return None;
    };
    let [width, height, depth] = dispatch.threads;
    let barrier = ir
        .blocks
        .iter()
        .flat_map(|block| &block.ops)
        .any(|op| op.machine.name() == "s_barrier");
    (native.stage == Stage::Cs
        && width > 1
        && height == 1
        && depth == 1
        && !(ir.wave64 && widest < WIDE)
        && !barrier
        && user_table::has_table(native))
    .then_some(width)
}

impl Attempt<'_> {
    /// Whether the thread runs at a dispatch counted in threads, made in the
    /// entry block: its place along X, the group's id times the group width
    /// plus its id in the group, the console's where the host lanes are
    /// relabelled, is below the host word's count, or the count is 0 for
    /// every thread; none for a program dispatched otherwise.
    pub(super) fn counted_runs(&mut self) -> Option<dxil::Value> {
        let width = counted_width(self.native, self.ir, self.host.widest_wave)?;
        let limit = self.host_word(HostWord::DispatchThreads, 0, width);
        let int = self.out.types.int;
        let entry = self.out.entry;
        let group = {
            let function = self
                .out
                .module
                .operation(Operation::GroupId, int, int, &[int]);
            let zero = self.int(0);
            self.out
                .module
                .call_operation(entry, function, Operation::GroupId, &[zero])
        };
        let thread = if self.console_lanes {
            self.console_thread(0)
        } else {
            let function = self
                .out
                .module
                .operation(Operation::ThreadIdInGroup, int, int, &[int]);
            let zero = self.int(0);
            self.out
                .module
                .call_operation(entry, function, Operation::ThreadIdInGroup, &[zero])
        };
        let width = self.int(width);
        let first = self.out.module.binary(entry, Binary::Mul, group, width);
        let place = self.out.module.binary(entry, Binary::Add, first, thread);
        let zero = self.int(0);
        let every = self.out.module.compare(entry, Predicate::Eq, limit, zero);
        let inside = self.out.module.compare(entry, Predicate::ULt, place, limit);
        Some(self.out.module.binary(entry, Binary::Or, every, inside))
    }
}
