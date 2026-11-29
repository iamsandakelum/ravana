//! Which instructions matter: those with effects in reached blocks, the
//! values those blocks' terminators read, and everything those read. The
//! rest are left out when the module is written, and do not count towards
//! what it declares it uses.

use super::module::{Attributes, Module, Op, Terminator, Value};
use super::op::Operation;

/// The operations that only read the wave: kept for their attributes'
/// sake, but without effects once their results go unused.
const WAVE_READS: [Operation; 7] = [
    Operation::WaveActiveBallot,
    Operation::WaveReadLaneAt,
    Operation::WaveReadLaneFirst,
    Operation::QuadReadLaneAt,
    Operation::QuadOp,
    Operation::WaveAllBitCount,
    Operation::WavePrefixBitCount,
];

impl Op {
    /// Calls `visit` with every value operand.
    pub(crate) fn for_each_operand(&self, mut visit: impl FnMut(Value)) {
        match self {
            Self::Binary(_, a, b)
            | Self::Compare(_, a, b)
            | Self::Store(a, b)
            | Self::Atomic(_, a, b) => {
                visit(*a);
                visit(*b);
            }
            Self::Cast(_, value) | Self::Load(value, _) | Self::Extract(value, _) => visit(*value),
            Self::Select(a, b, c) | Self::CompareExchange(a, b, c) => {
                visit(*a);
                visit(*b);
                visit(*c);
            }
            Self::Phi(incoming) => {
                for &(value, _) in incoming {
                    visit(value);
                }
            }
            Self::Call(function, arguments) => {
                visit(*function);
                for &argument in arguments {
                    visit(argument);
                }
            }
            Self::Element(_, pointer, indices) => {
                visit(*pointer);
                for &index in indices {
                    visit(index);
                }
            }
            Self::Alloca(_, count) => visit(*count),
        }
    }
}

impl Module {
    /// Whether `op` does something beyond giving its value.
    fn has_effect(&self, op: &Op) -> bool {
        match op {
            Op::Call(Value::Function(function), arguments) => {
                match self.functions[*function as usize].attributes {
                    Attributes::ReadNone | Attributes::ReadOnly => false,
                    Attributes::NoUnwind => !arguments.first().is_some_and(|&code| {
                        self.int_value(code).is_some_and(|code| {
                            WAVE_READS
                                .iter()
                                .any(|&operation| i64::from(operation as u32) == code)
                        })
                    }),
                    Attributes::None
                    | Attributes::NoDuplicate
                    | Attributes::FlushDenormals
                    | Attributes::FlushDenormalsWithHelpers => true,
                }
            }
            Op::Store(..) | Op::Atomic(..) | Op::CompareExchange(..) | Op::Call(..) => true,
            _ => false,
        }
    }

    /// Per instruction, whether it matters.
    pub(crate) fn live(&self) -> Vec<bool> {
        let mut live = vec![false; self.instructions.len()];
        let mut pending: Vec<u32> = Vec::new();
        let reach = |value: Value, pending: &mut Vec<u32>| {
            if let Value::Instruction(at) = value {
                pending.push(at);
            }
        };
        for block in self.layout() {
            let data = &self.blocks[block];
            for &at in &data.instructions {
                if self.has_effect(&self.instructions[at as usize].op) {
                    pending.push(at);
                }
            }
            match &data.terminator {
                Some(Terminator::Branch(condition, ..)) => reach(*condition, &mut pending),
                Some(Terminator::Switch(value, ..)) => reach(*value, &mut pending),
                _ => {}
            }
        }
        while let Some(at) = pending.pop() {
            let Some(slot) = live.get_mut(at as usize) else {
                continue;
            };
            if *slot {
                continue;
            }
            *slot = true;
            self.instructions[at as usize]
                .op
                .for_each_operand(|value| reach(value, &mut pending));
        }
        live
    }
}

#[cfg(test)]
mod tests {
    use crate::dxil::{Binary, Module, Value};

    /// An unused result is dead; a stored one is live with what it reads.
    #[test]
    fn finds_live_instructions() {
        let mut module = Module::new();
        let block = module.block();
        let int = module.int(32);
        let pointer = module.alloca(block, int);
        let unknown = module.load(block, pointer, true);
        let one = module.i32(1);
        let unused = module.binary(block, Binary::Mul, unknown, unknown);
        let used = module.binary(block, Binary::Add, unknown, one);
        module.store(block, pointer, used);
        module.ret(block);
        let live = module.live();
        let index = |value| match value {
            Value::Instruction(at) => at as usize,
            _ => usize::MAX,
        };
        assert!(live[index(used)]);
        assert!(!live[index(unused)]);
        assert!(live[index(unknown)]);
    }
}
