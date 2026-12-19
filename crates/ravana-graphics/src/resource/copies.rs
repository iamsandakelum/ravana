//! The PC copies of the title's textures, spec 07 3.3 and 3.4: made the
//! first time something asks for one, as the title makes thousands of
//! textures before a frame names some hundreds; a title texture is memory
//! the title has anyway, its copy is the card's. A copy keeps its host
//! state as the lists submitted so far leave it. Lists ask for uploads of
//! the textures they read; at submission an upload is due the first time,
//! when the write log says the texture's pages were written since, or,
//! where the log cannot answer, when the bytes' digest changed, looked at
//! once a frame and a video's taken as changing unread, and never once the
//! card wrote the copy. The pass over textures picked by index looks at a
//! copy that holds a picture as it asks, by the write log and the digest
//! of its memory, and asks only what changed, so the lead-ins do not.
//! A depth texture shaders also write gets
//! a colour twin beside its copy, spec 07 3.6: for the 32- and 16-bit
//! depth formats without stencil one of its family, which unordered views
//! show; for a format with a stencil plane one for each plane, an 8-bit
//! twin of the stencil plane copied through a buffer of its own and a
//! 16-bit or float twin of the depth plane a pass draws into the plane,
//! as the title's tiled lighting writes material classes and masks
//! through such views. The lists keep the sides in step.

use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::time::{Duration, Instant};

use ravana_formats::{Error as LayoutError, Texture};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_LAYOUT, D3D12_CLEAR_VALUE, D3D12_CPU_PAGE_PROPERTY_NOT_AVAILABLE,
    D3D12_DEPTH_STENCIL_VALUE, D3D12_FEATURE_DATA_FORMAT_SUPPORT, D3D12_FEATURE_FORMAT_SUPPORT,
    D3D12_FORMAT_SUPPORT1_RENDER_TARGET, D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_CUSTOM, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_MEMORY_POOL_L0, D3D12_MIP_REGION, D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_FLAG_NONE,
    D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DESC1,
    D3D12_RESOURCE_DIMENSION, D3D12_RESOURCE_DIMENSION_TEXTURE3D, D3D12_RESOURCE_FLAGS,
    D3D12_RESOURCE_STATES, D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12Device,
    ID3D12Device10, ID3D12GraphicsCommandList, ID3D12Heap, ID3D12Pageable, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::formats::{ResourceDescription, family, layout, pc_format};
use super::objects::{Resource, description_at, is_resource};
use super::unread::Why;
use crate::host::Host;
use crate::list::barrier::laid::{self, ACCESS_COPY_DEST, bracket};
use crate::list::barrier::layouts::{self, Kept};
use crate::list::host::HostList;
use crate::memory::factory::{self, Buffer};
use crate::object::Object;
use crate::residency;

/// The flags a PC copy keeps: render target, depth-stencil, unordered
/// access and deny shader resource.
pub const PC_FLAGS: u32 = 0xF;

/// The render-target flag.
pub const RENDER_TARGET: u32 = 0x1;

/// The depth-stencil flag.
pub const DEPTH_STENCIL: u32 = 0x2;

/// The unordered-access flag.
pub const UNORDERED: u32 = 0x4;

/// The deny-shader-resource flag.
pub const DENY_SHADER: u32 = 0x8;

/// The host state bits a texture copy may start in: the PC's bits less
/// the buffer-only ones (vertex and constant, index, stream out, indirect).
const TEXTURE_STATES: u32 = 0x01FF_FFFF & !(0x1 | 0x2 | 0x100 | 0x200);

/// The formats a stand-in may replace, in the order [`refusals`] keeps.
const STAND_IN_FORMATS: [u32; 3] = [86, 115, 67];

/// What asking for a copy may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Make the copy when there is none.
    Make,
    /// Give only a copy that is there.
    Peek,
}

/// A title texture's copy on the card.
#[derive(Debug)]
pub struct PcTexture {
    /// The host texture.
    texture: ID3D12Resource,
    /// Its host state after the lists submitted so far.
    state: AtomicU32,
    /// The title level that is the copy's level 0.
    base: u32,
    /// Whether it lies in the PC's memory, made while the card was full.
    in_pc: bool,
    /// Tells successive copies of one texture apart.
    serial: u64,
    /// Its host DXGI format.
    format: u32,
    /// The write log's stamp its last upload read title memory under, at
    /// least 1; 0 before the first.
    taken: AtomicU64,
    /// The digest of the bytes its last upload read where the write log
    /// could not answer.
    digest: AtomicU64,
    /// What is known of those bytes from frame to frame.
    unwatched: Mutex<Unwatched>,
    /// The frame until which its memory, guarded, is digested at every
    /// asking although the write log saw no write; 0 before its first
    /// asking.
    hot_until: AtomicU64,
    /// The frame, plus one, its memory was last found partly readable in;
    /// 0 when it never was.
    partly_at: AtomicU64,
    /// Whether the card wrote it: title memory is no longer uploaded over
    /// it.
    written: AtomicBool,
    /// Uploads recorded into it.
    uploads: AtomicU32,
    /// The host submission, by the value the card finished at, that ran its
    /// first upload; 0 before.
    uploaded_in: AtomicU64,
    /// The frame, plus one, its first upload was asked in; 0 before.
    asked: AtomicU64,
    /// Whether it was found on the card for every list, which stays so.
    there: AtomicBool,
    /// Its host resource flags.
    flags: u32,
    /// When it was last asked for, in the sweep's milliseconds.
    used: AtomicU64,
    /// The frame it was last asked for in.
    used_frame: AtomicU64,
    /// The bytes the card gave it.
    bytes: u64,
    /// A depth copy's colour twin, which shaders write in its place; for
    /// a depth format with a stencil plane, that plane's 8-bit twin.
    twin: Option<Arc<PcTexture>>,
    /// For a depth format with a stencil plane, the twin of its depth
    /// plane: a 32-bit float plane and its twin are copied into each
    /// other, a pass draws the twin into a 24-bit plane.
    plane: Option<Arc<PcTexture>>,
    /// For a depth format with a stencil plane, the buffer its stencil
    /// plane and twin are copied through, as the host copies between a
    /// buffer and one plane but not between a colour and a depth-stencil
    /// texture.
    through: Option<Buffer>,
    /// The title memory it stands for, its address and bytes; none for a
    /// twin or streamed levels.
    title: (u64, u64),
    /// For a twin, whether an unordered view has named it to write.
    named: AtomicBool,
    /// A twin's depth copy.
    of: OnceLock<Weak<PcTexture>>,
    /// A depth copy's sides behind the other after the lists submitted so
    /// far: [`DEPTH_BEHIND`] and [`TWIN_BEHIND`].
    behind: AtomicU32,
    /// Made in place of a copy with fewer levels, whose slots are made
    /// again once this one is filled.
    grown: AtomicBool,
    /// The level the next copy of its texture starts at, a read having
    /// found the memory of only the levels from there on all there before
    /// any upload filled it; 0 for none.
    coarser: AtomicU32,
    /// Whether a list or an upload ahead recorded its blank, as it was read
    /// before any upload filled it.
    blanked: AtomicBool,
    /// Whether it was told as still unfilled long after its making.
    stuck_told: AtomicBool,
    /// Whether it was made coarse while the card had no room.
    coarse_for_room: bool,
    /// When it was made.
    made: Instant,
    /// Whether it holds a token's levels, which no title memory stands
    /// behind: never asked, digested, uploaded from title memory or swept.
    card_held: bool,
    /// How its state or layout is kept as lists use it.
    moves: Moves,
    /// Whether it was taken out of its texture's slot: a copy made in its
    /// place for other levels, taken out unfilled for coarser levels, or
    /// let go; a view kept of it stands no longer.
    taken_out: AtomicBool,
    /// Where it lies in the card's blocks; none for one made apart or in
    /// the PC's memory.
    spot: Option<super::pool::Spot>,
    /// Where its memory lies: its own, a piece of a block of one of the
    /// pool's, or a heap of the alias pool's (`super::shared`).
    memory: Memory,
    /// The format outside its family its views may read it in, its copy
    /// made castable to it (`super::casts`); 0 for none.
    cast_to: u32,
    /// Whether the game reads it on the processor through a read-back
    /// buffer (`super::read_backs`).
    read_back: AtomicBool,
}

/// Where a copy's memory lies: its own, a piece of a block of one of the
/// pool's, or the alias pool's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Memory {
    /// Its own, made apart from the pool's blocks.
    Own,
    /// A piece of a block of one of the pool's.
    Pooled,
    /// A heap of the alias pool's, over memory the copies of other members
    /// share where the title shares theirs (`super::shared`).
    Shared,
}

impl Memory {
    /// Where the memory of a copy made as `texture` lies, made in the alias
    /// pool's heaps when `shared`: asked of the pool once, as the copy is
    /// made, so the totals ask no Direct3D call.
    fn of(texture: &ID3D12Resource, shared: bool) -> Self {
        if shared {
            Self::Shared
        } else if super::pool::pooled(texture) {
            Self::Pooled
        } else {
            Self::Own
        }
    }
}

/// How a copy's state or layout is kept as lists use it.
#[derive(Debug)]
pub enum Moves {
    /// By Ravana's uses, each list moving it to the state a use asks from
    /// the one the lists before it left it in: every copy unless the
    /// title's barriers are passed with their layouts, and Ravana's own
    /// textures then.
    ByUses,
    /// By the title's barriers, in the layouts they state, with
    /// `RAVANA_TITLE_BARRIERS=2`: a copy of a texture the title writes, as
    /// a target, a depth target or through unordered views, each
    /// subresource in the layout the lists submitted so far leave it in.
    ByTitle(Mutex<Kept>),
    /// Never, with `RAVANA_TITLE_BARRIERS=2`: a copy of a texture the
    /// title fills, made in the common layout, which holds every use it
    /// has, shaders' reads, copies from it and copies into it.
    Never,
}

/// How long a copy counts as made a moment ago, for the slots draws read
/// through tables made afresh that wait for it.
const FRESH: Duration = Duration::from_secs(1);

/// The frames from a copy's first upload asked within which slots other
/// lists may read wait for it to be on the card; past them it shows as it
/// is, as an upload that never comes, its memory never mapped, would hold
/// them for good.
pub const ASKED_FRAMES: u64 = 120;

/// The depth side is behind its twin.
pub const DEPTH_BEHIND: u32 = 1;

/// The twin is behind its depth side.
pub const TWIN_BEHIND: u32 = 2;

/// Whether depth textures shaders write get twins: `RAVANA_DEPTH_TWINS`,
/// on unless 0.
static DEPTH_TWINS: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_DEPTH_TWINS",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// Colour twins made so far.
static TWINS: AtomicU64 = AtomicU64::new(0);

impl PcTexture {
    /// The host texture.
    pub fn texture(&self) -> &ID3D12Resource {
        &self.texture
    }

    /// Its host state after the lists submitted so far.
    pub fn state(&self) -> u32 {
        self.state.load(Ordering::Acquire)
    }

    /// Puts `state` in as its state, giving the one before.
    pub fn swap_state(&self, state: u32) -> u32 {
        self.state.swap(state, Ordering::AcqRel)
    }

    /// The layouts of its subresources after the lists submitted so far,
    /// for a copy the title's barriers move; none for any other.
    pub fn laid(&self) -> Option<&Mutex<Kept>> {
        match &self.moves {
            Moves::ByTitle(kept) => Some(kept),
            Moves::ByUses | Moves::Never => None,
        }
    }

    /// Whether the title's barriers keep it, laid out by them or common
    /// throughout, so no use of Ravana's moves it.
    pub fn by_title(&self) -> bool {
        !matches!(self.moves, Moves::ByUses)
    }

    /// Whether it lies in a heap of the alias pool's, over memory the
    /// copies of other members share where the title shares theirs: laid
    /// out and moved by the title's barriers at either barrier level
    /// (`super::shared`).
    pub fn shared(&self) -> bool {
        self.memory == Memory::Shared
    }

    /// The title address of the texture it is a copy of; 0 for a twin or
    /// levels only the card holds.
    pub fn title_address(&self) -> u64 {
        self.title.0
    }

    /// Its state after the lists submitted so far as legacy barriers know
    /// it: a laid copy's whole layout as the state that stands for it, the
    /// common state where its subresources differ; a layout no state stands
    /// for exactly, and subresources apart, counted.
    pub fn state_now(&self) -> u32 {
        self.laid().map_or_else(
            || self.state(),
            |kept| {
                let layout = kept
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .layout_of(layouts::WHOLE);
                laid::near_state(layout);
                layout.map_or(COMMON, layouts::state_of)
            },
        )
    }

    /// The title level that is the copy's level 0.
    pub fn base(&self) -> u32 {
        self.base
    }

    /// Its serial.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// Its host DXGI format.
    pub fn format(&self) -> u32 {
        self.format
    }

    /// Marks it written by the card, the whole copy, spec 07 3.8: it can
    /// no longer be rebuilt from title memory, and uploads asked after are
    /// refused.
    pub fn mark_written(&self) {
        self.written.store(true, Ordering::Release);
    }

    /// Whether its views may read it in `format`, outside its family: its
    /// copy was made castable to it (`super::casts`).
    pub fn casts_to(&self, format: u32) -> bool {
        self.cast_to != 0 && self.cast_to == format
    }

    /// Whether the card wrote it.
    pub fn is_written(&self) -> bool {
        self.written.load(Ordering::Acquire)
    }

    /// Marks it as read by the game on the processor through a read-back
    /// buffer.
    pub fn mark_read_back(&self) {
        self.read_back.store(true, Ordering::Release);
    }

    /// Whether the game reads it on the processor through a read-back
    /// buffer.
    pub fn is_read_back(&self) -> bool {
        self.read_back.load(Ordering::Acquire)
    }

    /// Takes it as never uploaded, so its next upload reads its memory
    /// whole: the title placed the same texture again at an event, which
    /// it fills anew.
    pub fn refill(&self) {
        self.taken.store(0, Ordering::Release);
    }

    /// Its host resource flags.
    pub fn flags(&self) -> u32 {
        self.flags
    }

    /// A depth copy's colour twin, or its stencil plane's.
    pub fn twin(&self) -> Option<&Arc<PcTexture>> {
        self.twin.as_ref()
    }

    /// The twin of a depth copy's depth plane, for a format with a
    /// stencil plane.
    pub fn plane(&self) -> Option<&Arc<PcTexture>> {
        self.plane.as_ref()
    }

    /// The buffer a depth copy's stencil plane and twin are copied
    /// through.
    pub fn through(&self) -> Option<&Buffer> {
        self.through.as_ref()
    }

    /// A twin's depth copy, while it lives.
    pub fn depth_of(&self) -> Option<Arc<PcTexture>> {
        self.of.get().and_then(Weak::upgrade)
    }

    /// A depth copy's sides behind the other after the lists submitted so
    /// far.
    pub fn behind(&self) -> u32 {
        self.behind.load(Ordering::Acquire)
    }

    /// Puts `bits` in as a depth copy's sides behind the other, as a list
    /// submitted leaves them.
    pub fn set_behind(&self, bits: u32) {
        self.behind.store(bits, Ordering::Release);
    }

    /// When it was last asked for, in the sweep's milliseconds.
    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Relaxed)
    }

    /// The bytes the card gave it.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Notes it asked for now, as of `now` milliseconds and frame `frame`,
    /// each stored only when it changed, so the lists that ask for it in
    /// the same millisecond only read it.
    pub fn touch(&self, now: u64, frame: u64) {
        if self.used.load(Ordering::Relaxed) != now {
            self.used.store(now, Ordering::Relaxed);
        }
        if self.used_frame.load(Ordering::Relaxed) != frame {
            self.used_frame.store(frame, Ordering::Relaxed);
        }
    }

    /// The state it can take for `state`: the PC's texture bits only,
    /// less what its flags forbid, as [`initial_state`] keeps them.
    pub fn legal(&self, state: u32) -> u32 {
        initial_state(state, self.flags)
    }

    /// Uploads recorded into it so far.
    pub fn uploads(&self) -> u32 {
        self.uploads.load(Ordering::Relaxed)
    }

    /// The host submission that ran its first upload, by the value the card
    /// finished at; 0 before it ran.
    pub fn uploaded_in(&self) -> u64 {
        self.uploaded_in.load(Ordering::Acquire)
    }

    /// Notes its first upload run by the submission the card finished at
    /// `value`; later uploads leave the note as it is.
    pub fn note_uploaded(&self, value: u64) {
        let _ =
            self.uploaded_in
                .compare_exchange(0, value.max(1), Ordering::AcqRel, Ordering::Acquire);
    }

    /// Notes its first upload asked in frame `frame`, once: slots other
    /// lists may read wait for it from then on, for [`ASKED_FRAMES`] frames
    /// at most.
    pub fn note_asked(&self, frame: u64) {
        let _ = self.asked.compare_exchange(
            0,
            frame.saturating_add(1),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    /// Whether its first upload was asked within the [`ASKED_FRAMES`]
    /// frames before frame `frame`.
    pub fn asked_within(&self, frame: u64) -> bool {
        let asked = self.asked.load(Ordering::Acquire);
        asked != 0 && frame.saturating_add(1) < asked.saturating_add(ASKED_FRAMES)
    }

    /// Whether it was made in place of a copy with fewer levels and its
    /// slots wait to be made again.
    pub fn is_grown(&self) -> bool {
        self.grown.load(Ordering::Acquire)
    }

    /// Notes the slots of the copy it replaced made again.
    pub fn settle(&self) {
        self.grown.store(false, Ordering::Release);
    }

    /// Whether an upload of the title's bytes into it was sent, so lists
    /// sent after read them.
    pub fn filled(&self) -> bool {
        self.taken.load(Ordering::Acquire) != 0
    }

    /// The write log's stamp its last upload read title memory under; 0
    /// before the first.
    pub fn taken_stamp(&self) -> u64 {
        self.taken.load(Ordering::Acquire)
    }

    /// Whether it was made within the last second.
    pub fn fresh(&self) -> bool {
        self.made.elapsed() < FRESH
    }

    /// Whether it was taken out of its texture's slot, as
    /// `PcTexture::take_out` notes.
    pub fn is_taken_out(&self) -> bool {
        self.taken_out.load(Ordering::Acquire)
    }

    /// Notes it taken out of its texture's slot: a copy made in its place
    /// for other levels, taken out unfilled for coarser levels, or let go.
    pub(crate) fn take_out(&self) {
        self.taken_out.store(true, Ordering::Release);
    }

    /// The level the next copy of its texture starts at, a read having
    /// found the memory of only the levels from there on all there before
    /// any upload filled it.
    pub fn coarser(&self) -> Option<u32> {
        match self.coarser.load(Ordering::Acquire) {
            0 => None,
            level => Some(level),
        }
    }

    /// Whether it lies in the PC's memory.
    pub fn in_pc(&self) -> bool {
        self.in_pc
    }

    /// Whether it holds a token's levels, which no title memory stands
    /// behind.
    pub fn card_held(&self) -> bool {
        self.card_held
    }

    /// Where it lies in the card's blocks; none for one made apart or in
    /// the PC's memory.
    pub fn spot(&self) -> Option<super::pool::Spot> {
        self.spot
    }
}

/// Whether copies may be made in the PC's memory while the card is full:
/// `RAVANA_TEXTURES_IN_PC`, on unless 0.
static TEXTURES_IN_PC: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_TEXTURES_IN_PC",
    ravana_core::switches::Rule::OnUnlessZero,
);

thread_local! {
    /// Whether copies this thread makes go to the PC's memory.
    static PC_MODE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };

    /// Whether copies this thread makes and asks hold exactly the levels
    /// their views ask, for a bake.
    static EXACT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };

    /// Whether a copy this thread makes that the pool's blocks could take
    /// is made only there, none apart when they do not.
    static POOL_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };

    /// Whether a texture this thread makes is cut only from the free space
    /// of the card's blocks there are, none made for it and none apart.
    static HOLES_ONLY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runs `work` with every texture this thread makes cut only from the free
/// space of the card's blocks that stay, no block made for it and none
/// made apart, as a texture moved out of a block leaving the card takes
/// room the others have; its answer.
pub fn in_holes<T>(work: impl FnOnce() -> T) -> T {
    let before = HOLES_ONLY.replace(true);
    let answer = work();
    HOLES_ONLY.set(before);
    answer
}

/// Whether the copy this thread makes now is made only in the pool's free
/// space or a block under the card's line, to be made small instead where
/// neither takes it; else a texture the pool cannot place in free space has
/// a block made for it all the same, as a texture the title shows.
pub fn pool_only() -> bool {
    POOL_ONLY.with(std::cell::Cell::get)
}

/// Runs `work` with the copies this thread makes and asks holding exactly
/// the levels their views ask, neither coarse for want of room nor for
/// memory not there yet, and their uploads staging what a read finds, as a
/// bake reads its sources once for the run and keeps what it made of them;
/// its answer.
pub fn exact_levels<T>(work: impl FnOnce() -> T) -> T {
    let before = EXACT.with(|mode| mode.replace(true));
    let answer = work();
    EXACT.with(|mode| mode.set(before));
    answer
}

/// Whether this thread makes and asks copies for a bake, inside
/// [`exact_levels`].
pub fn baking() -> bool {
    exact()
}

/// Whether this thread makes and asks copies for a bake.
fn exact() -> bool {
    EXACT.with(std::cell::Cell::get)
}

