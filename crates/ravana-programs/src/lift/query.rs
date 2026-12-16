//! The query steps the lift puts in a program form in place of a walk:
//! ops of Ravana's own, never decoded from code, each a `v_nop` whose
//! dwords after the first carry a mark, the step, the walk and its
//! registers. Each says which registers it reads and writes, as the
//! lowering makes it; a VGPR it writes is read too, for the lanes that keep
//! it.

use super::{CANDIDATE_FIELDS, FIELD_REGISTERS, PROCEED, SPARES, STEP, Walk, unique, vector, walk};
use crate::front::ir::{Op, Value};
use crate::isa::effects::Register;
use crate::isa::fields::{EXEC, Fields};
use crate::isa::{Encoding, Instruction, LONGEST};

/// The first dword of `v_nop`.
const V_NOP: u32 = 0x7E00_0000;

/// The mark a query step's second dword holds.
const MARK: u32 = 0x4C49_4654;

/// Among a query's field registers, the instance's index.
const INDEX: u8 = 2;

/// Among them, the geometry shifted left 8.
const GEOMETRY: u8 = 3;

/// Among them, the primitive.
const PRIMITIVE: u8 = 4;

/// Among a walk's committed field registers, the one after the fields:
/// the structure view its walk traced, which the committed step writes so
/// that a field step after a group of walks tracing two views reads the
/// lane's own walk's copies.
const VIEW: u8 = FIELD_REGISTERS;

/// The bit of a field step's code that has it read the lane's structure
/// view from the register after the field registers it reads.
pub(crate) const LANE_VIEW: u8 = 0x80;

/// What a query step does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
    /// The whole query of a walk without a body, at E: writes the outputs
    /// in the lanes that run it.
    Query,
    /// At the program's start, for a walk with a body: the spare registers
    /// and the committed field registers it writes 0 in every lane.
    Init,
    /// A walk with a body, at E: the query made and the ray traced in the
    /// lanes that run it whose ray is valid; writes nothing but, for a
    /// stepped walk or a capped one, its step word, 0.
    Trace,
    /// At the loop's head: the proceed flag 1 where the query has a
    /// candidate, only in lanes that traced, else 0, in every lane; for a
    /// stepped walk, the next opaque query's hit the candidate, its step
    /// word counting the candidates shown; for a capped walk, its step word
    /// counting the candidates the card showed, the walk ended at the cap.
    Proceed,
    /// On the edge into the body: the candidate registers and the
    /// candidate's field registers, for a stepped walk of its query's hit.
    Candidate,
    /// At J: the candidate committed where the decision register holds a
    /// commit value, in J's lanes; for a stepped walk, whose query holds
    /// the candidate as its hit, its step word saying it has ended.
    Commit,
    /// On the edge out to X: the committed outputs and field registers.
    Committed,
    /// In place of a listed load of a field the host's copies hold, a
    /// transform's row or a corner: read from them by the index, geometry
    /// and primitive in the field registers from `spare`, and with
    /// [`LANE_VIEW`] in its code from the copies of the structure view the
    /// register after them names, written to the load's VGPRs from
    /// `target`, in the lanes that run it.
    Field,
}

/// Every step, by its code.
const STEPS: [Step; 8] = [
    Step::Query,
    Step::Init,
    Step::Trace,
    Step::Proceed,
    Step::Candidate,
    Step::Commit,
    Step::Committed,
    Step::Field,
];

/// The bit of a query step's last dword's top byte marking a step of a
/// walk that steps through its candidates.
const STEPPED: u32 = 1 << 24;

/// The bit of a query step's last dword's top byte marking a step of a
/// walk that walks its candidates capped.
const CAPPED: u32 = 1 << 25;

