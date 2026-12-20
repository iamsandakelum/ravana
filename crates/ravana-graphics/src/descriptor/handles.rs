//! Image handles: views made once in a region of the card's view heap and
//! named by a number a record carries, so a card that reads the game's
//! records itself finds a texture's view with no list. The region lies at
//! one place in every view heap of the card, just below the slot of the
//! programs' events, its slots taken from the top of the scratch:
//! `RAVANA_HANDLE_SLOTS` handles, 32,768 unless set, at most 131,072, 0
//! for none; then a null of each kind of view at a fixed place, [`Null`].
//! A record carries a handle's number in the region, which fits its kind
//! word's 20 bits on any card; the heap slot is the region's first slot
//! plus the number.
//!
//! The registry gives each view one handle, the view keyed by its record:
//! its view-table entry and generation, its placed address and pattern, or
//! its token and pattern, so the view of a texture let go and a view made
//! after it never share one. A handle is held while any slot names it.
//! Once none does, it waits for every list live then, a list being live
//! from its first read of a handle until the card has run it or it is
//! reset ([`Reading`]); then its view is made the null of its kind, what
//! it showed is let go, its generation moves on, never 0, and its number
//! goes to the back of the free ones, the oldest taken first. A handle's
//! view is made, or made again in place over another copy, a repoint, or
//! made its kind's null, from a processor-only slot of its own: the
//! registry copies it into a heap of its own and into every view heap of
//! the card, and what the view showed before stays alive until every list
//! live then has run, as the card reads a heap's views when it runs. A
//! view heap made later takes every handle's view at its making.
//!
//! The slots holding views of textures name their handles with
//! `RAVANA_IMAGE_HANDLES=1` (`super::image_handles`), which makes their
//! views. A line a second tells the handles live and waiting now, the most
//! live at once, and those assigned, retired, made again and refused for a
//! full region in the second, when there are any.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::hash::BuildHasherDefault;
use std::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use ravana_core::switches::Number;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, ID3D12DescriptorHeap, ID3D12Device,
};

use super::pc::Held;
use crate::host::Host;
use crate::list::host::Spread;
use crate::views::ViewLimit;

/// The handles `RAVANA_HANDLE_SLOTS` asks a region to hold.
static HANDLE_SLOTS: Number = Number::new("RAVANA_HANDLE_SLOTS");

/// The handles a region holds unless asked: seven times the live views of
/// resource objects the busy streets keep, as the translator's binding
/// contract has it.
pub const DEFAULT_HANDLES: u32 = ravana_programs::emit::binding::DEFAULT_HANDLES;

/// The most handles a region holds: half the least scratch a view heap
/// keeps, the rest left to the staged views and the tables made for draws.
pub const MOST_HANDLES: u32 = ravana_programs::emit::binding::MOST_HANDLES;

/// The slots of the nulls past the handles: a null of every kind, then the
/// plain null.
pub const NULLS: u32 = ravana_programs::emit::binding::HANDLE_NULLS;

/// A buffer, as a view's dimension.
const BUFFER: u32 = 1;

/// The texture dimensions of a shader-resource null, in their order among
/// the nulls: 1D, 1D array, 2D, 2D array, 2D multisampled, its array, 3D,
/// cube and cube array.
const RESOURCE_DIMENSIONS: [u32; 9] = [2, 3, 4, 5, 6, 7, 8, 9, 10];

/// The texture dimensions of an unordered null, in their order: 1D, 1D
/// array, 2D, 2D array and 3D.
const UNORDERED_DIMENSIONS: [u32; 5] = [2, 3, 4, 5, 8];

/// The classes of channels each texture dimension has a null of.
const CLASSES: u32 = 3;

/// The place of the first unordered texture null.
const UNORDERED_FIRST: u32 = 27;

/// The place of the first buffer null: a shader-resource view's raw one,
/// then its float, unsigned and signed ones, then an unordered view's in
/// the same order.
const BUFFERS_FIRST: u32 = 42;

/// The nulls of every kind; the places past them up to [`NULLS`] hold the
/// plain null.
pub const KINDS: u32 = 50;

/// The nulls of every kind fit the block.
const _: () = assert!(KINDS <= NULLS);

/// A 2D view's dimension.
const TEXTURE_2D: u32 = 4;

/// A 2D array view's dimension.
const TEXTURE_2D_ARRAY: u32 = 5;

/// A 2D multisampled view's dimension.
const TEXTURE_2D_MS: u32 = 6;

/// A 2D multisampled array view's dimension.
const TEXTURE_2D_MS_ARRAY: u32 = 7;

/// A 3D view's dimension.
const TEXTURE_3D: u32 = 8;

/// The format a float shader-resource null reads: 8-bit RGBA.
const FLOAT_TEXTURE_FORMAT: u32 = 28;

/// The 32-bit float format of the other float nulls.
const FLOAT_FORMAT: u32 = 41;

/// The 32-bit unsigned format of the unsigned nulls.
const UNSIGNED_FORMAT: u32 = 42;

/// The 32-bit signed format of the signed nulls.
const SIGNED_FORMAT: u32 = 43;

/// The typeless 32-bit format of a raw buffer null.
const RAW_FORMAT: u32 = 39;

/// The flag of a raw buffer view.
const RAW_FLAG: u32 = 1;

/// The identity mapping of a shader-resource view's channels.
const IDENTITY: u32 = 0x1688;

