//! Vectored exception handlers written in safe Rust: each is put first or
//! last in the process's chain and handed a [`Fault`], a view of what
//! happened and of the faulting thread's registers, which it may change
//! before the thread runs on. Up to sixteen are in place at once.

use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, Ordering};

use windows::Win32::Foundation::{
    EXCEPTION_ACCESS_VIOLATION, EXCEPTION_GUARD_PAGE, EXCEPTION_IN_PAGE_ERROR,
};
use windows::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, CONTEXT, EXCEPTION_POINTERS, EXCEPTION_RECORD,
    GetXStateFeaturesMask, LocateXStateFeature, RemoveVectoredExceptionHandler,
};

/// `EXCEPTION_CONTINUE_EXECUTION`.
const CONTINUE_EXECUTION: i32 = -1;

/// `EXCEPTION_CONTINUE_SEARCH`.
const CONTINUE_SEARCH: i32 = 0;

/// The extended-state feature of the upper halves of the 256-bit registers.
const XSTATE_AVX: u32 = 2;

/// How many handlers may be in place at once.
const SLOTS: usize = 16;

/// What a handler decides about a fault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The thread runs on from its registers as the handler left them.
    Resume,
    /// The next handler in the chain is asked.
    Pass,
}

/// How a faulting access touched memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// A load.
    Read,
    /// A store.
    Write,
    /// An instruction fetch from memory that may not run.
    Execute,
}

/// Where a handler goes in the process's chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Position {
    /// Ahead of every handler in place so far.
    First,
    /// Behind every handler in place so far.
    Last,
}

/// A handler: told of every exception any thread raises while it is in
/// place, in chain order.
pub type Handler = fn(&mut Fault<'_>) -> Verdict;

/// The handlers in place, by slot; null where a slot is free.
static HANDLERS: [AtomicPtr<()>; SLOTS] = [const { AtomicPtr::new(std::ptr::null_mut()) }; SLOTS];

/// One exception as a handler sees it.
pub struct Fault<'a> {
    /// What Windows recorded.
    record: &'a EXCEPTION_RECORD,
    /// The faulting thread's registers.
    context: &'a mut CONTEXT,
}

impl std::fmt::Debug for Fault<'_> {
    /// The code, the instruction and the address touched.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Fault")
            .field("code", &format_args!("{:#x}", self.code()))
            .field("instruction", &format_args!("{:#x}", self.instruction()))
            .field("address", &self.address())
            .field("access", &self.access())
            .finish()
    }
}

impl Fault<'_> {
    /// The exception code, such as `0xC0000005` for an access violation.
    pub fn code(&self) -> u32 {
        self.record.ExceptionCode.0.cast_unsigned()
    }

    /// Whether the exception is an access violation or an in-page error,
    /// the two that say which address was touched and how.
    pub fn is_memory(&self) -> bool {
        let code = self.record.ExceptionCode;
        code == EXCEPTION_ACCESS_VIOLATION || code == EXCEPTION_IN_PAGE_ERROR
    }

    /// Whether the exception is an access violation.
    pub fn is_access_violation(&self) -> bool {
        self.record.ExceptionCode == EXCEPTION_ACCESS_VIOLATION
    }

    /// Whether the exception is a guard page's alarm: the first touch of a
    /// page with `PAGE_GUARD`, which takes the guard off the page. A
    /// thread's stack grows by the guard below it, so another thread that
    /// reads a stack can set one off.
    pub(crate) fn is_guard_page(&self) -> bool {
        self.record.ExceptionCode == EXCEPTION_GUARD_PAGE
    }

    /// How memory was touched, for an access violation or an in-page error.
    pub fn access(&self) -> Option<Access> {
        if !self.is_memory() || self.record.NumberParameters < 2 {
            return None;
        }
        Some(match self.record.ExceptionInformation[0] {
            0 => Access::Read,
            8 => Access::Execute,
            _ => Access::Write,
        })
    }

    /// The address touched, for an access violation, an in-page error or a
    /// guard page's alarm.
    pub fn address(&self) -> Option<usize> {
        ((self.is_memory() || self.is_guard_page()) && self.record.NumberParameters >= 2)
            .then_some(self.record.ExceptionInformation[1])
    }

    /// The faulting instruction's address.
    pub fn instruction(&self) -> usize {
        usize::try_from(self.context.Rip).unwrap_or(0)
    }

    /// Makes the thread run on at `at`.
    pub fn set_instruction(&mut self, at: usize) {
        self.context.Rip = at as u64;
    }

    /// General register `number` (0 `rax`, 1 `rcx`, 2 `rdx`, 3 `rbx`,
    /// 4 `rsp`, 5 `rbp`, 6 `rsi`, 7 `rdi`, then `r8` to `r15`); numbers above
    /// 15 read `r15`.
    pub fn register(&self, number: u8) -> u64 {
        let context = &*self.context;
        match number {
            0 => context.Rax,
            1 => context.Rcx,
            2 => context.Rdx,
            3 => context.Rbx,
            4 => context.Rsp,
            5 => context.Rbp,
            6 => context.Rsi,
            7 => context.Rdi,
            8 => context.R8,
            9 => context.R9,
            10 => context.R10,
            11 => context.R11,
            12 => context.R12,
            13 => context.R13,
            14 => context.R14,
            _ => context.R15,
        }
    }
}

