//! The greatest number a 32-bit integer the lowering builds can hold,
//! unsigned, whatever the program reads: from constants, the thread's ids
//! in its group and the lane's index in its wave, through arithmetic that
//! cannot wrap. The answers read what is built and change nothing.

use super::module::{Binary, Cast, Module, Op, Value};
use super::op::Operation;

/// The greatest 32-bit number.
const ALL: u64 = 0xFFFF_FFFF;

/// The most lanes a host wave has.
const LANES: u64 = 128;

/// The operations whose results the greatest number looks into.
const LOOKED: [Operation; 5] = [
    Operation::ThreadIdInGroup,
    Operation::FlattenedThreadIdInGroup,
    Operation::WaveGetLaneIndex,
    Operation::UMin,
    Operation::UMax,
];

impl Module {
    /// The greatest number the 32-bit integer `value` holds, unsigned,
    /// whatever the program reads, in a group of `threads` where it has
    /// one, or none. A constant is answered at once; any other value costs
    /// one of `depth` levels and has none once they are used up. A
    /// thread's id in its group is below the group's threads along its
    /// axis and its flat id below them all; a lane's index is below 128. A
    /// sum, a product and a shift left by a constant are bounded by their
    /// operands' where they cannot wrap; an `and` or unsigned minimum by
    /// the lesser bound it has; an `or` or `xor` by the greater's bits all
    /// set; a shift right or quotient by a constant by the bound, or any
    /// number where there is none, shifted or divided; a remainder by a
    /// constant below it; a choice or unsigned maximum by the greater; a
    /// narrower integer widened by its width. Past 32 bits, or for
    /// anything else, there is none: a phi among them, as the lowering
    /// fills a loop's phis after their uses.
    pub fn greatest(&self, value: Value, threads: Option<[u32; 3]>, depth: u32) -> Option<u64> {
        if let Some((width, bits)) = self.unsigned_value(value) {
            return (width == 32).then_some(bits);
        }
        let depth = depth.checked_sub(1)?;
        if self.width_of(value)? != 32 {
            return None;
        }
        let bound = |operand: Value| self.greatest(operand, threads, depth);
        let most = match self.op_of(value)? {
            &Op::Binary(Binary::Add, a, b) => bound(a)? + bound(b)?,
            &Op::Binary(Binary::Mul, a, b) => bound(a)?.checked_mul(bound(b)?)?,
            &Op::Binary(Binary::Shl, a, b) => bound(a)? << self.shift(b)?,
            &Op::Binary(Binary::LShr, a, b) => bound(a).unwrap_or(ALL) >> self.shift(b)?,
            &Op::Binary(Binary::UDiv, a, b) => bound(a).unwrap_or(ALL) / self.divisor(b)?,
            &Op::Binary(Binary::URem, a, b) => bound(a).unwrap_or(ALL).min(self.divisor(b)? - 1),
            &Op::Binary(Binary::And, a, b) => lesser(bound(a), bound(b))?,
            &Op::Binary(Binary::Or | Binary::Xor, a, b) => filled(bound(a)?.max(bound(b)?)),
            &Op::Select(_, a, b) => bound(a)?.max(bound(b)?),
            &Op::Cast(Cast::ZExt, source) => (1 << self.width_of(source)?) - 1,
            Op::Call(..) => self.operation_greatest(value, threads, depth)?,
            _ => return None,
        };
        (most <= ALL).then_some(most)
    }

    /// The greatest number `call`, a call of a DXIL operation, gives, its
    /// operands asked to `depth`, in a group of `threads` where it has one.
    fn operation_greatest(
        &self,
        call: Value,
        threads: Option<[u32; 3]>,
        depth: u32,
    ) -> Option<u64> {
        let Op::Call(_, arguments) = self.op_of(call)? else {
            return None;
        };
        let (&code, operands) = arguments.split_first()?;
        let code = self.int_value(code)?;
        let operation = LOOKED
            .into_iter()
            .find(|&operation| operation as i64 == code)?;
        let bound = |at: usize| self.greatest(*operands.get(at)?, threads, depth);
        let below = |count: u32| u64::from(count.max(1)) - 1;
        match operation {
            Operation::ThreadIdInGroup => {
                let (_, axis) = self.unsigned_value(*operands.first()?)?;
                let count = *threads?.get(usize::try_from(axis).ok()?)?;
                Some(below(count))
            }
            Operation::FlattenedThreadIdInGroup => {
                Some(below(threads?.iter().map(|&count| count.max(1)).product()))
            }
            Operation::WaveGetLaneIndex => Some(LANES - 1),
            Operation::UMin => lesser(bound(0), bound(1)),
            _ => Some(bound(0)?.max(bound(1)?)),
        }
    }

