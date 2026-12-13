//! Side-by-side mapping. Mapping and unmapping take a lock of the process
//! that every protection change takes too, and the guards make about
//! 100,000 protection changes a second in the open world: 0.2 to 4 ms a
//! page. One thread waits in that queue once at a time; in a bench of
//! 60,000 views with five threads changing protections, one thread mapped
//! 1,500 pages a second and eight 30,000. So one-page changes are taken in
//! groups of up to 64: their bookkeeping done in order, their calls to
//! Windows made by a pool of threads, their results recorded in order.
//! While views go to the books one thread maps, as the launcher always
//! set; `RAVANA_MAP_THREADS` asks for more, or `auto` for 16 while mapping
//! is busy. Where the game's streaming thread maps, it is lifted above
//! normal for the call and put back where the game had it after.

use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule, Text};
use ravana_watch::{mapping, notices};

use super::pages::{self, Slice};
use super::views::{self, Book};
use super::{PAGE, books, costs, lean};

/// `RAVANA_MAP_THREADS`: how many threads map a group side by side.
static MAP_THREADS: Text = Text::new("RAVANA_MAP_THREADS");

/// `RAVANA_STREAM_PRIORITY`: `0` leaves the streaming thread at the
/// priority the game gave it while it maps.
static STREAM_PRIORITY: Flag = Flag::new("RAVANA_STREAM_PRIORITY", Rule::OnUnlessZero);

/// A group holds at most this many pages.
const GROUP: usize = 64;

/// The pressure window.
const WINDOW: Duration = Duration::from_millis(250);

/// Threads while mapping is busy, with `auto`.
const BUSY_THREADS: usize = 16;

/// Threads an unreadable switch gives.
const UNREADABLE_THREADS: usize = 8;

/// Fewer operations than this run on the calling thread alone.
const SIDE_BY_SIDE: usize = 3;

/// State changes logged at most.
const STATE_LINES: u32 = 200;

/// What `RAVANA_MAP_THREADS` asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// This many threads.
    Threads(usize),
    /// Many while mapping is busy, one otherwise.
    Auto,
}

/// What the switch's text asks for: unset, one thread, as the launcher
/// always set; `auto`; a number clamped to 1 to 32; anything else 8.
pub fn asked_of(text: Option<&str>) -> Asked {
    match text.map(str::trim) {
        None => Asked::Threads(1),
        Some("auto") => Asked::Auto,
        Some(number) => Asked::Threads(
            number
                .parse::<usize>()
                .map_or(UNREADABLE_THREADS, |threads| threads.clamp(1, 32)),
        ),
    }
}

/// What the switch asks for.
fn asked() -> Asked {
    asked_of(MAP_THREADS.get())
}

/// How many threads map a group now: one while any views go to the books,
/// else as the switch asks.
pub fn wanted() -> usize {
    if books::kinds().any() {
        return 1;
    }
    match asked() {
        Asked::Threads(threads) => threads,
        Asked::Auto if BUSY.load(Ordering::Relaxed) => BUSY_THREADS,
        Asked::Auto => 1,
    }
}

/// A thread lifted above normal for a mapping call, put back at the
/// priority it had when this goes.
#[derive(Debug)]
#[must_use = "the thread goes back to its priority when the lift is dropped"]
pub struct Lifted(Option<i32>);

impl Drop for Lifted {
    /// Puts the thread back at the priority it had, where it was lifted.
    fn drop(&mut self) {
        if let Some(level) = self.0 {
            let _ = ravana_sys::cpu::set_current_thread_level(level);
        }
    }
}

/// Lifts the calling thread above normal while it maps when it runs at
/// lowest or below normal, as the game's streaming thread does: on the
/// console nothing else wants its core. The thread goes back to the
/// priority the game gave it once the lift is dropped, at the call's end,
/// so its own work after it never runs above the game's other threads.
pub fn lift() -> Lifted {
    lift_from(
        STREAM_PRIORITY.on(),
        ravana_sys::cpu::current_thread().priority,
    )
}

