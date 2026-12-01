//! Pixel programs: their input registers, interpolation, and exports.
//!
//! The console loads the input registers `SPI_PS_INPUT_ADDR` enables in a
//! fixed order and interpolates attributes in the program itself:
//! `v_interp_p1_f32` gives `P0 + i·P10` and `v_interp_p2_f32` adds `j·P20`,
//! with `P10 = P1 - P0` and `P20 = P2 - P0` the attribute's differences
//! between the primitive's vertices. The translation does the same, with
//! each vertex's value from the PC (`GetAttributeAtVertex`) and `i` and `j`
//! the PC's barycentrics of vertices 1 and 2, so the result is the
//! console's whatever the program does with them. `v_interp_mov_f32` of
//! `P0` reads the provoking vertex's value, as a flat input does on the PC.
//! A pixel whose lane is inactive at the export that ends the program is
//! discarded; the program tests depth first where `DB_SHADER_CONTROL`
//! says the console does. In an ordered section, which the console runs
//! for a pixel only once the waves of earlier primitives there have left
//! theirs, the views for writing are rasterizer ordered, which keeps that
//! order on the PC, and the console's own wait finds nothing to wait for.

use std::collections::HashSet;

use super::cfg::BasicBlock;
use super::half::NEAREST;
use super::io::{self, PAIRED_OTHERWISE, Place};
use super::scalar::{ORDERED_PS_DONE, POPS_PACKER};
use super::{EXEC_HI, EXEC_LO, Refusal, Translator, VCC_LO, vgpr_variable};
use crate::dxil::container::Kind;
use crate::dxil::op::Operation;
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::dxil::{Binary, Cast, Value};
use crate::isa::{Instruction, Op, Ty, bits, byte, half};
use crate::native::{PixelInput, StageIo};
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

/// `DB_SHADER_CONTROL`'s bit testing depth before the program runs.
const DEPTH_BEFORE_SHADER: u32 = 1 << 12;

/// The shader flag forcing depth and stencil tests before the program.
const EARLY_DEPTH_FLAG: u64 = 0x8;

/// The export target that writes nothing.
const NULL_TARGET: u32 = 9;

/// The field of the collision wave ID naming the packer, as `s_bfe_u32`
/// takes it: 2 bits from bit 28.
const PACKER_FIELD: u32 = 0x0002_001C;

/// The collision wave ID a program with an ordered section is given:
/// overlapping no other wave, as wave 1 and collision 0, with which the
/// console's wait for the waves holding earlier primitives at its pixels
/// ends at once; the PC's rasterizer ordered views do that waiting.
const NO_COLLISION: u32 = 1 << 16;

/// The offsets of the instructions of a pixel program's ordered section:
/// from each write of the packer register, along every path, to the
/// message that ends the section or the end of the program.
pub(super) fn ordered_section(instructions: &[Instruction], blocks: &[BasicBlock]) -> HashSet<u32> {
    let starts = |instruction: &Instruction| {
        matches!(instruction.name(), "s_setreg_b32" | "s_setreg_imm32_b32")
            && bits(instruction.words[0], 0, 6) == POPS_PACKER
    };
    let ends = |instruction: &Instruction| {
        instruction.name() == "s_sendmsg" && bits(instruction.words[0], 0, 4) == ORDERED_PS_DONE
    };
    let mut pending: Vec<(usize, usize)> = blocks
        .iter()
        .enumerate()
        .flat_map(|(number, block)| {
            (block.start..block.end)
                .filter(|&at| starts(&instructions[at]))
                .map(move |at| (number, at))
        })
        .collect();
    let mut entered = vec![false; blocks.len()];
    let mut section = HashSet::new();
    while let Some((number, from)) = pending.pop() {
        let block = &blocks[number];
        let end = (from..block.end).find(|&at| ends(&instructions[at]));
        section.extend(
            instructions[from..end.unwrap_or(block.end)]
                .iter()
                .map(|instruction| instruction.offset),
        );
        if end.is_none() {
            for next in block.successors() {
                if !std::mem::replace(&mut entered[next], true) {
                    pending.push((next, blocks[next].start));
                }
            }
        }
    }
    section
}

