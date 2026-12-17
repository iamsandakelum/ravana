//! Host ray-tracing structures in place of the console builder's, spec 15
//! 3.3, with ray tracing on the card's hardware, or with
//! `RAVANA_HOST_STRUCTURES=1` and ray tracing not set off, on a card that
//! answers DXR 1.1; otherwise nothing here runs. A build the
//! title asks of the builder, read at its call, is recorded at that place
//! of the title's list as host DXR work: a bottom level from its triangles,
//! its vertices and indices read through their copies on the card and each
//! transform as the title's bytes at the call; a top level from its
//! instances as the title wrote them, made on the card as the list runs,
//! each bottom level named by its title address given as the host
//! structure built there, or with no structure and a mask of 0 where none
//! was (`instances`). Bottom levels are recorded before top
//! levels, a wait for every unordered access before and after each. With
//! `RAVANA_RT_AT_CALL`, on unless 0, every build and update of a call is
//! recorded at the call, none held for a later frame; an update updates
//! the structure standing at its destination, in place, where that one
//! was built for updates and is of its shape (as many instances, or
//! geometries of the same flags, formats, counts and transforms); an
//! instance naming no structure has a mask of 0 and no stand-in; no stamp
//! is checked and no bottom level is let go for room; and bottom levels
//! take the least memory on a card of less than 9 GiB of its own, unless
//! `RAVANA_RT_MINIMIZE=0`. With it at 0, as many bottom levels a frame as
//! the frame's budget gives the card are recorded, the rest waiting for a
//! later frame (`budget`) with the bytes they read copied on the card as
//! they were at their call (`frozen`), and an update of a structure built
//! for updates and of its shape updates it, in place when the title
//! updates in place. Any other update is a full build, as a rehydrate is,
//! from its descriptions. A copy
//! clones the source's structure; a copy
//! the title asks to compact, of a structure built to be compacted, takes
//! the compacted size the card wrote as its build ended (`posted`) and
//! compacts it into a range of that size, else clones it. A copy finding
//! no source its list may read builds it first from the job the title
//! asked there before the copy, unless `RAVANA_RT_COPY_SOURCES_ASKED=0`
//! (`asked`). A bottom level
//! the title builds neither for updates nor to be compacted is built to
//! be compacted, and once the card wrote its compacted size Ravana copies
//! it compacted into a range of that size at the start of a later call,
//! where its entry in the book then lies, unless
//! `RAVANA_RT_OWN_COMPACTION=0`. A build's scratch is Ravana's own. Each
//! chunk of this work, a level's passes, at most 64 of its builds, a copy
//! or Ravana's compactions, sits inside an event naming it for the removal
//! records and keeps its manifest (`chunks`), so a lost card is told by the
//! chunk and the item it stopped in.
//!
//! A structure lies in Ravana's own memory, in the book of
//! structures under the title address it was built at, with the bytes the
//! title gave it there: a structure built over part of another's ends the
//! other, as the title's memory there was given again, and one whose
//! memory the title gives back ends with it, every one in a block given
//! back too, but the bottom level standing at a block's own address alone
//! while the block holds more, as the title's arena hands out its first
//! range there, unless `RAVANA_RT_FIRST_RANGES=0`; once every structure
//! call the title made before the give-back is sent, and only what those
//! calls put, unless `RAVANA_RT_GIVE_BACKS_IN_ORDER=0` (`order`). A
//! bottom level a call asked there before the give-back never stands after
//! it, wherever its build waited, unless `RAVANA_RT_GIVE_BACKS_WIN=0`. A
//! bottom level the title rehydrates from its prebuilt archives lies in
//! the streamed memory its archive came in, which the title never gives
//! back through the call structures go back through: it ends as that
//! streamed memory is released, in the same order, unless
//! `RAVANA_RT_STREAMED_RELEASES=0` ([`released`]). A structure the title
//! builds or copies in its arena of bottom levels spans the range the
//! arena handed out there, as the arena tells it at the call, unless
//! `RAVANA_RT_ARENA_SPANS=0` (`spanned`), so one put next to it never
//! takes it out as one over its bytes. What a
//! list does to the book is seen by other lists only once it is sent, in
//! the order the card runs them (`book`), and every build or copy takes a
//! range of its own, as the card may still read the one standing for a
//! list sent before; only an update in place writes where its source
//! lies, and, unless
//! `RAVANA_RT_TOPS_IN_PLACE=0` or `RAVANA_ORDERED_NAMES=0`, a top level
//! built whole where the one built whole last recorded at its address lies
//! when that range takes it (`homes`). A dispatch binds a top level's
//! range as it is recorded,
//! often before the list building that top level again is sent, and the
//! card runs it after that build: the title builds its top levels every
//! frame around where the camera stands, so one bound from the frame
//! before would put every traced thing off by the camera's movement since.
//! A list keeps every range it builds, copies or reads, and a top level's
//! range and instance array hold the bottom levels and copies that what
//! the card finds written in them last may name, the list putting another
//! there keeping those named before until its reset (`book`), so no range
//! is used again while anything may still read it.
//!
//! A geometry in the console's packed index format or of its quantised
//! positions is unpacked on the card first into 16-bit indices or 32-bit
//! float positions, which its build reads (`decode`), and a geometry's own
//! 16 or 32-bit indices and 32 and 16-bit float positions are copied there
//! first, never read past the bytes the copy holds: every triangle naming a
//! vertex at or past the geometry's count made empty and every vertex with
//! a coordinate not finite or past 1e6 made NaN, or, for a structure built
//! for updates and an update, the geometry's first vertex, as an update may
//! not turn a triangle active or inactive; so a build never reads past its
//! vertices nor meets a position it cannot bound, either of which can keep
//! the card's builder from ending until Windows takes the card back. Where
//! the processor reads a geometry's indices naming a vertex past its count
//! and the copy on the card holds the vertices to the furthest, it is built
//! with them, counted and the first said. Geometries of boxes are not built: their structure is not,
//! counted. A rehydrate whose inputs the cache holds serialized is
//! restored by a copy in place of its build, and one it does not is kept
//! once built, unless `RAVANA_RT_CACHE=0` (`cache`).

mod asked;
pub(crate) mod book;
mod budget;
mod cache;
pub(crate) mod chunks;
mod cost;
mod decode;
pub(crate) mod evict;
mod frozen;
mod homes;
mod instances;
mod nameless;
mod order;
mod positions;
mod posted;
mod record;
mod reserved;
mod slabs;
mod stamps;
mod timing;
mod top;

#[cfg(test)]
mod ledger;
#[cfg(test)]
mod replay;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use ravana_core::graphics::RayTracing;
use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC,
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0, D3D12_ELEMENTS_LAYOUT_ARRAY,
    D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE, D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_CLONE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_DESERIALIZE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL, D3D12_RAYTRACING_GEOMETRY_DESC,
    D3D12_RAYTRACING_GEOMETRY_DESC_0, D3D12_RAYTRACING_GEOMETRY_FLAGS,
    D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC, D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    ID3D12Device5, ID3D12GraphicsCommandList4,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R16_UINT, DXGI_FORMAT_R32G32B32_FLOAT, DXGI_FORMAT_UNKNOWN,
};

use crate::host::Host;
use crate::list::host::HostList;
use crate::list::object::List;
use crate::memory::factory::{self, Buffer};
use crate::object::Object;
use book::BOOK;
use slabs::Range;
pub use top::{array, binds, bound, pool};

/// Whether the title's structures are built on the host:
/// `RAVANA_HOST_STRUCTURES=1`.
static STRUCTURES: Flag = Flag::new("RAVANA_HOST_STRUCTURES", Rule::OnlyIfOne);

/// Whether bottom levels the title builds neither for updates nor to be
/// compacted are built to be compacted and compacted on Ravana's own once
/// their compacted sizes are written: `RAVANA_RT_OWN_COMPACTION`, on
/// unless 0.
static OWN_COMPACTION: Flag = Flag::new("RAVANA_RT_OWN_COMPACTION", Rule::OnUnlessZero);

/// Whether structures built for updates are copied whole where the title
/// asks them compacted, under the compatibility layer on an NVIDIA card:
/// `RAVANA_LAYER_KEEP_UPDATABLE`, on unless 0.
static LAYER_KEEP_UPDATABLE: Flag = Flag::new("RAVANA_LAYER_KEEP_UPDATABLE", Rule::OnUnlessZero);

/// Whether structure copies get a full barrier on each side under the
/// compatibility layer on an NVIDIA card:
/// `RAVANA_LAYER_STRUCTURE_COPY_WAITS`, on unless 0.
static LAYER_COPY_WAITS: Flag = Flag::new("RAVANA_LAYER_STRUCTURE_COPY_WAITS", Rule::OnUnlessZero);

/// The full barriers recorded around structure copies, for the tests.
#[cfg(test)]
pub(crate) static WHOLE_COPY_WAITS: AtomicU64 = AtomicU64::new(0);

/// Whether structure copies on `host` get a full barrier on each side:
/// under the compatibility layer on an NVIDIA card, unless
/// `RAVANA_LAYER_STRUCTURE_COPY_WAITS` is 0.
fn copies_waited_whole(host: &Host) -> bool {
    ravana_sys::layer::layered() && host.nvidia() && LAYER_COPY_WAITS.on()
}

/// Records on `list` of `host`, on one side of structure copies, a wait
/// for every unordered access, and where [`copies_waited_whole`] a full
/// barrier too: the D3D12-to-Vulkan layer gives that wait the stages of
/// builds, traces and shaders but not the stage its structure copies run
/// in.
pub(super) fn copy_wait(host: &Host, list: &ID3D12GraphicsCommandList4) {
    unsafe { list.ResourceBarrier(&[crate::list::barrier::every_access()]) };
    if copies_waited_whole(host) {
        crate::list::barrier::everything(host.device(), list);
        #[cfg(test)]
        WHOLE_COPY_WAITS.fetch_add(1, Ordering::Relaxed);
    }
}

/// Whether the title's structure work goes to the card at its call, in its
/// list: every build and update of a call recorded there, none held for a
/// later frame, an update in place at its destination, an instance naming
/// none masked with no stand-in, no stamp checked and no bottom level let
/// go for room: `RAVANA_RT_AT_CALL`, on unless 0.
static AT_CALL: Flag = Flag::new("RAVANA_RT_AT_CALL", Rule::OnUnlessZero);

/// Whether bottom levels are built with the least memory on a card of less
/// than [`MINIMIZE_UNDER`] of its own while structure work goes at its
/// call: `RAVANA_RT_MINIMIZE`, on unless 0.
static MINIMIZE: Flag = Flag::new("RAVANA_RT_MINIMIZE", Rule::OnUnlessZero);

/// The card memory of its own under which bottom levels are built with the
/// least memory: 9 GiB.
const MINIMIZE_UNDER: u64 = 9 << 30;

/// Whether host structures' memory is bound by the card's:
/// `RAVANA_RT_MEMORY_BOUND`, on unless 0.
static MEMORY_BOUND: Flag = Flag::new("RAVANA_RT_MEMORY_BOUND", Rule::OnUnlessZero);

/// Whether that bound weighs a build by the memory it would add, the room
/// free in what host structures took already taking its share:
/// `RAVANA_RT_FREE_ROOM`, on unless 0.
static FREE_ROOM: Flag = Flag::new("RAVANA_RT_FREE_ROOM", Rule::OnUnlessZero);

/// Of the bytes `budget` reckons a bottom level takes, 128 a triangle, the
/// bytes its copy of triangles takes, 36 a triangle.
const COPY_OF_RECKONED: (u64, u64) = (36, 128);

/// Whether a top level built whole is built in the range of the one built
/// whole last recorded at its address, else of the top level the list
/// finds standing there, where that takes it, its range made with room
/// for more instances, while what a list does to the book waits for it to
/// be sent: `RAVANA_RT_TOPS_IN_PLACE`, on unless 0.
static TOPS_IN_PLACE: Flag = Flag::new("RAVANA_RT_TOPS_IN_PLACE", Rule::OnUnlessZero);

/// Whether memory the title gives back at the address of one of its blocks
/// of structure memory ends the bottom level standing or waiting to be
/// built there alone while the block holds other bottom levels or builds
/// waiting for it, as the first range the title's arena hands out lies at
/// its block's address: `RAVANA_RT_FIRST_RANGES`, on unless 0.
static FIRST_RANGES: Flag = Flag::new("RAVANA_RT_FIRST_RANGES", Rule::OnUnlessZero);

/// Whether a copy whose source the frame's budget gave on another list not
/// sent yet builds that source again first: `RAVANA_RT_COPY_SOURCES_AGAIN`,
/// on unless 0.
static SOURCES_AGAIN: Flag = Flag::new("RAVANA_RT_COPY_SOURCES_AGAIN", Rule::OnUnlessZero);

/// Whether a structure the title builds or copies in its arena of bottom
/// levels spans the range the arena handed out there:
/// `RAVANA_RT_ARENA_SPANS`, on unless 0.
static ARENA_SPANS: Flag = Flag::new("RAVANA_RT_ARENA_SPANS", Rule::OnUnlessZero);

/// What tells the bytes of the range the title's arena of bottom levels
/// handed out at a title address, none where it handed out none there.
type Teller = fn(u64) -> Option<u64>;

/// The arena's [`Teller`], once the runtime knows the arena.
static SPANS: std::sync::OnceLock<Teller> = std::sync::OnceLock::new();

/// Of the structures the title built or copied in its arena since the
/// start: those that span the range it handed out, and of them those whose
/// range is smaller than the size told for their shape.
static ARENA_SPANNED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Whether streamed memory the title releases ends the structures put in
/// it, its prebuilt bottom levels: `RAVANA_RT_STREAMED_RELEASES`, on unless
/// 0.
static STREAMED_RELEASES: Flag = Flag::new("RAVANA_RT_STREAMED_RELEASES", Rule::OnUnlessZero);

/// The instances a top level's range and array take room for at least
/// while top levels are built in place.
const TOP_ROOM_LEAST: u32 = 64;

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread builds each top level in a range of
    /// its own, as `RAVANA_RT_TOPS_IN_PLACE=0` has it; off for every other
    /// test.
    static TOPS_MOVED_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether a test on this thread gives back a block with every
    /// structure in it wherever memory goes back at its address, as
    /// `RAVANA_RT_FIRST_RANGES=0` has it; off for every other test.
    static WHOLE_BLOCKS_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether a test on this thread compacts on Ravana's own, as the
    /// switch says; off for every other test.
    static OWN_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether a test on this thread refuses a copy whose source waits on
    /// another list, as `RAVANA_RT_COPY_SOURCES_AGAIN=0` has it; off for
    /// every other test.
    static SOURCES_LEFT_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether a test on this thread leaves structures standing as their
    /// streamed memory is released, as `RAVANA_RT_STREAMED_RELEASES=0` has
    /// it; off for every other test.
    static STREAMED_KEPT_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// What tells a test on this thread the ranges of the title's arena, in
    /// place of the runtime's; none for every other test, whose arena tells
    /// nothing.
    static SPANS_TESTED: std::cell::Cell<Option<Teller>> = const { std::cell::Cell::new(None) };
    /// The bytes host structures' memory is bound to for a test on this
    /// thread, in place of the card's; none for every other test.
    static BOUND_TESTED: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
    /// Whether a test on this thread has the card past its memory target,
    /// host structures' own memory with room; off for every other test.
    static OVER_TARGET_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether a test on this thread weighs a build by all the memory it is
    /// reckoned to take, as `RAVANA_RT_FREE_ROOM=0` has it; off for every
    /// other test.
    pub(super) static FREE_ROOM_LEFT_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether a test on this thread has structure work go at its call, as
    /// `RAVANA_RT_AT_CALL` says; off for every other test.
    pub(super) static AT_CALL_TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the title's structure work goes to the card at its call: the
/// switch, and in a test only on the thread that asks for it.
fn at_call() -> bool {
    #[cfg(test)]
    if !AT_CALL_TESTED.get() {
        return false;
    }
    AT_CALL.on()
}

/// Whether bottom levels are built with the least memory: while structure
/// work goes at its call, with `RAVANA_RT_MINIMIZE` on, on a card of less
/// than [`MINIMIZE_UNDER`] of its own memory, as nothing holds a build back
/// for memory then. Their sizes told the title follow, so its own memory
/// for structures counts them as built.
pub(crate) fn minimized() -> bool {
    at_call() && MINIMIZE.on() && small_card()
}

/// Whether the host's card has less than [`MINIMIZE_UNDER`] of its own
/// memory, as its adapter tells, found once the host device is made; no
/// before, or where the adapter tells none.
fn small_card() -> bool {
    static SMALL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if let Some(&small) = SMALL.get() {
        return small;
    }
    let own = crate::host::made()
        .and_then(Host::adapter)
        .and_then(crate::video::own_memory);
    own.is_some_and(|own| *SMALL.get_or_init(|| own < MINIMIZE_UNDER))
}

/// The bottom levels Ravana compacts on its own once the card writes their
/// compacted sizes, each by title address with the range it was built in.
static PENDING: Mutex<Vec<(u64, std::sync::Weak<Range>)>> = Mutex::new(Vec::new());

/// The most compactions of its own a call records.
const OWN_A_CALL: usize = 64;

/// The update flag of a build, the console's and the host's.
const UPDATE: u32 = 0x20;

/// The build flag that lets a structure take updates.
const ALLOW_UPDATE: u32 = 0x1;

/// The build flag that lets a structure be compacted.
const ALLOW_COMPACTION: u32 = 0x2;

/// The console's copy mode that compacts, the host's.
const COMPACT: u32 = 1;

/// The bytes the upload memory gives a transform or an instance.
const PIECE: u64 = 64;

/// The dwords an instance array holds at least: its count and one entry,
/// a copy's place and a transform.
const ARRAY_LEAST: u64 = 14;

/// The dwords an instance array gives an instance: its copy's place and
/// its transform.
const ARRAY_ENTRY: u64 = 13;

/// What a cut of the buffer the passes before a call's builds write is a
/// multiple of.
const CUT: u64 = 256;

/// The most builds a chunk of a level's builds holds.
const CHUNK_BUILDS: usize = 64;

/// The most scratch a chunk of a level's builds takes with the cost
/// budget, one build taking more going alone.
const CHUNK_SCRATCH: u64 = 32 << 20;

/// The most nanoseconds of estimate a chunk of a level's builds holds with
/// the cost budget, one build holding more going alone.
const CHUNK_NANOS: u64 = 8_000_000;

/// What a list keeps alive.
type Kept = Arc<dyn std::any::Any + Send + Sync>;

/// The name structure work is stamped under on the card's clock: the
/// bottom levels, the compactions and the copies.
const STAMPED: &str = "ray-tracing structures";

/// The name the top levels' work is stamped under on the card's clock:
/// their instances made and their builds.
const STAMPED_TOPS: &str = "ray-tracing top levels";

/// The console's format of positions of three 32-bit floats.
const FLOATS: u32 = 6;

/// The console's format of positions of four 16-bit floats, the fourth
/// not read.
const FOUR_HALVES: u32 = 10;

/// The console's format of positions of two 16-bit floats.
const TWO_HALVES: u32 = 34;