/// A query step of the walk of ordinal `walk`, with the first of its
/// spare registers and the first committed field register it writes (its
/// own, or for a later walk of a group the first walk's); a field step
/// with the first field register it reads, its field's code and the first
/// VGPR it writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct QueryOp {
    /// What it does.
    pub(crate) step: Step,
    /// The walk's ordinal through the table.
    pub(crate) walk: u32,
    /// The first of its spare VGPRs; for a field step, the first field
    /// register it reads.
    pub(crate) spare: u8,
    /// The first committed field VGPR it writes; for a field step, its
    /// field's code, as [`super::NodeField::copied`] gives it.
    pub(crate) fields: u8,
    /// For a field step, the first VGPR it writes.
    pub(crate) target: u8,
    /// Whether its walk steps through its candidates, each step an opaque
    /// query whose hit is the candidate, with a step word among its spares
    /// ([`super::stepped`]).
    pub(crate) stepped: bool,
    /// Whether its walk walks the candidates the card shows it, ended at
    /// [`super::CANDIDATE_CAP`] of them: a walk with a body counting them
    /// in its step word, a whole query in its own loop ([`super::capped`]).
    pub(crate) capped: bool,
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
        let [spare, fields, target, _] = words[4].to_le_bytes();
        Some(Self {
            step,
            walk: words[3],
            spare,
            fields,
            target,
            stepped: words[4] & STEPPED != 0,
            capped: words[4] & CAPPED != 0,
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
                u32::from(self.spare)
                    | (u32::from(self.fields) << 8)
                    | (u32::from(self.target) << 16)
                    | if self.stepped { STEPPED } else { 0 }
                    | if self.capped { CAPPED } else { 0 },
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

    /// The register after the committed hit's field registers: the
    /// structure view of the walk that committed it.
    pub(crate) fn committed_view(self) -> Register {
        vector(self.fields + VIEW)
    }

    /// The step word of a walk that steps through its candidates, or that
    /// counts them capped.
    pub(crate) fn step_word(self) -> Register {
        vector(self.spare + STEP)
    }

    /// Its spare registers: the proceed flag and the candidate's fields,
    /// then the committed hit's.
    pub(crate) fn spares(self) -> Vec<Register> {
        (0..SPARES)
            .map(|place| vector(self.spare + place))
            .collect()
    }

    /// The registers its program's start makes 0: its spare registers, and
    /// the committed field registers and view it writes where they lie
    /// past them.
    pub(crate) fn zeroed(self) -> Vec<Register> {
        let mut registers = self.spares();
        for register in self
            .committed_fields()
            .into_iter()
            .chain(std::iter::once(self.committed_view()))
        {
            if !registers.contains(&register) {
                registers.push(register);
            }
        }
        registers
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
            .chain(std::iter::once(self.committed_view()))
            .collect();
        let queried = if walk.loads.is_empty() {
            outputs
        } else {
            committed.clone()
        };
        let operands = self.operand_reads(wave64);
        let and = |written: &[Register]| -> Vec<Register> {
            operands.iter().chain(written).copied().collect()
        };
        let stepping = if self.stepped {
            vec![self.step_word()]
        } else {
            Vec::new()
        };
        let counting = if self.stepped || (self.capped && walk.body.is_some()) {
            vec![self.step_word()]
        } else {
            Vec::new()
        };
        let (reads, writes) = match self.step {
            Step::Query => (and(&queried), queried),
            Step::Init => (Vec::new(), self.zeroed()),
            Step::Trace => (and(&counting), counting),
            Step::Commit => (and(&stepping), stepping),
            Step::Proceed => {
                let written: Vec<Register> =
                    std::iter::once(self.proceed()).chain(counting).collect();
                (and(&written), written)
            }
            Step::Candidate => {
                let scalars = walk.body.iter().flat_map(|body| {
                    body.scalars
                        .iter()
                        .map(|&(held, _)| Register::scalar(u16::from(held)))
                });
                let reads = and(&candidates);
                (reads, candidates.into_iter().chain(scalars).collect())
            }
            Step::Committed => (and(&committed), committed),
            Step::Field => {
                let written = self.targets();
                (and(&written), written)
            }
        };
        (unique(reads), writes)
    }

    /// A field step of the walk of ordinal `walk` reading the field
    /// registers from `first` and writing the field of `code` to the VGPRs
    /// from `target`.
    pub(crate) const fn field(walk: u32, first: u8, code: u8, target: u8) -> Self {
        Self {
            step: Step::Field,
            walk,
            spare: first,
            fields: code,
            target,
            stepped: false,
            capped: false,
        }
    }

    /// A field step's field code, as [`super::NodeField::copied`] gives
    /// it, without [`LANE_VIEW`].
    pub(crate) const fn code(self) -> u8 {
        self.fields & !LANE_VIEW
    }

    /// The VGPRs a field step writes: a transform's row's four, or a
    /// corner's three.
    pub(crate) fn targets(self) -> Vec<Register> {
        let dwords: u8 = if self.code() < 3 { 4 } else { 3 };
        (0..dwords)
            .map(|dword| vector(self.target + dword))
            .collect()
    }

    /// The field registers a field step reads: the instance's index, the
    /// geometry and the primitive.
    pub(crate) fn field_sources(self) -> [Register; 3] {
        [
            vector(self.spare + INDEX),
            vector(self.spare + GEOMETRY),
            vector(self.spare + PRIMITIVE),
        ]
    }

    /// The register a field step with [`LANE_VIEW`] reads the lane's
    /// structure view from.
    pub(crate) fn view_source(self) -> Option<Register> {
        (self.fields & LANE_VIEW != 0).then(|| vector(self.spare + VIEW))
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
            Step::Field => unique(
                self.field_sources()
                    .into_iter()
                    .chain(self.view_source())
                    .chain(exec)
                    .collect(),
            ),
        }
    }
}
