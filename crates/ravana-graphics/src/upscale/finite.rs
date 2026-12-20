//! DLSS's inputs made finite, `RAVANA_DLSS_FINITE`, on unless 0. A NaN or
//! an infinity among the values DLSS reads spreads through its history and
//! leaves black blocks that stay. The game's shaders store no NaN
//! (`RAVANA_NAN_SCRUB`), but blending can still take a half float past its
//! range to an infinity, and an infinity to a NaN, and the game's own
//! values can be anything. So before each evaluation:
//!
//! - a jitter side that is not finite becomes 0, a motion scale side that
//!   is 0 or not finite becomes 1, a negative one staying, and an exposure
//!   that is not finite becomes 1;
//! - one pass copies the colour, the depth and the motion vectors into
//!   textures of Ravana's, each component that is not finite replaced, the
//!   colour's and the motion vectors' by 0 and the depth's by the far
//!   plane's depth, and counts the texels it changed; DLSS reads the
//!   copies. It counts too the colour's texels whose largest finite channel
//!   of red, green and blue is bright, 1024 or more, and at the top of
//!   16-bit floats, 65024 or more, values far past any lit surface's that
//!   DLSS keeps as specks and the game's bloom spreads.
//!
//! The counts come back a few evaluations later, and a line a second tells
//! the values replaced a frame. An input in a format or state the pass
//! cannot read or write is left as the game made it and counted. With
//! `RAVANA_DLSS_MOTION_CHECKED`, on unless 0, the pass takes more and says
//! once for each input why it leaves it: an input DLSS is told is in the
//! common state, a texture the title's own barriers keep, the motion vectors
//! among them, which the lists hand DLSS in the common layout, where compute
//! shaders read it; and motion vectors of four float channels. The motion
//! vectors are then checked in x and y alone, which DLSS reads, z and w
//! copied as they are. At 0 the pass takes, checks and counts what it did
//! before and says nothing. A refusal of the pass's objects is said once and
//! the pass given up for the run, DLSS then reading the game's textures as
//! before.

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once, PoisonError};

use ravana_core::switches::{Flag, Rule};
use ravana_programs::emit::binding::{BRIGHT_FLOOR, HALF_TOP};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_FEATURE_DATA_FORMAT_SUPPORT, D3D12_FEATURE_FORMAT_SUPPORT,
    D3D12_FORMAT_SUPPORT1_SHADER_LOAD, D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW,
    D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE, D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK,
    D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_FLAGS, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATES, D3D12_SHADER_BYTECODE,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0,
    D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_TEX2D_SRV, D3D12_TEX2D_UAV,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_UAV_DIMENSION_TEXTURE2D,
    D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0, ID3D12DescriptorHeap,
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12Resource,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};

use super::plan::View;
use crate::draw::clamp::moved;
use crate::host::Host;
use crate::list::host::HostList;
use crate::resource::copies::PcTexture;

/// Whether DLSS's inputs are made finite: `RAVANA_DLSS_FINITE`, on unless
/// 0.
static FINITE: Flag = Flag::new("RAVANA_DLSS_FINITE", Rule::OnUnlessZero);

/// Whether the pass also takes the inputs DLSS is told are in the common
/// state and motion vectors of four float channels, checks the motion
/// vectors in x and y alone and says why it leaves an input:
/// `RAVANA_DLSS_MOTION_CHECKED`, only with 1, as a copy taken while the
/// game may still write its motion vectors makes DLSS drop its history.
static MOTION_CHECKED: Flag = Flag::new("RAVANA_DLSS_MOTION_CHECKED", Rule::OnlyIfOne);

/// Whether a burst of frames is kept as the colour DLSS reads is found
/// holding a NaN or an infinity, or a value at the top of half floats:
/// `RAVANA_CAPTURE_ON_NONFINITE`, only with 1, a diagnostic.
static CAPTURE_ON_NON_FINITE: Flag = Flag::new("RAVANA_CAPTURE_ON_NONFINITE", Rule::OnlyIfOne);

/// The frames such a burst keeps.
const NON_FINITE_FRAMES: u64 = 4;

/// The inputs' names, as the line saying why one is left gives them.
const NAMES: [&str; INPUTS] = ["colour", "depth", "motion vectors"];

