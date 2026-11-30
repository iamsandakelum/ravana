//! Reads of memory that may not be there: a read that faults gives `None`
//! instead of ending the process. Each width is one load in assembly whose
//! address a vectored exception handler, placed ahead of every other,
//! knows; a fault there resumes at a path that reports the failure.

use std::sync::OnceLock;

use windows::Win32::Foundation::{EXCEPTION_ACCESS_VIOLATION, EXCEPTION_IN_PAGE_ERROR};
use windows::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, EXCEPTION_POINTERS,
};

core::arch::global_asm!(
    ".globl ravana_probe_read8",
    ".globl ravana_probe_read16",
    ".globl ravana_probe_read32",
    ".globl ravana_probe_read64",
    ".globl ravana_probe_failed",
    ".p2align 4",
    "ravana_probe_read8:",
    "    movzx eax, byte ptr [rcx]",
    "    mov byte ptr [rdx], al",
    "    mov eax, 1",
    "    ret",
    ".p2align 4",
    "ravana_probe_read16:",
    "    movzx eax, word ptr [rcx]",
    "    mov word ptr [rdx], ax",
    "    mov eax, 1",
    "    ret",
    ".p2align 4",
    "ravana_probe_read32:",
    "    mov eax, dword ptr [rcx]",
    "    mov dword ptr [rdx], eax",
    "    mov eax, 1",
    "    ret",
    ".p2align 4",
    "ravana_probe_read64:",
    "    mov rax, qword ptr [rcx]",
    "    mov qword ptr [rdx], rax",
    "    mov eax, 1",
    "    ret",
    ".p2align 4",
    "ravana_probe_failed:",
    "    xor eax, eax",
    "    ret",
);

unsafe extern "C" {
    /// Copies the byte at `address` to `out`: 1, or 0 when the load
    /// faulted. The load is the routine's first instruction.
    fn ravana_probe_read8(address: usize, out: *mut u8) -> u32;
    /// As [`ravana_probe_read8`], two bytes.
    fn ravana_probe_read16(address: usize, out: *mut u16) -> u32;
    /// As [`ravana_probe_read8`], four bytes.
    fn ravana_probe_read32(address: usize, out: *mut u32) -> u32;
    /// As [`ravana_probe_read8`], eight bytes.
    fn ravana_probe_read64(address: usize, out: *mut u64) -> u32;
    /// Where a faulting load resumes: returns 0.
    fn ravana_probe_failed() -> u32;
}

/// `EXCEPTION_CONTINUE_EXECUTION`.
const CONTINUE_EXECUTION: i32 = -1;

/// `EXCEPTION_CONTINUE_SEARCH`.
const CONTINUE_SEARCH: i32 = 0;

/// Whether the handler is in place.
static INSTALLED: OnceLock<bool> = OnceLock::new();

/// Puts the handler ahead of every vectored handler installed so far,
/// once; true when it is in place. Until then every read gives `None`.
pub fn install() -> bool {
    *INSTALLED.get_or_init(|| {
        let handle = unsafe { AddVectoredExceptionHandler(1, Some(handler)) };
        !handle.is_null()
    })
}

/// Whether reads are probed.
pub fn installed() -> bool {
    INSTALLED.get().copied().unwrap_or(false)
}

/// The addresses of the four loads, each its routine's first instruction.
fn loads() -> [usize; 4] {
    [
        ravana_probe_read8 as *const () as usize,
        ravana_probe_read16 as *const () as usize,
        ravana_probe_read32 as *const () as usize,
        ravana_probe_read64 as *const () as usize,
    ]
}

