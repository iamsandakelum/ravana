//! Buffers for lists cut from heaps that stay, unless
//! `RAVANA_PLACED_BUFFERS=0`. A buffer that only lists sent after it use,
//! written before it is read (upload buffers, send memory, scratch, the
//! buffers copies pass through), was a committed buffer with an
//! allocation in the kernel and a residency call of its own, some hundreds
//! of microseconds each and far more near the card's budget, made by the
//! thousand in a burst of uploads. Here it is placed in a heap of 128 MiB
//! of its memory, made once, made resident once and its mappings waited
//! for once. Pieces are whole 64 KiB and at most 32 MiB; a larger buffer
//! stays committed. A piece is cut from the fullest heap with room for it,
//! the tightest free range there; a heap is made with no lock of its table
//! held and put there after, by one thread of each memory at a time, the
//! others looking again once it is made. A piece comes back when the
//! runtime destroys its buffer, a tag the buffer holds telling so, and is
//! cut again once the card has finished every submission given a value by
//! then, those published to be sent and not yet signalled among them. Each
//! memory keeps one empty heap and lets the rest go; one of the PC's memory
//! keeps it only while the free room of its other heaps is under a heap,
//! [`LEAN_ROOM`], half a heap more than the keeper's line, or a heap came
//! to its table in the last five seconds, unless `RAVANA_PC_HEAPS_TRIM=0`,
//! so a table whose room swings about the keeper's line keeps the heap the
//! keeper made rather than make and let go one at each swing. With
//! `RAVANA_PC_HEAPS_LEAN=0` that line is [`LET_GO_ROOM`], a heap more than
//! the keeper's. A memory whose heap the device refused asks again half a
//! second later; one whose placed buffer the device refused stays refused,
//! its buffers committed again.
//! Placed buffers are not zeroed: their bytes are what the memory last
//! held, and the heaps themselves are asked for unzeroed, so memory the
//! process gave back comes again without a clear.
//!
//! With the memory keeper on (`super::keeper`), named buffers, those
//! descriptors may name, are cut from tables of their own whose heaps are
//! made zeroed: a piece the card is done with waits there until the keeper
//! has cleared it, and only then is cut again, so a named buffer holds
//! zeros when made, as a committed one does. A taker of a named piece never
//! makes a heap; with none free it is told so, and its buffer is committed
//! as before. The keeper keeps the free room of every table in use at
//! [`RESERVE`] or more, a heap made ahead on its own thread, except for the
//! card's memory while its use stands past the kept textures' target,
//! where each table keeps the one empty heap it has rather than let it go
//! and have it made again once the card stands under the target
//! (`RAVANA_CARD_SPARE`; with it 0 the sweep lets them all go), and for
//! the PC's while it is short, whose empty heaps the sweep lets go.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_PAGE_PROPERTY_WRITE_BACK, D3D12_HEAP_DESC, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
    D3D12_HEAP_FLAG_CREATE_NOT_ZEROED, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_CUSTOM,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_UPLOAD,
    D3D12_MEMORY_POOL_L0, ID3D12Heap, ID3D12Pageable, ID3D12Resource,
};
use windows::core::{GUID, Interface};

use crate::host::Host;
use crate::residency;
use crate::resource::pool::Ranges;
use crate::resource::room::now_ms;

/// Whether buffers for lists are cut from kept heaps:
/// `RAVANA_PLACED_BUFFERS`, on unless 0.
static PLACED: Flag = Flag::new("RAVANA_PLACED_BUFFERS", Rule::OnUnlessZero);

/// The bytes of a heap: 128 MiB.
pub const HEAP: u64 = 128 << 20;

/// What pieces are cut on: 64 KiB.
pub const STEP: u64 = 64 << 10;

/// The most bytes a piece takes: 32 MiB; a larger buffer is committed.
pub const MOST: u64 = 32 << 20;

/// The free bytes the keeper keeps in every table in use: half a heap, a
/// heap made ahead once the room falls under it.
pub const RESERVE: u64 = HEAP / 2;

/// The empty heaps each memory keeps.
const SPARES: usize = 1;

/// Whether each table of the card's memory keeps its empty heap while the
/// card's use stands past the kept textures' target, as it does under it:
/// `RAVANA_CARD_SPARE`, on unless 0. Letting it go there took a heap off
/// the card's use, which brought it under the target, and the keeper then
/// made the heap again, zeroed and made resident: in a 31-minute run the
/// card's named table made 86 heaps and let 77 go, one each way every five
/// seconds or so, while its pieces stood at 976 MiB.
static CARD_SPARE: Flag = Flag::new("RAVANA_CARD_SPARE", Rule::OnUnlessZero);