/// Where the handles and their nulls lie in every view heap of a card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layout {
    /// The heap slot of handle 0.
    pub base: u32,
    /// The handles.
    pub handles: u32,
}

impl Layout {
    /// The layout of `asked` handles in the view heaps of a card of view
    /// limit `limit`: the handles, at most [`MOST_HANDLES`], then [`NULLS`]
    /// nulls, ending at the slot of the programs' events; none for 0 or a
    /// limit too small to hold them. The translator's binding contract
    /// lays it out ([`ravana_programs::emit::binding::handle_region`]), so
    /// `ravana warm` lays it out alike.
    pub fn of(limit: ViewLimit, asked: u32) -> Option<Self> {
        let (base, handles) =
            ravana_programs::emit::binding::handle_region(limit.null_slot(), asked)?;
        Some(Self { base, handles })
    }

    /// The heap slot of the first null.
    pub const fn nulls(self) -> u32 {
        self.base + self.handles
    }

    /// The heap slot past the nulls.
    pub const fn end(self) -> u32 {
        self.nulls() + NULLS
    }

    /// The slots of the handles and their nulls.
    pub const fn slots(self) -> u32 {
        self.handles + NULLS
    }

    /// The heap slot of handle `number`; none past the handles.
    pub const fn slot(self, number: u32) -> Option<u32> {
        if number < self.handles {
            Some(self.base + number)
        } else {
            None
        }
    }

    /// The heap slot of the null of kind `null`.
    pub const fn null_slot(self, null: Null) -> u32 {
        self.nulls() + null.number()
    }
}

/// The handles `RAVANA_HANDLE_SLOTS` asks for, [`DEFAULT_HANDLES`] unless
/// it gives a number, 0 for none
/// ([`ravana_programs::emit::binding::handles_asked`]).
fn asked() -> u32 {
    ravana_programs::emit::binding::handles_asked(HANDLE_SLOTS.get())
}

/// The layout of the region `RAVANA_HANDLE_SLOTS` asks for in the view
/// heaps of a card of view limit `limit`; none with the switch at 0.
pub fn layout_for(limit: ViewLimit) -> Option<Layout> {
    Layout::of(limit, asked())
}

/// The class of a view's channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    /// Floats, or normalised values read as floats.
    Float = 0,
    /// Unsigned integers.
    Unsigned = 1,
    /// Signed integers.
    Signed = 2,
}

/// The classes, in their order.
const ALL_CLASSES: [Class; 3] = [Class::Float, Class::Unsigned, Class::Signed];

/// A kind of null view: unordered or not, its dimension as D3D12 numbers a
/// view's, 1 for a buffer, the class of its channels, and for a buffer
/// whether it reads raw words, its class then unread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Null {
    /// Whether it is an unordered view.
    pub unordered: bool,
    /// Its dimension.
    pub dimension: u32,
    /// The class of its channels.
    pub class: Class,
    /// Whether a buffer's reads raw words.
    pub raw: bool,
}

impl Null {
    /// The plain null: a shader-resource view of a 2D texture of floats,
    /// the one every slot of a view heap shows at its making.
    pub const PLAIN: Self = Self {
        unordered: false,
        dimension: TEXTURE_2D,
        class: Class::Float,
        raw: false,
    };

    /// The texture dimension it is made with: an unordered view's 2D
    /// multisampled ones as 2D and 2D array, and a dimension no null has
    /// as 2D.
    const fn made_dimension(self) -> u32 {
        match (self.unordered, self.dimension) {
            (true, TEXTURE_2D_MS) => TEXTURE_2D,
            (true, TEXTURE_2D_MS_ARRAY) => TEXTURE_2D_ARRAY,
            (true, 2..=5 | TEXTURE_3D) | (false, 2..=10) => self.dimension,
            _ => TEXTURE_2D,
        }
    }

    /// Its place among the nulls, below [`KINDS`]: the shader-resource
    /// texture nulls by dimension then class, the unordered ones alike,
    /// then the buffer nulls.
    pub const fn number(self) -> u32 {
        let class = self.class as u32;
        if self.dimension == BUFFER {
            let form = if self.raw { 0 } else { 1 + class };
            let unordered = if self.unordered { 1 + CLASSES } else { 0 };
            return BUFFERS_FIRST + unordered + form;
        }
        let dimension = self.made_dimension();
        let (first, place) = if self.unordered {
            let place = match dimension {
                TEXTURE_3D => 4,
                other => other - 2,
            };
            (UNORDERED_FIRST, place)
        } else {
            (0, dimension - 2)
        };
        first + place * CLASSES + class
    }

