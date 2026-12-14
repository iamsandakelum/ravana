//! The fill light's passes on the card, spec 09 3.19.4 and 3.19.5: compiled
//! from `passes.hlsl` the first time they are needed, a part at a time,
//! over the root signature the first part declares, with the tiles and the
//! grid they keep from frame to frame in the card's own memory, the depth
//! the reflections' pre-pass reads kept beside them at the picture's size,
//! and recorded after a program in the order it needs, each waiting for
//! the writes before it.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_RESOURCE_BARRIER,
    D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_UAV,
    D3D12_RESOURCE_UAV_BARRIER, D3D12_SHADER_BYTECODE, ID3D12Device, ID3D12GraphicsCommandList,
    ID3D12PipelineState, ID3D12RootSignature,
};

use super::{Program, Settings, Targets};
use crate::host::Host;
use crate::memory::factory::{self, Buffer, Kind};

/// The passes' programs.
const SOURCE: &str = include_str!("passes.hlsl");

/// The tiles across and down the picture.
pub const TILES: [u32; 2] = [64, 36];

/// The grid's points across and down.
pub const GRID: [u32; 2] = [160, 90];

/// The tiles in all.
const TILE_COUNT: u64 = 64 * 36;

/// The cells of the memory of the room's light by direction, 32 by 32
/// over an octahedral map of the world's directions around the eye.
const MEMORY_CELLS: u64 = 32 * 32;

/// The groups of 64 cells the lobe's pass runs in.
const LOBE_GROUPS: u32 = 16;

/// The tiles' bytes, a float4 each: every tile's light, the slow mean,
/// every tile's point, 25 marks a tile, the slow mean of the tiles that
/// show surfaces, every tile's normal over how far it faces the eye, the
/// room's level, the camera kept, two a cell of the memory of the room's
/// light and sky by direction, and one a cell of that light over a lobe.
pub const TILE_BYTES: u64 =
    (2 * TILE_COUNT + 1 + 25 * TILE_COUNT + 1 + TILE_COUNT + 1 + 3 + 3 * MEMORY_CELLS) * 16;

/// The grid's bytes: five float4 a point, the light around it by colour,
/// the share of the sky its surface sees, and the steady share it keeps
/// from frame to frame.
pub const GRID_BYTES: u64 = 160 * 90 * 5 * 16;

/// The camera the passes read the title's depth by: the near plane its
/// depth is reversed about, in metres, and the tangent of half its vertical
/// field of view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lens {
    /// The near plane.
    pub near: f32,
    /// The tangent of half the vertical field of view.
    pub half_height: f32,
}

/// The game's camera on a Series X before its upscaler names one: a near
/// plane of 0.15 metres and a vertical field of view of 0.6606 radians.
pub const GAME_LENS: Lens = Lens {
    near: 0.15,
    half_height: 0.342_86,
};

/// The camera the game's last upscale dispatch named, as [`Lens::packed`]
/// keeps it; 0 before the first.
static NAMED: AtomicU64 = AtomicU64::new(0);

/// The tangent of half the vertical field of view the camera's rows gave
/// at the reflections' last dispatch, as its bits; 0 before the first.
static ROWS: AtomicU32 = AtomicU32::new(0);

/// The least and the most tangent of half the vertical field of view the
/// camera's rows are taken with.
const ROWS_HALF_HEIGHT: (f32, f32) = (0.05, 5.0);

impl Lens {
    /// The camera of a near plane `near` metres away and a vertical field
    /// of view of `fov_y` radians; none unless the plane is a finite
    /// distance above zero and the field of view lies between a hundredth
    /// of a radian and a half turn.
    pub fn named(near: f32, fov_y: f32) -> Option<Self> {
        (near.is_finite() && near > 0.0 && fov_y > 0.01 && fov_y < std::f32::consts::PI).then(
            || Self {
                near,
                half_height: (fov_y / 2.0).tan(),
            },
        )
    }

