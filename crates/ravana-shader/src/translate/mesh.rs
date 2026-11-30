//! Mesh programs: the console's NGG geometry stage running a mesh program.
//!
//! A group of `lanes` console lanes (waves of 64) runs as a PC group of
//! half as many threads, each PC lane carrying console lanes `l` and
//! `l + 32` of its wave, so cross-lane operations stay exact. The console
//! starts a wave with eight system scalar registers, `s3` holding the
//! wave's index in the group in bits 24 to 27, then the user data; `v5`
//! holds the group's index times `lanes` plus the thread. Console thread
//! `t` writes vertex `t` with its position and parameter exports and
//! primitive `t` with `exp prim`, whose dword packs three 9-bit vertex
//! indices at bits 0, 10 and 20 and a null flag at bit 31.
//!
//! The PC program declares the most vertices and primitives at its start
//! and first makes every primitive degenerate, so primitives no thread
//! exports draw nothing; a null primitive, or one naming a vertex past the
//! most, stays degenerate. The `GS_ALLOC_REQ` message giving the counts
//! needs nothing on the PC, and the barrier only its wave reaches, which
//! pairs with the other waves' on the console, is left out, as are all
//! barriers of programs without group-shared memory.

use std::collections::HashSet;

use super::cfg::BasicBlock;
use super::export::{Export, Exporting};
use super::io::Place;
use super::{EXEC_HI, EXEC_LO, Refusal, Translator, vgpr_variable};
use crate::dxil::container::{Kind, MeshValidation};
use crate::dxil::op::Operation;
use crate::dxil::signature::Component;
use crate::dxil::{Binary, Block, MeshOutputs, Predicate, Value};
use crate::isa::{Encoding, Instruction, bits};
use crate::native::{Mesh, Stage};

/// The `s_sendmsg` message asking for a group's output space.
const ALLOCATION: u32 = 9;

/// The console lanes of a mesh wave.
const WAVE_LANES: u32 = 64;

/// The most console lanes a group may have: the PC's limit of 128 threads,
/// each lane carrying two.
const MOST_LANES: u32 = 256;

/// The most vertices or primitives a PC mesh program may declare.
const MOST_OUTPUTS: u32 = 256;

/// The most group-shared bytes a PC mesh program may use.
const MOST_SHARED: u32 = 28_672;

/// The scalar register of the merged wave's information.
const WAVE_INFO: u8 = 3;

/// The vector register of the group's first thread's index.
const GROUP_THREAD: u8 = 5;

/// The topology of triangles.
const TRIANGLES: u8 = 2;

/// What a mesh program's translation keeps.
#[derive(Debug, Clone, Default)]
pub(super) struct MeshState {
    /// Per half, the console thread this lane is, which is the vertex and
    /// primitive it exports.
    threads: [Option<Value>; 2],
    /// Per half, whether the thread is below the most vertices, when not
    /// every thread is.
    vertex_limits: [Option<Value>; 2],
    /// Per half, whether the thread is below the most primitives, when not
    /// every thread is.
    primitive_limits: [Option<Value>; 2],
    /// The group's console lanes.
    lanes: u32,
    /// The most vertices a group writes.
    vertices: u32,
    /// The most primitives a group writes.
    primitives: u32,
    /// The primitive topology.
    topology: u8,
    /// The offsets of the barriers left out.
    dropped: HashSet<u32>,
    /// The block every end of the program goes to, once made.
    exit: Option<Block>,
}

/// Whether `instruction` is the message asking for the group's outputs.
fn is_allocation(instruction: &Instruction) -> bool {
    instruction.encoding == Encoding::Sopp
        && instruction.name() == "s_sendmsg"
        && bits(instruction.words[0], 0, 4) == ALLOCATION
}