    /// Every kind of null, in the order of their places.
    pub fn all() -> impl Iterator<Item = Self> {
        let textures = |unordered: bool, dimensions: &'static [u32]| {
            dimensions.iter().flat_map(move |&dimension| {
                ALL_CLASSES.into_iter().map(move |class| Self {
                    unordered,
                    dimension,
                    class,
                    raw: false,
                })
            })
        };
        let buffers = |unordered: bool| {
            std::iter::once(Self {
                unordered,
                dimension: BUFFER,
                class: Class::Float,
                raw: true,
            })
            .chain(ALL_CLASSES.into_iter().map(move |class| Self {
                unordered,
                dimension: BUFFER,
                class,
                raw: false,
            }))
        };
        textures(false, &RESOURCE_DIMENSIONS)
            .chain(textures(true, &UNORDERED_DIMENSIONS))
            .chain(buffers(false))
            .chain(buffers(true))
    }

    /// The format of its channels: a buffer's raw typeless words, 8-bit
    /// RGBA for a float shader-resource texture view, else 32-bit words of
    /// its class.
    const fn format(self) -> u32 {
        match self.class {
            _ if self.dimension == BUFFER && self.raw => RAW_FORMAT,
            Class::Float if !self.unordered && self.dimension != BUFFER => FLOAT_TEXTURE_FORMAT,
            Class::Float => FLOAT_FORMAT,
            Class::Unsigned => UNSIGNED_FORMAT,
            Class::Signed => SIGNED_FORMAT,
        }
    }

    /// Its description in the PC's layout, ten words of a shader-resource
    /// or unordered view: one element of a buffer, one level and one slice
    /// of a texture, every slice of a 3D unordered view.
    pub const fn description(self) -> [u32; 10] {
        let mut words = [0_u32; 10];
        words[0] = self.format();
        let dimension = if self.dimension == BUFFER {
            BUFFER
        } else {
            self.made_dimension()
        };
        words[1] = dimension;
        if self.unordered {
            match dimension {
                BUFFER => {
                    words[4] = 1;
                    if self.raw {
                        words[8] = RAW_FLAG;
                    }
                }
                3 | TEXTURE_2D_ARRAY => words[4] = 1,
                TEXTURE_3D => words[4] = u32::MAX,
                _ => {}
            }
        } else {
            words[2] = IDENTITY;
            match dimension {
                BUFFER => {
                    words[6] = 1;
                    if self.raw {
                        words[8] = RAW_FLAG;
                    }
                }
                TEXTURE_2D_MS => {}
                TEXTURE_2D_MS_ARRAY => words[5] = 1,
                3 | TEXTURE_2D_ARRAY | 10 => {
                    words[5] = 1;
                    words[7] = 1;
                }
                _ => words[5] = 1,
            }
        }
        words
    }
}

/// A handle: its number in the region and its generation, 1 to 65,535.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Handle {
    /// Its number in the region.
    pub number: u32,
    /// Its generation.
    pub generation: u16,
}

/// What naming a slot gave: the handle, and whether it was assigned now,
/// its view then for the namer to make.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Named {
    /// The handle.
    pub handle: Handle,
    /// Whether it was assigned now.
    pub fresh: bool,
}

/// The key of the view the record of words `(i, g)` names, `g` above `i`:
/// a view-table entry at its generation, a placed address and pattern, or
/// a token and pattern, never 0.
pub fn key(i: u32, g: u32) -> u64 {
    u64::from(g) << 32 | u64::from(i)
}

/// A handle's number free.
const FREE: u8 = 0;

/// A handle a key holds.
const LIVE: u8 = 1;

/// A handle no slot names, waiting for the lists live when it was let go.
const WAITING: u8 = 2;

/// What a handle's view keeps alive, and whether it was made.
#[derive(Debug)]
struct Shown<H> {
    /// Whether its view was made since it was assigned.
    made: bool,
    /// What its view keeps alive.
    held: Option<H>,
}

/// A handle's place in the registry.
#[derive(Debug)]
struct Entry<H> {
    /// The key holding it; 0 while free.
    key: AtomicU64,
    /// The slots naming it.
    count: AtomicU32,
    /// Its generation, 1 to 65,535.
    generation: AtomicU32,
    /// Free, live or waiting.
    state: AtomicU8,
    /// The place of the null of its view's kind, which its slot shows once
    /// it is retired.
    null: AtomicU8,
    /// What its view keeps alive, under the lock its view is made under.
    shown: Mutex<Shown<H>>,
}

impl<H> Entry<H> {
    /// A free handle at generation 1.
    fn new() -> Self {
        Self {
            key: AtomicU64::new(0),
            count: AtomicU32::new(0),
            generation: AtomicU32::new(1),
            state: AtomicU8::new(FREE),
            null: AtomicU8::new(null_place(Null::PLAIN)),
            shown: Mutex::new(Shown {
                made: false,
                held: None,
            }),
        }
    }

    /// Its generation as a handle carries it.
    fn generation(&self) -> u16 {
        u16::try_from(self.generation.load(Ordering::Acquire)).unwrap_or(1)
    }

    /// The handle of number `number`, its own, at its generation now.
    fn handle(&self, number: u32) -> Handle {
        Handle {
            number,
            generation: self.generation(),
        }
    }
}

/// The place of `null` among the nulls, as an entry keeps it.
fn null_place(null: Null) -> u8 {
    u8::try_from(null.number()).unwrap_or(0)
}

/// The generation after `generation`: never 0, from 65,535 back to 1.
const fn next_generation(generation: u32) -> u32 {
    if generation >= u16::MAX as u32 {
        1
    } else {
        generation + 1
    }
}

/// The free numbers: those retired, oldest first, and the first never
/// handed out.
#[derive(Debug, Default)]
struct Free {
    /// The numbers retired, oldest first.
    retired: VecDeque<u32>,
    /// The first number never handed out.
    next: u32,
}

/// What waits for the lists live when it began to wait.
#[derive(Debug)]
enum Waiting<H> {
    /// A handle no slot names.
    Handle(u32),
    /// What a handle's view showed before it was made again.
    Shown(H),
}

