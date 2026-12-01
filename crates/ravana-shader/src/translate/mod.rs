//! Console programs translated into PC programs. The console's control
//! flow is kept: its branches depend only on scalar registers, which every
//! lane of a wave holds alike, so each PC lane takes the console wave's
//! path and the execution mask only decides which lanes' vector registers
//! an instruction writes. A wave of 64 runs on a PC wave of 32, each PC
//! lane carrying console lanes `l` and `l + 32` as two halves; or, in a
//! compute program whose halves nothing ties together, on two PC waves of
//! 32, one for each half.

mod bvh;
mod bytes;
mod cfg;
mod double;
mod export;
mod geometry;
mod half;
mod image;
mod io;
mod lanes;
mod memory;
mod mesh;
mod minmax;
#[cfg(test)]
mod ordered_tests;
mod pixel;
mod places;
mod rect;
mod reduce;
mod relative;
#[cfg(test)]
mod run;
mod scalar;
mod sdwa;
mod split;
mod ssa;
mod tally;
mod typed;
mod uniform;
mod vector;
mod vertex;
mod zeros;

use std::collections::{HashMap, HashSet};

pub use image::StaticSampler;
pub use rect::rectangles;

use crate::container::Tag;
use crate::dxil::container::{self as output, BoundResource, Kind, Validation};
use crate::dxil::op::{BARRIER_GROUP_SHARED, Operation, properties};
use crate::dxil::signature::{self, Semantic};
use crate::dxil::{
    Binary, Block, Bound, Cast, Entry, Metadata, Module, Op, Predicate, Type, Value,
};
use crate::isa::{self, Encoding, Instruction, IsaError, Operand, Special, Ty};
use crate::native::{Dispatch, Program, Stage, StageIo};
use crate::signature::Signatures;

use self::cfg::{BasicBlock, Exit, PROLOGUE, Reducible};
use self::ssa::{Ssa, Variable};

/// The lanes of a PC wave.
const HOST_LANES: u32 = 32;

/// The most dwords the halves of a wave trade at one instruction.
const TRADED: u32 = 2;

/// The register field value of `VCC`'s low half.
const VCC_LO: u8 = 106;

/// The register field value that names no register.
const NULL: u8 = 125;

/// The register field value of `EXEC`'s low half.
const EXEC_LO: u8 = 126;

/// The register field value of `EXEC`'s high half.
const EXEC_HI: u8 = 127;

/// The variable of the scalar condition code.
const SCC: Variable = 128;

/// The first vector register's variable.
const VGPRS: Variable = 129;

/// How many variables there are.
const VARIABLES: usize = VGPRS + 512;

/// The bits the inline constant 1 / (2π) gives a 64-bit operand: the
/// double truncated, as the console has it.
const INVERSE_TWO_PI_DOUBLE: u64 = 0x3FC4_5F30_6DC9_C882;

/// The context buffer's register: user data, then Ravana's own values.
const CONTEXT_BYTES: u32 = 256;

/// The register space of the first kind of view an ordered section writes.
/// The PC's card hangs on rasterizer ordered views taken from the heap by
/// index, so each kind is taken instead through a table: every view of the
/// heap from `u0` of its own space, which the graphics root signature
/// gives at the heap's start.
pub const ORDERED_SPACE: u32 = 1;

/// How many kinds of views ordered sections may write: the register spaces
/// from [`ORDERED_SPACE`] that table covers.
pub const ORDERED_SPACES: u32 = 16;

/// The resource class of views for writing in a binding.
const UAV_CLASS: u8 = 1;

/// The validation data's resource type of views for writing of a type.
const TYPED_VIEW: u32 = 6;

/// The validation data's resource type of raw views for writing.
const RAW_VIEW: u32 = 7;

/// The component types a 32-bit float holds a record's elements in.
const FLOAT_COMPONENTS: [u32; 2] = [8, 9];

/// The shader flag of programs reading barycentrics.
const BARYCENTRICS_FLAG: u64 = 0x40_0000;

/// The feature of programs reading barycentrics.
const BARYCENTRICS_FEATURE: u64 = 0x2_0000;

/// Why a program is not translated.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// An opcode not translated yet.
    #[error("{0} is not translated yet")]
    Opcode(&'static str),
    /// A stage not translated yet.
    #[error("{0} programs are not translated yet")]
    Stage(&'static str),
    /// A feature not translated yet.
    #[error("{0} is not translated yet")]
    Feature(&'static str),
    /// The machine code does not decode.
    #[error(transparent)]
    Isa(#[from] IsaError),
}

/// The largest magnitude a colour a pixel program writes keeps: the
/// largest a 16-bit float target holds without rounding to infinity, which
/// the game's tone mapping turns into black.
const HDR_MOST: f32 = 65024.0;

/// The rounds of its loops a wave of a pixel program may go.
const ROUNDS_PIXEL: u32 = 1 << 11;

/// The rounds of its loops a wave of a vertex, geometry or mesh program may
/// go.
const ROUNDS_GEOMETRY: u32 = 1 << 12;

/// The rounds of its loops a wave of a compute program may go.
const ROUNDS_COMPUTE: u32 = 1 << 14;

/// A translated program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Translation {
    /// The PC program's container.
    pub container: Vec<u8>,
    /// Its kind.
    pub kind: Kind,
    /// Its thread-group size, for compute programs.
    pub threads: [u32; 3],
    /// Whether each half of the console's waves of 64 runs on a PC wave of
    /// its own.
    pub split: bool,
    /// The samplers it builds from constants, in the order of their
    /// context slots.
    pub samplers: Vec<StaticSampler>,
    /// The console offsets of its jumps back into loops no branch leaves,
    /// where the console's waves would go round forever and the PC's end.
    pub endless: Vec<u32>,
}

/// The types the translation uses.
#[derive(Debug, Clone, Copy)]
struct Types {
    /// No value.
    void: Type,
    /// A condition.
    bit: Type,
    /// A byte.
    byte: Type,
    /// A 32-bit integer, every register's type.
    int: Type,
    /// A 64-bit integer.
    long: Type,
    /// A 32-bit float.
    float: Type,
    /// A 64-bit float.
    double: Type,
    /// A resource handle.
    handle: Type,
}

/// The variable of scalar register field value `register`.
const fn scalar_variable(register: u8) -> Variable {
    register as Variable
}

/// The variable of vector register `register` in `half`.
const fn vgpr_variable(register: u8, half: u8) -> Variable {
    VGPRS + 256 * half as Variable + register as Variable
}

/// A program being translated.
#[derive(Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent facts about the program and the instruction being translated"
)]
pub(crate) struct Translator<'a> {
    /// The console program.
    program: &'a Program,
    /// The PC program.
    module: Module,
    /// The registers' values.
    ssa: Ssa,
    /// The types used.
    types: Types,
    /// The DXIL operations declared.
    operations: HashMap<(Operation, Type), Value>,
    /// The block instructions go to.
    block: Block,
    /// How many halves each PC lane carries: 1 or 2.
    halves: u8,
    /// Whether this PC wave runs the upper half of a wave of 64, as an
    /// `i1`, when each half of the wave runs on a PC wave of its own.
    upper: Option<Value>,
    /// The offsets of the instructions a barrier between the halves of a
    /// wave goes before, in order, when each runs on a PC wave of its own.
    barriers: Vec<u32>,
    /// The offsets of the instructions the halves trade at, in order, and
    /// what they trade.
    trades: Vec<(u32, split::Trade)>,
    /// The offsets of the lane reads of lanes a lane write surely wrote, in
    /// order.
    written: Vec<u32>,
    /// Whether the lower half of each wave of 64 runs alone, holding every
    /// register as the console does, its upper half starting no lane.
    alone: bool,
    /// The group-shared array the halves trade through, once made.
    traded: Option<Value>,
    /// The first element of that array this PC wave's wave of 64 trades
    /// through, and how many waves of 64 a group holds.
    trading: Option<(Value, u32)>,
    /// This PC lane's index in its wave.
    lane: Value,
    /// The context buffer's handle.
    context: Value,
    /// The handle of the memory directory.
    directory: Value,
    /// The handle of the sampled bitmap ([`memory::SAMPLED_SLOT`]).
    sampled: Value,
    /// The blocks and view group indices marked sampled already, so a
    /// block marks each index once.
    marked: Vec<(Block, Value)>,
    /// Whether `EXEC` holds the lanes present and no others, so vector
    /// writes need no mask.
    exec_full: bool,
    /// How many times the wave has gone back round a loop, across all of
    /// its loops: the program ends once it passes the stage's limit.
    rounds: Variable,
    /// Per half, the condition that this lane is active, while `EXEC` is
    /// unchanged in the block.
    active: [Option<(Value, Value)>; 2],
    /// Whether the upper half of a wave of 64 holds no lanes: in a pixel,
    /// vertex or geometry program each PC lane is one pixel, vertex or
    /// primitive, carried in the lower half, so the upper word of `EXEC`
    /// stays zero whatever the program writes there.
    lower_only: bool,
    /// The group-shared array standing for the local data share, once
    /// made.
    shared: Option<Value>,
    /// The kind of PC program being made.
    kind: Kind,
    /// The PC signatures of a graphics program.
    interface: io::Interface,
    /// The samplers the program builds from constants.
    samplers: Vec<StaticSampler>,
    /// The samplers whose words were not known yet where they were used.
    pending: Vec<image::PendingSampler>,
    /// The entry block, which every other block follows.
    entry: Block,
    /// The 16-bit float rounding mode here, `None` where it is not known.
    round16: Option<u32>,
    /// The offsets of the lane reads that take back a zero parked in a
    /// lane, in order.
    parked: Vec<u32>,
    /// Where a vertex or mesh program's exports go.
    exports: export::Exports,
    /// A mesh program's limits and threads.
    mesh: mesh::MeshState,
    /// The offsets of the `s_setpc_b64` instructions making far jumps, whose
    /// targets the control flow already takes.
    far_jumps: HashSet<u32>,
    /// The values `v_writelane_b32` put in a lane of a vector register, by
    /// register and lane: the value, and whether no other write changed the
    /// register since.
    slots: HashMap<(u8, u8), (Variable, Variable)>,
    /// Whether each vector register has lane slots.
    slotted: [bool; 256],
    /// The lanes the PC runs, in a pixel program, whose waves may run
    /// partly filled.
    present: Option<Value>,
    /// The lane reads of the compiler's reductions, by instruction offset.
    group_reads: HashMap<u32, reduce::GroupRead>,
    /// The offset of the instruction being lowered.
    at: u32,
    /// The address the first half of a merged stage jumps to its second
    /// half with, as it starts in the scalar registers.
    next_half: Option<[Value; 2]>,
    /// The vertices a geometry program emits.
    geometry: geometry::Emitted,
    /// The offsets of the instructions of a pixel program's ordered
    /// section.
    section: HashSet<u32>,
    /// Whether the instruction being lowered is in the ordered section.
    ordering: bool,
    /// The offsets of the instructions a lane can run once it has entered
    /// the ordered section: the section's and every one after it, where the
    /// PC may hold the lane in order at its pixel until the program ends.
    interlocked: HashSet<u32>,
    /// Whether the instruction being lowered is one of them.
    interlocking: bool,
    /// Whether a lane read another lane from the ordered section on, which
    /// the rasterizer ordered view could leave waiting for good.
    crossed: bool,
    /// The properties of each kind of view the ordered section writes, in
    /// the order of their register spaces from [`ORDERED_SPACE`].
    ordered_views: Vec<[u32; 2]>,
    /// The scalar register a pixel program with an ordered section takes
    /// its collision wave ID from.
    collision: Option<u8>,
}