/// The blocks other than `block` the entry reaches only through `block`.
fn dominated(blocks: &[BasicBlock], block: usize) -> Vec<usize> {
    let walk = |avoid: Option<usize>| {
        let mut seen = vec![false; blocks.len()];
        let mut pending = vec![0];
        while let Some(at) = pending.pop() {
            if Some(at) == avoid || seen.get(at).copied().unwrap_or(true) {
                continue;
            }
            if let Some(slot) = seen.get_mut(at) {
                *slot = true;
            }
            pending.extend(blocks.get(at).map_or_else(Vec::new, BasicBlock::successors));
        }
        seen
    };
    let (all, around) = (walk(None), walk(Some(block)));
    (0..blocks.len())
        .filter(|&at| at != block && all.get(at) == Some(&true) && around.get(at) == Some(&false))
        .collect()
}

/// The offsets of the barriers a mesh program leaves out: those after the
/// output allocation in its block or in blocks it dominates, which only the
/// allocating wave reaches, and every one when the program has no
/// group-shared memory.
pub(super) fn dropped_barriers(
    instructions: &[Instruction],
    blocks: &[BasicBlock],
    lds_bytes: u32,
) -> HashSet<u32> {
    let barrier = |instruction: &&Instruction| instruction.name() == "s_barrier";
    if lds_bytes == 0 {
        return instructions
            .iter()
            .filter(barrier)
            .map(|instruction| instruction.offset)
            .collect();
    }
    let mut dropped = HashSet::new();
    for (number, block) in blocks.iter().enumerate() {
        let Some(own) = instructions.get(block.start..block.end) else {
            continue;
        };
        let Some(at) = own.iter().position(is_allocation) else {
            continue;
        };
        let after = own.iter().skip(at + 1);
        let below = dominated(blocks, number).into_iter().flat_map(|other| {
            blocks
                .get(other)
                .and_then(|other| instructions.get(other.start..other.end))
                .unwrap_or(&[])
        });
        dropped.extend(
            after
                .chain(below)
                .filter(barrier)
                .map(|instruction| instruction.offset),
        );
    }
    dropped
}