/// Whether a memory of the PC's keeps its empty heap only while the free
/// room of its other heaps is under the let-go line, [`let_go_room`], or a
/// heap came to its table in the last [`KEEP_MADE_MS`]:
/// `RAVANA_PC_HEAPS_TRIM`, on unless 0.
static PC_HEAPS_TRIM: Flag = Flag::new("RAVANA_PC_HEAPS_TRIM", Rule::OnUnlessZero);

/// Whether the let-go line is [`LEAN_ROOM`] rather than [`LET_GO_ROOM`]:
/// `RAVANA_PC_HEAPS_LEAN`, on unless 0.
static PC_HEAPS_LEAN: Flag = Flag::new("RAVANA_PC_HEAPS_LEAN", Rule::OnUnlessZero);

/// The free room of a PC memory's heaps holding pieces from which the
/// sweep lets its empty heap go with `RAVANA_PC_HEAPS_LEAN=0`: a heap and a
/// half, a heap over the keeper's line, [`RESERVE`]. With both at the
/// reserve, an upload table whose room swung between 54 and 69 MiB made
/// and let go 5.8 heaps of 128 MiB a second.
pub const LET_GO_ROOM: u64 = HEAP + RESERVE;

/// The let-go line otherwise: a heap, so the room left once the empty heap
/// goes still stands twice the keeper's line. In a 31-minute run the upload
/// table held six heaps for 486 MiB of pieces, the room of the five holding
/// them between 132 and 178 MiB, under [`LET_GO_ROOM`], so its empty heap
/// stayed the whole run, 128 MiB of the PC's memory; in play its pieces
/// grew by 29 MiB in five seconds at the most.
pub const LEAN_ROOM: u64 = HEAP;

/// The free room of a PC memory's heaps holding pieces from which the
/// sweep lets its empty heap go: [`LEAN_ROOM`], or [`LET_GO_ROOM`] with
/// `RAVANA_PC_HEAPS_LEAN=0`.
fn let_go_room() -> u64 {
    if PC_HEAPS_LEAN.on() {
        LEAN_ROOM
    } else {
        LET_GO_ROOM
    }
}

/// The milliseconds a PC memory's table keeps its empty heap after a heap
/// last came to it, whatever its room.
const KEEP_MADE_MS: u64 = 5_000;

/// The milliseconds a memory waits to make a heap after the device
/// refused one.
const RETRY_MS: u64 = 500;

/// The private data under which a placed buffer holds the tag that gives
/// its piece back.
const KEY: GUID = GUID::from_u128(0x5c1e_7a40_93b2_4d6f_8e05_b7a9_1c3d_62f4);

/// The memory a heap lies in, each with a table of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// The upload heap.
    Upload,
    /// The read-back heap.
    ReadBack,
    /// Write-back memory in the PC.
    WriteBack,
    /// The card's own memory.
    Card,
}

/// The memories.
const PLACES: usize = 4;

/// The memories in [`Place`]'s order.
pub const ALL: [Place; PLACES] = [
    Place::Upload,
    Place::ReadBack,
    Place::WriteBack,
    Place::Card,
];

impl Place {
    /// The heap properties of its heaps.
    fn properties(self) -> D3D12_HEAP_PROPERTIES {
        let plain = |kind| D3D12_HEAP_PROPERTIES {
            Type: kind,
            ..Default::default()
        };
        match self {
            Self::Upload => plain(D3D12_HEAP_TYPE_UPLOAD),
            Self::ReadBack => plain(D3D12_HEAP_TYPE_READBACK),
            Self::WriteBack => D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_CUSTOM,
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
                MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
                ..Default::default()
            },
            Self::Card => plain(D3D12_HEAP_TYPE_DEFAULT),
        }
    }

    /// Its name in lines.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::ReadBack => "read-back",
            Self::WriteBack => "write-back",
            Self::Card => "card",
        }
    }

    /// Whether the processor writes its memory through a mapping: the
    /// upload heap and write-back memory, which the keeper clears so.
    pub const fn written_by_processor(self) -> bool {
        matches!(self, Self::Upload | Self::WriteBack)
    }
}

/// A piece of a heap: its memory, whether it is a named buffer's, its
/// heap's place in the table, its first byte in the heap and its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cut {
    /// Its memory.
    place: Place,
    /// Whether it lies in a table of named buffers, cleared before it is
    /// cut again.
    named: bool,
    /// Its heap's place in the table.
    heap: usize,
    /// Its first byte in the heap.
    start: u64,
    /// Its bytes.
    len: u64,
}

impl Cut {
    /// Its first byte in its heap.
    pub const fn start(&self) -> u64 {
        self.start
    }

    /// Its bytes.
    pub const fn bytes(&self) -> u64 {
        self.len
    }

