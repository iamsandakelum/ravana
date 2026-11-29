//! The exports of vertex and mesh programs: the position, the clip and cull
//! distances, and the parameters the pixel program reads.
//!
//! `exp` names a target and up to four vector registers. Position 0 is the
//! position; position 1 carries the first four clip or cull distances when
//! `PA_CL_VS_OUT_CNTL` enables them, in the order its enable bits give.
//! Parameter `N` goes to the stage data's output with parameter `N`, whose
//! row is the register in the console's output signature. A parameter of
//! 16-bit values packs two to a dword: its row's values, then those of its
//! partner, the next 16-bit register no output names, each register
//! starting on a dword. The PC signature gives such registers one column a
//! dword, so values pass between stages as the raw dwords the console
//! moves. Lanes inactive at an export write nothing.

use super::io::{self, Place};
use super::{EXEC_HI, EXEC_LO, Refusal, Translator};
use crate::dxil::container::Kind;
use crate::dxil::signature::{Element, Interpolation, Semantic};
use crate::dxil::{Binary, Value};
use crate::isa::{Encoding, Instruction, Op, bits, byte};
use crate::native::{Output, Stage, Usage};
use crate::signature::Signature;

/// The export target of the position.
const POSITION: u32 = 12;

/// The export target of the position carrying the first distances.
const DISTANCES: u32 = 13;

/// The export target of the third position.
const THIRD_POSITION: u32 = 14;

/// The last position export target.
const LAST_POSITION: u32 = 16;

/// The export target of a mesh program's primitive.
const PRIMITIVE: u32 = 20;

/// The export target of parameter 0.
const FIRST_PARAMETER: u32 = 32;

/// The export target of the last parameter.
const LAST_PARAMETER: u32 = 63;

/// `PA_CL_VS_OUT_CNTL`'s enable of the miscellaneous position vector.
const MISC_VECTOR: u32 = 1 << 21;

/// `PA_CL_VS_OUT_CNTL`'s enable of the first four distances in position 1.
const FIRST_DISTANCES: u32 = 1 << 22;

/// `PA_CL_VS_OUT_CNTL`'s enable of distances 4 to 7.
const SECOND_DISTANCES: u32 = 1 << 23;

/// An export's fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Export {
    /// The target.
    pub(super) target: u32,
    /// The channels written.
    pub(super) enabled: u32,
    /// The vector register of each channel.
    pub(super) sources: [u8; 4],
}

impl Export {
    /// The fields of `instruction`.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for the packed and valid-mask forms.
    pub(super) fn decode(instruction: &Instruction) -> Result<Self, Refusal> {
        let (first, second) = (instruction.words[0], instruction.words[1]);
        if bits(first, 10, 1) != 0 {
            return Err(Refusal::Feature("compressed exports"));
        }
        if bits(first, 12, 1) != 0 {
            return Err(Refusal::Feature(
                "valid-mask exports outside pixel programs",
            ));
        }
        Ok(Self {
            target: bits(first, 4, 6),
            enabled: bits(first, 0, 4),
            sources: [0, 8, 16, 24].map(|low| byte(second, low, 8)),
        })
    }

    /// The channels written, in order.
    pub(super) fn channels(self) -> impl Iterator<Item = u8> {
        (0..4_u8).filter(move |&channel| self.enabled >> channel & 1 != 0)
    }
}

/// Channels of an export and where they go.
type Channels = Vec<(u8, Place)>;

/// When a lane's half writes an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Exporting {
    /// Always.
    Always,
    /// Never.
    Never,
    /// Where the condition holds.
    When(Value),
}

/// What a parameter export writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Parameter {
    /// The parameter's number.
    number: u8,
    /// Where each of its four dwords goes, if anywhere.
    dwords: [Option<Place>; 4],
}

/// A distance exported, to check the rasteriser's against the pixel
/// program's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Distance {
    /// The half of the lane exporting it.
    half: u8,
    /// The combined distance.
    index: usize,
    /// Its bits.
    value: Value,
    /// The condition the lane exported it under, unless always.
    condition: Option<Value>,
}

/// Where a vertex or mesh program's exports go, and the distances they
/// wrote.
#[derive(Debug, Clone, Default)]
pub(super) struct Exports {
    /// The parameters.
    parameters: Vec<Parameter>,
    /// Where each of the first four combined distances goes.
    distances: [Option<Place>; 4],
    /// `PA_CL_VS_OUT_CNTL`.
    control: u32,
    /// The distances position 1 exported.
    rasterised: Vec<Distance>,
    /// The distances parameters exported.
    passed: Vec<Distance>,
}