/// Sends a faulting probe load to the failure path; leaves every other
/// exception to the next handler.
///
/// # Safety
///
/// Called by Windows with the exception's records.
unsafe extern "system" fn handler(pointers: *mut EXCEPTION_POINTERS) -> i32 {
    if pointers.is_null() {
        return CONTINUE_SEARCH;
    }
    let pointers = unsafe { &*pointers };
    if pointers.ExceptionRecord.is_null() || pointers.ContextRecord.is_null() {
        return CONTINUE_SEARCH;
    }
    let code = unsafe { (*pointers.ExceptionRecord).ExceptionCode };
    if code != EXCEPTION_ACCESS_VIOLATION && code != EXCEPTION_IN_PAGE_ERROR {
        return CONTINUE_SEARCH;
    }
    let context = unsafe { &mut *pointers.ContextRecord };
    let at = usize::try_from(context.Rip).unwrap_or(0);
    if !loads().contains(&at) {
        return CONTINUE_SEARCH;
    }
    let failed = ravana_probe_failed as *const () as usize;
    context.Rip = u64::try_from(failed).unwrap_or(0);
    CONTINUE_EXECUTION
}

/// The byte at `address`, or `None` when it cannot be read or reads are
/// not probed.
pub fn read_u8(address: usize) -> Option<u8> {
    if !installed() {
        return None;
    }
    let mut value = 0;
    (unsafe { ravana_probe_read8(address, &raw mut value) } != 0).then_some(value)
}

/// The two bytes at `address`, as [`read_u8`].
pub fn read_u16(address: usize) -> Option<u16> {
    if !installed() {
        return None;
    }
    let mut value = 0;
    (unsafe { ravana_probe_read16(address, &raw mut value) } != 0).then_some(value)
}

/// The four bytes at `address`, as [`read_u8`].
pub fn read_u32(address: usize) -> Option<u32> {
    if !installed() {
        return None;
    }
    let mut value = 0;
    (unsafe { ravana_probe_read32(address, &raw mut value) } != 0).then_some(value)
}

/// The eight bytes at `address`, as [`read_u8`].
pub fn read_u64(address: usize) -> Option<u64> {
    if !installed() {
        return None;
    }
    let mut value = 0;
    (unsafe { ravana_probe_read64(address, &raw mut value) } != 0).then_some(value)
}

/// The float at `address`, as [`read_u8`].
pub fn read_f32(address: usize) -> Option<f32> {
    read_u32(address).map(f32::from_bits)
}

#[cfg(test)]
mod tests {
    use super::{install, read_f32, read_u8, read_u16, read_u32, read_u64};

    /// Mapped memory reads its value at every width, aligned or not.
    #[test]
    fn reads_what_is_there() {
        assert!(install());
        let value: u64 = 0x0102_0304_0506_0708;
        let at = (&raw const value).addr();
        assert_eq!(read_u64(at), Some(value));
        assert_eq!(read_u32(at), Some(0x0506_0708));
        assert_eq!(read_u16(at + 2), Some(0x0506));
        assert_eq!(read_u16(at + 1), Some(0x0607));
        assert_eq!(read_u8(at + 7), Some(0x01));
        let float = 1.5_f32;
        assert_eq!(read_f32((&raw const float).addr()), Some(1.5));
    }

    /// Unmapped and impossible addresses give nothing, at every width.
    #[test]
    fn faults_give_nothing() {
        assert!(install());
        for at in [0x10, 0xFFFF_8000_0000_0000, usize::MAX - 3] {
            assert_eq!(read_u8(at), None);
            assert_eq!(read_u16(at), None);
            assert_eq!(read_u32(at), None);
            assert_eq!(read_u64(at), None);
        }
    }

    /// Faults on many threads at once each come back as nothing, and
    /// good reads between them still read.
    #[test]
    fn safe_across_threads() {
        assert!(install());
        let threads: Vec<_> = (0..8_u64)
            .map(|index| {
                std::thread::spawn(move || {
                    let value = index * 3;
                    (0..1000).all(|_| {
                        read_u64(0x20).is_none()
                            && read_u64((&raw const value).addr()) == Some(value)
                    })
                })
            })
            .collect();
        assert!(threads.into_iter().all(|thread| thread.join().unwrap()));
    }
}