/// Copies made in the PC's memory that may still be alive, with their
/// title textures, for the way back to the card.
static IN_PC: Mutex<Vec<(usize, Weak<PcTexture>)>> = Mutex::new(Vec::new());

/// Copies made in the PC's memory so far.
static MADE_IN_PC: AtomicU64 = AtomicU64::new(0);

/// Runs `work` with the copies this thread makes going to the PC's memory
/// when they may, spec 07 3.4 step 9's scoped mode; its answer.
pub fn in_pc_mode<T>(work: impl FnOnce() -> T) -> T {
    let before = PC_MODE.with(|mode| mode.replace(true));
    let answer = work();
    PC_MODE.with(|mode| mode.set(before));
    answer
}

/// Whether a copy of a texture of `description` with clear value `clear`
/// may lie in the PC's memory, spec 07 3.4 step 9: one with no target,
/// depth, unordered access or denial of shaders, and no clear value.
pub fn pc_fit(description: &ResourceDescription, clear: [u32; 5]) -> bool {
    host_flags(description.flags) == 0 && clear[0] == 0
}

/// Where a new copy of a texture of `description` with clear value
/// `clear` goes, whether to the PC's memory, as the reference's copies go
/// whatever the room: a game-filled one, with textures in the PC's memory
/// allowed, there while this thread asks for that, which only the texture
/// pass does once the card has no room and the PC has; any other to the
/// card, counted as made past the card's line when it has no room, so a
/// draw never waits for its textures.
fn place(description: &ResourceDescription, clear: [u32; 5]) -> bool {
    if pc_fit(description, clear) && TEXTURES_IN_PC.on() && PC_MODE.with(std::cell::Cell::get) {
        return true;
    }
    if !super::room::has_room() {
        OVER_LINE.fetch_add(1, Ordering::Relaxed);
    }
    false
}

/// The card-level textures made for tokens, cut from the pool's blocks or
/// made apart, for the totals and the ledger.
static CARD_LEVELS: Mutex<Levels<PcTexture>> = Mutex::new(Levels::new());

/// Held by a walk of [`CARD_LEVELS`] that takes the list out of its lock,
/// and by a look at the list whole, so each finds it whole.
static LEVELS_WALK: Mutex<()> = Mutex::new(());

/// How many listed textures each one listed looks at, those gone
/// forgotten, so the list stays near the textures alive whether or not
/// anything walks it.
const LOOKED_A_NOTE: usize = 8;

/// Textures listed by weak references, those gone among them until a look
/// finds them, and where the next look starts.
#[derive(Debug)]
struct Levels<T> {
    /// The textures listed.
    listed: Vec<Weak<T>>,
    /// The place the next look starts at.
    next: usize,
}

impl<T> Levels<T> {
    /// None listed.
    const fn new() -> Self {
        Self {
            listed: Vec::new(),
            next: 0,
        }
    }

    /// Lists `made`, then looks at the next [`LOOKED_A_NOTE`] listed from
    /// where the last look ended, round the list, forgetting those gone.
    fn note(&mut self, made: &Arc<T>) {
        self.listed.push(Arc::downgrade(made));
        for _ in 0..LOOKED_A_NOTE {
            if self.next >= self.listed.len() {
                self.next = 0;
            }
            match self.listed.get(self.next) {
                Some(listed) if listed.strong_count() == 0 => {
                    self.listed.swap_remove(self.next);
                }
                Some(_) => self.next += 1,
                None => return,
            }
        }
    }

    /// The textures listed, those gone among them.
    fn listed(&self) -> &[Weak<T>] {
        &self.listed
    }
}

/// Notes `copy` of the title texture at `resource` as made in the PC's
/// memory, for the way back to the card; told at the first and every
/// 500th.
fn record_pc_copy(resource: usize, copy: &Arc<PcTexture>) {
    IN_PC
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((resource, Arc::downgrade(copy)));
    let made = MADE_IN_PC.fetch_add(1, Ordering::Relaxed) + 1;
    if made == 1 || made.is_multiple_of(500) {
        tracing::info!(target: "d3d12", made, "copies of the title's textures made in the PC's memory while the card is full");
    }
}

/// Lets go of copies in the PC's memory so their next use makes them on
/// the card, spec 07 3.14 step 7, up to `room` bytes: each idle since
/// `before` milliseconds and frame `frame`, held by its texture alone and
/// nothing the card wrote in it; the rest stay listed, copies gone and
/// textures let go are forgotten. The copies let go and their bytes.
pub fn back_to_card(before: u64, frame: u64, room: u64) -> (u64, u64) {
    let listed = std::mem::take(&mut *IN_PC.lock().unwrap_or_else(PoisonError::into_inner));
    let mut kept = Vec::new();
    let mut gone = (0, 0);
    for (resource, weak) in listed {
        let Some(copy) = weak.upgrade() else {
            continue;
        };
        let idle = copy.used() <= before
            && copy.used_frame.load(Ordering::Relaxed) <= frame
            && !copy.is_written();
        if gone.1 >= room || !idle {
            kept.push((resource, weak));
            continue;
        }
        let bytes = copy.bytes();
        if unsafe { let_go(resource, copy) } {
            gone.0 += 1;
            gone.1 += bytes;
        } else {
            kept.push((resource, weak));
        }
    }
    IN_PC
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(kept);
    gone
}

/// A copy and its twin, shared with the lists that use them.
pub type Copies = (Arc<PcTexture>, Option<Arc<PcTexture>>);

/// A title texture's PC side.
#[derive(Debug)]
pub struct PcSide {
    /// The copy and its twin once made; the outermost lock when making one.
    slot: Mutex<Option<Copies>>,
    /// Lookups that found or made a copy.
    used: AtomicU64,
    /// The host refused to make the copy: it is never tried again.
    refused: AtomicBool,
    /// The lowest first level a view asked for while there was no copy,
    /// or since a copy was taken out to grow; `u32::MAX` for none, as
    /// again once a copy is let go.
    wanted: AtomicU32,
    /// The next copy replaces one with fewer levels.
    grown: AtomicBool,
    /// Whether its copies may hold only some levels, once asked: 0 not
    /// asked yet, 1 no, 2 yes.
    fits: AtomicU8,
    /// The base level last worked out, with the first level it was for:
    /// the first level plus one in the high half, 0 for none.
    last_base: AtomicU64,
    /// The copy taken out of the slot last for one with more levels, kept
    /// for the views that show it until that one is filled.
    replaced: Mutex<Option<Arc<PcTexture>>>,
    /// The frame a view above its copy's first level last looked whether
    /// the slots of the view heaps show the levels below.
    looked_lower: AtomicU64,
    /// The base level no copy starts below while the memory of the finer
    /// levels its views ask is not all there; 0 for none.
    floor: AtomicU32,
    /// The frame a view asking levels below the floor last looked whether
    /// their memory had come.
    looked_floor: AtomicU64,
}

impl Default for PcSide {
    /// No copy, nothing refused, no level asked for.
    fn default() -> Self {
        Self {
            slot: Mutex::new(None),
            used: AtomicU64::new(0),
            refused: AtomicBool::new(false),
            wanted: AtomicU32::new(u32::MAX),
            grown: AtomicBool::new(false),
            fits: AtomicU8::new(0),
            last_base: AtomicU64::new(0),
            replaced: Mutex::new(None),
            looked_lower: AtomicU64::new(0),
            floor: AtomicU32::new(0),
            looked_floor: AtomicU64::new(0),
        }
    }
}

impl PcSide {
    /// Whether copies of the texture of `description` may hold only some
    /// of its levels, asked once.
    fn fits(&self, description: &ResourceDescription) -> bool {
        match self.fits.load(Ordering::Relaxed) {
            1 => false,
            2 => true,
            _ => {
                let fits = super::levels::shape_fits(description);
                self.fits.store(if fits { 2 } else { 1 }, Ordering::Relaxed);
                fits
            }
        }
    }

    /// The base level of the texture of `description` for views from
    /// `first`, worked out again only when the first level differs from
    /// the last asked, as most views of a texture share theirs.
    fn base_for(&self, description: &ResourceDescription, first: u32) -> u32 {
        let tag = u64::from(first) + 1;
        let last = self.last_base.load(Ordering::Relaxed);
        if last >> 32 == tag {
            return u32::try_from(last & u64::from(u32::MAX)).unwrap_or(0);
        }
        let base = super::levels::base_level(description, first);
        self.last_base
            .store(tag << 32 | u64::from(base), Ordering::Relaxed);
        base
    }
}

/// Serials of copies made, in order.
static SERIALS: AtomicU64 = AtomicU64::new(1);

/// Copies made.
static MADE: AtomicU64 = AtomicU64::new(0);

/// Every copy made that may still be alive, with the title texture's
/// address, for the sweep.
static LIVE: Mutex<Vec<(usize, Weak<PcTexture>)>> = Mutex::new(Vec::new());

/// Copies made on the card while it had no room, so far.
static OVER_LINE: AtomicU64 = AtomicU64::new(0);

/// How many live copies there are and their bytes, on the card and in the
/// PC's memory, and how many were made on the card past its line so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Totals {
    /// Copies on the card and their bytes.
    pub card: (u64, u64),
    /// Copies in the PC's memory and their bytes.
    pub pc: (u64, u64),
    /// Copies made on the card while it had no room, so far.
    pub over_line: u64,
    /// The bytes of copies of game-filled textures on the card.
    pub filled: u64,
    /// The bytes on the card of copies the card writes, render targets,
    /// depth and unordered textures, with their colour twins.
    pub written: u64,
    /// Copies on the card made apart from the pool's blocks, and their
    /// bytes.
    pub apart: (u64, u64),
    /// The card-level textures made for tokens on the card, and their
    /// bytes.
    pub card_levels: (u64, u64),
    /// Of those, the ones made apart from the pool's blocks, and their
    /// bytes.
    pub card_levels_apart: (u64, u64),
}

/// The live copies' totals with the card-level textures', the copies and
/// textures that went forgotten on the way: the copies as [`live_totals`]
/// reads them, the card-level textures walked out of their list's lock, so
/// a texture made meanwhile waits for no walk.
pub fn totals() -> Totals {
    let (card_levels, card_levels_apart) = level_totals();
    Totals {
        card_levels,
        card_levels_apart,
        ..live_totals()
    }
}

/// The live copies' totals, the card-level textures left out, as the
/// room's sweep reads them: every figure but those textures', asking no
/// Direct3D call, the copies that went forgotten on the way.
pub fn live_totals() -> Totals {
    let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    live.retain(|(_, copy)| copy.strong_count() > 0);
    let mut totals = Totals {
        over_line: OVER_LINE.load(Ordering::Relaxed),
        ..Totals::default()
    };
    for copy in live.iter().filter_map(|(_, copy)| copy.upgrade()) {
        let side = if copy.in_pc {
            &mut totals.pc
        } else {
            &mut totals.card
        };
        side.0 += 1;
        side.1 += copy.bytes;
        if copy.in_pc {
            continue;
        }
        if copy.memory != Memory::Pooled {
            totals.apart.0 += 1;
            totals.apart.1 += copy.bytes;
        }
        if copy.flags & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED) == 0 {
            totals.filled += copy.bytes;
        } else {
            totals.written += copy.bytes;
        }
        totals.written += copy
            .twin
            .iter()
            .chain(&copy.plane)
            .map(|twin| twin.bytes)
            .sum::<u64>();
    }
    totals
}

/// The card-level textures on the card and their bytes, then those of
/// them made apart from the pool's blocks and their bytes: the list taken
/// out of its lock for the walk and put back after it, those gone
/// forgotten, ahead of those made meanwhile.
fn level_totals() -> ((u64, u64), (u64, u64)) {
    let _walk = LEVELS_WALK.lock().unwrap_or_else(PoisonError::into_inner);
    let mut walked = std::mem::take(
        &mut CARD_LEVELS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .listed,
    );
    let mut levels = (0, 0);
    let mut apart = (0, 0);
    walked.retain(|listed| {
        let Some(copy) = listed.upgrade() else {
            return false;
        };
        if !copy.in_pc {
            levels.0 += 1;
            levels.1 += copy.bytes;
            if copy.memory != Memory::Pooled {
                apart.0 += 1;
                apart.1 += copy.bytes;
            }
        }
        true
    });
    let mut list = CARD_LEVELS.lock().unwrap_or_else(PoisonError::into_inner);
    walked.append(&mut list.listed);
    list.listed = walked;
    list.next = 0;
    (levels, apart)
}

/// What holds a texture's memory, for the ledger of allocations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    /// A copy the idle sweep would find idle.
    IdleCopy,
    /// A copy in use, or one the card writes.
    BusyCopy,
    /// Levels only the card holds, a token's.
    CardLevels,
}

/// Every live texture on the card that may hold a piece of the pool's
/// blocks, with what holds it: the copies, idle as the idle sweep finds
/// them when last asked for at or before `before` milliseconds and frame
/// `frame`, then the card-level textures; for the ledger of allocations.
pub fn holders(before: u64, frame: u64) -> Vec<(Arc<PcTexture>, Holder)> {
    let mut found: Vec<(Arc<PcTexture>, Holder)> = idle(before, frame)
        .into_iter()
        .map(|(_, copy)| (copy, Holder::IdleCopy))
        .collect();
    let idle: HashSet<u64> = found.iter().map(|(copy, _)| copy.serial).collect();
    let live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    found.extend(
        live.iter()
            .filter_map(|(_, copy)| copy.upgrade())
            .filter(|copy| !copy.in_pc && !idle.contains(&copy.serial))
            .map(|copy| (copy, Holder::BusyCopy)),
    );
    drop(live);
    let _walk = LEVELS_WALK.lock().unwrap_or_else(PoisonError::into_inner);
    let levels = CARD_LEVELS.lock().unwrap_or_else(PoisonError::into_inner);
    found.extend(
        levels
            .listed()
            .iter()
            .filter_map(Weak::upgrade)
            .filter(|copy| !copy.in_pc)
            .map(|copy| (copy, Holder::CardLevels)),
    );
    found
}

/// The live copies of game-filled textures nothing the card wrote is in,
/// last asked for at or before `before` milliseconds and frame `frame`,
/// with their title textures' addresses; the copies that went are
/// forgotten on the way.
pub fn idle(before: u64, frame: u64) -> Vec<(usize, Arc<PcTexture>)> {
    let mut live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    live.retain(|(_, copy)| copy.strong_count() > 0);
    live.iter()
        .filter_map(|(resource, copy)| Some((*resource, copy.upgrade()?)))
        .filter(|(_, copy)| {
            copy.flags & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED) == 0
                && !copy.is_written()
                && copy.used() <= before
                && copy.used_frame.load(Ordering::Relaxed) <= frame
        })
        .collect()
}

/// The milliseconds and frames a copy lying in a block leaving the card
/// stands unasked before it is let go, as the pool's give-back counts a
/// copy idle.
const LEAVE_IDLE: (u64, u64) = (2_000, 60);

/// The bytes of copies a sweep takes out of blocks leaving the card at
/// most while slots or views still hold them: the slots made again make
/// each texture a copy at once, from title memory, so a sweep moves no
/// more than a frame's uploads; a copy nothing else holds goes as before.
const LEAVE_MOST: u64 = 16 << 20;

/// Whether copies in blocks leaving the card are taken out while slots or
/// views still hold them, those slots and views made again:
/// `RAVANA_LEAVE_HELD`, on unless 0, which lets go only copies nothing else
/// holds, as before.
static LEAVE_HELD: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_LEAVE_HELD",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// Takes the copies of game-filled textures lying in the card's blocks
/// leaving, `spots`, unasked two seconds and 60 frames at `now` and frame
/// `frame`, out of their textures' slots, as `leave_as` takes them,
/// those still held too while `RAVANA_LEAVE_HELD` is on. The copies taken
/// out and their bytes.
pub fn leave(host: &Host, spots: &[super::pool::Spot], now: u64, frame: u64) -> (u64, u64) {
    leave_as(host, spots, (now, frame), LEAVE_HELD.on())
}

/// Takes the copies of game-filled textures lying in the card's blocks
/// leaving, `spots`, unasked two seconds and 60 frames at `now` and frame
/// `frame`, out of their textures' slots: when `held_too`, whatever else
/// still holds them, those still held 16 MiB a sweep at most, else only
/// those nothing else holds. Each texture makes a copy of its own at its
/// next use, in a block that stays. The PC slots on `host` whose views
/// show a held copy taken out are made again from their records, and the
/// kept and staged views holding one end, so the copy goes once the lists
/// still reading it are done and its piece of the block with it; a copy
/// nothing else holds is dropped on the releasing thread. The copies taken
/// out and their bytes.
pub(crate) fn leave_as(
    host: &Host,
    spots: &[super::pool::Spot],
    (now, frame): (u64, u64),
    held_too: bool,
) -> (u64, u64) {
    if spots.is_empty() {
        return (0, 0);
    }
    let idle = idle(
        now.saturating_sub(LEAVE_IDLE.0),
        frame.saturating_sub(LEAVE_IDLE.1),
    );
    let mut gone = (0, 0);
    let mut out = HashSet::new();
    let mut remade = 0;
    for (resource, copy) in idle {
        if !copy.spot.is_some_and(|spot| spots.contains(&spot)) {
            continue;
        }
        let bytes = copy.bytes;
        if !held_too {
            if unsafe { let_go(resource, copy) } {
                gone.0 += 1;
                gone.1 += bytes;
            }
            continue;
        }
        let held = Arc::strong_count(&copy) > 2;
        if held && remade >= LEAVE_MOST {
            continue;
        }
        if unsafe { take_out_of(resource, &copy) } || copy.is_taken_out() {
            gone.0 += 1;
            gone.1 += bytes;
            if held {
                remade += bytes;
                out.insert(Arc::as_ptr(&copy).addr());
            }
        }
    }
    if !out.is_empty() {
        crate::descriptor::pc::remake_holding(host, |copy| out.contains(&Arc::as_ptr(copy).addr()));
    }
    gone
}

/// Takes `copy`, the copy of the title texture at `resource`, out of the
/// texture's slot when the slot still names it, whatever else holds it:
/// the texture's next use makes a copy of its own, the levels its views
/// asked for forgotten with this one, and every view still showing this
/// one finds it taken out. The slot's own hold goes on the releasing
/// thread. Whether it was taken out.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
unsafe fn take_out_of(resource: usize, copy: &Arc<PcTexture>) -> bool {
    if !is_resource(resource) {
        return false;
    }
    let object = std::ptr::with_exposed_provenance::<c_void>(resource);
    let state = unsafe { Object::<Resource>::state(object) };
    let Some(side) = state.pc_side() else {
        return false;
    };
    let mut slot = side.slot.lock().unwrap_or_else(PoisonError::into_inner);
    let named = slot
        .as_ref()
        .is_some_and(|(held, _)| Arc::ptr_eq(held, copy));
    if !named {
        return false;
    }
    let taken = slot.take();
    side.wanted.store(u32::MAX, Ordering::Release);
    drop(slot);
    copy.take_out();
    super::release::elsewhere(taken);
    true
}

/// Lets go of `copy`, the copy of the title texture at `resource`, when
/// the texture still names it and holds it alone besides the caller: no
/// list, slot or upload holds it, and it is dropped on the releasing
/// thread; the levels its views asked for are forgotten with it, as the
/// reference's are, so the next copy starts from the views of its own
/// time, the texture's memory holding another texture by then as often as
/// not. Whether it went.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn let_go(resource: usize, copy: Arc<PcTexture>) -> bool {
    if !is_resource(resource) {
        return false;
    }
    let object = std::ptr::with_exposed_provenance::<c_void>(resource);
    let state = unsafe { Object::<Resource>::state(object) };
    let Some(side) = state.pc_side() else {
        return false;
    };
    let mut slot = side.slot.lock().unwrap_or_else(PoisonError::into_inner);
    let named = slot
        .as_ref()
        .is_some_and(|(held, _)| Arc::ptr_eq(held, &copy));
    if !named || Arc::strong_count(&copy) != 2 {
        return false;
    }
    let taken = slot.take();
    side.wanted.store(u32::MAX, Ordering::Release);
    drop(slot);
    copy.take_out();
    super::release::elsewhere((taken, copy));
    true
}

/// Names `texture`, the copy of the title texture `state` from level
/// `base`, in the PC's memory when `in_pc`, for the removal records.
fn name_copy(texture: &ID3D12Resource, state: &Resource, base: u32, in_pc: bool) {
    crate::removal::name(texture, || {
        let shape = state.description();
        let memory = if in_pc { "the PC's" } else { "the card's" };
        format!(
            "copy of the title texture at {:#x}, {}x{}x{} in format {} from level {base}, in {memory} memory",
            state.address(),
            shape.width,
            shape.height,
            shape.depth_or_array,
            shape.format
        )
    });
}

