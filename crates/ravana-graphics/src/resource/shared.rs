//! The title's alias pool shared on the card, `RAVANA_SHARED_POOL`: the
//! copies of the pool's textures the card writes, its targets, depth
//! targets and unordered textures, and of its buffers lie in heaps of their
//! own, where two overlap only if the title has them share physical memory.
//! The pool is a reservation whose addresses show far fewer pages: the
//! title gives objects whose passes do not overlap the same pages, so a
//! copy with memory of its own for each object holds what the addresses
//! come to, not what the pages do.
//!
//! Two copies overlap only where their objects share a byte of the title's
//! physical memory, and no further than they share it, so the title uses
//! one only once it has given the other up: it takes a texture into use
//! with a barrier from no layout, and gives up every object sharing memory
//! with it. A texture's copy here is therefore moved by the title's
//! barriers alone, at either barrier level, its taking into use given the
//! discard that sets up its compression (`crate::list::barrier::laid`), and
//! Ravana's own work never touches a copy given up.
//!
//! **Members** are the title's objects made at addresses of the pool
//! ([`member`]), textures the card writes and buffers, whose copies
//! `crate::memory::owned` places here (`BUFFER_MEMBERS`), until they go
//! ([`gone`]).
//!
//! **A layout** of a reservation is made at the first place asked in it
//! ([`texture`], [`placed_buffer`]): each member's size and alignment on the
//! host, the section bytes the view book shows under it, which members
//! share a byte and how many, and the members placed largest first, each at
//! the lowest offset where every member placed that it would overlap shares
//! with it. A host whose heaps hold every kind gets one heap, any other a
//! heap each for targets and depth, other textures and buffers. A member
//! made after its layout, of another shape than laid out, or whose memory
//! the view book shows elsewhere since, gets memory of its own as before,
//! counted.
//!
//! **How far** two members overlap is held to the bytes the title has them
//! share, `RAVANA_POOL_OVERLAP_LIMIT`: their common bytes, each member's
//! share of them scaled to its size on the host, the smaller of the two.
//! Members sharing a page of the title's memory mostly share only part of
//! their bytes, and the title reads what it wrote in the rest of a member
//! again after taking another into use from no layout; a copy over more of
//! another's memory than the title's members share wrote over bytes the
//! title still reads. The water's float storage and the packed float target
//! over part of it are kept apart unless the title has them share all their
//! bytes: even an overlap the size of the title's left a fringe of the wrong
//! colour along the shore. With `RAVANA_POOL_PACKED_APART` every packed
//! float texture, the scene colour of the frame before that the water
//! samples among them, shares no memory with any other member, where the
//! card has room for what that costs: a member's bytes the title shares
//! hold padding on the console as often as texels, and the card's copy,
//! laid out otherwise, holds texels there.
//!
//! **Kept out** (`keepers`) are the members three rules give memory of
//! their own outside the heaps, so no other copy lies over them and their
//! copies are kept as any other texture's are: textures the title writes
//! through unordered views with partners, as the pool is laid out, which
//! the layout then packs without; and, as its copy is made, a member the
//! title first reads, or first writes through unordered views beside a
//! member sharing only part of its memory, its place left unused.
//!
//! A copy placed here holds its heap as private data ([`hold`]), so a
//! layout whose reservation the title gave up is dropped, its heaps going
//! with the last copy in them.
//!
//! On for a card with less than 10 GiB of memory of its own unless
//! `RAVANA_SHARED_POOL=0`, and with 1 on every card; off with Ravana's
//! second queue, whose order between queues knows only the copies its lists
//! name, and where copies cannot be laid out. A line tells each layout made,
//! with the heaps the members would take overlapping as far as they share
//! anything and the pairs that would then overlap past their common bytes,
//! and, each second a count moved, the places given since the start and
//! those refused by why.

pub(crate) mod keepers;

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock, Weak};

use ravana_core::switches::{Flag, Number, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE_D3D12_OPTIONS, D3D12_FEATURE_DATA_D3D12_OPTIONS, D3D12_HEAP_DESC,
    D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS, D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
    D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_FLAGS,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_HEAP_TIER_2, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12Heap, ID3D12Pageable,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::{GUID, Interface};

use self::keepers::{Facts, Keeper, Rules, Touch};
use super::copies::{self, DEPTH_STENCIL, PcTexture, RENDER_TARGET, UNORDERED};
use super::formats::{BUFFER, ResourceDescription, TEXTURE_2D, footprint};
use crate::host::Host;
use crate::list::barrier::layouts::UNDEFINED;
use crate::memory::census::{self, Class};
use crate::memory::factory::{self, Buffer};
use crate::residency;

/// Whether the alias pool's copies share memory: `RAVANA_SHARED_POOL`, 0
/// for never, 1 on every card, else on a card with less memory of its own
/// than [`SMALL_CARD`].
static SHARED_POOL: Number = Number::new("RAVANA_SHARED_POOL");

/// Whether two members overlap only as far as the title has them share:
/// `RAVANA_POOL_OVERLAP_LIMIT`, on unless 0.
static OVERLAP_LIMIT: Flag = Flag::new("RAVANA_POOL_OVERLAP_LIMIT", Rule::OnUnlessZero);

/// Whether a packed float member shares no memory with any other while the
/// card has room for it: `RAVANA_POOL_PACKED_APART`, on unless 0.
static PACKED_APART: Flag = Flag::new("RAVANA_POOL_PACKED_APART", Rule::OnUnlessZero);

/// The memory of its own under which a card shares the pool unasked.
const SMALL_CARD: u64 = 10 << 30;

/// The title's format of four 32-bit floats, the water's storage.
const FLOATS_32: u32 = 2;

/// The title's packed float format of 11, 11 and 10 bits, the target over
/// part of the water's storage.
const PACKED_FLOAT: u32 = 26;

/// The members a layout tells by their shapes among those that overlap
/// past their common bytes without the limit.
const TOLD: usize = 8;

/// The page the view book counts in, which members are laid out on.
const PAGE: u64 = 64 << 10;

/// Section bytes the view book shows: the section, and the offsets in it
/// of the first byte and of the byte past the last.
type Run = (u64, u64, u64);

/// A member's section bytes on one page: the member, and the offsets in
/// the section of the first byte and of the byte past the last.
type Held = (usize, u64, u64);

/// The heaps of a host whose heaps hold one kind each: targets and depth,
/// other textures, buffers.
const KINDS: usize = 3;

/// The flags of the heap of each of [`KINDS`].
const KIND_FLAGS: [D3D12_HEAP_FLAGS; KINDS] = [
    D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES,
    D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
    D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
];

/// The private data under which a copy placed in a heap here holds it.
const HEAP_KEY: GUID = GUID::from_u128(0x5f0c_3a7e_9d24_4b61_a8f3_2e17_c64b_90d5);

/// The flags of a texture the card writes: a target, a depth target or an
/// unordered texture.
const WRITTEN: u32 = RENDER_TARGET | DEPTH_STENCIL | UNORDERED;

/// Whether the pool's buffers are members, laid out beside its textures:
/// they are, as their copies are placed through [`placed_buffer`]
/// (`crate::memory::owned`); a buffer laid out but placed elsewhere would
/// leave its room in the heaps unused.
const BUFFER_MEMBERS: bool = true;

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread shares the pool whatever the switch
    /// and the card say.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };

    /// Whether a test on this thread lays members out overlapping as far
    /// as they share anything, whatever `RAVANA_POOL_OVERLAP_LIMIT` says.
    pub(crate) static UNLIMITED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };

    /// A test's word on keeping packed float members apart, for its own
    /// thread alone; none as `RAVANA_POOL_PACKED_APART` says.
    pub(crate) static APART_TESTED: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Whether packed float members share no memory with others:
/// `RAVANA_POOL_PACKED_APART`, a test's word first.
fn packed_apart() -> bool {
    #[cfg(test)]
    if let Some(apart) = APART_TESTED.get() {
        return apart;
    }
    PACKED_APART.on()
}

/// A title object of the pool.
#[derive(Debug, Clone, Copy)]
struct Member {
    /// The object.
    object: usize,
    /// The byte past its title memory.
    end: u64,
    /// A texture's description; none for a buffer.
    texture: Option<ResourceDescription>,
}

/// A reservation of the pool: its range, and its turn among the
/// reservations noted, which one made again over the range does not share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Reservation {
    /// Its first byte.
    start: usize,
    /// The byte past its end.
    end: usize,
    /// Its turn.
    turn: u64,
}

impl Reservation {
    /// Whether the title holds it still.
    fn live(&self) -> bool {
        ravana_watch::reservations::holder(self.start, self.end - self.start).is_some_and(
            |holder| (holder.start, holder.end, holder.turn) == (self.start, self.end, self.turn),
        )
    }
}

/// Where a member's copy lies in its layout.
#[derive(Debug)]
struct Place {
    /// Its heap among the layout's.
    heap: usize,
    /// Its offset there.
    offset: u64,
    /// The host shape laid out.
    shape: D3D12_RESOURCE_DESC,
    /// The byte past its member's title memory.
    end: u64,
    /// The digest of the section bytes under its member at the layout.
    digest: u64,
    /// The members whose places overlap it, by address.
    over: Vec<u64>,
    /// Its bytes on the host.
    size: u64,
    /// What the layout knows of its member's partners among the members
    /// laid out.
    facts: Facts,
}

/// A reservation's layout: its heaps, its members' places by address and
/// the members kept out of the heaps.
#[derive(Debug)]
struct Layout {
    /// The reservation.
    reservation: Reservation,
    /// Its heaps.
    heaps: Vec<ID3D12Heap>,
    /// The places, by their members' addresses.
    places: HashMap<u64, Place>,
    /// The copies placed, by their members' addresses.
    copies: HashMap<u64, Weak<PcTexture>>,
    /// The members kept out of the heaps, by address: the rule keeping each
    /// and its bytes on the host.
    kept: HashMap<u64, (Keeper, u64)>,
}

/// The members, the layouts and the reservations no heap was made for.
#[derive(Debug)]
struct State {
    /// The members by address.
    members: BTreeMap<u64, Member>,
    /// The layouts made.
    layouts: Vec<Layout>,
    /// Reservations the host refused a heap for, not tried again.
    refused: Vec<Reservation>,
}

/// The one state.
static STATE: Mutex<State> = Mutex::new(State {
    members: BTreeMap::new(),
    layouts: Vec::new(),
    refused: Vec::new(),
});

/// The state, held.
fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether any member was noted.
static ANY: AtomicBool = AtomicBool::new(false);

/// The objects of the members that are textures, as the title's barriers
/// ask: each until it goes, whatever object is made at its address later.
static TEXTURES: RwLock<BTreeSet<usize>> = RwLock::new(BTreeSet::new());

/// What [`COUNTS`] counts since the start, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Layouts made.
    LaidOut = 0,
    /// Textures' copies placed.
    Textures = 1,
    /// Buffers' copies placed.
    Buffers = 2,
    /// Places asked at a pool address its layout has none for: made after
    /// it, or given no size or memory.
    Late = 3,
    /// Places asked of another shape than laid out.
    Unlike = 4,
    /// Places asked whose memory the view book shows elsewhere since.
    Moved = 5,
    /// Places the card refused, the copy made with memory of its own.
    Refused = 6,
    /// Reservations no heap was made for.
    NoHeap = 7,
    /// Barriers of the title's taking a copy into use from no layout with
    /// its own discard.
    DiscardsGiven = 8,
    /// Those the discard was added to.
    DiscardsAdded = 9,
    /// Discards of the title's passed as barriers.
    TitleDiscards = 10,
    /// Alias fills that left a writer given up alone.
    AliasFills = 11,
    /// Read-backs that left a copy given up alone.
    ReadBacks = 12,
    /// Captures that left a copy given up alone.
    Captures = 13,
    /// Work of Ravana's at a call of the title's that found its copy given
    /// up.
    UsedGivenUp = 14,
    /// Barriers of the title's from a layout on a copy given up.
    TouchedGivenUp = 15,
    /// Calls of the title's with a legacy aliasing barrier naming a member
    /// texture, which Ravana passes no part of.
    Aliasing = 16,
    /// Textures' copies made with memory of their own as histories, kept
    /// out as the pool was laid out.
    KeptHistories = 17,
    /// Those of members kept out as the title first read them.
    KeptReadFirst = 18,
    /// Those of members kept out as the title first wrote them through
    /// unordered views beside a partial partner.
    KeptUnorderedFirst = 19,
    /// Barriers of the title's taking a copy in the heaps into use from no
    /// layout, with no discard of its own, into a layout only reads use.
    TakenToRead = 20,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 21;

/// Where Ravana's own work, outside a call of the title's that uses the
/// copy, may find a copy given up, and leaves it alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// An alias copy's fill from the texture written at its address.
    AliasFill,
    /// A read-back, behind a submission, of a texture the processor reads.
    ReadBack,
    /// The frame capture of the targets a kept frame wrote.
    Capture,
}

impl Refusal {
    /// Where [`COUNTS`] counts it.
    const fn counted(self) -> Counted {
        match self {
            Self::AliasFill => Counted::AliasFills,
            Self::ReadBack => Counted::ReadBacks,
            Self::Capture => Counted::Captures,
        }
    }
}

/// What was counted since the start.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// The bytes on the host of the copies made with memory of their own as
/// the keeper rules keep their members out, since the start.
static KEPT_BYTES: AtomicU64 = AtomicU64::new(0);

/// [`COUNTS`] when the line last spoke.
static SPOKEN: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Of the layout made last: the members in its reservation, those laid
/// out, a copy of memory of its own for each, its heaps' bytes, and theirs
/// were its members to overlap as far as they share anything.
static LAST: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// Whether the line was given to the meter.
static SPEAKING: AtomicBool = AtomicBool::new(false);

/// Counts one of `what`, the line given to the meter at the first.
fn count(what: Counted) {
    COUNTS[what as usize].fetch_add(1, Ordering::Relaxed);
    if !SPEAKING.swap(true, Ordering::Relaxed) {
        crate::output::meter::add_speaker(speak);
    }
}

/// Whether the alias pool's copies share memory: as `RAVANA_SHARED_POOL`
/// asks or the card's memory has it, where copies may be laid out
/// (`crate::list::barrier::may_lay`) and Ravana's second queue is off; in
/// tests only where a test on the thread turned it on.
pub fn on() -> bool {
    if crate::list::beside::wanted() || !crate::list::barrier::may_lay() {
        return false;
    }
    if cfg!(test) {
        return tested();
    }
    match SHARED_POOL.get() {
        Some(0) => false,
        Some(1) => true,
        _ => small_card(),
    }
}

