//! The own-bit loop proof (spec 12 3.25). The title's light loops OR each
//! lane's mask of lights over the wave and walk the set bits of the OR
//! together, each lane working only at bits of its own mask. A console wave
//! run as two host waves cannot exchange its halves' ORs where not every
//! lane runs, and does not have to: run by one thread, the loop visits the
//! bits in rising order and acts only at the thread's own bits, so any OR
//! holding the thread's own bits gives it the same run, and the host wave's
//! own OR is one. The proof checks that of one wave OR, no instruction
//! sequence taken on trust; where it holds, the OR may be the host wave's
//! and a first-lane read of the bits still to visit the lane's own value.

use std::collections::{BTreeMap, BTreeSet};

use super::ballot::reads_mask_number;
use crate::front::graph::{dominates, dominators, reverse_postorder};
use crate::front::ir::{Def, Exit, Op, Program, Site, Value};
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::{EXEC, Field};
use crate::lanes::bdd::{Atom, MeetCache, Node};
use crate::lanes::form::{LaneExit, LaneForm};

/// Why the OR is read other than as the loop's set of bits to visit.
const AS_DATA: &str = "an own-bit OR used as data";

/// Why the OR steers no loop.
const NO_LOOP: &str = "an own-bit OR steering no loop";

/// Why the loop over the OR's bits has another shape.
const SHAPE: &str = "an own-bit loop of another shape";

/// Why no lane test of the loop tests the lane's own bit.
const NOT_OWN: &str = "an own-bit loop whose lanes do not test their own bit";

/// Why a value made outside the loop's own bits outlives its round.
const OUTLIVES: &str = "an own-bit loop's value outliving its round";

/// Why an effect stands outside the loop's own bits.
const EFFECT: &str = "an effect outside an own-bit loop's own bits";

/// Why a cross-lane step stands outside the loop's own bits.
const CROSS: &str = "a cross-lane step outside an own-bit loop's own bits";

/// Why the loop is left other than when no bits are left.
const LEFT_ANOTHER_WAY: &str = "an own-bit loop left another way";

/// Why a lane test steers something outside its round.
const TEST_USED: &str = "an own-bit test used outside its round";

/// Why the OR's mask may leave out a lane that runs its block.
const OUTSIDE: &str = "an own-bit OR over a mask a running lane may be outside";

/// The inline source code of the constant 0.
const ZERO: u16 = 128;

/// The inline source code of the constant 1.
const ONE: u16 = 129;

/// The inline source code of the constant 31.
const THIRTY_ONE: u16 = 159;

/// What the proof found for one wave OR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OwnBits {
    /// The header of the loop the OR steers.
    pub(super) header: usize,
    /// The VGPR values every lane of the loop holds alike: first-lane reads
    /// of them give the lane's own value.
    pub(super) alike: Vec<Value>,
}

/// Where a value is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Use {
    /// By the instruction at a site.
    Op(Site),
    /// By a join: its block, its place among the block's phis, the edge.
    Phi(usize, usize, usize),
}

/// The proof's view of the program.
struct Proof<'a> {
    /// The program form.
    ir: &'a Program,
    /// Its lane form.
    lanes: &'a LaneForm,
    /// What defines each value.
    defs: &'a [Def],
    /// Where each value is read.
    users: BTreeMap<Value, Vec<Use>>,
    /// Each block's immediate dominator.
    dominator: Vec<usize>,
    /// The condition sets shown to have no lane.
    cache: MeetCache,
}

/// Proves that the wave OR `or`, which a whole-wave section left from the
/// VGPR value `source` of the lanes in the mask whose low dword is `mask`,
/// only steers a loop over each lane's own bits (spec 12 3.25).
///
/// # Errors
///
/// Returns why the proof fails, one reason of the spec's list.
pub(super) fn prove_own_bits(
    ir: &Program,
    lanes: &LaneForm,
    defs: &[Def],
    (or, source, mask): (Value, Value, Value),
) -> Result<OwnBits, &'static str> {
    let (order, place) = reverse_postorder(ir);
    let mut proof = Proof {
        ir,
        lanes,
        defs,
        users: users(ir),
        dominator: dominators(ir, &order, &place),
        cache: MeetCache::default(),
    };
    proof.prove(or, source, mask)
}

