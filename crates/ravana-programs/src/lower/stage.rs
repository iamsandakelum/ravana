//! The inputs and exports of graphics programs. An input register the
//! stage gives a meaning reads the PC program's input of that meaning: a
//! vertex's id or instance, or a channel of an attribute the input
//! signature holds, loaded in the entry block. An export stores each
//! channel it has in the output element its target names: the position,
//! the clip and cull distances the next two positions carry, or the
//! parameter row an output entry gives. A 16-bit row's channels hold
//! halves, each stored widened in the element its layout gives. A render
//! target's export of 16-bit floats, which the console's driver picks for
//! targets of 16 bits a channel or fewer, stores each half widened exactly
//! to the float it holds.

use super::attempt::{Attempt, Form};
use super::half::LOW;
use crate::dxil::MeshOutputs;
use crate::dxil::op::Operation;
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::dxil::{self, Binary, Cast};
use crate::front::ir::Value;
use crate::native::{ColourExport, Stage, StageIo};
use crate::stage_io::Target;

/// Why an attribute input no element holds is missing.
const SIGNATURE_LACKS: &str = "a vertex input the signature lacks";

/// Why an attribute input the console holds in 16 bits is missing.
const HALF_INPUT: &str = "a 16-bit input";

/// Why an export with no record from I/O raising is refused.
const NO_RECORD: &str = "an export I/O raising did not see";

/// Why a compressed export is refused.
const COMPRESSED: &str = "a compressed export";

/// Why an export some lanes skip is refused.
const CONDITIONAL: &str = "a conditional export";

/// Why the exports of positions past the first are refused.
const CLIP_CULL: &str = "clip, cull or point-size exports";

/// `PA_CL_VS_OUT_CNTL`'s bit putting the point size, edge flag and render
/// target and viewport indices in the second position, before the
/// distances.
const MISC_VECTOR: u32 = 1 << 21;

/// The positions that carry clip and cull distances.
const DISTANCES: std::ops::RangeInclusive<u8> = 1..=2;

/// Why a primitive's export is refused.
const PRIMITIVE: &str = "a primitive export";

/// Why an export to a 16-bit per-primitive output is refused.
const HALF_OUTPUT: &str = "a 16-bit output";

/// Why a dword stored to an output the console holds in 16 bits is
/// refused.
const UNMARKED_OUTPUT: &str = "a 16-bit output the stage data does not mark";

/// A store to an output: the element, the row within it, the column and
/// the dword.
pub(super) type Store = (usize, u32, u8, dxil::Value);

/// Why an export no output element holds is refused.
const NO_OUTPUT: &str = "an output the signature lacks";

