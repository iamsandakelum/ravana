//! PC textures behind the game's textures. A texture the game renders to,
//! writes or uses as a depth buffer has its PC texture from the moment it
//! is made, because that is where those writes land; the others get theirs
//! as the residency module decides, filled from their console layout in
//! title memory from the first level they hold on. A PC texture takes the
//! typeless format of its family where one exists, so views of any format
//! of the family can name it, as the console's views can. The PC gives a
//! depth texture no unordered access, which the console does, so shaders
//! write a colour twin of it instead, copied to and from it where the game
//! moves the texture between the two uses. Depth with stencil has a twin of
//! each plane: the game's tiled lighting writes each pixel's class of
//! materials into the depth plane and masks into the stencil plane, then
//! draws each class with the depth test "equal".

use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use ravana_formats::{Dimension, TextureDesc};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_LAYOUT, D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_LAYOUT_UNDEFINED,
    D3D12_FEATURE_D3D12_OPTIONS12, D3D12_FEATURE_DATA_D3D12_OPTIONS12,
    D3D12_FEATURE_DATA_FORMAT_SUPPORT, D3D12_FEATURE_FORMAT_SUPPORT,
    D3D12_FORMAT_SUPPORT1_DEPTH_STENCIL, D3D12_FORMAT_SUPPORT1_RENDER_TARGET,
    D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DESC1, D3D12_RESOURCE_DIMENSION,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS,
    D3D12_RESOURCE_FLAGS, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12Device10, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use crate::host::host;
use crate::ledger::Kind;
use crate::residency::fence;
use crate::timeline::Stamp;
use crate::vram;

/// Resource flag: the texture is a render target.
const RENDER_TARGET: u32 = 1;

/// Resource flag: the texture is a depth or stencil buffer.
const DEPTH_STENCIL: u32 = 2;

/// Resource flag: shaders write the texture.
const UNORDERED_ACCESS: u32 = 4;

/// Resource flag: shaders never read the texture.
const DENY_SHADER_RESOURCE: u32 = 8;

/// The resource flags the PC has of the console's.
const PC_FLAGS: u32 = RENDER_TARGET | DEPTH_STENCIL | UNORDERED_ACCESS | DENY_SHADER_RESOURCE;

/// The console-only 16-bit depth formats with an 8-bit stencil, and the
/// PC depth format of the same planes that holds them.
const CONSOLE_DEPTH: [(u32, u32); 3] = [(118, 45), (119, 46), (120, 47)];

/// Depth formats with their typeless family, which views of depth that
/// shaders read need.
const DEPTH_FAMILIES: [(u32, u32); 4] = [(20, 19), (40, 39), (45, 44), (55, 53)];

/// Formats some PC cards cannot render to or write, and the format of the
/// same channels that stands in for them there.
const STAND_INS: [(u32, u32); 3] = [(86, 28), (115, 28), (67, 10)];

/// Each typeless format and the last format of its family: every format
/// after a typeless one up to that bound shares its bits.
const FAMILIES: [(u32, u32); 21] = [
    (1, 4),
    (5, 8),
    (9, 14),
    (15, 18),
    (19, 22),
    (23, 25),
    (27, 32),
    (33, 38),
    (39, 43),
    (44, 47),
    (48, 52),
    (53, 59),
    (60, 64),
    (70, 72),
    (73, 75),
    (76, 78),
    (79, 81),
    (82, 84),
    (94, 96),
    (97, 99),
    (90, 91),
];

/// The blue-first formats whose typeless form comes after them.
const BLUE_FIRST: [(u32, u32); 2] = [(87, 90), (88, 92)];

/// The blue-first sRGB formats whose typeless form comes before them.
const BLUE_FIRST_SRGB: [(u32, u32); 2] = [(91, 90), (93, 92)];

/// What the card answered about each format: 0 not asked, then 1 plus
/// the supported uses (render target 2, depth 4, written by shaders 8).
static SUPPORT: [AtomicU8; 256] = [const { AtomicU8::new(0) }; 256];

/// PC textures made since they were last counted.
static MADE: AtomicU64 = AtomicU64::new(0);

/// Microseconds spent making them, on the threads that asked.
static MAKE_MICROS: AtomicU64 = AtomicU64::new(0);

/// The longest one took, in microseconds.
static SLOWEST_MICROS: AtomicU64 = AtomicU64::new(0);

/// Microseconds of that spent waiting for the PC's device.
static WAIT_MICROS: AtomicU64 = AtomicU64::new(0);

/// Textures placed in blocks of video memory.
static PLACED: AtomicU64 = AtomicU64::new(0);

/// Microseconds spent making the placed ones.
static PLACED_MICROS: AtomicU64 = AtomicU64::new(0);

/// PC textures alive: committed ones and their bytes, then placed ones and
/// theirs.
static LIVE: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// PC textures alive, as [`LIVE`] holds them.
pub(crate) fn live() -> [u64; 4] {
    LIVE.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// Counts a PC texture of `bytes` made, or let go when not `made`.
fn count_live(placed: bool, bytes: u64, made: bool) {
    let at = if placed { 2 } else { 0 };
    for (index, amount) in [(at, 1), (at + 1, bytes)] {
        if made {
            LIVE[index].fetch_add(amount, Ordering::Relaxed);
        } else {
            LIVE[index].fetch_sub(amount, Ordering::Relaxed);
        }
    }
}

/// What making PC textures took since it was last counted.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Made {
    /// Textures made.
    pub(crate) textures: u64,
    /// Microseconds that took in all.
    pub(crate) micros: u64,
    /// The longest single one.
    pub(crate) slowest: u64,
    /// Microseconds spent waiting for the PC's device.
    pub(crate) waited: u64,
    /// Textures placed in blocks of video memory.
    pub(crate) placed: u64,
    /// Microseconds the placed ones took.
    pub(crate) placed_micros: u64,
}

/// What making PC textures took since this was last asked.
pub(crate) fn made() -> Made {
    Made {
        textures: MADE.swap(0, Ordering::Relaxed),
        micros: MAKE_MICROS.swap(0, Ordering::Relaxed),
        slowest: SLOWEST_MICROS.swap(0, Ordering::Relaxed),
        waited: WAIT_MICROS.swap(0, Ordering::Relaxed),
        placed: PLACED.swap(0, Ordering::Relaxed),
        placed_micros: PLACED_MICROS.swap(0, Ordering::Relaxed),
    }
}

