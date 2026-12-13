//! No-lane marks in the lowering. Behind a branch a stripped form left out
//! as a mark ([`crate::front::marks`]), a console wave with no lane left at
//! the branch must do nothing the console does not: the console takes the
//! branch and runs none of the region behind it, while here every lane goes
//! on, so that the group's barriers in the region are reached by all of its
//! threads. At an early-out such a wave ends, where every lane of its host
//! wave stands at the branch together. Else it walks the region inert: its
//! memory loads are skipped, its writes and stores are held off lane by
//! lane, and its loops are left at their next test by their ways. Its
//! scalars are then not the console's, which nothing sees: no instruction
//! of the region runs a lane that was out of EXEC at the branch, and none
//! after it reads a scalar the region wrote.
//!
//! The host wave answers whether a lane is left by a ballot of its lanes
//! where the region holds no meeting of the group. Where it holds one, each
//! host wave puts its ballot in its dword of shared memory, the group
//! meets, every thread reads the dwords back, and the group meets again
//! before they are written anew: each console wave its own two where it
//! ends at the branch, or where every meeting of the region lies on every
//! way through it and in none of its loops, so that a wave walking the
//! region inert meets as often as one that is not; elsewhere every thread
//! reads all of them, and a console wave with no lane left walks the region
//! as any other while another wave of its group has one. A branch nested
//! in the region of another is gone where its own answer says so or the
//! outer one's did.

use std::collections::BTreeSet;

use super::attempt::{Attempt, Failure, Form, refused};
use super::halves::reserve;
use crate::dxil::container::Kind;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Block, Cast, Predicate};
use crate::emit::program::Program as Builder;
use crate::front::ir::{Op, Program, Value};
use crate::front::marks::{Left, Way, left, ways};
use crate::hash::FastMap;
use crate::native::StageIo;

/// Why a mark lowered after a block of its region is refused.
const AFTER_REGION: &str = "a branch left out that is lowered after its region";

/// Why a mark the lane form has no lanes for is refused.
const NO_LANES: &str = "a branch left out without its lane mask";

/// Why a mark the group answers before a meeting where not every lane
/// runs is refused.
const BEFORE_MEETING: &str = "a branch left out before a meeting where not every lane runs";

/// Why a mark whose region wakes lanes is refused.
const WAKES: &str = "a branch left out whose region wakes lanes it had masked";

/// Why a meeting inside a run of skipped loads is refused.
const MEETING_IN_LOAD: &str = "a meeting inside a load that a wave with no lane left skips";

/// Why a loop a lane outside its masks cannot leave is refused.
const AGAINST: &str = "a loop a lane outside its masks cannot leave by them";

/// Why a mark the group answers where each console wave's halves meet on
/// their own is refused.
const PAIRS_ANSWER: &str = "a branch left out the group answers where console waves meet apart";

/// Why a mark is refused while the skips are kept: a console wave with no
/// lane left at it would go round the loops of its region by their own
/// tests, as its group answers together and another console wave of the
/// group has a lane.
const WALKS_LOOPS: &str =
    "a branch left out whose loops a wave with no lane left walks with its group";

/// The lanes of a host wave, a step of the group's dwords.
const HOST: u32 = 32;

/// The lanes of a console wave.
const CONSOLE: u32 = 64;

/// What the retries of a lowering have learnt of a program's marks, by
/// their blocks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Marked {
    /// The marks the group answers, as their regions hold meetings.
    pub(super) ask: BTreeSet<usize>,
    /// The marks whose lanes leave the region's loops with their wave, as
    /// a lane leaving alone might miss a meeting.
    pub(super) together: BTreeSet<usize>,
    /// The marks the group answers that each console wave answers for
    /// itself.
    pub(super) wavewise: BTreeSet<usize>,
}

