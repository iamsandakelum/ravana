//! Minimum waterfalls: a loop that each round takes the unsigned minimum
//! over the wave of the key every taking part lane holds, and runs its
//! work in the lanes whose key that is, using the minimum as a scalar
//! there; a minimum of all ones says no lane holds a key. Run per host
//! wave, each lane meets its keys in the same order and does the same
//! work with each, only in another round, so long as the minimum and every
//! scalar made from it reach nothing but the lanes whose key it is and the
//! test for all ones, the section's own working reaches no lane that reads
//! it, every value a lane carries from round to round is a mask or changes
//! only in the rounds that take it or with what keeps its state, and
//! nothing in the loop reads other lanes, reads a mask as a number,
//! branches on such a scalar or writes memory. Under the match the minimum
//! is the reading lane's own key, so what is made from it there keeps each
//! lane's state too. Where that is proven, a mesh program's minimum there
//! may be its host wave's own, and its halves need not meet.

use std::collections::BTreeSet;

use super::attempt::{Attempt, has_effect};
use super::ballot::reads_mask_number;
use super::cross::reads_lanes;
use super::operand::inline;
use super::section::{Reduction, Simulated, section_end_in, simulated, starts_section};
use crate::front::graph::{dominates, dominators, reverse_postorder};
use crate::front::ir::{Def, Op, Phi, Program, Site, Value};
use crate::isa::effects::Register;
use crate::isa::fields::{EXEC, Field};
use crate::lanes::bdd::Atom;
use crate::lanes::form::{LaneExit, LaneForm};

/// The key no lane holds: all ones, the unsigned minimum's identity.
const NO_KEY: u32 = u32::MAX;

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
    let reads = reads_of(program);
    let Some((key, minima, leftovers)) = section_minima(program, lanes, &reads, block, start, end)
    else {
        return false;
    };
    let (order, place) = reverse_postorder(program);
    let dominator = dominators(program, &order, &place);
    let Some((header, body)) = innermost_loop(program, &place, &dominator, block) else {
        return false;
    };
    let section = |site: Site| site.block == block && site.op >= start && site.op <= end;
    if !quiet(program, lanes, &body, &section) {
        return false;
    }
    let Some(matched) = match_site(program, &reads, &body, &minima, key) else {
        return false;
    };
    let under = under_match(program, &body, matched);
    if !overwritten(program, &reads, (&section, &under), &leftovers) {
        return false;
    }
    let live = live_values(program);
    let Some(derived) = derived(
        program,
        (lanes, &reads, &live),
        &body,
        &minima,
        matched,
        &under,
    ) else {
        return false;
    };
    carried(
        program,
        lanes,
        (header, &body),
        (&section, &under, &derived),
        &live,
    ) && !branches_on(lanes, &body, &derived)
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

/// Whether the vector values `leftovers` the section `section` names left,
/// its working in every lane, reach no lane that reads them past the
/// section: each is read, beside by the section's own later steps, only as
/// the old value of the register an instruction of the section, or one
/// under the match `under` says, writes, or joined into values read so;
/// what an instruction under the match writes over one keeps it only in the
/// lanes it left alone, so later instructions under the match may read it
/// as a source; `reads` gives each value's reads.
fn overwritten(
    program: &Program,
    reads: &[Vec<Read>],
    (section, under): (&impl Fn(Site) -> bool, &BTreeSet<Site>),
    leftovers: &[Value],
) -> bool {
    let mut seen: BTreeSet<(Value, bool)> = BTreeSet::new();
    let mut waiting: Vec<(Value, bool)> = leftovers.iter().map(|&value| (value, true)).collect();
    while let Some((value, every)) = waiting.pop() {
        if !seen.insert((value, every)) {
            continue;
        }
        for read in reads.get(value.0 as usize).into_iter().flatten() {
            match *read {
                Read::Join(block) => {
                    for phi in program.blocks[block]
                        .phis
                        .iter()
                        .filter(|phi| phi.arguments.contains(&value))
                    {
                        waiting.push((phi.value, true));
                    }
                }
                Read::Op(site) => {
                    let op = program.op(site);
                    let Some(register) = op
                        .reads
                        .iter()
                        .find(|&&(_, read)| read == value)
                        .map(|&(register, _)| register)
                    else {
                        continue;
                    };
                    let old = old_read(op, register);
                    if section(site) {
                        if old || leftovers.contains(&value) {
                            continue;
                        }
                        return false;
                    }
                    if !under.contains(&site) {
                        return false;
                    }
                    if old {
                        waiting.extend(
                            op.writes
                                .iter()
                                .filter(|&&(written, _)| written == register)
                                .map(|&(_, written)| (written, false)),
                        );
                    } else if every {
                        return false;
                    }
                }
            }
        }
    }
    true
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

/// Whether nothing in `body` writes memory, and nothing outside the section
/// `section` names starts another section, reads other lanes or reads a
/// mask as a number.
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
                    && (inside
                        || !(starts_section(instruction)
                            || reads_lanes(instruction)
                            || reads_mask_number(instruction, lanes)
                            || matches!(
                                instruction.machine.name(),
                                "v_readfirstlane_b32" | "v_readlane_b32" | "v_writelane_b32"
                            )))
            })
    })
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