/// The order of lists: the last serial given, the serials of the live
/// lists, and what waits, each with the serial given last when it began to
/// wait, in that order. A serial is given and a stamp read under its lock,
/// so whichever of a list made live and a handle let go took it first, the
/// other sees what it did.
#[derive(Debug)]
struct Order<H> {
    /// The last serial given, 0 for none.
    serial: u64,
    /// The serials of the live lists.
    live: BTreeSet<u64>,
    /// What waits, with its stamp.
    waiting: VecDeque<(u64, Waiting<H>)>,
}

impl<H> Order<H> {
    /// An order with no list and nothing waiting.
    const fn new() -> Self {
        Self {
            serial: 0,
            live: BTreeSet::new(),
            waiting: VecDeque::new(),
        }
    }

    /// What no live list may read any more: what was stamped below every
    /// live list's serial, taken out to be retired outside the lock.
    fn ready(&mut self) -> Vec<Waiting<H>> {
        let oldest = self.live.first().copied().unwrap_or(u64::MAX);
        let mut ready = Vec::new();
        while self
            .waiting
            .front()
            .is_some_and(|&(stamp, _)| stamp < oldest)
        {
            if let Some((_, waiting)) = self.waiting.pop_front() {
                ready.push(waiting);
            }
        }
        ready
    }
}

/// The handles' views on the card: a processor-only heap holding each
/// handle's view and the nulls as a region lays them out, the source every
/// view heap's region is copied from, and the processor handle of the
/// region of every view heap of the card that took it. Its lock is held
/// while a view goes out, so a heap that takes the region misses none.
#[derive(Debug)]
struct Card {
    /// The device.
    device: ID3D12Device,
    /// The processor-only heap, kept alive.
    _source: ID3D12DescriptorHeap,
    /// Its first slot's processor handle.
    start: usize,
    /// Bytes between its slots.
    increment: u32,
    /// The handles.
    handles: u32,
    /// The processor handle of the region of each view heap that took it.
    regions: Mutex<Vec<usize>>,
}

impl Card {
    /// The handles' views on `device` for `layout`: every handle showing
    /// the plain null, then the nulls in their places; none where the
    /// device refuses the heap.
    fn new(device: &ID3D12Device, layout: Layout) -> Option<Self> {
        let description = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: layout.slots(),
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
            NodeMask: 0,
        };
        let made =
            unsafe { device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&raw const description) };
        let source = made.ok()?;
        let increment = unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        };
        let start = unsafe { source.GetCPUDescriptorHandleForHeapStart() }.ptr;
        let card = Self {
            device: device.clone(),
            _source: source,
            start,
            increment,
            handles: layout.handles,
            regions: Mutex::new(Vec::new()),
        };
        card.fill();
        Some(card)
    }

    /// The processor handle `slot` slots past `start`.
    fn past(&self, start: usize, slot: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        let offset = u64::from(slot) * u64::from(self.increment);
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: start + usize::try_from(offset).unwrap_or(0),
        }
    }

    /// Copies `count` views from `from` to `to`.
    fn copy(&self, count: u32, to: D3D12_CPU_DESCRIPTOR_HANDLE, from: D3D12_CPU_DESCRIPTOR_HANDLE) {
        if count == 0 {
            return;
        }
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        unsafe { self.device.CopyDescriptorsSimple(count, to, from, kind) };
    }

    /// Fills its heap: the plain null made in the first slot and doubled
    /// over the handles and the places past the kinds, then each kind's
    /// null made in its place.
    fn fill(&self) {
        let first = self.past(self.start, 0);
        super::pc::make_null(&self.device, first, Null::PLAIN);
        let slots = self.handles + NULLS;
        let mut filled = 1;
        while filled < slots {
            let count = filled.min(slots - filled);
            self.copy(count, self.past(self.start, filled), first);
            filled += count;
        }
        for null in Null::all() {
            let at = self.past(self.start, self.handles + null.number());
            super::pc::make_null(&self.device, at, null);
        }
    }

    /// Its regions, locked.
    fn regions(&self) -> MutexGuard<'_, Vec<usize>> {
        lock(&self.regions)
    }

    /// Gives the region at processor handle `region` every handle's view
    /// and the nulls, and sends it every view made from now on.
    fn attach(&self, region: usize) {
        let mut regions = self.regions();
        self.copy(
            self.handles + NULLS,
            self.past(region, 0),
            self.past(self.start, 0),
        );
        if !regions.contains(&region) {
            regions.push(region);
        }
    }

    /// Sends the region at processor handle `region` nothing more, its
    /// heap about to go.
    fn detach(&self, region: usize) {
        self.regions().retain(|&known| known != region);
    }

    /// Copies the view at `from` into handle `number` of its heap and of
    /// every region.
    fn put(&self, number: u32, from: D3D12_CPU_DESCRIPTOR_HANDLE) {
        let regions = self.regions();
        let own = self.past(self.start, number);
        self.copy(1, own, from);
        for &region in regions.iter() {
            self.copy(1, self.past(region, number), own);
        }
    }

    /// Makes handle `number` show the null at place `null` in its heap and
    /// in every region.
    fn null(&self, number: u32, null: u8) {
        let from = self.past(self.start, self.handles + u32::from(null));
        self.put(number, from);
    }
}

/// The shards the registry's maps are kept in.
const SHARDS: usize = 64;

/// The shard of `value`, spread over [`SHARDS`].
fn shard_of(value: u64) -> usize {
    usize::try_from(value.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 58).unwrap_or(0) % SHARDS
}