/// The copy and twin of the title texture at `resource`, made now when
/// `ask` is [`Ask::Make`] and there is none and the host has not refused
/// it before; none for a buffer, an address that is no resource of
/// Ravana's, a refused texture, or no host. A copy no upload filled whose
/// read found the memory of only coarser levels all there is taken out
/// first, so the copy made in its place holds those.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn copy_of(resource: usize, ask: Ask) -> Option<Copies> {
    if !is_resource(resource) {
        return None;
    }
    let object = std::ptr::with_exposed_provenance::<c_void>(resource);
    let state = unsafe { Object::<Resource>::state(object) };
    let side = state.pc_side()?;
    let mut slot = side.slot.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(gone) = coarsened(&mut slot, side) {
        super::release::elsewhere(gone);
    }
    if slot.is_none() {
        if ask == Ask::Peek || side.refused.load(Ordering::Acquire) {
            return None;
        }
        let host = crate::host::host()?;
        let (base, coarse, floored) = held_base(state, side);
        let Some((
            Made {
                texture,
                format,
                initial,
                bytes,
                in_pc,
                spot,
                shared,
                cast_to,
            },
            base,
            coarse,
        )) = make_copy(host, state, (base, coarse))
        else {
            side.refused.store(true, Ordering::Release);
            return None;
        };
        let start = start_of(state, base, shared);
        name_copy(&texture, state, base, in_pc);
        let whole = layout(state.description()).map_or(bytes, |texture| texture.size);
        super::levels::count(base, bytes, whole);
        let (twin, plane, through) = twins_of(host, state.description(), &texture);
        let copy = PcTexture {
            memory: Memory::of(&texture, shared),
            texture,
            state: AtomicU32::new(initial),
            base,
            in_pc,
            serial: SERIALS.fetch_add(1, Ordering::Relaxed),
            format,
            taken: AtomicU64::new(0),
            digest: AtomicU64::new(0),
            unwatched: Mutex::new(Unwatched::new()),
            hot_until: AtomicU64::new(0),
            partly_at: AtomicU64::new(0),
            written: AtomicBool::new(false),
            uploads: AtomicU32::new(0),
            uploaded_in: AtomicU64::new(0),
            asked: AtomicU64::new(0),
            there: AtomicBool::new(false),
            flags: host_flags(state.description().flags),
            used: AtomicU64::new(0),
            used_frame: AtomicU64::new(0),
            bytes,
            twin,
            plane,
            through,
            title: (state.address(), whole),
            named: AtomicBool::new(false),
            of: OnceLock::new(),
            behind: AtomicU32::new(0),
            grown: AtomicBool::new(side.grown.swap(false, Ordering::AcqRel)),
            coarser: AtomicU32::new(0),
            blanked: AtomicBool::new(false),
            stuck_told: AtomicBool::new(false),
            coarse_for_room: coarse,
            made: Instant::now(),
            card_held: false,
            moves: moves_of(start, state.description(), format, shared),
            taken_out: AtomicBool::new(false),
            spot,
            cast_to,
            read_back: AtomicBool::new(false),
        };
        count_made();
        let copy = Arc::new(copy);
        if shared {
            super::shared::note_copy(state.address(), &copy);
        }
        for twin in copy.twin.iter().chain(&copy.plane) {
            let _ = twin.of.set(Arc::downgrade(&copy));
        }
        note_made(resource, &copy, (coarse, floored));
        *slot = Some((copy, None));
        crate::descriptor::waits::made(resource);
    }
    side.used.fetch_add(1, Ordering::Relaxed);
    if let Some((copy, _)) = slot.as_ref() {
        copy.touch(super::room::now_ms(), crate::queue::presents());
    }
    slot.clone()
}

/// Counts a copy made by [`copy_of`], the count said at each power of two.
fn count_made() {
    let made = MADE.fetch_add(1, Ordering::Relaxed) + 1;
    if made.is_power_of_two() {
        tracing::info!(target: "d3d12", made, "PC copies of the title's textures made");
    }
}

/// The host texture of a copy of the texture `state` from level `base`,
/// made coarse for room when `coarse`: placed in the alias pool's shared
/// heaps where [`shared_copy`] places it, else as [`make_texture`] makes
/// it, with the level it starts at and whether it starts coarse for room.
/// With `RAVANA_POOL_BUDGET=1` a copy for the card's memory that the pool's
/// blocks cannot take, none having a free piece for it and no other block
/// fitting under the card's line, is made from the levels that fit 256 KiB
/// instead, as [`super::levels::small_base`] says, in the blocks' free space
/// if any or else in a block made for it all the same, counted, and noted
/// coarse for room, so it grows once the card has room for another block.
fn make_copy(
    host: &Host,
    state: &Resource,
    (base, coarse): (u32, bool),
) -> Option<(Made, u32, bool)> {
    if let Some(made) = shared_copy(host, state, base) {
        return Some((made, base, coarse));
    }
    let description = state.description();
    let make = |base: u32| {
        make_texture(
            host,
            &super::levels::cut(description, base),
            start_of(state, base, false),
            state.clear_value(),
        )
    };
    if !super::pool::budget() || PC_MODE.with(std::cell::Cell::get) {
        return make(base).map(|made| (made, base, coarse));
    }
    let before = POOL_ONLY.replace(true);
    let pooled = make(base);
    POOL_ONLY.set(before);
    if let Some(made) = pooled {
        return Some((made, base, coarse));
    }
    let small = super::levels::small_base(description, base);
    super::pool::note_made_small();
    make(small).map(|made| (made, small, coarse || small > base))
}

/// The host texture of a copy of the title texture `state` from level
/// `base` placed in the alias pool's shared heaps (`super::shared`): a whole
/// copy of a texture the card writes whose member has a place there, in
/// the layout its creation layout comes to, as the title's barriers then
/// move it at either barrier level; none otherwise, or where the host
/// refuses it, the copy then made as any other.
fn shared_copy(host: &Host, state: &Resource, base: u32) -> Option<Made> {
    let description = state.description();
    if base != 0 || description.flags & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED) == 0 {
        return None;
    }
    let (shape, format) = texture_shape(host, description);
    let (heap, offset) = super::shared::texture(host, state.address(), &shape)?;
    let Start::Laid(layout) = start_of(state, base, true) else {
        return None;
    };
    let clear = host_clear(host, description, state.clear_value());
    let device = host.device();
    let bytes =
        unsafe { device.GetResourceAllocationInfo(0, std::slice::from_ref(&shape)) }.SizeInBytes;
    let flags = host_flags(description.flags);
    let mut cast = super::casts::cast_for(host, format, flags, description.samples);
    let mut made = placed_laid(
        device,
        (&heap, offset),
        &shape,
        (layout, cast),
        clear.as_ref(),
    );
    if cast != 0 && made.is_err() {
        super::casts::count(super::casts::Counted::Refused);
        cast = 0;
        made = placed_laid(device, (&heap, offset), &shape, (layout, 0), clear.as_ref());
    } else if cast != 0 {
        super::casts::count(super::casts::Counted::Made);
    }
    let Some(texture) = made
        .ok()
        .filter(|texture| super::shared::hold(texture, &heap))
    else {
        crate::failure::if_lost(|| {
            format!(
                "placing a host texture of {}x{} in format {format} in the alias pool's heap",
                description.width, description.height
            )
        });
        super::shared::refused();
        return None;
    };
    Some(Made {
        texture,
        format,
        initial: COMMON,
        bytes,
        in_pc: false,
        spot: None,
        shared: true,
        cast_to: cast,
    })
}

/// Takes out of `slot` a copy no upload filled whose read found the memory
/// of only coarser levels all there, so the next copy of the texture with
/// `side` starts at the first of them: the texture's floor raised there,
/// and the next copy taken as grown when this one was, so its views keep
/// showing the copy that one replaced until the next is filled. The copy
/// taken out; none otherwise.
fn coarsened(slot: &mut Option<Copies>, side: &PcSide) -> Option<Copies> {
    let (level, grown) = {
        let (copy, _) = slot.as_ref()?;
        if copy.filled() || copy.is_written() {
            return None;
        }
        (copy.coarser()?, copy.is_grown())
    };
    side.floor.fetch_max(level, Ordering::AcqRel);
    if grown {
        side.grown.store(true, Ordering::Release);
    }
    COARSENED.fetch_add(1, Ordering::Relaxed);
    let taken = slot.take();
    if let Some((copy, _)) = taken.as_ref() {
        copy.take_out();
    }
    taken
}

/// Copies taken out unfilled for coarser ones since the start.
static COARSENED: AtomicU64 = AtomicU64::new(0);

/// The copies taken out unfilled since the start, their reads having found
/// the memory of only coarser levels all there.
pub fn coarsened_count() -> u64 {
    COARSENED.load(Ordering::Relaxed)
}

/// Notes the new `copy` of the title texture at `resource` where its kind
/// asks: a grown one for the slots of the copy it replaced, a `coarse` one
/// to grow once the card has room, a `floored` one to grow as the memory of
/// its finer levels comes, one in the PC's memory for the way back to the
/// card, and every one among the live copies for the sweep.
fn note_made(resource: usize, copy: &Arc<PcTexture>, (coarse, floored): (bool, bool)) {
    if copy.is_grown() {
        super::levels::grown(resource, copy);
    }
    if coarse {
        super::levels::note_coarse(resource, copy);
    }
    if floored {
        super::levels::note_floored(resource, copy);
    }
    if copy.in_pc {
        record_pc_copy(resource, copy);
    }
    LIVE.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((resource, Arc::downgrade(copy)));
}

/// The level a new copy of the texture `state` describes starts at, spec
/// 07 3.4 step 4: with held levels on, for a placed texture that is no
/// alias of a texture the card writes, the base level for the lowest first
/// level its views asked for or the view heaps' placed views of its memory
/// show, so a copy made before any of its views is made starts there too;
/// else 0. Such a copy starts no finer than the texture's floor, nor than
/// the first level whose memory, with that of every level after it, the
/// game has mapped, so it shows the coarser levels that are there rather
/// than black or other textures' bytes while the finer ones stream in,
/// unless `RAVANA_PARTIAL_UPLOADS` is set. While the card has no room, a
/// copy this thread does not make for the PC's memory starts coarser
/// still, at the first level of 1024 texels a side or fewer, blurred until
/// it grows once the card has room, rather than taking room the card lacks
/// or memory the PC lacks; with `RAVANA_SHOWN_ALWAYS=1` at the first level
/// whose levels fit 256 KiB of the console's layout, as
/// [`super::levels::small_base`] says, as such a copy is made for every
/// texture shown then. A copy made for a bake starts at the views'
/// base whatever the room, and with `RAVANA_BAKE_COARSER=1` at the first
/// level from there whose memory is all there, as [`bake_coarser`] says.
/// With whether it starts coarse for room, and whether for memory not
/// there.
fn held_base(state: &Resource, side: &PcSide) -> (u32, bool, bool) {
    let (base, start) = base_and_start(state, side);
    super::levels::note_start(start);
    if !start.may_hold() {
        return (base, false, false);
    }
    if exact() {
        if !bake_coarser() || partial_uploads() {
            return (base, false, false);
        }
        let there = whole_base(state, base);
        if there > base {
            side.floor.fetch_max(there, Ordering::AcqRel);
        }
        return (there, false, there > base);
    }
    let there = if partial_uploads() {
        base
    } else {
        whole_base(state, base.max(side.floor.load(Ordering::Acquire)))
    };
    if there > base {
        side.floor.fetch_max(there, Ordering::AcqRel);
    }
    if !PC_MODE.with(std::cell::Cell::get) && !super::room::has_room() {
        let coarse = if super::room::shown_always() {
            super::levels::small_base(state.description(), there)
        } else {
            super::levels::coarse_base(state.description(), there)
        };
        return (coarse, coarse > there, there > base);
    }
    (there, false, there > base)
}

/// Whether a bake whose source's finer levels' memory is not all there
/// reads the finest levels whose memory is, from a copy filled already or
/// one made from there, rather than the levels its view asks staged with
/// zeros where their memory is missing, which the bake would keep for the
/// run: `RAVANA_BAKE_COARSER`, only when set to 1.
static BAKE_COARSER: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_BAKE_COARSER",
    ravana_core::switches::Rule::OnlyIfOne,
);

/// Whether the tests have bakes read coarser levels whatever the switch
/// says.
#[cfg(test)]
pub(crate) static COARSER_TESTED: AtomicBool = AtomicBool::new(false);

/// Whether a bake reads the finest levels of a source whose memory is all
/// there, as `RAVANA_BAKE_COARSER` says or a test has it.
pub fn bake_coarser() -> bool {
    #[cfg(test)]
    if COARSER_TESTED.load(Ordering::Relaxed) {
        return true;
    }
    BAKE_COARSER.on()
}

/// Whether the memory of the levels from `base` on of the texture `state`
/// describes is all there.
fn levels_there(state: &Resource, base: u32) -> bool {
    let (Some(texture), Ok(address)) = (
        layout(state.description()),
        usize::try_from(state.address()),
    ) else {
        return false;
    };
    usize::try_from(held_bytes(&texture, base))
        .is_ok_and(|bytes| crate::memory::copy::whole_there(address, bytes))
}

/// The first base level from `base` on, as [`super::levels::base_level`]
/// holds it, of a copy of the texture `state` describes whose memory the
/// game has mapped whole; the coarsest when no level's is, so the copy is
/// small and fills as soon as its smallest levels' memory comes.
fn whole_base(state: &Resource, base: u32) -> u32 {
    let description = state.description();
    let (Some(texture), Ok(address)) = (layout(description), usize::try_from(state.address()))
    else {
        return base;
    };
    super::levels::first_there(description, &texture, base, |bytes| {
        usize::try_from(bytes).is_ok_and(|bytes| crate::memory::copy::whole_there(address, bytes))
    })
    .unwrap_or_else(|| super::levels::coarsest(description).max(base))
}

/// The title memory the copy of the live title texture at `resource`
/// holds, its start and bytes, from its base level on; none without a copy
/// or a console layout.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn held_span(resource: usize) -> Option<(usize, usize)> {
    let (copy, _) = unsafe { copy_of(resource, Ask::Peek) }?;
    let description = unsafe { description_at(resource) }?;
    let texture = layout(&description)?;
    let size = usize::try_from(held_bytes(&texture, copy.base())).ok()?;
    let object = std::ptr::with_exposed_provenance::<c_void>(resource);
    let address = usize::try_from(unsafe { Object::<Resource>::state(object) }.address()).ok()?;
    Some((address, size))
}

/// Whether the live title texture at `resource` names `copy` as its copy
/// now, without counting a use of it.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn names(resource: usize, copy: &Arc<PcTexture>) -> bool {
    if !is_resource(resource) {
        return false;
    }
    let object = std::ptr::with_exposed_provenance::<c_void>(resource);
    let state = unsafe { Object::<Resource>::state(object) };
    state.pc_side().is_some_and(|side| {
        side.slot
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|(held, _)| Arc::ptr_eq(held, copy))
    })
}

/// [`held_base`] by the views alone and why the copy starts there, for the
/// census of held levels.
fn base_and_start(state: &Resource, side: &PcSide) -> (u32, super::levels::Start) {
    let (base, start, below) = views_base(state, side);
    if let Some(viewed) = below {
        super::levels::note_wanted_below(state.address(), state.description(), viewed);
    }
    (base, start)
}

/// The base level the views of the texture `state` with `side` ask for,
/// why it starts there, and, where a view asked for level 0 of a texture
/// every slot of the view heaps views from a level above it, that level.
fn views_base(state: &Resource, side: &PcSide) -> (u32, super::levels::Start, Option<u32>) {
    use super::levels::Start;
    if !state.placed() {
        return (0, Start::NotPlaced, None);
    }
    if !super::levels::on() || super::alias::has_writer(state.address()) {
        return (0, Start::Off, None);
    }
    if let Some(unfit) = super::levels::unfit(state.description()) {
        return (0, unfit, None);
    }
    let viewed = crate::draw::heap_pass::first_viewed(state.address()).unwrap_or(u32::MAX);
    let mut wanted = side.wanted.load(Ordering::Acquire);
    let mut below = None;
    match (wanted, viewed) {
        (u32::MAX, u32::MAX) => return (0, Start::Unknown, None),
        (0, _) if viewed != u32::MAX && viewed > 0 => {
            if !BY_VIEWS.on() {
                return (0, Start::Wanted, Some(viewed));
            }
            below = Some(viewed);
            wanted = viewed;
        }
        (0, _) => return (0, Start::Wanted, None),
        (_, 0) => return (0, Start::Viewed, None),
        _ => {}
    }
    match super::levels::base_level(state.description(), wanted.min(viewed)) {
        0 => (0, Start::Rounded, below),
        base => (base, Start::Held, below),
    }
}

/// Lifts the floor of the live title texture at `resource`, whose copy
/// `copy` was made coarse while the memory of the finer levels its views
/// ask was not all there, once some of it is: to the first base from the
/// views' own whose memory the game has mapped whole, or away when that is
/// the views' own. Whether its slots should be made again, so their views
/// take the copy out for a finer one; false while it waits, the copy not
/// filled yet or nothing finer there; none when the texture no longer
/// names the copy or holds no floor, or its views ask nothing finer than
/// the copy holds, which lifts the floor too.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn floor_lifted(resource: usize, copy: &Arc<PcTexture>) -> Option<bool> {
    if !unsafe { names(resource, copy) } {
        return None;
    }
    let object = std::ptr::with_exposed_provenance::<c_void>(resource);
    let state = unsafe { Object::<Resource>::state(object) };
    let side = state.pc_side()?;
    if side.floor.load(Ordering::Acquire) == 0 {
        return None;
    }
    if !copy.filled() {
        return Some(false);
    }
    let (needed, _, _) = views_base(state, side);
    if needed >= copy.base {
        side.floor.store(0, Ordering::Release);
        return None;
    }
    let there = whole_base(state, needed);
    if there >= copy.base {
        return Some(false);
    }
    side.floor
        .store(if there > needed { there } else { 0 }, Ordering::Release);
    Some(true)
}

/// Asks the title texture at `resource` for views from level `first`, spec
/// 07 3.5's wanting a level, with held levels on and for a placed texture
/// whose copies may hold only some levels: with no copy yet the lowest
/// first level asked is kept for its making; a copy starting above the
/// level views from `first` need, or above the texture's floor where that
/// lies above it, the floor lowered as their memory comes, is taken out of
/// the texture's slot, so the next use makes one with the levels asked,
/// and kept beside it for the views that show it until that one is
/// filled, as is one holding levels below every level asked and viewed
/// with levels by views on; a copy made coarse for want of room is kept
/// while the card has none, as the one made in its place would be as
/// coarse, and a bake's views take out any copy coarser than they ask,
/// whatever the floor, unless with `RAVANA_BAKE_COARSER=1` that copy is
/// filled and the memory of the levels they ask is not all there, when the
/// bake reads its coarser levels rather than zeros; but never one the card
/// wrote, as the spec
/// uploads no title memory over the card's writes once a texture has any,
/// and the copy made in its place would be filled from title memory. The
/// copy taken out; none otherwise.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn want_level(resource: usize, first: u32) -> Option<Arc<PcTexture>> {
    if !super::levels::on() || !is_resource(resource) {
        return None;
    }
    let object = std::ptr::with_exposed_provenance::<c_void>(resource);
    let state = unsafe { Object::<Resource>::state(object) };
    let side = state.pc_side()?;
    if !state.placed() || !side.fits(state.description()) {
        return None;
    }
    let first = first.min(super::levels::MOST_FIRST);
    let mut slot = side.slot.lock().unwrap_or_else(PoisonError::into_inner);
    let Some((copy, _)) = slot.as_ref() else {
        side.wanted.fetch_min(first, Ordering::AcqRel);
        return None;
    };
    if copy.is_written() {
        return None;
    }
    let views = side.base_for(state.description(), first);
    if copy.coarse_for_room && copy.base > views && !exact() && !super::room::has_room() {
        return None;
    }
    let needed = if exact() {
        if bake_coarser() && copy.filled() && copy.base > views && !levels_there(state, views) {
            return None;
        }
        views
    } else {
        lifted(state, side, copy, views)
    };
    let first = if copy.base > needed {
        first
    } else {
        shrunk(state, side, copy, needed)?
    };
    let (old, _) = slot.take()?;
    old.take_out();
    side.wanted.store(first, Ordering::Release);
    side.grown.store(true, Ordering::Release);
    *side.replaced.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&old));
    drop(slot);
    Some(old)
}

/// Whether copies follow the levels the slots of the view heaps show:
/// a copy is made from the lowest level they view where a view asked for
/// level 0 of a texture they all view above it, and a copy holding levels
/// below every level asked and viewed for a second is made again from
/// there, as the reference holds exactly the levels its views show:
/// `RAVANA_LEVELS_BY_VIEWS`, on unless 0.
static BY_VIEWS: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_LEVELS_BY_VIEWS",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// The frames between two looks of one texture at whether the slots of
/// the view heaps show the levels below its copy's first.
const LOWER_LOOKS: u64 = 64;

/// The frames between two looks of one texture, by views asking levels
/// below its floor, at whether their memory has come.
const FLOOR_LOOKS: u64 = 2;

/// The base level views of the texture `state` with `side` asking for the
/// levels from base `needed` may have of a copy now, its copy `copy`:
/// `needed`, or the texture's floor where that lies above it, lowered
/// first to the first base from `needed` whose memory the game has mapped
/// whole, looked at once every 2 frames a texture while the copy is
/// filled, the floor going where that is `needed` itself.
fn lifted(state: &Resource, side: &PcSide, copy: &PcTexture, needed: u32) -> u32 {
    let floor = side.floor.load(Ordering::Acquire);
    if needed >= floor {
        return needed;
    }
    let frame = crate::queue::presents();
    let last = side.looked_floor.load(Ordering::Acquire);
    if !copy.filled() || (last != 0 && frame < last + FLOOR_LOOKS) {
        return floor;
    }
    side.looked_floor.store(frame.max(1), Ordering::Release);
    let there = whole_base(state, needed).min(floor);
    if there < floor {
        side.floor
            .store(if there > needed { there } else { 0 }, Ordering::Release);
    }
    there
}

