//! Folding while a module is built: integer arithmetic, comparisons,
//! choices and conversions of constants become constants, identities give
//! their operand back, and the round trips translation makes (a float
//! turned back into bits, a 64-bit pair split right after being joined)
//! give the original values. Float arithmetic is never folded, so results
//! stay the PC's to round; comparisons of float constants are.

use std::cmp::Ordering;

use super::module::{Binary, Cast, Constant, Module, Op, Predicate, Type, TypeDef, Value};
use super::op::Operation;

/// How deep [`Module::high_zero`] looks through operands.
const DEPTH: u32 = 8;

/// The highest code of a float comparison's predicate.
const LAST_FLOAT_PREDICATE: u32 = 15;

impl Module {
    /// The width in bits of integer type `ty`.
    fn width_of_type(&self, ty: Type) -> Option<u32> {
        match self.definition(ty) {
            &TypeDef::Int(bits) => Some(bits),
            _ => None,
        }
    }

    /// The width in bits of the integer `value`.
    pub(super) fn width_of(&self, value: Value) -> Option<u32> {
        self.width_of_type(self.type_of(value))
    }

    /// The number a constant holds, if `value` is a 32- or 64-bit float
    /// constant.
    fn float_value(&self, value: Value) -> Option<f64> {
        let Value::Constant(at) = value else {
            return None;
        };
        let (ty, Constant::Float(bits)) = self.constants.get(at as usize)? else {
            return None;
        };
        match self.definition(*ty) {
            TypeDef::Float => Some(f64::from(f32::from_bits(u32::try_from(*bits).ok()?))),
            TypeDef::Double => Some(f64::from_bits(*bits)),
            _ => None,
        }
    }

    /// Whether the float constants `a` and `b` meet `predicate`: a pair
    /// with a NaN when it takes unordered pairs, any other when it takes
    /// equal, greater or less as the pair is.
    fn fold_float_compare(&mut self, predicate: Predicate, a: Value, b: Value) -> Option<Value> {
        let code = predicate as u32;
        if code > LAST_FLOAT_PREDICATE {
            return None;
        }
        let order = self.float_value(a)?.partial_cmp(&self.float_value(b)?);
        let taken = match order {
            None => 8,
            Some(Ordering::Equal) => 1,
            Some(Ordering::Greater) => 2,
            Some(Ordering::Less) => 4,
        };
        Some(self.bool(code & taken != 0))
    }

    /// What the instruction `value` does, if it is one.
    pub(crate) fn op_of(&self, value: Value) -> Option<&Op> {
        match value {
            Value::Instruction(at) => self
                .instructions
                .get(at as usize)
                .map(|instruction| &instruction.op),
            _ => None,
        }
    }

    /// The value the instruction `value` reinterprets, if it is a bitcast.
    pub(crate) fn bitcast_of(&self, value: Value) -> Option<Value> {
        match self.op_of(value) {
            Some(&Op::Cast(Cast::Bitcast, inner)) => Some(inner),
            _ => None,
        }
    }

    /// `value` cut to `bits` bits, as an unsigned number.
    pub(super) const fn unsigned(value: i64, bits: u32) -> u64 {
        let raw = value.cast_unsigned();
        if bits >= 64 {
            raw
        } else {
            raw & ((1 << bits) - 1)
        }
    }

    /// Whether the upper 32 bits of the `i64` `value` are known to be zero.
    fn high_zero(&self, value: Value, depth: u32) -> bool {
        if let Some(constant) = self.int_value(value) {
            return constant.cast_unsigned() >> 32 == 0;
        }
        if depth == 0 {
            return false;
        }
        match self.op_of(value) {
            Some(&Op::Cast(Cast::ZExt, inner)) => {
                self.width_of(inner).is_some_and(|bits| bits <= 32)
            }
            Some(&Op::Binary(Binary::And, a, b)) => {
                self.high_zero(a, depth - 1) || self.high_zero(b, depth - 1)
            }
            Some(&Op::Binary(Binary::Or | Binary::Xor, a, b) | &Op::Select(_, a, b)) => {
                self.high_zero(a, depth - 1) && self.high_zero(b, depth - 1)
            }
            Some(&Op::Binary(Binary::LShr, a, amount)) => {
                self.int_value(amount).is_some_and(|amount| amount >= 32)
                    || self.high_zero(a, depth - 1)
            }
            _ => false,
        }
    }

