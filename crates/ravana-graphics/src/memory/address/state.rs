//! The run's address map: made at the first bind, its readers' side read
//! with no lock, its writer behind one lock taken by the helper and by the
//! binds of programs that guess addresses or store by address.
//!
//! - **Runs.** Each view heap a program binds the map in gets a run of
//!   views, made under the lock at its first bind and found after with no
//!   lock: every value's view is written into every run as the value is
//!   given, and a run made later gets every view given so far.
//! - **The helper**, `ravana-address`, places what is asked of it: ranges
//!   records name ([`ask`]), each once a second at most, the fed heap once
//!   it is made, every page of it
//!   at value 1, and the pages programs read that had no place, taken from
//!   the fault buffer once a frame, at most 128 new a frame and 2,048
//!   standing. It follows the memory table's moves of its answers, each
//!   page placed in a moved range placed again: copies made again for what
//!   it read before, nothing more, and an entry cleared where nothing
//!   answers. Once a second it lets go of windows unused for 30 seconds,
//!   so the memory table may sweep them, and, while fewer than a
//!   thirty-second of the run's values are spare, of the values unused
//!   longest; then frees what the lists have run past. It wakes when asked
//!   and every 4 ms.
//! - A line a second tells what the map holds and did.

use std::collections::{BTreeSet, HashSet};
use std::sync::atomic::{
    AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering, fence,
};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::ID3D12Device;

use super::directory::Directory;
use super::live;
use super::map::{Change, Map, Placed, Shared, Shown, Views};
use super::pieces::{Making, pieces};
use super::{
    BACK, DIRECTORY_ON_CARD, ENTRIES, FAULT_BYTES, FAULTS, FAULTS_IN_ALL, FAULTS_PER_FRAME,
    LOWEST_PAGE, PAGE, PART, READ_REACH, Ready, ReadyInputs, WRITTEN_REACH, constant_addresses,
    part_read_view, part_view, raw_view, reach_of, read_words, zeroed,
};
use crate::descriptor::pc::PcHeap;
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::copy::Copy;
use crate::memory::factory::{self, Buffer, Kind};
use crate::memory::{feed, table};

impl Shown for Copy {
    fn serial(&self) -> u64 {
        Copy::serial(self)
    }

    fn range(&self) -> (u64, u64) {
        Copy::range(self)
    }

    fn window(&self) -> bool {
        self.is_window()
    }
}

/// The view heaps a run is kept in at most.
const MOST_HEAPS: usize = 64;

/// The heaps given a run, each held for the run's length, and each run's
/// first slot, found with no lock; added to under the map's lock alone.
#[derive(Debug)]
struct Runs {
    /// The heaps.
    heaps: [AtomicPtr<PcHeap>; MOST_HEAPS],
    /// Each heap's run's first slot.
    bases: [AtomicU32; MOST_HEAPS],
    /// How many there are.
    count: AtomicUsize,
}

impl Runs {
    /// The first slot of `heap`'s run, where it has one.
    fn base(&self, heap: &PcHeap) -> Option<u32> {
        let count = self.count.load(Ordering::Acquire).min(MOST_HEAPS);
        self.heaps[..count]
            .iter()
            .position(|held| std::ptr::eq(held.load(Ordering::Acquire), heap))
            .and_then(|at| self.bases.get(at))
            .map(|base| base.load(Ordering::Acquire))
    }

    /// Each heap with a run, with its run's first slot.
    fn each(&self) -> impl Iterator<Item = (&PcHeap, u32)> {
        let count = self.count.load(Ordering::Acquire).min(MOST_HEAPS);
        self.heaps[..count]
            .iter()
            .zip(&self.bases)
            .filter_map(|(held, base)| {
                let heap = unsafe { held.load(Ordering::Acquire).as_ref() }?;
                Some((heap, base.load(Ordering::Acquire)))
            })
    }

    /// Adds `heap`, held from now on, with its run at `base`; false where
    /// the runs are full.
    fn add(&self, heap: &Arc<PcHeap>, base: u32) -> bool {
        let at = self.count.load(Ordering::Acquire);
        let (Some(held), Some(first)) = (self.heaps.get(at), self.bases.get(at)) else {
            return false;
        };
        first.store(base, Ordering::Release);
        held.store(
            Arc::into_raw(Arc::clone(heap)).cast_mut(),
            Ordering::Release,
        );
        self.count.store(at + 1, Ordering::Release);
        true
    }
}

