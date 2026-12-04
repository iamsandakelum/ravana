//! Operands: the dwords an instruction's source fields give, read as 32 or
//! 64 bits, and SCC as a bit; and results: what a vector instruction
//! writes in the lanes its guard holds in, and code only those lanes run.

use super::attempt::{Attempt, Form, UNDEFINED};
use super::flow::MASK_AS_DATA;
use super::ordered::EXITING_WAVE;
use crate::dxil::{self, Binary};
use crate::front::ir::Op;
use crate::isa::effects::Register;
use crate::isa::fields::{Field, NULL};
use crate::lanes::bdd::Node;

/// Why a special source such as `vccz`, `execz` or `lds_direct` is
/// refused.
const SPECIAL: &str = "a special operand";

/// Why an interpolation attribute read as an operand is refused.
const ATTRIBUTE: &str = "an attribute operand";

/// Why an SCC that holds a dword is refused.
const SCC_NUMBER: &str = "SCC without a value";

/// Why a register the program form does not list among an instruction's
/// reads is missing.
pub(super) const UNREAD: &str = "an operand the program form does not read";

/// The source code that reads SCC.
const SCC_SOURCE: u16 = 253;

/// The bits of the float inline constants from source code 240 on: 0.5,
/// -0.5, 1.0, -1.0, 2.0, -2.0, 4.0, -4.0 and 1/(2π).
const FLOATS: [u32; 9] = [
    0x3F00_0000,
    0xBF00_0000,
    0x3F80_0000,
    0xBF80_0000,
    0x4000_0000,
    0xC000_0000,
    0x4080_0000,
    0xC080_0000,
    0x3E22_F983,
];

/// The halves of the float inline constants from source code 240 on, as a
/// 16-bit float operation reads them.
const HALVES: [u32; 9] = [
    0x3800, 0xB800, 0x3C00, 0xBC00, 0x4000, 0xC000, 0x4400, 0xC400, 0x3118,
];

/// The doubles of the float inline constants from source code 240 on, as
/// a 64-bit float operation reads them, low dword first; 1/(2π) is the
/// hardware's, one step below the nearest double.
const DOUBLES: [[u32; 2]; 9] = [
    [0, 0x3FE0_0000],
    [0, 0xBFE0_0000],
    [0, 0x3FF0_0000],
    [0, 0xBFF0_0000],
    [0, 0x4000_0000],
    [0, 0xC000_0000],
    [0, 0x4010_0000],
    [0, 0xC010_0000],
    [0x6DC9_C882, 0x3FC4_5F30],
];

/// Why a source a 64-bit float operation takes no double from is refused.
const DOUBLE_OPERAND: &str = "a 64-bit float operand";

/// The source code of the inline constant 0.
const INLINE_ZERO: u16 = 128;

/// The dword inline source `code` gives: 0 to 64 from 128, -1 to -16 from
/// 193, the float constants from 240; none for any other code.
pub(super) fn inline(code: u16) -> Option<u32> {
    match code {
        128..=192 => Some(u32::from(code) - 128),
        193..=208 => Some((192 - i32::from(code)).cast_unsigned()),
        240..=248 => FLOATS.get(usize::from(code) - 240).copied(),
        _ => None,
    }
}

