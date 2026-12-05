//! Minimum waterfalls: a loop that each round takes the unsigned minimum
//! over the wave of the key every taking part lane holds, and runs its
//! work in the lanes whose key that is, using the minimum as a scalar
//! there; a minimum of all ones says no lane holds a key. Run per host
//! wave, each lane meets its keys in the same order and does the same
//! work with each, only in another round, so long as a round in which a
//! lane only waits changes nothing it reads later. So the minimum, every
//! scalar made from it and every mask the match makes reach nothing but
//! the lanes whose key it is; what a round makes before the match is made
//! again at its start in every lane it runs and read only up to the match
//! and under it; after the match only state changed under it alone is
//! read; the loop writes no memory, reads no other lane, reads no mask as
//! a number, branches on no such scalar nor on what other lanes of a round
//! hold, leaves for one block and only where no lane is left, where the
//! minimum is all ones or, before the match, on what held before the loop,
//! and no scalar it writes is read past it; the lanes wait in one
//! mask besides EXEC, which rounds only clear and EXEC holds as each round
//! starts, a lane leaving it outside the match only by a test of its state
//! that no lane passes as it enters; and the section's own working, kept by
//! the section's later steps, reaches no lane that reads it, followed
//! through joins and every write over it in the loop or after it. Under
//! the match the minimum is the reading lane's own key, so what is made
//! from it there keeps each lane's state too. Where that is proven, a mesh
//! program's minimum there may be its host wave's own, and its halves need
//! not meet.

mod entry;
mod waiting;

use std::collections::BTreeSet;

use self::waiting::Waiting;
use super::attempt::{Attempt, has_effect};
use super::ballot::reads_mask_number;
use super::cross::{keeps_old, reads_lanes};
use super::operand::{inline, loop_nests, within};
use super::section::{Reduction, Simulated, section_end_in, simulated, starts_section};
use crate::front::graph::{dominates, dominators, reverse_postorder};
use crate::front::ir::{Def, Exit, Op, Phi, Program, Site, Value};
use crate::isa::effects::{Register, effects};
use crate::isa::fields::{Dpp, EXEC, Field};
use crate::lanes::bdd::{Atom, Node};
use crate::lanes::form::{Key, LaneExit, LaneForm};

/// The key no lane holds: all ones, the unsigned minimum's identity.
const NO_KEY: u32 = u32::MAX;

/// The SGPR code of EXEC's high dword.
const EXEC_HIGH: u8 = EXEC + 1;

/// The sub-dword destination selection of the whole dword; those below it
/// write a byte or a word.
const WHOLE_DWORD: u8 = 6;

/// A DPP row or bank mask that writes every row or bank.
const EVERY_ROW: u8 = 0xF;

/// The scalar operations that set SCC just where the dwords they write are
/// not all zero, by name's start: the bitwise ones, saves of EXEC among
/// them.
const NONZERO_SCC: [&str; 11] = [
    "s_and_", "s_or_", "s_xor_", "s_andn1_", "s_andn2_", "s_orn1_", "s_orn2_", "s_nand_", "s_nor_",
    "s_xnor_", "s_not_",
];

/// The vector instructions that keep part of a register they write in
/// lanes they run, or move its old value elsewhere: a lane write, a
/// permlane, an M0-relative move, a swap, and the second step of an
/// interpolation, which adds into it.
const KEEPING: [&str; 5] = [
    "v_writelane",
    "v_permlane",
    "v_movrel",
    "v_swap",
    "v_interp_p2",
];

/// Where a value is read: by an instruction, or as an argument of a join.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Read {
    /// By the instruction at this site.
    Op(Site),
    /// By a join of this block.
    Join(usize),
}

impl Attempt<'_> {
    /// Whether the whole-wave section starting at `at` is a minimum
    /// waterfall's minimum, as [`waterfall_minimum`] proves, found once a
    /// section.
    pub(super) fn proven_minimum(&mut self, at: Site) -> bool {
        if let Some(&found) = self.minima.get(&at) {
            return found;
        }
        let ops = &self.ir.blocks[at.block].ops;
        let found = section_end_in(ops, at.op)
            .is_some_and(|end| waterfall_minimum(self.ir, self.lanes, at.block, at.op, end));
        self.minima.insert(at, found);
        found
    }
}

/// Whether the whole-wave section of `program`, whose lane form is
/// `lanes`, from instruction `start` to `end` of `block` is a minimum
/// waterfall's minimum, as the module says.
pub(super) fn waterfall_minimum(
    program: &Program,
    lanes: &LaneForm,
    block: usize,
    start: usize,
    end: usize,
) -> bool {
    Waterfall::of(program, lanes, (block, start, end)).is_some_and(|waterfall| waterfall.proven())
}

/// A whole-wave section taking a minimum, and the loop around it, as the
/// proof reads them.
struct Waterfall<'a> {
    /// The program.
    program: &'a Program,
    /// Its lane form.
    lanes: &'a LaneForm,
    /// Each value's reads, by value number.
    reads: Vec<Vec<Read>>,
    /// What defines each value.
    defs: Vec<Def>,
    /// The values some instruction reads, and the arguments of the joins
    /// among them, in turn.
    live: BTreeSet<Value>,
    /// The section's block, first instruction and last.
    section: (usize, usize, usize),
    /// The key the section takes the minimum of.
    key: Value,
    /// The minima it leaves.
    minima: Vec<Value>,
    /// The vector values of its working it leaves.
    leftovers: Vec<Value>,
    /// The loop's header.
    header: usize,
    /// The loop's blocks.
    body: BTreeSet<usize>,
    /// The blocks of the loop a round may pass before it reaches the
    /// match's block, that block among them.
    ahead: BTreeSet<usize>,
    /// The headers of the loops each block lies in, by block.
    nests: Vec<BTreeSet<usize>>,
    /// The match: the compare that takes the lanes whose key is the
    /// minimum.
    matched: Site,
    /// The instructions that run under the match.
    under: BTreeSet<Site>,
}