/// The runs.
static RUNS: Runs = Runs {
    heaps: [const { AtomicPtr::new(std::ptr::null_mut()) }; MOST_HEAPS],
    bases: [const { AtomicU32::new(0) }; MOST_HEAPS],
    count: AtomicUsize::new(0),
};

/// The runs written on the card's device.
struct RunViews<'a> {
    /// The device.
    device: &'a ID3D12Device,
}

impl Views<Copy> for RunViews<'_> {
    /// Writes `value`'s view, and its twin where there are twins, into
    /// every run.
    fn show(&mut self, value: u32, shown: Option<(&Copy, u32)>) {
        let run = super::run_slots();
        let twins = twinned();
        for (heap, base) in RUNS.each() {
            write_views(self.device, heap, (base, run, twins), value, shown);
        }
    }

    /// Hands what page `page` reads through to the submissions that keep
    /// places current.
    fn reads(&mut self, page: u64, pieces: &[(Arc<Copy>, u32, u32)], stored: bool) {
        super::kept::reads(page, pieces, stored);
    }
}

/// Whether the runs keep a twin for reading of each view: where buffers
/// are read through their records, whose loads read the twins.
fn twinned() -> bool {
    crate::draw::records::on()
}

/// Writes value `value`'s views in the run of `run` views at slot `base`
/// of `heap`: at `base + value` the raw view of part `part` of `copy`, or
/// the null raw view, and where `twins`, at `base + run + value` its twin
/// for reading, the raw view for reading of the same words, which loads
/// through records read.
fn write_views(
    device: &ID3D12Device,
    heap: &PcHeap,
    (base, run, twins): (u32, u32, bool),
    value: u32,
    shown: Option<(&Copy, u32)>,
) {
    let (slot, twin) = (heap.cpu(base + value), heap.cpu(base + run + value));
    let Some((copy, part)) = shown else {
        let null = raw_view(0, 4);
        unsafe { device.CreateUnorderedAccessView(None, None, Some(&raw const null), slot) };
        if twins {
            let read = read_words(0, 1);
            unsafe { device.CreateShaderResourceView(None, Some(&raw const read), twin) };
        }
        return;
    };
    let buffer = copy.shader_buffer();
    let length = copy.range().1;
    let view = part_view(buffer, length, part);
    let resource = &buffer.resource;
    unsafe { device.CreateUnorderedAccessView(resource, None, Some(&raw const view), slot) };
    if twins {
        let read = part_read_view(buffer, length, part);
        unsafe { device.CreateShaderResourceView(resource, Some(&raw const read), twin) };
    }
}

/// The map with what its writer keeps beside it.
#[derive(Debug)]
struct Made {
    /// The map.
    map: Map<Copy>,
    /// The fault buffer the card writes and the processor reads.
    faults: Buffer,
    /// The frame faults were last taken in.
    frame: u64,
    /// The pages placed for faults that still have an entry.
    faulted: HashSet<u64>,
    /// The ranges asked since the last sweep, each placed once a second
    /// at most, as one that never reads exactly is asked again at every
    /// record written over it.
    asked: HashSet<(u64, u64)>,
    /// The memory table's moves seen.
    seen: u64,
    /// The second of the map's clock the last sweep ran in.
    swept: u32,
    /// When it was made.
    started: Instant,
}

/// Where the map stands.
#[derive(Debug)]
enum Standing {
    /// Not asked for yet.
    Unmade,
    /// Made.
    Made(Box<Made>),
    /// Refused when first asked for, and never tried again.
    Refused,
}

/// The map; its writer's lock.
static MAP: Mutex<Standing> = Mutex::new(Standing::Unmade);

/// What the map's readers read, once made.
static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// The map locked.
fn locked() -> MutexGuard<'static, Standing> {
    MAP.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the map's readers read, once made.
pub(super) fn shared() -> Option<&'static Arc<Shared>> {
    SHARED.get()
}

/// The directory's card buffer and the fault buffer, once the map is made,
/// taken under the map's lock.
pub(super) fn buffers() -> Option<(Buffer, Buffer)> {
    let directory = shared()?.directory.card()?.clone();
    match &*locked() {
        Standing::Made(made) => Some((directory, made.faults.clone())),
        Standing::Unmade | Standing::Refused => None,
    }
}

