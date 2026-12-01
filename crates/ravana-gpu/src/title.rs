//! Title memory on the GPU. Every section of the game's GPU-visible memory
//! is an arena, and the page directory names, for every page the game
//! maps, the window and offset where shaders find it. The console memory
//! manager's events keep both in step as the game maps, unmaps and frees
//! memory, from the first allocation on.
//!
//! The PC's driver pins every page of a section when it opens it as a
//! heap, at about half a millisecond per MiB, and opening two at once is
//! slower than one after another; so arenas open on a thread of their own,
//! in the order they appear, once the device exists. Until an arena is
//! open its windows are views of nothing. Work that must see every arena
//! waits with [`Title::wait_open`]; queues hold each submission until
//! every arena made before it is open ([`Title::opened_through`]).
//!
//! An arena whose section is gone keeps its heap and its windows until
//! every queue has passed the work submitted before, and a little longer
//! for threads that looked it up then; [`Title::reclaim`] frees it after.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::memory::{Class, Event, Section as Shown};
use ravana_sys::section::Section;
use windows::Win32::Foundation::{E_POINTER, HANDLE};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_GPU_UPLOAD, D3D12_RANGE,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON, ID3D12Device,
    ID3D12Resource,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};

use crate::arena::{self, Arena, Placed};
use crate::directory::{self, Directory, PAGE, PAGE_BITS, PAGES};
use crate::remap::{self, Remap};
use crate::timeline::Stamp;
use crate::views::{DIRECTORY_VIEW, FIRST_WINDOW, MOST_VIEWS, Views, WINDOWS};

/// How long a retired arena is kept after the GPU has passed it, for
/// threads that looked it up just before it went.
const RETIRED_GRACE: Duration = Duration::from_secs(2);

/// How long work waits for the arena it needs to open before it is logged
/// and goes on without it: only an opener that is stuck takes this long.
const OPEN_LIMIT: Duration = Duration::from_secs(60);

/// The time between two report lines when nothing but the directory
/// changed.
const REPORT_EVERY: Duration = Duration::from_secs(30);

/// The game's memory on the GPU.
static TITLE: LazyLock<Title> = LazyLock::new(Title::new);

/// What exists once the PC's device does.
#[derive(Debug)]
struct Host {
    /// The device.
    device: ID3D12Device,
    /// The views programs index.
    views: Views,
    /// The directory's GPU copy.
    directory: ID3D12Resource,
}

/// The arenas by section, the free windows, and the arenas gone.
#[derive(Debug, Default)]
struct Book {
    /// Arenas by section id.
    arenas: HashMap<u64, &'static Arena>,
    /// Free runs of window slots: first slot to count.
    free: BTreeMap<u32, u32>,
    /// Arenas whose sections are gone, kept until the GPU is done with
    /// them, oldest first.
    retired: VecDeque<Retired>,
    /// When the last report line went out, and the writes then.
    reported: Option<(Instant, u64, usize, usize)>,
}

/// An arena whose section is gone, and what must pass before it is freed.
#[derive(Debug)]
struct Retired {
    /// The arena.
    arena: &'static Arena,
    /// The work submitted before it went.
    stamp: Stamp,
    /// When it went.
    since: Instant,
    /// The arenas put in line to open by then, which the opener must have
    /// taken so it no longer holds this one.
    generation: u64,
}

impl Book {
    /// Takes `count` consecutive window slots, first-fit.
    fn take_windows(&mut self, count: u32) -> Option<u32> {
        let (start, length) = self
            .free
            .iter()
            .find(|&(_, &length)| length >= count)
            .map(|(&start, &length)| (start, length))?;
        self.free.remove(&start);
        if length > count {
            self.free.insert(start + count, length - count);
        }
        Some(start)
    }

    /// Gives window slots `windows` back, joined with free neighbours.
    fn give_windows(&mut self, windows: std::ops::Range<u32>) {
        let mut start = windows.start;
        let mut length = windows.end - windows.start;
        let before = self
            .free
            .range(..start)
            .next_back()
            .map(|(&first, &run)| (first, run));
        if let Some((first, run)) = before
            && first + run == start
        {
            self.free.remove(&first);
            start = first;
            length += run;
        }
        if let Some(run) = self.free.remove(&windows.end) {
            length += run;
        }
        self.free.insert(start, length);
    }
}

