//! Pixel programs: their input registers, interpolation, and exports.
//!
//! The console loads the input registers `SPI_PS_INPUT_ADDR` enables in a
//! fixed order and interpolates attributes in the program itself:
//! `v_interp_p1_f32` gives `P0 + i·P10` and `v_interp_p2_f32` adds `j·P20`,
//! with `P10 = P1 - P0` and `P20 = P2 - P0` the attribute's differences
//! between the primitive's vertices. The translation does the same, with
//! each vertex's value from the PC (`GetAttributeAtVertex`) and `i` and `j`
//! the PC's barycentrics of vertices 1 and 2, so the result is the
//! console's whatever the program does with them. A pixel whose lane is
//! inactive at the export that ends the program is discarded.

use super::io::{self, Place};
use super::{EXEC_HI, EXEC_LO, Refusal, Translator, vgpr_variable};
use crate::dxil::op::Operation;
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::dxil::{Binary, Cast, Value};
use crate::isa::{Instruction, Op, bits, byte};
use crate::native::PixelInput;
use crate::signature::Signatures;

/// The input registers each `SPI_PS_INPUT_ADDR` bit enables, in order.
const INPUT_REGISTERS: [u8; 16] = [2, 2, 2, 3, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1];

/// The barycentric pairs among the inputs: the address bit and the PC's
/// interpolation for it.
const BARYCENTRICS: [(u32, Interpolation); 6] = [
    (0, Interpolation::LinearSample),
    (1, Interpolation::Linear),
    (2, Interpolation::LinearCentroid),
    (4, Interpolation::NoPerspectiveSample),
    (5, Interpolation::NoPerspective),
    (6, Interpolation::NoPerspectiveCentroid),
];

/// The user data registers a pixel program can have.
const USER_REGISTERS: u8 = 32;

/// The export target of the depth, stencil and sample mask.
const DEPTH_TARGET: u32 = 8;

/// The export target that writes nothing.
const NULL_TARGET: u32 = 9;