/// Whether why each input was left has been said.
static LEFT_SAID: [AtomicBool; INPUTS] = [const { AtomicBool::new(false) }; INPUTS];

/// The pass's program: a thread a texel, its components among those
/// checked, a bit each from x's, that are not finite replaced by the fill,
/// the texel counted at its input's place; the others copied as they are.
/// A texel whose largest finite channel of red, green and blue is at the
/// bright floor, or at the top, its constants, is counted at
/// [`BRIGHT_AT`] or [`TOP_AT`], a group's texels added once.
const SOURCE: &str = include_str!("finite.hlsl");

/// The pass's root signature: its seven constants, the input's view and
/// its copy's, and the counts.
const SIGNATURE: &str = include_str!("finite_signature.hlsl");

/// The components the pass checks of an input, a bit each from x's: all
/// four.
const EVERY_COMPONENT: u32 = 0xF;

/// The components it checks of the motion vectors with
/// `RAVANA_DLSS_MOTION_CHECKED`: x and y, the two DLSS reads.
const MOTION_COMPONENTS: u32 = 0x3;

/// The texels a group of the pass covers on a side.
const GROUP: u32 = 8;

/// The inputs the pass copies: the colour, the depth and the motion
/// vectors, in that order.
pub const INPUTS: usize = 3;

/// The colour's place among the inputs.
pub const COLOUR: usize = 0;

/// The depth's.
pub const DEPTH: usize = 1;

/// The motion vectors'.
pub const MOTION: usize = 2;

/// Slot pairs in the pass's descriptor heap, used in turn.
const PAIRS: u32 = 96;

/// The bytes of one slot of the counts' read-back: the texels replaced in
/// each input, then the colour's bright texels and those at the top, the
/// rest left 0.
const SLOT_BYTES: u64 = 32;

/// The counts a slot holds that a reading takes.
const READINGS: usize = 5;

/// Where a slot holds the colour's bright texels: its fourth dword.
const BRIGHT_AT: usize = 3;

/// Where a slot holds the colour's texels at the top: its fifth dword.
const TOP_AT: usize = 4;

/// Slots of the counts' read-back, used in turn; the one read is the
/// oldest, written that many evaluations before.
const SLOTS: u64 = 8;

/// The state DLSS is told the copies are in: read by shaders other than
/// pixel ones.
const SHADER_READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;

/// Since the last line: texels replaced by input, jitter sides, motion
/// scale sides and exposures replaced, inputs left as the game made them
/// by input, and the colour's bright texels and those at the top.
static COUNTS: [AtomicU64; 11] = [const { AtomicU64::new(0) }; 11];

/// Where [`COUNTS`] counts the jitter sides replaced.
const JITTER: usize = 3;

/// Where [`COUNTS`] counts the motion scale sides replaced.
const SCALE: usize = 4;

/// Where [`COUNTS`] counts the exposures replaced.
const EXPOSURE: usize = 5;

/// Where [`COUNTS`] counts the inputs left as made, from the colour's on.
const LEFT: usize = 6;

/// Where [`COUNTS`] counts the colour's bright texels.
const BRIGHT_TEXELS: usize = 9;

/// Where [`COUNTS`] counts the colour's texels at the top of 16-bit
/// floats.
const TOP_TEXELS: usize = 10;

/// Where [`COUNTS`] takes the count a reading holds at `place` of its
/// slot: an input's texels replaced at the input's own place, the colour's
/// bright texels and those at the top at theirs.
const fn read_into(place: usize) -> usize {
    match place {
        BRIGHT_AT => BRIGHT_TEXELS,
        TOP_AT => TOP_TEXELS,
        _ => place,
    }
}

/// Whether the pass was given up for the run.
static GIVEN_UP: AtomicBool = AtomicBool::new(false);

/// What the pass keeps on the host device.
static KEPT: Mutex<Kept> = Mutex::new(Kept::new());

/// Whether DLSS's inputs are made finite.
pub fn on() -> bool {
    FINITE.on()
}

/// The jitter DLSS is given of the game's `jitter`: a side that is not
/// finite is 0.
pub fn finite_jitter(jitter: [f32; 2]) -> [f32; 2] {
    jitter.map(|side| if side.is_finite() { side } else { 0.0 })
}