impl Attempt<'_> {
    /// The dword the source `field` of `op` gives: the value its register
    /// holds, dword `dword` of a range; SCC as 0 or 1; an inline constant;
    /// the literal or immediate.
    ///
    /// # Errors
    ///
    /// Returns why the register's value is missing, and refuses a special
    /// source and an attribute.
    pub(super) fn dword(
        &mut self,
        op: &Op,
        field: Field,
        dword: u8,
    ) -> Result<dxil::Value, &'static str> {
        match field {
            Field::Scalar { code: NULL, .. } => Ok(self.int(0)),
            Field::Scalar { code, .. } => {
                self.register(op, Register::scalar(u16::from(code) + u16::from(dword)))
            }
            Field::Vector { register, .. } => {
                self.register(op, Register::vector(u16::from(register) + u16::from(dword)))
            }
            Field::Inline(SCC_SOURCE) => {
                let bit = self.scc(op)?;
                Ok(self.widen(bit))
            }
            Field::Inline(EXITING_WAVE) if !self.ordered.is_empty() => Ok(self.int(0)),
            Field::Inline(code) => inline(code)
                .map(|constant| self.int(constant))
                .ok_or(SPECIAL),
            Field::Literal(constant) | Field::Immediate(constant) => Ok(self.int(constant)),
            Field::Attribute { .. } => Err(ATTRIBUTE),
        }
    }

    /// The dword the source `field` of `op` gives a 16-bit float operation:
    /// as [`Attempt::dword`] gives it, but a float inline constant is the
    /// half in its low bits, 0 above.
    ///
    /// # Errors
    ///
    /// As [`Attempt::dword`].
    pub(super) fn half_dword(
        &mut self,
        op: &Op,
        field: Field,
    ) -> Result<dxil::Value, &'static str> {
        match field {
            Field::Inline(code @ 240..=248) => HALVES
                .get(usize::from(code) - 240)
                .map(|&half| self.int(half))
                .ok_or(SPECIAL),
            _ => self.dword(op, field, 0),
        }
    }

    /// The two dwords of the source `field` of `op` read as a 64-bit
    /// integer: a register pair's; an inline integer's, its sign above;
    /// the literal's, its sign above when `signed`; any other with 0
    /// above.
    ///
    /// # Errors
    ///
    /// As [`Attempt::dword`].
    pub(super) fn pair(
        &mut self,
        op: &Op,
        field: Field,
        signed: bool,
    ) -> Result<[dxil::Value; 2], &'static str> {
        let low = self.dword(op, field, 0)?;
        let high = self.high(op, field, signed)?;
        Ok([low, high])
    }

    /// The two dwords of the source `field` of `op` read as a 64-bit
    /// float, low first: a register pair's; 0.0 for inline 0; a float
    /// inline constant's double; a literal as the high dword, 0 below.
    ///
    /// # Errors
    ///
    /// Returns why a register's value is missing, and refuses any other
    /// source.
    pub(super) fn double(
        &mut self,
        op: &Op,
        field: Field,
    ) -> Result<[dxil::Value; 2], &'static str> {
        let constant = match field {
            Field::Scalar { code, .. } if code != NULL => None,
            Field::Vector { .. } => None,
            Field::Inline(INLINE_ZERO) => Some([0, 0]),
            Field::Inline(code @ 240..=248) => DOUBLES.get(usize::from(code) - 240).copied(),
            Field::Literal(constant) => Some([0, constant]),
            _ => return Err(DOUBLE_OPERAND),
        };
        match constant {
            Some(dwords) => Ok(dwords.map(|dword| self.int(dword))),
            None => Ok([self.dword(op, field, 0)?, self.dword(op, field, 1)?]),
        }
    }

    /// The high dword of the source `field` of `op` read as a 64-bit
    /// integer, as [`Attempt::pair`] gives it.
    ///
    /// # Errors
    ///
    /// As [`Attempt::dword`].
    pub(super) fn high(
        &mut self,
        op: &Op,
        field: Field,
        signed: bool,
    ) -> Result<dxil::Value, &'static str> {
        match field {
            Field::Scalar { code, .. } if code != NULL => self.dword(op, field, 1),
            Field::Vector { .. } => self.dword(op, field, 1),
            Field::Inline(code @ 128..=208) => {
                let sign = inline(code).map_or(0, |constant| sign(constant, true));
                Ok(self.int(sign))
            }
            Field::Literal(constant) => Ok(self.int(sign(constant, signed))),
            _ => Ok(self.int(0)),
        }
    }

    /// The value `op` reads from `register`, as a dword: a lane mask's
    /// ballot.
    ///
    /// # Errors
    ///
    /// Refuses a lane mask that cannot be a number, and returns why the
    /// value is missing.
    fn register(&mut self, op: &Op, register: Register) -> Result<dxil::Value, &'static str> {
        let value = op.read(register).ok_or(UNREAD)?;
        if self.followed_mask(value) {
            return self.ballot_of(value);
        }
        self.number(value)
    }

    /// The bit `op` reads from SCC: for one that says whether some lane of
    /// a mask is set, whether some lane's bit is.
    ///
    /// # Errors
    ///
    /// Refuses an SCC holding a dword, and returns why the value is
    /// missing.
    pub(super) fn scc(&mut self, op: &Op) -> Result<dxil::Value, &'static str> {
        let value = op.read(Register::SCC).ok_or(UNREAD)?;
        let some_lane = self.lanes.some_lane.contains_key(&value);
        match self.form(value) {
            Some(Form::Bit(bit)) => Ok(bit),
            Some(Form::Number(_)) => Err(SCC_NUMBER),
            Some(Form::Missing(MASK_AS_DATA)) | None if some_lane => self.some_lane_of(value),
            Some(Form::Missing(reason)) => Err(reason),
            None => Err(UNDEFINED),
        }
    }

    /// The guard of the instruction being lowered, as a bit in the current
    /// block, and the lanes a shuffle lets write; none where every lane
    /// entering its block runs it.
    ///
    /// # Errors
    ///
    /// Returns why the guard's lane boolean cannot be had.
    pub(super) fn guard(&mut self) -> Result<Option<dxil::Value>, &'static str> {
        let site = self.site;
        let guard = self
            .lanes
            .guards
            .get(site.block)
            .and_then(|guards| guards.get(site.op))
            .copied()
            .flatten();
        let guard = match guard {
            Some(node) if node != Node::TRUE => Some(self.lane(node)?),
            _ => None,
        };
        Ok(match (guard, self.enable) {
            (Some(guard), Some(enable)) => Some(self.binary(Binary::And, guard, enable)),
            (guard, enable) => guard.or(enable),
        })
    }

    /// Records `made` as what `op` writes to the VGPR `register` in the
    /// lanes `guard` holds in; the others keep the register's old value, 0
    /// where the program cannot have it.
    pub(super) fn write_vgpr(
        &mut self,
        op: &Op,
        register: Register,
        made: dxil::Value,
        guard: Option<dxil::Value>,
    ) {
        if !op.writes.iter().any(|&(written, _)| written == register) {
            return;
        }
        let made = match guard {
            None => made,
            Some(guard) => {
                let old = self.kept(op, register);
                self.under_guard(guard, made, old)
            }
        };
        for &(written, value) in &op.writes {
            if written == register {
                self.set(value, Form::Number(made));
            }
        }
    }

    /// `made` in the lanes `guard` holds in, `old` in the others. Where
    /// `made` is a float result's bits the choice is made between floats,
    /// the old dword read as one, so that its float form is the choice and
    /// a float reader takes it without converting it back.
    fn under_guard(
        &mut self,
        guard: dxil::Value,
        made: dxil::Value,
        old: dxil::Value,
    ) -> dxil::Value {
        match self.out.module.bitcast_of(made) {
            Some(float) if self.out.module.type_of(float) == self.out.types.float => {
                let old = self.float_of(old);
                let choice = self.select(guard, float, old);
                self.bits_of(choice)
            }
            _ => self.select(guard, made, old),
        }
    }

    /// The value `register` holds before `op` writes it: the value `op`
    /// reads from it, 0 where the program cannot have it.
    pub(super) fn kept(&mut self, op: &Op, register: Register) -> dxil::Value {
        match op.read(register).and_then(|old| self.lookup(old)) {
            Some(Form::Number(old)) => old,
            Some(Form::Bit(bit)) => self.widen(bit),
            Some(Form::Missing(_)) | None => self.int(0),
        }
    }

    /// What `emit` gives, made in a block only the lanes `guard` holds in
    /// enter, lowering going on after it; in the current block without a
    /// guard.
    pub(super) fn guarded<T>(
        &mut self,
        guard: Option<dxil::Value>,
        emit: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let Some(guard) = guard else {
            return emit(self);
        };
        let inside = self.out.module.block();
        let after = self.out.module.block();
        self.out.module.branch(self.current, guard, inside, after);
        self.current = inside;
        let made = emit(self);
        self.out.module.jump(self.current, after);
        self.current = after;
        made
    }

    /// The dword `emit` gives where `guard` holds, made in a block only
    /// those lanes enter, and `otherwise` in the others, joined after it;
    /// made in the current block without a guard.
    pub(super) fn guarded_value(
        &mut self,
        guard: Option<dxil::Value>,
        otherwise: dxil::Value,
        emit: impl FnOnce(&mut Self) -> dxil::Value,
    ) -> dxil::Value {
        let int = self.out.types.int;
        self.guarded_of(int, guard, otherwise, emit)
    }

    /// The value of type `ty` `emit` gives where `guard` holds, made in a
    /// block only those lanes enter, and `otherwise` in the others, joined
    /// after it; made in the current block without a guard.
    pub(super) fn guarded_of(
        &mut self,
        ty: dxil::Type,
        guard: Option<dxil::Value>,
        otherwise: dxil::Value,
        emit: impl FnOnce(&mut Self) -> dxil::Value,
    ) -> dxil::Value {
        let Some(guard) = guard else {
            return emit(self);
        };
        let before = self.current;
        let inside = self.out.module.block();
        let after = self.out.module.block();
        self.out.module.branch(before, guard, inside, after);
        self.current = inside;
        let made = emit(self);
        let end = self.current;
        self.out.module.jump(end, after);
        self.current = after;
        let joined = self.out.module.phi(after, ty);
        self.out.module.incoming(joined, made, end);
        self.out.module.incoming(joined, otherwise, before);
        joined
    }
}

/// The dword above `constant` read as a 64-bit integer: its sign when
/// `signed`, else 0.
const fn sign(constant: u32, signed: bool) -> u32 {
    if signed && constant.cast_signed() < 0 {
        u32::MAX
    } else {
        0
    }
}
