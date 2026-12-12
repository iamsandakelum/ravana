//! Title memory by address, spec 02 3.7 at its plainest: translated
//! programs that read title memory through raw 40-bit addresses look each
//! 64 KiB page up in a directory the card reads, an entry naming a copy
//! of title memory by its number and where the page lies in it, and read
//! the copy through a raw view in a run of 4,096 slots of the bound view
//! heap, the number after the run's first slot. A page found nowhere is
//! read as zeros, and its number goes into the fault buffer, from which
//! once a frame the page is given a place for the frames after. A page's
//! place is the copy of the buffer object holding it, or else the window
//! of title memory around it. Stores by address reach a window, where
//! they stay on the card, and a title buffer only once a program that
//! stores by address was given it as a written root view, spec 02 3.7.10;
//! until then a buffer's entries are read-only and its stores dropped. A
//! buffer of at most 256 KiB opened so comes back to title memory as
//! shaders' writes do. The directory lives in the card's own memory the
//! processor maps, where the card has such memory, unless
//! `RAVANA_DIRECTORY_ON_CARD=0`, and the processor reads a copy of its
//! own, as reading the card's memory back crosses the bus too; otherwise
//! it lives in upload memory, the PC's, which every read of a program
//! crosses the bus for. A call whose readying asks nothing new of the
//! directory binds what the last readying on its thread bound for the same
//! view heap in the same frame, while no copy was numbered since, with no
//! lock; the fed heap's whole pages, which the directory places all at once,
//! are known placed with no lock.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use ravana_core::switches::{Flag, Rule};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_UAV, D3D12_BUFFER_UAV_FLAG_RAW, D3D12_UAV_DIMENSION_BUFFER,
    D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS;

use super::copy::Copy;
use super::factory::{self, Buffer, Kind};
use crate::descriptor::pc::PcHeap;
use crate::host::Host;
use crate::list::host::HostList;

/// The bytes of a page.
pub const PAGE: u64 = 64 << 10;

/// Directory entries: the pages below 128 GiB.
pub const ENTRIES: u64 = 1 << 21;

/// Copies numbered at most.
pub const COPIES: usize = 4095;

/// Dwords of the fault buffer.
pub const FAULTS: usize = 4096;

/// Bytes of the fault buffer.
const FAULT_BYTES: u64 = 4096 * 4;

/// Slots of the run of raw copy views in a view heap.
pub const RUN: u32 = 4096;

/// The bit of an entry's first dword that drops stores by address.
pub const READ_ONLY: u32 = 1 << 31;

/// The first page given a place: pages below 4 GiB never are.
const LOWEST_PAGE: u64 = 0x1_0000;

/// The directory's last page, never given a place: programs read pages
/// past the directory there, so its entry stays empty and they read
/// zeros.
const LAST_PAGE: u64 = ENTRIES - 1;

/// What a program prepared from a root view reads: 64 KiB.
const READ_REACH: u64 = 64 << 10;

/// What a program that stores by address prepared from a root view
/// reads: 256 KiB.
const BUILD_REACH: u64 = 256 << 10;

/// What a program that stores by address prepared from a root view it
/// stores to outside buffer objects reaches: 4 MiB.
const WRITTEN_REACH: u64 = 4 << 20;

/// Pages given places from faults in one frame at most.
const FAULTS_PER_FRAME: usize = 128;

/// Pages given places from faults in all at most, spec 02 3.7.6: a ray in
/// a structure that is not right goes anywhere, and with no bound the
/// faults would take every page there is in the first seconds.
const FAULTS_IN_ALL: usize = 2048;

/// The largest title buffer whose stores by address come back: 256 KiB.
const BACK: u64 = 256 << 10;

/// How a draw or dispatch uses title memory by address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Use {
    /// It reads.
    Reads,
    /// It stores by address as well, and is readied as the builder is.
    Writes,
    /// It is the ray-tracing structure builder.
    Builds,
}

/// What the binder hands over for a stage that reads title memory by
/// address.
#[derive(Debug, Clone, Copy)]
pub struct ReadyInputs<'a> {
    /// The title addresses of every root view the stage reads; 0 for none.
    pub roots: &'a [u64],
    /// The root unordered views it may store to.
    pub written: &'a [u64],
    /// Each root constant slot's dwords.
    pub constants: &'a [&'a [u32]],
    /// The title addresses of the buffer views its user words name.
    pub views: &'a [u64],
    /// The title memory, address and bytes, of the constant buffers its
    /// tables' lists give by address, of the lists made for the call.
    pub ranges: &'a [(u64, u64)],
    /// How it uses title memory.
    pub used: Use,
    /// A dispatch's thread-group size; zeros for draws.
    pub group: [u32; 3],
}

