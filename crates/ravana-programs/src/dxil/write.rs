//! A module as LLVM 3.7 bitcode, in the order LLVM 3.7 writes a module:
//! attributes, types, the target, globals and functions, constants,
//! metadata, names, then the body. Values are numbered globals first, then
//! functions, constants and the body's results in block order, and
//! instructions name their operands relative to themselves. Instructions
//! that do not matter are left out, and so are declarations nothing calls,
//! which the validator refuses.

use super::bitstream::{Bitstream, characters, signed};
use super::module::{
    Attributes, Block, Constant, MetadataDef, Module, Op, Terminator, Type, TypeDef, Value,
};
use super::usage::Need;

/// The module block.
const MODULE_BLOCK: u64 = 8;

/// The attribute lists block.
const ATTRIBUTE_BLOCK: u64 = 9;

/// The attribute groups block.
const ATTRIBUTE_GROUP_BLOCK: u64 = 10;

/// The constants block.
const CONSTANTS_BLOCK: u64 = 11;

/// A function body's block.
const FUNCTION_BLOCK: u64 = 12;

/// The value names block.
const NAMES_BLOCK: u64 = 14;

/// The metadata block.
const METADATA_BLOCK: u64 = 15;

/// The types block.
const TYPE_BLOCK: u64 = 17;

/// The target triple of DXIL.
const TRIPLE: &str = "dxil-ms-dx";

/// The data layout of DXIL without native 16-bit types.
const DATA_LAYOUT: &str =
    "e-m:e-p:32:32-i1:32-i8:32-i16:32-i32:32-i64:64-f16:32-f32:32-f64:64-n8:16:32:64";

/// The data layout of DXIL with native 16-bit types.
const NATIVE_LAYOUT: &str =
    "e-m:e-p:32:32-i1:32-i8:8-i16:16-i32:32-i64:64-f16:16-f32:32-f64:64-n8:16:32:64";

/// The metadata kinds LLVM 3.7 declares, in their order.
const KINDS: [&str; 14] = [
    "dbg",
    "tbaa",
    "prof",
    "fpmath",
    "range",
    "tbaa.struct",
    "invariant.load",
    "alias.scope",
    "noalias",
    "nontemporal",
    "llvm.mem.parallel_loop_access",
    "nonnull",
    "dereferenceable",
    "dereferenceable_or_null",
];

/// The name of the function attribute choosing what 32-bit float
/// denormals do.
const DENORMAL_MODE: &str = "fp32-denorm-mode";

/// The value of [`DENORMAL_MODE`] that flushes them to zero.
const FLUSH: &str = "ftz";

/// The name of the function attribute that takes a pixel entry's helper
/// lanes into its wave operations.
const WAVE_HELPERS: &str = "waveops-include-helper-lanes";

/// The `seq_cst` ordering of atomic instructions.
const SEQUENTIALLY_CONSISTENT: u64 = 6;

/// The synchronisation scope across threads.
const CROSS_THREAD: u64 = 1;

/// The attribute kinds of each attribute set.
const fn attribute_kinds(attributes: Attributes) -> &'static [u64] {
    match attributes {
        Attributes::None | Attributes::FlushDenormals | Attributes::FlushDenormalsWithHelpers => {
            &[]
        }
        Attributes::NoUnwind => &[18],
        Attributes::ReadNone => &[18, 20],
        Attributes::ReadOnly => &[18, 21],
        Attributes::NoDuplicate => &[12, 18],
    }
}

/// The numbering of a module's values as it is written.
#[derive(Debug)]
struct Numbering {
    /// The global variables and written functions.
    functions: u64,
    /// Each function's id, `u64::MAX` for those left out.
    function_ids: Vec<u64>,
    /// The global variables, functions and constants.
    constants: u64,
    /// Each instruction's id, `u64::MAX` for those without a result or left
    /// out.
    instructions: Vec<u64>,
    /// Each block's position in the layout, `u64::MAX` for unreachable ones.
    positions: Vec<u64>,
    /// Per instruction, whether it is written.
    live: Vec<bool>,
}

impl Numbering {
    /// The id of `value`.
    fn id(&self, value: Value) -> u64 {
        match value {
            Value::Global(at) => u64::from(at),
            Value::Function(at) => self.function_ids[at as usize],
            Value::Constant(at) => self.functions + u64::from(at),
            Value::Instruction(at) => self.instructions[at as usize],
        }
    }