impl Translator<'_> {
    /// The prologue of a mesh program: the context, the declared output
    /// counts, user data, the system registers, every lane as the mask,
    /// and every primitive degenerate; the PC thread-group size.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for shapes not translated yet.
    pub(super) fn mesh_prologue(&mut self, mesh: &Mesh) -> Result<[u32; 3], Refusal> {
        if !self.program.wave64 || self.halves != 2 {
            return Err(Refusal::Feature("mesh programs of waves of 32"));
        }
        if mesh.topology != TRIANGLES {
            return Err(Refusal::Feature("mesh programs of other than triangles"));
        }
        let lanes = mesh.threads;
        if lanes == 0 || lanes > MOST_LANES || !lanes.is_multiple_of(WAVE_LANES) {
            return Err(Refusal::Feature("mesh groups of this size"));
        }
        let (vertices, primitives) = (mesh.most_vertices, mesh.most_primitives);
        if vertices.max(primitives) > lanes.min(MOST_OUTPUTS) {
            return Err(Refusal::Feature("more mesh outputs than threads"));
        }
        if self.program.lds_bytes > MOST_SHARED {
            return Err(Refusal::Feature(
                "more group-shared memory than a PC mesh program has",
            ));
        }
        self.ssa.seal(&mut self.module, self.block);
        self.common_prologue();
        let types = self.types;
        let counts = [vertices, primitives].map(|count| self.int(count));
        self.call(
            Operation::SetMeshOutputCounts,
            types.void,
            types.void,
            &[types.int, types.int],
            &counts,
        );
        for index in 0..mesh.user_sgprs {
            let value = self.context_dword(u32::from(index));
            self.set_scalar(Stage::Ms.user_sgpr(index), value);
        }
        self.mesh_registers(lanes);
        let minus_one = self.int(u32::MAX);
        self.set_scalar(EXEC_LO, minus_one);
        self.set_scalar(EXEC_HI, minus_one);
        self.exec_full = true;
        self.active = [None, None];
        self.mesh.lanes = lanes;
        self.mesh.vertices = vertices;
        self.mesh.primitives = primitives;
        self.mesh.topology = mesh.topology;
        self.mesh_limits();
        for half in 0..self.halves {
            let thread = self.mesh_thread(half);
            let zero = self.int(0);
            let exporting = self.exporting(half, true);
            self.exported(exporting, |translator| {
                translator.emit_indices(thread, [zero; 3]);
            });
        }
        Ok([lanes / 2, 1, 1])
    }

    /// Sets the system registers a mesh wave starts with: `s3` with the
    /// group's waves and this one's index, and `v5` with the group's first
    /// thread plus this one; the threads each half is.
    fn mesh_registers(&mut self, lanes: u32) {
        let types = self.types;
        let flat = self.call(
            Operation::FlattenedThreadIdInGroup,
            types.int,
            types.int,
            &[],
            &[],
        );
        let five = self.int(5);
        let wave = self.binary(Binary::LShr, flat, five);
        let twenty_four = self.int(24);
        let index = self.binary(Binary::Shl, wave, twenty_four);
        let waves = self.int((lanes / WAVE_LANES) << 28);
        let info = self.binary(Binary::Or, index, waves);
        self.set_scalar(WAVE_INFO, info);
        let six = self.int(6);
        let wave_base = self.binary(Binary::Shl, wave, six);
        let lane_base = self.binary(Binary::Add, wave_base, self.lane);
        let axis = self.int(0);
        let group = self.call(
            Operation::GroupId,
            types.int,
            types.int,
            &[types.int],
            &[axis],
        );
        let size = self.int(lanes);
        let first = self.binary(Binary::Mul, group, size);
        for half in 0..self.halves {
            let offset = self.int(u32::from(half) * 32);
            let thread = self.binary(Binary::Add, lane_base, offset);
            if let Some(slot) = self.mesh.threads.get_mut(usize::from(half)) {
                *slot = Some(thread);
            }
            let value = self.binary(Binary::Add, first, thread);
            self.write(vgpr_variable(GROUP_THREAD, half), value);
        }
    }

    /// Per half, whether the thread is below the most vertices and
    /// primitives, where some threads are not.
    fn mesh_limits(&mut self) {
        for half in 0..self.halves {
            let thread = self.mesh_thread(half);
            let below = |translator: &mut Self, most: u32| {
                (most < translator.mesh.lanes).then(|| {
                    let most = translator.int(most);
                    translator.compare(Predicate::ULt, thread, most)
                })
            };
            let vertex = below(self, self.mesh.vertices);
            let primitive = below(self, self.mesh.primitives);
            let at = usize::from(half);
            if let Some(slot) = self.mesh.vertex_limits.get_mut(at) {
                *slot = vertex;
            }
            if let Some(slot) = self.mesh.primitive_limits.get_mut(at) {
                *slot = primitive;
            }
        }
    }

    /// The console thread `half` of this lane is.
    fn mesh_thread(&mut self, half: u8) -> Value {
        match self.mesh.threads.get(usize::from(half)).copied().flatten() {
            Some(thread) => thread,
            None => self.int(0),
        }
    }

    /// Whether `half` of this lane is below the most vertices, or the most
    /// primitives with `primitive`, where some lanes are not.
    pub(super) fn mesh_limit(&self, half: u8, primitive: bool) -> Option<Value> {
        let limits = if primitive {
            &self.mesh.primitive_limits
        } else {
            &self.mesh.vertex_limits
        };
        limits.get(usize::from(half)).copied().flatten()
    }

    /// Sets primitive `primitive`'s vertex indices to `indices`.
    fn emit_indices(&mut self, primitive: Value, indices: [Value; 3]) {
        let types = self.types;
        let [first, second, third] = indices;
        self.call(
            Operation::EmitIndices,
            types.void,
            types.void,
            &[types.int, types.int, types.int, types.int],
            &[primitive, first, second, third],
        );
    }

    /// Stores the `i32` bits `value` to `place` of the vertex this lane's
    /// `half` writes.
    pub(super) fn store_vertex_output(&mut self, place: Place, value: Value, half: u8) {
        let types = self.types;
        let float = self
            .interface
            .outputs
            .get_mut(place.element as usize)
            .is_some_and(|output| {
                output.used |= 1 << place.column;
                output.component == Component::F32
            });
        let (ty, value) = if float {
            (types.float, self.float_of(value))
        } else {
            (types.int, value)
        };
        let vertex = self.mesh_thread(half);
        let element = self.int(place.element);
        let row = self.int(0);
        let column = self.module.i8(place.column);
        self.call(
            Operation::StoreVertexOutput,
            ty,
            types.void,
            &[types.int, types.int, types.byte, ty, types.int],
            &[element, row, column, value, vertex],
        );
    }

    /// Lowers `exp prim`: each active half's primitive gets the vertex
    /// indices its dword packs, or stays degenerate when it is null or
    /// names a vertex past the most.
    ///
    /// # Errors
    ///
    /// Returns a [`Refusal`] for an export without the dword.
    pub(super) fn export_primitive(&mut self, export: &Export) -> Result<(), Refusal> {
        if export.enabled & 1 == 0 {
            return Err(Refusal::Feature("primitive exports without their indices"));
        }
        let register = export.sources[0];
        for half in 0..self.halves {
            let exporting = self.exporting(half, true);
            if exporting == Exporting::Never {
                continue;
            }
            let packed = self.vgpr(register, half);
            let zero = self.int(0);
            let null = self.compare(Predicate::SLt, packed, zero);
            let most = self.int(self.mesh.vertices);
            let mask = self.int(0x1FF);
            let mut culled = null;
            let mut indices = [zero; 3];
            for (slot, shift) in indices.iter_mut().zip([0, 10, 20]) {
                let amount = self.int(shift);
                let shifted = self.binary(Binary::LShr, packed, amount);
                let index = self.binary(Binary::And, shifted, mask);
                let past = self.compare(Predicate::UGe, index, most);
                culled = self.binary(Binary::Or, culled, past);
                *slot = index;
            }
            let indices = indices.map(|index| self.select(culled, zero, index));
            let primitive = self.mesh_thread(half);
            self.exported(exporting, |translator| {
                translator.emit_indices(primitive, indices);
            });
        }
        Ok(())
    }

    /// Lowers a mesh program's `s_sendmsg` and `s_barrier`; `None` for
    /// other instructions.
    pub(super) fn mesh_control(
        &mut self,
        instruction: &Instruction,
    ) -> Option<Result<(), Refusal>> {
        match instruction.name() {
            "s_sendmsg" if is_allocation(instruction) && bits(instruction.words[0], 4, 6) == 0 => {
                Some(Ok(()))
            }
            "s_sendmsg" => Some(Err(Refusal::Feature(
                "messages other than the output allocation",
            ))),
            "s_barrier" if self.mesh.dropped.contains(&instruction.offset) => Some(Ok(())),
            _ => None,
        }
    }

    /// Records the barriers a mesh program leaves out.
    pub(super) fn drop_barriers(&mut self, instructions: &[Instruction], blocks: &[BasicBlock]) {
        self.mesh.dropped = dropped_barriers(instructions, blocks, self.program.lds_bytes);
    }

    /// Ends the program in the current block: a mesh program's ends all go
    /// to one block that returns, as the PC loses a group's outputs when
    /// one returns from elsewhere.
    pub(super) fn end_program(&mut self) {
        if self.kind == Kind::Geometry {
            self.flush_geometry();
        }
        if self.kind != Kind::Mesh {
            self.module.ret(self.block);
            return;
        }
        let exit = if let Some(exit) = self.mesh.exit {
            exit
        } else {
            let exit = self.module.block();
            self.module.ret(exit);
            self.mesh.exit = Some(exit);
            exit
        };
        self.module.jump(self.block, exit);
    }

    /// The output limits a mesh program's entry declares.
    pub(super) fn mesh_outputs(&self, threads: [u32; 3]) -> Option<MeshOutputs> {
        (self.kind == Kind::Mesh).then_some(MeshOutputs {
            threads,
            vertices: self.mesh.vertices,
            primitives: self.mesh.primitives,
            topology: u32::from(self.mesh.topology),
        })
    }

    /// What a mesh program's validation data says beyond other programs'.
    pub(super) fn mesh_validation(&self) -> Option<MeshValidation> {
        (self.kind == Kind::Mesh).then(|| MeshValidation {
            group_shared: self.program.lds_bytes,
            vertices: u16::try_from(self.mesh.vertices).unwrap_or(u16::MAX),
            primitives: u16::try_from(self.mesh.primitives).unwrap_or(u16::MAX),
            topology: self.mesh.topology,
        })
    }

    /// Adds the view id state of a mesh program: no inputs, and the scalars
    /// its vertex and primitive outputs span.
    pub(super) fn describe_mesh_view_ids(&mut self) {
        let scalars = self
            .interface
            .outputs
            .iter()
            .filter_map(|element| {
                element.start.map(|(row, column)| {
                    (row + element.rows - 1) * 4 + u32::from(column + element.columns)
                })
            })
            .max()
            .unwrap_or(0);
        let elements = [0, u64::from(scalars), 0];
        let int = self.types.int;
        let array = self.module.array(elements.len() as u64, int);
        let data = self.module.data(array, &elements);
        let value = self.module.md_value(data);
        let node = self.module.md_node(&[Some(value)]);
        self.module.md_named("dx.viewIdState", &[node]);
    }
}