    /// Both numbers as one word.
    fn packed(self) -> u64 {
        u64::from(self.near.to_bits()) << 32 | u64::from(self.half_height.to_bits())
    }

    /// The camera `word` keeps; none for 0.
    fn unpacked(word: u64) -> Option<Self> {
        (word != 0).then(|| Self {
            near: f32::from_bits(u32::try_from(word >> 32).unwrap_or(0)),
            half_height: f32::from_bits(u32::try_from(word & 0xFFFF_FFFF).unwrap_or(0)),
        })
    }
}

/// Notes the camera an upscale dispatch of the game's names, its near plane
/// `near` and its vertical field of view `fov_y` radians, for the passes
/// after; one out of reason is passed over.
pub fn note_lens(near: f32, fov_y: f32) {
    if let Some(lens) = Lens::named(near, fov_y) {
        NAMED.store(lens.packed(), Ordering::Relaxed);
    }
}

/// Notes the camera's `rows` the reflections' program reads as it is
/// recorded, three rows of three whose columns are the rays for the right
/// edge, the top and the middle of the picture, for the passes after;
/// rows out of reason are passed over.
pub fn note_rows(rows: &[f32; 9]) {
    if let Some(half_height) = rows_half_height(rows) {
        ROWS.store(half_height.to_bits(), Ordering::Relaxed);
    }
}

/// The tangent of half the vertical field of view `rows` give: the top's
/// ray's length over the middle's; none unless finite and between the
/// bounds of `ROWS_HALF_HEIGHT`.
pub fn rows_half_height(rows: &[f32; 9]) -> Option<f32> {
    let length = |at: usize| {
        (rows[at] * rows[at] + rows[3 + at] * rows[3 + at] + rows[6 + at] * rows[6 + at]).sqrt()
    };
    let (top, middle) = (length(1), length(2));
    let half_height = top / middle;
    (half_height.is_finite() && (ROWS_HALF_HEIGHT.0..=ROWS_HALF_HEIGHT.1).contains(&half_height))
        .then_some(half_height)
}

/// The camera the passes read depth by: the one the game's last upscale
/// dispatch named; else, with `rows` asked, [`GAME_LENS`]'s near plane and
/// the field of view the camera's rows last gave, as on the game's own
/// upscaler on a Series X, which names none; else [`GAME_LENS`].
pub fn lens(rows: bool) -> Lens {
    lens_from(
        NAMED.load(Ordering::Relaxed),
        ROWS.load(Ordering::Relaxed),
        rows,
    )
}

/// [`lens`] from the camera `named` keeps, the bits of the tangent the
/// rows gave, 0 for none, and whether `rows` are asked.
pub fn lens_from(named: u64, rows_bits: u32, rows: bool) -> Lens {
    Lens::unpacked(named)
        .or_else(|| {
            (rows && rows_bits != 0).then(|| Lens {
                near: GAME_LENS.near,
                half_height: f32::from_bits(rows_bits),
            })
        })
        .unwrap_or(GAME_LENS)
}

/// How far a frame's mean moves the slow mean.
const SETTLE_RATE: f32 = 0.04;

/// How many times the estimate the light a program left may reach.
const CEILING: f32 = 4.0;

/// The root constants the passes take.
const CONSTANTS: u32 = 16;

/// The root constants, as words.
pub type Constants = [u32; 16];

/// The mode's bit for reflections' stand-ins from the room's light by
/// direction.
pub const MODE_ROOM: u32 = 1;

/// The mode's bit for the alpha layer's reflections.
pub const MODE_ALPHA: u32 = 2;

/// The mode's bit for reflections keeping the game's sky where their way
/// reaches it inside the picture.
pub const MODE_SKY: u32 = 4;

/// The mode's bit for reflections shaded in creases and by how open their
/// ways are.
pub const MODE_SHADE: u32 = 8;

/// The mode's bit for the glass's own depth bound.
pub const MODE_ORIGIN: u32 = 16;

