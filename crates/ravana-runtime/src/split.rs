//! Where the game's own time goes, `RAVANA_GAME_SPLIT=1`, as a run needs to
//! tell before any of it is cut. The game's render thread is sampled about
//! 500 times a second: it is frozen, its registers and the words of its
//! stack are read, and it runs again before anything else is done. Each
//! sample is put down to one of:
//! - the game's own code;
//! - a call into Ravana, running or waiting inside it;
//! - the handling of a fault;
//! - a wait the game made itself, by the place in its code that made it;
//! - the system's code under the game, or other libraries;
//! - nothing known.
//!
//! The render thread is the one that spent longest in the game's render
//! phases in the second before, else the busiest thread the game started.
//! The phases are timed on the threads that record them, each without the
//! phases it calls, with whether the thread entering them ran on the
//! processor's fastest cores. Once a second every thread of the process is
//! read for its processor time, its name, whose code started it, and the
//! kind of core it would rather run on.
//!
//! Two lines a meter second tell:
//! - the render thread's frame in milliseconds by what it did, the waits
//!   that took longest and the phases;
//! - every thread's processor time a frame, the busiest named.
//!
//! With the switch the game's waits are timed too (`crate::waits`). Off, a
//! phase costs one load of the switch and nothing samples.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ravana_core::switches::{Flag, Rule};
use windows::Wdk::System::Threading::{NtQueryInformationThread, THREADINFOCLASS};
use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, HLOCAL, LocalFree};
use windows::Win32::System::Diagnostics::Debug::{CONTEXT, CONTEXT_FLAGS, GetThreadContext};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
};
use windows::Win32::System::Kernel::PROCESSOR_NUMBER;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentProcessorNumberEx, GetCurrentThreadId, GetThreadDescription,
    GetThreadIdealProcessorEx, GetThreadTimes, OpenThread, ResumeThread, SuspendThread,
    THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_QUERY_LIMITED_INFORMATION,
    THREAD_SUSPEND_RESUME,
};
use windows::core::{PCSTR, s, w};

/// `RAVANA_GAME_SPLIT`, only with 1.
static GAME_SPLIT: Flag = Flag::new("RAVANA_GAME_SPLIT", Rule::OnlyIfOne);

#[cfg(test)]
thread_local! {
    /// Whether a test on this thread splits the game's time whatever the
    /// switch says.
    pub(crate) static TESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether the game's time is split: the switch, or a test on this thread.
pub(crate) fn on() -> bool {
    #[cfg(test)]
    if TESTED.get() {
        return true;
    }
    GAME_SPLIT.on()
}

/// How long the sampler rests between samples.
const PERIOD: Duration = Duration::from_millis(2);

/// The words of a stack read above its pointer at a sample: 4 KiB.
const WORDS: usize = 512;

/// The waits the line names.
const WAITS_TOLD: usize = 5;

/// The phases the line names.
const PHASES_TOLD: usize = 8;

/// The threads the line names.
const THREADS_TOLD: usize = 12;

/// `CONTEXT_CONTROL` for x64: the instruction and stack pointers.
const CONTEXT_CONTROL: u32 = 0x0010_0001;

/// `ThreadBasicInformation`.
const BASIC_INFORMATION: THREADINFOCLASS = THREADINFOCLASS(0);

/// A run of addresses: its first and its end.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Span {
    /// The first address.
    start: usize,
    /// The address past the last.
    end: usize,
}

impl Span {
    /// Whether `at` lies inside.
    const fn holds(self, at: usize) -> bool {
        self.start <= at && at < self.end
    }
}

/// Where the sampler tells code apart.
#[derive(Debug, Clone, Default)]
struct Map {
    /// The game's code.
    game: Span,
    /// The game's image's first byte, which wait places are told from.
    game_base: usize,
    /// Ravana's code.
    ravana: Span,
    /// The system's images: the native layer, the base and the kernel
    /// libraries and the window system's calls.
    system: Vec<Span>,
    /// The system calls that wait or yield.
    waits: Vec<Span>,
    /// Where faults are handed to their handlers.
    dispatcher: Span,
}

