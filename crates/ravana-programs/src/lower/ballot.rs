//! Lane masks read as numbers. In a compute program whose host lanes are
//! the console's, a mask's dword read as a number is the ballot of its
//! lane boolean, and the SCC a mask operation sets is whether some lane's
//! bit is set, each made where the mask was written: every lane holding a
//! bit of it still runs there. In a vertex or pixel program, whose host
//! waves stand for the console's, a mask is a number only to an
//! instruction whose result means the same on any wave size: a count, the
//! first lane, the count below a lane, or an equality; its dwords are the
//! host wave's ballot's first two words. A mesh program reads one as its
//! host wave's ballot only to ask whether a value is alike in the wave.
//! Masks are read as numbers nowhere else.

use super::attempt::Attempt;
use super::flow::MASK_AS_DATA;
use crate::dxil::op::Operation;
use crate::dxil::{self, Block};
use crate::front::ir::{Def, Op, Program, Value};
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::{EXEC, Field};
use crate::lanes::form::LaneForm;
use crate::native::Stage;

/// Why a mask whose lanes depend on its own number is refused.
const OWN_NUMBER: &str = "a lane mask that depends on its own number";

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
    /// pixel program, or a mesh program's test of whether a value is alike
    /// in the wave, the host wave's ballot's word for the dword.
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
            return self.host_ballot_of(value);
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
        if !self.console_lanes || !self.within_exec(value) {
            return Err(MASK_AS_DATA);
        }
        if let Some(&made) = self.ballots.get(&value) {
            return Ok(made);
        }
        let node = *self.lanes.some_lane.get(&value).ok_or(MASK_AS_DATA)?;
        let block = self.writing_block(value)?;
        let made = self.in_block(block, value, |attempt| {
            let bit = attempt.lane(node)?;
            Ok(attempt.any_lane(bit))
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
        let block = match self.defs.get(value.0 as usize) {
            Some(Def::Input(_)) => return Ok(self.out.entry),
            Some(&Def::Op { site, .. }) => site.block,
            Some(&Def::Phi { block, .. }) => block,
            _ => return Err(MASK_AS_DATA),
        };
        if block == self.site.block {
            return Ok(self.current);
        }
        self.tails.get(block).copied().flatten().ok_or(MASK_AS_DATA)
    }

    /// What `make` gives made in `block`, lowering going on in the current
    /// block after, `value` not needed by itself.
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
        self.current = current;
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
/// whether the value is alike in the wave, to take a scalar path; both
/// paths give each lane the same, so a host wave may ask it of its own
/// lanes whatever their number.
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