impl<'a> Waterfall<'a> {
    /// The waterfall around the section of `program`, whose lane form is
    /// `lanes`, from instruction `start` to `end` of `block`: none where
    /// the section leaves no single minimum of one key, lies in no loop,
    /// the loop is not quiet, or it has no single match or one inside a
    /// loop of its own, which would run more than once a round.
    fn of(
        program: &'a Program,
        lanes: &'a LaneForm,
        (block, start, end): (usize, usize, usize),
    ) -> Option<Self> {
        let reads = reads_of(program);
        let (key, minima, leftovers) = section_minima(program, lanes, &reads, block, start, end)?;
        let (order, place) = reverse_postorder(program);
        let dominator = dominators(program, &order, &place);
        let (header, body) = innermost_loop(program, &place, &dominator, block)?;
        let in_section = |site: Site| site.block == block && site.op >= start && site.op <= end;
        if !quiet(program, lanes, &body, &in_section) {
            return None;
        }
        let matched = match_site(program, &reads, &body, &minima, key)?;
        let nests = loop_nests(program, &place);
        if nests.get(matched.block) != nests.get(header) {
            return None;
        }
        let under = under_match(program, &body, matched);
        Some(Self {
            program,
            lanes,
            defs: program.defs(),
            live: live_values(program),
            ahead: ahead_of(program, &body, header, matched.block),
            nests,
            reads,
            section: (block, start, end),
            key,
            minima,
            leftovers,
            header,
            body,
            matched,
            under,
        })
    }

    /// Whether the section's minimum is a minimum waterfall's, as the
    /// module says.
    fn proven(&self) -> bool {
        let Some(waiting) = self.waiting() else {
            return false;
        };
        if !self.overwritten()
            || self.escapes()
            || !self.one_exit()
            || !self.writes_kept()
            || !self.branches_kept(&waiting)
            || !self.waits_kept(&waiting)
        {
            return false;
        }
        let Some(derived) = derived(
            self.program,
            (self.lanes, &self.reads, &self.live),
            &self.body,
            &self.minima,
            self.matched,
            &self.under,
        ) else {
            return false;
        };
        let (round, stale) = self.round_values();
        self.masks_kept(&round, &stale)
            && self.carried()
            && !branches_on(self.lanes, &self.body, &derived)
    }

    /// Whether the instruction at `site` lies in the section.
    fn in_section(&self, site: Site) -> bool {
        let (block, start, end) = self.section;
        site.block == block && site.op >= start && site.op <= end
    }

    /// The reads of `value`.
    fn readers(&self, value: Value) -> &[Read] {
        self.reads.get(value.0 as usize).map_or(&[], Vec::as_slice)
    }

    /// Whether `value` is defined outside the loop.
    fn outside(&self, value: Value) -> bool {
        match self.defs.get(value.0 as usize) {
            Some(&Def::Phi { block, .. }) => !self.body.contains(&block),
            Some(&Def::Op { site, .. }) => !self.body.contains(&site.block),
            _ => true,
        }
    }

    /// Whether the instruction at `site` runs before the match in a round:
    /// it is the match, or comes before it in its block, or lies in a block
    /// a round may pass before it reaches the match's.
    fn before_match(&self, site: Site) -> bool {
        let matched = self.matched;
        if site.block == matched.block {
            site.op <= matched.op
        } else {
            self.ahead.contains(&site.block)
        }
    }

    /// Whether the instruction at `site` runs at the start of every round
    /// in every lane the round runs: in the header, before the section
    /// where the section lies there, and before any instruction there that
    /// writes EXEC.
    fn renews(&self, site: Site) -> bool {
        let (block, start, _) = self.section;
        site.block == self.header
            && (block != self.header || site.op < start)
            && !self.program.blocks[self.header]
                .ops
                .iter()
                .take(site.op)
                .any(writes_exec)
    }

    /// Whether the vector values the section leaves of its working, which
    /// differ from the console's in every lane, reach no lane that reads
    /// them. Each is followed, as one that may hold the working in any lane,
    /// through joins anywhere and every instruction outside the section
    /// that writes its register over it, in the loop or after it: one that
    /// writes all of the register in each lane it runs leaves a value that
    /// holds the working only in the lanes it left alone. Any other read
    /// outside the section takes only such a value and reads only its own
    /// lane, in no lane that write left alone, as [`Waterfall::covers`]
    /// decides, and what it writes to the register in turn holds the
    /// working where that value did. Inside the section only its own later
    /// steps read the working, and the old value of a register it writes.
    fn overwritten(&self) -> bool {
        let mut seen: BTreeSet<(Value, Option<Site>)> = BTreeSet::new();
        let mut waiting: Vec<(Value, Option<Site>)> =
            self.leftovers.iter().map(|&value| (value, None)).collect();
        while let Some((value, writer)) = waiting.pop() {
            if !seen.insert((value, writer)) {
                continue;
            }
            for read in self.readers(value) {
                let site = match *read {
                    Read::Join(block) => {
                        waiting.extend(
                            self.program.blocks[block]
                                .phis
                                .iter()
                                .filter(|phi| phi.arguments.contains(&value))
                                .map(|phi| (phi.value, None)),
                        );
                        continue;
                    }
                    Read::Op(site) => site,
                };
                let op = self.program.op(site);
                let Some(register) = op
                    .reads
                    .iter()
                    .find(|&&(_, read)| read == value)
                    .map(|&(register, _)| register)
                else {
                    continue;
                };
                if self.in_section(site) {
                    if old_read(op, register) || self.leftovers.contains(&value) {
                        continue;
                    }
                    return false;
                }
                let kept = if overwrites(self.program, op, register) {
                    site
                } else {
                    match writer {
                        Some(written) if !reads_other_lanes(op) && self.covers(written, site) => {
                            written
                        }
                        _ => return false,
                    }
                };
                waiting.extend(
                    op.writes
                        .iter()
                        .filter(|&&(written, _)| written == register)
                        .map(|&(_, written)| (written, Some(kept))),
                );
            }
        }
        true
    }

    /// Whether every lane that runs the instruction at `reader` ran the one
    /// at `writer`. The writer dominates the reader, so every lane reaching
    /// the reader passed it, in the same round of each loop the writer lies
    /// in where the reader lies in all of them; and the reader reads the
    /// same EXEC, or the lane form's mask of its EXEC lies within that of
    /// the writer's, as [`within`] decides, both made of lane compares,
    /// SCCs and constants alone, each of which names one mask.
    fn covers(&self, writer: Site, reader: Site) -> bool {
        let nested = self
            .nests
            .get(writer.block)
            .zip(self.nests.get(reader.block))
            .is_some_and(|(outer, inner)| outer.is_subset(inner));
        let (Some(written), Some(read)) = (self.exec_key(writer), self.exec_key(reader)) else {
            return false;
        };
        if !nested || written == read {
            return nested;
        }
        let store = &self.lanes.store;
        let named = |key: Key| {
            let node = if self.program.wave64 {
                self.lanes.pairs.get(&key)
            } else {
                self.lanes.masks.get(&key.0)
            };
            node.copied().filter(|&node| {
                store.support(node).into_iter().all(|variable| {
                    matches!(
                        store.atom_of(variable),
                        Some((Atom::Lane(_) | Atom::Uniform(_) | Atom::Constant(_), _))
                    )
                })
            })
        };
        match (named(read), named(written)) {
            (Some(inner), Some(outer)) => !store.overflowed() && within(store, inner, outer),
            _ => false,
        }
    }

