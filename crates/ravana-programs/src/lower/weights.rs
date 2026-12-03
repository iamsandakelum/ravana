//! Barycentrics and inputs read per vertex. The console interpolates
//! P0 + i (P1 - P0) + j (P2 - P0): i and j weigh vertices 1 and 2, and the
//! provoking vertex P0 takes the rest. The host's barycentrics weigh its
//! vertices 0, 1 and 2, vertex 0 the provoking one, so i and j are their y
//! and z. A row the program weighs itself, or reads another vertex of
//! while it is interpolated, is read per vertex: its element is declared
//! flat and each vertex's value taken with `attributeAtVertex`.

use std::collections::BTreeSet;

use super::attempt::{Attempt, Form};
use super::pixel::{INPUT_LACKS, PULL, mode};
use super::stage::covering;
use crate::dxil::op::Operation;
use crate::dxil::signature::{Component, Element, Interpolation as Mode, Semantic};
use crate::dxil::{self, Binary};
use crate::front::ir::Value;
use crate::stage_io::{Barycentric, Interpolation, Io, Meaning};

/// Why a third mode of barycentrics is refused.
const THIRD_MODE: &str = "barycentrics of a third interpolation mode";

/// Why a console barycentrics element without i and j is refused.
const WITHOUT_WEIGHTS: &str = "a console barycentrics element without i and j";

/// Why an input interpolated in two modes is refused.
const TWO_WAYS: &str = "one input interpolated two ways";

/// The most modes of barycentrics a program reads.
const MODES: usize = 2;

/// The rows the interpolation records of `io` read per vertex: those some
/// record weighs, and those of a vertex other than the provoking one read
/// while another record interpolates them.
pub(super) fn per_vertex_rows(io: &Io) -> BTreeSet<u8> {
    let interpolated: BTreeSet<u8> = io
        .interpolations
        .values()
        .filter_map(|record| match record {
            Interpolation::Interpolated { attribute, .. }
            | Interpolation::Weighted { attribute } => Some(attribute.row),
            Interpolation::Vertex { .. } => None,
        })
        .collect();
    io.interpolations
        .values()
        .filter_map(|record| match record {
            Interpolation::Weighted { attribute } => Some(attribute.row),
            Interpolation::Vertex {
                attribute,
                vertex: 0 | 1,
            } if interpolated.contains(&attribute.row) => Some(attribute.row),
            _ => None,
        })
        .collect()
}