    /// The `i32` halves joined by `zext(low) | zext(high) << 32`, given its
    /// two operands; either may have been folded to a constant.
    fn halves_of(&mut self, low_part: Value, high_part: Value) -> Option<(Value, Value)> {
        let low = match (self.int_value(low_part), self.op_of(low_part)) {
            (Some(constant), _) if constant.cast_unsigned() >> 32 == 0 => {
                self.int_constant_of(32, constant)
            }
            (_, Some(&Op::Cast(Cast::ZExt, low))) if self.width_of(low) == Some(32) => low,
            _ => return None,
        };
        let high = match (self.int_value(high_part), self.op_of(high_part)) {
            (Some(constant), _) if constant.cast_unsigned().trailing_zeros() >= 32 => {
                self.int_constant_of(32, constant >> 32)
            }
            (_, Some(&Op::Binary(Binary::Shl, shifted, amount)))
                if self.int_value(amount) == Some(32) =>
            {
                match (self.int_value(shifted), self.op_of(shifted)) {
                    (Some(constant), _) => self.int_constant_of(32, constant),
                    (_, Some(&Op::Cast(Cast::ZExt, high))) if self.width_of(high) == Some(32) => {
                        high
                    }
                    _ => return None,
                }
            }
            _ => return None,
        };
        Some((low, high))
    }

    /// The integer constant `value` of `bits` bits.
    fn int_constant_of(&mut self, bits: u32, value: i64) -> Value {
        let ty = self.int(bits);
        self.int_constant(ty, value)
    }

    /// The `i32` halves of `value` when it is a 64-bit pair made by joining
    /// them.
    pub(crate) fn joined_halves(&mut self, value: Value) -> Option<(Value, Value)> {
        let &Op::Binary(Binary::Or, low_part, high_part) = self.op_of(value)? else {
            return None;
        };
        self.halves_of(low_part, high_part)
    }

    /// The 64-bit value joining `low_part` and `high_part` gives back, when
    /// they are `zext(trunc(x))` and `zext(trunc(x >> 32)) << 32`, the
    /// latter perhaps already folded to `(x >> 32) << 32`.
    fn rejoined(&self, low_part: Value, high_part: Value) -> Option<Value> {
        let &Op::Cast(Cast::ZExt, low) = self.op_of(low_part)? else {
            return None;
        };
        let &Op::Cast(Cast::Trunc, whole) = self.op_of(low)? else {
            return None;
        };
        let &Op::Binary(Binary::Shl, shifted, amount) = self.op_of(high_part)? else {
            return None;
        };
        if self.int_value(amount) != Some(32) || self.width_of(whole) != Some(64) {
            return None;
        }
        let upper = match self.op_of(shifted)? {
            &Op::Cast(Cast::ZExt, high) => match self.op_of(high)? {
                &Op::Cast(Cast::Trunc, upper) => upper,
                _ => return None,
            },
            Op::Binary(..) => shifted,
            _ => return None,
        };
        let &Op::Binary(Binary::LShr, source, by) = self.op_of(upper)? else {
            return None;
        };
        (source == whole && self.int_value(by) == Some(32)).then_some(whole)
    }