impl Marked {
    /// Takes in `more`; whether anything was new.
    pub(super) fn learn(&mut self, more: Self) -> bool {
        let before = (self.ask.len(), self.together.len(), self.wavewise.len());
        self.ask.extend(more.ask);
        self.together.extend(more.together);
        self.wavewise.extend(more.wavewise);
        before != (self.ask.len(), self.together.len(), self.wavewise.len())
    }
}

/// The marks of a program and what the lowering made of them.
#[derive(Debug, Default)]
pub(super) struct Marks {
    /// The branches the stripped form left out.
    left: Vec<Left>,
    /// Per block, the innermost mark whose region holds it.
    inner: Vec<Option<usize>>,
    /// Per block, the way out of its loop for a lane with no part in it.
    ways: Vec<Option<Way>>,
    /// What the retries have learnt.
    pub(super) marked: Marked,
    /// What each mark answered, by its index.
    answers: FastMap<usize, Gone>,
    /// The first of the dwords of shared memory the group answers through,
    /// one a host wave.
    pub(super) slot: Option<u32>,
    /// This host wave's dword, once made.
    own: Option<dxil::Value>,
    /// The run of skipped loads open in the current block.
    span: Option<Span>,
    /// The blocks where the group met.
    met: BTreeSet<usize>,
    /// The meetings made so far in the blocks being lowered.
    meetings: usize,
    /// Whether an answer is being made, whose meetings stand before the
    /// region.
    answering: bool,
    /// A guard with "the lane stays", by block and guard.
    live_guards: FastMap<(Block, dxil::Value), dxil::Value>,
}

impl Marks {
    /// The marks of a program yet to be found, the group answering through
    /// the shared dwords from `slot` where there are any.
    pub(super) fn new(slot: Option<u32>) -> Self {
        Self {
            slot,
            ..Self::default()
        }
    }
}

/// The first of the shared dwords the group answers through at the marks
/// of `ir`, one a host wave of its `threads`, reserved in `out`; none for a
/// program without marks or of one host wave.
///
/// # Errors
///
/// Refuses dwords past what the host gives a group.
pub(super) fn reserve_answers(
    out: &mut Builder,
    ir: &Program,
    threads: u32,
) -> Result<Option<u32>, &'static str> {
    if threads <= HOST || left(ir).is_empty() {
        return Ok(None);
    }
    reserve(out, threads.div_ceil(HOST)).map(Some)
}

/// What a thread knows behind a mark.
#[derive(Debug, Clone, Copy)]
pub(super) struct Gone {
    /// No lane of the wave, or of every wave of the group, was in EXEC at
    /// the branch.
    none: dxil::Value,
    /// Some lane was.
    live: dxil::Value,
    /// This lane was not in EXEC at the branch, or at one around it.
    leaves: dxil::Value,
    /// This lane was.
    stays: dxil::Value,
    /// The branch is an early-out and a wave with no lane left ended
    /// there: behind it no wave is gone.
    ended: bool,
}

/// A run of memory loads behind a mark, lowered into a block of its own a
/// wave with no lane left does not enter.
#[derive(Debug)]
struct Span {
    /// The block that branches around the loads.
    head: Block,
    /// Where both ways join.
    join: Block,
    /// What the loads wrote, with what a wave that skipped them holds
    /// instead: a VGPR's old value, zero for a scalar.
    written: Vec<(Value, dxil::Value)>,
}