#[cfg(test)]
mod tests {
    use super::{dominated, dropped_barriers};
    use crate::container::{Container, Tag};
    use crate::dxil::container::Kind;
    use crate::isa::decode;
    use crate::native::{Mesh, Output, Program, Stage, StageIo, Usage};
    use crate::signature::{Signature, SignatureElement, Signatures};
    use crate::translate::cfg::blocks;
    use crate::translate::run::{DPP8, dpp8, ds, inline, plain_pixel, sopp, v, vop2, vop3};
    use crate::translate::{Translation, translate};

    /// An export of `registers` to `target` with `done`.
    fn export(target: u32, registers: [u32; 4], done: bool) -> [u32; 2] {
        let [x, y, z, w] = registers;
        [
            0xF800_000F | u32::from(done) << 11 | target << 4,
            w << 24 | z << 16 | y << 8 | x,
        ]
    }

    /// A console float element named `name` of system value `system_value`
    /// at `register`.
    fn element(name: &str, system_value: u32, register: u32) -> SignatureElement {
        SignatureElement {
            stream: 0,
            name: String::from(name),
            index: 0,
            system_value,
            component: 3,
            register: Some(register),
            mask: 0xF,
            used: 0,
            precision: 0,
        }
    }

    /// A mesh program exporting its thread's index as its vertex's
    /// position and parameter and as its primitive's dword declares the
    /// console's limits, and the runtime's validator takes it.
    #[test]
    fn translates_a_mesh_program() {
        let translation = thread_mesh();
        assert_eq!(
            (translation.kind, translation.threads),
            (Kind::Mesh, [64, 1, 1])
        );
        let container = Container::parse(&translation.container).unwrap();
        let validation = container.part(Tag::PSV0).unwrap();
        let info = &validation[4..56];
        assert_eq!(info[12..16], [128, 0, 128, 0]);
        assert_eq!((info[24], info[27], info[29]), (13, 2, 2));
        assert_eq!(info[36..40], 64_u32.to_le_bytes());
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
        ravana_d3d::GraphicsProgram::mesh(
            &gpu,
            &thread_mesh().container,
            &plain_pixel(),
            &[ravana_d3d::RootParameter::Cbv(0)],
            true,
        )
        .unwrap();
    }

