//! Mesh programs. The console's counts come from one lane's allocation
//! request; where the request module finds them alike over the group, the
//! program sets those, else its maxima before the body, and culls every
//! primitive slot below them first. A lane writes the vertex and the
//! primitive its flat thread id names, under the guard and, where the group
//! has more threads than vertices or primitives, only up to those. A
//! primitive export holds three 10-bit fields, each a 9-bit vertex index
//! under its edge flag, and bit 31 culls it.

use super::attempt::Attempt;
use super::request::Count;
use crate::dxil::MeshOutputs;
use crate::dxil::op::Operation;
use crate::dxil::{self, Binary, Predicate};
use crate::emit::console_signature::ConsoleSignatures;
use crate::native::Mesh;

/// Why a mesh program drawing anything but triangles is refused.
const NOT_TRIANGLES: &str = "a mesh shader not drawing triangles";

/// Why a mesh program past the host's limits is refused.
const PAST_LIMITS: &str = "a mesh shader beyond the host's limits";

/// Why a mesh program whose outputs the host cannot hold is refused.
const TOO_LARGE: &str = "a mesh shader whose outputs pass the host's 32 KiB";

/// The topology of triangles.
const TRIANGLES: u8 = 2;

/// The most threads a host's mesh group has.
const MOST_THREADS: u32 = 128;

/// The most vertices or primitives a host's mesh group writes.
const MOST_OUTPUTS: u32 = 256;

/// The bytes of outputs a host's mesh group holds.
const OUTPUT_BYTES: u32 = 32 * 1024;

/// The bytes of an output component.
const COMPONENT_BYTES: u32 = 4;

/// The multiple the validator rounds the maxima up to.
const COUNT_STEP: u32 = 32;

/// The bits of a vertex index in a primitive export's field.
const INDEX_BITS: u32 = 0x1FF;

/// The maxima mesh program `mesh` writes with `signatures`: its own where
/// its outputs fit the host's 32 KiB, else both at most its thread count,
/// as each lane writes only its own vertex and primitive. Outputs past the
/// 32 KiB even then keep the lower maxima, which the drivers take, unless
/// `strict`.
///
/// # Errors
///
/// Refuses anything but triangles, a group past the host's limits, and
/// with `strict` outputs that do not fit at the thread count.
pub(super) fn mesh_outputs(
    mesh: &Mesh,
    signatures: &ConsoleSignatures,
    strict: bool,
) -> Result<MeshOutputs, &'static str> {
    if mesh.topology != TRIANGLES {
        return Err(NOT_TRIANGLES);
    }
    if mesh.threads > MOST_THREADS
        || mesh.most_vertices > MOST_OUTPUTS
        || mesh.most_primitives > MOST_OUTPUTS
    {
        return Err(PAST_LIMITS);
    }
    let components = |list: &[crate::emit::console_signature::ConsoleElement]| {
        list.iter()
            .map(|console| console.element.rows * u32::from(console.element.columns))
            .sum::<u32>()
    };
    let vertex = components(&signatures.outputs);
    let primitive = components(&signatures.primitives);
    let size = |vertices: u32, primitives: u32| {
        COMPONENT_BYTES
            * (vertex * vertices.next_multiple_of(COUNT_STEP)
                + primitive * primitives.next_multiple_of(COUNT_STEP))
    };
    let (mut vertices, mut primitives) = (mesh.most_vertices, mesh.most_primitives);
    if size(vertices, primitives) > OUTPUT_BYTES {
        vertices = vertices.min(mesh.threads);
        primitives = primitives.min(mesh.threads);
    }
    if strict && size(vertices, primitives) > OUTPUT_BYTES {
        return Err(TOO_LARGE);
    }
    Ok(MeshOutputs {
        threads: [mesh.threads, 1, 1],
        vertices,
        primitives,
        topology: u32::from(TRIANGLES),
    })
}

