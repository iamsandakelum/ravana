//! What the lowering asks of the module while it builds it: the integer or
//! float a constant holds, the dword a float takes its bits from, how large
//! a float value can get whatever the program reads, and what a value holds
//! where a condition does. The answers read what is built and change
//! nothing.

use super::module::{Binary, Cast, Constant, Module, Op, TypeDef, Value};
use super::op::Operation;

/// Every bound worked out stays below this, so nothing bounded comes near
/// the end of the 32-bit float range.
const LIMIT: i32 = 126;

/// The bound of every constant of magnitude up to 2^-99, zero among them.
const TINY: i32 = -99;

/// The operations whose results the bound and the sign checks read.
const BOUNDED: [Operation; 15] = [
    Operation::FAbs,
    Operation::Saturate,
    Operation::Cos,
    Operation::Sin,
    Operation::Frc,
    Operation::RoundNe,
    Operation::RoundNi,
    Operation::RoundPi,
    Operation::RoundZ,
    Operation::FMax,
    Operation::FMin,
    Operation::FMad,
    Operation::Exp,
    Operation::Sqrt,
    Operation::Rsqrt,
];

impl Module {
    /// What `value` holds where `condition` does: a choice by `condition`
    /// gives its first arm.
    pub fn chosen_where(&self, value: Value, condition: Value) -> Value {
        match self.op_of(value) {
            Some(&Op::Select(by, chosen, _)) if by == condition => chosen,
            _ => value,
        }
    }

    /// The width of the integer constant `value` and its value as an
    /// unsigned number of that width.
    pub fn unsigned_value(&self, value: Value) -> Option<(u32, u64)> {
        let constant = self.int_value(value)?;
        let bits = self.width_of(value)?;
        Some((bits, Self::unsigned(constant, bits)))
    }

    /// The number the 32-bit float `value` holds, when it is a constant or
    /// the bits of a 32-bit integer constant taken as a float.
    pub fn f32_value(&self, value: Value) -> Option<f32> {
        if *self.definition(self.type_of(value)) != TypeDef::Float {
            return None;
        }
        let bits = match (value, self.op_of(value)) {
            (Value::Constant(at), _) => match self.constants.get(at as usize)? {
                (_, Constant::Float(bits)) => u32::try_from(*bits).ok()?,
                _ => return None,
            },
            (_, Some(&Op::Cast(Cast::Bitcast, source))) => match self.unsigned_value(source)? {
                (32, bits) => u32::try_from(bits).ok()?,
                _ => return None,
            },
            _ => return None,
        };
        Some(f32::from_bits(bits))
    }

    /// The value whose bits `value` takes, when it is a bitcast.
    pub fn bits_taken(&self, value: Value) -> Option<Value> {
        match self.op_of(value)? {
            &Op::Cast(Cast::Bitcast, source) => Some(source),
            _ => None,
        }
    }

    /// A whole number `b` such that the 32-bit float `value` is a number of
    /// magnitude at most 2^`b` whatever the program reads, or none. A
    /// constant is answered at once; any other value costs one of `depth`
    /// levels and has no bound once they are used up. A product is bounded
    /// by the sum of its factors' bounds, a sum or difference by one more
    /// than the larger, a choice by the larger of its arms', an integer
    /// converted by 32 or its width when wider, and a float taken as bits
    /// and back by the float; past 125, or for anything else, there is
    /// none.
    pub fn magnitude(&self, value: Value, depth: u32) -> Option<i32> {
        if let Some(constant) = self.f32_value(value) {
            return constant_bound(constant);
        }
        let depth = depth.checked_sub(1)?;
        if *self.definition(self.type_of(value)) != TypeDef::Float {
            return None;
        }
        let bound = |operand: Value| self.magnitude(operand, depth);
        match self.op_of(value)? {
            &Op::Cast(Cast::SiToFp | Cast::UiToFp, source) => {
                i32::try_from(self.width_of(source)?.max(32)).ok()
            }
            &Op::Cast(Cast::Bitcast, inner) => match self.op_of(inner)? {
                &Op::Cast(Cast::Bitcast, source) => bound(source),
                _ => None,
            },
            &Op::Binary(Binary::FMul, a, b) => kept(bound(a)?.saturating_add(bound(b)?)),
            &Op::Binary(Binary::FAdd | Binary::FSub, a, b) => kept(bound(a)?.max(bound(b)?) + 1),
            &Op::Select(_, a, b) => Some(bound(a)?.max(bound(b)?)),
            Op::Call(..) => self.operation_magnitude(value, depth),
            _ => None,
        }
    }