    /// A mesh program exporting its thread's index as its vertex's position
    /// and parameter and as its primitive's dword.
    fn thread_mesh() -> Translation {
        let mut words = Vec::new();
        words.extend(export(12, [5, 5, 5, 5], true));
        words.extend(export(32, [5, 5, 5, 5], false));
        words.extend(export(20, [5, 0, 0, 0], true));
        words.push(sopp("s_endpgm", 0));
        translate(&mesh_program(&words), &mesh_signatures()).unwrap()
    }

    /// A mesh program moving thread indices between lanes, as the game's
    /// terrain and fire programs do: broadcasts within groups of four, a
    /// DPP8 swap and a permute across rows, exported as its vertices.
    #[test]
    fn moves_values_between_lanes() {
        let mut words = Vec::new();
        words.extend(ds("ds_swizzle_b32", 5, [0, 0], 1, 0x1C));
        words.extend(ds("ds_swizzle_b32", 5, [0, 0], 2, 0x5C));
        words.extend([
            vop2("v_add_nc_u32", 3, DPP8, v(5)),
            dpp8(5, [1, 0, 3, 2, 5, 4, 7, 6]),
        ]);
        words.extend(vop3(
            "v_permlanex16_b32",
            4,
            [v(5), inline(0), inline(0)],
            0,
        ));
        words.extend(export(12, [1, 2, 3, 4], true));
        words.extend(export(32, [4, 3, 2, 1], false));
        words.extend(export(20, [5, 0, 0, 0], true));
        words.push(sopp("s_endpgm", 0));
        let translation = translate(&mesh_program(&words), &mesh_signatures()).unwrap();
        if let Some(verdict) = ravana_d3d::validate_dxil(&translation.container) {
            assert_eq!(verdict, Ok(()));
        }
        let Ok(gpu) = ravana_d3d::Gpu::new() else {
            return;
        };
        ravana_d3d::GraphicsProgram::mesh(
            &gpu,
            &translation.container,
            &plain_pixel(),
            &[ravana_d3d::RootParameter::Cbv(0)],
            true,
        )
        .unwrap();
    }