/// [`lift`] for a thread at `level`, when the switch is `on`.
pub(super) fn lift_from(on: bool, level: i32) -> Lifted {
    if on && matches!(level, -2 | -1) && ravana_sys::cpu::set_current_thread_level(1).is_ok() {
        Lifted(Some(level))
    } else {
        Lifted(None)
    }
}

/// When the pressure window began.
static WINDOW_START: Mutex<Option<Instant>> = Mutex::new(None);

/// Nanoseconds spent in mapping calls in the window.
static SPENT: AtomicU64 = AtomicU64::new(0);

/// Whether the last window was busy.
static BUSY: AtomicBool = AtomicBool::new(false);

/// State changes logged.
static STATE_LOGGED: AtomicU32 = AtomicU32::new(0);

/// Whether a window of `length` in which mapping calls took `spent` is
/// busy: from a quarter of it when the last was not, still while above a
/// twentieth when it was.
pub fn pressed_after(spent: Duration, length: Duration, was_pressed: bool) -> bool {
    let factor = if was_pressed { 20 } else { 4 };
    spent.saturating_mul(factor) > length
}

/// A mapping call under way, for the pressure window.
#[derive(Debug)]
pub struct Pressure(Instant);

/// Begins timing a mapping call.
pub fn pressure() -> Pressure {
    Pressure(Instant::now())
}

impl Drop for Pressure {
    /// Adds the call's time to the window, and closes the window when it
    /// is 250 ms old: its busyness decides the next.
    fn drop(&mut self) {
        let now = Instant::now();
        let spent = u64::try_from(now.duration_since(self.0).as_nanos()).unwrap_or(u64::MAX);
        SPENT.fetch_add(spent, Ordering::Relaxed);
        let mut start = WINDOW_START.lock().unwrap_or_else(PoisonError::into_inner);
        let began = *start.get_or_insert(self.0);
        let length = now.duration_since(began);
        if length < WINDOW {
            return;
        }
        let spent = Duration::from_nanos(SPENT.swap(0, Ordering::Relaxed));
        let was = BUSY.load(Ordering::Relaxed);
        let busy = pressed_after(spent, length, was);
        BUSY.store(busy, Ordering::Relaxed);
        *start = Some(now);
        if busy != was
            && asked() == Asked::Auto
            && STATE_LOGGED.fetch_add(1, Ordering::Relaxed) < STATE_LINES
        {
            tracing::info!(target: "xmem", busy, spent_ms = spent.as_millis(), "mapping pressure changed");
        }
    }
}

/// One page of a group: where, and the slice to show there or none.
#[derive(Debug)]
struct Operation {
    /// The page's address.
    address: usize,
    /// What it shows after, or nothing.
    slice: Option<Slice>,
    /// Whether a host view of its own was there.
    had_view: bool,
    /// Whether the placeholder there is exactly the page.
    own: bool,
}

/// Its system calls' results: bit 0 the unmap worked, bit 1 the map did.
const UNMAPPED: u8 = 1;

/// See [`UNMAPPED`].
const MAPPED: u8 = 2;

/// The system calls of one operation: unmap its own view, then show its
/// slice.
fn calls(operation: &Operation) -> u8 {
    let mut result = 0;
    if operation.had_view {
        let timing = costs::start();
        if unsafe { ravana_sys::vm::unmap_view(operation.address) }.is_ok() {
            result |= UNMAPPED;
        }
        costs::unmap(timing);
    }
    if let Some(slice) = &operation.slice
        && views::show(operation.address, PAGE, slice, operation.own, false)
    {
        result |= MAPPED;
    }
    result
}

/// Operations handed to the pool, claimed one by one.
#[derive(Debug)]
struct Batch {
    /// The operations.
    operations: Vec<Operation>,
    /// The next one to claim.
    next: AtomicUsize,
    /// Results, one per operation.
    results: Vec<AtomicU8>,
    /// Operations finished.
    finished: Mutex<usize>,
    /// Signalled when the last finishes.
    done: Condvar,
}