/// Whether members overlap only as far as the title has them share:
/// `RAVANA_POOL_OVERLAP_LIMIT`, unless a test on this thread asked for the
/// layout without it.
fn limited() -> bool {
    #[cfg(test)]
    if UNLIMITED.get() {
        return false;
    }
    OVERLAP_LIMIT.on()
}

/// Whether a test on this thread turned sharing on.
fn tested() -> bool {
    #[cfg(test)]
    {
        TESTED.get()
    }
    #[cfg(not(test))]
    {
        false
    }
}

/// Whether the host's card has less memory of its own than [`SMALL_CARD`],
/// asked once there is a host.
fn small_card() -> bool {
    static SMALL: OnceLock<bool> = OnceLock::new();
    if let Some(&small) = SMALL.get() {
        return small;
    }
    let Some(host) = crate::host::host() else {
        return false;
    };
    *SMALL.get_or_init(|| {
        host.adapter()
            .and_then(crate::video::own_memory)
            .is_some_and(|own| own < SMALL_CARD)
    })
}

/// Notes the title's object at `object`, made at `address` with
/// `description`: a member while all of its memory lies in the alias pool,
/// a texture the card writes over its footprint, or with
/// `BUFFER_MEMBERS` a buffer over its bytes; nothing with
/// `RAVANA_SHARED_POOL=0`.
pub fn member(object: usize, address: u64, description: &ResourceDescription) {
    if SHARED_POOL.get() == Some(0) {
        return;
    }
    let buffer = description.dimension == BUFFER;
    if (buffer && !BUFFER_MEMBERS) || (!buffer && description.flags & WRITTEN == 0) {
        return;
    }
    let bytes = if buffer {
        description.width
    } else {
        footprint(description).map_or(0, |(size, _)| size)
    };
    if bytes == 0 || !census::in_pool(address, bytes) {
        return;
    }
    let member = Member {
        object,
        end: address.saturating_add(bytes),
        texture: (!buffer).then_some(*description),
    };
    state().members.insert(address, member);
    if !buffer {
        TEXTURES
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(object);
    }
    ANY.store(true, Ordering::Release);
}

/// Whether the pool is shared and the title's object at `object` is a
/// member texture, whose copy the title's barriers move at either barrier
/// level, made at its first barrier where it has a place.
pub fn names_texture(object: usize) -> bool {
    ANY.load(Ordering::Acquire)
        && TEXTURES
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&object)
        && on()
}

/// The title's object at `object`, made at `address`, went: a member no
/// more, while a place laid out for it stays for another of its shape.
pub fn gone(object: usize, address: u64) {
    if !ANY.load(Ordering::Acquire) {
        return;
    }
    let mut state = state();
    if state
        .members
        .get(&address)
        .is_some_and(|member| member.object == object)
    {
        state.members.remove(&address);
    }
    drop(state);
    TEXTURES
        .write()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&object);
}

/// Where the copy of the title texture at `address`, of host `shape`, lies
/// while the pool is shared: the heap and offset of its member's place in
/// its reservation's layout, the layout made now at the first place asked
/// there. None for an address outside the pool or a layout the host
/// refused a heap for, and, counted, for one with no place laid out, of
/// another shape than laid out, whose memory moved since, or that a keeper
/// rule keeps out, as the pool was laid out or as the title first uses it
/// now (`keepers::touching`); the copy is then made with memory of its
/// own.
pub fn texture(
    host: &Host,
    address: u64,
    shape: &D3D12_RESOURCE_DESC,
) -> Option<(ID3D12Heap, u64)> {
    let found = place(host, address, shape, Some(keepers::touch_now()));
    if found.is_some() {
        count(Counted::Textures);
    }
    found
}

/// The card's buffer for the title buffer over `[start, start + length)`
/// while the pool is shared: placed at its member's place, as [`texture`]
/// finds it, holding its heap and named; none where it finds none or the
/// card refuses the buffer, counted, its caller then making the buffer as
/// before.
pub fn placed_buffer(host: &Host, start: u64, length: u64) -> Option<Buffer> {
    let size = length.max(1).next_multiple_of(PAGE);
    let (heap, offset) = place(host, start, &buffer_shape(size), None)?;
    let Some(buffer) = factory::placed_in(host, &heap, offset, size)
        .filter(|buffer| hold(&buffer.resource, &heap))
    else {
        refused();
        return None;
    };
    crate::removal::name(&buffer.resource, || {
        format!("the alias pool's buffer at {start:#x}, {length} bytes, in its shared heap")
    });
    count(Counted::Buffers);
    Some(buffer)
}

/// A place the card refused: its caller made the copy with memory of its
/// own.
pub fn refused() {
    count(Counted::Refused);
}

/// Has `resource`, placed in `heap`, hold the heap until its last
/// reference goes: whether it took it.
pub fn hold(resource: &ID3D12Resource, heap: &ID3D12Heap) -> bool {
    unsafe { resource.SetPrivateDataInterface(&HEAP_KEY, heap) }.is_ok()
}

/// Whether `resource` lies in a heap of the pool's.
pub fn placed(resource: &ID3D12Resource) -> bool {
    let mut size = 0_u32;
    unsafe { resource.GetPrivateData(&HEAP_KEY, &raw mut size, None) }.is_ok()
}

/// Notes `copy`, placed in the pool's heaps for the member at `address`,
/// so the barriers taking another member into use find it.
pub fn note_copy(address: u64, copy: &Arc<PcTexture>) {
    let mut state = state();
    if let Some(layout) = state
        .layouts
        .iter_mut()
        .rev()
        .find(|layout| layout.places.contains_key(&address))
    {
        layout.copies.insert(address, Arc::downgrade(copy));
    }
}

/// The copies placed over memory of `copy`'s, a copy in the pool's heaps:
/// those of the members whose places overlap its own, which the title
/// gives up as it takes `copy`'s member into use.
pub fn overlapping(copy: &Arc<PcTexture>) -> Vec<Arc<PcTexture>> {
    let address = copy.title_address();
    let state = state();
    let Some(layout) = state.layouts.iter().rev().find(|layout| {
        layout
            .copies
            .get(&address)
            .is_some_and(|placed| std::ptr::eq(placed.as_ptr(), Arc::as_ptr(copy)))
    }) else {
        return Vec::new();
    };
    layout.places.get(&address).map_or_else(Vec::new, |place| {
        place
            .over
            .iter()
            .filter_map(|other| layout.copies.get(other))
            .filter_map(Weak::upgrade)
            .collect()
    })
}

/// Whether `copy`, as the lists submitted so far leave it, is a copy in the
/// pool's heaps given up, by the title or by another member taking its
/// memory, in any subresource, which Ravana's own work at `site` leaves
/// alone; counted when it is.
pub fn refuses(copy: &PcTexture, site: Refusal) -> bool {
    let given_up = copy.shared()
        && copy.laid().is_some_and(|kept| {
            kept.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .ranges()
                .iter()
                .any(|&(_, layout)| layout == UNDEFINED)
        });
    if given_up {
        refusal(site);
    }
    given_up
}

/// Ravana's own work at `site` left a copy given up alone.
pub fn refusal(site: Refusal) {
    count(site.counted());
}

/// A barrier of the title's took a copy in the pool's heaps into use from
/// no layout: with its own discard when `given`, else with one added.
pub fn taken_into_use(given: bool) {
    count(if given {
        Counted::DiscardsGiven
    } else {
        Counted::DiscardsAdded
    });
}

