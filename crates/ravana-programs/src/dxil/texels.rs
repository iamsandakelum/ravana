//! Texel loads read as integers where a body uses their channels as
//! integers alone, under the compatibility layer that runs Windows
//! programs on Linux. The translation reads every typed view as four
//! floats and keeps each channel's bits, as the console's loads give a
//! register a texel's bits whatever its view's format; the D3D12-to-Vulkan
//! layer declares such a view's image as one of floats, which a Vulkan
//! driver may read from a view of an integer format as floats made of the
//! integers, where Direct3D 12's drivers give the bits. A load whose
//! channels are only ever used as integers reads them as four 32-bit
//! unsigned integers through the same view declared so, which gives an
//! integer view's texels as they are. On Direct3D 12 both give a texel's
//! bits.

use std::collections::HashMap;

use super::module::{Binary, Cast, Constant, Instruction, Module, Op, Value};
use super::op::Operation;
use super::pairs::operation_code;

#[cfg(test)]
mod tests;

/// The element of a typed view read as integers: four 32-bit unsigned
/// integers.
const FOUR_U32: i64 = 0x405;

/// The element of a typed view read as floats: four 32-bit floats.
const FOUR_FLOATS: i64 = 0x409;

/// The operations that keep a value's bits in memory, whatever it means.
const KEEPING: [Operation; 5] = [
    Operation::RawBufferStore,
    Operation::BufferStore,
    Operation::TextureStore,
    Operation::AtomicBinOp,
    Operation::AtomicCompareExchange,
];

/// The operations that give a lane the bits a lane's value holds.
const PASSING: [Operation; 6] = [
    Operation::WaveReadLaneAt,
    Operation::WaveReadLaneFirst,
    Operation::WaveActiveOp,
    Operation::WavePrefixOp,
    Operation::QuadReadLaneAt,
    Operation::QuadOp,
];

/// How a use takes an integer value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Taken {
    /// As an integer.
    Integer,
    /// As its bits, passed on in the user's own value.
    Passed,
    /// As its bits, kept in memory.
    Kept,
    /// As a float's bits, or in a way not known.
    Other,
}

impl Module {
    /// Has each typed texel load through a view declared as four floats,
    /// whose channels the body uses as integers somewhere and never as
    /// floats, read them as four 32-bit unsigned integers through the view
    /// declared so. Whether it changed any.
    pub(crate) fn integer_loads(&mut self) -> bool {
        let loads: Vec<u32> = self
            .blocks
            .iter()
            .flat_map(|block| block.instructions.iter().copied())
            .filter(|&at| {
                operation_code(self, at) == Some(Operation::TextureLoad as u32)
                    && self.reads_floats(at)
            })
            .collect();
        if loads.is_empty() {
            return false;
        }
        let users = self.users();
        let mut changed = false;
        for load in loads {
            let Some(casts) = self.integer_only(load, &users) else {
                continue;
            };
            let Some(view) = self.integer_view(load) else {
                continue;
            };
            self.read_as_integers(load, view, &casts, &users);
            changed = true;
        }
        changed
    }

    /// Whether the call `at` is of a function of floats, by its name.
    fn reads_floats(&self, at: u32) -> bool {
        match &self.instructions[at as usize].op {
            Op::Call(Value::Function(function), _) => self
                .functions
                .get(*function as usize)
                .is_some_and(|function| function.name.rsplit('.').next() == Some("f32")),
            _ => false,
        }
    }

    /// Each instruction's users in the blocks, by its index.
    fn users(&self) -> HashMap<u32, Vec<u32>> {
        let mut users: HashMap<u32, Vec<u32>> = HashMap::new();
        for &at in self.blocks.iter().flat_map(|block| &block.instructions) {
            self.instructions[at as usize].op.for_each_operand(|value| {
                if let Value::Instruction(used) = value {
                    users.entry(used).or_default().push(at);
                }
            });
        }
        users
    }

    /// The casts of the channels of the texel load `load` to their bits,
    /// where each channel is only cast so and those bits are used as
    /// integers somewhere and never as floats; none otherwise.
    fn integer_only(&self, load: u32, users: &HashMap<u32, Vec<u32>>) -> Option<Vec<u32>> {
        let mut casts = Vec::new();
        for &channel in users.get(&load).into_iter().flatten() {
            let Op::Extract(_, field) = self.instructions[channel as usize].op else {
                return None;
            };
            if field >= 4 {
                continue;
            }
            for &cast in users.get(&channel).into_iter().flatten() {
                if !matches!(
                    self.instructions[cast as usize].op,
                    Op::Cast(Cast::Bitcast, _)
                ) {
                    return None;
                }
                casts.push(cast);
            }
        }
        let mut seen = casts.clone();
        let mut work = casts.clone();
        let mut integer = false;
        while let Some(value) = work.pop() {
            for &user in users.get(&value).into_iter().flatten() {
                match self.taken(user, value) {
                    Taken::Integer => integer = true,
                    Taken::Kept => {}
                    Taken::Passed => {
                        if !seen.contains(&user) {
                            seen.push(user);
                            work.push(user);
                        }
                    }
                    Taken::Other => return None,
                }
            }
        }
        integer.then_some(casts)
    }