/// What the binder binds for such a stage: the directory as root view
/// `t254` of space 1, the fault buffer as root view `u253`, and the slot
/// of the run's null view in the user words that ask for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ready {
    /// The directory's card address.
    pub directory: u64,
    /// The fault buffer's card address.
    pub faults: u64,
    /// The run's first slot in the view heap.
    pub slot_base: u32,
}

/// Whether the directory lives in the card's own memory the processor
/// maps, the processor reading a copy of its own:
/// `RAVANA_DIRECTORY_ON_CARD`, on unless 0.
static DIRECTORY_ON_CARD: Flag = Flag::new("RAVANA_DIRECTORY_ON_CARD", Rule::OnUnlessZero);

/// The directory: two dwords a page in memory the card reads, the
/// processor writing it, and with it in the card's memory the processor's
/// own copy of every entry, which it reads instead.
#[derive(Debug)]
struct Directory {
    /// The card's directory.
    buffer: Buffer,
    /// The processor's copy, when the card's directory is in the card's
    /// memory.
    kept: Option<Box<[AtomicU64]>>,
}

impl Directory {
    /// A directory on `host`, zeroed: in the card's memory the processor
    /// maps, with a copy of the processor's own, when `on_card` and the
    /// card has such memory, else in upload memory; none when the host
    /// gives no memory.
    fn make(host: &Host, on_card: bool) -> Option<Self> {
        let carded = (on_card && host.card_mapped())
            .then(|| factory::make(host, Kind::CardMapped, ENTRIES * 8))
            .flatten()
            .filter(|buffer| buffer.cpu != 0);
        let kept = carded
            .is_some()
            .then(|| (0..ENTRIES).map(|_| AtomicU64::new(0)).collect());
        let buffer = match carded {
            Some(buffer) => buffer,
            None => factory::make(host, Kind::Upload, ENTRIES * 8)?,
        };
        zeroed(&buffer);
        Some(Self { buffer, kept })
    }

    /// Whether it lives in the card's memory.
    const fn on_card(&self) -> bool {
        self.kept.is_some()
    }

    /// Page `page`'s eight bytes, as the processor knows them: from its
    /// own copy when it keeps one, else read where the card reads them; 0
    /// past the directory.
    fn eight(&self, page: u64) -> u64 {
        let Ok(index) = usize::try_from(page) else {
            return 0;
        };
        if page >= ENTRIES {
            return 0;
        }
        if let Some(kept) = &self.kept {
            return kept
                .get(index)
                .map_or(0, |entry| entry.load(Ordering::Relaxed));
        }
        let at = self.buffer.cpu + index * 8;
        unsafe { std::ptr::with_exposed_provenance::<u64>(at).read_volatile() }
    }

    /// Writes page `page`'s entry where the card reads it, [`store_entry`],
    /// and in the processor's copy when it keeps one; nothing past the
    /// directory.
    fn write(&self, page: u64, value: u32, offset: u32) {
        let Ok(index) = usize::try_from(page) else {
            return;
        };
        if page >= ENTRIES {
            return;
        }
        if let Some(entry) = self.kept.as_ref().and_then(|kept| kept.get(index)) {
            entry.store(both_halves(value, offset), Ordering::Relaxed);
        }
        unsafe { store_entry(self.buffer.cpu + index * 8, value, offset) };
    }
}

/// Zeroes the bytes of `buffer` the processor reaches.
fn zeroed(buffer: &Buffer) {
    if buffer.cpu == 0 {
        return;
    }
    let bytes = usize::try_from(buffer.size).unwrap_or(0);
    unsafe {
        std::ptr::write_bytes(
            std::ptr::with_exposed_provenance_mut::<u8>(buffer.cpu),
            0,
            bytes,
        );
    };
}

/// The state, made at first use.
#[derive(Debug)]
struct State {
    /// The directory.
    directory: Directory,
    /// The fault buffer the card writes and the processor reads.
    faults: Buffer,
    /// The numbered copies; copy `n` has directory value `n + 1`.
    numbered: Vec<Arc<Copy>>,
    /// Numbers by copy serial.
    numbers: HashMap<u64, u32>,
    /// Per view heap: the heap, its run's first slot and the copies whose
    /// views are written there.
    runs: Vec<(Arc<PcHeap>, u32, usize)>,
    /// The frame faults were last taken in.
    frame: u64,
    /// The serials of the title buffers' copies open to stores by address.
    open: std::collections::HashSet<u64>,
    /// Pages given places from faults so far.
    faulted: usize,
}