    /// The dwords of EXEC the instruction at `site` reads, by value; its
    /// one dword twice in a wave of 32 lanes.
    fn exec_key(&self, site: Site) -> Option<Key> {
        let op = self.program.op(site);
        let low = op.read(Register::scalar(u16::from(EXEC)))?;
        let high = if self.program.wave64 {
            op.read(Register::scalar(u16::from(EXEC_HIGH)))?
        } else {
            low
        };
        Some((low, high))
    }

    /// Whether some scalar value the loop makes, a mask, SCC, EXEC or
    /// another SGPR, joined or written there, is read past it: by an
    /// instruction outside the loop, or by a join outside it whose value is
    /// read. Such a value holds the host wave's last round, not the console
    /// wave's.
    fn escapes(&self) -> bool {
        self.body.iter().any(|&block| {
            let code = &self.program.blocks[block];
            let joined = code
                .phis
                .iter()
                .filter(|phi| !phi.register.is_vector())
                .map(|phi| phi.value);
            let written = code.ops.iter().flat_map(|op| {
                op.writes
                    .iter()
                    .filter(|&&(register, _)| !register.is_vector())
                    .map(|&(_, value)| value)
            });
            joined.chain(written).any(|value| self.leaves(value))
        })
    }

    /// Whether every way out of the loop goes to one block, so that what
    /// runs after it is the same whichever test a host wave left it by.
    fn one_exit(&self) -> bool {
        let mut exits = self
            .body
            .iter()
            .flat_map(|&block| self.program.blocks[block].exit.successors())
            .filter(|to| !self.body.contains(to));
        exits
            .next()
            .is_some_and(|first| exits.all(|to| to == first))
    }

    /// Whether the branch ending `block` leaves the loop just where what it
    /// tests holds: by its taken way where `taken_leaves`, by the other
    /// otherwise, the remaining way staying in the loop.
    fn leaves_on(&self, block: usize, taken_leaves: bool) -> bool {
        let Exit::Branch { taken, not_taken } = self.program.blocks[block].exit else {
            return false;
        };
        let (leaving, staying) = if taken_leaves {
            (taken, not_taken)
        } else {
            (not_taken, taken)
        };
        !self.body.contains(&leaving) && self.body.contains(&staying)
    }

    /// Whether `value` is read outside the loop, by an instruction or by a
    /// join whose value is read.
    fn leaves(&self, value: Value) -> bool {
        self.readers(value).iter().any(|read| match *read {
            Read::Op(site) => !self.body.contains(&site.block),
            Read::Join(block) => {
                !self.body.contains(&block)
                    && self.program.blocks[block]
                        .phis
                        .iter()
                        .any(|phi| phi.arguments.contains(&value) && self.live.contains(&phi.value))
            }
        })
    }

    /// Whether, outside the section and the match, the loop writes VGPRs
    /// only at the start of a round, as [`Waterfall::renews`] says, and
    /// before the match writes EXEC only to narrow it, so that what a
    /// round's start makes holds in every lane that runs up to the match.
    fn writes_kept(&self) -> bool {
        self.body.iter().all(|&block| {
            self.program.blocks[block]
                .ops
                .iter()
                .enumerate()
                .all(|(op, instruction)| {
                    let site = Site { block, op };
                    if self.in_section(site) || self.under.contains(&site) || site == self.matched {
                        return true;
                    }
                    let vector = instruction
                        .writes
                        .iter()
                        .any(|&(register, _)| register.is_vector());
                    let widens = self.before_match(site)
                        && writes_exec(instruction)
                        && !narrows(instruction);
                    (!vector || self.renews(site)) && !widens
                })
        })
    }

    /// Whether each branch of the loop outside the section is one a host
    /// wave takes for its own lanes as the console wave would: on EXEC, or
    /// on the SCC of a bitwise scalar write of all of EXEC, which says
    /// whether it holds a lane, leaving the loop only on EXEC as it goes
    /// along a back edge, the waiting set's lanes; the test of the minimum
    /// for all ones; on an SCC made only from values from before the loop,
    /// leaving it only before the match; or, leaving the loop, on the SCC of
    /// an update of the waiting set `waiting`. A branch leaving the loop on
    /// EXEC or on an update leaves it just where no lane is left, and one on
    /// the test just where the minimum is all ones, so each host wave
    /// leaves after the same round of each of its lanes as the console
    /// wave. A branch on VCC or on another SCC would let what other lanes
    /// of the round hold choose a lane's path, or a scalar or mask it
    /// reads.
    fn branches_kept(&self, waiting: &Waiting) -> bool {
        self.body.iter().all(|&block| {
            let code = &self.program.blocks[block];
            if matches!(code.exit, Exit::Indirect) {
                return false;
            }
            let (Exit::Branch { .. }, Some(last)) = (code.exit, code.ops.last()) else {
                return true;
            };
            let site = Site {
                block,
                op: code.ops.len() - 1,
            };
            if self.in_section(site) {
                return true;
            }
            let leaves = code.exit.successors().any(|to| !self.body.contains(&to));
            let name = last.machine.name();
            match name {
                "s_cbranch_execz" | "s_cbranch_execnz" => {
                    let read: Vec<Value> = self
                        .exec_dwords()
                        .into_iter()
                        .filter_map(|register| last.read(register))
                        .collect();
                    !leaves
                        || (self.rounds_end(&read)
                            && self.leaves_on(block, name == "s_cbranch_execz"))
                }
                "s_cbranch_scc0" | "s_cbranch_scc1" => self.alike_scc(site, last, leaves, waiting),
                _ => false,
            }
        })
    }