/// Microseconds since `started`.
fn micros_since(started: std::time::Instant) -> u64 {
    u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// The formats of one of the game's textures on the PC, known before any
/// PC texture of it is made.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Formats {
    /// The console format of the game's texture.
    console: u32,
    /// The typed PC format of the texture's data, which views of no format
    /// or of the texture's own format take.
    typed: u32,
    /// Its cast list: the PC formats its views may take besides its own,
    /// its family's included; empty when it has none.
    casts: &'static [u32],
}

impl Formats {
    /// The PC format of a view of console format `format`: the texture's
    /// own typed format for no format, its own format, or a format outside
    /// its family; else that format's PC form.
    pub(crate) fn view_format(&self, format: u32) -> u32 {
        let wanted = pc_format(format);
        if format == 0 || wanted == pc_format(self.console) {
            return self.typed;
        }
        if self.casts.contains(&wanted) {
            return wanted;
        }
        match (typeless(wanted), typeless(self.typed)) {
            (Some(view), Some(own)) if view == own => wanted,
            _ => self.typed,
        }
    }

    /// The typeless format of the twin of plane `plane` of a depth
    /// texture with stencil: R8 for the stencil plane, R16 for the depth
    /// plane of the console's 16-bit depth, whose shaders write 16-bit
    /// steps, and R32 otherwise; `None` for other textures.
    pub(crate) fn plane_twin(&self, plane: u32) -> Option<i32> {
        if !STENCIL_FORMATS.contains(&pc_format(self.console).cast_signed())
            && !STENCIL_FORMATS.contains(&self.typed.cast_signed())
        {
            return None;
        }
        let sixteen = CONSOLE_DEPTH
            .iter()
            .any(|&(console, _)| console == self.console);
        PLANE_TWINS
            .get(match plane {
                1 => 0,
                _ if sixteen => 1,
                _ => 2,
            })
            .copied()
    }

    /// The PC format of a written view of console format `format` of plane
    /// `plane`: for depth with stencil, whose planes shaders write through
    /// twins of their own, the view's own format where it is of the family
    /// of that plane's twin; else as [`Formats::view_format`] says.
    pub(crate) fn written_format(&self, format: u32, plane: u32) -> u32 {
        let wanted = pc_format(format);
        match self.plane_twin(plane) {
            Some(family) if typeless(wanted) == Some(family.cast_unsigned()) => wanted,
            _ => self.view_format(format),
        }
    }

    /// Whether a view of console format `format` shows the texture's data
    /// as that format reads it: no format, its own, one of its family, or
    /// one it was made castable to.
    pub(crate) fn shows(&self, format: u32) -> bool {
        let wanted = pc_format(format);
        format == 0
            || wanted == pc_format(self.console)
            || self.casts.contains(&wanted)
            || matches!((typeless(wanted), typeless(self.typed)), (Some(view), Some(own)) if view == own)
    }

    /// Whether views of the texture may take PC format `format`, outside
    /// its family.
    pub(crate) fn casts_to(&self, format: u32) -> bool {
        self.casts.contains(&format)
    }

    /// Whether its PC textures are made castable, which keeps them out of
    /// blocks.
    pub(crate) const fn castable(&self) -> bool {
        !self.casts.is_empty()
    }
}

/// When a new PC texture's memory may be shown in a slot lists already on
/// the card may read: once a mapping round covered its allocation and the
/// GPU passed the work submitted before it was made.
#[derive(Debug, Clone, Copy, Default)]
struct Mapping {
    /// The work submitted when it was made.
    stamp: Stamp,
    /// Its allocation for [`fence::ensure_mapped`]; 0 for a texture placed
    /// in a block already mapped for every list.
    allocation: u64,
}

impl Mapping {
    /// Memory made just now as allocation `allocation`.
    fn new(allocation: u64) -> Self {
        Self {
            stamp: if allocation == 0 {
                Stamp::default()
            } else {
                Stamp::now()
            },
            allocation,
        }
    }
}

/// A PC texture behind one of the game's textures.
#[derive(Debug)]
pub(crate) struct HostTexture {
    /// The PC texture.
    resource: ID3D12Resource,
    /// The game's texture's formats.
    formats: Formats,
    /// The piece of a block it is placed in; `None` when committed.
    piece: Option<vram::Piece>,
    /// Bytes of video memory it takes.
    bytes: u64,
    /// What it holds, as the memory ledger counts it.
    kind: Kind,
    /// The first console level it holds, its own level 0.
    base: u32,
    /// When its memory may be shown to lists already on the card.
    mapping: Mapping,
    /// Whether it has been filled once.
    filled: AtomicBool,
    /// Whether a view shows it or work reads it directly, so its uploads
    /// are waited for by the work submitted after them.
    shown: AtomicBool,
    /// Times work came to use it directly: a fill nothing waits for queued
    /// before the last is left out.
    promotions: AtomicU64,
    /// Fills nothing waits for, queued or running.
    background: AtomicU64,
    /// Whether a fill of it has started.
    started: AtomicBool,
    /// The copy queue's ticket its last fill's copies end in.
    ticket: AtomicU64,
    /// The colour twins shaders write instead of it, made the first time
    /// one of its written views is; `None` inside for textures that need
    /// none or cannot have them.
    twin: OnceLock<Option<Twins>>,
    /// What its uploads keep from one to the next.
    uploads: crate::copies::Kept,
}

/// Typeless depth formats whose colour twin takes the same format: 16-bit
/// and 32-bit depth without stencil.
const TWIN_FORMATS: [i32; 2] = [53, 39];

/// Depth formats with a stencil plane, typeless or typed: 24-bit and
/// 32-bit depth.
const STENCIL_FORMATS: [i32; 4] = [44, 45, 19, 20];

/// The typeless formats of the twins of a stencil plane and of a 16-bit
/// and a 32-bit depth plane.
const PLANE_TWINS: [i32; 3] = [60, 53, 39];