/// Where the state stands.
#[derive(Debug)]
enum Standing {
    /// Not asked for yet.
    Unmade,
    /// Made.
    Made(Box<State>),
    /// Refused when first asked for, and never tried again.
    Refused,
}

/// The state.
static STATE: LazyLock<Mutex<Standing>> = LazyLock::new(|| Mutex::new(Standing::Unmade));

/// Whether a state that could not be made was said.
static REFUSED_SAID: AtomicBool = AtomicBool::new(false);

/// The copies numbered so far, read with no lock.
static NUMBERED: AtomicUsize = AtomicUsize::new(0);

/// The whole pages of the fed heap's copy the directory gives places,
/// the first and the one past the last; 0 and 0 before any.
static FED_PAGES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

thread_local! {
    /// The last readying this thread made under the lock: the view heap's
    /// address, what it bound, the copies numbered then and the frame.
    static QUIET: Cell<Option<(usize, Ready, usize, u64)>> = const { Cell::new(None) };
}

/// Whether a run a view heap had no room for was said.
static NO_RUN_SAID: AtomicBool = AtomicBool::new(false);

/// The directory value of page `page` as `state` holds it: copy number
/// plus 1 and the read-only bit, 0 for none.
fn entry(state: &State, page: u64) -> u32 {
    halves(state.directory.eight(page)).0
}

/// Writes page `page`'s entry, [`Directory::write`].
fn write_entry(state: &State, page: u64, value: u32, offset: u32) {
    state.directory.write(page, value, offset);
}

/// The two dwords of an entry, its value and the page's offset in the
/// copy, as the eight bytes of one store: the value in the low half, read
/// first, the offset in the high half.
fn both_halves(value: u32, offset: u32) -> u64 {
    (u64::from(offset) << 32) | u64::from(value)
}

/// Stores the entry at `at`, `value` and `offset`, as one aligned 64-bit
/// store: the directory's memory combines the processor's writes and
/// sends them in no set order, so of two dword stores a program could see
/// the value before the offset, and reads the wrong place of the copy;
/// with one store it sees both or neither.
///
/// # Safety
///
/// `at` is eight-byte aligned, writable for eight bytes.
unsafe fn store_entry(at: usize, value: u32, offset: u32) {
    let both = both_halves(value, offset);
    unsafe { std::ptr::with_exposed_provenance_mut::<u64>(at).write_volatile(both) };
}

/// Makes the state on `host`: the directory, [`Directory::make`], in the
/// card's memory unless `RAVANA_DIRECTORY_ON_CARD=0`, where the card has it,
/// and the fault buffer in memory the card writes and the processor
/// reads, both zeroed; none, said once, when the host gives no memory.
fn make(host: &Host) -> Option<State> {
    let made = Directory::make(host, DIRECTORY_ON_CARD.on()).and_then(|directory| {
        let faults = factory::make(host, Kind::Shared, FAULT_BYTES)?;
        Some((directory, faults))
    });
    let Some((directory, faults)) = made else {
        if !REFUSED_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", "no memory for the directory of title memory by address: programs reading by address are dropped");
        }
        return None;
    };
    zeroed(&faults);
    tracing::info!(target: "d3d12", entries = ENTRIES, on_card = directory.on_card(), "title memory by address is set up, its directory in the card's memory or the PC's");
    Some(State {
        directory,
        faults,
        numbered: Vec::new(),
        numbers: HashMap::new(),
        runs: Vec::new(),
        frame: u64::MAX,
        open: std::collections::HashSet::new(),
        faulted: 0,
    })
}

/// The number of `copy`, given one now if it has none; none once 4,095
/// copies are numbered.
fn number(state: &mut State, copy: &Arc<Copy>) -> Option<u32> {
    if let Some(&known) = state.numbers.get(&copy.serial()) {
        return Some(known);
    }
    if state.numbered.len() >= COPIES {
        return None;
    }
    let number = u32::try_from(state.numbered.len()).ok()?;
    state.numbered.push(Arc::clone(copy));
    state.numbers.insert(copy.serial(), number);
    NUMBERED.store(state.numbered.len(), Ordering::Release);
    Some(number)
}

