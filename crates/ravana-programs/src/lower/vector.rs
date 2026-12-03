//! The vector ALU: what an operation gives each lane, written to the lanes
//! its guard holds in. An operation the 16-bit and packed table takes reads
//! halves; one the float table takes reads floats; any other reads
//! integers, the byte or word SDWA selects when it selects one. A result goes where SDWA's destination selection puts it, and a
//! carry out is the lane's bit of the carry mask. A move restoring a
//! scalar saved in a lane gives that scalar, and the relative moves pick
//! their registers by M0.

use super::attempt::{Attempt, Form, UNDEFINED};
use super::flow::MASK_AS_DATA;
use super::scalar::{Made, field};
use crate::dxil::{self, Binary, Predicate};
use crate::front::ir::{Op, Value};
use crate::isa::effects::Register;
use crate::isa::fields::{Field, M0, Modifiers, Sdwa};
use crate::trace::Origin;

/// Why an absolute value or negation of a source read as an integer is
/// refused.
pub(super) const INTEGER_MODIFIERS: &str = "integer operand modifiers";

/// Why an integer result with clamp or an output modifier is refused.
pub(super) const INTEGER_RESULT: &str = "integer result modifiers";

/// The SDWA destination fill that gives the bits above the field its
/// sign.
const SIGN_FILL: u8 = 1;

/// The SDWA destination fill that keeps the register's other bits.
pub(super) const KEEP_FILL: u8 = 2;

/// What an integer operation gives a lane.
#[derive(Debug)]
pub(super) struct Produced {
    /// The destination's dwords, low first.
    pub(super) dwords: Vec<dxil::Value>,
    /// The carry or borrow out, as a bit.
    pub(super) carry: Option<dxil::Value>,
}

impl Produced {
    /// A result of one dword.
    pub(super) fn one(dword: dxil::Value) -> Self {
        Self {
            dwords: vec![dword],
            carry: None,
        }
    }

    /// A result of two dwords, low first.
    pub(super) fn two([low, high]: [dxil::Value; 2]) -> Self {
        Self {
            dwords: vec![low, high],
            carry: None,
        }
    }

    /// The same with the carry out `carry`.
    pub(super) fn with(self, carry: dxil::Value) -> Self {
        Self {
            carry: Some(carry),
            ..self
        }
    }
}