    /// Its memory.
    pub const fn place(&self) -> Place {
        self.place
    }
}

/// A heap and its free ranges.
#[derive(Debug)]
struct Kept<H> {
    /// The heap.
    heap: H,
    /// What lies free in it.
    free: Ranges,
}

/// One memory's heaps, the pieces resting before they are cut again, and
/// its figures; generic over the heap, so its arithmetic is tested without
/// a device.
#[derive(Debug)]
struct Table<H> {
    /// The heaps; none where one was let go, its place used again.
    heaps: Vec<Option<Kept<H>>>,
    /// The pieces given back, each with the submission the card must have
    /// finished before it is cut again.
    resting: VecDeque<(u64, Cut)>,
    /// The bytes of the pieces resting.
    resting_bytes: u64,
    /// The bytes of the pieces buffers hold.
    held: u64,
    /// When a heap may be made again after the device refused one.
    retry_at: u64,
    /// Whether the device refused a buffer placed in this memory.
    refused: bool,
    /// Whether a piece the card is done with is cleared before it is cut
    /// again: a named buffers' table.
    clears: bool,
    /// The pieces the card is done with that wait to be cleared.
    uncleared: Vec<Cut>,
    /// The bytes of the pieces waiting to be cleared or being cleared.
    uncleared_bytes: u64,
    /// Whether a taker found no room since the keeper last made a heap: a
    /// table no taker makes heaps for asks the keeper so.
    wanted: bool,
    /// When a heap last came to it, by the room's clock; 0 for never.
    added_at: u64,
    /// The heaps that came to it and those let go, so far.
    churn: [u64; 2],
}

/// What a memory's table holds: heaps, the bytes buffers hold, those
/// resting, those free and those waiting to be cleared.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Figures {
    /// The heaps.
    pub heaps: usize,
    /// The bytes of the pieces buffers hold.
    pub held: u64,
    /// The bytes of the pieces resting.
    pub resting: u64,
    /// The bytes free in the heaps.
    pub free: u64,
    /// The bytes of the pieces waiting to be cleared or being cleared.
    pub uncleared: u64,
}

impl<H: Clone> Table<H> {
    /// An empty table, whose pieces are cleared before they are cut again
    /// when `clears`.
    const fn new(clears: bool) -> Self {
        Self {
            heaps: Vec::new(),
            resting: VecDeque::new(),
            resting_bytes: 0,
            held: 0,
            retry_at: 0,
            refused: false,
            clears,
            uncleared: Vec::new(),
            uncleared_bytes: 0,
            wanted: false,
            added_at: 0,
            churn: [0, 0],
        }
    }

    /// Joins the resting pieces the card is done with, every submission up
    /// to `finished` being finished, and takes the empty heaps past one out
    /// of the table: those taken out, to be let go with no lock held.
    fn rest(&mut self, finished: u64) -> Vec<H> {
        self.rest_keeping(finished, SPARES, None)
    }

    /// [`Table::rest`], the empty heaps past `spares` taken out, and every
    /// one while the free room of the others holds `reserve`, when given.
    /// In a table that clears, the pieces the card is done with wait to be
    /// cleared instead of joining the free ranges.
    fn rest_keeping(&mut self, finished: u64, spares: usize, reserve: Option<u64>) -> Vec<H> {
        while let Some(&(stamp, cut)) = self.resting.front()
            && stamp <= finished
        {
            self.resting.pop_front();
            self.resting_bytes = self.resting_bytes.saturating_sub(cut.len);
            if self.clears {
                self.uncleared_bytes += cut.len;
                self.uncleared.push(cut);
            } else if let Some(kept) = self.heaps.get_mut(cut.heap).and_then(Option::as_mut) {
                kept.free.give(cut.start, cut.len);
            }
        }
        let room: u64 = self
            .heaps
            .iter()
            .flatten()
            .filter(|kept| !kept.free.whole(HEAP))
            .map(|kept| kept.free.bytes())
            .sum();
        let spares = match reserve {
            Some(reserve) if room >= reserve => 0,
            _ => spares,
        };
        let mut empty = 0;
        let mut gone = Vec::new();
        for slot in &mut self.heaps {
            if slot.as_ref().is_some_and(|kept| kept.free.whole(HEAP)) {
                empty += 1;
                if empty > spares
                    && let Some(kept) = slot.take()
                {
                    gone.push(kept.heap);
                }
            }
        }
        self.churn[1] += u64::try_from(gone.len()).unwrap_or(u64::MAX);
        gone
    }

    /// Whether its empty heap may go for want of use at `now`: no heap came
    /// to it in the last [`KEEP_MADE_MS`].
    const fn settled(&self, now: u64) -> bool {
        now >= self.added_at.saturating_add(KEEP_MADE_MS)
    }

