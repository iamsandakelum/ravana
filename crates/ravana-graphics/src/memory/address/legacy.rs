//! The directory as it stood before the address map, kept whole for
//! `RAVANA_ADDRESS_MAP=0`, spec 02 3.7 at its plainest: one global lock
//! taken by every draw that reads by address, 4,095 copy numbers given
//! once and never back, a run of 4,096 views, no page below 4 GiB, an
//! entry written once and never changed, one copy a page, the first
//! asked, and pages placed from faults for the frames after.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use super::{
    BACK, COPIES, DIRECTORY_ON_CARD, ENTRIES, FAULT_BYTES, FAULTS, FAULTS_IN_ALL, FAULTS_PER_FRAME,
    LAST_PAGE, LOWEST_PAGE, PAGE, READ_ONLY, READ_REACH, RUN, Ready, ReadyInputs, WRITTEN_REACH,
    both_halves, constant_addresses, halves, raw_view, reach_of, store_entry, title_memory, zeroed,
};
use crate::descriptor::pc::PcHeap;
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::copy::Copy;
use crate::memory::factory::{self, Buffer, Kind};

/// The directory: two dwords a page in memory the card reads, the
/// processor writing it, and with it in the card's memory the processor's
/// own copy of every entry, which it reads instead.
#[derive(Debug)]
pub(super) struct Directory {
    /// The card's directory.
    pub(super) buffer: Buffer,
    /// The processor's copy, when the card's directory is in the card's
    /// memory.
    kept: Option<Box<[AtomicU64]>>,
}

impl Directory {
    /// A directory on `host`, zeroed: in the card's memory the processor
    /// maps, with a copy of the processor's own, when `on_card` and the
    /// card has such memory, else in upload memory; none when the host
    /// gives no memory.
    pub(super) fn make(host: &Host, on_card: bool) -> Option<Self> {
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
    pub(super) const fn on_card(&self) -> bool {
        self.kept.is_some()
    }

    /// Page `page`'s eight bytes, as the processor knows them: from its
    /// own copy when it keeps one, else read where the card reads them; 0
    /// past the directory.
    pub(super) fn eight(&self, page: u64) -> u64 {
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
    pub(super) fn write(&self, page: u64, value: u32, offset: u32) {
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
    open: HashSet<u64>,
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
        open: HashSet::new(),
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
    let copy = crate::memory::table::find(host, address, PAGE)?;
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
    if entry(state, page) == 0
        && let Some(offset) = address
            .checked_sub(start)
            .and_then(|offset| u32::try_from(offset).ok())
    {
        write_entry(state, page, value, offset);
    }
    Some(copy)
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
    let Some((start, end, _)) = crate::memory::table::containing(address, 1) else {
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
pub(super) fn to_place(pages: &[u64], placed: impl Fn(u64) -> bool, faulted: usize) -> Vec<u64> {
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

/// Readies a draw or dispatch of `list` whose program reads title memory
/// by address, spec 02 3.7.5 at its plainest: the state made at first
/// use, the faults taken once a frame, the pages that root constants,
/// root views and the views of user words name given places and brought
/// up to date at submission (a constant's own page, 64 KiB from each view
/// and as [`reach_of`] says from root views, 4 MiB from a view a program
/// that stores by address stores to outside buffer objects), and the run
/// of copy views in `heap` written. What to bind; none when the state or
/// the run cannot be had, and the call is then dropped.
pub(super) fn ready(
    host: &Host,
    list: &mut HostList,
    heap: &Arc<PcHeap>,
    inputs: &ReadyInputs<'_>,
) -> Option<Ready> {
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
                if crate::memory::table::containing(address, 1).is_none() {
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
    let slot_base = run(state, host, heap)?;
    Some(Ready {
        directory: state.directory.buffer.gpu,
        faults: state.faults.gpu,
        slot_base,
    })
}

/// The copies numbered so far.
pub(super) fn numbered() -> usize {
    match &*STATE.lock().unwrap_or_else(PoisonError::into_inner) {
        Standing::Made(state) => state.numbered.len(),
        Standing::Unmade | Standing::Refused => 0,
    }
}

/// The directory entry of page `page`: its value, the copy's number plus
/// 1 with the read-only bit, and the page's offset in the copy; none
/// before the state is made or past the directory.
pub(super) fn entry_at(page: u64) -> Option<(u32, u32)> {
    let held = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let Standing::Made(state) = &*held else {
        return None;
    };
    if page >= ENTRIES {
        return None;
    }
    Some(halves(state.directory.eight(page)))
}