/// What shaders write instead of a depth texture, which the PC gives no
/// unordered access: a colour twin of the whole texture, or, for depth with
/// stencil, a twin of each plane and the buffer the stencil plane and its
/// twin are copied through.
#[derive(Debug)]
pub(crate) struct Twins {
    /// The twin of the depth, or of the depth plane.
    pub(crate) depth: Arc<HostTexture>,
    /// For depth with stencil: the twin of the stencil plane and the buffer
    /// between the two, as large as the plane's levels and slices laid out
    /// for copies.
    pub(crate) stencil: Option<(Arc<HostTexture>, ID3D12Resource)>,
    /// The shader-visible views the pass that draws the depth plane from its
    /// twin reads the twin through ([`crate::plane`]), made the first time.
    pub(crate) views: OnceLock<Option<Range<u32>>>,
}

impl Drop for Twins {
    /// Gives the views of the depth twin back.
    fn drop(&mut self) {
        if let Some(Some(range)) = self.views.take() {
            crate::views::release(range);
        }
    }
}

impl Twins {
    /// The twin that written views of plane `plane` write.
    pub(crate) fn of_plane(&self, plane: u32) -> &Arc<HostTexture> {
        match (&self.stencil, plane) {
            (Some((stencil, _)), 1) => stencil,
            _ => &self.depth,
        }
    }

    /// Whether the depth twin holds 16-bit steps of a console depth plane
    /// rather than floats.
    pub(crate) fn steps(&self) -> bool {
        self.stencil.is_some() && unsafe { self.depth.resource.GetDesc() }.Format.0 == 53
    }
}

impl HostTexture {
    /// The PC texture.
    pub(crate) const fn resource(&self) -> &ID3D12Resource {
        &self.resource
    }

    /// What its uploads keep from one to the next.
    pub(crate) const fn uploads(&self) -> &crate::copies::Kept {
        &self.uploads
    }

    /// Whether it lies in a piece of a block, whose memory another texture
    /// may have held before.
    pub(crate) const fn placed(&self) -> bool {
        self.piece.is_some()
    }

    /// Bytes of video memory it takes.
    pub(crate) const fn bytes(&self) -> u64 {
        self.bytes
    }

    /// The first console level it holds.
    pub(crate) const fn base(&self) -> u32 {
        self.base
    }

    /// The shelf and block it is placed in, `None` when committed.
    pub(crate) fn block(&self) -> Option<(vram::Shelf, usize)> {
        self.piece
            .as_ref()
            .map(|piece| (piece.shelf(), piece.block()))
    }

    /// Whether it has been filled once.
    pub(crate) fn filled(&self) -> bool {
        self.filled.load(Ordering::Acquire)
    }

    /// Notes it filled by copies ending in the copy queue's `ticket`;
    /// whether this is the first time.
    pub(crate) fn fill(&self, ticket: u64) -> bool {
        self.ticket.fetch_max(ticket, Ordering::AcqRel);
        !self.filled.swap(true, Ordering::AcqRel)
    }

    /// Whether the copies of its fills so far have run.
    pub(crate) fn copied(&self) -> bool {
        crate::transfer::ticket_passed(self.ticket.load(Ordering::Acquire))
    }

    /// Whether a view shows it or work reads it directly.
    pub(crate) fn shown(&self) -> bool {
        self.shown.load(Ordering::Acquire)
    }

    /// Notes it shown: its uploads are waited for from now on.
    pub(crate) fn show(&self) {
        self.shown.store(true, Ordering::Release);
    }

    /// Notes it used directly by work: shown, and the fills nothing waits
    /// for queued until now left out. Whether it was shown before, and
    /// whether any such fill is queued or running, which a fill waited for
    /// then stands in for.
    pub(crate) fn promote(&self) -> (bool, bool) {
        let was = self.shown.swap(true, Ordering::AcqRel);
        self.promotions.fetch_add(1, Ordering::AcqRel);
        (was, self.background.load(Ordering::Acquire) > 0)
    }

    /// Times work came to use it directly.
    pub(crate) fn promotions(&self) -> u64 {
        self.promotions.load(Ordering::Acquire)
    }

    /// Counts a fill nothing waits for queued, or one done when not
    /// `queued`.
    pub(crate) fn background_fill(&self, queued: bool) {
        if queued {
            self.background.fetch_add(1, Ordering::AcqRel);
        } else {
            self.background.fetch_sub(1, Ordering::AcqRel);
        }
    }

    /// Notes that a fill of it starts.
    pub(crate) fn start_fill(&self) {
        self.started.store(true, Ordering::Release);
    }

    /// Whether a fill of it has started.
    pub(crate) fn fill_started(&self) -> bool {
        self.started.load(Ordering::Acquire)
    }

    /// Whether lists already on the card may meet its memory: a mapping
    /// round covered it, run now when `map` and none did yet, and the GPU
    /// passed the work submitted before it was made.
    pub(crate) fn mapped(&self, map: bool) -> bool {
        let covered = if map {
            fence::ensure_mapped(self.mapping.allocation)
        } else {
            fence::covered(self.mapping.allocation)
        };
        covered && self.mapping.stamp.passed()
    }

    /// Runs a mapping round for its memory, and its twin's, if none covered
    /// them yet, so a slot no list has read may show them.
    pub(crate) fn map(&self) {
        fence::ensure_mapped(self.mapping.allocation);
        if let Some(twins) = self.made_twin() {
            fence::ensure_mapped(twins.depth.mapping.allocation);
            if let Some((stencil, _)) = &twins.stencil {
                fence::ensure_mapped(stencil.mapping.allocation);
            }
        }
    }

    /// The PC format of a view of console format `format`, as
    /// [`Formats::view_format`] says.
    pub(crate) fn view_format(&self, format: u32) -> u32 {
        self.formats.view_format(format)
    }

    /// Whether a view of console format `format` shows the texture's data,
    /// as [`Formats::shows`] says.
    pub(crate) fn shows(&self, format: u32) -> bool {
        self.formats.shows(format)
    }

    /// The colour twins shaders write instead of this depth texture, made
    /// the first time: the same shape, writable, and readable and writable
    /// on every queue in the common layout; in the texture's typeless
    /// format, or for depth with stencil one twin per plane. `None` for
    /// textures with unordered access of their own and multisampled ones.
    pub(crate) fn twin(&self) -> Option<&Twins> {
        self.twin.get_or_init(|| make_twins(self)).as_ref()
    }

    /// The colour twins, if they were made.
    pub(crate) fn made_twin(&self) -> Option<&Twins> {
        self.twin.get()?.as_ref()
    }