    /// `value` relative to the instruction numbered `current`.
    fn relative(&self, value: Value, current: u64) -> u64 {
        current.wrapping_sub(self.id(value))
    }

    /// The position of `block` in the layout.
    fn position(&self, block: Block) -> u64 {
        self.positions[block.0 as usize]
    }

    /// Whether function `at` is written.
    fn keeps(&self, at: usize) -> bool {
        self.function_ids[at] != u64::MAX
    }
}

impl Module {
    /// The module as LLVM 3.7 bitcode.
    pub fn bitcode(&self) -> Vec<u8> {
        let mut stream = Bitstream::new(*b"BC\xC0\xDE");
        stream.enter(MODULE_BLOCK, 3);
        stream.record(1, &[1]);
        let numbering = self.numbering();
        let attribute_sets = self.write_attributes(&mut stream, &numbering);
        self.write_types(&mut stream);
        stream.record(2, &characters(TRIPLE));
        let layout = if self.usage().has(Need::Native16) {
            NATIVE_LAYOUT
        } else {
            DATA_LAYOUT
        };
        stream.record(3, &characters(layout));
        self.write_globals(&mut stream, &numbering, &attribute_sets);
        self.write_constants(&mut stream, &numbering);
        self.write_metadata(&mut stream, &numbering);
        write_kinds(&mut stream);
        self.write_names(&mut stream, &numbering);
        if self.functions.iter().any(|function| function.defined) {
            self.write_body(&mut stream, &numbering);
        }
        stream.exit();
        stream.finish()
    }

    /// Writes the attribute groups and lists; the attribute sets in the
    /// order they are numbered.
    fn write_attributes(&self, stream: &mut Bitstream, numbering: &Numbering) -> Vec<Attributes> {
        let mut sets: Vec<Attributes> = Vec::new();
        let kept = self
            .functions
            .iter()
            .enumerate()
            .filter(|&(at, _)| numbering.keeps(at));
        for (_, function) in kept {
            if function.attributes != Attributes::None && !sets.contains(&function.attributes) {
                sets.push(function.attributes);
            }
        }
        if sets.is_empty() {
            return sets;
        }
        stream.enter(ATTRIBUTE_GROUP_BLOCK, 3);
        for (group, &set) in (1_u64..).zip(&sets) {
            let mut record = vec![group, 0xFFFF_FFFF];
            for &kind in attribute_kinds(set) {
                record.extend([0, kind]);
            }
            if matches!(
                set,
                Attributes::FlushDenormals | Attributes::FlushDenormalsWithHelpers
            ) {
                record.push(4);
                record.extend(characters(DENORMAL_MODE));
                record.push(0);
                record.extend(characters(FLUSH));
                record.push(0);
            }
            if set == Attributes::FlushDenormalsWithHelpers {
                record.push(3);
                record.extend(characters(WAVE_HELPERS));
                record.push(0);
            }
            stream.record(3, &record);
        }
        stream.exit();
        stream.enter(ATTRIBUTE_BLOCK, 3);
        for group in (1_u64..).take(sets.len()) {
            stream.record(2, &[group]);
        }
        stream.exit();
        sets
    }

    /// Writes the type table.
    fn write_types(&self, stream: &mut Bitstream) {
        stream.enter(TYPE_BLOCK, 4);
        stream.record(1, &[self.types.len() as u64]);
        let id = |ty: Type| u64::from(ty.0);
        for definition in &self.types {
            match definition {
                TypeDef::Void => stream.record(2, &[]),
                TypeDef::Half => stream.record(10, &[]),
                TypeDef::Float => stream.record(3, &[]),
                TypeDef::Double => stream.record(4, &[]),
                TypeDef::Int(bits) => stream.record(7, &[u64::from(*bits)]),
                TypeDef::Pointer(to, space) => stream.record(8, &[id(*to), u64::from(*space)]),
                TypeDef::Array(length, of) => stream.record(11, &[*length, id(*of)]),
                TypeDef::Struct(name, fields) => {
                    let mut record = vec![0];
                    record.extend(fields.iter().map(|&field| id(field)));
                    if let Some(name) = name {
                        stream.record(19, &characters(name));
                        stream.record(20, &record);
                    } else {
                        stream.record(18, &record);
                    }
                }
                TypeDef::Function(result, parameters) => {
                    let mut record = vec![0, id(*result)];
                    record.extend(parameters.iter().map(|&parameter| id(parameter)));
                    stream.record(21, &record);
                }
            }
        }
        stream.exit();
    }