/// The bits of 1e10's magnitude as a float: a value of a transform whose
/// magnitude's bits are above them is not finite or past 1e10, as the
/// instance pass tells of a top level's instances too (`instances.hlsl`).
const FAR_BITS: u32 = 0x5015_02F9;

/// What host builds were given since the start: geometries whose indices
/// the processor read name a vertex at or past their count, those of them
/// built with the vertices to their furthest index, indices copied on the
/// card and float positions copied on the card.
static GIVEN: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Where [`GIVEN`] counts geometries whose indices pass their count.
const PAST: usize = 0;

/// Where it counts those built with the vertices to their furthest index.
const WIDENED: usize = 1;

/// Where it counts indices copied on the card.
const COPIED_INDICES: usize = 2;

/// Where it counts float positions copied on the card.
const COPIED_FLOATS: usize = 3;

/// The geometries whose indices pass their count that are said, the first.
const PAST_SAID: u64 = 16;

/// The furthest indices the processor read that are kept, by buffer.
const FURTHEST_KEPT: usize = 1 << 16;

/// The furthest index the processor read of each index buffer, by its
/// title address, its count and the bytes of an index.
type Furthest = HashMap<(u64, u32, u64), u32>;

/// The buffer the passes before a call's builds write into, the
/// console's bytes unpacked and the host instances made, with each unpack
/// and the card address it writes.
type Written = (Buffer, Vec<(decode::Unpack, u64)>);

/// A bottom level's triangles as the title describes them, read at the
/// call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Triangles {
    /// The geometry flags.
    pub flags: u32,
    /// The 3x4 transform's bytes at the call; none for none.
    pub transform: Option<[u8; 48]>,
    /// The index format, 0 for no index buffer.
    pub index_format: u32,
    /// The vertex format.
    pub vertex_format: u32,
    /// The indices.
    pub indices: u32,
    /// The vertices.
    pub vertices: u32,
    /// The index buffer's title address.
    pub index_buffer: u64,
    /// The vertex buffer's title address.
    pub vertex_buffer: u64,
    /// The bytes from one vertex to the next.
    pub stride: u64,
    /// Whether corners 0 and 2 of a packed index buffer's triangles swap.
    pub swap: bool,
}

/// What a structure is built from, read at the call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inputs {
    /// A bottom level's triangles.
    Bottom(Vec<Triangles>),
    /// A top level's instances.
    Top(Instances),
}

/// A top level's instances, 64 bytes each as the title wrote them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Instances {
    /// The title address of the first where they lie one after another,
    /// read on the card as the list runs; 0 where they lie apart.
    pub at: u64,
    /// How many.
    pub count: u32,
    /// Those lying apart, read at the call; none where they lie one after
    /// another.
    pub read: Vec<[u8; 64]>,
}

/// Why a structure was not built on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// A geometry of boxes.
    Boxes,
    /// A place of the geometries with none, or a bottom level of none.
    Empty,
    /// Descriptions the title's memory did not give.
    Unreadable,
    /// Indices in the console's packed format, with no pass to unpack them.
    PackedIndices,
    /// Positions in the console's quantised format, with no pass to unpack
    /// them.
    QuantisedPositions,
    /// An index or vertex format the host does not build from.
    Format,
    /// Vertices or indices with no copy on the card holding them whole.
    NoCopy,
    /// Vertices, a stride or indices not on the bytes the host asks.
    Alignment,
    /// A copy whose source has no host structure.
    NoSource,
    /// No room left for structures.
    NoRoom,
    /// No upload or scratch memory.
    NoMemory,
    /// A bottom level estimated to keep the card past what it may run at
    /// once (`budget`).
    Costly,
    /// A structure whose build alone kept the card past 250 ms twice, or
    /// past 1 s once, never built again (`timing`).
    Quarantined,
}

/// Every refusal, in the order [`REFUSED`] counts them.
const REFUSALS: [Refusal; 13] = [
    Refusal::Boxes,
    Refusal::Empty,
    Refusal::Unreadable,
    Refusal::PackedIndices,
    Refusal::QuantisedPositions,
    Refusal::Format,
    Refusal::NoCopy,
    Refusal::Alignment,
    Refusal::NoSource,
    Refusal::NoRoom,
    Refusal::NoMemory,
    Refusal::Costly,
    Refusal::Quarantined,
];

/// A build the title asked for, read at the call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// The title address it is built at.
    pub destination: u64,
    /// The bytes the title gave it there.
    pub span: u64,
    /// The console's build flags.
    pub flags: u32,
    /// The structure an update starts from.
    pub source: u64,
    /// What it is built from, or why it is not built.
    pub inputs: Result<Inputs, Refusal>,
}

/// A host structure, under the title address it was built at.
#[derive(Debug, Clone)]
struct Structure {
    /// Whether it is a top level.
    top: bool,
    /// The host build flags it was built with, the update flag left out.
    flags: u32,
    /// What an update of it must find alike ([`Ready::shape`]).
    shape: u64,
    /// What an update's call must name alike, as the call alone tells it
    /// ([`called_shape`]).
    called: u64,
    /// The bytes the title gave it.
    span: u64,
    /// Where it lies.
    range: Arc<Range>,
    /// A top level's table of the bottom levels standing, which holds those
    /// its instances may name and their copies once its list is sent, a
    /// copy's the one its source's range held as the copy was sent; none
    /// for a bottom level.
    held: Option<Arc<instances::Fill>>,
    /// A bottom level's copy of its triangles, or a top level's instance
    /// array; none where none was made.
    copy: Option<Arc<positions::Piece>>,
    /// Where the card writes its compacted size, for a structure built to
    /// be compacted and not compacted yet.
    compacted: Option<Arc<posted::Slot>>,
    /// The stamp its range's slot holds once the card has built it
    /// (`stamps`).
    stamp: u32,
    /// The number of the title's call that put it (`order`); 0 for none.
    born: u64,
    /// What builds a bottom level again at its address once it was let go
    /// for room and is named again (`evict`); none for a top level.
    rebuild: Option<Arc<Rebuild>>,
}

/// A bottom level's job as its last build or copy asked it at its own
/// address, and whether it was a rehydrate: what builds it again once let
/// go for room (`evict`).
pub(super) type Rebuild = (Job, bool);

/// Builds, updates, rehydrates, copies, top levels whose instances the
/// processor read, calls on no list of Ravana's, geometries whose indices
/// and whose positions were unpacked, structures ended as the title gave
/// their memory back, compactions, the bytes compacted from and to,
/// compactions asked of structures with no compacted size written, and
/// compactions of Ravana's own with the bytes they took from and to, the
/// top levels built, updated, built over one alike and built for
/// updates, with their instances, the levels recorded, the bottom levels
/// given back alone at the address of a block holding more, the sources
/// copies built again, the structures ended as the streamed memory they
/// lay in was released, and the sources copies built from the job the
/// title asked, since the start.
static COUNTS: [AtomicU64; 26] = [const { AtomicU64::new(0) }; 26];

/// Where [`COUNTS`] counts builds.
const BUILDS: usize = 0;

/// Where it counts updates.
const UPDATES: usize = 1;

/// Where it counts rehydrates.
const REHYDRATES: usize = 2;

/// Where it counts copies.
const COPIES: usize = 3;

/// Where it counts top levels whose instances the processor read, lying
/// apart or with no copy on the card.
const READ_HERE: usize = 4;

/// Where it counts calls on no list of Ravana's.
const NO_LIST: usize = 5;

/// Where it counts geometries whose indices were unpacked.
const UNPACKED_INDICES: usize = 6;

/// Where it counts geometries whose positions were unpacked.
const UNPACKED_POSITIONS: usize = 7;

/// Where it counts structures ended as the title gave their memory back.
const GIVEN_BACK: usize = 8;

/// Where it counts compactions.
const COMPACTED: usize = 9;

/// Where it counts the bytes of the ranges compacted from.
const COMPACTED_FROM: usize = 10;

/// Where it counts the bytes of the ranges compacted into.
const COMPACTED_TO: usize = 11;

/// Where it counts compactions asked of structures with no compacted size
/// written, made as clones.
const UNCOMPACTED: usize = 12;

/// Where it counts compactions of Ravana's own.
const OWN_COMPACTED: usize = 13;

/// Where it counts the bytes of the ranges compacted from on Ravana's own.
const OWN_FROM: usize = 14;

/// Where it counts the bytes of the ranges compacted into on Ravana's own.
const OWN_TO: usize = 15;

/// Where it counts top levels built whole.
const TOP_BUILDS: usize = 16;

/// Where it counts top levels updated.
const TOP_UPDATES: usize = 17;

/// Where it counts top levels built whole over one standing at their
/// address with as many instances and the same flags, which an update
/// could have made had that one been built for updates.
const TOP_ALIKE: usize = 18;

/// Where it counts top levels built whole for updates.
const TOP_UPDATABLE: usize = 19;

/// Where it counts the instances of the top levels built and updated.
const TOP_INSTANCES: usize = 20;

/// Where it counts the levels recorded: one call's structures of one
/// level, with the waits for every unordered access around them.
const LEVELS: usize = 21;

/// Where it counts the bottom levels given back alone at the address of a
/// block of structure memory that held more (`RAVANA_RT_FIRST_RANGES`).
const FIRST_RANGES_ALONE: usize = 22;

/// Where it counts the sources copies built again, as the frame's budget
/// gave them on another list not sent yet (`RAVANA_RT_COPY_SOURCES_AGAIN`).
const SOURCES_AGAIN_BUILT: usize = 23;

/// Where it counts the structures ended as the streamed memory they lay in
/// was released (`RAVANA_RT_STREAMED_RELEASES`).
const ENDED_WITH_STREAMED: usize = 24;

/// Where it counts the sources copies built from the job the title asked
/// there before them (`RAVANA_RT_COPY_SOURCES_ASKED`).
const SOURCES_ASKED_BUILT: usize = 25;

/// The blocks of structure memory the title was given, by address, with
/// their bytes.
static BLOCKS: Mutex<BTreeMap<u64, u64>> = Mutex::new(BTreeMap::new());

/// Structures not built since the start, in [`REFUSALS`]' order.
static REFUSED: [AtomicU64; 13] = [const { AtomicU64::new(0) }; 13];

/// Unreadable inputs since the start by where they were met: a top
/// level's instances, a packed index buffer's head and records, the head
/// before quantised positions, in the order of [`UNREADABLE_TOPS`],
/// [`UNREADABLE_PACKED`] and [`UNREADABLE_QUANTISED`].
static UNREADABLE_BY: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// A top level's instances that title memory did not give.
const UNREADABLE_TOPS: usize = 0;

/// A packed index buffer whose head or block records title memory did not
/// give, so its length was not known.
const UNREADABLE_PACKED: usize = 1;

/// Quantised positions whose head lay before the start of memory.
const UNREADABLE_QUANTISED: usize = 2;

/// Tells, once any input was unreadable, where the unreadable inputs since
/// the start were met: a top level's instances, a packed index buffer's
/// head, or the head before quantised positions.
fn speak_unreadable() {
    let [tops, packed, quantised] = UNREADABLE_BY
        .each_ref()
        .map(|count| count.load(Ordering::Relaxed));
    if tops + packed + quantised == 0 {
        return;
    }
    tracing::info!(target: "d3d12", tops, packed, quantised, "structure builds refused since the start as title memory did not give their inputs, by where: a top level's instances, a packed index buffer's head and block records, the head before quantised positions");
}

/// [`Refusal::Unreadable`], counted as met at `place` of [`UNREADABLE_BY`].
fn unreadable(place: usize) -> Refusal {
    if let Some(count) = UNREADABLE_BY.get(place) {
        count.fetch_add(1, Ordering::Relaxed);
    }
    Refusal::Unreadable
}

/// Whether the structures' line was given to the meter.
static TELLING: AtomicBool = AtomicBool::new(false);

/// The most card memory host structures took since the structures' line
/// last told it, as each level recorded left it.
static PEAK: AtomicU64 = AtomicU64::new(0);

/// Whether host structures are asked for: ray tracing on the card's
/// hardware, or `RAVANA_HOST_STRUCTURES=1` and ray tracing not set off,
/// whatever the card answers.
pub fn wanted() -> bool {
    let asked = crate::effective::asked().0;
    asked == RayTracing::Hardware || STRUCTURES.on() && asked != RayTracing::Off
}

/// Whether the title's structures are built on the host: asked for, on a
/// card that answers DXR 1.1.
pub fn on() -> bool {
    wanted() && crate::rays::dxr_1_1().is_some()
}

/// What the structures' line tells of the cost budget and the instances,
/// for Ravana's panels, all since the start.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PanelCounts {
    /// The card's measured time over the estimate, learnt, 1 at least.
    pub learnt: f64,
    /// The chunks of structure work measured past 100 ms.
    pub slow: u64,
    /// Of those, the chunks measured past 250 ms.
    pub stuck: u64,
    /// The addresses never built again after a lone build past 250 ms
    /// twice, or past 1 s once.
    pub quarantined: u64,
    /// The instances that named a bottom level the card had not built yet
    /// in its order.
    pub unbuilt: u64,
}

/// What the structures' line tells of the cost budget and the instances,
/// read without a lock, for Ravana's panels while the title's structures
/// are built on the host; none otherwise.
#[expect(
    clippy::cast_precision_loss,
    reason = "the learnt ratio's thousandths are far below 2^52"
)]
pub fn panel_counts() -> Option<PanelCounts> {
    if !on() {
        return None;
    }
    let (learnt, slow, quarantined, stuck) = timing::figures();
    Some(PanelCounts {
        learnt: learnt as f64 / 1_000.0,
        slow,
        stuck,
        quarantined,
        unbuilt: u64::from(instances::unbuilt()),
    })
}

/// The card memory host structures take, read without their locks, for
/// Ravana's panels: the buffers they lie in, the pool of their copies of
/// triangles and the scratch made for their builds.
pub fn card_bytes() -> u64 {
    let (pool, _) = positions::figures();
    slabs::bytes() + pool + slabs::scratch_made()
}

/// Notes the block of structure memory of `size` bytes the title was given
/// at `memory`.
pub fn block_made(memory: u64, size: u64) {
    if memory != 0 && size != 0 {
        if record::on() {
            record::block(memory, size);
        }
        BLOCKS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(memory, size);
        order::block_made(memory);
    }
}

/// What the title's arena of bottom levels says of memory given back, asked
/// at the give-back's call, before the memory goes back to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Told {
    /// A range the arena handed out: the structure there ends, never the
    /// arena's whole block, though the first range lies at its address.
    Range,
    /// No range the arena handed out: a block of structure memory given
    /// back goes whole, the arena's own block too.
    Elsewhere,
    /// Nothing, the arena not known: a give-back at a block's address is
    /// judged its first range alone or the block by what stands in the
    /// block (`first_range`).
    Unknown,
}

/// Ends the structures in the title's structure memory given back at
/// `memory`, the arena not asked ([`given_back_told`]).
pub fn given_back(memory: u64) {
    given_back_told(memory, Told::Unknown);
}

/// Ends the structures in the title's structure memory given back at
/// `memory`, of which the title's arena of bottom levels said `told`:
/// every one in its block where it is a block given back, else the one
/// built there. The build waiting there for a later frame is dropped at
/// once, as is the job asked there, every one asked in a block the arena
/// told whole (`asked`); the rest waits for every structure call the title
/// made before it to be sent and then ends only what those calls put
/// (`ended_in_order`), unless `RAVANA_RT_GIVE_BACKS_IN_ORDER=0`, which
/// ends it at once (`ended_at_call`). A range the arena handed out at a
/// block's address is counted as a first range given back alone.
pub fn given_back_told(memory: u64, told: Told) {
    if record::on() {
        record::given_back(memory);
    }
    let block = BLOCKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&memory)
        .copied();
    if told == Told::Range && block.is_some() {
        COUNTS[FIRST_RANGES_ALONE].fetch_add(1, Ordering::Relaxed);
    }
    let whole = block.filter(|_| told == Told::Elsewhere).unwrap_or(1);
    asked::forget(memory, memory.saturating_add(whole));
    if !order::on() {
        ended_at_call(memory, told);
        return;
    }
    let block = block.filter(|_| told != Told::Range);
    let there = (memory, memory.saturating_add(1));
    let waited = budget::waits_within(there.0, there.1);
    budget::forget(there.0, there.1);
    let held = BOOK
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .contains_key(&memory);
    order::give_back(memory, (block, waited, held), told != Told::Unknown);
}

/// Ends the structures put in the `bytes` of streamed memory at `start`
/// the title releases: the bottom levels it rehydrated there from its
/// prebuilt archives, which lie in their archive's streamed memory and go
/// with it, as the title gives none of them back through [`given_back`].
/// The jobs asked there are dropped at once (`asked`). The builds waiting
/// there for a later frame are dropped at once too; the rest waits for
/// every structure call the title made before it to be sent and then ends
/// only what those calls put, as a give-back does, unless
/// `RAVANA_RT_GIVE_BACKS_IN_ORDER=0`, which ends it at once. Nothing more
/// with `RAVANA_RT_STREAMED_RELEASES=0`. Called only with host structures
/// on.
pub fn released(start: u64, bytes: u64) {
    if bytes == 0 {
        return;
    }
    let end = start.saturating_add(bytes);
    asked::forget(start, end);
    if !streamed_releases() {
        return;
    }
    if record::on() {
        record::released(start, bytes);
    }
    budget::forget(start, end);
    if order::on() {
        order::release(start, bytes);
    } else {
        ended_released((start, end), u64::MAX);
    }
}

/// Ends the structures in the title addresses `start` up to `end` of
/// released streamed memory that calls numbered before `number` put,
/// counted, each noted for the sort of instances naming none, and drops
/// the builds such calls asked that still wait there, unless
/// `RAVANA_RT_GIVE_BACKS_WIN=0` (`order`).
fn ended_released((start, end): (u64, u64), number: u64) {
    if order::wins() {
        budget::forget_before(start, end, number);
    }
    let mut book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
    let ended: Vec<u64> = book
        .range(start..end)
        .filter(|(_, structure)| structure.born < number)
        .map(|(&at, _)| at)
        .collect();
    for at in &ended {
        if book.remove(at).is_some_and(|structure| !structure.top) {
            instances::changed();
        }
    }
    drop(book);
    evict::forget(start, end, number);
    nameless::ended(&ended);
    COUNTS[ENDED_WITH_STREAMED]
        .fetch_add(u64::try_from(ended.len()).unwrap_or(0), Ordering::Relaxed);
}

/// Whether streamed memory released ends the structures in it: the
/// switch, and in a test unless its thread turned it off.
fn streamed_releases() -> bool {
    #[cfg(test)]
    if STREAMED_KEPT_TESTED.get() {
        return false;
    }
    STREAMED_RELEASES.on()
}