/// Arenas waiting to be opened, and how many are waiting or opening.
#[derive(Debug, Default)]
struct Queue {
    /// Arenas waiting, oldest first.
    arenas: VecDeque<&'static Arena>,
    /// Arenas waiting or being opened.
    waiting: usize,
    /// When the current run of openings began, its arenas and bytes so
    /// far, and the memory figures before it.
    run: Option<(Instant, usize, u64, Usage)>,
    /// Each arena's place in line, by section id: it is done once the
    /// opener is done with that many.
    places: HashMap<u64, u64>,
}

/// Memory figures, in MiB: the process's working set, the PC's free
/// memory, and the PC's committed memory. The driver pins arena pages
/// outside the working set, so the PC's figures tell what arenas cost.
#[derive(Debug, Clone, Copy, Default)]
struct Usage {
    /// The process's working set.
    working_set: u64,
    /// Physical memory free on the PC.
    free: u64,
    /// Memory committed on the PC.
    committed: u64,
}

impl Usage {
    /// The figures now.
    fn now() -> Self {
        let (working_set, _) = working_set();
        let status = ravana_sys::memory::status().unwrap_or(ravana_sys::memory::MemoryStatus {
            total_physical: 0,
            available_physical: 0,
            commit_limit: 0,
            commit_available: 0,
        });
        Self {
            working_set: working_set as u64 >> 20,
            free: status.available_physical >> 20,
            committed: status.commit_limit.saturating_sub(status.commit_available) >> 20,
        }
    }
}

/// Where a range of the game's memory is for fixed-function GPU work.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Resolved {
    /// The arena buffer holding it.
    pub(crate) buffer: &'static ID3D12Resource,
    /// Its first byte's offset in the buffer.
    pub(crate) offset: u64,
    /// Its first byte's GPU address.
    pub(crate) gpu: u64,
}

/// The game's memory on the GPU: arenas, windows and the page directory.
#[derive(Debug)]
pub(crate) struct Title {
    /// The page directory.
    directory: Directory,
    /// The arena each window slot shows, from [`FIRST_WINDOW`].
    windows: Box<[AtomicPtr<Arena>]>,
    /// The arenas, the free windows and the arenas gone.
    book: Mutex<Book>,
    /// What exists once the device does.
    host: OnceLock<Host>,
    /// Arenas waiting to be opened.
    queue: Mutex<Queue>,
    /// Woken when an arena waits to be opened.
    work: Condvar,
    /// Woken when no arena waits to be opened.
    idle: Condvar,
    /// Pages mapped past the directory's reach, which shaders cannot see.
    beyond: AtomicU64,
    /// Sections that could not become arenas.
    refused: AtomicU64,
    /// Arenas put in line to open so far.
    made: AtomicU64,
    /// Arenas the opener has taken and finished with, opened or not.
    done: AtomicU64,
    /// Whether the views and the directory's GPU copy exist and every
    /// arena made before is in line.
    attached: AtomicBool,
}

impl Title {
    /// Nothing mapped, no device yet.
    pub(crate) fn new() -> Self {
        Self {
            directory: Directory::new(),
            windows: std::iter::repeat_with(|| AtomicPtr::new(std::ptr::null_mut()))
                .take(usize::try_from(WINDOWS).unwrap_or(0))
                .collect(),
            book: Mutex::new(Book {
                free: BTreeMap::from([(FIRST_WINDOW, WINDOWS)]),
                ..Book::default()
            }),
            host: OnceLock::new(),
            queue: Mutex::new(Queue::default()),
            work: Condvar::new(),
            idle: Condvar::new(),
            beyond: AtomicU64::new(0),
            refused: AtomicU64::new(0),
            made: AtomicU64::new(0),
            done: AtomicU64::new(0),
            attached: AtomicBool::new(false),
        }
    }

    /// Locks the queue of arenas to open.
    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts `arena` in line to be opened.
    fn enqueue(&self, arena: &'static Arena) {
        let mut queue = self.queue();
        queue.arenas.push_back(arena);
        queue.waiting += 1;
        let place = self.made.fetch_add(1, Ordering::AcqRel) + 1;
        queue.places.insert(arena.id(), place);
        drop(queue);
        self.work.notify_one();
    }

    /// How many arenas have been put in line to open: work submitted now
    /// needs that many done.
    pub(crate) fn generation(&self) -> u64 {
        self.made.load(Ordering::Acquire)
    }

    /// How many arenas put in line are done: open, or never to be.
    pub(crate) fn done(&self) -> u64 {
        self.done.load(Ordering::Acquire)
    }

    /// Whether the first `generation` arenas put in line are done: open,
    /// or never to be.
    pub(crate) fn opened_through(&self, generation: u64) -> bool {
        self.done.load(Ordering::Acquire) >= generation
    }

