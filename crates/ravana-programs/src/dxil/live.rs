//! What instructions do besides giving their values, and which of them
//! matter: those that write in reached blocks, the values those blocks'
//! terminators read, and everything those read. The rest are left out when
//! the module is written, and do not count towards what it declares it
//! uses.

use super::module::{Attributes, Module, Op, Terminator, Value};

/// What an instruction does besides giving its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Effect {
    /// Nothing: its value follows from its operands.
    Pure,
    /// It reads memory a write may change.
    Reads,
    /// Its value depends on the lanes that run it.
    Lanes,
    /// It writes, or does something else that must stay.
    Writes,
}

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
    /// What calling `function` does: nothing when it reads nothing, nor
    /// when it reads a constant buffer or a resource's size; a wave or quad
    /// operation's value depends on the lanes; the other operations that
    /// only read, read; the rest write.
    fn call_effect(&self, function: Value) -> Effect {
        let Some(function) = (match function {
            Value::Function(at) => self.functions.get(at as usize),
            _ => None,
        }) else {
            return Effect::Writes;
        };
        let class = function
            .name
            .strip_prefix("dx.op.")
            .unwrap_or(&function.name);
        let wave = class.starts_with("wave");
        match function.attributes {
            Attributes::ReadNone => Effect::Pure,
            Attributes::ReadOnly
                if class.starts_with("cbufferLoadLegacy") || class.starts_with("getDimensions") =>
            {
                Effect::Pure
            }
            Attributes::ReadOnly if wave => Effect::Lanes,
            Attributes::ReadOnly => Effect::Reads,
            _ if wave || class.starts_with("quad") => Effect::Lanes,
            Attributes::None | Attributes::NoUnwind | Attributes::NoDuplicate => Effect::Writes,
        }
    }

    /// Whether `pointer` addresses a constant table, or an element of one.
    fn in_table(&self, pointer: Value) -> bool {
        let base = match self.op_of(pointer) {
            Some(&Op::Element(_, base, _)) => base,
            _ => pointer,
        };
        matches!(base, Value::Global(at) if self.globals.get(at as usize).is_some_and(|global| global.constant))
    }

    /// What `op` does besides giving its value: arithmetic, conversions,
    /// comparisons, choices, fields, addresses and loads from constant
    /// tables nothing; other loads and stack memory read; stores and
    /// atomics write; a phi's value depends on the edge the lanes came by;
    /// a call does what its function does.
    pub(crate) fn effect(&self, op: &Op) -> Effect {
        match op {
            Op::Binary(..)
            | Op::Cast(..)
            | Op::Compare(..)
            | Op::Select(..)
            | Op::Extract(..)
            | Op::Element(..) => Effect::Pure,
            &Op::Load(pointer, _) if self.in_table(pointer) => Effect::Pure,
            Op::Load(..) | Op::Alloca(..) => Effect::Reads,
            Op::Store(..) | Op::Atomic(..) | Op::CompareExchange(..) => Effect::Writes,
            Op::Phi(_) => Effect::Lanes,
            &Op::Call(function, _) => self.call_effect(function),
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
                if self.effect(&self.instructions[at as usize].op) == Effect::Writes {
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
    use super::Effect;
    use crate::dxil::module::Terminator;
    use crate::dxil::op::Operation;
    use crate::dxil::{Binary, Block, Module, Predicate, Value};
    use crate::encode::Random;

    /// The index of instruction `value`.
    fn index(value: Value) -> usize {
        match value {
            Value::Instruction(at) => at as usize,
            _ => usize::MAX,
        }
    }

    /// The instructions that matter, found by sweeping all of them until
    /// nothing changes.
    fn fixpoint(module: &Module) -> Vec<bool> {
        let mut live = vec![false; module.instructions.len()];
        for block in module.layout() {
            let data = &module.blocks[block];
            for &at in &data.instructions {
                if module.effect(&module.instructions[at as usize].op) == Effect::Writes {
                    live[at as usize] = true;
                }
            }
            if let Some(Terminator::Branch(Value::Instruction(at), ..)) = data.terminator {
                live[at as usize] = true;
            }
        }
        loop {
            let mut changed = false;
            for at in 0..live.len() {
                if !live[at] {
                    continue;
                }
                module.instructions[at].op.for_each_operand(|value| {
                    if let Value::Instruction(read) = value
                        && !live[read as usize]
                    {
                        live[read as usize] = true;
                        changed = true;
                    }
                });
            }
            if !changed {
                return live;
            }
        }
    }

    /// The shared-memory place of register `at`.
    fn place(module: &mut Module, block: Block, shared: Value, at: usize) -> Value {
        let zero = module.i32(0);
        let index = module.i32(u32::try_from(at).unwrap());
        module.element(block, shared, &[zero, index])
    }

    /// A structured program of `registers` values read from shared memory,
    /// then `diamonds` choices between two arms that each change some of
    /// them, joined by phis, then stores of some of them.
    fn structured(random: &mut Random, registers: usize, diamonds: usize) -> Module {
        let mut module = Module::new();
        let int = module.int(32);
        let array = module.array(64, int);
        let shared = module.global("lds", array, 3, None);
        module.entry("main");
        let mut block = module.block();
        let mut values: Vec<Value> = (0..registers)
            .map(|at| {
                let place = place(&mut module, block, shared, at);
                module.load(block, place, false)
            })
            .collect();
        let operations = [Binary::Add, Binary::Mul, Binary::Xor, Binary::Or];
        for _ in 0..diamonds {
            let tested = values[random.below(registers)];
            let bound = module.i32(random.below(100_u32));
            let condition = module.compare(block, Predicate::ULt, tested, bound);
            let (yes, no, join) = (module.block(), module.block(), module.block());
            module.branch(block, condition, yes, no);
            let mut arms = [values.clone(), values.clone()];
            for (arm, side) in arms.iter_mut().zip([yes, no]) {
                for _ in 0..random.below(4_usize) {
                    let source = arm[random.below(registers)];
                    let constant = module.i32(random.below(1000_u32) + 2);
                    let operation = random.pick(&operations);
                    arm[random.below(registers)] = module.binary(side, operation, source, constant);
                }
                module.jump(side, join);
            }
            for at in 0..registers {
                if arms[0][at] != arms[1][at] {
                    let phi = module.phi(join, int);
                    module.incoming(phi, arms[0][at], yes);
                    module.incoming(phi, arms[1][at], no);
                    values[at] = phi;
                }
            }
            block = join;
        }
        for (at, &value) in values.iter().enumerate() {
            if random.below(2_u32) == 0 {
                let place = place(&mut module, block, shared, at);
                module.store(block, place, value);
            }
        }
        module.ret(block);
        module
    }

    /// On structured programs of 1 to 16 registers and 0 to 40 diamonds,
    /// the worklist finds what sweeping to a fixed point finds.
    #[test]
    fn matches_the_fixpoint() {
        let mut random = Random(0x5EED_11FE);
        for registers in 1..=16 {
            for diamonds in 0..=40 {
                let module = structured(&mut random, registers, diamonds);
                assert_eq!(
                    module.live(),
                    fixpoint(&module),
                    "{registers} registers, {diamonds} diamonds"
                );
            }
        }
    }

    /// A phi something reads is live; one nothing reads, and two that only
    /// read each other, are not.
    #[test]
    fn keeps_read_phis_only() {
        let mut module = Module::new();
        let int = module.int(32);
        let array = module.array(4, int);
        let shared = module.global("lds", array, 3, None);
        module.entry("main");
        let [entry, header, latch, exit] = [(); 4].map(|()| module.block());
        let place = place(&mut module, entry, shared, 0);
        let start = module.load(entry, place, false);
        module.jump(entry, header);
        let [read, unread, first, second] = [(); 4].map(|()| module.phi(header, int));
        let one = module.i32(1);
        let next = module.binary(header, Binary::Add, read, one);
        let ten = module.i32(10);
        let again = module.compare(header, Predicate::ULt, next, ten);
        module.branch(header, again, latch, exit);
        module.jump(latch, header);
        for (phi, looped) in [
            (read, next),
            (unread, start),
            (first, second),
            (second, first),
        ] {
            module.incoming(phi, start, entry);
            module.incoming(phi, looped, latch);
        }
        module.store(exit, place, read);
        module.ret(exit);
        let live = module.live();
        assert!(live[index(read)]);
        assert!(!live[index(unread)]);
        assert!(!live[index(first)]);
        assert!(!live[index(second)]);
    }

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
        assert!(live[index(used)]);
        assert!(!live[index(unused)]);
        assert!(live[index(unknown)]);
    }

    /// The effect of the instruction `value`.
    fn effect_of(module: &Module, value: Value) -> Effect {
        module.effect(&module.instructions[index(value)].op)
    }

    /// Calls take their effects from their functions' attributes and
    /// classes, and loads from constant tables do nothing.
    #[test]
    fn classifies_effects() {
        let mut module = Module::new();
        let block = module.block();
        let int = module.int(32);
        let void = module.void();
        let row = module.row_type(int);
        let handle = module.handle_type();
        let zero = module.i32(0);
        let undef = module.undef(handle);
        let calls = [
            (
                Operation::UMin,
                int,
                &[int, int][..],
                &[zero, zero][..],
                Effect::Pure,
            ),
            (
                Operation::CBufferLoadLegacy,
                row,
                &[handle, int],
                &[undef, zero],
                Effect::Pure,
            ),
            (Operation::WaveGetLaneIndex, int, &[], &[], Effect::Lanes),
            (
                Operation::WaveReadLaneFirst,
                int,
                &[int],
                &[zero],
                Effect::Lanes,
            ),
            (
                Operation::QuadOp,
                int,
                &[int, int],
                &[zero, zero],
                Effect::Lanes,
            ),
            (
                Operation::RawBufferLoad,
                row,
                &[handle, int],
                &[undef, zero],
                Effect::Reads,
            ),
            (Operation::Barrier, void, &[int], &[zero], Effect::Writes),
            (Operation::Discard, void, &[int], &[zero], Effect::Writes),
        ];
        for (operation, result, parameters, arguments, effect) in calls {
            let function = module.operation(operation, int, result, parameters);
            let call = module.call_operation(block, function, operation, arguments);
            assert_eq!(effect_of(&module, call), effect, "{operation:?}");
        }
        let array = module.array(4, int);
        let data = module.data(array, &[1, 2, 3, 4]);
        let table = module.global("table", array, 0, Some(data));
        let shared = module.global("lds", array, 3, None);
        for (global, effect) in [(table, Effect::Pure), (shared, Effect::Reads)] {
            let place = module.element(block, global, &[zero, zero]);
            let load = module.load(block, place, false);
            assert_eq!(effect_of(&module, load), effect);
        }
        let phi = module.phi(block, int);
        assert_eq!(effect_of(&module, phi), Effect::Lanes);
    }
}
