//! Which dwords a store writes are the program's own float work, for the
//! guard against NaNs and infinities the switches keep (the console has
//! none): a dword is float-made when every definition reaching it, through
//! joins, moves and choices, is the result of an operation giving a 32-bit
//! float, or a constant that is a number, and one at least such a result;
//! a dword of a 16-bit store holds float halves when every one gives two
//! float halves, or is a constant whose halves are numbers, and one at
//! least gives them. Integer work, loads, inputs and constants that read as
//! a NaN or an infinity make neither, so the words a program packs or moves
//! as integers, its markers among them, are stored as they are, and so are
//! constants alone. A write a lane may skip, or one writing part of its
//! register, leaves the register's old word where it does not write, which
//! must be made so too. A dword the lowering made as a float value's bits
//! is scrubbed as well, unless a lane keeps an old word it did not make as
//! a float. Where the program reports its events, the same floats of each
//! store and colour export are counted: the lanes holding a NaN or an
//! infinity, a bright value, and one at the top of 16-bit floats.

use super::attempt::{Attempt, Form};
use super::operand::inline;
use crate::dxil::{self, Binary, Predicate};
use crate::emit::binding::{AT_TOP, BRIGHT, BRIGHT_FLOOR, HALF_TOP, NOT_FINITE};
use crate::front::ir::{Def, Op, Site, Value};
use crate::hash::FastSet;
use crate::isa::effects::Register;
use crate::isa::fields::{Field, NULL};
use crate::isa::{Encoding, Ty};

/// The exponent bits of a 32-bit float, all set in a NaN or an infinity.
const EXPONENT: u32 = 0x7F80_0000;

/// The bits of a 32-bit float but its sign.
const MAGNITUDE: u32 = 0x7FFF_FFFF;

/// The exponent bits of a 16-bit float, all set in a NaN or an infinity.
const HALF_EXPONENT: u32 = 0x7C00;

/// What a stored dword must be made of to be scrubbed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Made {
    /// A 32-bit float.
    Float,
    /// Two 16-bit floats.
    Halves,
}

impl Made {
    /// Whether the constant `bits` is made so: a number, not a NaN or an
    /// infinity, in each of its floats.
    const fn number(self, bits: u32) -> bool {
        match self {
            Self::Float => bits & EXPONENT != EXPONENT,
            Self::Halves => {
                bits & HALF_EXPONENT != HALF_EXPONENT
                    && (bits >> 16) & HALF_EXPONENT != HALF_EXPONENT
            }
        }
    }

    /// Whether `op`'s result is made so by the operation itself: a vector
    /// operation, without sub-dword addressing, whose result is a 32-bit
    /// float, or two float halves.
    fn makes(self, op: &Op) -> bool {
        let vector = matches!(
            op.machine.encoding,
            Encoding::Vop1 | Encoding::Vop2 | Encoding::Vop3 | Encoding::Vop3p | Encoding::Vintrp
        );
        let Some(code) = op.machine.op() else {
            return false;
        };
        if !vector || op.fields.modifiers.sdwa.is_some() {
            return false;
        }
        let name = op.machine.name();
        match self {
            Self::Float => code.defs.first() == Some(&Ty::F32),
            Self::Halves => {
                code.defs.first() == Some(&Ty::Pk16)
                    && (name.ends_with("_f16") || name == "v_cvt_pkrtz_f16_f32")
                    && name != "v_pack_b32_f16"
            }
        }
    }

    /// The sources of `op` its result takes as they are, where it is a
    /// move, a first-lane or named-lane read, a choice of two, or, for
    /// halves, two halves packed together; none for any other.
    fn passed(self, op: &Op) -> &'static [usize] {
        if op.fields.modifiers.sdwa.is_some() {
            return &[];
        }
        match (op.machine.name(), self) {
            ("v_mov_b32" | "v_readfirstlane_b32" | "v_readlane_b32" | "s_mov_b32", _) => &[0],
            ("v_cndmask_b32" | "s_cselect_b32", _) | ("v_pack_b32_f16", Self::Halves) => &[0, 1],
            _ => &[],
        }
    }
}