    /// The signatures of the test mesh programs: a position and one
    /// parameter.
    fn mesh_signatures() -> Signatures {
        Signatures {
            input: Signature::default(),
            output: Signature {
                elements: vec![element("SV_Position", 1, 0), element("TEXCOORD", 0, 1)],
            },
            primitive: Signature::default(),
        }
    }

    /// A mesh program of `words` with the game's limits, exporting one
    /// parameter.
    fn mesh_program(words: &[u32]) -> Program {
        Program {
            stage: Stage::Ms,
            wave64: true,
            vgprs: 8,
            sgprs: 32,
            lds_bytes: 0,
            layout: Vec::new(),
            bindings: Vec::new(),
            io: StageIo::Mesh(Mesh {
                outputs: vec![Output {
                    usage: Usage::Generic,
                    row: 1,
                    parameter: 0,
                    half: false,
                    packed: false,
                }],
                clip_control: 0,
                threads: 128,
                most_vertices: 128,
                most_primitives: 128,
                topology: 2,
                user_sgprs: 16,
            }),
            code: words.iter().flat_map(|word| word.to_le_bytes()).collect(),
        }
    }

    /// The barrier after the allocation, which only its wave reaches, is
    /// left out; the one every wave reaches is kept unless there is no
    /// group-shared memory.
    #[test]
    fn drops_barriers_after_the_allocation() {
        let words = [
            sopp("s_cbranch_execz", 3),
            sopp("s_sendmsg", 9),
            sopp("s_cbranch_vccnz", 1),
            sopp("s_barrier", 0),
            sopp("s_barrier", 0),
            sopp("s_endpgm", 0),
        ];
        let code: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let instructions = decode(&code).unwrap();
        let found = blocks(&instructions);
        assert_eq!(dominated(&found, 1), [2]);
        let dropped = dropped_barriers(&instructions, &found, 1024);
        assert_eq!(dropped, [12].into_iter().collect());
        assert_eq!(dropped_barriers(&instructions, &found, 0).len(), 2);
    }
}