/// Where each value of `ir` is read.
pub(super) fn users(ir: &Program) -> BTreeMap<Value, Vec<Use>> {
    let mut users: BTreeMap<Value, Vec<Use>> = BTreeMap::new();
    for (block, body) in ir.blocks.iter().enumerate() {
        for (index, phi) in body.phis.iter().enumerate() {
            for (edge, &argument) in phi.arguments.iter().enumerate() {
                users
                    .entry(argument)
                    .or_default()
                    .push(Use::Phi(block, index, edge));
            }
        }
        for (op, instruction) in body.ops.iter().enumerate() {
            for &(_, value) in &instruction.reads {
                users
                    .entry(value)
                    .or_default()
                    .push(Use::Op(Site { block, op }));
            }
        }
    }
    users
}

/// The parts of the program the escape check looks at.
struct Scope<'a> {
    /// The loop's blocks and its pre-header.
    region: &'a BTreeSet<usize>,
    /// The loop's blocks.
    blocks: &'a BTreeSet<usize>,
    /// The body's sites.
    body: &'a BTreeSet<Site>,
    /// The loop's own pattern.
    pattern: &'a Pattern,
}

/// The loop's set of bits: the instructions that are the loop's own
/// pattern, and the values they make.
#[derive(Debug, Default)]
struct Pattern {
    /// The instructions of the loop's own pattern.
    sites: BTreeSet<Site>,
    /// The bit numbers the lowest-bit reads make.
    numbers: BTreeSet<Value>,
    /// The bits made of them.
    bits: BTreeSet<Value>,
    /// The sets left after a bit is removed, with their copies.
    next: BTreeSet<Value>,
    /// The "more bits left" tests' SCCs.
    more: BTreeSet<Value>,
}