impl Attempt<'_> {
    /// The input of system value `semantic`, a vertex's id or instance,
    /// read in the entry block; the input signature gets an element of one
    /// unsigned column at its next free row where it lacks one or the one
    /// it has has no row.
    pub(super) fn system_input(&mut self, semantic: Semantic, name: &str) -> Form {
        let id = if let Some(id) = self
            .out
            .inputs
            .iter()
            .position(|element| element.semantic == semantic)
        {
            id
        } else {
            self.out.inputs.push(Element {
                name: name.to_owned(),
                index: 0,
                semantic,
                component: Component::U32,
                interpolation: Interpolation::Undefined,
                rows: 1,
                columns: 1,
                start: None,
                used: 0,
            });
            self.out.inputs.len() - 1
        };
        self.give_row(id);
        Form::Number(self.load_input(id, 0, 0))
    }

    /// Gives input element `id` the input signature's next free row where
    /// it has none.
    pub(super) fn give_row(&mut self, id: usize) {
        let next = next_row(&self.out.inputs);
        if let Some(element) = self.out.inputs.get_mut(id)
            && element.start.is_none()
        {
            element.start = Some((next, 0));
        }
    }

    /// The channel `channel` of the attribute at row `row` of the input
    /// signature, loaded in the entry block; missing where no element
    /// holds it or the console holds it in 16 bits.
    pub(super) fn attribute_input(&mut self, row: u8, channel: u8) -> Form {
        let Some((id, offset, column)) = covering(&self.out.inputs, row, channel) else {
            return Form::Missing(SIGNATURE_LACKS);
        };
        if self.input_halves.get(id).copied().unwrap_or(false) {
            return Form::Missing(HALF_INPUT);
        }
        Form::Number(self.load_input(id, offset, column))
    }

    /// Input element `id`'s row `row` and column `column`, loaded in the
    /// entry block as a dword's bits; its column marked as read.
    pub(super) fn load_input(&mut self, id: usize, row: u32, column: u8) -> dxil::Value {
        let types = self.out.types;
        let float = self
            .out
            .inputs
            .get(id)
            .is_some_and(|element| element.component == Component::F32);
        let ty = if float { types.float } else { types.int };
        let function = self.out.module.operation(
            Operation::LoadInput,
            ty,
            ty,
            &[types.int, types.int, types.byte, types.int],
        );
        let entry = self.out.entry;
        let element = self.int(u32::try_from(id).unwrap_or(0));
        let row = self.int(row);
        let column_value = self.out.module.i8(column);
        let vertex = self.out.module.undef(types.int);
        let loaded = self.out.module.call_operation(
            entry,
            function,
            Operation::LoadInput,
            &[element, row, column_value, vertex],
        );
        if let Some(element) = self.out.inputs.get_mut(id) {
            element.used |= 1 << column;
        }
        if float {
            self.out
                .module
                .cast(entry, Cast::Bitcast, loaded, types.int)
        } else {
            loaded
        }
    }

    /// Lowers the export being lowered: each channel it has, stored in the output
    /// element its target names, a render target's row, depth, stencil or
    /// coverage; a row's channels no element covers, which nothing reads,
    /// are dropped. A render target's 16-bit floats, where that form is
    /// chosen for its export, are each widened exactly to the float it
    /// holds. A pixel program's last export under a guard discards the
    /// pixel in the lanes the guard leaves out.
    ///
    /// # Errors
    ///
    /// Refuses an export I/O raising did not see, a compressed export but a
    /// render target's of 16-bit floats, a conditional export, positions
    /// past the first, primitives, a dword stored to an output the console
    /// holds in 16 bits, and an output no element holds; returns why a
    /// value is missing.
    pub(super) fn export(&mut self) -> Result<(), &'static str> {
        let record = self
            .io
            .exports
            .iter()
            .find(|export| export.site == self.site)
            .ok_or(NO_RECORD)?;
        let halves = record.compressed;
        if halves
            && !matches!(record.target, Target::Color(index)
                if self.native.export_of(index) == ColourExport::Float16)
        {
            return Err(COMPRESSED);
        }
        let done = record.done;
        let channels = record.channels;
        let target = record.target;
        if let Some(outputs) = self.mesh {
            return self.mesh_export(target, channels, outputs);
        }
        match self.guard()? {
            Some(guard) if done && self.native.stage == Stage::Ps => self.discard_outside(guard),
            Some(_) => return Err(CONDITIONAL),
            None => {}
        }
        match target {
            Target::Null | Target::Unread => Ok(()),
            Target::Color(index) => self.colour_export(index, channels, halves),
            Target::Depth => {
                for (channel, value) in channels.into_iter().enumerate() {
                    let Some(value) = value else {
                        continue;
                    };
                    let id = self
                        .out
                        .outputs
                        .iter()
                        .position(|element| match channel {
                            0 => matches!(
                                element.semantic,
                                Semantic::Depth
                                    | Semantic::DepthLessEqual
                                    | Semantic::DepthGreaterEqual
                            ),
                            1 => element.semantic == Semantic::StencilRef,
                            2 => element.semantic == Semantic::Coverage,
                            _ => false,
                        })
                        .ok_or(NO_OUTPUT)?;
                    let bits = self.number(value)?;
                    self.store_output(id, 0, 0, bits);
                }
                Ok(())
            }
            Target::Position(0) => {
                let id = self
                    .out
                    .outputs
                    .iter()
                    .position(|element| element.semantic == Semantic::Position)
                    .ok_or(NO_OUTPUT)?;
                for (column, value) in (0..).zip(channels) {
                    if let Some(value) = value {
                        let bits = self.number(value)?;
                        self.store_output(id, 0, column, bits);
                    }
                }
                Ok(())
            }
            Target::Position(position) if DISTANCES.contains(&position) => {
                for (id, row, column, bits) in self.distance_stores(position, channels)? {
                    self.store_output(id, row, column, bits);
                }
                Ok(())
            }
            Target::Position(_) => Err(CLIP_CULL),
            Target::Parameter(output) => {
                if !(0..4).any(|channel| covering(&self.out.outputs, output.row, channel).is_some())
                {
                    return Err(NO_OUTPUT);
                }
                for (id, row, column, bits) in self.parameter_stores(output.row, channels, false)? {
                    self.store_output(id, row, column, bits);
                }
                Ok(())
            }
            Target::Primitive | Target::PrimitiveOutput(_) => Err(PRIMITIVE),
        }
    }

    /// Lowers colour export `index` of `channels`, each stored in the
    /// element covering its channel of the render target's row, a channel
    /// no element covers dropped; where its channels hold `halves`, 16-bit
    /// floats, each widened exactly to the float it holds; a float element's
    /// NaN or infinity stored as 0 where the switches scrub them. Where the
    /// program reports its events, the lanes whose float elements hold a
    /// NaN or an infinity, a bright value or one at the top of 16-bit
    /// floats are counted ([`Attempt::note_floats`]).
    ///
    /// # Errors
    ///
    /// Refuses a target the signature lacks; returns why a value is
    /// missing.
    fn colour_export(
        &mut self,
        index: u8,
        channels: [Option<Value>; 4],
        halves: bool,
    ) -> Result<(), &'static str> {
        let row = self.target_row(index).ok_or(NO_OUTPUT)?;
        let mut floats = Vec::with_capacity(4);
        for (channel, value) in (0..).zip(channels) {
            let (Some(value), Some((id, offset, column))) =
                (value, covering(&self.out.outputs, row, channel))
            else {
                continue;
            };
            let dword = self.number(value)?;
            let bits = if halves {
                let half = self.half_of(dword, channel % 2 == 1);
                let wide = self.widened(half);
                self.bits_of(wide)
            } else {
                dword
            };
            let float = self
                .out
                .outputs
                .get(id)
                .is_some_and(|element| element.component == Component::F32);
            if float {
                floats.push(bits);
            }
            let bits = if float && self.switches.nan_scrub {
                self.scrubbed(bits)
            } else {
                bits
            };
            self.store_output(id, offset, column, bits);
        }
        if self.reports_events()
            && let Ok(guard) = self.guard()
        {
            self.note_floats(&floats, guard);
        }
        Ok(())
    }

    /// The row of the render target the colour export `index` writes: the
    /// console's compiler numbers its exports over only the targets the
    /// program writes, so the `index`-th render target element by row.
    fn target_row(&self, index: u8) -> Option<u8> {
        let mut rows: Vec<u32> = self
            .out
            .outputs
            .iter()
            .filter(|element| element.semantic == Semantic::Target)
            .filter_map(|element| element.start.map(|(row, _)| row))
            .collect();
        rows.sort_unstable();
        rows.dedup();
        rows.get(usize::from(index))
            .and_then(|&row| u8::try_from(row).ok())
    }

    /// Lowers a mesh program's export to `target` of `channels`, with the
    /// group's maxima `outputs`: the position and parameters to the vertex
    /// the thread's flat id names, per-primitive parameters and the
    /// primitive's indices to that primitive, in a block the lanes the
    /// guard holds in enter, up to the maxima and the counts the request
    /// asks for where they are set so; a channel stored where its value is
    /// made is left out.
    ///
    /// # Errors
    ///
    /// As [`Attempt::mesh_stores`]; returns why the guard or the primitive's
    /// indices are missing.
    fn mesh_export(
        &mut self,
        target: Target,
        channels: [Option<Value>; 4],
        outputs: MeshOutputs,
    ) -> Result<(), &'static str> {
        let guard = self.guard()?;
        let (primitive, count) = match target {
            Target::Primitive | Target::PrimitiveOutput(_) => (true, outputs.primitives),
            _ => (false, outputs.vertices),
        };
        let below = self.below_count(count);
        let held = match (guard, below) {
            (Some(guard), Some(below)) => Some(self.binary(Binary::And, guard, below)),
            (guard, below) => guard.or(below),
        };
        let held = self.within_asked(held, primitive);
        let channels = self.left_at_export(channels);
        let stores = match target {
            Target::Null | Target::Unread => return Ok(()),
            Target::Primitive => {
                let word = channels[0].ok_or(NO_OUTPUT)?;
                let word = self.number(word)?;
                self.primitive_export(word, held);
                return Ok(());
            }
            _ => self.mesh_stores(target, channels, primitive)?,
        };
        let flat = self.flat_id();
        self.guarded(held, |attempt| {
            for (id, row, column, bits) in stores {
                attempt.store_mesh_output(primitive, (id, row, column), bits, flat);
            }
        });
        Ok(())
    }

    /// The stores of a mesh program's export to `target` of `channels`, to
    /// the per-primitive outputs where `primitive`, else the per-vertex
    /// ones: the position's channels, the distances, or a parameter row's,
    /// none of the elements the pipeline leaves out; none for a target with
    /// no output.
    ///
    /// # Errors
    ///
    /// Refuses positions past the first, an output no element holds that
    /// the pipeline does not leave out, a primitive's indices, a 16-bit
    /// per-primitive output and a dword stored to an output the console
    /// holds in 16 bits; returns why a value is missing.
    pub(super) fn mesh_stores(
        &mut self,
        target: Target,
        channels: [Option<Value>; 4],
        primitive: bool,
    ) -> Result<Vec<Store>, &'static str> {
        let mut stores = Vec::new();
        match target {
            Target::Null | Target::Unread => {}
            Target::Primitive => return Err(PRIMITIVE),
            Target::Position(0) => {
                let id = self
                    .out
                    .outputs
                    .iter()
                    .position(|element| element.semantic == Semantic::Position)
                    .ok_or(NO_OUTPUT)?;
                for (column, value) in (0..).zip(channels) {
                    if let Some(value) = value {
                        stores.push((id, 0, column, self.number(value)?));
                    }
                }
            }
            Target::Position(position) if DISTANCES.contains(&position) => {
                stores.extend(self.distance_stores(position, channels)?);
            }
            Target::Position(_) => return Err(CLIP_CULL),
            Target::Parameter(output) | Target::PrimitiveOutput(output) => {
                let list = if primitive {
                    &self.out.primitives
                } else {
                    &self.out.outputs
                };
                if !(0..4).any(|channel| covering(list, output.row, channel).is_some())
                    && !self.left_row(primitive, output.row)
                {
                    return Err(NO_OUTPUT);
                }
                if primitive && output.half {
                    return Err(HALF_OUTPUT);
                }
                stores = self.parameter_stores(output.row, channels, primitive)?;
            }
            Target::Color(_) | Target::Depth => return Err(NO_OUTPUT),
        }
        Ok(stores)
    }

    /// Whether the pipeline leaves out an element of row `row` of a mesh
    /// program's per-primitive outputs where `primitive`, else of its
    /// per-vertex ones.
    fn left_row(&self, primitive: bool, row: u8) -> bool {
        self.left_rows[usize::from(primitive)]
            .checked_shr(u32::from(row))
            .is_some_and(|rows| rows & 1 != 0)
    }

    /// The stores of a parameter export of `channels` to row `row` of the
    /// per-primitive outputs where `primitive`, else of the per-vertex
    /// ones. A 16-bit row's channels give their low halves, and where it
    /// packs two rows a dword their high halves too, each to the element
    /// covering the row and column its layout gives; another row's channels
    /// give their dwords to the elements covering them. What no element
    /// covers is dropped.
    ///
    /// # Errors
    ///
    /// Refuses a dword stored to an element the console holds in 16 bits;
    /// returns why a value is missing.
    fn parameter_stores(
        &mut self,
        row: u8,
        channels: [Option<Value>; 4],
        primitive: bool,
    ) -> Result<Vec<Store>, &'static str> {
        let narrow = !primitive && self.half_rows.holds(row);
        let mut stores = Vec::new();
        for (channel, value) in (0_u8..).zip(channels) {
            let Some(value) = value else {
                continue;
            };
            if narrow {
                let bits = self.number(value)?;
                for high in [false, true] {
                    let held = self
                        .half_rows
                        .source(row, 2 * channel + u8::from(high))
                        .and_then(|(row, column)| covering(&self.out.outputs, row, column));
                    let Some((id, within, column)) = held else {
                        continue;
                    };
                    let part = if high {
                        let sixteen = self.int(16);
                        self.binary(Binary::LShr, bits, sixteen)
                    } else {
                        self.masked(bits, LOW)
                    };
                    let wide = self.half_widened(id, part);
                    stores.push((id, within, column, wide));
                }
                continue;
            }
            let (list, halves) = if primitive {
                (&self.out.primitives, &self.primitive_halves)
            } else {
                (&self.out.outputs, &self.output_halves)
            };
            let Some((id, within, column)) = covering(list, row, channel) else {
                continue;
            };
            if halves.get(id).copied().unwrap_or(false) {
                return Err(UNMARKED_OUTPUT);
            }
            stores.push((id, within, column, self.number(value)?));
        }
        Ok(stores)
    }

    /// The half in the low half of `part` as per-vertex output element `id`
    /// takes it: widened to a float's bits for a float element,
    /// sign-extended for a signed one, else as it is.
    fn half_widened(&mut self, id: usize, part: dxil::Value) -> dxil::Value {
        match self.out.outputs.get(id).map(|element| element.component) {
            Some(Component::F32) => {
                let wide = self.widened(part);
                self.bits_of(wide)
            }
            Some(Component::I32) => {
                let sixteen = self.int(16);
                let raised = self.binary(Binary::Shl, part, sixteen);
                self.binary(Binary::AShr, raised, sixteen)
            }
            _ => part,
        }
    }

    /// Stores the dword `bits` at row `row` and column `column` of element
    /// `id` of the per-primitive outputs where `primitive`, else of the
    /// per-vertex ones, for the vertex or primitive `index`, a float
    /// element's as a float, in the current block; its column marked as
    /// written.
    pub(super) fn store_mesh_output(
        &mut self,
        primitive: bool,
        (id, row, column): (usize, u32, u8),
        bits: dxil::Value,
        index: dxil::Value,
    ) {
        let types = self.out.types;
        let list = if primitive {
            &self.out.primitives
        } else {
            &self.out.outputs
        };
        let float = list
            .get(id)
            .is_some_and(|element| element.component == Component::F32);
        let (ty, value) = if float {
            (types.float, self.float_of(bits))
        } else {
            (types.int, bits)
        };
        let operation = if primitive {
            Operation::StorePrimitiveOutput
        } else {
            Operation::StoreVertexOutput
        };
        let function = self.out.module.operation(
            operation,
            ty,
            types.void,
            &[types.int, types.int, types.byte, ty, types.int],
        );
        let element = self.int(u32::try_from(id).unwrap_or(0));
        let row = self.int(row);
        let column_value = self.out.module.i8(column);
        self.out.module.call_operation(
            self.current,
            function,
            operation,
            &[element, row, column_value, value, index],
        );
        let list = if primitive {
            &mut self.out.primitives
        } else {
            &mut self.out.outputs
        };
        if let Some(element) = list.get_mut(id) {
            element.used |= 1 << column;
        }
    }

    /// Discards the pixel in the lanes `guard` leaves out, in the current
    /// block.
    fn discard_outside(&mut self, guard: dxil::Value) {
        let types = self.out.types;
        let held = self.out.module.bool(true);
        let outside = self.binary(Binary::Xor, guard, held);
        let function =
            self.out
                .module
                .operation(Operation::Discard, types.void, types.void, &[types.bit]);
        self.out
            .module
            .call_operation(self.current, function, Operation::Discard, &[outside]);
    }

    /// The stores of the distances `channels` of position `position`, the
    /// second or the third, give, as (element, row, column, dword); a
    /// channel past the distances is dropped.
    ///
    /// # Errors
    ///
    /// As [`Attempt::distance_entries`], and returns why a value is
    /// missing.
    fn distance_stores(
        &mut self,
        position: u8,
        channels: [Option<Value>; 4],
    ) -> Result<Vec<(usize, u32, u8, dxil::Value)>, &'static str> {
        let entries = self.distance_entries()?;
        let mut stores = Vec::new();
        for (channel, value) in (0..).zip(channels) {
            let at = usize::from(position - 1) * 4 + channel;
            if let (Some(value), Some(&(id, row, column))) = (value, entries.get(at)) {
                stores.push((id, row, column, self.number(value)?));
            }
        }
        Ok(stores)
    }

    /// The clip and cull distances the second and third positions carry, in
    /// the order the console packs them: the clip distances by index, then
    /// the cull distances, each element's rows and columns in turn, as
    /// (element, row, column); a position's channel c is entry 4 × (its
    /// number - 1) + c.
    ///
    /// # Errors
    ///
    /// Refuses where the second position carries the console's misc
    /// vector, or the outputs a render target or viewport index.
    fn distance_entries(&self) -> Result<Vec<(usize, u32, u8)>, &'static str> {
        let control = match &self.native.io {
            StageIo::Vertex(vertex) => vertex.clip_control,
            StageIo::Mesh(mesh) => mesh.clip_control,
            _ => 0,
        };
        let outputs = &self.out.outputs;
        let indices = outputs.iter().any(|element| {
            matches!(
                element.semantic,
                Semantic::RenderTargetArrayIndex | Semantic::ViewportArrayIndex
            )
        });
        if control & MISC_VECTOR != 0 || indices {
            return Err(CLIP_CULL);
        }
        let mut entries = Vec::new();
        for semantic in [Semantic::ClipDistance, Semantic::CullDistance] {
            let mut elements: Vec<(usize, &Element)> = outputs
                .iter()
                .enumerate()
                .filter(|(_, element)| element.semantic == semantic)
                .collect();
            elements.sort_by_key(|(_, element)| element.index);
            for (id, element) in elements {
                for row in 0..element.rows {
                    entries.extend((0..element.columns).map(|column| (id, row, column)));
                }
            }
        }
        Ok(entries)
    }

    /// Stores the dword `bits` at output element `id`'s row `row` and
    /// column `column`, a float element's as a float, in the current block;
    /// its column marked as written.
    fn store_output(&mut self, id: usize, row: u32, column: u8, bits: dxil::Value) {
        let types = self.out.types;
        let float = self
            .out
            .outputs
            .get(id)
            .is_some_and(|element| element.component == Component::F32);
        let (ty, value) = if float {
            (types.float, self.float_of(bits))
        } else {
            (types.int, bits)
        };
        let function = self.out.module.operation(
            Operation::StoreOutput,
            ty,
            types.void,
            &[types.int, types.int, types.byte, ty],
        );
        let element = self.int(u32::try_from(id).unwrap_or(0));
        let row = self.int(row);
        let column_value = self.out.module.i8(column);
        self.out.module.call_operation(
            self.current,
            function,
            Operation::StoreOutput,
            &[element, row, column_value, value],
        );
        if let Some(element) = self.out.outputs.get_mut(id) {
            element.used |= 1 << column;
        }
    }
}

/// The element of `elements` holding row `row` and channel `channel`, by
/// its place, with the row within it and the column from its first.
pub(super) fn covering(elements: &[Element], row: u8, channel: u8) -> Option<(usize, u32, u8)> {
    let row = u32::from(row);
    elements.iter().enumerate().find_map(|(id, element)| {
        let (first, column) = element.start?;
        let within = row
            .checked_sub(first)
            .filter(|&within| within < element.rows)?;
        let across = channel
            .checked_sub(column)
            .filter(|&across| across < element.columns)?;
        Some((id, within, across))
    })
}

/// The first row past every element of `elements` that has rows.
fn next_row(elements: &[Element]) -> u32 {
    elements
        .iter()
        .filter_map(|element| element.start.map(|(row, _)| row + element.rows))
        .max()
        .unwrap_or(0)
}
