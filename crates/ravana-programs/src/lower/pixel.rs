//! Pixel programs: the position input, and the interpolation instructions.
//! A second half the hardware interpolates with loaded barycentrics loads
//! its input with that kind's mode; a first half on its own gives 0, as the
//! second computes the whole; the provoking vertex's value loads its input
//! flat. An input takes one mode.

use super::attempt::{Attempt, Form};
use crate::dxil::signature::{Element, Interpolation as Mode, Semantic};
use crate::dxil::{self};
use crate::emit::program::settle_packed_inputs;
use crate::front::ir::Op;
use crate::isa::effects::Register;
use crate::isa::fields::Field;
use crate::stage_io::{Attribute, Barycentric, Interpolation};

/// Why a pixel system input the signature lacks is missing.
const PIXEL_SYSTEM: &str = "a pixel system input the signature lacks";

/// Why a lone first half other than a 32-bit or packed one is refused.
const FIRST_HALF: &str = "the first half of an interpolation";

/// Why a vertex's value other than the provoking one's is refused.
const NON_PROVOKING: &str = "a non-provoking vertex value";

/// Why a half the program weighs itself is refused.
const WEIGHTED: &str = "weighted interpolation";

/// Why the pull model's barycentrics are refused.
const PULL: &str = "pull-model barycentrics";

/// Why an input no element holds is refused.
const INPUT_LACKS: &str = "an input the signature lacks";

/// Why an input interpolated in two modes is refused.
const TWO_WAYS: &str = "one input interpolated two ways";

/// Why a 16-bit interpolation is refused.
const HALVES: &str = "a 16-bit interpolation";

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
const fn mode(kind: Barycentric) -> Option<Mode> {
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

    /// Lowers the interpolation instruction `op`: its record's value,
    /// written to its destination without a guard.
    ///
    /// # Errors
    ///
    /// Refuses a first half no second takes, a value of a vertex other
    /// than the provoking one, halves the program weighs, the pull model,
    /// 16-bit forms and inputs, an input no element holds or one
    /// interpolated two ways.
    pub(super) fn interpolate(&mut self, op: &Op) -> Result<(), &'static str> {
        let name = op.machine.name();
        if name.contains("f16") {
            return Err(HALVES);
        }
        let Some(Field::Vector { register, .. }) = op.fields.destination else {
            return Err(name);
        };
        let record = self.io.interpolations.get(&self.site).cloned();
        let value = match record {
            None if name == "v_interp_p1_f32" => self.int(0),
            None => return Err(FIRST_HALF),
            Some(Interpolation::Interpolated {
                attribute, kind, ..
            }) => self.moded_input(attribute, mode(kind).ok_or(PULL)?)?,
            Some(Interpolation::Vertex {
                attribute,
                vertex: 2,
            }) => self.moded_input(attribute, Mode::Constant)?,
            Some(Interpolation::Vertex { .. }) => return Err(NON_PROVOKING),
            Some(Interpolation::Weighted { .. }) => return Err(WEIGHTED),
        };
        self.write_vgpr(op, Register::vector(u16::from(register)), value, None);
        Ok(())
    }

    /// The channel of the input element `attribute` names, loaded in the
    /// entry block in `mode`, which the element takes.
    ///
    /// # Errors
    ///
    /// Refuses a high half, an input no element holds, one the console
    /// holds in 16 bits, and one already loaded in another mode.
    fn moded_input(
        &mut self,
        attribute: Attribute,
        mode: Mode,
    ) -> Result<dxil::Value, &'static str> {
        if attribute.high {
            return Err(HALVES);
        }
        let (id, row, column) =
            super::stage::covering(&self.out.inputs, attribute.row, attribute.channel)
                .ok_or(INPUT_LACKS)?;
        if self.input_halves.get(id).copied().unwrap_or(false) {
            return Err(HALVES);
        }
        match self.input_modes.get(id).copied().flatten() {
            Some(given) if given != mode => return Err(TWO_WAYS),
            _ => {}
        }
        if let Some(slot) = self.input_modes.get_mut(id) {
            *slot = Some(mode);
        }
        if let Some(element) = self.out.inputs.get_mut(id) {
            element.interpolation = mode;
        }
        Ok(self.load_input(id, row, column))
    }
}