    /// The bound of `call`, a call of a DXIL operation, its operands asked
    /// to `depth`. A saturated value is within 1 whatever it saturates; an
    /// absolute value keeps its argument's bound; a fraction, sine or
    /// cosine of a bounded argument is within 1; a rounded value adds 1,
    /// and is within 1 when its argument is below a half; a multiply-add
    /// is bounded as a product added to a value; a maximum or minimum by
    /// the larger of its operands' bounds, or else as a clamp.
    fn operation_magnitude(&self, call: Value, depth: u32) -> Option<i32> {
        let (operation, operands) = self.operation_call(call)?;
        let bound = |at: usize| self.magnitude(*operands.get(at)?, depth);
        match operation {
            Operation::Saturate => Some(0),
            Operation::FAbs => bound(0),
            Operation::Frc | Operation::Cos | Operation::Sin => bound(0).map(|_| 0),
            Operation::RoundNe | Operation::RoundNi | Operation::RoundPi | Operation::RoundZ => {
                kept((bound(0)? + 1).max(0))
            }
            Operation::FMad => kept(bound(0)?.saturating_add(bound(1)?).max(bound(2)?) + 1),
            Operation::FMax | Operation::FMin => match (bound(0), bound(1)) {
                (Some(a), Some(b)) => Some(a.max(b)),
                _ => self.clamp_magnitude(operation, operands),
            },
            _ => None,
        }
    }

    /// The operation `call` calls, among those the bound looks into, and
    /// its operands after the code.
    fn operation_call(&self, call: Value) -> Option<(Operation, &[Value])> {
        let Op::Call(_, arguments) = self.op_of(call)? else {
            return None;
        };
        let (&code, operands) = arguments.split_first()?;
        let code = self.int_value(code)?;
        let operation = BOUNDED
            .into_iter()
            .find(|&operation| operation as i64 == code)?;
        Some((operation, operands))
    }

    /// The bound of the maximum or minimum `operation` of `operands` as a
    /// clamp: one operand a float constant, the second looked at first, and
    /// the other the opposite operation taking a float constant, its
    /// second operand looked at first; the larger of the two constants'
    /// bounds whatever is clamped, as the host's maximum and minimum give
    /// the operand that is a number.
    fn clamp_magnitude(&self, operation: Operation, operands: &[Value]) -> Option<i32> {
        let opposite = if operation == Operation::FMax {
            Operation::FMin
        } else {
            Operation::FMax
        };
        let &[a, b] = operands else {
            return None;
        };
        [(b, a), (a, b)].into_iter().find_map(|(limit, other)| {
            let limit = constant_bound(self.f32_value(limit)?)?;
            let (inner, clamped) = self.operation_call(other)?;
            let other = clamped
                .iter()
                .rev()
                .find_map(|&operand| constant_bound(self.f32_value(operand)?))?;
            (inner == opposite).then_some(limit.max(other))
        })
    }

    /// Whether the 32-bit float `value` never has its sign bit set when it
    /// is a number, whatever the program reads. This holds for constants
    /// with a clear sign bit, unsigned integers converted to floats,
    /// absolute values and exponentials. It also holds for products,
    /// quotients, sums, choices, multiply-adds, minima, maxima, square
    /// roots, reciprocal square roots, saturations and roundings of such
    /// values, and for a maximum with a positive constant. A constant costs
    /// nothing. Any other value costs one of `depth` levels, and the answer
    /// is false once they run out.
    pub fn never_negative(&self, value: Value, depth: u32) -> bool {
        if let Some(constant) = self.f32_value(value) {
            return !constant.is_nan() && constant.is_sign_positive();
        }
        let Some(depth) = depth.checked_sub(1) else {
            return false;
        };
        if *self.definition(self.type_of(value)) != TypeDef::Float {
            return false;
        }
        let sure = |operand: Value| self.never_negative(operand, depth);
        match self.op_of(value) {
            Some(&Op::Cast(Cast::UiToFp, _)) => true,
            Some(&Op::Cast(Cast::Bitcast, inner)) => {
                matches!(self.op_of(inner), Some(&Op::Cast(Cast::Bitcast, source)) if sure(source))
            }
            Some(
                &Op::Binary(Binary::FMul | Binary::FAdd | Binary::FDiv, a, b)
                | &Op::Select(_, a, b),
            ) => sure(a) && sure(b),
            Some(Op::Call(..)) => self.operation_never_negative(value, depth),
            _ => false,
        }
    }