/// Ends what the memory `given` gave back holds, now that every structure
/// call made before it was sent or let go: where it gave back a block that
/// is not its first range alone, as the arena told it or, untold,
/// [`first_range`] judges it, the block no longer
/// among the blocks unless one was made there since, the builds waiting in
/// it dropped, and every structure in it a call before it put; else the
/// structure at its address, where a call before it put it. The builds
/// calls before it asked that still wait where it ends structures are
/// dropped too, unless `RAVANA_RT_GIVE_BACKS_WIN=0` (`order`). A structure
/// ended that the book did not hold at the give-back's call is counted:
/// ending at the call missed it. Streamed memory released ends every
/// structure such calls put in it ([`ended_released`]).
fn ended_in_order(given: &order::Given) {
    let memory = given.memory;
    if let Some(bytes) = given.released {
        ended_released((memory, memory.saturating_add(bytes)), given.number);
        return;
    }
    let whole = given
        .block
        .filter(|&size| given.told || !(first_ranges() && first_range(memory, size, given.waited)));
    if given.block.is_some() && whole.is_none() {
        COUNTS[FIRST_RANGES_ALONE].fetch_add(1, Ordering::Relaxed);
    }
    if let Some(size) = whole
        && !order::made_since(given)
    {
        BLOCKS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&memory);
        budget::forget(memory.saturating_add(1), memory.saturating_add(size));
    }
    let end = memory.saturating_add(whole.unwrap_or(1));
    if order::wins() {
        budget::forget_before(memory, end, given.number);
    }
    let mut book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
    let ended: Vec<u64> = book
        .range(memory..end)
        .filter(|(_, structure)| structure.born < given.number)
        .map(|(&at, _)| at)
        .collect();
    for at in &ended {
        if book.remove(at).is_some_and(|structure| !structure.top) {
            instances::changed();
        }
    }
    drop(book);
    evict::forget(memory, end, given.number);
    if !given.held && ended.first() == Some(&memory) {
        order::count(order::LATE);
    }
    nameless::ended(&ended);
    COUNTS[GIVEN_BACK].fetch_add(u64::try_from(ended.len()).unwrap_or(0), Ordering::Relaxed);
}

/// Ends at once the structures in the title's structure memory given back
/// at `memory`, of which the arena said `told`, as
/// `RAVANA_RT_GIVE_BACKS_IN_ORDER=0` has it: every one in its block where
/// it is a block given back, as the arena told it or, untold,
/// `given_block` judges it, else the one built there.
fn ended_at_call(memory: u64, told: Told) {
    let block = match told {
        Told::Range => None,
        Told::Elsewhere => BLOCKS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&memory),
        Told::Unknown => given_block(memory),
    };
    let end = memory.saturating_add(block.unwrap_or(1));
    budget::forget(memory, end);
    evict::forget(memory, end, u64::MAX);
    let mut book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
    let ended: Vec<u64> = match block {
        Some(size) => book
            .range(memory..memory.saturating_add(size))
            .map(|(&at, _)| at)
            .collect(),
        None => book
            .contains_key(&memory)
            .then_some(memory)
            .into_iter()
            .collect(),
    };
    for at in &ended {
        if book.remove(at).is_some_and(|structure| !structure.top) {
            instances::changed();
        }
    }
    drop(book);
    nameless::ended(&ended);
    COUNTS[GIVEN_BACK].fetch_add(u64::try_from(ended.len()).unwrap_or(0), Ordering::Relaxed);
}

/// The bytes of the block of structure memory given back at `memory`, no
/// longer among the blocks; none where `memory` is no block's address, or
/// where it is the address of its block's first range rather than the
/// block, which then stays ([`first_range`]), counted.
fn given_block(memory: u64) -> Option<u64> {
    let size = BLOCKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&memory)
        .copied()?;
    let waited = budget::waits_within(memory, memory.saturating_add(1));
    if first_ranges() && first_range(memory, size, waited) {
        COUNTS[FIRST_RANGES_ALONE].fetch_add(1, Ordering::Relaxed);
        return None;
    }
    BLOCKS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&memory)
}

/// Whether memory given back at `memory`, the address of a block of `size`
/// bytes, is the bottom level there rather than the block: one stands there
/// or its build waited for a later frame at the give-back's call,
/// `waited`, and the block holds another bottom level or a build waits for
/// it past that address. The title's arena of bottom levels hands out its
/// first range at its block's address and gives each range back through
/// the same call as a block, and it gives its block back only once nothing
/// it handed out stands, so a top level's or a single structure's block,
/// holding one structure at its address, goes whole.
fn first_range(memory: u64, size: u64, waited: bool) -> bool {
    let (past, end) = (memory.saturating_add(1), memory.saturating_add(size));
    let waiting_past = budget::waits_within(past, end);
    let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
    let there = waited || book.get(&memory).is_some_and(|structure| !structure.top);
    there && (waiting_past || book.range(past..end).any(|(_, structure)| !structure.top))
}

/// Whether memory given back at a block's address may be its first range
/// alone: the switch, and in a test unless its thread turned it off.
fn first_ranges() -> bool {
    #[cfg(test)]
    if WHOLE_BLOCKS_TESTED.get() {
        return false;
    }
    FIRST_RANGES.on()
}

/// Whether a copy whose source the frame's budget gave on another list not
/// sent yet builds that source again first: the switch, and in a test
/// unless its thread turned it off.
fn sources_again() -> bool {
    #[cfg(test)]
    if SOURCES_LEFT_TESTED.get() {
        return false;
    }
    SOURCES_AGAIN.on()
}

/// Records `jobs` at this place of the title's `list`, rehydrates when
/// `rehydrate`, as the frame's budget gives them (`budget`), an update
/// counted as one where the list finds a structure built for updates at
/// its source: the bottom levels earlier calls left waiting that now fit
/// first, then this call's that fit, the rest waiting for a later frame,
/// and those estimated past what the card may run at once refused; nothing
/// without host structures, and nothing but a count on a list that is not
/// Ravana's or has no PC list. The call takes its number now (`order`),
/// and its bottom levels are kept as the last asked at their addresses
/// (`asked`).
pub fn build(list: usize, jobs: Vec<Job>, rehydrate: bool) {
    if jobs.is_empty() || !on() {
        return;
    }
    if !TELLING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
    let jobs = spanned(jobs);
    asked::asked(&jobs, rehydrate);
    let call = order::called();
    at_place(list, move |host, current| {
        book::calling(current, call);
        called(host, current, jobs, rehydrate);
    });
}

/// Records on `current` of `host` what a call asking `jobs`, rehydrates
/// when `rehydrate`, gives the card, as [`build`] tells: the quarantined
/// refused, the rest split by the frame's budget, the bottom levels it
/// gave from those waiting noted until the list is sent (`book`); with
/// `RAVANA_RT_AT_CALL` on every one at once, as [`budget::at_call`] tells.
/// The pool of triangle copies first gives back the memory past its
/// pieces, and, with the switch at 0, the bottom levels no top level named
/// lately go while host structures press on the card, each at most once a
/// second (`positions`, `evict`).
fn called(host: &Host, current: &mut HostList, jobs: Vec<Job>, rehydrate: bool) {
    if record::on() {
        record::builds(current.number(), &jobs, rehydrate);
    }
    positions::trim(host);
    let at_call = at_call();
    if !at_call {
        evict::run();
    }
    let (quarantined, jobs): (Vec<Job>, Vec<Job>) = jobs
        .into_iter()
        .partition(|job| timing::quarantined(job.destination));
    for job in &quarantined {
        refuse(current, job.destination, Refusal::Quarantined);
    }
    if rehydrate {
        for job in &jobs {
            cache::prepare(job);
        }
    }
    if at_call {
        let calling = Calling {
            host,
            list: current,
        };
        let (now, costly) = budget::at_call(jobs, &calling);
        for job in &costly {
            refuse_costly(current, job);
        }
        if !now.is_empty() {
            record_jobs(host, current, &now, rehydrate);
        }
        return;
    }
    let (earlier, now, costly) = budget::split(
        (jobs, rehydrate),
        &mut Calling {
            host,
            list: current,
        },
    );
    for job in &costly {
        refuse_costly(current, job);
    }
    let (rehydrates, builds): (Vec<_>, Vec<_>) = earlier
        .into_iter()
        .partition(|(_, rehydrated, _)| *rehydrated);
    for (waited, rehydrated) in [(builds, false), (rehydrates, true)] {
        if !waited.is_empty() {
            let given = waited
                .iter()
                .map(|(job, _, frozen)| (job, frozen.as_ref()))
                .collect();
            record_given(host, current, given, rehydrated);
            if sources_again() {
                book::handed(current, &waited);
            }
        }
    }
    if !now.is_empty() {
        record_jobs(host, current, &now, rehydrate);
    }
}

/// A call's jobs weighed and kept on the list it records on (`budget`).
struct Calling<'a> {
    /// The host.
    host: &'a Host,
    /// The list.
    list: &'a mut HostList,
}

impl budget::Ways for Calling<'_> {
    fn weigh(&self, job: &Job) -> (u64, bool) {
        if let Some(bytes) = cache::restorable(job) {
            return (timing::learnt(cost::copy(bytes)), false);
        }
        let from = updated_from(job);
        let refit = job.flags & UPDATE != 0
            && from != 0
            && book::get(self.list, from).is_some_and(|standing| {
                refits(job, (standing.top, standing.flags, standing.called))
            });
        budget::weighed(job, refit)
    }

    fn keep(&mut self, job: &Job) -> budget::Keeping {
        keeping(self.host, self.list, job)
    }

    fn list(&self) -> u64 {
        self.list.number()
    }

    fn call(&self) -> u64 {
        book::current(self.list)
    }

    fn given_back(&self, at: u64, asked: u64) -> bool {
        order::given_back_after(at, asked, u64::MAX)
    }

    fn named_since(&self, seen: &mut u32) -> Vec<u64> {
        instances::named_since(seen)
    }

    fn room(&self, bytes: u64) -> bool {
        room_for(bytes)
    }

    fn own_room(&self, bytes: u64) -> bool {
        own_room_for(bytes)
    }

    fn moving(&self, job: &Job) -> bool {
        moving(self.list, job)
    }

    fn revived(&self, wanted: &[u64]) -> Vec<budget::Held> {
        let held = evict::revived(wanted);
        for (job, rehydrate, _) in &held {
            if *rehydrate {
                cache::prepare(job);
            }
        }
        held
    }
}

/// Whether `job` asks a moving thing's bottom level, as `list` finds what
/// stands at its addresses: an update of a bottom level built for updates
/// standing at its source, a build where one built for updates stands, or
/// one built for updates itself where any bottom level stands. The game
/// builds and updates the structures of its characters and vehicles for
/// updates, every frame, out of place.
fn moving(list: &HostList, job: &Job) -> bool {
    let bottom = |at: u64| book::get(list, at).filter(|standing| !standing.top);
    let updatable = |standing: &Structure| standing.flags & ALLOW_UPDATE != 0;
    let built_for_updates = crate::rays::host_flags(job.flags) & ALLOW_UPDATE != 0;
    let updates = job.flags & UPDATE != 0
        && job.source != 0
        && bottom(job.source).is_some_and(|standing| updatable(&standing));
    updates
        || bottom(job.destination).is_some_and(|standing| built_for_updates || updatable(&standing))
}

/// Whether a bottom level reckoned at `bytes` of host structures' memory
/// stays within their bound with `RAVANA_RT_MEMORY_BOUND`: the memory it
/// would add ([`growth`]) none, or the card's use with it at or under its
/// target and host structures' own memory with it within a quarter of it;
/// always without the switch or a budget known.
fn room_for(bytes: u64) -> bool {
    #[cfg(test)]
    if OVER_TARGET_TESTED.get() {
        return false;
    }
    let grown = growth(bytes);
    #[cfg(test)]
    if let Some(bound) = BOUND_TESTED.get() {
        return card_bytes().saturating_add(grown) <= bound;
    }
    if !MEMORY_BOUND.on() {
        return true;
    }
    let target = crate::resource::room::target();
    target == 0
        || grown == 0
        || (crate::resource::room::stays_under_target(grown)
            && card_bytes().saturating_add(grown) <= target / 4)
}

/// Whether a bottom level reckoned at `bytes` of host structures' memory
/// stays within a quarter of the card's target with
/// `RAVANA_RT_MEMORY_BOUND`, whatever the card's use, the memory it would
/// add weighed ([`growth`]); always without the switch or a budget known.
fn own_room_for(bytes: u64) -> bool {
    #[cfg(test)]
    if OVER_TARGET_TESTED.get() {
        return true;
    }
    let grown = growth(bytes);
    #[cfg(test)]
    if let Some(bound) = BOUND_TESTED.get() {
        return card_bytes().saturating_add(grown) <= bound;
    }
    if !MEMORY_BOUND.on() {
        return true;
    }
    let target = crate::resource::room::target();
    target == 0 || card_bytes().saturating_add(grown) <= target / 4
}

/// The card memory a bottom level reckoned at `bytes` of host structures'
/// memory would add, with `RAVANA_RT_FREE_ROOM`: its structure's share
/// past the room free in the buffers structures lie in, and its copy's
/// share past the room free in the pool of copies, each beyond a buffer's
/// or a chunk's worth, as the room free lies in pieces apart; all of
/// `bytes` without the switch. A build into room already taken from the
/// card adds none, whatever the card's use.
fn growth(bytes: u64) -> u64 {
    if !free_room() {
        return bytes;
    }
    let (share, of) = COPY_OF_RECKONED;
    let copy = bytes / of * share;
    let structure = bytes - copy;
    let in_buffers = slabs::spare().saturating_sub(slabs::SLAB);
    let in_pool = positions::spare().saturating_sub(reserved::CHUNK);
    structure.saturating_sub(in_buffers) + copy.saturating_sub(in_pool)
}

/// Whether the memory bound weighs the memory a build would add: the
/// switch, and in a test unless its thread turned it off.
fn free_room() -> bool {
    #[cfg(test)]
    if FREE_ROOM_LEFT_TESTED.get() {
        return false;
    }
    FREE_ROOM.on()
}

/// What `job`, about to be held for a later frame, is kept as on `list`
/// of `host`: made ready now, and the bytes it reads copied into the ring
/// at this place of the list, the copy's estimate counted as the list's
/// structure work and the list keeping them until its reset, its build to
/// read them once recorded (`frozen`); none where the ring has no room for
/// them, the build going now; nothing kept where it reads nothing, cannot
/// be made ready now, or `RAVANA_RT_HELD_SNAPSHOTS=0` or the copy pass
/// cannot be had, the build made ready from the title's memory once
/// recorded.
fn keeping(host: &Host, list: &mut HostList, job: &Job) -> budget::Keeping {
    if !frozen::on() || !frozen::ready(host) {
        return budget::Keeping::Plain;
    }
    let Ok(inputs) = &job.inputs else {
        return budget::Keeping::Plain;
    };
    let keep = job.flags & (ALLOW_UPDATE | UPDATE) != 0;
    let Ok(mut made) = prepared(host, list, inputs, keep) else {
        return budget::Keeping::Plain;
    };
    let reads = made.reads();
    if reads.is_empty() {
        return budget::Keeping::Plain;
    }
    let Some((snapshot, witness)) = frozen::take(host, list, &reads) else {
        return budget::Keeping::NoRoom;
    };
    let bytes = reads
        .iter()
        .map(|&(_, len)| len)
        .fold(0, u64::saturating_add);
    list.add_structure_work(timing::learnt(cost::copy(bytes)), false);
    list.keep_alive(Arc::clone(&snapshot) as Kept);
    book::witness(list, witness);
    if !made.moved_into(&snapshot) {
        return budget::Keeping::Plain;
    }
    budget::Keeping::Frozen(frozen::Frozen { snapshot, made })
}

/// Refuses on `list` the bottom level `job`, estimated past what the card
/// may run at once, warning of it with what it holds the first 16 times.
fn refuse_costly(list: &mut HostList, job: &Job) {
    refuse(list, job.destination, Refusal::Costly);
    let count = REFUSED[11].load(Ordering::Relaxed);
    if count <= 16 {
        let geometries = match &job.inputs {
            Ok(Inputs::Bottom(geometries)) => geometries.len(),
            _ => 0,
        };
        let triangles: u64 = match &job.inputs {
            Ok(Inputs::Bottom(geometries)) => geometries.iter().map(cost::triangles_of).sum(),
            _ => 0,
        };
        let ms = cost::of_job(job, false) / 1_000_000;
        tracing::warn!(target: "d3d12", destination = format_args!("{:#x}", job.destination), geometries, triangles, ms, count, "a bottom level estimated past what the card may run at once is not built");
    }
}

/// Records at this place of the title's `list` a copy of the structure at
/// title address `from` to `to` in the console's copy `mode`: a
/// compaction where it asks one and the structure's compacted size was
/// written, else a clone; nothing without host structures. The call takes
/// its number now (`order`) and the job the title asked at the source
/// before it (`asked`).
pub fn copy(list: usize, to: u64, from: u64, mode: u32) {
    if to == 0 || from == 0 || to == from || !on() {
        return;
    }
    let span = arena_span(to);
    let asked = asked::copied((to, from), span);
    let call = order::called();
    at_place(list, move |host, current| {
        book::calling(current, call);
        if record::on() {
            record::copy(current.number(), (to, from), mode == COMPACT);
        }
        record_copy(
            host,
            current,
            (to, from),
            (mode == COMPACT, span),
            asked.as_deref(),
        );
    });
}

/// Has `teller` tell the bytes of the range the title's arena of bottom
/// levels handed out at a title address, none where it handed out none
/// there; the first one given stands.
pub fn tell_spans(teller: Teller) {
    let _ = SPANS.set(teller);
}

/// `jobs`, each spanning the range the title's arena handed out at its
/// address where the arena tells one ([`arena_span`]), else as the size
/// told for its shape gave it, the title's own allocation being what other
/// structures may lie beside, counted where smaller than that size.
fn spanned(jobs: Vec<Job>) -> Vec<Job> {
    jobs.into_iter()
        .map(|job| match arena_span(job.destination) {
            Some(span) => {
                if span < job.span {
                    ARENA_SPANNED[1].fetch_add(1, Ordering::Relaxed);
                }
                Job { span, ..job }
            }
            None => job,
        })
        .collect()
}

/// The bytes of the range the title's arena of bottom levels handed out at
/// `destination`, counted, asked at the title's call; none where it handed
/// out none there, the arena is not known, or with
/// `RAVANA_RT_ARENA_SPANS=0`.
fn arena_span(destination: u64) -> Option<u64> {
    #[cfg(test)]
    let tested = SPANS_TESTED.get();
    #[cfg(not(test))]
    let tested: Option<Teller> = None;
    if !ARENA_SPANS.on() {
        return None;
    }
    let span = tested
        .or_else(|| SPANS.get().copied())
        .and_then(|teller| teller(destination))
        .filter(|&span| span > 0)?;
    ARENA_SPANNED[0].fetch_add(1, Ordering::Relaxed);
    Some(span)
}

/// What the report of a loss found at `now` tells of host structures, with
/// them on: the instances the card found naming a bottom level it had not
/// built yet in its order and those whose transform it found not finite or
/// past 1e10, then the chunks of structure work recorded last (`chunks`).
pub(crate) fn told_at_loss(now: std::time::Instant) -> Vec<String> {
    if !on() {
        return Vec::new();
    }
    if record::on() {
        record::flush();
    }
    let mut lines = vec![
        format!(
            "instances the card found naming a structure it had not built yet in its order, since the start: {}",
            instances::unbuilt()
        ),
        format!(
            "instances the card found with a transform not finite or past 1e10, since the start: {}",
            instances::unbounded()
        ),
    ];
    lines.extend(chunks::report(now));
    lines
}

