//! Pixel programs: the position input, and the interpolation instructions.
//! A second half the hardware interpolates with loaded barycentrics loads
//! its input with that kind's mode; a first half on its own gives 0, as the
//! second computes the whole; the provoking vertex's value loads its input
//! flat. An input takes one mode. A 16-bit input's halves come from the
//! rows and columns its parameter's layout gives, and a 16-bit second half
//! narrows the value it loads into the half its destination selection
//! names.

use super::attempt::{Attempt, Form};
use super::half::{HIGH_RESULT, LOW};
use super::stage::covering;
use crate::dxil::signature::{Component, Element, Interpolation as Mode, Semantic};
use crate::dxil::{self, Binary, Cast, Predicate};
use crate::emit::program::settle_packed_inputs;
use crate::front::ir::Op;
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::Field;
use crate::stage_io::{Barycentric, Interpolation};

/// Why a pixel system input the signature lacks is missing.
const PIXEL_SYSTEM: &str = "a pixel system input the signature lacks";

/// Why a lone first half other than a 32-bit or packed one is refused.
pub(super) const FIRST_HALF: &str = "the first half of an interpolation";

/// Why a vertex's value other than the provoking one's is refused.
const NON_PROVOKING: &str = "a non-provoking vertex value";

/// Why a half the program weighs itself of a 16-bit input is refused.
const WEIGHTED: &str = "weighted interpolation";

/// Why the pull model's barycentrics are refused.
pub(super) const PULL: &str = "pull-model barycentrics";

/// Why an input no element holds is refused.
pub(super) const INPUT_LACKS: &str = "an input the signature lacks";

/// Why a 16-bit form or a high half of a 32-bit input is refused.
const NARROW_READ: &str = "a 16-bit read of a 32-bit input";

/// Why a 32-bit form other than a provoking vertex's value of a 16-bit
/// input is refused.
const WIDE_READ: &str = "32-bit interpolation of a 16-bit input";

/// Why a 16-bit input's half no element holds is refused.
const NO_HALF: &str = "a packed input half no element holds";

/// Why an input the console holds in 16 bits that its stage data gives
/// 32 bits is refused.
const UNMARKED: &str = "a 16-bit input the stage data does not mark";

/// Why interpolation operands' absolute values and negations are refused.
const MODIFIERS: &str = "interpolation operand modifiers";

/// The first halves of an interpolation, which give 0 on their own.
const FIRST_HALVES: [&str; 2] = ["v_interp_p1_f32", "v_interp_p1ll_f16"];

/// Why a row of inputs whose elements the host cannot interpolate alike
/// is refused.
const MIXED_ROW: &str = "inputs of one row interpolated two ways";

/// Why `inputs` cannot be declared as they are packed: once the unread
/// ones take the modes of the read ones on their rows, as the program
/// settles them, a row holding two elements interpolated in two modes,
/// which the validator refuses. None where every row agrees.
pub(super) fn mixed_rows(inputs: &[Element]) -> Option<&'static str> {
    let mut settled = inputs.to_vec();
    settle_packed_inputs(&mut settled);
    let rows = |element: &Element| {
        element
            .start
            .map_or(0..0, |(first, _)| first..first + element.rows)
    };
    for element in &settled {
        for row in rows(element) {
            let differs = settled
                .iter()
                .filter(|other| rows(other).contains(&row))
                .any(|other| other.interpolation != element.interpolation);
            if differs {
                return Some(MIXED_ROW);
            }
        }
    }
    None
}

/// The interpolation mode of barycentrics of `kind`; none for the pull
/// model's.
pub(super) const fn mode(kind: Barycentric) -> Option<Mode> {
    Some(match kind {
        Barycentric::PerspectiveCenter => Mode::Linear,
        Barycentric::PerspectiveCentroid => Mode::LinearCentroid,
        Barycentric::PerspectiveSample => Mode::LinearSample,
        Barycentric::LinearCenter => Mode::NoPerspective,
        Barycentric::LinearCentroid => Mode::NoPerspectiveCentroid,
        Barycentric::LinearSample => Mode::NoPerspectiveSample,
        Barycentric::PerspectivePull => return None,
    })
}