/// Translates `program`, whose container's signatures are `signatures`.
///
/// # Errors
///
/// Returns a [`Refusal`] for a program using something not translated yet.
pub fn translate(program: &Program, signatures: &Signatures) -> Result<Translation, Refusal> {
    let instructions = isa::decode(&program.patched_code())?;
    if instructions.is_empty() {
        return Err(Refusal::Feature("programs without code"));
    }
    let blocks = cfg::blocks(&instructions);
    if let Ok(plan) = halves(program, &instructions, &blocks)
        && let Ok(translation) =
            translate_with(program, signatures, &instructions, &blocks, Some(&plan))
    {
        return Ok(translation);
    }
    translate_with(program, signatures, &instructions, &blocks, None)
}

/// The PC instructions a translation emitted by console opcode: the
/// opcode, its instructions in the program and the PC instructions they
/// took, largest first, before the module is folded.
pub type Tally = Vec<(&'static str, usize, usize)>;

/// Translates `program` as [`translate`] does, and counts by console
/// opcode the PC instructions the translation emitted.
pub fn translate_tallied(
    program: &Program,
    signatures: &Signatures,
) -> (Result<Translation, Refusal>, Tally) {
    tally::tallied(|| translate(program, signatures))
}

/// Translates `program` as [`translate`] does, but with each PC lane
/// carrying both halves of a wave of 64.
///
/// # Errors
///
/// Returns a [`Refusal`] for a program using something not translated yet.
#[cfg(test)]
pub(crate) fn translate_folded(
    program: &Program,
    signatures: &Signatures,
) -> Result<Translation, Refusal> {
    let instructions = isa::decode(&program.patched_code())?;
    let blocks = cfg::blocks(&instructions);
    translate_with(program, signatures, &instructions, &blocks, None)
}

/// How each half of `program`'s waves of 64 can run on a PC wave of its
/// own: a compute program whose groups are whole waves of 64, or one wave
/// partly filled, and whose halves nothing ties together; or why not,
/// before translating.
fn halves(
    program: &Program,
    instructions: &[Instruction],
    blocks: &[BasicBlock],
) -> Result<split::Plan, &'static str> {
    match (&program.io, program.stage) {
        (StageIo::Compute(dispatch), Stage::Cs) if program.wave64 => {
            let threads: u32 = dispatch.threads.iter().product();
            if threads.is_multiple_of(64) || threads < 64 {
                let ids = [7, 8, 9]
                    .into_iter()
                    .filter(|&bit| dispatch.rsrc2 >> bit & 1 != 0)
                    .count();
                let starts = usize::from(dispatch.user_sgprs()) + ids;
                let group = places::Group {
                    threads: dispatch.threads,
                    coordinates: dispatch.thread_id_vgprs(),
                    alike: ((1_u128 << starts.min(126)) - 1) | (3 << EXEC_LO),
                };
                split::plan(instructions, blocks, group)
            } else {
                Err("groups that are not whole waves of 64")
            }
        }
        _ => Err("programs other than compute in waves of 64"),
    }
}

/// Why each half of the waves of 64 of `program` does not run on a PC wave
/// of its own: what ties the halves together, or what the translation of a
/// half does not take yet; `None` where they run apart.
pub fn halves_tied(program: &Program, signatures: &Signatures) -> Option<String> {
    let Ok(instructions) = isa::decode(&program.patched_code()) else {
        return Some(String::from("code that does not decode"));
    };
    let blocks = cfg::blocks(&instructions);
    match halves(program, &instructions, &blocks) {
        Ok(plan) => translate_with(program, signatures, &instructions, &blocks, Some(&plan))
            .err()
            .map(|refusal| format!("halves: {refusal}")),
        Err(reason) => Some(String::from(reason)),
    }
}

/// Translates `program`, decoded as `instructions` in `blocks`; each half
/// of its waves of 64 on a PC wave of its own as `split` plans.
fn translate_with(
    program: &Program,
    signatures: &Signatures,
    instructions: &[Instruction],
    blocks: &[BasicBlock],
    split: Option<&split::Plan>,
) -> Result<Translation, Refusal> {
    tally::restart();
    let mut translator = Translator::new(program);
    if let Some(plan) = split {
        translator.barriers.clone_from(&plan.barriers);
        translator.trades.clone_from(&plan.trades);
        translator.written.clone_from(&plan.written);
        translator.alone = plan.alone;
    }
    translator.far_jumps = (0..instructions.len())
        .filter(|&at| {
            instructions[at].flow() == isa::Flow::Stop
                && matches!(isa::flow_in(instructions, at), isa::Flow::Jump(_))
        })
        .map(|at| instructions[at].offset)
        .collect();
    translator.group_reads = reduce::group_reads(instructions, program.wave64);
    let main = translator.module.entry("main");
    let threads = match (&program.io, program.stage) {
        (StageIo::Compute(dispatch), Stage::Cs) => {
            if dispatch.rsrc2 & 1 != 0 {
                return Err(Refusal::Feature("scratch memory"));
            }
            translator.compute_prologue(dispatch, split.is_some())
        }
        (StageIo::Pixel { input_address, .. }, Stage::Ps) => {
            translator.kind = Kind::Pixel;
            translator.section = pixel::ordered_section(instructions, blocks);
            if !translator.section.is_empty() {
                translator.collision = Some(pixel::collision_register(instructions).ok_or(
                    Refusal::Feature("primitive-ordered shading without a collision wave ID"),
                )?);
                translator.interlocked =
                    pixel::interlocked(instructions, blocks, &translator.section);
                split::ordered_lanes(instructions, blocks, &translator.interlocked)
                    .map_err(Refusal::Feature)?;
            }
            translator.module.include_helpers(main);
            translator.pixel_interface(signatures, *input_address)?;
            translator.pixel_prologue(*input_address)?;
            [0; 3]
        }
        (StageIo::Vertex(stage), Stage::Vs) => {
            translator.kind = Kind::Vertex;
            vertex::check_lanes(instructions, &translator.group_reads)?;
            translator.vertex_interface(signatures, stage)?;
            translator.vertex_prologue(stage)?;
            [0; 3]
        }
        (StageIo::Geometry(stage), Stage::Gs) => {
            if blocks.len() != 1 {
                return Err(Refusal::Feature("geometry programs with branches"));
            }
            translator.kind = Kind::Geometry;
            translator.geometry_interface(signatures, stage)?;
            translator.geometry_prologue();
            [0; 3]
        }
        (StageIo::Vertex(stage), Stage::Es) => {
            translator.kind = Kind::Vertex;
            vertex::check_lanes(instructions, &translator.group_reads)?;
            translator.export_interface(signatures, stage)?;
            translator.export_prologue(stage)?;
            [0; 3]
        }
        (StageIo::Mesh(stage), Stage::Ms) => {
            translator.kind = Kind::Mesh;
            translator.stage_outputs(&signatures.output, &stage.outputs, stage.clip_control)?;
            translator.drop_barriers(instructions, blocks);
            translator.mesh_prologue(stage)?
        }
        _ => return Err(Refusal::Stage(program.stage.name())),
    };
    #[cfg(test)]
    translator.absent_lanes_for_tests();
    translator.lower_blocks(instructions, blocks)?;
    if let Some(refusal) = translator.ordering_refusal() {
        return Err(refusal);
    }
    translator.check_distances()?;
    translator.ssa.finish(&mut translator.module);
    let replaced = translator.module.simplify();
    translator.settle_samplers(&replaced)?;
    let kind = translator.kind;
    let samplers = std::mem::take(&mut translator.samplers);
    Ok(Translation {
        container: translator.finish(main, threads),
        kind,
        threads,
        split: split.is_some(),
        samplers,
        endless: blocks
            .iter()
            .filter(|block| block.endless)
            .map(|block| instructions[block.end - 1].offset)
            .collect(),
    })
}

