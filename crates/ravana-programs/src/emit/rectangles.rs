//! The geometry stage of rectangle lists. The console draws a rectangle
//! from three vertices, three corners of a rectangle aligned with the
//! screen, and carries every vertex output on linearly into the fourth
//! corner. The PC has no such topology: the draw goes out as a triangle
//! list, with this stage behind the translated vertex program, so vertex
//! counts, numbers, indices and indirect arguments stay the title's.

use super::EmitError;
use super::console_signature::{default_interpolation, elements};
use super::program::{Finished, Program, Shape};
use crate::container::{Container, Tag};
use crate::dxil::op::Operation;
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::dxil::{Binary, Block, Passes, Predicate, Value};

/// The vertices the stage emits for each rectangle: two triangles.
const VERTICES: u32 = 6;

/// The most values the stage may emit for one rectangle.
const MOST_VALUES: u32 = 1024;

/// An output with no register.
const UNPLACED: EmitError = EmitError::Refused("a rectangle list output without a register");

/// No position of four floats.
const NO_POSITION: EmitError =
    EmitError::Refused("a rectangle list without a four-component position");

/// A primitive id the pixel program reads where a vertex output lies.
const CROWDED_ID: EmitError = EmitError::Refused(
    "a rectangle list whose primitive id shares a register with a vertex output",
);

/// More values than one invocation may emit.
const TOO_MANY: EmitError = EmitError::Refused("a rectangle list emitting over 1024 values");

/// What the stage reads and writes.
struct Stage {
    /// The vertex program's outputs, read register for register.
    inputs: Vec<Element>,
    /// The same, then the primitive id when the stage supplies it.
    outputs: Vec<Element>,
    /// Where the position is among the inputs.
    position: usize,
}

/// The geometry program behind the vertex program of the container
/// `vertex` for its rectangle lists, tidied by `passes`. `pixel` is the
/// container of the pixel program drawn after it, if any: when it reads a
/// primitive id the vertex program does not write, the stage writes the
/// rectangle's number there. Three vertices that are not such corners,
/// or that differ in w, stay the triangle they make.
///
/// # Errors
///
/// Returns why a container is malformed, or why the stage is refused: an
/// output without a register, no position of four floats, a primitive id
/// on a register a vertex output uses, or over 1024 values to emit.
pub fn rectangle_stage(
    vertex: &[u8],
    pixel: Option<&[u8]>,
    passes: Passes,
) -> Result<Finished, EmitError> {
    let stage = Stage::new(vertex, pixel)?;
    let primitive = stage.outputs.len() > stage.inputs.len();
    let mut program = Program::new(Shape::Geometry { vertices: VERTICES }, 0);
    program.inputs = stage.inputs;
    program.outputs = stage.outputs;
    Body::new(&mut program).emit(stage.position, primitive);
    Ok(program.finish(passes))
}

impl Stage {
    /// The stage behind the vertex program `vertex`, before the pixel
    /// program `pixel`.
    ///
    /// # Errors
    ///
    /// As [`rectangle_stage`].
    fn new(vertex: &[u8], pixel: Option<&[u8]>) -> Result<Self, EmitError> {
        let mut outputs = part(vertex, Tag::OSG1)?;
        if outputs.iter().any(|output| output.start.is_none()) {
            return Err(UNPLACED);
        }
        let position = outputs
            .iter()
            .position(|output| {
                output.semantic == Semantic::Position
                    && output.component == Component::F32
                    && output.columns == 4
            })
            .ok_or(NO_POSITION)?;
        for output in &mut outputs {
            output.interpolation = default_interpolation(output.semantic, output.component);
            output.used = full(output.columns);
        }
        let inputs = outputs.clone();
        let read = match pixel {
            Some(pixel) => part(pixel, Tag::ISG1)?,
            None => Vec::new(),
        };
        let wanted = read
            .into_iter()
            .find(|input| input.semantic == Semantic::PrimitiveId && input.start.is_some());
        let written = outputs
            .iter()
            .any(|output| output.semantic == Semantic::PrimitiveId);
        if let Some(mut id) = wanted.filter(|_| !written) {
            if outputs.iter().any(|output| crowds(output, &id)) {
                return Err(CROWDED_ID);
            }
            id.interpolation = Interpolation::Constant;
            id.used = full(id.columns);
            outputs.push(id);
        }
        let values: u32 = outputs
            .iter()
            .map(|output| u32::from(output.columns) * output.rows)
            .sum();
        if values.saturating_mul(VERTICES) > MOST_VALUES {
            return Err(TOO_MANY);
        }
        Ok(Self {
            inputs,
            outputs,
            position,
        })
    }
}