impl Proof<'_> {
    /// The instruction at `site`.
    fn op(&self, site: Site) -> &Op {
        self.ir.op(site)
    }

    /// The site of the instruction writing `value`.
    fn site_of(&self, value: Value) -> Option<Site> {
        match self.defs.get(value.0 as usize) {
            Some(&Def::Op { site, .. }) => Some(site),
            _ => None,
        }
    }

    /// Where `value` is read.
    fn uses(&self, value: Value) -> &[Use] {
        self.users.get(&value).map_or(&[], Vec::as_slice)
    }

    /// Whether some lane meets every condition at once.
    fn possible(&mut self, conditions: &[(Node, bool)]) -> bool {
        self.lanes
            .store
            .meet(conditions, &mut self.cache)
            .possible()
    }

    /// Whether the instruction at `site` runs in every lane entering its
    /// block.
    fn unguarded(&self, site: Site) -> bool {
        matches!(
            self.lanes
                .guards
                .get(site.block)
                .and_then(|guards| guards.get(site.op)),
            Some(None | Some(Node::TRUE)) | None
        )
    }

    /// `start` and the values unguarded `v_mov_b32` and `s_mov_b32` copy
    /// from it, followed on, with the copies' sites.
    fn copies(&self, start: Value) -> (BTreeSet<Value>, BTreeSet<Site>) {
        let mut values = BTreeSet::from([start]);
        let mut sites = BTreeSet::new();
        let mut pending = vec![start];
        while let Some(value) = pending.pop() {
            for &found in self.uses(value) {
                let Use::Op(site) = found else {
                    continue;
                };
                let op = self.op(site);
                let copy = matches!(op.machine.name(), "v_mov_b32" | "s_mov_b32")
                    && !op.fields.has_modifiers()
                    && self.unguarded(site);
                if !copy {
                    continue;
                }
                sites.insert(site);
                for &(_, written) in &op.writes {
                    if values.insert(written) {
                        pending.push(written);
                    }
                }
            }
        }
        (values, sites)
    }

    /// The blocks of the natural loops whose header is `header`: those
    /// reaching a back edge's source without passing the header, and the
    /// header.
    fn natural_loop(&self, header: usize) -> Option<BTreeSet<usize>> {
        let body = self.ir.blocks.get(header)?;
        let latches: Vec<usize> = body
            .predecessors
            .iter()
            .copied()
            .filter(|&from| dominates(&self.dominator, header, from))
            .collect();
        if latches.is_empty() {
            return None;
        }
        let mut blocks = BTreeSet::from([header]);
        let mut pending = latches;
        while let Some(block) = pending.pop() {
            if blocks.insert(block)
                && let Some(body) = self.ir.blocks.get(block)
            {
                pending.extend(body.predecessors.iter().copied());
            }
        }
        Some(blocks)
    }

    /// Whether `op` compares a source with the inline 0, and which source
    /// place holds the other operand.
    fn compared_with_zero(op: &Op) -> Option<usize> {
        let compare =
            op.machine.name().starts_with("s_cmp_") || op.machine.name().starts_with("v_cmp_");
        if !compare {
            return None;
        }
        match (op.fields.sources[0], op.fields.sources[1]) {
            (Some(Field::Inline(ZERO)), Some(_)) => Some(1),
            (Some(_), Some(Field::Inline(ZERO))) => Some(0),
            _ => None,
        }
    }

    /// The SCC value `op` writes.
    fn scc_of(op: &Op) -> Option<Value> {
        op.writes
            .iter()
            .find(|(register, _)| *register == Register::SCC)
            .map(|&(_, value)| value)
    }

    /// The successors of `block` taken when the SCC value `scc` is set and
    /// when it is clear, where the block ends in a branch on it.
    fn scc_sides(&self, block: usize, scc: Value) -> Option<(usize, usize)> {
        let body = self.ir.blocks.get(block)?;
        let last = body.ops.last()?;
        let Exit::Branch { taken, not_taken } = body.exit else {
            return None;
        };
        if last.read(Register::SCC) != Some(scc) {
            return None;
        }
        match last.machine.name() {
            "s_cbranch_scc1" => Some((taken, not_taken)),
            "s_cbranch_scc0" => Some((not_taken, taken)),
            _ => None,
        }
    }

    /// The proof of the OR `or` of `source` under `mask`.
    fn prove(&mut self, or: Value, source: Value, mask: Value) -> Result<OwnBits, &'static str> {
        let mask_node = *self.lanes.masks.get(&mask).ok_or(OUTSIDE)?;
        let or_block = self.site_of(or).ok_or(AS_DATA)?.block;
        let reach = self.lanes.reach.get(or_block).copied().ok_or(OUTSIDE)?;
        if self.possible(&[(reach, true), (mask_node, false)]) {
            return Err(OUTSIDE);
        }
        let mut pattern = Pattern::default();
        let (or_set, or_copies) = self.copies(or);
        pattern.sites.extend(or_copies);
        let (empty, join) = self.or_uses(&or_set)?;
        pattern.sites.insert(empty);
        let (header, index) = join;
        let blocks = self.natural_loop(header).ok_or(NO_LOOP)?;
        if blocks.contains(&or_block) {
            return Err(SHAPE);
        }
        let phi = &self.ir.blocks[header].phis[index];
        let (current, alike) = if phi.register.is_vector() {
            let read = self.vector_phi_read(phi.value, &blocks)?;
            pattern.sites.insert(read.0);
            (read.1, vec![phi.value])
        } else {
            (phi.value, Vec::new())
        };
        self.current_uses(current, &blocks, &mut pattern)?;
        self.next_uses(header, index, &or_set, &blocks, &mut pattern)?;
        let preheader = self.empty_test(empty, header, &blocks)?;
        let tests = self.lane_tests(source, &blocks, &mut pattern)?;
        let body = self.body(&blocks, &tests);
        let region: BTreeSet<usize> = blocks.union(&preheader).copied().collect();
        self.outside_body(&region, &blocks, &body, &pattern)?;
        self.left_only_when_done(&blocks, &pattern)?;
        self.tests_stay_in_round(&blocks, &body, &tests)?;
        Ok(OwnBits { header, alike })
    }

    /// The empty test reading `or_set` and the one live join taking it.
    ///
    /// # Errors
    ///
    /// Refuses another reader, a second empty test or a join other than
    /// exactly one live one.
    fn or_uses(&self, or_set: &BTreeSet<Value>) -> Result<(Site, (usize, usize)), &'static str> {
        let mut empty = None;
        let mut joins = BTreeSet::new();
        for &value in or_set {
            for &found in self.uses(value) {
                match found {
                    Use::Op(site) => {
                        let op = self.op(site);
                        let copy = op
                            .writes
                            .iter()
                            .any(|(_, written)| or_set.contains(written));
                        if copy {
                            continue;
                        }
                        if Self::compared_with_zero(op).is_none() || empty.replace(site).is_some() {
                            return Err(AS_DATA);
                        }
                    }
                    Use::Phi(block, index, _) => {
                        let read = self.ir.blocks[block].phis[index].value;
                        if !self.uses(read).is_empty() {
                            joins.insert((block, index));
                        }
                    }
                }
            }
        }
        let empty = empty.ok_or(AS_DATA)?;
        let mut joins = joins.into_iter();
        match (joins.next(), joins.next()) {
            (Some(join), None) => Ok((empty, join)),
            (None, _) => Err(NO_LOOP),
            _ => Err(AS_DATA),
        }
    }

    /// The `v_readfirstlane_b32` inside the loop that alone reads the VGPR
    /// join `phi`, and the value it makes.
    ///
    /// # Errors
    ///
    /// Refuses any other reader, and a join the phi takes part in.
    fn vector_phi_read(
        &self,
        phi: Value,
        blocks: &BTreeSet<usize>,
    ) -> Result<(Site, Value), &'static str> {
        let [Use::Op(site)] = self.uses(phi) else {
            return Err(SHAPE);
        };
        let op = self.op(*site);
        if op.machine.name() != "v_readfirstlane_b32"
            || op.fields.has_modifiers()
            || !blocks.contains(&site.block)
        {
            return Err(SHAPE);
        }
        let read = op.writes.first().map(|&(_, value)| value).ok_or(SHAPE)?;
        Ok((*site, read))
    }

    /// Checks that the current set `current` is read only inside the loop,
    /// by the lowest-bit read, the bit's removal and compares with the
    /// bit, all of one bit `s_lshl_b32` makes of 1 and the bit number or
    /// its low five bits; and records them.
    ///
    /// # Errors
    ///
    /// Refuses a reader outside the loop or of another kind, and a bit of
    /// another making.
    fn current_uses(
        &self,
        current: Value,
        blocks: &BTreeSet<usize>,
        pattern: &mut Pattern,
    ) -> Result<(), &'static str> {
        let (set, copies) = self.copies(current);
        pattern.sites.extend(copies);
        let mut removals = Vec::new();
        for &value in &set {
            for &found in self.uses(value) {
                let Use::Op(site) = found else {
                    return Err(OUTLIVES);
                };
                if !blocks.contains(&site.block) {
                    return Err(OUTLIVES);
                }
                if pattern.sites.contains(&site) {
                    continue;
                }
                let op = self.op(site);
                match op.machine.name() {
                    "s_ff1_i32_b32" => {
                        pattern.sites.insert(site);
                        pattern
                            .numbers
                            .extend(op.writes.iter().map(|&(_, value)| value));
                    }
                    "s_andn2_b32" | "s_xor_b32" => removals.push(site),
                    name if name.starts_with("s_cmp_") => removals.push(site),
                    _ => return Err(AS_DATA),
                }
            }
        }
        if pattern.numbers.is_empty() {
            return Err(SHAPE);
        }
        self.find_bits(blocks, pattern);
        for site in removals {
            let op = self.op(site);
            let bit_read = op
                .reads
                .iter()
                .any(|(_, value)| pattern.bits.contains(value));
            if !bit_read {
                return Err(SHAPE);
            }
            pattern.sites.insert(site);
            if op.machine.name().starts_with("s_cmp_") {
                continue;
            }
            for &(register, value) in &op.writes {
                if register != Register::SCC {
                    let (next, copies) = self.copies(value);
                    pattern.next.extend(next);
                    pattern.sites.extend(copies);
                }
            }
        }
        if pattern.next.is_empty() {
            return Err(SHAPE);
        }
        Ok(())
    }

    /// Records the bits `s_lshl_b32` makes in the loop of 1 and a bit
    /// number, or of its low five bits `s_and_b32` takes.
    fn find_bits(&self, blocks: &BTreeSet<usize>, pattern: &mut Pattern) {
        let mut shifts: BTreeSet<Value> = pattern.numbers.clone();
        for &number in &pattern.numbers {
            for &found in self.uses(number) {
                let Use::Op(site) = found else {
                    continue;
                };
                let op = self.op(site);
                let low_five = op.machine.name() == "s_and_b32"
                    && op
                        .fields
                        .sources()
                        .any(|field| field == Field::Inline(THIRTY_ONE));
                if low_five && blocks.contains(&site.block) {
                    pattern.sites.insert(site);
                    shifts.extend(op.writes.iter().map(|&(_, value)| value));
                }
            }
        }
        for &shift in &shifts {
            for &found in self.uses(shift) {
                let Use::Op(site) = found else {
                    continue;
                };
                let op = self.op(site);
                let of_one = op.machine.name() == "s_lshl_b32"
                    && op.fields.sources[0] == Some(Field::Inline(ONE));
                if of_one && blocks.contains(&site.block) {
                    pattern.sites.insert(site);
                    pattern.bits.extend(
                        op.writes
                            .iter()
                            .filter(|(register, _)| *register != Register::SCC)
                            .map(|&(_, value)| value),
                    );
                }
            }
        }
    }

    /// Checks that the sets left after a removal are read only by compares
    /// with 0, copies and the header's join on its back edges, whose entry
    /// edges bring the OR; and records the "more bits left" tests.
    ///
    /// # Errors
    ///
    /// Refuses any other reader, and a join of other arguments.
    fn next_uses(
        &self,
        header: usize,
        index: usize,
        or_set: &BTreeSet<Value>,
        blocks: &BTreeSet<usize>,
        pattern: &mut Pattern,
    ) -> Result<(), &'static str> {
        for &value in &pattern.next.clone() {
            for &found in self.uses(value) {
                match found {
                    Use::Op(site) if pattern.sites.contains(&site) => {}
                    Use::Op(site) => {
                        let op = self.op(site);
                        if !blocks.contains(&site.block) || Self::compared_with_zero(op).is_none() {
                            return Err(OUTLIVES);
                        }
                        pattern.sites.insert(site);
                        pattern.more.extend(Self::scc_of(op));
                    }
                    Use::Phi(block, place, _) if block == header && place == index => {}
                    Use::Phi(block, place, _) => {
                        let read = self.ir.blocks[block].phis[place].value;
                        if !self.uses(read).is_empty() {
                            return Err(OUTLIVES);
                        }
                    }
                }
            }
        }
        let body = &self.ir.blocks[header];
        let phi = &body.phis[index];
        for (&from, &argument) in body.predecessors.iter().zip(&phi.arguments) {
            let fits = if blocks.contains(&from) {
                pattern.next.contains(&argument)
            } else {
                or_set.contains(&argument)
            };
            if !fits {
                return Err(SHAPE);
            }
        }
        if pattern.more.is_empty() {
            return Err(LEFT_ANOTHER_WAY);
        }
        Ok(())
    }

    /// The pre-header: the blocks the empty test's non-empty side passes
    /// on its way to `header`, each going only on toward it; the empty side
    /// must skip the loop.
    ///
    /// # Errors
    ///
    /// Refuses an empty test that does not branch over a pre-header that
    /// only flows into the header.
    fn empty_test(
        &self,
        empty: Site,
        header: usize,
        blocks: &BTreeSet<usize>,
    ) -> Result<BTreeSet<usize>, &'static str> {
        let op = self.op(empty);
        let scc = Self::scc_of(op).ok_or(SHAPE)?;
        let (set, clear) = self.scc_sides(empty.block, scc).ok_or(SHAPE)?;
        let (none_left, some_left) = if op.machine.name().starts_with("s_cmp_eq") {
            (set, clear)
        } else if op.machine.name().starts_with("s_cmp_lg") {
            (clear, set)
        } else {
            return Err(SHAPE);
        };
        if blocks.contains(&none_left) {
            return Err(SHAPE);
        }
        let mut preheader = BTreeSet::new();
        let mut at = some_left;
        while at != header {
            if !preheader.insert(at) || blocks.contains(&at) {
                return Err(SHAPE);
            }
            let Some(Exit::Jump(to)) = self.ir.blocks.get(at).map(|body| body.exit) else {
                return Err(SHAPE);
            };
            at = to;
        }
        Ok(preheader)
    }

    /// The lane tests: unguarded `v_and_b32` of a bit with the very value
    /// the OR took, compared not equal to 0 in the loop; each test's block
    /// and lane boolean.
    ///
    /// # Errors
    ///
    /// Refuses a loop with none.
    fn lane_tests(
        &self,
        source: Value,
        blocks: &BTreeSet<usize>,
        pattern: &mut Pattern,
    ) -> Result<Vec<(usize, Node)>, &'static str> {
        let mut tests = Vec::new();
        for &found in self.uses(source) {
            let Use::Op(site) = found else {
                continue;
            };
            let op = self.op(site);
            let anded = op.machine.name() == "v_and_b32"
                && !op.fields.has_modifiers()
                && blocks.contains(&site.block)
                && self.unguarded(site)
                && op
                    .reads
                    .iter()
                    .any(|(_, value)| pattern.bits.contains(value));
            if !anded {
                continue;
            }
            let Some(&(_, masked)) = op.writes.first() else {
                continue;
            };
            for &read in self.uses(masked) {
                let Use::Op(compare) = read else {
                    continue;
                };
                let tested = self.op(compare);
                let not_equal = matches!(
                    tested.machine.name(),
                    "v_cmp_ne_u32"
                        | "v_cmp_lg_u32"
                        | "v_cmp_ne_i32"
                        | "v_cmp_lg_i32"
                        | "v_cmpx_ne_u32"
                        | "v_cmpx_lg_u32"
                        | "v_cmpx_ne_i32"
                        | "v_cmpx_lg_i32"
                );
                if !not_equal
                    || !blocks.contains(&compare.block)
                    || Self::compared_with_zero(tested).is_none()
                {
                    continue;
                }
                let written = if tested.machine.name().starts_with("v_cmpx") {
                    tested
                        .writes
                        .iter()
                        .find(|(register, _)| *register == Register::scalar(u16::from(EXEC)))
                } else {
                    tested.writes.first()
                };
                let Some(node) = written.and_then(|(_, value)| self.lanes.masks.get(value)) else {
                    continue;
                };
                pattern.sites.insert(site);
                pattern.sites.insert(compare);
                tests.push((compare.block, *node));
            }
        }
        if tests.is_empty() {
            return Err(NOT_OWN);
        }
        Ok(tests)
    }

    /// The body: the sites of the loop's blocks a test's block dominates
    /// and whose every lane entering has the test's bit, and the guarded
    /// instructions whose guard implies a test's bit.
    fn body(&mut self, blocks: &BTreeSet<usize>, tests: &[(usize, Node)]) -> BTreeSet<Site> {
        let mut body = BTreeSet::new();
        for &block in blocks {
            let reach = self.lanes.reach.get(block).copied().unwrap_or(Node::TRUE);
            let mut whole = false;
            for &(test, node) in tests {
                if dominates(&self.dominator, test, block) && !self.possible_pair(reach, node) {
                    whole = true;
                }
            }
            let guards: Vec<Option<Node>> =
                self.lanes.guards.get(block).cloned().unwrap_or_default();
            for (op, guard) in guards.into_iter().enumerate() {
                let mut implied = false;
                if let Some(guard) = guard {
                    for &(_, node) in tests {
                        if !self.possible_pair(guard, node) {
                            implied = true;
                        }
                    }
                }
                if whole || implied {
                    body.insert(Site { block, op });
                }
            }
        }
        body
    }

    /// Whether some lane meets `holds` while `node` does not.
    fn possible_pair(&mut self, holds: Node, node: Node) -> bool {
        self.possible(&[(holds, true), (node, false)])
    }

    /// Checks the instructions of the loop and pre-header outside the body
    /// and the loop's own pattern: no effect, no cross-lane step, no read
    /// of the sets of bits, and nothing made there used past them or
    /// carried into a later round.
    ///
    /// # Errors
    ///
    /// Refuses the first that breaks one.
    fn outside_body(
        &self,
        region: &BTreeSet<usize>,
        blocks: &BTreeSet<usize>,
        body: &BTreeSet<Site>,
        pattern: &Pattern,
    ) -> Result<(), &'static str> {
        for &block in region {
            let Some(instructions) = self.ir.blocks.get(block).map(|body| body.ops.len()) else {
                continue;
            };
            for op in 0..instructions {
                let site = Site { block, op };
                if body.contains(&site) || pattern.sites.contains(&site) {
                    continue;
                }
                let instruction = self.op(site);
                if is_effect(instruction) {
                    return Err(EFFECT);
                }
                if self.crosses_lanes(instruction) {
                    return Err(CROSS);
                }
                let state = instruction
                    .reads
                    .iter()
                    .any(|(_, value)| pattern.next.contains(value));
                if state {
                    return Err(OUTLIVES);
                }
                for &(register, written) in &instruction.writes {
                    if self.mask_write(register, written) {
                        continue;
                    }
                    let scope = Scope {
                        region,
                        blocks,
                        body,
                        pattern,
                    };
                    if self.escapes(written, &scope, &mut BTreeSet::new()) {
                        return Err(OUTLIVES);
                    }
                }
            }
        }
        let scope = Scope {
            region,
            blocks,
            body,
            pattern,
        };
        for &value in pattern.numbers.iter().chain(&pattern.bits) {
            if self.escapes(value, &scope, &mut BTreeSet::new()) {
                return Err(OUTLIVES);
            }
        }
        Ok(())
    }

    /// Whether `value`, made in the loop outside its body, reaches past
    /// its round: read outside the region, or by a join outside the body
    /// whose value does, or by an instruction outside the body and the
    /// loop's own pattern whose results do. A chain only feeding itself
    /// round after round, read nowhere else, does not.
    fn escapes(&self, value: Value, scope: &Scope<'_>, seen: &mut BTreeSet<Value>) -> bool {
        if !seen.insert(value) {
            return false;
        }
        for &found in self.uses(value) {
            match found {
                Use::Op(site) => {
                    if !scope.region.contains(&site.block) {
                        return true;
                    }
                    if scope.body.contains(&site) || scope.pattern.sites.contains(&site) {
                        continue;
                    }
                    for &(register, written) in &self.op(site).writes {
                        if !self.mask_write(register, written) && self.escapes(written, scope, seen)
                        {
                            return true;
                        }
                    }
                }
                Use::Phi(block, index, edge) => {
                    let join = &self.ir.blocks[block];
                    let back = join.predecessors.get(edge).is_some_and(|from| {
                        scope.blocks.contains(from) && scope.blocks.contains(&block)
                    });
                    let into_body = scope.body.iter().any(|site| site.block == block);
                    if into_body && !back {
                        continue;
                    }
                    if self.escapes(join.phis[index].value, scope, seen) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Whether `value` written to `register` is a lane mask, which the
    /// proof lets pass the round: a write of `EXEC`, or a mask the lane
    /// form follows.
    fn mask_write(&self, register: Register, value: Value) -> bool {
        let exec = u16::from(EXEC);
        register == Register::scalar(exec)
            || register == Register::scalar(exec + 1)
            || self.lanes.masks.contains_key(&value)
            || self.lanes.highs.contains_key(&value)
    }

    /// Whether `op` is a cross-lane step: a swizzle, a permute or a lane
    /// read or write, a lane count, DPP, or a mask read as a number.
    fn crosses_lanes(&self, op: &Op) -> bool {
        let name = op.machine.name();
        name.starts_with("ds_swizzle")
            || name.contains("permute")
            || name.contains("lane")
            || name.starts_with("v_mbcnt")
            || op.fields.modifiers.dpp.is_some()
            || reads_mask_number(op, self.lanes)
    }

    /// Checks that every edge out of the loop leaves when no bits are
    /// left, by a "more bits left" test.
    ///
    /// # Errors
    ///
    /// Refuses another way out.
    fn left_only_when_done(
        &self,
        blocks: &BTreeSet<usize>,
        pattern: &Pattern,
    ) -> Result<(), &'static str> {
        let mut leaving = BTreeSet::new();
        for &scc in &pattern.more {
            let Some(site) = self.site_of(scc) else {
                return Err(LEFT_ANOTHER_WAY);
            };
            let op = self.op(site);
            let (set, clear) = self.scc_sides(site.block, scc).ok_or(LEFT_ANOTHER_WAY)?;
            let (more, done) = if op.machine.name().starts_with("s_cmp_lg") {
                (set, clear)
            } else if op.machine.name().starts_with("s_cmp_eq") {
                (clear, set)
            } else {
                return Err(LEFT_ANOTHER_WAY);
            };
            if !blocks.contains(&more) || blocks.contains(&done) {
                return Err(LEFT_ANOTHER_WAY);
            }
            leaving.insert((site.block, done));
        }
        for &block in blocks {
            let Some(body) = self.ir.blocks.get(block) else {
                continue;
            };
            if matches!(body.exit, Exit::End | Exit::Indirect) {
                return Err(LEFT_ANOTHER_WAY);
            }
            for to in body.exit.successors() {
                if !blocks.contains(&to) && !leaving.contains(&(block, to)) {
                    return Err(LEFT_ANOTHER_WAY);
                }
            }
        }
        Ok(())
    }

    /// Checks that no guard or lane branch outside the tests' rounds, in
    /// the loop or after it, depends on a test, through mask joins too.
    ///
    /// # Errors
    ///
    /// Refuses the first that does.
    fn tests_stay_in_round(
        &self,
        blocks: &BTreeSet<usize>,
        body: &BTreeSet<Site>,
        tests: &[(usize, Node)],
    ) -> Result<(), &'static str> {
        let store = &self.lanes.store;
        let mut tested: BTreeSet<u32> = tests
            .iter()
            .flat_map(|&(_, node)| store.support(node))
            .filter(|&variable| matches!(store.atom_of(variable), Some((Atom::Lane(_), _))))
            .collect();
        let joined: BTreeMap<Value, u32> = (0..store.atoms())
            .filter_map(|variable| {
                let variable = u32::try_from(variable).ok()?;
                match store.atom_of(variable) {
                    Some((Atom::Join(value), _)) => Some((value, variable)),
                    _ => None,
                }
            })
            .collect();
        let mut grown = true;
        while grown {
            grown = false;
            for (join, incoming) in &self.lanes.joins {
                let Some(&variable) = joined.get(join) else {
                    continue;
                };
                let depends = incoming
                    .iter()
                    .any(|&node| store.support(node).iter().any(|v| tested.contains(v)));
                if depends {
                    grown |= tested.insert(variable);
                }
            }
        }
        let body_blocks: BTreeSet<usize> = body.iter().map(|site| site.block).collect();
        let test_blocks: BTreeSet<usize> = tests.iter().map(|&(block, _)| block).collect();
        let depends = |node: Node| store.support(node).iter().any(|v| tested.contains(v));
        for (block, guards) in self.lanes.guards.iter().enumerate() {
            if body_blocks.contains(&block) && blocks.contains(&block) {
                continue;
            }
            for (op, guard) in guards.iter().enumerate() {
                if body.contains(&Site { block, op }) {
                    continue;
                }
                if guard.is_some_and(depends) {
                    return Err(TEST_USED);
                }
            }
        }
        for (block, exit) in self.lanes.exits.iter().enumerate() {
            if body_blocks.contains(&block) || test_blocks.contains(&block) {
                continue;
            }
            if let LaneExit::Branch { when, .. } = *exit
                && depends(when)
            {
                return Err(TEST_USED);
            }
        }
        Ok(())
    }
}

/// Whether `op` has an effect beyond its registers: an export, a flat
/// access other than a global load, a store or an atomic, an LDS access
/// other than a read, a swizzle or a permute, a barrier or a message.
fn is_effect(op: &Op) -> bool {
    let name = op.machine.name();
    match op.machine.encoding {
        Encoding::Exp | Encoding::Flat | Encoding::Scratch => true,
        Encoding::Global => !name.starts_with("global_load"),
        Encoding::Ds => {
            !(name.starts_with("ds_read")
                || name.starts_with("ds_swizzle")
                || name.contains("permute"))
        }
        _ => {
            name.contains("store")
                || name.contains("atomic")
                || matches!(name, "s_barrier" | "s_sendmsg" | "s_sendmsghalt")
        }
    }
}
