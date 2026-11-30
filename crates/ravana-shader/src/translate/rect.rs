//! The geometry program behind a vertex program drawing the console's
//! rectangle lists. The console takes three corners of each rectangle and
//! makes the fourth opposite the corner between the other two, every value
//! continuing linearly into it; the PC has no such primitive, so this
//! program emits each rectangle as two triangles.
//!
//! Which corner lies between the others varies with the game's vertices,
//! so it is found from the positions: the one facing the longest edge. Both
//! triangles start with the first vertex, the one flat values come from,
//! and turn as the three corners do; where the first vertex lies on the
//! diagonal, the first triangle is the three corners as drawn. Floats reach
//! the fourth corner as `a + b - corner`, 16-bit floats each half alike,
//! and integers keep the first vertex's value.

use super::{Refusal, io};
use crate::container::{Container, Tag};
use crate::dxil::container::{self as output, GeometryValidation, Kind, Validation};
use crate::dxil::op::Operation;
use crate::dxil::signature::{self, Component, Element, Interpolation, Semantic};
use crate::dxil::{Binary, Block, Cast, Entry, GeometryState, Module, Predicate, Type, Value};
use crate::signature::Signature;

/// The vertices a rectangle emits: two triangles of three.
const VERTICES: u32 = 6;

/// [`VERTICES`] as a count of slots.
const SLOTS: usize = 6;

/// The PC primitive read: triangles.
const TRIANGLES: u32 = 3;

/// The PC topology made: triangle strips.
const TRIANGLE_STRIPS: u32 = 5;

/// The values a geometry program may emit for one primitive, all its
/// vertices together.
const MOST_SCALARS: u32 = 1024;

/// The console's component type of 16-bit floats.
const HALF_FLOAT: u32 = 6;

/// The system value code of the primitive's index.
const PRIMITIVE_INDEX: u32 = 7;

/// How a dword reaches the fourth corner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Carried {
    /// A 32-bit float, continued linearly.
    Float,
    /// Two 16-bit floats, each continued linearly.
    Halves,
    /// Bits only the first vertex gives, as flat values take them.
    Flat,
}

/// The geometry program, as a container, completing the rectangles drawn
/// with the PC vertex program `vertex`, whose console output signature is
/// `console`, and the PC pixel program `pixel`, whose primitive index it
/// writes when that program reads one.
///
/// # Errors
///
/// Returns a [`Refusal`] for outputs it cannot carry into the fourth corner.
pub fn rectangles(
    vertex: &[u8],
    console: &Signature,
    pixel: Option<&[u8]>,
) -> Result<Vec<u8>, Refusal> {
    let written = part_of(vertex, Tag::OSG1)?;
    let halves = halves(console)?;
    let mut elements = Vec::with_capacity(written.elements.len());
    let mut carried = Vec::with_capacity(written.elements.len());
    for value in &written.elements {
        if value.register.is_none() {
            return Err(Refusal::Feature(
                "rectangle lists with values outside registers",
            ));
        }
        let mut element = io::element(value, Interpolation::Constant)?;
        let start = element.start.map_or(0, |(_, column)| column);
        element.used = (value.mask & !value.used & 0xF) >> start;
        carried.push(carry(&element, console, halves));
        elements.push(element);
    }
    let position = io::find(&elements, Semantic::Position, 0)
        .filter(|&at| elements[at as usize].used & 3 == 3)
        .ok_or(Refusal::Feature("rectangle lists without a position"))?;
    let mut outputs = elements.clone();
    let primitive = primitive_index(pixel, &outputs)?;
    if let Some(element) = primitive.clone() {
        outputs.push(element);
    }
    let scalars: u32 = outputs
        .iter()
        .map(|element| u32::from(element.columns))
        .sum();
    if scalars * VERTICES > MOST_SCALARS {
        return Err(Refusal::Feature(
            "rectangle lists with more values than a geometry program emits",
        ));
    }
    let mut builder = Builder::new();
    builder.body(&elements, &carried, position, primitive.is_some())?;
    Ok(builder.finish(&elements, &outputs))
}