    /// `a op b` without an instruction, where it can be known.
    pub(crate) fn fold_binary(&mut self, op: Binary, a: Value, b: Value) -> Option<Value> {
        let bits = self.width_of(a)?;
        let ty = self.type_of(a);
        let (x, y) = (self.int_value(a), self.int_value(b));
        match (op, x, y) {
            (
                Binary::Add
                | Binary::Or
                | Binary::Xor
                | Binary::Sub
                | Binary::Shl
                | Binary::LShr
                | Binary::AShr,
                _,
                Some(0),
            )
            | (Binary::Mul | Binary::UDiv, _, Some(1))
            | (Binary::And, _, Some(-1))
            | (Binary::And | Binary::Mul | Binary::Shl | Binary::LShr | Binary::AShr, Some(0), _)
            | (Binary::Or, Some(-1), _) => return Some(a),
            (Binary::Add | Binary::Or | Binary::Xor, Some(0), _)
            | (Binary::Mul, Some(1), _)
            | (Binary::And, Some(-1), _)
            | (Binary::And | Binary::Mul, _, Some(0))
            | (Binary::Or, _, Some(-1)) => return Some(b),
            (Binary::Sub | Binary::Xor, _, _) if a == b => return Some(self.int_constant(ty, 0)),
            (Binary::And | Binary::Or, _, _) if a == b => return Some(a),
            (Binary::Or, Some(low_ones), None)
                if bits == 64
                    && low_ones & 0xFFFF_FFFF == 0xFFFF_FFFF
                    && self.high_zero(b, DEPTH) =>
            {
                return Some(a);
            }
            (Binary::Or, None, Some(low_ones))
                if bits == 64
                    && low_ones & 0xFFFF_FFFF == 0xFFFF_FFFF
                    && self.high_zero(a, DEPTH) =>
            {
                return Some(b);
            }
            (Binary::Or, _, _) if bits == 64 => {
                if let Some(whole) = self.rejoined(a, b) {
                    return Some(whole);
                }
            }
            (Binary::LShr, _, Some(amount))
                if bits == 64 && amount >= 32 && self.high_zero(a, DEPTH) =>
            {
                return Some(self.int_constant(ty, 0));
            }
            _ => {}
        }
        let (x, y) = (x?, y?);
        let (ux, uy) = (Self::unsigned(x, bits), Self::unsigned(y, bits));
        let result = match op {
            Binary::Add => ux.wrapping_add(uy),
            Binary::Sub => ux.wrapping_sub(uy),
            Binary::Mul => ux.wrapping_mul(uy),
            Binary::And => ux & uy,
            Binary::Or => ux | uy,
            Binary::Xor => ux ^ uy,
            Binary::Shl if uy < u64::from(bits) => ux << uy,
            Binary::LShr if uy < u64::from(bits) => ux >> uy,
            Binary::AShr if uy < u64::from(bits) => (x >> uy).cast_unsigned(),
            Binary::UDiv if uy != 0 => ux / uy,
            Binary::URem if uy != 0 => ux % uy,
            _ => return None,
        };
        Some(self.int_constant(ty, result.cast_signed()))
    }

    /// Whether `a` and `b` meet `predicate`, without an instruction, where
    /// it can be known.
    pub(crate) fn fold_compare(
        &mut self,
        predicate: Predicate,
        a: Value,
        b: Value,
    ) -> Option<Value> {
        if let Some(folded) = self.fold_float_compare(predicate, a, b) {
            return Some(folded);
        }
        let bits = self.width_of(a)?;
        if a == b {
            return match predicate {
                Predicate::Eq
                | Predicate::UGe
                | Predicate::ULe
                | Predicate::SGe
                | Predicate::SLe => Some(self.bool(true)),
                Predicate::Ne
                | Predicate::UGt
                | Predicate::ULt
                | Predicate::SGt
                | Predicate::SLt => Some(self.bool(false)),
                _ => None,
            };
        }
        if predicate == Predicate::Ne
            && self.int_value(b) == Some(0)
            && let Some(&Op::Cast(Cast::ZExt, flag)) = self.op_of(a)
            && self.width_of(flag) == Some(1)
        {
            return Some(flag);
        }
        let (x, y) = (self.int_value(a)?, self.int_value(b)?);
        let (ux, uy) = (Self::unsigned(x, bits), Self::unsigned(y, bits));
        let holds = match predicate {
            Predicate::Eq => ux == uy,
            Predicate::Ne => ux != uy,
            Predicate::UGt => ux > uy,
            Predicate::UGe => ux >= uy,
            Predicate::ULt => ux < uy,
            Predicate::ULe => ux <= uy,
            Predicate::SGt => x > y,
            Predicate::SGe => x >= y,
            Predicate::SLt => x < y,
            Predicate::SLe => x <= y,
            _ => return None,
        };
        Some(self.bool(holds))
    }