impl<'a> Translator<'a> {
    /// A translator for `program`.
    fn new(program: &'a Program) -> Self {
        let mut module = Module::new();
        let types = Types {
            void: module.void(),
            bit: module.int(1),
            byte: module.int(8),
            int: module.int(32),
            long: module.int(64),
            float: module.float(),
            double: module.double(),
            handle: module.handle_type(),
        };
        let mut kinds = vec![types.int; VARIABLES];
        kinds[SCC] = types.bit;
        let block = module.block();
        let undef = module.undef(types.int);
        Self {
            program,
            module,
            ssa: Ssa::new(kinds),
            types,
            operations: HashMap::new(),
            block,
            halves: if program.wave64 { 2 } else { 1 },
            upper: None,
            barriers: Vec::new(),
            trades: Vec::new(),
            written: Vec::new(),
            alone: false,
            traded: None,
            trading: None,
            lane: undef,
            context: undef,
            directory: undef,
            sampled: undef,
            marked: Vec::new(),
            exec_full: false,
            rounds: usize::MAX,
            active: [None, None],
            lower_only: false,
            shared: None,
            kind: Kind::Compute,
            interface: io::Interface::default(),
            samplers: Vec::new(),
            pending: Vec::new(),
            entry: block,
            round16: Some(half::NEAREST),
            parked: Vec::new(),
            exports: export::Exports::default(),
            mesh: mesh::MeshState::default(),
            far_jumps: HashSet::new(),
            slots: HashMap::new(),
            slotted: [false; 256],
            present: None,
            group_reads: HashMap::new(),
            at: 0,
            next_half: None,
            geometry: geometry::Emitted::default(),
            section: HashSet::new(),
            ordering: false,
            interlocked: HashSet::new(),
            interlocking: false,
            crossed: false,
            ordered_views: Vec::new(),
            collision: None,
        }
    }

    /// The `i32` constant `value`.
    fn int(&mut self, value: u32) -> Value {
        self.module.i32(value)
    }

    /// The `i64` constant `value`.
    fn long(&mut self, value: u64) -> Value {
        self.module.i64(value)
    }

    /// `a op b`.
    fn binary(&mut self, op: Binary, a: Value, b: Value) -> Value {
        self.module.binary(self.block, op, a, b)
    }

    /// Whether `a` and `b` meet `predicate`.
    fn compare(&mut self, predicate: Predicate, a: Value, b: Value) -> Value {
        self.module.compare(self.block, predicate, a, b)
    }

    /// `if_true` when `condition` holds, else `if_false`.
    fn select(&mut self, condition: Value, if_true: Value, if_false: Value) -> Value {
        self.module.select(self.block, condition, if_true, if_false)
    }

    /// `value` converted by `op` to `to`.
    fn cast(&mut self, op: Cast, value: Value, to: Type) -> Value {
        self.module.cast(self.block, op, value, to)
    }

    /// The `i32` bits of the float `value`.
    fn float_bits(&mut self, value: Value) -> Value {
        let int = self.types.int;
        self.cast(Cast::Bitcast, value, int)
    }

    /// The float of `i32` bits `value`.
    fn float_of(&mut self, value: Value) -> Value {
        let float = self.types.float;
        self.cast(Cast::Bitcast, value, float)
    }

    /// The float bits `bits` as a colour is written: 0 for a NaN or an
    /// infinity, which the game's blur, bloom and temporal passes would
    /// spread into black that stays. Tested on the bits, which the PC's
    /// compiler does not fold away.
    fn finite_bits(&mut self, bits: Value) -> Value {
        let [magnitude_mask, infinity, zero] =
            [0x7FFF_FFFF, 0x7F80_0000, 0].map(|value| self.int(value));
        let magnitude = self.binary(Binary::And, bits, magnitude_mask);
        let unfinished = self.compare(Predicate::UGe, magnitude, infinity);
        self.select(unfinished, zero, bits)
    }

    /// The float bits `bits` of a colour a pixel program writes: finite as
    /// [`Translator::finite_bits`] makes it, and held within the largest
    /// magnitude a 16-bit float target keeps without rounding to infinity.
    fn colour_bits(&mut self, bits: Value) -> Value {
        let float = self.types.float;
        let finite = self.finite_bits(bits);
        let value = self.float_of(finite);
        let [low, high] = [-HDR_MOST, HDR_MOST].map(|bound| self.module.f32(bound.to_bits()));
        let raised = self.call(
            Operation::FMax,
            float,
            float,
            &[float, float],
            &[value, low],
        );
        let held = self.call(
            Operation::FMin,
            float,
            float,
            &[float, float],
            &[raised, high],
        );
        self.float_bits(held)
    }

    /// The condition `value` as an `i32` of 0 or 1.
    fn widen(&mut self, value: Value) -> Value {
        let int = self.types.int;
        self.cast(Cast::ZExt, value, int)
    }

    /// The low and high `i32` halves of the `i64` `value`.
    fn split(&mut self, value: Value) -> (Value, Value) {
        let int = self.types.int;
        let thirty_two = self.long(32);
        let high = self.binary(Binary::LShr, value, thirty_two);
        (
            self.cast(Cast::Trunc, value, int),
            self.cast(Cast::Trunc, high, int),
        )
    }

    /// The `i64` of `i32` halves `low` and `high`.
    fn join(&mut self, low: Value, high: Value) -> Value {
        let long = self.types.long;
        let low = self.cast(Cast::ZExt, low, long);
        let high = self.cast(Cast::ZExt, high, long);
        let thirty_two = self.long(32);
        let high = self.binary(Binary::Shl, high, thirty_two);
        self.binary(Binary::Or, low, high)
    }

    /// The function of DXIL `operation` for `overload`, declared once.
    fn operation(
        &mut self,
        operation: Operation,
        overload: Type,
        result: Type,
        parameters: &[Type],
    ) -> Value {
        if let Some(&function) = self.operations.get(&(operation, overload)) {
            return function;
        }
        let function = self
            .module
            .operation(operation, overload, result, parameters);
        self.operations.insert((operation, overload), function);
        function
    }

    /// A call of DXIL `operation` for `overload`, giving `result`, with
    /// `arguments` of `parameters`.
    fn call(
        &mut self,
        operation: Operation,
        overload: Type,
        result: Type,
        parameters: &[Type],
        arguments: &[Value],
    ) -> Value {
        let function = self.operation(operation, overload, result, parameters);
        self.module
            .call_operation(self.block, function, operation, arguments)
    }

    /// The value of `variable` here.
    fn read(&mut self, variable: Variable) -> Value {
        self.ssa.read(&mut self.module, self.block, variable)
    }

    /// Sets `variable` to `value` from here on.
    fn write(&mut self, variable: Variable, value: Value) {
        self.ssa.write(self.block, variable, value);
    }

    /// The scalar register `register`.
    fn scalar(&mut self, register: u8) -> Value {
        if register == NULL {
            return self.int(0);
        }
        self.read(scalar_variable(register))
    }

    /// Sets scalar register `register`. A PC wave running one half of a
    /// wave of 64 keeps zero in the other half's word of `EXEC`, and a
    /// program whose upper half holds no lanes keeps zero in its upper word.
    fn set_scalar(&mut self, register: u8, value: Value) {
        if register == NULL {
            return;
        }
        let mut value = value;
        if register == EXEC_LO || register == EXEC_HI {
            self.exec_full = false;
            self.active = [None, None];
            if let Some(upper) = self.upper {
                let zero = self.int(0);
                value = if register == EXEC_HI {
                    self.select(upper, value, zero)
                } else {
                    self.select(upper, zero, value)
                };
            } else if self.lower_only && register == EXEC_HI {
                value = self.int(0);
            }
        }
        self.write(scalar_variable(register), value);
    }

    /// Whether lane masks take two words: in a wave of 64, whether its
    /// halves run on one PC wave or two.
    fn wide_masks(&self) -> bool {
        self.halves == 2 || self.upper.is_some()
    }

    /// Whether `half` is the upper half of a wave of 64, as an `i1`: in a
    /// PC wave running one half, whether it runs the upper.
    fn upper_half(&mut self, half: u8) -> Value {
        match self.upper {
            Some(upper) => upper,
            None => self.module.bool(half == 1),
        }
    }