/// The lowest level the copy `copy` of the texture `state` with `side`
/// should hold from when a view asks for levels from base `needed`, above
/// the copy's own: that of the lowest level the slots of the view heaps
/// show, when it too lies above the copy's base, the copy is older than a
/// second and the texture was not looked at in the last 64 frames; none
/// otherwise, or with levels by views off.
fn shrunk(state: &Resource, side: &PcSide, copy: &PcTexture, needed: u32) -> Option<u32> {
    if !BY_VIEWS.on() || copy.base >= needed || copy.fresh() {
        return None;
    }
    let frame = crate::queue::presents();
    let last = side.looked_lower.load(Ordering::Acquire);
    if last != 0 && frame < last + LOWER_LOOKS {
        return None;
    }
    side.looked_lower.store(frame.max(1), Ordering::Release);
    let viewed = crate::draw::heap_pass::first_viewed(state.address())?;
    let lowest = viewed.min(super::levels::MOST_FIRST);
    (side.base_for(state.description(), lowest) > copy.base).then_some(lowest)
}

/// The copy taken out last of the slot of the live title texture at
/// `resource` for one with more levels, while that one waits to be
/// filled.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn replaced_of(resource: usize) -> Option<Arc<PcTexture>> {
    if !is_resource(resource) {
        return None;
    }
    let object = std::ptr::with_exposed_provenance::<c_void>(resource);
    let side = unsafe { Object::<Resource>::state(object) }.pc_side()?;
    side.replaced
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// The copy `grown` replaced, given up now `grown` is filled, when the
/// live title texture at `resource` still names `grown`; none otherwise.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn give_up_replaced(resource: usize, grown: &Arc<PcTexture>) -> Option<Arc<PcTexture>> {
    if !is_resource(resource) {
        return None;
    }
    let object = std::ptr::with_exposed_provenance::<c_void>(resource);
    let side = unsafe { Object::<Resource>::state(object) }.pc_side()?;
    let slot = side.slot.lock().unwrap_or_else(PoisonError::into_inner);
    let named = slot
        .as_ref()
        .is_some_and(|(copy, _)| Arc::ptr_eq(copy, grown));
    drop(slot);
    if !named {
        return None;
    }
    side.replaced
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
}

/// The typeless families of the depth formats with a stencil plane: 32-bit
/// float with 8-bit stencil, and 24-bit depth with 8-bit stencil.
const WITH_STENCIL: [u32; 2] = [19, 44];

/// The 8-bit typeless format a stencil plane's twin takes.
const STENCIL_TWIN: u32 = 60;

/// The format of the colour twin a depth texture of `description` takes,
/// spec 07 3.6: for a single-sampled texture asking both depth and
/// unordered access, its family's typeless format in a 32- or 16-bit
/// depth family without stencil, and the 8-bit typeless format of its
/// stencil plane's twin in a family with one; none for any other texture,
/// or with `RAVANA_DEPTH_TWINS=0`.
pub fn twin_format(description: &ResourceDescription) -> Option<u32> {
    let asked = description.flags & (DEPTH_STENCIL | UNORDERED) == DEPTH_STENCIL | UNORDERED;
    let format = family(pc_format(description.format));
    let twinned = asked && description.samples <= 1 && DEPTH_TWINS.on();
    match format {
        39 | 53 if twinned => Some(format),
        _ if twinned && WITH_STENCIL.contains(&format) => Some(STENCIL_TWIN),
        _ => None,
    }
}

/// The format of the twin of the depth plane of a depth texture of
/// `description` with a stencil plane: 16-bit for the console's 16-bit
/// depth-stencil formats, whose class numbers its lighting writes as
/// steps, a 32-bit float otherwise; none where [`twin_format`] gives no
/// stencil twin.
pub fn plane_format(description: &ResourceDescription) -> Option<u32> {
    (twin_format(description) == Some(STENCIL_TWIN)).then(|| {
        if (118..=120).contains(&description.format) {
            53
        } else {
            39
        }
    })
}

/// The twins of a depth texture of `description` shaders also write,
/// whose copy is `texture`: its colour twin, or for a format with a
/// stencil plane the stencil plane's twin, the depth plane's and the
/// buffer the stencil plane is copied through; each none where the
/// format takes none or the card refuses it, and the stencil plane's twin
/// none without the buffer.
fn twins_of(
    host: &Host,
    description: &ResourceDescription,
    texture: &ID3D12Resource,
) -> (
    Option<Arc<PcTexture>>,
    Option<Arc<PcTexture>>,
    Option<Buffer>,
) {
    let Some(format) = twin_format(description) else {
        return (None, None, None);
    };
    if format != STENCIL_TWIN {
        return (twin_of(host, description, format), None, None);
    }
    let Some(through) = through_of(host, texture) else {
        return (None, None, None);
    };
    let plane = plane_format(description).and_then(|plane| twin_of(host, description, plane));
    (
        twin_of(host, description, STENCIL_TWIN),
        plane,
        Some(through),
    )
}

/// Whether the depth plane of the depth copy `depth` and its twin are
/// copied into each other: a 32-bit float plane, whose texels the twin's
/// 32-bit typeless format holds as they are; no colour format holds a
/// 24-bit plane's, which a pass draws from its twin.
pub fn plane_copies(depth: &PcTexture) -> bool {
    depth.plane.is_some() && family(depth.format) == WITH_STENCIL[0]
}

/// The side an unordered view of `copy` described by `words` (ten words
/// in the PC's layout, its format first) writes: for a depth format with
/// a stencil plane, the stencil plane's twin for a view of that plane, by
/// its plane slice or an 8-bit or stencil format, and the depth plane's
/// twin otherwise; the colour twin of another depth copy; the copy itself
/// without a twin.
pub fn written_side(copy: &Arc<PcTexture>, words: Option<&[u32; 10]>) -> Arc<PcTexture> {
    let Some(plane) = &copy.plane else {
        return copy.twin.as_ref().map_or_else(|| Arc::clone(copy), named);
    };
    let stencil = words.is_some_and(|words| {
        let slice = match words[1] {
            4 => words[3],
            5 => words[5],
            _ => 0,
        };
        slice == 1 || matches!(words[0], 22 | 47 | 60..=64)
    });
    match &copy.twin {
        Some(twin) if stencil => named(twin),
        _ => named(plane),
    }
}

/// `twin`, noted as named by an unordered view to write, for the census of
/// the copies the card writes.
fn named(twin: &Arc<PcTexture>) -> Arc<PcTexture> {
    twin.named.store(true, Ordering::Relaxed);
    Arc::clone(twin)
}

/// A copy of a texture the card writes, for the census of the title's alias
/// pool: the title memory it stands for, its bytes on the card, its twins
/// and their bytes, and of those the ones an unordered view has named and
/// their bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Written {
    /// The title memory it stands for: its address and bytes.
    pub title: (u64, u64),
    /// Its bytes on the card.
    pub bytes: u64,
    /// Its twins and their bytes.
    pub twins: (u64, u64),
    /// The twins an unordered view has named and their bytes.
    pub named: (u64, u64),
}

/// Every live copy on the card of a texture the card renders to, holds
/// depth in or writes, as [`Written`].
pub fn written() -> Vec<Written> {
    let live = LIVE.lock().unwrap_or_else(PoisonError::into_inner);
    live.iter()
        .filter_map(|(_, copy)| copy.upgrade())
        .filter(|copy| !copy.in_pc && copy.flags & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED) != 0)
        .map(|copy| {
            let mut written = Written {
                title: copy.title,
                bytes: copy.bytes,
                ..Written::default()
            };
            for twin in copy.twin.iter().chain(&copy.plane) {
                written.twins.0 += 1;
                written.twins.1 += twin.bytes;
                if twin.named.load(Ordering::Relaxed) {
                    written.named.0 += 1;
                    written.named.1 += twin.bytes;
                }
            }
            written
        })
        .collect()
}

/// The format an unordered view asking `asked` takes of a twin in
/// `format`: the 8-bit unsigned one for a stencil plane's twin asked for
/// a stencil format, the twin's float or normalized one for a depth
/// plane's or colour twin asked for a depth format or none, else `asked`.
pub const fn twin_view_format(format: u32, asked: u32) -> u32 {
    match (asked, format) {
        (0 | 22 | 47, STENCIL_TWIN) => 62,
        (0 | 53 | 55 | 19..=21 | 44..=46, 53) => 56,
        (0 | 39 | 40 | 19..=21 | 44..=46, 39) => 41,
        _ => asked,
    }
}

/// The buffer the stencil plane of the depth-stencil copy `texture` and
/// its twin are copied through: as large as the plane's every level and
/// slice at the host's footprints, with unordered access, in the common
/// state; none when the card refuses it.
fn through_of(host: &Host, texture: &ID3D12Resource) -> Option<Buffer> {
    let shape = unsafe { texture.GetDesc() };
    let planes = u32::from(shape.MipLevels) * u32::from(shape.DepthOrArraySize);
    let mut bytes = 0_u64;
    unsafe {
        host.device().GetCopyableFootprints(
            &raw const shape,
            planes,
            planes,
            0,
            None,
            None,
            None,
            Some(&raw mut bytes),
        );
    }
    if bytes == 0 || bytes == u64::MAX {
        return None;
    }
    factory::make(host, factory::Kind::Unordered, bytes)
}

/// The host shape of a colour twin in `format` of a depth texture of
/// `description`: its size, levels and slices, one sample, with unordered
/// access alone.
fn twin_shape(description: &ResourceDescription, format: u32) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION(description.dimension.cast_signed()),
        Alignment: 0,
        Width: description.width,
        Height: description.height,
        DepthOrArraySize: description.depth_or_array,
        MipLevels: description.mips,
        Format: DXGI_FORMAT(format.cast_signed()),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAGS(UNORDERED.cast_signed()),
    }
}

/// A colour twin, in `format`, of a depth texture of `description`
/// shaders also write: a texture of its shape with unordered access
/// alone, made in that state on the card with the high residency priority,
/// resident, its mapping waited for and named; none when the card refuses
/// it, warned of with the card's error and the run ended for a lost
/// device.
#[track_caller]
fn twin_of(host: &Host, description: &ResourceDescription, format: u32) -> Option<Arc<PcTexture>> {
    let shape = twin_shape(description, format);
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let device = host.device();
    let mut made: Option<ID3D12Resource> = None;
    let created = unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            residency::heap_flags(D3D12_HEAP_FLAG_NONE),
            &raw const shape,
            D3D12_RESOURCE_STATES(UNORDERED_ACCESS.cast_signed()),
            None,
            &raw mut made,
        )
    };
    let resident = made.as_ref().is_some_and(|texture| {
        texture.cast::<ID3D12Pageable>().is_ok_and(|pageable| {
            residency::prioritise(device, &pageable, residency::Priority::High);
            residency::make_resident(device, &pageable, residency::Maker::Texture).is_ok()
        })
    }) && host.mapped().wait(device).is_ok();
    let Some(texture) = made.filter(|_| created.is_ok() && resident) else {
        crate::failure::if_lost(|| {
            format!(
                "making the colour twin of a {}x{} depth texture",
                description.width, description.height
            )
        });
        let error = created.err().map_or(0, |error| error.code().0);
        tracing::warn!(target: "d3d12", width = description.width, height = description.height, format, error = format_args!("{error:#010x}"), "no twin for a depth texture shaders write");
        return None;
    };
    crate::removal::name(&texture, || {
        format!(
            "colour twin of a {}x{} depth texture in format {format}",
            description.width, description.height
        )
    });
    let bytes =
        unsafe { device.GetResourceAllocationInfo(0, std::slice::from_ref(&shape)) }.SizeInBytes;
    super::room::count_card(bytes);
    crate::memory::ledger::hold(&texture, "twin of a depth texture", true, bytes);
    let made = TWINS.fetch_add(1, Ordering::Relaxed) + 1;
    if made.is_power_of_two() {
        tracing::info!(target: "d3d12", made, "colour twins of depth textures made");
    }
    Some(Arc::new(PcTexture {
        memory: Memory::of(&texture, false),
        texture,
        state: AtomicU32::new(UNORDERED_ACCESS),
        base: 0,
        in_pc: false,
        serial: SERIALS.fetch_add(1, Ordering::Relaxed),
        format,
        taken: AtomicU64::new(0),
        digest: AtomicU64::new(0),
        unwatched: Mutex::new(Unwatched::new()),
        hot_until: AtomicU64::new(0),
        partly_at: AtomicU64::new(0),
        written: AtomicBool::new(true),
        uploads: AtomicU32::new(0),
        uploaded_in: AtomicU64::new(0),
        asked: AtomicU64::new(0),
        there: AtomicBool::new(false),
        flags: UNORDERED,
        used: AtomicU64::new(0),
        used_frame: AtomicU64::new(0),
        bytes,
        twin: None,
        plane: None,
        through: None,
        title: (0, 0),
        named: AtomicBool::new(false),
        of: OnceLock::new(),
        behind: AtomicU32::new(0),
        grown: AtomicBool::new(false),
        coarser: AtomicU32::new(0),
        blanked: AtomicBool::new(true),
        stuck_told: AtomicBool::new(true),
        coarse_for_room: false,
        made: Instant::now(),
        card_held: false,
        moves: Moves::ByUses,
        taken_out: AtomicBool::new(false),
        spot: None,
        cast_to: 0,
        read_back: AtomicBool::new(false),
    }))
}

/// A copy for levels only the card holds, a token's: a texture of
/// `description`, the title's cut to start at title level `base`, made
/// where copies are made and in copy-dest, its first use a copy into it.
/// No title memory stands behind it, so it is never asked, digested,
/// uploaded from title memory or swept; one made apart from the blocks has
/// the low residency priority the blocks have. None when the host refuses
/// it.
pub fn card_levels(
    host: &Host,
    description: &ResourceDescription,
    base: u32,
) -> Option<Arc<PcTexture>> {
    let Made {
        texture,
        format,
        initial,
        bytes,
        in_pc,
        spot,
        ..
    } = make_texture(host, description, Start::State(COPY_DEST), [0; 5])?;
    if spot.is_none()
        && !in_pc
        && let Ok(pageable) = texture.cast::<ID3D12Pageable>()
    {
        residency::prioritise(host.device(), &pageable, residency::Priority::Low);
    }
    crate::removal::name(&texture, || {
        format!(
            "streamed levels from level {base}, {}x{}x{} in format {}",
            description.width, description.height, description.depth_or_array, description.format
        )
    });
    let copy = Arc::new(PcTexture {
        memory: Memory::of(&texture, false),
        texture,
        state: AtomicU32::new(initial),
        base,
        in_pc,
        serial: SERIALS.fetch_add(1, Ordering::Relaxed),
        format,
        taken: AtomicU64::new(0),
        digest: AtomicU64::new(0),
        unwatched: Mutex::new(Unwatched::new()),
        hot_until: AtomicU64::new(0),
        partly_at: AtomicU64::new(0),
        written: AtomicBool::new(false),
        uploads: AtomicU32::new(0),
        uploaded_in: AtomicU64::new(0),
        asked: AtomicU64::new(0),
        there: AtomicBool::new(false),
        flags: host_flags(description.flags),
        used: AtomicU64::new(0),
        used_frame: AtomicU64::new(0),
        bytes,
        twin: None,
        plane: None,
        through: None,
        title: (0, 0),
        named: AtomicBool::new(false),
        of: OnceLock::new(),
        behind: AtomicU32::new(0),
        grown: AtomicBool::new(false),
        coarser: AtomicU32::new(0),
        made: Instant::now(),
        blanked: AtomicBool::new(true),
        stuck_told: AtomicBool::new(true),
        coarse_for_room: false,
        card_held: true,
        moves: Moves::ByUses,
        taken_out: AtomicBool::new(false),
        spot,
        cast_to: 0,
        read_back: AtomicBool::new(false),
    });
    CARD_LEVELS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .note(&copy);
    Some(copy)
}

/// Whether the host refuses render targets or typed unordered access of
/// each of [`STAND_IN_FORMATS`], probed once and told once.
fn refusals(host: &Host) -> [bool; 3] {
    static PROBED: OnceLock<[bool; 3]> = OnceLock::new();
    *PROBED.get_or_init(|| {
        let refused = STAND_IN_FORMATS.map(|format| !host_takes(host, format));
        tracing::info!(target: "d3d12", b5g5r5a1 = refused[0], b4g4r4a4 = refused[1], r9g9b9e5 = refused[2], "formats the card does not render to or write through typed unordered access stand in");
        refused
    })
}

/// Whether the host both renders to `format` and writes it through typed
/// unordered access.
fn host_takes(host: &Host, format: u32) -> bool {
    let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
        Format: DXGI_FORMAT(format.cast_signed()),
        ..Default::default()
    };
    let bytes = u32::try_from(size_of::<D3D12_FEATURE_DATA_FORMAT_SUPPORT>()).unwrap_or(0);
    let asked = unsafe {
        host.device().CheckFeatureSupport(
            D3D12_FEATURE_FORMAT_SUPPORT,
            (&raw mut support).cast(),
            bytes,
        )
    };
    asked.is_ok()
        && support
            .Support1
            .contains(D3D12_FORMAT_SUPPORT1_RENDER_TARGET)
        && support
            .Support2
            .contains(D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE)
}

/// The host format of a copy of `format` whose title flags are `flags`:
/// the PC's format, then its stand-in where the copy renders or writes and
/// `stands_in` says the host takes neither, typeless depth where shaders
/// may read it, and the typeless family of an sRGB format written through
/// unordered access.
pub fn host_format(format: u32, flags: u32, stands_in: impl Fn(u32) -> bool) -> u32 {
    let mut host = stand_in(pc_format(format), flags, stands_in);
    if flags & DENY_SHADER == 0 {
        host = match host {
            20 => 19,
            40 => 39,
            45 => 44,
            55 => 53,
            other => other,
        };
    }
    if CASTABLE.contains(&family(host)) {
        host = family(host);
    }
    host
}

/// The typeless families that hold an sRGB format and its linear one:
/// copies in them are made typeless, so each view names the format of the
/// pair the title asks for, written and read with or without the sRGB
/// conversion as it asks.
const CASTABLE: [u32; 7] = [27, 90, 92, 70, 73, 76, 97];

/// `format` with its stand-in where `flags` render or write and
/// `stands_in` says the host takes neither: R8G8B8A8 for the two 16-bit
/// formats, 16-bit float RGBA for R9G9B9E5.
pub fn stand_in(format: u32, flags: u32, stands_in: impl Fn(u32) -> bool) -> u32 {
    if flags & (RENDER_TARGET | UNORDERED) == 0 || !stands_in(format) {
        return format;
    }
    match format {
        86 | 115 => 28,
        67 => 10,
        other => other,
    }
}

/// The flags a copy is made with: the PC's, unordered access dropped where
/// depth-stencil is asked too, as a twin takes those writes.
pub const fn host_flags(flags: u32) -> u32 {
    let kept = flags & PC_FLAGS;
    if kept & DEPTH_STENCIL != 0 {
        kept & !UNORDERED
    } else {
        kept
    }
}

/// The state the copy of the title texture at `resource` can take for the
/// title's `state`, as [`initial_state`] keeps it for the copy's flags.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn legal_state(resource: usize, state: u32) -> u32 {
    let flags =
        unsafe { description_at(resource) }.map_or(0, |description| host_flags(description.flags));
    initial_state(state, flags)
}

/// The state a copy starts in: the title's creation `state` with the PC's
/// texture bits only, less what the copy's `flags` forbid.
pub const fn initial_state(state: u32, flags: u32) -> u32 {
    let mut kept = state & TEXTURE_STATES;
    if flags & RENDER_TARGET == 0 {
        kept &= !0x4;
    }
    if flags & UNORDERED == 0 {
        kept &= !0x8;
    }
    if flags & DEPTH_STENCIL == 0 {
        kept &= !(0x10 | 0x20);
    }
    if flags & DENY_SHADER != 0 {
        kept &= !(0x40 | 0x80);
    }
    kept
}

/// The host clear value of the title's `clear` (format, then four words)
/// for a copy with title `flags`: its format the PC's, with the stand-in
/// where the copy renders or writes; the four words as depth and stencil
/// for a depth-stencil copy, else as colour.
pub fn clear_of(clear: [u32; 5], flags: u32, stands_in: impl Fn(u32) -> bool) -> D3D12_CLEAR_VALUE {
    let format = stand_in(pc_format(clear[0]), flags, stands_in);
    let mut value = D3D12_CLEAR_VALUE {
        Format: DXGI_FORMAT(format.cast_signed()),
        ..Default::default()
    };
    if flags & DEPTH_STENCIL != 0 {
        value.Anonymous.DepthStencil = D3D12_DEPTH_STENCIL_VALUE {
            Depth: f32::from_bits(clear[1]),
            Stencil: clear[2].to_le_bytes()[0],
        };
    } else {
        value.Anonymous.Color = [clear[1], clear[2], clear[3], clear[4]].map(f32::from_bits);
    }
    value
}