/// What the map's readers read, the map made on `host` at the first ask:
/// its directory, a fault buffer and the run's values; none, said once,
/// where the host gives no memory.
fn made(host: &Host) -> Option<&'static Arc<Shared>> {
    if let Some(shared) = SHARED.get() {
        return Some(shared);
    }
    let mut held = locked();
    if matches!(*held, Standing::Unmade) {
        *held = make(host).map_or(Standing::Refused, |made| Standing::Made(Box::new(made)));
        drop(held);
        start();
    }
    SHARED.get()
}

/// Whether a map that could not be made was said.
static REFUSED_SAID: AtomicBool = AtomicBool::new(false);

/// Makes the map on `host`; none, said once, where the host gives no
/// memory.
fn make(host: &Host) -> Option<Made> {
    let run = super::run_slots();
    let made =
        Directory::make(host, DIRECTORY_ON_CARD.on(), ENTRIES, run / 8).and_then(|directory| {
            let faults =
                factory::make(host, Kind::Shared, FAULT_BYTES).filter(|buffer| buffer.cpu != 0)?;
            Some((directory, faults))
        });
    let Some((directory, faults)) = made else {
        if !REFUSED_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", "no memory for the address map: programs reading title memory by address are dropped");
        }
        return None;
    };
    zeroed(&faults);
    let on_card = directory.on_card();
    let shared = Arc::new(Shared::new(directory, run, faults.gpu));
    let map = Map::new(Arc::clone(&shared), &live::ORDER);
    let _ = SHARED.set(shared);
    crate::output::meter::add_speaker(speak);
    tracing::info!(target: "d3d12", run, split_values = run / 8, on_card, "title memory by address reads through the address map (RAVANA_ADDRESS_MAP, RAVANA_ADDRESS_RUN)");
    Some(Made {
        map,
        faults,
        frame: u64::MAX,
        faulted: HashSet::new(),
        asked: HashSet::new(),
        seen: 0,
        swept: 0,
        started: Instant::now(),
    })
}

/// Whether a heap with no room for a run was said.
static NO_RUN_SAID: AtomicBool = AtomicBool::new(false);

/// What a stage of `list` binds to read title memory by address through
/// the map in `heap`: the directory, the fault buffer and `heap`'s run,
/// with no lock once the map and the run are made; the list joins the
/// order of the lists that read the map. None where the map or the run
/// cannot be had.
pub(super) fn bind(host: &Host, list: &mut HostList, heap: &Arc<PcHeap>) -> Option<Ready> {
    let shared = made(host)?;
    list.address.begin();
    let slot_base = match RUNS.base(heap) {
        Some(base) => base,
        None => add_run(host, heap)?,
    };
    Some(Ready {
        directory: shared.directory.gpu(),
        faults: shared.faults,
        slot_base,
    })
}

/// Makes `heap`'s run under the map's lock: its views' scratch slots taken
/// for good, and as many again past them for their twins for reading
/// where there are twins, each a null raw view, then every value's view
/// and twin; none, said once, where the heap has no room or the runs are
/// full.
fn add_run(host: &Host, heap: &Arc<PcHeap>) -> Option<u32> {
    let held = locked();
    let Standing::Made(made) = &*held else {
        return None;
    };
    if let Some(base) = RUNS.base(heap) {
        return Some(base);
    }
    let run = made.map.shared().run;
    let device = host.device();
    let twins = twinned();
    let Some(base) = heap.take(if twins { 2 * run } else { run }) else {
        if !NO_RUN_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", run, "a view heap has no room for the address map's run of views: programs reading by address in it are dropped");
        }
        return None;
    };
    for value in 0..run {
        write_views(device, heap, (base, run, twins), value, None);
    }
    made.map
        .each_shown(|value, shown| write_views(device, heap, (base, run, twins), value, shown));
    fence(Ordering::SeqCst);
    if !RUNS.add(heap, base) {
        if !NO_RUN_SAID.swap(true, Ordering::Relaxed) {
            tracing::warn!(target: "d3d12", heaps = MOST_HEAPS, "the address map keeps runs in no more view heaps: programs reading by address in another are dropped");
        }
        return None;
    }
    Some(base)
}

