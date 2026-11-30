//! Vertex programs: the hardware vertex stage.
//!
//! The console starts a vertex wave with the user data in the first scalar
//! registers, the vertex's index in `v0` and, when `VGPR_COMP_CNT` asks for
//! it, the instance's in `v3`. A program with attributes then calls the
//! fetch program the console's driver makes (`s_swappc_b64 s[4:5], s[4:5]`),
//! which loads channel `k` of each attribute into the vector register the
//! stage data names plus `k`; the PC's input assembler loads them instead,
//! from the same input layout. Each PC lane is one console lane: the second
//! half a wave of 64 would carry never runs, as in a wave the console fills
//! only partly.

use std::collections::HashMap;

use super::io;
use super::memory::CODE_SLOT;
use super::reduce::GroupRead;
use super::{EXEC_HI, EXEC_LO, Refusal, Translator, vgpr_variable};
use crate::dxil::Binary;
use crate::dxil::signature::{Component, Element, Interpolation, Semantic};
use crate::isa::{Instruction, bits, byte, half};
use crate::native::{Stage, StageIo, Vertex};
use crate::signature::Signatures;

/// The scalar registers of the fetch program's address, which the call
/// leaves the return address in.
const FETCH_ADDRESS: u8 = 4;

/// The fetch program's address in the first half of a merged stage.
const MERGED_FETCH_ADDRESS: u8 = 12;

/// The first user-data register of a merged stage.
pub(super) const MERGED_USER_DATA: u8 = 8;

/// The register of a merged stage's wave information: its first half's
/// lanes in bits 7..0, its second half's in 15..8, the wave's index in its
/// group in 27..24.
pub(super) const MERGED_WAVE_INFO: u8 = 3;

/// The registers holding the address a merged stage's first half jumps to
/// its second half with.
const NEXT_HALF: u8 = 6;

/// The vector register of the vertex's index in a merged stage.
const MERGED_VERTEX_INDEX: u8 = 5;

/// The vector register of the instance's index in a merged stage.
const MERGED_INSTANCE_INDEX: u8 = 8;

/// The wave information a vertex of an export program runs with: a wave of
/// 32 vertices, the first of its group. Which lane and wave a vertex gets
/// is the hardware's choice, so no program's results hang on it.
const EXPORT_WAVE: u32 = 32;

/// The source field values of inline integers 0 to 31: lanes of the first
/// half.
const LOW_LANES: std::ops::RangeInclusive<u16> = 128..=159;