/// The motion scale DLSS works from of the game's `motion`: a side that is
/// 0 or not finite is 1, and a negative one, which turns the vectors round,
/// stays.
pub fn finite_motion(motion: [f32; 2]) -> [f32; 2] {
    motion.map(|side| {
        if side.is_finite() && side.abs() > 0.0 {
            side
        } else {
            1.0
        }
    })
}

/// The exposure DLSS is given of the game's `exposure`: one that is not
/// finite is 1.
pub fn finite_exposure(exposure: f32) -> f32 {
    if exposure.is_finite() { exposure } else { 1.0 }
}

/// The sides of `before` that `after` holds other bits in.
fn replaced(before: [f32; 2], after: [f32; 2]) -> u64 {
    before
        .iter()
        .zip(after)
        .map(|(old, new)| u64::from(old.to_bits() != new.to_bits()))
        .sum()
}

/// Makes `view`'s jitter and motion scale and `exposure` finite for DLSS,
/// each side or value replaced counted; nothing with the switch off.
pub fn scalars(view: &mut View, exposure: &mut f32) {
    if !on() {
        return;
    }
    let jitter = finite_jitter(view.jitter);
    let motion = finite_motion(view.motion);
    let made = finite_exposure(*exposure);
    COUNTS[JITTER].fetch_add(replaced(view.jitter, jitter), Ordering::Relaxed);
    COUNTS[SCALE].fetch_add(replaced(view.motion, motion), Ordering::Relaxed);
    COUNTS[EXPOSURE].fetch_add(
        u64::from(made.to_bits() != exposure.to_bits()),
        Ordering::Relaxed,
    );
    view.jitter = jitter;
    view.motion = motion;
    *exposure = made;
}

/// The formats the pass reads input `place` of PC `format` through and
/// writes its copy in: the colour's typed format for both, sRGB ones left
/// out as unordered views cannot be; the depth as 32-bit floats or the
/// float plane of its typeless format, written as 32-bit floats; the motion
/// vectors' typed float format of two channels for both, and where
/// `checked`, with `RAVANA_DLSS_MOTION_CHECKED`, of four. None for any
/// other.
pub const fn formats(place: usize, format: u32, checked: bool) -> Option<(u32, u32)> {
    match (place, format) {
        (COLOUR, 1 | 2) => Some((2, 2)),
        (COLOUR, 9 | 10) => Some((10, 10)),
        (MOTION, 1 | 2) if checked => Some((2, 2)),
        (MOTION, 9 | 10) if checked => Some((10, 10)),
        (COLOUR, 23 | 24) => Some((24, 24)),
        (COLOUR, 26) => Some((26, 26)),
        (COLOUR, 27 | 28) => Some((28, 28)),
        (COLOUR, 87 | 90) => Some((87, 87)),
        (DEPTH, 39 | 41) => Some((41, 41)),
        (DEPTH, 19) => Some((21, 41)),
        (DEPTH, 44) => Some((46, 41)),
        (DEPTH, 53 | 56) => Some((56, 41)),
        (MOTION, 33 | 34) => Some((34, 34)),
        (MOTION, 15 | 16) => Some((16, 16)),
        _ => None,
    }
}

/// The pass's objects on a device.
#[derive(Debug)]
struct Kit {
    /// Its root signature.
    root: ID3D12RootSignature,
    /// Its pipeline.
    pipeline: ID3D12PipelineState,
    /// Its views, shader-visible.
    heap: ID3D12DescriptorHeap,
    /// The bytes from one view to the next.
    stride: u32,
    /// The next pair of slots to write.
    next: AtomicU32,
}