/// What a sample of the render thread found it doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Doing {
    /// The game's own code.
    Game,
    /// A call into Ravana, running.
    Ravana,
    /// A call into Ravana, waiting inside it.
    RavanaWait,
    /// A fault, being handled.
    Fault,
    /// A wait the game made itself, by the offset in its image of the
    /// place that made it.
    Wait(usize),
    /// The system's code under the game.
    System,
    /// Other libraries under the game.
    Libraries,
    /// Nothing known.
    Unknown,
}

/// How many kinds of sample are counted.
const KINDS: usize = 8;

impl Doing {
    /// Its place among the counts.
    const fn index(self) -> usize {
        match self {
            Self::Game => 0,
            Self::Ravana => 1,
            Self::RavanaWait => 2,
            Self::Fault => 3,
            Self::Wait(_) => 4,
            Self::System => 5,
            Self::Libraries => 6,
            Self::Unknown => 7,
        }
    }
}

/// Whose code a run of stack words came back to first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    /// Ravana's.
    Ravana,
    /// The game's, at that return address.
    Game(usize),
}

/// What a sample of `leaf`, the frozen instruction pointer, with `words`
/// read above the stack pointer, was doing, as `map` tells code apart: the
/// game's code at the leaf is the game's; else the first word that is
/// Ravana's code or the game's names whose call it is, a wait at the leaf
/// telling Ravana's waits and the game's apart, and the fault dispatcher
/// met before it names the handling of a fault.
fn classify(leaf: usize, words: &[usize], map: &Map) -> Doing {
    if map.game.holds(leaf) {
        return Doing::Game;
    }
    let mut dispatched = map.dispatcher.holds(leaf);
    let mut owner = map.ravana.holds(leaf).then_some(Owner::Ravana);
    for &word in words {
        if map.dispatcher.holds(word) {
            dispatched = true;
        }
        if map.game.holds(word) {
            owner = owner.or(Some(Owner::Game(word)));
            break;
        }
        if owner.is_none() && map.ravana.holds(word) {
            owner = Some(Owner::Ravana);
        }
    }
    if dispatched {
        return Doing::Fault;
    }
    let waiting = map.waits.iter().any(|span| span.holds(leaf));
    match owner {
        Some(Owner::Ravana) if waiting => Doing::RavanaWait,
        Some(Owner::Ravana) => Doing::Ravana,
        Some(Owner::Game(site)) if waiting => Doing::Wait(site.saturating_sub(map.game_base)),
        Some(Owner::Game(_)) if map.system.iter().any(|span| span.holds(leaf)) => Doing::System,
        Some(Owner::Game(_)) => Doing::Libraries,
        None => Doing::Unknown,
    }
}

/// The samples taken, by [`Doing::index`], since the line last spoke.
static SAMPLES: [AtomicU64; KINDS] = [const { AtomicU64::new(0) }; KINDS];

/// The nanoseconds the render thread stood frozen for its samples since
/// the line last spoke.
static FROZEN: AtomicU64 = AtomicU64::new(0);

/// The waits the game made itself, by place, as the sampler last handed
/// them over, and the samples of each.
static WAIT_PLACES: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());

/// The thread sampled, by id, and its name, as last chosen.
static SAMPLED: Mutex<(u32, String)> = Mutex::new((0, String::new()));

/// The phase numbers kept apart, the last slot for any other.
const PHASE_SLOTS: usize = ravana_graphics::phase::PHASES + 1;

/// The nanoseconds each phase spent, without the phases it called, since
/// the line last spoke.
static PHASE_NANOS: [AtomicU64; PHASE_SLOTS] = [const { AtomicU64::new(0) }; PHASE_SLOTS];

/// The phases entered on one of the processor's fastest cores, and on a
/// slower one, since the line last spoke.
static PHASE_CORES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The nanoseconds each thread spent in its outermost phases since the
/// sampler last chose the thread to sample.
static PHASE_THREADS: Mutex<Vec<(u32, u64)>> = Mutex::new(Vec::new());

thread_local! {
    /// The nanoseconds of the phases called by each phase open on this
    /// thread, innermost last.
    static NESTED: RefCell<Vec<u64>> = const { RefCell::new(Vec::new()) };
}