impl Translator<'_> {
    /// Builds the PC signatures of a vertex program from the console's,
    /// with the vertex and instance indices its first registers need.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for inputs and outputs not translated yet.
    pub(super) fn vertex_interface(
        &mut self,
        signatures: &Signatures,
        vertex: &Vertex,
    ) -> Result<(), Refusal> {
        self.vertex_inputs(signatures, vertex)?;
        self.stage_outputs(&signatures.output, &vertex.outputs, vertex.clip_control)
    }

    /// Builds the PC signatures of an export program, the first half of a
    /// merged stage: its inputs as a vertex program's, and its outputs the
    /// vertex records it writes for the geometry program.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for inputs and outputs not translated yet.
    pub(super) fn export_interface(
        &mut self,
        signatures: &Signatures,
        vertex: &Vertex,
    ) -> Result<(), Refusal> {
        self.vertex_inputs(signatures, vertex)?;
        if signatures.output.elements.iter().any(io::is_half)
            || vertex
                .outputs
                .iter()
                .any(|output| output.half || output.packed)
        {
            return Err(Refusal::Feature("16-bit vertex records"));
        }
        self.interface.outputs = io::elements(&signatures.output, Interpolation::Constant)?;
        Ok(())
    }

    /// Builds the PC input signature of a vertex or export program from the
    /// console's, with the vertex and instance indices it starts with.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for inputs not translated yet.
    fn vertex_inputs(&mut self, signatures: &Signatures, vertex: &Vertex) -> Result<(), Refusal> {
        let mut inputs = io::input_elements(&signatures.input)?;
        let mut wanted = vec![(Semantic::VertexId, "SV_VertexID")];
        if vertex.vgpr_components >= 3 {
            wanted.push((Semantic::InstanceId, "SV_InstanceID"));
        }
        for (semantic, name) in wanted {
            if io::find(&inputs, semantic, 0).is_some() {
                continue;
            }
            let row = io::free_row(&inputs);
            inputs.push(Element {
                name: String::from(name),
                index: 0,
                semantic,
                component: Component::U32,
                interpolation: Interpolation::Undefined,
                rows: 1,
                columns: 1,
                start: Some((row, 0)),
                used: 0,
            });
        }
        self.interface.inputs = inputs;
        Ok(())
    }

    /// The prologue of a vertex program: the context, user data, the
    /// vertex and instance indices, and every lane as the mask.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for starting states not translated yet.
    pub(super) fn vertex_prologue(&mut self, vertex: &Vertex) -> Result<(), Refusal> {
        if !vertex.fetch && !vertex.inputs.is_empty() {
            return Err(Refusal::Feature("attributes without a fetch call"));
        }
        self.ssa.seal(&mut self.module, self.block);
        self.common_prologue();
        self.user_data(vertex.user_sgprs);
        let mut indices = vec![(0, Semantic::VertexId)];
        if vertex.vgpr_components >= 3 {
            indices.push((3, Semantic::InstanceId));
        }
        for (register, semantic) in indices {
            let element = io::find(&self.interface.inputs, semantic, 0)
                .ok_or(Refusal::Feature("the vertex and instance indices"))?;
            let value = self.load_input(element, 0);
            for half in 0..self.halves {
                self.write(vgpr_variable(register, half), value);
            }
        }
        let yes = self.module.bool(true);
        let every = self.ballot(yes);
        self.present = Some(every);
        self.set_scalar(EXEC_LO, every);
        let zero = self.int(0);
        self.set_scalar(EXEC_HI, zero);
        self.lower_only = true;
        self.exec_full = true;
        self.active = [None, None];
        Ok(())
    }

    /// The prologue of an export program, the first half of a merged
    /// stage: the context, user data from `s8`, the wave information, the
    /// address of the second half, the vertex and instance indices, and
    /// every lane as the mask.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for starting states not translated yet.
    pub(super) fn export_prologue(&mut self, vertex: &Vertex) -> Result<(), Refusal> {
        if !vertex.fetch && !vertex.inputs.is_empty() {
            return Err(Refusal::Feature("attributes without a fetch call"));
        }
        self.ssa.seal(&mut self.module, self.block);
        self.common_prologue();
        let zero = self.int(0);
        for register in 0..MERGED_USER_DATA {
            self.set_scalar(register, zero);
        }
        for register in 0..vertex.user_sgprs {
            let value = self.context_dword(u32::from(register));
            self.set_scalar(MERGED_USER_DATA.wrapping_add(register), value);
        }
        let wave = self.int(EXPORT_WAVE);
        self.set_scalar(MERGED_WAVE_INFO, wave);
        let next = [
            self.context_dword(CODE_SLOT),
            self.context_dword(CODE_SLOT + 1),
        ];
        self.set_scalar(NEXT_HALF, next[0]);
        self.set_scalar(NEXT_HALF + 1, next[1]);
        self.next_half = Some(next);
        let mut indices = vec![(MERGED_VERTEX_INDEX, Semantic::VertexId)];
        if vertex.vgpr_components >= 3 {
            indices.push((MERGED_INSTANCE_INDEX, Semantic::InstanceId));
        }
        for (register, semantic) in indices {
            let element = io::find(&self.interface.inputs, semantic, 0)
                .ok_or(Refusal::Feature("the vertex and instance indices"))?;
            let value = self.load_input(element, 0);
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
        Ok(())
    }

    /// Lowers an export program's write of its vertex record to the data
    /// share: the record of the vertex's lane starts at the lane's slots,
    /// each 16 bytes, and each dword lands in the output whose row the
    /// outputs table gives its slot.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for other data share operations, writes under
    /// part of the lanes or at addresses not known, and dwords no output
    /// takes.
    pub(super) fn record_write(
        &mut self,
        instruction: &Instruction,
        name: &'static str,
    ) -> Result<(), Refusal> {
        let (first, second) = (instruction.words[0], instruction.words[1]);
        let (offset0, offset1) = (bits(first, 0, 8), bits(first, 8, 8));
        let data = [byte(second, 8, 8), byte(second, 16, 8)];
        let pieces: Vec<(u32, u8, u8)> = match name {
            "ds_write_b32" => vec![(offset0 | offset1 << 8, data[0], 1)],
            "ds_write_b64" => vec![(offset0 | offset1 << 8, data[0], 2)],
            "ds_write_b96" => vec![(offset0 | offset1 << 8, data[0], 3)],
            "ds_write_b128" => vec![(offset0 | offset1 << 8, data[0], 4)],
            "ds_write2_b32" => vec![(offset0 * 4, data[0], 1), (offset1 * 4, data[1], 1)],
            "ds_write2_b64" => vec![(offset0 * 8, data[0], 2), (offset1 * 8, data[1], 2)],
            _ => return Err(Refusal::Opcode(name)),
        };
        let lanes = [self.scalar(EXEC_LO), self.scalar(EXEC_HI)];
        if lanes.map(|mask| self.module.int_value(mask)) != [Some(-1), Some(0)] {
            return Err(Refusal::Feature("vertex records written by part of a wave"));
        }
        let address = self.vgpr(byte(second, 0, 8), 0);
        let base = self
            .module
            .int_value(address)
            .and_then(|value| u32::try_from(value & 0xFFFF_FFFF).ok())
            .ok_or(Refusal::Feature("vertex records at addresses not known"))?;
        let slots: Vec<(u32, u8)> = match &self.program.io {
            StageIo::Vertex(vertex) => vertex
                .outputs
                .iter()
                .map(|output| (u32::from(output.parameter), output.row))
                .collect(),
            _ => Vec::new(),
        };
        for (offset, register, dwords) in pieces {
            for step in 0..dwords {
                let at = base.wrapping_add(offset).wrapping_add(4 * u32::from(step));
                let row = slots
                    .iter()
                    .find(|&&(slot, _)| slot == at / 16)
                    .map(|&(_, row)| row);
                let place = row
                    .filter(|_| at.is_multiple_of(4))
                    .and_then(|row| {
                        let column = u8::try_from(at % 16 / 4).unwrap_or(0);
                        io::place(&self.interface.outputs, u32::from(row), column)
                    })
                    .ok_or(Refusal::Feature("vertex record dwords no output takes"))?;
                let value = self.vgpr(register.wrapping_add(step), 0);
                self.store_output(place.element, place.column, value);
            }
        }
        Ok(())
    }

    /// Lowers an export program's jump to the geometry program that follows
    /// it in the merged stage, which ends the PC program.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for jumps anywhere else.
    pub(super) fn next_half(&mut self, instruction: &Instruction) -> Result<(), Refusal> {
        let source = byte(instruction.words[0], 0, 8);
        let target = [self.scalar(source), self.scalar(source.wrapping_add(1))];
        if Some(target) == self.next_half {
            Ok(())
        } else {
            Err(Refusal::Opcode("s_setpc_b64"))
        }
    }

    /// Lowers the call of the fetch program: its attributes loaded into
    /// their registers, and the return address in the call's pair.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for calls other than the fetch program's.
    pub(super) fn fetch_call(&mut self, instruction: &Instruction) -> Result<(), Refusal> {
        let word = instruction.words[0];
        let fetch = match &self.program.io {
            StageIo::Vertex(vertex) if vertex.fetch => Some(vertex.inputs.clone()),
            _ => None,
        };
        let pair = if self.program.stage == Stage::Es {
            MERGED_FETCH_ADDRESS
        } else {
            FETCH_ADDRESS
        };
        let (Some(inputs), true) = (fetch, [byte(word, 16, 7), byte(word, 0, 8)] == [pair; 2])
        else {
            return Err(Refusal::Opcode("s_swappc_b64"));
        };
        for input in inputs {
            for channel in (0..4).filter(|&channel| input.mask >> channel & 1 != 0) {
                let place = io::place(&self.interface.inputs, u32::from(input.row), channel)
                    .ok_or(Refusal::Feature("an attribute the signature lacks"))?;
                let value = self.load_input(place.element, place.column);
                let register = input.vgpr.wrapping_add(channel);
                for half in 0..self.halves {
                    self.write(vgpr_variable(register, half), value);
                }
                self.forget_slots(register);
            }
        }
        let low = self.context_dword(CODE_SLOT);
        let high = self.context_dword(CODE_SLOT + 1);
        let base = self.join(low, high);
        let next = self.long(instruction.next() as u64);
        let address = self.binary(Binary::Add, base, next);
        self.set_scalar_pair(pair, address);
        Ok(())
    }
}