impl Kit {
    /// Makes the pass's objects on `device`; why not when one is refused.
    fn make(device: &ID3D12Device) -> Result<Self, String> {
        let code = crate::helpers::code(SOURCE, "main", "cs_5_1")
            .map_err(|error| format!("its program did not compile: {error}"))?;
        let signature = crate::helpers::code(SIGNATURE, "SIGNATURE", "rootsig_1_1")
            .map_err(|error| format!("its root signature did not compile: {error}"))?;
        let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &signature) }
            .map_err(|error| format!("its root signature was refused: {error}"))?;
        let description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: code.as_ptr().cast(),
                BytecodeLength: code.len(),
            },
            ..Default::default()
        };
        let created = unsafe { device.CreateComputePipelineState(&raw const description) };
        drop(ManuallyDrop::into_inner(description.pRootSignature));
        let pipeline: ID3D12PipelineState =
            created.map_err(|error| format!("its pipeline was refused: {error}"))?;
        let heap_description = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: PAIRS * 2,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        };
        let heap: ID3D12DescriptorHeap =
            unsafe { device.CreateDescriptorHeap(&raw const heap_description) }
                .map_err(|error| format!("its views' heap was refused: {error}"))?;
        let stride = unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        };
        Ok(Self {
            root,
            pipeline,
            heap,
            stride,
            next: AtomicU32::new(0),
        })
    }

    /// Writes the next pair of the heap's slots on `device`: `input` read as
    /// `read` and `copy` written as `written`; the table naming them.
    fn views(
        &self,
        device: &ID3D12Device,
        (input, read): (&ID3D12Resource, u32),
        (copy, written): (&ID3D12Resource, u32),
    ) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        let pair = self.next.fetch_add(1, Ordering::Relaxed) % PAIRS;
        let offset = pair * 2 * self.stride;
        let cpu = unsafe { self.heap.GetCPUDescriptorHandleForHeapStart() };
        let gpu = unsafe { self.heap.GetGPUDescriptorHandleForHeapStart() };
        let read_at = D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: cpu.ptr + usize::try_from(offset).unwrap_or(0),
        };
        let write_at = D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: read_at.ptr + usize::try_from(self.stride).unwrap_or(0),
        };
        let read_view = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT(read.cast_signed()),
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: 0x1688,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV {
                    MostDetailedMip: 0,
                    MipLevels: 1,
                    PlaneSlice: 0,
                    ResourceMinLODClamp: 0.0,
                },
            },
        };
        let write_view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT(written.cast_signed()),
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_UAV {
                    MipSlice: 0,
                    PlaneSlice: 0,
                },
            },
        };
        unsafe { device.CreateShaderResourceView(input, Some(&raw const read_view), read_at) };
        unsafe {
            device.CreateUnorderedAccessView(copy, None, Some(&raw const write_view), write_at);
        }
        D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: gpu.ptr + u64::from(offset),
        }
    }
}

/// A copy of Ravana's an input is written into, resting where DLSS reads
/// it.
#[derive(Debug)]
struct Copy {
    /// The texture.
    texture: ID3D12Resource,
    /// Its DXGI format.
    format: u32,
    /// Its width and height.
    size: (u64, u32),
}

/// The counts the pass adds to and their read-back.
#[derive(Debug)]
struct Counts {
    /// The counts on the card: a word an input, never cleared, so each
    /// reading gives the counts so far.
    card: ID3D12Resource,
    /// Their read-back, a slot an evaluation, used in turn, mapped.
    back: ID3D12Resource,
    /// Where the read-back is mapped.
    mapped: usize,
    /// The evaluations counted so far.
    taken: u64,
    /// The counts the last reading gave.
    last: [u32; READINGS],
}

/// Ravana's finite copies of the inputs, each with the state DLSS is told
/// it is in, where the pass made one.
pub type Swapped = [Option<(ID3D12Resource, u32)>; INPUTS];

/// What a list keeps alive until it has run.
type Alive = Vec<Arc<dyn std::any::Any + Send + Sync>>;

/// What the pass keeps on a device: its kit, its copies by input and its
/// counts, each made the first time it is wanted.
#[derive(Debug)]
struct Kept {
    /// The kit, once made.
    kit: Option<Arc<Kit>>,
    /// The copies, by input.
    copies: [Option<Arc<Copy>>; INPUTS],
    /// The counts, once made.
    counts: Option<Counts>,
}

impl Kept {
    /// Nothing kept yet.
    const fn new() -> Self {
        Self {
            kit: None,
            copies: [None, None, None],
            counts: None,
        }
    }

    /// The kit on `device`, made the first time; why it could not be.
    fn kit(&mut self, device: &ID3D12Device) -> Result<Arc<Kit>, String> {
        if let Some(kit) = &self.kit {
            return Ok(Arc::clone(kit));
        }
        let kit = Arc::new(Kit::make(device)?);
        self.kit = Some(Arc::clone(&kit));
        Ok(kit)
    }