/// The handle each key holds.
type KeyMap = HashMap<u64, u32, BuildHasherDefault<Spread>>;

/// The handle each slot names, by its processor handle.
type NameMap = HashMap<usize, u32, BuildHasherDefault<Spread>>;

/// `mutex` locked, its poison ignored.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The handles live and waiting now, the most live at once, and those
/// assigned, retired, made again and refused for a full region since the
/// start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Handles a key holds now.
    pub live: u64,
    /// Handles waiting for lists now.
    pub waiting: u64,
    /// The most live at once.
    pub most: u64,
    /// Handles assigned.
    pub assigned: u64,
    /// Handles retired.
    pub retired: u64,
    /// Views made again in place.
    pub repointed: u64,
    /// Keys refused a handle, every one taken or waiting.
    pub refused: u64,
}

/// The registry's counts as they move.
#[derive(Debug, Default)]
struct Tally {
    /// Handles live now.
    live: AtomicU64,
    /// Handles waiting now.
    waiting: AtomicU64,
    /// The most live at once.
    most: AtomicU64,
    /// Handles assigned.
    assigned: AtomicU64,
    /// Handles retired.
    retired: AtomicU64,
    /// Views made again.
    repointed: AtomicU64,
    /// Keys refused.
    refused: AtomicU64,
}

/// A list's place in a registry's order: live from its first read of a
/// handle, with its serial, until the card has run it or it is reset or
/// dropped.
#[derive(Debug, Default)]
pub struct Reading {
    /// The order it is live in, and its serial there.
    place: Option<(Arc<dyn Ends>, u64)>,
}

impl Reading {
    /// Whether it is live.
    pub fn is_live(&self) -> bool {
        self.place.is_some()
    }

    /// It is live no more: what waited for it alone is retired.
    pub fn end(&mut self) {
        if let Some((order, serial)) = self.place.take() {
            order.end(serial);
        }
    }
}

impl Drop for Reading {
    /// Ends it.
    fn drop(&mut self) {
        self.end();
    }
}

/// What ends a list's place in an order.
trait Ends: Send + Sync + std::fmt::Debug {
    /// The list of serial `serial` is live no more.
    fn end(&self, serial: u64);
}

/// The handles of a card's view heaps: the handle each key holds and each
/// slot names, in shards, each handle's place, the free numbers, the order
/// of lists, the views on the card where it has one, what lets go of what
/// a view kept alive, and the counts.
#[derive(Debug)]
pub struct Registry<H> {
    /// Where the region lies.
    layout: Layout,
    /// The handle each key holds, in shards by key.
    keys: Box<[Mutex<KeyMap>]>,
    /// The handle each slot names, in shards by slot.
    names: Box<[Mutex<NameMap>]>,
    /// Each handle's place, by number.
    entries: Box<[Entry<H>]>,
    /// The free numbers.
    free: Mutex<Free>,
    /// The order of lists.
    order: Mutex<Order<H>>,
    /// The views on the card; none for a registry of numbers alone.
    card: Option<Card>,
    /// What lets go of what a view kept alive, once no list can read it.
    let_go: fn(H),
    /// The counts.
    tally: Tally,
}