/// A host texture made for a copy: the texture, its host format, the
/// state it is in, the bytes it took, and whether it lies in the PC's
/// memory.
struct Made {
    /// The texture.
    texture: ID3D12Resource,
    /// Its host format.
    format: u32,
    /// The state it was made in.
    initial: u32,
    /// The bytes it took.
    bytes: u64,
    /// Whether it lies in the PC's memory.
    in_pc: bool,
    /// Where it lies in the card's blocks; none for one made apart or in
    /// the PC's memory.
    spot: Option<super::pool::Spot>,
    /// Whether it lies in a heap of the alias pool's.
    shared: bool,
    /// The format outside its family it was made castable to; 0 for none.
    cast_to: u32,
}

/// How a host texture is first laid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start {
    /// In a legacy state, which Ravana's uses move it from.
    State(u32),
    /// In the common layout, kept throughout.
    Common,
    /// In a barrier layout, which the title's barriers move it from.
    Laid(u32),
}

/// The heap a copy is made in: the card's own memory, or with `in_pc` the
/// PC's, which the card reads over the bus and no processor maps, spec 07
/// 3.4 step 9.
fn heap_for(in_pc: bool) -> D3D12_HEAP_PROPERTIES {
    if in_pc {
        D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_CUSTOM,
            CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_NOT_AVAILABLE,
            MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
            ..Default::default()
        }
    } else {
        D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        }
    }
}

/// A host texture for the title texture of `description`, made from its
/// creation `state` with `clear` where the copy renders or holds depth:
/// placed where [`place`] says for its bytes; a copy the title fills, of
/// one sample, with no clear value and in no pipe or bank mode, cut from a
/// block of the pool, `super::pool`, in the card's free space before the
/// PC's memory when that is the place; any other, or one no block takes,
/// committed in the PC's memory when that is the place and the host takes
/// it there, else in the card's own memory, one the card renders, holds
/// depth in or writes given the high residency priority, made resident and
/// mapped before it is named. With [`in_holes`], only in free space of the
/// card's blocks that stay. None, warned of with the host's error, when the
/// host refuses, and the run ended when it refused for a lost device.
#[track_caller]
fn make_texture(
    host: &Host,
    description: &ResourceDescription,
    start: Start,
    clear: [u32; 5],
) -> Option<Made> {
    let flags = host_flags(description.flags);
    let (shape, format) = texture_shape(host, description);
    let (initial, laid) = match start {
        Start::State(state) => (initial_state(state, flags), None),
        Start::Common => (COMMON, None),
        Start::Laid(layout) => (COMMON, Some(layout)),
    };
    let clear_value = host_clear(host, description, clear);
    let device = host.device();
    let bytes =
        unsafe { device.GetResourceAllocationInfo(0, std::slice::from_ref(&shape)) }.SizeInBytes;
    let holes = HOLES_ONLY.with(std::cell::Cell::get);
    let in_pc = !holes && bytes != u64::MAX && place(description, clear);
    let pooled = laid.is_none() && poolable(description, flags, clear_value.is_some());
    if pooled && let Some(made) = from_pool(host, &shape, (format, initial, bytes), in_pc) {
        return Some(made);
    }
    if holes || (pooled && super::pool::on() && POOL_ONLY.with(std::cell::Cell::get)) {
        return None;
    }
    let committed = |in_pc: bool, cast: u32| {
        committed_texture(
            device,
            (&shape, in_pc),
            (initial, laid, cast),
            clear_value.as_ref(),
        )
    };
    let in_pc = in_pc && !super::pool::pc_capped();
    let attempt = |cast: u32| match in_pc.then(|| committed(true, cast)) {
        Some(Ok(texture)) => Ok((texture, true)),
        _ => committed(false, cast).map(|texture| (texture, false)),
    };
    let mut cast = super::casts::cast_for(host, format, flags, description.samples);
    let mut made = attempt(cast);
    if cast != 0 {
        if made.is_ok() {
            super::casts::count(super::casts::Counted::Made);
        } else {
            super::casts::count(super::casts::Counted::Refused);
            cast = 0;
            made = attempt(0);
        }
    }
    let (texture, in_pc) = match made {
        Ok(made) => made,
        Err(error) => {
            crate::failure::if_lost(|| {
                format!(
                    "making a host texture of {}x{} in format {format}",
                    description.width, description.height
                )
            });
            let error = error.code().0;
            tracing::warn!(target: "d3d12", width = description.width, height = description.height, format, flags, error = format_args!("{error:#010x}"), "no host texture");
            return None;
        }
    };
    if in_pc {
        super::room::count_pc(bytes);
    } else {
        super::room::count_card(bytes);
    }
    crate::memory::ledger::hold(
        &texture,
        apart_kind(flags, description.samples, laid.is_some()),
        !in_pc,
        bytes,
    );
    let resident = texture.cast::<ID3D12Pageable>().is_ok_and(|pageable| {
        if !in_pc && flags & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED) != 0 {
            residency::prioritise(device, &pageable, residency::Priority::High);
        }
        residency::make_resident(device, &pageable, residency::Maker::Texture).is_ok()
    });
    if !resident || host.mapped().wait(device).is_err() {
        tracing::warn!(target: "d3d12", width = description.width, height = description.height, format, "a host texture could not be made resident");
        return None;
    }
    Some(Made {
        texture,
        format,
        initial: if cast != 0 && laid.is_none() {
            COMMON
        } else {
            initial
        },
        bytes,
        in_pc,
        spot: None,
        shared: false,
        cast_to: cast,
    })
}

/// The host texture a copy of the title texture of `description` is made
/// as on `host`, with its host format: the PC's flags, and the PC's
/// format with its stand-in where the host neither renders to it nor
/// writes it through typed unordered access.
pub fn texture_shape(host: &Host, description: &ResourceDescription) -> (D3D12_RESOURCE_DESC, u32) {
    let refused = refusals(host);
    let flags = host_flags(description.flags);
    let format = host_format(description.format, description.flags, |known| {
        stands_in(refused, known)
    });
    let shape = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION(description.dimension.cast_signed()),
        Alignment: 0,
        Width: description.width,
        Height: description.height,
        DepthOrArraySize: description.depth_or_array,
        MipLevels: description.mips,
        Format: DXGI_FORMAT(format.cast_signed()),
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: description.samples.max(1),
            Quality: description.quality,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAGS(flags.cast_signed()),
    };
    (shape, format)
}

/// The clear value a copy of the title texture of `description` is made
/// with on `host`: the title's `clear`, its format the host's, where the
/// copy renders or holds depth and the title gave one; none otherwise.
fn host_clear(
    host: &Host,
    description: &ResourceDescription,
    clear: [u32; 5],
) -> Option<D3D12_CLEAR_VALUE> {
    let refused = refusals(host);
    let flags = host_flags(description.flags);
    (flags & (RENDER_TARGET | DEPTH_STENCIL) != 0 && clear[0] != 0)
        .then(|| clear_of(clear, description.flags, |known| stands_in(refused, known)))
}

/// Whether `format` takes its stand-in on a host that refuses each of
/// [`STAND_IN_FORMATS`] as `refused` says.
fn stands_in(refused: [bool; 3], format: u32) -> bool {
    STAND_IN_FORMATS
        .iter()
        .position(|&known| known == format)
        .is_some_and(|at| refused[at])
}

/// What a texture made apart from the pool's blocks is, as the ledger of
/// allocations tells it, by the first of its host `flags` for depth, a
/// target or unordered access, its `samples`, a barrier layout it is made
/// in when `laid`, and else a game-filled texture the pool did not take.
const fn apart_kind(flags: u32, samples: u32, laid: bool) -> &'static str {
    if flags & DEPTH_STENCIL != 0 {
        "texture apart, depth"
    } else if flags & RENDER_TARGET != 0 {
        "texture apart, target"
    } else if flags & UNORDERED != 0 {
        "texture apart, unordered"
    } else if samples > 1 {
        "texture apart, samples"
    } else if laid {
        "texture apart, laid"
    } else {
        "texture apart, filled"
    }
}

/// Makes on `device` a committed texture of `shape` in the card's memory,
/// or the PC's with `in_pc`, with `clear` as its clear value: first in the
/// barrier layout `laid` when given, else in the legacy state `initial`;
/// castable to the format `cast` when it is not 0, first in the barrier
/// layout `laid` or else the common layout, the legacy common state.
fn committed_texture(
    device: &ID3D12Device,
    (shape, in_pc): (&D3D12_RESOURCE_DESC, bool),
    (initial, laid, cast): (u32, Option<u32>, u32),
    clear: Option<&D3D12_CLEAR_VALUE>,
) -> windows::core::Result<ID3D12Resource> {
    let properties = heap_for(in_pc);
    let mut made: Option<ID3D12Resource> = None;
    let casts = [DXGI_FORMAT(cast.cast_signed())];
    let casts: &[DXGI_FORMAT] = if cast == 0 { &[] } else { &casts };
    let created = match laid {
        Some(layout) => laid_committed(
            device,
            (&properties, shape),
            (layout, casts),
            clear,
            &mut made,
        ),
        None if cast != 0 => {
            laid_committed(device, (&properties, shape), (0, casts), clear, &mut made)
        }
        None => unsafe {
            device.CreateCommittedResource(
                &raw const properties,
                residency::heap_flags(D3D12_HEAP_FLAG_NONE),
                std::ptr::from_ref(shape),
                D3D12_RESOURCE_STATES(initial.cast_signed()),
                clear.map(std::ptr::from_ref),
                &raw mut made,
            )
        },
    };
    created.and_then(|()| made.ok_or_else(windows::core::Error::empty))
}

/// Makes on `device` a committed texture of `shape` in a heap of
/// `properties`, first in the barrier layout `layout`, castable to the
/// formats `casts`, with `clear` as its clear value, into `made`, as the
/// title's barriers then move it.
fn laid_committed(
    device: &ID3D12Device,
    (properties, shape): (&D3D12_HEAP_PROPERTIES, &D3D12_RESOURCE_DESC),
    (layout, casts): (u32, &[DXGI_FORMAT]),
    clear: Option<&D3D12_CLEAR_VALUE>,
    made: &mut Option<ID3D12Resource>,
) -> windows::core::Result<()> {
    let device = device.cast::<ID3D12Device10>()?;
    let shape = shape_of(shape);
    unsafe {
        device.CreateCommittedResource3(
            std::ptr::from_ref(properties),
            residency::heap_flags(D3D12_HEAP_FLAG_NONE),
            &raw const shape,
            D3D12_BARRIER_LAYOUT(layout.cast_signed()),
            clear.map(std::ptr::from_ref),
            None,
            (!casts.is_empty()).then_some(casts),
            made,
        )
    }
}

/// Makes on `device` a texture of `shape` placed at `offset` in `heap`,
/// first in the barrier layout `layout`, castable to the format `cast`
/// when it is not 0, with `clear` as its clear value, as the title's
/// barriers then move it.
fn placed_laid(
    device: &ID3D12Device,
    (heap, offset): (&ID3D12Heap, u64),
    shape: &D3D12_RESOURCE_DESC,
    (layout, cast): (u32, u32),
    clear: Option<&D3D12_CLEAR_VALUE>,
) -> windows::core::Result<ID3D12Resource> {
    let device = device.cast::<ID3D12Device10>()?;
    let shape = shape_of(shape);
    let mut made: Option<ID3D12Resource> = None;
    let casts = [DXGI_FORMAT(cast.cast_signed())];
    unsafe {
        device.CreatePlacedResource2(
            heap,
            offset,
            &raw const shape,
            D3D12_BARRIER_LAYOUT(layout.cast_signed()),
            clear.map(std::ptr::from_ref),
            (cast != 0).then_some(casts.as_slice()),
            &raw mut made,
        )
    }?;
    made.ok_or_else(windows::core::Error::empty)
}

/// `shape` as a newer description, with no sampler feedback region.
fn shape_of(shape: &D3D12_RESOURCE_DESC) -> D3D12_RESOURCE_DESC1 {
    D3D12_RESOURCE_DESC1 {
        Dimension: shape.Dimension,
        Alignment: shape.Alignment,
        Width: shape.Width,
        Height: shape.Height,
        DepthOrArraySize: shape.DepthOrArraySize,
        MipLevels: shape.MipLevels,
        Format: shape.Format,
        SampleDesc: shape.SampleDesc,
        Layout: shape.Layout,
        Flags: shape.Flags,
        SamplerFeedbackMipRegion: D3D12_MIP_REGION::default(),
    }
}

/// How a copy of the title texture `state` starting at level `base` is
/// first laid: with the title's barriers passed with their layouts, or for
/// a copy `shared` in the alias pool's heaps at either barrier level, a
/// whole copy of a texture the title writes, as a target, a depth target
/// or through unordered views, in the layout its creation layout comes to
/// on the copy's flags, and any other copy in the common layout; else in
/// the state the texture was made in.
fn start_of(state: &Resource, base: u32, shared: bool) -> Start {
    if !shared && !crate::list::barrier::with_layouts() {
        return Start::State(state.creation_state());
    }
    let description = state.description();
    let written = description.flags & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED) != 0;
    if !written || base != 0 {
        return Start::Common;
    }
    let flags = host_flags(description.flags);
    Start::Laid(layouts::made_in(state.creation_layout(), flags))
}

/// How a copy first laid as `start`, of a texture of `description` in its
/// host `format`, is kept: by the title's barriers from its layout, every
/// level, slice and plane of the copy in it, or from no layout for one
/// `shared` in the alias pool's heaps, whose memory holds what another
/// copy left until the title takes it into use; never, in the common
/// layout; or by Ravana's uses.
fn moves_of(start: Start, description: &ResourceDescription, format: u32, shared: bool) -> Moves {
    match start {
        Start::State(_) => Moves::ByUses,
        Start::Common => Moves::Never,
        Start::Laid(layout) => {
            let slices = if description.dimension == 4 {
                1
            } else {
                u32::from(description.depth_or_array.max(1))
            };
            let planes = if WITH_STENCIL.contains(&family(format)) {
                2
            } else {
                1
            };
            let shape = [super::formats::levels(description), slices, planes];
            let layout = if shared { layouts::UNDEFINED } else { layout };
            Moves::ByTitle(Mutex::new(Kept::new(layout, shape)))
        }
    }
}

/// Whether the copy of a texture of `description` with host `flags` may be
/// cut from a block of the pool: one the title fills, with no clear value
/// (`cleared`), of one sample and laid out in no pipe or bank mode.
fn poolable(description: &ResourceDescription, flags: u32, cleared: bool) -> bool {
    flags & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED) == 0
        && !cleared
        && description.samples <= 1
        && layout(description).is_some_and(|texture| !texture.swizzle.xor())
}

/// A host texture of `shape` in its host `format`, made in the state
/// `initial` and taking `bytes` at the default placement, cut from a block
/// of the pool on `host`: with `in_pc`, in free space of the card's blocks
/// first, as the reference's textures the card has no room for take it,
/// else in a block of the PC's memory; else in a block of the card's; none
/// where no block takes it. It counts the bytes it took where it was
/// placed ([`placed_bytes`]).
fn from_pool(
    host: &Host,
    shape: &D3D12_RESOURCE_DESC,
    (format, initial, bytes): (u32, u32, u64),
    in_pc: bool,
) -> Option<Made> {
    let state = D3D12_RESOURCE_STATES(initial.cast_signed());
    let (texture, in_pc) = if in_pc {
        super::pool::texture_in_holes(host, shape, state)
            .map(|texture| (texture, false))
            .or_else(|| {
                super::pool::texture_pc(host, shape, state).map(|texture| (texture, true))
            })?
    } else if HOLES_ONLY.with(std::cell::Cell::get) {
        (super::pool::texture_in_holes(host, shape, state)?, false)
    } else {
        (super::pool::texture(host, shape, state)?, false)
    };
    let spot = if in_pc {
        None
    } else {
        super::pool::spot_of(&texture)
    };
    let bytes = placed_bytes(host.device(), &texture, bytes);
    Some(Made {
        texture,
        format,
        initial,
        bytes,
        in_pc,
        spot,
        shared: false,
        cast_to: 0,
    })
}

/// The placement small textures are cut on in the pool's blocks: 4 KiB.
const SMALL_PLACEMENT: u64 = 4 << 10;

/// The bytes `texture`, cut from a block and taking `bytes` at the default
/// placement, took there on `device`: one placed on 4 KiB keeps that
/// alignment in its description and took the fewer bytes the host gives it
/// there, as the blocks of small textures cut it, so it is not counted at
/// up to sixteen times its size; any other took `bytes`.
fn placed_bytes(device: &ID3D12Device, texture: &ID3D12Resource, bytes: u64) -> u64 {
    let shape = unsafe { texture.GetDesc() };
    if shape.Alignment != SMALL_PLACEMENT {
        return bytes;
    }
    let info = unsafe { device.GetResourceAllocationInfo(0, std::slice::from_ref(&shape)) };
    if info.SizeInBytes == u64::MAX {
        bytes
    } else {
        info.SizeInBytes
    }
}

/// Where one subresource lies in a staging buffer, as the host lays it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Footprint {
    /// Bytes from the buffer's start.
    pub offset: usize,
    /// Bytes from one row of blocks to the next.
    pub row_pitch: usize,
    /// Rows of blocks.
    pub rows: usize,
    /// Depth slices.
    pub depth: usize,
}

impl Footprint {
    /// Bytes the subresource takes in the buffer.
    pub fn bytes(&self) -> usize {
        self.row_pitch * self.rows * self.depth
    }
}

/// The plane, level and slice of host subresource `index` of a texture
/// of `mips` levels and `slices` slices: the host counts levels first,
/// then slices, then planes.
pub const fn subresource(index: u32, mips: u32, slices: u32) -> (u32, u32, u32) {
    let per_plane = mips * slices;
    let within = index % per_plane;
    (index / per_plane, within % mips, within / mips)
}

/// Fills `staging` with `texture`'s subresources from `title`, the bytes
/// of its memory as read, for a copy whose level 0 is the texture's level
/// `base`: each detiled from its plane into the host's `footprints`, in
/// the copy's subresource order, `slices` slices to a level. The host's
/// total for a staging buffer ends at the last row's bytes, not its pitch,
/// so the last subresource may hold less than whole pitches.
///
/// # Errors
///
/// The layout's error for a subresource it cannot place, or a buffer too
/// small for one.
pub fn detile_into(
    texture: &Texture,
    slices: u32,
    title: &[u8],
    footprints: &[Footprint],
    staging: &mut [u8],
    base: u32,
) -> Result<(), LayoutError> {
    let held = texture.mips.saturating_sub(base).max(1);
    for (index, footprint) in footprints.iter().enumerate() {
        let index = u32::try_from(index).map_err(|_| LayoutError::Invalid)?;
        let (plane, level, slice) = subresource(index, held, slices);
        let mip = level + base;
        let layer = usize::try_from(plane)
            .ok()
            .and_then(|plane| texture.planes.get(plane))
            .ok_or(LayoutError::Invalid)?;
        let from = usize::try_from(layer.offset).map_err(|_| LayoutError::Invalid)?;
        let tiled = title.get(from..).ok_or(LayoutError::TooSmall)?;
        let end = (footprint.offset + footprint.bytes()).min(staging.len());
        let linear = staging
            .get_mut(footprint.offset..end)
            .ok_or(LayoutError::TooSmall)?;
        layer.layout.detile(
            tiled,
            mip,
            slice,
            linear,
            footprint.row_pitch,
            footprint.row_pitch * footprint.rows,
        )?;
    }
    Ok(())
}

/// The host state of a texture its copies write.
const COPY_DEST: u32 = 0x400;

/// The common state, as a copy the title's barriers never move rests in.
const COMMON: u32 = 0;

/// The host state of a texture shaders write through unordered views, the
/// state a depth texture's colour twin is made and kept in.
const UNORDERED_ACCESS: u32 = 0x8;

/// Every subresource, for a transition.
const ALL_SUBRESOURCES: u32 = u32::MAX;

/// Whether a texture without a console layout was said to stay empty.
static NO_LAYOUT_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a texture in a pipe or bank mode was said to stay as made.
static XOR_SAID: AtomicBool = AtomicBool::new(false);

/// Whether a copy the host gave no footprints of was said to stay as made.
static NO_FOOTPRINTS_SAID: AtomicBool = AtomicBool::new(false);

/// A title texture's upload a PC list asked for, decided at submission:
/// the copy, where the texture lies in title memory, the title's
/// description of it, whether it goes in its submission whatever the
/// staging window has spent, and whether it is a bake's own source.
#[derive(Debug, Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "four asks of one copy, joined each apart"
)]
pub struct Upload {
    /// The copy.
    pub copy: Arc<PcTexture>,
    /// Where the texture's memory starts.
    pub address: u64,
    /// The title's description of the texture.
    pub description: ResourceDescription,
    /// Whether it is staged in its submission whatever the window has
    /// spent, as work done once, a bake, needs its sources there.
    pub now: bool,
    /// Whether it is a bake's own source, whose bytes the bake keeps for
    /// the run, as [`Upload::for_bake`] reads it.
    pub source: bool,
    /// Whether it is staged in its submission, never left for the window
    /// nor carried to a later one: a draw's or a title copy's, which reads
    /// the texture there.
    pub kept: bool,
    /// Whether the pass over textures picked by index found its memory
    /// changed from what the copy holds as it asked: staged unread at
    /// submission.
    pub changed: bool,
}