    /// Whether the DXIL operation `call` never has its sign bit set when it
    /// is a number, with its operands checked to `depth` levels.
    fn operation_never_negative(&self, call: Value, depth: u32) -> bool {
        let Some((operation, operands)) = self.operation_call(call) else {
            return false;
        };
        let sure = |at: usize| {
            operands
                .get(at)
                .is_some_and(|&operand| self.never_negative(operand, depth))
        };
        let positive = || {
            operands.iter().any(|&operand| {
                self.f32_value(operand)
                    .is_some_and(|constant| constant > 0.0)
            })
        };
        match operation {
            Operation::FAbs | Operation::Exp => true,
            Operation::Saturate
            | Operation::Sqrt
            | Operation::Rsqrt
            | Operation::RoundNe
            | Operation::RoundNi
            | Operation::RoundPi
            | Operation::RoundZ => sure(0),
            Operation::FMad => sure(0) && sure(1) && sure(2),
            Operation::FMin => sure(0) && sure(1),
            Operation::FMax => sure(0) && sure(1) || positive(),
            _ => false,
        }
    }
}

/// The bound of the constant `k`: the least whole `b` with |`k`| at most
/// 2^`b`, but no less than -99; none for an infinity or NaN.
fn constant_bound(k: f32) -> Option<i32> {
    if !k.is_finite() {
        return None;
    }
    let bits = k.abs().to_bits();
    let exponent = i32::try_from(bits >> 23).ok()? - 127;
    Some((exponent + i32::from(bits & 0x007f_ffff != 0)).max(TINY))
}

/// `bound`, when it is below the limit.
fn kept(bound: i32) -> Option<i32> {
    (bound < LIMIT).then_some(bound)
}

#[cfg(test)]
mod tests {
    use crate::dxil::module::Op;
    use crate::dxil::op::Operation;
    use crate::dxil::tests::raw;
    use crate::dxil::{Binary, Block, Cast, Module, Predicate, Type, Value};

    /// How deep the legacy product looks.
    const DEPTH: u32 = 12;

    /// A module built in one block, with values nothing is known of.
    struct Built {
        /// The module.
        module: Module,
        /// Its one block.
        block: Block,
        /// The 32-bit float type.
        float: Type,
        /// A float read from memory.
        unknown: Value,
        /// A 32-bit integer read from memory, converted to a float.
        converted: Value,
    }

    impl Built {
        /// The module with its two values.
        fn new() -> Self {
            let mut module = Module::new();
            let block = module.block();
            let float = module.float();
            let int = module.int(32);
            let unknown = read(&mut module, block, float);
            let integer = read(&mut module, block, int);
            let converted = module.cast(block, Cast::SiToFp, integer, float);
            Self {
                module,
                block,
                float,
                unknown,
                converted,
            }
        }

        /// The float constant `k`.
        fn constant(&mut self, k: f32) -> Value {
            self.module.f32(k.to_bits())
        }

        /// `a op b`.
        fn binary(&mut self, op: Binary, a: Value, b: Value) -> Value {
            self.module.binary(self.block, op, a, b)
        }

        /// The DXIL operation `operation` of floats called with `operands`.
        fn call(&mut self, operation: Operation, operands: &[Value]) -> Value {
            let parameters = vec![self.float; operands.len()];
            let function = self
                .module
                .operation(operation, self.float, self.float, &parameters);
            self.module
                .call_operation(self.block, function, operation, operands)
        }