/// The elements of the signature part `tag` of the container `bytes`,
/// read as the console's are, the layout being one.
///
/// # Errors
///
/// Returns why the container or the part is malformed, or why an element
/// is refused.
fn part(bytes: &[u8], tag: Tag) -> Result<Vec<Element>, EmitError> {
    let container = Container::parse(bytes)?;
    Ok(elements(container.part(tag))?
        .into_iter()
        .map(|read| read.element)
        .collect())
}

/// The mask of `columns` columns from the first.
const fn full(columns: u8) -> u8 {
    (1 << columns) - 1
}

/// Whether `output` keeps the primitive id `id` from its register: on its
/// row, it is not constant or takes one of its columns.
fn crowds(output: &Element, id: &Element) -> bool {
    let (Some((row, column)), Some((id_row, id_column))) = (output.start, id.start) else {
        return false;
    };
    let overlaps = column < id_column + id.columns && id_column < column + output.columns;
    row == id_row && (output.interpolation != Interpolation::Constant || overlaps)
}

/// The stage's body as it is built, in the entry block.
struct Body<'a> {
    /// The program.
    program: &'a mut Program,
    /// The entry block.
    block: Block,
}

impl<'a> Body<'a> {
    /// The body of `program`.
    fn new(program: &'a mut Program) -> Self {
        let block = program.entry;
        Self { program, block }
    }

    /// Reads the three vertices, finds the corner and emits both
    /// triangles, the primitive id last on each vertex when `primitive`;
    /// the position is input `position`.
    fn emit(mut self, position: usize, primitive: bool) {
        let read = self.read();
        let corners = self.corners(&read[position]);
        let mut vertices: [Vec<Value>; 6] = Default::default();
        for (input, columns) in self.program.inputs.clone().iter().zip(&read) {
            let floats = input.component == Component::F32;
            for &three in columns {
                for (vertex, value) in vertices.iter_mut().zip(self.six(three, corners, floats)) {
                    vertex.push(value);
                }
            }
        }
        if primitive {
            let ty = self.program.types.int;
            let function = self
                .program
                .module
                .operation(Operation::PrimitiveId, ty, ty, &[]);
            let id = self.program.module.call_operation(
                self.block,
                function,
                Operation::PrimitiveId,
                &[],
            );
            for vertex in &mut vertices {
                vertex.push(id);
            }
        }
        let (emit, cut) = self.streams();
        for (at, vertex) in vertices.iter().enumerate() {
            self.store(vertex);
            self.stream(emit, Operation::EmitStream);
            if at == 2 {
                self.stream(cut, Operation::CutStream);
            }
        }
        self.program.module.ret(self.block);
    }

    /// Every column of every input at vertices 0, 1 and 2.
    fn read(&mut self) -> Vec<Vec<[Value; 3]>> {
        let types = self.program.types;
        let parameters = [types.int, types.int, types.byte, types.int];
        let module = &mut self.program.module;
        let floats = module.operation(Operation::LoadInput, types.float, types.float, &parameters);
        let integers = module.operation(Operation::LoadInput, types.int, types.int, &parameters);
        let zero = module.i32(0);
        let vertices = [0, 1, 2].map(|vertex| module.i32(vertex));
        (0_u32..)
            .zip(&self.program.inputs)
            .map(|(id, input)| {
                let function = if input.component == Component::F32 {
                    floats
                } else {
                    integers
                };
                let id = module.i32(id);
                (0..input.columns)
                    .map(|column| {
                        let column = module.i8(column);
                        vertices.map(|vertex| {
                            module.call_operation(
                                self.block,
                                function,
                                Operation::LoadInput,
                                &[id, zero, column, vertex],
                            )
                        })
                    })
                    .collect()
            })
            .collect()
    }

