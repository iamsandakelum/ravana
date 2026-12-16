//! Control flow: each block's exit as a branch per lane, the round counter
//! of every loop but one whose rounds its code states or a capped walk's
//! and the block a lane cut off at its limit leaves by, the blocks on
//! critical edges, and the joins filled once every block is lowered.

use super::attempt::{Attempt, DataJoin, Failure, Form, refused};
use super::options::AmdForms;
use super::origins::Origins;
use super::rounds::{counted_out, stated_rounds};
use super::sized::stale;
use crate::dxil::container::Kind;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Block, Predicate};
use crate::emit::binding::CUT_OFF;
use crate::front::ir::{Def, Exit, Op, Site, Value};
use crate::hash::FastSet;
use crate::lanes::bdd::Node;
use crate::lanes::form::LaneExit;
use crate::lift::query::{QueryOp, Step};

/// Why a block leaving by an address in registers is refused.
const INDIRECT: &str = "an indirect jump";

/// Why a branch a whole wave is to take as one, with no rule in the lane
/// form for when the wave takes it, is refused.
const WAVE_WIDE: &str = "a branch for a whole wave with no rule for taking it";

/// Why a lane-mask join the lane form gives no incoming conditions for is
/// refused.
const UNTRACKED_JOIN: &str = "a lane-mask join of an untracked mask";

/// Why a join of SGPR values that an edge brings an SCC into is missing.
const SCC_WITH_SGPRS: &str = "an SCC joined with SGPR values";

/// Why a join an edge brings a value of the other kind into is missing.
const MISMATCHED: &str = "a join of mismatched values";

/// Why a lane mask read as a number is missing.
pub(super) const MASK_AS_DATA: &str = "a lane mask read as data";

/// What a join of a scalar a region skipped where no lane runs writes
/// takes in the last resort: each lane's value as its own way brings it,
/// where the console's whole wave takes the region's once any lane ran it.
pub(super) const SKIPPED_SCALAR: &str =
    "a scalar a skipped region writes joined for each lane by its own way";

/// The last SGPR that holds a dword rather than a condition register.
const LAST_DWORD_SGPR: u16 = 105;

/// The lanes of a console wave of 32, which a host wave holds whole where
/// the program runs with its console's lanes or the host's waves have no
/// more.
const NARROW_WAVE: u32 = 32;

/// What an SCC join takes, with the last resort's bounded regions, where
/// lanes may come by an edge their console wave did not take, though no
/// edge bringing an SCC saying some lane of a mask is set leaves a branch
/// each lane takes its own way: each lane's SCC as its own way brings it.
pub(super) const PARTED_SCC: &str =
    "an SCC of some lane of a mask joined where the console wave may have come another way";