        /// The bound of `value` to the legacy product's depth.
        fn bound(&self, value: Value) -> Option<i32> {
            self.module.magnitude(value, DEPTH)
        }
    }

    /// A value of type `ty` read in `block` from memory of its own.
    fn read(module: &mut Module, block: Block, ty: Type) -> Value {
        let name = format!("memory{}", module.globals.len());
        let memory = module.global(&name, ty, 3, None);
        module.load(block, memory, false)
    }

    /// The float constant 2^`exponent`.
    fn power(exponent: u32) -> f32 {
        f32::from_bits((127 + exponent) << 23)
    }

    /// An integer constant gives its width and its bits as an unsigned
    /// number; anything else gives nothing.
    #[test]
    fn reads_integer_constants() {
        let mut built = Built::new();
        let module = &mut built.module;
        let int = module.int(32);
        let cases = [
            (module.bool(true), Some((1, 1))),
            (module.i8(0xff), Some((8, 0xff))),
            (module.i32(0x8000_0000), Some((32, 0x8000_0000))),
            (module.i64(u64::MAX), Some((64, u64::MAX))),
            (module.f32(0), None),
            (module.undef(int), None),
            (built.converted, None),
        ];
        for (value, expected) in cases {
            assert_eq!(module.unsigned_value(value), expected);
        }
    }

    /// A 32-bit float constant gives its number, as do the bits of a
    /// 32-bit integer constant taken as a float; other widths, unknown bits
    /// and other instructions give nothing.
    #[test]
    fn reads_float_constants() {
        let mut built = Built::new();
        let (block, float) = (built.block, built.float);
        let module = &mut built.module;
        let int = module.int(32);
        let double = module.double();
        let three = module.i32(3.0_f32.to_bits());
        let taken = raw(module, block, float, Op::Cast(Cast::Bitcast, three));
        let two = module.i64(2.0_f64.to_bits());
        let wide = raw(module, block, double, Op::Cast(Cast::Bitcast, two));
        let integer = read(module, block, int);
        let unknown = module.cast(block, Cast::Bitcast, integer, float);
        let cases = [
            (module.f32(1.5_f32.to_bits()), Some(1.5)),
            (taken, Some(3.0)),
            (module.f16(0x3c00), None),
            (module.f64(1.0_f64.to_bits()), None),
            (wide, None),
            (unknown, None),
            (built.unknown, None),
        ];
        for (value, expected) in cases {
            assert_eq!(module.f32_value(value), expected);
        }
        let nan = module.f32(f32::NAN.to_bits());
        assert!(module.f32_value(nan).is_some_and(f32::is_nan));
    }

    /// A constant's bound is the least whole power of two its magnitude
    /// does not pass, -99 at the least, and none for an infinity or NaN;
    /// it costs no depth, nor do integer bits taken as a float.
    #[test]
    fn bounds_constants() {
        let cases = [
            (1.0, Some(0)),
            (2.0, Some(1)),
            (3.0, Some(2)),
            (0.5, Some(-1)),
            (0.75, Some(0)),
            (-4.0, Some(2)),
            (-5.0, Some(3)),
            (0.0, Some(-99)),
            (-0.0, Some(-99)),
            (1e-30, Some(-99)),
            (f32::from_bits(28 << 23), Some(-99)),
            (f32::from_bits((28 << 23) + 1), Some(-98)),
            (f32::from_bits(1), Some(-99)),
            (f32::from_bits(0x4480_0001), Some(11)),
            (f32::MAX, Some(128)),
            (f32::INFINITY, None),
            (f32::NEG_INFINITY, None),
            (f32::NAN, None),
        ];
        let mut built = Built::new();
        for (k, bound) in cases {
            let constant = built.constant(k);
            assert_eq!(built.module.magnitude(constant, 0), bound, "{k:e}");
        }
        let (block, float) = (built.block, built.float);
        let bits = built.module.i32(6.0_f32.to_bits());
        let six = raw(
            &mut built.module,
            block,
            float,
            Op::Cast(Cast::Bitcast, bits),
        );
        assert_eq!(built.module.magnitude(six, 0), Some(3));
    }