/// The signature in part `tag` of the PC container `bytes`.
///
/// # Errors
///
/// Returns a [`Refusal`] when the container or the part does not read.
fn part_of(bytes: &[u8], tag: Tag) -> Result<Signature, Refusal> {
    let unread = Refusal::Feature("rectangle lists of programs whose signatures do not read");
    let container = Container::parse(bytes).map_err(|_| unread.clone())?;
    let part = container.part(tag).ok_or_else(|| unread.clone())?;
    Signature::parse(part).map_err(|_| unread)
}

/// How the console's 16-bit registers reach the fourth corner: as floats
/// when all hold floats, as flat values when all hold integers.
///
/// # Errors
///
/// Returns a [`Refusal`] when they hold both.
fn halves(console: &Signature) -> Result<Option<Carried>, Refusal> {
    let floats: Vec<bool> = console
        .elements
        .iter()
        .filter(|element| io::is_half(element))
        .map(|element| element.component == HALF_FLOAT)
        .collect();
    if floats.is_empty() {
        Ok(None)
    } else if floats.iter().all(|&float| float) {
        Ok(Some(Carried::Halves))
    } else if floats.iter().all(|&float| !float) {
        Ok(Some(Carried::Flat))
    } else {
        Err(Refusal::Feature(
            "rectangle lists passing 16-bit floats and integers",
        ))
    }
}

/// How the dwords of PC output `element` reach the fourth corner, by the
/// console's types in `console`; `halves` for its 16-bit registers.
fn carry(element: &Element, console: &Signature, halves: Option<Carried>) -> Carried {
    match element.semantic {
        Semantic::Position | Semantic::ClipDistance | Semantic::CullDistance => Carried::Float,
        Semantic::Arbitrary => {
            let Some((row, column)) = element.start else {
                return Carried::Flat;
            };
            let half = console
                .elements
                .iter()
                .any(|value| value.register == Some(row) && io::is_half(value));
            if half {
                halves.unwrap_or(Carried::Flat)
            } else if console
                .at(row, column)
                .is_some_and(|value| value.component == 3)
            {
                Carried::Float
            } else {
                Carried::Flat
            }
        }
        _ => Carried::Flat,
    }
}

/// The primitive index output the PC pixel program `pixel` reads, placed
/// where it reads it beside `outputs`.
///
/// # Errors
///
/// Returns a [`Refusal`] when it has no register or shares one with an
/// output interpolated otherwise or in its column.
fn primitive_index(pixel: Option<&[u8]>, outputs: &[Element]) -> Result<Option<Element>, Refusal> {
    let Some(pixel) = pixel else {
        return Ok(None);
    };
    let reads = part_of(pixel, Tag::ISG1)?;
    let Some(wanted) = reads
        .elements
        .iter()
        .find(|element| element.system_value == PRIMITIVE_INDEX)
    else {
        return Ok(None);
    };
    let mut element = io::element(wanted, Interpolation::Constant)?;
    let (row, column) = element.start.ok_or(Refusal::Feature(
        "rectangle lists whose pixel program reads a primitive index outside registers",
    ))?;
    let clash = outputs.iter().any(|other| {
        other.start.is_some_and(|(at, start)| {
            at == row
                && (other.interpolation != Interpolation::Constant
                    || (start <= column && column < start + other.columns))
        })
    });
    if clash {
        return Err(Refusal::Feature(
            "rectangle lists whose pixel program reads a primitive index where outputs lie",
        ));
    }
    element.component = Component::U32;
    element.columns = 1;
    element.used = 1;
    Ok(Some(element))
}

/// One dword the program passes on: where it is, whether its element
/// holds floats, how it reaches the fourth corner, and its values at the
/// three corners or at the six vertices emitted.
#[derive(Debug, Clone, Copy)]
struct Dword<T> {
    /// The element.
    element: u32,
    /// The channel.
    column: u8,
    /// Whether the element holds floats.
    float: bool,
    /// How it reaches the fourth corner.
    carried: Carried,
    /// Its values.
    values: T,
}