    /// Waits up to `timeout` until the views and the directory's GPU copy
    /// exist and every arena made before them is in line; whether they do.
    pub(crate) fn wait_attached(&self, timeout: Duration) -> bool {
        let queue = self.queue();
        let (queue, _) = self
            .idle
            .wait_timeout_while(queue, timeout, |_| !self.attached.load(Ordering::Acquire))
            .unwrap_or_else(PoisonError::into_inner);
        drop(queue);
        self.attached.load(Ordering::Acquire)
    }

    /// Where `[va, va + bytes)` lies in the PC's memory when the arena
    /// holding it lives on the card: fixed-function work writing it writes
    /// there too, through a small heap over the blocks holding it, so the
    /// game's CPU reads what it wrote (results it reads back, values it
    /// waits on). `None` for memory not living on the card.
    pub(crate) fn resolve_beside(&self, va: u64, bytes: u64) -> Option<Resolved> {
        let resolved = self.resolve(va, bytes)?;
        let page = usize::try_from(va >> PAGE_BITS).ok()?;
        let (arena, _) = self.locate(page)?;
        if !arena.on_card() {
            return None;
        }
        let device = &self.host.get()?.device;
        let (buffer, offset, gpu) = arena.beside(device, resolved.offset, bytes)?;
        Some(Resolved {
            buffer,
            offset,
            gpu,
        })
    }

    /// Where `[va, va + bytes)` is for fixed-function GPU work. When it is
    /// not there yet because the arena holding `va` is in line to open,
    /// waits until the opener is done with that arena, up to
    /// [`OPEN_LIMIT`], which is logged.
    pub(crate) fn resolve_opened(&self, va: u64, bytes: u64) -> Option<Resolved> {
        if let Some(resolved) = self.resolve(va, bytes) {
            return Some(resolved);
        }
        let page = usize::try_from(va >> PAGE_BITS).ok()?;
        let (arena, _) = self.locate(page)?;
        let queue = self.queue();
        let place = queue.places.get(&arena.id()).copied()?;
        if self.opened_through(place) {
            return None;
        }
        let (queue, waited) = self
            .idle
            .wait_timeout_while(queue, OPEN_LIMIT, |_| !self.opened_through(place))
            .unwrap_or_else(PoisonError::into_inner);
        drop(queue);
        if waited.timed_out() {
            tracing::error!(
                target: "d3d12",
                va = format_args!("{va:#x}"),
                section = arena.id(),
                place,
                done = self.done(),
                "work waited a minute for the arena it needs to open; it goes on without it"
            );
        }
        self.resolve(va, bytes)
    }

    /// Frees the arenas whose sections are gone once every queue has
    /// passed the work submitted before they went, the opener holds none of
    /// them, and [`RETIRED_GRACE`] has passed; their windows are free again
    /// then. Returns how many it freed.
    pub(crate) fn reclaim(&self) -> usize {
        let mut book = self.book();
        if self.host.get().is_some() {
            for arena in book.arenas.values() {
                if arena.release_when_done() {
                    tracing::info!(
                        target: "d3d12",
                        section = arena.id(),
                        mib = arena.bytes() >> 20,
                        "memory living on the card is no longer pinned in the PC's: its heap there is released"
                    );
                }
            }
        }
        let mut freed = 0;
        while let Some(retired) = book.retired.front() {
            let ready = retired.since.elapsed() >= RETIRED_GRACE
                && self.opened_through(retired.generation)
                && retired.stamp.passed();
            if !ready {
                break;
            }
            let Some(retired) = book.retired.pop_front() else {
                break;
            };
            book.give_windows(retired.arena.windows());
            drop(unsafe { Box::from_raw(std::ptr::from_ref(retired.arena).cast_mut()) });
            freed += 1;
        }
        freed
    }