/// The host structure built at title address `address` as the lists sent
/// so far leave it: its card address and whether it is a top level; none
/// where none was.
pub fn at(address: u64) -> Option<(u64, bool)> {
    BOOK.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&address)
        .map(|structure| (structure.range.gpu(), structure.top))
}

/// Whether the address `list` is a list object of Ravana's.
fn is_list(list: usize) -> bool {
    let mut first = [0_u8; 8];
    if list == 0 || !ravana_sys::safe::read(list, &mut first) {
        return false;
    }
    let table = usize::try_from(u64::from_le_bytes(first)).unwrap_or(0);
    [false, true]
        .into_iter()
        .any(|newer| crate::list::methods::list_table(newer).0.as_ptr().addr() == table)
}

/// Runs `work` on the PC list the title's `list` records into, at this
/// place of it: at once, or with `RAVANA_THIN` written down behind the
/// list's calls before it, as one of them; counted and not run on a list
/// that is not Ravana's or has no PC list.
fn at_place(list: usize, work: impl FnOnce(&Host, &mut HostList) + Send + 'static) {
    if crate::host::made().is_none() || !is_list(list) {
        COUNTS[NO_LIST].fetch_add(1, Ordering::Relaxed);
        return;
    }
    let object = std::ptr::with_exposed_provenance_mut::<c_void>(list);
    let placed = move |this: *mut c_void| unsafe { recorded_at(this, work) };
    unsafe { crate::list::thin::write(object, placed) };
}

/// [`at_place`]'s work on the list at `this`.
///
/// # Safety
///
/// `this` is a live list.
unsafe fn recorded_at(this: *mut c_void, work: impl FnOnce(&Host, &mut HostList)) {
    let Some(host) = crate::host::made() else {
        return;
    };
    let title = unsafe { Object::<List>::state(this) };
    let mut fields = title.lock();
    let Some(current) = fields.host.as_mut() else {
        COUNTS[NO_LIST].fetch_add(1, Ordering::Relaxed);
        return;
    };
    current.title_call();
    work(host, current);
}

/// A job made ready to record.
#[derive(Default, Clone)]
struct Ready {
    /// A bottom level's geometries as the host builds them.
    geometries: Vec<D3D12_RAYTRACING_GEOMETRY_DESC>,
    /// The geometries with a transform, by place, with its bytes.
    transforms: Vec<(usize, [u8; 48])>,
    /// Whether it is a top level.
    top: bool,
    /// A top level's instances.
    instances: u32,
    /// The card address of a top level's instances as the title wrote
    /// them, in the copy of title memory holding them or, read by the
    /// processor, in upload memory.
    source: u64,
    /// A top level's instances as the processor read them, which go up in
    /// upload memory.
    read: Vec<[u8; 64]>,
    /// The card address its host instances are made at.
    instances_at: u64,
    /// A top level's table of the bottom levels standing, filled as its
    /// list is sent.
    held: Option<Arc<instances::Fill>>,
    /// The console's bytes its geometries unpack first, by geometry.
    unpacks: Vec<(usize, decode::Unpack)>,
    /// The title address of each geometry's indices, 0 for none.
    topology: Vec<u64>,
}

impl Ready {
    /// What an update must find alike in the structure it starts from, as
    /// one number: a top level's instances; a bottom level's geometries,
    /// each with its flags, its formats, its counts, whether it has a
    /// transform and the title address of its indices, as its build is
    /// given them, spec 15 3.5.5: an update may change no index.
    fn shape(&self) -> u64 {
        if self.top {
            return u64::from(self.instances) | 1 << 63;
        }
        let mix = |key: u64, value: u64| (key ^ value).wrapping_mul(0x0100_0000_01b3);
        self.geometries
            .iter()
            .enumerate()
            .fold(0xcbf2_9ce4_8422_2325, |key, (place, geometry)| {
                let triangles = unsafe { geometry.Anonymous.Triangles };
                let transformed = self.transforms.iter().any(|(at, _)| *at == place);
                [
                    u64::from(geometry.Flags.0.cast_unsigned()),
                    u64::from(triangles.IndexFormat.0.cast_unsigned()),
                    u64::from(triangles.VertexFormat.0.cast_unsigned()),
                    u64::from(triangles.IndexCount),
                    u64::from(triangles.VertexCount),
                    u64::from(transformed),
                    self.topology.get(place).copied().unwrap_or(0),
                ]
                .into_iter()
                .fold(key, mix)
            })
    }

    /// The bytes of title memory's copies its passes and its build read as
    /// it stands made ready, each a card address and its bytes: each pass's
    /// and the positions its geometries read in place ([`plain_read`]).
    fn reads(&self) -> Vec<(u64, u64)> {
        let passes = self.unpacks.iter().map(|(_, unpack)| {
            let read = unpack.read();
            (read.at, read.len)
        });
        passes
            .chain(self.geometries.iter().filter_map(plain_read))
            .collect()
    }

    /// Points its passes and its build at the bytes they read where
    /// `snapshot` keeps them; whether it holds them all, its reads as they
    /// were where it does not.
    fn moved_into(&mut self, snapshot: &frozen::Snapshot) -> bool {
        let mut unpacks = self.unpacks.clone();
        for (_, unpack) in &mut unpacks {
            let read = unpack.read();
            let Some(at) = snapshot.find(read.at, read.len) else {
                return false;
            };
            *unpack = unpack.read_at(at);
        }
        let mut geometries = self.geometries.clone();
        for geometry in &mut geometries {
            let Some((at, len)) = plain_read(geometry) else {
                continue;
            };
            let Some(kept) = snapshot.find(at, len) else {
                return false;
            };
            geometry.Anonymous.Triangles.VertexBuffer.StartAddress = kept;
        }
        self.unpacks = unpacks;
        self.geometries = geometries;
        true
    }

    /// The bytes of upload memory it takes.
    fn upload_bytes(&self) -> u64 {
        u64::try_from(self.transforms.len() + self.read.len()).unwrap_or(u64::MAX) * PIECE
    }

    /// The bytes of the host instances it makes, on [`CUT`].
    fn made_bytes(&self) -> u64 {
        (PIECE * u64::from(self.instances)).next_multiple_of(CUT)
    }

    /// The dwords of its instance array ([`array_words`]).
    fn array_words(&self) -> u64 {
        array_words(self.instances)
    }

    /// Writes its transforms and the instances the processor read into
    /// `upload` from `at`, where its geometries and its instance pass then
    /// read them; the bytes after them.
    fn upload(&mut self, upload: &Buffer, mut at: u64) -> u64 {
        for (place, bytes) in &self.transforms {
            write(upload, at, bytes);
            if let Some(geometry) = self.geometries.get_mut(*place) {
                geometry.Anonymous.Triangles.Transform3x4 = upload.gpu + at;
            }
            at += PIECE;
        }
        if !self.read.is_empty() {
            self.source = upload.gpu + at;
        }
        for instance in &self.read {
            write(upload, at, instance);
            at += PIECE;
        }
        at
    }
}

/// The bytes a geometry made ready reads its positions from in place in
/// title memory's copy, as a card address and its bytes: none where its
/// positions are written out first, whose place is cut later
/// ([`written`]), or where it has none.
fn plain_read(geometry: &D3D12_RAYTRACING_GEOMETRY_DESC) -> Option<(u64, u64)> {
    let triangles = unsafe { geometry.Anonymous.Triangles };
    let start = triangles.VertexBuffer.StartAddress;
    if start == 0 || triangles.VertexCount == 0 {
        return None;
    }
    let (_, bytes) = vertex_format(triangles.VertexFormat.0.cast_unsigned())?;
    let between = u64::from(triangles.VertexCount - 1) * triangles.VertexBuffer.StrideInBytes;
    Some((start, between + bytes))
}

/// Writes `bytes` into the upload buffer `upload` at `at`, which it holds.
fn write(upload: &Buffer, at: u64, bytes: &[u8]) {
    let Ok(offset) = usize::try_from(at) else {
        return;
    };
    let into = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu + offset);
    unsafe { into.copy_from_nonoverlapping(bytes.as_ptr(), bytes.len()) };
}

/// Records `jobs` on `list` of `host`, rehydrates when `rehydrate`, each
/// made ready from the title's memory, as [`record_given`] does.
fn record_jobs(host: &Host, list: &mut HostList, jobs: &[Job], rehydrate: bool) {
    record_given(
        host,
        list,
        jobs.iter().map(|job| (job, None)).collect(),
        rehydrate,
    );
}

/// A job given to the card, with its inputs as they were at its call
/// where it was held with them kept (`frozen`).
type Given<'a> = (&'a Job, Option<&'a frozen::Frozen>);

/// Records the `jobs` given on `list` of `host`, rehydrates when
/// `rehydrate`: first the compactions of Ravana's own whose sizes the card
/// wrote and the cache's steps (`cache`), then the bottom levels, then the
/// top levels, which may name
/// them, each cut where one job would meet another's work in place
/// ([`apart`]).
fn record_given(host: &Host, list: &mut HostList, jobs: Vec<Given<'_>>, rehydrate: bool) {
    compact_own(host, list);
    cache::settle(host, list);
    let (tops, bottoms): (Vec<Given<'_>>, Vec<Given<'_>>) = jobs
        .into_iter()
        .partition(|(job, _)| matches!(job.inputs, Ok(Inputs::Top(_))));
    for level in [bottoms, tops] {
        for run in apart(&level, |(job, _)| job) {
            record_level(host, list, &run, rehydrate);
        }
    }
}

/// `items`, each of the job `job` tells, in their order, cut into runs the
/// card may do side by side, each recorded after the one before it has
/// ended: a job begins a new run where it reads, as an update's source, a
/// structure a job of the run writes in place, or writes in place one a
/// job of the run reads or writes in place. An update whose destination
/// is its source writes in place, and while top levels are built in place
/// so may any top level, at its destination, as one built whole there
/// does. Every other build writes a range of its own and an update reads
/// its source as the list found it before the run, so no other pair
/// meets. With `RAVANA_RT_AT_CALL` on an update starts from its
/// destination and writes it in place ([`updated_from`]), and it begins a
/// new run where a job of the run put any structure there too, so it
/// updates the one that job put once the run is recorded.
fn apart<'a, T: Copy>(items: &[T], job: impl Fn(T) -> &'a Job) -> Vec<Vec<T>> {
    let mut runs: Vec<Vec<T>> = Vec::new();
    let (mut in_place, mut read, mut put) = (HashSet::new(), HashSet::new(), HashSet::new());
    let rebuilt = tops_in_place();
    let at_call = at_call();
    for &item in items {
        let job = job(item);
        let from = updated_from(job);
        let update = job.flags & UPDATE != 0 && from != 0;
        let top = rebuilt && matches!(job.inputs, Ok(Inputs::Top(_)));
        let writes = (update && from == job.destination) || top;
        let meets = (update && (in_place.contains(&from) || (at_call && put.contains(&from))))
            || (writes && (read.contains(&job.destination) || in_place.contains(&job.destination)));
        if meets || runs.is_empty() {
            runs.push(Vec::new());
            in_place.clear();
            read.clear();
            put.clear();
        }
        if writes {
            in_place.insert(job.destination);
        }
        if update {
            read.insert(from);
        }
        put.insert(job.destination);
        if let Some(run) = runs.last_mut() {
            run.push(item);
        }
    }
    runs
}

/// Records the `jobs` given, all of one level, on `list` of `host`,
/// rehydrates when `rehydrate`, made ready as [`made_ready`] does: the
/// console's bytes unpacked and the host instances made first, then the
/// builds, stamped on the card's clock as [`STAMPED`], the chunks of the
/// ring its jobs read readable meanwhile.
fn record_level(host: &Host, list: &mut HostList, jobs: &[Given<'_>], rehydrate: bool) {
    let (Some(device), Some(newest)) = (crate::rays::dxr_1_1(), list.newest().cloned()) else {
        return;
    };
    let tops = jobs
        .first()
        .is_some_and(|(job, _)| matches!(job.inputs, Ok(Inputs::Top(_))));
    let stamped = if tops { STAMPED_TOPS } else { STAMPED };
    list.time_work(host, crate::output::card_times::Program::Own(stamped));
    COUNTS[LEVELS].fetch_add(1, Ordering::Relaxed);
    let (mut ready, chunks) = made_ready(host, list, jobs);
    let table = standing_table(host, list, &mut ready);
    let upload = uploaded(host, list, &mut ready);
    let written = written(host, list, &mut ready);
    let mut placed: Vec<Placed> = ready
        .iter()
        .filter_map(|(job, made)| placed(host, list, (device, job, made), rehydrate))
        .collect();
    let restoring = restore_uploads(host, list, &mut placed);
    let (cuts, scratch_bytes) = cut_level(&placed);
    let scratch = (!placed.is_empty())
        .then(|| slabs::scratch(host, scratch_bytes.max(slabs::ALIGNMENT)))
        .flatten();
    let Some(scratch) = scratch else {
        for one in &placed {
            refuse(list, one.destination, Refusal::NoMemory);
        }
        if let Some((buffer, _)) = written {
            slabs::scratch_back(buffer);
        }
        let tables = table.map(|table| table.upload().clone());
        for upload in upload.into_iter().chain(tables).chain(restoring) {
            factory::give_back(upload);
        }
        return;
    };
    if !chunks.is_empty() {
        frozen::read_on(list.list(), &chunks, true);
    }
    record_built(
        host,
        (list, &newest),
        (&placed, &cuts),
        (&scratch, written.as_ref(), table.as_deref()),
    );
    let stamped: Vec<(u32, u32)> = placed
        .iter()
        .filter(|one| one.stamp.1)
        .map(|one| (one.range.slot(), one.stamp.0))
        .collect();
    stamps::record(host, list, &stamped);
    copied(host, &newest, &placed);
    PEAK.fetch_max(card_bytes(), Ordering::Relaxed);
    if !chunks.is_empty() {
        frozen::read_on(list.list(), &chunks, false);
    }
    drop(ready);
    list.hold_until_reset(scratch, slabs::scratch_back);
    if let Some((buffer, _)) = written {
        list.hold_until_reset(buffer, slabs::scratch_back);
    }
    if let Some(table) = table {
        list.hold_pooled(table.upload().clone());
        book::table(list, table);
    }
    if let Some(upload) = upload {
        list.hold_pooled(upload);
    }
    for upload in restoring {
        list.hold_pooled(upload);
    }
    put_placed(list, placed, rehydrate);
}

/// Puts on `list` the builds `placed`, rehydrates when `rehydrate`, each
/// counted and kept until the list's reset with what it holds, a bottom
/// level Ravana compacts on its own noted, and what the cache restored or
/// keeps noted (`cache`).
fn put_placed(list: &mut HostList, placed: Vec<Placed>, rehydrate: bool) {
    let counted = if rehydrate { REHYDRATES } else { BUILDS };
    for one in placed {
        if let Some((key, _, _)) = &one.restore {
            cache::restored(*key);
        }
        if let (Some(key), Some(slot)) = (&one.kept, &one.compacted) {
            cache::wanted(*key, &one.range, Arc::clone(slot), one.own);
        }
        let kind = if one.from.is_some() { UPDATES } else { counted };
        COUNTS[kind].fetch_add(1, Ordering::Relaxed);
        if one.top {
            count_top(&one);
        }
        list.keep_alive(Arc::clone(&one.range) as Kept);
        if let Some(held) = &one.held {
            list.keep_alive(Arc::clone(held) as Kept);
        }
        if let Some(from) = &one.from {
            list.keep_alive(Arc::clone(from) as Kept);
        }
        if let Some(copy) = &one.copy {
            list.keep_alive(Arc::clone(copy) as Kept);
        }
        if let Some(slot) = &one.compacted {
            list.keep_alive(Arc::clone(slot) as Kept);
        }
        book::put(list, one.destination, one.structure());
        if one.own && one.compacted.is_some() {
            PENDING
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((one.destination, Arc::downgrade(&one.range)));
        }
    }
}

/// Writes into upload memory on `host` the serialized structures the
/// builds `placed` restore, each on 256 bytes as a deserializing copy reads
/// it, its card address given to its build; one with no upload memory is
/// refused on `list` and taken out, counted. The upload memory, which the
/// list holds until its reset.
fn restore_uploads(host: &Host, list: &mut HostList, placed: &mut Vec<Placed>) -> Vec<Buffer> {
    let mut uploads = Vec::new();
    placed.retain_mut(|one| {
        let Some((_, blob, from)) = &mut one.restore else {
            return true;
        };
        let Some(upload) = factory::upload(host, blob.len() + slabs::ALIGNMENT) else {
            cache::refused(cache::Why::Room);
            refuse(list, one.destination, Refusal::NoMemory);
            return false;
        };
        let start = upload.gpu.next_multiple_of(slabs::ALIGNMENT);
        let Ok(offset) = usize::try_from(start - upload.gpu) else {
            return false;
        };
        let bytes = blob.bytes();
        unsafe {
            std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu + offset)
                .copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
        };
        *from = start;
        uploads.push(upload);
        true
    });
    uploads
}