    /// An integer converted to a float is bounded by 32, or by its width
    /// when wider, and the conversion costs a level; one converted to a
    /// half is not asked of.
    #[test]
    fn bounds_conversions() {
        let mut built = Built::new();
        let (block, float, converted) = (built.block, built.float, built.converted);
        let module = &mut built.module;
        let int = module.int(32);
        let short = module.int(16);
        let long = module.int(64);
        let half = module.half();
        let integer = read(module, block, int);
        let small = read(module, block, short);
        let large = read(module, block, long);
        let cases = [
            (module.cast(block, Cast::UiToFp, integer, float), Some(32)),
            (module.cast(block, Cast::UiToFp, small, float), Some(32)),
            (module.cast(block, Cast::SiToFp, large, float), Some(64)),
            (module.cast(block, Cast::UiToFp, small, half), None),
        ];
        for (value, bound) in cases {
            assert_eq!(module.magnitude(value, DEPTH), bound);
        }
        assert_eq!(module.magnitude(converted, 1), Some(32));
        assert_eq!(module.magnitude(converted, 0), None);
    }

    /// Which values are never negative: constants with a clear sign bit,
    /// unsigned integers converted to floats, absolute values, exponentials,
    /// and arithmetic on such values. Not -0, negative constants, NaN,
    /// signed integers converted to floats, differences, values read from
    /// memory, or anything but a constant once the depth runs out.
    #[test]
    fn never_negative_values() {
        let mut built = Built::new();
        let (block, float, unknown, converted) =
            (built.block, built.float, built.unknown, built.converted);
        let int = built.module.int(32);
        let integer = read(&mut built.module, block, int);
        let unsigned = built.module.cast(block, Cast::UiToFp, integer, float);
        let half = built.constant(0.5);
        let zero = built.constant(0.0);
        let product = built.binary(Binary::FMul, unsigned, half);
        let sum = built.binary(Binary::FAdd, product, unsigned);
        let quotient = built.binary(Binary::FDiv, sum, half);
        let difference = built.binary(Binary::FSub, unsigned, half);
        let magnitude = built.call(Operation::FAbs, &[unknown]);
        let exponential = built.call(Operation::Exp, &[unknown]);
        let root = built.call(Operation::Sqrt, &[sum]);
        let saturated = built.call(Operation::Saturate, &[product]);
        let saturated_read = built.call(Operation::Saturate, &[unknown]);
        let added = built.call(Operation::FMad, &[unsigned, half, magnitude]);
        let least = built.call(Operation::FMin, &[unsigned, exponential]);
        let above = built.call(Operation::FMax, &[unknown, half]);
        let above_zero = built.call(Operation::FMax, &[unknown, zero]);
        let condition = built.module.compare(block, Predicate::Olt, unknown, half);
        let chosen = built.module.select(block, condition, product, zero);
        let mixed = built.module.select(block, condition, product, unknown);
        let cases = [
            (half, true),
            (zero, true),
            (built.constant(f32::INFINITY), true),
            (built.constant(-0.0), false),
            (built.constant(-2.0), false),
            (built.constant(f32::NAN), false),
            (unsigned, true),
            (converted, false),
            (unknown, false),
            (product, true),
            (sum, true),
            (quotient, true),
            (difference, false),
            (magnitude, true),
            (exponential, true),
            (root, true),
            (saturated, true),
            (saturated_read, false),
            (added, true),
            (least, true),
            (above, true),
            (above_zero, false),
            (chosen, true),
            (mixed, false),
        ];
        for (at, (value, expected)) in cases.into_iter().enumerate() {
            assert_eq!(
                built.module.never_negative(value, DEPTH),
                expected,
                "case {at}"
            );
        }
        assert!(built.module.never_negative(half, 0));
        assert!(!built.module.never_negative(unsigned, 0));
    }