/// The offsets of the instructions a lane can run once it has entered the
/// ordered `section`: the section's and every one after it. The PC may
/// keep a lane in order at its pixel from its first ordered access to the
/// end of the program, so none of them may wait on another lane.
pub(super) fn interlocked(
    instructions: &[Instruction],
    blocks: &[BasicBlock],
    section: &HashSet<u32>,
) -> HashSet<u32> {
    let mut pending: Vec<(usize, usize)> = blocks
        .iter()
        .enumerate()
        .filter_map(|(number, block)| {
            (block.start..block.end)
                .find(|&at| section.contains(&instructions[at].offset))
                .map(|at| (number, at))
        })
        .collect();
    let mut entered = vec![false; blocks.len()];
    let mut after = HashSet::new();
    while let Some((number, from)) = pending.pop() {
        let block = &blocks[number];
        after.extend(
            instructions[from..block.end]
                .iter()
                .map(|instruction| instruction.offset),
        );
        for next in block.successors() {
            if !std::mem::replace(&mut entered[next], true) {
                pending.push((next, blocks[next].start));
            }
        }
    }
    after
}

/// The scalar source field of a literal that follows the instruction.
const LITERAL_SOURCE: u32 = 255;

/// The scalar register a pixel program takes its collision wave ID from:
/// the one whose packer field it takes apart.
pub(super) fn collision_register(instructions: &[Instruction]) -> Option<u8> {
    instructions.iter().find_map(|instruction| {
        let word = instruction.words[0];
        let packer = instruction.name() == "s_bfe_u32"
            && bits(word, 8, 8) == LITERAL_SOURCE
            && instruction.literal() == PACKER_FIELD;
        u8::try_from(bits(word, 0, 8))
            .ok()
            .filter(|&register| packer && register < VCC_LO)
    })
}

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
        let unpacked: Vec<u32> = self
            .pixel_inputs()
            .iter()
            .filter(|input| input.half && !input.packed)
            .map(|input| u32::from(input.row))
            .collect();
        io::pack_halves(&mut inputs, &signatures.input, &unpacked)?;
        let pairs = io::pairs(&signatures.input, &unpacked);
        for input in self.pixel_inputs().iter().filter(|input| input.packed) {
            let named = (input.second_row != input.row).then_some(u32::from(input.second_row));
            let partner = io::partner(&pairs, u32::from(input.row))?;
            if named.is_some() && named != partner {
                return Err(PAIRED_OTHERWISE);
            }
        }
        io::widen_partners(&mut inputs, &pairs);
        self.interface.pairs = pairs;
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
        if (address & 0x7).count_ones() > 1 || (address >> 4 & 0x7).count_ones() > 1 {
            return Err(Refusal::Feature(
                "two kinds of barycentrics of one perspective",
            ));
        }
        let mut index = 0;
        for (bit, interpolation) in BARYCENTRICS {
            if address >> bit & 1 == 0 {
                continue;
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
        if self.pixel_flags() != 0 && self.interface.writes_special(Kind::Pixel) {
            return Err(Refusal::Feature("early depth tests with a written depth"));
        }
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

    /// The shader flags a pixel program's stage data asks for: early depth
    /// and stencil tests where `DB_SHADER_CONTROL` tests before it runs.
    pub(super) fn pixel_flags(&self) -> u64 {
        match &self.program.io {
            StageIo::Pixel { shader_control, .. } if shader_control & DEPTH_BEFORE_SHADER != 0 => {
                EARLY_DEPTH_FLAG
            }
            _ => 0,
        }
    }

    /// A channel of PC input element `element` at `column`, as an `i32`,
    /// marking it read.
    pub(super) fn load_input(&mut self, element: u32, column: u8) -> Value {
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
        if let Some(collision) = self.collision {
            let value = self.int(NO_COLLISION);
            self.set_scalar(collision, value);
        }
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
        let yes = self.module.bool(true);
        self.present = Some(self.ballot(yes));
        let helper = self.call(Operation::IsHelperLane, types.bit, types.bit, &[], &[]);
        let live = self.binary(Binary::Xor, helper, yes);
        let mask = self.ballot(live);
        self.set_scalar(EXEC_LO, mask);
        let zero = self.int(0);
        self.set_scalar(EXEC_HI, zero);
        self.lower_only = true;
        self.exec_full = false;
        self.active = [None, None];
        Ok(())
    }

    /// What the stage data says the program interpolates.
    fn pixel_inputs(&self) -> &[PixelInput] {
        match &self.program.io {
            StageIo::Pixel { inputs, .. } => inputs,
            _ => &[],
        }
    }

    /// The stage data's input interpolating attribute `attribute`.
    fn attribute_input(&self, attribute: u8) -> Result<PixelInput, Refusal> {
        self.pixel_inputs()
            .iter()
            .find(|input| input.attribute == attribute)
            .copied()
            .ok_or(Refusal::Feature(
                "an attribute the stage data does not list",
            ))
    }

    /// The PC place of dword `channel` of attribute `attribute`. A packed
    /// pair of 16-bit registers takes the dwords of its first register,
    /// then those of its second, each holding two values: a first register
    /// of two values leaves the second starting at dword 1. The stage data
    /// names the second register only at times; the registers pair in
    /// order, as the vertex and mesh programs' outputs do.
    pub(super) fn attribute_place(&self, attribute: u8, channel: u8) -> Result<Place, Refusal> {
        let input = self.attribute_input(attribute)?;
        let row = u32::from(input.row);
        let place = if input.packed {
            let partner = io::partner(&self.interface.pairs, row)?;
            io::packed_place(&self.interface.inputs, row, partner, channel)
        } else {
            io::place(&self.interface.inputs, row, channel)
        };
        place.ok_or(Refusal::Feature("an attribute the signature does not list"))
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

    /// The 16-bit float in the low or `high` half of the attribute at
    /// `place` at vertex `vertex`, as a 32-bit float.
    fn half_attribute(&mut self, place: Place, high: bool, vertex: u8) -> Value {
        let bits = self.attribute_at(place, vertex);
        let word = self.word(bits, high);
        self.widened(word)
    }

    /// The float operand of source field `field` in `half`, its absolute
    /// value taken and negated as asked.
    fn interpolation_operand(
        &mut self,
        field: u16,
        [absolute, negate]: [bool; 2],
        half: u8,
        literal: u32,
    ) -> Result<Value, Refusal> {
        let bits = self.source(field, Ty::F32, half, literal)?;
        let value = self.float_of(bits);
        Ok(self.float_modified(value, absolute, negate))
    }

    /// Lowers the 16-bit interpolation steps: `v_interp_p1ll_f16` gives
    /// `P0 + i·P10` as a 32-bit float, and `v_interp_p2_f16` adds `j·P20` to
    /// its third source and rounds the exact result once to 16 bits as the
    /// program's mode says, into one half of the destination. The vertex
    /// differences are held as 16-bit floats, as the console's interpolator
    /// holds them.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] outside pixel programs, for `v_interp_p1lv_f16`,
    /// and for clamped, scaled or half-selecting forms the game never uses.
    pub(super) fn lower_half_interpolation(
        &mut self,
        instruction: &Instruction,
        op: &Op,
    ) -> Result<(), Refusal> {
        let first_step = match op.name {
            "v_interp_p1ll_f16" => true,
            "v_interp_p2_f16" => false,
            _ => return Err(Refusal::Opcode(op.name)),
        };
        if self.kind != Kind::Pixel {
            return Err(Refusal::Opcode(op.name));
        }
        let (first, second) = (instruction.words[0], instruction.words[1]);
        let high_result = bits(first, 14, 1) != 0;
        if bits(first, 15, 1) != 0 || bits(second, 27, 2) != 0 || bits(first, 11, 3) != 0 {
            return Err(Refusal::Feature(
                "clamped, scaled or half-selecting interpolation",
            ));
        }
        if first_step && high_result {
            return Err(Refusal::Feature(
                "a first interpolation step into a high half",
            ));
        }
        let destination = byte(first, 0, 8);
        let slot = bits(second, 0, 9);
        let (attribute, channel, high) =
            (byte(slot, 0, 6), byte(slot, 6, 2), bits(slot, 8, 1) != 0);
        let weight_modifiers = [bits(first, 9, 1) != 0, bits(second, 30, 1) != 0];
        let base_modifiers = [bits(first, 10, 1) != 0, bits(second, 31, 1) != 0];
        let (weight_field, base_field) = (half(second, 9, 9), half(second, 18, 9));
        let place = self.attribute_place(attribute, channel)?;
        let start = self.half_attribute(place, high, 0);
        let other = self.half_attribute(place, high, if first_step { 1 } else { 2 });
        let difference = self.binary(Binary::FSub, other, start);
        let difference = self.narrowed_by(difference, Some(NEAREST))?;
        let difference = self.widened(difference);
        let literal = instruction.literal();
        let float = self.types.float;
        for half_index in 0..self.halves {
            let weight =
                self.interpolation_operand(weight_field, weight_modifiers, half_index, literal)?;
            let base = if first_step {
                start
            } else {
                self.interpolation_operand(base_field, base_modifiers, half_index, literal)?
            };
            let result = if first_step {
                let value = self.call(
                    Operation::FMad,
                    float,
                    float,
                    &[float, float, float],
                    &[weight, difference, base],
                );
                self.float_bits(value)
            } else {
                let narrowed = self.fused_half([weight, difference, base], false)?;
                let old = self.vgpr(destination, half_index);
                self.with_word(old, narrowed, high_result)
            };
            self.set_vgpr(destination, half_index, result);
        }
        Ok(())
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
        let raw = op.name == "v_interp_mov_f32" && source == 2;
        if !raw && self.attribute_input(attribute)?.half {
            return Err(Refusal::Feature(
                "16-bit attributes interpolated as 32-bit floats",
            ));
        }
        let value = match (op.name, source) {
            ("v_interp_mov_f32", 2) => self.load_input(place.element, place.column),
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

    /// The output element export target `target` writes: the console packs
    /// color exports, so the n-th goes to the n-th render target the
    /// signature has.
    fn render_target(&self, target: u32) -> Option<u32> {
        let mut targets: Vec<(u32, u32)> = (0_u32..)
            .zip(&self.interface.outputs)
            .filter(|(_, output)| output.semantic == Semantic::Target)
            .map(|(element, output)| (output.index, element))
            .collect();
        targets.sort_unstable();
        targets
            .get(usize::try_from(target).ok()?)
            .map(|&(_, element)| element)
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
                let element = self.render_target(target).ok_or(Refusal::Feature(
                    "an export to a render target the signature lacks",
                ))?;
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
                    let value =
                        if self.interface.outputs[element as usize].component == Component::F32 {
                            self.colour_bits(value)
                        } else {
                            value
                        };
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

#[cfg(test)]
mod tests {
    use super::{EARLY_DEPTH_FLAG, Translator, ordered_section};
    use crate::container::{Container, Tag};
    use crate::isa::decode;
    use crate::native::{PixelInput, Program, Stage, StageIo, Usage};
    use crate::signature::{Signature, SignatureElement, Signatures};
    use crate::translate::cfg::blocks;
    use crate::translate::image::ORDER_BY_VIEWS;
    use crate::translate::io::PAIRED_OTHERWISE;
    use crate::translate::io::Place;
    use crate::translate::run::{
        DPP16, dpp16, ordered_words, pixel_program, sopp, target_zero, v, vop1, vop3,
    };
    use crate::translate::{Refusal, translate};

    /// The features part's flag of rasterizer ordered views.
    const ORDERED_VIEWS: u64 = 0x1000;

    /// The section runs from the write of the packer register to the
    /// message that ends it, the wait in it and a store past it not.
    #[test]
    fn finds_the_ordered_section() {
        let code: Vec<u8> = ordered_words(Some(true), true)
            .iter()
            .flat_map(|word| word.to_le_bytes())
            .collect();
        let instructions = decode(&code).unwrap();
        let section = ordered_section(&instructions, &blocks(&instructions));
        let offsets = |name: &str| -> Vec<u32> {
            instructions
                .iter()
                .filter(|instruction| instruction.name() == name)
                .map(|instruction| instruction.offset)
                .collect()
        };
        let stores = offsets("image_store");
        assert!(section.contains(&stores[0]));
        assert!(!section.contains(&stores[1]));
        assert!(offsets("s_sleep").iter().all(|at| section.contains(at)));
        assert!(offsets("s_bfe_u32").iter().all(|at| !section.contains(at)));
    }

    /// A section's views for writing are rasterizer ordered while ordering
    /// by views is on, as the program declares and the runtime's validator
    /// takes, and plain while it is off; the same accesses outside a section
    /// never are. A section whose collision wave ID is not taken apart is
    /// refused.
    #[test]
    fn orders_sections_by_rasterizer_ordered_views() {
        let features = |section| {
            let program = pixel_program(&ordered_words(section, true));
            let translation = translate(&program, &target_zero()).unwrap();
            if let Some(verdict) = ravana_d3d::validate_dxil(&translation.container) {
                assert_eq!(verdict, Ok(()));
            }
            let container = Container::parse(&translation.container).unwrap();
            let part = container.part(Tag::SFI0).unwrap();
            u64::from_le_bytes(part[..8].try_into().unwrap()) & ORDERED_VIEWS
        };
        let ordered = if ORDER_BY_VIEWS { ORDERED_VIEWS } else { 0 };
        assert_eq!(features(Some(true)), ordered);
        assert_eq!(features(None), 0);
        assert_eq!(
            translate(
                &pixel_program(&ordered_words(Some(false), false)),
                &target_zero()
            ),
            Err(Refusal::Feature(
                "primitive-ordered shading without a collision wave ID"
            ))
        );
    }

    /// A pixel program of `words` with `inputs`, `SPI_PS_INPUT_ADDR` value
    /// `address` and `DB_SHADER_CONTROL` value `control`.
    fn pixel(words: &[u32], inputs: Vec<PixelInput>, address: u32, control: u32) -> Program {
        Program {
            stage: Stage::Ps,
            wave64: false,
            vgprs: 8,
            sgprs: 8,
            lds_bytes: 0,
            layout: Vec::new(),
            bindings: Vec::new(),
            io: StageIo::Pixel {
                inputs,
                input_address: address,
                shader_control: control,
                patches: Vec::new(),
            },
            code: words.iter().flat_map(|word| word.to_le_bytes()).collect(),
        }
    }

    /// A program the console tests depth before asks the PC to, and the
    /// runtime's validator takes it.
    #[test]
    fn tests_depth_early() {
        let words = [0xF800_1890, 0, 0xBF81_0000];
        let early = pixel(&words, Vec::new(), 2, 0x1010);
        assert_eq!(Translator::new(&early).pixel_flags(), EARLY_DEPTH_FLAG);
        let late = pixel(&words, Vec::new(), 2, 0x10);
        assert_eq!(Translator::new(&late).pixel_flags(), 0);
        let translation = translate(&early, &Signatures::default()).unwrap();
        if let Some(verdict) = ravana_d3d::validate_dxil(&translation.container) {
            assert_eq!(verdict, Ok(()));
        }
    }

    /// A move from a lane of another quad reads it by a wave read, which
    /// takes helper lanes in, and the runtime's validator takes it.
    #[test]
    fn reads_lanes_of_other_quads() {
        let words = [
            vop1("v_mov_b32", 1, DPP16),
            dpp16(0, 0x111, true, false, [0xF, 0xF]),
            0xF800_1890,
            0,
            0xBF81_0000,
        ];
        let program = pixel(&words, Vec::new(), 2, 0);
        let translation = translate(&program, &Signatures::default()).unwrap();
        if let Some(verdict) = ravana_d3d::validate_dxil(&translation.container) {
            assert_eq!(verdict, Ok(()));
        }
    }

    /// A render target of the signature as the console writes it: a float
    /// at register `register`.
    fn target(register: u32) -> SignatureElement {
        SignatureElement {
            stream: 0,
            name: String::from("SV_Target"),
            index: register,
            system_value: 64,
            component: 3,
            register: Some(register),
            mask: 0xF,
            used: 0,
            precision: 0,
        }
    }

    /// Packed exports go to the render targets the signature has, in
    /// order, and the runtime's validator takes the result.
    #[test]
    fn unpacks_color_exports() {
        let words = [
            0xF800_000F,
            0x0302_0100,
            0xF800_181F,
            0x0302_0100,
            0xBF81_0000,
        ];
        let program = pixel(&words, Vec::new(), 2, 0);
        let signatures = Signatures {
            output: Signature {
                elements: vec![target(0), target(2)],
            },
            ..Signatures::default()
        };
        let translation = translate(&program, &signatures).unwrap();
        if let Some(verdict) = ravana_d3d::validate_dxil(&translation.container) {
            assert_eq!(verdict, Ok(()));
        }
        let lone = Signatures {
            output: Signature {
                elements: vec![target(2)],
            },
            ..Signatures::default()
        };
        assert_eq!(
            translate(&program, &lone),
            Err(Refusal::Feature(
                "an export to a render target the signature lacks"
            ))
        );
    }

    /// Two barycentrics of one perspective, which the PC cannot declare
    /// together, are refused.
    #[test]
    fn refuses_barycentrics_of_one_perspective() {
        let program = pixel(&[0xBF81_0000], Vec::new(), 0b110, 0);
        assert_eq!(
            translate(&program, &Signatures::default()),
            Err(Refusal::Feature(
                "two kinds of barycentrics of one perspective"
            ))
        );
        let both = pixel(&[0xF800_1890, 0, 0xBF81_0000], Vec::new(), 0b10_0010, 0);
        assert!(translate(&both, &Signatures::default()).is_ok());
    }

    /// A console 16-bit element named `name` at `register` with `mask`.
    fn half(name: &str, register: u32, mask: u8) -> SignatureElement {
        SignatureElement {
            stream: 0,
            name: String::from(name),
            index: register,
            system_value: 0,
            component: 6,
            register: Some(register),
            mask,
            used: mask,
            precision: 0,
        }
    }

    /// A packed input of `attribute` pairing `row` with `second_row`.
    fn packed(attribute: u8, row: u8, second_row: u8) -> PixelInput {
        PixelInput {
            usage: Usage::Generic,
            row,
            mask: 3,
            attribute,
            flat: false,
            half: true,
            packed: true,
            second_row,
        }
    }

    /// Signatures reading the console's 16-bit elements `inputs`.
    fn reading(inputs: Vec<SignatureElement>) -> Signatures {
        Signatures {
            input: Signature { elements: inputs },
            output: Signature {
                elements: vec![target(0)],
            },
            primitive: Signature::default(),
        }
    }

    /// The places of `dwords` of attributes as `inputs` and `signatures`
    /// give them.
    fn places_of(
        inputs: Vec<PixelInput>,
        signatures: &Signatures,
        dwords: &[(u8, u8)],
    ) -> Vec<Result<Place, Refusal>> {
        let program = pixel(&[], inputs, 2, 0);
        let mut translator = Translator::new(&program);
        translator.pixel_interface(signatures, 2).unwrap();
        dwords
            .iter()
            .map(|&(attribute, dword)| translator.attribute_place(attribute, dword))
            .collect()
    }

    /// A packed pair's second register starts after the dwords of its
    /// first: dword 1 after a first register of two 16-bit values, dword 2
    /// after one of three or four; the second register takes the dwords of
    /// four its first leaves.
    #[test]
    fn places_packed_attributes() {
        let signatures = reading(vec![
            half("TEXCOORD", 0, 0b0011),
            half("TEXCOORD", 1, 0b1111),
            half("TEXCOORD", 2, 0b0111),
            half("TEXCOORD", 3, 0b0111),
        ]);
        let place = |element, column| Ok(Place { element, column });
        let dwords = [(0, 0), (0, 1), (0, 2), (0, 3), (1, 1), (1, 2), (1, 3)];
        assert_eq!(
            places_of(vec![packed(0, 0, 1), packed(1, 2, 3)], &signatures, &dwords),
            [
                place(0, 0),
                place(1, 0),
                place(1, 1),
                place(1, 2),
                place(2, 1),
                place(3, 0),
                place(3, 1)
            ]
        );
    }

    /// A packed attribute whose stage data names no second register reads
    /// the one the registers' pairing gives it, past a row of two elements;
    /// a register left alone has no dwords past its own, and a second
    /// register the pairing does not give is refused.
    #[test]
    fn pairs_registers_the_stage_data_leaves_out() {
        let mut shared = half("TEXCOORD", 0, 0b1100);
        shared.index = 8;
        let signatures = reading(vec![
            half("TEXCOORD", 0, 0b0011),
            shared,
            half("TEXCOORD", 1, 0b1111),
            half("TEXCOORD", 2, 0b0111),
        ]);
        let place = |element, column| Ok(Place { element, column });
        let unlisted = Err(Refusal::Feature("an attribute the signature does not list"));
        let dwords = [(0, 1), (0, 2), (0, 3), (1, 1), (1, 2)];
        assert_eq!(
            places_of(vec![packed(0, 0, 0), packed(1, 2, 2)], &signatures, &dwords),
            [place(1, 0), place(2, 0), place(2, 1), place(3, 1), unlisted]
        );
        let program = pixel(&[], vec![packed(0, 0, 2)], 2, 0);
        assert_eq!(
            Translator::new(&program).pixel_interface(&signatures, 2),
            Err(PAIRED_OTHERWISE)
        );
    }

    /// The interpolation of a packed attribute's dword past its first
    /// register reads the second register the pairing gives, and the
    /// runtime's validator takes the program.
    #[test]
    fn interpolates_the_partner_register() {
        let slot = 0x100 | 2 << 6;
        let mut words = vop3("v_interp_p1ll_f16", 2, [slot, v(0), 0], 0).to_vec();
        words.extend(vop3("v_interp_p2_f16", 3, [slot, v(1), v(2)], 0));
        words.extend([0xF800_180F, 0x0303_0302, sopp("s_endpgm", 0)]);
        let mut shared = half("TEXCOORD", 0, 0b1100);
        shared.index = 8;
        let signatures = reading(vec![
            half("TEXCOORD", 0, 0b0011),
            shared,
            half("TEXCOORD", 1, 0b1111),
        ]);
        let program = pixel(&words, vec![packed(0, 0, 0)], 2, 0);
        let translation = translate(&program, &signatures).unwrap();
        if let Some(verdict) = ravana_d3d::validate_dxil(&translation.container) {
            assert_eq!(verdict, Ok(()));
        }
    }
}
