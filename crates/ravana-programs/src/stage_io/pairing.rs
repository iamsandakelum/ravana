//! Interpolation instructions: vertex reads, first halves kept aside and
//! second halves paired with the first halves their accumulator comes from.

use std::cell::OnceCell;
use std::collections::BTreeSet;

use super::{Attribute, Interpolation, Io, Meaning, refusal};
use crate::front::FrontError;
use crate::front::ir::{Def, Op, Phi, Program, Site, Value};
use crate::isa::Encoding;
use crate::isa::effects::Register;
use crate::isa::fields::Field;
use crate::native::PixelInput;

/// The interpolation forms the stage I/O takes.
const FORMS: [&str; 5] = [
    "v_interp_mov_f32",
    "v_interp_p1_f32",
    "v_interp_p1ll_f16",
    "v_interp_p2_f32",
    "v_interp_p2_f16",
];

/// The first halves of an interpolation.
const FIRST_HALVES: [&str; 2] = ["v_interp_p1_f32", "v_interp_p1ll_f16"];

/// The pairing of one program's interpolation halves.
pub(super) struct Pairing<'a> {
    /// The program.
    program: &'a Program,
    /// What defines each value, found when first needed.
    defs: OnceCell<Vec<Def>>,
    /// The first halves met, with their attributes.
    firsts: Vec<(Site, Attribute)>,
}

impl<'a> Pairing<'a> {
    /// The pairing of `program`'s halves, none met yet.
    pub(super) fn new(program: &'a Program) -> Self {
        Self {
            program,
            defs: OnceCell::new(),
            firsts: Vec::new(),
        }
    }

    /// What defines `value`.
    fn def(&self, value: Value) -> Option<Def> {
        self.defs
            .get_or_init(|| self.program.defs())
            .get(value.0 as usize)
            .copied()
    }

    /// Takes the interpolation instruction `op` at `site`: a vertex read is
    /// recorded, a first half kept aside and a second half paired.
    ///
    /// # Errors
    ///
    /// Returns a refusal for another form, an attribute `attributes` does
    /// not list, or a second half without its first halves or of another
    /// attribute than theirs.
    pub(super) fn interpolation(
        &mut self,
        site: Site,
        op: &Op,
        attributes: &[PixelInput],
        io: &mut Io,
    ) -> Result<(), FrontError> {
        let offset = op.machine.offset;
        let name = op.machine.name();
        let operand = FORMS
            .contains(&name)
            .then(|| attribute_operand(op))
            .flatten()
            .ok_or_else(|| refusal(offset, "an interpolation form"))?;
        let attribute = listed(operand, attributes).ok_or_else(|| {
            refusal(
                offset,
                "an interpolated attribute the stage data does not list",
            )
        })?;
        match name {
            "v_interp_mov_f32" => {
                let vertex = vertex(op).ok_or_else(|| refusal(offset, "an interpolation form"))?;
                io.interpolations
                    .insert(site, Interpolation::Vertex { attribute, vertex });
            }
            "v_interp_p1_f32" | "v_interp_p1ll_f16" => self.firsts.push((site, attribute)),
            _ => self
                .pair(site, op, operand, attribute, io)
                .map_err(|what| refusal(offset, what))?,
        }
        Ok(())
    }