    /// Whether the SCC the branch `branch` at `at` reads is one each round
    /// makes alike in every lane's view, as [`Waterfall::branches_kept`]
    /// says, `leaves` saying whether the branch leaves the loop, `waiting`
    /// the waiting set.
    fn alike_scc(&self, at: Site, branch: &Op, leaves: bool, waiting: &Waiting) -> bool {
        let Some(scc) = branch.read(Register::SCC) else {
            return false;
        };
        let early = !leaves || self.before_match(at);
        let Some(&Def::Op { site, .. }) = self.defs.get(scc.0 as usize) else {
            return self.outside(scc) && early;
        };
        let maker = self.program.op(site);
        let on_clear = branch.machine.name() == "s_cbranch_scc0";
        let tested = maker
            .reads
            .iter()
            .any(|&(_, value)| self.minima.contains(&value));
        let no_key = tested
            && no_key_test(self.program, self.lanes, &self.reads, &self.body, site)
            && self.leaves_on(
                at.block,
                (maker.machine.name() == "s_cmp_eq_u32") != on_clear,
            );
        let before = early && maker.reads.iter().all(|&(_, value)| self.outside(value));
        let emptied = self.leaves_on(at.block, on_clear);
        let exec: Vec<Value> = maker
            .writes
            .iter()
            .filter(|&&(register, _)| is_exec(register))
            .map(|&(_, value)| value)
            .collect();
        let bitwise = NONZERO_SCC
            .iter()
            .any(|prefix| maker.machine.name().starts_with(prefix));
        let whole = exec.len() == self.exec_dwords().len()
            && bitwise
            && (!leaves || (self.rounds_end(&exec) && emptied));
        no_key || before || whole || (leaves && emptied && waiting.updates.contains(&site))
    }

    /// The registers of EXEC's dwords, the high one in a wave of 64 lanes.
    fn exec_dwords(&self) -> Vec<Register> {
        let dwords: u16 = if self.program.wave64 { 2 } else { 1 };
        (0..dwords)
            .map(|dword| Register::scalar(u16::from(EXEC) + dword))
            .collect()
    }

    /// EXEC's dwords' joins at the header.
    fn exec_joins(&self) -> Option<Vec<&Phi>> {
        let phis = &self.program.blocks[self.header].phis;
        self.exec_dwords()
            .into_iter()
            .map(|register| phis.iter().find(|phi| phi.register == register))
            .collect()
    }

    /// The lane form's diagram of the mask whose dwords are `key`'s.
    fn mask_node(&self, key: Key) -> Option<Node> {
        if self.program.wave64 {
            self.lanes.pairs.get(&key).copied()
        } else {
            self.lanes.masks.get(&key.0).copied()
        }
    }

    /// The mask of dwords `values`, a wave of 32 lanes naming its one
    /// dword twice.
    fn key_of(values: &[Value]) -> Option<Key> {
        Some((*values.first()?, *values.last()?))
    }

    /// The scalar values of the loop that may hold which lanes a round's
    /// match took, and of those the ones carried from an earlier round.
    /// The first are what the match writes; what an instruction under it
    /// writes, but for one that writes EXEC without narrowing it and an
    /// update of a mask in the lanes EXEC holds alone ([`lane_update`]),
    /// which holds such lanes only where the mask did; what any instruction
    /// reading such a value writes; and the joins of such values. The
    /// second are the header's joins among them and the joins of those.
    fn round_values(&self) -> (BTreeSet<Value>, BTreeSet<Value>) {
        let mut round: BTreeSet<Value> = BTreeSet::new();
        let mut changed = true;
        while changed {
            changed = false;
            for &block in &self.body {
                let code = &self.program.blocks[block];
                for phi in code.phis.iter().filter(|phi| !phi.register.is_vector()) {
                    if phi
                        .arguments
                        .iter()
                        .any(|argument| round.contains(argument))
                    {
                        changed |= round.insert(phi.value);
                    }
                }
                for (op, instruction) in code.ops.iter().enumerate() {
                    let site = Site { block, op };
                    let under = self.under.contains(&site);
                    let makes = if under && lane_update(instruction) {
                        instruction
                            .reads
                            .iter()
                            .any(|&(register, value)| !is_exec(register) && round.contains(&value))
                    } else {
                        let ending = writes_exec(instruction) && !narrows(instruction);
                        site == self.matched
                            || (under && !ending)
                            || instruction
                                .reads
                                .iter()
                                .any(|(_, value)| round.contains(value))
                    };
                    if makes {
                        for &(register, value) in &instruction.writes {
                            if !register.is_vector() {
                                changed |= round.insert(value);
                            }
                        }
                    }
                }
            }
        }
        let mut stale: BTreeSet<Value> = self.program.blocks[self.header]
            .phis
            .iter()
            .map(|phi| phi.value)
            .filter(|value| round.contains(value))
            .collect();
        let mut grown = true;
        while grown {
            grown = false;
            for &block in &self.body {
                for phi in &self.program.blocks[block].phis {
                    if phi
                        .arguments
                        .iter()
                        .any(|argument| stale.contains(argument))
                    {
                        grown |= stale.insert(phi.value);
                    }
                }
            }
        }
        (round, stale)
    }

    /// Whether the masks and scalars of a round's match, `round`, are read
    /// only under the match: no instruction outside it reads one; under it
    /// none reads one of an earlier round (in `stale`), and no branch reads
    /// one but EXEC.
    fn masks_kept(&self, round: &BTreeSet<Value>, stale: &BTreeSet<Value>) -> bool {
        self.body.iter().all(|&block| {
            self.program.blocks[block]
                .ops
                .iter()
                .enumerate()
                .all(|(op, instruction)| {
                    let reads_any = |values: &BTreeSet<Value>| {
                        instruction
                            .reads
                            .iter()
                            .any(|(_, value)| values.contains(value))
                    };
                    if !self.under.contains(&Site { block, op }) {
                        return !reads_any(round);
                    }
                    let name = instruction.machine.name();
                    let branch =
                        name.starts_with("s_cbranch_scc") || name.starts_with("s_cbranch_vcc");
                    !(reads_any(stale) || (branch && reads_any(round)))
                })
        })
    }

    /// Whether every value the loop's header joins and something reads,
    /// masks aside, keeps each lane's state from round to round: a scalar
    /// the same each round; the section's working, read only by the
    /// section as the old value of a register it writes; a value made
    /// again at the start of each round, read only as the old value of a
    /// register written there in full; or state that changes only under
    /// the match ([`Waterfall::steady`]). And every vector value read is
    /// one its place in the round may take ([`Waterfall::reads_kept`]).
    fn carried(&self) -> bool {
        let joins = &self.program.blocks[self.header].phis;
        let mut steady = BTreeSet::new();
        for phi in joins
            .iter()
            .filter(|phi| self.live.contains(&phi.value) && !is_mask(self.lanes, phi.value))
        {
            if !phi.register.is_vector() {
                if !self.traced(phi, |_| false) {
                    return false;
                }
            } else if !self.working(phi) && !self.renewed(phi) {
                steady.insert(phi.value);
            }
        }
        let classes = self.classes(&steady);
        joins
            .iter()
            .filter(|phi| steady.contains(&phi.value))
            .all(|phi| self.steady(phi, &classes, &steady))
            && self.reads_kept(&classes, &steady)
    }