    /// The word of the lane mask from scalar register `register` holding
    /// `half`'s lanes.
    fn mask_word(&mut self, register: u8, half: u8) -> Value {
        match self.upper {
            Some(upper) => {
                let low = self.scalar(register);
                let high = self.scalar(register.wrapping_add(1));
                self.select(upper, high, low)
            }
            None => self.scalar(register.wrapping_add(half)),
        }
    }

    /// The `i64` lane mask `value` with only the word of this PC wave's
    /// half kept, where it runs one half of a wave of 64.
    fn own_mask(&mut self, value: Value) -> Value {
        let Some(upper) = self.upper else {
            return value;
        };
        let high = self.long(0xFFFF_FFFF_0000_0000);
        let low = self.long(0xFFFF_FFFF);
        let kept = self.select(upper, high, low);
        self.binary(Binary::And, value, kept)
    }

    /// What the halves trade at the instruction being lowered.
    fn trade(&self) -> Option<split::Trade> {
        self.trade_at(self.at)
    }

    /// What the halves trade at the instruction at offset `offset`.
    fn trade_at(&self, offset: u32) -> Option<split::Trade> {
        self.trades
            .binary_search_by_key(&offset, |&(at, _)| at)
            .ok()
            .map(|at| self.trades[at].1)
    }

    /// The condition of the conditional branch `name` as the console takes
    /// it, each half of a wave on a PC wave of its own: whether the pair
    /// from field `field` is zero over the whole wave, each half's word
    /// traded.
    fn tied_condition(&mut self, name: &str, field: u8) -> Value {
        let flag = self.own_flag(field);
        let other = self.trade_halves(&[flag])[0];
        let either = self.binary(Binary::Or, flag, other);
        self.taken(name, either)
    }

    /// The condition of the conditional branch `name` as every wave of the
    /// group takes it alike: whether the pair from field `field` is zero
    /// over the whole group, each half of each wave giving whether its own
    /// word is.
    fn grouped_condition(&mut self, name: &str, field: u8) -> Value {
        let flag = self.own_flag(field);
        let any = self.trade_all(flag);
        self.taken(name, any)
    }

    /// 1 where this PC wave's half's word of the pair from field `field` is
    /// not zero, else 0.
    fn own_flag(&mut self, field: u8) -> Value {
        let own = self.mask_word(field, 0);
        let zero = self.int(0);
        let set = self.compare(Predicate::Ne, own, zero);
        let one = self.int(1);
        self.select(set, one, zero)
    }

    /// Whether the conditional branch `name` is taken where `any` says
    /// whether what it tests is not zero.
    fn taken(&mut self, name: &str, any: Value) -> Value {
        let zero = self.int(0);
        let predicate = if matches!(
            name,
            "s_cbranch_execz" | "s_cbranch_vccz" | "s_cbranch_scc0"
        ) {
            Predicate::Eq
        } else {
            Predicate::Ne
        };
        self.compare(predicate, any, zero)
    }

    /// The values the PC wave running the other half of this wave of 64
    /// holds for `values`, each the same in every lane of its wave: each
    /// wave writes its own to a group-shared array and reads the other's
    /// between barriers.
    fn trade_halves(&mut self, values: &[Value]) -> Vec<Value> {
        let Some(upper) = self.upper else {
            return values.to_vec();
        };
        let (array, base, _) = self.trade_array();
        let zero = self.int(0);
        let width = self.int(TRADED);
        let own = self.select(upper, width, zero);
        let own = self.binary(Binary::Add, base, own);
        let other = self.select(upper, zero, width);
        let other = self.binary(Binary::Add, base, other);
        for (&value, index) in values.iter().zip(0..TRADED) {
            let step = self.int(index);
            let at = self.binary(Binary::Add, own, step);
            let element = self.module.element(self.block, array, &[zero, at]);
            self.module.store(self.block, element, value);
        }
        self.barrier(BARRIER_GROUP_SHARED);
        let mut read = Vec::with_capacity(values.len());
        for index in (0..TRADED).take(values.len()) {
            let step = self.int(index);
            let at = self.binary(Binary::Add, other, step);
            let element = self.module.element(self.block, array, &[zero, at]);
            read.push(self.module.load(self.block, element, false));
        }
        self.barrier(BARRIER_GROUP_SHARED);
        read
    }

    /// The group-shared array the halves trade through, made the first
    /// time; the first element this PC wave's wave of 64 trades through,
    /// and how many waves of 64 a group holds.
    fn trade_array(&mut self) -> (Value, Value, u32) {
        let (base, waves) = match self.trading {
            Some(trading) => trading,
            None => (self.int(0), 1),
        };
        let array = if let Some(array) = self.traded {
            array
        } else {
            let int = self.types.int;
            let ty = self.module.array(u64::from(waves * 2 * TRADED), int);
            let array = self.module.global("ravana.halves", ty, 3, None);
            self.traded = Some(array);
            array
        };
        (array, base, waves)
    }

    /// The bitwise or of `value`, the same in every lane of a PC wave, over
    /// every PC wave of the group: each writes its own to the group-shared
    /// array of trades and reads all of them between barriers.
    fn trade_all(&mut self, value: Value) -> Value {
        let Some(upper) = self.upper else {
            return value;
        };
        let (array, base, waves) = self.trade_array();
        let zero = self.int(0);
        let width = self.int(TRADED);
        let own = self.select(upper, width, zero);
        let own = self.binary(Binary::Add, base, own);
        let element = self.module.element(self.block, array, &[zero, own]);
        self.module.store(self.block, element, value);
        self.barrier(BARRIER_GROUP_SHARED);
        let mut any = zero;
        for slot in 0..waves * 2 {
            let at = self.int(slot * TRADED);
            let element = self.module.element(self.block, array, &[zero, at]);
            let read = self.module.load(self.block, element, false);
            any = self.binary(Binary::Or, any, read);
        }
        self.barrier(BARRIER_GROUP_SHARED);
        any
    }

    /// The `i64` lane mask from scalar register `register` as the console
    /// holds it, a PC wave running one half taking the other's word from it.
    fn whole_mask(&mut self, register: u8) -> Value {
        let own = self.mask_word(register, 0);
        let other = self.trade_halves(&[own])[0];
        let upper = self.upper.unwrap_or_else(|| self.module.bool(false));
        let low = self.select(upper, other, own);
        let high = self.select(upper, own, other);
        self.join(low, high)
    }

    /// This lane's place in its wave of 64, or of 32: the PC lane, in the
    /// upper half 32 more.
    fn console_lane(&mut self, half: u8) -> Value {
        let upper = self.upper_half(half);
        let thirty_two = self.int(32);
        let zero = self.int(0);
        let base = self.select(upper, thirty_two, zero);
        self.binary(Binary::Add, base, self.lane)
    }

    /// The scalar register pair from `register`, as an `i64`.
    fn scalar_pair(&mut self, register: u8) -> Value {
        let low = self.scalar(register);
        let high = self.scalar(register.wrapping_add(1));
        self.join(low, high)
    }

    /// Sets the scalar register pair from `register` to the `i64` `value`.
    fn set_scalar_pair(&mut self, register: u8, value: Value) {
        let (low, high) = self.split(value);
        self.set_scalar(register, low);
        self.set_scalar(register.wrapping_add(1), high);
    }

    /// Vector register `register` of `half`.
    fn vgpr(&mut self, register: u8, half: u8) -> Value {
        self.read(vgpr_variable(register, half))
    }

    /// Whether this lane's `half` is active, as a condition.
    fn active(&mut self, half: u8) -> Value {
        let exec = self.mask_word(EXEC_LO, half);
        if let Some((seen, active)) = self.active[usize::from(half)]
            && seen == exec
        {
            return active;
        }
        if self.module.int_value(exec) == Some(-1) {
            return self.module.bool(true);
        }
        let shifted = self.binary(Binary::LShr, exec, self.lane);
        let one = self.int(1);
        let bit = self.binary(Binary::And, shifted, one);
        let zero = self.int(0);
        let active = self.compare(Predicate::Ne, bit, zero);
        self.active[usize::from(half)] = Some((exec, active));
        active
    }

    /// The lane mask whose bit for this lane `condition` tests, when it is
    /// a condition [`Translator::active`] made.
    fn tested_mask(&self, condition: Value) -> Option<Value> {
        let &Op::Compare(Predicate::Ne, bit, zero) = self.module.op_of(condition)? else {
            return None;
        };
        let &Op::Binary(Binary::And, shifted, one) = self.module.op_of(bit)? else {
            return None;
        };
        let &Op::Binary(Binary::LShr, mask, lane) = self.module.op_of(shifted)? else {
            return None;
        };
        let pattern = self.module.int_value(zero) == Some(0)
            && self.module.int_value(one) == Some(1)
            && lane == self.lane;
        pattern.then_some(mask)
    }