/// Gives page `page` a place, spec 02 3.7.3 at its plainest: the copy of
/// the buffer object holding it, or else the window around it, numbered,
/// with read-only entries written for every whole page of the copy that
/// has none. The copy; none below 4 GiB, at the directory's last page or
/// past it, for memory that is not title memory, or once every number is
/// taken.
fn map(state: &mut State, host: &Host, page: u64) -> Option<Arc<Copy>> {
    if !(LOWEST_PAGE..LAST_PAGE).contains(&page) {
        return None;
    }
    let known = entry(state, page) & !READ_ONLY;
    if known != 0 {
        return state
            .numbered
            .get(usize::try_from(known - 1).ok()?)
            .cloned();
    }
    let address = page * PAGE;
    if !title_memory(usize::try_from(address).ok()?, usize::try_from(PAGE).ok()?) {
        return None;
    }
    let copy = super::table::find(host, address, PAGE)?;
    if copy.is_window() {
        copy.keep_stores();
    }
    let number = number(state, &copy)?;
    let value = (number + 1) | guard(state, &copy);
    let (start, length) = copy.range();
    let first = start.div_ceil(PAGE);
    let end = (start + length) / PAGE;
    for whole in first.max(LOWEST_PAGE)..end.min(LAST_PAGE) {
        if entry(state, whole) == 0 {
            let offset = u32::try_from(whole * PAGE - start).unwrap_or(0);
            write_entry(state, whole, value, offset);
        }
    }
    if super::feed::is_fed(&copy) {
        FED_PAGES[0].store(first.max(LOWEST_PAGE), Ordering::Release);
        FED_PAGES[1].store(end.min(LAST_PAGE), Ordering::Release);
    }
    if entry(state, page) == 0
        && let Some(offset) = address
            .checked_sub(start)
            .and_then(|offset| u32::try_from(offset).ok())
    {
        write_entry(state, page, value, offset);
    }
    Some(copy)
}

/// Whether `[at, at + len)` is memory the title mapped that the write log
/// watches: a pointer a program reads by address, or a constant taken for
/// one, may name anything, and only the title's own memory is given a
/// place; Ravana's memory and the rest read as zeros. Memory a book view
/// shows counts though Windows holds only a placeholder there until the
/// title's processor touches it, as the spec's directory takes its book
/// views for committed memory.
fn title_memory(at: usize, len: usize) -> bool {
    let _caller = ravana_watch::ask::asking_for("address");
    ravana_watch::hooks::mapped(at, len)
        && ravana_watch::ask::query(at, at.saturating_add(len), true, &mut Vec::new()).is_some()
}

/// The bit `copy`'s entries carry: none for a window or a title buffer's
/// copy open to stores by address, the read-only bit for any other.
fn guard(state: &State, copy: &Copy) -> u32 {
    if copy.is_window() || state.open.contains(&copy.serial()) {
        0
    } else {
        READ_ONLY
    }
}

/// Opens the title buffer holding title `address` to stores by address,
/// spec 02 3.7.5 step 8.2 and 3.7.10: the copy of each page of it given a
/// place, and a title buffer's copy written into every entry of its whole
/// pages without the read-only bit; for a buffer of at most 256 KiB each
/// part in its page's copy, a window's for a buffer smaller than its
/// page, asked of `list` to be brought up to date at submission and
/// declared written by shaders, so what is stored comes back. Nothing
/// outside buffer objects, whose windows take stores already.
fn open(state: &mut State, host: &Host, list: &mut HostList, address: u64) {
    let Some((start, end, _)) = super::table::containing(address, 1) else {
        return;
    };
    let back = end - start <= BACK;
    let until = if back { end } else { address + 1 };
    let mut page = if back { start } else { address } / PAGE;
    while page * PAGE < until {
        let Some(copy) = map(state, host, page) else {
            return;
        };
        if !copy.is_window() && state.open.insert(copy.serial()) {
            unlock(state, &copy);
            if !back {
                copy.keep_stores();
            }
            tracing::debug!(target: "d3d12", start = format_args!("{start:#x}"), bytes = end - start, "a title buffer opened to stores by address");
        }
        if back {
            let from = (page * PAGE).max(start);
            let to = ((page + 1) * PAGE).min(end);
            list.refresh(&copy, from, to - from);
            list.declare_written(&copy, from, to - from);
        }
        page += 1;
    }
}

/// Writes every entry of `copy`'s whole pages that names it without the
/// read-only bit.
fn unlock(state: &State, copy: &Copy) {
    let Some(&number) = state.numbers.get(&copy.serial()) else {
        return;
    };
    let (from, length) = copy.range();
    for whole in from.div_ceil(PAGE).max(LOWEST_PAGE)..((from + length) / PAGE).min(LAST_PAGE) {
        if entry(state, whole) & !READ_ONLY == number + 1 {
            let offset = u32::try_from(whole * PAGE - from).unwrap_or(0);
            write_entry(state, whole, number + 1, offset);
        }
    }
}