/// The geometry program being built.
struct Builder {
    /// The module.
    module: Module,
    /// The entry function.
    main: Value,
    /// The one block.
    block: Block,
    /// `i32`.
    int: Type,
    /// `float`.
    float: Type,
    /// `void`.
    void: Type,
    /// `i8`.
    byte: Type,
}

/// The values of one dword at each of the six vertices emitted.
type Slots = [Value; SLOTS];

impl Builder {
    /// An empty program.
    fn new() -> Self {
        let mut module = Module::new();
        let main = module.entry("main");
        let block = module.block();
        let int = module.int(32);
        let float = module.float();
        let void = module.void();
        let byte = module.int(8);
        Self {
            module,
            main,
            block,
            int,
            float,
            void,
            byte,
        }
    }

    /// Calls `operation` of `overload`, giving `result`, on `arguments` of
    /// `parameters`.
    fn op(
        &mut self,
        operation: Operation,
        [overload, result]: [Type; 2],
        parameters: &[Type],
        arguments: &[Value],
    ) -> Value {
        let function = self
            .module
            .operation(operation, overload, result, parameters);
        self.module
            .call_operation(self.block, function, operation, arguments)
    }

    /// `a op b`.
    fn binary(&mut self, op: Binary, a: Value, b: Value) -> Value {
        self.module.binary(self.block, op, a, b)
    }

    /// `if_true` where `condition` holds, else `if_false`.
    fn select(&mut self, condition: Value, if_true: Value, if_false: Value) -> Value {
        self.module.select(self.block, condition, if_true, if_false)
    }

    /// `value` cast by `op` to `to`.
    fn cast(&mut self, op: Cast, value: Value, to: Type) -> Value {
        self.module.cast(self.block, op, value, to)
    }

    /// Channel `column` of input `element` at vertex `vertex`, a float for
    /// `float` elements, else an `i32`.
    fn load(&mut self, element: u32, column: u8, vertex: u32, float: bool) -> Value {
        let ty = if float { self.float } else { self.int };
        let arguments = [
            self.module.i32(element),
            self.module.i32(0),
            self.module.i8(column),
            self.module.i32(vertex),
        ];
        let parameters = [self.int, self.int, self.byte, self.int];
        self.op(Operation::LoadInput, [ty, ty], &parameters, &arguments)
    }

    /// Stores `value`, a float for `float` elements, else an `i32`, to
    /// channel `column` of output `element`.
    fn store(&mut self, element: u32, column: u8, value: Value, float: bool) {
        let ty = if float { self.float } else { self.int };
        let arguments = [
            self.module.i32(element),
            self.module.i32(0),
            self.module.i8(column),
            value,
        ];
        let parameters = [self.int, self.int, self.byte, ty];
        self.op(
            Operation::StoreOutput,
            [ty, self.void],
            &parameters,
            &arguments,
        );
    }

    /// The squared length between the points `(x[a], y[a])` and
    /// `(x[b], y[b])`.
    fn length(&mut self, [x, y]: [[Value; 3]; 2], a: usize, b: usize) -> Value {
        let across = self.binary(Binary::FSub, x[b], x[a]);
        let down = self.binary(Binary::FSub, y[b], y[a]);
        let across = self.binary(Binary::FMul, across, across);
        let down = self.binary(Binary::FMul, down, down);
        self.binary(Binary::FAdd, across, down)
    }

    /// Whether each vertex is the corner between the other two: the one
    /// facing the longest edge, the third on ties with the first edge, then
    /// the first.
    fn corners(&mut self, position: [[Value; 3]; 2]) -> [Value; 3] {
        let first = self.length(position, 0, 1);
        let second = self.length(position, 1, 2);
        let third = self.length(position, 2, 0);
        let over_second = self
            .module
            .compare(self.block, Predicate::Oge, first, second);
        let over_third = self
            .module
            .compare(self.block, Predicate::Oge, first, third);
        let last = self.binary(Binary::And, over_second, over_third);
        let yes = self.module.bool(true);
        let not_last = self.binary(Binary::Xor, last, yes);
        let second_longest = self
            .module
            .compare(self.block, Predicate::Oge, second, third);
        let first_corner = self.binary(Binary::And, not_last, second_longest);
        let either = self.binary(Binary::Or, last, first_corner);
        let middle = self.binary(Binary::Xor, either, yes);
        [first_corner, middle, last]
    }