/// Checks that a vertex program's lanes read no lane of the half of a wave
/// of 64 that never runs: `v_readlane_b32` takes an inline lane below 32,
/// but in the compiler's reductions, `reductions`, whose upper lanes hold
/// the identity the console's would.
///
/// # Errors
///
/// Returns a [`Refusal`] for reads of other lanes.
pub(super) fn check_lanes(
    instructions: &[Instruction],
    reductions: &HashMap<u32, GroupRead>,
) -> Result<(), Refusal> {
    for instruction in instructions {
        let name = instruction.name();
        let reads_high = match name {
            "v_readlane_b32" => {
                !LOW_LANES.contains(&half(instruction.words[1], 9, 9))
                    && !reductions.contains_key(&instruction.offset)
            }
            "ds_bpermute_b32" | "ds_permute_b32" => true,
            _ => false,
        };
        if reads_high {
            return Err(Refusal::Feature("reads of lanes a vertex wave of 32 lacks"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::check_lanes;
    use crate::container::{Container, Tag};
    use crate::dxil::container::Kind;
    use crate::isa::{Encoding, decode};
    use crate::native::{Output, PixelInput, Program, Stage, StageIo, Usage, Vertex, VertexInput};
    use crate::signature::{Signature, SignatureElement, Signatures};
    use crate::translate::geometry::tests::{geometry_program, geometry_words};
    use crate::translate::run::{
        DPP8, LITERAL, dpp8, ds, inline, ordered_pixel, plain_pixel, sop1, sop2, sopc, sopp, v,
        vop1, vop3,
    };
    use crate::translate::{ORDERED_SPACE, ORDERED_SPACES, Refusal, Translation, translate};

    /// `s_swappc_b64 s[4:5], s[4:5]`: the call of the fetch program.
    const FETCH: u32 = 0xBE84_2104;

    /// `s_endpgm`.
    const END: u32 = 0xBF81_0000;

    /// An export of `registers` to `target` with `done`.
    fn export(target: u32, registers: [u32; 4], done: bool) -> [u32; 2] {
        let [x, y, z, w] = registers;
        [
            0xF800_000F | u32::from(done) << 11 | target << 4,
            w << 24 | z << 16 | y << 8 | x,
        ]
    }

    /// A console element named `name` of system value `system_value` and
    /// `component` type at `register` with `mask`.
    fn element(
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
            used: mask,
            precision: 0,
        }
    }

    /// A vertex program of `words` loading a float4 attribute into `v4` to
    /// `v7`, with `outputs` and `PA_CL_VS_OUT_CNTL` value `control`.
    fn program(words: &[u32], outputs: Vec<Output>, control: u32) -> Program {
        Program {
            stage: Stage::Vs,
            wave64: true,
            vgprs: 16,
            sgprs: 16,
            lds_bytes: 0,
            layout: Vec::new(),
            bindings: Vec::new(),
            io: StageIo::Vertex(Vertex {
                inputs: vec![VertexInput {
                    usage: Usage::Generic,
                    row: 0,
                    mask: 0xF,
                    vgpr: 4,
                }],
                outputs,
                user_sgprs: 6,
                fetch: true,
                vgpr_components: 3,
                clip_control: control,
            }),
            code: words.iter().flat_map(|word| word.to_le_bytes()).collect(),
        }
    }

    /// An output of `usage` at `row` for `parameter`, packed 16-bit with
    /// `packed`.
    fn output(usage: Usage, row: u8, parameter: u8, packed: bool) -> Output {
        Output {
            usage,
            row,
            parameter,
            half: packed,
            packed,
        }
    }

    /// The names and masks of a container's signature part `tag`.
    fn part(container: &[u8], tag: Tag) -> Vec<(String, u8)> {
        let parsed = Container::parse(container).unwrap();
        Signature::parse(parsed.part(tag).unwrap())
            .unwrap()
            .elements
            .into_iter()
            .map(|element| (element.name, element.mask))
            .collect()
    }

    /// The attribute the fetch call loads reaches the position and a
    /// parameter; the vertex and instance indices join the inputs, and the
    /// runtime's validator takes the program.
    #[test]
    fn translates_a_vertex_program() {
        let translation = passthrough();
        assert_eq!(translation.kind, Kind::Vertex);
        assert_eq!(
            part(&translation.container, Tag::ISG1),
            [
                (String::from("POSITION"), 0xF),
                (String::from("SV_VertexID"), 1),
                (String::from("SV_InstanceID"), 1)
            ]
        );
        if let Some(verdict) = ravana_d3d::validate_dxil(&translation.container) {
            assert_eq!(verdict, Ok(()));
        }
    }

    /// The driver takes the program in a pipeline with a pixel program, one
    /// writing through rasterizer ordered views in an ordered section too,
    /// under a root signature with the table of ordered views as the PC's.
    /// Skipped without a Direct3D 12 device.
    #[test]
    fn builds_a_pipeline() {
        let Ok(gpu) = ravana_d3d::Gpu::new() else {
            return;
        };
        let inputs = [ravana_d3d::VertexInput {
            name: String::from("POSITION"),
            index: 0,
            kind: ravana_d3d::InputKind::Float,
            columns: 4,
        }];
        let parameters = [
            ravana_d3d::RootParameter::Cbv(0),
            ravana_d3d::RootParameter::HeapViews {
                first: ORDERED_SPACE,
                count: ORDERED_SPACES,
            },
        ];
        for pixel in [plain_pixel(), ordered_pixel()] {
            ravana_d3d::GraphicsProgram::vertex(
                &gpu,
                &passthrough().container,
                &pixel,
                &inputs,
                &parameters,
                true,
            )
            .unwrap();
        }
    }

    /// A read of a lane of the half a vertex wave of 32 lacks is refused;
    /// one of the half it has is not.
    #[test]
    fn checks_lanes_read() {
        let opcode = Encoding::Vop3
            .table()
            .iter()
            .position(|op| op.is_some_and(|op| op.name == "v_readlane_b32"))
            .unwrap();
        let read = |lane: u32| {
            let words = [
                0xD400_0002 | u32::try_from(opcode).unwrap() << 16,
                0x101 | lane << 9,
            ];
            let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
            check_lanes(&decode(&code).unwrap(), &std::collections::HashMap::new())
        };
        assert_eq!(read(0x80), Ok(()));
        assert!(read(0x80 + 32).is_err());
    }

    /// A move between lanes translates in a vertex program while only the
    /// vertices are enabled, lanes the PC does not run reading as inactive,
    /// and is refused with every lane enabled outside the compiler's
    /// reductions, as a lane the PC does not run has no value.
    #[test]
    fn moves_between_lanes_that_run() {
        let code = |enable: bool| {
            let mut words = vec![FETCH];
            if enable {
                words.push(0xBE80_25C1);
            }
            words.extend([
                vop1("v_mov_b32", 8, DPP8),
                dpp8(4, [1, 0, 3, 2, 5, 4, 7, 6]),
            ]);
            words.extend(export(12, [8, 5, 6, 7], true));
            words.push(END);
            words
        };
        let signatures = Signatures {
            input: Signature {
                elements: vec![element("POSITION", 0, 3, 0, 0xF)],
            },
            output: Signature {
                elements: vec![element("SV_Position", 1, 3, 0, 0xF)],
            },
            primitive: Signature::default(),
        };
        let translation = translate(&program(&code(false), Vec::new(), 0), &signatures).unwrap();
        if let Some(verdict) = ravana_d3d::validate_dxil(&translation.container) {
            assert_eq!(verdict, Ok(()));
        }
        assert_eq!(
            translate(&program(&code(true), Vec::new(), 0), &signatures),
            Err(Refusal::Feature(
                "reads of other lanes with every lane enabled, outside reductions, in partly filled waves"
            ))
        );
    }

    /// The console signature of a position, four 16-bit values and two
    /// more, which pack into one parameter.
    fn packed_signature() -> Signature {
        Signature {
            elements: vec![
                element("SV_Position", 1, 3, 0, 0xF),
                element("COLOR", 0, 6, 1, 0xF),
                element("TEXCOORD", 0, 6, 2, 0x3),
            ],
        }
    }

    /// A vertex program exporting all four dwords of a packed parameter
    /// links with a pixel program reading the last, which lies past both
    /// registers' own dwords, and the driver takes the pipeline. Skipped
    /// without a Direct3D 12 device.
    #[test]
    fn links_packed_parameters() {
        let mut words = vec![FETCH];
        words.extend(export(12, [4, 5, 6, 7], true));
        words.extend(export(32, [4, 5, 6, 7], false));
        words.push(END);
        let signatures = Signatures {
            input: Signature {
                elements: vec![element("POSITION", 0, 3, 0, 0xF)],
            },
            output: packed_signature(),
            primitive: Signature::default(),
        };
        let outputs = vec![output(Usage::Generic, 1, 0, true)];
        let vertex = translate(&program(&words, outputs, 0), &signatures).unwrap();
        assert_eq!(
            part(&vertex.container, Tag::OSG1),
            [
                (String::from("SV_Position"), 0xF),
                (String::from("COLOR"), 0x3),
                (String::from("TEXCOORD"), 0x3)
            ]
        );
        let slot = 0x100 | 3 << 6;
        let mut code = vop3("v_interp_p1ll_f16", 2, [slot, v(0), 0], 0).to_vec();
        code.extend(vop3("v_interp_p2_f16", 3, [slot, v(1), v(2)], 0));
        code.extend([0xF800_180F, 0x0303_0302, END]);
        let target = element("SV_Target", 64, 3, 0, 0xF);
        let pixel = Program {
            stage: Stage::Ps,
            wave64: false,
            vgprs: 8,
            sgprs: 8,
            lds_bytes: 0,
            layout: Vec::new(),
            bindings: Vec::new(),
            io: StageIo::Pixel {
                inputs: vec![PixelInput {
                    usage: Usage::Generic,
                    row: 1,
                    mask: 3,
                    attribute: 0,
                    flat: false,
                    half: true,
                    packed: true,
                    second_row: 2,
                }],
                input_address: 2,
                shader_control: 0,
                patches: Vec::new(),
            },
            code: code.iter().flat_map(|word| word.to_le_bytes()).collect(),
        };
        let reading = Signatures {
            input: packed_signature(),
            output: Signature {
                elements: vec![target],
            },
            primitive: Signature::default(),
        };
        let pixel = translate(&pixel, &reading).unwrap();
        for container in [&vertex.container, &pixel.container] {
            if let Some(verdict) = ravana_d3d::validate_dxil(container) {
                assert_eq!(verdict, Ok(()));
            }
        }
        let Ok(gpu) = ravana_d3d::Gpu::new() else {
            return;
        };
        let inputs = [ravana_d3d::VertexInput {
            name: String::from("POSITION"),
            index: 0,
            kind: ravana_d3d::InputKind::Float,
            columns: 4,
        }];
        ravana_d3d::GraphicsProgram::vertex(
            &gpu,
            &vertex.container,
            &pixel.container,
            &inputs,
            &[ravana_d3d::RootParameter::Cbv(0)],
            true,
        )
        .unwrap();
    }

    /// A program passing its attribute to the position and a parameter.
    fn passthrough() -> Translation {
        let mut words = vec![FETCH];
        words.extend(export(12, [4, 5, 6, 7], true));
        words.extend(export(32, [7, 6, 5, 4], false));
        words.push(END);
        let signatures = Signatures {
            input: Signature {
                elements: vec![element("POSITION", 0, 3, 0, 0xF)],
            },
            output: Signature {
                elements: vec![
                    element("SV_Position", 1, 3, 0, 0xF),
                    element("TEXCOORD", 0, 3, 1, 0xF),
                ],
            },
            primitive: Signature::default(),
        };
        let outputs = vec![output(Usage::Generic, 1, 0, false)];
        translate(&program(&words, outputs, 0), &signatures).unwrap()
    }

    /// Packed 16-bit registers take a column a dword, clip distances come
    /// from position 1, and a parameter passing other distances is
    /// refused.
    #[test]
    fn exports_halves_and_distances() {
        let code = |clip: [u32; 4]| {
            let mut words = vec![FETCH];
            words.extend(export(12, [4, 5, 6, 7], false));
            words.extend(export(13, [6, 7, 4, 5], true));
            words.extend(export(32, [4, 5, 6, 7], false));
            words.extend(export(33, clip, false));
            words.push(END);
            words
        };
        let signatures = Signatures {
            input: Signature {
                elements: vec![element("POSITION", 0, 3, 0, 0xF)],
            },
            output: Signature {
                elements: vec![
                    element("SV_Position", 1, 3, 0, 0xF),
                    element("COLOR", 0, 6, 1, 0xF),
                    element("TEXCOORD", 0, 6, 2, 0x7),
                    element("SV_ClipDistance", 2, 3, 3, 0x3),
                ],
            },
            primitive: Signature::default(),
        };
        let outputs = vec![
            output(Usage::Generic, 1, 0, true),
            output(Usage::ClipDistance, 3, 1, false),
        ];
        let same = program(&code([6, 7, 4, 5]), outputs.clone(), 0x40_0003);
        let translation = translate(&same, &signatures).unwrap();
        assert_eq!(
            part(&translation.container, Tag::OSG1),
            [
                (String::from("SV_Position"), 0xF),
                (String::from("COLOR"), 0x3),
                (String::from("TEXCOORD"), 0x3),
                (String::from("SV_ClipDistance"), 0x3)
            ]
        );
        if let Some(verdict) = ravana_d3d::validate_dxil(&translation.container) {
            assert_eq!(verdict, Ok(()));
        }
        let other = program(&code([7, 6, 4, 5]), outputs, 0x40_0003);
        assert_eq!(
            translate(&other, &signatures),
            Err(Refusal::Feature(
                "distances the rasteriser and the pixel program see differently"
            ))
        );
    }

    /// The first half of a merged stage as the console's compiler makes it:
    /// lanes from the wave information, the fetch call, the vertex record
    /// at the lane's slot of the data share written with `writes`, then the
    /// barrier and the jump to the second half saved from `s[6:7]` to
    /// `s[24:25]`.
    fn export_words(writes: &[[u32; 2]]) -> Vec<u32> {
        let mut words = vec![
            sop2("s_bfe_i32", 23, 3, LITERAL),
            0x8_0000,
            sop2("s_bfm_b64", 126, 23, inline(0)),
            sopc("s_cmp_eq_u32", 23, inline(64)),
            sop2("s_cselect_b64", 126, inline(-1), 126),
            sop1("s_swappc_b64", 12, 12),
            sop1("s_mov_b64", 24, 6),
            sop2("s_bfe_u32", 6, 3, LITERAL),
            0x4_0018,
            sop2("s_lshl_b32", 6, 6, inline(11)),
        ];
        words.extend(vop3("v_mbcnt_lo_u32_b32", 8, [inline(-1), inline(0), 0], 0));
        words.extend(vop3("v_mbcnt_hi_u32_b32", 8, [inline(-1), v(8), 0], 0));
        words.extend(vop3("v_mad_u32_u24", 15, [v(8), inline(32), 6], 0));
        for write in writes {
            words.extend(write);
        }
        words.extend([sopp("s_barrier", 0), sop1("s_setpc_b64", 0, 24)]);
        words
    }

    /// An export program of `words` whose fetch call loads a float4 position
    /// into `v9` to `v12` and two texture coordinates into `v13` and `v14`,
    /// its records holding the position at slot 0 and the coordinates at 1.
    fn export_program(words: &[u32]) -> Program {
        let input = |row, mask, vgpr| VertexInput {
            usage: Usage::Generic,
            row,
            mask,
            vgpr,
        };
        let slot = |row, parameter| Output {
            usage: Usage::Generic,
            row,
            parameter,
            half: false,
            packed: false,
        };
        Program {
            stage: Stage::Es,
            wave64: true,
            vgprs: 16,
            sgprs: 32,
            lds_bytes: 0,
            layout: Vec::new(),
            bindings: Vec::new(),
            io: StageIo::Vertex(Vertex {
                inputs: vec![input(0, 0xF, 9), input(1, 0x3, 13)],
                outputs: vec![slot(0, 0), slot(1, 1)],
                user_sgprs: 4,
                fetch: true,
                vgpr_components: 0,
                clip_control: 0,
            }),
            code: words.iter().flat_map(|word| word.to_le_bytes()).collect(),
        }
    }

    /// The console signatures of [`export_program`].
    fn export_signatures() -> Signatures {
        Signatures {
            input: Signature {
                elements: vec![
                    element("POSITION", 0, 3, 0, 0xF),
                    element("TEXCOORD", 0, 3, 1, 0x3),
                ],
            },
            output: Signature {
                elements: vec![
                    element("SV_Position", 1, 3, 0, 0xF),
                    element("TEXCOORD", 0, 3, 1, 0x3),
                ],
            },
            ..Signatures::default()
        }
    }

    /// An export program's vertex record becomes its outputs, the jump to
    /// the second half ends it, and the runtime's validator and driver take
    /// it in a pipeline; records at addresses not known and jumps elsewhere
    /// are refused.
    #[test]
    fn translates_export_programs() {
        let record = [
            ds("ds_write2_b64", 15, [9, 11], 0, 0x0100),
            ds("ds_write_b64", 15, [13, 0], 0, 16),
        ];
        let program = export_program(&export_words(&record));
        let translation = translate(&program, &export_signatures()).unwrap();
        assert_eq!(translation.kind, Kind::Vertex);
        assert_eq!(
            part(&translation.container, Tag::OSG1),
            [
                (String::from("SV_Position"), 0xF),
                (String::from("TEXCOORD"), 0x3)
            ]
        );
        if let Some(verdict) = ravana_d3d::validate_dxil(&translation.container) {
            assert_eq!(verdict, Ok(()));
        }
        let unknown = [ds("ds_write_b64", 5, [13, 0], 0, 16)];
        assert_eq!(
            translate(
                &export_program(&export_words(&unknown)),
                &export_signatures()
            ),
            Err(Refusal::Feature("vertex records at addresses not known"))
        );
        let mut elsewhere = export_words(&record);
        if let Some(last) = elsewhere.last_mut() {
            *last = sop1("s_setpc_b64", 0, 12);
        }
        assert_eq!(
            translate(&export_program(&elsewhere), &export_signatures()),
            Err(Refusal::Opcode("s_setpc_b64"))
        );
        let Ok(gpu) = ravana_d3d::Gpu::new() else {
            return;
        };
        let inputs =
            [("POSITION", 4), ("TEXCOORD", 2)].map(|(name, columns)| ravana_d3d::VertexInput {
                name: String::from(name),
                index: 0,
                kind: ravana_d3d::InputKind::Float,
                columns,
            });
        ravana_d3d::GraphicsProgram::vertex(
            &gpu,
            &translation.container,
            &plain_pixel(),
            &inputs,
            &[ravana_d3d::RootParameter::Cbv(0)],
            true,
        )
        .unwrap();
    }

    /// The halves of a merged stage make a PC pipeline of vertex, geometry
    /// and pixel programs that the driver takes.
    #[test]
    fn builds_a_geometry_pipeline() {
        let record = [
            ds("ds_write2_b64", 15, [9, 11], 0, 0x0100),
            ds("ds_write_b64", 15, [13, 0], 0, 16),
        ];
        let vertex = translate(
            &export_program(&export_words(&record)),
            &export_signatures(),
        )
        .unwrap();
        let (program, signatures) = geometry_program(&geometry_words(&[0x12, 0x3]));
        let geometry = translate(&program, &signatures).unwrap();
        let Ok(gpu) = ravana_d3d::Gpu::new() else {
            return;
        };
        let inputs =
            [("POSITION", 4), ("TEXCOORD", 2)].map(|(name, columns)| ravana_d3d::VertexInput {
                name: String::from(name),
                index: 0,
                kind: ravana_d3d::InputKind::Float,
                columns,
            });
        ravana_d3d::GraphicsProgram::geometry(
            &gpu,
            [&vertex.container, &geometry.container, &plain_pixel()],
            &inputs,
            &[ravana_d3d::RootParameter::Cbv(0)],
            true,
        )
        .unwrap();
    }
}