    /// The order the body's blocks are written in: reverse postorder from
    /// the entry, so every block follows the blocks that dominate it.
    pub(super) fn layout(&self) -> Vec<usize> {
        if self.blocks.is_empty() {
            return Vec::new();
        }
        let mut seen = vec![false; self.blocks.len()];
        let mut order = Vec::with_capacity(self.blocks.len());
        let mut stack = vec![(0_usize, self.successors(0))];
        seen[0] = true;
        while let Some((block, pending)) = stack.last_mut() {
            if let Some(next) = pending.pop() {
                if !seen[next] {
                    seen[next] = true;
                    let successors = self.successors(next);
                    stack.push((next, successors));
                }
            } else {
                order.push(*block);
                stack.pop();
            }
        }
        order.reverse();
        order
    }

    /// The blocks `block` can go to, last first so a depth-first walk
    /// visits them in order.
    fn successors(&self, block: usize) -> Vec<usize> {
        let mut successors = match &self.blocks[block].terminator {
            Some(Terminator::Jump(to)) => vec![to.0 as usize],
            Some(Terminator::Branch(_, if_true, if_false)) => {
                vec![if_true.0 as usize, if_false.0 as usize]
            }
            Some(Terminator::Switch(_, default, cases)) => std::iter::once(default)
                .chain(cases.iter().map(|(_, to)| to))
                .map(|to| to.0 as usize)
                .collect(),
            Some(Terminator::Return | Terminator::Unreachable) | None => Vec::new(),
        };
        successors.reverse();
        successors
    }

    /// Numbers the module's values and lays out the body.
    fn numbering(&self) -> Numbering {
        let globals = self.globals.len() as u64;
        let live = self.live();
        let mut called = vec![false; self.functions.len()];
        let mut mark = |value: Value| {
            if let Value::Function(at) = value {
                called[at as usize] = true;
            }
        };
        for (instruction, _) in self
            .instructions
            .iter()
            .zip(&live)
            .filter(|&(_, &live)| live)
        {
            instruction.op.for_each_operand(&mut mark);
        }
        for definition in &self.metadata {
            if let &MetadataDef::Value(value) = definition {
                mark(value);
            }
        }
        let mut function_ids = vec![u64::MAX; self.functions.len()];
        let mut functions = globals;
        for (at, function) in self.functions.iter().enumerate() {
            if function.defined || called[at] {
                function_ids[at] = functions;
                functions += 1;
            }
        }
        let constants = functions + self.constants.len() as u64;
        let mut positions = vec![u64::MAX; self.blocks.len()];
        let mut instructions = vec![u64::MAX; self.instructions.len()];
        let mut next = constants;
        for (position, block) in (0_u64..).zip(self.layout()) {
            positions[block] = position;
            for &at in &self.blocks[block].instructions {
                if live[at as usize] && !self.is_void(self.instructions[at as usize].ty) {
                    instructions[at as usize] = next;
                    next += 1;
                }
            }
        }
        Numbering {
            functions,
            function_ids,
            constants,
            instructions,
            positions,
            live,
        }
    }

    /// Writes the global variables and functions.
    fn write_globals(&self, stream: &mut Bitstream, numbering: &Numbering, sets: &[Attributes]) {
        for global in &self.globals {
            let (initializer, linkage) = global
                .initializer
                .map_or((0, 0), |value| (numbering.id(value) + 1, 3));
            let flags = u64::from(global.space) << 2 | 2 | u64::from(global.constant);
            stream.record(
                7,
                &[u64::from(global.ty.0), flags, initializer, linkage, 3, 0],
            );
        }
        let kept = self
            .functions
            .iter()
            .enumerate()
            .filter(|&(at, _)| numbering.keeps(at));
        for (_, function) in kept {
            let attributes = sets
                .iter()
                .position(|&set| set == function.attributes)
                .map_or(0, |at| at as u64 + 1);
            stream.record(
                8,
                &[
                    u64::from(function.ty.0),
                    0,
                    u64::from(!function.defined),
                    0,
                    attributes,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                    0,
                ],
            );
        }
    }