impl Attempt<'_> {
    /// Finds the program's marks, the innermost around each block being
    /// the one lowered last, as every region lies behind its branch, and
    /// the ways out of their loops.
    pub(super) fn find_marks(&mut self) {
        let ir = self.ir;
        let found = left(ir);
        if found.is_empty() {
            return;
        }
        let count = ir.blocks.len();
        let mut inner: Vec<Option<usize>> = vec![None; count];
        for (index, site) in found.iter().enumerate() {
            if !self.reached(site.block) {
                continue;
            }
            for block in (0..count).filter(|&block| site.region[block]) {
                let later = inner[block]
                    .is_none_or(|known| self.place[found[known].block] < self.place[site.block]);
                if later {
                    inner[block] = Some(index);
                }
            }
        }
        self.marks.inner = inner;
        self.marks.ways = ways(ir);
        self.marks.left = found;
    }

    /// The threads of the program's group.
    fn group_threads(&self) -> u32 {
        match &self.native.io {
            StageIo::Compute(dispatch) => {
                dispatch.threads.iter().map(|&count| count.max(1)).product()
            }
            _ => 1,
        }
    }

    /// Records a meeting of the group in `block` where it is the block
    /// being lowered: a meeting of the region it lies in. The entry
    /// block's do not count, nor do an answer's, which the answer records
    /// at its mark's block, before the mark's region and inside any region
    /// around it.
    pub(super) fn met(&mut self, block: Block) {
        if self.marks.answering || block != self.current || block == self.out.entry {
            return;
        }
        self.marks.meetings += 1;
        self.marks.met.insert(self.site.block);
    }

    /// Whether `block` lies in the region of a mark, where lanes that left
    /// before it skip what it writes.
    pub(super) fn behind_mark(&self, block: usize) -> bool {
        self.marks.inner.get(block).copied().flatten().is_some()
    }

    /// Whether this thread's wave is gone in `block`, and its lane; none
    /// where no mark lies before it.
    ///
    /// # Errors
    ///
    /// Returns why a mark around `block` cannot be answered.
    pub(super) fn gone(&mut self, block: usize) -> Result<Option<Gone>, &'static str> {
        let Some(index) = self.marks.inner.get(block).copied().flatten() else {
            return Ok(None);
        };
        self.answer_of_mark(index).map(Some)
    }

    /// What the mark of index `index` answers, made at the end of its
    /// block the first time.
    ///
    /// # Errors
    ///
    /// As [`Attempt::mark_answer`].
    fn answer_of_mark(&mut self, index: usize) -> Result<Gone, &'static str> {
        if let Some(&answer) = self.marks.answers.get(&index) {
            return Ok(answer);
        }
        let site = self.marks.left[index].block;
        let around = self.gone(site)?;
        let at = self.tails[site].ok_or(AFTER_REGION)?;
        let current = self.current;
        self.current = at;
        self.marks.answering = true;
        let answer = self.mark_answer(index, around);
        self.marks.answering = false;
        self.current = current;
        let answer = answer?;
        self.marks.answers.insert(index, answer);
        Ok(answer)
    }

    /// The answer of the mark of index `index`, `around` the answer of the
    /// mark whose region holds its block, made in the current block, the
    /// mark's last: the lanes in EXEC at the branch and the host wave's
    /// ballot of them, or the group's through shared memory where its
    /// region holds a meeting; at an early-out every lane of the host wave
    /// stands at, a wave with none left ends there.
    ///
    /// # Errors
    ///
    /// Refuses a mark the lane form has no lanes for, whose region wakes
    /// lanes, or whose group answer stands where not every lane runs.
    fn mark_answer(&mut self, index: usize, around: Option<Gone>) -> Result<Gone, &'static str> {
        let site = self.marks.left[index].block;
        let mark = *self.lanes.marks.get(&site).ok_or(NO_LANES)?;
        if mark.wakes {
            return Err(WAKES);
        }
        let at = self.current;
        let in_exec = self.lane(mark.exec)?;
        let mut leaves = self.not(in_exec);
        if let Some(around) = around {
            leaves = self.binary(Binary::Or, leaves, around.leaves);
        }
        let stays = self.not(leaves);
        let mut some = self.wave_bit(Operation::WaveAnyTrue, stays);
        let whole = self.every_lane(site);
        let next = self.out.module.jump_target(at);
        let ends =
            self.marks.left[index].ends && whole && self.kind != Kind::Pixel && next.is_some();
        if self.marks.marked.ask.contains(&site)
            && let Some(slot) = self.marks.slot
        {
            if !whole {
                return Err(self.need(site, BEFORE_MEETING));
            }
            if self.modes.pairs {
                return Err(PAIRS_ANSWER);
            }
            let group = self.group_threads();
            let console = group > CONSOLE
                && group.is_multiple_of(CONSOLE)
                && (ends || self.marks.marked.wavewise.contains(&site));
            some = self.group_answer(slot, some, console);
            self.marks.met.insert(site);
        }
        let mut gone = self.not(some);
        if let Some(around) = around
            && !around.ended
        {
            gone = self.binary(Binary::Or, gone, around.none);
        }
        let live = self.not(gone);
        if ends && let Some(next) = next {
            let end = self.out.module.block();
            self.out.module.ret(end);
            self.out.module.branch(at, gone, end, next);
            let never = self.out.module.bool(false);
            let always = self.out.module.bool(true);
            return Ok(Gone {
                none: never,
                live: always,
                leaves,
                stays,
                ended: true,
            });
        }
        Ok(Gone {
            none: gone,
            live,
            leaves,
            stays,
            ended: false,
        })
    }

    /// Whether some lane of the group is left, by `some`, this host wave's
    /// ballot, put in its dword of shared memory from `slot`: the group
    /// meets, every thread reads back its console wave's two dwords where
    /// `console`, else every host wave's, and the group meets again before
    /// the dwords are written anew.
    fn group_answer(&mut self, slot: u32, some: dxil::Value, console: bool) -> dxil::Value {
        let own = self.own_dword(slot);
        let shared = self.out.shared();
        let zero = self.int(0);
        let int = self.out.types.int;
        let mine = self.out.module.cast(self.current, Cast::ZExt, some, int);
        let pointer = self.out.module.element(self.current, shared, &[zero, own]);
        self.out.module.store(self.current, pointer, mine);
        let mode = self.meeting_mode();
        self.barrier_in(self.current, mode);
        let words: Vec<dxil::Value> = if console {
            let first = self.int(slot);
            let wave = self.binary(Binary::Sub, own, first);
            let one = self.int(1);
            let partner = self.binary(Binary::Xor, wave, one);
            vec![own, self.binary(Binary::Add, first, partner)]
        } else {
            (0..self.group_threads().div_ceil(HOST))
                .map(|wave| self.int(slot + wave))
                .collect()
        };
        let mut all = zero;
        for word in words {
            let pointer = self.out.module.element(self.current, shared, &[zero, word]);
            let value = self.out.module.load(self.current, pointer, false);
            all = self.binary(Binary::Or, all, value);
        }
        self.barrier_in(self.current, mode);
        self.compare(Predicate::Ne, all, zero)
    }

    /// This host wave's dword of the group's answers from `slot`, made once
    /// in the entry block: the first plus the host wave's number in its
    /// group, its console thread over 32.
    fn own_dword(&mut self, slot: u32) -> dxil::Value {
        if let Some(own) = self.marks.own {
            return own;
        }
        let current = self.current;
        self.current = self.out.entry;
        let thread = self.console_number();
        let five = self.int(5);
        let wave = self.binary(Binary::LShr, thread, five);
        let first = self.int(slot);
        let own = self.binary(Binary::Add, first, wave);
        self.current = current;
        self.marks.own = Some(own);
        own
    }

    /// `guard`, the guard of an instruction of `block`, with "the lane was
    /// in EXEC at the marks around it": behind a mark a lane that was not
    /// writes and stores nothing, whatever its guard says, as no
    /// instruction of the region runs such a lane on the console and here
    /// it may have come by a way its guard does not describe.
    ///
    /// # Errors
    ///
    /// As [`Attempt::gone`].
    pub(super) fn guard_behind_marks(
        &mut self,
        block: usize,
        guard: Option<dxil::Value>,
    ) -> Result<Option<dxil::Value>, &'static str> {
        let Some(gone) = self.gone(block)? else {
            return Ok(guard);
        };
        let Some(guard) = guard else {
            return Ok(Some(gone.stays));
        };
        let key = (self.current, guard);
        if let Some(&both) = self.marks.live_guards.get(&key) {
            return Ok(Some(both));
        }
        let both = self.binary(Binary::And, guard, gone.stays);
        self.marks.live_guards.insert(key, both);
        Ok(Some(both))
    }

    /// Whether `op` is a memory load a wave with no lane left skips behind
    /// a mark, and where it is, "the wave is not gone": a scalar, buffer or
    /// image load, a global load or an LDS read, with no effect, in the
    /// region of a mark that did not end the wave.
    ///
    /// # Errors
    ///
    /// As [`Attempt::gone`].
    pub(super) fn skipped_load(&mut self, op: &Op) -> Result<Option<dxil::Value>, &'static str> {
        if self.marks.left.is_empty() || super::attempt::has_effect(op) {
            return Ok(None);
        }
        let name = op.machine.name();
        let load = match op.machine.encoding {
            crate::isa::Encoding::Smem
            | crate::isa::Encoding::Mubuf
            | crate::isa::Encoding::Mtbuf
            | crate::isa::Encoding::Mimg => !name.starts_with("image_bvh"),
            crate::isa::Encoding::Global => name.starts_with("global_load_"),
            crate::isa::Encoding::Ds => name.starts_with("ds_read"),
            _ => false,
        };
        if !load {
            return Ok(None);
        }
        Ok(self
            .gone(self.site.block)?
            .filter(|gone| !gone.ended)
            .map(|gone| gone.live))
    }

    /// Lowers the load `op` by `lower` inside the run of skipped loads,
    /// opened in the current block where none is: a wave with no lane left
    /// holds, in each register the load writes, what it held before, a
    /// VGPR's old value or zero for a scalar.
    ///
    /// # Errors
    ///
    /// Returns what `lower` returns, or refuses a meeting inside the load.
    pub(super) fn spanned(
        &mut self,
        op: &Op,
        live: dxil::Value,
        lower: impl FnOnce(&mut Self) -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        self.open_span(live);
        let kept: Vec<(Value, Option<dxil::Value>)> = op
            .writes
            .iter()
            .map(|&(register, new)| {
                let old = if register.is_vector() {
                    op.read(register).and_then(|old| self.span_kept(old))
                } else {
                    None
                };
                (new, old)
            })
            .collect();
        let meetings = self.marks.meetings;
        let lowered = lower(self);
        if self.marks.meetings != meetings {
            return Err(MEETING_IN_LOAD);
        }
        for (new, old) in kept {
            let other = match self.values.get(new.0 as usize).copied().flatten() {
                Some(Form::Bit(_)) => self.out.module.bool(false),
                Some(Form::Number(_)) => old.unwrap_or_else(|| self.int(0)),
                _ => continue,
            };
            if let Some(span) = self.marks.span.as_mut() {
                span.written.push((new, other));
            }
        }
        lowered
    }

    /// What a wave that skips the open run's loads holds in the value
    /// `old`: what such a wave holds for an earlier load of the run that
    /// wrote it, else its value before the run.
    fn span_kept(&self, old: Value) -> Option<dxil::Value> {
        let earlier = self
            .marks
            .span
            .as_ref()
            .and_then(|span| span.written.iter().find(|&&(value, _)| value == old))
            .map(|&(_, other)| other);
        earlier.or_else(
            || match self.values.get(old.0 as usize).copied().flatten() {
                Some(Form::Number(value)) => Some(value),
                _ => None,
            },
        )
    }

    /// Opens a run of skipped loads at the current block unless one is
    /// open, entered where `live`, "the wave is not gone", holds.
    fn open_span(&mut self, live: dxil::Value) {
        if self.marks.span.is_some() {
            return;
        }
        let inside = self.out.module.block();
        let join = self.out.module.block();
        self.out.module.branch(self.current, live, inside, join);
        self.marks.span = Some(Span {
            head: self.current,
            join,
            written: Vec::new(),
        });
        self.current = inside;
    }

    /// Ends the open run of skipped loads, if any: what its loads wrote is
    /// from here on what they loaded, or what a wave that skipped them
    /// holds.
    pub(super) fn close_span(&mut self) {
        let Some(span) = self.marks.span.take() else {
            return;
        };
        let tail = self.current;
        self.out.module.jump(tail, span.join);
        self.current = span.join;
        for (value, other) in span.written {
            let (inside, bit) = match self.values.get(value.0 as usize).copied().flatten() {
                Some(Form::Number(inside)) => (inside, false),
                Some(Form::Bit(inside)) => (inside, true),
                _ => continue,
            };
            let ty = self.out.module.type_of(inside);
            let other = if self.out.module.type_of(other) == ty {
                other
            } else {
                self.out.module.cast(span.head, Cast::Bitcast, other, ty)
            };
            let joined = self.out.module.phi(span.join, ty);
            self.out.module.incoming(joined, inside, tail);
            self.out.module.incoming(joined, other, span.head);
            self.set(
                value,
                if bit {
                    Form::Bit(joined)
                } else {
                    Form::Number(joined)
                },
            );
            self.unchosen.remove(&value);
        }
    }

    /// `condition`, the lowered test of `from`'s branch, holding where the
    /// lane goes to `taken`, with a wave with no lane left at a mark around
    /// the branch's loop sent out of the loop by its way, whatever the
    /// branch tests: only in the loops of the region. Where no one can
    /// tell, each lane that was out of EXEC at the branch goes that way on
    /// its own.
    ///
    /// # Errors
    ///
    /// Refuses a way against the lane's own mask bit that is not taken
    /// alone at an early-out; while the skips are kept, a way a wave with
    /// no lane left would not take, as the whole group answers for it; and
    /// what [`Attempt::gone`] refuses.
    pub(super) fn way_out(
        &mut self,
        from: usize,
        condition: dxil::Value,
        taken: usize,
    ) -> Result<dxil::Value, &'static str> {
        let Some(way) = self.marks.ways.get(from).copied().flatten() else {
            return Ok(condition);
        };
        let site = (0..self.marks.left.len())
            .filter(|&index| {
                let left = &self.marks.left[index];
                left.region[from] && left.region[way.header] && self.reached(left.block)
            })
            .max_by_key(|&index| self.place[self.marks.left[index].block]);
        let Some(index) = site else {
            return Ok(condition);
        };
        let gone = self.answer_of_mark(index)?;
        let alone = self.alone(index);
        if gone.ended && !alone {
            return Ok(condition);
        }
        if self.modes.skips_kept && !alone && self.answered_by_group(index) {
            return Err(WALKS_LOOPS);
        }
        if way.against && !(alone && self.marks.left[index].ends) {
            return Err(AGAINST);
        }
        let out = if alone { gone.leaves } else { gone.none };
        Ok(if way.to == taken {
            self.binary(Binary::Or, condition, out)
        } else {
            let stay = self.not(out);
            self.binary(Binary::And, condition, stay)
        })
    }

    /// Whether the mark of index `index` is answered for every console wave
    /// of a group of several together: its region holds a meeting and its
    /// console waves do not each answer for themselves.
    fn answered_by_group(&self, index: usize) -> bool {
        let site = self.marks.left[index].block;
        self.group_threads() > CONSOLE
            && self.marks.marked.ask.contains(&site)
            && !self.marks.marked.wavewise.contains(&site)
    }

    /// Whether a lane that was out of EXEC at the mark of index `index`
    /// takes the ways out of the region's loops on its own rather than with
    /// its wave: where the program reads no other lane, so no ballot or
    /// lane read could count it in, and the retries did not find a meeting
    /// it could miss.
    fn alone(&self, index: usize) -> bool {
        !self.console_lanes
            && !self
                .marks
                .marked
                .together
                .contains(&self.marks.left[index].block)
    }

    /// Whether every meeting in the region of the mark of index `index`,
    /// those made and those the marks of `more` will make where they stand,
    /// lies on every way through the region and in none of its loops.
    fn steady(&self, index: usize, more: &[usize]) -> bool {
        let ir = self.ir;
        let count = ir.blocks.len();
        let site = &self.marks.left[index];
        let Some(first) = ir.blocks[site.block].exit.successors().next() else {
            return false;
        };
        self.marks
            .met
            .iter()
            .chain(more)
            .copied()
            .filter(|&meeting| site.region[meeting])
            .all(|meeting| {
                let mut seen = vec![false; count];
                let mut waiting: Vec<usize> = ir.blocks[meeting].exit.successors().collect();
                while let Some(at) = waiting.pop() {
                    if at == meeting {
                        return false;
                    }
                    if seen[at] || !site.region[at] {
                        continue;
                    }
                    seen[at] = true;
                    waiting.extend(ir.blocks[at].exit.successors());
                }
                let mut seen = vec![false; count];
                let mut waiting = vec![first];
                while let Some(at) = waiting.pop() {
                    if at == meeting || seen[at] {
                        continue;
                    }
                    if !site.region[at] || ir.blocks[at].exit.successors().next().is_none() {
                        return false;
                    }
                    seen[at] = true;
                    waiting.extend(ir.blocks[at].exit.successors());
                }
                true
            })
    }

    /// After lowering, the marks that must be lowered again: those whose
    /// answer the host wave gave though their region holds a meeting of
    /// the group, to be the group's; those whose lanes left loops on their
    /// own past a meeting they might miss or reach more than once, to go
    /// with their wave; then those the group answers whose console waves
    /// may each answer for themselves, every meeting of the region lying on
    /// every way through it and in none of its loops.
    ///
    /// # Errors
    ///
    /// Refuses a mark whose region wakes lanes it had masked, and returns
    /// what the next attempt must take otherwise.
    pub(super) fn settle_marks(&self) -> Result<(), Failure> {
        let offset = |block: usize| {
            let body = &self.ir.blocks[block];
            body.ops.last().map_or(body.offset, |op| op.machine.offset)
        };
        for site in &self.marks.left {
            if self
                .lanes
                .marks
                .get(&site.block)
                .is_some_and(|mark| mark.wakes)
            {
                return Err(refused(offset(site.block), WAKES));
            }
        }
        let asked = &self.marks.marked.ask;
        let mut more: Vec<usize> = Vec::new();
        loop {
            let before = more.len();
            for (index, site) in self.marks.left.iter().enumerate() {
                if !self.marks.answers.contains_key(&index)
                    || asked.contains(&site.block)
                    || more.contains(&site.block)
                {
                    continue;
                }
                if self
                    .marks
                    .met
                    .iter()
                    .chain(&more)
                    .any(|&meeting| site.region[meeting])
                {
                    more.push(site.block);
                }
            }
            if more.len() == before {
                break;
            }
        }
        let held: BTreeSet<usize> = (0..self.marks.left.len())
            .filter(|&index| {
                self.marks.answers.contains_key(&index)
                    && self.alone(index)
                    && !self.steady(index, &more)
            })
            .map(|index| self.marks.left[index].block)
            .collect();
        if !more.is_empty() || !held.is_empty() {
            return Err(Failure::Marks(Marked {
                ask: more.into_iter().collect(),
                together: held,
                wavewise: BTreeSet::new(),
            }));
        }
        let group = self.group_threads();
        let wavewise: BTreeSet<usize> = (0..self.marks.left.len())
            .filter(|&index| {
                let site = self.marks.left[index].block;
                group > CONSOLE
                    && group.is_multiple_of(CONSOLE)
                    && self.marks.answers.contains_key(&index)
                    && asked.contains(&site)
                    && !self.marks.marked.wavewise.contains(&site)
                    && self.steady(index, &[])
            })
            .map(|index| self.marks.left[index].block)
            .collect();
        if wavewise.is_empty() {
            Ok(())
        } else {
            Err(Failure::Marks(Marked {
                wavewise,
                ..Marked::default()
            }))
        }
    }
}