impl Fault<'_> {
    /// Sets general register `number`, numbered as [`Fault::register`].
    pub fn set_register(&mut self, number: u8, value: u64) {
        let context = &mut *self.context;
        let slot = match number {
            0 => &mut context.Rax,
            1 => &mut context.Rcx,
            2 => &mut context.Rdx,
            3 => &mut context.Rbx,
            4 => &mut context.Rsp,
            5 => &mut context.Rbp,
            6 => &mut context.Rsi,
            7 => &mut context.Rdi,
            8 => &mut context.R8,
            9 => &mut context.R9,
            10 => &mut context.R10,
            11 => &mut context.R11,
            12 => &mut context.R12,
            13 => &mut context.R13,
            14 => &mut context.R14,
            _ => &mut context.R15,
        };
        *slot = value;
    }

    /// The flags register.
    pub fn flags(&self) -> u32 {
        self.context.EFlags
    }

    /// Sets the flags register.
    pub fn set_flags(&mut self, flags: u32) {
        self.context.EFlags = flags;
    }

    /// The low 128 bits of vector register `number` (0 to 15).
    pub fn vector(&self, number: u8) -> u128 {
        let index = usize::from(number.min(15));
        let saved = unsafe { self.context.Anonymous.FltSave.XmmRegisters[index] };
        u128::from(saved.Low) | (u128::from(saved.High.cast_unsigned()) << 64)
    }

    /// The high 128 bits of 256-bit vector register `number` (0 to 15):
    /// zero when the thread's extended state holds none, which is what the
    /// processor reads there too.
    pub fn vector_high(&self, number: u8) -> u128 {
        let context: *const CONTEXT = &raw const *self.context;
        let mut features = 0_u64;
        let known = unsafe { GetXStateFeaturesMask(context, &raw mut features) }.as_bool();
        if !known || features & (1 << XSTATE_AVX) == 0 {
            return 0;
        }
        let mut length = 0_u32;
        let area = unsafe { LocateXStateFeature(context, XSTATE_AVX, Some(&raw mut length)) };
        let index = usize::from(number.min(15));
        if area.is_null() || usize::try_from(length).unwrap_or(0) < (index + 1) * 16 {
            return 0;
        }
        let mut bytes = [0_u8; 16];
        let from = area.cast::<u8>().cast_const().wrapping_add(index * 16);
        unsafe { std::ptr::copy_nonoverlapping(from, bytes.as_mut_ptr(), 16) };
        u128::from_le_bytes(bytes)
    }
}

/// A handler in place; dropping it takes the handler out of the chain
/// unless it was [kept](Registration::keep).
#[derive(Debug)]
pub struct Registration {
    /// Its slot in [`HANDLERS`].
    slot: usize,
    /// What Windows returned for it.
    cookie: usize,
}

impl Registration {
    /// Leaves the handler in place for the rest of the process's life.
    pub fn keep(self) {
        std::mem::forget(self);
    }
}

impl Drop for Registration {
    /// Takes the handler out of the chain and frees its slot.
    fn drop(&mut self) {
        let cookie = std::ptr::with_exposed_provenance::<c_void>(self.cookie);
        let _ = unsafe { RemoveVectoredExceptionHandler(cookie) };
        if let Some(slot) = HANDLERS.get(self.slot) {
            slot.store(std::ptr::null_mut(), Ordering::Release);
        }
    }
}