    /// The PC texture written views of plane `plane` show: the twin of
    /// that plane when it has twins.
    pub(crate) fn written_resource(&self, plane: u32) -> &ID3D12Resource {
        self.made_twin()
            .map_or(&self.resource, |twins| twins.of_plane(plane).resource())
    }
}

impl Drop for HostTexture {
    /// Lets the texture's render-target and depth views go, and gives its
    /// piece of video memory back once the GPU has passed the work
    /// submitted so far.
    fn drop(&mut self) {
        crate::target::forget(std::ptr::from_ref(self).addr());
        count_live(self.piece.is_some(), self.bytes, false);
        crate::ledger::sub(self.kind, self.bytes, self.piece.is_some());
        if let Some(piece) = self.piece.take() {
            vram::give_back(piece, &Stamp::now());
        } else {
            tracing::debug!(target: "textures", texture = format_args!("{:#x}", self.resource.as_raw().addr()), bytes = self.bytes, "a committed PC texture let go");
        }
    }
}

/// The colour twins of depth texture `depth`, as [`HostTexture::twin`]
/// says; a failure to make one is logged.
fn make_twins(depth: &HostTexture) -> Option<Twins> {
    let desc = unsafe { depth.resource.GetDesc() };
    let flags = desc.Flags.0.cast_unsigned();
    if flags & DEPTH_STENCIL == 0 || flags & UNORDERED_ACCESS != 0 || desc.SampleDesc.Count > 1 {
        return None;
    }
    if TWIN_FORMATS.contains(&desc.Format.0) {
        return Some(Twins {
            depth: make_twin(depth, &desc, desc.Format.0)?,
            stencil: None,
            views: OnceLock::new(),
        });
    }
    if !STENCIL_FORMATS.contains(&desc.Format.0) {
        return None;
    }
    let plane = depth.formats.plane_twin(0)?;
    let stencil = make_twin(depth, &desc, depth.formats.plane_twin(1)?)?;
    let through = stencil_buffer(&desc)?;
    Some(Twins {
        depth: make_twin(depth, &desc, plane)?,
        stencil: Some((stencil, through)),
        views: OnceLock::new(),
    })
}

/// The buffer the stencil plane of depth texture `desc` and its twin are
/// copied through; a failure to make one is logged.
fn stencil_buffer(desc: &D3D12_RESOURCE_DESC) -> Option<ID3D12Resource> {
    let device: ID3D12Device10 = host()?.device().cast().ok()?;
    let planes = u32::from(desc.MipLevels) * u32::from(desc.DepthOrArraySize);
    let mut bytes = 0;
    unsafe {
        device.GetCopyableFootprints(
            desc,
            planes,
            planes,
            0,
            None,
            None,
            None,
            Some(&raw mut bytes),
        );
    }
    let buffer = D3D12_RESOURCE_DESC1 {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut resource: Option<ID3D12Resource> = None;
    let made = unsafe {
        device.CreateCommittedResource3(
            &raw const heap,
            D3D12_HEAP_FLAG_NONE,
            &raw const buffer,
            D3D12_BARRIER_LAYOUT_UNDEFINED,
            None,
            None,
            None,
            &raw mut resource,
        )
    };
    if let Err(error) = made {
        crate::ledger::out_of_memory(&error);
        tracing::warn!(target: "d3d12", %error, bytes, "no buffer between a stencil plane and its twin");
        return None;
    }
    resource
}

/// A colour twin of depth texture `depth`, whose description is `desc`, in
/// PC format `format`; a failure to make one is logged.
fn make_twin(
    depth: &HostTexture,
    desc: &D3D12_RESOURCE_DESC,
    format: i32,
) -> Option<Arc<HostTexture>> {
    let device: ID3D12Device10 = host()?.device().cast().ok()?;
    let twin = D3D12_RESOURCE_DESC1 {
        Dimension: desc.Dimension,
        Alignment: 0,
        Width: desc.Width,
        Height: desc.Height,
        DepthOrArraySize: desc.DepthOrArraySize,
        MipLevels: desc.MipLevels,
        Format: DXGI_FORMAT(format),
        SampleDesc: desc.SampleDesc,
        Layout: desc.Layout,
        Flags: D3D12_RESOURCE_FLAGS(
            (UNORDERED_ACCESS
                | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS
                    .0
                    .cast_unsigned())
            .cast_signed(),
        ),
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut resource: Option<ID3D12Resource> = None;
    let made = unsafe {
        device.CreateCommittedResource3(
            &raw const heap,
            D3D12_HEAP_FLAG_NONE,
            &raw const twin,
            D3D12_BARRIER_LAYOUT_COMMON,
            None,
            None,
            None,
            &raw mut resource,
        )
    };
    if let Err(error) = made {
        crate::ledger::out_of_memory(&error);
        tracing::warn!(target: "d3d12", %error, format = desc.Format.0, width = desc.Width, height = desc.Height, "a depth texture shaders write has no colour twin");
        return None;
    }
    TWINS.fetch_add(1, Ordering::Relaxed);
    if let Some(twin) = resource.as_ref() {
        crate::budget::keep(twin, crate::budget::Keep::Hot);
    }
    let allocation = fence::allocated();
    let bytes =
        unsafe { device.GetResourceAllocationInfo2(0, 1, &raw const twin, None) }.SizeInBytes;
    count_live(false, bytes, true);
    crate::ledger::add(Kind::Twins, bytes, false);
    Some(Arc::new(HostTexture {
        resource: resource?,
        formats: Formats {
            console: depth.formats.console,
            typed: format.cast_unsigned(),
            casts: &[],
        },
        piece: None,
        bytes,
        kind: Kind::Twins,
        base: 0,
        mapping: Mapping::new(allocation),
        filled: AtomicBool::new(true),
        shown: AtomicBool::new(true),
        promotions: AtomicU64::new(0),
        background: AtomicU64::new(0),
        started: AtomicBool::new(false),
        ticket: AtomicU64::new(0),
        twin: OnceLock::new(),
        uploads: crate::copies::Kept::default(),
    }))
}

/// The PC formats views of colour textures made in each typeless family may
/// take where the card casts. A cast list is all a texture's views may
/// take, so it names the family's own colour formats too: a view in a
/// format left out of it loses the device. The GPU packs shared-exponent
/// colour into 32-bit integers, and shaders sample the same memory as
/// R9G9B9E5.
const CASTS: [(u32, &[u32]); 1] = [(39, &[41, 42, 43, 67])];

/// Whether colour textures are made castable to formats of their size
/// outside their family: where the card casts, unless
/// `RAVANA_CAST_FORMATS=0`.
pub(crate) fn relaxed_casting() -> bool {
    static RELAXED: OnceLock<bool> = OnceLock::new();
    *RELAXED.get_or_init(|| {
        if std::env::var_os("RAVANA_CAST_FORMATS").is_some_and(|value| value == "0") {
            return false;
        }
        let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
        let size = u32::try_from(size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS12>()).unwrap_or(0);
        let answered = host().is_some_and(|host| {
            unsafe {
                host.device().CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS12,
                    (&raw mut options).cast(),
                    size,
                )
            }
            .is_ok()
        });
        answered && options.RelaxedFormatCastingSupported.as_bool()
    })
}

/// The cast list of a colour texture made in PC description `desc`, where
/// the card casts; none for depth or families with nothing outside them.
fn casts(desc: &D3D12_RESOURCE_DESC1) -> &'static [u32] {
    let format = desc.Format.0.cast_unsigned();
    if desc.Flags.0.cast_unsigned() & DEPTH_STENCIL != 0 || !relaxed_casting() {
        return &[];
    }
    CASTS
        .iter()
        .find(|&&(family, _)| family == format)
        .map_or(&[], |&(_, casts)| casts)
}