    /// The copy of input `place` in `format` of `size` on `device`, made
    /// again when either changed; why it could not be.
    fn copy(
        &mut self,
        device: &ID3D12Device,
        place: usize,
        (format, size): (u32, (u64, u32)),
    ) -> Result<Arc<Copy>, String> {
        let slot = &mut self.copies[place];
        if let Some(copy) = slot
            .as_ref()
            .filter(|copy| copy.format == format && copy.size == size)
        {
            return Ok(Arc::clone(copy));
        }
        let texture = make(
            device,
            &texture_description(format, size),
            (D3D12_HEAP_TYPE_DEFAULT, SHADER_READ),
        )?;
        let copy = Arc::new(Copy {
            texture,
            format,
            size,
        });
        *slot = Some(Arc::clone(&copy));
        Ok(copy)
    }

    /// The counts on `device`, made the first time; why they could not be.
    fn counts(&mut self, device: &ID3D12Device) -> Result<&mut Counts, String> {
        if self.counts.is_none() {
            let card = make(
                device,
                &buffer_description(SLOT_BYTES, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS),
                (D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON),
            )?;
            let back = make(
                device,
                &buffer_description(SLOT_BYTES * SLOTS, D3D12_RESOURCE_FLAGS(0)),
                (D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST),
            )?;
            let mut mapped = std::ptr::null_mut();
            unsafe { back.Map(0, None, Some(&raw mut mapped)) }
                .map_err(|error| format!("its counts' read-back could not be mapped: {error}"))?;
            self.counts = Some(Counts {
                card,
                back,
                mapped: mapped.expose_provenance(),
                taken: 0,
                last: [0; READINGS],
            });
        }
        self.counts
            .as_mut()
            .ok_or_else(|| String::from("its counts were not made"))
    }
}

/// A 2D texture of `format` and `size`, one level, writable by shaders.
fn texture_description(format: u32, (width, height): (u64, u32)) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: width,
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT(format.cast_signed()),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    }
}

/// A buffer of `bytes` with `flags`.
fn buffer_description(bytes: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    }
}

/// Makes on `device` a committed resource of `description` in a heap of
/// `kind`, starting in `state`; why not when it is refused.
fn make(
    device: &ID3D12Device,
    description: &D3D12_RESOURCE_DESC,
    (kind, state): (D3D12_HEAP_TYPE, D3D12_RESOURCE_STATES),
) -> Result<ID3D12Resource, String> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: kind,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const heap,
            D3D12_HEAP_FLAG_NONE,
            description,
            state,
            None,
            &raw mut made,
        )
    }
    .map_err(|error| format!("a texture or buffer of its own was refused: {error}"))?;
    made.ok_or_else(|| String::from("a texture or buffer of its own was not made"))
}

/// Whether the card behind `device` loads `read` in shaders and stores
/// `written` through typed unordered views.
fn supported(device: &ID3D12Device, read: u32, written: u32) -> bool {
    let support = |format: u32| {
        let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
            Format: DXGI_FORMAT(format.cast_signed()),
            ..Default::default()
        };
        let size = u32::try_from(size_of_val(&support)).unwrap_or(0);
        let asked = unsafe {
            device.CheckFeatureSupport(
                D3D12_FEATURE_FORMAT_SUPPORT,
                (&raw mut support).cast(),
                size,
            )
        };
        asked
            .ok()
            .map(|()| (support.Support1.0, support.Support2.0))
    };
    let loads =
        support(read).is_some_and(|(first, _)| first & D3D12_FORMAT_SUPPORT1_SHADER_LOAD.0 != 0);
    let stores = support(written).is_some_and(|(first, second)| {
        first & D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW.0 != 0
            && second & D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE.0 != 0
    });
    loads && stores
}

/// An input as the pass takes it: its texture, the state it is in, its
/// place, the formats it is read and written in and its size.
struct Taken<'a> {
    /// The game's texture.
    texture: &'a ID3D12Resource,
    /// Its place among the inputs.
    place: usize,
    /// The format it is read through.
    read: u32,
    /// The format its copy is written in.
    written: u32,
    /// Its width and height.
    size: (u64, u32),
}

/// Whether the pass reads an input DLSS is told is in `state`: one
/// holding the state compute shaders read, or where `common`, the common
/// state, which a texture is promoted from as it is read and which a laid
/// copy is handed DLSS in the layout of.
const fn readable(state: u32, common: bool) -> bool {
    state & SHADER_READ.0.cast_unsigned() != 0 || (common && state == 0)
}