/// Puts `handler` in the chain at `position`; `None` when sixteen are in
/// place already or Windows refuses.
pub fn add(handler: Handler, position: Position) -> Option<Registration> {
    let pointer = (handler as *const ()).cast_mut();
    let slot = HANDLERS.iter().position(|slot| {
        slot.compare_exchange(
            std::ptr::null_mut(),
            pointer,
            Ordering::AcqRel,
            Ordering::Acquire,
        )
        .is_ok()
    })?;
    let first = u32::from(position == Position::First);
    let cookie = unsafe { AddVectoredExceptionHandler(first, Some(TRAMPOLINES[slot])) };
    if cookie.is_null() {
        HANDLERS[slot].store(std::ptr::null_mut(), Ordering::Release);
        return None;
    }
    Some(Registration {
        slot,
        cookie: cookie.expose_provenance(),
    })
}

/// The entry Windows calls for each slot.
type Trampoline = unsafe extern "system" fn(*mut EXCEPTION_POINTERS) -> i32;

/// One entry per slot.
const TRAMPOLINES: [Trampoline; SLOTS] = [
    trampoline::<0>,
    trampoline::<1>,
    trampoline::<2>,
    trampoline::<3>,
    trampoline::<4>,
    trampoline::<5>,
    trampoline::<6>,
    trampoline::<7>,
    trampoline::<8>,
    trampoline::<9>,
    trampoline::<10>,
    trampoline::<11>,
    trampoline::<12>,
    trampoline::<13>,
    trampoline::<14>,
    trampoline::<15>,
];

/// Hands an exception to the handler in slot `SLOT`.
///
/// # Safety
///
/// Called by Windows with the exception's records.
unsafe extern "system" fn trampoline<const SLOT: usize>(pointers: *mut EXCEPTION_POINTERS) -> i32 {
    let pointer = HANDLERS[SLOT].load(Ordering::Acquire);
    if pointer.is_null() || pointers.is_null() {
        return CONTINUE_SEARCH;
    }
    let handler = unsafe { std::mem::transmute::<*mut (), Handler>(pointer) };
    let pointers = unsafe { &*pointers };
    if pointers.ExceptionRecord.is_null() || pointers.ContextRecord.is_null() {
        return CONTINUE_SEARCH;
    }
    let mut fault = Fault {
        record: unsafe { &*pointers.ExceptionRecord },
        context: unsafe { &mut *pointers.ContextRecord },
    };
    match handler(&mut fault) {
        Verdict::Resume => CONTINUE_EXECUTION,
        Verdict::Pass => CONTINUE_SEARCH,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::{Access, Fault, Position, Verdict, add};
    use crate::vm::{self, Placement};

    /// Faults the skipping handler took.
    static SKIPPED: AtomicUsize = AtomicUsize::new(0);

    /// The page the skipping handler answers for.
    static PAGE: AtomicUsize = AtomicUsize::new(0);

    /// Skips a faulting `mov dword ptr [rcx], edx` (two bytes) on the test
    /// page after noting what it saw.
    fn skip_store(fault: &mut Fault<'_>) -> Verdict {
        let page = PAGE.load(Ordering::Acquire);
        let Some(address) = fault.address() else {
            return Verdict::Pass;
        };
        if page == 0 || address & !0xFFF != page || fault.access() != Some(Access::Write) {
            return Verdict::Pass;
        }
        assert_eq!(fault.register(1), address as u64);
        assert_eq!(fault.register(2), 0x5A5A);
        SKIPPED.fetch_add(1, Ordering::AcqRel);
        fault.set_instruction(fault.instruction() + 2);
        Verdict::Resume
    }

    /// Stores `value` at `address` with `mov dword ptr [rcx], edx`.
    fn store(address: usize, value: u32) {
        unsafe {
            std::arch::asm!(
                "mov dword ptr [rcx], edx",
                in("rcx") address,
                in("edx") value,
                options(nostack)
            );
        }
    }

    /// A handler put first sees a store to a read-only page with its
    /// registers, and the thread runs on where it says; once taken out,
    /// it sees nothing more.
    #[test]
    fn handlers_see_and_steer_faults() {
        let page = vm::allocate(None, 0x1000, 0x3000, 0x02, Placement::ANYWHERE).unwrap();
        PAGE.store(page, Ordering::Release);
        let registration = add(skip_store, Position::First).unwrap();
        store(page + 8, 0x5A5A);
        assert_eq!(SKIPPED.load(Ordering::Acquire), 1);
        drop(registration);
        unsafe { vm::protect(page, 0x1000, 0x04) }.unwrap();
        store(page + 8, 0x5A5A);
        assert_eq!(SKIPPED.load(Ordering::Acquire), 1);
        PAGE.store(0, Ordering::Release);
        unsafe { vm::free(page, 0, 0x8000) }.unwrap();
    }
}