    /// `a + b - corner` as floats.
    fn continued(&mut self, [a, b, corner]: [Value; 3]) -> Value {
        let step = self.binary(Binary::FSub, a, corner);
        self.binary(Binary::FAdd, step, b)
    }

    /// The 16-bit float in the low or `high` half of `bits`, as a float.
    fn half_of(&mut self, bits: Value, high: bool) -> Value {
        let shifted = if high {
            let sixteen = self.module.i32(16);
            self.binary(Binary::LShr, bits, sixteen)
        } else {
            bits
        };
        let mask = self.module.i32(0xFFFF);
        let word = self.binary(Binary::And, shifted, mask);
        let (void, float, int) = (self.void, self.float, self.int);
        self.op(Operation::LegacyF16ToF32, [void, float], &[int], &[word])
    }

    /// The float `value` rounded to the nearest 16-bit float, its bits in
    /// the low half of an `i32`.
    fn narrowed(&mut self, value: Value) -> Value {
        let half = self.module.half();
        let short = self.module.int(16);
        let narrowed = self.cast(Cast::FpTrunc, value, half);
        let bits = self.cast(Cast::Bitcast, narrowed, short);
        let int = self.int;
        self.cast(Cast::ZExt, bits, int)
    }

    /// The fourth corner's dword as `carried` says, from the dwords of the
    /// corners `a` and `b` and the `corner` between them, and the first
    /// vertex's `first`; `float` when the dwords are floats.
    fn fourth(&mut self, carried: Carried, float: bool, ends: [Value; 3], first: Value) -> Value {
        match carried {
            Carried::Flat => first,
            Carried::Float if float => self.continued(ends),
            Carried::Float => {
                let (float, int) = (self.float, self.int);
                let floats = ends.map(|bits| self.cast(Cast::Bitcast, bits, float));
                let value = self.continued(floats);
                self.cast(Cast::Bitcast, value, int)
            }
            Carried::Halves => {
                let [low, high] = [false, true].map(|high| {
                    let floats = ends.map(|bits| self.half_of(bits, high));
                    let value = self.continued(floats);
                    self.narrowed(value)
                });
                let sixteen = self.module.i32(16);
                let high = self.binary(Binary::Shl, high, sixteen);
                self.binary(Binary::Or, low, high)
            }
        }
    }

    /// The dword `values` takes at the three corners at each vertex
    /// emitted, `corners` saying which corner lies between the others.
    fn slots(
        &mut self,
        carried: Carried,
        float: bool,
        [v0, v1, v2]: [Value; 3],
        [c0, c1, c2]: [Value; 3],
    ) -> Slots {
        let corner = self.select(c1, v1, v2);
        let corner = self.select(c0, v0, corner);
        let a = self.select(c0, v1, v0);
        let b = self.select(c2, v1, v2);
        let v3 = self.fourth(carried, float, [a, b, corner], v0);
        let third = self.select(c0, v3, v2);
        let fifth = self.select(c1, v2, v3);
        let sixth = self.select(c1, v3, v1);
        let sixth = self.select(c0, v2, sixth);
        [v0, v1, third, v0, fifth, sixth]
    }