/// The slot phase `number` is counted in.
fn phase_slot(number: u16) -> usize {
    usize::from(number).min(PHASE_SLOTS - 1)
}

/// `elapsed` in nanoseconds.
fn nanos(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX)
}

/// Whether each logical processor sits on one of the fastest cores, by
/// group and number; read once.
fn fast_cores() -> &'static HashMap<(u16, u8), bool> {
    static FAST: OnceLock<HashMap<(u16, u8), bool>> = OnceLock::new();
    FAST.get_or_init(|| {
        ravana_sys::cpu::fast_processors()
            .unwrap_or_default()
            .into_iter()
            .collect()
    })
}

/// Whether the logical processor `processor` sits on one of the fastest
/// cores; none for one the CPU sets do not name.
fn fast(processor: PROCESSOR_NUMBER) -> Option<bool> {
    fast_cores()
        .get(&(processor.Group, processor.Number))
        .copied()
}

/// A phase entered on a thread, timed until [`phase_left`].
#[derive(Debug)]
pub(crate) struct Entered {
    /// The slot it is counted in.
    slot: usize,
    /// When it was entered.
    began: Instant,
}

/// Phase `number` is entered on the calling thread: counted by the kind
/// of core the thread runs on now, and timed until [`phase_left`] is given
/// what this gives; none with the switch off.
pub(crate) fn phase_entered(number: u16) -> Option<Entered> {
    if !on() {
        return None;
    }
    let processor = unsafe { GetCurrentProcessorNumberEx() };
    if let Some(fast) = fast(processor) {
        PHASE_CORES[usize::from(!fast)].fetch_add(1, Ordering::Relaxed);
    }
    NESTED.with_borrow_mut(|nested| nested.push(0));
    Some(Entered {
        slot: phase_slot(number),
        began: Instant::now(),
    })
}

/// The phase `entered` names is left: its time, without the phases it
/// called, is counted for it and passed to the phase that called it; an
/// outermost phase's whole time counts for its thread.
pub(crate) fn phase_left(entered: Option<Entered>) {
    let Some(entered) = entered else {
        return;
    };
    let total = nanos(entered.began.elapsed());
    let (inner, outermost) = NESTED.with_borrow_mut(|nested| {
        let inner = nested.pop().unwrap_or(0);
        if let Some(caller) = nested.last_mut() {
            *caller = caller.saturating_add(total);
        }
        (inner, nested.is_empty())
    });
    PHASE_NANOS[entered.slot].fetch_add(total.saturating_sub(inner), Ordering::Relaxed);
    if outermost {
        let id = unsafe { GetCurrentThreadId() };
        let mut threads = PHASE_THREADS.lock().unwrap_or_else(PoisonError::into_inner);
        match threads.iter_mut().find(|(known, _)| *known == id) {
            Some((_, spent)) => *spent = spent.saturating_add(total),
            None => threads.push((id, total)),
        }
    }
}

/// Whose code started a thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// The game's.
    Game,
    /// Ravana's.
    Ravana,
    /// The system's or another library's.
    Other,
}

/// The kind of core a thread would rather run on, by its ideal processor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Core {
    /// One of the fastest.
    Fast,
    /// A slower one.
    Slow,
    /// Not known.
    Unknown,
}

/// A thread of the process the sampler watches.
#[derive(Debug)]
struct Watched {
    /// Its handle, for its times and its ideal processor.
    handle: HANDLE,
    /// Its name.
    name: String,
    /// Whose code started it.
    origin: Origin,
    /// Its processor time when last read, in units of 100 nanoseconds.
    spent: u64,
}

/// One thread's second.
#[derive(Debug, Clone)]
struct Row {
    /// Its id.
    id: u32,
    /// Its name.
    name: String,
    /// Whose code started it.
    origin: Origin,
    /// Its processor time in the second, in units of 100 nanoseconds.
    spent: u64,
    /// The kind of core it would rather run on.
    core: Core,
}

/// Every thread's last second, busiest first, as the sampler last read it,
/// and how long that second was.
static THREADS: Mutex<(Vec<Row>, Duration)> = Mutex::new((Vec::new(), Duration::ZERO));