/// The `jobs` given made ready on `list` of `host`, each refused told
/// where it cannot be: a job held with its inputs kept as made ready at its
/// call, reading them in the ring, their snapshot kept by the list until
/// its reset ([`frozen`]), any other made ready now; and the chunks of the
/// ring they read, each once.
fn made_ready<'a>(
    host: &Host,
    list: &mut HostList,
    jobs: &[Given<'a>],
) -> (Vec<(&'a Job, Ready)>, Vec<Arc<frozen::Chunk>>) {
    let mut ready = Vec::with_capacity(jobs.len());
    let mut chunks: Vec<Arc<frozen::Chunk>> = Vec::new();
    for &(job, frozen) in jobs {
        let made = if let Some(frozen) = frozen {
            list.keep_alive(Arc::clone(&frozen.snapshot) as Kept);
            if let Some(chunk) = frozen.snapshot.chunk()
                && !chunks.iter().any(|kept| Arc::ptr_eq(kept, chunk))
            {
                chunks.push(Arc::clone(chunk));
            }
            Ok(frozen.made.clone())
        } else {
            let keep = job.flags & (ALLOW_UPDATE | UPDATE) != 0;
            job.inputs
                .as_ref()
                .map_err(|why| *why)
                .and_then(|inputs| prepared(host, list, inputs, keep))
        };
        match made {
            Ok(made) => ready.push((job, made)),
            Err(why) => refuse(list, job.destination, why),
        }
    }
    (ready, chunks)
}

/// Records on `newest`, of `host`, after the builds `placed`, the copies
/// of the bottom levels' triangles, then a wait for every unordered
/// access.
fn copied(host: &Host, newest: &ID3D12GraphicsCommandList4, placed: &[Placed]) {
    let mut any = false;
    for one in placed.iter().filter(|one| !one.top) {
        let Some(copy) = &one.copy else {
            continue;
        };
        positions::record_triangles(host, newest, copy, &one.geometries);
        any = true;
    }
    if any {
        let wait = crate::list::barrier::every_access();
        unsafe { newest.ResourceBarrier(std::slice::from_ref(&wait)) };
    }
}

/// Records on `list` of `host`, through its `newest` interface, the builds
/// `placed` cut into `cuts` as [`built`] does, their estimate counted as
/// the list's structure work, and with the cost budget their chunks timed
/// on the card (`timing`), what is timed held by the list until its reset.
fn record_built(
    host: &Host,
    (list, newest): (&mut HostList, &ID3D12GraphicsCommandList4),
    (placed, cuts): (&[Placed], &[std::ops::Range<usize>]),
    (scratch, written, table): (&Buffer, Option<&Written>, Option<&instances::Fill>),
) {
    let (nanos, alone) = placed.iter().map(|one| timing::learnt(one.cost())).fold(
        (0_u64, false),
        |(sum, alone), cost| {
            (
                sum.saturating_add(cost),
                alone || cost > budget::ALONE_NANOS,
            )
        },
    );
    list.add_structure_work(nanos, alone);
    let mut timed = budget::costed()
        .then(|| timing::Level::begin(host))
        .flatten();
    built(
        host,
        (newest, list.number()),
        (placed, cuts),
        (scratch, written, table),
        timed.as_mut(),
    );
    if let Some(level) = timed {
        list.keep_alive(Arc::new(level) as Kept);
    }
}

/// Records on `newest`, of `host`, the PC list numbered `number`, the
/// builds `placed` with `scratch`: first, after a wait for every unordered
/// access, as the top levels' arrays are written in place, the passes
/// writing what the builds read, the console's bytes `written` unpacks and
/// the host instances the top levels make from `table`, as one chunk, then
/// another wait, the builds in the chunks `cuts` gives ([`chunked`]), each
/// named for the removal records, with the cost budget a wait between them
/// and each chunk's scratch from the buffer's start, each chunk's card time
/// stamped into `timed` where it is given (`timing`), and another wait.
fn built(
    host: &Host,
    (newest, number): (&ID3D12GraphicsCommandList4, u64),
    (placed, cuts): (&[Placed], &[std::ops::Range<usize>]),
    (scratch, written, table): (&Buffer, Option<&Written>, Option<&instances::Fill>),
    mut timed: Option<&mut timing::Level>,
) {
    let wait = crate::list::barrier::every_access();
    let making: Vec<instances::Making> = placed.iter().filter_map(|one| one.making).collect();
    let tops = placed.first().is_some_and(|one| one.top);
    let passes = pass_items(written, table.map(|_| making.as_slice()));
    if !passes.is_empty() {
        unsafe { newest.ResourceBarrier(std::slice::from_ref(&wait)) };
        chunks::begin(newest, number, (chunks::Kind::Passes, (1, 1)), passes);
        if let Some((_, unpacks)) = written {
            decode::record(host, newest, unpacks);
        }
        if let Some(table) = table {
            instances::record(host, newest, table, &making);
        }
        chunks::end(newest);
    }
    match written {
        Some((buffer, _)) => {
            let readable = crate::draw::clamp::moved(
                &buffer.resource,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            );
            let before = [crate::list::barrier::every_access(), readable];
            unsafe { newest.ResourceBarrier(&before) };
        }
        None => unsafe { newest.ResourceBarrier(std::slice::from_ref(&wait)) },
    }
    let kind = if tops {
        chunks::Kind::Tops
    } else {
        chunks::Kind::Bottoms
    };
    let apart = budget::costed();
    let count = cuts.len();
    let mut at = 0;
    for (place, cut) in cuts.iter().enumerate() {
        if apart && place > 0 {
            unsafe { newest.ResourceBarrier(std::slice::from_ref(&wait)) };
            at = 0;
        }
        let chunk = &placed[cut.clone()];
        let items = chunk.iter().map(Placed::item).collect();
        let named = chunks::begin(newest, number, (kind, (place + 1, count)), items);
        if let Some(level) = timed.as_deref_mut() {
            let nanos = chunk
                .iter()
                .map(|one| timing::learnt(one.cost()))
                .fold(0, u64::saturating_add);
            let alone = (chunk.len() == 1).then(|| chunk[0].destination);
            level.before(newest, (nanos, named, alone));
        }
        for one in chunk {
            record_build(newest, one, scratch.gpu + at);
            at += one.scratch;
        }
        if let Some(level) = timed.as_deref() {
            level.after(newest);
        }
        chunks::end(newest);
    }
    unsafe { newest.ResourceBarrier(std::slice::from_ref(&wait)) };
    if let Some(level) = timed.as_deref() {
        level.resolve(newest);
    }
}

/// The chunks the builds `placed` are cut into and the scratch they take,
/// as the cost budget says ([`chunked`], [`scratch_of`]).
fn cut_level(placed: &[Placed]) -> (Vec<std::ops::Range<usize>>, u64) {
    let sizes: Vec<(u64, u64)> = placed
        .iter()
        .map(|one| (one.scratch, timing::learnt(one.cost())))
        .collect();
    let costed = budget::costed();
    let cuts = chunked(&sizes, costed);
    let scratch = scratch_of(&sizes, &cuts, costed);
    (cuts, scratch)
}

/// Builds of the `sizes` given, each its scratch and its estimate, cut in
/// order into chunks of at most [`CHUNK_BUILDS`]; with the cost budget,
/// `costed`, also of at most [`CHUNK_SCRATCH`] of scratch and
/// [`CHUNK_NANOS`] of estimate, a build past either going alone.
fn chunked(sizes: &[(u64, u64)], costed: bool) -> Vec<std::ops::Range<usize>> {
    let mut cuts = Vec::new();
    let (mut start, mut scratch, mut nanos) = (0, 0_u64, 0_u64);
    for (at, &(bytes, cost)) in sizes.iter().enumerate() {
        let over = costed
            && (scratch.saturating_add(bytes) > CHUNK_SCRATCH
                || nanos.saturating_add(cost) > CHUNK_NANOS);
        if at > start && (at - start >= CHUNK_BUILDS || over) {
            cuts.push(start..at);
            (start, scratch, nanos) = (at, 0, 0);
        }
        scratch = scratch.saturating_add(bytes);
        nanos = nanos.saturating_add(cost);
    }
    if start < sizes.len() {
        cuts.push(start..sizes.len());
    }
    cuts
}

/// The scratch builds of the `sizes` given, cut into `cuts`, take: with
/// the cost budget, `costed`, their largest chunk's, as each chunk's
/// builds start at the buffer's start once the one before has ended; else
/// every build's.
fn scratch_of(sizes: &[(u64, u64)], cuts: &[std::ops::Range<usize>], costed: bool) -> u64 {
    let of = |builds: &[(u64, u64)]| {
        builds
            .iter()
            .map(|&(bytes, _)| bytes)
            .fold(0, u64::saturating_add)
    };
    if costed {
        cuts.iter()
            .map(|cut| of(&sizes[cut.clone()]))
            .max()
            .unwrap_or(0)
    } else {
        of(sizes)
    }
}

/// Records on `newest` the build `one` with its scratch at card address
/// `scratch`, its compacted size written as it ends where it is built to
/// be compacted.
fn record_build(newest: &ID3D12GraphicsCommandList4, one: &Placed, scratch: u64) {
    if let Some((_, _, from)) = &one.restore {
        unsafe {
            newest.CopyRaytracingAccelerationStructure(
                one.range.gpu(),
                *from,
                D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_DESERIALIZE,
            );
        };
        return;
    }
    let description = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
        DestAccelerationStructureData: one.range.gpu(),
        Inputs: one.inputs,
        SourceAccelerationStructureData: one.from.as_ref().map_or(0, |from| from.gpu()),
        ScratchAccelerationStructureData: scratch,
    };
    let posted = one
        .compacted
        .as_ref()
        .and_then(|slot| slot.gpu())
        .map(
            |at| D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
                DestBuffer: at,
                InfoType: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE,
            },
        );
    unsafe {
        newest.BuildRaytracingAccelerationStructure(
            &raw const description,
            posted.as_ref().map(std::slice::from_ref),
        );
    };
}

/// The items of the chunk of passes before a level's builds: each unpack
/// or copy `written` writes, by the card address it writes and its
/// threads, then each top level's instances made from a table, by the
/// card address they are made at and their count; `making` none without a
/// table.
fn pass_items(
    written: Option<&Written>,
    making: Option<&[instances::Making]>,
) -> Vec<chunks::Item> {
    let unpacks = written.map_or(&[][..], |(_, unpacks)| unpacks.as_slice());
    let made = making.unwrap_or_default();
    unpacks
        .iter()
        .map(|(unpack, into)| chunks::Item {
            destination: *into,
            count: u64::from(unpack.count),
            ..chunks::Item::default()
        })
        .chain(made.iter().map(|one| chunks::Item {
            destination: one.into,
            count: u64::from(one.count),
            ..chunks::Item::default()
        }))
        .collect()
}

/// The triangles `geometries` hold: each one's indices over three, or its
/// vertices over three without indices.
fn triangles_of(geometries: &[D3D12_RAYTRACING_GEOMETRY_DESC]) -> u64 {
    geometries
        .iter()
        .map(|geometry| {
            let triangles = unsafe { geometry.Anonymous.Triangles };
            let corners = if triangles.IndexFormat == DXGI_FORMAT_UNKNOWN {
                triangles.VertexCount
            } else {
                triangles.IndexCount
            };
            u64::from(corners / 3)
        })
        .sum()
}

/// The bytes the passes before `made`'s build write for it: the console's
/// bytes its geometries unpack and the host instances it makes.
fn written_bytes(made: &Ready) -> u64 {
    let unpacked: u64 = made.unpacks.iter().map(|(_, unpack)| unpack.bytes()).sum();
    unpacked + made.made_bytes()
}

/// The buffer of the card's own memory the passes before `ready`'s builds
/// write into on `host`, each build reading its own from it: the
/// console's bytes its geometries unpack and the host instances its top
/// levels make; with each unpack and where it writes. None when nothing
/// is written, or with the jobs that write refused on `list` when none
/// could be had.
fn written(host: &Host, list: &mut HostList, ready: &mut Vec<(&Job, Ready)>) -> Option<Written> {
    let bytes: u64 = ready.iter().map(|(_, made)| written_bytes(made)).sum();
    if bytes == 0 {
        return None;
    }
    let Some(buffer) = slabs::scratch(host, bytes) else {
        ready.retain(|(job, made)| {
            let kept = written_bytes(made) == 0;
            if !kept {
                refuse(list, job.destination, Refusal::NoMemory);
            }
            kept
        });
        return None;
    };
    let mut at = 0;
    let mut unpacks = Vec::new();
    for (_, made) in ready.iter_mut() {
        for (place, unpack) in &made.unpacks {
            let into = buffer.gpu + at;
            if let Some(geometry) = made.geometries.get_mut(*place) {
                if unpack.writes_positions() {
                    geometry.Anonymous.Triangles.VertexBuffer.StartAddress = into;
                } else {
                    geometry.Anonymous.Triangles.IndexBuffer = into;
                }
            }
            match unpack.pass {
                decode::Pass::Packed => COUNTS[UNPACKED_INDICES].fetch_add(1, Ordering::Relaxed),
                decode::Pass::Quantised => {
                    COUNTS[UNPACKED_POSITIONS].fetch_add(1, Ordering::Relaxed)
                }
                decode::Pass::Indices16 | decode::Pass::Indices32 => {
                    GIVEN[COPIED_INDICES].fetch_add(1, Ordering::Relaxed)
                }
                decode::Pass::Floats | decode::Pass::Halves => {
                    GIVEN[COPIED_FLOATS].fetch_add(1, Ordering::Relaxed)
                }
                decode::Pass::Bytes => 0,
            };
            unpacks.push((*unpack, into));
            at += unpack.bytes();
        }
        if made.instances > 0 {
            made.instances_at = buffer.gpu + at;
            at += made.made_bytes();
        }
    }
    Some((buffer, unpacks))
}

/// The table of the bottom levels standing in which `ready`'s top levels,
/// recorded on `list`, look up their instances' bottom levels on `host`,
/// made with room for every bottom level the book and the list's own work
/// may leave standing when the list is sent, with `RAVANA_RT_AT_CALL` on
/// those other lists put before it is sent too ([`book::reach_ahead`]),
/// and filled then; each top level holds it, and with it what it names.
/// None without top levels, or with them refused when the table or the
/// pass cannot be had.
fn standing_table(
    host: &Host,
    list: &mut HostList,
    ready: &mut Vec<(&Job, Ready)>,
) -> Option<Arc<instances::Fill>> {
    if !ready.iter().any(|(_, made)| made.top) {
        return None;
    }
    let reach = if at_call() {
        book::reach_ahead(list)
    } else {
        book::reach(list)
    };
    let table = instances::ready(host)
        .then(|| instances::table(host, reach))
        .flatten()
        .map(Arc::new);
    let Some(table) = table else {
        ready.retain(|(job, made)| {
            if made.top {
                refuse(list, job.destination, Refusal::NoMemory);
            }
            !made.top
        });
        return None;
    };
    for (_, made) in ready.iter_mut().filter(|(_, made)| made.top) {
        made.held = Some(Arc::clone(&table));
    }
    Some(table)
}

/// The upload memory of `ready`'s transforms and the instances the
/// processor read on `host`, written, each job's geometries and instance
/// pass reading theirs from it; none when none is taken, or with the jobs
/// that take some refused on `list` when none could be had.
fn uploaded(host: &Host, list: &mut HostList, ready: &mut Vec<(&Job, Ready)>) -> Option<Buffer> {
    let bytes: u64 = ready.iter().map(|(_, made)| made.upload_bytes()).sum();
    if bytes == 0 {
        return None;
    }
    let Some(upload) = factory::upload(host, bytes) else {
        ready.retain(|(job, made)| {
            let kept = made.upload_bytes() == 0;
            if !kept {
                refuse(list, job.destination, Refusal::NoMemory);
            }
            kept
        });
        return None;
    };
    let mut at = 0;
    for (_, made) in ready.iter_mut() {
        at = made.upload(&upload, at);
    }
    Some(upload)
}

/// A build placed: its range, inputs and scratch.
struct Placed {
    /// The title address it is built at.
    destination: u64,
    /// Whether it is a top level.
    top: bool,
    /// The host build flags, the update flag left out.
    flags: u32,
    /// A top level's instances, a bottom level's geometries.
    count: u32,
    /// Whether it is a top level built whole over one alike standing at
    /// its address, as [`TOP_ALIKE`] counts.
    alike: bool,
    /// What an update of it must find alike ([`Ready::shape`]).
    shape: u64,
    /// What an update's call must name alike ([`called_shape`]).
    called: u64,
    /// The bytes the title gave it.
    span: u64,
    /// Where it is built.
    range: Arc<Range>,
    /// The structure it updates; none for a full build.
    from: Option<Arc<Range>>,
    /// The title address of the structure it updates; 0 for a full build.
    source: u64,
    /// Its host inputs, which point into its [`Ready`].
    inputs: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    /// The bytes of scratch it takes, on 256.
    scratch: u64,
    /// A top level's table of the bottom levels standing.
    held: Option<Arc<instances::Fill>>,
    /// A bottom level's geometries as its build reads them.
    geometries: Vec<D3D12_RAYTRACING_GEOMETRY_DESC>,
    /// A top level's instances made on the card before its build.
    making: Option<instances::Making>,
    /// A bottom level's copy of its triangles, or a top level's instance
    /// array.
    copy: Option<Arc<positions::Piece>>,
    /// Where the card writes its compacted size as its build ends, for a
    /// structure built to be compacted.
    compacted: Option<Arc<posted::Slot>>,
    /// Whether Ravana built it to be compacted and compacts it on its own
    /// once that size is written.
    own: bool,
    /// The stamp its range's slot holds once the card has built it, and
    /// whether it is new, so the stamps pass writes it once the card has
    /// done the build: an update in place keeps its source's stamp, its
    /// range holding a structure the card can read before it and after.
    stamp: (u32, bool),
    /// The serialized structure restored in place of its build, by its
    /// key, and the card address of its bytes in upload memory once
    /// written there (`cache`).
    restore: Option<(cache::Key, Arc<cache::Blob>, u64)>,
    /// The key it is kept under once built (`cache`).
    kept: Option<cache::Key>,
    /// What builds it again once let go for room (`evict`); none for a top
    /// level.
    rebuild: Option<Arc<Rebuild>>,
}

impl Placed {
    /// The card's time its build is estimated to take (`cost`): a top
    /// level's by its instances, a bottom level's by its triangles, an
    /// update's where it starts from another structure.
    fn cost(&self) -> u64 {
        if self.top {
            return cost::top(u64::from(self.count));
        }
        if let Some((_, blob, _)) = &self.restore {
            return cost::copy(blob.len());
        }
        let triangles = self
            .geometries
            .iter()
            .map(|geometry| {
                let triangles = unsafe { geometry.Anonymous.Triangles };
                let corners = if triangles.IndexFormat == DXGI_FORMAT_UNKNOWN {
                    triangles.VertexCount
                } else {
                    triangles.IndexCount
                };
                u64::from(corners / 3)
            })
            .fold(0, u64::saturating_add);
        cost::bottom(triangles, self.from.is_some())
    }

    /// What the removal records' chunk of it tells of it.
    fn item(&self) -> chunks::Item {
        let (count, geometries) = if self.top {
            (u64::from(self.count), 0)
        } else {
            (triangles_of(&self.geometries), self.count)
        };
        chunks::Item {
            destination: self.destination,
            source: self.source,
            update: self.from.is_some(),
            count,
            geometries,
            flags: self.inputs.Flags.0.cast_unsigned(),
            scratch: self.scratch,
        }
    }

    /// The book's record of it once built.
    fn structure(&self) -> Structure {
        Structure {
            top: self.top,
            flags: self.flags,
            shape: self.shape,
            called: self.called,
            span: self.span,
            range: Arc::clone(&self.range),
            held: self.held.clone(),
            copy: self.copy.clone(),
            compacted: self.compacted.clone(),
            stamp: self.stamp.0,
            born: 0,
            rebuild: self.rebuild.clone(),
        }
    }
}

