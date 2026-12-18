//! Samples of threads' stacks, for profiles of where a run's processor
//! time goes. A sample stops its thread, reads its registers, copies the
//! words of its stack from its stack pointer up into room made beforehand
//! and lets it run again before anything else is done: nothing is
//! allocated and no lock is taken while it stands, so a thread stopped
//! while it holds the heap's or the loader's lock holds up nothing. The
//! copy is walked afterwards by the unwind tables of the modules its frames
//! lie in, every word of it and every register pointing into the copied
//! part of the stack first moved to point into the copy. A function with
//! no unwind entry is taken for a leaf only where the thread stood, its
//! return address the word at the stack pointer; deeper, the walk ends
//! there, as it ends where the stack pointer leaves the copy or a frame
//! register points neither into the copy nor into the thread's stack.
//!
//! [`names`] names functions through the debug help library, loaded from
//! System32 only when asked; [`tally`] counts samples by function and ranks
//! them; [`profile`] samples groups of threads on a thread of its own.

pub mod names;
pub mod profile;
pub mod tally;

#[cfg(test)]
mod tests;

use std::time::Instant;

use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::Diagnostics::Debug::{
    CONTEXT, CONTEXT_FLAGS, GetThreadContext, IMAGE_RUNTIME_FUNCTION_ENTRY, RtlLookupFunctionEntry,
    RtlVirtualUnwind, UNW_FLAG_NHANDLER,
};
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_READWRITE, VirtualQuery,
};
use windows::Win32::System::Threading::{
    OpenThread, ResumeThread, SuspendThread, THREAD_GET_CONTEXT, THREAD_SUSPEND_RESUME,
    THREAD_SYNCHRONIZE, WaitForSingleObject,
};

use crate::library;

/// The deepest stack walked; frames past it are left out.
pub const DEPTH: usize = 48;

/// The most bytes of a stack copied, from its pointer up.
const COPIED: usize = 64 << 10;

/// The room past the copied bytes that a walk may read and that is never
/// filled: the unwind of the last frames copied may read their saved
/// registers past the copy.
const SLACK: usize = 1 << 20;

/// `CONTEXT_CONTROL | CONTEXT_INTEGER` on x64: what a walk reads.
const CONTEXT_WALKED: u32 = 0x0010_0003;

/// The bytes a system call's stub takes in the native layer, where a
/// thread stopped in the call stands.
const STUB_BYTES: u64 = 0x20;

/// The native layer's system calls that wait or give the processor away.
const NATIVE_WAITS: [&str; 12] = [
    "NtWaitForSingleObject",
    "NtWaitForMultipleObjects",
    "NtWaitForAlertByThreadId",
    "NtDelayExecution",
    "NtYieldExecution",
    "NtRemoveIoCompletion",
    "NtRemoveIoCompletionEx",
    "NtSignalAndWaitForSingleObject",
    "NtWaitForKeyedEvent",
    "NtWaitForWorkViaWorkerFactory",
    "NtReplyWaitReceivePort",
    "NtAlpcSendWaitReceivePort",
];

/// The window system's calls that wait.
const WINDOW_WAITS: [&str; 5] = [
    "NtUserMsgWaitForMultipleObjectsEx",
    "NtUserGetMessage",
    "NtUserWaitMessage",
    "NtGdiDdDDIWaitForSynchronizationObjectFromCpu",
    "NtGdiDdDDIWaitForVerticalBlankEvent",
];

/// A thread's registers on sixteen bytes, as Windows reads and unwinds
/// them: the record alone is laid out on eight.
#[repr(C, align(16))]
struct Registers(CONTEXT);

/// A walked stack, innermost frame first.
#[derive(Debug, Clone, Copy)]
pub struct Frames {
    /// Each frame's instruction address: where the thread stood, then the
    /// return addresses.
    pub at: [u64; DEPTH],
    /// The first address of each frame's function as its unwind entry has
    /// it; 0 where it has none, as the leaf a thread stands in, or a
    /// frame a walk ended at.
    pub starts: [u64; DEPTH],
    /// The frames walked.
    pub depth: usize,
}

impl Default for Frames {
    /// No frame.
    fn default() -> Self {
        Self {
            at: [0; DEPTH],
            starts: [0; DEPTH],
            depth: 0,
        }
    }
}

impl Frames {
    /// The frames walked, each its instruction address and its function's
    /// first address, innermost first.
    pub fn walked(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        let depth = self.depth.min(DEPTH);
        self.at[..depth]
            .iter()
            .copied()
            .zip(self.starts[..depth].iter().copied())
    }
}

/// A thread opened to be sampled.
#[derive(Debug)]
pub struct Sampled {
    /// Its id.
    id: u32,
    /// Its handle, with the rights to stop, read and start it.
    handle: HANDLE,
}

unsafe impl Send for Sampled {}

impl Sampled {
    /// Thread `id` opened to be sampled; none when Windows refuses.
    pub fn open(id: u32) -> Option<Self> {
        let access = THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_SYNCHRONIZE;
        let handle = unsafe { OpenThread(access, false, id) }.ok()?;
        Some(Self { id, handle })
    }