/// Colour twins made so far.
static TWINS: AtomicU64 = AtomicU64::new(0);

/// Colour twins made so far.
pub(crate) fn twins() -> u64 {
    TWINS.load(Ordering::Relaxed)
}

/// The PC format of console format `format`.
pub(crate) fn pc_format(format: u32) -> u32 {
    CONSOLE_DEPTH
        .iter()
        .find(|&&(console, _)| console == format)
        .map_or(format, |&(_, pc)| pc)
}

/// The typeless format of the family of `format`, if it has one.
pub(crate) fn typeless(format: u32) -> Option<u32> {
    if let Some(&(_, family)) = BLUE_FIRST
        .iter()
        .chain(&BLUE_FIRST_SRGB)
        .find(|&&(member, _)| member == format)
    {
        return Some(family);
    }
    FAMILIES
        .iter()
        .find(|&&(family, last)| (family..=last).contains(&format))
        .map(|&(family, _)| family)
}

/// The uses of `format` the card supports, as [`SUPPORT`] codes them.
fn support(format: u32) -> u8 {
    let Some(slot) = usize::try_from(format).ok().and_then(|at| SUPPORT.get(at)) else {
        return 1;
    };
    let known = slot.load(Ordering::Relaxed);
    if known != 0 {
        return known;
    }
    let mut data = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
        Format: DXGI_FORMAT(format.cast_signed()),
        ..Default::default()
    };
    let size = u32::try_from(size_of::<D3D12_FEATURE_DATA_FORMAT_SUPPORT>()).unwrap_or(0);
    let answered = host().is_some_and(|host| {
        unsafe {
            host.device().CheckFeatureSupport(
                D3D12_FEATURE_FORMAT_SUPPORT,
                (&raw mut data).cast(),
                size,
            )
        }
        .is_ok()
    });
    let uses = &data.Support1;
    let code = 1
        | u8::from(answered && (uses.0 & D3D12_FORMAT_SUPPORT1_RENDER_TARGET.0) != 0) << 1
        | u8::from(answered && (uses.0 & D3D12_FORMAT_SUPPORT1_DEPTH_STENCIL.0) != 0) << 2
        | u8::from(answered && (uses.0 & D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW.0) != 0)
            << 3;
    slot.store(code, Ordering::Relaxed);
    code
}

/// Whether the card writes `format` through typed views.
pub(crate) fn typed_writes(format: u32) -> bool {
    support(format) & 8 != 0
}

/// The typed PC format of a texture of console `format` and PC `flags`,
/// where `supported` tells the uses the card has of a format.
fn typed_format(format: u32, flags: u32, supported: impl Fn(u32) -> u8) -> u32 {
    let mut format = pc_format(format);
    let needs =
        u8::from(flags & RENDER_TARGET != 0) << 1 | u8::from(flags & UNORDERED_ACCESS != 0) << 3;
    if needs != 0
        && supported(format) & needs != needs
        && let Some(&(_, stand_in)) = STAND_INS.iter().find(|&&(refused, _)| refused == format)
    {
        format = stand_in;
    }
    format
}

/// The format a texture of console `format` and PC `flags` is made in on
/// the PC, where `supported` tells the uses the card has of a format.
fn creation_format(format: u32, flags: u32, supported: impl Fn(u32) -> u8) -> u32 {
    let format = typed_format(format, flags, supported);
    if flags & DEPTH_STENCIL != 0 {
        if flags & DENY_SHADER_RESOURCE == 0
            && let Some(&(_, family)) = DEPTH_FAMILIES.iter().find(|&&(depth, _)| depth == format)
        {
            return family;
        }
        return format;
    }
    typeless(format).unwrap_or(format)
}

/// The PC flags of a texture with console `flags`: shaders cannot write a
/// depth buffer on the PC.
const fn pc_flags(flags: u32) -> u32 {
    let flags = flags & PC_FLAGS;
    if flags & DEPTH_STENCIL != 0 {
        flags & !UNORDERED_ACCESS
    } else {
        flags
    }
}

/// Resource flag: every queue reads and writes the texture in the common
/// layout, which no barrier changes.
const SIMULTANEOUS: u32 = 0x20;

/// Whether colour textures the game draws into or writes are made for
/// simultaneous access (`RAVANA_COMMON_TARGETS`, on unless `0`). The game
/// records its lists on many threads and names, in each barrier, the layout
/// it last gave a texture in that list: right on the console, whose layouts
/// of such textures are alike, and wrong on the PC once the lists run in
/// another order than they were recorded in, where a barrier from a layout
/// the texture is not in may lose what it holds. In the common layout the
/// barriers keep only their syncs and accesses.
pub(crate) fn common_targets() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_COMMON_TARGETS").is_none_or(|value| value != "0"))
}