    /// Opens every arena waiting, one after another, until none is left;
    /// returns how many it opened. Logs each run of openings when it ends.
    pub(crate) fn open_pending(&self) -> usize {
        let Some(host) = self.host.get() else {
            return 0;
        };
        let mut opened = 0;
        loop {
            let next = {
                let mut queue = self.queue();
                let next = queue.arenas.pop_front();
                if next.is_some() && queue.run.is_none() {
                    queue.run = Some((Instant::now(), 0, 0, Usage::now()));
                }
                next
            };
            let Some(arena) = next else {
                break;
            };
            if !arena.retired() && arena.open(&host.device) {
                let book = self.book();
                if !arena.retired() {
                    arena.write_windows(&host.views);
                }
                drop(book);
            }
            opened += 1;
            let bytes = arena.bytes();
            let mut queue = self.queue();
            queue.waiting -= 1;
            self.done.fetch_add(1, Ordering::AcqRel);
            if let Some(run) = queue.run.as_mut() {
                run.1 += 1;
                run.2 += bytes;
            }
            self.idle.notify_all();
            crate::gate::wake();
            if queue.waiting == 0 {
                let run = queue.run.take();
                drop(queue);
                if let Some((started, arenas, bytes, before)) = run {
                    let after = Usage::now();
                    tracing::info!(
                        target: "d3d12",
                        arenas,
                        mib = bytes >> 20,
                        ms = started.elapsed().as_millis(),
                        free_ram_mib = format_args!("{} -> {}", before.free, after.free),
                        committed_mib = format_args!("{} -> {}", before.committed, after.committed),
                        working_set_mib = format_args!("{} -> {}", before.working_set, after.working_set),
                        "arenas are open on the GPU"
                    );
                    self.report(true);
                }
            }
        }
        opened
    }

    /// Opens arenas as they come, for ever, below the game's threads'
    /// priority: the opener thread's work.
    fn open_forever(&self) {
        let thread = unsafe { GetCurrentThread() };
        if let Err(error) = unsafe { SetThreadPriority(thread, THREAD_PRIORITY_BELOW_NORMAL) } {
            tracing::debug!(target: "d3d12", %error, "the arena opener keeps its priority");
        }
        loop {
            let queue = self.queue();
            let queue = self
                .work
                .wait_while(queue, |queue| queue.arenas.is_empty())
                .unwrap_or_else(PoisonError::into_inner);
            drop(queue);
            self.open_pending();
        }
    }

    /// Waits up to `timeout` until no arena waits to be opened; whether
    /// none does.
    pub(crate) fn wait_open(&self, timeout: Duration) -> bool {
        let queue = self.queue();
        let (queue, _) = self
            .idle
            .wait_timeout_while(queue, timeout, |queue| queue.waiting > 0)
            .unwrap_or_else(PoisonError::into_inner);
        queue.waiting == 0
    }

    /// The page directory.
    pub(crate) fn directory(&self) -> &Directory {
        &self.directory
    }

    /// Locks the book.
    fn book(&self) -> MutexGuard<'_, Book> {
        self.book.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Follows one change to the game's memory.
    pub(crate) fn follow(&self, event: &Event) {
        match *event {
            Event::Mapped {
                va,
                bytes,
                section,
                offset,
                class,
            } => {
                self.mapped(va, bytes, section, offset, class);
                crate::partial::mapping(|| crate::refresh::touched(va, bytes));
            }
            Event::Unmapped { va, bytes } => self.unmapped(va, bytes),
            Event::Released { section } => self.released(section),
            Event::Written { va, bytes } => {
                crate::guard::writing(va, bytes);
                crate::refresh::touched(va, bytes);
            }
            Event::Classified { .. } => {}
        }
    }

    /// `bytes` of `section` from `offset` now show at `va`, declared
    /// `class` there.
    fn mapped(&self, va: u64, bytes: u64, section: Shown, offset: u64, class: Option<Class>) {
        let Some(arena) = self.arena(section) else {
            return;
        };
        arena.shown_as(class);
        if arena.writes_never_read() {
            crate::guard::shown(va, bytes, arena, offset);
        }
        if arena.on_card() && !arena.writes_never_read() {
            tracing::warn!(
                target: "d3d12",
                section = arena.id(),
                classes = arena.classes(),
                va = format_args!("{va:#x}"),
                "memory living on the card is shown where the CPU may read it; it reads what the card last left in the PC's memory"
            );
        }
        let bytes = bytes.min(arena.bytes().saturating_sub(offset));
        let first = va >> PAGE_BITS;
        for page in 0..bytes.div_ceil(PAGE) {
            match usize::try_from(first + page).ok().filter(|&at| at < PAGES) {
                Some(at) => self.directory.set(at, arena.entry(offset + page * PAGE)),
                None => {
                    self.beyond.fetch_add(1, Ordering::Relaxed);
                }
            }
        }
    }

    /// Nothing shows at `[va, va + bytes)` any more; address fences there
    /// go too.
    fn unmapped(&self, va: u64, bytes: u64) {
        crate::gate::unmapped(va, bytes);
        crate::guard::unshown(va, bytes);
        let first = va >> PAGE_BITS;
        for page in 0..bytes.div_ceil(PAGE) {
            if let Ok(at) = usize::try_from(first + page) {
                self.directory.set(at, 0);
            }
        }
    }

