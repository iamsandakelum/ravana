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
//! physical memory, so the title uses one only once it has given the other
//! up: it takes a texture into use with a barrier from no layout, and gives
//! up every object sharing memory with it. A texture's copy here is
//! therefore moved by the title's barriers alone, at either barrier level,
//! its taking into use given the discard that sets up its compression
//! (`crate::list::barrier::laid`), and Ravana's own work never touches a
//! copy given up.
//!
//! **Members** are the title's objects made at addresses of the pool
//! ([`member`]), textures the card writes and buffers, whose copies
//! `crate::memory::owned` places here (`BUFFER_MEMBERS`), until they go
//! ([`gone`]).
//!
//! **A layout** of a reservation is made at the first place asked in it
//! ([`texture`], [`placed_buffer`]): each member's size and alignment on the
//! host, the section bytes the view book shows under it, which members
//! share a byte, and the members placed largest first, each at the lowest
//! offset where every member placed that it would overlap shares with it.
//! A host whose heaps hold every kind gets one heap, any other a heap each
//! for targets and depth, other textures and buffers. A member made after
//! its layout, of another shape than laid out, or whose memory the view
//! book shows elsewhere since, gets memory of its own as before, counted.
//!
//! A copy placed here holds its heap as private data ([`hold`]), so a
//! layout whose reservation the title gave up is dropped, its heaps going
//! with the last copy in them.
//!
//! On for a card with less than 10 GiB of memory of its own unless
//! `RAVANA_SHARED_POOL=0`, and with 1 on every card; off with Ravana's
//! second queue, whose order between queues knows only the copies its lists
//! name, and where copies cannot be laid out. A line tells each layout made
//! and, each second a count moved, the places given since the start and
//! those refused by why.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock, Weak};

use ravana_core::switches::Number;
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

use super::copies::{self, DEPTH_STENCIL, PcTexture, RENDER_TARGET, UNORDERED};
use super::formats::{BUFFER, ResourceDescription, footprint};
use crate::host::Host;
use crate::list::barrier::layouts::UNDEFINED;
use crate::memory::census::{self, Class};
use crate::memory::factory::{self, Buffer};
use crate::residency;

/// Whether the alias pool's copies share memory: `RAVANA_SHARED_POOL`, 0
/// for never, 1 on every card, else on a card with less memory of its own
/// than [`SMALL_CARD`].
static SHARED_POOL: Number = Number::new("RAVANA_SHARED_POOL");

/// The memory of its own under which a card shares the pool unasked.
const SMALL_CARD: u64 = 10 << 30;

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
}

/// A reservation's layout: its heaps and its members' places by address.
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
    /// Frame watches that left a depth given up alone.
    Watches = 14,
    /// Work of Ravana's at a call of the title's that found its copy given
    /// up.
    UsedGivenUp = 15,
    /// Barriers of the title's from a layout on a copy given up.
    TouchedGivenUp = 16,
    /// Calls of the title's with a legacy aliasing barrier naming a member
    /// texture, which Ravana passes no part of.
    Aliasing = 17,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 18;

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
    /// The frame watch's read of a frame's depth.
    FrameWatch,
}

impl Refusal {
    /// Where [`COUNTS`] counts it.
    const fn counted(self) -> Counted {
        match self {
            Self::AliasFill => Counted::AliasFills,
            Self::ReadBack => Counted::ReadBacks,
            Self::Capture => Counted::Captures,
            Self::FrameWatch => Counted::Watches,
        }
    }
}