    /// A piece of `len` bytes, a multiple of 64 KiB, of `place` from the
    /// fullest heap with room for it, the tightest free range there: the
    /// piece and its heap.
    fn cut(&mut self, place: Place, len: u64) -> Option<(Cut, H)> {
        let mut order: Vec<(u64, usize)> = self
            .heaps
            .iter()
            .enumerate()
            .filter_map(|(at, slot)| {
                let free = slot.as_ref()?.free.bytes();
                (free >= len).then_some((free, at))
            })
            .collect();
        order.sort_unstable();
        order
            .into_iter()
            .find_map(|(_, at)| self.cut_in(place, at, len))
    }

    /// A piece of `len` bytes of `place` from the heap at `at`: the piece
    /// and its heap; none when it has no room for it.
    fn cut_in(&mut self, place: Place, at: usize, len: u64) -> Option<(Cut, H)> {
        let kept = self.heaps.get_mut(at)?.as_mut()?;
        let start = kept.free.take(len, STEP)?;
        self.held += len;
        Some((
            Cut {
                place,
                named: self.clears,
                heap: at,
                start,
                len,
            },
            kept.heap.clone(),
        ))
    }

    /// Puts `heap` in the first free place of the table, counted and its
    /// time noted: its place.
    fn add(&mut self, heap: H) -> usize {
        self.churn[0] += 1;
        self.added_at = now_ms().max(1);
        let kept = Some(Kept {
            heap,
            free: Ranges::new(HEAP),
        });
        if let Some(at) = self.heaps.iter().position(Option::is_none) {
            self.heaps[at] = kept;
            return at;
        }
        self.heaps.push(kept);
        self.heaps.len() - 1
    }

    /// Takes back `cut`, to rest until the card has finished the
    /// submission given the value `stamp`.
    fn give(&mut self, cut: Cut, stamp: u64) {
        self.held = self.held.saturating_sub(cut.len);
        self.resting_bytes += cut.len;
        self.resting.push_back((stamp, cut));
    }

    /// Takes back `cut`, which nothing used, free at once.
    fn put_back(&mut self, cut: Cut) {
        self.held = self.held.saturating_sub(cut.len);
        if let Some(kept) = self.heaps.get_mut(cut.heap).and_then(Option::as_mut) {
            kept.free.give(cut.start, cut.len);
        }
    }

    /// Takes back `cut`, which the device refused to place a buffer at,
    /// and refuses the memory from now on.
    fn refuse(&mut self, cut: Cut) {
        self.put_back(cut);
        self.refused = true;
    }

    /// The pieces waiting to be cleared, after joining those the card is
    /// done with by `finished`, each with its heap, taken out to be cleared
    /// with no lock held, and the empty heaps past one taken out to be let
    /// go; a piece whose heap is gone is dropped.
    fn take_uncleared(&mut self, finished: u64) -> (Vec<(Cut, H)>, Vec<H>) {
        let gone = self.rest(finished);
        let waiting = std::mem::take(&mut self.uncleared)
            .into_iter()
            .filter_map(|cut| {
                let heap = self.heaps.get(cut.heap)?.as_ref()?.heap.clone();
                Some((cut, heap))
            })
            .collect();
        (waiting, gone)
    }

    /// Takes back `cuts`, cleared, free from now on.
    fn cleared(&mut self, cuts: &[Cut]) {
        for cut in cuts {
            self.uncleared_bytes = self.uncleared_bytes.saturating_sub(cut.len);
            if let Some(kept) = self.heaps.get_mut(cut.heap).and_then(Option::as_mut) {
                kept.free.give(cut.start, cut.len);
            }
        }
    }

    /// What it holds.
    fn figures(&self) -> Figures {
        let live = self.heaps.iter().flatten();
        Figures {
            heaps: live.clone().count(),
            held: self.held,
            resting: self.resting_bytes,
            free: live.map(|kept| kept.free.bytes()).sum(),
            uncleared: self.uncleared_bytes,
        }
    }

    /// Whether the keeper makes it a heap now: it is in use, holding a heap
    /// or wanted by a taker, takes heaps, and has less than [`RESERVE`]
    /// free.
    fn short_of_room(&self, now: u64) -> bool {
        let figures = self.figures();
        (figures.heaps > 0 || self.wanted)
            && !self.refused
            && now >= self.retry_at
            && figures.free < RESERVE
    }
}

/// Each memory's table of buffers for lists.
static TABLES: [Mutex<Table<ID3D12Heap>>; PLACES] =
    [const { Mutex::new(Table::new(false)) }; PLACES];