/// Readies a stage of `list` whose program guesses addresses or stores
/// by address, spec 02 3.7.5 at its plainest, through the map: bound as
/// [`bind`] binds, then, under the map's lock, the pages that root
/// constants (4 GiB up), root views and the views of user words name
/// placed and asked of the list to be brought up to date at submission,
/// as [`reach_of`] and the spec say, written root views opened to stores
/// first. What to bind; none when the map or the run cannot be had.
pub(super) fn ready(
    host: &Host,
    list: &mut HostList,
    heap: &Arc<PcHeap>,
    inputs: &ReadyInputs<'_>,
) -> Option<Ready> {
    let ready = bind(host, list, heap)?;
    let (reach, builds) = reach_of(inputs.used);
    let guessed: Vec<u64> = inputs
        .constants
        .iter()
        .flat_map(|constants| constant_addresses(constants, builds))
        .filter(|&address| address >= LOWEST_PAGE * PAGE)
        .collect();
    let named = |address: &&u64| **address >= PAGE;
    let any = !guessed.is_empty()
        || inputs
            .roots
            .iter()
            .chain(inputs.written)
            .any(|address| named(&address))
        || inputs.views.iter().any(|address| named(&address));
    if !any {
        return Some(ready);
    }
    let mut held = locked();
    let Standing::Made(made) = &mut *held else {
        return None;
    };
    let mut views = RunViews {
        device: host.device(),
    };
    if builds {
        for address in inputs.written.iter().filter(named) {
            made.open(host, list, *address, &mut views);
            if table::containing(*address, 1).is_none() {
                made.prepare(host, list, (*address, WRITTEN_REACH), &mut views);
            }
        }
    }
    for address in guessed {
        made.prepare(host, list, (address, 1), &mut views);
    }
    for address in inputs.roots.iter().chain(inputs.written).filter(named) {
        made.prepare(host, list, (*address, reach), &mut views);
    }
    for address in inputs.views.iter().filter(named) {
        made.prepare(host, list, (*address, READ_REACH), &mut views);
    }
    Some(ready)
}

/// The title memory a page reads something from, by `reading`, its
/// pieces, as ranges `[start, end)`.
fn covered(page: u64, reading: &[Placed]) -> Vec<(u64, u64)> {
    let start = page * PAGE;
    reading
        .iter()
        .filter(|&&(_, _, entry)| entry.is_some())
        .map(|&(from, to, _)| (start + u64::from(from), start + u64::from(to)))
        .collect()
}

impl Made {
    /// Sets the map's clock.
    fn tick(&self) {
        let seconds = u32::try_from(self.started.elapsed().as_secs()).unwrap_or(u32::MAX);
        self.map.shared().set_now(seconds);
    }

    /// Places page `page` for `wanted`, its pieces made as `making` allows:
    /// the pieces, for the copies they name.
    fn place(
        &mut self,
        page: u64,
        wanted: &[(u64, u64)],
        making: Making<'_>,
        views: &mut RunViews<'_>,
    ) -> (Change, Vec<super::map::Piece<Copy>>) {
        let pieces = pieces(page, wanted, making);
        let change = self.map.place(page, &pieces, views);
        self.map.touch_page(page);
        (change, pieces)
    }

    /// Places the fed heap, once it is made, every page of it, its first
    /// part at value 1, then tells readers it reads through value 1.
    fn place_fed(&mut self, host: &Host, views: &mut RunViews<'_>) {
        if self.map.fed_named() {
            return;
        }
        let Some(fed) = feed::heap_copy() else {
            return;
        };
        self.map.set_fed(fed.serial());
        let (start, length) = fed.range();
        let end = start.saturating_add(length);
        let making = Making {
            host: Some(host),
            windows: false,
        };
        for page in start / PAGE..=end.saturating_sub(1) / PAGE {
            self.place(page, &[(start, end)], making, views);
        }
        if self.map.fed_named() {
            self.map.publish_fed(start, length.min(PART));
            tracing::info!(target: "d3d12", start = format_args!("{start:#x}"), length, pages = length.div_ceil(PAGE), "the fed heap is placed in the address map at value 1");
        }
    }

    /// Places `[base, base + size)` as a record asks, every page of it,
    /// copies made and windows too; nothing past the directory or over
    /// more than 256 MiB.
    fn place_range(&mut self, host: &Host, (base, size): (u64, u64), views: &mut RunViews<'_>) {
        let end = base.saturating_add(size.max(1));
        let (first, last) = (base / PAGE, (end - 1) / PAGE);
        if last + 1 >= ENTRIES || last - first >= MOST_ASKED_PAGES {
            count(Counted::Unplaceable, 1);
            return;
        }
        let making = Making {
            host: Some(host),
            windows: true,
        };
        for page in first..=last {
            let wanted = [((page * PAGE).max(base), ((page + 1) * PAGE).min(end))];
            self.place(page, &wanted, making, views);
        }
        count(Counted::Placed, 1);
    }