    /// Its id.
    pub fn id(&self) -> u32 {
        self.id
    }

    /// Whether it still runs: an ended thread's id may name a new thread.
    pub fn running(&self) -> bool {
        let waited = unsafe { WaitForSingleObject(self.handle, 0) };
        waited == WAIT_TIMEOUT
    }
}

impl Drop for Sampled {
    /// Closes its handle.
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.handle) };
    }
}

/// The room samples are taken in, made once: the registers read, and the
/// copy of a stack with the slack past it.
pub struct Sampler {
    /// The registers read, then unwound.
    registers: Box<Registers>,
    /// The stack's copy: [`COPIED`] bytes at most and [`SLACK`] past them.
    copy: Box<[u64]>,
}

impl std::fmt::Debug for Sampler {
    /// Its room's size.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Sampler")
            .field("copy_bytes", &(self.copy.len() * 8))
            .finish_non_exhaustive()
    }
}

impl Default for Sampler {
    /// Room made for a sample.
    fn default() -> Self {
        Self {
            registers: Box::new(Registers(CONTEXT::default())),
            copy: vec![0_u64; (COPIED + SLACK) / 8].into_boxed_slice(),
        }
    }
}

impl Sampler {
    /// Samples `thread` into `frames`: stops it, reads its registers,
    /// copies its stack and lets it go, then walks the copy; the
    /// nanoseconds it stood stopped, none when it could not be stopped or
    /// read, `frames` then holding none.
    pub fn take(&mut self, thread: &Sampled, frames: &mut Frames) -> Option<u64> {
        frames.depth = 0;
        let began = Instant::now();
        if unsafe { SuspendThread(thread.handle) } == u32::MAX {
            return None;
        }
        self.registers.0.ContextFlags = CONTEXT_FLAGS(CONTEXT_WALKED);
        let read = unsafe { GetThreadContext(thread.handle, &raw mut self.registers.0) }.is_ok();
        let stack = if read { self.copy_stack() } else { None };
        unsafe { ResumeThread(thread.handle) };
        let stopped = u64::try_from(began.elapsed().as_nanos()).unwrap_or(u64::MAX);
        let stack = stack?;
        self.walk(stack, frames);
        Some(stopped)
    }

    /// Copies the stopped thread's stack from the stack pointer its
    /// registers hold up to the end of the committed span holding it,
    /// [`COPIED`] bytes at most; the stack as [`Stack`] tells it, none
    /// where the pointer lies in no committed, writable span.
    fn copy_stack(&mut self) -> Option<Stack> {
        let pointer = usize::try_from(self.registers.0.Rsp).ok()?;
        let mut span = MEMORY_BASIC_INFORMATION::default();
        let size = size_of::<MEMORY_BASIC_INFORMATION>();
        let at = std::ptr::with_exposed_provenance::<core::ffi::c_void>(pointer);
        if unsafe { VirtualQuery(Some(at), &raw mut span, size) } == 0
            || span.State != MEM_COMMIT
            || span.Protect != PAGE_READWRITE
        {
            return None;
        }
        let end = span.BaseAddress.addr().checked_add(span.RegionSize)?;
        let bytes = end.checked_sub(pointer)?.min(COPIED) & !7;
        let from = std::ptr::with_exposed_provenance::<u8>(pointer);
        let into = self.copy.as_mut_ptr().cast::<u8>();
        unsafe { std::ptr::copy_nonoverlapping(from, into, bytes) };
        Some(Stack {
            pointer: u64::try_from(pointer).ok()?,
            copied: u64::try_from(bytes).ok()?,
            end: u64::try_from(end).ok()?,
        })
    }

    /// Walks the copy of `stack` into `frames`, innermost first: every
    /// copied word and register pointing into the copied part first moved
    /// into the copy, then each frame unwound by its function's unwind
    /// entry, as [`walk`] does.
    fn walk(&mut self, stack: Stack, frames: &mut Frames) {
        let copy = self.copy.as_ptr().expose_provenance() as u64;
        let moved = |value: u64| {
            if value >= stack.pointer && value - stack.pointer < stack.copied {
                value - stack.pointer + copy
            } else {
                value
            }
        };
        let words = usize::try_from(stack.copied / 8).unwrap_or(0);
        for word in &mut self.copy[..words] {
            *word = moved(*word);
        }
        let registers = &mut self.registers.0;
        for register in [
            &mut registers.Rax,
            &mut registers.Rcx,
            &mut registers.Rdx,
            &mut registers.Rbx,
            &mut registers.Rsp,
            &mut registers.Rbp,
            &mut registers.Rsi,
            &mut registers.Rdi,
            &mut registers.R8,
            &mut registers.R9,
            &mut registers.R10,
            &mut registers.R11,
            &mut registers.R12,
            &mut registers.R13,
            &mut registers.R14,
            &mut registers.R15,
        ] {
            *register = moved(*register);
        }
        let bounds = Bounds {
            copy: copy..copy + stack.copied,
            beyond: stack.pointer + stack.copied..stack.end,
        };
        walk(&mut self.registers, &bounds, frames);
    }
}