impl Batch {
    /// Claims and runs operations until none is left.
    fn work(&self) {
        loop {
            let index = self.next.fetch_add(1, Ordering::AcqRel);
            let Some(operation) = self.operations.get(index) else {
                return;
            };
            self.results[index].store(calls(operation), Ordering::Release);
            let mut finished = self.finished.lock().unwrap_or_else(PoisonError::into_inner);
            *finished += 1;
            if *finished == self.operations.len() {
                self.done.notify_all();
            }
        }
    }
}

/// The pool's queue of batches and its wake-up.
#[derive(Debug, Default)]
struct Pool {
    /// Batches with operations left to claim.
    queue: Mutex<VecDeque<Arc<Batch>>>,
    /// Signalled when a batch comes.
    wake: Condvar,
}

/// The pool, started on first use.
static POOL: OnceLock<Pool> = OnceLock::new();

/// The pool, its workers started the first time: one less than the
/// threads asked for, 16 for `auto`, or wanted now, whichever is more.
fn pool() -> &'static Pool {
    POOL.get_or_init(|| {
        let asked = match asked() {
            Asked::Threads(threads) => threads,
            Asked::Auto => BUSY_THREADS,
        };
        let workers = asked.max(wanted()).saturating_sub(1);
        let started = (1..=workers)
            .filter(|number| {
                std::thread::Builder::new()
                    .name(format!("mapping {number}"))
                    .spawn(worker)
                    .is_ok()
            })
            .count();
        tracing::info!(target: "xmem", workers = started, "mapping threads started");
        Pool::default()
    })
}

/// A pool worker: above normal, it takes operations of the oldest batch.
fn worker() {
    let _ = ravana_sys::cpu::set_current_thread_level(1);
    let pool = pool();
    loop {
        let batch = {
            let mut queue = pool.queue.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                while queue.front().is_some_and(|batch| {
                    batch.next.load(Ordering::Acquire) >= batch.operations.len()
                }) {
                    queue.pop_front();
                }
                if let Some(batch) = queue.front() {
                    break Arc::clone(batch);
                }
                queue = pool
                    .wake
                    .wait(queue)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        batch.work();
    }
}

/// What one operation came to: its address, its slice, whether it had a
/// view of its own, and its calls' results.
type Outcome = (usize, Option<Slice>, bool, u8);

/// Runs the system calls of `operations`: on the calling thread for a
/// few, else side by side with the pool, the caller taking its share.
fn run_calls(operations: Vec<Operation>) -> Vec<Outcome> {
    if operations.len() < SIDE_BY_SIDE {
        return operations
            .into_iter()
            .map(|operation| {
                let result = calls(&operation);
                (
                    operation.address,
                    operation.slice,
                    operation.had_view,
                    result,
                )
            })
            .collect();
    }
    let count = operations.len();
    let batch = Arc::new(Batch {
        results: (0..count).map(|_| AtomicU8::new(0)).collect(),
        operations,
        next: AtomicUsize::new(0),
        finished: Mutex::new(0),
        done: Condvar::new(),
    });
    let pool = pool();
    pool.queue
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push_back(Arc::clone(&batch));
    if count > wanted() {
        pool.wake.notify_all();
    } else {
        for _ in 1..count {
            pool.wake.notify_one();
        }
    }
    batch.work();
    let mut finished = batch
        .finished
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    while *finished < count {
        finished = batch
            .done
            .wait(finished)
            .unwrap_or_else(PoisonError::into_inner);
    }
    drop(finished);
    pool.queue
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|queued| !Arc::ptr_eq(queued, &batch));
    batch
        .operations
        .iter()
        .zip(&batch.results)
        .map(|(operation, result)| {
            (
                operation.address,
                operation.slice.clone(),
                operation.had_view,
                result.load(Ordering::Acquire),
            )
        })
        .collect()
}