impl<H: Send + std::fmt::Debug + 'static> Registry<H> {
    /// A registry of the numbers of `layout` alone, every one free, what a
    /// view kept alive let go of through `let_go`.
    pub fn new(layout: Layout, let_go: fn(H)) -> Self {
        Self::with(layout, None, let_go)
    }

    /// A registry of `layout` with its views on `device`; none where the
    /// device refuses the heap.
    pub fn on_card(device: &ID3D12Device, layout: Layout, let_go: fn(H)) -> Option<Self> {
        Some(Self::with(layout, Some(Card::new(device, layout)?), let_go))
    }

    /// A registry of `layout` with the views `card`.
    fn with(layout: Layout, card: Option<Card>, let_go: fn(H)) -> Self {
        Self {
            layout,
            keys: (0..SHARDS).map(|_| Mutex::new(KeyMap::default())).collect(),
            names: (0..SHARDS)
                .map(|_| Mutex::new(NameMap::default()))
                .collect(),
            entries: (0..layout.handles).map(|_| Entry::new()).collect(),
            free: Mutex::new(Free::default()),
            order: Mutex::new(Order::new()),
            card,
            let_go,
            tally: Tally::default(),
        }
    }

    /// Where its region lies.
    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// The place of handle `number`.
    fn entry(&self, number: u32) -> Option<&Entry<H>> {
        self.entries.get(usize::try_from(number).ok()?)
    }

    /// The shard of `key`, locked.
    fn keys_of(&self, key: u64) -> MutexGuard<'_, KeyMap> {
        lock(&self.keys[shard_of(key)])
    }

    /// The shard of the slot at `slot`, locked.
    fn names_of(&self, slot: usize) -> MutexGuard<'_, NameMap> {
        let spread = u64::try_from(slot >> 5).unwrap_or(0);
        lock(&self.names[shard_of(spread)])
    }

    /// Names the slot at processor handle `slot` with the view of `key`:
    /// the handle the key holds, or one assigned now from the oldest
    /// retired number or the first never handed out, the slot then counted
    /// among those naming it. `write` puts the slot's words for what it
    /// was given under the lock of the slot's shard, so the slot's words
    /// and what the registry has it name change together; then what the
    /// slot named before is let go of, once no word names it. Key 0, or
    /// every number taken or waiting, gives `write` none, the slot naming
    /// nothing. `write` names no slot itself.
    pub fn name_with<T>(&self, slot: usize, key: u64, write: impl FnOnce(Option<Named>) -> T) -> T {
        let named = if key == 0 { None } else { self.hold(key) };
        let (written, before) = {
            let mut shard = self.names_of(slot);
            let written = write(named);
            let before = match named {
                Some(named) => shard.insert(slot, named.handle.number),
                None => shard.remove(&slot),
            };
            (written, before)
        };
        if let Some(before) = before {
            self.drop_one(before);
        }
        written
    }

    /// [`Registry::name_with`] with no words to put.
    pub fn name(&self, slot: usize, key: u64) -> Option<Named> {
        self.name_with(slot, key, |named| named)
    }

    /// The slot at processor handle `slot` names no handle: what it named
    /// is let go of.
    pub fn unname(&self, slot: usize) {
        self.name_with(slot, 0, |_| ());
    }

    /// Every slot from processor handle `start` to `end` names no handle,
    /// as when their heap goes.
    pub fn unname_within(&self, start: usize, end: usize) {
        let mut before = Vec::new();
        for names in &self.names {
            lock(names).retain(|&slot, &mut number| {
                let within = (start..end).contains(&slot);
                if within {
                    before.push(number);
                }
                !within
            });
        }
        for number in before {
            self.drop_one(number);
        }
    }

    /// The handle the slot at processor handle `slot` names.
    pub fn named_by(&self, slot: usize) -> Option<Handle> {
        let number = self.names_of(slot).get(&slot).copied()?;
        Some(self.entry(number)?.handle(number))
    }

    /// The handle `key` holds.
    pub fn find(&self, key: u64) -> Option<Handle> {
        let number = self.keys_of(key).get(&key).copied()?;
        Some(self.entry(number)?.handle(number))
    }

    /// The handle of `key` with one more slot naming it: the one it holds,
    /// or one assigned now; none, counted, when no number is free.
    fn hold(&self, key: u64) -> Option<Named> {
        let mut keys = self.keys_of(key);
        if let Some(&number) = keys.get(&key) {
            let entry = self.entry(number)?;
            entry.count.fetch_add(1, Ordering::AcqRel);
            return Some(Named {
                handle: entry.handle(number),
                fresh: false,
            });
        }
        let Some((number, entry)) = self.take_free() else {
            self.tally.refused.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        entry.key.store(key, Ordering::Release);
        entry.count.store(1, Ordering::Release);
        entry.state.store(LIVE, Ordering::Release);
        keys.insert(key, number);
        drop(keys);
        self.tally.assigned.fetch_add(1, Ordering::Relaxed);
        let live = self.tally.live.fetch_add(1, Ordering::AcqRel) + 1;
        self.tally.most.fetch_max(live, Ordering::Relaxed);
        Some(Named {
            handle: entry.handle(number),
            fresh: true,
        })
    }

    /// A free number and its place, taken: the oldest retired, else the
    /// first never handed out.
    fn take_free(&self) -> Option<(u32, &Entry<H>)> {
        let mut free = lock(&self.free);
        let number = match free.retired.pop_front() {
            Some(number) => number,
            None if free.next < self.layout.handles => {
                free.next += 1;
                free.next - 1
            }
            None => return None,
        };
        drop(free);
        Some((number, self.entry(number)?))
    }

    /// One slot naming handle `number` names it no more: the last one lets
    /// it go, its key forgetting it, to wait for the lists live now.
    fn drop_one(&self, number: u32) {
        let Some(entry) = self.entry(number) else {
            return;
        };
        if entry.count.fetch_sub(1, Ordering::AcqRel) != 1 {
            return;
        }
        let key = entry.key.load(Ordering::Acquire);
        let released = {
            let mut keys = self.keys_of(key);
            let ours = keys.get(&key) == Some(&number)
                && entry.count.load(Ordering::Acquire) == 0
                && entry.state.load(Ordering::Acquire) == LIVE;
            if ours {
                keys.remove(&key);
                entry.state.store(WAITING, Ordering::Release);
            }
            ours
        };
        if released {
            self.tally.live.fetch_sub(1, Ordering::AcqRel);
            self.tally.waiting.fetch_add(1, Ordering::AcqRel);
            self.wait(Waiting::Handle(number));
        }
    }

    /// `waiting` waits for every list live now, retired at once where none
    /// is, with whatever else no list waits for.
    fn wait(&self, waiting: Waiting<H>) {
        let ready = {
            let mut order = lock(&self.order);
            let stamp = order.serial;
            order.waiting.push_back((stamp, waiting));
            order.ready()
        };
        self.retire(ready);
    }

    /// Retires what no list waits for any more.
    fn retire(&self, ready: Vec<Waiting<H>>) {
        for waiting in ready {
            match waiting {
                Waiting::Shown(held) => (self.let_go)(held),
                Waiting::Handle(number) => self.retire_handle(number),
            }
        }
    }

    /// Retires handle `number`: its view, where one was made, made the null
    /// of its kind, its generation moved on, what it showed let go of and
    /// its number put at the back of the free ones.
    fn retire_handle(&self, number: u32) {
        let Some(entry) = self.entry(number) else {
            return;
        };
        let held = {
            let mut shown = lock(&entry.shown);
            if shown.made
                && let Some(card) = &self.card
            {
                card.null(number, entry.null.load(Ordering::Acquire));
            }
            let generation = entry.generation.load(Ordering::Acquire);
            entry
                .generation
                .store(next_generation(generation), Ordering::Release);
            entry.key.store(0, Ordering::Release);
            entry.state.store(FREE, Ordering::Release);
            shown.made = false;
            shown.held.take()
        };
        lock(&self.free).retired.push_back(number);
        self.tally.waiting.fetch_sub(1, Ordering::AcqRel);
        self.tally.retired.fetch_add(1, Ordering::Relaxed);
        if let Some(held) = held {
            (self.let_go)(held);
        }
    }

    /// Makes `handle`'s view, or makes it again over what it shows, a
    /// repoint: the view at processor handle `from`, which keeps `held`
    /// alive and whose kind's null is `null`, copied into every view heap
    /// of the card where the registry has views there and `from` is given.
    /// What the view showed before stays alive until every list live now
    /// has run. Whether it was made before, a repoint; `held` back where
    /// the handle is no longer live at that generation, nothing copied.
    ///
    /// # Errors
    ///
    /// `held`, where the handle is not live at its generation.
    pub fn show(
        &self,
        handle: Handle,
        null: Null,
        from: Option<D3D12_CPU_DESCRIPTOR_HANDLE>,
        held: H,
    ) -> Result<bool, H> {
        let Some(entry) = self.entry(handle.number) else {
            return Err(held);
        };
        let (again, before) = {
            let mut shown = lock(&entry.shown);
            if entry.state.load(Ordering::Acquire) != LIVE
                || entry.generation() != handle.generation
            {
                return Err(held);
            }
            if let (Some(card), Some(from)) = (&self.card, from) {
                card.put(handle.number, from);
            }
            entry.null.store(null_place(null), Ordering::Release);
            let again = shown.made;
            shown.made = true;
            (again, shown.held.replace(held))
        };
        if again {
            self.tally.repointed.fetch_add(1, Ordering::Relaxed);
        }
        if let Some(before) = before {
            self.wait(Waiting::Shown(before));
        }
        Ok(again)
    }

    /// Makes `handle` show the null of kind `null`, its view no longer
    /// made, what it kept alive let go of once every list live now has
    /// run: a handle whose view cannot be made yet. Whether it is live at
    /// its generation.
    pub fn show_null(&self, handle: Handle, null: Null) -> bool {
        let Some(entry) = self.entry(handle.number) else {
            return false;
        };
        let before = {
            let mut shown = lock(&entry.shown);
            if entry.state.load(Ordering::Acquire) != LIVE
                || entry.generation() != handle.generation
            {
                return false;
            }
            let place = null_place(null);
            if let Some(card) = &self.card {
                card.null(handle.number, place);
            }
            entry.null.store(place, Ordering::Release);
            shown.made = false;
            shown.held.take()
        };
        if let Some(before) = before {
            self.wait(Waiting::Shown(before));
        }
        true
    }

    /// The key `handle` is held by, where it is live at its generation.
    pub fn key_of(&self, handle: Handle) -> Option<u64> {
        let entry = self.entry(handle.number)?;
        let _shown = lock(&entry.shown);
        let live =
            entry.state.load(Ordering::Acquire) == LIVE && entry.generation() == handle.generation;
        live.then(|| entry.key.load(Ordering::Acquire))
            .filter(|&key| key != 0)
    }

    /// The live handles whose views keep alive what `picked` picks, for a
    /// later piece to make again; a handle not live is passed with no lock.
    pub fn shown_where(&self, picked: impl Fn(&H) -> bool) -> Vec<Handle> {
        let mut found = Vec::new();
        for (number, entry) in (0_u32..).zip(self.entries.iter()) {
            if entry.state.load(Ordering::Acquire) != LIVE {
                continue;
            }
            let shown = lock(&entry.shown);
            if entry.state.load(Ordering::Acquire) == LIVE
                && shown.held.as_ref().is_some_and(&picked)
            {
                found.push(entry.handle(number));
            }
        }
        found
    }

    /// The counts now.
    pub fn counts(&self) -> Counts {
        let load = |count: &AtomicU64| count.load(Ordering::Acquire);
        Counts {
            live: load(&self.tally.live),
            waiting: load(&self.tally.waiting),
            most: load(&self.tally.most),
            assigned: load(&self.tally.assigned),
            retired: load(&self.tally.retired),
            repointed: load(&self.tally.repointed),
            refused: load(&self.tally.refused),
        }
    }

    /// Gives the region of a view heap at processor handle `region` every
    /// handle's view and the nulls, and every view made from now on;
    /// whether it has views on a card to give.
    pub fn attach(&self, region: usize) -> bool {
        self.card.as_ref().is_some_and(|card| {
            card.attach(region);
            true
        })
    }

    /// Gives the region at processor handle `region` nothing more, its heap
    /// about to go.
    pub fn detach(&self, region: usize) {
        if let Some(card) = &self.card {
            card.detach(region);
        }
    }

    /// The slots naming handle `number`, as counted.
    #[cfg(test)]
    pub(crate) fn count_of(&self, number: u32) -> u32 {
        self.entry(number)
            .map_or(0, |entry| entry.count.load(Ordering::Acquire))
    }

    /// Every slot naming a handle, and its number.
    #[cfg(test)]
    pub(crate) fn names(&self) -> Vec<(usize, u32)> {
        self.names
            .iter()
            .flat_map(|names| {
                lock(names)
                    .iter()
                    .map(|(&slot, &number)| (slot, number))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    /// Makes `reading` live in its order, its serial the next, unless it is
    /// live there already; one live in another registry's order ends there
    /// first. A list is made live before it records its first read of a
    /// handle.
    pub fn begin(self: &Arc<Self>, reading: &mut Reading) {
        let here = reading
            .place
            .as_ref()
            .map(|(order, _)| std::ptr::addr_eq(Arc::as_ptr(order), Arc::as_ptr(self)));
        match here {
            Some(true) => return,
            Some(false) => reading.end(),
            None => {}
        }
        let serial = {
            let mut order = lock(&self.order);
            order.serial += 1;
            let serial = order.serial;
            order.live.insert(serial);
            serial
        };
        let order: Arc<dyn Ends> = Arc::clone(self) as Arc<dyn Ends>;
        reading.place = Some((order, serial));
    }
}

impl<H: Clone + Send + std::fmt::Debug + 'static> Registry<H> {
    /// Copies `handle`'s view into `at` and gives what it keeps alive, both
    /// taken under the lock its view is made under, so another handle may
    /// show it while its own view waits; none where the handle is not live
    /// at its generation, its view was not made, or the registry has no
    /// views on a card.
    pub fn shown_into(&self, handle: Handle, at: D3D12_CPU_DESCRIPTOR_HANDLE) -> Option<H> {
        let entry = self.entry(handle.number)?;
        let card = self.card.as_ref()?;
        let shown = lock(&entry.shown);
        if entry.state.load(Ordering::Acquire) != LIVE
            || entry.generation() != handle.generation
            || !shown.made
        {
            return None;
        }
        let held = shown.held.clone()?;
        card.copy(1, at, card.past(card.start, handle.number));
        Some(held)
    }
}

impl<H: Send + std::fmt::Debug + 'static> Ends for Registry<H> {
    /// Takes the list of serial `serial` out of the live ones and retires
    /// what waited for it alone.
    fn end(&self, serial: u64) {
        let ready = {
            let mut order = lock(&self.order);
            order.live.remove(&serial);
            order.ready()
        };
        self.retire(ready);
    }
}

/// The process's registry, made with the first view heap of its host;
/// none where the switch is 0 or the device refused its heap.
static REGISTRY: OnceLock<Option<Arc<Registry<Held>>>> = OnceLock::new();

/// The process's registry, once its host has made a view heap with a
/// region.
pub fn registry() -> Option<&'static Arc<Registry<Held>>> {
    REGISTRY.get().and_then(Option::as_ref)
}