/// The components the pass checks of input `place`, a bit each from x's:
/// where `checked`, x and y of the motion vectors; else all four.
const fn components(place: usize, checked: bool) -> u32 {
    if checked && place == MOTION {
        MOTION_COMPONENTS
    } else {
        EVERY_COMPONENT
    }
}

/// Why the pass leaves an input as the game made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Left {
    /// The state DLSS is told it is in, not one the pass reads.
    State(u32),
    /// Its dimension, samples and format, of no plain 2D texture.
    Shape(i32, u32, u32),
    /// Its format, not one the pass reads.
    Format(u32),
    /// The formats it is read and written in, which the card does not load
    /// in shaders or store through unordered views.
    Support(u32, u32),
}

impl Left {
    /// The words the log says it in.
    fn words(self) -> String {
        match self {
            Self::State(state) => format!("its state {state:#x} is not one compute shaders read"),
            Self::Shape(dimension, samples, format) => format!(
                "it is no plain 2D texture: dimension {dimension}, {samples} samples, format {format}"
            ),
            Self::Format(format) => format!("its format {format} is not one the pass reads"),
            Self::Support(read, written) => format!(
                "the card does not load format {read} or store format {written} through unordered views"
            ),
        }
    }
}

/// Input `place`, `input` in `state`, as the pass can take it on `device`:
/// a plain 2D texture in a state [`readable`] takes, of a format
/// [`formats`] gives, both with `checked`, that the card reads and writes;
/// else why not.
fn admitted<'a>(
    device: &ID3D12Device,
    place: usize,
    (input, state): (&'a ID3D12Resource, u32),
    checked: bool,
) -> Result<Taken<'a>, Left> {
    if !readable(state, checked) {
        return Err(Left::State(state));
    }
    let description = unsafe { input.GetDesc() };
    let format = u32::try_from(description.Format.0).unwrap_or(0);
    if description.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || description.SampleDesc.Count != 1
    {
        return Err(Left::Shape(
            description.Dimension.0,
            description.SampleDesc.Count,
            format,
        ));
    }
    let (read, written) = formats(place, format, checked).ok_or(Left::Format(format))?;
    if !supported(device, read, written) {
        return Err(Left::Support(read, written));
    }
    Ok(Taken {
        texture: input,
        place,
        read,
        written,
        size: (description.Width, description.Height),
    })
}

/// Says once for input `place` why the pass left it as the game made it,
/// its words made only then.
fn left_said(place: usize, why: Left) {
    let (Some(said), Some(name)) = (LEFT_SAID.get(place), NAMES.get(place)) else {
        return;
    };
    if !said.swap(true, Ordering::Relaxed) {
        let words = why.words();
        tracing::info!(target: "d3d12", input = name, why = words.as_str(), "an input of DLSS's is left as the game made it, its values not made finite (RAVANA_DLSS_FINITE, RAVANA_DLSS_MOTION_CHECKED)");
    }
}

/// The inputs of `inputs` the pass takes on `device`, as [`admitted`] says
/// with `checked`; each one given and left counted and, where `checked`,
/// why said.
fn taken_of<'a>(
    device: &ID3D12Device,
    inputs: &[Option<(&'a ID3D12Resource, u32)>; INPUTS],
    checked: bool,
) -> Vec<Taken<'a>> {
    inputs
        .iter()
        .enumerate()
        .filter_map(
            |(place, input)| match admitted(device, place, (*input)?, checked) {
                Ok(found) => Some(found),
                Err(why) => {
                    COUNTS[LEFT + place].fetch_add(1, Ordering::Relaxed);
                    if checked {
                        left_said(place, why);
                    }
                    None
                }
            },
        )
        .collect()
}