    /// The bits `value` holds in every lane of `half` active here: those of
    /// a constant, or of the constant a vector write gave the lanes active
    /// under a mask that holds every lane active now; `None` when unknown.
    fn active_constant(&mut self, value: Value, half: u8) -> Option<u32> {
        let bits = |translator: &Self, value: Value| {
            translator
                .module
                .int_value(value)
                .and_then(|value| u32::try_from(value & 0xFFFF_FFFF).ok())
        };
        if let Some(found) = bits(self, value) {
            return Some(found);
        }
        let &Op::Select(condition, chosen, _) = self.module.op_of(value)? else {
            return None;
        };
        let written = self.tested_mask(condition)?;
        let now = self.mask_word(EXEC_LO, half);
        if !self.module.bits_within(now, written) {
            return None;
        }
        bits(self, chosen)
    }

    /// Sets vector register `register` of `half` to `value` where the lane
    /// is active.
    fn set_vgpr(&mut self, register: u8, half: u8, value: Value) {
        let value = if self.exec_full {
            value
        } else {
            let old = self.vgpr(register, half);
            let active = self.active(half);
            self.select(active, value, old)
        };
        self.write(vgpr_variable(register, half), value);
        self.forget_slots(register);
    }

    /// The slot of lane `lane` of vector register `register`: its value
    /// variable and its validity variable, made the first time.
    fn lane_slot(&mut self, register: u8, lane: u8) -> (Variable, Variable) {
        if let Some(&found) = self.slots.get(&(register, lane)) {
            return found;
        }
        let made = (
            self.ssa.variable(self.types.int),
            self.ssa.variable(self.types.bit),
        );
        self.slots.insert((register, lane), made);
        self.slotted[usize::from(register)] = true;
        made
    }

    /// Marks the lane slots of vector register `register` stale: a write
    /// other than `v_writelane_b32` may change any of its lanes.
    fn forget_slots(&mut self, register: u8) {
        if !self.slotted[usize::from(register)] {
            return;
        }
        let stale: Vec<Variable> = self
            .slots
            .iter()
            .filter(|&(&(at, _), _)| at == register)
            .map(|(_, &(_, valid))| valid)
            .collect();
        let no = self.module.bool(false);
        for valid in stale {
            self.write(valid, no);
        }
    }

    /// Sets vector registers from `register` of `half` to the `i64`
    /// `value`.
    fn set_vgpr_pair(&mut self, register: u8, half: u8, value: Value) {
        let (low, high) = self.split(value);
        self.set_vgpr(register, half, low);
        self.set_vgpr(register.wrapping_add(1), half, high);
    }

    /// The bits of inline float `value` for an operand of type `ty`.
    fn inline_float(&mut self, value: isa::InlineFloat, ty: Ty) -> Value {
        let float = value.value();
        match ty {
            Ty::F64 | Ty::U64 if value == isa::InlineFloat::InverseTwoPi => {
                self.long(INVERSE_TWO_PI_DOUBLE)
            }
            Ty::F64 | Ty::U64 | Ty::PkF32 => self.long(f64::from(float).to_bits()),
            Ty::F16 | Ty::Pk16 => self.int(u32::from(half_bits(float))),
            _ => self.int(float.to_bits()),
        }
    }

    /// The value of source field `field` for an operand of type `ty` in
    /// `half`: an `i32`, or an `i64` for 64-bit types.
    fn source(&mut self, field: u16, ty: Ty, half: u8, literal: u32) -> Result<Value, Refusal> {
        let wide = ty.dwords(self.wide_masks()) == 2;
        let narrow = |translator: &mut Self, value: Value| {
            if wide {
                let long = translator.types.long;
                translator.cast(Cast::ZExt, value, long)
            } else {
                value
            }
        };
        Ok(match Operand::source(field, literal) {
            Operand::Int(value) => {
                if wide {
                    self.long(i64::from(value).cast_unsigned())
                } else {
                    self.int(i32::from(value).cast_unsigned())
                }
            }
            Operand::Float(value) => self.inline_float(value, ty),
            Operand::Literal(value) => match ty {
                Ty::F64 => self.long(u64::from(value) << 32),
                _ if wide => self.long(u64::from(value)),
                _ => self.int(value),
            },
            Operand::Vgpr(register) => {
                if wide {
                    let low = self.vgpr(register, half);
                    let high = self.vgpr(register.wrapping_add(1), half);
                    self.join(low, high)
                } else {
                    self.vgpr(register, half)
                }
            }
            Operand::Special(Special::PopsExitingWaveId) if !self.section.is_empty() => {
                if wide {
                    self.long(0)
                } else {
                    self.int(0)
                }
            }
            Operand::Special(special) => {
                let flag = match special {
                    Special::Scc => self.read(SCC),
                    Special::Vccz => {
                        let vcc = self.mask(VCC_LO);
                        let zero = self.long(0);
                        self.compare(Predicate::Eq, vcc, zero)
                    }
                    Special::Execz => {
                        let exec = self.mask(EXEC_LO);
                        let zero = self.long(0);
                        self.compare(Predicate::Eq, exec, zero)
                    }
                    _ => return Err(Refusal::Feature("aperture and LDS sources")),
                };
                let flag = self.widen(flag);
                narrow(self, flag)
            }
            Operand::Null => {
                if wide {
                    self.long(0)
                } else {
                    self.int(0)
                }
            }
            Operand::Other(_) => return Err(Refusal::Feature("reserved sources")),
            _ => {
                let register = u8::try_from(field).unwrap_or(NULL);
                if wide {
                    self.scalar_pair(register)
                } else {
                    self.scalar(register)
                }
            }
        })
    }

    /// The lane mask from scalar register `register` as an `i64`: one
    /// register in a wave of 32, a pair in a wave of 64, of which a PC wave
    /// running one half keeps its half's word.
    fn mask(&mut self, register: u8) -> Value {
        if self.wide_masks() {
            let pair = self.scalar_pair(register);
            self.own_mask(pair)
        } else {
            let low = self.scalar(register);
            let long = self.types.long;
            self.cast(Cast::ZExt, low, long)
        }
    }

    /// Sets the lane mask at scalar register `register` to the `i64` `value`.
    fn set_mask(&mut self, register: u8, value: Value) {
        if self.wide_masks() {
            self.set_scalar_pair(register, value);
        } else {
            let int = self.types.int;
            let low = self.cast(Cast::Trunc, value, int);
            self.set_scalar(register, low);
        }
    }

    /// The handle of the resource heap's descriptor `index`, a raw buffer
    /// read and written, rasterizer ordered in an ordered section while
    /// [`image::ORDER_BY_VIEWS`] says so; `varying` when lanes may differ.
    fn heap_buffer(&mut self, index: Value, varying: bool) -> Value {
        if image::ORDER_BY_VIEWS && self.ordering {
            let kind = properties::RAW_BUFFER | properties::WRITABLE;
            return self.ordered_handle(index, varying, [kind, 0]);
        }
        let types = self.types;
        let flag = self.module.bool(varying);
        let no = self.module.bool(false);
        let handle = self.call(
            Operation::CreateHandleFromHeap,
            types.void,
            types.handle,
            &[types.int, types.bit, types.bit],
            &[index, no, flag],
        );
        let props = self.module.properties_type();
        let kind = self.int(properties::RAW_BUFFER | properties::WRITABLE);
        let zero = self.int(0);
        let described = self.module.aggregate(props, &[kind, zero]);
        self.call(
            Operation::AnnotateHandle,
            types.void,
            types.handle,
            &[types.handle, props],
            &[handle, described],
        )
    }

    /// The rasterizer ordered handle of the resource heap's descriptor
    /// `index`, a view of properties `properties`, taken through the table
    /// of its kind's register space; `varying` when lanes may differ.
    fn ordered_handle(&mut self, index: Value, varying: bool, properties: [u32; 2]) -> Value {
        let properties = [
            properties[0] | properties::RASTERIZER_ORDERED,
            properties[1],
        ];
        let kind = self
            .ordered_views
            .iter()
            .position(|&known| known == properties)
            .unwrap_or_else(|| {
                self.ordered_views.push(properties);
                self.ordered_views.len() - 1
            });
        let space = ORDERED_SPACE.saturating_add(u32::try_from(kind).unwrap_or(u32::MAX));
        let types = self.types;
        let binding = self.module.binding_type();
        let zero = self.int(0);
        let last = self.int(u32::MAX);
        let space = self.int(space);
        let class = self.module.i8(UAV_CLASS);
        let range = self.module.aggregate(binding, &[zero, last, space, class]);
        let flag = self.module.bool(varying);
        let handle = self.call(
            Operation::CreateHandleFromBinding,
            types.void,
            types.handle,
            &[binding, types.int, types.bit],
            &[range, index, flag],
        );
        let props = self.module.properties_type();
        let [kind, shape] = properties.map(|value| self.int(value));
        let described = self.module.aggregate(props, &[kind, shape]);
        self.call(
            Operation::AnnotateHandle,
            types.void,
            types.handle,
            &[types.handle, props],
            &[handle, described],
        )
    }

    /// Why the program's ordered section cannot run on the PC, if it
    /// cannot: a lane reading another from the section on, or more kinds
    /// of ordered views than the table holds.
    fn ordering_refusal(&self) -> Option<Refusal> {
        if self.crossed {
            return Some(Refusal::Feature(
                "lanes read across in or after a primitive-ordered section",
            ));
        }
        (self.ordered_views.len() > ORDERED_SPACES as usize).then_some(Refusal::Feature(
            "more kinds of ordered views than the PC's table holds",
        ))
    }