/// `job`, made ready as `made`, placed on `device` of `host` for `list`:
/// an update of the structure the list finds at its source where it was
/// built for updates with the same flags and shape, in place when its
/// destination is its source, else a full build; with `RAVANA_RT_AT_CALL`
/// on an update of the structure the list finds at its destination, in
/// place, the source its call names not read ([`updated_from`]). Any but an
/// update in place lies in a range of its own, as a list the card runs
/// before this one may still read the one standing there, but a top level
/// built whole while top levels are built in place, which lies where the
/// one built whole last recorded at its address lies, else where the top
/// level the list finds there lies, when that range and its instance array
/// take it ([`over_standing`]), else in a range and an array with room for
/// [`top_room`] instances, noted as where the next one there lies
/// (`homes`). A dispatch binds a top level's range as it is recorded,
/// which may be before the list building it again is sent, and the card
/// runs that dispatch after the build, so there it traces what the title
/// built last at that address, as on the console. A rehydrate the cache
/// holds is restored into a range of its size in place of a build, and one
/// it does not is kept once built, with its compacted size written for it,
/// unless it takes updates (`cache`). None, refused, without room.
fn placed(
    host: &Host,
    list: &mut HostList,
    (device, job, made): (&ID3D12Device5, &Job, &Ready),
    rehydrate: bool,
) -> Option<Placed> {
    let top = made.top;
    let flags = crate::rays::built_flags(job.flags, top) & !UPDATE;
    let Cached { restore, key } = cached(job, made, (top, rehydrate));
    let own = !top
        && (rehydrate || job.flags & UPDATE == 0)
        && flags & (ALLOW_UPDATE | ALLOW_COMPACTION) == 0
        && restore.is_none()
        && own_compaction();
    let built = if own { flags | ALLOW_COMPACTION } else { flags };
    let count = if top {
        made.instances
    } else {
        u32::try_from(made.geometries.len()).ok()?
    };
    let mut inputs = inputs_of(top, built, count, made);
    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
    unsafe {
        device.GetRaytracingAccelerationStructurePrebuildInfo(&raw const inputs, &raw mut info);
    };
    let shape = made.shape();
    let updates = updated_from(job);
    let standing = (!rehydrate && job.flags & UPDATE != 0)
        .then(|| updatable(list, updates, (top, flags, shape)))
        .flatten();
    #[cfg(test)]
    if let Some((source, stamp)) = &standing {
        ledger::note(list.number(), false, (source.slot(), *stamp));
    }
    let alike = top && standing.is_none() && over_alike(list, job.destination, flags, shape);
    let in_place = standing.is_some() && updates == job.destination;
    let stamp = standing
        .as_ref()
        .filter(|_| in_place)
        .map(|&(_, stamp)| stamp);
    let roomy = top && standing.is_none() && tops_in_place();
    let over = roomy
        .then(|| over_standing(list, job.destination, (&info, made)))
        .flatten();
    let (range, from, scratch) = if let Some((source, _)) = standing {
        inputs.Flags =
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS((flags | UPDATE).cast_signed());
        let range = if in_place {
            Arc::clone(&source)
        } else {
            room(host, list, job.destination, source.len())?
        };
        (range, Some(source), info.UpdateScratchDataSizeInBytes)
    } else {
        let range = match &over {
            Some((range, _)) => Arc::clone(range),
            None if roomy => room(host, list, job.destination, top_bytes(device, &inputs))?,
            None => room(
                host,
                list,
                job.destination,
                built_len(&info, restore.as_ref()),
            )?,
        };
        let scratch = restore.as_ref().map_or(info.ScratchDataSizeInBytes, |_| 0);
        (range, None, scratch)
    };
    let copy = over
        .and_then(|(_, array)| array)
        .or_else(|| copy_of(host, list, (job, made, top), (in_place, roomy)));
    if roomy {
        homes::set(job.destination, &range, copy.as_ref());
    }
    let making = top.then(|| making_of(made, copy.as_deref()));
    let compacted = (built & ALLOW_COMPACTION != 0 && restore.is_none())
        .then(|| posted::take(host))
        .flatten();
    let kept = key.filter(|_| compacted.is_some() && flags & ALLOW_UPDATE == 0);
    Some(Placed {
        destination: job.destination,
        top,
        flags,
        count,
        alike,
        shape,
        called: called_shape(job),
        span: job.span,
        source: if from.is_some() { updates } else { 0 },
        range,
        from,
        inputs,
        scratch: scratch.max(1).div_ceil(slabs::ALIGNMENT) * slabs::ALIGNMENT,
        held: made.held.clone(),
        geometries: made.geometries.clone(),
        making,
        copy,
        compacted,
        own,
        stamp: stamp.map_or_else(|| (stamps::next(), true), |stamp| (stamp, false)),
        restore: restore.map(|(key, blob)| (key, blob, 0)),
        kept,
        rebuild: (!top).then(|| Arc::new((job.clone(), rehydrate))),
    })
}

/// The instances a top level made ready as `made` makes on the card, its
/// instance array in `array` where it has one.
fn making_of(made: &Ready, array: Option<&positions::Piece>) -> instances::Making {
    instances::Making {
        source: made.source,
        count: made.instances,
        into: made.instances_at,
        array: array.and_then(positions::gpu),
    }
}

/// What the cache gives a build (`cache`).
struct Cached {
    /// The structure it restores in place of the build, by its key.
    restore: Option<(cache::Key, Arc<cache::Blob>)>,
    /// The key the build is kept under where it restores none.
    key: Option<cache::Key>,
}

/// What the cache gives the build of `job`, made ready as `made`, a top
/// level and a rehydrate as `kinds` says: a rehydrate's key read at its
/// call, the structure it holds restored where it may stand for the build
/// ([`cache::usable`]), else the key the build is kept under; nothing for
/// a geometry built with more vertices than its count.
fn cached(job: &Job, made: &Ready, (top, rehydrate): (bool, bool)) -> Cached {
    let Some((key, blob)) = (!top && rehydrate).then(|| cache::taken(job)).flatten() else {
        return Cached {
            restore: None,
            key: None,
        };
    };
    let widened = widened(job, made);
    let restore = blob
        .filter(|blob| cache::usable(blob, widened))
        .map(|blob| (key, blob));
    let key = (restore.is_none() && !widened).then_some(key);
    Cached { restore, key }
}

/// The bytes a bottom level placed takes: those the card asks in `info`
/// for a build, the structure's own for one `restore` restores.
fn built_len(
    info: &D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
    restore: Option<&(cache::Key, Arc<cache::Blob>)>,
) -> u64 {
    restore.map_or(info.ResultDataMaxSizeInBytes, |(_, blob)| blob.restored())
}

/// Whether a geometry of the bottom level `job`, made ready as `made`, is
/// built with more vertices than its count, as its indices name them.
fn widened(job: &Job, made: &Ready) -> bool {
    let Ok(Inputs::Bottom(geometries)) = &job.inputs else {
        return false;
    };
    geometries
        .iter()
        .zip(&made.geometries)
        .any(|(triangles, described)| {
            unsafe { described.Anonymous.Triangles }.VertexCount > triangles.vertices
        })
}

/// The range and the instance array a top level built whole at title
/// address `destination` for `list`, made ready as `made`, lies in, over
/// what stands there: where the one built whole last recorded there lies
/// (`homes`), else where the top level `list` finds there lies, the first
/// whose range takes the card's size for it in `info` and whose array,
/// where it has one, takes its array; none for neither. The array none
/// where the one there has none.
fn over_standing(
    list: &HostList,
    destination: u64,
    (info, made): (
        &D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
        &Ready,
    ),
) -> Option<(Arc<Range>, Option<Arc<positions::Piece>>)> {
    let array = (4 * made.array_words()).next_multiple_of(16);
    let takes = |(range, copy): &(Arc<Range>, Option<Arc<positions::Piece>>)| {
        range.len() >= info.ResultDataMaxSizeInBytes
            && copy.as_ref().is_none_or(|piece| piece.len() >= array)
    };
    homes::at(destination).filter(takes).or_else(|| {
        book::get(list, destination)
            .filter(|standing| standing.top)
            .map(|standing| (standing.range, standing.copy))
            .filter(takes)
    })
}

/// The bytes on `device` of the range a top level of `inputs` built whole
/// takes while top levels are built in place: the card's size for
/// [`top_room`] of its instances.
fn top_bytes(
    device: &ID3D12Device5,
    inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
) -> u64 {
    let roomy = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        NumDescs: top_room(inputs.NumDescs),
        ..*inputs
    };
    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
    unsafe {
        device.GetRaytracingAccelerationStructurePrebuildInfo(&raw const roomy, &raw mut info);
    };
    info.ResultDataMaxSizeInBytes
}

/// The piece of the pool on `host` that `job`, made ready as `made`,
/// writes for `list`: a top level's instance array, with room for one
/// entry at least, which a program reads where its instance is past the
/// array, or a bottom level's copy of its triangles; for an update `in
/// place`, the one standing at its destination when that is its size, or
/// for a top level when it takes the array, as a top level's array may
/// have room for more instances, else a new one, as a list the card runs
/// before this one may still read the one standing, a top level's with
/// room for [`top_room`] instances where it is `roomy`; none when no room
/// is left.
fn copy_of(
    host: &Host,
    list: &HostList,
    (job, made, top): (&Job, &Ready, bool),
    (in_place, roomy): (bool, bool),
) -> Option<Arc<positions::Piece>> {
    let len = if top {
        4 * made.array_words()
    } else {
        positions::copy_bytes(&made.geometries)
    };
    if len == 0 {
        return None;
    }
    let wanted = len.next_multiple_of(16);
    let standing = in_place
        .then(|| book::get(list, job.destination))
        .flatten()
        .filter(|structure| structure.top == top)
        .and_then(|structure| structure.copy)
        .filter(|piece| piece.len() == wanted || (top && piece.len() > wanted));
    let taken = if roomy {
        4 * array_words(top_room(made.instances))
    } else {
        len
    };
    standing.or_else(|| positions::take(host, taken))
}

/// The host inputs of a structure of `count` items, a top level's
/// instances or a bottom level's geometries as `made` holds them, with the
/// host's build `flags`.
fn inputs_of(
    top: bool,
    flags: u32,
    count: u32,
    made: &Ready,
) -> D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
    let (kind, items) = if top {
        (
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                InstanceDescs: if count == 0 { 0 } else { made.instances_at },
            },
        )
    } else {
        (
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
                pGeometryDescs: made.geometries.as_ptr(),
            },
        )
    };
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: kind,
        Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS(flags.cast_signed()),
        NumDescs: count,
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: items,
    }
}

/// `inputs` made ready on `list` of `host`: a bottom level's geometries
/// as the host builds them, each with its index buffer's title address,
/// their vertices out of bounds kept active when `keep`, for a structure
/// built for updates or an update; or where the card reads a top level's
/// instances as the title wrote them, in the copy of title memory holding
/// them, asked to be brought up to date at submission, else as the
/// processor read them, at the call where they lie apart or now where no
/// copy holds them.
fn prepared(
    host: &Host,
    list: &mut HostList,
    inputs: &Inputs,
    keep: bool,
) -> Result<Ready, Refusal> {
    let mut made = Ready::default();
    match inputs {
        Inputs::Bottom(geometries) => {
            if geometries.is_empty() {
                return Err(Refusal::Empty);
            }
            for (place, triangles) in geometries.iter().enumerate() {
                let (described, unpacks) = geometry(host, list, triangles, keep)?;
                made.geometries.push(described);
                made.topology.push(triangles.index_buffer);
                made.unpacks
                    .extend(unpacks.into_iter().flatten().map(|unpack| (place, unpack)));
                if let Some(bytes) = triangles.transform {
                    made.transforms.push((place, bounded_transform(bytes)));
                }
            }
        }
        Inputs::Top(instances) => {
            made.top = true;
            made.instances = instances.count;
            if instances.count == 0 {
                return Ok(made);
            }
            let bytes = PIECE * u64::from(instances.count);
            let card = (instances.at != 0)
                .then(|| found(host, list, instances.at, bytes, 4).ok())
                .flatten();
            if let Some(at) = card {
                made.source = at;
                return Ok(made);
            }
            made.read = if instances.at == 0 {
                instances.read.clone()
            } else {
                read_instances(instances.at, instances.count)?
            };
            if made.read.len() != usize::try_from(instances.count).unwrap_or(usize::MAX) {
                return Err(unreadable(UNREADABLE_TOPS));
            }
            COUNTS[READ_HERE].fetch_add(1, Ordering::Relaxed);
        }
    }
    Ok(made)
}

/// A geometry's 3x4 transform of `bytes` as its build is given it: zeros,
/// which gather its triangles at one point, where a value is not finite or
/// past 1e10, as the instance pass takes such an instance out.
fn bounded_transform(bytes: [u8; 48]) -> [u8; 48] {
    let unbounded = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .any(|word| u32::from_le_bytes(*word) & 0x7FFF_FFFF > FAR_BITS);
    if unbounded { [0; 48] } else { bytes }
}

/// The `count` instances of title memory at `at`, read now.
///
/// # Errors
///
/// [`Refusal::Unreadable`] where the title's memory does not give them.
fn read_instances(at: u64, count: u32) -> Result<Vec<[u8; 64]>, Refusal> {
    let mut read =
        vec![[0_u8; 64]; usize::try_from(count).map_err(|_| unreadable(UNREADABLE_TOPS))?];
    let at = usize::try_from(at).map_err(|_| unreadable(UNREADABLE_TOPS))?;
    if ravana_sys::safe::read(at, read.as_flattened_mut()) {
        Ok(read)
    } else {
        Err(unreadable(UNREADABLE_TOPS))
    }
}

/// The host index format of the console's `format` and the bytes of an
/// index of it: none, 16 or 32 bits; none for another.
pub const fn index_format(format: u32) -> Option<(DXGI_FORMAT, u64)> {
    match format {
        0 => Some((DXGI_FORMAT_UNKNOWN, 0)),
        57 => Some((DXGI_FORMAT(57), 2)),
        42 => Some((DXGI_FORMAT(42), 4)),
        _ => None,
    }
}

/// The bytes of a component of a vertex of `format` and of the vertex, of
/// the formats DXR 1.1 builds from; none for another.
pub const fn vertex_format(format: u32) -> Option<(u64, u64)> {
    match format {
        6 => Some((4, 12)),
        24 => Some((4, 4)),
        10 | 11 | 13 => Some((2, 8)),
        34 | 35 | 37 => Some((2, 4)),
        28 | 31 => Some((1, 4)),
        49 | 51 => Some((1, 2)),
        _ => None,
    }
}

/// The host's description of `triangles`, its vertices and indices read
/// through their copies on the card on `list` of `host`, asked to be
/// brought up to date at submission, never past the bytes found there,
/// with the console's bytes it unpacks first, its indices and its
/// positions, a vertex out of bounds kept active when `keep`, whose
/// addresses it is given once the buffer they are unpacked into is cut, as
/// its transform is once the upload memory is.
fn geometry(
    host: &Host,
    list: &mut HostList,
    triangles: &Triangles,
    keep: bool,
) -> Result<(D3D12_RAYTRACING_GEOMETRY_DESC, [Option<decode::Unpack>; 2]), Refusal> {
    let shape = shape(host, triangles)?;
    let indices = if shape.index_bytes == 0 {
        0
    } else {
        triangles.indices / 3 * 3
    };
    let vertices = if shape.index_bytes != 0 && indices == 0 {
        0
    } else {
        triangles.vertices
    };
    if shape.index_bytes != 0 && indices > 0 && vertices == 0 {
        return Err(Refusal::Format);
    }
    if vertices > 0 && !triangles.stride.is_multiple_of(shape.component) {
        return Err(Refusal::Alignment);
    }
    let vertices = vertices_named(host, list, triangles, &shape, indices, vertices);
    let (vertex_gpu, positions) = if vertices == 0 {
        (0, None)
    } else {
        positions_read(host, list, triangles, (&shape, vertices, keep))?
    };
    let (index_gpu, packed) = if indices == 0 {
        (0, None)
    } else if shape.packed {
        let len = decode::packed_len(triangles.index_buffer)
            .ok_or_else(|| unreadable(UNREADABLE_PACKED))?;
        let at = found(host, list, triangles.index_buffer, len, 4)?;
        let read = decode::Read { at, len };
        let unpack = decode::Unpack::indices(read, indices / 3, triangles.swap, vertices);
        (0, Some(unpack))
    } else {
        let len = u64::from(indices) * shape.index_bytes;
        let at = found(host, list, triangles.index_buffer, len, shape.index_bytes)?;
        let read = decode::Read { at, len };
        let copied = decode::Unpack::copied_indices(read, indices / 3, shape.index_bytes, vertices);
        (0, Some(copied))
    };
    let unpacks = [packed, positions];
    if unpacks
        .iter()
        .flatten()
        .any(|unpack| unpack.groups().is_none())
    {
        return Err(Refusal::Format);
    }
    let (vertex_format, stride) = if shape.positions == Positions::Plain {
        (
            DXGI_FORMAT(triangles.vertex_format.cast_signed()),
            triangles.stride,
        )
    } else {
        (DXGI_FORMAT_R32G32B32_FLOAT, 12)
    };
    let described = D3D12_RAYTRACING_GEOMETRY_DESC {
        Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
        Flags: D3D12_RAYTRACING_GEOMETRY_FLAGS((triangles.flags & 3).cast_signed()),
        Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
            Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                Transform3x4: 0,
                IndexFormat: if indices == 0 {
                    DXGI_FORMAT_UNKNOWN
                } else {
                    shape.index_format
                },
                VertexFormat: vertex_format,
                IndexCount: indices,
                VertexCount: vertices,
                IndexBuffer: index_gpu,
                VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                    StartAddress: vertex_gpu,
                    StrideInBytes: stride,
                },
            },
        },
    };
    Ok((described, unpacks))
}

/// Where the build of `triangles`, read as `shape`, finds its `vertices`
/// positions through the copy on `list` of `host`, never past the bytes
/// found there: the card address of the copy for a format read as it is,
/// else 0 and the pass that writes them out first, a vertex out of bounds
/// kept active when `keep`.
fn positions_read(
    host: &Host,
    list: &mut HostList,
    triangles: &Triangles,
    (shape, vertices, keep): (&Shape, u32, bool),
) -> Result<(u64, Option<decode::Unpack>), Refusal> {
    if shape.positions == Positions::Quantised {
        let head = triangles
            .vertex_buffer
            .checked_sub(decode::HEAD)
            .ok_or_else(|| unreadable(UNREADABLE_QUANTISED))?;
        let len = decode::HEAD + u64::from(vertices - 1) * triangles.stride + shape.vertex_bytes;
        let at = found(host, list, head, len, 4)?;
        let stride = u32::try_from(triangles.stride).map_err(|_| Refusal::Alignment)?;
        let read = decode::Read { at, len };
        return Ok((
            0,
            Some(decode::Unpack::positions(read, vertices, stride, keep)),
        ));
    }
    let len = u64::from(vertices - 1) * triangles.stride + shape.vertex_bytes;
    let at = found(host, list, triangles.vertex_buffer, len, shape.component)?;
    let read = decode::Read { at, len };
    let unpack = match shape.positions {
        Positions::Plain | Positions::Quantised => return Ok((at, None)),
        Positions::Floats => {
            let stride = u32::try_from(triangles.stride).map_err(|_| Refusal::Alignment)?;
            decode::Unpack::copied_floats(read, vertices, stride, keep)
        }
        Positions::Halves => {
            let stride = u32::try_from(triangles.stride).map_err(|_| Refusal::Alignment)?;
            let two = triangles.vertex_format == TWO_HALVES;
            decode::Unpack::copied_halves(read, vertices, stride, (two, keep))
        }
    };
    Ok((0, Some(unpack)))
}

/// How the host reads a geometry's indices and vertices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Shape {
    /// The host's index format.
    index_format: DXGI_FORMAT,
    /// The bytes of an index the console wrote, 0 for none.
    index_bytes: u64,
    /// The bytes of a component of a vertex the console wrote, which its
    /// place and stride are multiples of.
    component: u64,
    /// The bytes of a vertex the console wrote.
    vertex_bytes: u64,
    /// Whether its indices are the console's packed ones, unpacked first.
    packed: bool,
    /// How its positions reach its build.
    positions: Positions,
}

/// How a geometry's positions reach its build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Positions {
    /// Read as the title wrote them, in a format with no value out of
    /// bounds.
    Plain,
    /// The console's quantised ones, unpacked first.
    Quantised,
    /// Three 32-bit floats, copied first.
    Floats,
    /// Two or three 16-bit floats, copied first as three 32-bit floats.
    Halves,
}