    /// The arena of `section`, made the first time: its windows are taken,
    /// its handle duplicated, and it waits to be opened when the device
    /// exists.
    fn arena(&self, section: Shown) -> Option<&'static Arena> {
        let mut book = self.book();
        if let Some(&arena) = book.arenas.get(&section.id) {
            return Some(arena);
        }
        let made = Arena::windows_for(section.bytes).and_then(|count| {
            let first = book.take_windows(count)?;
            let arena = usize::try_from(section.bytes)
                .ok()
                .and_then(|bytes| {
                    let handle = HANDLE(std::ptr::without_provenance_mut(section.handle));
                    Section::duplicate(handle, bytes).ok()
                })
                .and_then(|copy| Arena::new(section.id, copy, section.bytes, first));
            if arena.is_none() {
                book.give_windows(first..first + count);
            }
            arena
        });
        let Some(arena) = made else {
            let refused = self.refused.fetch_add(1, Ordering::Relaxed) + 1;
            if refused <= 4 || refused.is_power_of_two() {
                tracing::warn!(
                    target: "d3d12",
                    section = section.id,
                    bytes = section.bytes,
                    refused,
                    "a section of the game's memory has no arena; the GPU cannot reach it"
                );
            }
            return None;
        };
        let arena: &'static Arena = Box::leak(Box::new(arena));
        crate::ledger::census::fresh(arena.windows());
        for window in arena.windows() {
            if let Some(slot) = self.window_slot(window) {
                slot.store(std::ptr::from_ref(arena).cast_mut(), Ordering::Release);
            }
        }
        book.arenas.insert(section.id, arena);
        if self.host.get().is_some() {
            self.enqueue(arena);
        }
        tracing::debug!(
            target: "d3d12",
            section = section.id,
            mib = section.bytes >> 20,
            windows = format_args!("{}..{}", arena.windows().start, arena.windows().end),
            tier = ?arena.tier(),
            "arena"
        );
        Some(arena)
    }

    /// The section with id `id` is gone: its arena leaves the windows and
    /// the directory, and is kept until the GPU is done with it.
    fn released(&self, id: u64) {
        let mut book = self.book();
        let Some(arena) = book.arenas.remove(&id) else {
            return;
        };
        arena.retire();
        for window in arena.windows() {
            if let Some(slot) = self.window_slot(window) {
                slot.store(std::ptr::null_mut(), Ordering::Release);
            }
        }
        let forgotten = self.directory.forget_views(arena.windows());
        if let Some(host) = self.host.get() {
            arena.close_windows(&host.views);
        }
        book.retired.push_back(Retired {
            arena,
            stamp: Stamp::now(),
            since: Instant::now(),
            generation: self.generation(),
        });
        tracing::debug!(target: "d3d12", section = id, forgotten, "arena retired");
    }

    /// The slot of window `index` in the window table.
    fn window_slot(&self, index: u32) -> Option<&AtomicPtr<Arena>> {
        let at = index.checked_sub(FIRST_WINDOW)?;
        self.windows.get(usize::try_from(at).ok()?)
    }

    /// The arena window `index` shows.
    fn window_arena(&self, index: u32) -> Option<&'static Arena> {
        let arena = self.window_slot(index)?.load(Ordering::Acquire);
        unsafe { arena.as_ref() }
    }

    /// Bytes of the arena window `index` shows that lie in that window,
    /// once the arena is open; 0 for a window that shows none.
    pub(crate) fn window_bytes(&self, index: u32) -> u64 {
        let Some(shown) = self.window_arena(index) else {
            return 0;
        };
        if shown.gpu_side().is_none() {
            return 0;
        }
        let start = u64::from(index.saturating_sub(shown.windows().start)) * arena::WINDOW;
        shown.bytes().saturating_sub(start).min(arena::WINDOW)
    }

    /// Makes what needs the device on `device`: the views and the
    /// directory's GPU copy, filled from the twin; every arena so far waits
    /// to be opened.
    ///
    /// # Errors
    ///
    /// Returns the device's error when it refuses the views or the
    /// directory.
    pub(crate) fn attach(&self, device: &ID3D12Device) -> windows::core::Result<()> {
        let started = Instant::now();
        let before = Usage::now();
        let capabilities = ravana_d3d::probe::device_capabilities(device);
        let count = match capabilities.max_view_heap {
            0 => MOST_VIEWS,
            most => most.min(MOST_VIEWS),
        };
        let views = Views::new(device, count)?;
        let (copy, mapping) = directory_copy(device)?;
        views.raw(
            DIRECTORY_VIEW,
            Some(&copy),
            0,
            u32::try_from(directory::BYTES / 4).unwrap_or(0),
        );
        crate::sampled::attach(device, &views);
        let host = Host {
            device: device.clone(),
            views,
            directory: copy,
        };
        if self.host.set(host).is_err() {
            return Ok(());
        }
        let Some(host) = self.host.get() else {
            return Ok(());
        };
        let book = self.book();
        let mut arenas: Vec<&'static Arena> = book.arenas.values().copied().collect();
        arenas.sort_by_key(|arena| arena.windows().start);
        for arena in arenas {
            self.enqueue(arena);
        }
        drop(book);
        let queue = self.queue();
        self.attached.store(true, Ordering::Release);
        drop(queue);
        self.idle.notify_all();
        unsafe { self.directory.attach(mapping) };
        let after = Usage::now();
        tracing::info!(
            target: "d3d12",
            ms = started.elapsed().as_millis(),
            views = host.views.count(),
            waiting = self.queue().waiting,
            free_ram_mib = format_args!("{} -> {}", before.free, after.free),
            committed_mib = format_args!("{} -> {}", before.committed, after.committed),
            "the page directory and views are on the GPU"
        );
        Ok(())
    }

    /// The views, once the device exists.
    pub(crate) fn views(&self) -> Option<&Views> {
        self.host.get().map(|host| &host.views)
    }

    /// The directory's GPU copy, once the device exists: where queues copy
    /// remaps to.
    pub(crate) fn directory_copy(&self) -> Option<&ID3D12Resource> {
        self.host.get().map(|host| &host.directory)
    }

    /// Where `[va, va + bytes)` is for fixed-function GPU work: the arena
    /// buffer holding all of it, when its pages lie side by side in one
    /// arena that is open. O(pages), lock-free.
    pub(crate) fn resolve(&self, va: u64, bytes: u64) -> Option<Resolved> {
        let first = usize::try_from(va >> PAGE_BITS).ok()?;
        let last = usize::try_from(va.checked_add(bytes.max(1) - 1)? >> PAGE_BITS).ok()?;
        if last >= PAGES {
            return None;
        }
        let entry = self.directory.entry(first);
        let arena = self.window_arena(directory::view_of(entry))?;
        let base = arena.offset(entry)?;
        for (step, page) in (1..).zip(first + 1..=last) {
            if arena.offset(self.directory.entry(page)) != Some(base + step * PAGE) {
                return None;
            }
        }
        let placed: &'static Placed = arena.gpu_side()?;
        let offset = base + (va & (PAGE - 1));
        if arena.on_card() {
            arena.need(offset, bytes);
        }
        let last_view = directory::view_of(self.directory.entry(last));
        crate::ledger::census::note_views(
            directory::view_of(entry)..last_view.saturating_add(1),
            crate::ledger::census::Evidence::Fixed,
        );
        Some(Resolved {
            buffer: placed.buffer(),
            offset,
            gpu: placed.gpu() + offset,
        })
    }

    /// Copies `out.len()` bytes of the game's memory from `va` into `out`
    /// through Ravana's views of the sections behind it, a page at a time,
    /// so memory the game keeps from the CPU reads too; false when a page is
    /// not mapped to a section.
    #[cfg(test)]
    pub(crate) fn read(&self, va: u64, out: &mut [u8]) -> bool {
        let mut done = 0;
        while done < out.len() {
            let at = va + done as u64;
            let within = at & (PAGE - 1);
            let take = usize::try_from(PAGE - within)
                .unwrap_or(usize::MAX)
                .min(out.len() - done);
            let Ok(page) = usize::try_from(at >> PAGE_BITS) else {
                return false;
            };
            let Some((arena, offset)) = self.locate(page) else {
                return false;
            };
            let Some(part) = out.get_mut(done..done + take) else {
                return false;
            };
            if !arena.read(offset + within, part) {
                return false;
            }
            done += take;
        }
        true
    }

    /// Keeps the arena of section `id` until queue `index` has passed
    /// `value` when its section is already gone; whether the arena is
    /// still there, in use or retired. Work that reads an arena takes its
    /// value before this, so an arena retired after then waits for it too.
    pub(crate) fn keep(&self, id: u64, index: usize, value: u64) -> bool {
        let mut book = self.book();
        if book.arenas.contains_key(&id) {
            return true;
        }
        let Some(retired) = book
            .retired
            .iter_mut()
            .find(|retired| retired.arena.id() == id)
        else {
            return false;
        };
        retired.stamp.mark(index, value);
        true
    }

    /// The arena page `page` shows, and the byte of it there.
    pub(crate) fn locate(&self, page: usize) -> Option<(&'static Arena, u64)> {
        let entry = self.directory.entry(page);
        let arena = self.window_arena(directory::view_of(entry))?;
        Some((arena, arena.offset(entry)?))
    }

    /// `CopyPageMappingsBatchX` at the call: the twin takes the batches'
    /// entries now and the plan of the GPU copy's writes comes back.
    pub(crate) fn remap(
        &self,
        batches: &[(u64, &[remap::PageRange])],
        pool: u64,
        pool_pages: u32,
    ) -> Remap {
        Remap::plan(&self.directory, batches, pool, pool_pages)
    }

    /// Logs the arenas, windows and directory: always when `now`, else when
    /// the arenas changed or [`REPORT_EVERY`] passed.
    pub(crate) fn report(&self, now: bool) {
        let mut book = self.book();
        let arenas = book.arenas.len();
        let opened = book
            .arenas
            .values()
            .filter(|arena| arena.gpu_side().is_some())
            .count();
        let writes = self.directory.writes();
        let (rate, due) = match book.reported {
            Some((when, at, before, open)) => {
                let elapsed = when.elapsed();
                let rate = u128::from(writes - at) * 1000 / elapsed.as_millis().max(1);
                (
                    rate,
                    now || arenas != before || opened != open || elapsed >= REPORT_EVERY,
                )
            }
            None => (0, true),
        };
        if !due {
            return;
        }
        book.reported = Some((Instant::now(), writes, arenas, opened));
        let bytes: u64 = book.arenas.values().map(|arena| arena.bytes()).sum();
        let windows: u32 = book
            .arenas
            .values()
            .map(|arena| arena.windows().end - arena.windows().start)
            .sum();
        let open_ms: u64 = book
            .arenas
            .values()
            .map(|arena| arena.open_micros())
            .sum::<u64>()
            / 1000;
        let largest = book
            .arenas
            .values()
            .map(|arena| arena.bytes())
            .max()
            .unwrap_or(0);
        tracing::info!(
            target: "d3d12",
            arenas,
            opened,
            arena_mib = bytes >> 20,
            largest_mib = largest >> 20,
            windows,
            open_ms,
            retired = book.retired.len(),
            directory_entries = self.directory.mapped(),
            directory_writes = writes,
            writes_per_s = rate,
            beyond_reach = self.beyond.load(Ordering::Relaxed),
            gpu_copy = self.directory.attached(),
            guard_pages_sent = crate::guard::counts()[0],
            guard_faults = crate::guard::counts()[1],
            guard_sends = crate::guard::counts()[2],
            "title memory on the GPU"
        );
        for arena in book.arenas.values() {
            tracing::debug!(
                target: "d3d12",
                section = arena.id(),
                mib = arena.bytes() >> 20,
                classes = arena.classes(),
                "an arena is shown"
            );
        }
    }

    /// Makes the GPU reach the memory of section `id` in `heap`, its mirror
    /// on the card, when the game shows it only as memory shaders write and
    /// the CPU never reads: its windows are written again over the mirror,
    /// and fixed functions find it there. Its pages share the card's memory
    /// with the textures placed in the mirror, as they share the console's.
    pub(crate) fn live_on_card(&self, id: u64, mirror: &crate::mirror::Mirror) {
        if !pools_on_card() {
            return;
        }
        let book = self.book();
        let Some(&arena) = book.arenas.get(&id) else {
            return;
        };
        let Some(host) = self.host.get() else {
            return;
        };
        if arena.retired() || !arena.writes_never_read() {
            return;
        }
        let lives = match mirror {
            crate::mirror::Mirror::Whole(heap) => arena.live_on_card(&host.device, heap),
            crate::mirror::Mirror::Sparse(sparse) => arena.live_on_card_sparse(sparse),
        };
        if !lives {
            tracing::warn!(target: "d3d12", section = id, "the card refused a buffer over a mirror of the game's memory; shaders reach it in the PC's memory");
            return;
        }
        crate::guard::on_card(arena);
        if arena.placed().is_some() {
            arena.write_windows(&host.views);
        }
        tracing::info!(
            target: "d3d12",
            section = id,
            mib = arena.bytes() >> 20,
            "the game's memory lives on the card: shaders reach this pool of targets in its mirror"
        );
    }

    /// The arena of section `id`, while it is in the book.
    pub(crate) fn arena_of(&self, id: u64) -> Option<&'static Arena> {
        self.book().arenas.get(&id).copied()
    }

    /// The arenas living on the card now.
    pub(crate) fn on_card_arenas(&self) -> Vec<&'static Arena> {
        self.book()
            .arenas
            .values()
            .copied()
            .filter(|arena| arena.on_card() && !arena.retired())
            .collect()
    }

    /// Whether the game shows section `id` only as memory shaders write and
    /// its CPU only writes.
    pub(crate) fn writes_never_read(&self, id: u64) -> bool {
        self.book()
            .arenas
            .get(&id)
            .is_some_and(|arena| arena.writes_never_read())
    }

    /// The section holding the game's address `va` and the byte of it
    /// there, when an arena shows it.
    pub(crate) fn section_of(&self, va: u64) -> Option<(u64, u64)> {
        let (arena, offset) = self.locate(usize::try_from(va >> PAGE_BITS).ok()?)?;
        Some((arena.id(), offset + (va & (PAGE - 1))))
    }
}