impl Attempt<'_> {
    /// The form of `value` when it is a barycentric register, made in the
    /// entry block on first read so unread barycentrics declare nothing;
    /// none for any other value.
    pub(super) fn barycentric_of(&mut self, value: Value) -> Option<Form> {
        let &Meaning::Barycentric { kind, index } = self.io.inputs.get(&value)? else {
            return None;
        };
        Some(match self.barycentric_bits(kind, index) {
            Ok(bits) => Form::Number(bits),
            Err(reason) => Form::Missing(reason),
        })
    }

    /// Weight `index` of barycentrics of `kind`, i for 0 and j for 1, as a
    /// float loaded in the entry block.
    ///
    /// # Errors
    ///
    /// As [`Attempt::barycentric_bits`].
    pub(super) fn barycentric(
        &mut self,
        kind: Barycentric,
        index: u8,
    ) -> Result<dxil::Value, &'static str> {
        let bits = self.barycentric_bits(kind, index)?;
        Ok(self.float_of_entry(bits))
    }

    /// Weight `index` of barycentrics of `kind`, i for 0 and j for 1, as a
    /// float's bits loaded in the entry block: channel `index + 1` of the
    /// host's barycentrics in that kind's mode.
    ///
    /// # Errors
    ///
    /// Refuses the pull model, a weight past j, a third mode and an
    /// element without i and j.
    fn barycentric_bits(
        &mut self,
        kind: Barycentric,
        index: u8,
    ) -> Result<dxil::Value, &'static str> {
        let mode = mode(kind).filter(|_| index <= 1).ok_or(PULL)?;
        let id = self.barycentrics(mode)?;
        let whole = self.out.inputs.get(id).is_some_and(|element| {
            element.columns >= 3 && element.start.is_none_or(|(_, column)| column == 0)
        });
        if !whole {
            return Err(WITHOUT_WEIGHTS);
        }
        self.take_mode(id, mode)?;
        Ok(self.load_input(id, 0, index + 1))
    }

    /// The input element of barycentrics in `mode`: one in that mode, else
    /// one in none yet, else one added of three floats with no row.
    ///
    /// # Errors
    ///
    /// Refuses a third mode.
    fn barycentrics(&mut self, mode: Mode) -> Result<usize, &'static str> {
        let held: Vec<usize> = (0..self.out.inputs.len())
            .filter(|&id| {
                self.out
                    .inputs
                    .get(id)
                    .is_some_and(|element| element.semantic == Semantic::Barycentrics)
            })
            .collect();
        let moded = |id: &usize| self.input_modes.get(*id).copied().flatten();
        if let Some(&id) = held.iter().find(|id| moded(id) == Some(mode)) {
            return Ok(id);
        }
        if let Some(&id) = held.iter().find(|id| moded(id).is_none()) {
            return Ok(id);
        }
        if held.len() >= MODES {
            return Err(THIRD_MODE);
        }
        self.out.inputs.push(Element {
            name: "SV_Barycentrics".to_owned(),
            index: u32::try_from(held.len()).unwrap_or(0),
            semantic: Semantic::Barycentrics,
            component: Component::F32,
            interpolation: mode,
            rows: 1,
            columns: 3,
            start: None,
            used: 0,
        });
        let id = self.out.inputs.len() - 1;
        self.input_modes.resize(self.out.inputs.len(), None);
        Ok(id)
    }

    /// Gives input element `id` the mode `mode`.
    ///
    /// # Errors
    ///
    /// Refuses an element already loaded in another mode.
    pub(super) fn take_mode(&mut self, id: usize, mode: Mode) -> Result<(), &'static str> {
        match self.input_modes.get(id).copied().flatten() {
            Some(given) if given != mode => return Err(TWO_WAYS),
            _ => {}
        }
        if self.input_modes.len() <= id {
            self.input_modes.resize(id + 1, None);
        }
        if let Some(slot) = self.input_modes.get_mut(id) {
            *slot = Some(mode);
        }
        if let Some(element) = self.out.inputs.get_mut(id) {
            element.interpolation = mode;
        }
        Ok(())
    }

    /// The value at vertex `vertex` of the host's triangle, 0 the provoking
    /// one, of channel `channel` of the input at row `row`, a float, read
    /// in the entry block; its element declared flat.
    ///
    /// # Errors
    ///
    /// Refuses an input no element holds and one already loaded in another
    /// mode.
    pub(super) fn vertex_value(
        &mut self,
        row: u8,
        channel: u8,
        vertex: u8,
    ) -> Result<dxil::Value, &'static str> {
        let (id, within, column) = covering(&self.out.inputs, row, channel).ok_or(INPUT_LACKS)?;
        self.take_mode(id, Mode::Constant)?;
        let types = self.out.types;
        let float = self
            .out
            .inputs
            .get(id)
            .is_some_and(|element| element.component == Component::F32);
        let ty = if float { types.float } else { types.int };
        let function = self.out.module.operation(
            Operation::AttributeAtVertex,
            ty,
            ty,
            &[types.int, types.int, types.byte, types.byte],
        );
        let entry = self.out.entry;
        let element = self.int(u32::try_from(id).unwrap_or(0));
        let within = self.int(within);
        let column_value = self.out.module.i8(column);
        let vertex = self.out.module.i8(vertex);
        let read = self.out.module.call_operation(
            entry,
            function,
            Operation::AttributeAtVertex,
            &[element, within, column_value, vertex],
        );
        if let Some(element) = self.out.inputs.get_mut(id) {
            element.used |= 1 << column;
        }
        Ok(if float {
            read
        } else {
            self.float_of_entry(read)
        })
    }

    /// The input at row `row` and channel `channel` weighed as the console
    /// interpolates it, a float: `start`, or the provoking vertex's value
    /// where none is given, then each weight of `weights` times its
    /// vertex's value less the provoking vertex's added to it, vertices 1
    /// and 2 in order.
    ///
    /// # Errors
    ///
    /// As [`Attempt::vertex_value`].
    pub(super) fn weighed(
        &mut self,
        (row, channel): (u8, u8),
        start: Option<dxil::Value>,
        weights: [Option<dxil::Value>; 2],
    ) -> Result<dxil::Value, &'static str> {
        let provoking = self.vertex_value(row, channel, 0)?;
        let mut made = start.unwrap_or(provoking);
        for (vertex, weight) in (1..).zip(weights) {
            let Some(weight) = weight else {
                continue;
            };
            let step = self.vertex_step(row, channel, vertex)?;
            made = self.mad(weight, step, made);
        }
        Ok(made)
    }

    /// The value at vertex `vertex` of channel `channel` of the input at
    /// row `row` less the provoking vertex's, a float: the console's P10
    /// for vertex 1 and P20 for vertex 2.
    ///
    /// # Errors
    ///
    /// As [`Attempt::vertex_value`].
    pub(super) fn vertex_step(
        &mut self,
        row: u8,
        channel: u8,
        vertex: u8,
    ) -> Result<dxil::Value, &'static str> {
        let provoking = self.vertex_value(row, channel, 0)?;
        let value = self.vertex_value(row, channel, vertex)?;
        Ok(self.binary(Binary::FSub, value, provoking))
    }

    /// The dword `bits` taken as a float in the entry block.
    fn float_of_entry(&mut self, bits: dxil::Value) -> dxil::Value {
        let float = self.out.types.float;
        let entry = self.out.entry;
        self.out
            .module
            .cast(entry, dxil::Cast::Bitcast, bits, float)
    }
}