/// A discard of the title's on a copy in the pool's heaps, passed as a
/// barrier from no layout with the discard flag.
pub fn title_discard() {
    count(Counted::TitleDiscards);
}

/// A barrier of the title's took a copy in the pool's heaps into use from
/// no layout, with no discard of its own, into a layout only reads use: the
/// title reading what it held before, as a member the keeper rules missed.
pub fn taken_to_read() {
    count(Counted::TakenToRead);
}

/// A copy made with memory of its own, of `bytes` on the host, as `keeper`
/// keeps its member out of the heaps.
fn kept_out(keeper: Keeper, bytes: u64) {
    KEPT_BYTES.fetch_add(bytes, Ordering::Relaxed);
    count(match keeper {
        Keeper::History => Counted::KeptHistories,
        Keeper::ReadFirst => Counted::KeptReadFirst,
        Keeper::UnorderedFirst => Counted::KeptUnorderedFirst,
    });
}

/// Work of Ravana's at a call of the title's that uses a copy in the
/// pool's heaps found it given up: the title using memory it gave away, or
/// a layout guessed wrong.
pub fn used_given_up() {
    count(Counted::UsedGivenUp);
}

/// A barrier of the title's moved a copy in the pool's heaps given up from a
/// layout it states, as though the copy held its memory still.
pub fn touched_given_up() {
    count(Counted::TouchedGivenUp);
}

/// A call of the title's held a legacy aliasing barrier naming a member
/// texture: Ravana passes no part of it, so the title taking textures of
/// the pool into use by such barriers shows here.
pub fn aliased() {
    count(Counted::Aliasing);
}

/// The heap and offset of the place of the member at `address`, of host
/// `shape`, as [`texture`] says, a texture's first use by the title
/// `touch`, none for a buffer: none, counted, for a member kept out as the
/// pool was laid out or at an earlier making, and for one a keeper rule
/// keeps out at this first use where the card has room under its budget
/// for its copy, its place then left unused and the member kept out from
/// here on.
fn place(
    host: &Host,
    address: u64,
    shape: &D3D12_RESOURCE_DESC,
    touch: Option<Touch>,
) -> Option<(ID3D12Heap, u64)> {
    if !ANY.load(Ordering::Acquire) || !on() {
        return None;
    }
    let holder = ravana_watch::reservations::holder(usize::try_from(address).ok()?, 1)?;
    if census::class_of(Some((holder.flags, holder.protect))) != Class::Pool {
        return None;
    }
    let reservation = Reservation {
        start: holder.start,
        end: holder.end,
        turn: holder.turn,
    };
    let mut state = state();
    let index = match state
        .layouts
        .iter()
        .position(|layout| layout.reservation == reservation)
    {
        Some(index) => index,
        None => state.lay_out(host, reservation)?,
    };
    let layout = state.layouts.get_mut(index)?;
    if let Some(&(keeper, bytes)) = layout.kept.get(&address) {
        kept_out(keeper, bytes);
        return None;
    }
    let Some(place) = layout.places.get(&address) else {
        count(Counted::Late);
        return None;
    };
    if !same(&place.shape, shape) {
        count(Counted::Unlike);
        return None;
    }
    if shown(address, place.end).map(|(_, digest)| digest) != Some(place.digest) {
        count(Counted::Moved);
        return None;
    }
    let (facts, size) = (place.facts, place.size);
    let found = layout
        .heaps
        .get(place.heap)
        .map(|heap| (heap.clone(), place.offset));
    let keeper = touch
        .and_then(|touch| keepers::at_making(Rules::now(), touch, facts))
        .filter(|_| keepers::holds(card_room(host), size));
    if let Some(keeper) = keeper {
        layout.kept.insert(address, (keeper, size));
        kept_out(keeper, size);
        return None;
    }
    found
}

impl State {
    /// Makes the layout of `reservation` on `host` from the members in it,
    /// those of reservations the title gave up dropped first: its index;
    /// none where the host refused a heap, the reservation then left
    /// refused for good.
    fn lay_out(&mut self, host: &Host, reservation: Reservation) -> Option<usize> {
        self.layouts.retain(|layout| layout.reservation.live());
        self.refused.retain(Reservation::live);
        if self.refused.contains(&reservation) {
            return None;
        }
        let Some(layout) = laid_out(host, &self.members, reservation) else {
            count(Counted::NoHeap);
            self.refused.push(reservation);
            return None;
        };
        count(Counted::LaidOut);
        self.layouts.push(layout);
        Some(self.layouts.len() - 1)
    }
}

/// A member as a layout packs it: its bytes, alignment and heap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct One {
    /// Its bytes.
    size: u64,
    /// Its alignment, a power of two.
    alignment: u64,
    /// Its heap's kind, 0 where the host's heaps hold every kind.
    heap: usize,
}

/// A member as a layout takes it: its address and the byte past its title
/// memory, its host shape, how it packs, the section bytes under it a run
/// per page with their digest, and a texture's title description.
#[derive(Debug)]
struct Sized {
    /// Its address.
    address: u64,
    /// The byte past its title memory.
    end: u64,
    /// Its host shape.
    shape: D3D12_RESOURCE_DESC,
    /// How it packs.
    one: One,
    /// The section bytes under it.
    runs: Vec<Run>,
    /// Their digest.
    digest: u64,
    /// A texture's title description; none for a buffer.
    texture: Option<ResourceDescription>,
}

impl Sized {
    /// The bytes of the title's memory the view book shows under it.
    fn shown_bytes(&self) -> u64 {
        self.runs
            .iter()
            .map(|&(_, first, past)| past.saturating_sub(first))
            .sum()
    }
}

/// What a member is to the rule keeping the water's two textures apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Water {
    /// A 2D texture of four 32-bit floats written as an unordered view and
    /// never drawn to.
    Storage,
    /// A 2D packed float texture drawn to and written as an unordered view.
    Target,
    /// Any other member.
    Other,
}

impl Water {
    /// What the member of title description `texture` is, none a buffer.
    fn of(texture: Option<&ResourceDescription>) -> Self {
        let Some(texture) = texture.filter(|texture| texture.dimension == TEXTURE_2D) else {
            return Self::Other;
        };
        let drawn = texture.flags & RENDER_TARGET != 0;
        let unordered = texture.flags & UNORDERED != 0;
        match texture.format {
            FLOATS_32 if unordered && !drawn => Self::Storage,
            PACKED_FLOAT if unordered && drawn => Self::Target,
            _ => Self::Other,
        }
    }

    /// Whether `self` and `other` are the water's storage and its target.
    fn pair(self, other: Self) -> bool {
        matches!(
            (self, other),
            (Self::Storage, Self::Target) | (Self::Target, Self::Storage)
        )
    }
}

/// What a layout knows of each member to bound how far two overlap: the
/// bytes of its title memory, its size on the host, what it is to the
/// water's rule and whether it lies apart from every other.
#[derive(Debug, Clone, Copy)]
struct Bound {
    /// The bytes of its title memory.
    bytes: u64,
    /// Its size on the host.
    size: u64,
    /// What it is to the water's rule.
    water: Water,
    /// Whether it shares memory with no other member: a packed float
    /// texture, `RAVANA_POOL_PACKED_APART`.
    apart: bool,
}