/// The thread the sampler samples.
#[derive(Debug)]
struct Target {
    /// Its id.
    id: u32,
    /// Its handle, to freeze it and read its registers.
    handle: HANDLE,
    /// Its stack.
    stack: Span,
}

/// The sampler's own state, on its thread alone.
#[derive(Debug)]
struct Sampler {
    /// Where it tells code apart.
    map: Map,
    /// The threads it watches, by id.
    threads: HashMap<u32, Watched>,
    /// The thread it samples.
    target: Option<Target>,
    /// The waits the game made itself, by place, since it last handed
    /// them over.
    places: HashMap<usize, u64>,
    /// When it last read every thread.
    read_at: Instant,
}

/// A thread's registers on sixteen bytes, as Windows reads them in: its
/// record alone is laid out on eight.
#[repr(C, align(16))]
struct Registers(CONTEXT);

/// The words of the stack within `stack` from the stack pointer `rsp`,
/// into `words`, as many as lie below the stack's end: how many.
///
/// # Safety
///
/// `stack` is a thread's stack, every byte from `rsp` to its end
/// committed; the thread does not run while it is read.
unsafe fn copy_stack(rsp: usize, stack: Span, words: &mut [usize; WORDS]) -> usize {
    if !stack.holds(rsp) {
        return 0;
    }
    let count = ((stack.end - rsp) / 8).min(WORDS);
    let from = std::ptr::with_exposed_provenance::<usize>(rsp);
    unsafe { std::ptr::copy_nonoverlapping(from, words.as_mut_ptr(), count) };
    count
}

impl Sampler {
    /// A sampler telling code apart by `map`.
    fn new(map: Map) -> Self {
        Self {
            map,
            threads: HashMap::new(),
            target: None,
            places: HashMap::new(),
            read_at: Instant::now(),
        }
    }

    /// Samples the thread it samples once: frozen, its registers and the
    /// words of its stack read, and run again before anything else; the
    /// sample counted by what it found and the time the thread stood
    /// frozen. A thread that cannot be frozen is let go.
    fn sample(&mut self) {
        let Some(target) = self.target.as_ref() else {
            return;
        };
        let mut words = [0_usize; WORDS];
        let mut context = Registers(CONTEXT {
            ContextFlags: CONTEXT_FLAGS(CONTEXT_CONTROL),
            ..CONTEXT::default()
        });
        let began = Instant::now();
        if unsafe { SuspendThread(target.handle) } == u32::MAX {
            self.let_go();
            return;
        }
        let read = unsafe { GetThreadContext(target.handle, &raw mut context.0) }.is_ok();
        let rsp = usize::try_from(context.0.Rsp).unwrap_or(0);
        let count = if read {
            unsafe { copy_stack(rsp, target.stack, &mut words) }
        } else {
            0
        };
        unsafe { ResumeThread(target.handle) };
        FROZEN.fetch_add(nanos(began.elapsed()), Ordering::Relaxed);
        if !read {
            return;
        }
        let leaf = usize::try_from(context.0.Rip).unwrap_or(0);
        let doing = classify(leaf, &words[..count], &self.map);
        SAMPLES[doing.index()].fetch_add(1, Ordering::Relaxed);
        if let Doing::Wait(place) = doing {
            *self.places.entry(place).or_default() += 1;
        }
    }

    /// Lets go of the thread it samples.
    fn let_go(&mut self) {
        if let Some(target) = self.target.take() {
            let _ = unsafe { CloseHandle(target.handle) };
        }
    }

    /// Reads every thread of the process once: its processor time since
    /// the last read, its name and whose code started it the first time,
    /// and the kind of core it would rather run on; threads gone are let
    /// go. The second's rows are handed to the line, the waits by place
    /// too, and the thread to sample is chosen again.
    fn read_threads(&mut self) {
        let second = self.read_at.elapsed();
        self.read_at = Instant::now();
        let ids = thread_ids();
        self.threads.retain(|id, watched| {
            let alive = ids.contains(id);
            if !alive {
                let _ = unsafe { CloseHandle(watched.handle) };
            }
            alive
        });
        let mut rows = Vec::with_capacity(ids.len());
        for &id in &ids {
            if !self.threads.contains_key(&id)
                && let Some(watched) = watch(id, &self.map)
            {
                self.threads.insert(id, watched);
            }
            let Some(watched) = self.threads.get_mut(&id) else {
                continue;
            };
            let now = spent_of(watched.handle).unwrap_or(watched.spent);
            let spent = now.saturating_sub(watched.spent);
            watched.spent = now;
            rows.push(Row {
                id,
                name: watched.name.clone(),
                origin: watched.origin,
                spent,
                core: ideal_core(watched.handle),
            });
        }
        rows.sort_by_key(|row| std::cmp::Reverse(row.spent));
        let places: Vec<(usize, u64)> = self.places.drain().collect();
        *WAIT_PLACES.lock().unwrap_or_else(PoisonError::into_inner) = places;
        self.choose(&rows);
        *THREADS.lock().unwrap_or_else(PoisonError::into_inner) = (rows, second);
    }