impl Upload {
    /// Takes in another ask of the same copy, `other`: staged in its own
    /// submission when either says so, a bake's own source when either
    /// is, never carried when either keeps it, and staged unread when
    /// either found its memory changed.
    pub fn join(&mut self, other: &Self) {
        self.now |= other.now;
        self.source |= other.source;
        self.kept |= other.kept;
        self.changed |= other.changed;
    }

    /// Whether its lead-in treats it as a bake's source, whose bytes the
    /// bake keeps for the run: waits for its memory, reads through page
    /// mappings not made yet, stages memory there in part with zeros for
    /// the rest, keeps a filled copy whose memory is partly gone as it is,
    /// and gives a copy with none of its memory there the blank its
    /// material's word chooses, as [`super::sources`] says. A bake's own
    /// source with `RAVANA_BAKE_SOURCES_ONLY=1`; else every upload asked to
    /// go at once, as before.
    pub fn for_bake(&self) -> bool {
        if bake_sources_only() {
            self.source
        } else {
            self.now
        }
    }
}

/// Whether only a bake's own sources are treated as its sources, the
/// textures the passes before it bring up left out as a draw's are while
/// their memory is not there: `RAVANA_BAKE_SOURCES_ONLY`, only when set
/// to 1.
static BAKE_SOURCES_ONLY: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_BAKE_SOURCES_ONLY",
    ravana_core::switches::Rule::OnlyIfOne,
);

/// Whether the tests treat only a bake's own sources as its sources
/// whatever the switch says.
#[cfg(test)]
pub(crate) static SOURCES_ONLY_TESTED: AtomicBool = AtomicBool::new(false);

/// Whether only a bake's own sources are treated as its sources, as
/// `RAVANA_BAKE_SOURCES_ONLY` says or a test has it.
pub fn bake_sources_only() -> bool {
    #[cfg(test)]
    if SOURCES_ONLY_TESTED.load(Ordering::Relaxed) {
        return true;
    }
    BAKE_SOURCES_ONLY.on()
}

/// An upload found due at submission: the staging buffer holding every
/// subresource detiled at the host's footprints, the footprints, and what
/// the copy holds once it runs, the stamp its bytes were read under and
/// their digest.
#[derive(Debug)]
pub struct Staged {
    /// The staging buffer.
    pub buffer: Buffer,
    /// The host's footprints of the subresources in it.
    pub placed: Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>,
    /// The stamp to note.
    stamp: u64,
    /// The digest to note of the bytes staged; 0 for a video's bytes
    /// uploaded unread.
    digest: u64,
}

impl Staged {
    /// The write log's stamp of the bytes staged.
    pub const fn stamp(&self) -> u64 {
        self.stamp
    }

    /// Lifts the stamp it notes to `stamp` where that is later: a stamp the
    /// write log gave its memory before its bytes were read.
    pub const fn lift_stamp(&mut self, stamp: u64) {
        if stamp > self.stamp {
            self.stamp = stamp;
        }
    }

    /// The fingerprint of the bytes staged; 0 for a video's bytes
    /// uploaded unread.
    pub const fn digest(&self) -> u64 {
        self.digest
    }
}

/// Asks `list` for an upload of the title texture at `resource` into its
/// copy, made now if it has none, before the list runs, spec 07 3.8's
/// request at its plainest, for a draw or a title copy that reads it:
/// whether it is due is decided at submission, and when it is, it is
/// recorded in the list's lead-in whatever the staging window has spent,
/// never carried to a later submission, as the spec records every draw's
/// uploads in its list's prelude; an upload on its way ahead of the lists
/// is waited for there, not here. Refused for a buffer, a texture the card
/// renders or writes, a copy the card wrote, or no copy; whether it was
/// asked.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn ask_upload(list: &mut HostList, resource: usize) -> bool {
    unsafe { ask(list, resource, (false, false, true, false)) }
}

/// Whether `copy`, a title texture's copy found through what a view kept,
/// is still its texture's with nothing a lookup of it would change: not
/// taken out of its texture's slot, as every copy leaving one is, and not
/// one a lookup would take out for a coarser copy, being unfilled and
/// unwritten with a coarser one asked for.
pub fn current(copy: &PcTexture) -> bool {
    !copy.is_taken_out() && (copy.filled() || copy.is_written() || copy.coarser().is_none())
}

/// [`ask_upload`] for the title texture at `resource` whose copy, `copy`,
/// the caller has just had of [`copy_of`], so the texture's copy is not
/// looked up again under its lock; whether it was asked. A draw's
/// readying asks here, told to the records' census while it is taken.
///
/// # Safety
///
/// `resource` is a live title texture whose copy is `copy`.
pub unsafe fn ask_upload_of(list: &mut HostList, resource: usize, copy: &Arc<PcTexture>) -> bool {
    if crate::descriptor::census::on() {
        crate::descriptor::census::upload_readied(copy.serial());
    }
    unsafe { ask_with(list, resource, copy, (false, false, true, false)) }
}

/// Asks `list` for an upload as [`ask_upload`] does, for a texture the
/// pass over textures picked by index made a slot of: a first upload goes
/// ahead of the lists when it may, `super::ahead`, and else waits for the
/// staging window, carried to a later submission while it is spent; one
/// of a copy that holds a picture is asked only when `looked_in_pass`
/// finds it due, unless `RAVANA_PASS_LOOKS` is 0; whether it was asked.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn ask_upload_ahead(list: &mut HostList, resource: usize) -> bool {
    unsafe { ask(list, resource, (false, true, false, false)) }
}

/// Asks `list` for an upload as [`ask_upload`] does, staged in the list's
/// own submission whatever the staging window has spent, for work done
/// once that must read the texture, the passes that bring a bake's
/// textures up: with `RAVANA_BAKE_SOURCES_ONLY=1` one whose memory is not
/// there yet is left out as a draw's is, its copy reading the neutral
/// blank until it is filled, with no wait, and otherwise it is treated as
/// a bake's source, as [`Upload::for_bake`] says; whether it was asked.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn ask_upload_now(list: &mut HostList, resource: usize) -> bool {
    unsafe { ask(list, resource, (true, false, false, false)) }
}

/// Asks `list` for an upload as [`ask_upload_now`] does, of a bake's own
/// source, whose bytes the bake keeps for the run, its lead-in treating
/// it as one whatever the switch says, as [`Upload::for_bake`] says;
/// whether it was asked.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
pub unsafe fn ask_bake_source(list: &mut HostList, resource: usize) -> bool {
    unsafe { ask(list, resource, (true, false, false, true)) }
}

/// Asks `list` for an upload of the title texture at `resource`, staged
/// in its own submission whatever the window has spent when `now`, after
/// one on its way ahead of the lists, or when `kept`, never carried; else
/// going ahead itself when `ahead` and it may; a bake's own source when
/// `source`, as [`ask_upload`], [`ask_upload_now`], [`ask_bake_source`]
/// and [`ask_upload_ahead`] say; told to the records' census, while it is
/// taken, as asked other than by a draw's readying.
///
/// # Safety
///
/// `resource` is 0, a live object, or memory that is no object of
/// Ravana's.
unsafe fn ask(list: &mut HostList, resource: usize, ways: (bool, bool, bool, bool)) -> bool {
    let Some((copy, _)) = (unsafe { copy_of(resource, Ask::Make) }) else {
        return false;
    };
    if crate::descriptor::census::on() {
        crate::descriptor::census::upload_asked(copy.serial());
    }
    unsafe { ask_with(list, resource, &copy, ways) }
}

/// [`ask`] with the texture's copy, `copy`, already had of [`copy_of`],
/// held anew only by an upload asked.
///
/// # Safety
///
/// `resource` is a live title texture whose copy is `copy`.
unsafe fn ask_with(
    list: &mut HostList,
    resource: usize,
    copy: &Arc<PcTexture>,
    (now, ahead, kept, source): (bool, bool, bool, bool),
) -> bool {
    let object = std::ptr::with_exposed_provenance::<c_void>(resource);
    let state = unsafe { Object::<Resource>::state(object) };
    let description = *state.description();
    if copy.is_written()
        || host_flags(description.flags) & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED) != 0
    {
        return false;
    }
    if !copy.filled() {
        copy.note_asked(crate::queue::presents());
    }
    let mut upload = Upload {
        copy: Arc::clone(copy),
        address: state.address(),
        description,
        now,
        source,
        kept,
        changed: false,
    };
    if now {
        super::ahead::wait_for(&upload.copy);
    } else if ahead {
        if super::ahead::take(&upload) {
            return true;
        }
        if pass_looks() {
            match looked_in_pass(&upload) {
                Some(changed) => upload.changed = changed,
                None => return false,
            }
            if upload.changed {
                super::ahead::reread(&upload);
            }
        }
    }
    list.ask_upload(upload);
    true
}

/// Spec 07 3.8's check of an upload the pass over textures picked by index
/// asks of a copy that holds a picture, made in the pass as it asks rather
/// than in the submission's lead-in, as the spec's pass looks whether a
/// copy holds what memory holds before it stages an upload: none, the
/// upload not asked, where the write log saw no write to its memory since
/// the last upload and it is neither the texture's turn nor hot, or where
/// the fingerprint of its memory taken where it lies, as
/// [`super::prints`] takes it, is the one its copy was filled with,
/// counted as left out, the copy then noted as holding the memory as the
/// log's stamp has it; else whether the fingerprint found a change,
/// which keeps guarded memory hot and has the submission stage the bytes
/// unread. A copy never filled or filled without a fingerprint, memory the
/// write log cannot answer for and a texture without a console layout are
/// asked as before, decided at submission.
fn looked_in_pass(upload: &Upload) -> Option<bool> {
    let copy = &upload.copy;
    let held = copy.digest.load(Ordering::Acquire);
    if !copy.filled() || held == 0 {
        return Some(false);
    }
    let Some((from, to)) = upload_span(upload)
        .and_then(|(from, to)| Some((usize::try_from(from).ok()?, usize::try_from(to).ok()?)))
    else {
        return Some(false);
    };
    let frame = crate::queue::presenting().then(crate::queue::presents);
    let (stamp, check) = due(copy, (from, to), frame, false)?;
    if check == Check::Unwatched {
        return Some(false);
    }
    let Some(digest) = super::prints::in_place(from, to - from) else {
        return Some(false);
    };
    if changed_found(copy, (check, frame), digest) {
        return Some(true);
    }
    copy.taken.fetch_max(stamp, Ordering::AcqRel);
    count_upload(LEFT_OUT);
    None
}

/// Uploads counted since the meter last spoke: of copies that held a
/// picture already, left for a later window, uploaded unread as a video's,
/// and left out as their bytes were the same or looked at this frame.
static UPLOAD_COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Where [`UPLOAD_COUNTS`] counts uploads again.
const AGAIN: usize = 0;

/// Where it counts uploads left for a later window.
const LEFT: usize = 1;

/// Where it counts uploads of a video's bytes unread.
const UNREAD: usize = 2;

/// Where it counts uploads left out.
const LEFT_OUT: usize = 3;

/// Staging counters since the meter last spoke. In order: microseconds in
/// `due`, microseconds taking the in-place fingerprint, microseconds
/// reading title memory, microseconds in `stage`, uploads not due, and
/// uploads staged.
static STAGE_SPENT: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Adds the microseconds since `since` to staging counter `at`.
fn stage_time(at: usize, since: Instant) {
    let micros = u64::try_from(since.elapsed().as_micros()).unwrap_or(u64::MAX);
    if let Some(counter) = STAGE_SPENT.get(at) {
        counter.fetch_add(micros, Ordering::Relaxed);
    }
}

/// Whether the uploads' line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts one upload at `at` of [`UPLOAD_COUNTS`], the line given to the
/// meter the first time.
fn count_upload(at: usize) {
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    UPLOAD_COUNTS[at].fetch_add(1, Ordering::Relaxed);
}

/// Tells the uploads of the last second when there were any: those of
/// copies that held a picture already, those left for a later window,
/// those of a video's bytes unread, and those left out. Also logs the
/// staging time by part in milliseconds, with the uploads not due and the
/// uploads staged, and sends the write-log check's time per frame to the
/// overlay.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's microseconds are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let [again, left, unread, left_out] = UPLOAD_COUNTS
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let [due_us, look_us, read_us, stage_us, not_due, staged] = STAGE_SPENT
        .each_ref()
        .map(|count| count.swap(0, Ordering::Relaxed));
    let frames = frames.max(1) as f64;
    crate::output::overlay::checks_second(due_us as f64 / 1000.0 / frames);
    if again + left + unread + left_out + not_due + staged > 0 {
        let ms = |micros: u64| format!("{:.1}", micros as f64 / 1000.0);
        tracing::info!(target: "d3d12", again, left, unread, left_out, not_due, staged, due_ms = ms(due_us), look_ms = ms(look_us), read_ms = ms(read_us), stage_ms = ms(stage_us), "texture uploads in the last second, with the staging time by part in the second: the write-log check, the in-place fingerprint, the read and the staging");
    }
}

/// Changes found in a row after which a copy's bytes are taken as a
/// video's.
const VIDEO_STREAK: u32 = 4;

/// Every how many frames a guarded texture the write log saw no write to
/// is digested all the same, at a frame its address picks.
const HASH_EVERY: u64 = 8;

/// The frames a guarded texture is digested at every asking from its
/// first asking, and after a digest found a change the write log did not
/// see.
const HOT_FRAMES: u64 = 64;

/// The frames between looks at memory found partly readable.
const PARTLY_FRAMES: u64 = 30;

/// Whether guarded textures the write log saw no write to are digested
/// on their turns: `RAVANA_TEXTURE_GUARD`, on unless 0.
static TEXTURE_GUARD: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_TEXTURE_GUARD",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// Whether guarded textures are digested at every asking while hot:
/// `RAVANA_TEXTURE_HOT`, on unless 0.
static TEXTURE_HOT: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_TEXTURE_HOT",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// Whether the pass over textures picked by index looks at a copy that
/// holds a picture as it asks its upload, a submission's lead-ins join one
/// copy's asks and send first uploads that may wait ahead of the lists,
/// and an upload the write log called for notes its digest:
/// `RAVANA_PASS_LOOKS`, on unless 0, which asks every such upload of the
/// list, lets the first ask of a copy stand and decides at submission, as
/// before.
static PASS_LOOKS: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_PASS_LOOKS",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// Whether the tests hold the pass's looks off whatever the switch says.
#[cfg(test)]
pub(crate) static LOOKS_HELD_OFF: AtomicBool = AtomicBool::new(false);

/// Whether the pass looks at the copies it asks uploads of, as
/// `RAVANA_PASS_LOOKS` says, unless a test holds the looks off.
pub fn pass_looks() -> bool {
    #[cfg(test)]
    if LOOKS_HELD_OFF.load(Ordering::Relaxed) {
        return false;
    }
    PASS_LOOKS.on()
}

/// How an upload found due is checked before it is staged, spec 07 3.8.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Check {
    /// The write log says its pages were written since the last upload:
    /// staged unread.
    Written,
    /// The write log saw no write to its guarded pages, but it is the
    /// texture's turn or it is hot: its digest decides, and a change found
    /// makes it hot.
    Guarded,
    /// The write log cannot answer for its memory: its digest decides.
    Unwatched,
}

/// Whether frame `frame` is the turn, every `HASH_EVERY` frames, of the
/// guarded texture whose memory starts at `from`: textures 64 KiB apart
/// take turns on different frames.
pub const fn turn(frame: u64, from: usize) -> bool {
    frame
        .wrapping_add((from >> 16) as u64)
        .is_multiple_of(HASH_EVERY)
}

/// The frames a video's bytes are then taken as changing, unread.
const VIDEO_FRAMES: u64 = 30;

/// What is known, from frame to frame, of the bytes of a copy the write
/// log cannot answer for, spec 07 3.8 step 11: the changes their digest
/// found in a row, and the frame until which they are taken as a video's,
/// changing every frame. They are looked at at every asking, as the spec
/// digests such memory at every submission that reads it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unwatched {
    /// Changes found in a row.
    streak: u32,
    /// Before this frame they are taken as changing, unread.
    until: u64,
}

/// What a look at such bytes does in a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Uploads them unread, a video's.
    Changing,
    /// Digests them and compares the digest with the last upload's.
    Digest,
}

impl Unwatched {
    /// Nothing known.
    pub const fn new() -> Self {
        Self {
            streak: 0,
            until: 0,
        }
    }

    /// What looking at the bytes in `frame` does: no digest of a video's
    /// bytes.
    pub const fn look(&self, frame: u64) -> Look {
        if frame < self.until {
            Look::Changing
        } else {
            Look::Digest
        }
    }

    /// Notes what the digest found in `frame`: four changes in a row take
    /// the bytes as a video's for the next 30 frames, and bytes found the
    /// same end the run.
    pub const fn found(&mut self, frame: u64, changed: bool) {
        if !changed {
            self.streak = 0;
            return;
        }
        self.streak = self.streak.saturating_add(1);
        if self.streak >= VIDEO_STREAK {
            self.until = frame + 1 + VIDEO_FRAMES;
        }
    }
}

/// The upload `upload` when it is due, its title memory read without
/// faulting and every subresource of the copy detiled into a staging
/// buffer at the host's footprints: due the first time, then when the
/// write log says pages of the texture were written since the last
/// upload; guarded pages the log saw no write to are looked at all the
/// same on the texture's turn and while it is hot, as `due` says, and
/// where the log cannot answer the bytes are looked at every asking, a
/// video's uploaded unread, as [`Unwatched`] says; a look takes the
/// fingerprint of the memory, at most 48 KiB of it, as
/// [`super::prints`] says, and one that differs from the last upload's
/// makes it due. One the pass found changed is due unread, its
/// fingerprint taken then, or taken as the reading ahead staged it while
/// its memory holds what was read, as [`super::ahead`] says. The
/// fingerprint of the bytes staged is noted
/// with every upload but a video's taken unread, so that the pass can
/// tell whether the copy still holds what memory holds; with
/// `RAVANA_PASS_LOOKS` at 0 none is noted for an upload the write log
/// called for, as before. A read that finds the memory not all there is
/// never staged, as `left_partly` says, the copy left as it was and the
/// texture due, and that memory is not read again until all of it is
/// mapped; an upload treated as a bake's source, as [`Upload::for_bake`]
/// says, waits for its memory or is kept as it was filled, as
/// [`super::sources`] says. A copy holding the
/// levels from its base on reads and watches only the bytes those levels
/// lie in, spec 07 3.5, as the rest is other textures' memory. None as
/// well where the upload is given up for good, for a texture without a
/// console layout (said once), one in a pipe or bank mode, whose
/// addresses follow the console's pipes and which the title lays out only
/// for targets the host renders, spec 07 3.4 (said once), a copy the host
/// gives no footprints of (said once), or a detile that fails, the copy
/// noted as uploaded so that views show it as it is; and when the host
/// gives no staging memory now, the upload then left for a later
/// submission. An upload staged is told to the records' census while it
/// is taken.
pub fn staged(host: &Host, upload: &Upload) -> Option<Staged> {
    let frame = crate::queue::presenting().then(crate::queue::presents);
    let copy = &upload.copy;
    let description = &upload.description;
    let Some(texture) = layout(description) else {
        if !NO_LAYOUT_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", layout = format_args!("{:#x}", description.layout), "the contents of textures without a console layout are not uploaded");
        }
        copy.note_uploaded(1);
        return None;
    };
    if texture.swizzle.xor() {
        if !XOR_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", layout = format_args!("{:#x}", description.layout), width = description.width, height = description.height, format = description.format, "the contents of textures in a pipe or bank mode are not uploaded");
        }
        copy.note_uploaded(1);
        return None;
    }
    let base = copy.base();
    let size = usize::try_from(held_bytes(&texture, base)).ok()?;
    let from = usize::try_from(upload.address).ok()?;
    let (stamp, check) = due_timed(
        copy,
        (from, from.checked_add(size)?),
        frame,
        upload.now || upload.changed,
    )?;
    if upload.for_bake()
        && !partial_uploads()
        && !super::sources::ready(upload, (from, size), frame)
    {
        count_upload(LEFT_OUT);
        return None;
    }
    if let Some(read) = super::ahead::take_reread(upload, (from, size)) {
        census_staged(upload, size);
        return Some(read);
    }
    let unwatched = || {
        copy.unwatched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    };
    let look = match frame {
        Some(frame) if check == Check::Unwatched => unwatched().look(frame),
        _ => Look::Digest,
    };
    let taken = copy.taken.load(Ordering::Acquire);
    let looked = check != Check::Written && look != Look::Changing && !upload.changed;
    let in_place = looked.then(|| look_timed(from, size)).flatten();
    if in_place.is_some_and(|digest| !changed_found(copy, (check, frame), digest)) {
        count_upload(LEFT_OUT);
        return None;
    }
    if !upload.for_bake() && still_partly(copy, (from, size), &texture, description) {
        count_upload(LEFT_OUT);
        super::unread::note(Why::Waiting, (from, size), description, base);
        note_stuck(upload);
        return None;
    }
    let (title, gap) = read_timed(upload.for_bake(), from, size);
    if let Some(gap) = gap
        && left_partly(upload, (from, size), frame, (&texture, gap, &title))
    {
        count_upload(LEFT_OUT);
        note_stuck(upload);
        return None;
    }
    let digest = if check == Check::Written && !pass_looks() {
        0
    } else if look == Look::Changing {
        count_upload(UNREAD);
        0
    } else {
        let digest = super::prints::of(&title);
        let changed = !looked
            || match in_place {
                Some(_) => taken == 0 || copy.digest.load(Ordering::Acquire) != digest,
                None => changed_found(copy, (check, frame), digest),
            };
        if !changed {
            count_upload(LEFT_OUT);
            return None;
        }
        digest
    };
    let staged = stage_timed(host, upload, (&texture, &title), (stamp, digest));
    if staged.is_some() {
        census_staged(upload, size);
    }
    staged
}

