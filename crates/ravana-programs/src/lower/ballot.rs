//! Lane masks read as numbers. In a compute program whose host lanes are
//! the console's, a mask's dword read as a number is the ballot of its
//! lane boolean, and the SCC a mask operation sets is whether some lane's
//! bit is set, each made where the mask was written: every lane holding a
//! bit of it still runs there. A console wave of 64 lanes takes both
//! dwords of its ballot; one run as two host waves exchanges each half's
//! word where every lane runs the writing block, and a mask with bits for
//! lanes that do not run there is a number only where every lane does. In
//! a vertex or pixel program, whose host waves stand for the console's, a
//! mask is a number only to an instruction whose result means the same on
//! any wave size: a count, the first lane, the count below a lane, or an
//! equality; its dwords are the host wave's ballot's first two words. A
//! mesh program reads one only to ask whether a value is alike in the
//! wave: as its console wave's where every thread of the group runs the
//! reading block alike and the mask was written there, the halves
//! exchanging their words; elsewhere as its host wave's ballot, that form
//! named inexact, as each half of a console wave of 64 answers for its own
//! lanes and the paths the answers pick need not give a lane the same.
//! Masks are read as numbers nowhere else.

use super::attempt::Attempt;
use super::flow::MASK_AS_DATA;
use super::halves::Halves;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Block, Predicate};
use crate::front::ir::{Def, Op, Program, Value};
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::{EXEC, Field};
use crate::lanes::form::LaneForm;
use crate::native::Stage;

/// Why a mask whose lanes depend on its own number is refused.
const OWN_NUMBER: &str = "a lane mask that depends on its own number";

/// Why a mask with bits for lanes that do not run where it was written is
/// refused as a number where not every lane runs there.
pub(super) const ELSEWHERE: &str = "a lane mask holding lanes elsewhere read as data";

/// Why a mask the halves of a console wave would exchange where not every
/// lane runs is refused as a number.
pub(super) const DIVERGENT: &str = "a lane mask exchanged where not every lane runs";

/// Why a mask read as a number in local waves, other than by the
/// allocation idiom, is refused.
pub(super) const HALF_WAVE: &str = "a lane mask read as data in a half-wave";

/// What a mesh program's test of whether a value is alike in its console
/// wave of 64 takes where the halves cannot meet (spec 11 3.6.6): its host
/// wave's answer, the console wave's only where both halves give the same,
/// so a half may take a path the console wave does not.
pub(super) const MESH_ALIKE_TEST: &str = "a mesh program's test of whether a value is alike in the wave, each half of a console wave answering for its own lanes";

/// Why a mask whose halves meet on their own to exchange it, written in a
/// block lowered before, is refused: the meeting would start new blocks
/// inside one already closed. A mask an instruction of a later block reads
/// is exchanged at the end of its own block instead, while that is open.
const AFTER_BLOCK: &str =
    "a lane mask exchanged after its block, in a group of several console waves";

/// The instructions local waves read a mask as a number for, by name's
/// start, as the allocation idiom does: a count, the first lane and the
/// count below a lane.
const LOCAL_READS: [&str; 3] = ["s_bcnt1_i32_", "s_ff1_i32_", "v_mbcnt_"];

/// The lanes of a host wave that runs half of a console wave of 64.
const HALF_LANES: u32 = 32;

/// The low dword of EXEC.
const EXEC_LOW: Register = Register::scalar(EXEC as u16);

/// The high dword of EXEC.
const EXEC_HIGH: Register = Register::scalar(EXEC as u16 + 1);

/// The instructions a vertex or pixel program's host wave may read a mask
/// as a number for, by name or name's start: counts, the first lane, the
/// count below a lane and equalities, which mean the same on any wave size.
const HOST_WAVE_READS: [&str; 7] = [
    "s_bcnt1_i32_",
    "s_ff1_i32_",
    "v_mbcnt_",
    "s_cmp_eq_u32",
    "s_cmp_lg_u32",
    "s_cmp_eq_u64",
    "s_cmp_lg_u64",
];

/// Whether a program of `stage` may read a lane mask as the host wave's
/// ballot in instruction `name`.
pub(super) fn host_wave_read(stage: Stage, name: &str) -> bool {
    matches!(stage, Stage::Vs | Stage::Ps)
        && HOST_WAVE_READS.iter().any(|read| name.starts_with(read))
}