/// Whether pools of targets the CPU never reads live on the card
/// ([`Title::live_on_card`]): unless `RAVANA_POOLS_ON_CARD=0`.
fn pools_on_card() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("RAVANA_POOLS_ON_CARD").is_none_or(|value| value != "0"))
}

/// Follows a change to the game's memory: the console memory manager calls
/// this for every mapping, unmapping and release, in order.
pub fn memory_event(event: &Event) {
    TITLE.follow(event);
}

/// Makes every directory entry written so far reach the GPU; queues call
/// this before each submission.
pub(crate) fn publish() {
    directory::publish();
}

/// The game's memory on the GPU.
pub(crate) fn title() -> &'static Title {
    &TITLE
}

/// Puts the game's memory on `device` once for the whole test run, as the
/// device thread does in the game.
#[cfg(test)]
pub(crate) fn attach_for_tests(device: &ID3D12Device) {
    static ATTACHED: std::sync::Once = std::sync::Once::new();
    ATTACHED.call_once(|| attach(device));
}

/// Puts the game's memory on the PC's `device`, once it exists, starts the
/// thread that opens its arenas, and the memory probe when asked for.
pub(crate) fn attach(device: &ID3D12Device) {
    if let Err(error) = TITLE.attach(device) {
        tracing::error!(target: "d3d12", %error, "the game's memory could not be put on the GPU");
        return;
    }
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana arenas"))
        .spawn(|| TITLE.open_forever());
    if let Err(error) = spawned {
        tracing::error!(target: "d3d12", %error, "no thread to open the game's memory on the GPU");
        return;
    }
    crate::probe::start(device);
}