impl Attempt<'_> {
    /// Channel `channel` of the pixel's position, loaded in the entry
    /// block; its element given the next free row where it has none;
    /// missing where the signature lacks it.
    pub(super) fn position_input(&mut self, channel: u8) -> Form {
        let Some(id) = self
            .out
            .inputs
            .iter()
            .position(|element| element.semantic == Semantic::Position)
        else {
            return Form::Missing(PIXEL_SYSTEM);
        };
        self.give_row(id);
        Form::Number(self.load_input(id, 0, channel))
    }

    /// Whether the pixel's primitive faces the viewer, 1 where it does and
    /// 0 where not, loaded in the entry block as the console's code tests
    /// it, against 0; its element given the next free row where it has
    /// none; missing where the signature lacks it.
    pub(super) fn front_face_input(&mut self) -> Form {
        let Some(id) = self
            .out
            .inputs
            .iter()
            .position(|element| element.semantic == Semantic::IsFrontFace)
        else {
            return Form::Missing(PIXEL_SYSTEM);
        };
        self.give_row(id);
        let loaded = self.load_input(id, 0, 0);
        let entry = self.out.entry;
        let zero = self.int(0);
        let faces = self.out.module.compare(entry, Predicate::Ne, loaded, zero);
        let int = self.out.types.int;
        Form::Number(self.out.module.cast(entry, Cast::ZExt, faces, int))
    }

    /// Lowers the interpolation instruction `op`: its record's value,
    /// written to its destination without a guard; a first half with no
    /// record gives 0.
    ///
    /// # Errors
    ///
    /// Refuses a first half no second takes, operand modifiers, a value of
    /// a vertex other than the provoking one, halves the program weighs,
    /// the pull model, 16-bit reads of 32-bit inputs, what a 16-bit input
    /// refuses, an input no element holds or one interpolated two ways.
    pub(super) fn interpolate(&mut self, op: &Op) -> Result<(), &'static str> {
        let name = op.machine.name();
        let Some(Field::Vector { register, .. }) = op.fields.destination else {
            return Err(name);
        };
        let destination = Register::vector(u16::from(register));
        let Some(record) = self.io.interpolations.get(&self.site).cloned() else {
            if !FIRST_HALVES.contains(&name) {
                return Err(FIRST_HALF);
            }
            let zero = self.int(0);
            self.write_vgpr(op, destination, zero, None);
            return Ok(());
        };
        let modifiers = op.fields.modifiers;
        if modifiers.abs != 0 || modifiers.neg != 0 {
            return Err(MODIFIERS);
        }
        let (Interpolation::Interpolated { attribute, .. }
        | Interpolation::Vertex { attribute, .. }
        | Interpolation::Weighted { attribute }) = record;
        if self.half_rows.holds(attribute.row) {
            return self.interpolate_half(op, name, &record, destination);
        }
        if name.contains("f16") || attribute.high {
            return Err(NARROW_READ);
        }
        let source = (attribute.row, attribute.channel);
        let per_vertex = self.per_vertex.contains(&attribute.row);
        let value = match record {
            Interpolation::Interpolated { kind, .. } if per_vertex => {
                let weights = [self.barycentric(kind, 0)?, self.barycentric(kind, 1)?];
                let made = self.weighed(source, None, weights.map(Some))?;
                self.bits_of(made)
            }
            Interpolation::Interpolated { kind, .. } => {
                self.moded_input(attribute.row, attribute.channel, mode(kind).ok_or(PULL)?)?
            }
            Interpolation::Vertex { vertex: 2, .. } => {
                self.moded_input(attribute.row, attribute.channel, Mode::Constant)?
            }
            Interpolation::Vertex { vertex, .. } if per_vertex => {
                let step = self.vertex_step(attribute.row, attribute.channel, vertex + 1)?;
                self.bits_of(step)
            }
            Interpolation::Vertex { .. } => return Err(NON_PROVOKING),
            Interpolation::Weighted { .. } => {
                let short = op.machine.encoding == Encoding::Vintrp;
                let weight = self.interpolation_source(op, usize::from(!short))?;
                let made = if FIRST_HALVES.contains(&name) {
                    self.weighed(source, None, [Some(weight), None])?
                } else {
                    let accumulator = if short {
                        let old = self.kept(op, destination);
                        self.float_of(old)
                    } else {
                        self.interpolation_source(op, 2)?
                    };
                    self.weighed(source, Some(accumulator), [None, Some(weight)])?
                };
                self.bits_of(made)
            }
        };
        self.write_vgpr(op, destination, value, None);
        Ok(())
    }

    /// The float source `index` of the interpolation `op` holds: its weight
    /// at the first source after the attribute, or a long form's
    /// accumulator at source 2.
    ///
    /// # Errors
    ///
    /// Returns why the source is missing.
    fn interpolation_source(&mut self, op: &Op, index: usize) -> Result<dxil::Value, &'static str> {
        let field = op
            .fields
            .sources
            .get(index)
            .copied()
            .flatten()
            .ok_or(op.machine.name())?;
        let bits = self.dword(op, field, 0)?;
        Ok(self.float_of(bits))
    }

    /// Lowers the interpolation `op`, `name`, of `record`, reading a 16-bit
    /// input, into `destination`: half `2 × channel + high` of the
    /// input's parameter comes from the row and column its layout gives. A
    /// first half writes that half's value as a float; a second half writes
    /// it scaled and clamped as it says and narrowed to the half its
    /// destination selection names, keeping the other; the provoking
    /// vertex's value in the 32-bit form packs both halves of the channel,
    /// 0 for a half no element holds.
    ///
    /// # Errors
    ///
    /// Refuses other 32-bit forms, a value of a vertex other than the
    /// provoking one, halves the program weighs, the pull model, an
    /// interpolated half no element holds, and an input loaded in another
    /// mode.
    fn interpolate_half(
        &mut self,
        op: &Op,
        name: &str,
        record: &Interpolation,
        destination: Register,
    ) -> Result<(), &'static str> {
        let value = match *record {
            Interpolation::Interpolated {
                attribute, kind, ..
            } => {
                let mode = mode(kind).ok_or(PULL)?;
                let half = 2 * attribute.channel + u8::from(attribute.high);
                let (row, column) = self
                    .half_rows
                    .source(attribute.row, half)
                    .filter(|&(row, column)| covering(&self.out.inputs, row, column).is_some())
                    .ok_or(NO_HALF)?;
                match name {
                    "v_interp_p1ll_f16" => self.load_moded(row, column, mode)?,
                    "v_interp_p2_f16" => {
                        let bits = self.load_moded(row, column, mode)?;
                        let value = self.float_of(bits);
                        let narrowed = self.half_result(op, value);
                        let old = self.kept(op, destination);
                        let high = op.fields.modifiers.opsel & HIGH_RESULT != 0;
                        self.half_placed(old, narrowed, high)
                    }
                    _ => return Err(WIDE_READ),
                }
            }
            Interpolation::Vertex {
                attribute,
                vertex: 2,
            } if name == "v_interp_mov_f32" => {
                let low = self.flat_half(attribute.row, 2 * attribute.channel)?;
                let high = self.flat_half(attribute.row, 2 * attribute.channel + 1)?;
                let low = self.masked(low, LOW);
                let sixteen = self.int(16);
                let raised = self.binary(Binary::Shl, high, sixteen);
                self.binary(Binary::Or, low, raised)
            }
            Interpolation::Vertex { vertex: 2, .. } => return Err(WIDE_READ),
            Interpolation::Vertex { .. } => return Err(NON_PROVOKING),
            Interpolation::Weighted { .. } => return Err(WEIGHTED),
        };
        self.write_vgpr(op, destination, value, None);
        Ok(())
    }

    /// Half `half` of the parameter 16-bit row `row` leads at the provoking
    /// vertex, in a dword's low half: its float element's value narrowed,
    /// or its integer element's low half; 0 where no element holds it.
    ///
    /// # Errors
    ///
    /// Refuses an input already loaded in another mode.
    fn flat_half(&mut self, row: u8, half: u8) -> Result<dxil::Value, &'static str> {
        let held = self.half_rows.source(row, half).and_then(|(row, column)| {
            covering(&self.out.inputs, row, column).map(|(id, _, _)| (id, row, column))
        });
        let Some((id, row, column)) = held else {
            return Ok(self.int(0));
        };
        let bits = self.load_moded(row, column, Mode::Constant)?;
        let float = self
            .out
            .inputs
            .get(id)
            .is_some_and(|element| element.component == Component::F32);
        Ok(if float {
            let value = self.float_of(bits);
            self.rounded_half(value)
        } else {
            self.masked(bits, LOW)
        })
    }

    /// Channel `channel` of the 32-bit input at row `row`, loaded in the
    /// entry block in `mode`, which its element takes.
    ///
    /// # Errors
    ///
    /// Refuses an input no element holds, one the console holds in 16
    /// bits, and one already loaded in another mode.
    fn moded_input(
        &mut self,
        row: u8,
        channel: u8,
        mode: Mode,
    ) -> Result<dxil::Value, &'static str> {
        let (id, _, _) = covering(&self.out.inputs, row, channel).ok_or(INPUT_LACKS)?;
        if self.input_halves.get(id).copied().unwrap_or(false) {
            return Err(UNMARKED);
        }
        self.load_moded(row, channel, mode)
    }

    /// Channel `channel` of the input at row `row`, loaded in the entry
    /// block in `mode`, which its element takes.
    ///
    /// # Errors
    ///
    /// Refuses an input no element holds and one already loaded in another
    /// mode.
    fn load_moded(
        &mut self,
        row: u8,
        channel: u8,
        mode: Mode,
    ) -> Result<dxil::Value, &'static str> {
        let (id, row, column) = covering(&self.out.inputs, row, channel).ok_or(INPUT_LACKS)?;
        self.take_mode(id, mode)?;
        Ok(self.load_input(id, row, column))
    }
}