    /// The values `phi` takes along the back edges.
    fn back(&self, phi: &Phi) -> Vec<Value> {
        self.program.blocks[self.header]
            .predecessors
            .iter()
            .zip(&phi.arguments)
            .filter(|&(from, _)| self.body.contains(from))
            .map(|(_, &argument)| argument)
            .collect()
    }

    /// The values `phi` takes on entry.
    fn entering(&self, phi: &Phi) -> BTreeSet<Value> {
        self.program.blocks[self.header]
            .predecessors
            .iter()
            .zip(&phi.arguments)
            .filter(|&(from, _)| !self.body.contains(from))
            .map(|(_, &argument)| argument)
            .collect()
    }

    /// Whether the values `phi` takes along the back edges, followed
    /// through joins of the body, end at `phi`, at what it takes on entry,
    /// or at values `ends` takes.
    fn traced(&self, phi: &Phi, ends: impl Fn(Value) -> bool) -> bool {
        let entering = self.entering(phi);
        let mut seen = BTreeSet::new();
        let mut waiting = self.back(phi);
        while let Some(at) = waiting.pop() {
            if at == phi.value || entering.contains(&at) || !seen.insert(at) {
                continue;
            }
            match self.defs.get(at.0 as usize) {
                Some(&Def::Phi { block, index }) if self.body.contains(&block) => {
                    waiting.extend(
                        self.program.blocks[block].phis[index]
                            .arguments
                            .iter()
                            .copied(),
                    );
                }
                _ if ends(at) => {}
                _ => return false,
            }
        }
        true
    }

    /// Whether `phi` holds the section's working: a vector value no join
    /// takes, read only by the section's instructions, each as the old
    /// value of the register it writes, naming it as no source.
    fn working(&self, phi: &Phi) -> bool {
        self.readers(phi.value).iter().all(|read| match *read {
            Read::Op(site) => {
                self.in_section(site) && old_read(self.program.op(site), phi.register)
            }
            Read::Join(_) => false,
        })
    }

    /// Whether `phi` holds a value made again at the start of each round:
    /// no join takes it, and it is read only by instructions at a round's
    /// start ([`Waterfall::renews`]) that write all of its register in
    /// each lane they run, so that no lane the round runs reads it.
    fn renewed(&self, phi: &Phi) -> bool {
        self.readers(phi.value).iter().all(|read| match *read {
            Read::Op(site) => {
                self.renews(site) && overwrites(self.program, self.program.op(site), phi.register)
            }
            Read::Join(_) => false,
        })
    }

    /// Whether the steady join `phi` keeps each lane's state: every value
    /// it takes along a back edge is itself, or one a read after the match
    /// may take, as `classes` holds them with the joins in `steady`.
    fn steady(&self, phi: &Phi, classes: &Classes, steady: &BTreeSet<Value>) -> bool {
        self.back(phi)
            .into_iter()
            .all(|value| value == phi.value || self.held(&classes.after, steady, value))
    }

    /// Whether `value` lies in `set`, among the joins in `steady` or
    /// outside the loop.
    fn held(&self, set: &BTreeSet<Value>, steady: &BTreeSet<Value>, value: Value) -> bool {
        set.contains(&value) || steady.contains(&value) || self.outside(value)
    }

    /// What a read before, under or after the match may take, the joins in
    /// `steady` holding each lane's state: values from outside the loop and
    /// those joins anywhere; before the match, what a round's start makes
    /// from values a read there may take; under it, also what the match's
    /// lanes make from values a read there may take; after it, what they
    /// make over a value a read after the match may take, the old value
    /// staying in the lanes the match left alone; and the joins of the
    /// body whose every argument a read there may take.
    fn classes(&self, steady: &BTreeSet<Value>) -> Classes {
        let mut classes = Classes::default();
        let mut changed = true;
        while changed {
            changed = false;
            for &block in &self.body {
                let code = &self.program.blocks[block];
                if block != self.header {
                    for phi in code.phis.iter().filter(|phi| phi.register.is_vector()) {
                        let joined = |set: &BTreeSet<Value>| {
                            phi.arguments
                                .iter()
                                .all(|&argument| self.held(set, steady, argument))
                        };
                        let (before, after) = (joined(&classes.before), joined(&classes.after));
                        let under = joined(&classes.under);
                        if before {
                            changed |= classes.before.insert(phi.value);
                        }
                        if after {
                            changed |= classes.after.insert(phi.value);
                        }
                        if under || before || after {
                            changed |= classes.under.insert(phi.value);
                        }
                    }
                }
                for (op, instruction) in code.ops.iter().enumerate() {
                    let site = Site { block, op };
                    if self.in_section(site) {
                        continue;
                    }
                    changed |= self.classify(site, instruction, steady, &mut classes);
                }
            }
        }
        classes
    }

    /// Adds what the instruction `instruction` at `site` writes to the
    /// classes it belongs to, as [`Waterfall::classes`] says; whether any
    /// grew.
    fn classify(
        &self,
        site: Site,
        instruction: &Op,
        steady: &BTreeSet<Value>,
        classes: &mut Classes,
    ) -> bool {
        let mut changed = false;
        let written = || {
            instruction
                .writes
                .iter()
                .filter(|&&(register, _)| register.is_vector())
        };
        if self.under.contains(&site) {
            let sources = self
                .sources(instruction)
                .all(|value| self.held(&classes.under, steady, value));
            if sources {
                for &(register, value) in written() {
                    changed |= classes.under.insert(value);
                    let kept = instruction
                        .read(register)
                        .is_some_and(|old| self.held(&classes.after, steady, old));
                    if kept {
                        changed |= classes.after.insert(value);
                    }
                }
            }
        } else if self.renews(site)
            && self
                .sources(instruction)
                .all(|value| self.held(&classes.before, steady, value))
        {
            for &(_, value) in written() {
                changed |= classes.before.insert(value);
                changed |= classes.under.insert(value);
            }
        }
        changed
    }

    /// The vector values `instruction` reads as sources: every VGPR it
    /// reads but the old value of a register it writes in full in the
    /// lanes it runs.
    fn sources<'b>(&'b self, instruction: &'b Op) -> impl Iterator<Item = Value> + 'b {
        instruction
            .reads
            .iter()
            .filter(move |&&(register, _)| {
                register.is_vector() && !overwrites(self.program, instruction, register)
            })
            .map(|&(_, value)| value)
    }

