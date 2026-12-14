//! Where a scalar value comes from, so that the edges of a join bringing
//! one value under different names count as bringing one: a value through
//! the scalar moves that copy it, parked lane saves and restores among
//! them, and through joins whose other edges all bring one value; the
//! write of a scalar instruction that reads nothing but its operands, the
//! same instruction's write from operands of the same origins standing for
//! the first, as two copies of one stretch of code make it; and a dword of
//! memory a scalar load reads, the same dword a second load reads at the
//! same address standing for the first, as the console's compiler loads a
//! constant again rather than keep it in a register.

use crate::front::forms::scalar_copy;
use crate::front::ir::{Def, Op, Program, Value};
use crate::hash::FastMap;
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::Field;

/// How many moves, joins and load addresses a value is followed through.
const DEPTH: u32 = 32;

/// The parts of names of scalar instructions whose writes depend on more
/// than their operands: the program counter, hardware registers, relative
/// register moves and calls.
const IMPURE: [&str; 7] = [
    "getpc", "getreg", "movrel", "setpc", "swappc", "call", "rfe",
];

/// The source codes of the inline integer constants, 0 to 64 and -1 to
/// -16.
const INLINE_INTEGERS: std::ops::RangeInclusive<u16> = 128..=208;

/// The source codes of the inline float constants.
const INLINE_FLOATS: std::ops::RangeInclusive<u16> = 240..=248;

/// An operand of a scalar computation, by what it holds.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Operand {
    /// An inline constant or a literal.
    Constant(Field),
    /// The origin of a register dword it reads.
    Read(Value),
}

/// What two values made apart can both hold: a scalar instruction's write
/// from its operands, or a dword a scalar load reads.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Held {
    /// Write `write` of a scalar instruction named `name` whose writes
    /// depend on nothing but what it reads and its operand fields.
    Computed {
        /// The instruction's name.
        name: &'static str,
        /// The write's place among its writes.
        write: usize,
        /// Its source operands, in operand order.
        operands: Vec<Operand>,
        /// Its 16-bit immediate.
        immediate: u16,
        /// The origins of every register it reads, in read order, those
        /// it reads without naming them among them.
        reads: Vec<Value>,
    },
    /// A dword a scalar load reads without asking for coherence.
    Dword {
        /// Whether it is read through a buffer descriptor.
        buffer: bool,
        /// The origins of the registers its address and offset come from.
        address: Vec<Value>,
        /// Its byte offset past them.
        byte: i64,
    },
}

/// The origins of a program's scalar values, found as asked.
pub(super) struct Origins<'a> {
    /// The program form.
    ir: &'a Program,
    /// What defines each value.
    defs: &'a [Def],
    /// The origin found of each value asked of so far.
    found: FastMap<Value, Value>,
    /// The first value found holding each computation or loaded dword.
    held: FastMap<Held, Value>,
}

impl<'a> Origins<'a> {
    /// Finds origins in `ir`, whose values `defs` defines.
    pub(super) fn new(ir: &'a Program, defs: &'a [Def]) -> Self {
        Self {
            ir,
            defs,
            found: FastMap::default(),
            held: FastMap::default(),
        }
    }

    /// Whether every value of `values` comes from one origin.
    pub(super) fn one(&mut self, values: &[Value]) -> bool {
        let Some((&first, rest)) = values.split_first() else {
            return true;
        };
        let origin = self.origin(first, DEPTH);
        rest.iter()
            .all(|&value| self.origin(value, DEPTH) == origin)
    }

    /// The origin of `value`, followed through at most `depth` more steps:
    /// the value itself where nothing says otherwise, and while it is
    /// being followed, so that a loop's join comes back to itself.
    fn origin(&mut self, value: Value, depth: u32) -> Value {
        if let Some(&found) = self.found.get(&value) {
            return found;
        }
        if depth == 0 {
            return value;
        }
        self.found.insert(value, value);
        let ir = self.ir;
        let origin = match self.defs.get(value.0 as usize) {
            Some(&Def::Op { site, write }) => {
                self.written(&ir.blocks[site.block].ops[site.op], write, value, depth - 1)
            }
            Some(&Def::Phi { block, index }) => {
                let arguments = &ir.blocks[block].phis[index].arguments;
                self.joined(arguments, value, depth - 1)
            }
            _ => value,
        };
        self.found.insert(value, origin);
        origin
    }