impl Attempt<'_> {
    /// Lowers the vector ALU instruction `op`: a move restoring a scalar
    /// saved in a lane gives it; a DPP shuffle reads source 0 from another
    /// lane; a cross-lane
    /// operation reads or writes other lanes; a compare makes the lane's
    /// bit of its mask; the relative moves and the swap move
    /// registers; any other operation is the 16-bit and packed table's, the
    /// float table's or the integer table's, its result written under the
    /// guard.
    ///
    /// # Errors
    ///
    /// Returns why its results are missing: a source or the guard that is
    /// missing, modifiers an operation cannot take, or an operation the
    /// lowering does not take, by its name.
    pub(super) fn vector(&mut self, op: &Op) -> Result<(), &'static str> {
        if let Some(&origin) = self.trace.restored.get(&self.site) {
            self.restore(op, origin);
            return Ok(());
        }
        let name = op.machine.name();
        let modifiers = op.fields.modifiers;
        if let Some(dpp) = modifiers.dpp {
            return self.shuffled(op, dpp);
        }
        if name.starts_with("v_interp_") {
            return self.interpolate(op);
        }
        if let Some(done) = self.cross_lane(op, name) {
            return done;
        }
        if let Some(done) = self.compare_lanes(op, name) {
            return done;
        }
        match name {
            "v_movrels_b32" | "v_movreld_b32" | "v_movrelsd_b32" => return self.relative(op, name),
            "v_swap_b32" => return self.swap(op),
            _ => {}
        }
        if let Some(done) = self.narrow(op, name) {
            return done;
        }
        let produced = match self.float(op, name) {
            Some(made) => made?,
            None if modifiers.clamp || modifiers.omod != 0 => return Err(INTEGER_RESULT),
            None => self.integer(op, name)?,
        };
        let guard = self.guard()?;
        self.produce(op, produced, guard)
    }

    /// Writes the scalar the restored lane's move `op` takes back: the
    /// constant, a lane mask's dword as the number its ballot gives, or the
    /// form of the value, a bit widened.
    fn restore(&mut self, op: &Op, origin: Origin) {
        let form = match origin {
            Origin::Constant(constant) => Form::Number(self.int(constant)),
            Origin::Value(value) if self.followed_mask(value) => match self.ballot_of(value) {
                Ok(number) => Form::Number(number),
                Err(reason) => Form::Missing(reason),
            },
            Origin::Value(value) => match self.form(value) {
                Some(Form::Bit(bit)) => Form::Number(self.widen(bit)),
                Some(form) => form,
                None => Form::Missing(UNDEFINED),
            },
        };
        for &(_, value) in &op.writes {
            self.set(value, form);
        }
    }

    /// Writes what `produced` gives under `guard`: the destination's
    /// dwords, each placed as SDWA says; and the carry as the lane's bit
    /// of the carry mask, whose dwords are missing as numbers.
    ///
    /// # Errors
    ///
    /// Refuses a destination other than VGPRs, by the instruction's name.
    pub(super) fn produce(
        &mut self,
        op: &Op,
        produced: Produced,
        guard: Option<dxil::Value>,
    ) -> Result<(), &'static str> {
        let Some(Field::Vector { register, .. }) = op.fields.destination else {
            return Err(op.machine.name());
        };
        let sdwa = op.fields.modifiers.sdwa;
        for (register, made) in (u16::from(register)..).zip(produced.dwords) {
            let register = Register::vector(register);
            let made = match sdwa {
                Some(sdwa) => self.placed(op, register, made, sdwa),
                None => made,
            };
            self.write_vgpr(op, register, made, guard);
        }
        let Some(Field::Scalar { code, dwords }) = op.fields.carry else {
            return Ok(());
        };
        let first = u16::from(code);
        let mask = first..first + u16::from(dwords);
        for &(register, value) in &op.writes {
            if !mask.contains(&register.0) {
                continue;
            }
            self.set(value, Form::Missing(MASK_AS_DATA));
            if let Some(carry) = produced.carry.filter(|_| register.0 == first) {
                self.lane_bits.insert(value, carry);
            }
        }
        Ok(())
    }

    /// The dword source `index` of `op` gives as an integer: the byte or
    /// word SDWA selects, extended by its sign when SDWA says so.
    ///
    /// # Errors
    ///
    /// Refuses an absolute value or negation of the source, and returns
    /// why it is missing.
    pub(super) fn integer_source(&mut self, op: &Op, index: usize) -> Made {
        as_integer(op.fields.modifiers, index)?;
        self.selected_source(op, index)
    }

    /// The dword source `index` of `op` gives, or the byte or word SDWA
    /// selects of it, extended by its sign when SDWA says so.
    ///
    /// # Errors
    ///
    /// Returns why the source is missing.
    pub(super) fn selected_source(&mut self, op: &Op, index: usize) -> Made {
        let modifiers = op.fields.modifiers;
        let dword = self.dword(op, field(op, index)?, 0)?;
        let Some(sdwa) = modifiers.sdwa else {
            return Ok(dword);
        };
        let select = match index {
            0 => sdwa.src0_sel,
            1 => sdwa.src1_sel,
            _ => return Ok(dword),
        };
        let signed = sdwa.sext & (1 << index) != 0;
        Ok(self.selected(dword, select, signed))
    }

    /// The two dwords source `index` of `op` gives read as a 64-bit
    /// integer, a literal's sign above it when `signed`.
    ///
    /// # Errors
    ///
    /// As [`Attempt::integer_source`].
    pub(super) fn integer_pair(
        &mut self,
        op: &Op,
        index: usize,
        signed: bool,
    ) -> Result<[dxil::Value; 2], &'static str> {
        as_integer(op.fields.modifiers, index)?;
        self.pair(op, field(op, index)?, signed)
    }

    /// The byte or word of `x` the SDWA selection `select` names, extended
    /// by its sign when `signed`; the whole dword for any other selection.
    fn selected(&mut self, x: dxil::Value, select: u8, signed: bool) -> dxil::Value {
        let Some((at, width)) = part(select) else {
            return x;
        };
        if signed {
            let up = self.int(32 - width - at);
            let top = self.binary(Binary::Shl, x, up);
            let down = self.int(32 - width);
            return self.binary(Binary::AShr, top, down);
        }
        let place = self.int(at);
        let shifted = self.binary(Binary::LShr, x, place);
        self.masked(shifted, (1 << width) - 1)
    }

    /// `made` where the SDWA destination selection `sdwa` puts it in
    /// `register`: its low byte or word at the selected field, the other
    /// bits zero, or the bits above the field its sign and those below
    /// zero, or the register's old bits, as the fill says; the whole dword
    /// as it is.
    fn placed(
        &mut self,
        op: &Op,
        register: Register,
        made: dxil::Value,
        sdwa: Sdwa,
    ) -> dxil::Value {
        let Some((at, width)) = part(sdwa.dst_sel) else {
            return made;
        };
        if sdwa.dst_unused == SIGN_FILL {
            let up = self.int(32 - width);
            let top = self.binary(Binary::Shl, made, up);
            let down = self.int(32 - width - at);
            return self.binary(Binary::AShr, top, down);
        }
        let ones = (1 << width) - 1;
        let field = self.masked(made, ones);
        let place = self.int(at);
        let placed = self.binary(Binary::Shl, field, place);
        if sdwa.dst_unused != KEEP_FILL {
            return placed;
        }
        let old = self.kept(op, register);
        let rest = self.masked(old, !(ones << at));
        self.binary(Binary::Or, rest, placed)
    }

    /// A relative move: source 0, or for `v_movrels_b32` and
    /// `v_movrelsd_b32` the VGPR M0 picks among those from source 0 on;
    /// written to the destination, or for `v_movreld_b32` and
    /// `v_movrelsd_b32` to the VGPR M0 picks among those from the
    /// destination on, the others keeping their values; under the guard.
    ///
    /// # Errors
    ///
    /// Refuses any modifier and an indexed source that is not a VGPR, and
    /// returns why M0, a source or the guard is missing.
    fn relative(&mut self, op: &Op, name: &'static str) -> Result<(), &'static str> {
        let (Some(source), Some(Field::Vector { register: to, .. })) =
            (op.fields.sources[0], op.fields.destination)
        else {
            return Err(name);
        };
        if op.fields.has_modifiers() {
            return Err(name);
        }
        let index = self.dword(
            op,
            Field::Scalar {
                code: M0,
                dwords: 1,
            },
            0,
        )?;
        let value = match source {
            _ if name == "v_movreld_b32" => self.dword(op, source, 0)?,
            Field::Vector { register: from, .. } => self.picked(op, from, index)?,
            _ => return Err(name),
        };
        let guard = self.guard()?;
        let base = Register::vector(u16::from(to));
        if name == "v_movrels_b32" {
            self.write_vgpr(op, base, value, guard);
            return Ok(());
        }
        let targets: Vec<Register> = op
            .writes
            .iter()
            .map(|&(register, _)| register)
            .filter(|&register| register >= base)
            .collect();
        for register in targets {
            let at = self.int(u32::from(register.0 - base.0));
            let hit = self.compare(Predicate::Eq, index, at);
            let old = self.kept(op, register);
            let made = self.select(hit, value, old);
            self.write_vgpr(op, register, made, guard);
        }
        Ok(())
    }

    /// The VGPR `index` registers past VGPR `base`, among those `op` reads
    /// from `base` on; 0 where `index` picks none.
    ///
    /// # Errors
    ///
    /// Returns why one of those registers is missing.
    fn picked(&mut self, op: &Op, base: u8, index: dxil::Value) -> Made {
        let first = Register::vector(u16::from(base));
        let mut held: Vec<(Register, Value)> = op
            .reads
            .iter()
            .copied()
            .filter(|&(register, _)| register >= first)
            .collect();
        held.sort_unstable_by_key(|&(register, _)| register);
        let mut picked = self.int(0);
        for (register, value) in held.into_iter().rev() {
            let number = self.number(value)?;
            let at = self.int(u32::from(register.0 - first.0));
            let hit = self.compare(Predicate::Eq, index, at);
            picked = self.select(hit, number, picked);
        }
        Ok(picked)
    }

    /// `v_swap_b32`: the destination takes source 0's value and source 0
    /// the destination's, under the guard.
    ///
    /// # Errors
    ///
    /// Refuses any modifier and operands other than VGPRs, and returns why
    /// either value or the guard is missing.
    fn swap(&mut self, op: &Op) -> Result<(), &'static str> {
        let name = op.machine.name();
        let (
            Some(destination @ Field::Vector { register: to, .. }),
            Some(source @ Field::Vector { register: from, .. }),
        ) = (op.fields.destination, op.fields.sources[0])
        else {
            return Err(name);
        };
        if op.fields.has_modifiers() {
            return Err(name);
        }
        let held = self.dword(op, destination, 0)?;
        let given = self.dword(op, source, 0)?;
        let guard = self.guard()?;
        self.write_vgpr(op, Register::vector(u16::from(from)), held, guard);
        self.write_vgpr(op, Register::vector(u16::from(to)), given, guard);
        Ok(())
    }
}

/// Refuses an absolute value or negation of source `index` in
/// `modifiers`.
pub(super) fn as_integer(modifiers: Modifiers, index: usize) -> Result<(), &'static str> {
    if (modifiers.abs | modifiers.neg) & (1 << index) == 0 {
        Ok(())
    } else {
        Err(INTEGER_MODIFIERS)
    }
}

/// The part of a dword the SDWA selection `select` names: the bit it
/// starts at and its width, a byte for 0 to 3 and a word for 4 and 5;
/// none for the whole dword.
fn part(select: u8) -> Option<(u32, u32)> {
    match select {
        0..=3 => Some((8 * u32::from(select), 8)),
        4 | 5 => Some((16 * u32::from(select - 4), 16)),
        _ => None,
    }
}