/// Whether `op` reads a lane mask `lanes` follows as a number: a scalar
/// operation that writes no mask, or a vector one other than a select or
/// a sum with a carry in, with a source holding a mask's dword, or reading
/// an SCC that says whether some lane of a mask is set. A vector
/// operation's own read of EXEC is not one.
pub(super) fn reads_mask_number(op: &Op, lanes: &LaneForm) -> bool {
    let name = op.machine.name();
    let scalar = matches!(
        op.machine.encoding,
        Encoding::Sop1 | Encoding::Sop2 | Encoding::Sopc | Encoding::Sopk
    );
    let vector = matches!(
        op.machine.encoding,
        Encoding::Vop1 | Encoding::Vop2 | Encoding::Vop3 | Encoding::Vop3p | Encoding::Vopc
    ) && name != "v_cndmask_b32"
        && !name.contains("_co_ci_");
    if !scalar && !vector {
        return false;
    }
    let mask = |value: Value| lanes.masks.contains_key(&value) || lanes.highs.contains_key(&value);
    if scalar
        && op
            .writes
            .iter()
            .any(|&(register, value)| register == EXEC_LOW || register == EXEC_HIGH || mask(value))
    {
        return false;
    }
    let sourced = op.fields.sources().any(|field| match field {
        Field::Scalar { code, dwords } => (0..u16::from(dwords)).any(|dword| {
            op.read(Register::scalar(u16::from(code) + dword))
                .is_some_and(mask)
        }),
        _ => false,
    });
    let scc = op
        .read(Register::SCC)
        .is_some_and(|value| lanes.some_lane.contains_key(&value));
    sourced || scc
}