    /// Writes the constants, all at module level.
    fn write_constants(&self, stream: &mut Bitstream, numbering: &Numbering) {
        if self.constants.is_empty() {
            return;
        }
        stream.enter(CONSTANTS_BLOCK, 4);
        let mut current = None;
        for (ty, constant) in &self.constants {
            if current != Some(*ty) {
                stream.record(1, &[u64::from(ty.0)]);
                current = Some(*ty);
            }
            match constant {
                Constant::Null => stream.record(2, &[]),
                Constant::Undef => stream.record(3, &[]),
                Constant::Int(value) => stream.record(4, &[signed(*value)]),
                Constant::Float(bits) => stream.record(6, &[*bits]),
                Constant::Aggregate(fields) => {
                    let record: Vec<u64> =
                        fields.iter().map(|&field| numbering.id(field)).collect();
                    stream.record(7, &record);
                }
                Constant::Data(elements) => stream.record(22, elements),
            }
        }
        stream.exit();
    }

    /// Writes the metadata and the named lists.
    fn write_metadata(&self, stream: &mut Bitstream, numbering: &Numbering) {
        if self.metadata.is_empty() && self.named.is_empty() {
            return;
        }
        stream.enter(METADATA_BLOCK, 3);
        for definition in &self.metadata {
            match definition {
                MetadataDef::String(text) => stream.record(1, &characters(text)),
                MetadataDef::Value(value) => stream.record(
                    2,
                    &[u64::from(self.type_of(*value).0), numbering.id(*value)],
                ),
                MetadataDef::Node(operands) => {
                    let record: Vec<u64> = operands
                        .iter()
                        .map(|operand| operand.map_or(0, |metadata| u64::from(metadata.0) + 1))
                        .collect();
                    stream.record(3, &record);
                }
            }
        }
        for (name, nodes) in &self.named {
            stream.record(4, &characters(name));
            let record: Vec<u64> = nodes.iter().map(|node| u64::from(node.0)).collect();
            stream.record(10, &record);
        }
        stream.exit();
    }

    /// Writes the names of the global variables and functions.
    fn write_names(&self, stream: &mut Bitstream, numbering: &Numbering) {
        stream.enter(NAMES_BLOCK, 4);
        let globals = self
            .globals
            .iter()
            .zip(0_u32..)
            .map(|(global, at)| (Value::Global(at), &global.name));
        let functions = self
            .functions
            .iter()
            .zip(0_u32..)
            .filter(|&(_, at)| numbering.keeps(at as usize))
            .map(|(function, at)| (Value::Function(at), &function.name));
        for (value, name) in globals.chain(functions) {
            let mut record = vec![numbering.id(value)];
            record.extend(characters(name));
            stream.record(1, &record);
        }
        stream.exit();
    }

    /// Writes the entry function's body.
    fn write_body(&self, stream: &mut Bitstream, numbering: &Numbering) {
        let layout = self.layout();
        stream.enter(FUNCTION_BLOCK, 4);
        stream.record(1, &[layout.len() as u64]);
        let mut current = numbering.constants;
        let mut record = Vec::new();
        for &block in &layout {
            for &at in &self.blocks[block].instructions {
                if !numbering.live[at as usize] {
                    continue;
                }
                let instruction = &self.instructions[at as usize];
                record.clear();
                let code = self.encode(
                    &instruction.op,
                    instruction.ty,
                    current,
                    numbering,
                    &mut record,
                );
                stream.record(code, &record);
                if !self.is_void(instruction.ty) {
                    current += 1;
                }
            }
            record.clear();
            let code = match &self.blocks[block].terminator {
                Some(Terminator::Return) => 10,
                Some(Terminator::Jump(to)) => {
                    record.push(numbering.position(*to));
                    11
                }
                Some(Terminator::Branch(condition, if_true, if_false)) => {
                    record.extend([
                        numbering.position(*if_true),
                        numbering.position(*if_false),
                        numbering.relative(*condition, current),
                    ]);
                    11
                }
                Some(Terminator::Switch(value, default, cases)) => {
                    record.extend([
                        u64::from(self.type_of(*value).0),
                        numbering.relative(*value, current),
                        numbering.position(*default),
                    ]);
                    for &(case, to) in cases {
                        record.extend([numbering.id(case), numbering.position(to)]);
                    }
                    12
                }
                Some(Terminator::Unreachable) | None => 15,
            };
            stream.record(code, &record);
        }
        stream.exit();
    }

