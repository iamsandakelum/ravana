//! The query steps the lift puts in a program form in place of a walk:
//! ops of Ravana's own, never decoded from code, each a `v_nop` whose
//! dwords after the first carry a mark, the step, the walk and its
//! registers. Each says which registers it reads and writes, as the
//! lowering makes it; a VGPR it writes is read too, for the lanes that keep
//! it.

use super::{CANDIDATE_FIELDS, FIELD_REGISTERS, PROCEED, SPARES, Walk, unique, vector, walk};
use crate::front::ir::{Op, Value};
use crate::isa::effects::Register;
use crate::isa::fields::{EXEC, Fields};
use crate::isa::{Encoding, Instruction, LONGEST};

/// The first dword of `v_nop`.
const V_NOP: u32 = 0x7E00_0000;

/// The mark a query step's second dword holds.
const MARK: u32 = 0x4C49_4654;

/// What a query step does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// The whole query of a walk without a body, at E: writes the outputs
    /// in the lanes that run it.
    Query,
    /// At the program's start, for a walk with a body: the spare registers
    /// 0 in every lane.
    Init,
    /// A walk with a body, at E: the query made and the ray traced in the
    /// lanes that run it whose ray is valid; writes nothing.
    Trace,
    /// At the loop's head: the proceed flag 1 where the query has a
    /// candidate, only in lanes that traced, else 0, in every lane.
    Proceed,
    /// On the edge into the body: the candidate registers and the
    /// candidate's field registers.
    Candidate,
    /// At J: the candidate committed where the decision register holds a
    /// commit value, in J's lanes.
    Commit,
    /// On the edge out to X: the committed outputs and field registers.
    Committed,
}

/// Every step, by its code.
const STEPS: [Step; 7] = [
    Step::Query,
    Step::Init,
    Step::Trace,
    Step::Proceed,
    Step::Candidate,
    Step::Commit,
    Step::Committed,
];

/// A query step of the walk of ordinal `walk`, with the first of its
/// spare registers and the first committed field register it writes (its
/// own, or for the second walk of a pair the first walk's).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QueryOp {
    /// What it does.
    pub(crate) step: Step,
    /// The walk's ordinal through the table.
    pub(crate) walk: u32,
    /// The first of its spare VGPRs.
    pub(crate) spare: u8,
    /// The first committed field VGPR it writes.
    pub(crate) fields: u8,
}

impl QueryOp {
    /// The query step `op` is, if it is one.
    pub(crate) fn of(op: &Op) -> Option<Self> {
        let machine = &op.machine;
        let words = machine.words();
        if machine.encoding != Encoding::Vop1
            || machine.opcode != 0
            || words.len() != LONGEST
            || words[0] != V_NOP
            || words[1] != MARK
        {
            return None;
        }
        let step = *STEPS.get(usize::try_from(words[2]).ok()?)?;
        let [spare, fields, ..] = words[4].to_le_bytes();
        Some(Self {
            step,
            walk: words[3],
            spare,
            fields,
        })
    }

    /// Its machine form at `offset`.
    fn machine(self, offset: u32) -> Instruction {
        let code = STEPS
            .iter()
            .position(|&step| step == self.step)
            .and_then(|code| u32::try_from(code).ok())
            .unwrap_or(0);
        Instruction {
            offset,
            encoding: Encoding::Vop1,
            opcode: 0,
            words: [
                V_NOP,
                MARK,
                code,
                self.walk,
                u32::from(self.spare) | (u32::from(self.fields) << 8),
            ],
            len: u8::try_from(LONGEST).unwrap_or(0),
        }
    }

    /// Its op at `offset` in a program of waves of 64 lanes when `wave64`,
    /// its values not yet named.
    pub(crate) fn op(self, offset: u32, wave64: bool) -> Op {
        let (reads, writes) = self.effects(wave64);
        Op {
            machine: self.machine(offset),
            fields: Fields::default(),
            reads: reads
                .into_iter()
                .map(|register| (register, Value::UNSET))
                .collect(),
            writes: writes
                .into_iter()
                .map(|register| (register, Value::UNSET))
                .collect(),
        }
    }

    /// Its walk.
    pub(crate) fn walk(self) -> Option<&'static Walk> {
        walk(self.walk)
    }

    /// The proceed flag of a walk with a body.
    pub(crate) fn proceed(self) -> Register {
        vector(self.spare + PROCEED)
    }

    /// The candidate's field registers.
    pub(crate) fn candidate_fields(self) -> Vec<Register> {
        (0..FIELD_REGISTERS)
            .map(|field| vector(self.spare + CANDIDATE_FIELDS + field))
            .collect()
    }

    /// The committed hit's field registers.
    pub(crate) fn committed_fields(self) -> Vec<Register> {
        (0..FIELD_REGISTERS)
            .map(|field| vector(self.fields + field))
            .collect()
    }

    /// Its spare registers: the proceed flag and the candidate's fields,
    /// then the committed hit's.
    pub(crate) fn spares(self) -> Vec<Register> {
        (0..SPARES)
            .map(|place| vector(self.spare + place))
            .collect()
    }

    /// EXEC's dwords in a wave of 64 lanes when `wave64`.
    fn exec(wave64: bool) -> impl Iterator<Item = Register> {
        (0..=u16::from(wave64)).map(|dword| Register::scalar(u16::from(EXEC) + dword))
    }

    /// The registers it reads and writes, in a wave of 64 lanes when
    /// `wave64`.
    pub(crate) fn effects(self, wave64: bool) -> (Vec<Register>, Vec<Register>) {
        let Some(walk) = self.walk() else {
            return (Vec::new(), Vec::new());
        };
        let outputs: Vec<Register> = walk
            .outputs
            .iter()
            .map(|&(output, _)| vector(output))
            .collect();
        let candidates: Vec<Register> = walk
            .body
            .iter()
            .flat_map(|body| body.candidates.iter().map(|&(held, _)| vector(held)))
            .chain(self.candidate_fields())
            .collect();
        let committed: Vec<Register> = outputs
            .iter()
            .copied()
            .chain(self.committed_fields())
            .collect();
        let operands = self.operand_reads(wave64);
        let and = |written: &[Register]| -> Vec<Register> {
            operands.iter().chain(written).copied().collect()
        };
        let (reads, writes) = match self.step {
            Step::Query => (and(&outputs), outputs),
            Step::Init => (Vec::new(), self.spares()),
            Step::Trace | Step::Commit => (operands.clone(), Vec::new()),
            Step::Proceed => (and(&[self.proceed()]), vec![self.proceed()]),
            Step::Candidate => (and(&candidates), candidates),
            Step::Committed => (and(&committed), committed),
        };
        (unique(reads), writes)
    }

    /// The registers it reads as operands, without the old values of the
    /// registers it only writes, in a wave of 64 lanes when `wave64`.
    pub(crate) fn operand_reads(self, wave64: bool) -> Vec<Register> {
        let Some(walk) = self.walk() else {
            return Vec::new();
        };
        let exec = Self::exec(wave64);
        match self.step {
            Step::Query => unique(walk.inputs().into_iter().chain(exec).collect()),
            Step::Init => Vec::new(),
            Step::Trace => unique(walk.ray_inputs().into_iter().chain(exec).collect()),
            Step::Proceed | Step::Candidate => exec.collect(),
            Step::Commit => {
                let decision = walk.body.as_ref().map(|body| vector(body.decision));
                unique(decision.into_iter().chain(exec).collect())
            }
            Step::Committed => unique(walk.entry_outputs().into_iter().chain(exec).collect()),
        }
    }
}