impl Attempt<'_> {
    /// The dword `bits`, dword `dword` of the source `field` of `op`, as a
    /// store writes it: 0 where it is a NaN or an infinity, if the switches
    /// scrub them and it is float-made, or a float value's bits whose lanes
    /// keep no old word the lowering did not make as a float; as it is
    /// otherwise. Beside it, whether it is such a float, as far as the
    /// switches scrub or the program reports its events, for
    /// [`Self::note_floats`].
    pub(super) fn stored_dword(
        &mut self,
        op: &Op,
        field: Field,
        dword: u8,
        bits: dxil::Value,
    ) -> (dxil::Value, bool) {
        let made = (self.switches.nan_scrub || self.reports_events())
            && (self.float_made(op, field, dword)
                || (self.out.module.bits_taken(bits).is_some()
                    && !self.keeps_unfloated_word(op, field, dword)));
        let stored = if made && self.switches.nan_scrub {
            self.scrubbed(bits)
        } else {
            bits
        };
        (stored, made)
    }

    /// Counts, where the program reports its events, each lane `guard`
    /// holds in whose floats `channels`, the bits of the float channels a
    /// store or a colour export writes before any guard against NaNs and
    /// infinities, hold a NaN or an infinity, a finite value of
    /// [`BRIGHT_FLOOR`] or more, or one of [`HALF_TOP`] or more, at the
    /// program's events of each kind: one count a lane and kind for the
    /// whole store, made in a block only those lanes enter.
    pub(super) fn note_floats(&mut self, channels: &[dxil::Value], guard: Option<dxil::Value>) {
        if !self.reports_events() || channels.is_empty() {
            return;
        }
        let floors = [EXPONENT, BRIGHT_FLOOR.to_bits(), HALF_TOP.to_bits()];
        let mut held: [Option<dxil::Value>; 3] = [None; 3];
        for &bits in channels {
            let magnitude = self.masked(bits, MAGNITUDE);
            let infinity = self.int(EXPONENT);
            let finite = self.compare(Predicate::ULt, magnitude, infinity);
            for (kind, floor) in floors.into_iter().enumerate() {
                let least = self.int(floor);
                let past = self.compare(Predicate::UGe, magnitude, least);
                let found = if kind == 0 {
                    past
                } else {
                    self.binary(Binary::And, past, finite)
                };
                held[kind] = Some(match held[kind] {
                    Some(earlier) => self.binary(Binary::Or, earlier, found),
                    None => found,
                });
            }
        }
        for (kind, place) in [NOT_FINITE, BRIGHT, AT_TOP].into_iter().enumerate() {
            let Some(found) = held[kind] else {
                continue;
            };
            let counted = match guard {
                Some(guard) => self.binary(Binary::And, found, guard),
                None => found,
            };
            self.guarded(Some(counted), |attempt| {
                attempt.report_event(attempt.current, place, None);
            });
        }
    }

    /// Whether dword `dword` of the source `field` of `op`, a store, is
    /// float-made: every definition reaching it, through joins, moves,
    /// choices and the old words of writes that keep them, an operation
    /// giving a 32-bit float or a constant that is a number, and at least
    /// one such an operation.
    pub(super) fn float_made(&self, op: &Op, field: Field, dword: u8) -> bool {
        self.made_as(op, field, dword, Made::Float)
    }

    /// Whether dword `dword` of the source `field` of `op`, a 16-bit store,
    /// holds two float halves: every definition reaching it, through joins,
    /// moves, choices, packs of halves and the old words of writes that keep
    /// them, an operation giving two float halves or a constant whose halves
    /// are numbers, and at least one such an operation.
    pub(super) fn half_floats_made(&self, op: &Op, field: Field, dword: u8) -> bool {
        self.made_as(op, field, dword, Made::Halves)
    }

    /// Whether dword `dword` of the source `field` of `op` is made as
    /// `made` says, following every value reaching it once: constants
    /// alone, with no operation's work among them, are not.
    fn made_as(&self, op: &Op, field: Field, dword: u8, made: Made) -> bool {
        let mut pending = Vec::new();
        if !source(op, field, dword, made, &mut pending) {
            return false;
        }
        let mut seen = FastSet::default();
        let mut worked = false;
        while let Some(value) = pending.pop() {
            if !seen.insert(value) {
                continue;
            }
            match self.defs.get(value.0 as usize) {
                Some(&Def::Phi { block, index }) => {
                    pending.extend(self.ir.blocks[block].phis[index].arguments.iter().copied());
                }
                Some(&Def::Op { site, write }) => {
                    let writer = &self.ir.blocks[site.block].ops[site.op];
                    if !self.old_word_followed(site, writer, write, &mut pending) {
                        return false;
                    }
                    if made.makes(writer) {
                        worked = true;
                        continue;
                    }
                    let passed = made.passed(writer);
                    if passed.is_empty() {
                        return false;
                    }
                    for &index in passed {
                        let Some(field) = writer.fields.sources[index] else {
                            return false;
                        };
                        if !source(writer, field, 0, made, &mut pending) {
                            return false;
                        }
                    }
                }
                _ => return false,
            }
        }
        worked
    }

    /// Whether lanes or bits of dword `dword` of the source `field` of `op`
    /// keep an old word the lowering did not make as a float, through
    /// moves, choices, joins and the writes that keep old words: a write a
    /// lane may skip takes its float in the float's type, so a word of
    /// integer work a skipped lane keeps passes for a float value's bits.
    fn keeps_unfloated_word(&self, op: &Op, field: Field, dword: u8) -> bool {
        let mut pending = Vec::new();
        source(op, field, dword, Made::Float, &mut pending);
        let mut seen = FastSet::default();
        while let Some(value) = pending.pop() {
            if !seen.insert(value) {
                continue;
            }
            match self.defs.get(value.0 as usize) {
                Some(&Def::Phi { block, index }) => {
                    pending.extend(self.ir.blocks[block].phis[index].arguments.iter().copied());
                }
                Some(&Def::Op { site, write }) => {
                    let writer = &self.ir.blocks[site.block].ops[site.op];
                    let Some(&(register, _)) = writer.writes.get(write) else {
                        return true;
                    };
                    if register.is_vector() && self.keeps_old(site, writer) {
                        match writer.read(register) {
                            Some(old) if self.lowered_as_float(old) => pending.push(old),
                            _ => return true,
                        }
                    }
                    for &index in Made::Float.passed(writer) {
                        if let Some(field) = writer.fields.sources[index] {
                            source(writer, field, 0, Made::Float, &mut pending);
                        }
                    }
                }
                _ => {}
            }
        }
        false
    }

    /// Whether the lowering made `value` as a float value's bits.
    fn lowered_as_float(&self, value: Value) -> bool {
        matches!(
            self.values.get(value.0 as usize).copied().flatten(),
            Some(Form::Number(bits)) if self.out.module.bits_taken(bits).is_some()
        )
    }

    /// Puts among `pending` the old word of the VGPR of `writer`'s write
    /// `write` where `writer`, at `site`, keeps it in the lanes or bits it
    /// does not write; whether that word can be followed.
    fn old_word_followed(
        &self,
        site: Site,
        writer: &Op,
        write: usize,
        pending: &mut Vec<Value>,
    ) -> bool {
        let Some(&(register, _)) = writer.writes.get(write) else {
            return false;
        };
        if !register.is_vector() || !self.keeps_old(site, writer) {
            return true;
        }
        match writer.read(register) {
            Some(old) => {
                pending.push(old);
                true
            }
            None => false,
        }
    }
}

/// Follows dword `dword` of the source `field` of `op`: a register's value
/// is pending; a constant answers at once whether it is made as `made`
/// says; any other source is made as nothing.
fn source(op: &Op, field: Field, dword: u8, made: Made, pending: &mut Vec<Value>) -> bool {
    let register = match field {
        Field::Scalar { code: NULL, .. } => return true,
        Field::Scalar { code, .. } => Register::scalar(u16::from(code) + u16::from(dword)),
        Field::Vector { register, .. } => Register::vector(u16::from(register) + u16::from(dword)),
        Field::Inline(code) => return inline(code).is_some_and(|bits| made.number(bits)),
        Field::Literal(bits) => return made.number(bits),
        Field::Attribute { .. } | Field::Immediate(_) => return false,
    };
    match op.read(register) {
        Some(value) => {
            pending.push(value);
            true
        }
        None => false,
    }
}