    /// Whether every vector value the loop reads as a source outside the
    /// section is one its place in the round may take, as `classes` holds
    /// them with the joins in `steady`: under the match, what a read under
    /// it may take; elsewhere before the match, what a read before it may
    /// take; after it, what a read after it may take; and the key is made
    /// before the match.
    fn reads_kept(&self, classes: &Classes, steady: &BTreeSet<Value>) -> bool {
        if !self.held(&classes.before, steady, self.key) {
            return false;
        }
        self.body.iter().all(|&block| {
            self.program.blocks[block]
                .ops
                .iter()
                .enumerate()
                .all(|(op, instruction)| {
                    let site = Site { block, op };
                    if self.in_section(site) {
                        return true;
                    }
                    let class = if self.under.contains(&site) {
                        &classes.under
                    } else if self.before_match(site) {
                        &classes.before
                    } else {
                        &classes.after
                    };
                    self.sources(instruction)
                        .all(|value| self.held(class, steady, value))
                })
        })
    }
}

/// What a read may take where it runs in a round, by value, beside values
/// from outside the loop and the joins of the header that keep each lane's
/// state.
#[derive(Debug, Default)]
struct Classes {
    /// Before the match: what the round's start makes from the state the
    /// round starts with.
    before: BTreeSet<Value>,
    /// Under the match: those, and what the match's lanes make.
    under: BTreeSet<Value>,
    /// After the match: the state as the round leaves it.
    after: BTreeSet<Value>,
}

/// Each value's reads in `program`, by value number.
fn reads_of(program: &Program) -> Vec<Vec<Read>> {
    let mut reads = vec![Vec::new(); program.values as usize];
    for (block, body) in program.blocks.iter().enumerate() {
        for phi in &body.phis {
            for &argument in &phi.arguments {
                if let Some(list) = reads.get_mut(argument.0 as usize) {
                    list.push(Read::Join(block));
                }
            }
        }
        for (op, instruction) in body.ops.iter().enumerate() {
            for &(_, value) in &instruction.reads {
                if let Some(list) = reads.get_mut(value.0 as usize) {
                    list.push(Read::Op(Site { block, op }));
                }
            }
        }
    }
    reads
}

/// The key, the minima and the vector values left over that the section
/// from `start` to `end` of `block` leaves: every value it writes that is
/// read past it is an unsigned minimum of one key over the lanes the
/// section's start saved, a value from before, a constant, a mask, or a
/// vector value of the section's own working, left over; none otherwise or
/// without a minimum.
fn section_minima(
    program: &Program,
    lanes: &LaneForm,
    reads: &[Vec<Read>],
    block: usize,
    start: usize,
    end: usize,
) -> Option<(Value, Vec<Value>, Vec<Value>)> {
    let ops = &program.blocks[block].ops;
    let Some(Field::Scalar { code, .. }) = ops[start].fields.destination else {
        return None;
    };
    let saved = ops[start]
        .writes
        .iter()
        .find(|&&(register, _)| register == Register::scalar(u16::from(code)))
        .map(|&(_, value)| value)?;
    let within = |read: &Read| matches!(*read, Read::Op(site) if site.block == block && site.op > start && site.op <= end);
    let defs = program.defs();
    let mut key = None;
    let mut minima = Vec::new();
    let mut leftovers = Vec::new();
    for (value, made) in simulated(program, block, start, end) {
        let leaves = reads
            .get(value.0 as usize)
            .is_some_and(|list| list.iter().any(|read| !within(read)));
        if !leaves {
            continue;
        }
        match made {
            Simulated::Active(Reduction::MinU, source, mask) if mask == Some(saved) => {
                if key.is_some_and(|found| found != source) {
                    return None;
                }
                key = Some(source);
                minima.push(value);
            }
            Simulated::Own(_) | Simulated::Constant => {}
            _ if is_mask(lanes, value) => {}
            _ => {
                let vector = matches!(defs.get(value.0 as usize), Some(&Def::Op { site, write })
                    if program.op(site).writes.get(write).is_some_and(|&(register, _)| register.is_vector()));
                if !vector {
                    return None;
                }
                leftovers.push(value);
            }
        }
    }
    Some((key?, minima, leftovers))
}

/// Whether `value` is a dword of a lane mask the lane form follows.
fn is_mask(lanes: &LaneForm, value: Value) -> bool {
    lanes.masks.contains_key(&value) || lanes.highs.contains_key(&value)
}

/// The header and body of the innermost natural loop of `program` holding
/// `block`, by the blocks' places in reverse postorder and their immediate
/// dominators; none outside every loop.
fn innermost_loop(
    program: &Program,
    place: &[usize],
    dominator: &[usize],
    block: usize,
) -> Option<(usize, BTreeSet<usize>)> {
    let mut best: Option<(usize, BTreeSet<usize>)> = None;
    for (latch, body) in program.blocks.iter().enumerate() {
        for header in body.exit.successors() {
            let back = place
                .get(header)
                .zip(place.get(latch))
                .is_some_and(|(h, l)| h <= l);
            if !back || !dominates(dominator, header, latch) {
                continue;
            }
            let found = natural_loop(program, header, latch);
            if !found.contains(&block) {
                continue;
            }
            if best
                .as_ref()
                .is_none_or(|(_, kept)| found.len() < kept.len())
            {
                best = Some((header, found));
            }
        }
    }
    best
}

/// The natural loop of the back edge from `latch` to `header`: the header
/// and every block reaching the latch without passing it.
fn natural_loop(program: &Program, header: usize, latch: usize) -> BTreeSet<usize> {
    let mut body = BTreeSet::from([header]);
    let mut waiting = vec![latch];
    while let Some(block) = waiting.pop() {
        if body.insert(block) {
            waiting.extend(program.blocks[block].predecessors.iter().copied());
        }
    }
    body
}

/// Whether nothing in `body` writes memory or other state beyond its
/// registers, and nothing outside the section `section` names starts
/// another section, reads other lanes or reads a mask as a number.
fn quiet(
    program: &Program,
    lanes: &LaneForm,
    body: &BTreeSet<usize>,
    section: &impl Fn(Site) -> bool,
) -> bool {
    body.iter().all(|&block| {
        program.blocks[block]
            .ops
            .iter()
            .enumerate()
            .all(|(op, instruction)| {
                let inside = section(Site { block, op });
                !has_effect(instruction)
                    && !signals(instruction)
                    && (inside
                        || !(starts_section(instruction)
                            || reads_other_lanes(instruction)
                            || reads_mask_number(instruction, lanes)))
            })
    })
}