/// Whether a member of title description `texture`, none a buffer, is a
/// packed float texture.
fn packed_float(texture: Option<&ResourceDescription>) -> bool {
    texture.is_some_and(|texture| texture.format == PACKED_FLOAT)
}

/// `common` of a member's `bytes` of title memory as bytes of its `size` on
/// the host.
fn scaled(common: u64, bytes: u64, size: u64) -> u64 {
    let share = u128::from(common.min(bytes)) * u128::from(size) / u128::from(bytes.max(1));
    u64::try_from(share).unwrap_or(u64::MAX)
}

/// How many bytes the places of members `a` and `b`, of `bounds`, may
/// overlap in a heap: none where they share none of the title's memory or
/// either lies apart, as far as they like where `limit` is off, none for
/// the water's storage and target unless they share all their bytes, else
/// their common bytes scaled to each one's host size, the smaller.
fn allowed(shares: &Shares, bounds: &[Bound], limit: bool, (a, b): (usize, usize)) -> u64 {
    if !shares.get(a, b) {
        return 0;
    }
    let (first, second) = (bounds.get(a), bounds.get(b));
    if first.is_some_and(|bound| bound.apart) || second.is_some_and(|bound| bound.apart) {
        return 0;
    }
    if !limit {
        return u64::MAX;
    }
    let (Some(first), Some(second)) = (first, second) else {
        return 0;
    };
    let common = shares.common(a, b);
    if first.water.pair(second.water) && (common < first.bytes || common < second.bytes) {
        return 0;
    }
    scaled(common, first.bytes, first.size).min(scaled(common, second.bytes, second.size))
}

/// The layout of `reservation` on `host` for the members in it, as the
/// module says, told; none where the host refused a heap.
fn laid_out(
    host: &Host,
    members: &BTreeMap<u64, Member>,
    reservation: Reservation,
) -> Option<Layout> {
    let start = u64::try_from(reservation.start).ok()?;
    let end = u64::try_from(reservation.end).ok()?;
    let one_heap = takes_every_kind(host);
    let in_it = members
        .range(start..end)
        .filter(|(_, member)| member.end <= end);
    let every: Vec<Sized> = in_it
        .clone()
        .filter_map(|(&address, member)| sized(host, address, member, one_heap))
        .collect();
    let kinds = if one_heap { 1 } else { KINDS };
    let Split {
        laid,
        out,
        arranged,
        histories,
    } = histories_out(Rules::now(), card_room(host), every, kinds);
    let Arranged {
        ones,
        facts,
        packed,
        apart: kept_apart,
    } = arranged;
    let Packed {
        offsets,
        tops,
        unlimited,
        past,
        pairs_past,
        water_apart,
    } = packed;
    let (heaps, of_kind) = heaps_for(
        host,
        reservation,
        (ones.as_slice(), tops.as_slice()),
        one_heap,
    )?;
    let mut places = HashMap::with_capacity(laid.len());
    let over = overlaps(&ones, &offsets);
    for (((one, &offset), over), &facts) in laid.iter().zip(&offsets).zip(over).zip(&facts) {
        let Some(heap) = of_kind.get(one.one.heap).copied().flatten() else {
            continue;
        };
        let place = Place {
            heap,
            offset,
            shape: one.shape,
            end: one.end,
            digest: one.digest,
            over: over.into_iter().map(|other| laid[other].address).collect(),
            size: one.one.size,
            facts,
        };
        places.insert(one.address, place);
    }
    let own: u64 = ones.iter().map(|one| one.size).sum::<u64>() + histories.bytes;
    let held: u64 = heaps
        .iter()
        .map(|heap| unsafe { heap.GetDesc() }.SizeInBytes)
        .sum();
    let figures = [
        u64::try_from(in_it.count()).unwrap_or(u64::MAX),
        u64::try_from(laid.len()).unwrap_or(u64::MAX),
        own,
        held,
        unlimited,
    ];
    for (last, figure) in LAST.iter().zip(figures) {
        last.store(figure, Ordering::Relaxed);
    }
    let largest: Vec<String> = past
        .iter()
        .take(TOLD)
        .filter_map(|&member| laid.get(member))
        .map(told_shape)
        .collect();
    tracing::info!(target: "d3d12", start = format_args!("{:#x}", reservation.start), mib = (reservation.end - reservation.start) >> 20, members = figures[0], laid = figures[1], own_mib = own >> 20, heaps_mib = held >> 20, heaps = heaps.len(), heaps_unlimited_mib = unlimited >> 20, pairs_past = pairs_past, members_past = past.len(), largest_past = largest.join(", "), water_apart = water_apart, packed_apart = kept_apart.members, packed_apart_mib = kept_apart.bytes >> 20, packed_apart_refused = kept_apart.refused, histories = histories.members, histories_mib = histories.bytes >> 20, histories_cost_mib = histories.cost >> 20, histories_refused = histories.refused, "the alias pool laid out on the card: its members, those laid out in its heaps, a copy of memory of its own each against its heaps, members overlapping only where the title shares their memory and no further than it does (RAVANA_SHARED_POOL, RAVANA_POOL_OVERLAP_LIMIT); were members to overlap as far as they share anything: the heaps, the pairs overlapping past their common bytes, the members in them and the largest by shape; the water's pairs kept apart; the packed float members sharing no memory, the bytes that took and whether the card had no room for them (RAVANA_POOL_PACKED_APART); and the textures written through unordered views with partners kept out of the heaps, their copies' bytes, what that cost over laying them out with the rest and whether the card had no room for them (RAVANA_POOL_HISTORIES)");
    Some(Layout {
        reservation,
        heaps,
        places,
        copies: HashMap::new(),
        kept: out
            .iter()
            .map(|one| (one.address, (Keeper::History, one.one.size)))
            .collect(),
    })
}

/// A layout's members packed in its heaps: how each packs, what each knows
/// of its partners among them, the packing, and what keeping the packed
/// float members apart came to.
#[derive(Debug)]
struct Arranged {
    /// How each packs.
    ones: Vec<One>,
    /// What each knows of its partners among them.
    facts: Vec<Facts>,
    /// The packing.
    packed: Packed,
    /// What keeping the packed float members apart came to.
    apart: Apart,
}

/// `members` arranged in `kinds` heaps, sharing as the section bytes under
/// them say, packed float members kept apart where the card's `room` holds
/// what that takes ([`apart_where_room`]).
fn arrange(members: &[Sized], room: Option<u64>, kinds: usize) -> Arranged {
    let runs: Vec<&[Run]> = members.iter().map(|one| one.runs.as_slice()).collect();
    let ones: Vec<One> = members.iter().map(|one| one.one).collect();
    let apart = packed_apart();
    let bounds: Vec<Bound> = members
        .iter()
        .map(|one| Bound {
            bytes: one.end.saturating_sub(one.address),
            size: one.one.size,
            water: Water::of(one.texture.as_ref()),
            apart: apart && packed_float(one.texture.as_ref()),
        })
        .collect();
    let shares = shares_of(&runs);
    let shown: Vec<u64> = members.iter().map(Sized::shown_bytes).collect();
    let facts = keepers::facts_of(&shares, &shown);
    let (packed, apart) = apart_where_room(room, &ones, (&shares, bounds), kinds);
    Arranged {
        ones,
        facts,
        packed,
        apart,
    }
}

