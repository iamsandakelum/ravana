//! Geometry programs: the second half of a merged stage. On the console
//! the export half writes each vertex as a record to the data share, one
//! 16-byte slot to a signature row, at offsets the hardware hands the
//! geometry half in `v0`, `v1` and `v4`; the geometry half writes each
//! vertex it emits as a record of its own and tells the hardware of each
//! emit and cut, and the hardware reads the records once it is done.
//!
//! The PC runs it as a geometry program over one primitive whose vertices
//! sit at offsets of their own, so the address of each read names the
//! vertex, row and channel it loads. Emitted records are kept as written,
//! relative to the base of the first write, and the end of the program
//! stores each emitted vertex's final record before emitting and cutting
//! as the program did. Programs with branches, other streams or other
//! addresses are refused.

use std::collections::BTreeMap;

use super::io;
use super::vertex::{MERGED_USER_DATA, MERGED_WAVE_INFO};
use super::{EXEC_HI, EXEC_LO, Refusal, Translator, vgpr_variable};
use crate::dxil::container::{GeometryValidation, Kind};
use crate::dxil::op::Operation;
use crate::dxil::signature::{Component, Interpolation};
use crate::dxil::{GeometryState, Value};
use crate::isa::{Instruction, bits, byte};
use crate::native::Geometry;
use crate::signature::Signatures;

/// The dwords between the records of a primitive's vertices as the PC
/// program places them.
const VERTEX_SPAN: u32 = 0x400;

/// The vertices of the primitives read: triangles.
const PRIMITIVE_VERTICES: u32 = 3;

/// The user-data dwords the second half of a merged stage gets, from `s8`
/// to `s31`.
const MERGED_USER_DWORDS: u8 = 24;

/// The wave information a primitive runs with: a wave of 32 primitives,
/// the first of its group. Which lane and wave a primitive gets is the
/// hardware's choice, so no program's results hang on it.
const GEOMETRY_WAVE: u32 = 32 << 8;

/// `VGT_GS_OUT_PRIM_TYPE` of triangle strips.
const TRIANGLE_STRIPS: u8 = 2;

/// The message of a vertex emitted to stream 0.
const EMIT: u32 = 0x22;

/// The message of a strip cut on stream 0.
const CUT: u32 = 0x12;

/// The message a geometry program ends with.
const DONE: u32 = 0x3;

/// The PC primitive read: triangles.
const TRIANGLES: u32 = 3;

/// The PC topology made: triangle strips.
const TRIANGLE_STRIP_TOPOLOGY: u32 = 5;

/// An emit or a cut, in the order the program made them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Event {
    /// A vertex emitted.
    Emit,
    /// A strip ended.
    Cut,
}

/// The vertices a geometry program emits, as it builds them.
#[derive(Debug, Clone, Default)]
pub(super) struct Emitted {
    /// The base address of the records, that of the first write.
    base: Option<Value>,
    /// Each record dword written, by vertex, row and channel.
    dwords: BTreeMap<(u32, u32, u8), Value>,
    /// The emits and cuts.
    events: Vec<Event>,
    /// The bytes of one record: 16 to a row of the output signature.
    record: u32,
}

/// The pieces of a data share access: each byte offset from the address,
/// the first data or destination register, and the dwords.
fn pieces(name: &str, first: u32) -> Option<Vec<(u32, u8)>> {
    let (offset0, offset1) = (bits(first, 0, 8), bits(first, 8, 8));
    let offset = offset0 | offset1 << 8;
    Some(match name {
        "ds_write_b32" | "ds_read_b32" => vec![(offset, 1)],
        "ds_write_b64" | "ds_read_b64" => vec![(offset, 2)],
        "ds_write_b96" | "ds_read_b96" => vec![(offset, 3)],
        "ds_write_b128" | "ds_read_b128" => vec![(offset, 4)],
        "ds_write2_b32" | "ds_read2_b32" => vec![(offset0 * 4, 1), (offset1 * 4, 1)],
        "ds_write2_b64" | "ds_read2_b64" => vec![(offset0 * 8, 2), (offset1 * 8, 2)],
        _ => return None,
    })
}