    /// How the instruction `user` takes the integer value `value`.
    fn taken(&self, user: u32, value: u32) -> Taken {
        let operand = Value::Instruction(value);
        match &self.instructions[user as usize].op {
            Op::Phi(_)
            | Op::Binary(
                Binary::And | Binary::Or | Binary::Xor | Binary::Shl | Binary::LShr | Binary::AShr,
                _,
                _,
            ) => Taken::Passed,
            Op::Select(condition, _, _) if *condition != operand => Taken::Passed,
            Op::Binary(
                Binary::Add
                | Binary::Sub
                | Binary::Mul
                | Binary::UDiv
                | Binary::SDiv
                | Binary::URem
                | Binary::SRem,
                _,
                _,
            )
            | Op::Compare(..)
            | Op::Cast(Cast::Trunc | Cast::ZExt | Cast::SExt | Cast::UiToFp | Cast::SiToFp, _)
            | Op::Element(..) => Taken::Integer,
            Op::Store(_, stored) if *stored == operand => Taken::Kept,
            Op::Call(..) => match operation_code(self, user) {
                Some(code) if KEEPING.iter().any(|&kept| kept as u32 == code) => Taken::Kept,
                Some(code) if PASSING.iter().any(|&passed| passed as u32 == code) => Taken::Passed,
                Some(_) => Taken::Integer,
                None => Taken::Other,
            },
            _ => Taken::Other,
        }
    }

    /// The handle of the view `load` reads, declared as four 32-bit
    /// unsigned integers: a copy of the annotation of the view declared as
    /// four floats, made just after it; none where `load`'s view is not so
    /// annotated.
    fn integer_view(&mut self, load: u32) -> Option<Value> {
        let Op::Call(_, arguments) = &self.instructions[load as usize].op else {
            return None;
        };
        let &Value::Instruction(annotated) = arguments.get(1)? else {
            return None;
        };
        if operation_code(self, annotated) != Some(Operation::AnnotateHandle as u32) {
            return None;
        }
        let Op::Call(function, annotation) = self.instructions[annotated as usize].op.clone()
        else {
            return None;
        };
        let &[code, handle, Value::Constant(described)] = annotation.as_slice() else {
            return None;
        };
        let (described_type, Constant::Aggregate(fields)) =
            self.constants.get(described as usize)?.clone()
        else {
            return None;
        };
        let [kind, element] = fields.as_slice() else {
            return None;
        };
        if self.int_value(*element) != Some(FOUR_FLOATS) {
            return None;
        }
        let integers = self.i32(u32::try_from(FOUR_U32).unwrap_or(0));
        let integer_described = self.aggregate(described_type, &[*kind, integers]);
        let at = u32::try_from(self.instructions.len()).ok()?;
        let ty = self.instructions[annotated as usize].ty;
        self.instructions.push(Instruction {
            ty,
            op: Op::Call(function, vec![code, handle, integer_described]),
        });
        let block = self
            .blocks
            .iter_mut()
            .find(|block| block.instructions.contains(&annotated))?;
        let place = block
            .instructions
            .iter()
            .position(|&other| other == annotated)?;
        block.instructions.insert(place + 1, at);
        Some(Value::Instruction(at))
    }

    /// Makes the texel load `load` read four 32-bit unsigned integers
    /// through `view`, its channels the integers, and every cast of a
    /// channel to its bits, among `casts`, the channel itself.
    fn read_as_integers(
        &mut self,
        load: u32,
        view: Value,
        casts: &[u32],
        users: &HashMap<u32, Vec<u32>>,
    ) {
        let int = self.int(32);
        let integers = self.result_type(int);
        let handle = self.handle_type();
        let function = self.operation(
            Operation::TextureLoad,
            int,
            integers,
            &[handle, int, int, int, int, int, int, int],
        );
        let loaded = &mut self.instructions[load as usize];
        loaded.ty = integers;
        if let Op::Call(called, arguments) = &mut loaded.op {
            *called = function;
            arguments[1] = view;
        }
        for &channel in users.get(&load).into_iter().flatten() {
            if matches!(self.instructions[channel as usize].op, Op::Extract(_, field) if field < 4)
            {
                self.instructions[channel as usize].ty = int;
            }
        }
        let mut replaced = HashMap::new();
        for &cast in casts {
            if let Op::Cast(_, channel) = self.instructions[cast as usize].op {
                replaced.insert(Value::Instruction(cast), channel);
            }
        }
        self.substitute(&replaced);
        for block in &mut self.blocks {
            block.instructions.retain(|at| !casts.contains(at));
        }
    }
}