/// The mode's bit for the camera's rows bound.
pub const MODE_CAMERA: u32 = 32;

/// The mode's bit for the share of the sky a surface sees taking what lies
/// above the picture from the memory.
pub const MODE_SEEN: u32 = 64;

/// The mode's bit for a shaded reflection's held way bringing the light
/// of the surface holding it, the creases left out.
pub const MODE_HELD: u32 = 128;

/// The mode's bit for the lift leaving its creases to the game's own
/// screen-space cones.
pub const MODE_CONES: u32 = 256;

/// The mode's bit for the share of the sky a surface sees counting a way
/// held only by a surface at least two metres off.
pub const MODE_FAR: u32 = 512;

/// The mode's bit for the steady share of the sky.
pub const MODE_STEADY: u32 = 2048;

/// The mode's bit for the game's own light cut to the share of the sky a
/// place sees under a ceiling.
pub const MODE_COVER: u32 = 4096;

/// The mode's bit for the estimate following a level each grid point
/// keeps settled.
pub const MODE_HOLD_SETTLE: u32 = 8192;

/// The mode's bit for reflections keeping the game's sky where their way
/// leaves the picture through its top over the sky and the memory is
/// sure it saw the sky that way.
pub const MODE_ABOVE: u32 = 16384;

/// The mode's bit for the picture's depth read from the depth the
/// reflections' pre-pass read, kept, in place of the depth's view.
pub const MODE_KEPT: u32 = 32768;

/// The mode's bit for the lift reading the grid at each texel's own place,
/// moved by no noise.
pub const MODE_SMOOTH: u32 = 65536;

/// The mode's bit for a texel none of the four points around it shows the
/// surface of taking the light of those further around.
pub const MODE_THIN: u32 = 131_072;

/// The mode's bit for the game's own light held under four times the
/// estimate only where a ceiling stands over the place, each point of the
/// grid marching up for one.
pub const MODE_OPEN: u32 = 262_144;

/// The mode's bit for the way up from a point of the grid starting lower
/// and counting a ceiling from a tenth of a metre up, and a roof the
/// picture shows from above that the way comes out over.
pub const MODE_ROOFS: u32 = 524_288;

/// The mode's bit for the open places' hold above the picture's top taken
/// softly from the memory, read between its cells and weighed by how sure
/// they are, in place of the first cell it is sure of.
pub const MODE_SOFT: u32 = 1_048_576;

/// What a reflections' dispatch is filled with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rays {
    /// The estimate along the reflected direction from the grid, as
    /// before the room's light.
    Estimate,
    /// The room's light by direction, for the opaque layer, whose passes
    /// keep the room's level and its memory.
    OpaqueRoom,
    /// The room's light by direction, for the alpha layer, from the glass's
    /// own depth.
    AlphaRoom,
}

/// A pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Samples the light visible surfaces send out into the tiles.
    Sample,
    /// Moves the slow mean towards the tiles' mean.
    Settle,
    /// Finds the point each tile's centre shows.
    Locate,
    /// Spreads the tiles' light over the grid.
    Spread,
    /// Spreads the tiles' light over the grid as [`Step::Spread`] does,
    /// four threads sharing each point's tiles, which a group keeps in its
    /// own memory.
    Split,
    /// Finds the share of the sky and the cover of each point of the grid
    /// that [`Step::Split`] leaves.
    Cover,
    /// Keeps the steady share of the sky at each point of the grid.
    Steady,
    /// Raises the diffuse light to the estimate.
    Lift,
    /// Holds the haze under its ceiling.
    Haze,
    /// Puts the estimate into the reflections.
    Reflect,
    /// Moves the room's level and keeps its light by direction.
    Remember,
    /// Takes the room's light by direction over a wide lobe.
    Blur,
    /// Keeps the picture's depth the reflections' pre-pass reads.
    Keep,
    /// Holds the light transparent surfaces and particles are drawn with
    /// under its ceiling.
    Particles,
}