/// Whether PC texture flags `flags` make it one of simultaneous access.
pub(crate) const fn simultaneous(flags: u32) -> bool {
    flags & SIMULTANEOUS != 0
}

/// The layout PC texture `pc` starts in, given the game's `layout`: the
/// common layout for a texture of simultaneous access.
const fn starting_layout(pc: &D3D12_RESOURCE_DESC1, layout: u32) -> u32 {
    if simultaneous(pc.Flags.0.cast_unsigned()) {
        0
    } else {
        layout
    }
}

/// The PC description of console texture `desc`, its format chosen with
/// `supported`. A texture the card can write through typed views may be
/// written by shaders whatever the game declared, as the console allows, so
/// it is made writable unless it is a depth buffer or multisampled. Colour
/// textures the game writes are made for simultaneous access, as
/// [`common_targets`] says.
fn pc_desc(desc: &TextureDesc, supported: impl Fn(u32) -> u8) -> Option<D3D12_RESOURCE_DESC1> {
    let mut flags = pc_flags(desc.flags);
    if flags & (DEPTH_STENCIL | UNORDERED_ACCESS) == 0
        && desc.samples <= 1
        && supported(typed_format(desc.format, flags, &supported)) & 8 != 0
    {
        flags |= UNORDERED_ACCESS;
    }
    if desc.flags & (RENDER_TARGET | UNORDERED_ACCESS) != 0
        && flags & DEPTH_STENCIL == 0
        && desc.samples <= 1
        && common_targets()
    {
        flags |= SIMULTANEOUS;
    }
    let dimension = match desc.dimension {
        Dimension::D1 => 2,
        Dimension::D2 => 3,
        Dimension::D3 => 4,
    };
    Some(D3D12_RESOURCE_DESC1 {
        Dimension: D3D12_RESOURCE_DIMENSION(dimension),
        Alignment: 0,
        Width: u64::from(desc.width.max(1)),
        Height: desc.height.max(1),
        DepthOrArraySize: u16::try_from(desc.depth_or_array.max(1)).ok()?,
        MipLevels: u16::try_from(desc.mips).ok()?,
        Format: DXGI_FORMAT(creation_format(desc.format, flags, &supported).cast_signed()),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: desc.samples.max(1),
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAGS(flags.cast_signed()),
        ..Default::default()
    })
}

/// Whether the game writes textures of `flags` on the GPU, so their PC
/// texture is made with the resource.
pub(crate) const fn written_on_gpu(flags: u32) -> bool {
    flags & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED_ACCESS) != 0
}

/// What the PC texture of a texture with console resource flags `flags`
/// holds, as the memory ledger counts it.
const fn kind_of(flags: u32) -> Kind {
    if flags & (RENDER_TARGET | DEPTH_STENCIL) != 0 {
        Kind::Targets
    } else if flags & UNORDERED_ACCESS != 0 {
        Kind::Written
    } else {
        Kind::Textures
    }
}

/// How a PC texture is made.
#[derive(Debug, Clone, Copy)]
pub(crate) struct How {
    /// The blocks it may be placed in.
    pub(crate) shelf: vram::Shelf,
    /// Whether only blocks mapped for every list may be cut, the texture
    /// waiting while none has room.
    pub(crate) ripe: bool,
    /// For a texture the GPU writes, where it lies in the game's memory and
    /// the bytes it takes there, so that it shares card memory with those
    /// lying on the same pages ([`crate::mirror`]).
    pub(crate) home: Option<(u64, u64)>,
}

/// Why a PC texture was not made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unmade {
    /// No block mapped for every list had room yet.
    Unripe,
    /// The PC could not make it, which is logged.
    Refused,
}

/// The formats of console texture `desc` and the PC description of the
/// whole of it, its levels counted when the console leaves them to the
/// card; `None` when the PC cannot describe it.
pub(crate) fn formats(desc: &TextureDesc) -> Option<(Formats, D3D12_RESOURCE_DESC1)> {
    let mut pc = pc_desc(desc, support)?;
    if pc.MipLevels == 0 {
        pc.MipLevels = whole_chain(&pc);
    }
    let formats = Formats {
        console: desc.format,
        typed: typed_format(desc.format, pc_flags(desc.flags), support),
        casts: casts(&pc),
    };
    Some((formats, pc))
}

/// The levels of the whole chain of a texture of `pc`.
fn whole_chain(pc: &D3D12_RESOURCE_DESC1) -> u16 {
    let deep = if pc.Dimension.0 == 4 {
        u64::from(pc.DepthOrArraySize)
    } else {
        1
    };
    let largest = pc.Width.max(u64::from(pc.Height)).max(deep).max(1);
    u16::try_from(64 - largest.leading_zeros()).unwrap_or(1)
}

/// The PC description of the levels of `full` from `base` on.
pub(crate) fn levels_from(full: &D3D12_RESOURCE_DESC1, base: u32) -> D3D12_RESOURCE_DESC1 {
    if base == 0 {
        return *full;
    }
    let held = u16::try_from(base).unwrap_or(u16::MAX);
    D3D12_RESOURCE_DESC1 {
        Width: (full.Width >> base).max(1),
        Height: (full.Height >> base).max(1),
        MipLevels: full.MipLevels.saturating_sub(held).max(1),
        ..*full
    }
}

/// Makes the PC texture of console texture `desc`, whole, starting in PC
/// layout `layout`; `None` when the PC cannot make it, which is logged.
#[cfg(test)]
pub(crate) fn make(desc: &TextureDesc, layout: u32) -> Option<Arc<HostTexture>> {
    make_at(desc, layout, None)
}

/// Makes the PC texture of console texture `desc`, whole, starting in PC
/// layout `layout`, sharing card memory with the textures the GPU writes
/// that lie on the same pages when `home` says where it lies in the game's
/// memory and the bytes it takes there; `None` when the PC cannot make it,
/// which is logged.
pub(crate) fn make_at(
    desc: &TextureDesc,
    layout: u32,
    home: Option<(u64, u64)>,
) -> Option<Arc<HostTexture>> {
    let (formats, full) = formats(desc)?;
    let shelf = if kind_of(desc.flags) == Kind::Textures {
        vram::Shelf::Plain
    } else {
        vram::Shelf::Kept
    };
    let how = How {
        shelf,
        ripe: false,
        home,
    };
    make_from(desc, formats, &full, 0, layout, how).ok()
}

