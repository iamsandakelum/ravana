//! The registers a stage finds loaded when a program starts, and the check
//! that a mesh program reads its group input the same in every lane.

use std::collections::{BTreeMap, BTreeSet};

use super::{Barycentric, Meaning, refusal};
use crate::front::FrontError;
use crate::front::ir::{Exit, Program, Value};
use crate::isa::effects::{Register, effects};
use crate::native::{self, Stage, StageIo};

/// The barycentric kinds bits 0 to 6 of `SPI_PS_INPUT_ADDR` load.
const KINDS: [Barycentric; 7] = [
    Barycentric::PerspectiveSample,
    Barycentric::PerspectiveCenter,
    Barycentric::PerspectiveCentroid,
    Barycentric::PerspectivePull,
    Barycentric::LinearSample,
    Barycentric::LinearCenter,
    Barycentric::LinearCentroid,
];

/// The VGPR a mesh program finds its group input in.
const MESH_GROUP: u16 = 5;

/// The SGPR a mesh program finds its wave's index in.
const WAVE_INDEX: u16 = 3;

/// The registers `native`'s stage loads before `program` starts, with what
/// they hold; on a clash the first meaning wins.
///
/// # Errors
///
/// Returns a refusal for a stage without I/O, or for a mesh program that
/// reads its group input per lane.
pub(super) fn loaded(
    program: &Program,
    native: &native::Program,
) -> Result<BTreeMap<Register, Meaning>, FrontError> {
    let meanings = match native.stage {
        Stage::Ps => pixel(native),
        Stage::Vs => vertex(native),
        Stage::Cs => compute(native),
        Stage::Ms => {
            mesh_group(program)?;
            vec![
                (Register::vector(MESH_GROUP), Meaning::MeshGroup),
                (Register::scalar(WAVE_INDEX), Meaning::WaveIndex),
            ]
        }
        Stage::Ls | Stage::Hs | Stage::Es | Stage::Gs => {
            return Err(refusal(0, "I/O of this stage"));
        }
    };
    let mut loaded = BTreeMap::new();
    for (register, meaning) in meanings {
        loaded.entry(register).or_insert(meaning);
    }
    Ok(loaded)
}

/// What `SPI_PS_INPUT_ADDR` loads, in bit order, each into the next VGPRs
/// from v0.
fn pixel(native: &native::Program) -> Vec<(Register, Meaning)> {
    let StageIo::Pixel { input_address, .. } = native.io else {
        return Vec::new();
    };
    let mut meanings = Vec::new();
    for bit in 0..16u8 {
        if input_address & (1 << bit) == 0 {
            continue;
        }
        match KINDS.get(usize::from(bit)) {
            Some(&kind) => {
                let weights = if kind == Barycentric::PerspectivePull {
                    3
                } else {
                    2
                };
                meanings.extend((0..weights).map(|index| Meaning::Barycentric { kind, index }));
            }
            None => meanings.push(match bit {
                7 => Meaning::LineStipple,
                8..=11 => Meaning::Position(bit - 8),
                12 => Meaning::FrontFace,
                13 => Meaning::Ancillary,
                14 => Meaning::SampleCoverage,
                _ => Meaning::FixedPointPosition,
            }),
        }
    }
    (0..)
        .zip(meanings)
        .map(|(vgpr, meaning)| (Register::vector(vgpr), meaning))
        .collect()
}

/// A vertex program's ids, then each attribute channel it loads.
fn vertex(native: &native::Program) -> Vec<(Register, Meaning)> {
    let mut meanings = vec![
        (Register::vector(0), Meaning::VertexId),
        (Register::vector(2), Meaning::PrimitiveId),
        (Register::vector(3), Meaning::InstanceId),
    ];
    if let StageIo::Vertex(vertex) = &native.io {
        for input in &vertex.inputs {
            for channel in (0..4u8).filter(|channel| input.mask & (1 << channel) != 0) {
                meanings.push((
                    Register::vector(u16::from(input.vgpr) + u16::from(channel)),
                    Meaning::Attribute {
                        usage: input.usage,
                        row: input.row,
                        channel,
                    },
                ));
            }
        }
    }
    meanings
}