    /// Chooses the thread to sample: the one that spent longest in its
    /// outermost phases since the last choice, else the busiest thread the
    /// game started, by `rows`; kept when it is the one sampled already.
    fn choose(&mut self, rows: &[Row]) {
        let phased =
            std::mem::take(&mut *PHASE_THREADS.lock().unwrap_or_else(PoisonError::into_inner))
                .into_iter()
                .max_by_key(|&(_, spent)| spent)
                .map(|(id, _)| id);
        let busiest = rows
            .iter()
            .find(|row| row.origin == Origin::Game && row.spent > 0)
            .map(|row| row.id);
        let Some(id) = phased.or(busiest) else {
            return;
        };
        if self.target.as_ref().is_some_and(|target| target.id == id) {
            return;
        }
        self.let_go();
        self.target = sampled(id);
        let name = rows
            .iter()
            .find(|row| row.id == id)
            .map_or_else(String::new, |row| row.name.clone());
        *SAMPLED.lock().unwrap_or_else(PoisonError::into_inner) = (id, name);
    }
}

/// The ids of this process's threads.
fn thread_ids() -> Vec<u32> {
    let mut ids = Vec::new();
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) }) else {
        return ids;
    };
    let process = unsafe { GetCurrentProcessId() };
    let mut entry = THREADENTRY32 {
        dwSize: u32::try_from(size_of::<THREADENTRY32>()).unwrap_or(0),
        ..THREADENTRY32::default()
    };
    let mut more = unsafe { Thread32First(snapshot, &raw mut entry) }.is_ok();
    while more {
        if entry.th32OwnerProcessID == process {
            ids.push(entry.th32ThreadID);
        }
        more = unsafe { Thread32Next(snapshot, &raw mut entry) }.is_ok();
    }
    let _ = unsafe { CloseHandle(snapshot) };
    ids
}

/// Thread `id` opened to be watched: its name and whose code started it,
/// as `map` tells; none when it cannot be opened.
fn watch(id: u32, map: &Map) -> Option<Watched> {
    let access = THREAD_QUERY_LIMITED_INFORMATION | THREAD_QUERY_INFORMATION;
    let handle = unsafe { OpenThread(access, false, id) }.ok()?;
    let origin = match crate::notices::start_routine_of(handle) {
        Some(start) if map.game.holds(start) => Origin::Game,
        Some(start) if map.ravana.holds(start) => Origin::Ravana,
        _ => Origin::Other,
    };
    Some(Watched {
        handle,
        name: name_of(handle),
        origin,
        spent: spent_of(handle).unwrap_or(0),
    })
}

/// The name `thread` was given; empty for none.
fn name_of(thread: HANDLE) -> String {
    let Ok(name) = (unsafe { GetThreadDescription(thread) }) else {
        return String::new();
    };
    let text = unsafe { name.to_string() }.unwrap_or_default();
    let _ = unsafe { LocalFree(Some(HLOCAL(name.0.cast::<c_void>()))) };
    text
}