impl Translator<'_> {
    /// Builds the PC signatures of a geometry program: its inputs the rows
    /// of the vertex records it reads, its outputs as a vertex program's.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for primitives, distances and values not
    /// translated yet.
    pub(super) fn geometry_interface(
        &mut self,
        signatures: &Signatures,
        geometry: &Geometry,
    ) -> Result<(), Refusal> {
        if geometry.primitive != TRIANGLE_STRIPS {
            return Err(Refusal::Feature("geometry programs making points or lines"));
        }
        if geometry.clip_control != 0 {
            return Err(Refusal::Feature("distances from geometry programs"));
        }
        let elements = signatures.input.elements.iter();
        if elements.chain(&signatures.output.elements).any(io::is_half) {
            return Err(Refusal::Feature("16-bit vertex records"));
        }
        self.interface.inputs = io::elements(&signatures.input, Interpolation::Constant)?;
        self.stage_outputs(&signatures.output, &geometry.outputs, geometry.clip_control)?;
        let rows = signatures
            .output
            .elements
            .iter()
            .filter_map(|element| element.register)
            .max()
            .map_or(0, |row| row + 1);
        self.geometry.record = 16 * rows;
        Ok(())
    }

    /// The prologue of a geometry program: the context, user data from
    /// `s8`, the wave information, the offsets of the primitive's vertex
    /// records, its index, the first instance, and every lane as the mask.
    pub(super) fn geometry_prologue(&mut self) {
        self.ssa.seal(&mut self.module, self.block);
        self.common_prologue();
        let zero = self.int(0);
        for register in 0..MERGED_USER_DATA {
            self.set_scalar(register, zero);
        }
        for register in 0..MERGED_USER_DWORDS {
            let value = self.context_dword(u32::from(register));
            self.set_scalar(MERGED_USER_DATA.wrapping_add(register), value);
        }
        let wave = self.int(GEOMETRY_WAVE);
        self.set_scalar(MERGED_WAVE_INFO, wave);
        let pair = |first: u32| ((first + 1) * VERTEX_SPAN) << 16 | (first * VERTEX_SPAN);
        let int = self.types.int;
        let primitive = self.call(Operation::PrimitiveId, int, int, &[], &[]);
        let registers = [
            (0, self.int(pair(0))),
            (1, self.int(pair(2))),
            (2, primitive),
            (3, zero),
            (4, self.int(pair(4))),
        ];
        for (register, value) in registers {
            for half in 0..self.halves {
                self.write(vgpr_variable(register, half), value);
            }
        }
        let yes = self.module.bool(true);
        let every = self.ballot(yes);
        self.present = Some(every);
        self.set_scalar(EXEC_LO, every);
        self.set_scalar(EXEC_HI, zero);
        self.lower_only = true;
        self.exec_full = true;
        self.active = [None, None];
    }

    /// Lowers a geometry program's data share access: a read of the
    /// primitive's vertex records, or a write of the records it emits.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for other operations, accesses by part of a
    /// wave, addresses not known and dwords no signature row takes.
    pub(super) fn geometry_data_share(
        &mut self,
        instruction: &Instruction,
        name: &'static str,
    ) -> Result<(), Refusal> {
        let (first, second) = (instruction.words[0], instruction.words[1]);
        let pieces = pieces(name, first).ok_or(Refusal::Opcode(name))?;
        let lanes = [self.scalar(EXEC_LO), self.scalar(EXEC_HI)];
        if lanes.map(|mask| self.module.int_value(mask)) != [Some(-1), Some(0)] {
            return Err(Refusal::Feature("vertex records used by part of a wave"));
        }
        let address = self.vgpr(byte(second, 0, 8), 0);
        if name.starts_with("ds_read") {
            let destination = byte(second, 24, 8);
            return self.read_records(address, &pieces, destination);
        }
        let data = [byte(second, 8, 8), byte(second, 16, 8)];
        self.write_records(address, &pieces, data)
    }

    /// Reads the dwords `pieces` name from the vertex records at `address`
    /// into registers from `destination`.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for reads after the program writes, at
    /// addresses not known, of adjacent vertices or of dwords no input row
    /// takes.
    fn read_records(
        &mut self,
        address: Value,
        pieces: &[(u32, u8)],
        destination: u8,
    ) -> Result<(), Refusal> {
        if self.geometry.base.is_some() {
            return Err(Refusal::Feature(
                "geometry programs reading what they wrote",
            ));
        }
        let base = self
            .module
            .int_value(address)
            .and_then(|value| u32::try_from(value & 0xFFFF_FFFF).ok())
            .ok_or(Refusal::Feature("vertex records at addresses not known"))?;
        let mut register = destination;
        for &(offset, dwords) in pieces {
            for step in 0..u32::from(dwords) {
                let at = base.wrapping_add(offset).wrapping_add(4 * step);
                let vertex = at / (4 * VERTEX_SPAN);
                let within = at % (4 * VERTEX_SPAN);
                if vertex >= PRIMITIVE_VERTICES {
                    return Err(Refusal::Feature(
                        "geometry programs reading adjacent vertices",
                    ));
                }
                let column = u8::try_from(within % 16 / 4).unwrap_or(0);
                let place = io::place(&self.interface.inputs, within / 16, column)
                    .filter(|_| within.is_multiple_of(4))
                    .ok_or(Refusal::Feature("vertex record dwords no input takes"))?;
                let value = self.load_vertex_input(place.element, place.column, vertex);
                self.set_vgpr(register, 0, value);
                register = register.wrapping_add(1);
            }
        }
        Ok(())
    }

    /// Records the registers `data` hold as the dwords `pieces` name of the
    /// emitted vertex records at `address`.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for writes from another base than the first's,
    /// and dwords no output row takes.
    fn write_records(
        &mut self,
        address: Value,
        pieces: &[(u32, u8)],
        data: [u8; 2],
    ) -> Result<(), Refusal> {
        if *self.geometry.base.get_or_insert(address) != address {
            return Err(Refusal::Feature(
                "vertex records written from several bases",
            ));
        }
        let record = self.geometry.record.max(16);
        for (&(offset, dwords), register) in pieces.iter().zip(data) {
            for step in 0..dwords {
                let at = offset.wrapping_add(4 * u32::from(step));
                let (vertex, within) = (at / record, at % record);
                let column = u8::try_from(within % 16 / 4).unwrap_or(0);
                if io::place(&self.interface.outputs, within / 16, column).is_none() {
                    return Err(Refusal::Feature("vertex record dwords no output takes"));
                }
                let value = self.vgpr(register.wrapping_add(step), 0);
                self.geometry
                    .dwords
                    .insert((vertex, within / 16, column), value);
            }
        }
        Ok(())
    }

    /// Lowers a geometry program's message: an emit or cut on stream 0, or
    /// its end.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for other streams and messages.
    pub(super) fn geometry_message(&mut self, instruction: &Instruction) -> Result<(), Refusal> {
        let event = match bits(instruction.words[0], 0, 16) {
            EMIT => Event::Emit,
            CUT => Event::Cut,
            DONE => return Ok(()),
            _ => return Err(Refusal::Feature("geometry messages other than to stream 0")),
        };
        self.geometry.events.push(event);
        Ok(())
    }

    /// Ends a geometry program: each emitted vertex's final record stored
    /// and emitted, and the strips cut, in the order the program made them.
    pub(super) fn flush_geometry(&mut self) {
        let events = std::mem::take(&mut self.geometry.events);
        let stream = self.module.i8(0);
        let types = self.types;
        let mut vertex = 0;
        for event in &events {
            if *event == Event::Emit {
                let written: Vec<((u32, u8), Value)> = self
                    .geometry
                    .dwords
                    .range((vertex, 0, 0)..(vertex + 1, 0, 0))
                    .map(|(&(_, row, column), &value)| ((row, column), value))
                    .collect();
                for ((row, column), value) in written {
                    if let Some(place) = io::place(&self.interface.outputs, row, column) {
                        self.store_output(place.element, place.column, value);
                    }
                }
                vertex += 1;
            }
            let operation = match event {
                Event::Emit => Operation::EmitStream,
                Event::Cut => Operation::CutStream,
            };
            self.call(operation, types.void, types.void, &[types.byte], &[stream]);
        }
        self.geometry.events = events;
    }

    /// The `i32` bits of channel `column` of input `element` of vertex
    /// `vertex` of the primitive.
    fn load_vertex_input(&mut self, element: u32, column: u8, vertex: u32) -> Value {
        let types = self.types;
        let input = &mut self.interface.inputs[element as usize];
        input.used |= 1 << column;
        let float = input.component == Component::F32;
        let ty = if float { types.float } else { types.int };
        let element = self.int(element);
        let row = self.int(0);
        let column = self.module.i8(column);
        let vertex = self.int(vertex);
        let value = self.call(
            Operation::LoadInput,
            ty,
            ty,
            &[types.int, types.int, types.byte, types.int],
            &[element, row, column, vertex],
        );
        if float { self.float_bits(value) } else { value }
    }

    /// How many vertices the program emits, at least one.
    fn emitted_vertices(&self) -> u32 {
        let emits = self
            .geometry
            .events
            .iter()
            .filter(|&&event| event == Event::Emit)
            .count();
        u32::try_from(emits).unwrap_or(u32::MAX).max(1)
    }

    /// A geometry program's primitives and limits, for its entry.
    pub(super) fn geometry_state(&self) -> Option<GeometryState> {
        (self.kind == Kind::Geometry).then(|| GeometryState {
            input: TRIANGLES,
            vertices: self.emitted_vertices(),
            streams: 1,
            topology: TRIANGLE_STRIP_TOPOLOGY,
            instances: 1,
        })
    }

    /// A geometry program's primitives and limits, for its validation data.
    pub(super) fn geometry_validation(&self) -> Option<GeometryValidation> {
        (self.kind == Kind::Geometry).then(|| GeometryValidation {
            input: TRIANGLES,
            topology: TRIANGLE_STRIP_TOPOLOGY,
            streams: 1,
            vertices: u16::try_from(self.emitted_vertices()).unwrap_or(u16::MAX),
        })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use crate::container::{Container, Tag};
    use crate::dxil::container::Kind;
    use crate::native::{Geometry, Output, Program, Stage, StageIo, Usage};
    use crate::signature::{Signature, SignatureElement, Signatures};
    use crate::translate::run::{LITERAL, ds, inline, sop2, sopc, sopp, v, vop2, vop3};
    use crate::translate::{Refusal, translate};

    /// The message of a vertex emitted to stream 0.
    const EMIT: u32 = 0x22;

    /// A console float element named `name` of system value `system_value`
    /// at `register` with `mask`.
    fn element(name: &str, system_value: u32, register: u32, mask: u8) -> SignatureElement {
        SignatureElement {
            stream: 0,
            name: String::from(name),
            index: 0,
            system_value,
            component: 3,
            register: Some(register),
            mask,
            used: mask,
            precision: 0,
        }
    }

    /// The words of a geometry program as the console's compiler makes it:
    /// lanes from the wave information, the offsets of the three vertices'
    /// records from `v0` and `v1`, reads of the first vertex's position's
    /// first half, the second's second half and the third's coordinates,
    /// three emitted vertices of 32-byte records carrying them, then
    /// `messages`.
    pub(in crate::translate) fn geometry_words(messages: &[u32]) -> Vec<u32> {
        let mut words = vec![
            sop2("s_bfe_i32", 0, 3, LITERAL),
            0x8_0008,
            sop2("s_bfm_b64", 126, 0, inline(0)),
            sopc("s_cmp_eq_u32", 0, inline(64)),
            sop2("s_cselect_b64", 126, inline(-1), 126),
            vop2("v_lshlrev_b32", 3, inline(2), v(0)),
            vop2("v_and_b32", 10, LITERAL, v(3)),
            0x3_FFFC,
            vop2("v_lshrrev_b32", 8, inline(16), v(0)),
            vop2("v_lshlrev_b32", 8, inline(2), v(8)),
            vop2("v_lshlrev_b32", 6, inline(2), v(1)),
            vop2("v_and_b32", 6, LITERAL, v(6)),
            0x3_FFFC,
        ];
        words.extend(ds("ds_read2_b32", 10, [0, 0], 11, 0x0100));
        words.extend(ds("ds_read2_b32", 8, [0, 0], 13, 0x0302));
        words.extend(ds("ds_read2_b32", 6, [0, 0], 15, 0x0504));
        words.extend(vop3(
            "v_mbcnt_lo_u32_b32",
            20,
            [inline(-1), inline(0), 0],
            0,
        ));
        words.extend(vop3("v_mbcnt_hi_u32_b32", 20, [inline(-1), v(20), 0], 0));
        words.extend(vop3("v_mad_u32_u24", 21, [LITERAL, v(20), 2], 0));
        words.push(0x60);
        for vertex in 0..3_u16 {
            for (pair, data) in [(0, [11, 12]), (1, [13, 14]), (2, [15, 16])] {
                let first = 8 * vertex + 2 * pair;
                words.extend(ds("ds_write2_b32", 21, data, 0, (first + 1) << 8 | first));
            }
            words.push(sopp("s_sendmsg", 0x22));
        }
        for &message in messages {
            words.push(sopp("s_sendmsg", u16::try_from(message).unwrap()));
        }
        words.push(sopp("s_endpgm", 0));
        words
    }

    /// A geometry program of `words` making triangle strips of positions
    /// and two coordinates, and its console signatures.
    pub(in crate::translate) fn geometry_program(words: &[u32]) -> (Program, Signatures) {
        let program = Program {
            stage: Stage::Gs,
            wave64: true,
            vgprs: 24,
            sgprs: 32,
            lds_bytes: 0,
            layout: Vec::new(),
            bindings: Vec::new(),
            io: StageIo::Geometry(Geometry {
                outputs: vec![Output {
                    usage: Usage::Generic,
                    row: 1,
                    parameter: 0,
                    half: false,
                    packed: false,
                }],
                clip_control: 0,
                primitive: 2,
            }),
            code: words.iter().flat_map(|word| word.to_le_bytes()).collect(),
        };
        let signature = Signature {
            elements: vec![
                element("SV_Position", 1, 0, 0xF),
                element("TEXCOORD", 0, 1, 0x3),
            ],
        };
        let signatures = Signatures {
            input: signature.clone(),
            output: signature,
            ..Signatures::default()
        };
        (program, signatures)
    }

    /// A geometry program becomes a PC geometry program of triangles in and
    /// strips out, as many vertices at most as it emits, that the runtime's
    /// validator takes; other streams and reads of its own records are
    /// refused.
    #[test]
    fn translates_geometry_programs() {
        let (program, signatures) = geometry_program(&geometry_words(&[0x12, 0x3]));
        let translation = translate(&program, &signatures).unwrap();
        assert_eq!(translation.kind, Kind::Geometry);
        if let Some(verdict) = ravana_d3d::validate_dxil(&translation.container) {
            assert_eq!(verdict, Ok(()));
        }
        let container = Container::parse(&translation.container).unwrap();
        let state = container.part(Tag::PSV0).unwrap();
        let word = |at: usize| u32::from_le_bytes(state[at..at + 4].try_into().unwrap());
        assert_eq!([word(4), word(8), word(12)], [3, 5, 1]);
        assert_eq!(u16::from_le_bytes([state[30], state[31]]), 3);
        let (other, signatures) = geometry_program(&geometry_words(&[EMIT | 0x100, 0x3]));
        assert_eq!(
            translate(&other, &signatures),
            Err(Refusal::Feature("geometry messages other than to stream 0"))
        );
        let mut again = geometry_words(&[0x12, 0x3]);
        let end = again.len() - 1;
        again.splice(end..end, ds("ds_read_b32", 10, [0, 0], 11, 0));
        let (again, signatures) = geometry_program(&again);
        assert_eq!(
            translate(&again, &signatures),
            Err(Refusal::Feature(
                "geometry programs reading what they wrote"
            ))
        );
    }
}