/// The process's registry for `layout` on `host`'s card, told of once, its
/// line given to the meter.
fn make(host: &Host, layout: Layout) -> Option<Arc<Registry<Held>>> {
    let registry = Registry::on_card(host.device(), layout, super::pc::let_go);
    match &registry {
        Some(_) => {
            tracing::info!(target: "d3d12", base = layout.base, handles = layout.handles, nulls = layout.nulls(), end = layout.end(), "the view heaps' region of image handles (RAVANA_HANDLE_SLOTS)");
            crate::output::meter::add_speaker(speak);
        }
        None => {
            tracing::warn!(target: "d3d12", handles = layout.handles, "no heap for the views of image handles: their region shows nulls alone");
        }
    }
    registry.map(Arc::new)
}

/// Gives the region of `layout` of a view heap at processor handle
/// `region`, made by `host`, the process's handles: every handle's view and
/// the nulls, and every view made from now on. False, nothing given, for
/// another host than the process's, whose card the registry's views are
/// not on, or no registry.
pub(crate) fn attach(host: &Host, layout: Layout, region: usize) -> bool {
    if !crate::host::made().is_some_and(|made| std::ptr::eq(made, host)) {
        return false;
    }
    REGISTRY
        .get_or_init(|| make(host, layout))
        .as_ref()
        .is_some_and(|registry| registry.layout == layout && registry.attach(region))
}

