//! Lane masks read as numbers. In a compute program whose host lanes are
//! the console's, a mask's dword read as a number is the ballot of its
//! lane boolean, and the SCC a mask operation sets is whether some lane's
//! bit is set, each made where the mask was written: every lane holding a
//! bit of it still runs there. Masks are read as numbers nowhere else.

use super::attempt::Attempt;
use super::flow::MASK_AS_DATA;
use crate::dxil::op::Operation;
use crate::dxil::{self, Block};
use crate::front::ir::{Def, Op, Value};
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::{EXEC, Field};
use crate::lanes::form::LaneForm;

/// Why a mask whose lanes depend on its own number is refused.
const OWN_NUMBER: &str = "a lane mask that depends on its own number";

/// The low dword of EXEC.
const EXEC_LOW: Register = Register::scalar(EXEC as u16);

/// The high dword of EXEC.
const EXEC_HIGH: Register = Register::scalar(EXEC as u16 + 1);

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
    /// lane boolean, made once where the mask was written.
    ///
    /// # Errors
    ///
    /// Refuses a mask of a program whose host lanes are not the console's,
    /// one the lane form does not follow, one written in a block not yet
    /// lowered or depending on its own number, and returns why its lane
    /// boolean cannot be had.
    pub(super) fn ballot_of(&mut self, value: Value) -> Result<dxil::Value, &'static str> {
        if !self.console_lanes {
            return Err(MASK_AS_DATA);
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