/// Whether `op` changes state beyond its registers that [`has_effect`] does
/// not name, so that it may not run a different number of times per host
/// wave: a message to the hardware, a write of a mode, or a buffer load
/// into the local data share.
fn signals(op: &Op) -> bool {
    let name = op.machine.name();
    name.starts_with("s_sendmsg")
        || name.starts_with("s_setreg")
        || matches!(name, "s_round_mode" | "s_denorm_mode")
        || op.fields.memory.is_some_and(|memory| memory.flags.lds)
}

/// The blocks of the loop `body` with header `header` a round may pass
/// before it reaches `block`: those reaching it without passing the
/// header, the header and `block` among them.
fn ahead_of(
    program: &Program,
    body: &BTreeSet<usize>,
    header: usize,
    block: usize,
) -> BTreeSet<usize> {
    let mut ahead = BTreeSet::new();
    let mut waiting = vec![block];
    while let Some(at) = waiting.pop() {
        if !ahead.insert(at) || at == header {
            continue;
        }
        waiting.extend(
            program.blocks[at]
                .predecessors
                .iter()
                .copied()
                .filter(|from| body.contains(from)),
        );
    }
    ahead
}

/// The one compare in `body` of a minimum of `minima` with `key` that
/// sets EXEC, `v_cmpx_eq_u32`; none where there is not exactly one.
fn match_site(
    program: &Program,
    reads: &[Vec<Read>],
    body: &BTreeSet<usize>,
    minima: &[Value],
    key: Value,
) -> Option<Site> {
    let mut found = None;
    for &minimum in minima {
        for read in reads.get(minimum.0 as usize)? {
            let Read::Op(site) = *read else {
                continue;
            };
            if !body.contains(&site.block) {
                continue;
            }
            let op = program.op(site);
            let compares = op.machine.name() == "v_cmpx_eq_u32"
                && op.reads.iter().any(|&(_, value)| value == key);
            if compares {
                if found.is_some_and(|kept| kept != site) {
                    return None;
                }
                found = Some(site);
            }
        }
    }
    found
}

/// Whether each instruction of `body` runs under the compare at `matched`
/// in every way from it, by site: after it in its block, or in a block
/// every way into which within the body comes from such an instruction,
/// EXEC written since only by instructions that keep some of its lanes.
fn under_match(program: &Program, body: &BTreeSet<usize>, matched: Site) -> BTreeSet<Site> {
    let mut exit: Vec<bool> = vec![false; program.blocks.len()];
    let mut under = BTreeSet::new();
    let mut changed = true;
    let mut first = true;
    while changed {
        changed = false;
        under.clear();
        for &block in body {
            let into = !program.blocks[block].predecessors.is_empty()
                && program.blocks[block]
                    .predecessors
                    .iter()
                    .all(|&from| body.contains(&from) && (first || exit[from]));
            let mut state = into;
            for (op, instruction) in program.blocks[block].ops.iter().enumerate() {
                let site = Site { block, op };
                if state {
                    under.insert(site);
                }
                if site == matched {
                    state = true;
                } else if writes_exec(instruction) && !narrows(instruction) {
                    state = false;
                }
            }
            if exit[block] != state {
                exit[block] = state;
                changed = true;
            }
        }
        first = false;
    }
    under
}

/// Whether `register` is a dword of EXEC, the high one included.
fn is_exec(register: Register) -> bool {
    register == Register::scalar(u16::from(EXEC))
        || register == Register::scalar(u16::from(EXEC_HIGH))
}

/// Whether `op` writes a dword of EXEC.
fn writes_exec(op: &Op) -> bool {
    op.writes.iter().any(|&(register, _)| is_exec(register))
}

/// Whether `op`, writing EXEC, keeps only some of its lanes: a compare that
/// sets EXEC, `s_and_saveexec`, or the EXEC dwords it writes and-ed with a
/// mask, or and-ed with a mask's complement, those dwords the first
/// source.
fn narrows(op: &Op) -> bool {
    let name = op.machine.name();
    if name.starts_with("v_cmpx_") || matches!(name, "s_and_saveexec_b64" | "s_and_saveexec_b32") {
        return true;
    }
    let fields = &op.fields;
    let Some(destination @ Field::Scalar { code, .. }) = fields.destination else {
        return false;
    };
    let same = |place: usize| fields.sources[place] == Some(destination);
    let exec = code == EXEC || code == EXEC_HIGH;
    exec && match name {
        "s_and_b64" | "s_and_b32" => same(0) || same(1),
        "s_andn2_b64" | "s_andn2_b32" => same(0),
        _ => false,
    }
}

/// Whether `op` changes a mask only in the lanes EXEC holds, the others
/// keeping their bits: `s_andn2` or `s_or` of the mask, then EXEC of its
/// width, written back to the mask.
fn lane_update(op: &Op) -> bool {
    let fields = &op.fields;
    let Some(destination @ Field::Scalar { code, dwords }) = fields.destination else {
        return false;
    };
    let exec = Field::Scalar { code: EXEC, dwords };
    matches!(
        op.machine.name(),
        "s_andn2_b64" | "s_andn2_b32" | "s_or_b64" | "s_or_b32"
    ) && code != EXEC
        && code != EXEC_HIGH
        && fields.sources[0] == Some(destination)
        && fields.sources[1] == Some(exec)
}

/// The values made from `minima`: the minima, and what each instruction
/// reading one writes to a scalar other than a mask; none where one is
/// read other than by the compare at `matched`, a test of whether it is all
/// ones whose SCC only the block's branch reads, or an instruction under
/// the match `under` says, or by a join whose value `live` holds; `lanes`
/// names the masks and `reads` each value's reads.
fn derived(
    program: &Program,
    (lanes, reads, live): (&LaneForm, &[Vec<Read>], &BTreeSet<Value>),
    body: &BTreeSet<usize>,
    minima: &[Value],
    matched: Site,
    under: &BTreeSet<Site>,
) -> Option<BTreeSet<Value>> {
    let mut made: BTreeSet<Value> = minima.iter().copied().collect();
    let mut waiting: Vec<Value> = minima.to_vec();
    while let Some(value) = waiting.pop() {
        for read in reads.get(value.0 as usize)? {
            let site = match *read {
                Read::Op(site) => site,
                Read::Join(block) => {
                    let joined = program.blocks[block]
                        .phis
                        .iter()
                        .filter(|phi| phi.arguments.contains(&value))
                        .any(|phi| live.contains(&phi.value));
                    if joined {
                        return None;
                    }
                    continue;
                }
            };
            if site == matched {
                continue;
            }
            let op = program.op(site);
            if minima.contains(&value) && no_key_test(program, lanes, reads, body, site) {
                continue;
            }
            if !under.contains(&site) {
                return None;
            }
            for &(register, written) in &op.writes {
                if register.is_vector() || is_mask(lanes, written) {
                    continue;
                }
                if made.insert(written) {
                    waiting.push(written);
                }
            }
        }
    }
    Some(made)
}