/// Whether `op` writes EXEC.
fn writes_exec(op: &Op) -> bool {
    op.writes
        .iter()
        .any(|&(register, _)| register == Register::scalar(u16::from(EXEC)))
}

/// Whether `op`, writing EXEC, keeps only some of its lanes: a compare that
/// sets EXEC, or EXEC and-ed with a mask, saved first or not.
fn narrows(op: &Op) -> bool {
    let name = op.machine.name();
    let reads_exec = op
        .reads
        .iter()
        .any(|&(register, _)| register == Register::scalar(u16::from(EXEC)));
    name.starts_with("v_cmpx_")
        || matches!(name, "s_and_saveexec_b64" | "s_and_saveexec_b32")
        || (reads_exec
            && matches!(
                name,
                "s_and_b64" | "s_and_b32" | "s_andn2_b64" | "s_andn2_b32"
            ))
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

/// Whether every value the loop with header `header` and body `body`
/// carries round its back edges and `live` holds is a mask or keeps each
/// lane's state from round to round, as [`Carried`] says, `section` naming
/// the instructions of the minimum's section, `under` those under the
/// match and `derived` the scalars made from the minimum.
fn carried(
    program: &Program,
    lanes: &LaneForm,
    (header, body): (usize, &BTreeSet<usize>),
    (section, under, derived): (&impl Fn(Site) -> bool, &BTreeSet<Site>, &BTreeSet<Value>),
    live: &BTreeSet<Value>,
) -> bool {
    let joins = &program.blocks[header];
    let wanted: Vec<&Phi> = joins
        .phis
        .iter()
        .filter(|phi| live.contains(&phi.value) && !is_mask(lanes, phi.value))
        .collect();
    let carried = Carried {
        program,
        lanes,
        header,
        body,
        defs: program.defs(),
    };
    let mut kept: BTreeSet<Value> = wanted
        .iter()
        .filter(|phi| carried.steady(phi, under) || carried.overwritten(phi, section))
        .map(|phi| phi.value)
        .collect();
    loop {
        let stable = carried.stable(section, (under, derived), &kept);
        let more: Vec<Value> = wanted
            .iter()
            .filter(|phi| !kept.contains(&phi.value))
            .filter(|phi| phi.register.is_vector() && carried.remade(phi, &stable))
            .map(|phi| phi.value)
            .collect();
        if more.is_empty() {
            break;
        }
        kept.extend(more);
    }
    wanted.iter().all(|phi| kept.contains(&phi.value))
}

/// What the loop with header `header` and body `body` of `program`, whose
/// lane form is `lanes`, carries from round to round. A join of the
/// header keeps each lane's state when the value it takes along each back
/// edge is itself, what it takes on entry, or a vector value written under
/// the match (steady); when only its section's own instructions read it,
/// as the old value of the register they write in every lane
/// (overwritten); or, for a vector value, when that value is made anew
/// each round from values that keep their state (remade).
struct Carried<'a> {
    /// The program.
    program: &'a Program,
    /// Its lane form.
    lanes: &'a LaneForm,
    /// The loop's header.
    header: usize,
    /// The loop's body.
    body: &'a BTreeSet<usize>,
    /// What defines each value.
    defs: Vec<Def>,
}