/// `time` as one count of 100 nanoseconds.
fn count(time: FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// The processor time `thread` spent so far, kernel and user, in units of
/// 100 nanoseconds; none when Windows does not say.
fn spent_of(thread: HANDLE) -> Option<u64> {
    let mut times = [FILETIME::default(); 4];
    let [creation, exit, kernel, user] = &mut times;
    unsafe { GetThreadTimes(thread, creation, exit, kernel, user) }.ok()?;
    Some(count(times[2]).saturating_add(count(times[3])))
}

/// The kind of core `thread` would rather run on, by its ideal processor.
fn ideal_core(thread: HANDLE) -> Core {
    let mut processor = PROCESSOR_NUMBER::default();
    if unsafe { GetThreadIdealProcessorEx(thread, &raw mut processor) }.is_err() {
        return Core::Unknown;
    }
    match fast(processor) {
        Some(true) => Core::Fast,
        Some(false) => Core::Slow,
        None => Core::Unknown,
    }
}

/// What Windows says of a thread in `ThreadBasicInformation`.
#[repr(C)]
#[derive(Debug, Default)]
struct BasicInformation {
    /// How it ended, if it did.
    exit_status: i32,
    /// Its thread environment block.
    teb: usize,
    /// Its process's id and its own.
    ids: [usize; 2],
    /// The processors it may run on.
    affinity: usize,
    /// Its current and base priority.
    priorities: [i32; 2],
}

/// The stack of `thread`, from its environment block: its lowest address
/// and its end; none when Windows does not say.
fn stack_of(thread: HANDLE) -> Option<Span> {
    let mut information = BasicInformation::default();
    let length = u32::try_from(size_of::<BasicInformation>()).ok()?;
    let status = unsafe {
        NtQueryInformationThread(
            thread,
            BASIC_INFORMATION,
            (&raw mut information).cast::<c_void>(),
            length,
            std::ptr::null_mut(),
        )
    };
    if status.is_err() || information.teb == 0 {
        return None;
    }
    let mut words = [0_u8; 16];
    if !ravana_sys::safe::read(information.teb + 8, &mut words) {
        return None;
    }
    let end = usize::from_le_bytes(words[..8].try_into().ok()?);
    let start = usize::from_le_bytes(words[8..].try_into().ok()?);
    (start < end).then_some(Span { start, end })
}

/// Thread `id` opened to be sampled, with its stack; none when it cannot
/// be opened, is the calling thread, or its stack is not known.
fn sampled(id: u32) -> Option<Target> {
    if id == unsafe { GetCurrentThreadId() } {
        return None;
    }
    let access = THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION;
    let handle = unsafe { OpenThread(access, false, id) }.ok()?;
    let stack = stack_of(handle);
    if stack.is_none() {
        let _ = unsafe { CloseHandle(handle) };
    }
    stack.map(|stack| Target { id, handle, stack })
}

/// Reads a little-endian `u32` at `at`, through the guarded copy.
fn read_u32(at: usize) -> Option<u32> {
    let mut bytes = [0_u8; 4];
    ravana_sys::safe::read(at, &mut bytes).then(|| u32::from_le_bytes(bytes))
}

/// The code of the image whose first byte is `base`, from its headers:
/// where its code starts and how long it runs, or its whole image with
/// `whole`; none for no image there.
fn span_of(base: usize, whole: bool) -> Option<Span> {
    if base == 0 {
        return None;
    }
    let headers = base.checked_add(usize::try_from(read_u32(base + 0x3C)?).ok()?)?;
    let optional = headers.checked_add(24)?;
    if whole {
        let size = usize::try_from(read_u32(optional + 56)?).ok()?;
        return Some(Span {
            start: base,
            end: base.checked_add(size)?,
        });
    }
    let size = usize::try_from(read_u32(optional + 4)?).ok()?;
    let start = base.checked_add(usize::try_from(read_u32(optional + 20)?).ok()?)?;
    Some(Span {
        start,
        end: start.checked_add(size)?,
    })
}

/// The first byte of the system image `name`; 0 for none loaded.
fn image_of(name: windows::core::PCWSTR) -> usize {
    unsafe { GetModuleHandleW(name) }.map_or(0, |module| module.0.expose_provenance())
}

/// The system calls the native layer exports by `names`, each the first
/// bytes of its stub, where a frozen thread waiting in it stands.
fn stubs(native: usize, names: &[PCSTR]) -> Vec<Span> {
    let module = windows::Win32::Foundation::HMODULE(std::ptr::with_exposed_provenance_mut(native));
    names
        .iter()
        .filter_map(|&name| unsafe { GetProcAddress(module, name) })
        .map(|stub| {
            let start = (stub as *const ()).expose_provenance();
            Span {
                start,
                end: start + 0x20,
            }
        })
        .collect()
}

/// Where the sampler tells code apart in this process, the game's image
/// starting at `game_base`.
fn map(game_base: usize) -> Map {
    let native = image_of(w!("ntdll.dll"));
    let system = [
        native,
        image_of(w!("kernelbase.dll")),
        image_of(w!("kernel32.dll")),
        image_of(w!("win32u.dll")),
    ]
    .into_iter()
    .filter_map(|base| span_of(base, true))
    .collect();
    let waits = stubs(
        native,
        &[
            s!("NtWaitForSingleObject"),
            s!("NtWaitForMultipleObjects"),
            s!("NtWaitForAlertByThreadId"),
            s!("NtDelayExecution"),
            s!("NtYieldExecution"),
            s!("NtRemoveIoCompletion"),
            s!("NtRemoveIoCompletionEx"),
            s!("NtSignalAndWaitForSingleObject"),
            s!("NtWaitForKeyedEvent"),
            s!("NtWaitForWorkViaWorkerFactory"),
        ],
    );
    let dispatcher = stubs(native, &[s!("KiUserExceptionDispatcher")])
        .first()
        .map_or(Span::default(), |span| Span {
            start: span.start,
            end: span.start + 0x100,
        });
    let own = (map as fn(usize) -> Map as *const ()).expose_provenance();
    let ravana = ravana_sys::process::module_at(own)
        .and_then(|(_, base)| span_of(base, false))
        .unwrap_or_default();
    Map {
        game: span_of(game_base, false).unwrap_or_default(),
        game_base,
        ravana,
        system,
        waits,
        dispatcher,
    }
}

/// Starts the sampler for the game's image at `base`, with the switch on,
/// once; its lines join the meter's.
pub(crate) fn start(base: usize) {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if !on() || STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let map = map(base);
    let spawned = std::thread::Builder::new()
        .name(String::from("ravana-split"))
        .spawn(move || {
            let mut sampler = Sampler::new(map);
            loop {
                if sampler.read_at.elapsed() >= Duration::from_secs(1) {
                    sampler.read_threads();
                }
                sampler.sample();
                std::thread::sleep(PERIOD);
            }
        });
    if spawned.is_err() {
        tracing::warn!(target: "host", "the game's time could not be split: no thread to sample it (RAVANA_GAME_SPLIT)");
        return;
    }
    ravana_graphics::output::meter::add_speaker(speak_render);
    ravana_graphics::output::meter::add_speaker(speak_threads);
    tracing::info!(target: "host", "the game's time is split: its render thread sampled, its phases timed and every thread read, two lines a second (RAVANA_GAME_SPLIT)");
}

/// `part` of `whole` in milliseconds a frame of `frames`, the whole being
/// the second's wall time.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's samples and frames are far below 2^52"
)]
fn share_ms(part: u64, whole: u64, frames: u64) -> f64 {
    if whole == 0 {
        return 0.0;
    }
    part as f64 / whole as f64 * 1000.0 / frames.max(1) as f64
}

