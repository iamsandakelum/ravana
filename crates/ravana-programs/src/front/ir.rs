//! The program form the front end builds: blocks of instructions in code
//! order, each instruction the machine instruction with its fields and
//! the values it reads and writes, one per register dword, renamed so that
//! every value is written once.

use crate::isa::Instruction;
use crate::isa::effects::Register;
use crate::isa::fields::Fields;

/// A value: one register dword as written once. Values are numbered densely
/// from zero in the order renaming meets them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Value(pub u32);

impl Value {
    /// A value not yet renamed.
    pub const UNSET: Self = Self(u32::MAX);
}

/// Where an instruction is in the program form.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Site {
    /// Its block.
    pub block: usize,
    /// Its place in the block.
    pub op: usize,
}

/// What defines a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Def {
    /// Nothing reached defines it.
    None,
    /// The program's entry, in this register.
    Input(Register),
    /// A join's phi.
    Phi {
        /// The join's block.
        block: usize,
        /// The phi's place among the block's phis.
        index: usize,
    },
    /// An instruction's write.
    Op {
        /// The instruction.
        site: Site,
        /// The write's place among its writes.
        write: usize,
    },
}

/// Where a block goes when it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// The program ends.
    End,
    /// To this block.
    Jump(usize),
    /// To `taken` or `not_taken` by its last instruction's condition.
    Branch {
        /// The block a taken branch goes to.
        taken: usize,
        /// The block otherwise.
        not_taken: usize,
    },
    /// To an address in registers: the program leaves by `s_setpc_b64`.
    Indirect,
}

impl Exit {
    /// The blocks it may go to, the taken one first.
    pub fn successors(self) -> impl Iterator<Item = usize> {
        let (first, second) = match self {
            Self::Jump(to) => (Some(to), None),
            Self::Branch { taken, not_taken } => (Some(taken), Some(not_taken)),
            Self::End | Self::Indirect => (None, None),
        };
        first.into_iter().chain(second)
    }

    /// The exit with every block `from` maps to the block `to` gives.
    #[must_use]
    pub fn retargeted(self, to: impl Fn(usize) -> usize) -> Self {
        match self {
            Self::Jump(block) => Self::Jump(to(block)),
            Self::Branch { taken, not_taken } => Self::Branch {
                taken: to(taken),
                not_taken: to(not_taken),
            },
            other => other,
        }
    }
}

/// A value chosen by the predecessor a join was entered from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phi {
    /// The register it stands for.
    pub register: Register,
    /// The value it defines.
    pub value: Value,
    /// One argument per predecessor, in predecessor order.
    pub arguments: Vec<Value>,
}

/// One instruction of the program form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Op {
    /// The machine instruction.
    pub machine: Instruction,
    /// Its fields; a parked scalar's true codes in place of the encoded
    /// ones.
    pub fields: Fields,
    /// The values it reads, by register, in first-read order.
    pub reads: Vec<(Register, Value)>,
    /// The values it writes, by register, in write order.
    pub writes: Vec<(Register, Value)>,
}

impl Op {
    /// The value it reads from `register`.
    pub(crate) fn read(&self, register: Register) -> Option<Value> {
        self.reads
            .iter()
            .find(|(read, _)| *read == register)
            .map(|&(_, value)| value)
    }
}

/// A run of instructions entered only at its start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// The offset of its first machine instruction; a copy shares its
    /// original's.
    pub offset: u32,
    /// The blocks that go to it, in edge order.
    pub predecessors: Vec<usize>,
    /// Its joins' values.
    pub phis: Vec<Phi>,
    /// Its instructions.
    pub ops: Vec<Op>,
    /// Where it goes when it ends.
    pub exit: Exit,
}

/// A native program in the program form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// Whether it runs 64 lanes to a wave.
    pub wave64: bool,
    /// The VGPRs it uses.
    pub vgprs: u16,
    /// Its blocks in code order, copies made for loops appended.
    pub blocks: Vec<Block>,
    /// The registers read before any write, each with its entry value.
    pub inputs: Vec<(Register, Value)>,
    /// How many values there are.
    pub values: u32,
}

impl Program {
    /// Sets every block's predecessors from the exits, in block order.
    pub fn link(&mut self) {
        let mut predecessors = vec![Vec::new(); self.blocks.len()];
        for (index, block) in self.blocks.iter().enumerate() {
            for successor in block.exit.successors() {
                if let Some(list) = predecessors.get_mut(successor) {
                    list.push(index);
                }
            }
        }
        for (block, list) in self.blocks.iter_mut().zip(predecessors) {
            block.predecessors = list;
        }
    }

    /// What defines each value, by value number.
    pub(crate) fn defs(&self) -> Vec<Def> {
        let mut defs = vec![Def::None; self.values as usize];
        let mut set = |value: Value, def: Def| {
            if let Some(slot) = defs.get_mut(value.0 as usize) {
                *slot = def;
            }
        };
        for &(register, value) in &self.inputs {
            set(value, Def::Input(register));
        }
        for (block, body) in self.blocks.iter().enumerate() {
            for (index, phi) in body.phis.iter().enumerate() {
                set(phi.value, Def::Phi { block, index });
            }
            for (op, instruction) in body.ops.iter().enumerate() {
                for (write, &(_, value)) in instruction.writes.iter().enumerate() {
                    set(
                        value,
                        Def::Op {
                            site: Site { block, op },
                            write,
                        },
                    );
                }
            }
        }
        defs
    }

    /// The instruction at `site`.
    pub(crate) fn op(&self, site: Site) -> &Op {
        &self.blocks[site.block].ops[site.op]
    }
}