impl Step {
    /// Every pass, in the order the pipelines are kept.
    pub const ALL: [Self; 14] = [
        Self::Sample,
        Self::Settle,
        Self::Locate,
        Self::Spread,
        Self::Split,
        Self::Cover,
        Self::Steady,
        Self::Lift,
        Self::Haze,
        Self::Reflect,
        Self::Remember,
        Self::Blur,
        Self::Keep,
        Self::Particles,
    ];

    /// The define its part of the source is compiled with, and its entry.
    const fn part(self) -> (&'static str, &'static str) {
        match self {
            Self::Sample => ("SAMPLE_PASS", "sample_tiles"),
            Self::Settle => ("SETTLE_PASS", "settle_mean"),
            Self::Locate => ("LOCATE_PASS", "locate_tiles"),
            Self::Spread => ("SPREAD_PASS", "spread_grid"),
            Self::Split => ("SPLIT_PASS", "spread_split"),
            Self::Cover => ("COVER_PASS", "cover_grid"),
            Self::Steady => ("STEADY_PASS", "steady_sky"),
            Self::Lift => ("LIFT_PASS", "lift_diffuse"),
            Self::Haze => ("HAZE_PASS", "cap_haze"),
            Self::Reflect => ("REFLECT_PASS", "fill_reflections"),
            Self::Remember => ("REMEMBER_PASS", "remember_room"),
            Self::Blur => ("BLUR_PASS", "blur_room"),
            Self::Keep => ("KEEP_PASS", "keep_depth"),
            Self::Particles => ("PARTICLES_PASS", "hold_particles"),
        }
    }
}

/// The passes on one device.
#[derive(Debug)]
pub struct Passes {
    /// The root signature every pass declares.
    root: ID3D12RootSignature,
    /// A pipeline a pass, in [`Step::ALL`]'s order.
    pipelines: Vec<ID3D12PipelineState>,
    /// The tiles.
    tiles: Buffer,
    /// The grid.
    grid: Buffer,
}

/// The passes' program with the pass `define` names chosen.
fn source(define: &str) -> String {
    format!("#define {define}\n{SOURCE}")
}

/// The compute pipeline of `code` over `root` on `device`.
fn pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    code: &[u8],
) -> Result<ID3D12PipelineState, String> {
    let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(root.clone())),
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: code.as_ptr().cast(),
            BytecodeLength: code.len(),
        },
        ..Default::default()
    };
    let made = unsafe { device.CreateComputePipelineState(&raw const description) };
    drop(ManuallyDrop::into_inner(description.pRootSignature));
    made.map_err(|error| error.message())
}

impl Passes {
    /// The passes made on `host`'s device: each part compiled, the root
    /// signature from the first, and the tiles and grid in the card's own
    /// memory, zeros to begin with.
    ///
    /// # Errors
    ///
    /// Returns the compiler's or the device's refusal.
    pub fn new(host: &Host) -> Result<Self, String> {
        let device = host.device();
        let mut root: Option<ID3D12RootSignature> = None;
        let mut pipelines = Vec::with_capacity(Step::ALL.len());
        for step in Step::ALL {
            let (define, entry) = step.part();
            let code = crate::helpers::code(&source(define), entry, "cs_5_1")
                .map_err(|error| format!("{entry}: {error}"))?;
            if root.is_none() {
                let made: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &code) }
                    .map_err(|error| error.message())?;
                crate::removal::name(&made, || String::from("the fill light's root signature"));
                root = Some(made);
            }
            let Some(signature) = root.as_ref() else {
                return Err(String::from("no pass declared a root signature"));
            };
            pipelines.push(
                pipeline(device, signature, &code).map_err(|error| format!("{entry}: {error}"))?,
            );
        }
        let root = root.ok_or_else(|| String::from("no pass declared a root signature"))?;
        let buffer = |bytes| {
            factory::make(host, Kind::Unordered, bytes)
                .ok_or_else(|| format!("no buffer of {bytes} bytes"))
        };
        Ok(Self {
            root,
            pipelines,
            tiles: buffer(TILE_BYTES)?,
            grid: buffer(GRID_BYTES)?,
        })
    }

    /// The pipeline of `step`.
    fn pipeline(&self, step: Step) -> Option<&ID3D12PipelineState> {
        let at = Step::ALL.iter().position(|&each| each == step)?;
        self.pipelines.get(at)
    }

    /// The tiles, which tests read back.
    #[cfg(test)]
    pub fn tiles(&self) -> &Buffer {
        &self.tiles
    }

    /// The grid, which tests read back.
    #[cfg(test)]
    pub fn grid(&self) -> &Buffer {
        &self.grid
    }
}