/// What was counted since the start.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// [`COUNTS`] when the line last spoke.
static SPOKEN: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Of the layout made last: the members in its reservation, those laid
/// out, a copy of memory of its own for each, and its heaps' bytes.
static LAST: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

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
    if bytes == 0 || census::of(address, bytes, false) != Class::Pool {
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
/// another shape than laid out or whose memory moved since; the copy is
/// then made with memory of its own.
pub fn texture(
    host: &Host,
    address: u64,
    shape: &D3D12_RESOURCE_DESC,
) -> Option<(ID3D12Heap, u64)> {
    let found = place(host, address, shape);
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
    let (heap, offset) = place(host, start, &buffer_shape(size))?;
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
/// `shape`, as [`texture`] says.
fn place(host: &Host, address: u64, shape: &D3D12_RESOURCE_DESC) -> Option<(ID3D12Heap, u64)> {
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
    let layout = state.layouts.get(index)?;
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
    layout
        .heaps
        .get(place.heap)
        .map(|heap| (heap.clone(), place.offset))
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
/// memory, its host shape, how it packs, and the section bytes under it a
/// run per page with their digest.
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
    let laid: Vec<Sized> = in_it
        .clone()
        .filter_map(|(&address, member)| sized(host, address, member, one_heap))
        .collect();
    let runs: Vec<&[Run]> = laid.iter().map(|one| one.runs.as_slice()).collect();
    let ones: Vec<One> = laid.iter().map(|one| one.one).collect();
    let kinds = if one_heap { 1 } else { KINDS };
    let (offsets, tops) = pack(&ones, &shares_of(&runs), kinds);
    let (heaps, of_kind) = heaps_for(
        host,
        reservation,
        (ones.as_slice(), tops.as_slice()),
        one_heap,
    )?;
    let mut places = HashMap::with_capacity(laid.len());
    let over = overlaps(&ones, &offsets);
    for ((one, &offset), over) in laid.iter().zip(&offsets).zip(over) {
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
        };
        places.insert(one.address, place);
    }
    let own: u64 = ones.iter().map(|one| one.size).sum();
    let held: u64 = heaps
        .iter()
        .map(|heap| unsafe { heap.GetDesc() }.SizeInBytes)
        .sum();
    let figures = [
        u64::try_from(in_it.count()).unwrap_or(u64::MAX),
        u64::try_from(laid.len()).unwrap_or(u64::MAX),
        own,
        held,
    ];
    for (last, figure) in LAST.iter().zip(figures) {
        last.store(figure, Ordering::Relaxed);
    }
    tracing::info!(target: "d3d12", start = format_args!("{:#x}", reservation.start), mib = (reservation.end - reservation.start) >> 20, members = figures[0], laid = figures[1], own_mib = own >> 20, heaps_mib = held >> 20, heaps = heaps.len(), "the alias pool laid out on the card: its members, those laid out, a copy of memory of its own each against its heaps, members overlapping only where the title shares their memory (RAVANA_SHARED_POOL)");
    Some(Layout {
        reservation,
        heaps,
        places,
        copies: HashMap::new(),
    })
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
    })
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
/// for each pair.
#[derive(Debug)]
struct Shares {
    /// The words of a member's row.
    words: usize,
    /// The rows, one after another.
    bits: Vec<u64>,
}

impl Shares {
    /// None shared among `count` members.
    fn new(count: usize) -> Self {
        let words = count.div_ceil(64);
        Self {
            words,
            bits: vec![0; words * count],
        }
    }

    /// Notes that members `a` and `b` share.
    fn set(&mut self, a: usize, b: usize) {
        for (row, column) in [(a, b), (b, a)] {
            if let Some(word) = self.bits.get_mut(row * self.words + column / 64) {
                *word |= 1 << (column % 64);
            }
        }
    }

    /// Whether members `a` and `b` share.
    fn get(&self, a: usize, b: usize) -> bool {
        self.bits
            .get(a * self.words + b / 64)
            .is_some_and(|word| word & (1 << (b % 64)) != 0)
    }
}

/// Which members share a byte, `runs` holding each one's section bytes as
/// the view book gives them, each run within one page.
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
                    shares.set(member, other);
                }
            }
        }
    }
    shares
}

/// The offsets of `ones` in their heaps, of `heaps` kinds, and the top of
/// each: largest first, the earlier of equals first, each at the lowest
/// offset on its alignment where nothing placed in its heap that it would
/// overlap is a member it does not share with.
fn pack(ones: &[One], shares: &Shares, heaps: usize) -> (Vec<u64>, Vec<u64>) {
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
        blocking.extend(
            there
                .iter()
                .filter(|&&other| !shares.get(at, other))
                .map(|&other| (offsets[other], offsets[other] + ones[other].size)),
        );
        blocking.sort_unstable();
        let mut offset = 0;
        for &(from, to) in &blocking {
            if to <= offset {
                continue;
            }
            if from >= offset + one.size {
                break;
            }
            offset = to.next_multiple_of(one.alignment);
        }
        offsets[at] = offset;
        there.push(at);
        if let Some(top) = tops.get_mut(one.heap) {
            *top = (*top).max(offset + one.size);
        }
    }
    (offsets, tops)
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
    let last: [u64; 4] = std::array::from_fn(|at| LAST[at].load(Ordering::Relaxed));
    tracing::info!(target: "d3d12", discards_given = now[8], discards_added = now[9], title_discards = now[10], refused_alias_fills = now[11], refused_read_backs = now[12], refused_captures = now[13], refused_watches = now[14], used_given_up = now[15], touched_given_up = now[16], aliasing_calls = now[17], "the alias pool's copies taken into use since the start: from no layout with the title's own discard and with one added, the title's discards passed, Ravana's own work refused a copy given up by where, its work at the title's calls finding one given up, the title's barriers from a layout on one, and the title's calls with a legacy aliasing barrier naming a member (RAVANA_SHARED_POOL)");
    tracing::info!(target: "d3d12", layouts = now[0], textures = now[1], buffers = now[2], late = now[3], unlike = now[4], moved = now[5], refused = now[6], no_heap = now[7], members = last[0], laid = last[1], own_mib = last[2] >> 20, heaps_mib = last[3] >> 20, "the alias pool's copies sharing memory since the start: layouts made, textures and buffers placed, and those given memory of their own as made after their layout or given no place, of another shape, over memory moved since, refused by the card, or with no heap; the last layout's members, those laid out, and a copy of memory of its own each against its heaps (RAVANA_SHARED_POOL)");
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