    /// Which vertex is the corner, as three conditions of which at most
    /// one holds, from the columns of the position. The vertices make a
    /// rectangle when their w is the same and above 0 and no two share
    /// both x and y; the corner is then the vertex sharing x with one of
    /// the others and y with the other. Two vertices that both did would
    /// make two of the three share both, so no earlier corner need be
    /// ruled out.
    fn corners(&mut self, position: &[[Value; 3]]) -> [Value; 3] {
        let block = self.block;
        let module = &mut self.program.module;
        let [x, y, w] = [position[0], position[1], position[3]];
        let mut equal = |values: [Value; 3], i: usize, j: usize| {
            module.compare(block, Predicate::Oeq, values[i], values[j])
        };
        let x_equal = [(0, 1), (0, 2), (1, 2)].map(|(i, j)| equal(x, i, j));
        let y_equal = [(0, 1), (0, 2), (1, 2)].map(|(i, j)| equal(y, i, j));
        let w_one = equal(w, 1, 0);
        let w_two = equal(w, 2, 0);
        let zero = module.f32(0);
        let positive = module.compare(block, Predicate::Ogt, w[0], zero);
        let mut and = |a: Value, b: Value| module.binary(block, Binary::And, a, b);
        let mut plain = and(positive, w_one);
        plain = and(plain, w_two);
        let shared = [0, 1, 2].map(|pair| and(x_equal[pair], y_equal[pair]));
        let truth = module.bool(true);
        let mut or = |a: Value, b: Value| module.binary(block, Binary::Or, a, b);
        let anywhere = or(shared[0], shared[1]);
        let anywhere = or(anywhere, shared[2]);
        let apart = module.binary(block, Binary::Xor, anywhere, truth);
        plain = module.binary(block, Binary::And, plain, apart);
        let [x01, x02, x12] = x_equal;
        let [y01, y02, y12] = y_equal;
        [
            (x01, y02, x02, y01),
            (x12, y01, x01, y12),
            (x02, y12, x12, y02),
        ]
        .map(|(x_one, y_other, x_other, y_one)| {
            let first = module.binary(block, Binary::And, x_one, y_other);
            let second = module.binary(block, Binary::And, x_other, y_one);
            let either = module.binary(block, Binary::Or, first, second);
            module.binary(block, Binary::And, plain, either)
        })
    }

    /// The six values one column takes at the emitted vertices, from its
    /// values `three` at the vertices read: v0, v1, the fourth corner when
    /// v0 is the corner else v2; then v0, v2 when v1 is the corner else the
    /// fourth, and the fourth when v1 is the corner, else v2 when v0 is,
    /// else v1. A float column continues into the fourth corner as the
    /// two other vertices less the corner; any other keeps v0's value.
    fn six(&mut self, three: [Value; 3], corners: [Value; 3], floats: bool) -> [Value; 6] {
        let block = self.block;
        let module = &mut self.program.module;
        let [v0, v1, v2] = three;
        let mut fourth = v0;
        if floats {
            for (corner, (at, a, c)) in
                corners
                    .into_iter()
                    .zip([(v0, v1, v2), (v1, v2, v0), (v2, v0, v1)])
            {
                let sum = module.binary(block, Binary::FAdd, a, c);
                let continued = module.binary(block, Binary::FSub, sum, at);
                fourth = module.select(block, corner, continued, fourth);
            }
        }
        let [first, second, _] = corners;
        let third = module.select(block, first, fourth, v2);
        let fifth = module.select(block, second, v2, fourth);
        let instead = module.select(block, first, v2, v1);
        let sixth = module.select(block, second, fourth, instead);
        [v0, v1, third, v0, fifth, sixth]
    }

    /// The functions that emit a vertex and end a strip.
    fn streams(&mut self) -> (Value, Value) {
        let void = self.program.types.void;
        let byte = self.program.types.byte;
        let module = &mut self.program.module;
        (
            module.operation(Operation::EmitStream, void, void, &[byte]),
            module.operation(Operation::CutStream, void, void, &[byte]),
        )
    }

    /// Calls the stream function `function` of `operation` on stream 0.
    fn stream(&mut self, function: Value, operation: Operation) {
        let stream = self.program.module.i8(0);
        self.program
            .module
            .call_operation(self.block, function, operation, &[stream]);
    }

    /// Stores `values` to the outputs' columns in order.
    fn store(&mut self, values: &[Value]) {
        let types = self.program.types;
        let outputs = self.program.outputs.clone();
        let module = &mut self.program.module;
        let zero = module.i32(0);
        let mut values = values.iter();
        for (id, output) in (0_u32..).zip(&outputs) {
            let ty = if output.component == Component::F32 {
                types.float
            } else {
                types.int
            };
            let function = module.operation(
                Operation::StoreOutput,
                ty,
                types.void,
                &[types.int, types.int, types.byte, ty],
            );
            let id = module.i32(id);
            for (column, &value) in (0..output.columns).zip(values.by_ref()) {
                let column = module.i8(column);
                module.call_operation(
                    self.block,
                    function,
                    Operation::StoreOutput,
                    &[id, zero, column, value],
                );
            }
        }
    }
}

#[cfg(test)]
mod tests;