/// What keeping histories out came to for a layout: the members kept out,
/// their copies' bytes on the host, what that cost over laying them out
/// with the rest, and whether the card had no room for their copies, the
/// members then laid out with the rest.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Out {
    /// The members kept out.
    members: usize,
    /// Their copies' bytes on the host.
    bytes: u64,
    /// Those bytes and the heaps' without them, less the heaps' with them.
    cost: u64,
    /// Whether the card had no room for their copies.
    refused: bool,
}

/// A layout's members split by the history rule: those laid out in its
/// heaps and their arrangement, those kept out, and what that came to.
#[derive(Debug)]
struct Split {
    /// The members laid out in the heaps.
    laid: Vec<Sized>,
    /// The members kept out.
    out: Vec<Sized>,
    /// The members laid out, arranged.
    arranged: Arranged,
    /// What keeping the histories out came to.
    histories: Out,
}

/// `members` split as `rules` keep histories out ([`keepers::history`]),
/// each member's partners counted among them all, and those left arranged
/// in `kinds` heaps: kept out where the card's `room` under its budget
/// holds their copies, the packed float members of the rest then kept
/// apart only in the room left; with too little room, no figures or no
/// history, all arranged together.
fn histories_out(rules: Rules, room: Option<u64>, members: Vec<Sized>, kinds: usize) -> Split {
    let runs: Vec<&[Run]> = members.iter().map(|one| one.runs.as_slice()).collect();
    let shown: Vec<u64> = members.iter().map(Sized::shown_bytes).collect();
    let facts = keepers::facts_of(&shares_of(&runs), &shown);
    let kept: Vec<bool> = members
        .iter()
        .zip(&facts)
        .map(|(one, &facts)| keepers::history(rules, one.texture.as_ref(), facts))
        .collect();
    let bytes: u64 = members
        .iter()
        .zip(&kept)
        .filter(|&(_, &kept)| kept)
        .map(|(one, _)| one.one.size)
        .sum();
    let count = kept.iter().filter(|&&kept| kept).count();
    let histories = Out {
        members: count,
        bytes,
        cost: 0,
        refused: count > 0 && !keepers::holds(room, bytes),
    };
    if histories.members == 0 || histories.refused {
        return Split {
            arranged: arrange(&members, room, kinds),
            laid: members,
            out: Vec::new(),
            histories,
        };
    }
    let together = arrange(&members, room, kinds);
    let mut laid = Vec::with_capacity(members.len() - histories.members);
    let mut out = Vec::with_capacity(histories.members);
    for (one, kept) in members.into_iter().zip(kept) {
        if kept {
            out.push(one);
        } else {
            laid.push(one);
        }
    }
    let arranged = arrange(&laid, room.map(|room| room.saturating_sub(bytes)), kinds);
    let cost = (heap_bytes(&arranged.ones, &arranged.packed.tops) + bytes)
        .saturating_sub(heap_bytes(&together.ones, &together.packed.tops));
    Split {
        laid,
        out,
        arranged,
        histories: Out { cost, ..histories },
    }
}

/// The member at `address` as a layout takes it on `host`, its heap one of
/// [`KINDS`] unless `one_heap`; none for a member no view shows memory
/// under, or a texture the host gives no size.
fn sized(host: &Host, address: u64, member: &Member, one_heap: bool) -> Option<Sized> {
    let (runs, digest) = shown(address, member.end)?;
    let (shape, size, alignment) = if let Some(description) = &member.texture {
        let (shape, _) = copies::texture_shape(host, description);
        let info = unsafe {
            host.device()
                .GetResourceAllocationInfo(0, std::slice::from_ref(&shape))
        };
        if info.SizeInBytes == u64::MAX || !info.Alignment.is_power_of_two() {
            return None;
        }
        (shape, info.SizeInBytes, info.Alignment.max(PAGE))
    } else {
        let size = member
            .end
            .saturating_sub(address)
            .max(1)
            .next_multiple_of(PAGE);
        (buffer_shape(size), size, PAGE)
    };
    let heap = if one_heap { 0 } else { kind_of(&shape) };
    Some(Sized {
        address,
        end: member.end,
        shape,
        one: One {
            size,
            alignment,
            heap,
        },
        runs,
        digest,
        texture: member.texture,
    })
}

/// The shape of `member` as a layout's line tells it: its width, height
/// and depth or layers, its host format and flags and its host size.
fn told_shape(member: &Sized) -> String {
    let shape = &member.shape;
    format!(
        "{}x{}x{} format {} flags {:#x} {} KiB",
        shape.Width,
        shape.Height,
        shape.DepthOrArraySize,
        shape.Format.0,
        shape.Flags.0,
        member.one.size >> 10
    )
}