/// Gives places to the pages of `[address, address + length)` from the
/// first on until one cannot be placed, and asks `list` to bring what
/// they hold of the range up to date at submission.
fn prepare(state: &mut State, host: &Host, list: &mut HostList, address: u64, length: u64) {
    let end = address.saturating_add(length.max(1));
    let mut page = address / PAGE;
    while page * PAGE < end {
        let Some(copy) = map(state, host, page) else {
            return;
        };
        let from = (page * PAGE).max(address);
        let to = ((page + 1) * PAGE).min(end);
        list.refresh(&copy, from, to - from);
        page += 1;
    }
}

/// Once a frame, spec 02 3.7.6: the pages programs found no place for,
/// taken from the fault buffer and cleared there, each given a place and
/// brought up to date at once, at most 128 a frame and 2,048 in all; a
/// page already placed counts toward neither.
fn take_faults(state: &mut State, host: &Host) {
    let frame = crate::queue::presents();
    if state.frame == frame || state.faults.cpu == 0 {
        return;
    }
    state.frame = frame;
    let mut pages = Vec::new();
    for index in 1..FAULTS {
        let at = state.faults.cpu + index * 4;
        let slot = std::ptr::with_exposed_provenance_mut::<u32>(at);
        let page = unsafe { slot.read_volatile() };
        if page != 0 {
            unsafe { slot.write_volatile(0) };
            pages.push(u64::from(page));
        }
    }
    pages.sort_unstable();
    pages.dedup();
    let taken = pages.len();
    let chosen = to_place(
        &pages,
        |page| entry(state, page) & !READ_ONLY != 0,
        state.faulted,
    );
    for page in chosen {
        let placed = entry(state, page) & !READ_ONLY != 0;
        if let Some(copy) = map(state, host, page) {
            state.faulted += usize::from(!placed);
            copy.refresh(page * PAGE, PAGE);
        }
    }
    if taken > 0 {
        tracing::debug!(target: "d3d12", pages = taken, frame, "pages read by address had no place: given places for the frames after");
    }
}

/// The pages of `pages`, in order, a frame's faults go on to, spec 02
/// 3.7.6, `faulted` pages having been given places before: those already
/// `placed`, which only come up to date, and up to 128 others, while
/// fewer than 2,048 have been given places in all.
fn to_place(pages: &[u64], placed: impl Fn(u64) -> bool, faulted: usize) -> Vec<u64> {
    let mut chosen = Vec::new();
    let mut made = 0;
    for &page in pages {
        if placed(page) {
            chosen.push(page);
        } else if made < FAULTS_PER_FRAME && faulted + made < FAULTS_IN_ALL {
            made += 1;
            chosen.push(page);
        }
    }
    chosen
}

/// A raw view of 32-bit words over `length` bytes from byte `at` of a
/// buffer, a multiple of 16, or the null raw view for none.
fn raw_view(at: u64, length: u64) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_TYPELESS,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                FirstElement: at / 4,
                NumElements: u32::try_from(length / 4).unwrap_or(u32::MAX).max(1),
                StructureByteStride: 0,
                CounterOffsetInBytes: 0,
                Flags: D3D12_BUFFER_UAV_FLAG_RAW,
            },
        },
    }
}

/// The first slot of `heap`'s run, spec 02 3.7.5 step 9: on first use
/// 4,096 scratch slots taken for good and made null raw views, then a raw
/// view written for every copy numbered since, the copy numbered `n` at
/// slot `n + 1`; none, said once, when the heap has no room for a run.
fn run(state: &mut State, host: &Host, heap: &Arc<PcHeap>) -> Option<u32> {
    let device = host.device();
    let index = if let Some(index) = state
        .runs
        .iter()
        .position(|(known, _, _)| Arc::ptr_eq(known, heap))
    {
        index
    } else {
        let Some(base) = heap.take(RUN) else {
            if !NO_RUN_SAID.swap(true, Ordering::Relaxed) {
                tracing::warn!(target: "d3d12", "a view heap has no room for the views of title memory by address: programs reading by address are dropped");
            }
            return None;
        };
        let null = raw_view(0, 4);
        for slot in base..base + RUN {
            let described = Some(&raw const null);
            unsafe { device.CreateUnorderedAccessView(None, None, described, heap.cpu(slot)) };
        }
        state.runs.push((Arc::clone(heap), base, 0));
        state.runs.len() - 1
    };
    let (_, base, written) = state.runs[index].clone();
    for (number, copy) in state.numbered.iter().enumerate().skip(written) {
        let buffer = copy.shader_buffer();
        let (_, length) = copy.range();
        let view = raw_view(buffer.at, length);
        let slot = base + 1 + u32::try_from(number).ok()?;
        let described = Some(&raw const view);
        unsafe {
            device.CreateUnorderedAccessView(&buffer.resource, None, described, heap.cpu(slot));
        }
    }
    state.runs[index].2 = state.numbered.len();
    Some(base)
}