/// `nanos` in milliseconds a frame of `frames`.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's nanoseconds are far below 2^52"
)]
fn ms_a_frame(nanos: u64, frames: u64) -> f64 {
    nanos as f64 / 1e6 / frames.max(1) as f64
}

/// The `told` biggest of `tallies`, biggest first.
fn biggest<T: Copy>(tallies: &[(T, u64)], told: usize) -> Vec<(T, u64)> {
    let mut sorted: Vec<(T, u64)> = tallies
        .iter()
        .copied()
        .filter(|&(_, tally)| tally > 0)
        .collect();
    sorted.sort_by_key(|entry| std::cmp::Reverse(entry.1));
    sorted.truncate(told);
    sorted
}

/// The render thread's line for a meter second of `frames` frames: its
/// frame in milliseconds by what the samples found it doing, the samples
/// a second and the microseconds it stood frozen for each, the waits it
/// made that took longest by place, the phases that took longest without
/// those they called, and the share of phases entered on the fastest
/// cores; nothing for a second with no sample.
#[expect(
    clippy::cast_precision_loss,
    reason = "a second's samples and nanoseconds are far below 2^52"
)]
fn speak_render(frames: u64, _long: bool) {
    let counts: [u64; KINDS] = std::array::from_fn(|at| SAMPLES[at].swap(0, Ordering::Relaxed));
    let frozen = FROZEN.swap(0, Ordering::Relaxed);
    let phases: Vec<(usize, u64)> = (0..PHASE_SLOTS)
        .map(|slot| (slot, PHASE_NANOS[slot].swap(0, Ordering::Relaxed)))
        .collect();
    let cores = [0, 1].map(|at| PHASE_CORES[at].swap(0, Ordering::Relaxed));
    let total: u64 = counts.iter().sum();
    if total == 0 {
        return;
    }
    let ms = |doing: Doing| format!("{:.2}", share_ms(counts[doing.index()], total, frames));
    let places = WAIT_PLACES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let waits: Vec<String> = biggest(&places, WAITS_TOLD)
        .into_iter()
        .map(|(place, samples)| format!("game+{place:#x}:{:.2}", share_ms(samples, total, frames)))
        .collect();
    let named: Vec<String> = biggest(&phases, PHASES_TOLD)
        .into_iter()
        .map(|(slot, spent)| format!("{slot}:{:.2}", ms_a_frame(spent, frames)))
        .collect();
    let entered = cores[0] + cores[1];
    let on_fast = if entered == 0 {
        String::from("none")
    } else {
        format!("{:.0}%", cores[0] as f64 * 100.0 / entered as f64)
    };
    let (thread, name) = SAMPLED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    tracing::info!(
        target: "host",
        thread,
        name = %name,
        game_ms = %ms(Doing::Game),
        ravana_ms = %ms(Doing::Ravana),
        ravana_wait_ms = %ms(Doing::RavanaWait),
        fault_ms = %ms(Doing::Fault),
        game_wait_ms = %ms(Doing::Wait(0)),
        system_ms = %ms(Doing::System),
        libraries_ms = %ms(Doing::Libraries),
        unknown_ms = %ms(Doing::Unknown),
        samples = total,
        frozen_us = format_args!("{:.1}", frozen as f64 / 1000.0 / total as f64),
        waits = %waits.join(","),
        phases = %named.join(","),
        phases_on_fast_cores = %on_fast,
        "the game's render thread, a frame (RAVANA_GAME_SPLIT)"
    );
}