impl Attempt<'_> {
    /// The number the lane mask dword `value` holds: the ballot of its
    /// lane boolean, made once where the mask was written; in a vertex or
    /// pixel program the host wave's ballot's word for the dword; in a mesh
    /// program's test of whether a value is alike in the wave, the console
    /// wave's word where its halves meet ([`Attempt::mesh_ballot_meets`]),
    /// else the host wave's, a console wave of 64's test named inexact.
    ///
    /// # Errors
    ///
    /// Refuses a mask of a program whose host lanes are not the console's,
    /// other than one an instruction of a vertex or pixel program reads as
    /// the host wave's, one the lane form does not follow, one written in
    /// a block not yet lowered or depending on its own number, and returns
    /// why its lane boolean cannot be had.
    pub(super) fn ballot_of(&mut self, value: Value) -> Result<dxil::Value, &'static str> {
        if !self.console_lanes {
            let op = self.ir.op(self.site);
            let mesh = self.native.stage == Stage::Ms && uniform_test(self.ir, &self.defs, op);
            if !host_wave_read(self.native.stage, op.machine.name()) && !mesh {
                return Err(MASK_AS_DATA);
            }
            if mesh && self.mesh_ballot_meets(value) {
                return self.mesh_console_ballot_of(value);
            }
            if mesh && self.ir.wave64 {
                self.out.inexact.insert(MESH_ALIKE_TEST);
            }
            return self.host_ballot_of(value);
        }
        if self.ir.wave64 {
            return self.console_ballot_of(value);
        }
        if let Some(&made) = self.ballots.get(&value) {
            return Ok(made);
        }
        let node = *self.lanes.masks.get(&value).ok_or(MASK_AS_DATA)?;
        let block = self.writing_block(value)?;
        let made = self.in_block(block, value, |attempt| {
            let bit = attempt.lane(node)?;
            Ok(attempt.ballot(bit))
        })?;
        self.ballots.insert(value, made);
        Ok(made)
    }

    /// The word of a console wave of 64 lanes' mask for its dword `value`:
    /// the low one for a low dword, the high one for a high one, both made
    /// once where the mask was written; a console wave run as two host waves
    /// exchanges its halves' first words, and in local waves each host
    /// wave's word goes to its half.
    ///
    /// # Errors
    ///
    /// Refuses a mask the lane form does not follow, one written in a block
    /// not yet lowered or depending on its own number; a mask with bits for
    /// lanes that do not run where it was written, unless every lane runs
    /// there and the halves exchange; one the halves would exchange where
    /// not every lane runs, its block needed; one read in local waves by
    /// other than a count, the first lane or the count below a lane, unless
    /// they take every mask per host wave; and returns why its lane boolean
    /// cannot be had.
    fn console_ballot_of(&mut self, value: Value) -> Result<dxil::Value, &'static str> {
        let (low, high) = match self.lanes.highs.get(&value) {
            Some(&low) => (low, true),
            None => (value, false),
        };
        let name = self.ir.op(self.site).machine.name();
        let local_read = LOCAL_READS.iter().any(|read| name.starts_with(read));
        if self.modes.local && self.halves.is_some() && !self.modes.local_any && !local_read {
            return Err(HALF_WAVE);
        }
        if let Some(words) = self.host_ballots.get(&low) {
            return Ok(words[usize::from(high)]);
        }
        let node = *self.lanes.masks.get(&low).ok_or(MASK_AS_DATA)?;
        let (written, block) = self.writing_place(low)?;
        let exchanging = !self.modes.local && self.halves.as_ref().is_some_and(Halves::exchanging);
        let block = if exchanging && self.meets_apart() {
            self.meeting_block(written, block)?
        } else {
            block
        };
        let every = written.is_none_or(|written| self.every_lane(written));
        let whole = exchanging && every;
        if !(self.lanes.active.contains(&low) || whole) {
            if let (true, Some(written)) = (exchanging, written) {
                self.needs.insert(written);
            }
            return Err(ELSEWHERE);
        }
        if exchanging && !every {
            return Err(self.need(written.unwrap_or_default(), DIVERGENT));
        }
        let halves = self.halves.is_some();
        let words = self.in_block(block, low, |attempt| {
            let bit = attempt.lane(node)?;
            let [first, second] = attempt.ballot_words(bit);
            Ok(if halves {
                attempt.exchange(first)
            } else {
                [first, second]
            })
        })?;
        self.host_ballots.insert(low, words);
        Ok(words[usize::from(high)])
    }

    /// The host wave's ballot's word for the lane mask dword `value`: the
    /// first for a low dword, the second for a high one, both made once
    /// where the mask was written.
    ///
    /// # Errors
    ///
    /// Refuses a mask the lane form does not follow, one written in a
    /// block not yet lowered or depending on its own number, and returns
    /// why its lane boolean cannot be had.
    fn host_ballot_of(&mut self, value: Value) -> Result<dxil::Value, &'static str> {
        let (low, high) = match self.lanes.highs.get(&value) {
            Some(&low) => (low, true),
            None => (value, false),
        };
        let words = if let Some(&words) = self.host_ballots.get(&low) {
            words
        } else {
            let node = *self.lanes.masks.get(&low).ok_or(MASK_AS_DATA)?;
            let block = self.writing_block(low)?;
            let words = self.in_block(block, low, |attempt| {
                let bit = attempt.lane(node)?;
                Ok(attempt.ballot_words(bit))
            })?;
            self.host_ballots.insert(low, words);
            words
        };
        if self.half_waves() && !high {
            return Ok(self.half_word(words));
        }
        Ok(words[usize::from(high)])
    }

    /// Whether the halves of a mesh program's console wave of 64 meet to
    /// exchange their words of the mask dword `value` read by the
    /// instruction being lowered: each is a host wave of 32 lanes, they
    /// have shared dwords to meet in, the mask was written in the reading
    /// block, and every thread of the group runs that block alike.
    fn mesh_ballot_meets(&self, value: Value) -> bool {
        let low = self.lanes.highs.get(&value).copied().unwrap_or(value);
        let here = matches!(self.defs.get(low.0 as usize), Some(&Def::Op { site, .. })
            if site.block == self.site.block);
        self.ir.wave64
            && self.host.widest_wave == HALF_LANES
            && self.mesh_pairs.is_some()
            && here
            && self.group_runs_alike(self.site.block)
    }

    /// The console wave's word for the mask dword `value` of a mesh program
    /// whose halves meet, as [`Attempt::mesh_ballot_meets`] says: each host
    /// wave's ballot word of the mask's lane boolean, exchanged at a meeting
    /// of the two on their own, the lower half's the low dword and the
    /// upper's the high, both made once where the mask was written.
    ///
    /// # Errors
    ///
    /// Refuses a mask the lane form does not follow, one depending on its
    /// own number, and returns why its lane boolean cannot be had.
    fn mesh_console_ballot_of(&mut self, value: Value) -> Result<dxil::Value, &'static str> {
        let (low, high) = match self.lanes.highs.get(&value) {
            Some(&low) => (low, true),
            None => (value, false),
        };
        if let Some(words) = self.host_ballots.get(&low) {
            return Ok(words[usize::from(high)]);
        }
        let node = *self.lanes.masks.get(&low).ok_or(MASK_AS_DATA)?;
        let block = self.writing_block(low)?;
        let words = self.in_block(block, low, |attempt| {
            let bit = attempt.lane(node)?;
            let [mine, _] = attempt.ballot_words(bit);
            attempt.mesh_halves(mine).ok_or(MASK_AS_DATA)
        })?;
        self.host_ballots.insert(low, words);
        Ok(words[usize::from(high)])
    }

    /// The bit an SCC `value` holds that says whether some lane of a mask
    /// is set: whether some lane's bit of the mask's lane boolean is,
    /// made once where the mask was written.
    ///
    /// # Errors
    ///
    /// As [`Attempt::ballot_of`], and refuses a mask with bits beyond the
    /// lanes `EXEC` held where it was written.
    pub(super) fn some_lane_of(&mut self, value: Value) -> Result<dxil::Value, &'static str> {
        let unexchanged = self
            .halves
            .as_ref()
            .is_some_and(|halves| halves.exchange.is_none());
        if !self.console_lanes || self.modes.local || unexchanged || !self.within_exec(value) {
            return Err(MASK_AS_DATA);
        }
        if let Some(&made) = self.ballots.get(&value) {
            return Ok(made);
        }
        let node = *self.lanes.some_lane.get(&value).ok_or(MASK_AS_DATA)?;
        let (written, block) = self.writing_place(value)?;
        let exchanging = self.halves.as_ref().is_some_and(Halves::exchanging);
        let block = if exchanging && self.meets_apart() {
            self.meeting_block(written, block)?
        } else {
            block
        };
        if exchanging && !written.is_none_or(|written| self.every_lane(written)) {
            return Err(self.need(written.unwrap_or_default(), DIVERGENT));
        }
        let made = self.in_block(block, value, |attempt| {
            let bit = attempt.lane(node)?;
            let any = attempt.any_lane(bit);
            if !exchanging {
                return Ok(any);
            }
            let some = attempt.widen(any);
            let [lower, upper] = attempt.exchange(some);
            let either = attempt.binary(Binary::Or, lower, upper);
            let zero = attempt.int(0);
            Ok(attempt.compare(Predicate::Ne, either, zero))
        })?;
        self.ballots.insert(value, made);
        Ok(made)
    }

    /// Whether the operation writing the SCC `value` writes EXEC or a mask
    /// set only in lanes `EXEC` held, so no lane outside it has a bit.
    fn within_exec(&self, value: Value) -> bool {
        let Some(&Def::Op { site, .. }) = self.defs.get(value.0 as usize) else {
            return false;
        };
        self.ir.op(site).writes.iter().any(|(register, written)| {
            *register == EXEC_LOW || *register == EXEC_HIGH || self.lanes.active.contains(written)
        })
    }

    /// The block `value` was written in, as made: the entry block for an
    /// input, the current block for one written in the block being
    /// lowered, else the block an earlier block ended in.
    ///
    /// # Errors
    ///
    /// Refuses a value written in a block not lowered yet.
    fn writing_block(&self, value: Value) -> Result<Block, &'static str> {
        self.writing_place(value).map(|(_, block)| block)
    }

    /// The block `value` was written in, none for an input, and the block
    /// it was made in, as [`Attempt::writing_block`] gives it.
    ///
    /// # Errors
    ///
    /// Refuses a value written in a block not lowered yet.
    fn writing_place(&self, value: Value) -> Result<(Option<usize>, Block), &'static str> {
        let block = match self.defs.get(value.0 as usize) {
            Some(Def::Input(_)) => return Ok((None, self.out.entry)),
            Some(&Def::Op { site, .. }) => site.block,
            Some(&Def::Phi { block, .. }) => block,
            _ => return Err(MASK_AS_DATA),
        };
        if block == self.site.block {
            return Ok((Some(block), self.current));
        }
        let made = self
            .tails
            .get(block)
            .copied()
            .flatten()
            .ok_or(MASK_AS_DATA)?;
        Ok((Some(block), made))
    }

    /// The block a mask's number, or the bit saying some lane of it is set,
    /// is made in where each console wave's halves meet on their own and a
    /// meeting starts new blocks: `block`, where it was made, for a mask
    /// written in the block being lowered; for an input read in the
    /// program's first block while every lane runs it, the current block,
    /// as an input is the same wherever it is read and what that block
    /// makes reaches every later one, unless `RAVANA_START_MASKS=0`.
    ///
    /// # Errors
    ///
    /// Refuses a mask written in an earlier block, and an input read after
    /// the first block or where not every lane runs it.
    fn meeting_block(&self, written: Option<usize>, block: Block) -> Result<Block, &'static str> {
        match written {
            Some(written) if written == self.site.block => Ok(block),
            None if self.switches.start_masks && self.site.block == 0 && self.every_lane(0) => {
                Ok(self.current)
            }
            _ => Err(AFTER_BLOCK),
        }
    }

    /// Whether each console wave's halves meet on their own, so a meeting
    /// starts new blocks.
    fn meets_apart(&self) -> bool {
        self.halves
            .as_ref()
            .is_some_and(|halves| halves.pairs.is_some())
    }

    /// Makes, at the end of `block`, where each console wave's halves meet
    /// on their own and a meeting starts new blocks, the numbers of the
    /// masks it writes that instructions of later blocks read as numbers
    /// and the bits of the SCCs saying some lane of such a mask is set, as
    /// they would be made where the mask was written: left to their reading
    /// they would need the block once it is closed. What fails here fails
    /// again where the value is read, which reports it; the blocks needed
    /// are kept as they were.
    pub(super) fn numbers_at_end(&mut self, block: usize) {
        if !self.meets_apart() || self.site.block != block {
            return;
        }
        let values = self
            .numbers_read_later()
            .get(block)
            .cloned()
            .unwrap_or_default();
        if values.is_empty() {
            return;
        }
        let needs = self.needs.clone();
        for value in values {
            if self.lanes.some_lane.contains_key(&value) {
                let _ = self.some_lane_of(value);
            } else {
                let _ = self.ballot_of(value);
            }
        }
        self.needs = needs;
    }

    /// The lane masks and the SCCs saying some lane of one is set that
    /// each block writes and instructions of other blocks read as numbers,
    /// by block, in the order first read; an input's in the program's first
    /// block, at whose end it is made.
    fn numbers_read_later(&self) -> &Vec<Vec<Value>> {
        self.read_later.get_or_init(|| {
            let mut found = vec![Vec::new(); self.ir.blocks.len()];
            for (block, body) in self.ir.blocks.iter().enumerate() {
                for op in body
                    .ops
                    .iter()
                    .filter(|op| reads_mask_number(op, self.lanes))
                {
                    for &(register, value) in &op.reads {
                        let counted = if register == Register::SCC {
                            self.lanes.some_lane.contains_key(&value)
                        } else {
                            self.lanes.masks.contains_key(&value)
                                || self.lanes.highs.contains_key(&value)
                        };
                        let written = match self.defs.get(value.0 as usize) {
                            Some(&Def::Op { site, .. }) => site.block,
                            Some(&Def::Phi { block: joined, .. }) => joined,
                            Some(Def::Input(_)) if self.switches.start_masks => 0,
                            _ => continue,
                        };
                        if counted
                            && written != block
                            && let Some(list) = found.get_mut(written)
                            && !list.contains(&value)
                        {
                            list.push(value);
                        }
                    }
                }
            }
            found
        })
    }

    /// Makes the numbers of the masks `op` reads as numbers, both dwords,
    /// and of the SCC it reads that says some lane of a mask is set, before
    /// `op`'s own code, where each console wave's halves meet on their own
    /// and a meeting starts new blocks. What fails here fails again where
    /// `op` reads the value, which reports it; the blocks needed are kept
    /// as they were.
    pub(super) fn numbers_first(&mut self, op: &Op) {
        if !self.meets_apart() || !reads_mask_number(op, self.lanes) {
            return;
        }
        let needs = self.needs.clone();
        for &(register, value) in &op.reads {
            if register == Register::SCC {
                if self.lanes.some_lane.contains_key(&value) {
                    let _ = self.some_lane_of(value);
                }
            } else if self.lanes.masks.contains_key(&value) || self.lanes.highs.contains_key(&value)
            {
                let _ = self.ballot_of(value);
            }
        }
        self.needs = needs;
    }

    /// What `make` gives made in `block`, lowering going on in the current
    /// block after, `value` not needed by itself; in a block `make` starts
    /// where `block` is the current one.
    ///
    /// # Errors
    ///
    /// Refuses `value` when `make` needs it again, and returns why `make`
    /// fails.
    fn in_block<T>(
        &mut self,
        block: Block,
        value: Value,
        make: impl FnOnce(&mut Self) -> Result<T, &'static str>,
    ) -> Result<T, &'static str> {
        if !self.balloting.insert(value) {
            return Err(OWN_NUMBER);
        }
        let current = self.current;
        self.current = block;
        let outcome = make(self);
        if block != current {
            self.current = current;
        }
        self.balloting.remove(&value);
        outcome
    }

    /// Whether `bit` holds in some lane of the wave, in the current block.
    fn any_lane(&mut self, bit: dxil::Value) -> dxil::Value {
        let types = self.out.types;
        let function =
            self.out
                .module
                .operation(Operation::WaveAnyTrue, types.bit, types.bit, &[types.bit]);
        self.out
            .module
            .call_operation(self.current, function, Operation::WaveAnyTrue, &[bit])
    }
}