/// Makes a PC texture of console texture `desc` in `formats`, whole as
/// `full` describes it, holding its levels from `base` on, starting in PC
/// layout `layout`, placed as `how` says.
///
/// # Errors
///
/// [`Unmade::Unripe`] when it waits for a block; [`Unmade::Refused`] when
/// the PC cannot make it, which is logged.
pub(crate) fn make_from(
    desc: &TextureDesc,
    formats: Formats,
    full: &D3D12_RESOURCE_DESC1,
    base: u32,
    layout: u32,
    how: How,
) -> Result<Arc<HostTexture>, Unmade> {
    let started = std::time::Instant::now();
    let ready = host().is_some();
    WAIT_MICROS.fetch_add(micros_since(started), Ordering::Relaxed);
    let made = if ready {
        create(desc, formats, &levels_from(full, base), base, layout, how)
    } else {
        Err(Unmade::Refused)
    };
    let spent = micros_since(started);
    if made.is_ok() {
        MADE.fetch_add(1, Ordering::Relaxed);
        MAKE_MICROS.fetch_add(spent, Ordering::Relaxed);
        SLOWEST_MICROS.fetch_max(spent, Ordering::Relaxed);
    }
    made
}

/// Logs `resource`, a committed PC texture of `pc` with `casts` cast
/// Asks Windows to keep `resource` on the card before textures when the
/// card runs past its budget, when it is `hot`: a target or a texture
/// shaders write, which passes read every frame.
fn keep_hot(resource: &ID3D12Resource, hot: bool) {
    if hot {
        crate::budget::keep(resource, crate::budget::Keep::Hot);
    }
}

/// formats taking `bytes`, for a census of the committed textures.
fn note_committed(resource: &ID3D12Resource, pc: &D3D12_RESOURCE_DESC1, casts: usize, bytes: u64) {
    tracing::debug!(
        target: "textures",
        texture = format_args!("{:#x}", resource.as_raw().addr()),
        width = pc.Width,
        height = pc.Height,
        depth = pc.DepthOrArraySize,
        mips = pc.MipLevels,
        format = pc.Format.0,
        flags = format_args!("{:#x}", pc.Flags.0),
        casts,
        bytes,
        "a committed PC texture"
    );
}

/// Makes the PC texture `pc` of console texture `desc` in `formats`, its
/// levels from `base` on, as [`make_from`] says. Render targets and depth
/// buffers are committed: placed ones must be cleared or discarded before
/// their first use. So are castable textures, whose size the card works
/// out with their cast list. A layout the PC refuses for the texture gives
/// way to the common layout.
fn create(
    desc: &TextureDesc,
    formats: Formats,
    pc: &D3D12_RESOURCE_DESC1,
    base: u32,
    layout: u32,
    how: How,
) -> Result<Arc<HostTexture>, Unmade> {
    let host = host().ok_or(Unmade::Refused)?;
    let device: ID3D12Device10 = host.device().cast().map_err(|_| Unmade::Refused)?;
    let targets = pc.Flags.0.cast_unsigned() & (RENDER_TARGET | DEPTH_STENCIL) != 0;
    let layout = starting_layout(pc, layout);
    let castable: Vec<DXGI_FORMAT> = formats
        .casts
        .iter()
        .map(|&format| DXGI_FORMAT(format.cast_signed()))
        .collect();
    let castable = (!castable.is_empty()).then_some(castable.as_slice());
    let kind = kind_of(desc.flags);
    let placing = std::time::Instant::now();
    let texture = |resource, piece: Option<vram::Piece>, bytes, allocation| HostTexture {
        resource,
        formats,
        piece,
        bytes,
        kind,
        base,
        mapping: Mapping::new(allocation),
        filled: AtomicBool::new(false),
        shown: AtomicBool::new(false),
        promotions: AtomicU64::new(0),
        background: AtomicU64::new(0),
        started: AtomicBool::new(false),
        ticket: AtomicU64::new(0),
        twin: OnceLock::new(),
        uploads: crate::copies::Kept::default(),
    };
    if !targets && formats.casts.is_empty() {
        match vram::place(&device, pc, layout, None, how.shelf, how.ripe) {
            Ok((resource, piece)) => {
                PLACED.fetch_add(1, Ordering::Relaxed);
                PLACED_MICROS.fetch_add(micros_since(placing), Ordering::Relaxed);
                let bytes = piece.len();
                count_live(true, bytes, true);
                crate::ledger::add(kind, bytes, true);
                let allocation = piece.allocation();
                return Ok(Arc::new(texture(resource, Some(piece), bytes, allocation)));
            }
            Err(vram::Unplaced::Unripe) => return Err(Unmade::Unripe),
            Err(vram::Unplaced::Never) => {}
        }
    }
    if base == 0
        && let Some(home) = how.home
        && let Some(resource) = crate::mirror::place(
            &device,
            pc,
            D3D12_BARRIER_LAYOUT(layout.cast_signed()),
            castable,
            home,
        )
    {
        count_live(false, 0, true);
        crate::ledger::add(kind, 0, false);
        return Ok(Arc::new(texture(resource, None, 0, fence::allocated())));
    }
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let commit = |layout: D3D12_BARRIER_LAYOUT| {
        let mut resource: Option<ID3D12Resource> = None;
        let made = unsafe {
            device.CreateCommittedResource3(
                &raw const heap,
                D3D12_HEAP_FLAG_NONE,
                pc,
                layout,
                None,
                None,
                castable,
                &raw mut resource,
            )
        };
        (made, resource)
    };
    let (made, resource) = match commit(D3D12_BARRIER_LAYOUT(layout.cast_signed())) {
        (Err(error), _) if layout != 0 => {
            tracing::debug!(target: "d3d12", %error, layout, format = desc.format, flags = format_args!("{:#x}", desc.flags), "a texture starts in the common layout, not the game's");
            commit(D3D12_BARRIER_LAYOUT_COMMON)
        }
        made => made,
    };
    match (made, resource) {
        (Ok(()), Some(resource)) => {
            keep_hot(&resource, targets || kind != Kind::Textures);
            let allocation = fence::allocated();
            let bytes = unsafe { device.GetResourceAllocationInfo2(0, 1, pc, None) }.SizeInBytes;
            count_live(false, bytes, true);
            crate::ledger::add(kind, bytes, false);
            note_committed(&resource, pc, formats.casts.len(), bytes);
            Ok(Arc::new(texture(resource, None, bytes, allocation)))
        }
        (made, _) => {
            refused(desc, pc, base, made.as_ref().err());
            Err(Unmade::Refused)
        }
    }
}