/// The run's passes, made the first time on `host`'s device; none, said
/// once, when they cannot be, and the fill light rests for the run.
pub fn shared(host: &Host) -> Option<&'static Passes> {
    static PASSES: OnceLock<Option<Passes>> = OnceLock::new();
    PASSES
        .get_or_init(|| {
            Passes::new(host)
                .inspect_err(|error| {
                    tracing::warn!(target: "d3d12", %error, "the fill light's passes cannot be made: dark areas keep the game's own light");
                })
                .ok()
        })
        .as_ref()
}

/// The frames begun a depth kept stays the reflections' after the frame it
/// was kept in: a frame's dispatches can be recorded on either side of the
/// next frame's beginning, so the reflections may come a frame after their
/// pre-pass, and one more is spared; a depth kept earlier is the picture of
/// frames gone, as where the pre-pass stopped running.
pub const KEPT_FRAMES: u64 = 2;

/// The depth kept last: the card address of its buffer, its size, and the
/// frame begun the pass keeping it was recorded in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeptLast {
    /// The buffer's card address.
    pub address: u64,
    /// The picture's size it holds.
    pub size: [u32; 2],
    /// The frame begun its pass was recorded in.
    pub frame: u64,
}

/// The depths the reflections' pre-pass reads, kept: a buffer `B` for each
/// size kept at, never one size's rows in another's buffer, all held, as
/// lists recorded with them may still name them, and the depth kept last.
/// A buffer counts as kept only once the pass keeping it is recorded.
#[derive(Debug)]
pub struct KeptDepths<B> {
    /// Each size kept at, with its buffer's card address and the buffer.
    buffers: Vec<([u32; 2], u64, B)>,
    /// The depth kept last; none before the first.
    last: Option<KeptLast>,
}

impl<B> KeptDepths<B> {
    /// None kept, no buffer made.
    pub const fn new() -> Self {
        Self {
            buffers: Vec::new(),
            last: None,
        }
    }

    /// The card address of the buffer a depth of `size` is kept in: the one
    /// held for that size, else the one `make` makes for its bytes, held
    /// from then; none for an empty size or where `make` makes none. The
    /// depth kept last is unchanged until [`KeptDepths::keep`].
    pub fn buffer(
        &mut self,
        size: [u32; 2],
        make: impl FnOnce(u64) -> Option<(u64, B)>,
    ) -> Option<u64> {
        if let Some(&(_, address, _)) = self.buffers.iter().find(|(held, ..)| *held == size) {
            return Some(address);
        }
        let bytes = kept_bytes(size);
        if bytes == 0 {
            return None;
        }
        let (address, buffer) = make(bytes)?;
        self.buffers.push((size, address, buffer));
        Some(address)
    }

    /// Notes the depth of `size` kept in its buffer by a pass recorded in
    /// the frame begun `frame`; nothing where no buffer is held for that
    /// size.
    pub fn keep(&mut self, size: [u32; 2], frame: u64) {
        if let Some(&(_, address, _)) = self.buffers.iter().find(|(held, ..)| *held == size) {
            self.last = Some(KeptLast {
                address,
                size,
                frame,
            });
        }
    }

