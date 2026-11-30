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
use crate::isa::{Instruction, byte, half};
use crate::native::{StageIo, Vertex};
use crate::signature::Signatures;

/// The scalar registers of the fetch program's address, which the call
/// leaves the return address in.
const FETCH_ADDRESS: u8 = 4;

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
        self.stage_outputs(&signatures.output, &vertex.outputs, vertex.clip_control)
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
        self.exec_full = true;
        self.active = [None, None];
        Ok(())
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
        let (Some(inputs), FETCH_ADDRESS, FETCH_ADDRESS) =
            (fetch, byte(word, 16, 7), byte(word, 0, 8))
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
        self.set_scalar_pair(FETCH_ADDRESS, address);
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
    use crate::translate::run::{DPP8, dpp8, plain_pixel, v, vop1, vop3};
    use crate::translate::{Refusal, Translation, translate};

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

    /// The driver takes the program in a pipeline with a pixel program.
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
        ravana_d3d::GraphicsProgram::vertex(
            &gpu,
            &passthrough().container,
            &plain_pixel(),
            &inputs,
            &[ravana_d3d::RootParameter::Cbv(0)],
            true,
        )
        .unwrap();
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
}