/// Whether the instruction at `site` tests a minimum against all ones,
/// `s_cmp_eq_u32` or `s_cmp_lg_u32`, its SCC read by nothing but the
/// branch ending its block, which leaves the loop `body`.
fn no_key_test(
    program: &Program,
    lanes: &LaneForm,
    reads: &[Vec<Read>],
    body: &BTreeSet<usize>,
    site: Site,
) -> bool {
    let op = program.op(site);
    if !matches!(op.machine.name(), "s_cmp_eq_u32" | "s_cmp_lg_u32") {
        return false;
    }
    let all_ones = op
        .fields
        .sources
        .iter()
        .flatten()
        .any(|&field| constant(field) == Some(NO_KEY));
    let Some(scc) = op
        .writes
        .iter()
        .find(|&&(register, _)| register == Register::SCC)
        .map(|&(_, value)| value)
    else {
        return false;
    };
    let unread = reads.get(scc.0 as usize).is_some_and(|list| {
        list.iter().all(|read| {
            matches!(*read, Read::Op(at) if at.block == site.block
                && program.op(at).machine.name().starts_with("s_cbranch_scc"))
        })
    });
    let leaves = match lanes.exits.get(site.block) {
        Some(&LaneExit::Branch {
            when,
            taken,
            not_taken,
        }) => {
            let store = &lanes.store;
            store.support(when).into_iter().all(|variable| {
                matches!(store.atom_of(variable), Some((Atom::Uniform(tested), _)) if tested == scc)
            }) && (!body.contains(&taken) || !body.contains(&not_taken))
        }
        _ => false,
    };
    all_ones && unread && leaves
}

/// The dword an inline constant or literal field holds; none for other
/// fields.
fn constant(field: Field) -> Option<u32> {
    match field {
        Field::Literal(value) => Some(value),
        Field::Inline(code) => inline(code),
        _ => None,
    }
}

/// Whether `op` reads `register` only as the old value of a register it
/// writes, naming it as no source.
fn old_read(op: &Op, register: Register) -> bool {
    let writes = op.writes.iter().any(|&(written, _)| written == register);
    let named = op
        .fields
        .sources
        .iter()
        .flatten()
        .any(|&field| names(field, register));
    writes && !named
}

/// Whether `op`, an instruction of `program`, writes all of `register` in
/// every lane it runs and reads the register's old value only for the lanes
/// it leaves alone: it writes the register and reads it through no field;
/// it adds into none of it, writes no half or byte of it and moves its old
/// value nowhere ([`keeps_old`], [`KEEPING`]); no DPP leaves a lane it runs
/// unwritten; and no load writes a status into it or 16-bit halves.
fn overwrites(program: &Program, op: &Op, register: Register) -> bool {
    let name = op.machine.name();
    let modifiers = &op.fields.modifiers;
    let part = modifiers
        .sdwa
        .is_some_and(|sdwa| sdwa.dst_sel < WHOLE_DWORD);
    let keeps_lanes = match modifiers.dpp {
        Some(Dpp::Rows {
            bound_ctrl,
            bank_mask,
            row_mask,
            ..
        }) => !bound_ctrl || bank_mask != EVERY_ROW || row_mask != EVERY_ROW,
        Some(Dpp::Eights { .. }) => true,
        None => false,
    };
    let status = op
        .fields
        .memory
        .is_some_and(|memory| memory.flags.tfe || memory.flags.lwe || memory.flags.d16);
    let named = match effects(&op.machine, &op.fields, program.wave64, program.vgprs) {
        Ok(Some(access)) => access.reads.contains(&register),
        _ => true,
    };
    op.writes.iter().any(|&(written, _)| written == register)
        && !named
        && !keeps_old(name)
        && !KEEPING.iter().any(|prefix| name.starts_with(prefix))
        && !part
        && !keeps_lanes
        && !status
}

/// Whether `op` reads lanes other than its own: a cross-lane operation, a
/// DPP read, a permute through the data share, or an image instruction
/// that takes derivatives from its quad.
fn reads_other_lanes(op: &Op) -> bool {
    let name = op.machine.name();
    reads_lanes(op) || name.contains("permute") || derivatives(name)
}

/// Whether the image instruction `name` takes derivatives from its quad:
/// a sample, a gather or a level-of-detail query that names no level and
/// no derivatives.
fn derivatives(name: &str) -> bool {
    let sampling = name.starts_with("image_sample")
        || name.starts_with("image_gather4")
        || name == "image_get_lod";
    sampling
        && !name
            .split('_')
            .skip(2)
            .any(|part| matches!(part, "l" | "lz" | "d" | "cd"))
}

/// Whether the source `field` names `register`.
fn names(field: Field, register: Register) -> bool {
    match field {
        Field::Vector {
            register: first,
            dwords,
        } => {
            let first = Register::vector(u16::from(first)).0;
            (first..first + u16::from(dwords.max(1))).contains(&register.0)
        }
        Field::Scalar { code, dwords } => {
            let first = Register::scalar(u16::from(code)).0;
            (first..first + u16::from(dwords.max(1))).contains(&register.0)
        }
        _ => false,
    }
}

/// The values some instruction of `program` reads, and the arguments of
/// every join whose value is so read, in turn.
fn live_values(program: &Program) -> BTreeSet<Value> {
    let mut live: BTreeSet<Value> = program
        .blocks
        .iter()
        .flat_map(|block| &block.ops)
        .flat_map(|op| op.reads.iter().map(|&(_, value)| value))
        .collect();
    let mut changed = true;
    while changed {
        changed = false;
        for block in &program.blocks {
            for phi in &block.phis {
                if live.contains(&phi.value) {
                    for &argument in &phi.arguments {
                        changed |= live.insert(argument);
                    }
                }
            }
        }
    }
    live
}

/// Whether a branch in `body` tests an SCC among `derived`.
fn branches_on(lanes: &LaneForm, body: &BTreeSet<usize>, derived: &BTreeSet<Value>) -> bool {
    body.iter().any(|&block| match lanes.exits.get(block) {
        Some(&LaneExit::Branch { when, .. }) => {
            let store = &lanes.store;
            store.support(when).into_iter().any(|variable| {
                matches!(store.atom_of(variable), Some((Atom::Uniform(tested), _)) if derived.contains(&tested))
            })
        }
        _ => false,
    })
}