    /// The card address and size of the depth kept last, where its pass
    /// was recorded no more than [`KEPT_FRAMES`] frames before the frame
    /// begun `frame`; none before the first or where older.
    pub fn fresh(&self, frame: u64) -> Option<(u64, [u32; 2])> {
        self.last
            .filter(|last| frame.saturating_sub(last.frame) <= KEPT_FRAMES)
            .map(|last| (last.address, last.size))
    }
}

impl<B> Default for KeptDepths<B> {
    /// None kept, no buffer made.
    fn default() -> Self {
        Self::new()
    }
}

/// The depths kept on the card.
static KEPT: Mutex<KeptDepths<Buffer>> = Mutex::new(KeptDepths::new());

/// The bytes a kept depth of `size` takes, a float a texel.
pub fn kept_bytes(size: [u32; 2]) -> u64 {
    u64::from(size[0]) * u64::from(size[1]) * 4
}

/// The card address of the buffer the depth of the reflections' pre-pass,
/// of `size`, is kept in on `host`: the one held for that size, else one
/// made for it; none when the card makes none. Nothing counts as kept
/// until [`kept_now`].
pub fn keep_buffer(host: &Host, size: [u32; 2]) -> Option<u64> {
    KEPT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .buffer(size, |bytes| {
            factory::make(host, Kind::Unordered, bytes).map(|made| (made.gpu, made))
        })
}

/// Notes the depth of `size` kept, its pass recorded in the frame begun
/// `frame`.
pub fn kept_now(size: [u32; 2], frame: u64) {
    KEPT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .keep(size, frame);
}

/// The card address of the depth kept last and its size, where kept within
/// [`KEPT_FRAMES`] frames of the frame begun `frame`.
pub fn kept(frame: u64) -> Option<(u64, [u32; 2])> {
    KEPT.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .fresh(frame)
}

/// The passes after `program` over `targets`, each with its groups: after
/// the keeper, the sampling and the slow mean; after the haze pass, its
/// ceiling over the volume; after the diffuse resolve, the lift over the
/// image, behind the grid's making and its steady share of the sky unless
/// it lifts with no estimate,
/// `alone`, to an even light or a floor; after the gather the same with no
/// steady share, which its lift does not read; after the reflections, as `rays`
/// says, the grid's making and the reflections over their image, the
/// room's level, its memory and its lobe before the opaque layer's, or the
/// alpha layer's reflections alone, which take what the opaque layer's
/// passes kept; after the reflections' pre-pass, its depth kept, over the
/// depth's size; after the particles' light's last pass, its ceiling over
/// the volume.
pub fn steps(
    program: Program,
    targets: &Targets,
    (alone, rays): (bool, Rays),
) -> Vec<(Step, [u32; 3])> {
    let tiles = [TILES[0] / 8, TILES[1] / 4, 1];
    let grid = [GRID[0] / 32, GRID[1] / 2, 1];
    let [width, height] = targets.size;
    let over_image = [width.div_ceil(8), height.div_ceil(8), 1];
    match program {
        Program::Emitted => vec![(Step::Sample, tiles), (Step::Settle, [1, 1, 1])],
        Program::Haze => vec![(
            Step::Haze,
            [
                width.div_ceil(8),
                height.div_ceil(8),
                targets.layers.div_ceil(2),
            ],
        )],
        Program::Diffuse | Program::Gather if alone => vec![(Step::Lift, over_image)],
        Program::Diffuse => vec![
            (Step::Locate, tiles),
            (Step::Spread, grid),
            (Step::Steady, grid),
            (Step::Lift, over_image),
        ],
        Program::Gather => vec![
            (Step::Locate, tiles),
            (Step::Spread, grid),
            (Step::Lift, over_image),
        ],
        Program::Reflections => match rays {
            Rays::Estimate => vec![
                (Step::Locate, tiles),
                (Step::Spread, grid),
                (Step::Reflect, over_image),
            ],
            Rays::OpaqueRoom => vec![
                (Step::Locate, tiles),
                (Step::Remember, [1, 1, 1]),
                (Step::Blur, [LOBE_GROUPS, 1, 1]),
                (Step::Reflect, over_image),
            ],
            Rays::AlphaRoom => vec![(Step::Reflect, over_image)],
        },
        Program::PrePass => {
            let [across, down] = targets.depth_size;
            vec![(Step::Keep, [across.div_ceil(8), down.div_ceil(8), 1])]
        }
        Program::Particles => vec![(
            Step::Particles,
            [
                width.div_ceil(8),
                height.div_ceil(8),
                targets.layers.div_ceil(2),
            ],
        )],
    }
}