/// Records into `list` on `device` the pass over `inputs` with `kept`'s
/// objects, the depth's components that are not finite replaced by
/// `far`: each input taken written into its copy, the counts copied for
/// reading back and those of the oldest reading added to the line's. Where
/// `checked`, with `RAVANA_DLSS_MOTION_CHECKED`, it takes and checks the
/// inputs as [`admitted`] and [`components`] say and says why it leaves
/// one. The copies by input, each told in the state DLSS reads it in, and
/// what to keep alive until the list has run; why the pass cannot run.
fn record_on(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    kept: &mut Kept,
    (inputs, far): ([Option<(&ID3D12Resource, u32)>; INPUTS], f32),
    checked: bool,
) -> Result<(Swapped, Alive), String> {
    let mut swapped: Swapped = [None, None, None];
    let taken = taken_of(device, &inputs, checked);
    if taken.is_empty() {
        return Ok((swapped, Vec::new()));
    }
    let kit = kept.kit(device)?;
    let mut copies = Vec::with_capacity(taken.len());
    for input in &taken {
        copies.push(kept.copy(device, input.place, (input.written, input.size))?);
    }
    let counts = kept.counts(device)?;
    let opened: Vec<D3D12_RESOURCE_BARRIER> = copies
        .iter()
        .map(|copy| {
            moved(
                &copy.texture,
                SHADER_READ,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            )
        })
        .collect();
    unsafe { list.ResourceBarrier(&opened) };
    unsafe { list.SetDescriptorHeaps(&[Some(kit.heap.clone())]) };
    unsafe { list.SetComputeRootSignature(&kit.root) };
    unsafe { list.SetPipelineState(&kit.pipeline) };
    let counted = unsafe { counts.card.GetGPUVirtualAddress() };
    unsafe { list.SetComputeRootUnorderedAccessView(2, counted) };
    for (input, copy) in taken.iter().zip(&copies) {
        let table = kit.views(
            device,
            (input.texture, input.read),
            (&copy.texture, input.written),
        );
        let width = u32::try_from(input.size.0).unwrap_or(u32::MAX);
        let fill = if input.place == DEPTH { far } else { 0.0 };
        let [bright, top] = floors(input.place);
        let words = [
            width,
            input.size.1,
            u32::try_from(input.place).unwrap_or(0),
            fill.to_bits(),
            components(input.place, checked),
            bright.to_bits(),
            top.to_bits(),
        ];
        let count = u32::try_from(words.len()).unwrap_or(0);
        unsafe { list.SetComputeRoot32BitConstants(0, count, words.as_ptr().cast(), 0) };
        unsafe { list.SetComputeRootDescriptorTable(1, table) };
        unsafe {
            list.Dispatch(width.div_ceil(GROUP), input.size.1.div_ceil(GROUP), 1);
        }
        swapped[input.place] = Some((copy.texture.clone(), SHADER_READ.0.cast_unsigned()));
    }
    let mut closed: Vec<D3D12_RESOURCE_BARRIER> = copies
        .iter()
        .map(|copy| {
            moved(
                &copy.texture,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                SHADER_READ,
            )
        })
        .collect();
    closed.push(moved(
        &counts.card,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_COPY_SOURCE,
    ));
    unsafe { list.ResourceBarrier(&closed) };
    let slot = counts.taken % SLOTS;
    unsafe {
        list.CopyBufferRegion(&counts.back, slot * SLOT_BYTES, &counts.card, 0, SLOT_BYTES);
    }
    unsafe {
        list.ResourceBarrier(&[moved(
            &counts.card,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            D3D12_RESOURCE_STATE_COMMON,
        )]);
    }
    counts.taken += 1;
    read_oldest(counts);
    let mut alive: Alive = copies
        .into_iter()
        .map(|copy| copy as Arc<dyn std::any::Any + Send + Sync>)
        .collect();
    alive.push(Arc::new(counts.card.clone()));
    alive.push(Arc::new(counts.back.clone()));
    Ok((swapped, alive))
}

/// Adds to the line's counts what the oldest slot of `counts`' read-back
/// holds past the last reading, once every slot was written; a reading
/// below the last, of a slot not landed yet, adds nothing.
fn read_oldest(counts: &mut Counts) {
    if counts.taken <= SLOTS {
        return;
    }
    let slot = counts.taken % SLOTS;
    let at = counts.mapped + usize::try_from(slot * SLOT_BYTES).unwrap_or(0);
    let read: [u32; READINGS] = std::array::from_fn(|place| unsafe {
        std::ptr::with_exposed_provenance::<u32>(at + place * 4).read_volatile()
    });
    for (place, added) in added(&mut counts.last, read).into_iter().enumerate() {
        let into = read_into(place);
        if (into == COLOUR || into == TOP_TEXELS) && added > 0 && CAPTURE_ON_NON_FINITE.on() {
            crate::output::capture::begin_for(
                NON_FINITE_FRAMES,
                "the colour DLSS reads held a NaN, an infinity or a value at the top of half floats (RAVANA_CAPTURE_ON_NONFINITE)",
            );
        }
        COUNTS[into].fetch_add(added, Ordering::Relaxed);
    }
}