/// The 40-bit addresses in a slot's root constants: a pair of dwords, the
/// low at least 64 KiB in and the high from 1 to 31; for a program that
/// `builds`, storing by address, also a single dword in `[0x0100_0000,
/// 0x2000_0000)`, an address in 256-byte units.
pub fn constant_addresses(constants: &[u32], builds: bool) -> Vec<u64> {
    let mut found: Vec<u64> = constants
        .windows(2)
        .filter(|pair| pair[0] >= 0x1_0000 && (1..=31).contains(&pair[1]))
        .map(|pair| u64::from(pair[1]) << 32 | u64::from(pair[0]))
        .collect();
    if builds {
        found.extend(
            constants
                .iter()
                .filter(|&&word| (0x0100_0000..0x2000_0000).contains(&word))
                .map(|&word| u64::from(word) << 8),
        );
    }
    found
}

/// What a program of `used` prepared from a root view reads, and whether
/// single dwords of its constants count as addresses: 64 KiB and not for
/// one that only reads; 256 KiB and so for one that stores by address,
/// the builder or any other.
pub const fn reach_of(used: Use) -> (u64, bool) {
    match used {
        Use::Reads => (READ_REACH, false),
        Use::Writes | Use::Builds => (BUILD_REACH, true),
    }
}

/// Readies a draw or dispatch of `list` whose program reads title memory
/// by address, spec 02 3.7.5 at its plainest: the state made at first
/// use, the faults taken once a frame, the pages that root constants,
/// root views and the views of user words name given places and brought
/// up to date at submission (a constant's own page, 64 KiB from each view
/// and as [`reach_of`] says from root views, 4 MiB from a view a program
/// that stores by address stores to outside buffer objects, and the bytes
/// of each constant buffer the tables' lists give by address), and the run
/// of copy views in `heap` written. What to bind; none when the state or
/// the run cannot be had, and the call is then dropped.
pub fn ready(
    host: &Host,
    list: &mut HostList,
    heap: &Arc<PcHeap>,
    inputs: &ReadyInputs<'_>,
) -> Option<Ready> {
    let frame = crate::queue::presents();
    let at = Arc::as_ptr(heap).addr();
    if quiet(inputs)
        && let Some((seen_at, ready, numbered, seen)) = QUIET.get()
        && (seen_at, seen, numbered) == (at, frame, NUMBERED.load(Ordering::Acquire))
    {
        return Some(ready);
    }
    let mut held = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    if matches!(*held, Standing::Unmade) {
        *held = make(host).map_or(Standing::Refused, |state| Standing::Made(Box::new(state)));
    }
    let Standing::Made(state) = &mut *held else {
        return None;
    };
    take_faults(state, host);
    let (reach, builds) = reach_of(inputs.used);
    if builds {
        for &address in inputs.written {
            if address >= LOWEST_PAGE * PAGE {
                open(state, host, list, address);
                if super::table::containing(address, 1).is_none() {
                    prepare(state, host, list, address, WRITTEN_REACH);
                }
            }
        }
    }
    for constants in inputs.constants {
        for address in constant_addresses(constants, builds) {
            prepare(state, host, list, address, 1);
        }
    }
    for &address in inputs.roots.iter().chain(inputs.written) {
        if address >= LOWEST_PAGE * PAGE {
            prepare(state, host, list, address, reach);
        }
    }
    for &address in inputs.views {
        if address >= LOWEST_PAGE * PAGE {
            prepare(state, host, list, address, READ_REACH);
        }
    }
    for &(address, bytes) in inputs.ranges {
        if address >= LOWEST_PAGE * PAGE {
            prepare(state, host, list, address, bytes);
        }
    }
    let slot_base = run(state, host, heap)?;
    let ready = Ready {
        directory: state.directory.buffer.gpu,
        faults: state.faults.gpu,
        slot_base,
    };
    QUIET.set(Some((at, ready, state.numbered.len(), frame)));
    Some(ready)
}

