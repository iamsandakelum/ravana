//! The lanes a card's driver gives each stage's waves, measured, and a
//! compute program run once over a buffer of words. Tiny programs set the
//! bit of each of their waves' lane counts in a word of their own, so the
//! word holds every size the driver gave them: compute programs of 64
//! threads a group and of 32 with no wave size asked, and of 64 asking for
//! waves of 64 and of 32 where the card runs that size; a vertex program
//! whose triangles all fall outside the area drawn; a pixel program
//! covering that area; and a mesh program of 64 threads making nothing.
//! Ravana's own DXIL writer makes them, which this crate does not hold, so
//! the caller hands its makers in; they run once on a queue of their own on
//! the device given.

use std::fmt;

use windows::Win32::Graphics::Direct3D12::ID3D12Device;

use crate::{
    Buffer, Commands, ComputeProgram, D3dError, D3dResult, Gpu, GraphicsProgram, MemoryKind,
    RootParameter, RootView,
};

/// The groups each compute and mesh probe runs.
const GROUPS: u32 = 4;

/// The vertices the vertex probe draws: 64 triangles.
const VERTICES: u32 = 192;

/// The vertices of the pixel probe's one triangle, which covers the area.
const COVERING: u32 = 3;

/// The width and height in pixels of the area the probes draw over.
const AREA: [u32; 2] = [64, 64];

/// The root constants a program run over words is given at the least: the
/// most user data the console's programs read.
const CONSTANTS: u32 = 16;

/// What makes the probes' programs, each a DXIL container: Ravana's own
/// writer, which the caller holds.
#[derive(Debug, Clone, Copy)]
pub struct Makers {
    /// A compute program of a group of the first number's threads, asking
    /// its waves for the lanes given or not asking, writing the word of the
    /// last number.
    pub compute: fn(u32, Option<u32>, u32) -> Vec<u8>,
    /// A vertex program, its triangles covering the area drawn when told
    /// so and else outside it, writing the word given where one is.
    pub vertex: fn(bool, Option<u32>) -> Vec<u8>,
    /// A pixel program writing the word given.
    pub pixel: fn(u32) -> Vec<u8>,
    /// A mesh program of 64 threads a group making nothing, writing the
    /// word given.
    pub mesh: fn(u32) -> Vec<u8>,
    /// A pixel program writing no word, which finishes a vertex or mesh
    /// probe's pipeline.
    pub quiet_pixel: fn() -> Vec<u8>,
    /// The register space of the root view every program writes its word
    /// in, at register 0.
    pub space: u32,
}

/// A probe: what it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Probe {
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
pub const PROBES: [Probe; 7] = [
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
    pub const fn runs(self, (least, most): (u32, u32), meshes: bool) -> bool {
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
pub enum Seen {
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
pub fn told(seen: &[Seen; PROBES.len()]) -> String {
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
                    Probe::Pixel => commands.draw_triangles((words, 0, &[]), COVERING, AREA),
                    Probe::Vertex | Probe::Compute { .. } => {
                        commands.draw_triangles((words, 0, &[]), VERTICES, AREA);
                    }
                }
            }
        }
    }
}