    /// `if_true` or `if_false` without an instruction, where the choice is
    /// known.
    pub(crate) fn fold_select(
        &self,
        condition: Value,
        if_true: Value,
        if_false: Value,
    ) -> Option<Value> {
        if if_true == if_false {
            return Some(if_true);
        }
        if self.width_of(if_true) == Some(1)
            && self.int_value(if_true) == Some(-1)
            && self.int_value(if_false) == Some(0)
        {
            return Some(condition);
        }
        match self.int_value(condition) {
            Some(0) => Some(if_false),
            Some(_) => Some(if_true),
            None => None,
        }
    }

    /// `value` converted by `op` to `to` without an instruction, where it
    /// can be known.
    pub(crate) fn fold_cast(&mut self, op: Cast, value: Value, to: Type) -> Option<Value> {
        if op == Cast::Bitcast && self.type_of(value) == to {
            return Some(value);
        }
        let to_bits = self.width_of_type(to);
        match (op, self.op_of(value).cloned()) {
            (Cast::Bitcast, Some(Op::Cast(Cast::Bitcast, inner)))
            | (Cast::Trunc, Some(Op::Cast(Cast::ZExt | Cast::SExt, inner)))
                if self.type_of(inner) == to =>
            {
                return Some(inner);
            }
            (Cast::Trunc, Some(Op::Binary(Binary::Or, ..))) if to_bits == Some(32) => {
                if let Some((low, _)) = self.joined_halves(value) {
                    return Some(low);
                }
            }
            (Cast::Trunc, Some(Op::Binary(Binary::LShr, joined, amount)))
                if to_bits == Some(32) && self.int_value(amount) == Some(32) =>
            {
                if let Some((_, high)) = self.joined_halves(joined) {
                    return Some(high);
                }
            }
            (Cast::ZExt, Some(Op::Cast(Cast::Trunc, inner)))
                if to_bits == Some(64)
                    && self.type_of(inner) == to
                    && self.width_of(value) == Some(32)
                    && self.high_zero(inner, DEPTH) =>
            {
                return Some(inner);
            }
            _ => {}
        }
        if let Some(x) = self.int_value(value) {
            let from_bits = self.width_of(value)?;
            return match (op, to_bits) {
                (Cast::Trunc | Cast::SExt, Some(_)) => Some(self.int_constant(to, x)),
                (Cast::ZExt, Some(_)) => {
                    Some(self.int_constant(to, Self::unsigned(x, from_bits).cast_signed()))
                }
                (Cast::Bitcast, None) => {
                    Some(self.constant(to, Constant::Float(Self::unsigned(x, from_bits))))
                }
                _ => None,
            };
        }
        if let (Cast::Bitcast, Value::Constant(at), Some(_)) = (op, value, to_bits)
            && let Some((_, Constant::Float(pattern))) = self.constants.get(at as usize).cloned()
        {
            return Some(self.int_constant(to, pattern.cast_signed()));
        }
        None
    }

    /// Field `field` of the constant aggregate `value`, where it is one.
    pub(crate) fn fold_extract(&self, value: Value, field: u32) -> Option<Value> {
        match value {
            Value::Constant(at) => match self.constants.get(at as usize) {
                Some((_, Constant::Aggregate(fields))) => fields.get(field as usize).copied(),
                _ => None,
            },
            _ => None,
        }
    }