/// Each memory's table of named buffers, cleared before they are cut
/// again.
static NAMED: [Mutex<Table<ID3D12Heap>>; PLACES] = [const { Mutex::new(Table::new(true)) }; PLACES];

/// Each memory's maker lock, held by the one thread making a heap of it,
/// for buffers for lists and for named buffers.
static MAKERS: [[Mutex<()>; PLACES]; 2] = [const { [const { Mutex::new(()) }; PLACES] }; 2];

/// Heaps made, heaps let go, buffers the device refused to place, and
/// pieces given back while a submission given a value before was not yet
/// signalled.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Heaps the keeper made ahead and heaps takers made while the keeper ran,
/// for buffers for lists; named pieces cut, and named buffers committed for
/// want of a cleared piece.
static AHEAD: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Whether the card stood past the kept textures' target at the last
/// sweep, so the keeper makes no heap of the card's memory ahead.
static OVER: AtomicBool = AtomicBool::new(false);

/// Whether the PC was short of memory at the last sweep, so the keeper
/// makes no heap of the PC's memory ahead.
static SHORT: AtomicBool = AtomicBool::new(false);

/// Whether the device refused a heap left unzeroed, so heaps are asked
/// for zeroed.
static ZEROED: AtomicBool = AtomicBool::new(false);

/// Gives the long line to the meter, once.
static TELLING: std::sync::Once = std::sync::Once::new();

/// The table of `place` of buffers for lists, or of named buffers when
/// `named`, locked.
fn lock_in(place: Place, named: bool) -> MutexGuard<'static, Table<ID3D12Heap>> {
    let tables = if named { &NAMED } else { &TABLES };
    tables[place as usize]
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// The table of buffers for lists of `place`, locked.
fn lock(place: Place) -> MutexGuard<'static, Table<ID3D12Heap>> {
    lock_in(place, false)
}

/// The maker lock of the table of `place`, for named buffers when `named`.
fn maker(place: Place, named: bool) -> MutexGuard<'static, ()> {
    MAKERS[usize::from(named)][place as usize]
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Whether buffers for lists are cut from kept heaps.
pub fn on() -> bool {
    PLACED.on()
}

/// The bytes a buffer of `size` bytes takes in a heap: whole 64 KiB, at
/// least one step; none past 32 MiB, where a buffer is committed.
pub const fn piece_len(size: u64) -> Option<u64> {
    let len = if size == 0 {
        STEP
    } else {
        size.div_ceil(STEP) * STEP
    };
    if len > MOST { None } else { Some(len) }
}

/// Whether `host` is the run's host, whose heaps the tables hold.
fn the_host(host: &Host) -> bool {
    crate::host::made().is_some_and(|made| std::ptr::eq(made, host))
}

/// A piece for a buffer of `size` bytes in `place` on `host` and the heap
/// it lies in: from the fullest heap with room, else from a heap made for
/// it with no lock of the table held, by one thread of each memory at a
/// time: one finding no room takes its memory's maker lock and looks again
/// once it holds it, as the thread before it may have made a heap with
/// room, and makes one only when there is still none, so a burst makes the
/// heaps it needs one after another rather than one on every thread that
/// found the last one full. None past 32 MiB, in a refused memory, for a
/// device other than the run's host, whose heaps the tables hold, or when
/// no heap has room and none is made. With the keeper on, a cut that
/// leaves less than [`RESERVE`] free wakes it, and a heap made here is
/// counted as made while it ran.
pub fn take(host: &Host, place: Place, size: u64) -> Option<(Cut, ID3D12Heap)> {
    let len = piece_len(size)?;
    if !the_host(host) {
        return None;
    }
    let finished = host.finished();
    let (found, gone, may_make, low) = {
        let mut table = lock(place);
        if table.refused {
            return None;
        }
        let gone = table.rest(finished);
        let found = table.cut(place, len);
        let low = table.figures().free < RESERVE;
        (found, gone, now_ms() >= table.retry_at, low)
    };
    let_go(gone);
    let keeping = super::keeper::on();
    if keeping && (low || found.is_none()) {
        super::keeper::wake();
    }
    if found.is_some() || !may_make {
        return found;
    }
    let _making = maker(place, false);
    {
        let mut table = lock(place);
        if let Some(found) = table.cut(place, len) {
            return Some(found);
        }
        if table.refused || now_ms() < table.retry_at {
            return None;
        }
    }
    let Some(heap) = make(host, place, false) else {
        lock(place).retry_at = now_ms() + RETRY_MS;
        return None;
    };
    if keeping {
        AHEAD[1].fetch_add(1, Ordering::Relaxed);
    }
    let mut table = lock(place);
    let at = table.add(heap);
    table
        .cut_in(place, at, len)
        .or_else(|| table.cut(place, len))
}