    /// Places the pages of `[address, address + length)` from the first on
    /// until one has nothing there, and asks `list` to bring what each
    /// piece's copy holds of the range up to date at submission.
    fn prepare(
        &mut self,
        host: &Host,
        list: &mut HostList,
        (address, length): (u64, u64),
        views: &mut RunViews<'_>,
    ) {
        let end = address.saturating_add(length.max(1));
        let making = Making {
            host: Some(host),
            windows: true,
        };
        let mut page = address / PAGE;
        while page * PAGE < end && page + 1 < ENTRIES {
            let (from, to) = ((page * PAGE).max(address), ((page + 1) * PAGE).min(end));
            let (_, pieces) = self.place(page, &[(from, to)], making, views);
            let mut any = false;
            for piece in &pieces {
                let start = (page * PAGE + u64::from(piece.from)).max(from);
                let stop = (page * PAGE + u64::from(piece.to)).min(to);
                if let Some(copy) = piece.copy.as_ref().filter(|_| start < stop) {
                    list.refresh(copy, start, stop - start);
                    any = true;
                }
            }
            if !any {
                return;
            }
            page += 1;
        }
    }

    /// Opens the title buffer holding title `address` to stores by
    /// address, spec 02 3.7.5 step 8.2 and 3.7.10: its pages placed, its
    /// copy's entries written without the read-only bit; for a buffer of at
    /// most 256 KiB each part asked of `list` to be brought up to date at
    /// submission and declared written by shaders, so what is stored comes
    /// back. Nothing outside buffer objects, whose windows take stores
    /// already.
    fn open(&mut self, host: &Host, list: &mut HostList, address: u64, views: &mut RunViews<'_>) {
        let Some((start, end, _)) = table::containing(address, 1) else {
            return;
        };
        let back = end - start <= BACK;
        let until = if back { end } else { address + 1 };
        let making = Making {
            host: Some(host),
            windows: true,
        };
        let mut page = if back { start } else { address } / PAGE;
        while page * PAGE < until && page + 1 < ENTRIES {
            let (from, to) = ((page * PAGE).max(start), ((page + 1) * PAGE).min(end));
            let (_, pieces) = self.place(page, &[(from, to)], making, views);
            let Some(copy) = pieces
                .iter()
                .find(|piece| page * PAGE + u64::from(piece.to) > from)
                .and_then(|piece| piece.copy.clone())
            else {
                return;
            };
            if !copy.is_window() && self.map.open(copy.serial(), views) {
                if !back {
                    copy.keep_stores();
                }
                tracing::debug!(target: "d3d12", start = format_args!("{start:#x}"), bytes = end - start, "a title buffer opened to stores by address");
            }
            if back {
                list.refresh(&copy, from, to - from);
                list.declare_written(&copy, from, to - from);
            }
            page += 1;
        }
    }

    /// Places again every page in the ranges the memory table's answers
    /// moved over since the last look, every page when they moved over all
    /// memory: copies made again for what each read before, no window made,
    /// an entry cleared where nothing answers any more.
    fn follow(&mut self, host: &Host, views: &mut RunViews<'_>) {
        let (ranges, now) = table::moves_since(self.seen);
        if now == self.seen {
            return;
        }
        self.seen = now;
        let pages: BTreeSet<u64> = match ranges {
            None => self.map.placed().collect(),
            Some(ranges) => ranges
                .into_iter()
                .flat_map(|(start, bytes)| self.map.placed_in(start, bytes))
                .collect(),
        };
        let making = Making {
            host: Some(host),
            windows: false,
        };
        for page in pages {
            let wanted = covered(page, &self.map.current(page));
            let (change, _) = self.place(page, &wanted, making, views);
            count(Counted::Followed, 1);
            if change != Change::Same {
                count(Counted::Moved, 1);
            }
        }
    }