/// How the host reads the indices and vertices of `triangles` on `host`,
/// as [`shape_of`] tells, refused where they are the console's packed
/// indices or quantised positions and the passes that unpack them cannot
/// be had.
fn shape(host: &Host, triangles: &Triangles) -> Result<Shape, Refusal> {
    let shape = shape_of(triangles)?;
    if shape.packed && !decode::ready(host) {
        return Err(Refusal::PackedIndices);
    }
    if shape.positions == Positions::Quantised && !decode::ready(host) {
        return Err(Refusal::QuantisedPositions);
    }
    let copied = matches!(shape.positions, Positions::Floats | Positions::Halves);
    if (shape.index_bytes != 0 || copied) && !decode::ready(host) {
        return Err(Refusal::Format);
    }
    Ok(shape)
}

/// How the host reads the indices and vertices of `triangles`: 16 or
/// 32-bit indices or none, and the position formats of DXR 1.1, as they
/// are; the console's packed indices as 16-bit ones and its quantised
/// positions as three floats once unpacked; other formats refused.
fn shape_of(triangles: &Triangles) -> Result<Shape, Refusal> {
    let packed = triangles.index_format == decode::PACKED_INDICES;
    let quantised = triangles.vertex_format == decode::QUANTISED_POSITIONS;
    let (index_format, index_bytes) = if packed {
        (DXGI_FORMAT_R16_UINT, 2)
    } else {
        index_format(triangles.index_format).ok_or(Refusal::Format)?
    };
    let (component, vertex_bytes) = if quantised {
        (4, decode::QUANTISED_BYTES)
    } else {
        vertex_format(triangles.vertex_format).ok_or(Refusal::Format)?
    };
    Ok(Shape {
        index_format,
        index_bytes,
        component,
        vertex_bytes,
        packed,
        positions: match triangles.vertex_format {
            _ if quantised => Positions::Quantised,
            FLOATS => Positions::Floats,
            FOUR_HALVES | TWO_HALVES => Positions::Halves,
            _ => Positions::Plain,
        },
    })
}

/// The vertices a geometry of `triangles` read as `shape` with `indices`
/// indices is built with, `vertices` as the title gives them: where the
/// processor reads its plain indices and finds one naming a vertex at or
/// past them, as many as reach that one when the copy on `list` of `host`
/// holds them, else as given, the index pass then making those triangles
/// empty; counted either way, the first said.
fn vertices_named(
    host: &Host,
    list: &mut HostList,
    triangles: &Triangles,
    shape: &Shape,
    indices: u32,
    vertices: u32,
) -> u32 {
    if indices == 0 || vertices == 0 || shape.packed {
        return vertices;
    }
    let Some(furthest) = furthest_index(triangles.index_buffer, indices, shape.index_bytes) else {
        return vertices;
    };
    if furthest < vertices {
        return vertices;
    }
    let len = u64::from(furthest) * triangles.stride + shape.vertex_bytes;
    let widened = shape.positions != Positions::Quantised
        && found(host, list, triangles.vertex_buffer, len, shape.component).is_ok();
    let seen = GIVEN[PAST].fetch_add(1, Ordering::Relaxed);
    if widened {
        GIVEN[WIDENED].fetch_add(1, Ordering::Relaxed);
    }
    if seen < PAST_SAID {
        tracing::warn!(target: "d3d12", indices, vertices, furthest, widened, index_buffer = format_args!("{:#x}", triangles.index_buffer), "a host build's indices name a vertex past the geometry's count: built with the vertices to the furthest where their copy holds them, else those triangles made empty");
    }
    if widened {
        furthest.saturating_add(1)
    } else {
        vertices
    }
}

/// The furthest of `count` indices of `bytes` bytes each at title address
/// `at`, as the processor reads them, kept for the next build from the same
/// buffer; none where they cannot all be read.
fn furthest_index(at: u64, count: u32, bytes: u64) -> Option<u32> {
    static FURTHEST: Mutex<Option<Furthest>> = Mutex::new(None);
    let key = (at, count, bytes);
    let kept = FURTHEST
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .and_then(|furthest| furthest.get(&key).copied());
    if kept.is_some() {
        return kept;
    }
    let address = usize::try_from(at).ok().filter(|&address| address != 0)?;
    let mut read = vec![0_u8; usize::try_from(u64::from(count) * bytes).ok()?];
    if !ravana_sys::safe::read(address, &mut read) {
        return None;
    }
    let furthest = if bytes == 4 {
        read.as_chunks::<4>()
            .0
            .iter()
            .map(|word| u32::from_le_bytes(*word))
            .max()
    } else {
        read.as_chunks::<2>()
            .0
            .iter()
            .map(|half| u32::from(u16::from_le_bytes(*half)))
            .max()
    }?;
    let mut kept = FURTHEST.lock().unwrap_or_else(PoisonError::into_inner);
    let kept = kept.get_or_insert_with(HashMap::new);
    if kept.len() >= FURTHEST_KEPT {
        kept.clear();
    }
    kept.insert(key, furthest);
    Some(furthest)
}

/// The card address of `len` bytes of title memory at `address` in the copy
/// on `list` of `host` holding them, which must lie on `alignment` bytes.
fn found(
    host: &Host,
    list: &mut HostList,
    address: u64,
    len: u64,
    alignment: u64,
) -> Result<u64, Refusal> {
    let (gpu, rest) = list.find(host, address, len).ok_or(Refusal::NoCopy)?;
    if rest < len {
        return Err(Refusal::NoCopy);
    }
    if !gpu.is_multiple_of(alignment) {
        return Err(Refusal::Alignment);
    }
    Ok(gpu)
}

/// The title address of the structure an update `job` starts from: with
/// `RAVANA_RT_AT_CALL` on its destination, which it updates in place, else
/// the source its call names.
fn updated_from(job: &Job) -> u64 {
    if at_call() {
        job.destination
    } else {
        job.source
    }
}

/// The range and the stamp of the structure built for updates that `list`
/// finds at title address `source`, of the same level as `top`, built with
/// the host's `flags` and of `shape`: one a list sent before it built, or
/// the list itself, so the card has built it by the time it runs the
/// update; none for another, as an update from a structure of another
/// shape is no build the card's builder is sure to end.
fn updatable(
    list: &HostList,
    source: u64,
    (top, flags, shape): (bool, u32, u64),
) -> Option<(Arc<Range>, u32)> {
    book::get(list, source)
        .filter(|structure| {
            structure.top == top
                && structure.flags == flags
                && structure.shape == shape
                && flags & ALLOW_UPDATE != 0
        })
        .map(|structure| (structure.range, structure.stamp))
}

/// What an update's call must name alike in the structure it starts from,
/// as one number, read from `job`'s call as [`Ready::shape`] reads it made
/// ready: a top level's instances; a bottom level's geometries, each with
/// its host flags, its formats, its counts, whether it has a transform and
/// the title address of its indices; none for a job refused. Calls alike
/// are made ready alike, their indices left as they were.
fn called_shape(job: &Job) -> u64 {
    let mix = |key: u64, value: u64| (key ^ value).wrapping_mul(0x0100_0000_01b3);
    match &job.inputs {
        Ok(Inputs::Top(instances)) => u64::from(instances.count) | 1 << 63,
        Ok(Inputs::Bottom(geometries)) => {
            geometries
                .iter()
                .fold(0xcbf2_9ce4_8422_2325, |key, triangles| {
                    [
                        u64::from(triangles.flags & 3),
                        u64::from(triangles.index_format),
                        u64::from(triangles.vertex_format),
                        u64::from(triangles.indices),
                        u64::from(triangles.vertices),
                        u64::from(triangles.transform.is_some()),
                        triangles.index_buffer,
                    ]
                    .into_iter()
                    .fold(key, mix)
                })
        }
        Err(_) => 0,
    }
}

/// Whether `job` runs as an update of the structure its list finds where
/// it starts from ([`updated_from`]), `standing` that structure's level,
/// host flags and call shape: as [`placed`] finds it [`updatable`], as far
/// as the call tells, an update of the job's level, built for updates with
/// the job's host flags, whose call named the geometries the job's names
/// ([`called_shape`]). [`placed`] builds any other whole, a bottom level in
/// a range of its own, so it weighs as a build.
fn refits(job: &Job, (top, flags, called): (bool, u32, u64)) -> bool {
    let wanted = crate::rays::built_flags(job.flags, top) & !UPDATE;
    job.flags & UPDATE != 0
        && matches!(&job.inputs, Ok(inputs) if matches!(inputs, Inputs::Top(_)) == top)
        && flags == wanted
        && wanted & ALLOW_UPDATE != 0
        && called == called_shape(job)
}

/// Whether a top level of the host's `flags` and `shape`, built whole
/// at title address `destination`, is built over one `list` finds
/// standing there alike: a top level of the same flags and shape, which an
/// update could start from had it been built for updates.
fn over_alike(list: &HostList, destination: u64, flags: u32, shape: u64) -> bool {
    book::get(list, destination).is_some_and(|structure| {
        structure.top && structure.flags == flags && structure.shape == shape
    })
}

/// Counts the top level `one` among [`TOP_BUILDS`] or [`TOP_UPDATES`],
/// [`TOP_ALIKE`], [`TOP_UPDATABLE`] and [`TOP_INSTANCES`].
fn count_top(one: &Placed) {
    let updated = one.from.is_some();
    let kind = if updated { TOP_UPDATES } else { TOP_BUILDS };
    COUNTS[kind].fetch_add(1, Ordering::Relaxed);
    if one.alike {
        COUNTS[TOP_ALIKE].fetch_add(1, Ordering::Relaxed);
    }
    if !updated && one.flags & ALLOW_UPDATE != 0 {
        COUNTS[TOP_UPDATABLE].fetch_add(1, Ordering::Relaxed);
    }
    COUNTS[TOP_INSTANCES].fetch_add(u64::from(one.count), Ordering::Relaxed);
}

/// A new range of `len` bytes on `host` for a structure at title address
/// `destination`, for every build but an update in place and a top level
/// built in place ([`placed`]): a list the card runs before the one
/// writing it may still read the range of a bottom level standing there
/// through a top level built over it; none, refused on `list`, when no
/// room is left.
fn room(host: &Host, list: &mut HostList, destination: u64, len: u64) -> Option<Arc<Range>> {
    let range = slabs::take(host, len);
    if range.is_none() {
        refuse(list, destination, Refusal::NoRoom);
    }
    range
}

/// The compacted size the card wrote for `source` as its build ended, on
/// the host's alignment, where it was built to be compacted, the card
/// wrote it, and it fits the range the structure lies in.
fn compacted_len(source: &Structure) -> Option<u64> {
    let size = source.compacted.as_ref()?.read();
    let len = size.div_ceil(slabs::ALIGNMENT) * slabs::ALIGNMENT;
    (size > 0 && len <= source.range.len()).then_some(len)
}

/// Whether top levels built whole are built in place: the switch, and in a
/// test unless its thread turned it off, while what a list does to the
/// book waits for it to be sent. With `RAVANA_ORDERED_NAMES=0` the book
/// changes as the work is recorded, so two builds in one range sent in
/// another order than recorded would leave the range holding the table of
/// the one the card ran first, while the top level it finds there names
/// what the other's does.
fn tops_in_place() -> bool {
    #[cfg(test)]
    if TOPS_MOVED_TESTED.get() {
        return false;
    }
    TOPS_IN_PLACE.on() && book::ordered()
}

/// The dwords of the instance array of a top level of `instances`: its
/// count, then an entry for each instance, room for one at least.
fn array_words(instances: u32) -> u64 {
    (1 + ARRAY_ENTRY * u64::from(instances)).max(ARRAY_LEAST)
}

/// The instances a top level of `instances` built whole takes room for
/// while top levels are built in place: the next power of two of them,
/// [`TOP_ROOM_LEAST`] at least, so the builds after it at its address with
/// more instances, up to that, lie in its range too.
fn top_room(instances: u32) -> u32 {
    let least = instances.max(TOP_ROOM_LEAST);
    least.checked_next_power_of_two().unwrap_or(least)
}

/// Whether bottom levels are compacted on Ravana's own: the switch, and in
/// a test only on the thread that asks for it.
fn own_compaction() -> bool {
    #[cfg(test)]
    if !OWN_TESTED.get() {
        return false;
    }
    OWN_COMPACTION.on()
}

/// The bottom levels waiting to be compacted on Ravana's own whose
/// compacted sizes the card wrote, at most [`OWN_A_CALL`] of them, each by
/// title address with the range it lies in and the length it compacts
/// into, taken off the queue; one `list` finds gone or built again
/// meanwhile is forgotten, and one whose size is not written yet waits. A
/// size written means the card ran the build, so the list that recorded it
/// was sent and `list` finds it.
fn own_ready(list: &HostList) -> Vec<(u64, Arc<Range>, u64)> {
    let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    if pending.is_empty() {
        return Vec::new();
    }
    let mut ready = Vec::new();
    pending.retain(|(at, built)| {
        let Some(structure) = built.upgrade().and_then(|range| {
            book::get(list, *at).filter(|structure| Arc::ptr_eq(&structure.range, &range))
        }) else {
            return false;
        };
        if ready.len() >= OWN_A_CALL {
            return true;
        }
        match compacted_len(&structure) {
            Some(len) => {
                ready.push((*at, Arc::clone(&structure.range), len));
                false
            }
            None => structure
                .compacted
                .as_ref()
                .is_some_and(|slot| slot.read() == 0),
        }
    });
    ready
}

/// Records on `list` of `host` the compactions of Ravana's own whose sizes
/// the card wrote: each bottom level copied compacted into a range of its
/// compacted size, which its entry in the book then takes, so the top
/// levels built after name it there, and which the cache serializes from
/// where it keeps the level (`cache`); one built again while it was copied
/// keeps its new range.
fn compact_own(host: &Host, list: &mut HostList) {
    let ready = own_ready(list);
    if ready.is_empty() {
        return;
    }
    let Some(newest) = list.newest().cloned() else {
        return;
    };
    list.time_work(host, crate::output::card_times::Program::Own(STAMPED));
    let list4: &ID3D12GraphicsCommandList4 = &newest;
    copy_wait(host, list4);
    let items = ready
        .iter()
        .map(|(at, built, _)| chunks::Item {
            destination: *at,
            source: *at,
            count: built.len(),
            ..chunks::Item::default()
        })
        .collect();
    let kind = (chunks::Kind::Compactions, (1, 1));
    chunks::begin(list4, list.number(), kind, items);
    let mut stamped = Vec::new();
    for (at, built, len) in ready {
        let Some(range) = slabs::take(host, len) else {
            continue;
        };
        let mode = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT;
        unsafe { list4.CopyRaytracingAccelerationStructure(range.gpu(), built.gpu(), mode) };
        budget::spend(cost::copy(built.len()));
        list.add_structure_work(timing::learnt(cost::copy(built.len())), false);
        list.keep_alive(Arc::clone(&built) as Kept);
        list.keep_alive(Arc::clone(&range) as Kept);
        cache::own_compacted(&built, &range);
        let stamp = stamps::next();
        stamped.push((range.slot(), stamp));
        if book::swap(list, at, &built, (range, stamp)) {
            COUNTS[OWN_COMPACTED].fetch_add(1, Ordering::Relaxed);
            COUNTS[OWN_FROM].fetch_add(built.len(), Ordering::Relaxed);
            COUNTS[OWN_TO].fetch_add(len, Ordering::Relaxed);
        }
    }
    chunks::end(list4);
    copy_wait(host, list4);
    stamps::record(host, list, &stamped);
}

/// Gives `list` of `host` the source at title address `from` a copy is
/// about to read where it finds none another way: one still waiting for
/// the frame's budget is built first, past it, from its inputs as kept at
/// its call where this list may read them (`budget::take`); one the budget
/// gave on another list not sent yet, which the card may run after this
/// one, is built again first the same way, counted, unless
/// `RAVANA_RT_COPY_SOURCES_AGAIN=0`; one let go for room is built again
/// first from the job that built it last (`evict`). Where none of these
/// gives a source the list may read, it is built from `asked`, the job the
/// title asked there before the copy's call, as the copy took it at that
/// call (`asked`), counted, unless the address is quarantined or the build
/// estimated past what the card may run at once.
fn source_for_copy(host: &Host, list: &mut HostList, from: u64, asked: Option<&Rebuild>) {
    if let Some(held) = budget::take(from, list.number(), book::current(list)) {
        record_given(host, list, vec![(&held.0, held.2.as_ref())], held.1);
        if sources_again() {
            book::handed(list, std::slice::from_ref(&held));
        }
    } else if sources_again()
        && book::get(list, from).is_none()
        && let Some((job, rehydrate, frozen)) = book::handed_elsewhere(list, from)
    {
        record_given(host, list, vec![(&job, frozen.as_ref())], rehydrate);
        COUNTS[SOURCES_AGAIN_BUILT].fetch_add(1, Ordering::Relaxed);
    } else if book::get(list, from).is_none()
        && let Some((job, rehydrate, _)) = evict::revived(&[from]).pop()
    {
        if rehydrate {
            cache::prepare(&job);
        }
        record_given(host, list, vec![(&job, None)], rehydrate);
    } else if let Some((job, rehydrate)) = asked
        && book::get(list, from).is_none()
        && buildable(job)
    {
        if *rehydrate {
            cache::prepare(job);
        }
        record_given(host, list, vec![(job, None)], *rehydrate);
        COUNTS[SOURCES_ASKED_BUILT].fetch_add(1, Ordering::Relaxed);
    }
}

/// Whether a structure built for updates is copied whole where the title
/// asks it compacted on `host`: under the compatibility layer on an NVIDIA
/// card, unless `RAVANA_LAYER_KEEP_UPDATABLE` is 0.
fn keeps_updatable_whole(host: &Host) -> bool {
    ravana_sys::layer::layered() && host.nvidia() && LAYER_KEEP_UPDATABLE.on()
}