/// Where each combined distance `PA_CL_VS_OUT_CNTL` value `control`
/// enables goes among `outputs`: the clip distances, or the cull ones, in
/// the order of their semantic indices and columns.
///
/// # Errors
///
/// Returns a [`Refusal`] for distances not translated yet or the signature
/// lacks.
fn distance_places(outputs: &[Element], control: u32) -> Result<[Option<Place>; 4], Refusal> {
    let (clip, cull) = (control & 0xFF, control >> 8 & 0xFF);
    let mut places = [None; 4];
    if clip == 0 && cull == 0 {
        return Ok(places);
    }
    if clip != 0 && cull != 0 {
        return Err(Refusal::Feature("clip and cull distances together"));
    }
    let (semantic, enabled) = if clip == 0 {
        (Semantic::CullDistance, cull)
    } else {
        (Semantic::ClipDistance, clip)
    };
    if enabled > 0xF || enabled & (enabled + 1) != 0 || control & SECOND_DISTANCES != 0 {
        return Err(Refusal::Feature("distances other than the first ones"));
    }
    let mut elements: Vec<(u32, &Element)> = (0_u32..)
        .zip(outputs)
        .filter(|(_, element)| element.semantic == semantic)
        .collect();
    elements.sort_by_key(|(_, element)| element.index);
    let components = elements.iter().flat_map(|&(element, found)| {
        (0..found.columns).map(move |column| Place { element, column })
    });
    for (slot, place) in places
        .iter_mut()
        .take(enabled.count_ones() as usize)
        .zip(components)
    {
        *slot = Some(place);
    }
    if places.iter().filter(|place| place.is_some()).count() != enabled.count_ones() as usize {
        return Err(Refusal::Feature("a distance the signature lacks"));
    }
    Ok(places)
}

/// The parameter of stage data output `output` among `outputs`, the PC
/// signature, made from the console's `console`; `named` holds the rows
/// outputs name and `claimed` the partner rows already taken.
///
/// # Errors
///
/// Returns a [`Refusal`] for outputs not translated yet.
fn parameter(
    output: Output,
    outputs: &[Element],
    console: &Signature,
    named: &[u8],
    claimed: &mut Vec<u32>,
) -> Result<Parameter, Refusal> {
    if !matches!(
        output.usage,
        Usage::Generic | Usage::ClipDistance | Usage::CullDistance
    ) {
        return Err(Refusal::Feature(
            "an output the stage data does not describe",
        ));
    }
    if output.parameter > 31 {
        return Err(Refusal::Feature("per-primitive parameters"));
    }
    let row = u32::from(output.row);
    let mut dwords = [None; 4];
    if output.packed {
        let first = io::row_dwords(outputs, row);
        let partner = console
            .elements
            .iter()
            .filter(|element| io::is_half(element))
            .filter_map(|element| element.register)
            .filter(|&register| {
                register > row
                    && !claimed.contains(&register)
                    && u8::try_from(register).is_ok_and(|register| !named.contains(&register))
            })
            .min();
        if let Some(partner) = partner {
            claimed.push(partner);
        }
        for (dword, slot) in (0_u8..).zip(dwords.iter_mut()) {
            *slot = if dword < first {
                io::place(outputs, row, dword)
            } else {
                partner.and_then(|partner| io::place(outputs, partner, dword - first))
            };
        }
    } else {
        for (dword, slot) in (0_u8..).zip(dwords.iter_mut()) {
            *slot = io::place(outputs, row, dword);
        }
    }
    Ok(Parameter {
        number: output.parameter,
        dwords,
    })
}