    /// Once a frame, spec 02 3.7.6: the pages programs found no place for,
    /// taken from the fault buffer and cleared there, counted, each placed,
    /// windows too, and brought up to date at once: at most 128 new a frame
    /// and 2,048 standing; a page with an entry already counts toward
    /// neither, a piece it lacked placed now.
    fn take_faults(&mut self, host: &Host, views: &mut RunViews<'_>) {
        let frame = crate::queue::presents();
        if self.frame == frame || self.faults.cpu == 0 {
            return;
        }
        self.frame = frame;
        let mut pages = Vec::new();
        for index in 1..FAULTS {
            let slot = std::ptr::with_exposed_provenance_mut::<u32>(self.faults.cpu + index * 4);
            let page = unsafe { slot.read_volatile() };
            if page != 0 {
                unsafe { slot.write_volatile(0) };
                pages.push(u64::from(page));
            }
        }
        pages.sort_unstable();
        pages.dedup();
        count(Counted::Faults, u64::try_from(pages.len()).unwrap_or(0));
        let making = Making {
            host: Some(host),
            windows: true,
        };
        let mut made = 0;
        for page in pages {
            let placed = self.map.has(page);
            if !placed && (made >= FAULTS_PER_FRAME || self.faulted.len() >= FAULTS_IN_ALL) {
                continue;
            }
            let (_, pieces) = self.place(page, &[(page * PAGE, (page + 1) * PAGE)], making, views);
            if !placed && self.map.has(page) {
                made += 1;
                self.faulted.insert(page);
                count(Counted::FaultPlaces, 1);
            }
            for piece in &pieces {
                if let Some(copy) = &piece.copy {
                    copy.refresh(
                        page * PAGE + u64::from(piece.from),
                        u64::from(piece.to - piece.from),
                    );
                }
            }
        }
    }

    /// Once a second: the windows unused for 30 seconds let go, so the
    /// memory table may sweep them; while fewer than a thirty-second of the
    /// run's values are spare, the values unused longest let go, none used
    /// in the last two seconds, until a sixteenth are; and the pages
    /// placed for faults that lost their entries forgotten.
    fn sweep(&mut self, views: &mut RunViews<'_>) {
        let now = self.map.shared().now();
        if now == self.swept {
            return;
        }
        self.swept = now;
        let run = usize::try_from(self.map.shared().run).unwrap_or(0);
        let (chosen, idle) = to_let_go(&self.map.parts(), now, self.map.spare(), run);
        for &value in &chosen {
            self.map.unplace(value, views);
        }
        count(Counted::Idle, u64::try_from(idle).unwrap_or(0));
        count(
            Counted::Pressed,
            u64::try_from(chosen.len() - idle).unwrap_or(0),
        );
        let map = &self.map;
        self.faulted.retain(|&page| map.has(page));
        self.asked.clear();
    }
}

/// The values of `parts`, each its value, the second it was last used in
/// and whether its copy is a window, to let go at second `now` with
/// `spare` values spare of a run of `run`: the windows unused for 30
/// seconds, then, while fewer than a thirty-second are spare, those unused
/// longest, none used in the last two seconds, until a sixteenth are, as
/// each let go comes spare; with how many of them were idle windows.
pub(super) fn to_let_go(
    parts: &[(u32, u32, bool)],
    now: u32,
    spare: usize,
    run: usize,
) -> (Vec<u32>, usize) {
    let before = now.saturating_sub(WINDOW_IDLE_S);
    let idle = |&&(_, used, window): &&(u32, u32, bool)| window && used < before;
    let mut chosen: Vec<u32> = parts
        .iter()
        .filter(idle)
        .map(|&(value, ..)| value)
        .collect();
    let windows = chosen.len();
    let mut spare = spare + windows;
    if spare < run / 32 {
        let mut rest: Vec<&(u32, u32, bool)> = parts.iter().filter(|part| !idle(part)).collect();
        rest.sort_unstable_by_key(|&&(_, used, _)| used);
        let recent = now.saturating_sub(2);
        for &&(value, used, _) in &rest {
            if spare >= run / 16 || used >= recent {
                break;
            }
            chosen.push(value);
            spare += 1;
        }
    }
    (chosen, windows)
}

/// Writes page `page` into the fault buffer where a program finding it
/// with no place would, for the tests.
#[cfg(test)]
pub(crate) fn fault(page: u32) {
    if let Standing::Made(made) = &*locked() {
        let slot = usize::try_from(page % 4095 + 1).unwrap_or(0);
        let at = std::ptr::with_exposed_provenance_mut::<u32>(made.faults.cpu + slot * 4);
        unsafe { at.write_volatile(page) };
    }
}

/// The most pages one ask places: 256 MiB of them.
const MOST_ASKED_PAGES: u64 = 4096;

/// The seconds a window stays placed unused.
const WINDOW_IDLE_S: u32 = 30;

/// How often the helper looks unasked.
const EVERY: Duration = Duration::from_millis(4);

/// The asks waiting for the helper at most; past it more are dropped,
/// counted.
const MOST_ASKED: usize = 1 << 16;