/// The errors of a device that is gone, removed, hung or reset, less
/// their last digit (`DXGI_ERROR_DEVICE_REMOVED` and its neighbours).
const DEVICE_GONE: u32 = 0x887A_0000;

/// Whether a texture was refused once the device was gone: logged once,
/// as every later one is refused for the same reason.
static REFUSED_AFTER_LOSS: AtomicBool = AtomicBool::new(false);

/// Logs that the PC could not make `pc`, the levels from `base` on of
/// console texture `desc`, for `error`.
fn refused(
    desc: &TextureDesc,
    pc: &D3D12_RESOURCE_DESC1,
    base: u32,
    error: Option<&windows::core::Error>,
) {
    if let Some(error) = error {
        crate::ledger::out_of_memory(error);
        if error.code().0.cast_unsigned() & 0xFFFF_FFF0 == DEVICE_GONE
            && REFUSED_AFTER_LOSS.swap(true, Ordering::Relaxed)
        {
            return;
        }
    }
    tracing::warn!(
        target: "d3d12",
        error = ?error,
        width = pc.Width,
        height = pc.Height,
        depth = desc.depth_or_array,
        mips = pc.MipLevels,
        base,
        format = desc.format,
        flags = format_args!("{:#x}", desc.flags),
        "the PC could not make one of the game's textures"
    );
}

#[cfg(test)]
mod tests {
    use ravana_formats::{Dimension, TextureDesc};
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0,
        D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_TEX2D_SRV, D3D12_UAV_DIMENSION_TEXTURE2D,
        D3D12_UNORDERED_ACCESS_VIEW_DESC, ID3D12DescriptorHeap,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

    use super::{SIMULTANEOUS, creation_format, make, pc_desc, typeless};

    /// A 2D texture description of `format` with `flags`.
    fn texture(width: u32, height: u32, format: u32, flags: u32) -> TextureDesc {
        TextureDesc {
            dimension: Dimension::D2,
            width,
            height,
            depth_or_array: 1,
            mips: 1,
            format,
            samples: 1,
            layout: 0,
            flags,
        }
    }

    /// Families take their typeless form; depth only where shaders read
    /// it; console depth and refused formats take their PC forms; colour
    /// targets are made for simultaneous access.
    #[test]
    fn chooses_formats() {
        let everything = |_: u32| 0x0F;
        let nothing = |_: u32| 1;
        assert_eq!(typeless(28), Some(27));
        assert_eq!(typeless(29), Some(27));
        assert_eq!(typeless(87), Some(90));
        assert_eq!(typeless(91), Some(90));
        assert_eq!(typeless(99), Some(97));
        assert_eq!(typeless(26), None);
        assert_eq!(creation_format(28, 0, everything), 27);
        assert_eq!(creation_format(40, 2, everything), 39);
        assert_eq!(creation_format(40, 2 | 8, everything), 40);
        assert_eq!(creation_format(118, 2 | 8, everything), 45);
        assert_eq!(creation_format(86, 1, nothing), 27);
        assert_eq!(creation_format(86, 1, everything), 86);
        assert_eq!(creation_format(86, 0, nothing), 86);
        let desc = pc_desc(&texture(64, 32, 40, 2 | 4), everything).unwrap();
        assert_eq!(desc.Flags.0, 2);
        let plain = pc_desc(&texture(64, 32, 56, 0), everything).unwrap();
        assert_eq!(plain.Flags.0, 4);
        let packed = pc_desc(
            &texture(64, 32, 71, 0),
            |format| if format == 71 { 1 } else { 0x0F },
        )
        .unwrap();
        assert_eq!(packed.Flags.0, 0);
        let target = pc_desc(&texture(64, 32, 28, 1), everything).unwrap();
        assert_eq!(target.Flags.0, 1 | 4 | SIMULTANEOUS.cast_signed());
    }

    /// The card makes the textures the game's first screens use.
    #[test]
    fn makes_textures() {
        let Some(_card) = crate::host::card() else {
            return;
        };
        for (desc, format) in [
            (texture(3840, 2160, 28, 1), 27),
            (texture(256, 256, 71, 0), 70),
            (texture(1920, 1080, 40, 2), 39),
            (texture(64, 64, 10, 4), 9),
        ] {
            let made = make(&desc, 0).unwrap();
            let desc = unsafe { made.resource().GetDesc() };
            assert_eq!(desc.Format.0, format);
        }
    }

    /// A 32-bit colour texture of any size and use, made after others,
    /// takes R9G9B9E5 views where the card casts, and views in its own
    /// family's formats, read and written, leave the card well; a depth
    /// buffer takes none.
    #[test]
    fn views_32_bit_textures_as_shared_exponent() {
        let Some(host) = crate::host::card() else {
            return;
        };
        if !super::relaxed_casting() {
            return;
        }
        let device = host.device();
        let heap: ID3D12DescriptorHeap = unsafe {
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                NumDescriptors: 1,
                ..Default::default()
            })
        }
        .unwrap();
        let slot = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
        for (size, flags) in [(64, 4), (64, 1 | 4), (1, 0)] {
            let _neighbour = make(&texture(1, 1, 28, 0), 0).unwrap();
            let made = make(&texture(size, size, 42, flags), 0).unwrap();
            assert!(made.shows(67));
            assert_eq!(made.view_format(67), 67);
            assert!(!made.shows(28));
            for format in [67, 41, 42] {
                let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT(format),
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: 0x1688,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV {
                            MipLevels: 1,
                            ..Default::default()
                        },
                    },
                };
                unsafe {
                    device.CreateShaderResourceView(made.resource(), Some(&raw const view), slot);
                }
            }
            let written = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT(42),
                ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            unsafe {
                device.CreateUnorderedAccessView(
                    made.resource(),
                    None,
                    Some(&raw const written),
                    slot,
                );
            }
            assert!(unsafe { device.GetDeviceRemovedReason() }.is_ok());
        }
        assert!(!make(&texture(64, 64, 40, 2), 0).unwrap().shows(67));
    }
}
