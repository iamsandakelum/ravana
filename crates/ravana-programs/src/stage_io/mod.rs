//! Stage I/O raising: what each register a program starts with holds, what
//! each interpolation instruction gives and where each export goes. Input
//! registers take their meaning from the stage and its stage data. A second
//! half of an interpolation is paired with the first halves its accumulator
//! comes from: when both use loaded barycentrics of one kind the hardware
//! interpolates the pair, else every half is evaluated as the hardware
//! does, from weights the program computes.

mod exports;
mod inputs;
mod pairing;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use crate::front::FrontError;
use crate::front::ir::{Program, Site, Value};
use crate::isa::Encoding;
use crate::native::{self, Output, PixelInput, StageIo, Usage};

/// A kind of barycentric weights the hardware loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Barycentric {
    /// Perspective-correct, at the sample.
    PerspectiveSample,
    /// Perspective-correct, at the pixel's centre.
    PerspectiveCenter,
    /// Perspective-correct, at the centroid.
    PerspectiveCentroid,
    /// Perspective-correct for the pull model: i, j and the third.
    PerspectivePull,
    /// Linear, at the sample.
    LinearSample,
    /// Linear, at the pixel's centre.
    LinearCenter,
    /// Linear, at the centroid.
    LinearCentroid,
}

/// What an input register holds when the program starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Meaning {
    /// A barycentric weight: index 0 is i, 1 is j, 2 the pull model's
    /// third.
    Barycentric {
        /// The kind of weights.
        kind: Barycentric,
        /// Which weight.
        index: u8,
    },
    /// The line stipple position.
    LineStipple,
    /// A channel of the position: x, y, z or w.
    Position(u8),
    /// Whether the primitive faces the viewer.
    FrontFace,
    /// The sample id and the other ancillary bits.
    Ancillary,
    /// The samples the pixel covers.
    SampleCoverage,
    /// The position in fixed point.
    FixedPointPosition,
    /// The vertex id.
    VertexId,
    /// The primitive id.
    PrimitiveId,
    /// The instance id.
    InstanceId,
    /// A channel of a vertex attribute.
    Attribute {
        /// What it is.
        usage: Usage,
        /// Its row in the input signature.
        row: u8,
        /// The channel.
        channel: u8,
    },
    /// A component of the thread's id in its group.
    ThreadId(u8),
    /// A component of the group's id.
    GroupId(u8),
    /// The thread-group info.
    GroupInfo,
    /// A mesh program's group id times its group size, read the same in
    /// every lane.
    MeshGroup,
    /// The wave's index in its group, in bits 24 to 27.
    WaveIndex,
}

/// An interpolated attribute channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Attribute {
    /// What it is.
    pub usage: Usage,
    /// Its row in the input signature.
    pub row: u8,
    /// The channel.
    pub channel: u8,
    /// Whether its high 16 bits are meant.
    pub high: bool,
}

/// What an interpolation instruction gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Interpolation {
    /// At a second half: the hardware's interpolation of the attribute with
    /// barycentrics of `kind`, its first halves at `first`.
    Interpolated {
        /// The attribute.
        attribute: Attribute,
        /// The barycentrics' kind.
        kind: Barycentric,
        /// The first halves, in order.
        first: Vec<Site>,
    },
    /// One vertex's value: 0 is P10, 1 P20, 2 P0.
    Vertex {
        /// The attribute.
        attribute: Attribute,
        /// Which vertex.
        vertex: u8,
    },
    /// A half evaluated as the hardware does, from weights the program
    /// computes.
    Weighted {
        /// The attribute.
        attribute: Attribute,
    },
}

/// Where an export goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// Render target 0 to 7.
    Color(u8),
    /// Depth, stencil and sample mask.
    Depth,
    /// Nowhere.
    Null,
    /// Position 0 to 4.
    Position(u8),
    /// The primitive.
    Primitive,
    /// A parameter no output reads, which a program without outputs still
    /// exports.
    Unread,
    /// A parameter output.
    Parameter(Output),
    /// A per-primitive output.
    PrimitiveOutput(Output),
}

/// An export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Export {
    /// The instruction.
    pub site: Site,
    /// Where it goes.
    pub target: Target,
    /// The value of each enabled channel.
    pub channels: [Option<Value>; 4],
    /// Whether each channel holds two 16-bit halves.
    pub compressed: bool,
    /// Whether it is the last of its kind.
    pub done: bool,
}

/// What a program's input registers, interpolations and exports mean.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Io {
    /// The entry values of the registers the stage loads, with what they
    /// hold.
    pub inputs: BTreeMap<Value, Meaning>,
    /// The interpolation instructions with a record.
    pub interpolations: BTreeMap<Site, Interpolation>,
    /// The exports, in block and instruction order.
    pub exports: Vec<Export>,
    /// For a compute program, the SGPRs the hardware initializes.
    pub initialized_sgprs: Option<u16>,
}

/// Raises the stage I/O of `program`, the program form of `native`.
///
/// # Errors
///
/// Returns [`FrontError::Refusal`] for a stage without I/O, a mesh group
/// input read per lane, an interpolation form or attribute the stage data
/// does not take, a second half without its first halves or of another
/// attribute, or an export target the stage data does not list.
pub fn raise(program: &Program, native: &native::Program) -> Result<Io, FrontError> {
    let loaded = inputs::loaded(program, native)?;
    let mut io = Io {
        inputs: program
            .inputs
            .iter()
            .filter_map(|&(register, value)| loaded.get(&register).map(|&meaning| (value, meaning)))
            .collect(),
        initialized_sgprs: match &native.io {
            StageIo::Compute(dispatch) => Some(dispatch.initialized_sgprs()),
            _ => None,
        },
        ..Io::default()
    };
    let attributes: &[PixelInput] = match &native.io {
        StageIo::Pixel { inputs, .. } => inputs,
        _ => &[],
    };
    let outputs: &[Output] = match &native.io {
        StageIo::Vertex(vertex) => &vertex.outputs,
        StageIo::Mesh(mesh) => &mesh.outputs,
        StageIo::Geometry(geometry) => &geometry.outputs,
        _ => &[],
    };
    let mut pairing = pairing::Pairing::new(program);
    for (block, body) in program.blocks.iter().enumerate() {
        for (index, op) in body.ops.iter().enumerate() {
            let site = Site { block, op: index };
            if op.machine.encoding == Encoding::Exp {
                io.exports.push(exports::export(site, op, outputs)?);
            } else if op.machine.name().starts_with("v_interp_") {
                pairing.interpolation(site, op, attributes, &mut io)?;
            }
        }
    }
    pairing.leftovers(&mut io);
    Ok(io)
}

/// The refusal `what` at the instruction at byte `offset`.
const fn refusal(offset: u32, what: &'static str) -> FrontError {
    FrontError::Refusal { offset, what }
}