/// The section bytes the view book shows under `[address, end)`, a run per
/// page, with their digest; none where it shows none.
fn shown(address: u64, end: u64) -> Option<(Vec<Run>, u64)> {
    let at = usize::try_from(address).ok()?;
    let len = usize::try_from(end.checked_sub(address)?).ok()?;
    let mut runs = Vec::new();
    ravana_watch::views::sections_shown(at, len, &mut runs);
    if runs.is_empty() {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    runs.hash(&mut hasher);
    Some((runs, hasher.finish()))
}

/// Which of a layout's members share a byte of the title's memory, a bit
/// for each pair, and how many bytes each pair shares.
#[derive(Debug)]
struct Shares {
    /// The words of a member's row.
    words: usize,
    /// The rows, one after another.
    bits: Vec<u64>,
    /// The bytes each pair shares, by the pair, the lower member first.
    common: HashMap<(usize, usize), u64>,
}

impl Shares {
    /// None shared among `count` members.
    fn new(count: usize) -> Self {
        let words = count.div_ceil(64);
        Self {
            words,
            bits: vec![0; words * count],
            common: HashMap::new(),
        }
    }

    /// Notes that members `a` and `b` share, their common bytes unknown.
    fn set(&mut self, a: usize, b: usize) {
        for (row, column) in [(a, b), (b, a)] {
            if let Some(word) = self.bits.get_mut(row * self.words + column / 64) {
                *word |= 1 << (column % 64);
            }
        }
    }

    /// Notes that members `a` and `b` share `bytes` more.
    fn add(&mut self, a: usize, b: usize, bytes: u64) {
        self.set(a, b);
        *self.common.entry((a.min(b), a.max(b))).or_default() += bytes;
    }

    /// Whether members `a` and `b` share.
    fn get(&self, a: usize, b: usize) -> bool {
        self.bits
            .get(a * self.words + b / 64)
            .is_some_and(|word| word & (1 << (b % 64)) != 0)
    }

    /// The bytes members `a` and `b` share.
    fn common(&self, a: usize, b: usize) -> u64 {
        self.common.get(&(a.min(b), a.max(b))).copied().unwrap_or(0)
    }
}

/// Which members share a byte and how many, `runs` holding each one's
/// section bytes as the view book gives them, each run within one page.
fn shares_of(runs: &[&[Run]]) -> Shares {
    let mut by_page: HashMap<(u64, u64), Vec<Held>> = HashMap::new();
    for (member, shown) in runs.iter().enumerate() {
        for &(section, first, past) in *shown {
            by_page
                .entry((section, first - first % PAGE))
                .or_default()
                .push((member, first, past));
        }
    }
    let mut shares = Shares::new(runs.len());
    for there in by_page.values().filter(|there| there.len() > 1) {
        for (at, &(member, from, to)) in there.iter().enumerate() {
            for &(other, other_from, other_to) in there.iter().skip(at + 1) {
                if member != other && from < other_to && other_from < to {
                    shares.add(member, other, to.min(other_to) - from.max(other_from));
                }
            }
        }
    }
    shares
}

/// The offsets of `ones` in their heaps, of `heaps` kinds, and the top of
/// each: largest first, the earlier of equals first, each at the lowest
/// offset on its alignment where it overlaps no member placed in its heap
/// by more bytes than `allowed` gives for the two, none for a member it
/// shares nothing with.
fn pack(ones: &[One], heaps: usize, allowed: impl Fn(usize, usize) -> u64) -> (Vec<u64>, Vec<u64>) {
    let mut order: Vec<usize> = (0..ones.len()).collect();
    order.sort_by_key(|&at| (Reverse(ones[at].size), at));
    let mut offsets = vec![0; ones.len()];
    let mut tops = vec![0; heaps];
    let mut placed: Vec<Vec<usize>> = vec![Vec::new(); heaps];
    let mut blocking: Vec<(u64, u64)> = Vec::new();
    for at in order {
        let one = ones[at];
        let Some(there) = placed.get_mut(one.heap) else {
            continue;
        };
        blocking.clear();
        blocking.extend(there.iter().filter_map(|&other| {
            let (from, size) = (offsets[other], ones[other].size);
            let allowance = allowed(at, other);
            (allowance < one.size.min(size)).then(|| {
                (
                    (from + allowance + 1).saturating_sub(one.size),
                    from + size - allowance,
                )
            })
        }));
        blocking.sort_unstable();
        let mut offset = 0;
        for &(first, free) in &blocking {
            if free <= offset {
                continue;
            }
            if first > offset {
                break;
            }
            offset = free.next_multiple_of(one.alignment);
        }
        offsets[at] = offset;
        there.push(at);
        if let Some(top) = tops.get_mut(one.heap) {
            *top = (*top).max(offset + one.size);
        }
    }
    (offsets, tops)
}

/// The members `ones` packed, and how they would have packed without the
/// limit.
#[derive(Debug)]
struct Packed {
    /// Each member's offset in its heap.
    offsets: Vec<u64>,
    /// The top of each heap.
    tops: Vec<u64>,
    /// The heaps' bytes were the members to overlap as far as they share
    /// anything.
    unlimited: u64,
    /// The members that would then overlap another past their common
    /// bytes, largest first.
    past: Vec<usize>,
    /// The pairs that would then overlap so.
    pairs_past: usize,
    /// The water's pairs sharing part of their bytes, kept apart.
    water_apart: usize,
}

/// `ones`, sharing as `shares` says and bounded by `bounds`, packed in
/// `heaps` kinds of heap, overlapping only as far as they share their
/// bytes where `limit`, else as far as they share any; with what the
/// packing without the limit would do.
fn packed(
    ones: &[One],
    (shares, bounds): (&Shares, &[Bound]),
    heaps: usize,
    limit: bool,
) -> Packed {
    let limited = |a: usize, b: usize| allowed(shares, bounds, true, (a, b));
    let unlimited = |a: usize, b: usize| allowed(shares, bounds, false, (a, b));
    let (old, old_tops) = pack(ones, heaps, unlimited);
    let (offsets, tops) = if limit {
        pack(ones, heaps, limited)
    } else {
        (old.clone(), old_tops.clone())
    };
    let mut past: BTreeSet<usize> = BTreeSet::new();
    let mut pairs_past = 0;
    for (a, others) in overlaps(ones, &old).into_iter().enumerate() {
        for b in others.into_iter().filter(|&b| b > a) {
            let meet = (old[a] + ones[a].size).min(old[b] + ones[b].size) - old[a].max(old[b]);
            if meet > limited(a, b) {
                pairs_past += 1;
                past.extend([a, b]);
            }
        }
    }
    let mut past: Vec<usize> = past.into_iter().collect();
    past.sort_by_key(|&member| (Reverse(ones[member].size), member));
    let water_apart = shares
        .common
        .keys()
        .filter(|&&(a, b)| {
            bounds
                .get(a)
                .zip(bounds.get(b))
                .is_some_and(|(first, second)| first.water.pair(second.water))
                && limited(a, b) == 0
        })
        .count();
    Packed {
        offsets,
        tops,
        unlimited: heap_bytes(ones, &old_tops),
        past,
        pairs_past,
        water_apart,
    }
}

/// What keeping members apart came to for a layout: how many were kept
/// apart, the bytes that took over packing them with the rest, and whether
/// the card had no room for those, the members then packed with the rest.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Apart {
    /// The members kept apart.
    members: usize,
    /// The bytes keeping them apart took.
    bytes: u64,
    /// Whether the card had no room for them.
    refused: bool,
}

/// `ones` packed as [`packed`] packs them, sharing as `shares` says, with
/// `bounds`, in `kinds` heaps: its members apart kept so where the card's
/// `room` holds the bytes that takes over packing them with the rest, else
/// packed with the rest; with what keeping them apart came to.
fn apart_where_room(
    room: Option<u64>,
    ones: &[One],
    (shares, mut bounds): (&Shares, Vec<Bound>),
    kinds: usize,
) -> (Packed, Apart) {
    let limit = limited();
    let report = packed(ones, (shares, &bounds), kinds, limit);
    let members = bounds.iter().filter(|bound| bound.apart).count();
    if members == 0 {
        return (report, Apart::default());
    }
    for bound in &mut bounds {
        bound.apart = false;
    }
    let together = packed(ones, (shares, &bounds), kinds, limit);
    let bytes = heap_bytes(ones, &report.tops).saturating_sub(heap_bytes(ones, &together.tops));
    let refused = room.is_none_or(|room| room <= bytes);
    let apart = Apart {
        members,
        bytes,
        refused,
    };
    if refused {
        (together, apart)
    } else {
        (report, apart)
    }
}

/// The bytes the card on `host` has under its budget now; none where
/// Windows gives no figures.
fn card_room(host: &Host) -> Option<u64> {
    let memory = host.adapter().and_then(crate::video::video_memory)?;
    Some(memory.budget.saturating_sub(memory.used))
}

/// The bytes the heaps of `ones` packed to `tops` take, each heap's top on
/// the largest alignment of its members, as [`heaps_for`] makes them.
fn heap_bytes(ones: &[One], tops: &[u64]) -> u64 {
    tops.iter()
        .enumerate()
        .map(|(kind, &top)| {
            let alignment = ones
                .iter()
                .filter(|one| one.heap == kind)
                .map(|one| one.alignment)
                .max()
                .unwrap_or(PAGE);
            top.next_multiple_of(alignment)
        })
        .sum()
}

/// For each of `ones` at `offsets`, the others in its heap whose ranges
/// overlap its own.
fn overlaps(ones: &[One], offsets: &[u64]) -> Vec<Vec<usize>> {
    let mut order: Vec<usize> = (0..ones.len()).collect();
    order.sort_by_key(|&at| (ones[at].heap, offsets[at]));
    let mut over = vec![Vec::new(); ones.len()];
    for (index, &first) in order.iter().enumerate() {
        let end = offsets[first] + ones[first].size;
        for &second in order.iter().skip(index + 1) {
            if ones[second].heap != ones[first].heap || offsets[second] >= end {
                break;
            }
            over[first].push(second);
            over[second].push(first);
        }
    }
    over
}