    /// The body: the three corners read, the fourth made, and the two
    /// triangles emitted, with the primitive's index when `primitive`.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] when element `position` lacks `x` or `y`.
    fn body(
        &mut self,
        elements: &[Element],
        carried: &[Carried],
        position: u32,
        primitive: bool,
    ) -> Result<(), Refusal> {
        let mut read: Vec<Dword<[Value; 3]>> = Vec::new();
        for ((element, value), &how) in (0_u32..).zip(elements).zip(carried) {
            let float = value.component == Component::F32;
            for column in (0..value.columns).filter(|column| value.used >> column & 1 != 0) {
                let values = [0, 1, 2].map(|vertex| self.load(element, column, vertex, float));
                read.push(Dword {
                    element,
                    column,
                    float,
                    carried: how,
                    values,
                });
            }
        }
        let axis = |column: u8| {
            read.iter()
                .find(|dword| dword.element == position && dword.column == column)
                .map(|dword| dword.values)
        };
        let (Some(x), Some(y)) = (axis(0), axis(1)) else {
            return Err(Refusal::Feature("rectangle lists without a position"));
        };
        let corners = self.corners([x, y]);
        let emitted: Vec<Dword<Slots>> = read
            .iter()
            .map(|dword| Dword {
                element: dword.element,
                column: dword.column,
                float: dword.float,
                carried: dword.carried,
                values: self.slots(dword.carried, dword.float, dword.values, corners),
            })
            .collect();
        let int = self.int;
        let index = primitive.then(|| self.op(Operation::PrimitiveId, [int, int], &[], &[]));
        let primitive_element = u32::try_from(elements.len()).unwrap_or(u32::MAX);
        let stream = self.module.i8(0);
        let (byte, void) = (self.byte, self.void);
        for vertex in 0..SLOTS {
            for dword in &emitted {
                self.store(
                    dword.element,
                    dword.column,
                    dword.values[vertex],
                    dword.float,
                );
            }
            if let Some(index) = index {
                self.store(primitive_element, 0, index, false);
            }
            self.op(Operation::EmitStream, [void, void], &[byte], &[stream]);
            if vertex == 2 {
                self.op(Operation::CutStream, [void, void], &[byte], &[stream]);
            }
        }
        self.module.ret(self.block);
        Ok(())
    }