/// Tells the records' census, while it is taken, that `upload` was staged
/// from the `size` bytes of its texture's memory.
fn census_staged(upload: &Upload, size: usize) {
    if crate::descriptor::census::on() {
        let bytes = u64::try_from(size).unwrap_or(u64::MAX);
        crate::descriptor::census::upload_staged(upload.copy.serial(), (upload.address, bytes));
    }
}

/// [`due`], timed, and counted when the upload is not due.
fn due_timed(
    copy: &PcTexture,
    span: (usize, usize),
    frame: Option<u64>,
    now: bool,
) -> Option<(u64, Check)> {
    let asking = Instant::now();
    let found = due(copy, span, frame, now);
    stage_time(0, asking);
    if found.is_none() {
        STAGE_SPENT[4].fetch_add(1, Ordering::Relaxed);
    }
    found
}

/// The in-place fingerprint of `[from, from + size)`, as
/// `prints::in_place` takes it, timed.
fn look_timed(from: usize, size: usize) -> Option<u64> {
    let looking = Instant::now();
    let print = super::prints::in_place(from, size);
    stage_time(1, looking);
    print
}

/// Title memory `[from, from + size)` read for an upload, timed: the bytes
/// and where a gap starts, as `read_gap` gives it, or `read_gap_ahead` for
/// a bake's source, `for_bake`.
fn read_timed(for_bake: bool, from: usize, size: usize) -> (Vec<u8>, Option<usize>) {
    let reading = Instant::now();
    let mut title = vec![0_u8; size];
    let gap = if for_bake {
        crate::memory::copy::read_gap_ahead(from, &mut title)
    } else {
        crate::memory::copy::read_gap(from, &mut title)
    };
    stage_time(2, reading);
    (title, gap)
}

/// [`stage`] of `upload` laid out as `texture` from the bytes `title`,
/// timed, and counted when it staged.
fn stage_timed(
    host: &Host,
    upload: &Upload,
    (texture, title): (&Texture, &[u8]),
    marks: (u64, u64),
) -> Option<Staged> {
    let staging = Instant::now();
    let staged = stage(host, upload, texture, title, marks);
    stage_time(3, staging);
    if staged.is_some() {
        STAGE_SPENT[5].fetch_add(1, Ordering::Relaxed);
    }
    staged
}

/// Whether partly readable memory is staged with zeros for what is
/// missing and an upload ahead that stages nothing for a copy never filled
/// records zeros into it, as before copies held only the levels whose
/// memory is there: `RAVANA_PARTIAL_UPLOADS`, off unless set to other than
/// 0.
static PARTIAL_UPLOADS: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_PARTIAL_UPLOADS",
    ravana_core::switches::Rule::SetNotZero,
);

/// Whether partly readable memory is staged and unfilled copies take
/// zeros, as `RAVANA_PARTIAL_UPLOADS` says.
pub fn partial_uploads() -> bool {
    PARTIAL_UPLOADS.on()
}

/// Whether `upload`, whose read of title memory `(from, size)` in frame
/// `frame` found its bytes, laid out as `texture` and read into `title`,
/// there only up to `gap` from the start, is left out: always, noted as
/// partial, and for a copy no upload filled with the coarser level its
/// next copy starts at, as [`note_coarser`] says, so views show what is
/// there rather than zeros where pages are missing, or a shine where a
/// normal map's are. With `RAVANA_PARTIAL_UPLOADS` set, and for an upload
/// treated as a bake's source, which the bake reads once for the run as
/// it is, as [`Upload::for_bake`] says, only memory read partly again
/// within 30 frames of the last such read, unless treated so, and a read
/// that found only zeros are left out, the rest staged with zeros for
/// what is missing, as before.
fn left_partly(
    upload: &Upload,
    (from, size): (usize, usize),
    frame: Option<u64>,
    (texture, gap, title): (&Texture, usize, &[u8]),
) -> bool {
    let (copy, description) = (&upload.copy, &upload.description);
    let base = copy.base();
    let for_bake = upload.for_bake();
    if for_bake && !partial_uploads() {
        super::sources::note_partly(upload, gap);
    }
    if !partial_uploads() && !for_bake {
        copy.partly_at
            .store(frame.map_or(1, |frame| frame + 1), Ordering::Release);
        super::unread::note(Why::Partial, (from, size), description, base);
        note_coarser(copy, description, texture, gap);
        return true;
    }
    if let Some(frame) = frame {
        let last = copy.partly_at.swap(frame + 1, Ordering::AcqRel);
        if !for_bake && last != 0 && frame + 1 < last + PARTLY_FRAMES {
            copy.partly_at.store(last, Ordering::Release);
            super::unread::note(Why::Waiting, (from, size), description, base);
            return true;
        }
    }
    if title.iter().all(|&byte| byte == 0) {
        super::unread::note(Why::Zeros, (from, size), description, base);
        return true;
    }
    false
}

/// How long a copy may stay unfilled while asked before it is told.
const STUCK: Duration = Duration::from_secs(2);

/// Copies told as still unfilled two seconds after their making, since
/// the start.
static STUCK_COUNT: AtomicU64 = AtomicU64::new(0);

/// The copies told as still unfilled two seconds after their making, their
/// memory not all there.
pub fn stuck_count() -> u64 {
    STUCK_COUNT.load(Ordering::Relaxed)
}

/// Tells the copy of `upload`, left out as its memory is not all there,
/// once, when it is still unfilled two seconds after its making: the first
/// 32 and every power of two after, by address, format, size, levels, the
/// level it starts at, its age and whether its blank was read; counted for
/// the census.
fn note_stuck(upload: &Upload) {
    let copy = &upload.copy;
    if copy.filled() || copy.made.elapsed() < STUCK || copy.stuck_told.swap(true, Ordering::Relaxed)
    {
        return;
    }
    let seen = STUCK_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
    if seen > 32 && !seen.is_power_of_two() {
        return;
    }
    let description = &upload.description;
    tracing::warn!(target: "d3d12", seen, address = format_args!("{:#x}", upload.address), format = description.format, width = description.width, height = description.height, levels = description.mips, base = copy.base, age_ms = copy.made.elapsed().as_millis(), blanked = copy.blanked.load(Ordering::Relaxed), "a copy of the title's texture still unfilled two seconds after its making, its memory not all there");
}

/// Whether the memory `(from, size)` of `copy`, of a texture of
/// `description` laid out as `texture`, found not all there by a read
/// before, is still not all mapped, asked without reading it, so it is not
/// read again; a copy no upload filled then takes note of the first coarser
/// level whose memory, with every smaller level's, is mapped now, so its
/// next asking makes a copy from there that fills at once. Never with
/// `RAVANA_PARTIAL_UPLOADS` set, which waits out 30 frames between such
/// reads instead.
fn still_partly(
    copy: &PcTexture,
    (from, size): (usize, usize),
    texture: &Texture,
    description: &ResourceDescription,
) -> bool {
    if partial_uploads()
        || copy.partly_at.load(Ordering::Acquire) == 0
        || crate::memory::copy::whole_there(from, size)
    {
        return false;
    }
    if !copy.filled() && copy.coarser().is_none() && super::levels::shape_fits(description) {
        let there = |bytes: u64| {
            usize::try_from(bytes).is_ok_and(|bytes| crate::memory::copy::whole_there(from, bytes))
        };
        if let Some(level) =
            super::levels::first_there(description, texture, copy.base() + 1, there)
        {
            copy.coarser.fetch_max(level, Ordering::AcqRel);
        }
    }
    true
}

/// Notes on `copy`, of a texture of `description` laid out as `texture`,
/// whose read found its memory there only up to `gap` bytes from its start
/// before any upload filled it, the first level above its base from which
/// every level lies wholly before the gap, as
/// [`super::levels::base_level`] holds it, so its next asking makes a copy
/// from there; nothing for a filled copy, which keeps what it holds, one
/// the card wrote, a shape that holds all its levels, or memory with no
/// level there.
fn note_coarser(
    copy: &PcTexture,
    description: &ResourceDescription,
    texture: &Texture,
    gap: usize,
) {
    if copy.filled() || copy.is_written() || !super::levels::shape_fits(description) {
        return;
    }
    let gap = u64::try_from(gap).unwrap_or(u64::MAX);
    let first = copy.base() + 1;
    if let Some(level) =
        super::levels::first_there(description, texture, first, |bytes| bytes <= gap)
    {
        copy.coarser.fetch_max(level, Ordering::AcqRel);
    }
}

/// The slices a copy of a texture of `description` has: one for a
/// volume, else its array size.
fn slices_of(description: &ResourceDescription) -> u32 {
    if description.dimension == 4 {
        1
    } else {
        u32::from(description.depth_or_array.max(1))
    }
}

/// The subresources of `upload`'s copy, laid out as `texture` from the
/// copy's base level on: its planes, levels from the base and slices.
fn parts_of(upload: &Upload, texture: &Texture) -> Option<u32> {
    let planes = u32::try_from(texture.planes.len()).ok()?;
    let levels = texture.mips.saturating_sub(upload.copy.base()).max(1);
    Some(planes * levels * slices_of(&upload.description))
}

/// A BC1 block of mid grey: both colours grey in 5:6:5, the first the
/// larger so no texel is transparent black, every texel the first.
const BC1_GREY: [u8; 8] = [0x10, 0x84, 0x0F, 0x84, 0, 0, 0, 0];

/// A BC2 block of mid grey with cover just under a half.
const BC2_GREY: [u8; 16] = [
    0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 0x77, 0x10, 0x84, 0x0F, 0x84, 0, 0, 0, 0,
];

/// A BC3 block of mid grey with cover just under a half.
const BC3_GREY: [u8; 16] = [
    0x7F, 0x7F, 0, 0, 0, 0, 0, 0, 0x10, 0x84, 0x0F, 0x84, 0, 0, 0, 0,
];

/// A BC4 block of one half.
const BC4_HALF: [u8; 8] = [0x80, 0x80, 0, 0, 0, 0, 0, 0];

/// A BC5 block of one half in both channels: a normal map's flat normal.
const BC5_HALF: [u8; 16] = [0x80, 0x80, 0, 0, 0, 0, 0, 0, 0x80, 0x80, 0, 0, 0, 0, 0, 0];

/// A BC7 block of mid grey with cover just under a half: mode 6, both
/// endpoints grey with cover 127 out of 255, their low bits set, every
/// texel the first endpoint.
const BC7_GREY: [u8; 16] = (1_u128 << 6
    | 0x40 << 7
    | 0x40 << 14
    | 0x40 << 21
    | 0x40 << 28
    | 0x40 << 35
    | 0x40 << 42
    | 0x3F << 49
    | 0x3F << 56
    | 1 << 63
    | 1 << 64)
    .to_le_bytes();

/// What one element or block of a copy in host format `format` holds
/// before any upload fills it, so a view of it reads a neutral surface
/// rather than black or another texture's bytes: mid grey for colours,
/// with cover just under a half where the format has it, a middling
/// roughness or smoothness wherever a material keeps one there, while hair,
/// beards and leaves drawn where their cover reaches a half stay unseen for
/// the frame or two until their texture comes rather than standing as grey
/// sheets; halves for one and two channel formats, as a flat normal reads
/// from a normal map; zeros for floating point formats, so nothing glows,
/// for signed and integer formats and the rest.
pub const fn blank_of(format: u32) -> &'static [u8] {
    match format {
        70..=72 => &BC1_GREY,
        73..=75 => &BC2_GREY,
        76..=78 => &BC3_GREY,
        79 | 80 => &BC4_HALF,
        82 | 83 => &BC5_HALF,
        97..=99 => &BC7_GREY,
        27 | 28 | 29 | 87 | 90 | 91 => &[0x80, 0x80, 0x80, 0x7F],
        88 | 92 | 93 => &[0x80, 0x80, 0x80, 0xFF],
        24 => &[0x00, 0x02, 0x08, 0x60],
        48 | 49 => &[0x80, 0x80],
        60 | 61 => &[0x80],
        85 => &[0x10, 0x84],
        86 => &[0x10, 0x42],
        115 => &[0x88, 0x78],
        _ => &[0],
    }
}

/// What a bake reads of a source whose memory reads as nothing, element
/// after element in the source's host format `format`: the halves of a
/// flat normal for two channel formats, as zeros read as a normal tilt it
/// fully away and paint a face in the normal map's colours, and zeros for
/// the rest, as the console reads memory not there and a mask read as a
/// half would lay its layer on at half strength for good.
pub const fn bake_blank_of(format: u32) -> &'static [u8] {
    match format {
        82 | 83 => &BC5_HALF,
        48 | 49 => &[0x80, 0x80],
        _ => &[0],
    }
}

/// A staging buffer at the host's footprints of `upload`'s copy holding
/// the copy's blank, [`blank_of`] its host format, element after element,
/// or zeros where `neutral` is false, for a copy no upload has filled
/// whose upload staged nothing: the copy then reads a neutral surface, or
/// zeros, never what its memory held before; as [`staged_pattern`] stages
/// it.
pub fn staged_blank(host: &Host, upload: &Upload, neutral: bool) -> Option<Staged> {
    let blank = if neutral {
        blank_of(upload.copy.format)
    } else {
        &[0]
    };
    staged_pattern(host, upload, blank)
}

/// A staging buffer at the host's footprints of `upload`'s copy holding
/// `blank`, element after element, for a copy no upload has filled whose
/// upload staged nothing. Stamp and digest 0, so the copy stays never
/// taken and the next asking reads title memory again. None for a copy
/// taken before, one the card writes, a video plane, a texture without a
/// console layout, no footprints, or no staging memory now.
pub fn staged_pattern(host: &Host, upload: &Upload, blank: &[u8]) -> Option<Staged> {
    let (copy, description) = (&upload.copy, &upload.description);
    let written = copy.is_written()
        || host_flags(description.flags) & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED) != 0;
    if copy.taken.load(Ordering::Acquire) != 0 || written || description.is_plane() {
        return None;
    }
    let texture = layout(description)?;
    let count = parts_of(upload, &texture)?;
    let (_, placed, total) = footprints_of(host, copy.texture(), count)?;
    let buffer = factory::upload(host, total)?;
    let length = usize::try_from(total).ok()?;
    let bytes = unsafe {
        std::slice::from_raw_parts_mut(
            std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu),
            length,
        )
    };
    for piece in bytes.chunks_mut(blank.len().max(1)) {
        piece.copy_from_slice(&blank[..piece.len()]);
    }
    copy.blanked.store(true, Ordering::Release);
    Some(Staged {
        buffer,
        placed,
        stamp: 0,
        digest: 0,
    })
}

/// The blank of `upload`'s copy, staged once for it, when a list reads the
/// copy in its own submission, a draw's or a title copy's, and the upload
/// staged nothing for a copy no upload has filled, its memory not there
/// yet: the list then reads a neutral surface in place of black or another
/// texture's bytes until the copy is filled. An upload treated as a bake's
/// source, as [`Upload::for_bake`] says, reads the blank
/// [`super::sources::blank_for`] chooses by the word of the material's
/// constants that names it, since a bake keeps what it makes of its
/// sources for the run: the neutral surface for a colour target's base, zeros
/// for a material or specular target's, the specular colour of skin for a
/// data map with `RAVANA_BAKE_DATA_GREY`, else what [`bake_blank_of`]
/// gives, zeros but for a flat normal. None otherwise, or with
/// `RAVANA_PARTIAL_UPLOADS` set.
pub fn staged_blank_for(host: &Host, upload: &Upload) -> Option<Staged> {
    let copy = &upload.copy;
    if !(upload.kept || upload.now) || partial_uploads() || copy.filled() || copy.uploads() != 0 {
        return None;
    }
    if copy.blanked.swap(true, Ordering::AcqRel) {
        return None;
    }
    BLANKED.fetch_add(1, Ordering::Relaxed);
    if upload.for_bake() {
        staged_pattern(
            host,
            upload,
            super::sources::blank_for(upload.address, copy.format),
        )
    } else {
        staged_blank(host, upload, true)
    }
}

/// Copies whose blank a list or an upload ahead recorded since the start.
static BLANKED: AtomicU64 = AtomicU64::new(0);

/// The copies whose blank was recorded since the start, read before any
/// upload filled them.
pub fn blanked_count() -> u64 {
    BLANKED.load(Ordering::Relaxed)
}

/// `title`, the bytes of `upload`'s texture laid out as `texture` from the
/// copy's base level on, detiled into a staging buffer at the host's
/// footprints of the copy, with the write log's `stamp` and the bytes'
/// `digest`; none where the host gives no footprints of the copy, said
/// once, or the detile fails, the copy noted as uploaded so that views
/// show it as it is, or where the host gives no staging memory now, the
/// upload left for a later submission.
fn stage(
    host: &Host,
    upload: &Upload,
    texture: &Texture,
    title: &[u8],
    (stamp, digest): (u64, u64),
) -> Option<Staged> {
    let (copy, description) = (&upload.copy, &upload.description);
    let base = copy.base();
    let slices = slices_of(description);
    let count = parts_of(upload, texture)?;
    let Some((footprints, placed, total)) = footprints_of(host, copy.texture(), count) else {
        if !NO_FOOTPRINTS_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", width = description.width, height = description.height, format = description.format, "the host gives no footprints of a texture's copy: its contents are not uploaded");
        }
        copy.note_uploaded(1);
        return None;
    };
    let Some(buffer) = factory::upload(host, total) else {
        carry(upload);
        return None;
    };
    let length = usize::try_from(total).ok()?;
    let bytes = unsafe {
        std::slice::from_raw_parts_mut(std::ptr::with_exposed_provenance_mut(buffer.cpu), length)
    };
    if let Err(error) = detile_into(texture, slices, title, &footprints, bytes, base) {
        tracing::warn!(target: "d3d12", ?error, width = description.width, height = description.height, format = description.format, "a texture could not be detiled for its upload");
        copy.note_uploaded(1);
        return None;
    }
    Some(Staged {
        buffer,
        placed,
        stamp,
        digest,
    })
}

/// The bytes from a texture's start that a copy holding the levels of
/// `texture` from `base` on reads, spec 07 3.5: all of them from level 0,
/// else to the end of its first plane's levels from `base`.
pub fn held_bytes(texture: &Texture, base: u32) -> u64 {
    let held = match texture.planes.first() {
        Some(plane) if base > 0 => plane.offset + plane.layout.bytes_from(base),
        _ => texture.size,
    };
    held.min(texture.size)
}

/// The title memory `upload` reads: from the texture's start, the bytes
/// the levels its copy holds take; none without a console layout.
pub fn upload_span(upload: &Upload) -> Option<(u64, u64)> {
    let texture = layout(&upload.description)?;
    let held = held_bytes(&texture, upload.copy.base());
    Some((upload.address, upload.address.saturating_add(held)))
}

/// The title memory the uploads left for a later submission read, as
/// [`upload_span`] gives it, without taking them.
pub fn carried_spans() -> Vec<(u64, u64)> {
    CARRIED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter_map(upload_span)
        .collect()
}

/// What a copy held and the state it was tracked in as a lead-in recorded
/// an upload into it, to put back should that lead-in never go to the
/// queue: nothing of the upload then reaches the card.
#[derive(Debug)]
pub struct Before {
    /// The copy.
    copy: Arc<PcTexture>,
    /// Its tracked state.
    state: u32,
    /// The write log's stamp it held.
    taken: u64,
    /// The digest of the bytes it held.
    digest: u64,
    /// Its uploads.
    uploads: u32,
}

impl Before {
    /// What `copy` holds and how it stands now.
    fn of(copy: &Arc<PcTexture>) -> Self {
        Self {
            copy: Arc::clone(copy),
            state: copy.state(),
            taken: copy.taken.load(Ordering::Acquire),
            digest: copy.digest.load(Ordering::Acquire),
            uploads: copy.uploads.load(Ordering::Relaxed),
        }
    }

    /// Puts it all back, so the copy is asked again as though the upload
    /// had never been recorded.
    pub fn put_back(self) {
        self.copy.swap_state(self.state);
        self.copy.taken.store(self.taken, Ordering::Release);
        self.copy.digest.store(self.digest, Ordering::Release);
        self.copy.uploads.store(self.uploads, Ordering::Relaxed);
    }
}