/// `planned` steps for a list recording whose grid a gather's passes made
/// already, `gridded`, and whose grid is spread split four ways, `split`:
/// the tiles' points, the grid and its steady share left as they are where
/// made, and the grid spread by [`Step::Split`] in its own groups where
/// split, then its points' cover found by [`Step::Cover`] in the spread's.
pub fn trimmed(
    planned: Vec<(Step, [u32; 3])>,
    (gridded, split): (bool, bool),
) -> Vec<(Step, [u32; 3])> {
    planned
        .into_iter()
        .filter(|(step, _)| {
            !(gridded && matches!(step, Step::Locate | Step::Spread | Step::Steady))
        })
        .flat_map(|(step, groups)| match step {
            Step::Spread if split => vec![(Step::Split, SPLIT_GROUPS), (Step::Cover, groups)],
            _ => vec![(step, groups)],
        })
        .collect()
}

/// The groups the split spread runs in: one of 64 threads for each 16
/// points of a row of the grid, four threads a point.
pub const SPLIT_GROUPS: [u32; 3] = [GRID[0] / 16, GRID[1], 1];

/// The mode the passes run in over `targets` with `settings`, for
/// reflection rays of `layer`: the room's light, the alpha layer, the sky
/// kept inside the picture and above it, the shading, the share of the
/// sky taken from the memory, the holders' light, the game's cones, the
/// far sky, the steady share, the covered places, the settled hold, the
/// smooth read, the thin parts, the open places, the roofs and the soft
/// memory above the picture as the settings ask, and the glass's depth,
/// the camera's rows and the kept depth as `targets` bind them.
pub fn mode(targets: &Targets, settings: &Settings, layer: u32) -> u32 {
    [
        (settings.gloss.room, MODE_ROOM),
        (layer == super::ALPHA_LAYER_RAYS, MODE_ALPHA),
        (settings.gloss.sky_kept, MODE_SKY),
        (settings.gloss.shade.is_some(), MODE_SHADE),
        (targets.origin.is_some(), MODE_ORIGIN),
        (targets.camera.is_some(), MODE_CAMERA),
        (settings.sky_seen, MODE_SEEN),
        (settings.gloss.held, MODE_HELD),
        (settings.game_cones, MODE_CONES),
        (settings.sky_far, MODE_FAR),
        (settings.sky_steady, MODE_STEADY),
        (settings.cover, MODE_COVER),
        (settings.hold_settle, MODE_HOLD_SETTLE),
        (settings.gloss.sky_above, MODE_ABOVE),
        (targets.kept.is_some(), MODE_KEPT),
        (settings.smooth, MODE_SMOOTH),
        (settings.thin, MODE_THIN),
        (settings.open, MODE_OPEN),
        (settings.roofs, MODE_ROOFS),
        (settings.open_soft, MODE_SOFT),
    ]
    .into_iter()
    .filter(|(on, _)| *on)
    .fold(0, |mode, (_, bit)| mode | bit)
}