impl Carried<'_> {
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

    /// Whether every value `phi` takes along a back edge comes, through
    /// joins of the body, from `phi` itself, what it takes on entry, or,
    /// for a vector value, a write under the match `under` says.
    fn steady(&self, phi: &Phi, under: &BTreeSet<Site>) -> bool {
        let entering = self.entering(phi);
        let vector = phi.register.is_vector();
        self.traced(phi, &entering, |at| match self.defs.get(at.0 as usize) {
            Some(&Def::Op { site, .. }) => vector && under.contains(&site),
            _ => false,
        })
    }

    /// Whether `phi` holds a vector value only instructions of the section
    /// `section` names read, each as the old value of the register it
    /// writes without naming it as a source.
    fn overwritten(&self, phi: &Phi, section: &impl Fn(Site) -> bool) -> bool {
        phi.register.is_vector()
            && self.program.blocks.iter().enumerate().all(|(block, body)| {
                body.phis
                    .iter()
                    .all(|other| !other.arguments.contains(&phi.value))
                    && body.ops.iter().enumerate().all(|(op, instruction)| {
                        !instruction
                            .reads
                            .iter()
                            .any(|&(_, value)| value == phi.value)
                            || (section(Site { block, op }) && old_read(instruction, phi.register))
                    })
            })
    }

    /// Whether every value `phi` takes along a back edge comes, through
    /// joins of the body, from `phi` itself, what it takes on entry, or a
    /// value `stable` holds.
    fn remade(&self, phi: &Phi, stable: &BTreeSet<Value>) -> bool {
        let entering = self.entering(phi);
        self.traced(phi, &entering, |at| stable.contains(&at))
    }

    /// Whether the values `phi` takes along the back edges, followed
    /// through joins of the body, end at `phi`, at `entering`, or at
    /// values `ends` takes.
    fn traced(&self, phi: &Phi, entering: &BTreeSet<Value>, ends: impl Fn(Value) -> bool) -> bool {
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

    /// The values that keep each lane's state each round: those defined
    /// outside the body, the joins of the header in `kept`, joins of the
    /// body of such values, and what an instruction of the body outside the
    /// section `section` names writes from such values, masks and the old
    /// value of the register it writes aside; an instruction under the
    /// match `under` says may also read the scalars `derived` from the
    /// minimum, which there is the reading lane's own key.
    fn stable(
        &self,
        section: &impl Fn(Site) -> bool,
        (under, derived): (&BTreeSet<Site>, &BTreeSet<Value>),
        kept: &BTreeSet<Value>,
    ) -> BTreeSet<Value> {
        let mut stable: BTreeSet<Value> = kept.clone();
        let outside = |value: Value| match self.defs.get(value.0 as usize) {
            Some(&Def::Phi { block, .. }) => !self.body.contains(&block),
            Some(&Def::Op { site, .. }) => !self.body.contains(&site.block),
            _ => true,
        };
        let holds =
            |stable: &BTreeSet<Value>, value: Value| stable.contains(&value) || outside(value);
        let mut changed = true;
        while changed {
            changed = false;
            for &block in self.body {
                let code = &self.program.blocks[block];
                if block != self.header {
                    for phi in &code.phis {
                        if !stable.contains(&phi.value)
                            && phi
                                .arguments
                                .iter()
                                .all(|&argument| holds(&stable, argument))
                        {
                            stable.insert(phi.value);
                            changed = true;
                        }
                    }
                }
                for (op, instruction) in code.ops.iter().enumerate() {
                    let site = Site { block, op };
                    if section(site) {
                        continue;
                    }
                    let matched = under.contains(&site);
                    let sources = instruction.reads.iter().all(|&(register, value)| {
                        is_mask(self.lanes, value)
                            || old_read(instruction, register)
                            || holds(&stable, value)
                            || (matched && derived.contains(&value))
                    });
                    if !sources {
                        continue;
                    }
                    for &(_, value) in &instruction.writes {
                        changed |= stable.insert(value);
                    }
                }
            }
        }
        stable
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