/// Whether readying `inputs` asks nothing of the directory: no constant
/// buffer of the tables' lists, no view of user words, no root view of
/// title memory, no root view to store to and no address among the root
/// constants. Such a call binds what the last readying on its thread bound
/// for the same view heap in the same frame, while no copy was numbered
/// since, with no lock.
fn quiet(inputs: &ReadyInputs<'_>) -> bool {
    let (_, builds) = reach_of(inputs.used);
    inputs.ranges.is_empty()
        && inputs.views.is_empty()
        && inputs.written.is_empty()
        && inputs
            .roots
            .iter()
            .all(|&address| address < LOWEST_PAGE * PAGE)
        && inputs
            .constants
            .iter()
            .all(|constants| constant_addresses(constants, builds).is_empty())
}

/// Whether the directory gives the `bytes` of title memory at `address`
/// their places as whole pages of the fed heap's copy, which it places all
/// at once, with no lock.
pub fn fed_placed(address: u64, bytes: u64) -> bool {
    let (first, end) = (
        FED_PAGES[0].load(Ordering::Acquire),
        FED_PAGES[1].load(Ordering::Acquire),
    );
    let last = address.saturating_add(bytes.max(1) - 1) / PAGE;
    first <= address / PAGE && last < end
}

/// The copies numbered so far.
pub fn numbered() -> usize {
    match &*STATE.lock().unwrap_or_else(PoisonError::into_inner) {
        Standing::Made(state) => state.numbered.len(),
        Standing::Unmade | Standing::Refused => 0,
    }
}

/// The directory entry of page `page`: its value, the copy's number plus
/// 1 with the read-only bit, and the page's offset in the copy; none
/// before the state is made or past the directory.
pub fn entry_at(page: u64) -> Option<(u32, u32)> {
    let held = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let Standing::Made(state) = &*held else {
        return None;
    };
    if page >= ENTRIES {
        return None;
    }
    Some(halves(state.directory.eight(page)))
}