impl Attempt<'_> {
    /// The mesh program's prologue, in the current block on: its counts
    /// set, the two constants its request asks for where it asks for such,
    /// each at most its maximum, else its maxima, then every primitive slot
    /// below them culled, a group's worth of slots a pass, the last pass's
    /// past them left alone; nothing where the counts are set where the
    /// request's are made.
    pub(super) fn mesh_prologue(&mut self, outputs: MeshOutputs) {
        let fixed = match &self.request {
            Some(Ok(request)) => match (request.block, request.vertices, request.primitives) {
                (Some(_), ..) => return,
                (None, Count::Fixed(vertices), Count::Fixed(primitives)) => Some((
                    vertices.min(outputs.vertices),
                    primitives.min(outputs.primitives),
                )),
                _ => None,
            },
            _ => None,
        };
        let (vertices, primitives) = fixed.unwrap_or((outputs.vertices, outputs.primitives));
        let counts = self.counts_operation();
        let vertex_count = self.int(vertices);
        let primitive_count = self.int(primitives);
        self.call_counts(counts, vertex_count, primitive_count);
        if fixed.is_some() {
            self.asked = Some((vertex_count, primitive_count));
        }
        self.cull_slots(outputs.threads[0].max(1), primitives, None);
    }

    /// The operation setting a mesh program's counts.
    pub(super) fn counts_operation(&mut self) -> dxil::Value {
        let types = self.out.types;
        self.out.module.operation(
            Operation::SetMeshOutputCounts,
            types.void,
            types.void,
            &[types.int, types.int],
        )
    }

    /// Sets the counts `vertices` and `primitives` in the current block by
    /// the operation `counts`.
    pub(super) fn call_counts(
        &mut self,
        counts: dxil::Value,
        vertices: dxil::Value,
        primitives: dxil::Value,
    ) {
        self.out.module.call_operation(
            self.current,
            counts,
            Operation::SetMeshOutputCounts,
            &[vertices, primitives],
        );
    }

    /// Culls the primitive slots below `most`, in a group of `threads`
    /// threads, a group's worth of slots a pass: below the primitives
    /// `limit` gives in every pass where it gives them, else in the last
    /// pass alone where it runs past `most`.
    pub(super) fn cull_slots(&mut self, threads: u32, most: u32, limit: Option<dxil::Value>) {
        let flat = self.flat_id();
        let zero = self.int(0);
        for pass in 0..most.div_ceil(threads) {
            let step = self.int(pass * threads);
            let slot = self.binary(Binary::Add, flat, step);
            let held = match limit {
                Some(limit) => Some(self.compare(Predicate::ULt, slot, limit)),
                None => ((pass + 1) * threads > most).then(|| {
                    let limit = self.int(most);
                    self.compare(Predicate::ULt, slot, limit)
                }),
            };
            self.guarded(held, |attempt| attempt.emit_indices(slot, [zero; 3]));
        }
    }

    /// The thread's flat id in its group, made in the entry block.
    pub(super) fn flat_id(&mut self) -> dxil::Value {
        let int = self.out.types.int;
        let function =
            self.out
                .module
                .operation(Operation::FlattenedThreadIdInGroup, int, int, &[]);
        let entry = self.out.entry;
        self.out
            .module
            .call_operation(entry, function, Operation::FlattenedThreadIdInGroup, &[])
    }

    /// The bit saying whether the thread's flat id is below `count`, the
    /// vertices or primitives it may write; none where the group has no
    /// more threads than that.
    pub(super) fn below_count(&mut self, count: u32) -> Option<dxil::Value> {
        let outputs = self.mesh?;
        if outputs.threads[0] <= count {
            return None;
        }
        let flat = self.flat_id();
        let limit = self.int(count);
        Some(self.compare(Predicate::ULt, flat, limit))
    }

    /// Lowers a primitive export of the dword `word`: the primitive at the
    /// thread's flat id, of the three indices its fields hold, or culled
    /// where bit 31 is set or an index is past the vertices a lane writes or
    /// the vertices the request asks for where they are set so; made where
    /// `held` holds.
    pub(super) fn primitive_export(&mut self, word: dxil::Value, held: Option<dxil::Value>) {
        let Some(outputs) = self.mesh else {
            return;
        };
        let written = outputs.vertices.min(outputs.threads[0]);
        let flat = self.flat_id();
        self.guarded(held, |attempt| {
            let limit = attempt.int(written);
            let zero = attempt.int(0);
            let thirty_one = attempt.int(31);
            let sign = attempt.binary(Binary::LShr, word, thirty_one);
            let mut culled = attempt.compare(Predicate::Ne, sign, zero);
            let mut indices = [zero; 3];
            for (field, index) in (0..3).zip(indices.iter_mut()) {
                let shift = attempt.int(10 * field);
                let shifted = attempt.binary(Binary::LShr, word, shift);
                *index = attempt.masked(shifted, INDEX_BITS);
                let past = attempt.compare(Predicate::UGe, *index, limit);
                culled = attempt.binary(Binary::Or, culled, past);
            }
            let culled = attempt.culled_past_asked(culled, indices);
            let indices = indices.map(|index| attempt.select(culled, zero, index));
            attempt.emit_indices(flat, indices);
        });
    }

    /// Emits the primitive at `slot` of `indices`, in the current block.
    fn emit_indices(&mut self, slot: dxil::Value, [first, second, third]: [dxil::Value; 3]) {
        let types = self.out.types;
        let function = self.out.module.operation(
            Operation::EmitIndices,
            types.void,
            types.void,
            &[types.int; 4],
        );
        self.out.module.call_operation(
            self.current,
            function,
            Operation::EmitIndices,
            &[slot, first, second, third],
        );
    }
}