/// Records into `list` the upload `staged` into `copy`: a first upload of a
/// copy cut from a block of the card's memory after the aliasing barrier
/// its piece takes, as the reference records one; the copy moved from its
/// tracked state to copy-dest, which it is then, every subresource copied
/// from the staging buffer, which the list holds, counted among the bytes
/// lead-ins hold on the card, `crate::list::staging`, and what the copy
/// holds noted. What it held and how it stood before, to put back should
/// the list never go to the queue.
pub fn record_staged(list: &mut HostList, copy: &Arc<PcTexture>, staged: Staged) -> Before {
    let before = Before::of(copy);
    if copy.taken.load(Ordering::Acquire) == 0 && super::pool::in_card_block(copy.texture()) {
        super::pool::begin_use(list.list(), copy.texture());
    }
    let brackets = copy.laid().map(|_| bracket(copy, ACCESS_COPY_DEST));
    if let Some((there, _)) = &brackets {
        laid::record_textures(list.list(), there);
    } else if !copy.by_title() {
        let real = copy.swap_state(COPY_DEST);
        if real != COPY_DEST {
            transition(list.list(), copy.texture(), real, COPY_DEST);
        }
    }
    record_upload(
        list.list(),
        copy.texture(),
        &staged.buffer.resource,
        &staged.placed,
    );
    if let Some((_, back)) = &brackets {
        laid::record_textures(list.list(), back);
    }
    if copy.taken.swap(staged.stamp, Ordering::AcqRel) != 0 {
        count_upload(AGAIN);
    }
    copy.digest.store(staged.digest, Ordering::Release);
    copy.uploads.fetch_add(1, Ordering::Relaxed);
    crate::list::staging::hold(list, staged.buffer);
    before
}

/// Records into the copy queue's `list` the upload `staged` into `copy`,
/// which is in the common state and is left in it, the queue taking it
/// from there: the staging buffer, to keep until the list has run, and
/// what the copy holds once it has, for [`note_ahead`].
pub fn record_ahead(
    list: &ID3D12GraphicsCommandList,
    copy: &PcTexture,
    staged: Staged,
) -> (Buffer, (u64, u64)) {
    record_upload(
        list,
        copy.texture(),
        &staged.buffer.resource,
        &staged.placed,
    );
    (staged.buffer, (staged.stamp, staged.digest))
}

/// Notes that an upload [`record_ahead`] recorded into `copy` has run,
/// its stamp and digest `held`: the copy is filled, and on the card for
/// every list from now on, as the copy queue's work has finished.
pub fn note_ahead(copy: &PcTexture, (stamp, digest): (u64, u64)) {
    if copy.taken.swap(stamp.max(1), Ordering::AcqRel) != 0 {
        count_upload(AGAIN);
    }
    copy.digest.store(digest, Ordering::Release);
    copy.uploads.fetch_add(1, Ordering::Relaxed);
    copy.note_uploaded(crate::host::made().map_or(1, Host::finished));
}

/// Notes `copy` filled on the card from the texture whose memory it lies
/// in, by a list that copies that texture into it: views show it from
/// then on, as they show a copy an upload filled.
pub fn note_filled_on_card(copy: &PcTexture) {
    if copy
        .taken
        .compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
    {
        copy.uploads.fetch_add(1, Ordering::Relaxed);
    }
}

/// `RAVANA_UPLOAD_STAGE_MB`: the bytes uploads may stage in a window, in
/// MiB.
static STAGE_MB: ravana_core::switches::Number =
    ravana_core::switches::Number::new("RAVANA_UPLOAD_STAGE_MB");

/// `RAVANA_UPLOAD_STAGE_MS`: the time uploads may take staging in a
/// window, in milliseconds; 8 unless set.
static STAGE_MS: ravana_core::switches::Number =
    ravana_core::switches::Number::new("RAVANA_UPLOAD_STAGE_MS");

/// The longest a staging window lasts, in milliseconds, for a title that
/// presents no frames.
const WINDOW_MS: u64 = 33;

/// What staging spent: the frame and the moment its window began, and the
/// bytes and microseconds spent in it.
static SPENT: Mutex<Spent> = Mutex::new(Spent::new());

/// What staging spent in a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spent {
    /// The frame the window is in.
    frame: u64,
    /// When it began, in the sweep's milliseconds.
    began: u64,
    /// The bytes staged in it.
    bytes: u64,
    /// The microseconds staging took in it.
    micros: u64,
}

impl Spent {
    /// Nothing spent.
    pub const fn new() -> Self {
        Self {
            frame: 0,
            began: 0,
            bytes: 0,
            micros: 0,
        }
    }

    /// Whether another upload may be staged in frame `frame` at `now`
    /// milliseconds within `bytes` and `micros` a window: always as a new
    /// window begins, at a new frame or 33 ms on, and while nothing was
    /// staged in it; else while both stay under.
    pub const fn allows(&self, frame: u64, now: u64, (bytes, micros): (u64, u64)) -> bool {
        self.frame != frame
            || now >= self.began + WINDOW_MS
            || self.bytes == 0
            || (self.bytes < bytes && self.micros < micros)
    }

    /// Counts `bytes` staged in `micros` in frame `frame` at `now`
    /// milliseconds, a new window begun when [`Spent::allows`] says one
    /// begins.
    pub const fn spend(&mut self, frame: u64, now: u64, (bytes, micros): (u64, u64)) {
        if self.frame != frame || now >= self.began + WINDOW_MS {
            *self = Self {
                frame,
                began: now,
                bytes: 0,
                micros: 0,
            };
        }
        self.bytes = self.bytes.saturating_add(bytes);
        self.micros = self.micros.saturating_add(micros);
    }
}

impl Default for Spent {
    /// Nothing spent.
    fn default() -> Self {
        Self::new()
    }
}

/// The bytes uploads may stage in a window, spec 07 3.13's texture budget:
/// `RAVANA_UPLOAD_STAGE_MB` when set; else by the card's `line`, 96 MiB
/// up to 6 GiB, 384 MiB from 20 GiB, 256 MiB over 12 GiB, and 192 MiB
/// otherwise or with none known; at most what the PC's memory `tier`
/// allows, 128 MiB with limited host RAM.
pub fn stage_bytes(line: u64, tier: ravana_sys::memory::Tier) -> u64 {
    if let Some(mib) = STAGE_MB.get() {
        return u64::try_from(mib.max(1)).unwrap_or(1) << 20;
    }
    let mib: u64 = match line {
        0 => 192,
        line if line <= 6 << 30 => 96,
        line if line >= 20 << 30 => 384,
        line if line > 12 << 30 => 256,
        _ => 192,
    };
    let most = ravana_sys::memory::Tiered::of(tier).stage_most_mib;
    most.map_or(mib, |most| mib.min(most)) << 20
}

/// Whether the bytes uploads may stage in a window are set by hand.
pub fn window_set() -> bool {
    STAGE_MB.get().is_some()
}

/// The bytes uploads may stage in a window now, by the card's line and
/// the PC's memory.
pub fn window_bytes() -> u64 {
    stage_bytes(super::room::accounts()[0].1, ravana_sys::memory::tier())
}

/// The bytes and microseconds uploads may stage in a window.
fn stage_budget() -> (u64, u64) {
    let millis = STAGE_MS.get().unwrap_or(8).max(1);
    (window_bytes(), u64::try_from(millis).unwrap_or(8) * 1_000)
}

/// Whether another upload may be staged now: always while the title
/// presents no frames, as there is then no frame to keep smooth; else as
/// [`Spent::allows`] says for this frame and the staging budget.
pub fn may_stage() -> bool {
    if !crate::queue::presenting() {
        return true;
    }
    let frame = crate::queue::presents();
    let now = super::room::now_ms();
    SPENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .allows(frame, now, stage_budget())
}

/// Counts `bytes` staged in `took`.
pub fn spend(bytes: u64, took: Duration) {
    let frame = crate::queue::presents();
    let now = super::room::now_ms();
    let micros = u64::try_from(took.as_micros()).unwrap_or(u64::MAX);
    SPENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .spend(frame, now, (bytes, micros));
}

/// Uploads left for a later submission, oldest first.
static CARRIED: Mutex<Vec<Upload>> = Mutex::new(Vec::new());

/// The most uploads left for later: beyond them an upload waits for its
/// next asking.
const MOST_CARRIED: usize = 4_096;

/// Leaves `upload` for a later submission, once for its copy, while fewer
/// than 4,096 wait; counted.
pub fn carry(upload: &Upload) {
    count_upload(LEFT);
    let mut carried = CARRIED.lock().unwrap_or_else(PoisonError::into_inner);
    if carried.len() < MOST_CARRIED
        && !carried
            .iter()
            .any(|kept| Arc::ptr_eq(&kept.copy, &upload.copy))
    {
        carried.push(upload.clone());
    }
}

/// The uploads left for a later submission, taken for this one.
pub fn carried() -> Vec<Upload> {
    std::mem::take(&mut *CARRIED.lock().unwrap_or_else(PoisonError::into_inner))
}

/// Whether every list that may read `copy` now finds its picture on the
/// card: always one the card renders, holds depth in or writes, or one it
/// wrote; a game-filled one once the submission that ran its first upload
/// has finished, or its upload ahead of the lists has landed, or its
/// upload was given up for good, which leaves it as it is. Once found so
/// it is taken as so from then on, with no question to the card.
pub fn on_card(copy: &PcTexture) -> bool {
    if copy.there.load(Ordering::Acquire)
        || copy.flags & (RENDER_TARGET | DEPTH_STENCIL | UNORDERED) != 0
        || copy.is_written()
    {
        return true;
    }
    let at = copy.uploaded_in();
    let there = at != 0 && crate::host::made().is_some_and(|host| host.finished() >= at);
    if there {
        copy.there.store(true, Ordering::Release);
    }
    there
}

/// Whether `copy` wants title memory `[from, to)` uploaded in frame
/// `frame` (none while the title presents none), asked of the write log,
/// spec 07 3.8: the stamp to note, at least 1, and how it is checked.
/// Written since its last upload, it is due unread; guarded and unwritten,
/// it is digested all the same on its turn every 8 frames, in the 64
/// frames from its first asking and after a digest found a change the log
/// did not see, or when asked to go `now`; where the log cannot answer,
/// the upload is due and its bytes' digest decides.
fn due(
    copy: &PcTexture,
    (from, to): (usize, usize),
    frame: Option<u64>,
    now: bool,
) -> Option<(u64, Check)> {
    let taken = copy.taken.load(Ordering::Acquire);
    let _caller = ravana_watch::ask::asking_for("texture due");
    let mut written = Vec::new();
    let Some(stamp) = ravana_watch::ask::query(from, to, true, &mut written) else {
        return Some((taken.max(1), Check::Unwatched));
    };
    let stamp = stamp.max(1);
    let hot = frame.is_some_and(|frame| {
        let until = copy.hot_until.load(Ordering::Acquire);
        if until == 0 {
            copy.hot_until.store(frame + HOT_FRAMES, Ordering::Release);
        }
        TEXTURE_HOT.on() && (until == 0 || frame < until)
    });
    if taken == 0 || written.iter().any(|&(_, at)| at > taken) {
        return Some((stamp, Check::Written));
    }
    let looked = now || hot || frame.is_some_and(|frame| turn(frame, from));
    (TEXTURE_GUARD.on() && looked).then_some((stamp, Check::Guarded))
}

/// Whether title memory of `copy` with `digest` changed since its last
/// upload, as the upload checked as `check` in frame `frame` found it: a
/// memory the write log cannot answer for told it, and a guarded one that
/// changed unseen kept hot for 64 frames.
fn changed_found(copy: &PcTexture, (check, frame): (Check, Option<u64>), digest: u64) -> bool {
    let changed =
        copy.taken.load(Ordering::Acquire) == 0 || copy.digest.load(Ordering::Acquire) != digest;
    if let Some(frame) = frame {
        match check {
            Check::Unwatched => copy
                .unwatched
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .found(frame, changed),
            Check::Guarded if changed && TEXTURE_HOT.on() => {
                copy.hot_until.store(frame + HOT_FRAMES, Ordering::Release);
            }
            _ => {}
        }
    }
    changed
}

/// The multipliers and seeds of [`digest_at`]: odd 64-bit constants with
/// their bits well spread.
const DIGEST_KEYS: [u64; 8] = [
    0x9e37_79b9_7f4a_7c15,
    0xc2b2_ae3d_27d4_eb4f,
    0x1656_67b1_9e37_79f9,
    0x85eb_ca77_c2b2_ae63,
    0x27d4_eb2f_1656_67c5,
    0xff51_afd7_ed55_8ccd,
    0xc4ce_b9fe_1a85_ec53,
    0xd6e8_feb8_6659_fd93,
];

/// The high and low halves of the full product of `a` and `b`, folded
/// into one word.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the two halves of a 128-bit product"
)]
fn fold(a: u64, b: u64) -> u64 {
    let product = u128::from(a) * u128::from(b);
    (product as u64) ^ ((product >> 64) as u64)
}

/// A digest of `bytes`, to tell whether a texture's memory changed, as
/// `digest_at` takes it.
pub fn digest_of(bytes: &[u8]) -> u64 {
    unsafe { digest_at(bytes.as_ptr(), bytes.len()) }
}

/// A digest of the `length` bytes at `at`, to tell whether a texture's
/// memory changed, spec 07 3.8's digest: four lanes of folded
/// multiplications, each taking 16 bytes of every 64, the last block
/// padded with zeros, then the lanes and the length folded together. Not
/// a cryptographic hash, which cost four times the detiling it spared;
/// nothing makes textures up to collide.
///
/// # Safety
///
/// The `length` bytes at `at` are readable; others may write them
/// meanwhile, which only makes the digest one of what they held.
unsafe fn digest_at(at: *const u8, length: usize) -> u64 {
    let word = |offset: usize| {
        let place = at.wrapping_add(offset).cast::<[u8; 8]>();
        u64::from_le_bytes(unsafe { place.read_unaligned() })
    };
    let mut lanes = [
        DIGEST_KEYS[0],
        DIGEST_KEYS[1],
        DIGEST_KEYS[2],
        DIGEST_KEYS[3],
    ];
    let mix = |lanes: &mut [u64; 4], words: [u64; 8]| {
        for (index, lane) in lanes.iter_mut().enumerate() {
            let (low, high) = (words[2 * index], words[2 * index + 1]);
            *lane = fold(low ^ DIGEST_KEYS[4 + index], high ^ *lane)
                .wrapping_add(low.rotate_left(23) ^ lane.rotate_left(41))
                ^ high;
        }
    };
    let blocks = length / 64;
    for block in 0..blocks {
        let first = block * 64;
        mix(
            &mut lanes,
            std::array::from_fn(|index| word(first + index * 8)),
        );
    }
    let rest = length - blocks * 64;
    let mut last = [0_u8; 64];
    let tail = unsafe { std::slice::from_raw_parts(at.wrapping_add(blocks * 64), rest) };
    last[..rest].copy_from_slice(tail);
    let (words, _) = last.as_chunks::<8>();
    mix(
        &mut lanes,
        std::array::from_fn(|index| u64::from_le_bytes(words[index])),
    );
    let length = length as u64;
    let low = fold(lanes[0] ^ DIGEST_KEYS[1], lanes[1] ^ length)
        ^ fold(lanes[2] ^ DIGEST_KEYS[3], lanes[3] ^ DIGEST_KEYS[5]);
    let high = fold(lanes[0].rotate_left(32) ^ DIGEST_KEYS[6], lanes[2] ^ length)
        ^ fold(
            lanes[1].rotate_left(32) ^ DIGEST_KEYS[7],
            lanes[3] ^ DIGEST_KEYS[2],
        );
    low ^ high.rotate_left(17)
}

/// Whether a digest in place of memory in one of the game's heaps committed
/// whole reads it with nothing asked: `RAVANA_COMMITTED_HEAPS`, on unless
/// 0.
static COMMITTED_HEAPS: ravana_core::switches::Flag = ravana_core::switches::Flag::new(
    "RAVANA_COMMITTED_HEAPS",
    ravana_core::switches::Rule::OnUnlessZero,
);

/// The digest of title memory `[from, from + size)` taken where it lies,
/// spec 07 3.8's digest in place: with `RAVANA_COMMITTED_HEAPS`, in one of the game's heaps committed
/// whole, read with nothing asked, as no view maps there and it is
/// readable for the run; elsewhere its mapping held steady meanwhile, none
/// where book views show any of it, a change of mapping is under way, or
/// not all of it is committed and readable, when it is read as before.
pub fn digest_in_place(from: usize, size: usize) -> Option<u64> {
    if COMMITTED_HEAPS.on() && ravana_watch::reservations::in_committed_heap(from, size) {
        let at = std::ptr::with_exposed_provenance::<u8>(from);
        return Some(unsafe { digest_at(at, size) });
    }
    let mut runs = Vec::new();
    ravana_watch::hooks::book_runs(from, size, &mut runs);
    if !runs.is_empty() {
        return None;
    }
    let _steady = ravana_watch::mapping::try_read_in_place()?;
    if !ravana_sys::vm::readable(from, size) {
        return None;
    }
    let at = std::ptr::with_exposed_provenance::<u8>(from);
    Some(unsafe { digest_at(at, size) })
}

/// The host's footprints of the first `count` subresources of `texture`
/// in a staging buffer, as the upload uses them and as the copies name
/// them, and the bytes they take together.
fn footprints_of(
    host: &Host,
    texture: &ID3D12Resource,
    count: u32,
) -> Option<(Vec<Footprint>, Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>, u64)> {
    let shape = unsafe { texture.GetDesc() };
    let length = usize::try_from(count).ok()?;
    let mut placed = vec![D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); length];
    let mut rows = vec![0_u32; length];
    let mut total = 0_u64;
    unsafe {
        host.device().GetCopyableFootprints(
            &raw const shape,
            0,
            count,
            0,
            Some(placed.as_mut_ptr()),
            Some(rows.as_mut_ptr()),
            None,
            Some(&raw mut total),
        );
    }
    let footprints = placed
        .iter()
        .zip(&rows)
        .map(|(place, &rows)| {
            Some(Footprint {
                offset: usize::try_from(place.Offset).ok()?,
                row_pitch: usize::try_from(place.Footprint.RowPitch).ok()?,
                rows: usize::try_from(rows).ok()?,
                depth: usize::try_from(place.Footprint.Depth).ok()?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    (total != u64::MAX).then_some((footprints, placed, total))
}

/// Records into `list` zeros over every subresource of `copy`, which is
/// in copy-dest: a staging buffer at the host's footprints filled with
/// zeros, held by the list until it has run, copied in level by level and
/// slice by slice. Nothing when the host gives no staging memory.
pub fn record_zeros(list: &mut HostList, copy: &PcTexture) {
    let Some(host) = crate::host::made() else {
        return;
    };
    let shape = unsafe { copy.texture().GetDesc() };
    let slices = if shape.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D {
        1
    } else {
        u32::from(shape.DepthOrArraySize)
    };
    let count = u32::from(shape.MipLevels) * slices;
    let Some((_, placed, total)) = footprints_of(host, copy.texture(), count) else {
        return;
    };
    let Some(buffer) = factory::upload(host, total) else {
        return;
    };
    let Ok(length) = usize::try_from(total) else {
        return;
    };
    let zeros = std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu);
    unsafe { std::ptr::write_bytes(zeros, 0, length) };
    record_upload(list.list(), copy.texture(), &buffer.resource, &placed);
    list.hold_pooled(buffer);
}

/// Records into `list` the copies of every subresource from `staging` at
/// `placed` into `texture`, which is in copy-dest.
fn record_upload(
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    staging: &ID3D12Resource,
    placed: &[D3D12_PLACED_SUBRESOURCE_FOOTPRINT],
) {
    for (index, place) in (0_u32..).zip(placed) {
        let target = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(texture.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: index,
            },
        };
        let source = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(staging.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: *place,
            },
        };
        unsafe { list.CopyTextureRegion(&raw const target, 0, 0, 0, &raw const source, None) };
        drop(ManuallyDrop::into_inner(target.pResource));
        drop(ManuallyDrop::into_inner(source.pResource));
    }
}

/// A transition of every subresource of `texture` from `before` to
/// `after`, holding a reference to the texture until [`barrier_done`]
/// drops it.
fn transition_barrier(texture: &ID3D12Resource, before: u32, after: u32) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: ManuallyDrop::new(Some(texture.clone())),
                Subresource: ALL_SUBRESOURCES,
                StateBefore: D3D12_RESOURCE_STATES(before.cast_signed()),
                StateAfter: D3D12_RESOURCE_STATES(after.cast_signed()),
            }),
        },
    }
}

/// Drops the reference a barrier [`transition_barrier`] made holds.
fn barrier_done(barrier: D3D12_RESOURCE_BARRIER) {
    let made = ManuallyDrop::into_inner(unsafe { barrier.Anonymous.Transition });
    drop(ManuallyDrop::into_inner(made.pResource));
}

/// Records into `list` a transition of every subresource of `texture`
/// from `before` to `after`.
pub fn transition(
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
    before: u32,
    after: u32,
) {
    let barrier = transition_barrier(texture, before, after);
    unsafe { list.ResourceBarrier(std::slice::from_ref(&barrier)) };
    barrier_done(barrier);
}

/// Records into `list` in one call a transition of every subresource of
/// each texture of `moves` from the first state given with it to the
/// second, no texture named twice.
pub fn transitions(list: &ID3D12GraphicsCommandList, moves: &[(&ID3D12Resource, u32, u32)]) {
    let barriers: Vec<D3D12_RESOURCE_BARRIER> = moves
        .iter()
        .map(|&(texture, before, after)| transition_barrier(texture, before, after))
        .collect();
    unsafe { list.ResourceBarrier(&barriers) };
    barriers.into_iter().for_each(barrier_done);
}

#[cfg(test)]
mod tests;