impl Translator<'_> {
    /// Builds the PC signatures of a pixel program from the console's, with
    /// the system values its input registers need. A program bounding its
    /// depth reads its position at the centroid unless it runs per sample,
    /// as its own compiler had to declare it.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for inputs not translated yet.
    pub(super) fn pixel_interface(
        &mut self,
        signatures: &Signatures,
        address: u32,
    ) -> Result<(), Refusal> {
        let mut inputs = io::elements(&signatures.input, Interpolation::Constant)?;
        if address & 0xF00 != 0 && io::find(&inputs, Semantic::Position, 0).is_none() {
            let row = io::free_row(&inputs);
            inputs.push(Element {
                name: String::from("SV_Position"),
                index: 0,
                semantic: Semantic::Position,
                component: Component::F32,
                interpolation: Interpolation::NoPerspective,
                rows: 1,
                columns: 4,
                start: Some((row, 0)),
                used: 0,
            });
        }
        if address >> 12 & 1 != 0 && io::find(&inputs, Semantic::IsFrontFace, 0).is_none() {
            let row = io::free_row(&inputs);
            inputs.push(Element {
                name: String::from("SV_IsFrontFace"),
                index: 0,
                semantic: Semantic::IsFrontFace,
                component: Component::U32,
                interpolation: Interpolation::Constant,
                rows: 1,
                columns: 1,
                start: Some((row, 0)),
                used: 0,
            });
        }
        let mut index = 0;
        for (bit, interpolation) in BARYCENTRICS {
            if address >> bit & 1 == 0 {
                continue;
            }
            if index == 2 {
                return Err(Refusal::Feature("more than two kinds of barycentrics"));
            }
            inputs.push(Element {
                name: String::from("SV_Barycentrics"),
                index,
                semantic: Semantic::Barycentrics,
                component: Component::F32,
                interpolation,
                rows: 1,
                columns: 3,
                start: None,
                used: 0,
            });
            index += 1;
        }
        self.interface.inputs = inputs;
        self.interface.outputs = io::elements(&signatures.output, Interpolation::Undefined)?;
        let bounded = [Semantic::DepthGreaterEqual, Semantic::DepthLessEqual]
            .into_iter()
            .any(|semantic| io::find(&self.interface.outputs, semantic, 0).is_some());
        if bounded && !self.interface.per_sample() {
            for input in &mut self.interface.inputs {
                if input.semantic == Semantic::Position {
                    input.interpolation = Interpolation::NoPerspectiveCentroid;
                }
            }
        }
        Ok(())
    }

    /// A channel of PC input element `element` at `column`, as an `i32`,
    /// marking it read.
    fn load_input(&mut self, element: u32, column: u8) -> Value {
        let types = self.types;
        let input = &mut self.interface.inputs[element as usize];
        input.used |= 1 << column;
        let float = input.component == Component::F32;
        let ty = if float { types.float } else { types.int };
        let element = self.int(element);
        let row = self.int(0);
        let column = self.module.i8(column);
        let undef = self.module.undef(types.int);
        let value = self.call(
            Operation::LoadInput,
            ty,
            ty,
            &[types.int, types.int, types.byte, types.int],
            &[element, row, column, undef],
        );
        if float { self.float_bits(value) } else { value }
    }

    /// The prologue of a pixel program: the context, user data, the input
    /// registers `address` enables, and the live pixels as the mask.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for inputs not translated yet.
    pub(super) fn pixel_prologue(&mut self, address: u32) -> Result<(), Refusal> {
        self.ssa.seal(&mut self.module, self.block);
        self.common_prologue();
        self.user_data(USER_REGISTERS);
        let mut register = 0_u8;
        let mut barycentric = 0;
        for (bit, &count) in (0_u32..).zip(&INPUT_REGISTERS) {
            if address >> bit & 1 == 0 {
                continue;
            }
            let values: Vec<Value> = match bit {
                0 | 1 | 2 | 4 | 5 | 6 => {
                    let element =
                        io::find(&self.interface.inputs, Semantic::Barycentrics, barycentric)
                            .ok_or(Refusal::Feature("barycentrics"))?;
                    barycentric += 1;
                    vec![self.load_input(element, 1), self.load_input(element, 2)]
                }
                3 => return Err(Refusal::Feature("pull-model barycentrics")),
                8..=11 => {
                    let element = io::find(&self.interface.inputs, Semantic::Position, 0)
                        .ok_or(Refusal::Feature("the pixel position"))?;
                    let column = u8::try_from(bit - 8).unwrap_or(0);
                    vec![self.load_input(element, column)]
                }
                12 => {
                    let element = io::find(&self.interface.inputs, Semantic::IsFrontFace, 0)
                        .ok_or(Refusal::Feature("the facing"))?;
                    vec![self.load_input(element, 0)]
                }
                14 => {
                    let int = self.types.int;
                    vec![self.call(Operation::Coverage, int, int, &[], &[])]
                }
                15 => return Err(Refusal::Feature("the fixed-point pixel position")),
                _ => vec![self.int(0)],
            };
            for (offset, value) in (0_u8..).zip(values) {
                for half in 0..self.halves {
                    self.write(vgpr_variable(register + offset, half), value);
                }
            }
            register += count;
        }
        let types = self.types;
        let helper = self.call(Operation::IsHelperLane, types.bit, types.bit, &[], &[]);
        let yes = self.module.bool(true);
        let live = self.binary(Binary::Xor, helper, yes);
        let mask = self.ballot(live);
        self.set_scalar(EXEC_LO, mask);
        let zero = self.int(0);
        self.set_scalar(EXEC_HI, zero);
        self.exec_full = false;
        self.active = [None, None];
        Ok(())
    }

    /// The PC place of channel `channel` of attribute `attribute`.
    fn attribute_place(&self, attribute: u8, channel: u8) -> Result<Place, Refusal> {
        let pixel_inputs: &[PixelInput] = match &self.program.io {
            crate::native::StageIo::Pixel { inputs, .. } => inputs,
            _ => &[],
        };
        let input = pixel_inputs
            .iter()
            .find(|input| input.attribute == attribute)
            .ok_or(Refusal::Feature(
                "an attribute the stage data does not list",
            ))?;
        if input.half || input.packed {
            return Err(Refusal::Feature("16-bit attributes"));
        }
        io::place(&self.interface.inputs, u32::from(input.row), channel)
            .ok_or(Refusal::Feature("an attribute the signature does not list"))
    }

    /// The bits of the attribute at `place` at vertex `vertex`, as an `i32`.
    fn attribute_at(&mut self, place: Place, vertex: u8) -> Value {
        let types = self.types;
        let float = self.interface.inputs[place.element as usize].component == Component::F32;
        let ty = if float { types.float } else { types.int };
        let element = self.int(place.element);
        let row = self.int(0);
        let column = self.module.i8(place.column);
        let vertex = self.module.i8(vertex);
        let value = self.call(
            Operation::AttributeAtVertex,
            ty,
            ty,
            &[types.int, types.int, types.byte, types.byte],
            &[element, row, column, vertex],
        );
        if float { self.float_bits(value) } else { value }
    }

    /// The attribute at `place` at vertex `vertex`, as a float.
    fn attribute_float(&mut self, place: Place, vertex: u8) -> Value {
        let bits = self.attribute_at(place, vertex);
        self.float_of(bits)
    }

    /// Lowers `v_interp_p1_f32`, `v_interp_p2_f32` and `v_interp_mov_f32`.
    pub(super) fn lower_interpolation(
        &mut self,
        instruction: &Instruction,
        op: &Op,
    ) -> Result<(), Refusal> {
        let word = instruction.words[0];
        let destination = byte(word, 18, 8);
        let source = byte(word, 0, 8);
        let channel = byte(word, 8, 2);
        let attribute = byte(word, 10, 6);
        let place = self.attribute_place(attribute, channel)?;
        let value = match (op.name, source) {
            ("v_interp_mov_f32", 2) => self.attribute_at(place, 0),
            ("v_interp_mov_f32", 0 | 1) => {
                let first = self.attribute_float(place, 0);
                let other = self.attribute_float(place, source + 1);
                let difference = self.binary(Binary::FSub, other, first);
                self.float_bits(difference)
            }
            ("v_interp_p1_f32" | "v_interp_p2_f32", _) => {
                let first = self.attribute_float(place, 0);
                self.interpolate(
                    op.name == "v_interp_p1_f32",
                    place,
                    first,
                    source,
                    destination,
                );
                return Ok(());
            }
            _ => return Err(Refusal::Opcode(op.name)),
        };
        for half in 0..self.halves {
            self.set_vgpr(destination, half, value);
        }
        Ok(())
    }

    /// One step of interpolation into `destination`: the first gives
    /// `P0 + i·P10`, the second adds `j·P20` to the destination's value, with
    /// `i` or `j` in vector register `weight`.
    fn interpolate(
        &mut self,
        first_step: bool,
        place: Place,
        start: Value,
        weight: u8,
        destination: u8,
    ) {
        let float = self.types.float;
        let other = self.attribute_float(place, if first_step { 1 } else { 2 });
        let difference = self.binary(Binary::FSub, other, start);
        for half in 0..self.halves {
            let weight_bits = self.vgpr(weight, half);
            let weight_value = self.float_of(weight_bits);
            let base = if first_step {
                start
            } else {
                let old = self.vgpr(destination, half);
                self.float_of(old)
            };
            let value = self.call(
                Operation::FMad,
                float,
                float,
                &[float, float, float],
                &[weight_value, difference, base],
            );
            let value = self.float_bits(value);
            self.set_vgpr(destination, half, value);
        }
    }

    /// Stores `value` (`i32` bits) to channel `column` of PC output element
    /// `element`, marking it written.
    pub(super) fn store_output(&mut self, element: u32, column: u8, value: Value) {
        let types = self.types;
        let output = &mut self.interface.outputs[element as usize];
        output.used |= 1 << column;
        let float = output.component == Component::F32;
        let (ty, value) = if float {
            (types.float, self.cast(Cast::Bitcast, value, types.float))
        } else {
            (types.int, value)
        };
        let element = self.int(element);
        let row = self.int(0);
        let column = self.module.i8(column);
        self.call(
            Operation::StoreOutput,
            ty,
            types.void,
            &[types.int, types.int, types.byte, ty],
            &[element, row, column, value],
        );
    }

    /// Lowers a pixel program's export.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for targets and forms not translated yet.
    pub(super) fn pixel_export(&mut self, instruction: &Instruction) -> Result<(), Refusal> {
        let (first, second) = (instruction.words[0], instruction.words[1]);
        if bits(first, 10, 1) != 0 {
            return Err(Refusal::Feature("compressed exports"));
        }
        let target = bits(first, 4, 6);
        let channel_register = |channel: u32| byte(second, 8 * channel, 8);
        let enabled = |channel: u32| bits(first, channel, 1) != 0;
        match target {
            0..=7 => {
                let element = io::find(&self.interface.outputs, Semantic::Target, target).ok_or(
                    Refusal::Feature("an export to a render target the signature lacks"),
                )?;
                let (start, columns) = {
                    let output = &self.interface.outputs[element as usize];
                    (output.start.map_or(0, |(_, column)| column), output.columns)
                };
                for channel in (0..4).filter(|&channel| enabled(channel)) {
                    let channel_u8 = u8::try_from(channel).unwrap_or(0);
                    if channel_u8 < start || channel_u8 >= start + columns {
                        continue;
                    }
                    let value = self.vgpr(channel_register(channel), 0);
                    self.store_output(element, channel_u8 - start, value);
                }
            }
            DEPTH_TARGET => {
                let depth = [
                    Semantic::Depth,
                    Semantic::DepthLessEqual,
                    Semantic::DepthGreaterEqual,
                ]
                .into_iter()
                .find(|&semantic| io::find(&self.interface.outputs, semantic, 0).is_some())
                .unwrap_or(Semantic::Depth);
                let semantics = [depth, Semantic::StencilRef, Semantic::Coverage];
                for (channel, semantic) in (0_u32..).zip(semantics) {
                    if !enabled(channel) {
                        continue;
                    }
                    if let Some(element) = io::find(&self.interface.outputs, semantic, 0) {
                        let value = self.vgpr(channel_register(channel), 0);
                        self.store_output(element, 0, value);
                    }
                }
            }
            NULL_TARGET => {}
            _ => return Err(Refusal::Feature("this pixel export target")),
        }
        if bits(first, 11, 1) != 0 {
            let types = self.types;
            let active = self.active(0);
            let yes = self.module.bool(true);
            let inactive = self.binary(Binary::Xor, active, yes);
            self.call(
                Operation::Discard,
                types.void,
                types.void,
                &[types.bit],
                &[inactive],
            );
        }
        Ok(())
    }
}