impl Attempt<'_> {
    /// Gives a round counter to every loop header: a reached block that a
    /// reached block at or after it in reverse postorder goes to; with
    /// counted loops on, not to one whose rounds its code states, closed by
    /// one such block, or whose rounds a ruled test of its own count ends;
    /// nor to the head of a capped walk, [`Attempt::capped_head`].
    pub(super) fn loop_headers(&mut self, order: &[usize]) {
        let ir = self.ir;
        for &block in order {
            let place = self.place[block];
            let mut closing = ir.blocks[block]
                .predecessors
                .iter()
                .copied()
                .filter(|&from| self.reached(from) && self.place[from] >= place);
            let Some(closer) = closing.next() else {
                continue;
            };
            let alone = closing.next().is_none();
            let entered = |from| self.reached(from);
            let stated = alone
                && self.switches.counted_loops
                && (stated_rounds(ir, &self.defs, block, closer, entered).is_some()
                    || counted_out(self.program, ir, &self.defs, (block, closer), entered)
                        .is_some());
            if !stated && !self.capped_head(block) {
                let int = self.out.types.int;
                let counter = self.out.module.phi(self.made(block), int);
                self.counters.insert(block, counter);
            }
        }
    }

    /// Whether `block` holds the head of a walk that walks its candidates
    /// capped, the proceed step that ends the walk at
    /// [`crate::lift::CANDIDATE_CAP`] candidates: the loop it heads ends
    /// there with what the walk committed, as the console's walk ends at its
    /// cap, rather than cutting the lane off at the stage's limit, which
    /// would drop what the lane stores after the walk.
    fn capped_head(&self, block: usize) -> bool {
        self.ir.blocks[block].ops.iter().any(|op| {
            QueryOp::of(op).is_some_and(|query| query.step == Step::Proceed && query.capped)
        })
    }

    /// The byte offset `block`'s exit is refused at: its last
    /// instruction's, or the block's own when it has none.
    fn exit_offset(&self, block: usize) -> u32 {
        let body = &self.ir.blocks[block];
        body.ops.last().map_or(body.offset, |op| op.machine.offset)
    }

    /// Whether going from `from` to `to` closes a loop: `to` is not after
    /// `from` in reverse postorder.
    fn closes(&self, from: usize, to: usize) -> bool {
        self.place[to] <= self.place[from]
    }

    /// Lowers `block`'s exit from the current block: the end returns, a
    /// jump goes on, a branch to one block both ways is a jump, a branch
    /// goes each lane its way, and an address in registers is refused.
    ///
    /// # Errors
    ///
    /// Refuses an indirect jump, a branch the whole wave takes together,
    /// and a branch whose condition cannot be had.
    pub(super) fn exit(&mut self, block: usize) -> Result<(), Failure> {
        match self.lanes.exits[block] {
            LaneExit::End => {
                self.out.module.ret(self.current);
                Ok(())
            }
            LaneExit::Jump(to) => {
                self.jump(block, to);
                Ok(())
            }
            LaneExit::Branch {
                taken, not_taken, ..
            } if taken == not_taken => {
                self.jump(block, taken);
                Ok(())
            }
            LaneExit::Branch {
                when,
                taken,
                not_taken,
            } => self.branch(block, when, taken, not_taken),
            LaneExit::Indirect => Err(refused(self.exit_offset(block), INDIRECT)),
        }
    }

    /// Jumps from `from` to `to`: along a loop's closing edge, counts the
    /// round and goes to the header while below the limit, else to the
    /// abort block, where the loop has a counter, or from a latch whose
    /// branch in counted the round, goes back with that count; otherwise
    /// straight on, a header's counter starting at 0.
    fn jump(&mut self, from: usize, to: usize) {
        let target = self.made(to);
        if let Some(&next) = self.latch_next.get(&from)
            && let Some(&counter) = self.counters.get(&to)
        {
            self.out.module.incoming(counter, next, self.current);
            self.out.module.jump(self.current, target);
            return;
        }
        let counted = if self.closes(from, to) {
            self.round(to)
        } else {
            None
        };
        if let Some((next, limit)) = counted {
            let below = self
                .out
                .module
                .compare(self.current, Predicate::ULt, next, limit);
            let abort = self.abort();
            self.out.module.branch(self.current, below, target, abort);
        } else {
            self.enter(to, self.current);
            self.out.module.jump(self.current, target);
        }
    }

    /// Branches from `from` per lane on `when` to `taken` or `not_taken`,
    /// or as the whole console wave, or each host wave, takes a branch the
    /// driver asked to be taken so; a wave with no lane left at a mark
    /// around the branch's loop by the loop's way out. A condition that is the negation of one
    /// fact branches on the fact the other way. A loop's closing edge holds
    /// only below the limit when taken, and always at the limit when not
    /// taken, so that a lane at the limit leaves by the other edge; so
    /// does an edge into a latch this branch alone reaches, where
    /// [`Attempt::folded_latch`] takes it, the round counted here. A
    /// forward edge into a block that more than one block reaches goes
    /// through a block of its own.
    fn branch(
        &mut self,
        from: usize,
        when: Node,
        taken: usize,
        not_taken: usize,
    ) -> Result<(), Failure> {
        let offset = self.exit_offset(from);
        let (condition, taken, not_taken) =
            if self.lanes.wide.contains(&from) || self.lanes.host.contains(&from) {
                let decision = *self
                    .lanes
                    .decisions
                    .get(&from)
                    .ok_or_else(|| refused(offset, WAVE_WIDE))?;
                let lane = self.lane(when).map_err(|reason| refused(offset, reason))?;
                (self.wave_taken(from, lane, decision), taken, not_taken)
            } else {
                match self.negated(when) {
                    Some(fact) => (fact, not_taken, taken),
                    None => (self.lane(when), taken, not_taken),
                }
            };
        let mut condition = condition.map_err(|reason| refused(offset, reason))?;
        condition = self
            .way_out(from, condition, taken)
            .map_err(|reason| refused(offset, reason))?;
        let block = self.current;
        let taken_closes = self.closes(from, taken);
        let not_taken_closes = self.closes(from, not_taken);
        if let Some((next, limit)) = taken_closes.then(|| self.round(taken)).flatten() {
            let below = self.out.module.compare(block, Predicate::ULt, next, limit);
            condition = self.out.module.binary(block, Binary::And, condition, below);
        }
        if let Some((next, limit)) = not_taken_closes.then(|| self.round(not_taken)).flatten() {
            let at = self.out.module.compare(block, Predicate::UGe, next, limit);
            condition = self.out.module.binary(block, Binary::Or, condition, at);
        }
        if let Some((next, limit)) = self.counted_ahead(from, taken, not_taken) {
            let below = self.out.module.compare(block, Predicate::ULt, next, limit);
            condition = self.out.module.binary(block, Binary::And, condition, below);
            self.latch_next.insert(taken, next);
        } else if let Some((next, limit)) = self.counted_ahead(from, not_taken, taken) {
            let at = self.out.module.compare(block, Predicate::UGe, next, limit);
            condition = self.out.module.binary(block, Binary::Or, condition, at);
            self.latch_next.insert(not_taken, next);
        }
        let taken = self.edge(from, taken, taken_closes);
        let not_taken = self.edge(from, not_taken, not_taken_closes);
        self.out.module.branch(block, condition, taken, not_taken);
        Ok(())
    }

    /// Counts a round of the loop headed by `header` along an edge from the
    /// current block: the counter plus one, which the counter takes from
    /// this block, and the stage's limit; none for a loop without a
    /// counter.
    fn round(&mut self, header: usize) -> Option<(dxil::Value, dxil::Value)> {
        let counter = *self.counters.get(&header)?;
        let one = self.int(1);
        let next = self
            .out
            .module
            .binary(self.current, Binary::Add, counter, one);
        self.out.module.incoming(counter, next, self.current);
        let limit = self.switches.loop_limit.rounds(self.kind);
        Some((next, self.int(limit)))
    }

    /// The next round of the loop `latch` closes and the stage's limit,
    /// counted in the current block, where [`Attempt::folded_latch`] takes
    /// the branch from `from` to `latch` or `other`; the latch carries the
    /// count back to its header.
    fn counted_ahead(
        &mut self,
        from: usize,
        latch: usize,
        other: usize,
    ) -> Option<(dxil::Value, dxil::Value)> {
        let header = self.folded_latch(from, latch, other)?;
        let counter = *self.counters.get(&header)?;
        let one = self.int(1);
        let next = self
            .out
            .module
            .binary(self.current, Binary::Add, counter, one);
        let limit = self.switches.loop_limit.rounds(self.kind);
        Some((next, self.int(limit)))
    }

    /// The header of the loop `latch` closes, where with AMD's own driver
    /// `latch` only jumps back to a counted header, no reached block but
    /// `from` goes to it, and `from`'s other way, `other`, goes forward and
    /// out of the loop the latch closes: `from` then counts the round and a
    /// lane at the limit leaves by `other`, the loop keeping one way out.
    /// None where the program reports its events, which the abort block
    /// counts.
    fn folded_latch(&self, from: usize, latch: usize, other: usize) -> Option<usize> {
        if !self.host.takes(&self.switches, AmdForms::LOOP_EXIT)
            || self.host.layered
            || self.reports_events()
            || latch == from
            || self.place[other] <= self.place[from]
        {
            return None;
        }
        let LaneExit::Jump(header) = self.lanes.exits[latch] else {
            return None;
        };
        if header == latch
            || !self.counters.contains_key(&header)
            || self.place[header] > self.place[latch]
        {
            return None;
        }
        let reached = |block: usize| {
            self.ir.blocks[block]
                .predecessors
                .iter()
                .copied()
                .filter(|&source| self.reached(source))
                .collect::<Vec<_>>()
        };
        if reached(latch).iter().any(|&source| source != from) {
            return None;
        }
        let mut inside: FastSet<usize> = [header, latch].into_iter().collect();
        let mut waiting = vec![latch];
        while let Some(block) = waiting.pop() {
            for source in reached(block) {
                if inside.insert(source) {
                    waiting.push(source);
                }
            }
        }
        (!inside.contains(&other)).then_some(header)
    }

    /// Gives `to`'s counter, when it heads a loop, 0 from `from`.
    fn enter(&mut self, to: usize, from: Block) {
        if let Some(&counter) = self.counters.get(&to) {
            let zero = self.int(0);
            self.out.module.incoming(counter, zero, from);
        }
    }

    /// The block a branch from `from` goes to for `to`: `to`'s own along a
    /// loop's closing edge or when no other reached block goes to it;
    /// otherwise a block of the edge's own that goes on to it.
    fn edge(&mut self, from: usize, to: usize, closes: bool) -> Block {
        let target = self.made(to);
        if closes {
            return target;
        }
        let mut sources: Vec<usize> = self.ir.blocks[to]
            .predecessors
            .iter()
            .copied()
            .filter(|&source| self.reached(source))
            .collect();
        sources.sort_unstable();
        sources.dedup();
        if sources.len() < 2 {
            self.enter(to, self.current);
            return target;
        }
        let edge = self.out.module.block();
        self.out.module.jump(edge, target);
        self.enter(to, edge);
        self.edges.insert((from, to), edge);
        edge
    }

    /// The block a lane cut off at a loop's limit leaves by, made once: it
    /// returns, the lane reported where the program reports its events.
    fn abort(&mut self) -> Block {
        if let Some(abort) = self.abort {
            return abort;
        }
        let abort = self.out.module.block();
        if self.reports_events() {
            self.report_event(abort, CUT_OFF, None);
        }
        self.out.module.ret(abort);
        self.abort = Some(abort);
        abort
    }

    /// The block the edge from `from` to `to` arrives from: the edge's own
    /// block, else the block `from` ended in.
    pub(super) fn arrival(&self, from: usize, to: usize) -> Block {
        self.edges
            .get(&(from, to))
            .copied()
            .or(self.tails[from])
            .unwrap_or(self.out.entry)
    }

    /// The reached predecessors of `block`, each once, with the place of
    /// its first edge among the block's edges.
    pub(super) fn sources(&self, block: usize) -> Vec<(usize, usize)> {
        let predecessors = &self.ir.blocks[block].predecessors;
        predecessors
            .iter()
            .enumerate()
            .filter(|&(edge, from)| self.reached(*from) && !predecessors[..edge].contains(from))
            .map(|(edge, &from)| (edge, from))
            .collect()
    }

    /// Fills the joins: the lane-mask joins with the condition each edge
    /// brings, and the SCCs saying some lane of a mask is set that read SCC
    /// joins take, again until neither makes a lane-mask join or read join
    /// more; then the joins of register values. Every block is lowered by
    /// now, so none is the block being lowered, and a value made late goes
    /// in the block that wrote it.
    ///
    /// # Errors
    ///
    /// Refuses a lane-mask join whose conditions cannot be had, and asks
    /// for another attempt when a join read needs a value an edge cannot
    /// bring.
    pub(super) fn fill_joins(&mut self) -> Result<(), Failure> {
        self.site = Site {
            block: usize::MAX,
            op: 0,
        };
        let mut at = 0;
        loop {
            while let Some(&(value, phi)) = self.mask_joins.get(at) {
                self.fill_mask(value, phi)?;
                at += 1;
            }
            let before = (self.read_joins.len(), self.mask_joins.len());
            self.some_lanes_first();
            if (self.read_joins.len(), self.mask_joins.len()) == before {
                break;
            }
        }
        let read = self.read();
        for join in std::mem::take(&mut self.data_joins) {
            self.fill_data(join, &read)?;
        }
        Ok(())
    }

    /// Makes the SCCs saying some lane of a mask is set that the read SCC
    /// joins of a compute program take where every lane comes in by its
    /// wave's own way ([`Attempt::whole_join`]), or with bounded regions
    /// where no way in that brings one leaves a branch each lane takes its
    /// own way, each in the block that wrote it, so the lane booleans they
    /// need are made before any register join is filled; why one cannot be
    /// made is kept for its edge to report.
    fn some_lanes_first(&mut self) {
        if self.kind != Kind::Compute {
            return;
        }
        let ir = self.ir;
        let read = self.read();
        for join in self.data_joins.clone() {
            let phi = &ir.blocks[join.block].phis[join.index];
            if !join.bit
                || !read.contains(&phi.value)
                || !self.joins_some_lanes(join.block, &phi.arguments)
            {
                continue;
            }
            for (edge, _) in self.sources(join.block) {
                let argument = phi.arguments[edge];
                let pending = self.lanes.some_lane.contains_key(&argument)
                    && !matches!(self.known(argument), Some(Form::Bit(_)))
                    && !self.ballots.contains_key(&argument)
                    && !self.some_lane_refusals.contains_key(&argument);
                if pending && let Err(reason) = self.some_lane_of(argument) {
                    self.some_lane_refusals.insert(argument, reason);
                }
            }
        }
    }

    /// Fills the lane-mask join `value`'s phi `phi` with the condition the
    /// lane form gives each edge, made in the block the edge arrives from.
    /// A branch to the join both ways brings the taken edge's condition
    /// where the branch is taken and the other edge's elsewhere. An edge
    /// whose condition needs a stale descriptor dword, a register its path
    /// holds a descriptor in, brings false, as compiled code joins masks
    /// only with masks and the register is dead as one there.
    fn fill_mask(&mut self, value: Value, phi: dxil::Value) -> Result<(), Failure> {
        let (ir, lanes) = (self.ir, self.lanes);
        let Some(&Def::Phi { block, .. }) = self.defs.get(value.0 as usize) else {
            return Err(refused(0, UNTRACKED_JOIN));
        };
        let Some(incoming) = lanes.joins.get(&value) else {
            return Err(refused(0, UNTRACKED_JOIN));
        };
        let predecessors = &ir.blocks[block].predecessors;
        let condition = |attempt: &mut Self, edge: usize| {
            let node = incoming.get(edge).copied().ok_or(UNTRACKED_JOIN)?;
            attempt.lane(node)
        };
        for (edge, from) in self.sources(block) {
            self.current = self.arrival(from, block);
            let second = predecessors[edge + 1..]
                .iter()
                .position(|&other| other == from)
                .map(|offset| edge + 1 + offset);
            let made = match (second, lanes.exits[from]) {
                (Some(second), LaneExit::Branch { when, .. }) => {
                    condition(self, edge).and_then(|taken| {
                        let not_taken = condition(self, second)?;
                        let when = self.lane(when)?;
                        Ok(self.out.module.select(self.current, when, taken, not_taken))
                    })
                }
                _ => condition(self, edge),
            };
            let made = match made {
                Err(reason) if stale(reason) => self.out.module.bool(false),
                made => made.map_err(|reason| refused(0, reason))?,
            };
            self.out.module.incoming(phi, made, self.current);
        }
        Ok(())
    }

    /// The joins whose values must be had: those read, and with strict
    /// joins every join feeding one of them.
    fn read(&self) -> FastSet<Value> {
        let mut read = self.read_joins.clone();
        if !self.switches.strict_joins {
            return read;
        }
        let mut pending: Vec<Value> = read.iter().copied().collect();
        while let Some(value) = pending.pop() {
            let Some(&Def::Phi { block, index }) = self.defs.get(value.0 as usize) else {
                continue;
            };
            for &argument in &self.ir.blocks[block].phis[index].arguments {
                let fed = matches!(self.defs.get(argument.0 as usize), Some(Def::Phi { .. }));
                if fed && read.insert(argument) {
                    pending.push(argument);
                }
            }
        }
        read
    }

    /// Fills the register join `join` with the value each edge brings,
    /// `read` naming the joins whose values must be had. A read SCC join of
    /// a compute program taking an SCC saying some lane of a mask is set
    /// where a lane may come in otherwise than its wave
    /// ([`Attempt::parted_join`]) is missing.
    fn fill_data(&mut self, join: DataJoin, read: &FastSet<Value>) -> Result<(), Failure> {
        let ir = self.ir;
        let phi = &ir.blocks[join.block].phis[join.index];
        let numbers = !join.bit
            && !self.followed_mask(phi.value)
            && phi
                .arguments
                .iter()
                .any(|&argument| matches!(self.known(argument), Some(Form::Number(_))));
        let shape = Incoming {
            bit: join.bit,
            read: read.contains(&phi.value),
            numbers,
        };
        let compute = self.kind == Kind::Compute;
        if shape.read
            && compute
            && shape.numbers
            && join.places.is_none()
            && self.skipped_scalar(join.block, join.index)
        {
            if self.modes.last_resort {
                self.out.inexact.insert(SKIPPED_SCALAR);
            } else {
                let sources = self.sources(join.block);
                self.needs.extend(sources.iter().map(|&(_, from)| from));
                return Err(Failure::Retry {
                    join: phi.value,
                    reason: MASK_AS_DATA,
                });
            }
        }
        if shape.bit && shape.read && compute && self.parted_join(join.block, &phi.arguments) {
            return Err(Failure::Retry {
                join: phi.value,
                reason: MASK_AS_DATA,
            });
        }
        for (edge, from) in self.sources(join.block) {
            let brought =
                self.brought(phi.arguments[edge], shape)
                    .map_err(|reason| Failure::Retry {
                        join: phi.value,
                        reason,
                    })?;
            let arrival = self.arrival(from, join.block);
            self.out.module.incoming(join.phi, brought, arrival);
            if let Some(places) = join.places {
                let place = u32::try_from(self.place[from]).unwrap_or(u32::MAX);
                let place = self.int(place);
                self.out.module.incoming(places, place, arrival);
            }
        }
        Ok(())
    }

    /// The form of `value` made so far.
    fn known(&self, value: Value) -> Option<Form> {
        self.values.get(value.0 as usize).copied().flatten()
    }

    /// What an edge brings into a join shaped `shape` for its argument
    /// `value`: a value of the join's kind as it is; into a join of numbers
    /// a missing argument no program reads as a number as 0; into a join
    /// not read anything else as 0 or false; into a read SCC join of a
    /// compute program an SCC saying some lane of a mask is set as
    /// [`Attempt::some_lanes_first`] made it; and in the last resort, into a
    /// read join of the dwords of a compute program in waves of 32 whose
    /// host lanes are the console's, a lane mask's dword as its ballot word,
    /// made where the mask was written.
    ///
    /// # Errors
    ///
    /// For a join read, why the argument is missing or of the other kind.
    fn brought(&mut self, value: Value, shape: Incoming) -> Result<dxil::Value, &'static str> {
        let form = if shape.read {
            self.lookup(value)
        } else {
            self.known(value)
        };
        let unmade = matches!(form, Some(Form::Missing(_)) | None);
        match (form, shape.bit) {
            (Some(Form::Number(number)), false) => return Ok(number),
            (Some(Form::Bit(bit)), true) => return Ok(bit),
            _ if unmade && shape.numbers && self.dead(value, &mut FastSet::default()) => {
                return Ok(self.int(0));
            }
            _ if !shape.read => {
                return Ok(if shape.bit {
                    self.out.module.bool(false)
                } else {
                    self.int(0)
                });
            }
            _ => {}
        }
        let compute = self.kind == Kind::Compute;
        if unmade && !shape.bit && compute && self.followed_mask(value) {
            if self.modes.last_resort && self.console_lanes && !self.ir.wave64 {
                return self.ballot_of(value);
            }
            return Err(MASK_AS_DATA);
        }
        if shape.bit && compute && self.lanes.some_lane.contains_key(&value) {
            let refused = self
                .some_lane_refusals
                .get(&value)
                .copied()
                .unwrap_or(MASK_AS_DATA);
            return self.ballots.get(&value).copied().ok_or(refused);
        }
        Err(match form {
            Some(Form::Bit(_)) => SCC_WITH_SGPRS,
            Some(Form::Missing(reason)) => reason,
            Some(Form::Number(_)) | None => MISMATCHED,
        })
    }

    /// Whether, with the switch on, join `index` of block `block` is of an
    /// SGPR holding a number that a region skipped where no lane runs
    /// writes, its edges bringing values of more than one origin, a copy, a
    /// parked save, the same computation or a load of the same constant
    /// again bringing its original's ([`Origins`]): an edge comes from a
    /// block ending in `s_cbranch_execz` that takes it here, past the
    /// region, which a branch each lane takes its own way opens. The
    /// console's wave runs the region's scalar code once any lane is in
    /// `EXEC`, so every lane of the wave reads the region's value after the
    /// join, where a lane that skipped the region on its own would read the
    /// one from before it.
    fn skipped_scalar(&mut self, block: usize, index: usize) -> bool {
        if !self.switches.skipped_scalars {
            return false;
        }
        let ir = self.ir;
        let phi = &ir.blocks[block].phis[index];
        let dword_sgpr = phi.register.0 <= LAST_DWORD_SGPR;
        if !dword_sgpr || Origins::new(ir, &self.defs).one(&phi.arguments) {
            return false;
        }
        self.sources(block).iter().any(|&(_, from)| {
            let body = &ir.blocks[from];
            let skipping = body
                .ops
                .last()
                .is_some_and(|op| op.machine.name() == "s_cbranch_execz");
            let past = matches!(body.exit, Exit::Branch { taken, .. } if taken == block);
            skipping
                && past
                && self
                    .lane_regions()
                    .is_some_and(|regions| regions.branches_at(from))
        })
    }

    /// Whether the console wave takes join `index` of block `block` as a
    /// whole: a dword join of numbers of a compute program in waves of 32
    /// lanes whose host wave holds the console wave whole ([`NARROW_WAVE`]),
    /// no edge bringing it back from later in the program, of a scalar a
    /// skipped region writes ([`Attempt::skipped_scalar`]), that something
    /// reads. Its value is then the one the lane that came the wave's way
    /// brings ([`Attempt::wave_way`]), with no branch taken by the whole
    /// wave.
    pub(super) fn wave_join(&mut self, block: usize, index: usize) -> bool {
        let ir = self.ir;
        let phi = &ir.blocks[block].phis[index];
        let held = self.console_lanes || self.host.widest_wave == NARROW_WAVE;
        let whole_wave = self.kind == Kind::Compute && !ir.wave64 && self.halves.is_none() && held;
        if !whole_wave || self.followed_mask(phi.value) {
            return false;
        }
        let place = self.place[block];
        let forward = self
            .sources(block)
            .iter()
            .all(|&(_, from)| self.place[from] < place);
        let numbers = phi
            .arguments
            .iter()
            .any(|&argument| matches!(self.known(argument), Some(Form::Number(_))));
        forward && numbers && self.skipped_scalar(block, index) && self.read_somewhere(phi.value)
    }

    /// Whether an instruction reads `value`, or the value of a join it
    /// feeds, through joins.
    fn read_somewhere(&self, value: Value) -> bool {
        let ir = self.ir;
        let mut seen = FastSet::default();
        let mut pending = vec![value];
        while let Some(at) = pending.pop() {
            if !seen.insert(at) {
                continue;
            }
            for body in &ir.blocks {
                let reads = |op: &Op| op.reads.iter().any(|&(_, read)| read == at);
                if body.ops.iter().any(reads) {
                    return true;
                }
                let joined = body.phis.iter().filter(|phi| phi.arguments.contains(&at));
                pending.extend(joined.map(|phi| phi.value));
            }
        }
        false
    }

    /// The phi of the place each edge of the join `made` comes from, to
    /// fill with the join, and the value of the join the console wave
    /// reads: the one the edge the wave came by brings, read from a lane
    /// that came by it. The wave runs the blocks a lane does in program
    /// order, a region once any lane enters it, so it comes in by the edge
    /// of the latest block any lane came from, in reverse postorder; the
    /// first lane that came by it brings what the wave's scalar code made.
    pub(super) fn wave_way(&mut self, made: dxil::Value) -> (dxil::Value, dxil::Value) {
        let places = self.out.module.phi(self.current, self.out.types.int);
        let latest = self.wave_latest(places);
        let came = self.compare(Predicate::Eq, places, latest);
        let lanes = self.ballot(came);
        let lane = self.unary(Operation::FirstbitLo, lanes);
        (places, self.read_at(made, lane))
    }

    /// The largest of the unsigned dword `value` over the lanes of the
    /// wave running, in the current block.
    fn wave_latest(&mut self, value: dxil::Value) -> dxil::Value {
        let types = self.out.types;
        let function = self.out.module.operation(
            Operation::WaveActiveOp,
            types.int,
            types.int,
            &[types.int, types.byte, types.byte],
        );
        let largest = self.out.module.i8(3);
        let unsigned = self.out.module.i8(1);
        self.out.module.call_operation(
            self.current,
            function,
            Operation::WaveActiveOp,
            &[value, largest, unsigned],
        )
    }

    /// Whether the SCC join of block `block`, whose arguments by edge are
    /// `arguments`, takes an SCC saying some lane of a mask is set where a
    /// lane may come by an edge its console wave did not take, or carry the
    /// SCC of another round: unless [`Attempt::whole_join`] holds, or, with
    /// bounded regions, no edge bringing such an SCC leaves a branch each
    /// lane takes its own way, named inexact. If so, every block coming
    /// into the join goes in the needs list, for the driver to take the
    /// branches around them by the whole wave.
    fn parted_join(&mut self, block: usize, arguments: &[Value]) -> bool {
        let sources = self.sources(block);
        let some_lane = sources
            .iter()
            .any(|&(edge, _)| self.lanes.some_lane.contains_key(&arguments[edge]));
        if !some_lane || self.whole_join(block, arguments) {
            return false;
        }
        if self.modes.bounded && !self.some_lane_parted(block, arguments) {
            self.out.inexact.insert(PARTED_SCC);
            return false;
        }
        self.needs.extend(sources.iter().map(|&(_, from)| from));
        true
    }

    /// Whether the SCC join of block `block`, whose arguments by edge are
    /// `arguments`, takes the SCCs saying some lane of a mask is set that
    /// its edges bring: where [`Attempt::whole_join`] holds, or with bounded
    /// regions where no edge bringing one leaves a branch each lane takes
    /// its own way.
    fn joins_some_lanes(&self, block: usize, arguments: &[Value]) -> bool {
        self.whole_join(block, arguments)
            || (self.modes.bounded && !self.some_lane_parted(block, arguments))
    }

    /// Whether an edge into the SCC join of block `block`, whose arguments
    /// by edge are `arguments`, that brings an SCC saying some lane of a
    /// mask is set leaves a block ending in a branch each lane takes its own
    /// way; so too where a block leaves by an address in registers.
    fn some_lane_parted(&self, block: usize, arguments: &[Value]) -> bool {
        let Some(regions) = self.lane_regions() else {
            return true;
        };
        self.sources(block).into_iter().any(|(edge, from)| {
            self.lanes.some_lane.contains_key(&arguments[edge]) && regions.branches_at(from)
        })
    }

    /// Whether every lane of the console wave comes into the SCC join of
    /// block `block`, whose arguments by edge are `arguments`, by its wave's
    /// own way: the join, every block coming into it and the block writing
    /// each of its SCCs saying some lane of a mask is set run by every lane,
    /// and no block coming in ending in a branch each lane takes its own
    /// way, as the regions of those branches say; never where a block
    /// leaves by an address in registers.
    fn whole_join(&self, block: usize, arguments: &[Value]) -> bool {
        let Some(regions) = self.lane_regions() else {
            return false;
        };
        regions.every_lane(block)
            && self.sources(block).into_iter().all(|(edge, from)| {
                let argument = arguments[edge];
                regions.every_lane(from)
                    && !regions.branches_at(from)
                    && (!self.lanes.some_lane.contains_key(&argument)
                        || regions.every_lane(self.writer(argument)))
            })
    }

    /// The block that wrote `value`: its instruction's, its join's, or the
    /// entry block for an input.
    fn writer(&self, value: Value) -> usize {
        match self.defs.get(value.0 as usize) {
            Some(&Def::Op { site, .. }) => site.block,
            Some(&Def::Phi { block, .. }) => block,
            _ => 0,
        }
    }

    /// Whether `value` is a dword of a lane mask the lane form follows.
    pub(super) fn followed_mask(&self, value: Value) -> bool {
        self.lanes.masks.contains_key(&value) || self.lanes.highs.contains_key(&value)
    }

    /// Whether no program reads `value` as a number: a stale descriptor
    /// dword, one loaded the host has no value for, as compiled code joins
    /// numbers only with numbers and the register is dead on its way; a
    /// lane mask's dword outside a compute program, where masks are never
    /// numbers, unless an instruction reading masks as the host wave's
    /// ballot takes it, through joins or not; or
    /// a join of only such values over the edges reached, a join met again
    /// on the way counting as one. `seen` holds the joins on the way.
    fn dead(&self, value: Value, seen: &mut FastSet<Value>) -> bool {
        if !seen.insert(value) || self.stale.contains(&value) {
            return true;
        }
        if self.followed_mask(value)
            && self.kind != Kind::Compute
            && !self.host_mask_reads.contains(&value)
        {
            return true;
        }
        let Some(&Def::Phi { block, index }) = self.defs.get(value.0 as usize) else {
            return false;
        };
        let arguments = &self.ir.blocks[block].phis[index].arguments;
        self.sources(block)
            .into_iter()
            .all(|(edge, _)| self.dead(arguments[edge], seen))
    }
}

/// What a register join is, for what its edges may bring.
#[derive(Debug, Clone, Copy)]
struct Incoming {
    /// Whether it joins SCC bits rather than dwords.
    bit: bool,
    /// Whether its value must be had.
    read: bool,
    /// Whether it joins numbers: dwords, not of a lane mask, one of them a
    /// number already.
    numbers: bool,
}