/// Runs a group of one-page changes (address, slice or none) with the
/// mapping lock and the view book held: the bookkeeping of each in order,
/// their calls side by side, their results in order. True when every
/// change worked.
fn run_group(book: &mut Book, changes: Vec<(usize, Option<Slice>)>) -> bool {
    let mut ok = true;
    let mut operations = Vec::with_capacity(changes.len());
    for (address, slice) in changes {
        let mut had_view = false;
        let mut own = None;
        if let Some(view) = book
            .views
            .get(&address)
            .filter(|view| view.len == PAGE)
            .cloned()
        {
            book.views.remove(&address);
            views::forget_shown(address, PAGE, &view.first);
            notices::unmapping(address, PAGE);
            book.holes.remove(&address);
            if view.book {
                books::let_go(address);
                if slice.is_none() {
                    book.holes.insert(address, PAGE);
                }
                own = Some(true);
            } else {
                had_view = true;
                own = Some(lean());
            }
        } else if views::shown_at(book, address).is_some() {
            views::unmap_range(book, address, PAGE);
        }
        let own = own.unwrap_or_else(|| {
            let hole = book.holes.get(&address) == Some(&PAGE);
            if hole {
                book.holes.remove(&address);
            }
            if slice.is_some() && !(hole && lean()) {
                views::split(address, PAGE);
            }
            true
        });
        operations.push(Operation {
            address,
            slice,
            had_view,
            own,
        });
    }
    for (address, slice, had_view, result) in run_calls(operations) {
        match slice {
            Some(slice) if result & MAPPED != 0 => views::record(book, address, PAGE, slice, false),
            Some(_) => ok = false,
            None if had_view && result & UNMAPPED != 0 => {
                book.holes.insert(address, PAGE);
            }
            None if had_view => ok = false,
            None => {}
        }
    }
    ok
}

/// The game's scatter in groups: up to 64 pages a group, each group under
/// one hold of the mapping lock and the view book, cut where an address
/// repeats; a number no page has is warned of, fails the call and unmaps
/// its address. Pages are addresses and numbers, both 64 KiB aligned.
pub fn scatter(addresses: &[usize], numbers: &[u64]) -> bool {
    let mut ok = true;
    let mut index = 0;
    while index < addresses.len() {
        let _pressure = pressure();
        let timing = costs::start();
        let _change = mapping::change_begins();
        let mut book = views::hold();
        let mut seen = HashSet::new();
        let mut changes = Vec::new();
        let looked = pages::lookup(&numbers[index..(index + GROUP).min(numbers.len())]);
        for found in looked {
            let address = addresses[index];
            if !seen.insert(address) {
                break;
            }
            let number = numbers[index];
            if number != 0 && found.is_none() {
                tracing::warn!(target: "xmem", number = format_args!("{number:#x}"), "the game mapped a page number it does not own");
                ok = false;
            }
            changes.push((address, found));
            index += 1;
        }
        let count = changes.len();
        ok &= run_group(&mut book, changes);
        drop(book);
        costs::call(timing, count);
    }
    ok
}

/// Page-mapping copies in groups: the list made pages, each group under
/// one hold of the mapping lock and the view book, cut at 64 pages, at a
/// destination repeated, or at a source a destination of the group, so no
/// page reads what an earlier one of its group changes. A source showing
/// nothing fails the call and unmaps its destination. `None` when an
/// address is not 64 KiB aligned, for the caller to copy one by one.
pub fn copy_many(list: &[(usize, usize, usize)]) -> Option<bool> {
    let mut pages = Vec::new();
    for &(to, from, len) in list {
        if to % PAGE != 0 || from % PAGE != 0 {
            return None;
        }
        for page in 0..len.div_ceil(PAGE) {
            pages.push((to + page * PAGE, (from != 0).then_some(from + page * PAGE)));
        }
    }
    let mut ok = true;
    let mut index = 0;
    while index < pages.len() {
        let _pressure = pressure();
        let _change = mapping::change_begins();
        let mut book = views::hold();
        let mut destinations = HashSet::new();
        let mut changes = Vec::new();
        while let Some(&(to, from)) = pages.get(index) {
            if changes.len() == GROUP
                || destinations.contains(&to)
                || from.is_some_and(|from| destinations.contains(&from))
            {
                break;
            }
            destinations.insert(to);
            let slice = from.and_then(|from| views::shown_at(&book, from));
            if from.is_some() && slice.is_none() {
                ok = false;
            }
            changes.push((to, slice));
            index += 1;
        }
        ok &= run_group(&mut book, changes);
    }
    Some(ok)
}