/// The sixteen root constants of passes giving `share` of the estimate or
/// an `even` level over `targets` with `settings` for reflection rays of
/// `layer`, the depth read by `lens`: the depth's size, the share and
/// level, the depth's near plane and field of view, the creases, the slow
/// mean's rate, the ceiling, the haze's ceiling, whether the fill light's
/// own light is left out, the floor, the mode, and the share of the
/// stand-in a held way keeps with the reach of the ways, 1 and 0 without
/// the shading.
pub fn constants(
    (share, even): (f32, f32),
    targets: &Targets,
    settings: &Settings,
    (lens, layer): (Lens, u32),
) -> Constants {
    let [strength, reach] = settings.creases;
    let own_only = if settings.own_only { 1.0_f32 } else { 0.0 };
    let [blocked, ways] = settings.gloss.shade.unwrap_or([1.0, 0.0]);
    [
        targets.depth_size[0],
        targets.depth_size[1],
        share.to_bits(),
        even.to_bits(),
        lens.near.to_bits(),
        lens.half_height.to_bits(),
        strength.to_bits(),
        reach.to_bits(),
        SETTLE_RATE.to_bits(),
        CEILING.to_bits(),
        settings.haze.to_bits(),
        own_only.to_bits(),
        settings.floor.to_bits(),
        mode(targets, settings, layer),
        blocked.to_bits(),
        ways.to_bits(),
    ]
}

/// A barrier waiting for every unordered access before it.
fn writes_done() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                pResource: ManuallyDrop::new(None),
            }),
        },
    }
}

/// Records `steps` of `passes` on `list` over `targets` with `constants`,
/// after the writes before them, each after the last: the passes' root
/// signature and arguments replace the list's compute ones, which the next
/// bind sets again. The glass's depth and the camera's rows take the
/// depth's view where `targets` binds none, and the kept depth the tiles,
/// as the mode then reads none of them.
pub fn record(
    list: &ID3D12GraphicsCommandList,
    passes: &Passes,
    targets: &Targets,
    constants: &Constants,
    steps: &[(Step, [u32; 3])],
) {
    let done = [writes_done()];
    unsafe { list.ResourceBarrier(&done) };
    unsafe { list.SetComputeRootSignature(&passes.root) };
    unsafe { list.SetComputeRoot32BitConstants(0, CONSTANTS, constants.as_ptr().cast(), 0) };
    unsafe { list.SetComputeRootUnorderedAccessView(1, passes.tiles.gpu) };
    unsafe { list.SetComputeRootUnorderedAccessView(2, passes.grid.gpu) };
    let kept = targets.kept.unwrap_or(passes.tiles.gpu);
    unsafe { list.SetComputeRootUnorderedAccessView(3, kept) };
    let image = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: targets.image };
    let depth = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: targets.depth };
    let origin = D3D12_GPU_DESCRIPTOR_HANDLE {
        ptr: targets.origin.unwrap_or(targets.depth),
    };
    let camera = D3D12_GPU_DESCRIPTOR_HANDLE {
        ptr: targets.camera.unwrap_or(targets.depth),
    };
    unsafe { list.SetComputeRootDescriptorTable(4, image) };
    unsafe { list.SetComputeRootDescriptorTable(5, depth) };
    unsafe { list.SetComputeRootDescriptorTable(6, origin) };
    unsafe { list.SetComputeRootDescriptorTable(7, camera) };
    for &(step, [x, y, z]) in steps {
        let Some(pipeline) = passes.pipeline(step) else {
            continue;
        };
        unsafe { list.SetPipelineState(pipeline) };
        unsafe { list.Dispatch(x, y, z) };
        unsafe { list.ResourceBarrier(&done) };
    }
}

#[cfg(test)]
mod tests {
    use super::{Step, source};

    /// Each pass's program is one the build compiled, which the runtime
    /// takes under the compatibility layer.
    #[test]
    fn every_pass_is_built() {
        for step in Step::ALL {
            let (define, entry) = step.part();
            assert!(
                crate::helpers::built(&source(define), entry, "cs_5_1").is_some(),
                "{entry}"
            );
        }
    }
}