    /// The value the instruction `at` folds to now, or the one value its phi
    /// chooses.
    pub(super) fn refold(&mut self, at: u32) -> Option<Value> {
        let instruction = self.instructions.get(at as usize)?.clone();
        match instruction.op {
            Op::Binary(op, a, b) => self.fold_binary(op, a, b),
            Op::Compare(predicate, a, b) => self.fold_compare(predicate, a, b),
            Op::Select(condition, if_true, if_false) => {
                self.fold_select(condition, if_true, if_false)
            }
            Op::Cast(op, value) => self.fold_cast(op, value, instruction.ty),
            Op::Extract(value, field) => self.fold_extract(value, field),
            Op::Phi(incoming) => {
                let itself = Value::Instruction(at);
                let mut same = None;
                for (value, _) in incoming {
                    if value == itself || Some(value) == same {
                        continue;
                    }
                    if same.is_some() {
                        return None;
                    }
                    same = Some(value);
                }
                same
            }
            _ => None,
        }
    }

    /// The constant a bit reversal, a count of set bits or a search for the
    /// lowest set bit, the highest set bit or the highest bit unlike the
    /// sign gives when the one argument in `arguments` is a constant; the
    /// searches count the high ones from the top and give all ones when
    /// there is no such bit.
    pub(super) fn fold_bits(&mut self, operation: Operation, arguments: &[Value]) -> Option<Value> {
        let &[argument] = arguments else {
            return None;
        };
        let bits = self.width_of(argument)?;
        let value = Self::unsigned(self.int_value(argument)?, bits);
        let dword = u32::try_from(value).ok();
        let found = |count: u32, none: bool| if none { u32::MAX } else { count };
        match (operation, bits, dword) {
            (Operation::Bfrev, 32, Some(dword)) => Some(self.i32(dword.reverse_bits())),
            (Operation::Bfrev, 64, _) => Some(self.i64(value.reverse_bits())),
            (Operation::Countbits, _, _) => Some(self.i32(value.count_ones())),
            (Operation::FirstbitLo, 32, Some(dword)) => {
                Some(self.i32(found(dword.trailing_zeros(), dword == 0)))
            }
            (Operation::FirstbitHi, 32, Some(dword)) => {
                Some(self.i32(found(dword.leading_zeros(), dword == 0)))
            }
            (Operation::FirstbitSHi, 32, Some(dword)) => {
                let sign = dword.cast_signed() < 0;
                let count = if sign {
                    dword.leading_ones()
                } else {
                    dword.leading_zeros()
                };
                Some(self.i32(found(count, dword == 0 || dword == u32::MAX)))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::dxil::op::Operation;
    use crate::dxil::{Binary, Cast, Module, Predicate};

    /// Constants fold, float comparisons of them with NaN or without
    /// included, identities return their operand, and round trips return
    /// the original value.
    #[test]
    fn folds() {
        let mut module = Module::new();
        let block = module.block();
        let int = module.int(32);
        let long = module.int(64);
        let float = module.float();
        let [two, three] = [2, 3].map(|value| module.i32(value));
        let five = module.i32(5);
        assert_eq!(module.binary(block, Binary::Add, two, three), five);
        let twelve = module.i32(12);
        assert_eq!(module.binary(block, Binary::Shl, three, two), twelve);
        let unknown = module.phi(block, int);
        let zero = module.i32(0);
        assert_eq!(module.binary(block, Binary::Add, unknown, zero), unknown);
        let yes = module.bool(true);
        assert_eq!(module.compare(block, Predicate::ULt, two, three), yes);
        let as_float = module.cast(block, Cast::Bitcast, unknown, float);
        assert_eq!(module.cast(block, Cast::Bitcast, as_float, int), unknown);
        let [one, nan] = [0x3F80_0000, 0x7FC0_0000].map(|bits| module.f32(bits));
        let no = module.bool(false);
        let unknown_order = module.compare(block, Predicate::Olt, one, as_float);
        assert!(module.int_value(unknown_order).is_none());
        assert_eq!(module.compare(block, Predicate::Oeq, nan, nan), no);
        assert_eq!(module.compare(block, Predicate::Une, nan, one), yes);
        assert_eq!(module.compare(block, Predicate::Oge, one, one), yes);
        let wide_low = module.cast(block, Cast::ZExt, unknown, long);
        let wide_high = module.cast(block, Cast::ZExt, two, long);
        let thirty_two = module.i64(32);
        let shifted = module.binary(block, Binary::Shl, wide_high, thirty_two);
        let joined = module.binary(block, Binary::Or, wide_low, shifted);
        assert_eq!(module.cast(block, Cast::Trunc, joined, int), unknown);
        let upper = module.binary(block, Binary::LShr, joined, thirty_two);
        assert_eq!(module.cast(block, Cast::Trunc, upper, int), two);
        assert_eq!(module.select(block, yes, two, three), two);
    }

    /// A pair whose upper half is zero keeps a zero upper half through
    /// logic, and splitting then joining gives the pair back.
    #[test]
    fn tracks_pairs() {
        let mut module = Module::new();
        let block = module.block();
        let int = module.int(32);
        let long = module.int(64);
        let [a, b] = [(); 2].map(|()| module.phi(block, int));
        let wide_a = module.cast(block, Cast::ZExt, a, long);
        let wide_b = module.cast(block, Cast::ZExt, b, long);
        let both = module.binary(block, Binary::And, wide_a, wide_b);
        let thirty_two = module.i64(32);
        let upper = module.binary(block, Binary::LShr, both, thirty_two);
        let nothing = module.i64(0);
        assert_eq!(upper, nothing);
        let whole = module.phi(block, long);
        let low = module.cast(block, Cast::Trunc, whole, int);
        let shifted = module.binary(block, Binary::LShr, whole, thirty_two);
        let high = module.cast(block, Cast::Trunc, shifted, int);
        let low_part = module.cast(block, Cast::ZExt, low, long);
        let high_wide = module.cast(block, Cast::ZExt, high, long);
        let high_part = module.binary(block, Binary::Shl, high_wide, thirty_two);
        assert_eq!(module.binary(block, Binary::Or, low_part, high_part), whole);
    }

    /// Bit reversals, counts of set bits and bit searches of constants are
    /// constants; a search that finds nothing gives all ones.
    #[test]
    fn folds_bit_operations() {
        let mut module = Module::new();
        let block = module.block();
        let int = module.int(32);
        let reverse = module.operation(Operation::Bfrev, int, int, &[int]);
        let count = module.operation(Operation::Countbits, int, int, &[int]);
        let [one, seven] = [1, 7].map(|value| module.i32(value));
        let reversed = module.call_operation(block, reverse, Operation::Bfrev, &[one]);
        assert_eq!(reversed, module.i32(0x8000_0000));
        let counted = module.call_operation(block, count, Operation::Countbits, &[seven]);
        assert_eq!(counted, module.i32(3));
        let searches = [
            (Operation::FirstbitLo, 8, 3),
            (Operation::FirstbitLo, 0, u32::MAX),
            (Operation::FirstbitHi, 1, 31),
            (Operation::FirstbitHi, 0x8000_0000, 0),
            (Operation::FirstbitHi, 0, u32::MAX),
            (Operation::FirstbitSHi, 1, 31),
            (Operation::FirstbitSHi, 0xFFFF_FFFE, 31),
            (Operation::FirstbitSHi, 0x8000_0000, 1),
            (Operation::FirstbitSHi, 0, u32::MAX),
            (Operation::FirstbitSHi, u32::MAX, u32::MAX),
        ];
        for (operation, argument, expected) in searches {
            let function = module.operation(operation, int, int, &[int]);
            let argument = module.i32(argument);
            let found = module.call_operation(block, function, operation, &[argument]);
            assert_eq!(found, module.i32(expected), "{operation:?} of {argument:?}");
        }
        let unknown = module.phi(block, int);
        let kept = module.call_operation(block, reverse, Operation::Bfrev, &[unknown]);
        assert!(module.int_value(kept).is_none());
    }
}
