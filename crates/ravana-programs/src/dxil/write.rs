//! A module as LLVM 3.7 bitcode, in the order LLVM 3.7 writes a module:
//! attributes, types, the target, globals and functions, constants,
//! metadata, names, then the body. Values are numbered globals first, then
//! functions, constants and the body's results in block order, and
//! instructions name their operands relative to themselves. Instructions
//! that do not matter are left out, and so are declarations nothing calls,
//! which the validator refuses, and empty latches, whose jumps go straight
//! to their loops.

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

/// The `seq_cst` ordering of atomic instructions.
const SEQUENTIALLY_CONSISTENT: u64 = 6;

/// The synchronisation scope across threads.
const CROSS_THREAD: u64 = 1;

/// The attribute kinds of each attribute set.
const fn attribute_kinds(attributes: Attributes) -> &'static [u64] {
    match attributes {
        Attributes::None => &[],
        Attributes::NoUnwind => &[18],
        Attributes::ReadNone => &[18, 20],
        Attributes::ReadOnly => &[18, 21],
        Attributes::NoDuplicate => &[12, 18],
    }
}

/// The numbering of a module's values as it is written.
#[derive(Debug)]
struct Numbering {
    /// Each global variable's id, `u64::MAX` for those left out.
    global_ids: Vec<u64>,
    /// The written global variables and functions.
    functions: u64,
    /// Each function's id, `u64::MAX` for those left out.
    function_ids: Vec<u64>,
    /// The global variables, functions and constants.
    constants: u64,
    /// Each instruction's id, `u64::MAX` for those without a result or left
    /// out.
    instructions: Vec<u64>,
    /// The blocks written, in order.
    order: Vec<usize>,
    /// Each block's position in the layout, `u64::MAX` for unreachable and
    /// folded ones.
    positions: Vec<u64>,
    /// For each folded latch, the block it jumps to and the one block that
    /// goes to it.
    folded: Vec<Option<(usize, usize)>>,
    /// Per instruction, whether it is written.
    live: Vec<bool>,
}

impl Numbering {
    /// The id of `value`.
    fn id(&self, value: Value) -> u64 {
        match value {
            Value::Global(at) => self.global_ids[at as usize],
            Value::Function(at) => self.function_ids[at as usize],
            Value::Constant(at) => self.functions + u64::from(at),
            Value::Instruction(at) => self.instructions[at as usize],
        }
    }

    /// `value` relative to the instruction numbered `current`.
    fn relative(&self, value: Value, current: u64) -> u64 {
        current.wrapping_sub(self.id(value))
    }

    /// The position control goes to when it goes to `block`: for a folded
    /// latch, its target's.
    fn target(&self, block: Block) -> u64 {
        let at = block.0 as usize;
        self.positions[self.folded[at].map_or(at, |(target, _)| target)]
    }

    /// The position of the block control comes from when it comes from
    /// `block`: for a folded latch, the block that went to it.
    fn source(&self, block: Block) -> u64 {
        let at = block.0 as usize;
        self.positions[self.folded[at].map_or(at, |(_, from)| from)]
    }

    /// Whether function `at` is written.
    fn keeps(&self, at: usize) -> bool {
        self.function_ids[at] != u64::MAX
    }