/// The heaps of a layout of `reservation` on `host` for `ones` reaching
/// `tops`, a heap a kind: one where the host's heaps hold every kind,
/// `one_heap`, else one of each kind a member takes; with each kind's heap
/// among them. None where the host refuses one.
fn heaps_for(
    host: &Host,
    reservation: Reservation,
    (ones, tops): (&[One], &[u64]),
    one_heap: bool,
) -> Option<(Vec<ID3D12Heap>, [Option<usize>; KINDS])> {
    let mut heaps = Vec::new();
    let mut of_kind = [None; KINDS];
    for (kind, &top) in tops.iter().enumerate().filter(|&(_, &top)| top > 0) {
        let alignment = ones
            .iter()
            .filter(|one| one.heap == kind)
            .map(|one| one.alignment)
            .max()
            .unwrap_or(PAGE);
        let flags = if one_heap {
            D3D12_HEAP_FLAG_NONE
        } else {
            KIND_FLAGS.get(kind).copied()?
        };
        let named = || {
            format!(
                "Ravana's heap {kind} of the alias pool at {:#x}, {} MiB",
                reservation.start,
                (reservation.end - reservation.start) >> 20
            )
        };
        let heap = made_heap(
            host,
            (top.next_multiple_of(alignment), alignment),
            flags,
            named,
        )?;
        if let Some(slot) = of_kind.get_mut(kind) {
            *slot = Some(heaps.len());
        }
        heaps.push(heap);
    }
    Some((heaps, of_kind))
}

/// A heap of `bytes` on `alignment` in the card's own memory on `host`,
/// with `flags`, given the high residency priority as targets and depth
/// lie in it, made resident with the card's mappings waited for, counted
/// in the card's room and the ledger and `named`; none, warned of, when the
/// host refuses it.
fn made_heap(
    host: &Host,
    (bytes, alignment): (u64, u64),
    flags: D3D12_HEAP_FLAGS,
    named: impl FnOnce() -> String,
) -> Option<ID3D12Heap> {
    let device = host.device();
    let description = D3D12_HEAP_DESC {
        SizeInBytes: bytes,
        Properties: D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        },
        Alignment: alignment,
        Flags: residency::heap_flags(flags),
    };
    let mut heap: Option<ID3D12Heap> = None;
    let created = unsafe { device.CreateHeap(&raw const description, &raw mut heap) };
    let heap = created.ok().and(heap);
    let ready = heap.as_ref().is_some_and(|heap| {
        heap.cast::<ID3D12Pageable>().is_ok_and(|pageable| {
            residency::prioritise(device, &pageable, residency::Priority::High);
            residency::make_resident(device, &pageable, residency::Maker::Heap).is_ok()
        }) && host.mapped().wait(device).is_ok()
    });
    let Some(heap) = heap.filter(|_| ready) else {
        crate::failure::if_lost(|| {
            format!(
                "making a heap of {} MiB for the alias pool's copies",
                bytes >> 20
            )
        });
        tracing::warn!(target: "d3d12", mib = bytes >> 20, "no heap for the alias pool's copies: each is made with memory of its own");
        return None;
    };
    crate::resource::room::count_card(bytes);
    crate::memory::ledger::hold(&heap, "the alias pool's shared heap", true, bytes);
    crate::removal::name(&heap, named);
    Some(heap)
}

/// Whether the host's heaps hold resources of every kind together,
/// resource heap tier 2, asked once.
fn takes_every_kind(host: &Host) -> bool {
    static TIER_2: OnceLock<bool> = OnceLock::new();
    *TIER_2.get_or_init(|| {
        let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
        let bytes = u32::try_from(size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>()).unwrap_or(0);
        let asked = unsafe {
            host.device().CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS,
                (&raw mut options).cast(),
                bytes,
            )
        };
        asked.is_ok() && options.ResourceHeapTier.0 >= D3D12_RESOURCE_HEAP_TIER_2.0
    })
}

/// The kind of heap a resource of host `shape` goes in on a host whose
/// heaps hold one kind each: 0 for targets and depth, 1 for other
/// textures, 2 for buffers.
fn kind_of(shape: &D3D12_RESOURCE_DESC) -> usize {
    let drawn = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
    if shape.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER {
        2
    } else {
        usize::from((shape.Flags & drawn).0 == 0)
    }
}

/// The host shape of a buffer of `size` bytes, as the card's buffers that
/// shaders write are made (`crate::memory::factory`).
fn buffer_shape(size: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    }
}

/// Whether host shapes `a` and `b` make the same resource, their
/// alignments aside.
fn same(a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC) -> bool {
    let key = |shape: &D3D12_RESOURCE_DESC| {
        (
            shape.Dimension,
            shape.Width,
            shape.Height,
            shape.DepthOrArraySize,
            shape.MipLevels,
            shape.Format,
            shape.SampleDesc.Count,
            shape.SampleDesc.Quality,
            shape.Layout,
            shape.Flags,
        )
    };
    key(a) == key(b)
}

/// Tells, each second a count moved, the layouts made and the places given
/// since the start, those refused by why, and the last layout's members
/// and memory.
fn speak(_frames: u64, _long: bool) {
    let now: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].load(Ordering::Relaxed));
    let before: [u64; COUNTED] =
        std::array::from_fn(|at| SPOKEN[at].swap(now[at], Ordering::Relaxed));
    if now == before {
        return;
    }
    let last: [u64; 5] = std::array::from_fn(|at| LAST[at].load(Ordering::Relaxed));
    tracing::info!(target: "d3d12", discards_given = now[8], discards_added = now[9], title_discards = now[10], refused_alias_fills = now[11], refused_read_backs = now[12], refused_captures = now[13], used_given_up = now[14], touched_given_up = now[15], aliasing_calls = now[16], taken_to_read = now[20], "the alias pool's copies taken into use since the start: from no layout with the title's own discard and with one added, the title's discards passed, Ravana's own work refused a copy given up by where, its work at the title's calls finding one given up, the title's barriers from a layout on one, the title's calls with a legacy aliasing barrier naming a member, and those taking one from no layout with no discard into a layout only reads use (RAVANA_SHARED_POOL)");
    tracing::info!(target: "d3d12", layouts = now[0], textures = now[1], buffers = now[2], late = now[3], unlike = now[4], moved = now[5], refused = now[6], no_heap = now[7], kept_histories = now[17], kept_read_first = now[18], kept_unordered_first = now[19], kept_mib = KEPT_BYTES.load(Ordering::Relaxed) >> 20, members = last[0], laid = last[1], own_mib = last[2] >> 20, heaps_mib = last[3] >> 20, heaps_unlimited_mib = last[4] >> 20, "the alias pool's copies sharing memory since the start: layouts made, textures and buffers placed, and those given memory of their own as made after their layout or given no place, of another shape, over memory moved since, refused by the card, or with no heap, and as kept out of the heaps by each keeper rule with the bytes they took (RAVANA_POOL_HISTORIES, RAVANA_POOL_READ_FIRST, RAVANA_POOL_UNORDERED_FIRST); the last layout's members, those laid out in its heaps, and a copy of memory of its own each against its heaps and against them were its members to overlap as far as they share anything (RAVANA_SHARED_POOL, RAVANA_POOL_OVERLAP_LIMIT)");
}

/// The offset of the place laid out last for the member at `address`.
#[cfg(test)]
fn offset_of(address: u64) -> Option<u64> {
    state()
        .layouts
        .iter()
        .rev()
        .find_map(|layout| layout.places.get(&address).map(|place| place.offset))
}

#[cfg(test)]
mod tests;