/// A cleared piece for a named buffer of `size` bytes in `place` on `host`
/// and the heap it lies in, from the fullest named heap with room; never a
/// heap made here. None past 32 MiB, in a refused memory, for a device
/// other than the run's host, or with no cleared room, the keeper then
/// woken to make some and the miss counted, the caller committing its
/// buffer as before; a cut that leaves less than [`RESERVE`] free wakes the
/// keeper too.
pub fn take_named(host: &Host, place: Place, size: u64) -> Option<(Cut, ID3D12Heap)> {
    let len = piece_len(size)?;
    if !the_host(host) {
        return None;
    }
    let finished = host.finished();
    let (found, gone, low) = {
        let mut table = lock_in(place, true);
        if table.refused {
            return None;
        }
        let gone = table.rest(finished);
        let found = table.cut(place, len);
        if found.is_none() {
            table.wanted = true;
        }
        (found, gone, table.figures().free < RESERVE)
    };
    let_go(gone);
    if found.is_none() || low {
        super::keeper::wake();
    }
    let counter = if found.is_some() { 2 } else { 3 };
    AHEAD[counter].fetch_add(1, Ordering::Relaxed);
    found
}

/// The table `cut` came from, locked.
fn table_of(cut: Cut) -> MutexGuard<'static, Table<ID3D12Heap>> {
    lock_in(cut.place, cut.named)
}

/// Makes `buffer`, placed at `cut`, give its piece back once the runtime
/// destroys it, to rest until the card has finished every submission
/// given a value by then, as one published and not yet signalled may
/// still use it, such a rest counted; whether it holds the tag. One that
/// does not gives the piece back at once, as nothing used it.
pub fn hold(buffer: &ID3D12Resource, cut: Cut) -> bool {
    let then = Box::new(move || {
        let until = crate::host::numbered();
        if until > crate::host::signalled() {
            COUNTS[3].fetch_add(1, Ordering::Relaxed);
        }
        table_of(cut).give(cut, until);
    });
    if super::tag::hold(buffer, &KEY, then) {
        return true;
    }
    table_of(cut).put_back(cut);
    false
}

/// Whether `resource` was placed in a kept heap, as the tag that gives its
/// piece back tells.
pub fn is_cut(resource: &ID3D12Resource) -> bool {
    let mut size = 0_u32;
    unsafe { resource.GetPrivateData(&KEY, &raw mut size, None) }.is_ok()
}

/// Takes back `cut`, which the device refused to place a buffer at, and
/// keeps its memory refused from now on, its buffers committed again.
pub fn refuse(cut: Cut) {
    let refused = COUNTS[2].fetch_add(1, Ordering::Relaxed) + 1;
    table_of(cut).refuse(cut);
    crate::failure::note(format!(
        "a buffer could not be placed in a heap of {} memory; its buffers are committed from now on",
        cut.place.name()
    ));
    tracing::warn!(target: "d3d12", place = cut.place.name(), named = cut.named, refused, "a buffer could not be placed in a kept heap; that memory's buffers are committed from now on");
}

/// Joins the resting pieces the card on `host` is done with, and lets go
/// of the empty heaps past one in each memory, and of the PC's memory the
/// one too while the others' free room holds the let-go line,
/// [`LEAN_ROOM`] or with `RAVANA_PC_HEAPS_LEAN=0` [`LET_GO_ROOM`], and no
/// heap came to its table in the last five seconds, and every empty heap
/// of the PC's memory while the PC is `short` of it, as the sweep does
/// once a second, the named tables' among them, keeping whether the card's
/// use stands past the kept textures' target, `over`, and `short` for the
/// keeper, which makes no heap ahead for those memories then; past the
/// target the card's tables keep one empty heap too, or none with
/// `RAVANA_CARD_SPARE=0`. A table another thread holds is left for the
/// next.
pub fn sweep(host: &Host, (over, short): (bool, bool)) {
    OVER.store(over, Ordering::Relaxed);
    SHORT.store(short, Ordering::Relaxed);
    let finished = host.finished();
    let now = now_ms();
    for named in [false, true] {
        let tables = if named { &NAMED } else { &TABLES };
        for place in ALL {
            let spares = spares_for(place, (over, short), CARD_SPARE.on());
            let reserve = (place != Place::Card && PC_HEAPS_TRIM.on()).then(let_go_room);
            let gone = match tables[place as usize].try_lock() {
                Ok(mut table) => {
                    let reserve = reserve.filter(|_| table.settled(now));
                    table.rest_keeping(finished, spares, reserve)
                }
                Err(_) => Vec::new(),
            };
            let_go(gone);
        }
    }
}