    /// The constant `value` holds, when it is a 32-bit one below 32.
    fn shift(&self, value: Value) -> Option<u64> {
        match self.unsigned_value(value)? {
            (32, by) if by < 32 => Some(by),
            _ => None,
        }
    }

    /// The constant `value` holds, when it is a 32-bit one above 0.
    fn divisor(&self, value: Value) -> Option<u64> {
        match self.unsigned_value(value)? {
            (32, by) if by > 0 => Some(by),
            _ => None,
        }
    }
}

/// The lesser of the bounds there are; none where there is neither.
fn lesser(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (one, None) | (None, one) => one,
    }
}

/// `most` with every bit below its highest set.
const fn filled(most: u64) -> u64 {
    (most + 1).next_power_of_two() - 1
}

#[cfg(test)]
mod tests {
    use crate::dxil::op::Operation;
    use crate::dxil::{Binary, Block, Cast, Module, Predicate, Type, Value};

    /// How deep the bound looks.
    const DEPTH: u32 = 12;

    /// The group the thread ids are of.
    const GROUP: [u32; 3] = [64, 2, 1];

    /// A module built in one block, with an integer nothing is known of.
    struct Built {
        /// The module.
        module: Module,
        /// Its one block.
        block: Block,
        /// The 32-bit integer type.
        int: Type,
        /// A 32-bit integer read from memory.
        unknown: Value,
    }

    impl Built {
        /// The module with its unknown integer.
        fn new() -> Self {
            let mut module = Module::new();
            let block = module.block();
            let int = module.int(32);
            let unknown = read(&mut module, block, int);
            Self {
                module,
                block,
                int,
                unknown,
            }
        }

        /// The 32-bit constant `k`.
        fn constant(&mut self, k: u32) -> Value {
            self.module.i32(k)
        }

        /// `a op b`.
        fn binary(&mut self, op: Binary, a: Value, b: Value) -> Value {
            self.module.binary(self.block, op, a, b)
        }

        /// `a op k`.
        fn by(&mut self, op: Binary, a: Value, k: u32) -> Value {
            let k = self.constant(k);
            self.binary(op, a, k)
        }

        /// The DXIL operation `operation` of 32-bit integers called with
        /// `operands`.
        fn call(&mut self, operation: Operation, operands: &[Value]) -> Value {
            let parameters = vec![self.int; operands.len()];
            let function = self
                .module
                .operation(operation, self.int, self.int, &parameters);
            self.module
                .call_operation(self.block, function, operation, operands)
        }

        /// The thread's id along `axis`.
        fn id(&mut self, axis: u32) -> Value {
            let axis = self.constant(axis);
            self.call(Operation::ThreadIdInGroup, &[axis])
        }

        /// The greatest number of `value` in [`GROUP`].
        fn most(&self, value: Value) -> Option<u64> {
            self.module.greatest(value, Some(GROUP), DEPTH)
        }
    }

    /// A value of type `ty` read in `block` from memory of its own.
    fn read(module: &mut Module, block: Block, ty: Type) -> Value {
        let name = format!("memory{}", module.globals.len());
        let memory = module.global(&name, ty, 3, None);
        module.load(block, memory, false)
    }

    /// Constants are their own bound, read as unsigned; the thread's ids
    /// are below the group's threads, its flat id below all of them, and
    /// a lane's index below 128; ids have none without a group.
    #[test]
    fn bounds_constants_and_ids() {
        let mut built = Built::new();
        let seven = built.constant(7);
        let minus_one = built.constant(u32::MAX);
        let x = built.id(0);
        let y = built.id(1);
        let flat = built.call(Operation::FlattenedThreadIdInGroup, &[]);
        let lane = built.call(Operation::WaveGetLaneIndex, &[]);
        let cases = [
            (seven, 7),
            (minus_one, 0xFFFF_FFFF),
            (x, 63),
            (y, 1),
            (flat, 127),
            (lane, 127),
        ];
        for (value, most) in cases {
            assert_eq!(built.most(value), Some(most));
        }
        assert_eq!(built.module.greatest(x, None, DEPTH), None);
        assert_eq!(built.module.greatest(lane, None, DEPTH), Some(127));
    }

