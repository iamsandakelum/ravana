//! The lanes a card's driver gives each stage's waves, measured: tiny
//! programs set the bit of each of their waves' lane counts in a word of
//! their own, so the word holds every size the driver gave them.
//! Compute programs of 64 threads a group and of 32 with no wave size
//! asked, and of 64 asking for waves of 64 and of 32 where the card runs
//! that size; a vertex program whose triangles all fall outside the area
//! drawn; a pixel program covering that area; and a mesh program of 64
//! threads making nothing. Ravana's own DXIL writer makes them, so no
//! shader compiler is needed, and they run once on a queue of their own on
//! the runtime's device.

use std::fmt;

use ravana_d3d::{
    Buffer, Commands, ComputeProgram, D3dResult, Gpu, GraphicsProgram, MemoryKind, RootParameter,
    RootView,
};
use ravana_programs::dxil::op::Operation;
use ravana_programs::dxil::signature::{Component, Element, Interpolation, Semantic};
use ravana_programs::dxil::{Block, MeshOutputs, Passes, Predicate};
use ravana_programs::emit::binding::ROOT_SPACE;
use ravana_programs::emit::feeder::plain_pixel;
use ravana_programs::emit::program::{Program, Shape};
use windows::Win32::Graphics::Direct3D12::ID3D12Device;

/// The code of a bitwise or among DXIL's atomic operations.
const OR: u32 = 2;

/// The threads of a mesh probe's group.
const GROUP: u32 = 64;

/// The groups each compute and mesh probe runs.
const GROUPS: u32 = 4;

/// The vertices the vertex probe draws: 64 triangles.
const VERTICES: u32 = 192;

/// The width and height in pixels of the area the probes draw over.
const AREA: [u32; 2] = [64, 64];

/// A probe: what it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Probe {
    /// A compute program.
    Compute {
        /// The threads of its group.
        threads: u32,
        /// The lanes it asks its waves to have, if it asks.
        asked: Option<u32>,
    },
    /// A vertex program.
    Vertex,
    /// A pixel program.
    Pixel,
    /// A mesh program of 64 threads a group.
    Mesh,
}

/// The probes, in the order of their words and of the log's.
pub(crate) const PROBES: [Probe; 7] = [
    Probe::Compute {
        threads: 64,
        asked: None,
    },
    Probe::Compute {
        threads: 32,
        asked: None,
    },
    Probe::Compute {
        threads: 64,
        asked: Some(64),
    },
    Probe::Compute {
        threads: 64,
        asked: Some(32),
    },
    Probe::Vertex,
    Probe::Pixel,
    Probe::Mesh,
];

/// The bytes of the words the probes write.
const WORDS_BYTES: usize = PROBES.len() * 4;

impl Probe {
    /// Whether it runs on a card whose waves have `least` to `most` lanes,
    /// running mesh programs when `meshes`: one asking for a size the card
    /// runs no waves of, or a mesh program on a card without them, does not.
    pub(crate) const fn runs(self, (least, most): (u32, u32), meshes: bool) -> bool {
        match self {
            Self::Compute {
                asked: Some(lanes), ..
            } => least <= lanes && lanes <= most,
            Self::Mesh => meshes,
            Self::Compute { asked: None, .. } | Self::Vertex | Self::Pixel => true,
        }
    }
}

impl fmt::Display for Probe {
    /// Writes what it runs, as the log names it.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Compute {
                threads,
                asked: None,
            } => write!(formatter, "compute of {threads}"),
            Self::Compute {
                threads,
                asked: Some(lanes),
            } => write!(formatter, "compute of {threads} asking {lanes}"),
            Self::Vertex => formatter.write_str("vertex"),
            Self::Pixel => formatter.write_str("pixel"),
            Self::Mesh => formatter.write_str("mesh"),
        }
    }
}

/// What a probe found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seen {
    /// The lane counts its waves had, a bit each: bit 5 for waves of 32.
    Lanes(u32),
    /// Not run: the card runs no waves of the size it asks for, or no mesh
    /// programs.
    Skipped,
    /// The driver refused its pipeline.
    Refused,
}

