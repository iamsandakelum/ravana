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
//! memory keeps one empty heap and lets the rest go. A memory whose heap
//! the device refused asks again half a second later; one whose placed
//! buffer the device refused stays refused, its buffers committed again.
//! Placed buffers are not zeroed: their bytes are what the memory last
//! held, and the heaps themselves are asked for unzeroed, so memory the
//! process gave back comes again without a clear.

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

/// The empty heaps each memory keeps.
const SPARES: usize = 1;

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
const ALL: [Place; PLACES] = [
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
    const fn name(self) -> &'static str {
        match self {
            Self::Upload => "upload",
            Self::ReadBack => "read-back",
            Self::WriteBack => "write-back",
            Self::Card => "card",
        }
    }
}

/// A piece of a heap: its memory, its heap's place in the table, its first
/// byte in the heap and its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cut {
    /// Its memory.
    place: Place,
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
}

/// What a memory's table holds: heaps, the bytes buffers hold, those
/// resting and those free.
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
}

impl<H: Clone> Table<H> {
    /// An empty table.
    const fn new() -> Self {
        Self {
            heaps: Vec::new(),
            resting: VecDeque::new(),
            resting_bytes: 0,
            held: 0,
            retry_at: 0,
            refused: false,
        }
    }

    /// Joins the resting pieces the card is done with, every submission up
    /// to `finished` being finished, and takes the empty heaps past one out
    /// of the table: those taken out, to be let go with no lock held.
    fn rest(&mut self, finished: u64) -> Vec<H> {
        self.rest_keeping(finished, SPARES)
    }

    /// [`Table::rest`], the empty heaps past `spares` taken out.
    fn rest_keeping(&mut self, finished: u64, spares: usize) -> Vec<H> {
        while let Some(&(stamp, cut)) = self.resting.front()
            && stamp <= finished
        {
            self.resting.pop_front();
            self.resting_bytes = self.resting_bytes.saturating_sub(cut.len);
            if let Some(kept) = self.heaps.get_mut(cut.heap).and_then(Option::as_mut) {
                kept.free.give(cut.start, cut.len);
            }
        }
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
        gone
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
                heap: at,
                start,
                len,
            },
            kept.heap.clone(),
        ))
    }

    /// Puts `heap` in the first free place of the table: its place.
    fn add(&mut self, heap: H) -> usize {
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

    /// What it holds.
    fn figures(&self) -> Figures {
        let live = self.heaps.iter().flatten();
        Figures {
            heaps: live.clone().count(),
            held: self.held,
            resting: self.resting_bytes,
            free: live.map(|kept| kept.free.bytes()).sum(),
        }
    }
}

/// Each memory's table.
static TABLES: [Mutex<Table<ID3D12Heap>>; PLACES] = [const { Mutex::new(Table::new()) }; PLACES];

/// Each memory's maker lock, held by the one thread making a heap of it.
static MAKERS: [Mutex<()>; PLACES] = [const { Mutex::new(()) }; PLACES];

/// Heaps made, heaps let go, buffers the device refused to place, and
/// pieces given back while a submission given a value before was not yet
/// signalled.
static COUNTS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// Whether the device refused a heap left unzeroed, so heaps are asked
/// for zeroed.
static ZEROED: AtomicBool = AtomicBool::new(false);

/// Gives the long line to the meter, once.
static TELLING: std::sync::Once = std::sync::Once::new();

/// The table of `place`, locked.
fn lock(place: Place) -> MutexGuard<'static, Table<ID3D12Heap>> {
    TABLES[place as usize]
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

/// A piece for a buffer of `size` bytes in `place` on `host` and the heap
/// it lies in: from the fullest heap with room, else from a heap made for
/// it with no lock of the table held, by one thread of each memory at a
/// time: one finding no room takes its memory's maker lock and looks again
/// once it holds it, as the thread before it may have made a heap with
/// room, and makes one only when there is still none, so a burst makes the
/// heaps it needs one after another rather than one on every thread that
/// found the last one full. None past 32 MiB, in a refused memory, for a
/// device other than the run's host, whose heaps the tables hold, or when
/// no heap has room and none is made.
pub fn take(host: &Host, place: Place, size: u64) -> Option<(Cut, ID3D12Heap)> {
    let len = piece_len(size)?;
    if !crate::host::made().is_some_and(|made| std::ptr::eq(made, host)) {
        return None;
    }
    let finished = host.finished();
    let (found, gone, may_make) = {
        let mut table = lock(place);
        if table.refused {
            return None;
        }
        let gone = table.rest(finished);
        let found = table.cut(place, len);
        (found, gone, now_ms() >= table.retry_at)
    };
    let_go(gone);
    if found.is_some() || !may_make {
        return found;
    }
    let _making = MAKERS[place as usize]
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    {
        let mut table = lock(place);
        if let Some(found) = table.cut(place, len) {
            return Some(found);
        }
        if table.refused || now_ms() < table.retry_at {
            return None;
        }
    }
    let Some(heap) = make(host, place) else {
        lock(place).retry_at = now_ms() + RETRY_MS;
        return None;
    };
    let mut table = lock(place);
    let at = table.add(heap);
    table
        .cut_in(place, at, len)
        .or_else(|| table.cut(place, len))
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
        lock(cut.place).give(cut, until);
    });
    if super::tag::hold(buffer, &KEY, then) {
        return true;
    }
    lock(cut.place).put_back(cut);
    false
}