/// Whether `op` is a mesh program's one way to read a mask as a number
/// (spec 11 3.6.6): `s_bcnt1_i32_*` of the `s_xor` of EXEC and the mask of
/// a `v_cmp_eq_u32` or `v_cmp_eq_i32`, without SDWA or DPP, of a VGPR value
/// with the first-lane read of that same value. The compiler asks so
/// whether the value is alike in the wave, to take a scalar path; a host
/// wave asks it of its own lanes whatever their number, which gives the
/// console's answer only where the halves agree, and nothing proves that
/// both paths give each lane the same.
pub(super) fn uniform_test(program: &Program, defs: &[Def], op: &Op) -> bool {
    if !op.machine.name().starts_with("s_bcnt1_i32_") {
        return false;
    }
    let Some(xor) = source_maker(program, defs, op, 0) else {
        return false;
    };
    if !matches!(xor.machine.name(), "s_xor_b32" | "s_xor_b64") {
        return false;
    }
    let exec = |place: usize| matches!(xor.fields.sources[place], Some(Field::Scalar { code, .. }) if code == EXEC);
    let compared = match (exec(0), exec(1)) {
        (true, false) => 1,
        (false, true) => 0,
        _ => return false,
    };
    let Some(compare) = source_maker(program, defs, xor, compared) else {
        return false;
    };
    let modifiers = &compare.fields.modifiers;
    if !matches!(compare.machine.name(), "v_cmp_eq_u32" | "v_cmp_eq_i32")
        || modifiers.sdwa.is_some()
        || modifiers.dpp.is_some()
    {
        return false;
    }
    [(0, 1), (1, 0)].into_iter().any(|(scalar, vector)| {
        let (Some(Field::Scalar { code, .. }), Some(Field::Vector { register, .. })) = (
            compare.fields.sources[scalar],
            compare.fields.sources[vector],
        ) else {
            return false;
        };
        let lane = compare.read(Register::vector(u16::from(register)));
        let read = compare
            .read(Register::scalar(u16::from(code)))
            .and_then(|held| maker(program, defs, held));
        let Some(read) = read.filter(|read| read.machine.name() == "v_readfirstlane_b32") else {
            return false;
        };
        let Some(Field::Vector { register: from, .. }) = read.fields.sources[0] else {
            return false;
        };
        lane.is_some() && read.read(Register::vector(u16::from(from))) == lane
    })
}

/// The instruction writing the first SGPR of `op`'s source `place`.
fn source_maker<'a>(program: &'a Program, defs: &[Def], op: &Op, place: usize) -> Option<&'a Op> {
    let Some(Field::Scalar { code, .. }) = op.fields.sources[place] else {
        return None;
    };
    maker(program, defs, op.read(Register::scalar(u16::from(code)))?)
}

/// The instruction writing `value`, where an instruction does.
fn maker<'a>(program: &'a Program, defs: &[Def], value: Value) -> Option<&'a Op> {
    match defs.get(value.0 as usize) {
        Some(&Def::Op { site, .. }) => Some(program.op(site)),
        _ => None,
    }
}