/// The empty heaps the sweep leaves a table of `place` with the card past
/// the kept textures' target, `over`, and the PC `short` of memory: none
/// of the PC's while it is short, none of the card's while it is over
/// unless `card_spare` keeps one there, else [`SPARES`].
const fn spares_for(place: Place, (over, short): (bool, bool), card_spare: bool) -> usize {
    match place {
        Place::Card if over && !card_spare => 0,
        Place::Card => SPARES,
        _ if short => 0,
        _ => SPARES,
    }
}

/// Whether the keeper may make a heap of `place` ahead now: not of the
/// card's memory while it stood past the kept textures' target at the
/// last sweep, nor of the PC's while it was short.
fn may_keep(place: Place) -> bool {
    if place == Place::Card {
        !OVER.load(Ordering::Relaxed)
    } else {
        !SHORT.load(Ordering::Relaxed)
    }
}

/// Makes the table of `place`, of named buffers when `named`, on `host` a
/// heap when it is in use and has less than [`RESERVE`] free, and the
/// memory may grow: the keeper's turn on it; whether a heap was made. A
/// heap of named buffers is made zeroed. The table is looked at again
/// under its maker lock, so a taker making a heap meanwhile is not doubled.
pub fn keep_room(host: &Host, place: Place, named: bool) -> bool {
    if !the_host(host) || !may_keep(place) || !lock_in(place, named).short_of_room(now_ms()) {
        return false;
    }
    let _making = maker(place, named);
    if !lock_in(place, named).short_of_room(now_ms()) {
        return false;
    }
    let Some(heap) = make(host, place, named) else {
        lock_in(place, named).retry_at = now_ms() + RETRY_MS;
        return false;
    };
    let mut table = lock_in(place, named);
    table.add(heap);
    table.wanted = false;
    AHEAD[0].fetch_add(1, Ordering::Relaxed);
    true
}

/// The named pieces of `place` on `host` waiting to be cleared, each with
/// its heap, taken out of their table for the keeper to clear with no lock
/// held, the pieces the card is done with joined first; the empty heaps
/// past one let go meanwhile.
pub fn uncleared(host: &Host, place: Place) -> Vec<(Cut, ID3D12Heap)> {
    if !the_host(host) {
        return Vec::new();
    }
    let (waiting, gone) = lock_in(place, true).take_uncleared(host.finished());
    let_go(gone);
    waiting
}

/// Takes back the named pieces `cuts` of `place`, cleared, free to be cut
/// again.
pub fn cleared(place: Place, cuts: &[Cut]) {
    lock_in(place, true).cleared(cuts);
}

/// Puts the named pieces `cuts` of `place`, taken out to be cleared and
/// not cleared yet, back among those waiting, for the keeper's next pass.
pub fn put_uncleared(place: Place, cuts: Vec<Cut>) {
    lock_in(place, true).uncleared.extend(cuts);
}

/// Lets go of the heaps `gone`, empty and out of their tables, on the
/// releasing thread.
fn let_go(gone: Vec<ID3D12Heap>) {
    if gone.is_empty() {
        return;
    }
    let count = u64::try_from(gone.len()).unwrap_or(u64::MAX);
    COUNTS[1].fetch_add(count, Ordering::Relaxed);
    crate::resource::release::elsewhere(gone);
}

/// What the table of buffers for lists of `place` holds.
pub fn figures(place: Place) -> Figures {
    lock(place).figures()
}

/// What the table of named buffers of `place` holds.
pub fn named_figures(place: Place) -> Figures {
    lock_in(place, true).figures()
}

/// The bytes of the kept heaps of `place` the ledger does not count: every
/// heap for lists whole, and the named heaps less the pieces named buffers
/// hold, which the ledger counts at the lines that asked for them.
pub fn kept_bytes(place: Place) -> u64 {
    let lists = figures(place);
    let named = named_figures(place);
    u64::try_from(lists.heaps + named.heaps)
        .unwrap_or(u64::MAX)
        .saturating_mul(HEAP)
        .saturating_sub(named.held)
}