    /// The origin of `value`, write `write` of `op`: the origin of the
    /// value a scalar move copies, else the first value found holding what
    /// it holds, the same computation's or loaded dword's, else itself.
    fn written(&mut self, op: &Op, write: usize, value: Value, depth: u32) -> Value {
        if let Some((_, copied)) = scalar_copy(op).and_then(|mut pairs| pairs.nth(write)) {
            return self.origin(copied, depth);
        }
        let held = match self.computed(op, write, depth) {
            Some(held) => Some(held),
            None => self.dword(op, write, depth),
        };
        held.map_or(value, |held| *self.held.entry(held).or_insert(value))
    }

    /// What write `write` of `op` holds where `op` is a scalar instruction
    /// whose writes depend on nothing but its operands: its name, its
    /// constants and immediate, and the origins of what it reads.
    fn computed(&mut self, op: &Op, write: usize, depth: u32) -> Option<Held> {
        let name = op.machine.name();
        let scalar = matches!(
            op.machine.encoding,
            Encoding::Sop1 | Encoding::Sop2 | Encoding::Sopk | Encoding::Sopc
        );
        if !scalar || IMPURE.iter().any(|part| name.contains(part)) {
            return None;
        }
        let mut operands = Vec::new();
        for field in op.fields.sources() {
            let constant = match field {
                Field::Inline(code) => {
                    INLINE_INTEGERS.contains(&code) || INLINE_FLOATS.contains(&code)
                }
                Field::Literal(_) => true,
                _ => false,
            };
            if constant {
                operands.push(Operand::Constant(field));
                continue;
            }
            let Field::Scalar { code, dwords } = field else {
                return None;
            };
            for at in 0..u16::from(dwords) {
                let read = op.read(Register::scalar(u16::from(code) + at))?;
                operands.push(Operand::Read(self.origin(read, depth)));
            }
        }
        let mut reads = Vec::with_capacity(op.reads.len());
        for &(_, read) in &op.reads {
            reads.push(self.origin(read, depth));
        }
        Some(Held::Computed {
            name,
            write,
            operands,
            immediate: op.fields.immediate,
            reads,
        })
    }

    /// The origin of the join `value` of `arguments`: the one origin its
    /// edges bring, those bringing the join itself back aside, else itself.
    fn joined(&mut self, arguments: &[Value], value: Value, depth: u32) -> Value {
        let mut brought = None;
        for &argument in arguments {
            let origin = self.origin(argument, depth);
            if origin == value || brought == Some(origin) {
                continue;
            }
            if brought.is_some() {
                return value;
            }
            brought = Some(origin);
        }
        brought.unwrap_or(value)
    }

    /// The dword write `write` of `op` holds where `op` is a scalar load
    /// that asks for no coherence, by the origins of its address and
    /// offset registers.
    fn dword(&mut self, op: &Op, write: usize, depth: u32) -> Option<Held> {
        let name = op.machine.name();
        let buffer = name.starts_with("s_buffer_load_dword");
        if !buffer && !name.starts_with("s_load_dword") {
            return None;
        }
        let memory = op.fields.memory.as_ref()?;
        if memory.flags.glc || memory.flags.dlc {
            return None;
        }
        let Some(Field::Scalar { code: data, .. }) = memory.data else {
            return None;
        };
        let (register, _) = *op.writes.get(write)?;
        let place = register.0.checked_sub(u16::from(data))?;
        let mut registers = Vec::new();
        for field in [memory.rsrc, memory.soffset].into_iter().flatten() {
            let Field::Scalar { code, dwords } = field else {
                return None;
            };
            registers.extend((0..u16::from(dwords)).map(|at| u16::from(code) + at));
        }
        let mut address = Vec::with_capacity(registers.len());
        for code in registers {
            let read = op.read(Register::scalar(code))?;
            address.push(self.origin(read, depth));
        }
        Some(Held::Dword {
            buffer,
            address,
            byte: i64::from(memory.offset) + 4 * i64::from(place),
        })
    }
}