/// The ranges asked to be placed, waiting for the helper, and whether it
/// was woken.
#[derive(Debug)]
struct Asked {
    /// The ranges, first byte and bytes.
    ranges: Vec<(u64, u64)>,
    /// Whether the helper was woken since its last pass began.
    woken: bool,
}

/// The asks.
static ASKED: Mutex<Asked> = Mutex::new(Asked {
    ranges: Vec::new(),
    woken: false,
});

/// What wakes the helper.
static WOKEN: Condvar = Condvar::new();

/// Asks the helper to place `[base, base + size)`, woken for it by the
/// first ask since its pass began alone, as it takes every ask waiting
/// once woken: the game's threads asking for each record they write wake
/// it once.
pub(super) fn ask(base: u64, size: u64) {
    let wake = {
        let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
        if asked.ranges.len() < MOST_ASKED {
            asked.ranges.push((base, size));
            count(Counted::Asked, 1);
        } else {
            count(Counted::Dropped, 1);
        }
        !std::mem::replace(&mut asked.woken, true)
    };
    if wake {
        WOKEN.notify_one();
    }
    start();
}

/// Whether the helper's thread was started, once asked.
static STARTED: OnceLock<bool> = OnceLock::new();

/// Whether the helper runs on a thread of its own: in tests only where a
/// test lets it, the tests driving its passes otherwise.
fn threaded() -> bool {
    #[cfg(test)]
    {
        false
    }
    #[cfg(not(test))]
    {
        true
    }
}

/// Starts the helper's thread once, where it runs on one.
fn start() {
    STARTED.get_or_init(|| {
        threaded()
            && std::thread::Builder::new()
                .name(String::from("ravana-address"))
                .spawn(helper)
                .is_ok()
    });
}

/// The helper's loop: a pass whenever asked and every 4 ms, while the
/// run's host is there, ending once its device is lost.
fn helper() {
    loop {
        rest();
        let Some(host) = crate::host::made() else {
            continue;
        };
        if host.removed().is_some() {
            return;
        }
        pass(host);
    }
}

/// Waits until asked or [`EVERY`] passes, the ask taken.
fn rest() {
    let mut asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner);
    if !asked.woken {
        asked = WOKEN
            .wait_timeout(asked, EVERY)
            .map_or_else(|error| error.into_inner().0, |(guard, _)| guard);
    }
    asked.woken = false;
}

/// One pass of the helper on `host`, under the map's lock, the map made
/// first where records asked before any draw bound it: the clock set, the
/// fed heap placed once made, the memory table's moves followed, the
/// faults taken once a frame, the ranges asked placed, the sweep once a
/// second, and the values the lists ran past freed, their copies let go
/// on the releasing thread.
pub(super) fn pass(host: &Host) {
    if made(host).is_none() {
        return;
    }
    let asked: BTreeSet<(u64, u64)> =
        std::mem::take(&mut ASKED.lock().unwrap_or_else(PoisonError::into_inner).ranges)
            .into_iter()
            .collect();
    let mut held = locked();
    let Standing::Made(made) = &mut *held else {
        return;
    };
    let mut views = RunViews {
        device: host.device(),
    };
    made.tick();
    made.place_fed(host, &mut views);
    made.follow(host, &mut views);
    made.take_faults(host, &mut views);
    for range in asked {
        if made.asked.insert(range) && !made.map.shared().exact(range.0, range.1) {
            made.place_range(host, range, &mut views);
        }
    }
    made.sweep(&mut views);
    let gone = made.map.settle(&mut views);
    drop(held);
    if !gone.is_empty() {
        crate::resource::release::elsewhere(gone);
    }
}

/// The copies' parts named, the run's way of counting copies numbered.
pub(super) fn numbered() -> usize {
    match &*locked() {
        Standing::Made(made) => made.map.figures().2,
        Standing::Unmade | Standing::Refused => 0,
    }
}

/// Page `page`'s entry, its value with the read-only bit and its offset;
/// none before the map is made or past the directory.
pub(super) fn entry_at(page: u64) -> Option<(u32, u32)> {
    let shared = SHARED.get()?;
    (page < shared.directory.pages()).then(|| shared.entry(page))
}

/// The copy and part value `value` names, for the tests.
#[cfg(test)]
pub(crate) fn named(value: u32) -> Option<(Arc<Copy>, u32)> {
    match &*locked() {
        Standing::Made(made) => made
            .map
            .part(value & !super::READ_ONLY)
            .map(|(copy, part)| (Arc::clone(copy), part)),
        Standing::Unmade | Standing::Refused => None,
    }
}