/// A compute program's thread id components, then its group id and
/// thread-group info SGPRs.
fn compute(native: &native::Program) -> Vec<(Register, Meaning)> {
    let StageIo::Compute(dispatch) = &native.io else {
        return Vec::new();
    };
    let mut meanings: Vec<(Register, Meaning)> = (0..dispatch.thread_id_vgprs())
        .map(|component| {
            (
                Register::vector(u16::from(component)),
                Meaning::ThreadId(component),
            )
        })
        .collect();
    let system = [
        Meaning::GroupId(0),
        Meaning::GroupId(1),
        Meaning::GroupId(2),
        Meaning::GroupInfo,
    ];
    for (sgpr, meaning) in dispatch.system_sgprs().into_iter().zip(system) {
        if let Some(sgpr) = sgpr {
            meanings.push((Register::scalar(sgpr), meaning));
        }
    }
    meanings
}

/// Refuses a mesh program that reads its group input other than through
/// `v_readfirstlane_b32`. The group values are the entry value of the
/// input VGPR and every phi that carries one of them over an edge lanes
/// can take; an instruction may read one only as the old value of the VGPR
/// it writes.
fn mesh_group(program: &Program) -> Result<(), FrontError> {
    let register = Register::vector(MESH_GROUP);
    let Some(&(_, entry)) = program.inputs.iter().find(|&&(input, _)| input == register) else {
        return Ok(());
    };
    let group = group_values(program, entry);
    for op in program.blocks.iter().flat_map(|block| &block.ops) {
        let reads: Vec<Register> = op
            .reads
            .iter()
            .filter(|(_, value)| group.contains(value))
            .map(|&(read, _)| read)
            .collect();
        if reads.is_empty() || op.machine.name() == "v_readfirstlane_b32" {
            continue;
        }
        let kept = reads == [register]
            && op.writes.iter().any(|&(written, _)| written == register)
            && effects(&op.machine, &op.fields, program.wave64, program.vgprs)
                .ok()
                .flatten()
                .is_some_and(|access| !access.reads.contains(&register));
        if !kept {
            return Err(refusal(
                op.machine.offset,
                "the mesh group input read per lane",
            ));
        }
    }
    Ok(())
}

/// `entry` and the phis that carry a group value over an edge lanes can
/// take.
fn group_values(program: &Program, entry: Value) -> BTreeSet<Value> {
    let mut group = BTreeSet::from([entry]);
    loop {
        let mut grown = false;
        for (block, body) in program.blocks.iter().enumerate() {
            for phi in &body.phis {
                if group.contains(&phi.value) {
                    continue;
                }
                let carried = phi.arguments.iter().enumerate().any(|(edge, argument)| {
                    group.contains(argument) && taken(program, block, edge)
                });
                if carried {
                    group.insert(phi.value);
                    grown = true;
                }
            }
        }
        if !grown {
            return group;
        }
    }
}

/// Whether lanes can take edge `edge` into `block`: not the taken edge of
/// an `s_cbranch_execz`, nor the edge an `s_cbranch_execnz` falls through.
fn taken(program: &Program, block: usize, edge: usize) -> bool {
    let Some(&from) = program.blocks[block].predecessors.get(edge) else {
        return true;
    };
    let source = &program.blocks[from];
    let Exit::Branch {
        taken: target,
        not_taken,
    } = source.exit
    else {
        return true;
    };
    let branch_taken = if target == not_taken {
        !program.blocks[block].predecessors[..edge].contains(&from)
    } else {
        target == block
    };
    match source.ops.last().map(|op| op.machine.name()) {
        Some("s_cbranch_execz") => !branch_taken,
        Some("s_cbranch_execnz") => branch_taken,
        _ => true,
    }
}
