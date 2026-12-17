//! A sampling profiler of the threads applying list calls, for the
//! whole-frames bench with `RAVANA_BENCH_SAMPLES=1`: a thread of its own
//! stops each list thread in turn every 100 microseconds while a frame is
//! applied, reads its registers, walks its stack by the modules' unwind
//! tables and lets it go; at the end the addresses are named through the
//! debug information and the functions told by the samples they were the
//! innermost of and those they were on the stack of.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ravana_core::switches::{Flag, Rule};

/// Whether the bench samples the list threads: `RAVANA_BENCH_SAMPLES=1`.
static SAMPLES: Flag = Flag::new("RAVANA_BENCH_SAMPLES", Rule::OnlyIfOne);

/// The deepest stack walked.
const DEPTH: usize = 48;

/// The samples kept at most.
const MOST: usize = 400_000;

/// The bytes of a thread's registers as Windows keeps them on x64.
const CONTEXT_BYTES: usize = 0x4D0;

/// Where the flags saying which registers to read lie in them.
const FLAGS_AT: usize = 0x30;

/// Where the stack pointer lies in them.
const RSP_AT: usize = 0x98;

/// Where the instruction pointer lies in them.
const RIP_AT: usize = 0xF8;

/// The control, integer and floating-point registers of an x64 thread.
const CONTEXT_FULL: u32 = 0x0010_000B;

/// What a thread handle may do to stop, read and start the thread.
const THREAD_ACCESS: u32 = 0x0002 | 0x0008 | 0x0040;

/// A thread's registers, aligned as Windows wants them.
#[repr(C, align(16))]
struct Context([u8; CONTEXT_BYTES]);

impl Context {
    /// The 64-bit word at byte `at`.
    fn word(&self, at: usize) -> u64 {
        let mut bytes = [0_u8; 8];
        bytes.copy_from_slice(&self.0[at..at + 8]);
        u64::from_le_bytes(bytes)
    }