    /// The records of the kinds of ordered views the program writes, and
    /// their bindings in the validation data.
    fn ordered_resources(&mut self) -> (Vec<Metadata>, Vec<BoundResource>) {
        let ordered = std::mem::take(&mut self.ordered_views);
        let records = (0_u32..)
            .zip(&ordered)
            .map(|(id, &properties)| self.ordered_record(id, properties))
            .collect();
        let bound = (ORDERED_SPACE..)
            .zip(&ordered)
            .map(|(space, &[kind, _])| {
                let code = kind & 0xFF;
                BoundResource {
                    class: if code == properties::RAW_BUFFER {
                        RAW_VIEW
                    } else {
                        TYPED_VIEW
                    },
                    space,
                    lower: 0,
                    upper: u32::MAX,
                    kind: code,
                }
            })
            .collect();
        (records, bound)
    }

    /// The record of ordered view kind `id`, of properties `properties`:
    /// every view of the heap from `u0` of its register space.
    fn ordered_record(&mut self, id: u32, [kind, shape]: [u32; 2]) -> Metadata {
        let code = kind & 0xFF;
        let component = (code != properties::RAW_BUFFER).then_some(shape & 0xFF);
        let float = component.is_some_and(|component| FLOAT_COMPONENTS.contains(&component));
        let field = if float {
            self.types.float
        } else {
            self.types.int
        };
        let name = match component {
            Some(component) => format!("class.RasterizerOrdered.{code}.{component}"),
            None => String::from("struct.RasterizerOrderedByteAddressBuffer"),
        };
        let ty = self.module.structure(Some(&name), &[field]);
        let resource = Bound {
            id,
            ty,
            register: 0,
            space: ORDERED_SPACE + id,
        };
        self.module.ordered_view(resource, code, component)
    }

    /// The `i32` at dword `index` of the context buffer.
    fn context_dword(&mut self, index: u32) -> Value {
        let types = self.types;
        let row_type = self.module.row_type(types.int);
        let row = self.int(index / 4);
        let context = self.context;
        let loaded = self.call(
            Operation::CBufferLoadLegacy,
            types.int,
            row_type,
            &[types.handle, types.int],
            &[context, row],
        );
        self.module.extract(self.block, loaded, index % 4)
    }

    /// Sets up the context buffer, the memory directory and this lane's
    /// index; done first in the entry block.
    fn common_prologue(&mut self) {
        let types = self.types;
        let binding = self.module.binding_type();
        let zero = self.int(0);
        let class = self.module.i8(2);
        let range = self.module.aggregate(binding, &[zero, zero, zero, class]);
        let no = self.module.bool(false);
        let bound = self.call(
            Operation::CreateHandleFromBinding,
            types.void,
            types.handle,
            &[binding, types.int, types.bit],
            &[range, zero, no],
        );
        let props = self.module.properties_type();
        let kind = self.int(properties::CONSTANT_BUFFER);
        let size = self.int(CONTEXT_BYTES);
        let described = self.module.aggregate(props, &[kind, size]);
        self.context = self.call(
            Operation::AnnotateHandle,
            types.void,
            types.handle,
            &[types.handle, props],
            &[bound, described],
        );
        self.lane = self.call(Operation::WaveGetLaneIndex, types.void, types.int, &[], &[]);
        let index = self.context_dword(memory::DIRECTORY_SLOT);
        self.directory = self.heap_buffer(index, false);
        let index = self.context_dword(memory::SAMPLED_SLOT);
        self.sampled = self.heap_buffer(index, false);
        self.rounds = self.ssa.variable(types.int);
        let none = self.int(0);
        self.write(self.rounds, none);
    }

    /// Loads the user data into the first `count` scalar registers.
    fn user_data(&mut self, count: u8) {
        for register in 0..count {
            let value = self.context_dword(u32::from(register));
            self.set_scalar(register, value);
        }
    }

    /// The prologue of a compute program: the context, user data, system
    /// values and the lanes present; the PC thread-group size. Each half of
    /// a wave of 64 runs on a PC wave of its own when `split`.
    fn compute_prologue(&mut self, dispatch: &Dispatch, split: bool) -> [u32; 3] {
        self.ssa.seal(&mut self.module, self.block);
        self.common_prologue();
        let types = self.types;
        let users = dispatch.user_sgprs();
        self.user_data(users);
        let mut next = users;
        for (bit, axis) in [(7, 0), (8, 1), (9, 2)] {
            if dispatch.rsrc2 >> bit & 1 != 0 {
                let axis = self.int(axis);
                let id = self.call(
                    Operation::GroupId,
                    types.int,
                    types.int,
                    &[types.int],
                    &[axis],
                );
                self.set_scalar(next, id);
                next += 1;
            }
        }
        let console_lanes = if self.halves == 2 { 64 } else { 32 };
        let total: u32 = dispatch.threads.iter().product();
        let flat = self.call(
            Operation::FlattenedThreadIdInGroup,
            types.int,
            types.int,
            &[],
            &[],
        );
        if dispatch.rsrc2 >> 10 & 1 != 0 {
            let lanes = self.int(if split { console_lanes } else { HOST_LANES });
            let wave = self.binary(Binary::UDiv, flat, lanes);
            let six = self.int(6);
            let shifted = self.binary(Binary::Shl, wave, six);
            let waves = self.int(total.div_ceil(console_lanes));
            let info = self.binary(Binary::Or, shifted, waves);
            self.set_scalar(next, info);
        }
        if split {
            return self.split_lanes(dispatch, flat);
        }
        let host_threads = total.div_ceil(console_lanes) * HOST_LANES;
        for half in 0..self.halves {
            let wave = {
                let lanes = self.int(HOST_LANES);
                self.binary(Binary::UDiv, flat, lanes)
            };
            let base = {
                let size = self.int(console_lanes);
                self.binary(Binary::Mul, wave, size)
            };
            let offset = self.int(u32::from(half) * HOST_LANES);
            let lane_base = self.binary(Binary::Add, base, offset);
            let thread = self.binary(Binary::Add, lane_base, self.lane);
            let limit = self.int(total);
            let present = self.compare(Predicate::ULt, thread, limit);
            let ballot = if half == 1 && total <= HOST_LANES {
                self.int(0)
            } else {
                self.ballot(present)
            };
            self.set_scalar(if half == 0 { EXEC_LO } else { EXEC_HI }, ballot);
            self.thread_ids(dispatch, thread, half);
        }
        if self.halves == 1 {
            let zero = self.int(0);
            self.set_scalar(EXEC_HI, zero);
        }
        self.exec_full = total.is_multiple_of(console_lanes);
        self.active = [None, None];
        [host_threads, 1, 1]
    }

    /// The lanes of a compute program whose groups are whole waves of 64, or
    /// one wave partly filled, each half running on a PC wave of its own,
    /// `flat` its thread's index in the group; the PC thread-group size. A
    /// half's word of `EXEC` holds the lanes its PC wave runs.
    fn split_lanes(&mut self, dispatch: &Dispatch, flat: Value) -> [u32; 3] {
        self.halves = 1;
        let thirty_two = self.int(32);
        let bit = self.binary(Binary::And, flat, thirty_two);
        let zero = self.int(0);
        self.upper = Some(self.compare(Predicate::Ne, bit, zero));
        let total: u32 = dispatch.threads.iter().product();
        let whole = total.is_multiple_of(64);
        let sixty_four = self.int(64);
        let wave = self.binary(Binary::UDiv, flat, sixty_four);
        let stride = self.int(2 * TRADED);
        let base = self.binary(Binary::Mul, wave, stride);
        self.trading = Some((base, total.div_ceil(64)));
        let every = if whole {
            self.int(u32::MAX)
        } else {
            let yes = self.module.bool(true);
            self.ballot(yes)
        };
        self.set_scalar(EXEC_LO, every);
        self.set_scalar(EXEC_HI, every);
        self.thread_ids(dispatch, flat, 0);
        self.exec_full = whole;
        self.active = [None, None];
        [total, 1, 1]
    }

    /// Writes the thread IDs of console thread `thread` into the vector
    /// registers of `half` the dispatch gives them in.
    fn thread_ids(&mut self, dispatch: &Dispatch, thread: Value, half: u8) {
        let [x, y, _] = dispatch.threads;
        let ids = [
            {
                let width = self.int(x);
                self.binary(Binary::URem, thread, width)
            },
            {
                let width = self.int(x);
                let row = self.binary(Binary::UDiv, thread, width);
                let height = self.int(y);
                self.binary(Binary::URem, row, height)
            },
            {
                let plane = self.int(x * y);
                self.binary(Binary::UDiv, thread, plane)
            },
        ];
        let components = usize::from(dispatch.thread_id_vgprs());
        for (register, id) in (0_u8..).zip(ids).take(components) {
            self.write(vgpr_variable(register, half), id);
        }
    }

    /// This lane's bit of a lane mask, set where `condition` holds, the
    /// other lanes' left clear.
    fn own_bit(&mut self, condition: Value) -> Value {
        let one = self.int(1);
        let bit = self.binary(Binary::Shl, one, self.lane);
        let zero = self.int(0);
        self.select(condition, bit, zero)
    }