/// The line of every thread for a meter second of `frames` frames: how
/// many, their processor time a frame by whose code started them, and the
/// busiest named with theirs and the kind of core each would rather run
/// on; nothing before the sampler first read them.
fn speak_threads(frames: u64, _long: bool) {
    let (rows, second) = THREADS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if rows.is_empty() {
        return;
    }
    let scale = |spent: u64| {
        let per_second = nanos(second).max(1);
        ms_a_frame(
            spent.saturating_mul(100).saturating_mul(1_000_000_000) / per_second,
            frames,
        )
    };
    let by = |origin: Origin| {
        let spent: u64 = rows
            .iter()
            .filter(|row| row.origin == origin)
            .map(|row| row.spent)
            .sum();
        format!("{:.2}", scale(spent))
    };
    let busiest: Vec<String> = rows
        .iter()
        .filter(|row| row.spent > 0)
        .take(THREADS_TOLD)
        .map(|row| {
            let origin = match row.origin {
                Origin::Game => "game",
                Origin::Ravana => "ravana",
                Origin::Other => "other",
            };
            let core = match row.core {
                Core::Fast => "fast",
                Core::Slow => "slow",
                Core::Unknown => "any",
            };
            format!(
                "{}#{}:{origin}:{:.2}:{core}",
                row.name,
                row.id,
                scale(row.spent)
            )
        })
        .collect();
    tracing::info!(
        target: "host",
        threads = rows.len(),
        game_ms = %by(Origin::Game),
        ravana_ms = %by(Origin::Ravana),
        other_ms = %by(Origin::Other),
        busiest = %busiest.join(","),
        "every thread's processor time, a frame (RAVANA_GAME_SPLIT)"
    );
}

#[cfg(test)]
mod tests;