/// What [`COUNTS`] counts, in order.
#[derive(Debug, Clone, Copy)]
enum Counted {
    /// Ranges asked to be placed.
    Asked = 0,
    /// Asks dropped, too many waiting.
    Dropped = 1,
    /// Asks placed.
    Placed = 2,
    /// Asks past the directory or too large.
    Unplaceable = 3,
    /// Pages read with no place, taken from the fault buffer.
    Faults = 4,
    /// Pages placed for faults.
    FaultPlaces = 5,
    /// Pages placed again as the memory table's answers moved.
    Followed = 6,
    /// Of those, pages whose entry changed.
    Moved = 7,
    /// Windows let go unused.
    Idle = 8,
    /// Values let go while too few were spare.
    Pressed = 9,
}

/// How many kinds [`COUNTS`] counts.
const COUNTED: usize = 10;

/// What was counted since the line last spoke.
static COUNTS: [AtomicU64; COUNTED] = [const { AtomicU64::new(0) }; COUNTED];

/// Counts `amount` of `what`.
fn count(what: Counted, amount: u64) {
    COUNTS[what as usize].fetch_add(amount, Ordering::Relaxed);
}

/// The map's line each meter second, when it did anything: its values,
/// the asks, the faults a frame and the places made for them, the moves
/// followed, the entries written and cleared, the split pages and mixed
/// sub-pages written, the values given, retired and freed, those let go
/// unused or for room, and what was refused; then the submissions that
/// kept its places current and, a submission, the windows and other
/// copies the write log keeps asked, the KiB brought up, the buffer
/// objects under an open write lock sent and the microseconds.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's counts are far below 2^52"
)]
fn speak(frames: u64, _long: bool) {
    let counts: [u64; COUNTED] = std::array::from_fn(|at| COUNTS[at].swap(0, Ordering::Relaxed));
    let kept = super::kept::take_counts();
    let (figures, done) = match &mut *locked() {
        Standing::Made(made) => (made.map.figures(), made.map.take_counts()),
        Standing::Unmade | Standing::Refused => return,
    };
    if counts.iter().all(|&amount| amount == 0)
        && kept.iter().all(|&amount| amount == 0)
        && done == super::map::Counts::default()
    {
        return;
    }
    let (free, waiting, parts, splits) = figures;
    let at = |what: Counted| counts[what as usize];
    let [submissions, windows, buffers, bytes, open, micros] = kept;
    let each = |amount: u64| format!("{:.1}", amount as f64 / submissions.max(1) as f64);
    tracing::info!(
        target: "d3d12",
        parts,
        splits,
        free,
        waiting,
        lists = live::ORDER.lists(),
        asked = at(Counted::Asked),
        dropped = at(Counted::Dropped),
        placed = at(Counted::Placed),
        unplaceable = at(Counted::Unplaceable),
        faults = format_args!("{:.2}", at(Counted::Faults) as f64 / frames.max(1) as f64),
        fault_places = at(Counted::FaultPlaces),
        followed = at(Counted::Followed),
        moved = at(Counted::Moved),
        written = done.written,
        cleared = done.cleared,
        split_written = done.splits,
        mixed = done.mixed,
        numbered = done.numbered,
        retired = done.retired,
        freed = done.freed,
        idle = at(Counted::Idle),
        pressed = at(Counted::Pressed),
        no_value = done.no_value,
        no_split = done.no_split,
        crowded = done.crowded,
        kept = submissions,
        kept_windows = each(windows),
        kept_buffers = each(buffers),
        kept_kib = format_args!("{:.1}", bytes as f64 / 1024.0 / submissions.max(1) as f64),
        kept_open = each(open),
        kept_us = each(micros),
        "the address map in the last second: copies' parts and split pages named, values free and waiting for lists, lists live; ranges asked, dropped, placed and past it; faults a frame and the pages placed for them; pages placed again as the memory table moved and those that changed; entries written and cleared, split pages and their mixed sub-pages written; values given, retired and freed; windows let go unused and values let go for room; pieces with no value, pages with no split value, pieces past a slot's 15 (RAVANA_ADDRESS_MAP); submissions that kept its places current, and a submission the windows and other copies the write log keeps asked, the KiB brought up, the buffer objects under an open write lock sent and the microseconds (RAVANA_ADDRESS_KEPT)"
    );
}