    /// The alignment field of loads and stores of `ty`: log2 of the bytes,
    /// plus one.
    fn alignment(&self, ty: Type) -> u64 {
        match self.definition(ty) {
            TypeDef::Double | TypeDef::Int(64) => 4,
            _ => 3,
        }
    }

    /// Fills `record` with the operands of `op`, an instruction of type
    /// `ty` numbered `current`; its record code.
    fn encode(
        &self,
        op: &Op,
        ty: Type,
        current: u64,
        numbering: &Numbering,
        record: &mut Vec<u64>,
    ) -> u64 {
        let relative = |value: Value| numbering.relative(value, current);
        match op {
            Op::Binary(operation, a, b) => {
                record.extend([relative(*a), relative(*b), operation.code()]);
                2
            }
            Op::Cast(operation, value) => {
                record.extend([relative(*value), u64::from(ty.0), *operation as u64]);
                3
            }
            Op::Compare(predicate, a, b) => {
                record.extend([relative(*a), relative(*b), *predicate as u64]);
                28
            }
            Op::Select(condition, if_true, if_false) => {
                record.extend([
                    relative(*if_true),
                    relative(*if_false),
                    relative(*condition),
                ]);
                29
            }
            Op::Phi(incoming) => {
                record.push(u64::from(ty.0));
                for &(value, from) in incoming {
                    let position = numbering.position(from);
                    if position != u64::MAX {
                        let delta = current
                            .cast_signed()
                            .wrapping_sub(numbering.id(value).cast_signed());
                        record.extend([signed(delta), position]);
                    }
                }
                16
            }
            Op::Call(function, arguments) => {
                let function_type = match function {
                    Value::Function(at) => self.functions[*at as usize].ty,
                    _ => ty,
                };
                record.extend([0, 1 << 15, u64::from(function_type.0), relative(*function)]);
                record.extend(arguments.iter().map(|&argument| relative(argument)));
                34
            }
            Op::Load(pointer, volatile) => {
                record.extend([
                    relative(*pointer),
                    u64::from(ty.0),
                    self.alignment(ty),
                    u64::from(*volatile),
                ]);
                20
            }
            Op::Store(pointer, value) => {
                let alignment = self.alignment(self.type_of(*value));
                record.extend([relative(*pointer), relative(*value), alignment, 0]);
                44
            }
            Op::Element(source, pointer, indices) => {
                record.extend([1, u64::from(source.0), relative(*pointer)]);
                record.extend(indices.iter().map(|&index| relative(index)));
                43
            }
            Op::Extract(value, field) => {
                record.extend([relative(*value), u64::from(*field)]);
                26
            }
            Op::Atomic(..) | Op::CompareExchange(..) | Op::Alloca(..) => {
                self.encode_memory(op, current, numbering, record)
            }
        }
    }

    /// Fills `record` with the operands of `op`, an atomic or stack
    /// instruction numbered `current`; its record code.
    fn encode_memory(
        &self,
        op: &Op,
        current: u64,
        numbering: &Numbering,
        record: &mut Vec<u64>,
    ) -> u64 {
        let relative = |value: Value| numbering.relative(value, current);
        match op {
            Op::Atomic(operation, pointer, value) => {
                record.extend([
                    relative(*pointer),
                    relative(*value),
                    *operation as u64,
                    0,
                    SEQUENTIALLY_CONSISTENT,
                    CROSS_THREAD,
                ]);
                38
            }
            Op::CompareExchange(pointer, expected, new) => {
                record.extend([
                    relative(*pointer),
                    relative(*expected),
                    relative(*new),
                    0,
                    SEQUENTIALLY_CONSISTENT,
                    CROSS_THREAD,
                    SEQUENTIALLY_CONSISTENT,
                    0,
                ]);
                46
            }
            Op::Alloca(allocated, count) => {
                record.extend([
                    u64::from(allocated.0),
                    u64::from(self.type_of(*count).0),
                    numbering.id(*count),
                    3 | 1 << 6,
                ]);
                19
            }
            _ => 0,
        }
    }
}

/// Writes the metadata kinds LLVM 3.7 declares.
fn write_kinds(stream: &mut Bitstream) {
    stream.enter(METADATA_BLOCK, 3);
    for (id, kind) in (0_u64..).zip(KINDS) {
        let mut record = vec![id];
        record.extend(characters(kind));
        stream.record(6, &record);
    }
    stream.exit();
}