/// Takes back `cut`, which the device refused to place a buffer at, and
/// keeps its memory refused from now on, its buffers committed again.
pub fn refuse(cut: Cut) {
    let refused = COUNTS[2].fetch_add(1, Ordering::Relaxed) + 1;
    lock(cut.place).refuse(cut);
    crate::failure::note(format!(
        "a buffer could not be placed in a heap of {} memory; its buffers are committed from now on",
        cut.place.name()
    ));
    tracing::warn!(target: "d3d12", place = cut.place.name(), refused, "a buffer could not be placed in a kept heap; that memory's buffers are committed from now on");
}

/// Joins the resting pieces the card on `host` is done with, and lets go
/// of the empty heaps past one in each memory, every empty heap of the
/// card's own while its use stands past the kept textures' target, `over`,
/// and every empty heap of the PC's memory while the PC is `short` of it,
/// as the sweep does once a second; a table another thread holds is left
/// for the next.
pub fn sweep(host: &Host, (over, short): (bool, bool)) {
    let finished = host.finished();
    for place in ALL {
        let spares = if (over && place == Place::Card) || (short && place != Place::Card) {
            0
        } else {
            SPARES
        };
        let gone = match TABLES[place as usize].try_lock() {
            Ok(mut table) => table.rest_keeping(finished, spares),
            Err(_) => Vec::new(),
        };
        let_go(gone);
    }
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

/// What the table of `place` holds.
pub fn figures(place: Place) -> Figures {
    lock(place).figures()
}

/// Heaps made and let go so far, buffers the device refused to place, and
/// pieces that rested behind a submission published and not yet
/// signalled.
pub fn counts() -> [u64; 4] {
    COUNTS.each_ref().map(|count| count.load(Ordering::Relaxed))
}

/// A heap of 128 MiB of `place` on `host` for buffers only, made resident
/// with the card's mappings waited for, as the buffers placed in it may be
/// named once they are; none, warned of, when the device refuses it. It is
/// asked for not zeroed, as every buffer cut from it is written before it
/// is read, so memory the process gave back is used again without being
/// cleared; a device that refuses that is asked for zeroed heaps from then
/// on.
fn make(host: &Host, place: Place) -> Option<ID3D12Heap> {
    let device = host.device();
    let zeroed = ZEROED.load(Ordering::Relaxed);
    let flags = if zeroed {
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
    if created.is_err() && !zeroed && host.removed().is_none() {
        ZEROED.store(true, Ordering::Relaxed);
        tracing::info!(target: "d3d12", place = place.name(), "the device makes no heap left unzeroed: heaps for buffers are zeroed from now on");
        return make(host, place);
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
    if let Some(heap) = &heap {
        crate::removal::name(heap, || {
            format!(
                "Ravana's heap {made} of 128 MiB of {} memory for buffers",
                place.name()
            )
        });
    }
    if made.is_power_of_two() {
        tracing::info!(target: "d3d12", made, place = place.name(), "heaps made for buffers");
    }
    TELLING.call_once(|| crate::output::meter::add_speaker(speak));
    heap
}

/// Says on the meter's longer lines what each memory's heaps hold, with the
/// heaps made and let go so far and the pieces that rested behind a
/// submission published and not yet signalled; a table another thread
/// holds is skipped.
fn speak(_frames: u64, long: bool) {
    if !long {
        return;
    }
    let rows: Vec<String> = ALL
        .iter()
        .filter_map(|&place| {
            let figures = TABLES[place as usize].try_lock().ok()?.figures();
            (figures.heaps > 0).then(|| {
                format!(
                    "{}: heaps {} held_mib {} resting_mib {} free_mib {}",
                    place.name(),
                    figures.heaps,
                    figures.held >> 20,
                    figures.resting >> 20,
                    figures.free >> 20
                )
            })
        })
        .collect();
    let [made, gone, refused, behind] = counts();
    tracing::info!(target: "d3d12", made, gone, refused, behind, heaps = %rows.join("; "), "heaps buffers are cut from");
}

#[cfg(test)]
mod tests;