impl fmt::Display for Seen {
    /// Writes the sizes its waves had, joined by `+`, `none` where no wave
    /// wrote, or that it was not run or was refused.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Lanes(0) => formatter.write_str("none"),
            Self::Lanes(bits) => {
                let sizes: Vec<String> = (0..u32::BITS)
                    .filter(|bit| bits & (1 << bit) != 0)
                    .map(|bit| (1_u64 << bit).to_string())
                    .collect();
                formatter.write_str(&sizes.join("+"))
            }
            Self::Skipped => formatter.write_str("not run"),
            Self::Refused => formatter.write_str("refused"),
        }
    }
}

/// What each probe found, as the log tells it: `compute of 64 64, ...`.
pub(crate) fn told(seen: &[Seen; PROBES.len()]) -> String {
    PROBES
        .iter()
        .zip(seen)
        .map(|(probe, seen)| format!("{probe} {seen}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A probe's pipeline.
#[derive(Debug)]
enum Made {
    /// A compute probe's.
    Compute(ComputeProgram),
    /// A vertex, pixel or mesh probe's.
    Graphics(GraphicsProgram, Probe),
}

impl Made {
    /// Records the probe's work into `commands`, its programs writing
    /// `words`.
    fn record(&self, commands: &mut Commands<'_>, words: &Buffer) {
        match self {
            Self::Compute(program) => {
                commands.use_program(program);
                commands.root_uav(0, words);
                commands.dispatch(GROUPS, 1, 1);
            }
            Self::Graphics(program, probe) => {
                commands.use_graphics(program);
                commands.graphics_root_uav(0, words);
                match probe {
                    Probe::Mesh => commands.dispatch_mesh([GROUPS, 1, 1], AREA),
                    Probe::Pixel => commands.draw_triangles((words, 0, &[]), 3, AREA),
                    Probe::Vertex | Probe::Compute { .. } => {
                        commands.draw_triangles((words, 0, &[]), VERTICES, AREA);
                    }
                }
            }
        }
    }
}

/// What each of [`PROBES`] finds on `device`, whose waves have `lanes`
/// lanes at the least and most, running mesh programs when `meshes`. A
/// probe whose pipeline the driver refuses is told so and the rest run.
///
/// # Errors
///
/// Returns the error of the queue, the buffer or the run the device
/// refuses.
pub(crate) fn measure(
    device: &ID3D12Device,
    lanes: (u32, u32),
    meshes: bool,
) -> D3dResult<[Seen; PROBES.len()]> {
    let mut gpu = Gpu::with_device(device.clone())?;
    let words = Buffer::committed(&gpu, MemoryKind::System, WORDS_BYTES as u64, true)?;
    let made: Vec<Option<D3dResult<Made>>> = PROBES
        .iter()
        .zip(0_u32..)
        .map(|(&probe, word)| probe.runs(lanes, meshes).then(|| make(&gpu, probe, word)))
        .collect();
    gpu.run(|commands| {
        for made in made.iter().flatten().flatten() {
            made.record(commands, &words);
        }
    })?;
    let mut bytes = [0; WORDS_BYTES];
    let read = words.read(0, &mut bytes);
    let mut seen = [Seen::Skipped; PROBES.len()];
    for ((seen, made), word) in seen.iter_mut().zip(&made).zip(bytes.as_chunks::<4>().0) {
        *seen = match made {
            None => Seen::Skipped,
            Some(Err(_)) => Seen::Refused,
            Some(Ok(_)) if read => Seen::Lanes(u32::from_le_bytes(*word)),
            Some(Ok(_)) => Seen::Lanes(0),
        };
    }
    Ok(seen)
}

/// The root parameters every probe's pipeline takes: the words, a root
/// view to read and write at the root views' register space.
const PARAMETERS: [RootParameter; 1] = [RootParameter::View {
    kind: RootView::Uav,
    register: 0,
    space: ROOT_SPACE,
}];

/// The pipeline of `probe` on `gpu`, its programs writing word `word`.
///
/// # Errors
///
/// Returns the error of the pipeline the device refuses.
fn make(gpu: &Gpu, probe: Probe, word: u32) -> D3dResult<Made> {
    match probe {
        Probe::Compute { threads, asked } => {
            ComputeProgram::from_dxil(gpu, &compute(threads, asked, word), &PARAMETERS, false)
                .map(Made::Compute)
        }
        Probe::Vertex => GraphicsProgram::vertex(
            gpu,
            &vertex(false, Some(word)),
            &plain_pixel().container,
            &[],
            &PARAMETERS,
            false,
        )
        .map(|program| Made::Graphics(program, probe)),
        Probe::Pixel => GraphicsProgram::vertex(
            gpu,
            &vertex(true, None),
            &pixel(word),
            &[],
            &PARAMETERS,
            false,
        )
        .map(|program| Made::Graphics(program, probe)),
        Probe::Mesh => GraphicsProgram::mesh(
            gpu,
            &mesh(word),
            &plain_pixel().container,
            &PARAMETERS,
            false,
        )
        .map(|program| Made::Graphics(program, probe)),
    }
}

/// Ors the lane count of the wave running it into word `word` of the root
/// view, in `block` of `program`.
fn write_lanes(program: &mut Program, block: Block, word: u32) {
    let types = program.types;
    let words = program.root_uav(0);
    let count = program
        .module
        .operation(Operation::WaveGetLaneCount, types.int, types.int, &[]);
    let lanes = program
        .module
        .call_operation(block, count, Operation::WaveGetLaneCount, &[]);
    let atomic = program.module.operation(
        Operation::AtomicBinOp,
        types.int,
        types.int,
        &[
            types.handle,
            types.int,
            types.int,
            types.int,
            types.int,
            types.int,
        ],
    );
    let code = program.module.i32(OR);
    let at = program.module.i32(word * 4);
    let undefined = program.module.undef(types.int);
    program.module.call_operation(
        block,
        atomic,
        Operation::AtomicBinOp,
        &[words, code, at, undefined, undefined, lanes],
    );
}

/// The container of a compute probe of `threads` threads a group asking
/// its waves to have `asked` lanes, or not asking, writing word `word`.
pub(crate) fn compute(threads: u32, asked: Option<u32>, word: u32) -> Vec<u8> {
    let mut program = Program::new(
        Shape::Compute {
            threads: [threads, 1, 1],
        },
        0,
    );
    program.wave_size = asked;
    let block = program.entry;
    write_lanes(&mut program, block, word);
    program.module.ret(block);
    program.finish(Passes::ALL).container
}

/// The element of a position, which a vertex program writes and a mesh
/// program declares.
fn position() -> Element {
    Element {
        name: String::from("SV_Position"),
        index: 0,
        semantic: Semantic::Position,
        component: Component::F32,
        interpolation: Interpolation::NoPerspective,
        rows: 1,
        columns: 4,
        start: Some((0, 0)),
        used: 0xF,
    }
}

/// The container of a vertex probe: each vertex placed by its id in a
/// triangle covering the area drawn when `covering`, else outside it, so
/// every triangle is clipped; writing word `word` where one is given.
pub(crate) fn vertex(covering: bool, word: Option<u32>) -> Vec<u8> {
    let mut program = Program::new(Shape::Vertex, 0);
    let block = program.entry;
    let types = program.types;
    let [low, high, zero, one] =
        [-1.0_f32, 3.0, 0.0, 1.0].map(|value| program.module.f32(value.to_bits()));
    let away = program.module.f32(2.0_f32.to_bits());
    let place = if covering {
        program.inputs = vec![Element {
            name: String::from("SV_VertexID"),
            index: 0,
            semantic: Semantic::VertexId,
            component: Component::U32,
            interpolation: Interpolation::Undefined,
            rows: 1,
            columns: 1,
            start: Some((0, 0)),
            used: 1,
        }];
        let load = program.module.operation(
            Operation::LoadInput,
            types.int,
            types.int,
            &[types.int, types.int, types.byte, types.int],
        );
        let [element, row] = [0, 0].map(|value| program.module.i32(value));
        let column = program.module.i8(0);
        let undefined = program.module.undef(types.int);
        let id = program.module.call_operation(
            block,
            load,
            Operation::LoadInput,
            &[element, row, column, undefined],
        );
        let [second, third] = [1, 2].map(|value| program.module.i32(value));
        let right = program.module.compare(block, Predicate::Eq, id, second);
        let up = program.module.compare(block, Predicate::Eq, id, third);
        [
            program.module.select(block, right, high, low),
            program.module.select(block, up, high, low),
        ]
    } else {
        [away, away]
    };
    program.outputs = vec![position()];
    let store = program.module.operation(
        Operation::StoreOutput,
        types.float,
        types.void,
        &[types.int, types.int, types.byte, types.float],
    );
    let [element, row] = [0, 0].map(|value| program.module.i32(value));
    for (column, value) in (0_u8..).zip([place[0], place[1], zero, one]) {
        let column = program.module.i8(column);
        program.module.call_operation(
            block,
            store,
            Operation::StoreOutput,
            &[element, row, column, value],
        );
    }
    if let Some(word) = word {
        write_lanes(&mut program, block, word);
    }
    program.module.ret(block);
    program.finish(Passes::ALL).container
}

/// The container of a pixel probe writing 0 to its render target and word
/// `word`.
pub(crate) fn pixel(word: u32) -> Vec<u8> {
    let mut program = Program::new(Shape::Pixel { early_depth: false }, 0);
    program.outputs = vec![Element {
        name: String::from("SV_Target"),
        index: 0,
        semantic: Semantic::Target,
        component: Component::F32,
        interpolation: Interpolation::Undefined,
        rows: 1,
        columns: 4,
        start: Some((0, 0)),
        used: 0xF,
    }];
    let block = program.entry;
    let types = program.types;
    write_lanes(&mut program, block, word);
    let zero = program.module.f32(0);
    let store = program.module.operation(
        Operation::StoreOutput,
        types.float,
        types.void,
        &[types.int, types.int, types.byte, types.float],
    );
    let [element, row] = [0, 0].map(|value| program.module.i32(value));
    for column in 0..4 {
        let column = program.module.i8(column);
        program.module.call_operation(
            block,
            store,
            Operation::StoreOutput,
            &[element, row, column, zero],
        );
    }
    program.module.ret(block);
    program.finish(Passes::ALL).container
}

/// The container of a mesh probe of 64 threads a group, each placing a
/// vertex of its own outside the area drawn and making no triangle,
/// writing word `word`.
pub(crate) fn mesh(word: u32) -> Vec<u8> {
    let mut program = Program::new(
        Shape::Mesh(MeshOutputs {
            threads: [GROUP, 1, 1],
            vertices: GROUP,
            primitives: 1,
            topology: 2,
        }),
        0,
    );
    program.outputs = vec![position()];
    let block = program.entry;
    let types = program.types;
    let counts = program.module.operation(
        Operation::SetMeshOutputCounts,
        types.void,
        types.void,
        &[types.int, types.int],
    );
    let [vertices, triangles] = [GROUP, 0].map(|value| program.module.i32(value));
    program.module.call_operation(
        block,
        counts,
        Operation::SetMeshOutputCounts,
        &[vertices, triangles],
    );
    let flat = program.module.operation(
        Operation::FlattenedThreadIdInGroup,
        types.int,
        types.int,
        &[],
    );
    let thread =
        program
            .module
            .call_operation(block, flat, Operation::FlattenedThreadIdInGroup, &[]);
    let store = program.module.operation(
        Operation::StoreVertexOutput,
        types.float,
        types.void,
        &[types.int, types.int, types.byte, types.float, types.int],
    );
    let [element, row] = [0, 0].map(|value| program.module.i32(value));
    let place = [2.0_f32, 2.0, 0.0, 1.0].map(|value| program.module.f32(value.to_bits()));
    for (column, value) in (0_u8..).zip(place) {
        let column = program.module.i8(column);
        program.module.call_operation(
            block,
            store,
            Operation::StoreVertexOutput,
            &[element, row, column, value, thread],
        );
    }
    write_lanes(&mut program, block, word);
    program.module.ret(block);
    program.finish(Passes::ALL).container
}