    /// Writes the metadata and wraps the module in its container, reading
    /// `inputs` and writing `outputs`.
    fn finish(mut self, inputs: &[Element], outputs: &[Element]) -> Vec<u8> {
        let read = self.module.signature_metadata(inputs);
        let written = self.module.signature_metadata(outputs);
        let signatures = Some(self.module.md_node(&[read, written, None]));
        self.module.describe(&Entry {
            function: self.main,
            name: "main",
            kind: Kind::Geometry,
            signatures,
            resources: None,
            flags: 0,
            threads: None,
            wave_size: None,
            mesh: None,
            geometry: Some(GeometryState {
                input: TRIANGLES,
                vertices: VERTICES,
                streams: 1,
                topology: TRIANGLE_STRIPS,
                instances: 1,
            }),
        });
        let (input_vectors, output_vectors) =
            (signature::vectors(inputs), signature::vectors(outputs));
        let mut state = vec![input_vectors * 4, output_vectors * 4];
        state.extend(output::dependencies(input_vectors, output_vectors));
        state.extend([0; 3]);
        let words: Vec<u64> = state.into_iter().map(u64::from).collect();
        let array = self.module.array(words.len() as u64, self.int);
        let data = self.module.data(array, &words);
        let value = self.module.md_value(data);
        let node = self.module.md_node(&[Some(value)]);
        self.module.md_named("dx.viewIdState", &[node]);
        let program = output::program(Kind::Geometry, &self.module.bitcode());
        let validation = output::validation(&Validation {
            kind: Kind::Geometry,
            threads: [0; 3],
            wave_size: None,
            resources: &[],
            entry: "main",
            inputs,
            outputs,
            writes_special: true,
            sample_frequency: false,
            mesh: None,
            geometry: Some(GeometryValidation {
                input: TRIANGLES,
                topology: TRIANGLE_STRIPS,
                streams: 1,
                vertices: u16::try_from(VERTICES).unwrap_or(u16::MAX),
            }),
        });
        let features = output::features(self.module.usage().features());
        let (input_part, output_part) = (
            signature::part(inputs, true),
            signature::part(outputs, false),
        );
        output::build(&[
            (Tag(*b"SFI0"), &features),
            (Tag::ISG1, &input_part),
            (Tag::OSG1, &output_part),
            (Tag::PSV0, &validation),
            (Tag::DXIL, &program),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::rectangles;
    use crate::container::{Container, Tag};
    use crate::dxil::container as output;
    use crate::dxil::signature::{self, Component, Element, Interpolation, Semantic};
    use crate::native::{Output, PixelInput, Program, Stage, StageIo, Usage, Vertex, VertexInput};
    use crate::signature::{Signature, SignatureElement, Signatures};
    use crate::translate::{Refusal, translate};

    /// `s_swappc_b64 s[4:5], s[4:5]`: the call of the fetch program.
    const FETCH: u32 = 0xBE84_2104;

    /// `s_endpgm`.
    const END: u32 = 0xBF81_0000;

    /// A console element `name` of system value `system_value` and
    /// `component` type at `register` with `mask`.
    fn element(
        name: &str,
        system_value: u32,
        component: u32,
        register: u32,
        mask: u8,
    ) -> SignatureElement {
        SignatureElement {
            stream: 0,
            name: String::from(name),
            index: 0,
            system_value,
            component,
            register: Some(register),
            mask,
            used: mask,
            precision: 0,
        }
    }

    /// An export of `registers` to `target`, with `done`.
    fn export(target: u32, registers: [u32; 4], done: bool) -> [u32; 2] {
        let [x, y, z, w] = registers;
        [
            0xF800_000F | u32::from(done) << 11 | target << 4,
            w << 24 | z << 16 | y << 8 | x,
        ]
    }

    /// The interpolation instruction `op` (0 `p1`, 1 `p2`, 2 `mov`) of
    /// channel `channel` of attribute `attribute` into `destination` from
    /// `source`.
    fn interpolation(op: u32, destination: u32, source: u32, attribute: u32, channel: u32) -> u32 {
        0xC800_0000 | destination << 18 | op << 16 | attribute << 10 | channel << 8 | source
    }

    /// A program of `stage` and `io` running `words`.
    fn program(stage: Stage, wave64: bool, io: StageIo, words: &[u32]) -> Program {
        Program {
            stage,
            wave64,
            vgprs: 16,
            sgprs: 16,
            lds_bytes: 0,
            layout: Vec::new(),
            bindings: Vec::new(),
            io,
            code: words.iter().flat_map(|word| word.to_le_bytes()).collect(),
        }
    }

    /// The console output signature of the blit vertex program: a
    /// position, four floats and four integers.
    fn blit_outputs() -> Signature {
        Signature {
            elements: vec![
                element("SV_Position", 1, 3, 0, 0xF),
                element("TEXCOORD", 0, 3, 1, 0xF),
                SignatureElement {
                    index: 1,
                    ..element("TEXCOORD", 0, 1, 2, 0xF)
                },
            ],
        }
    }

    /// A vertex program passing three attributes the fetch call loads to
    /// the position and two parameters, translated.
    fn blit_vertex() -> Vec<u8> {
        let mut words = vec![FETCH];
        words.extend(export(12, [4, 5, 6, 7], true));
        words.extend(export(32, [8, 9, 10, 11], false));
        words.extend(export(33, [12, 13, 14, 15], false));
        words.push(END);
        let fetched = |row: u8| VertexInput {
            usage: Usage::Generic,
            row,
            mask: 0xF,
            vgpr: 4 + 4 * row,
        };
        let output = |row: u8| Output {
            usage: Usage::Generic,
            row,
            parameter: row - 1,
            half: false,
            packed: false,
        };
        let io = StageIo::Vertex(Vertex {
            inputs: vec![fetched(0), fetched(1), fetched(2)],
            outputs: vec![output(1), output(2)],
            user_sgprs: 6,
            fetch: true,
            vgpr_components: 0,
            clip_control: 0,
        });
        let signatures = Signatures {
            input: Signature {
                elements: vec![
                    element("POSITION", 0, 3, 0, 0xF),
                    element("TEXCOORD", 0, 3, 1, 0xF),
                    SignatureElement {
                        index: 1,
                        ..element("TEXCOORD", 0, 1, 2, 0xF)
                    },
                ],
            },
            output: blit_outputs(),
            primitive: Signature::default(),
        };
        translate(&program(Stage::Vs, true, io, &words), &signatures)
            .unwrap()
            .container
    }

    /// A pixel program writing the first three floats interpolated and the
    /// first integer flat, translated.
    fn blit_pixel() -> Vec<u8> {
        let mut words = Vec::new();
        for channel in 0..3 {
            words.push(interpolation(0, 2 + channel, 0, 0, channel));
            words.push(interpolation(1, 2 + channel, 1, 0, channel));
        }
        words.push(interpolation(2, 5, 2, 1, 0));
        words.extend([0xF800_180F, 0x0504_0302, END]);
        let input = |row: u8, attribute: u8, flat: bool| PixelInput {
            usage: Usage::Generic,
            row,
            mask: 0xF,
            attribute,
            flat,
            half: false,
            packed: false,
            second_row: row,
        };
        let io = StageIo::Pixel {
            inputs: vec![input(1, 0, false), input(2, 1, true)],
            input_address: 2,
            shader_control: 0,
            patches: Vec::new(),
        };
        let mut reads = blit_outputs();
        reads.elements.remove(0);
        let signatures = Signatures {
            input: reads,
            output: Signature {
                elements: vec![element("SV_Target", 64, 3, 0, 0xF)],
            },
            primitive: Signature::default(),
        };
        translate(&program(Stage::Ps, false, io, &words), &signatures)
            .unwrap()
            .container
    }

    /// The names and masks of signature part `tag` of `container`.
    fn names(container: &[u8], tag: Tag) -> Vec<(String, u8)> {
        let parsed = Container::parse(container).unwrap();
        Signature::parse(parsed.part(tag).unwrap())
            .unwrap()
            .elements
            .into_iter()
            .map(|element| (element.name, element.mask))
            .collect()
    }

    /// The program reads and writes the vertex program's outputs, takes
    /// triangles, makes strips of at most six vertices, and the runtime's
    /// validator takes it.
    #[test]
    fn completes_rectangles() {
        let vertex = blit_vertex();
        let made = rectangles(&vertex, &blit_outputs(), None).unwrap();
        let outputs = names(&vertex, Tag::OSG1);
        assert_eq!(names(&made, Tag::ISG1), outputs);
        assert_eq!(names(&made, Tag::OSG1), outputs);
        let parsed = Container::parse(&made).unwrap();
        let validation = parsed.part(Tag::PSV0).unwrap();
        assert_eq!(validation[4..16], [3, 0, 0, 0, 5, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(validation[4 + 26..4 + 28], [6, 0]);
        if let Some(verdict) = ravana_d3d::validate_dxil(&made) {
            assert_eq!(verdict, Ok(()));
        }
    }

    /// The driver takes the program between the vertex and pixel programs
    /// it was made for. Skipped without a Direct3D 12 device.
    #[test]
    fn builds_a_rectangle_pipeline() {
        let vertex = blit_vertex();
        let pixel = blit_pixel();
        let made = rectangles(&vertex, &blit_outputs(), Some(&pixel)).unwrap();
        let Ok(gpu) = ravana_d3d::Gpu::new() else {
            return;
        };
        let input = |name: &str, index: u32, kind: ravana_d3d::InputKind| ravana_d3d::VertexInput {
            name: String::from(name),
            index,
            kind,
            columns: 4,
        };
        let inputs = [
            input("POSITION", 0, ravana_d3d::InputKind::Float),
            input("TEXCOORD", 0, ravana_d3d::InputKind::Float),
            input("TEXCOORD", 1, ravana_d3d::InputKind::Unsigned),
        ];
        ravana_d3d::GraphicsProgram::geometry(
            &gpu,
            [&vertex, &made, &pixel],
            &inputs,
            &[ravana_d3d::RootParameter::Cbv(0)],
            true,
        )
        .unwrap();
    }

    /// Packed 16-bit floats pass as raw dwords and the validator takes the
    /// program; 16-bit floats and integers together are refused.
    #[test]
    fn carries_halves() {
        let halves = Signature {
            elements: vec![
                element("SV_Position", 1, 3, 0, 0xF),
                element("COLOR", 0, 6, 1, 0xF),
                element("TEXCOORD", 0, 6, 2, 0x3),
            ],
        };
        let mut words = vec![FETCH];
        words.extend(export(12, [4, 5, 6, 7], true));
        words.extend(export(32, [4, 5, 6, 7], false));
        words.push(END);
        let io = StageIo::Vertex(Vertex {
            inputs: vec![VertexInput {
                usage: Usage::Generic,
                row: 0,
                mask: 0xF,
                vgpr: 4,
            }],
            outputs: vec![Output {
                usage: Usage::Generic,
                row: 1,
                parameter: 0,
                half: true,
                packed: true,
            }],
            user_sgprs: 6,
            fetch: true,
            vgpr_components: 0,
            clip_control: 0,
        });
        let signatures = Signatures {
            input: Signature {
                elements: vec![element("POSITION", 0, 3, 0, 0xF)],
            },
            output: halves.clone(),
            primitive: Signature::default(),
        };
        let vertex = translate(&program(Stage::Vs, true, io, &words), &signatures)
            .unwrap()
            .container;
        let made = rectangles(&vertex, &halves, None).unwrap();
        assert_eq!(names(&made, Tag::OSG1), names(&vertex, Tag::OSG1));
        if let Some(verdict) = ravana_d3d::validate_dxil(&made) {
            assert_eq!(verdict, Ok(()));
        }
        let mut mixed = halves;
        mixed.elements[2].component = 4;
        assert_eq!(
            rectangles(&vertex, &mixed, None),
            Err(Refusal::Feature(
                "rectangle lists passing 16-bit floats and integers"
            ))
        );
    }

    /// A pixel program reading the primitive's index gets it from the
    /// program, in the register it reads it from, unless an output lies
    /// there.
    #[test]
    fn writes_the_primitive_index() {
        let vertex = blit_vertex();
        let reads = |row: u32| {
            let index = Element {
                name: String::from("SV_PrimitiveID"),
                index: 0,
                semantic: Semantic::PrimitiveId,
                component: Component::U32,
                interpolation: Interpolation::Constant,
                rows: 1,
                columns: 1,
                start: Some((row, 0)),
                used: 1,
            };
            let part = signature::part(&[index], true);
            output::build(&[(Tag::ISG1, &part)])
        };
        let made = rectangles(&vertex, &blit_outputs(), Some(&reads(3))).unwrap();
        let written = names(&made, Tag::OSG1);
        assert_eq!(written.last(), Some(&(String::from("SV_PrimitiveID"), 1)));
        if let Some(verdict) = ravana_d3d::validate_dxil(&made) {
            assert_eq!(verdict, Ok(()));
        }
        assert!(rectangles(&vertex, &blit_outputs(), Some(&reads(2))).is_err());
    }

    /// A vertex program without a position is refused.
    #[test]
    fn needs_a_position() {
        let texcoord = Element {
            name: String::from("TEXCOORD"),
            index: 0,
            semantic: Semantic::Arbitrary,
            component: Component::U32,
            interpolation: Interpolation::Constant,
            rows: 1,
            columns: 4,
            start: Some((0, 0)),
            used: 0xF,
        };
        let part = signature::part(&[texcoord], false);
        let vertex = output::build(&[(Tag::OSG1, &part)]);
        let outputs = Signature {
            elements: vec![element("TEXCOORD", 0, 3, 0, 0xF)],
        };
        assert_eq!(
            rectangles(&vertex, &outputs, None),
            Err(Refusal::Feature("rectangle lists without a position"))
        );
    }
}