/// The directory's GPU copy in video memory the CPU writes through
/// Resizable BAR, and the CPU's mapping of it.
///
/// # Errors
///
/// Returns the device's error when it refuses the buffer or its mapping.
fn directory_copy(device: &ID3D12Device) -> windows::core::Result<(ID3D12Resource, *mut u64)> {
    let properties = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_GPU_UPLOAD,
        ..Default::default()
    };
    let desc = arena::buffer_desc(directory::BYTES, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    let mut resource: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &raw const properties,
            D3D12_HEAP_FLAG_NONE,
            &raw const desc,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &raw mut resource,
        )
    }?;
    let resource = resource.ok_or_else(|| windows::core::Error::from(E_POINTER))?;
    crate::budget::keep(&resource, crate::budget::Keep::Always);
    let mut mapping: *mut std::ffi::c_void = std::ptr::null_mut();
    let read = D3D12_RANGE { Begin: 0, End: 0 };
    unsafe { resource.Map(0, Some(&raw const read), Some(&raw mut mapping)) }?;
    if mapping.is_null() {
        return Err(windows::core::Error::from(E_POINTER));
    }
    Ok((resource, mapping.cast()))
}

/// The process's working set and private commit, in bytes.
fn working_set() -> (usize, usize) {
    let mut counters = PROCESS_MEMORY_COUNTERS {
        cb: u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS>()).unwrap_or(0),
        ..Default::default()
    };
    let process = unsafe { GetCurrentProcess() };
    let size = counters.cb;
    match unsafe { GetProcessMemoryInfo(process, &raw mut counters, size) } {
        Ok(()) => (counters.WorkingSetSize, counters.PagefileUsage),
        Err(_) => (0, 0),
    }
}