    /// Whether global variable `at` is written.
    fn keeps_global(&self, at: usize) -> bool {
        self.global_ids[at] != u64::MAX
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
    pub(super) fn successors(&self, block: usize) -> Vec<usize> {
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

    /// The blocks folded away, with the block each jumps to and the block
    /// that goes to it: blocks that only jump back to an earlier block,
    /// unless `keep_latches` keeps them, or with `fold_edges` on to a later
    /// block not folded itself, write nothing, and are gone to from one
    /// edge alone, of a block that does not also go to the same target;
    /// with `fold_edges` on, of the blocks that would fold between the same
    /// two blocks only the first is folded, so the target's phis never name
    /// the block before them twice.
    fn folded_latches(&self, layout: &[usize], live: &[bool]) -> Vec<Option<(usize, usize)>> {
        let mut positions = vec![usize::MAX; self.blocks.len()];
        let mut predecessors: Vec<Vec<usize>> = vec![Vec::new(); self.blocks.len()];
        for (position, &block) in layout.iter().enumerate() {
            positions[block] = position;
            for successor in self.successors(block) {
                predecessors[successor].push(block);
            }
        }
        let mut folded = vec![None; self.blocks.len()];
        for &block in layout {
            let data = &self.blocks[block];
            let Some(Terminator::Jump(target)) = &data.terminator else {
                continue;
            };
            let target = target.0 as usize;
            let empty = data.instructions.iter().all(|&at| !live[at as usize]);
            let foldable = if positions[target] < positions[block] {
                !self.keep_latches
            } else {
                self.fold_edges
            };
            if let [from] = predecessors[block][..]
                && empty
                && foldable
                && !self.successors(from).contains(&target)
            {
                folded[block] = Some((target, from));
            }
        }
        if self.fold_edges {
            for block in 0..folded.len() {
                if let Some((target, from)) = folded[block]
                    && (folded[target].is_some() || folded[from].is_some())
                {
                    folded[block] = None;
                }
            }
            let mut edges = std::collections::HashSet::new();
            for &block in layout {
                if let Some(edge) = folded[block]
                    && !edges.insert(edge)
                {
                    folded[block] = None;
                }
            }
        }
        folded
    }

    /// Whether the module as written declares the global variable
    /// `value`: one nothing written uses is left out.
    pub fn declares(&self, value: Value) -> bool {
        match value {
            Value::Global(at) => self.numbering().keeps_global(at as usize),
            Value::Function(_) | Value::Constant(_) | Value::Instruction(_) => false,
        }
    }

    /// Numbers the module's values and lays out the body. Function
    /// declarations nothing written calls and global variables nothing
    /// written uses, constant tables and shared memory alike, are left out,
    /// as the validator refuses them.
    fn numbering(&self) -> Numbering {
        let live = self.live();
        let mut called = vec![false; self.functions.len()];
        let mut read = vec![false; self.globals.len()];
        let mut mark = |value: Value| match value {
            Value::Function(at) => called[at as usize] = true,
            Value::Global(at) => read[at as usize] = true,
            Value::Constant(_) | Value::Instruction(_) => {}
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
        for (_, constant) in &self.constants {
            if let Constant::Aggregate(fields) = constant {
                fields.iter().copied().for_each(&mut mark);
            }
        }
        let mut global_ids = vec![u64::MAX; self.globals.len()];
        let mut globals = 0;
        for (at, used) in read.iter().enumerate() {
            if *used {
                global_ids[at] = globals;
                globals += 1;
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
        let layout = self.layout();
        let folded = self.folded_latches(&layout, &live);
        let order: Vec<usize> = layout
            .into_iter()
            .filter(|&block| folded[block].is_none())
            .collect();
        let mut positions = vec![u64::MAX; self.blocks.len()];
        let mut instructions = vec![u64::MAX; self.instructions.len()];
        let mut next = constants;
        for (position, &block) in (0_u64..).zip(&order) {
            positions[block] = position;
            for &at in &self.blocks[block].instructions {
                if live[at as usize] && !self.is_void(self.instructions[at as usize].ty) {
                    instructions[at as usize] = next;
                    next += 1;
                }
            }
        }
        Numbering {
            global_ids,
            functions,
            function_ids,
            constants,
            instructions,
            order,
            positions,
            folded,
            live,
        }
    }

    /// Writes the global variables and functions.
    fn write_globals(&self, stream: &mut Bitstream, numbering: &Numbering, sets: &[Attributes]) {
        let written = self
            .globals
            .iter()
            .enumerate()
            .filter(|&(at, _)| numbering.keeps_global(at));
        for (_, global) in written {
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

    /// The names of the global variables and functions written, in order.
    #[cfg(test)]
    pub(super) fn written_names(&self) -> Vec<&str> {
        let numbering = self.numbering();
        let globals = self
            .globals
            .iter()
            .enumerate()
            .filter(|&(at, _)| numbering.keeps_global(at))
            .map(|(_, global)| global.name.as_str());
        let functions = self
            .functions
            .iter()
            .enumerate()
            .filter(|&(at, _)| numbering.keeps(at))
            .map(|(_, function)| function.name.as_str());
        globals.chain(functions).collect()
    }

    /// Writes the names of the global variables and functions.
    fn write_names(&self, stream: &mut Bitstream, numbering: &Numbering) {
        stream.enter(NAMES_BLOCK, 4);
        let globals = self
            .globals
            .iter()
            .zip(0_u32..)
            .filter(|&(_, at)| numbering.keeps_global(at as usize))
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
        stream.enter(FUNCTION_BLOCK, 4);
        stream.record(1, &[numbering.order.len() as u64]);
        let mut current = numbering.constants;
        let mut record = Vec::new();
        for &block in &numbering.order {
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
                    record.push(numbering.target(*to));
                    11
                }
                Some(Terminator::Branch(condition, if_true, if_false)) => {
                    record.extend([
                        numbering.target(*if_true),
                        numbering.target(*if_false),
                        numbering.relative(*condition, current),
                    ]);
                    11
                }
                Some(Terminator::Switch(value, default, cases)) => {
                    record.extend([
                        u64::from(self.type_of(*value).0),
                        numbering.relative(*value, current),
                        numbering.target(*default),
                    ]);
                    for &(case, to) in cases {
                        record.extend([numbering.id(case), numbering.target(to)]);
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
                    let position = numbering.source(from);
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
                record.extend([0, u64::from(source.0), relative(*pointer)]);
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

#[cfg(test)]
mod tests {
    use crate::dxil::op::Operation;
    use crate::dxil::{Binary, Block, Module, Predicate};

    /// A counting loop whose latch only jumps back, with or without a phi
    /// in the latch that nothing reads.
    fn looping(unread_phi: bool) -> Module {
        let mut module = Module::new();
        let int = module.int(32);
        let array = module.array(4, int);
        let shared = module.global("lds", array, 3, None);
        module.entry("main");
        let [entry, header, latch, exit] = [(); 4].map(|()| module.block());
        let zero = module.i32(0);
        let place = module.element(entry, shared, &[zero, zero]);
        let start = module.load(entry, place, false);
        module.jump(entry, header);
        let count = module.phi(header, int);
        let one = module.i32(1);
        let next = module.binary(header, Binary::Add, count, one);
        let ten = module.i32(10);
        let again = module.compare(header, Predicate::ULt, next, ten);
        module.branch(header, again, latch, exit);
        if unread_phi {
            let unread = module.phi(latch, int);
            module.incoming(unread, next, header);
        }
        module.jump(latch, header);
        module.incoming(count, start, entry);
        module.incoming(count, next, latch);
        module.store(exit, place, next);
        module.ret(exit);
        module
    }

    /// The empty latch is folded: the loop's branch goes straight back,
    /// three blocks are written, and a phi nothing reads changes no byte.
    #[test]
    fn folds_empty_latches() {
        let plain = looping(false);
        let numbering = plain.numbering();
        assert_eq!(numbering.order, [0, 1, 3]);
        assert_eq!(numbering.folded[2], Some((1, 1)));
        assert_eq!(plain.bitcode(), looping(true).bitcode());
    }

    /// A diamond whose one arm only jumps on to the join: the arm, an empty
    /// edge, is folded away as the module is written where edges are
    /// folded, the branch going straight to the join and the join's phi
    /// naming the branch's block; without folding the arm is written, and
    /// a block whose one predecessor also goes to its target is kept.
    #[test]
    fn folds_empty_edges_where_asked() {
        let diamond = |fold: bool| {
            let mut module = Module::new();
            let int = module.int(32);
            let array = module.array(4, int);
            let shared = module.global("lds", array, 3, None);
            module.entry("main");
            let [entry, edge, other, join] = [(); 4].map(|()| module.block());
            let zero = module.i32(0);
            let place = module.element(entry, shared, &[zero, zero]);
            let read = module.load(entry, place, false);
            let one = module.i32(1);
            let less = module.compare(entry, Predicate::ULt, read, one);
            module.branch(entry, less, edge, other);
            module.jump(edge, join);
            let more = module.binary(other, Binary::Add, read, one);
            module.jump(other, join);
            let joined = module.phi(join, int);
            module.incoming(joined, zero, edge);
            module.incoming(joined, more, other);
            module.store(join, place, joined);
            module.ret(join);
            module.fold_edges = fold;
            module
        };
        let folded = diamond(true).numbering();
        assert_eq!(folded.folded[1], Some((3, 0)));
        assert_eq!(folded.order, [0, 2, 3]);
        let kept = diamond(false).numbering();
        assert_eq!(kept.folded[1], None);
        assert_eq!(kept.order.len(), 4);
        let mut both = diamond(true);
        let condition = both.bool(true);
        both.branch(Block(0), condition, Block(1), Block(3));
        assert_eq!(both.numbering().folded[1], None);
    }

    /// Twin arms of one branch that only jump on to the same join: one is
    /// folded away where edges are folded and the other written, so the
    /// join's phi names the branch's block once, beside the arm kept.
    #[test]
    fn folds_one_of_twin_edges() {
        let mut module = Module::new();
        let int = module.int(32);
        let array = module.array(4, int);
        let shared = module.global("lds", array, 3, None);
        module.entry("main");
        let [entry, left, right, join] = [(); 4].map(|()| module.block());
        let zero = module.i32(0);
        let place = module.element(entry, shared, &[zero, zero]);
        let read = module.load(entry, place, false);
        let one = module.i32(1);
        let less = module.compare(entry, Predicate::ULt, read, one);
        module.branch(entry, less, left, right);
        module.jump(left, join);
        module.jump(right, join);
        let joined = module.phi(join, int);
        module.incoming(joined, zero, left);
        module.incoming(joined, one, right);
        module.store(join, place, joined);
        module.ret(join);
        module.fold_edges = true;
        let numbering = module.numbering();
        let folded: Vec<Option<(usize, usize)>> = [1, 2]
            .into_iter()
            .map(|arm| numbering.folded[arm])
            .collect();
        assert!(
            folded == [Some((3, 0)), None] || folded == [None, Some((3, 0))],
            "{folded:?}"
        );
        assert_eq!(numbering.order.len(), 3);
    }

    /// Empty latches are written as blocks of their own where they are
    /// kept, empty edges forward still folded where edges are, and folded
    /// where they are not kept.
    #[test]
    fn keeps_latches_where_asked() {
        let mut kept = looping(false);
        kept.keep_latches = true;
        let numbering = kept.numbering();
        assert_eq!(numbering.order, [0, 1, 3, 2]);
        assert_eq!(numbering.folded[2], None);
        kept.fold_edges = true;
        assert_eq!(kept.numbering().folded[2], None);
        let mut ahead = Module::new();
        let int = ahead.int(32);
        let array = ahead.array(4, int);
        let shared = ahead.global("lds", array, 3, None);
        ahead.entry("main");
        let [entry, step, other, join] = [(); 4].map(|()| ahead.block());
        let zero = ahead.i32(0);
        let place = ahead.element(entry, shared, &[zero, zero]);
        let read = ahead.load(entry, place, false);
        let one = ahead.i32(1);
        let less = ahead.compare(entry, Predicate::ULt, read, one);
        ahead.branch(entry, less, step, other);
        ahead.jump(step, join);
        ahead.store(other, place, one);
        ahead.jump(other, join);
        ahead.store(join, place, read);
        ahead.ret(join);
        ahead.fold_edges = true;
        ahead.keep_latches = true;
        assert_eq!(ahead.numbering().folded[1], Some((3, 0)));
        assert!(looping(false).numbering().folded[2].is_some());
    }

    /// A latch is kept when the block before it also goes to its target,
    /// or when it does more than jump.
    #[test]
    fn keeps_latches_that_matter() {
        let (header, latch) = (Block(1), Block(2));
        let mut module = looping(false);
        let condition = module.bool(true);
        module.branch(header, condition, latch, header);
        assert_eq!(module.numbering().folded[2], None);
        let mut module = looping(false);
        let int = module.int(32);
        let array = module.array(4, int);
        let shared = module.global("more", array, 3, None);
        let zero = module.i32(0);
        let place = module.element(latch, shared, &[zero, zero]);
        module.store(latch, place, zero);
        let numbering = module.numbering();
        assert_eq!(numbering.folded[2], None);
        assert_eq!(numbering.order.len(), 4);
    }

    /// Constant tables nothing written reads, shared memory nothing written
    /// uses and declarations nothing written calls are left out, and the
    /// values after them numbered on.
    #[test]
    fn leaves_out_unused_declarations() {
        let mut module = Module::new();
        let int = module.int(32);
        let array = module.array(2, int);
        let data = module.data(array, &[5, 6]);
        let shared = module.global("lds", array, 3, None);
        let read = module.global("read", array, 0, Some(data));
        let unread = module.global("unread", array, 0, Some(data));
        let idle = module.global("idle", array, 3, None);
        module.entry("main");
        let block = module.block();
        let zero = module.i32(0);
        let from = module.element(block, read, &[zero, zero]);
        let value = module.load(block, from, false);
        let dropped = module.element(block, unread, &[zero, zero]);
        module.load(block, dropped, false);
        let to = module.element(block, shared, &[zero, zero]);
        module.store(block, to, value);
        let lane = module.operation(Operation::WaveReadLaneFirst, int, int, &[int]);
        module.call_operation(block, lane, Operation::WaveReadLaneFirst, &[value]);
        module.ret(block);
        assert_eq!(module.written_names(), ["lds", "read", "main"]);
        assert!(module.declares(shared) && !module.declares(idle));
        let numbering = module.numbering();
        assert_eq!(numbering.global_ids, [0, 1, u64::MAX, u64::MAX]);
        assert_eq!(numbering.functions, 3);
    }

    /// A return or an unfinished block goes nowhere, a jump to one block,
    /// a branch to two.
    #[test]
    fn names_successors() {
        let mut module = Module::new();
        module.entry("main");
        let [returns, open, jumps, branches] = [(); 4].map(|()| module.block());
        module.ret(returns);
        module.jump(jumps, returns);
        let condition = module.bool(false);
        module.branch(branches, condition, jumps, returns);
        let count = |block: Block| module.successors(block.0 as usize).len();
        assert_eq!(count(returns), 0);
        assert_eq!(count(open), 0);
        assert_eq!(count(jumps), 1);
        assert_eq!(count(branches), 2);
    }
}