/// The floors at which the pass counts a texel of input `place` bright and
/// at the top: those of the shaders' events for the colour, none for the
/// other inputs, whose finite values never reach an infinity.
fn floors(place: usize) -> [f32; 2] {
    if place == COLOUR {
        [BRIGHT_FLOOR, HALF_TOP]
    } else {
        [f32::INFINITY; 2]
    }
}

/// What the reading `read` adds to each count past `last`, which takes
/// it: a count below the last, of a slot not landed yet, adds nothing and
/// is not taken.
fn added(last: &mut [u32; READINGS], read: [u32; READINGS]) -> [u64; READINGS] {
    std::array::from_fn(|place| {
        let now = read[place];
        if now < last[place] {
            return 0;
        }
        let added = u64::from(now - last[place]);
        last[place] = now;
        added
    })
}

/// Gives the pass up for the run for `why`, said the first time.
fn give_up(why: &str) {
    if !GIVEN_UP.swap(true, Ordering::Relaxed) {
        tracing::warn!(target: "d3d12", "the pass that makes DLSS's textures finite is off for the run: {why}; DLSS reads the game's textures as they are");
    }
}

/// The colour, depth and motion vectors DLSS reads in `list` on `host`, made
/// finite: for each of `inputs`, the game's copy with the state DLSS is told
/// it is in, Ravana's copy with its state where the pass took it, else none,
/// DLSS then reading the game's. The depth's components that are not finite
/// become `far`. Nothing with the switch off or once the pass was given up;
/// a refusal said once and the pass given up for the run.
pub fn textures(
    host: &Host,
    list: &mut HostList,
    inputs: [Option<(&PcTexture, u32)>; INPUTS],
    far: f32,
) -> Swapped {
    static SPEAKER: Once = Once::new();
    if !on() || GIVEN_UP.load(Ordering::Relaxed) {
        return [None, None, None];
    }
    SPEAKER.call_once(|| crate::output::meter::add_speaker(speak));
    let textures = inputs.map(|input| input.map(|(copy, state)| (copy.texture(), state)));
    let mut kept = KEPT.lock().unwrap_or_else(PoisonError::into_inner);
    let recorded = record_on(
        host.device(),
        list.list(),
        &mut kept,
        (textures, far),
        MOTION_CHECKED.on(),
    );
    drop(kept);
    match recorded {
        Ok((swapped, alive)) => {
            for kept in alive {
                list.keep_alive(kept);
            }
            swapped
        }
        Err(why) => {
            give_up(&why);
            [None, None, None]
        }
    }
}

/// Says after the frame line, for a second of `frames` frames, the values
/// made finite for DLSS a frame: the texels replaced in its colour, depth
/// and motion vectors, the jitter and motion scale sides and the exposures
/// replaced, and the inputs left as the game made them; and the colour's
/// texels of 1024 or more and of 65024 or more; nothing for a second
/// without frames.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts and frames are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; 11] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    if frames == 0 {
        return;
    }
    let rate = |count: u64| format!("{:.2}", count as f64 / frames as f64);
    tracing::info!(
        target: "d3d12",
        colour = %rate(counts[COLOUR]),
        depth = %rate(counts[DEPTH]),
        motion = %rate(counts[MOTION]),
        jitter = %rate(counts[JITTER]),
        motion_scale = %rate(counts[SCALE]),
        exposure = %rate(counts[EXPOSURE]),
        colour_left = %rate(counts[LEFT + COLOUR]),
        depth_left = %rate(counts[LEFT + DEPTH]),
        motion_left = %rate(counts[LEFT + MOTION]),
        colour_bright = %rate(counts[BRIGHT_TEXELS]),
        colour_top = %rate(counts[TOP_TEXELS]),
        "values made finite for DLSS a frame: texels of its colour, depth and motion vectors, jitter and motion scale sides, exposures; inputs left as the game made them; and the colour's texels of 1024 or more and of 65024 or more, the top of 16-bit floats, in red, green or blue (RAVANA_DLSS_FINITE)"
    );
}

#[cfg(test)]
mod tests;