    /// Pairs the second half `op` at `site` with its first halves: the
    /// hardware interpolates when its j and their i are the loaded weights
    /// of one kind, else every half is weighted.
    fn pair(
        &self,
        site: Site,
        op: &Op,
        operand: Field,
        attribute: Attribute,
        io: &mut Io,
    ) -> Result<(), &'static str> {
        let accumulator = if op.machine.name() == "v_interp_p2_f16" {
            vector_source(op, 2)
        } else {
            match op.fields.destination {
                Some(Field::Vector { register, .. }) => {
                    op.read(Register::vector(u16::from(register)))
                }
                _ => None,
            }
        };
        let firsts = accumulator
            .and_then(|accumulator| self.first_halves(accumulator))
            .ok_or("without its first half")?;
        if firsts
            .iter()
            .any(|&first| attribute_operand(self.program.op(first)) != Some(operand))
        {
            return Err("halves of different attributes");
        }
        let meaning = |op: &Op| weight(op).and_then(|value| io.inputs.get(&value)).copied();
        let kind = match meaning(op) {
            Some(Meaning::Barycentric { kind, index: 1 }) => Some(kind),
            _ => None,
        }
        .filter(|&kind| {
            firsts.iter().all(|&first| {
                meaning(self.program.op(first)) == Some(Meaning::Barycentric { kind, index: 0 })
            })
        });
        match kind {
            Some(kind) => {
                io.interpolations.insert(
                    site,
                    Interpolation::Interpolated {
                        attribute,
                        kind,
                        first: firsts,
                    },
                );
            }
            None => {
                for half in firsts.into_iter().chain([site]) {
                    io.interpolations
                        .insert(half, Interpolation::Weighted { attribute });
                }
            }
        }
        Ok(())
    }

    /// The first halves `accumulator` comes from through phis, in order;
    /// none when some source is no first half.
    fn first_halves(&self, accumulator: Value) -> Option<Vec<Site>> {
        let mut stack = vec![accumulator];
        let mut seen = BTreeSet::new();
        let mut found = BTreeSet::new();
        while let Some(value) = stack.pop() {
            match self.def(value) {
                Some(Def::Phi { block, index }) => {
                    if seen.insert(value) {
                        stack.extend(&self.program.blocks[block].phis[index].arguments);
                    }
                }
                Some(Def::Op { site, .. })
                    if FIRST_HALVES.contains(&self.program.op(site).machine.name()) =>
                {
                    found.insert(site);
                }
                _ => return None,
            }
        }
        (!found.is_empty()).then(|| found.into_iter().collect())
    }

    /// Weights the first halves left over whose result an instruction other
    /// than an interpolated second half, or a live phi, reads.
    pub(super) fn leftovers(&self, io: &mut Io) {
        if self.firsts.is_empty() {
            return;
        }
        let mut used = vec![false; self.program.values as usize];
        for (block, body) in self.program.blocks.iter().enumerate() {
            for (index, op) in body.ops.iter().enumerate() {
                let record = io.interpolations.get(&Site { block, op: index });
                if !matches!(record, Some(Interpolation::Interpolated { .. })) {
                    for &(_, value) in &op.reads {
                        mark(&mut used, value);
                    }
                }
            }
        }
        let mut live: Vec<&Phi> = self
            .program
            .blocks
            .iter()
            .flat_map(|body| &body.phis)
            .filter(|phi| marked(&used, phi.value))
            .collect();
        while let Some(phi) = live.pop() {
            for &argument in &phi.arguments {
                if marked(&used, argument) {
                    continue;
                }
                mark(&mut used, argument);
                if let Some(Def::Phi { block, index }) = self.def(argument) {
                    live.push(&self.program.blocks[block].phis[index]);
                }
            }
        }
        for &(site, attribute) in &self.firsts {
            let writes = &self.program.op(site).writes;
            if writes.iter().any(|&(_, value)| marked(&used, value)) {
                io.interpolations
                    .entry(site)
                    .or_insert(Interpolation::Weighted { attribute });
            }
        }
    }
}

/// Marks `value` in `used`.
fn mark(used: &mut [bool], value: Value) {
    if let Some(slot) = used.get_mut(value.0 as usize) {
        *slot = true;
    }
}

/// Whether `value` is marked in `used`.
fn marked(used: &[bool], value: Value) -> bool {
    used.get(value.0 as usize).copied().unwrap_or(false)
}

/// The attribute operand of the interpolation `op`.
fn attribute_operand(op: &Op) -> Option<Field> {
    op.fields
        .sources()
        .find(|field| matches!(field, Field::Attribute { .. }))
}

/// The attribute `attributes` lists for the attribute operand `operand`.
fn listed(operand: Field, attributes: &[PixelInput]) -> Option<Attribute> {
    let Field::Attribute {
        index,
        channel,
        high,
    } = operand
    else {
        return None;
    };
    attributes
        .iter()
        .find(|input| input.attribute == index)
        .map(|input| Attribute {
            usage: input.usage,
            row: input.row,
            channel,
            high,
        })
}

/// The vertex `v_interp_mov_f32` reads: 0 is P10, 1 P20, 2 P0.
fn vertex(op: &Op) -> Option<u8> {
    let selector = match op.machine.encoding {
        Encoding::Vintrp => op.fields.sources[0],
        _ => op.fields.sources[1],
    };
    match selector? {
        Field::Inline(code) => u8::try_from(code).ok(),
        Field::Scalar { code, .. } => Some(code),
        _ => None,
    }
    .filter(|&vertex| vertex <= 2)
}

/// The value of the weight a half reads, its i or j: source 0 of the
/// short form, source 1 of the long one, whose source 0 is the attribute.
fn weight(op: &Op) -> Option<Value> {
    vector_source(op, usize::from(op.machine.encoding != Encoding::Vintrp))
}

/// The value VGPR source `index` of `op` reads.
fn vector_source(op: &Op, index: usize) -> Option<Value> {
    match op.fields.sources.get(index).copied().flatten()? {
        Field::Vector { register, .. } => op.read(Register::vector(u16::from(register))),
        _ => None,
    }
}