    /// A wave-wide mask of the lanes for which `condition` holds, as the
    /// low `i32` of the PC wave's ballot.
    fn ballot(&mut self, condition: Value) -> Value {
        if self.module.int_value(condition) == Some(0) {
            return self.int(0);
        }
        let types = self.types;
        let four = self.module.four_type();
        let ballot = self.call(
            Operation::WaveActiveBallot,
            types.void,
            four,
            &[types.bit],
            &[condition],
        );
        self.module.extract(self.block, ballot, 0)
    }

    /// Lowers every reached block, and the dispatchers that make the
    /// control flow reducible, in reverse postorder.
    fn lower_blocks(
        &mut self,
        instructions: &[Instruction],
        blocks: &[BasicBlock],
    ) -> Result<(), Refusal> {
        let reducible = cfg::reducible(blocks).ok_or(Refusal::Feature(
            "loops entered at blocks of loops around them",
        ))?;
        let nodes = blocks.len() + reducible.dispatchers.len();
        let int = self.types.int;
        let mut flow = Flow {
            hosts: (0..nodes).map(|_| self.module.block()).collect(),
            waiting: vec![0; nodes],
            selectors: reducible
                .dispatchers
                .iter()
                .map(|_| self.ssa.variable(int))
                .collect(),
            reducible: &reducible,
            blocks: blocks.len(),
        };
        let (root, selector) = flow.target(PROLOGUE, 0);
        let order = flow.order(blocks, root);
        let modes = half::entry_modes(instructions, blocks);
        let entry = self.known_zeros();
        let known = zeros::known_zeros(instructions, blocks, entry, self.program.wave64);
        self.parked = known.parked;
        let zeros = known.entries;
        for &node in &order {
            for next in flow.successors(blocks, node) {
                flow.waiting[next] += 1;
            }
        }
        flow.waiting[root] += 1;
        self.set_selector(&flow, selector);
        self.module.jump(self.block, flow.hosts[root]);
        self.reach(&mut flow, root);
        for node in order {
            self.block = flow.hosts[node];
            self.active = [None, None];
            let Some(block) = blocks.get(node) else {
                self.exec_full = false;
                self.lower_dispatcher(&mut flow, node - blocks.len());
                continue;
            };
            if node != 0 || !block.predecessors.is_empty() {
                self.exec_full = false;
            }
            self.round16 = modes.get(node).copied().flatten();
            self.pin_zeros(zeros.get(node).copied().unwrap_or_default());
            for instruction in &instructions[block.start..block.end] {
                let before = self.module.instructions.len();
                self.lower(instruction)?;
                tally::note(
                    instruction.name(),
                    self.module.instructions.len().saturating_sub(before),
                );
            }
            self.lower_exit(&mut flow, node, block, &instructions[block.end - 1])?;
        }
        Ok(())
    }

    /// The scalar registers the prologue leaves holding zero.
    fn known_zeros(&mut self) -> zeros::Zeros {
        (0..128_u8).fold(0, |known, register| {
            let value = self.scalar(register);
            if self.module.int_value(value) == Some(0) {
                known | 1 << register
            } else {
                known
            }
        })
    }

    /// Sets the scalar registers of `known` to zero where a block starts,
    /// which the analysis found zero on every path there.
    fn pin_zeros(&mut self, known: zeros::Zeros) {
        let zero = self.int(0);
        for register in (0..128_u8).filter(|&register| known >> register & 1 != 0) {
            if register != NULL {
                self.write(scalar_variable(register), zero);
            }
        }
    }

    /// Ends console block `at`, whose last instruction is `last`.
    fn lower_exit(
        &mut self,
        flow: &mut Flow<'_>,
        at: usize,
        block: &BasicBlock,
        last: &Instruction,
    ) -> Result<(), Refusal> {
        let (taken, fall) = match block.exit {
            Exit::Fall(next) | Exit::Jump(next) => (next, next),
            Exit::Branch { taken, fall } => (taken, fall),
            Exit::End => {
                self.end_program();
                return Ok(());
            }
        };
        if taken <= at || fall <= at {
            self.count_round();
        }
        let (taken_node, taken_selector) = flow.target(at, taken);
        let (fall_node, fall_selector) = flow.target(at, fall);
        if taken_node == fall_node {
            if let (Some((dispatcher, first)), Some((_, second))) = (taken_selector, fall_selector)
                && first != second
            {
                let condition = self.branch_condition(last)?;
                let (first, second) = (self.int(first), self.int(second));
                let selector = self.select(condition, first, second);
                self.write(flow.selectors[dispatcher], selector);
            } else {
                self.set_selector(flow, taken_selector);
            }
            self.module.jump(self.block, flow.hosts[taken_node]);
            self.reach(flow, taken_node);
            return Ok(());
        }
        let condition = self.branch_condition(last)?;
        self.set_selector(flow, taken_selector);
        self.set_selector(flow, fall_selector);
        self.module.branch(
            self.block,
            condition,
            flow.hosts[taken_node],
            flow.hosts[fall_node],
        );
        self.reach(flow, taken_node);
        self.reach(flow, fall_node);
        Ok(())
    }

    /// The rounds of its loops a wave of this program may go, across all of
    /// them, before the program ends where it is. The console goes round a
    /// loop for as long as its data says; data that is not there yet (a
    /// structure nobody built, a texture still a guard) can make that
    /// forever, and the PC's driver then resets the device. A program cut
    /// short gives wrong values, not a lost device: a pixel is discarded.
    fn round_limit(&self) -> u32 {
        match self.kind {
            Kind::Pixel => ROUNDS_PIXEL,
            Kind::Compute => ROUNDS_COMPUTE,
            Kind::Vertex | Kind::Geometry | Kind::Mesh => ROUNDS_GEOMETRY,
        }
    }

    /// Counts one more round of a loop for the wave, and ends the program
    /// here once it passes [`Self::round_limit`]; the code that follows runs
    /// in a block of its own.
    fn count_round(&mut self) {
        if self.rounds == usize::MAX {
            return;
        }
        let rounds = self.read(self.rounds);
        let one = self.int(1);
        let next = self.binary(Binary::Add, rounds, one);
        self.write(self.rounds, next);
        let limit = self.int(self.round_limit());
        let over = self.compare(Predicate::UGe, next, limit);
        let start = self.block;
        let stop = self.module.block();
        let go = self.module.block();
        self.module.branch(start, over, stop, go);
        self.ssa.connect(start, stop);
        self.ssa.connect(start, go);
        self.ssa.seal(&mut self.module, stop);
        self.ssa.seal(&mut self.module, go);
        self.block = stop;
        if self.kind == Kind::Pixel {
            let types = self.types;
            let yes = self.module.bool(true);
            self.call(
                Operation::Discard,
                types.void,
                types.void,
                &[types.bit],
                &[yes],
            );
        }
        self.end_program();
        self.block = go;
    }

    /// Ends a dispatcher's block by going to the entry its selector names.
    fn lower_dispatcher(&mut self, flow: &mut Flow<'_>, dispatcher: usize) {
        let targets = flow.reducible.dispatchers[dispatcher].targets.clone();
        let selector = self.read(flow.selectors[dispatcher]);
        let cases: Vec<(Value, Block)> = targets
            .iter()
            .zip(0_u32..)
            .skip(1)
            .map(|(&target, value)| (self.int(value), flow.hosts[target]))
            .collect();
        let default = targets
            .first()
            .map_or(self.block, |&first| flow.hosts[first]);
        self.module.switch(self.block, selector, default, &cases);
        for target in targets {
            self.reach(flow, target);
        }
    }

    /// Sets the selector of an edge into a dispatcher, if it is one.
    fn set_selector(&mut self, flow: &Flow<'_>, selector: Option<(usize, u32)>) {
        if let Some((dispatcher, value)) = selector {
            let value = self.int(value);
            self.write(flow.selectors[dispatcher], value);
        }
    }

    /// Records control going from the current block to node `to`, sealing
    /// it once all its predecessors are done.
    fn reach(&mut self, flow: &mut Flow<'_>, to: usize) {
        self.ssa.connect(self.block, flow.hosts[to]);
        flow.waiting[to] -= 1;
        if flow.waiting[to] == 0 {
            self.ssa.seal(&mut self.module, flow.hosts[to]);
        }
    }

    /// The condition of the conditional branch `instruction`.
    fn branch_condition(&mut self, instruction: &Instruction) -> Result<Value, Refusal> {
        let name = instruction.name();
        match self.trade_at(instruction.offset) {
            Some(split::Trade::Branch(field)) => return Ok(self.tied_condition(name, field)),
            Some(split::Trade::Group(field)) => return Ok(self.grouped_condition(name, field)),
            _ => {}
        }
        let zero = self.long(0);
        Ok(match name {
            "s_cbranch_scc0" => {
                let scc = self.read(SCC);
                let yes = self.module.bool(true);
                self.binary(Binary::Xor, scc, yes)
            }
            "s_cbranch_scc1" => self.read(SCC),
            "s_cbranch_vccz" | "s_cbranch_vccnz" => {
                let vcc = self.mask(VCC_LO);
                let predicate = if name == "s_cbranch_vccz" {
                    Predicate::Eq
                } else {
                    Predicate::Ne
                };
                self.compare(predicate, vcc, zero)
            }
            "s_cbranch_execz" | "s_cbranch_execnz" => {
                let exec = self.mask(EXEC_LO);
                let predicate = if name == "s_cbranch_execz" {
                    Predicate::Eq
                } else {
                    Predicate::Ne
                };
                self.compare(predicate, exec, zero)
            }
            _ => return Err(Refusal::Opcode(name)),
        })
    }