    /// A product's bound is the sum of its factors', a sum's or a
    /// difference's the larger + 1, each kept only below 126; other
    /// arithmetic has none.
    #[test]
    fn bounds_arithmetic() {
        let mut built = Built::new();
        let (x, unknown) = (built.converted, built.unknown);
        let half = built.constant(0.5);
        let tiny = built.constant(1e-30);
        let near = built.constant(power(61));
        let past = built.constant(power(62));
        let square = built.binary(Binary::FMul, x, x);
        let largest = built.binary(Binary::FMul, square, near);
        let cases = [
            (square, Some(64)),
            (built.binary(Binary::FMul, x, half), Some(31)),
            (built.binary(Binary::FMul, tiny, tiny), Some(-198)),
            (largest, Some(125)),
            (built.binary(Binary::FMul, square, past), None),
            (built.binary(Binary::FMul, square, square), None),
            (built.binary(Binary::FAdd, x, half), Some(33)),
            (built.binary(Binary::FSub, half, half), Some(0)),
            (built.binary(Binary::FAdd, largest, half), None),
            (built.binary(Binary::FMul, x, unknown), None),
            (built.binary(Binary::FDiv, x, x), None),
            (built.binary(Binary::FRem, x, half), None),
        ];
        for (value, bound) in cases {
            assert_eq!(built.bound(value), bound);
        }
    }

    /// A choice is bounded by the larger of its arms' bounds when both have
    /// one.
    #[test]
    fn bounds_choices() {
        let mut built = Built::new();
        let (block, x, unknown) = (built.block, built.converted, built.unknown);
        let half = built.constant(0.5);
        let module = &mut built.module;
        let condition = module.compare(block, Predicate::Olt, unknown, half);
        let cases = [
            (module.select(block, condition, x, half), Some(32)),
            (module.select(block, condition, half, x), Some(32)),
            (module.select(block, condition, x, unknown), None),
        ];
        for (value, bound) in cases {
            assert_eq!(built.bound(value), bound);
        }
    }

    /// A float taken as bits and back is bounded as the float, at the cost
    /// of one level; bits of anything else taken as a float are not.
    #[test]
    fn bounds_round_trips() {
        let mut built = Built::new();
        let (block, float, x) = (built.block, built.float, built.converted);
        let module = &mut built.module;
        let int = module.int(32);
        let bits = module.cast(block, Cast::Bitcast, x, int);
        let back = raw(module, block, float, Op::Cast(Cast::Bitcast, bits));
        let integer = read(module, block, int);
        let taken = module.cast(block, Cast::Bitcast, integer, float);
        let renamed = raw(module, block, int, Op::Cast(Cast::Bitcast, integer));
        let twice = raw(module, block, float, Op::Cast(Cast::Bitcast, renamed));
        assert_eq!(module.magnitude(back, 2), Some(32));
        assert_eq!(module.magnitude(back, 1), None);
        assert_eq!(module.magnitude(taken, DEPTH), None);
        assert_eq!(module.magnitude(twice, DEPTH), None);
    }

    /// The DXIL operations the bound looks into, each with an argument
    /// that has a bound and one that has none or passes the limit; other
    /// operations have none.
    #[test]
    fn bounds_operations() {
        let mut built = Built::new();
        let (x, unknown) = (built.converted, built.unknown);
        let half = built.constant(0.5);
        let small = built.constant(0.001);
        let infinity = built.constant(f32::INFINITY);
        let near = built.constant(power(61));
        let square = built.binary(Binary::FMul, x, x);
        let largest = built.binary(Binary::FMul, square, near);
        let cases = [
            (built.call(Operation::Saturate, &[unknown]), Some(0)),
            (built.call(Operation::FAbs, &[x]), Some(32)),
            (built.call(Operation::FAbs, &[unknown]), None),
            (built.call(Operation::Frc, &[x]), Some(0)),
            (built.call(Operation::Cos, &[square]), Some(0)),
            (built.call(Operation::Sin, &[unknown]), None),
            (built.call(Operation::Sin, &[infinity]), None),
            (built.call(Operation::RoundNe, &[x]), Some(33)),
            (built.call(Operation::RoundNi, &[half]), Some(0)),
            (built.call(Operation::RoundPi, &[small]), Some(0)),
            (built.call(Operation::RoundZ, &[largest]), None),
            (built.call(Operation::FMad, &[x, x, half]), Some(65)),
            (built.call(Operation::FMad, &[half, x, square]), Some(65)),
            (built.call(Operation::FMad, &[square, near, x]), None),
            (built.call(Operation::FMad, &[x, unknown, x]), None),
            (built.call(Operation::FMax, &[x, half]), Some(32)),
            (built.call(Operation::FMin, &[half, square]), Some(64)),
            (built.call(Operation::FMax, &[x, unknown]), None),
            (built.call(Operation::Sqrt, &[x]), None),
            (built.call(Operation::Exp, &[half]), None),
        ];
        for (value, bound) in cases {
            assert_eq!(built.bound(value), bound);
        }
    }