/// An entry's eight bytes as its value and offset.
fn halves(both: u64) -> (u32, u32) {
    let value = u32::try_from(both & u64::from(u32::MAX)).unwrap_or(0);
    let offset = u32::try_from(both >> 32).unwrap_or(0);
    (value, offset)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex, PoisonError};

    use ravana_sys::section::Section;
    use ravana_sys::vm::{self, Placement};
    use ravana_watch::hooks::{self, BookHooks};
    use ravana_watch::{mapping, notices, views};

    use super::{
        Directory, Kind, LAST_PAGE, LOWEST_PAGE, READ_ONLY, both_halves, factory, halves,
        store_entry, title_memory, to_place,
    };
    use crate::list::handoff::{Run, Side};
    use crate::list::host::HostList;

    /// An entry goes into the directory as one eight-byte store, its value
    /// in the low half where programs read it first and the page's offset
    /// in the high half, the entries beside it untouched; read back, it
    /// gives the two again.
    #[test]
    fn entries_are_one_store() {
        let mut directory = [u64::MAX; 3];
        let at = directory[1..].as_mut_ptr().expose_provenance();
        unsafe { store_entry(at, 0x8000_0007, 0x0002_0000) };
        assert_eq!(directory, [u64::MAX, 0x0002_0000_8000_0007, u64::MAX]);
        assert_eq!(both_halves(0x8000_0007, 0x0002_0000), directory[1]);
        assert_eq!(halves(directory[1]), (0x8000_0007, 0x0002_0000));
    }

    /// On the card, with the debug layer when asked: a directory in the
    /// card's memory the processor maps, where the card has it, tells the
    /// processor, from its own copy, and the card, from its memory, the
    /// same entries, written and one written again, the card's copied out
    /// eight bytes each; the processor's reads never look at the card's
    /// memory.
    #[test]
    fn directories_in_card_memory_read_alike() {
        let _turn = crate::tests::host::CARD
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let Some(host) = crate::host::host() else {
            return;
        };
        let Some(directory) = Directory::make(host, true) else {
            return;
        };
        let pages = [LOWEST_PAGE, LOWEST_PAGE + 1, 0x3_0000, LAST_PAGE - 1];
        for (number, &page) in (1_u32..).zip(&pages) {
            directory.write(page, number, number << 16);
        }
        directory.write(pages[1], 9 | READ_ONLY, 0x4_0000);
        let wanted: Vec<u64> = pages.iter().map(|&page| directory.eight(page)).collect();
        assert_eq!(
            wanted,
            [
                both_halves(1, 1 << 16),
                both_halves(9 | READ_ONLY, 0x4_0000),
                both_halves(3, 3 << 16),
                both_halves(4, 4 << 16),
            ]
        );
        let bytes = u64::try_from(pages.len() * 8).unwrap();
        let out = factory::make(host, Kind::ReadBack, bytes).unwrap();
        let mut list = HostList::fresh(host).unwrap();
        for (slot, &page) in (0_u64..).zip(&pages) {
            unsafe {
                list.list().CopyBufferRegion(
                    &out.resource,
                    slot * 8,
                    &directory.buffer.resource,
                    page * 8,
                    8,
                );
            };
        }
        assert!(list.close().is_ok());
        Run {
            sides: vec![Side {
                host: list,
                uploads: Vec::new(),
            }],
            order: vec![0],
        }
        .run(host);
        let read: Vec<u64> = (0..pages.len())
            .map(|slot| unsafe {
                std::ptr::with_exposed_provenance::<u64>(out.cpu + slot * 8).read_volatile()
            })
            .collect();
        assert_eq!(read, wanted);
        if directory.on_card() {
            let at = directory.buffer.cpu + usize::try_from(pages[3] * 8).unwrap();
            unsafe { store_entry(at, 0xDEAD, 0xBEEF) };
            assert_eq!(directory.eight(pages[3]), wanted[3]);
        }
        assert_eq!(crate::removal::layer_messages(host.device()), None);
    }

    /// The book views the test below keeps, as the platform's books would:
    /// start and bytes.
    static BOOK_VIEWS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

    /// The parts of `[at, at + len)` the test's book views show.
    fn book_runs(at: usize, len: usize, out: &mut Vec<(usize, usize)>) {
        let end = at.saturating_add(len);
        let views = BOOK_VIEWS.lock().unwrap_or_else(PoisonError::into_inner);
        for &(start, bytes) in views.iter() {
            let (from, to) = (at.max(start), end.min(start + bytes));
            if from < to {
                out.push((from, to));
            }
        }
    }

    /// Only committed memory the write log watches is title memory: a
    /// write-watched page is, the same page committed without the watch is
    /// not, nor is memory only reserved.
    #[test]
    fn title_memory_is_watched_and_committed() {
        let page = 64 << 10;
        let make = |kind: u32| vm::allocate(None, page, kind, 0x04, Placement::ANYWHERE).unwrap();
        let watched = make(0x20_3000);
        let plain = make(0x3000);
        let reserved = make(0x2000);
        let found = [watched, plain, reserved].map(|at| title_memory(at, page));
        for at in [watched, plain, reserved] {
            unsafe { vm::free(at, 0, 0x8000) }.unwrap();
        }
        assert_eq!(found, [true, false, false]);
    }

    /// Memory shown only by a book view gets a place, though Windows holds
    /// only a placeholder there, as the spec's directory takes book views
    /// for committed memory; a placeholder no view shows gets none.
    #[test]
    fn book_views_get_a_place() {
        let page = 64 << 10;
        hooks::install_books(BookHooks {
            make_real: |_, _| false,
            make_real_for_fault: |_, _| false,
            read: |_, _| 0,
            runs: book_runs,
        });
        let section = 1 << 42;
        views::section_made(section, Arc::new(Section::new(page).unwrap()), true);
        let high = Placement {
            lowest: 1 << 32,
            highest: (1 << 40) - 1,
            alignment: 0,
            top_down: false,
        };
        let shown = vm::reserve_placeholder(page, high).unwrap();
        let bare = vm::reserve_placeholder(page, high).unwrap();
        BOOK_VIEWS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((shown, page));
        {
            let _change = mapping::change_begins();
            notices::remapped(shown, page);
            notices::view_mapped(shown, page, section, 0);
        }
        let readable = vm::readable(shown, 1);
        let found = [title_memory(shown, page), title_memory(bare, page)];
        BOOK_VIEWS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        for at in [shown, bare] {
            notices::freed(at, 0);
            unsafe { vm::free(at, 0, 0x8000) }.unwrap();
        }
        views::section_gone(section);
        assert!(!readable);
        assert_eq!(found, [true, false]);
    }

    /// Spec 02 3.7.6's bounds on faults, with pages of our own: of 300
    /// pages none placed, 128 go on in a frame; with 2,000 placed before
    /// only 48, and with 2,048 none; pages already placed always go on,
    /// as they are only brought up to date.
    #[test]
    fn faults_take_places_within_their_bounds() {
        let pages: Vec<u64> = (0x100..0x100 + 300).collect();
        assert_eq!(to_place(&pages, |_| false, 0).len(), 128);
        assert_eq!(to_place(&pages, |_| false, 2_000).len(), 48);
        assert_eq!(to_place(&pages, |_| false, 2_048), Vec::<u64>::new());
        let placed = to_place(&pages, |page| page % 2 == 0, 2_048);
        assert_eq!(placed.len(), 150);
        assert!(placed.iter().all(|page| page % 2 == 0));
    }
}