/// Heaps made and let go so far, buffers the device refused to place, and
/// pieces that rested behind a submission published and not yet
/// signalled.
pub fn counts() -> [u64; 4] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// Heaps the keeper made ahead and heaps takers of buffers for lists made
/// while it ran, named pieces cut, and named buffers committed for want of
/// a cleared piece, so far.
pub fn ahead_counts() -> [u64; 4] {
    AHEAD.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// A heap of 128 MiB of `place` on `host` for buffers only, made resident
/// with the card's mappings waited for, as the buffers placed in it may be
/// named once they are; none, warned of, when the device refuses it. A heap
/// for buffers for lists is asked for not zeroed, as every buffer cut from
/// it is written before it is read, so memory the process gave back is used
/// again without being cleared; a device that refuses that is asked for
/// zeroed heaps from then on. A heap for named buffers, `zeroed`, is always
/// asked for zeroed.
fn make(host: &Host, place: Place, zeroed: bool) -> Option<ID3D12Heap> {
    let device = host.device();
    let plain = zeroed || ZEROED.load(Ordering::Relaxed);
    let flags = if plain {
        D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS
    } else {
        D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS | D3D12_HEAP_FLAG_CREATE_NOT_ZEROED
    };
    let description = D3D12_HEAP_DESC {
        SizeInBytes: HEAP,
        Properties: place.properties(),
        Alignment: 0,
        Flags: residency::heap_flags(flags),
    };
    let mut heap: Option<ID3D12Heap> = None;
    let created = unsafe { device.CreateHeap(&raw const description, &raw mut heap) };
    if created.is_err() && !plain && host.removed().is_none() {
        ZEROED.store(true, Ordering::Relaxed);
        tracing::info!(target: "d3d12", place = place.name(), "the device makes no heap left unzeroed: heaps for buffers are zeroed from now on");
        return make(host, place, zeroed);
    }
    let heap = created.ok().and(heap);
    let ready = heap.as_ref().is_some_and(|heap| {
        heap.cast::<ID3D12Pageable>().is_ok_and(|pageable| {
            residency::make_resident(device, &pageable, residency::Maker::Heap).is_ok()
        }) && host.mapped().wait(device).is_ok()
    });
    if !ready {
        crate::failure::if_lost(|| {
            format!(
                "making a heap of 128 MiB of {} memory for buffers",
                place.name()
            )
        });
        tracing::warn!(target: "d3d12", place = place.name(), "no heap for buffers");
        return None;
    }
    let made = COUNTS[0].fetch_add(1, Ordering::Relaxed) + 1;
    let what = if zeroed { "named buffers" } else { "buffers" };
    if let Some(heap) = &heap {
        super::factory::name_heap(device, heap, place);
        crate::removal::name(heap, || {
            format!(
                "Ravana's heap {made} of 128 MiB of {} memory for {what}",
                place.name()
            )
        });
    }
    if made.is_power_of_two() {
        tracing::info!(target: "d3d12", made, place = place.name(), named = zeroed, "heaps made for buffers");
    }
    TELLING.call_once(|| crate::output::meter::add_speaker(speak));
    heap
}

/// The heaps made and let go at the meter's last second.
static SPOKEN: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Hands Ravana's panels the heaps made and let go in the meter's second
/// while one shows, and says on its longer lines what each memory's heaps
/// hold, the named buffers' apart with what waits to be cleared, with the
/// heaps that came to it and those let go, with the heaps made and let go
/// so far, the pieces that rested behind a submission published and not
/// yet signalled, and with the keeper on the heaps it made ahead, those
/// takers made while it ran, the named pieces cut and the named buffers
/// committed for want of one; a table another thread holds is skipped.
fn speak(_frames: u64, long: bool) {
    let [made, gone, ..] = counts();
    let before = [
        SPOKEN[0].swap(made, Ordering::Relaxed),
        SPOKEN[1].swap(gone, Ordering::Relaxed),
    ];
    crate::output::overlay::heaps_second(
        made.saturating_sub(before[0]),
        gone.saturating_sub(before[1]),
    );
    if !long {
        return;
    }
    let rows: Vec<String> = [false, true]
        .into_iter()
        .flat_map(|named| ALL.iter().map(move |&place| (named, place)))
        .filter_map(|(named, place)| {
            let tables = if named { &NAMED } else { &TABLES };
            let (figures, churn) = {
                let table = tables[place as usize].try_lock().ok()?;
                (table.figures(), table.churn)
            };
            (figures.heaps > 0).then(|| {
                format!(
                    "{}{}: heaps {} came {} let_go {} held_mib {} resting_mib {} free_mib {}{}",
                    place.name(),
                    if named { " named" } else { "" },
                    figures.heaps,
                    churn[0],
                    churn[1],
                    figures.held >> 20,
                    figures.resting >> 20,
                    figures.free >> 20,
                    if named {
                        format!(" uncleared_mib {}", figures.uncleared >> 20)
                    } else {
                        String::new()
                    }
                )
            })
        })
        .collect();
    let [made, gone, refused, behind] = counts();
    let [ahead, by_takers, named_cut, named_committed] = ahead_counts();
    tracing::info!(target: "d3d12", made, gone, refused, behind, ahead, by_takers, named_cut, named_committed, heaps = %rows.join("; "), "heaps buffers are cut from");
}

#[cfg(test)]
mod tests;