    /// A maximum of a minimum, or a minimum of a maximum, each taking a
    /// float constant, is a clamp bounded by the larger of the two
    /// constants' bounds whatever is clamped; the outer constant may be
    /// either operand, and the inner one is the first of the two, second
    /// first, that has a bound.
    #[test]
    fn bounds_clamps() {
        let mut built = Built::new();
        let unknown = built.unknown;
        let [zero, two, four, minus_eight, nan, infinity] =
            [0.0, 2.0, 4.0, -8.0, f32::NAN, f32::INFINITY].map(|k| built.constant(k));
        let below_four = built.call(Operation::FMin, &[unknown, four]);
        let four_first = built.call(Operation::FMin, &[four, unknown]);
        let above = built.call(Operation::FMax, &[unknown, minus_eight]);
        let past_nan = built.call(Operation::FMin, &[nan, four]);
        let before_nan = built.call(Operation::FMin, &[four, nan]);
        let open = built.call(Operation::FMin, &[unknown, infinity]);
        let same = built.call(Operation::FMax, &[unknown, four]);
        let neither = built.call(Operation::FMin, &[unknown, unknown]);
        let cases = [
            (built.call(Operation::FMax, &[below_four, zero]), Some(2)),
            (built.call(Operation::FMax, &[zero, below_four]), Some(2)),
            (built.call(Operation::FMax, &[four_first, zero]), Some(2)),
            (built.call(Operation::FMin, &[above, two]), Some(3)),
            (built.call(Operation::FMax, &[past_nan, zero]), Some(2)),
            (built.call(Operation::FMax, &[before_nan, zero]), Some(2)),
            (built.call(Operation::FMax, &[below_four, infinity]), None),
            (built.call(Operation::FMax, &[open, zero]), None),
            (built.call(Operation::FMax, &[same, zero]), None),
            (built.call(Operation::FMax, &[neither, zero]), None),
        ];
        for (value, bound) in cases {
            assert_eq!(built.bound(value), bound);
        }
    }

    /// Every value but a constant costs a level: a chain one longer than
    /// the depth has no bound.
    #[test]
    fn stops_at_the_depth() {
        let mut built = Built::new();
        let mut value = built.converted;
        for _ in 1..DEPTH {
            value = built.call(Operation::FAbs, &[value]);
        }
        assert_eq!(built.module.magnitude(value, DEPTH), Some(32));
        assert_eq!(built.module.magnitude(value, DEPTH - 1), None);
        let mut value = built.constant(2.0);
        for _ in 0..DEPTH {
            value = built.call(Operation::FAbs, &[value]);
        }
        assert_eq!(built.module.magnitude(value, DEPTH), Some(1));
        assert_eq!(built.module.magnitude(value, DEPTH - 1), None);
    }

    /// Reads, integers, halves, doubles, phis and conversions between
    /// floats have no bound.
    #[test]
    fn knows_nothing_else() {
        let mut built = Built::new();
        let (block, float) = (built.block, built.float);
        let half = built.module.half();
        let one = built.module.f16(0x3c00);
        let function = built.module.operation(Operation::FAbs, half, half, &[half]);
        let module = &mut built.module;
        let double = module.double();
        let int = module.int(32);
        let short = read(module, block, half);
        let integer = read(module, block, int);
        let widened = module.cast(block, Cast::FpExt, short, float);
        let wide = module.cast(block, Cast::SiToFp, integer, double);
        let cases = [
            built.unknown,
            integer,
            widened,
            module.binary(block, Binary::FMul, wide, wide),
            module.phi(block, float),
            module.call_operation(block, function, Operation::FAbs, &[one]),
        ];
        for value in cases {
            assert_eq!(module.magnitude(value, DEPTH), None);
        }
    }
}