/// Records on `list` of `host` a copy of the structure at title address
/// `from` to `to`: where `compact` asks it and the card wrote the
/// structure's compacted size as its build ended, a compaction into a
/// range of that size, which takes updates as its source did and is not
/// compacted again, but for a structure built for updates where
/// [`keeps_updatable_whole`]; else a clone in a range of its size, which keeps where
/// its source's compacted size is written. A top level is cloned while top
/// levels are built in place, not counted as uncompacted: one built in its
/// source's range before the card runs the copy may compact larger, or not
/// be built to be compacted. Either takes the source's level, flags and
/// span, and a top level's range and array hold what the card finds named
/// in its source's as it runs the copy (`book`). A source the list finds
/// no other way is built first ([`source_for_copy`]), from `asked`, the
/// job the title asked there before the copy's call, where nothing else
/// gives it. The copy spans `span`, the range the title's arena handed out
/// at `to` where it told one, else its source's.
fn record_copy(
    host: &Host,
    list: &mut HostList,
    (to, from): (u64, u64),
    (compact, span): (bool, Option<u64>),
    asked: Option<&Rebuild>,
) {
    source_for_copy(host, list, from, asked);
    let Some(newest) = list.newest().cloned() else {
        return;
    };
    list.time_work(host, crate::output::card_times::Program::Own(STAMPED));
    let Some(source) = book::get(list, from) else {
        refuse(list, to, Refusal::NoSource);
        return;
    };
    #[cfg(test)]
    ledger::note(list.number(), false, (source.range.slot(), source.stamp));
    let whole = source.flags & ALLOW_UPDATE != 0 && keeps_updatable_whole(host);
    let compacts = compact && !(source.top && tops_in_place()) && !whole;
    let compacted = compacts.then(|| compacted_len(&source)).flatten();
    if compacts && compacted.is_none() {
        COUNTS[UNCOMPACTED].fetch_add(1, Ordering::Relaxed);
    }
    let Some(range) = room(host, list, to, compacted.unwrap_or(source.range.len())) else {
        return;
    };
    let list4: &ID3D12GraphicsCommandList4 = &newest;
    let mode = if compacted.is_some() {
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT
    } else {
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_CLONE
    };
    copy_wait(host, list4);
    let item = chunks::Item {
        destination: to,
        source: from,
        count: source.range.len(),
        flags: source.flags,
        ..chunks::Item::default()
    };
    chunks::begin(
        list4,
        list.number(),
        (chunks::Kind::Copies, (1, 1)),
        vec![item],
    );
    unsafe { list4.CopyRaytracingAccelerationStructure(range.gpu(), source.range.gpu(), mode) };
    budget::spend(cost::copy(source.range.len()));
    list.add_structure_work(timing::learnt(cost::copy(source.range.len())), false);
    let copy = source.copy.as_ref().and_then(|from| {
        let into = positions::take(host, from.len())?;
        positions::record_move(host, list4, from, &into);
        list.keep_alive(Arc::clone(from) as Kept);
        list.keep_alive(Arc::clone(&into) as Kept);
        Some(into)
    });
    chunks::end(list4);
    copy_wait(host, list4);
    let stamp = stamps::next();
    stamps::record(host, list, &[(range.slot(), stamp)]);
    COUNTS[COPIES].fetch_add(1, Ordering::Relaxed);
    if compacted.is_some() {
        COUNTS[COMPACTED].fetch_add(1, Ordering::Relaxed);
        COUNTS[COMPACTED_FROM].fetch_add(source.range.len(), Ordering::Relaxed);
        COUNTS[COMPACTED_TO].fetch_add(range.len(), Ordering::Relaxed);
    }
    list.keep_alive(Arc::clone(&source.range) as Kept);
    list.keep_alive(Arc::clone(&range) as Kept);
    let kept = if compacted.is_some() {
        None
    } else {
        source.compacted.clone()
    };
    let read = (Arc::clone(&source.range), source.copy.clone());
    book::copied(
        list,
        to,
        Structure {
            span: span.unwrap_or(source.span),
            rebuild: retargeted(source.rebuild.as_deref(), (to, span.unwrap_or(source.span))),
            range,
            copy,
            compacted: kept,
            stamp,
            ..source
        },
        read,
    );
}

/// Whether a copy may build its source from the job the title asked: the
/// address not quarantined, and with the frame's share counted in time
/// the build estimated within what the card may run at once.
fn buildable(job: &Job) -> bool {
    let costly = budget::costed() && budget::weighed(job, false).0 > budget::MOST_NANOS;
    !(costly || timing::quarantined(job.destination))
}

/// `rebuild`, a bottom level's at its own address, as it builds a copy of
/// it at title address `to` spanning `span` bytes; none for none.
fn retargeted(rebuild: Option<&Rebuild>, (to, span): (u64, u64)) -> Option<Arc<Rebuild>> {
    rebuild.map(|(job, rehydrate)| {
        Arc::new((
            Job {
                destination: to,
                span,
                ..job.clone()
            },
            *rehydrate,
        ))
    })
}

/// Counts `why` a structure at title address `destination` was not
/// built, noted for the sort of instances naming none (`nameless`), and
/// takes what stood there out of the book as `list` finds it: the title's
/// memory there no longer holds it.
fn refuse(list: &mut HostList, destination: u64, why: Refusal) {
    if let Some(place) = REFUSALS.iter().position(|refusal| *refusal == why) {
        REFUSED[place].fetch_add(1, Ordering::Relaxed);
    }
    nameless::refused(destination);
    book::remove(list, destination);
}

/// The title addresses in `book` other than `at` whose bytes, as `span_of`
/// tells them, meet the `span` bytes from `at`, those in the book lying
/// apart: the last before `at` when it reaches it, and those starting
/// inside it.
pub fn overlapping<T>(
    book: &BTreeMap<u64, T>,
    span_of: impl Fn(&T) -> u64,
    (at, span): (u64, u64),
) -> Vec<u64> {
    let end = at.saturating_add(span.max(1));
    let before = book
        .range(..at)
        .next_back()
        .filter(|&(&other, value)| other.saturating_add(span_of(value).max(1)) > at)
        .map(|(&other, _)| other);
    let inside = book
        .range(at.saturating_add(1)..end)
        .map(|(&other, _)| other);
    before.into_iter().chain(inside).collect()
}

/// The report's lines past the structures' own, of `counts` as
/// [`COUNTS`] holds them: the levels recorded, each with its waits,
/// whether structure work goes at its call, the bottom levels waiting and
/// held, those given first as top levels named them unbuilt and as they
/// waited long, those held as their memory would pass its bound, the
/// frames whose waiting builds stayed for it, those
/// that went past it as their inputs could not be kept and the waiting
/// ones given past the card's target as top levels named them or as they
/// waited long, the moving things' bottom levels given at their call where
/// they would have waited, and those dropped as memory given back or
/// released after their call holds their address (`budget`), the snapshots
/// of held builds' inputs taken, the builds that went past the frame's
/// share for want of room in the ring, the held builds dropped as their
/// call's list was never sent and the ring's free bytes (`frozen`), with
/// the top levels built whole, updated, built over one alike and built for
/// updates and their instances, and of those the instances naming none
/// the card gave the stand-in (`instances`); and what the builds were
/// given, the geometries passing their count, those widened and the
/// copies made.
fn speak_levels_and_given(counts: &[u64; 26]) {
    let (waiting, held, [given_wanted, given_aged]) = budget::figures();
    let [held_for_memory, memory_stops, over_bound, named_past_target] = budget::memory_figures();
    let ([snapshots, went_past, dropped_unsent], ring_free) = frozen::figures();
    if counts[LEVELS] > 0 {
        tracing::info!(
            target: "d3d12",
            levels = counts[LEVELS],
            at_call = at_call(),
            waiting,
            held,
            given_wanted,
            given_aged,
            held_for_memory,
            memory_stops,
            over_bound,
            named_past_target,
            moving_at_call = budget::moving(),
            dropped_given_back = budget::gone(),
            snapshots,
            went_past,
            dropped_unsent,
            ring_free_mib = ring_free >> 20,
            tops_built = counts[TOP_BUILDS],
            tops_updated = counts[TOP_UPDATES],
            tops_alike = counts[TOP_ALIKE],
            tops_for_updates = counts[TOP_UPDATABLE],
            top_instances = counts[TOP_INSTANCES],
            instances_stood_in = instances::stood_in(),
            "host structures' levels recorded since the start, each with its waits, whether every build and update goes at its call (RAVANA_RT_AT_CALL), the bottom levels waiting for a later frame's budget now and held for one since the start, those given first as top levels named them unbuilt and as they waited 30 frames, those held as their memory would pass its bound, the frames whose waiting builds stayed for it, those that went past it as their inputs could not be kept and the waiting ones given past the card's target as top levels named them or as they waited long, the moving things' bottom levels given at their call where they would have waited, those dropped as memory given back or released after their call holds their address, the snapshots of held builds' inputs taken, the builds that went past the frame's share for want of room to keep their inputs and the held builds dropped as their call's list was never sent, the ring's free MiB, and the top levels: built whole, updated, built whole over one alike, built whole for updates, and their instances, of which those naming none given the stand-in (RAVANA_RT_STAND_IN)"
        );
    }
    let given = GIVEN.each_ref().map(|count| count.load(Ordering::Relaxed));
    if given.iter().any(|&count| count > 0) {
        tracing::info!(
            target: "d3d12",
            past = given[PAST],
            widened = given[WIDENED],
            indices_copied = given[COPIED_INDICES],
            floats_copied = given[COPIED_FLOATS],
            "what host builds were given since the start: geometries whose indices name a vertex past their count as the processor read them, those built with the vertices to the furthest, indices copied with triangles past the count made empty, and float positions copied with those not finite or past 1e6 made NaN or kept"
        );
    }
}

/// Tells, of `counts` as [`COUNTS`] holds them, the structures ended since
/// the start as the streamed memory they lay in was released
/// ([`released`]); the bottom levels let go as no top level named them, the
/// MiB they took, those built again as named and those let go now
/// (`evict`); those built or copied in the title's arena spanning the
/// range it handed out and of them those whose range was smaller than the
/// size told for their shape ([`spanned`]), and the MiB the pool of
/// triangle copies gave back (`positions`).
fn speak_ends_and_spans(counts: &[u64; 26]) {
    let ([let_go, let_go_bytes, built_again], remembered) = evict::figures();
    tracing::info!(
        target: "d3d12",
        ended_with_streamed = counts[ENDED_WITH_STREAMED],
        unnamed_let_go = let_go,
        unnamed_let_go_mib = let_go_bytes >> 20,
        unnamed_built_again = built_again,
        unnamed_away = remembered,
        arena_spans = ARENA_SPANNED[0].load(Ordering::Relaxed),
        arena_spans_smaller = ARENA_SPANNED[1].load(Ordering::Relaxed),
        copies_trimmed_mib = positions::trimmed() >> 20,
        "host structures since the start: those ended with the streamed memory they lay in; the bottom levels let go as no top level named them while host structures pressed on the card, the MiB they took, those built again as named and those let go now; those spanning the range the game's arena handed out and of them those whose range was smaller than the size told for their shape; and the MiB the pool of triangle copies gave back"
    );
}

/// Tells the unreadable inputs by where they were met, then, where host
/// structures took card memory since the last line, the most they took,
/// with the bottom levels held as their memory would pass its bound and
/// those that went past it since the start (`budget`).
fn speak_peak() {
    speak_unreadable();
    let peak = PEAK.swap(0, Ordering::Relaxed);
    if peak == 0 {
        return;
    }
    let [held_for_memory, _, over_bound, _] = budget::memory_figures();
    tracing::info!(
        target: "d3d12",
        peak_mib = peak >> 20,
        held_for_memory,
        over_bound,
        "host structures this second: the most card memory they took, and since the start the bottom levels held as their memory would pass its bound and those that went past it as their inputs could not be kept"
    );
}

/// Tells each second the most card memory host structures took
/// ([`speak_peak`]); and, on the meter's longer lines, the builds,
/// updates, rehydrates and copies recorded since the start, the instances
/// naming no host structure the card counted and those of them whose own
/// mask was 0 already, those it found naming one it had not
/// built yet in its order and those whose transform it found not finite
/// or past 1e10, the bottom levels left out of top levels'
/// tables for want of room, the top levels whose instances the
/// processor read, the calls on no list of Ravana's, the geometries whose
/// indices or positions were unpacked, the structures ended as the title
/// gave their memory back and the bottom levels given back alone at
/// the address of a block holding more ([`first_range`]), the give-backs that
/// waited for calls before them, those that ended a structure the book did
/// not hold at their call, those that went past a call left open, and the
/// bottom levels dropped as put after a newer one (`order`), the bottom
/// levels the cache restored, serialized, wrote and read, the milliseconds
/// it spent reading keys, those it refused by why and its bytes on disk
/// and in memory (`cache`), the
/// compactions with the bytes they took the ranges from and to and those
/// made as clones for want of a compacted
/// size, the compactions of Ravana's own with their bytes, those not
/// built by why, the sources copies built again as the budget gave them
/// on another list not sent yet and those built from the job the title
/// asked (`asked`), with the cost budget the ratio in
/// thousandths the card's measured time taught, the chunks it measured
/// past 100 ms, the
/// addresses quarantined and the first strikes towards that, the chunks
/// past 250 ms and the longest chunk
/// (`timing`), those in the book, the binds of a host top level and of
/// the empty one, those of either made while a top level put at their
/// address waited on a list not sent yet and of those the binds of another
/// range than one such lay in (`top`), the buffers they
/// lie in, the pool of their triangle copies, the scratch made and kept and
/// the title's blocks of structure memory; then where they end and lie
/// ([`speak_ends_and_spans`]);
/// then the levels recorded with the top levels' counts and what the
/// builds were given ([`speak_levels_and_given`]); then the binds of the
/// empty top level by why ([`top::speak_empty`]); then the card's sample
/// of the addresses instances naming none named, sorted by why, and the
/// bottom levels taken out as others were put over their bytes
/// ([`speak_evictions`]).
fn speak(_frames: u64, long: bool) {
    speak_peak();
    if !long {
        return;
    }
    let counts = COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed));
    let refused = REFUSED
        .each_ref()
        .map(|count| count.load(Ordering::Relaxed));
    let (nameless, _) = instances::missed();
    let (learnt_thousandths, slow_chunks, quarantined, stuck_chunks) = timing::figures();
    let (standing, blocks_bytes) = standing();
    let (scratch, scratch_kept) = (slabs::scratch_made(), slabs::scratch_kept());
    let (buffers, bytes) = slabs::figures();
    let (pool, copied) = positions::figures();
    let [bound_built, bound_empty, bound_behind, bound_stale] = binds();
    let [waited, late, forced, dropped] = order::figures();
    let ([restored, serialized, written, read, keying], refusals, on_disk, in_memory) =
        cache::figures();
    tracing::info!(
        target: "d3d12",
        builds = counts[BUILDS],
        updates = counts[UPDATES],
        rehydrates = counts[REHYDRATES],
        copies = counts[COPIES],
        instances_nameless = nameless,
        instances_nameless_masked = instances::masked(),
        named_before_built = instances::unbuilt(),
        transforms_unbounded = instances::unbounded(),
        tables_left_out = instances::left_out(),
        tops_read_here = counts[READ_HERE],
        no_list = counts[NO_LIST],
        unpacked_indices = counts[UNPACKED_INDICES],
        unpacked_positions = counts[UNPACKED_POSITIONS],
        given_back = counts[GIVEN_BACK],
        first_ranges = counts[FIRST_RANGES_ALONE],
        given_back_waited = waited,
        given_back_late = late,
        given_back_forced = forced,
        puts_dropped = dropped,
        cache_restored = restored,
        cache_serialized = serialized,
        cache_written = written,
        cache_read = read,
        cache_key_ms = keying,
        cache_refused_driver = refusals[0],
        cache_refused_damaged = refusals[1],
        cache_refused_unreadable = refusals[2],
        cache_refused_widened = refusals[3],
        cache_refused_large = refusals[4],
        cache_refused_room = refusals[5],
        cache_disk_mib = on_disk >> 20,
        cache_memory_mib = in_memory >> 20,
        compacted = counts[COMPACTED],
        compacted_from_mib = counts[COMPACTED_FROM] >> 20,
        compacted_to_mib = counts[COMPACTED_TO] >> 20,
        uncompacted = counts[UNCOMPACTED],
        compacted_sizes_full = posted::full(),
        own_compacted = counts[OWN_COMPACTED],
        own_compacted_from_mib = counts[OWN_FROM] >> 20,
        own_compacted_to_mib = counts[OWN_TO] >> 20,
        refused_boxes = refused[0],
        refused_empty = refused[1],
        refused_unreadable = refused[2],
        refused_packed_indices = refused[3],
        refused_quantised = refused[4],
        refused_format = refused[5],
        refused_no_copy = refused[6],
        refused_alignment = refused[7],
        refused_no_source = refused[8],
        sources_built_again = counts[SOURCES_AGAIN_BUILT],
        sources_built_asked = counts[SOURCES_ASKED_BUILT],
        refused_no_room = refused[9],
        refused_no_memory = refused[10],
        refused_costly = refused[11],
        refused_quarantined = refused[12],
        learnt_thousandths,
        slow_chunks,
        quarantined,
        first_strikes = timing::strikes(),
        stuck_chunks,
        longest_chunk_ms = timing::longest() / 1_000_000,
        standing,
        bound_built,
        bound_empty,
        bound_behind,
        bound_stale,
        buffers,
        buffers_mib = bytes >> 20,
        copies_mib = copied >> 20,
        copies_pool_mib = pool >> 20,
        scratch_mib = scratch >> 20,
        scratch_kept_mib = scratch_kept >> 20,
        title_blocks_mib = blocks_bytes >> 20,
        "ray-tracing structures built on the host since the start"
    );
    speak_ends_and_spans(&counts);
    speak_levels_and_given(&counts);
    top::speak_empty();
    speak_whys();
    speak_evictions();
}

/// The structures standing in the book and the bytes of the title's
/// blocks they read, the card's sample of nameless addresses sorted
/// against both first.
fn standing() -> (usize, u64) {
    let book = BOOK.lock().unwrap_or_else(PoisonError::into_inner);
    let blocks = BLOCKS.lock().unwrap_or_else(PoisonError::into_inner);
    nameless::sort_sampled(&book, &blocks);
    (book.len(), blocks.values().sum::<u64>())
}

/// Tells, once any was sorted, the card's sample of the addresses
/// instances naming none named, sorted by why since the start, with the
/// last address of each reason (`nameless`).
fn speak_whys() {
    let (whys, last) = nameless::figures();
    if whys.iter().any(|&count| count > 0) {
        tracing::info!(
            target: "d3d12",
            zero = whys[0],
            top = whys[1],
            late = whys[2],
            inside = whys[3],
            ended = whys[4],
            evicted = whys[5],
            refused = whys[6],
            unbuilt = whys[7],
            unput = whys[8],
            other = whys[9],
            last_top = format_args!("{:#x}", last[1]),
            last_late = format_args!("{:#x}", last[2]),
            last_inside = format_args!("{:#x}", last[3]),
            last_ended = format_args!("{:#x}", last[4]),
            last_evicted = format_args!("{:#x}", last[5]),
            last_refused = format_args!("{:#x}", last[6]),
            last_unbuilt = format_args!("{:#x}", last[7]),
            last_unput = format_args!("{:#x}", last[8]),
            last_other = format_args!("{:#x}", last[9]),
            "instances naming no host structure in the card's sample since the start, by why: an address of 0, a top level's, a bottom level's built since, inside a structure past its start, of a structure ended lately, of a bottom level taken out as another was put over part of its bytes, refused there, in a block of structure memory with nothing built there, where no bottom level was put since the start, or none of these"
        );
    }
}

/// Tells, once any happened, the bottom levels taken out since the start
/// as another structure was put over part of their bytes, by the level of
/// the one put over, and the last: the address and span of the one taken
/// out and of the one put over.
fn speak_evictions() {
    let ([by_bottoms, by_tops], last) = nameless::evictions();
    let Some(last) = last else {
        return;
    };
    let (evicted, evicted_span) = last.evicted;
    let (by, by_span, top) = last.by;
    tracing::info!(
        target: "d3d12",
        by_bottoms,
        by_tops,
        last_evicted = format_args!("{evicted:#x}"),
        last_evicted_span = evicted_span,
        last_by = format_args!("{by:#x}"),
        last_by_span = by_span,
        last_by_top = top,
        "bottom levels taken out of the book since the start as another structure was put over part of their bytes, by the level put over, and the last one with its span and the one put over with its span"
    );
}