/// What each of [`PROBES`] finds on `device`, whose waves have `lanes`
/// lanes at the least and most, running mesh programs when `meshes`, their
/// programs made by `makers`. A probe whose pipeline the driver refuses is
/// told so and the rest run.
///
/// # Errors
///
/// Returns the error of the queue, the buffer or the run the device
/// refuses.
pub fn measure(
    device: &ID3D12Device,
    lanes: (u32, u32),
    meshes: bool,
    makers: &Makers,
) -> D3dResult<[Seen; PROBES.len()]> {
    let mut gpu = Gpu::with_device(device.clone())?;
    let words = Buffer::committed(&gpu, MemoryKind::System, WORDS_BYTES as u64, true)?;
    let made: Vec<Option<D3dResult<Made>>> = PROBES
        .iter()
        .zip(0_u32..)
        .map(|(&probe, word)| {
            probe
                .runs(lanes, meshes)
                .then(|| make(&gpu, makers, probe, word))
        })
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

/// The pipeline of `probe` on `gpu`, its programs made by `makers` writing
/// word `word` of the root view at register 0 of their space.
///
/// # Errors
///
/// Returns the error of the pipeline the device refuses.
fn make(gpu: &Gpu, makers: &Makers, probe: Probe, word: u32) -> D3dResult<Made> {
    let parameters = [RootParameter::View {
        kind: RootView::Uav,
        register: 0,
        space: makers.space,
    }];
    match probe {
        Probe::Compute { threads, asked } => ComputeProgram::from_dxil(
            gpu,
            &(makers.compute)(threads, asked, word),
            &parameters,
            false,
        )
        .map(Made::Compute),
        Probe::Vertex => GraphicsProgram::vertex(
            gpu,
            &(makers.vertex)(false, Some(word)),
            &(makers.quiet_pixel)(),
            &[],
            &parameters,
            false,
        )
        .map(|program| Made::Graphics(program, probe)),
        Probe::Pixel => GraphicsProgram::vertex(
            gpu,
            &(makers.vertex)(true, None),
            &(makers.pixel)(word),
            &[],
            &parameters,
            false,
        )
        .map(|program| Made::Graphics(program, probe)),
        Probe::Mesh => GraphicsProgram::mesh(
            gpu,
            &(makers.mesh)(word),
            &(makers.quiet_pixel)(),
            &parameters,
            false,
        )
        .map(|program| Made::Graphics(program, probe)),
    }
}

/// The words a compute program's groups leave in the buffer of its root
/// view, run once on `gpu`: `program`, a DXIL container, run as `groups`
/// groups along X, `constants` its root constants at `b0`, the rest of the
/// console's user data 0, and a buffer of `words` words of 0 its root view
/// for reading and writing at the register and space of `view`.
///
/// # Errors
///
/// Returns the error of the pipeline, the buffer or the run the device
/// refuses, and a range error for more constants than the console's user
/// data holds or a buffer the processor cannot read back.
pub fn run_words(
    gpu: &mut Gpu,
    program: &[u8],
    (constants, groups): (&[u32], u32),
    (register, space): (u32, u32),
    words: usize,
) -> D3dResult<Vec<u32>> {
    if constants.len() > CONSTANTS as usize {
        return Err(D3dError::Range("the root constants"));
    }
    let mut given = [0; CONSTANTS as usize];
    given[..constants.len()].copy_from_slice(constants);
    let parameters = [
        RootParameter::Constants {
            register: 0,
            count: CONSTANTS,
        },
        RootParameter::View {
            kind: RootView::Uav,
            register,
            space,
        },
    ];
    let made = ComputeProgram::from_dxil(gpu, program, &parameters, false)?;
    let bytes = words.checked_mul(4).ok_or(D3dError::Range("the words"))?;
    let size = u64::try_from(bytes).map_err(|_| D3dError::Range("the words"))?;
    let buffer = Buffer::committed(gpu, MemoryKind::System, size, true)?;
    if !buffer.write(0, &vec![0; bytes]) {
        return Err(D3dError::Range("the words"));
    }
    gpu.run(|commands| {
        commands.use_program(&made);
        commands.root_constants(0, &given);
        commands.root_uav(1, &buffer);
        commands.dispatch(groups, 1, 1);
    })?;
    let mut out = vec![0; bytes];
    if !buffer.read(0, &mut out) {
        return Err(D3dError::Range("the words"));
    }
    Ok(out
        .as_chunks::<4>()
        .0
        .iter()
        .map(|word| u32::from_le_bytes(*word))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::{CONSTANTS, PROBES, Probe, Seen, run_words, told};
    use crate::{D3dError, Gpu};

    /// A probe asks for a size the card runs only, and a mesh probe runs only
    /// on a card with mesh programs; the rest always run.
    #[test]
    fn which_probes_run() {
        let asking = |lanes| Probe::Compute {
            threads: 64,
            asked: Some(lanes),
        };
        assert!(asking(64).runs((32, 64), false));
        assert!(!asking(64).runs((32, 32), true));
        assert!(asking(32).runs((32, 32), true));
        assert!(!asking(32).runs((4, 4), true));
        assert!(Probe::Mesh.runs((32, 32), true));
        assert!(!Probe::Mesh.runs((32, 64), false));
        assert!(Probe::Vertex.runs((4, 4), false));
        assert!(Probe::Pixel.runs((4, 4), false));
    }

    /// The log names each probe with what it found: the sizes its waves
    /// had, joined by `+`, `none`, `not run` or `refused`.
    #[test]
    fn tells_what_each_probe_found() {
        let seen = [
            Seen::Lanes(64),
            Seen::Lanes(32),
            Seen::Lanes(64),
            Seen::Skipped,
            Seen::Lanes(32 | 64),
            Seen::Lanes(0),
            Seen::Refused,
        ];
        assert_eq!(seen.len(), PROBES.len());
        assert_eq!(
            told(&seen),
            "compute of 64 64, compute of 32 32, compute of 64 asking 64 64, \
             compute of 64 asking 32 not run, vertex 32+64, pixel none, mesh refused"
        );
    }

    /// More root constants than the console's user data holds are refused
    /// before any pipeline is made.
    #[test]
    fn refuses_more_constants_than_user_data_holds() {
        if let Ok(mut gpu) = Gpu::warp() {
            let constants = vec![0; CONSTANTS as usize + 1];
            let made = run_words(&mut gpu, &[], (&constants, 1), (1, 1), 8);
            assert!(matches!(made, Err(D3dError::Range("the root constants"))));
        }
    }
}