/// Gives the region at processor handle `region` nothing more, its heap
/// about to go.
pub(crate) fn detach(region: usize) {
    if let Some(registry) = registry() {
        registry.detach(region);
    }
}

/// What the counts of the process's registry were when the line last told
/// them: assigned, retired, made again and refused.
static TOLD: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Tells, in a second when any handle is live or waits or any was
/// assigned, retired, made again or refused, those live and waiting now,
/// the most live at once, and those assigned, retired, made again and
/// refused in the second.
fn speak(_frames: u64, _long: bool) {
    let Some(registry) = registry() else {
        return;
    };
    let now = registry.counts();
    let counts = [now.assigned, now.retired, now.repointed, now.refused];
    let [assigned, retired, repointed, refused] = std::array::from_fn(|at| {
        counts[at].saturating_sub(TOLD[at].swap(counts[at], Ordering::Relaxed))
    });
    if now.live + now.waiting + assigned + retired + repointed + refused == 0 {
        return;
    }
    tracing::info!(
        target: "d3d12",
        live = now.live,
        waiting = now.waiting,
        most = now.most,
        assigned,
        retired,
        repointed,
        refused,
        "image handles: those live and waiting for lists now, the most live at once, and those assigned, retired, made again and refused for a full region in the second (RAVANA_HANDLE_SLOTS)"
    );
}