    /// Lowers one instruction.
    fn lower(&mut self, instruction: &Instruction) -> Result<(), Refusal> {
        self.at = instruction.offset;
        self.ordering = self.section.contains(&instruction.offset);
        self.interlocking = self.interlocked.contains(&instruction.offset);
        let op = instruction
            .op()
            .ok_or(Refusal::Opcode("an unknown opcode"))?;
        if self.barriers.binary_search(&instruction.offset).is_ok() {
            self.group_barrier();
        }
        if let Some(lowered) = self.lower_stage(instruction, op) {
            return lowered;
        }
        match instruction.encoding {
            Encoding::Sop2 | Encoding::Sop1 | Encoding::Sopc | Encoding::Sopk => {
                self.lower_scalar(instruction, op)
            }
            Encoding::Sopp => self.lower_control(instruction, op),
            Encoding::Smem => self.lower_scalar_memory(instruction, op),
            Encoding::Vop2 | Encoding::Vop1 | Encoding::Vopc | Encoding::Vop3 => {
                self.lower_vector(instruction, op)
            }
            Encoding::Mubuf | Encoding::Mtbuf | Encoding::Global => {
                self.lower_vector_memory(instruction, op)
            }
            Encoding::Ds => self.lower_data_share(instruction, op),
            Encoding::Mimg => self.lower_image(instruction, op),
            Encoding::Vop3p => self.lower_packed(instruction, op),
            Encoding::Vintrp if self.kind == Kind::Pixel => {
                self.lower_interpolation(instruction, op)
            }
            Encoding::Exp if self.kind == Kind::Pixel => self.pixel_export(instruction),
            _ => Err(Refusal::Opcode(op.name)),
        }
    }

    /// Adds the view id state of a graphics program reading `inputs`
    /// vectors and writing `outputs`: every output depends on every input,
    /// as the validation data's table says.
    fn describe_view_ids(&mut self, inputs: u32, outputs: u32) {
        let mut state = vec![inputs * 4, outputs * 4];
        state.extend(output::dependencies(inputs, outputs));
        if self.kind == Kind::Geometry {
            state.extend([0; 3]);
        }
        let elements: Vec<u64> = state.iter().copied().map(u64::from).collect();
        let int = self.types.int;
        let array = self.module.array(elements.len() as u64, int);
        let data = self.module.data(array, &elements);
        let value = self.module.md_value(data);
        let node = self.module.md_node(&[Some(value)]);
        self.module.md_named("dx.viewIdState", &[node]);
    }

    /// Writes the metadata and wraps the module in its container.
    fn finish(mut self, main: Value, threads: [u32; 3]) -> Vec<u8> {
        let int = self.types.int;
        let ty = self.module.structure(Some("struct.Context"), &[int]);
        let context = self.module.constant_buffer(
            Bound {
                id: 0,
                ty,
                register: 0,
                space: 0,
            },
            CONTEXT_BYTES,
        );
        let (views, ordered) = self.ordered_resources();
        let resources = self.module.resource_lists(&[], &views, &[context], &[]);
        let graphics = self.kind != Kind::Compute;
        let interface = std::mem::take(&mut self.interface);
        let barycentrics = interface
            .inputs
            .iter()
            .any(|element| element.semantic == Semantic::Barycentrics);
        let signatures = if graphics {
            let inputs = self.module.signature_metadata(&interface.inputs);
            let outputs = self.module.signature_metadata(&interface.outputs);
            Some(self.module.md_node(&[inputs, outputs, None]))
        } else {
            None
        };
        self.module.describe(&Entry {
            function: main,
            name: "main",
            kind: self.kind,
            signatures,
            resources: Some(resources),
            flags: if barycentrics { BARYCENTRICS_FLAG } else { 0 } | self.pixel_flags(),
            threads: (self.kind == Kind::Compute).then_some(threads),
            wave_size: (self.kind == Kind::Compute).then_some(HOST_LANES),
            mesh: self.mesh_outputs(threads),
            geometry: self.geometry_state(),
        });
        let (input_vectors, output_vectors) = (
            signature::vectors(&interface.inputs),
            signature::vectors(&interface.outputs),
        );
        if self.kind == Kind::Mesh {
            self.describe_mesh_view_ids();
        } else if graphics {
            self.describe_view_ids(input_vectors, output_vectors);
        }
        let program = output::program(self.kind, &self.module.bitcode());
        let mut bound = vec![BoundResource {
            class: 2,
            space: 0,
            lower: 0,
            upper: 0,
            kind: properties::CONSTANT_BUFFER,
        }];
        bound.extend(ordered);
        let special = interface.writes_special(self.kind);
        let sample_frequency = interface.per_sample();
        let validation = output::validation(&Validation {
            kind: self.kind,
            threads: if matches!(self.kind, Kind::Compute | Kind::Mesh) {
                threads
            } else {
                [0; 3]
            },
            wave_size: (self.kind == Kind::Compute).then_some(HOST_LANES),
            resources: &bound,
            entry: "main",
            inputs: &interface.inputs,
            outputs: &interface.outputs,
            writes_special: special,
            sample_frequency,
            mesh: self.mesh_validation(),
            geometry: self.geometry_validation(),
        });
        let (input_part, output_part) = if graphics {
            (
                signature::part(&interface.inputs, true),
                signature::part(&interface.outputs, false),
            )
        } else {
            (output::empty_signature(), output::empty_signature())
        };
        let mut features = self.module.usage().features();
        if barycentrics {
            features |= BARYCENTRICS_FEATURE;
        }
        let features = output::features(features);
        output::build(&[
            (Tag(*b"SFI0"), &features),
            (Tag::ISG1, &input_part),
            (Tag::OSG1, &output_part),
            (Tag::PSV0, &validation),
            (Tag::DXIL, &program),
        ])
    }
}

/// The control flow being lowered: the console blocks, then dispatchers.
#[derive(Debug)]
struct Flow<'r> {
    /// Each node's block.
    hosts: Vec<Block>,
    /// Each node's predecessors not lowered yet.
    waiting: Vec<usize>,
    /// Each dispatcher's selector.
    selectors: Vec<Variable>,
    /// The dispatchers and the edges through them.
    reducible: &'r Reducible,
    /// How many console blocks there are.
    blocks: usize,
}

impl Flow<'_> {
    /// The node the edge from block `from` to block `to` reaches, and the
    /// selector it sets on the way.
    fn target(&self, from: usize, to: usize) -> (usize, Option<(usize, u32)>) {
        match self.reducible.redirected.get(&(from, to)) {
            Some(&(dispatcher, selector)) => {
                (self.blocks + dispatcher, Some((dispatcher, selector)))
            }
            None => (to, None),
        }
    }

    /// The nodes node `node` goes to, each once.
    fn successors(&self, blocks: &[BasicBlock], node: usize) -> Vec<usize> {
        let mut found: Vec<usize> = match blocks.get(node) {
            Some(block) => block
                .successors()
                .into_iter()
                .map(|to| self.target(node, to).0)
                .collect(),
            None => self
                .reducible
                .dispatchers
                .get(node - self.blocks)
                .map_or_else(Vec::new, |dispatcher| dispatcher.targets.clone()),
        };
        found.dedup();
        found
    }

    /// The nodes reached from `root`, in reverse postorder.
    fn order(&self, blocks: &[BasicBlock], root: usize) -> Vec<usize> {
        let mut seen = vec![false; self.hosts.len()];
        let mut order = Vec::with_capacity(self.hosts.len());
        seen[root] = true;
        let mut stack = vec![(root, self.successors(blocks, root))];
        while let Some((node, pending)) = stack.last_mut() {
            if let Some(next) = pending.pop() {
                if !seen[next] {
                    seen[next] = true;
                    let successors = self.successors(blocks, next);
                    stack.push((next, successors));
                }
            } else {
                order.push(*node);
                stack.pop();
            }
        }
        order.reverse();
        order
    }
}

/// The bits of `value` as a 16-bit float, rounded to nearest, ties to
/// even; for the inline constants, which are all normal 16-bit floats.
fn half_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = (bits >> 16) & 0x8000;
    if value == 0.0 {
        return u16::try_from(sign).unwrap_or(0);
    }
    let exponent = ((bits >> 23) & 0xFF).saturating_sub(127 - 15).clamp(1, 30);
    let mantissa = bits & 0x7F_FFFF;
    let kept = exponent << 10 | mantissa >> 13;
    let remainder = mantissa & 0x1FFF;
    let up = remainder > 0x1000 || (remainder == 0x1000 && kept & 1 != 0);
    u16::try_from(sign | (kept + u32::from(up))).unwrap_or(0)
}