    /// Sets the 64-bit word at byte `at`.
    fn set_word(&mut self, at: usize, value: u64) {
        self.0[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
}

/// A symbol as the debug help library tells it, with room for its name.
#[repr(C)]
struct Symbol {
    /// The size of the fixed part.
    size_of_struct: u32,
    /// Unused here.
    type_index: u32,
    /// Unused here.
    reserved: [u64; 2],
    /// Unused here.
    index: u32,
    /// Unused here.
    size: u32,
    /// Unused here.
    mod_base: u64,
    /// Unused here.
    flags: u32,
    /// Unused here.
    value: u64,
    /// Unused here.
    address: u64,
    /// Unused here.
    register: u32,
    /// Unused here.
    scope: u32,
    /// Unused here.
    tag: u32,
    /// The name's length.
    name_len: u32,
    /// The room for the name.
    max_name_len: u32,
    /// The name.
    name: [u8; 1024],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    /// The calling thread's id.
    fn GetCurrentThreadId() -> u32;
    /// A handle of the calling process.
    fn GetCurrentProcess() -> *mut c_void;
    /// A handle of the thread `id` with `access`, null when refused.
    fn OpenThread(access: u32, inherit: i32, id: u32) -> *mut c_void;
    /// Stops `thread`; its count of stops before, all ones when refused.
    fn SuspendThread(thread: *mut c_void) -> u32;
    /// Lets `thread` go on; its count of stops before.
    fn ResumeThread(thread: *mut c_void) -> u32;
    /// Reads the registers of the stopped `thread` its flags ask for into
    /// `context`; 0 when refused.
    fn GetThreadContext(thread: *mut c_void, context: *mut Context) -> i32;
    /// Closes `handle`.
    fn CloseHandle(handle: *mut c_void) -> i32;
    /// The unwind entry of the function holding `pc`, its module's base in
    /// `base`; null for a function with none, a leaf.
    fn RtlLookupFunctionEntry(pc: u64, base: *mut u64, history: *mut c_void) -> *mut c_void;
    /// Unwinds `context` one frame by `entry`, the frame of `pc` in the
    /// module at `base`.
    fn RtlVirtualUnwind(
        kind: u32,
        base: u64,
        pc: u64,
        entry: *mut c_void,
        context: *mut Context,
        data: *mut *mut c_void,
        frame: *mut u64,
        pointers: *mut c_void,
    ) -> *mut c_void;
}

#[link(name = "dbghelp")]
unsafe extern "system" {
    /// Readies the debug information of `process`'s modules, looked for in
    /// the folders `path` names, every module loaded when `invade`.
    fn SymInitialize(process: *mut c_void, path: *const u8, invade: i32) -> i32;
    /// The function holding `address` into `symbol`, the bytes past its
    /// start in `displacement`; 0 when none is known.
    fn SymFromAddr(
        process: *mut c_void,
        address: u64,
        displacement: *mut u64,
        symbol: *mut Symbol,
    ) -> i32;
    /// Sets the library's options; those before.
    fn SymSetOptions(options: u32) -> u32;
}

/// Set while a frame is applied, for the sampler to look.
pub(crate) static APPLYING: AtomicBool = AtomicBool::new(false);

/// The sampler: whether to stop, the stacks taken, and its thread.
#[derive(Debug)]
pub(crate) struct Sampler {
    /// Set to end it.
    stop: Arc<AtomicBool>,
    /// The stacks taken, innermost first.
    stacks: Arc<Mutex<Vec<[u64; DEPTH]>>>,
    /// Its thread.
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Sampler {
    /// A sampler of the threads applying list calls, started; none
    /// without the switch.
    pub(crate) fn started() -> Option<Self> {
        if !SAMPLES.on() {
            return None;
        }
        let ids = Arc::new(Mutex::new(Vec::new()));
        let gathered = Arc::clone(&ids);
        crate::list::thin::on_every_thread(move || {
            gathered
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(unsafe { GetCurrentThreadId() });
        });
        let ids: Vec<u32> = ids.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let handles: Vec<usize> = ids
            .iter()
            .map(|&id| unsafe { OpenThread(THREAD_ACCESS, 0, id) }.addr())
            .filter(|&handle| handle != 0)
            .collect();
        let stop = Arc::new(AtomicBool::new(false));
        let stacks = Arc::new(Mutex::new(Vec::with_capacity(MOST)));
        let (stopping, kept) = (Arc::clone(&stop), Arc::clone(&stacks));
        let thread = std::thread::spawn(move || sample(&handles, (&APPLYING, &stopping), &kept));
        Some(Self {
            stop,
            stacks,
            thread: Some(thread),
        })
    }

    /// Stops it and tells the functions the samples fell in, those they
    /// were the innermost of and those they were on the stack of, for each
    /// function `RAVANA_BENCH_SAMPLES_FOCUS` names, a list of names' ends,
    /// the functions it called in them, and for each one
    /// `RAVANA_BENCH_SAMPLES_CALLERS` names the functions that called it.
    #[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
    #[expect(
        clippy::cast_precision_loss,
        reason = "a bench's counts are far below 2^52"
    )]
    pub(crate) fn tell(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let stacks =
            std::mem::take(&mut *self.stacks.lock().unwrap_or_else(PoisonError::into_inner));
        let names = named(&stacks);
        let mut innermost: HashMap<&str, u64> = HashMap::new();
        let mut inclusive: HashMap<&str, u64> = HashMap::new();
        for stack in &stacks {
            let mut seen: Vec<&str> = Vec::new();
            for (depth, &pc) in stack.iter().enumerate().take_while(|&(_, &pc)| pc != 0) {
                let name = names.get(&pc).map_or("?", String::as_str);
                if depth == 0 {
                    *innermost.entry(name).or_default() += 1;
                }
                if !seen.contains(&name) {
                    seen.push(name);
                    *inclusive.entry(name).or_default() += 1;
                }
            }
        }
        let all = stacks.len().max(1) as f64;
        println!("samples of the list threads applying: {}", stacks.len());
        for (variable, callers) in [
            ("RAVANA_BENCH_SAMPLES_FOCUS", false),
            ("RAVANA_BENCH_SAMPLES_CALLERS", true),
        ] {
            let asked = std::env::var(variable).unwrap_or_default();
            for wanted in asked.split(',').filter(|name| !name.is_empty()) {
                let (within, by) = neighbours(&stacks, &names, wanted, callers);
                let told = if callers { "callers" } else { "callees" };
                println!(
                    "{told} of {wanted}: {within} samples, {:.2}% of all",
                    within as f64 * 100.0 / all
                );
                tell_counts(&by, 40, within.max(1) as f64);
            }
        }
        for (title, counts, most) in [
            ("innermost", &innermost, 70),
            ("on the stack", &inclusive, 120),
        ] {
            println!("samples by function, {title}:");
            tell_counts(counts, most, all);
        }
    }
}

/// The samples of `stacks` whose names `names` give that hold a function
/// whose name ends with `wanted`, and how many of them each function held
/// beside it: the one it called, innermost first, `(self)` where it is the
/// innermost; with `callers` the one that called it, outermost first.
fn neighbours<'a>(
    stacks: &[[u64; DEPTH]],
    names: &'a HashMap<u64, String>,
    wanted: &str,
    callers: bool,
) -> (u64, HashMap<&'a str, u64>) {
    let mut by: HashMap<&str, u64> = HashMap::new();
    let mut within = 0_u64;
    for stack in stacks {
        let depth = stack.iter().take_while(|&&pc| pc != 0).count();
        let is_wanted = |at: &usize| {
            names
                .get(&stack[*at])
                .is_some_and(|name| name.ends_with(wanted))
        };
        let at = if callers {
            (0..depth).find(is_wanted)
        } else {
            (0..depth).rev().find(is_wanted)
        };
        let Some(at) = at else {
            continue;
        };
        within += 1;
        let beside = if callers {
            stack.get(at + 1).filter(|&&pc| pc != 0)
        } else {
            at.checked_sub(1).and_then(|inner| stack.get(inner))
        };
        let name = match beside {
            Some(pc) => names.get(pc).map_or("?", String::as_str),
            None if callers => "?",
            None => "(self)",
        };
        *by.entry(name).or_default() += 1;
    }
    (within, by)
}