impl Translator<'_> {
    /// Builds the PC output signature of a vertex or mesh program from the
    /// console's `console`, and where its exports go: its parameters as
    /// `outputs` describe them, its distances as `PA_CL_VS_OUT_CNTL` value
    /// `control` does.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for outputs not translated yet.
    pub(super) fn stage_outputs(
        &mut self,
        console: &Signature,
        outputs: &[Output],
        control: u32,
    ) -> Result<(), Refusal> {
        let mut elements = io::elements(console, Interpolation::Constant)?;
        let unpacked: Vec<u32> = outputs
            .iter()
            .filter(|output| output.half && !output.packed)
            .map(|output| u32::from(output.row))
            .collect();
        io::pack_halves(&mut elements, console, &unpacked)?;
        let named: Vec<u8> = outputs.iter().map(|output| output.row).collect();
        let mut ordered: Vec<Output> = outputs.to_vec();
        ordered.sort_by_key(|output| output.row);
        let mut claimed = Vec::new();
        let mut parameters: Vec<Parameter> = Vec::with_capacity(outputs.len());
        for output in ordered {
            let made = parameter(output, &elements, console, &named, &mut claimed)?;
            if parameters.iter().any(|other| other.number == made.number) {
                return Err(Refusal::Feature("a parameter two outputs name"));
            }
            parameters.push(made);
        }
        if control & MISC_VECTOR != 0 {
            return Err(Refusal::Feature("the miscellaneous position vector"));
        }
        self.exports = Exports {
            parameters,
            distances: distance_places(&elements, control)?,
            control,
            ..Exports::default()
        };
        self.interface.outputs = elements;
        Ok(())
    }

    /// When this lane's `half` exports: where active, and for a mesh
    /// program below the most vertices, or the most primitives with
    /// `primitive`.
    pub(super) fn exporting(&mut self, half: u8, primitive: bool) -> Exporting {
        let active = if self.exec_full {
            None
        } else {
            let exec = self.scalar(if half == 0 { EXEC_LO } else { EXEC_HI });
            match self.module.int_value(exec) {
                Some(-1) => None,
                Some(0) => return Exporting::Never,
                _ => Some(self.active(half)),
            }
        };
        let limit = if self.kind == Kind::Mesh {
            self.mesh_limit(half, primitive)
        } else {
            None
        };
        match (active, limit) {
            (Some(active), Some(limit)) => Exporting::When(self.binary(Binary::And, active, limit)),
            (Some(condition), None) | (None, Some(condition)) => Exporting::When(condition),
            (None, None) => Exporting::Always,
        }
    }

    /// Runs `body` in the lanes `exporting` says export.
    pub(super) fn exported(&mut self, exporting: Exporting, body: impl FnOnce(&mut Self)) {
        match exporting {
            Exporting::Never => {}
            Exporting::Always => body(self),
            Exporting::When(condition) => self.guarded(condition, body),
        }
    }

    /// The halves whose exports reach the PC: both for mesh programs, whose
    /// lanes carry two console lanes, the first for vertex programs.
    fn export_halves(&self) -> u8 {
        if self.kind == Kind::Mesh {
            self.halves
        } else {
            1
        }
    }

    /// Stores the `i32` bits `value` to `place` of the outputs, for this
    /// lane's `half`.
    fn store_place(&mut self, place: Place, value: Value, half: u8) {
        if self.kind == Kind::Mesh {
            self.store_vertex_output(place, value, half);
        } else {
            self.store_output(place.element, place.column, value);
        }
    }

    /// Stores the channels of `export` to `places`, each lane's halves
    /// where active.
    fn store_channels(&mut self, export: &Export, places: &[(u8, Place)]) {
        for half in 0..self.export_halves() {
            let exporting = self.exporting(half, false);
            if exporting == Exporting::Never {
                continue;
            }
            let values: Vec<(Place, Value)> = places
                .iter()
                .map(|&(channel, place)| {
                    let register = export.sources[usize::from(channel)];
                    (place, self.vgpr(register, half))
                })
                .collect();
            self.exported(exporting, |translator| {
                for &(place, value) in &values {
                    translator.store_place(place, value, half);
                }
            });
        }
    }

    /// Lowers the instructions vertex and mesh programs have of their own:
    /// the fetch call, exports, and a mesh program's message and barriers;
    /// `None` for others.
    pub(super) fn lower_stage(
        &mut self,
        instruction: &Instruction,
        op: &Op,
    ) -> Option<Result<(), Refusal>> {
        match (self.kind, instruction.encoding) {
            (Kind::Vertex, Encoding::Sop1) if op.name == "s_swappc_b64" => {
                Some(self.fetch_call(instruction))
            }
            (Kind::Geometry, Encoding::Ds) => Some(self.geometry_data_share(instruction, op.name)),
            (Kind::Geometry, Encoding::Sopp) if op.name == "s_sendmsg" => {
                Some(self.geometry_message(instruction))
            }
            (Kind::Vertex, Encoding::Ds) if self.program.stage == Stage::Es => {
                Some(self.record_write(instruction, op.name))
            }
            (Kind::Vertex, Encoding::Sopp)
                if self.program.stage == Stage::Es && op.name == "s_barrier" =>
            {
                Some(Ok(()))
            }
            (Kind::Vertex, Encoding::Sop1)
                if self.program.stage == Stage::Es && op.name == "s_setpc_b64" =>
            {
                Some(self.next_half(instruction))
            }
            (Kind::Vertex | Kind::Mesh, Encoding::Exp) => Some(self.stage_export(instruction)),
            (Kind::Mesh, Encoding::Sopp) => self.mesh_control(instruction),
            _ => None,
        }
    }

    /// Lowers an export of a vertex or mesh program.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for targets and forms not translated yet.
    pub(super) fn stage_export(&mut self, instruction: &Instruction) -> Result<(), Refusal> {
        let export = Export::decode(instruction)?;
        match export.target {
            POSITION => self.export_position(&export),
            DISTANCES => self.export_distances(&export),
            PRIMITIVE if self.kind == Kind::Mesh => self.export_primitive(&export),
            FIRST_PARAMETER..=LAST_PARAMETER => {
                self.export_parameter(&export);
                Ok(())
            }
            THIRD_POSITION..=LAST_POSITION => {
                Err(Refusal::Feature("exports of a third position or more"))
            }
            _ => Err(Refusal::Feature(
                "this export target outside pixel programs",
            )),
        }
    }

    /// Lowers an export of the position.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] when the signature has no position.
    fn export_position(&mut self, export: &Export) -> Result<(), Refusal> {
        if export.enabled == 0 {
            return Ok(());
        }
        let element = io::find(&self.interface.outputs, Semantic::Position, 0)
            .ok_or(Refusal::Feature("a position the signature lacks"))?;
        let row = self
            .interface
            .outputs
            .get(element as usize)
            .and_then(|found| found.start)
            .map_or(0, |(row, _)| row);
        let places: Vec<(u8, Place)> = export
            .channels()
            .filter_map(|channel| {
                io::place(&self.interface.outputs, row, channel)
                    .filter(|place| place.element == element)
                    .map(|place| (channel, place))
            })
            .collect();
        self.store_channels(export, &places);
        Ok(())
    }

    /// The conditions and values of `export`'s channels in `places` for
    /// each half, as distances.
    fn distances_of(&mut self, export: &Export, places: &[(u8, Place)]) -> Vec<Distance> {
        let mut found = Vec::new();
        for half in 0..self.export_halves() {
            let condition = match self.exporting(half, false) {
                Exporting::Never => continue,
                Exporting::Always => None,
                Exporting::When(condition) => Some(condition),
            };
            for &(channel, place) in places {
                let Some(index) = self
                    .exports
                    .distances
                    .iter()
                    .position(|&distance| distance == Some(place))
                else {
                    continue;
                };
                let register = export.sources[usize::from(channel)];
                found.push(Distance {
                    half,
                    index,
                    value: self.vgpr(register, half),
                    condition,
                });
            }
        }
        found
    }

    /// Lowers an export of position 1, the distances the rasteriser clips
    /// and culls by.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] when `PA_CL_VS_OUT_CNTL` gives position 1
    /// nothing translated yet.
    fn export_distances(&mut self, export: &Export) -> Result<(), Refusal> {
        if self.exports.control & FIRST_DISTANCES == 0 {
            return Err(Refusal::Feature("a second position without distances"));
        }
        let places: Vec<(u8, Place)> = export
            .channels()
            .filter_map(|channel| {
                self.exports
                    .distances
                    .get(usize::from(channel))
                    .copied()
                    .flatten()
                    .map(|place| (channel, place))
            })
            .collect();
        let distances = self.distances_of(export, &places);
        self.exports.rasterised.extend(distances);
        self.store_channels(export, &places);
        Ok(())
    }

    /// Lowers an export of a parameter. One the stage data does not list
    /// reaches no pixel program and writes nothing; distances, which the
    /// PC passes from position 1, are kept to check they agree with it.
    fn export_parameter(&mut self, export: &Export) {
        let number = u8::try_from(export.target - FIRST_PARAMETER).unwrap_or(u8::MAX);
        let Some(parameter) = self
            .exports
            .parameters
            .iter()
            .find(|parameter| parameter.number == number)
            .copied()
        else {
            return;
        };
        let places: Vec<(u8, Place)> = export
            .channels()
            .filter_map(|channel| {
                parameter
                    .dwords
                    .get(usize::from(channel))
                    .copied()
                    .flatten()
                    .map(|place| (channel, place))
            })
            .collect();
        let (distances, values): (Channels, Channels) = places
            .into_iter()
            .partition(|(_, place)| self.exports.distances.contains(&Some(*place)));
        let passed = self.distances_of(export, &distances);
        self.exports.passed.extend(passed);
        self.store_channels(export, &values);
    }

    /// Checks that every distance a parameter passes to the pixel program
    /// is one position 1 gives the rasteriser, as the PC has one value for
    /// both.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] when they differ.
    pub(super) fn check_distances(&self) -> Result<(), Refusal> {
        let agree = self.exports.passed.iter().all(|passed| {
            self.exports.rasterised.iter().any(|rasterised| {
                (
                    rasterised.half,
                    rasterised.index,
                    rasterised.value,
                    rasterised.condition,
                ) == (passed.half, passed.index, passed.value, passed.condition)
            })
        });
        if agree {
            Ok(())
        } else {
            Err(Refusal::Feature(
                "distances the rasteriser and the pixel program see differently",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{distance_places, parameter};
    use crate::dxil::signature::Interpolation;
    use crate::native::{Output, Usage};
    use crate::signature::{Signature, SignatureElement};
    use crate::translate::io::{self, Place};

    /// A console element named `name` of `component` type and system value
    /// `system_value` at `register` with `mask`.
    fn console(
        name: &str,
        system_value: u32,
        component: u32,
        register: u32,
        mask: u8,
    ) -> SignatureElement {
        SignatureElement {
            stream: 0,
            name: String::from(name),
            index: 0,
            system_value,
            component,
            register: Some(register),
            mask,
            used: 0,
            precision: 0,
        }
    }

    /// A packed parameter takes its row's dwords, then its partner's: the
    /// next 16-bit row no output names, past rows of other kinds.
    #[test]
    fn packs_parameters() {
        let signature = Signature {
            elements: vec![
                console("SV_Position", 1, 3, 0, 0xF),
                console("COLOR", 0, 6, 1, 0b0011),
                console("TEXCOORD", 0, 3, 2, 0xF),
                console("TEXCOORD", 0, 6, 3, 0b0111),
                console("TEXCOORD", 0, 6, 4, 0b1111),
            ],
        };
        let mut outputs = io::elements(&signature, Interpolation::Constant).unwrap();
        io::pack_halves(&mut outputs, &signature, &[]).unwrap();
        let output = |row, parameter| Output {
            usage: Usage::Generic,
            row,
            parameter,
            half: true,
            packed: true,
        };
        let named = [1, 2, 4];
        let mut claimed = Vec::new();
        let packed = parameter(output(1, 0), &outputs, &signature, &named, &mut claimed).unwrap();
        let place = |element, column| Some(Place { element, column });
        assert_eq!(packed.dwords, [place(1, 0), place(3, 0), place(3, 1), None]);
        assert_eq!(claimed, [3]);
        let alone = parameter(output(4, 1), &outputs, &signature, &named, &mut claimed).unwrap();
        assert_eq!(alone.dwords, [place(4, 0), place(4, 1), None, None]);
    }

    /// Clip distances fill the combined distances the control enables, in
    /// order; clip and cull distances together are refused.
    #[test]
    fn places_distances() {
        let signature = Signature {
            elements: vec![
                console("SV_Position", 1, 3, 0, 0xF),
                console("SV_ClipDistance", 2, 3, 1, 0b0011),
            ],
        };
        let outputs = io::elements(&signature, Interpolation::Constant).unwrap();
        let places = distance_places(&outputs, 0x40_0003).unwrap();
        assert_eq!(
            places,
            [
                Some(Place {
                    element: 1,
                    column: 0
                }),
                Some(Place {
                    element: 1,
                    column: 1
                }),
                None,
                None
            ]
        );
        assert!(distance_places(&outputs, 0x40_0007).is_err());
        assert!(distance_places(&outputs, 0x40_0101).is_err());
        assert_eq!(distance_places(&outputs, 0).unwrap(), [None; 4]);
    }
}