/// A stopped thread's stack as copied.
#[derive(Debug, Clone, Copy)]
struct Stack {
    /// Its pointer as the thread stood.
    pointer: u64,
    /// The bytes copied from the pointer up.
    copied: u64,
    /// The end of the committed span holding it.
    end: u64,
}

/// Where a walk may read: the copy, and the thread's own stack past the
/// copied part, which stays committed while the thread lives.
#[derive(Debug)]
struct Bounds {
    /// The copy's addresses.
    copy: std::ops::Range<u64>,
    /// The thread's stack past the copied part.
    beyond: std::ops::Range<u64>,
}

/// Walks the stack `registers` stand at into `frames`, innermost first,
/// by the unwind tables of the modules its frames lie in, within `bounds`:
/// a function with no unwind entry taken for a leaf only where the thread
/// stood, the walk ending at a deeper one with none, where the stack
/// pointer leaves the copy, or where a function's frame register points
/// outside both the copy and the thread's stack.
fn walk(registers: &mut Registers, bounds: &Bounds, frames: &mut Frames) {
    for depth in 0..DEPTH {
        let pc = registers.0.Rip;
        if pc == 0 {
            break;
        }
        frames.at[depth] = pc;
        frames.starts[depth] = 0;
        frames.depth = depth + 1;
        let mut base = 0_u64;
        let entry = unsafe { RtlLookupFunctionEntry(pc, &raw mut base, None) };
        if !entry.is_null() {
            let begin = unsafe { (*entry).BeginAddress };
            frames.starts[depth] = base + u64::from(begin);
        }
        let pointer = registers.0.Rsp;
        if !bounds.copy.contains(&pointer) {
            break;
        }
        if entry.is_null() {
            if depth > 0 || pointer + 8 > bounds.copy.end {
                break;
            }
            let at =
                std::ptr::with_exposed_provenance::<u64>(usize::try_from(pointer).unwrap_or(0));
            registers.0.Rip = unsafe { at.read_unaligned() };
            registers.0.Rsp = pointer + 8;
            continue;
        }
        if !frame_register_within(registers, base, entry, bounds) {
            break;
        }
        let mut data = std::ptr::null_mut();
        let mut frame = 0_u64;
        unsafe {
            RtlVirtualUnwind(
                UNW_FLAG_NHANDLER,
                base,
                pc,
                entry,
                &raw mut registers.0,
                &raw mut data,
                &raw mut frame,
                None,
            )
        };
    }
}

/// Whether the frame register of the function `entry` names, in the
/// module at `base`, points into the copy or the thread's stack past it,
/// or the function keeps none.
fn frame_register_within(
    registers: &Registers,
    base: u64,
    entry: *const IMAGE_RUNTIME_FUNCTION_ENTRY,
    bounds: &Bounds,
) -> bool {
    let fields = unsafe { (*entry).Anonymous };
    let info = unsafe { fields.UnwindInfoAddress };
    let Ok(at) = usize::try_from(base + u64::from(info) + 3) else {
        return false;
    };
    let byte = unsafe { std::ptr::with_exposed_provenance::<u8>(at).read() };
    let value = match byte & 0x0F {
        0 => return true,
        number => register(&registers.0, number),
    };
    bounds.copy.contains(&value) || bounds.beyond.contains(&value)
}

/// The integer register numbered `number` as unwind entries number them:
/// 0 `rax` to 15 `r15`.
fn register(registers: &CONTEXT, number: u8) -> u64 {
    match number {
        0 => registers.Rax,
        1 => registers.Rcx,
        2 => registers.Rdx,
        3 => registers.Rbx,
        4 => registers.Rsp,
        5 => registers.Rbp,
        6 => registers.Rsi,
        7 => registers.Rdi,
        8 => registers.R8,
        9 => registers.R9,
        10 => registers.R10,
        11 => registers.R11,
        12 => registers.R12,
        13 => registers.R13,
        14 => registers.R14,
        _ => registers.R15,
    }
}

/// The stubs of the system calls that wait or give the processor away,
/// where a thread stopped in one stands.
#[derive(Debug, Clone, Default)]
pub struct Waits(Vec<std::ops::Range<u64>>);

impl Waits {
    /// The stubs the native layer and the window system export for such
    /// calls, those this Windows has.
    pub fn system() -> Self {
        let mut stubs = Vec::new();
        for (module, names) in [
            ("ntdll.dll", &NATIVE_WAITS[..]),
            ("win32u.dll", &WINDOW_WAITS[..]),
        ] {
            let Some(module) = library::loaded(module) else {
                continue;
            };
            stubs.extend(
                names
                    .iter()
                    .filter_map(|name| library::procedure(module, name))
                    .map(|stub| stub as u64..stub as u64 + STUB_BYTES),
            );
        }
        Self(stubs)
    }

    /// Whether a thread standing at `at` waits.
    pub fn holds(&self, at: u64) -> bool {
        self.0.iter().any(|stub| stub.contains(&at))
    }
}