/// Tells the `most` functions of `counts` with the most samples, each with
/// its share of `whole`.
#[expect(clippy::print_stdout, reason = "a bench tells its numbers")]
#[expect(
    clippy::cast_precision_loss,
    reason = "a bench's counts are far below 2^52"
)]
fn tell_counts(counts: &HashMap<&str, u64>, most: usize, whole: f64) {
    let mut sorted: Vec<(&&str, &u64)> = counts.iter().collect();
    sorted.sort_by(|a, b| b.1.cmp(a.1));
    for (name, count) in sorted.into_iter().take(most) {
        let shown: String = name.chars().take(150).collect();
        println!("  {:6.2}% {count:7} {shown}", *count as f64 * 100.0 / whole);
    }
}

/// Samples the threads `handles` every 100 microseconds while `window`
/// says a frame is applied, until `stop`, each thread stopped, read,
/// walked and let go, its stack kept in `stacks`, nothing allocated while
/// a thread is stopped.
fn sample(
    handles: &[usize],
    (window, stop): (&AtomicBool, &AtomicBool),
    stacks: &Mutex<Vec<[u64; DEPTH]>>,
) {
    let mut context = Box::new(Context([0; CONTEXT_BYTES]));
    let mut taken: Vec<[u64; DEPTH]> = Vec::with_capacity(MOST);
    while !stop.load(Ordering::Relaxed) {
        if !window.load(Ordering::Relaxed) || taken.len() >= MOST {
            std::thread::sleep(Duration::from_micros(200));
            continue;
        }
        for &handle in handles {
            let thread = std::ptr::with_exposed_provenance_mut::<c_void>(handle);
            let mut stack = [0_u64; DEPTH];
            if unsafe { SuspendThread(thread) } == u32::MAX {
                continue;
            }
            context.0.fill(0);
            context.0[FLAGS_AT..FLAGS_AT + 4].copy_from_slice(&CONTEXT_FULL.to_le_bytes());
            if unsafe { GetThreadContext(thread, &raw mut *context) } != 0 {
                walk(&mut context, &mut stack);
            }
            unsafe { ResumeThread(thread) };
            if stack[0] != 0 && taken.len() < MOST {
                taken.push(stack);
            }
        }
        std::thread::sleep(Duration::from_micros(100));
    }
    for &handle in handles {
        unsafe { CloseHandle(std::ptr::with_exposed_provenance_mut(handle)) };
    }
    *stacks.lock().unwrap_or_else(PoisonError::into_inner) = taken;
}