    /// Arithmetic on bounded values is bounded where it cannot wrap; a
    /// mask, a shift right, a quotient or a remainder bounds a value with
    /// none.
    #[test]
    fn bounds_arithmetic() {
        let mut built = Built::new();
        let unknown = built.unknown;
        let x = built.id(0);
        let bytes = built.by(Binary::Shl, x, 2);
        let past = built.by(Binary::Add, bytes, 12);
        let strided = built.by(Binary::Mul, x, 12);
        let masked = built.by(Binary::And, unknown, 0xFF);
        let raised_bit = built.by(Binary::Or, x, 0x100);
        let flipped = built.by(Binary::Xor, x, 1);
        let top = built.by(Binary::LShr, unknown, 24);
        let quotient = built.by(Binary::UDiv, unknown, 0x0100_0000);
        let rest = built.by(Binary::URem, unknown, 48);
        let three_hundred = built.constant(300);
        let condition = built
            .module
            .compare(built.block, Predicate::ULt, unknown, x);
        let chosen = built
            .module
            .select(built.block, condition, x, three_hundred);
        let thousand = built.constant(1000);
        let least = built.call(Operation::UMin, &[unknown, thousand]);
        let five = built.constant(5);
        let most = built.call(Operation::UMax, &[x, five]);
        let cases = [
            (bytes, 252),
            (past, 264),
            (strided, 756),
            (masked, 255),
            (raised_bit, 0x1FF),
            (flipped, 63),
            (top, 255),
            (quotient, 255),
            (rest, 47),
            (chosen, 300),
            (least, 1000),
            (most, 63),
        ];
        for (value, bound) in cases {
            assert_eq!(built.most(value), Some(bound));
        }
    }

    /// A narrower integer widened is bounded by its width.
    #[test]
    fn bounds_widened_integers() {
        let mut built = Built::new();
        let (block, int) = (built.block, built.int);
        let byte_type = built.module.int(8);
        let byte = read(&mut built.module, block, byte_type);
        let widened = built.module.cast(block, Cast::ZExt, byte, int);
        let seven = built.constant(7);
        let compared = built
            .module
            .compare(block, Predicate::ULt, built.unknown, seven);
        let bit = built.module.cast(block, Cast::ZExt, compared, int);
        assert_eq!(built.most(widened), Some(255));
        assert_eq!(built.most(bit), Some(1));
    }

    /// What can wrap, what reads memory, a shift by a value that is not a
    /// constant below 32, a division by 0 and a phi have no bound, nor
    /// has a chain one longer than the depth.
    #[test]
    fn knows_nothing_else() {
        let mut built = Built::new();
        let unknown = built.unknown;
        let x = built.id(0);
        let one = built.by(Binary::Add, unknown, 1);
        let low = built.by(Binary::And, unknown, 0xFFFF);
        let raised = built.by(Binary::Shl, low, 20);
        let wide = built.by(Binary::And, unknown, 0xF_FFFF);
        let product = built.by(Binary::Mul, wide, 0x1_0000);
        let shifted = built.binary(Binary::Shl, x, x);
        let far = built.by(Binary::Shl, x, 32);
        let divided = built.by(Binary::UDiv, unknown, 0);
        let difference = built.by(Binary::Sub, x, 1);
        let phi = built.module.phi(built.block, built.int);
        let cases = [
            unknown, one, raised, product, shifted, far, divided, difference, phi,
        ];
        for value in cases {
            assert_eq!(built.most(value), None);
        }
        let mut value = x;
        for _ in 1..DEPTH {
            value = built.by(Binary::Add, value, 1);
        }
        assert_eq!(built.most(value), Some(63 + u64::from(DEPTH) - 1));
        assert_eq!(built.module.greatest(value, Some(GROUP), DEPTH - 1), None);
    }
}