/// Walks the stack of the stopped thread whose registers are `context`
/// into `stack`, innermost first, by the unwind tables of the modules its
/// frames lie in, the innermost frame of none taken as a leaf's; the walk
/// ends at a deeper frame of none, whose return address no table gives, so
/// no word past the thread's stack is read.
fn walk(context: &mut Context, stack: &mut [u64; DEPTH]) {
    for (depth, slot) in stack.iter_mut().enumerate() {
        let pc = context.word(RIP_AT);
        if pc == 0 {
            break;
        }
        *slot = pc;
        let mut base = 0_u64;
        let entry = unsafe { RtlLookupFunctionEntry(pc, &raw mut base, std::ptr::null_mut()) };
        if entry.is_null() {
            let sp = context.word(RSP_AT);
            if sp == 0 || depth > 0 {
                break;
            }
            let back = unsafe {
                std::ptr::with_exposed_provenance::<u64>(usize::try_from(sp).unwrap_or(0)).read()
            };
            context.set_word(RIP_AT, back);
            context.set_word(RSP_AT, sp + 8);
            continue;
        }
        let mut data = std::ptr::null_mut();
        let mut frame = 0_u64;
        unsafe {
            RtlVirtualUnwind(
                0,
                base,
                pc,
                entry,
                context,
                &raw mut data,
                &raw mut frame,
                std::ptr::null_mut(),
            );
        }
    }
}

/// The names of the functions the addresses of `stacks` lie in, through
/// the debug information of the process's modules.
fn named(stacks: &[[u64; DEPTH]]) -> HashMap<u64, String> {
    let process = unsafe { GetCurrentProcess() };
    unsafe { SymSetOptions(0x2 | 0x10) };
    let mut path: Vec<u8> = std::env::current_exe()
        .ok()
        .and_then(|exe| {
            exe.parent()
                .map(|folder| folder.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
        .into_bytes();
    path.push(0);
    unsafe { SymInitialize(process, path.as_ptr(), 1) };
    let mut names = HashMap::new();
    let mut symbol = Box::new(Symbol {
        size_of_struct: 88,
        type_index: 0,
        reserved: [0; 2],
        index: 0,
        size: 0,
        mod_base: 0,
        flags: 0,
        value: 0,
        address: 0,
        register: 0,
        scope: 0,
        tag: 0,
        name_len: 0,
        max_name_len: 1000,
        name: [0; 1024],
    });
    for &pc in stacks.iter().flatten() {
        if pc == 0 || names.contains_key(&pc) {
            continue;
        }
        symbol.size_of_struct = 88;
        symbol.max_name_len = 1000;
        let mut displacement = 0_u64;
        let found =
            unsafe { SymFromAddr(process, pc, &raw mut displacement, &raw mut *symbol) } != 0;
        let name = if found {
            let length = usize::try_from(symbol.name_len).unwrap_or(0).min(1000);
            String::from_utf8_lossy(&symbol.name[..length]).into_owned()
        } else {
            format!("{pc:#x}")
        };
        names.insert(pc, name);
    }
    names
}
