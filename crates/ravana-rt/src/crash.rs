//! The crash reporter: a first-chance handler that logs the exceptions that
//! end a run (breakpoints from failed assertions, access violations,
//! illegal instructions, fail-fast) with the faulting address, the
//! registers and the faulting thread's stack, each address named by its
//! module and offset so that game addresses match the disassembly. Known
//! stops of the supported build are named.

use std::ffi::c_void;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, CONTEXT, EXCEPTION_POINTERS, RtlLookupFunctionEntry,
    RtlVirtualUnwind, UNW_FLAG_NHANDLER,
};
use windows::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
    GetModuleFileNameW, GetModuleHandleExW,
};
use windows::core::PCWSTR;

/// Keep searching for a handler.
const CONTINUE_SEARCH: i32 = 0;

/// Frames walked at most.
const FRAMES: usize = 24;

/// Reports logged at most.
const REPORTS: u32 = 8;

/// Exceptions that end a run, and how they read.
const FATAL: [(u32, &str); 5] = [
    (0x8000_0003, "breakpoint (usually a failed assertion)"),
    (0xC000_0005, "access violation"),
    (0xC000_001D, "illegal instruction"),
    (0xC000_0409, "fail-fast"),
    (0xC000_00FD, "stack overflow"),
];

/// Known stops of the supported build by offset in the game's image.
const KNOWN: [(u64, &str); 5] = [
    (
        0x221_9650,
        "Series S with a 1920x1080 (DLAA) scene stops at boot",
    ),
    (
        0x223_7178,
        "the game's package mounts failed: appdata0.rpf missing or from another package",
    ),
    (
        0x223_7320,
        "the game's package mounts failed: appdata0.rpf missing or from another package",
    ),
    (
        0x1CE_6E13,
        "the game's own data check failed: archives cut short or mismatched",
    ),
    (0x29D_EFB1, "damaged game files of the right size"),
];

/// Reports logged so far.
static REPORTED: AtomicU32 = AtomicU32::new(0);

/// Installs the reporter ahead of every other handler.
pub(crate) fn install() {
    let handle = unsafe { AddVectoredExceptionHandler(1, Some(handler)) };
    if handle.is_null() {
        tracing::warn!("the crash reporter could not be installed");
    }
}

/// Logs fatal exceptions and lets the search go on.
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
    let record = unsafe { &*pointers.ExceptionRecord };
    let code = record.ExceptionCode.0.cast_unsigned();
    let Some(&(_, meaning)) = FATAL.iter().find(|&&(fatal, _)| fatal == code) else {
        return CONTINUE_SEARCH;
    };
    if REPORTED.fetch_add(1, Ordering::Relaxed) >= REPORTS {
        return CONTINUE_SEARCH;
    }
    let context = unsafe { *pointers.ContextRecord };
    let address = record.ExceptionAddress.addr() as u64;
    let mut report = String::new();
    let _ = writeln!(report, "{meaning} at {}", place(address));
    if code == 0xC000_0005 && record.NumberParameters >= 2 {
        let action = match record.ExceptionInformation[0] {
            0 => "reading",
            1 => "writing",
            8 => "executing",
            _ => "touching",
        };
        let _ = writeln!(
            report,
            "  while {action} {:#x}",
            record.ExceptionInformation[1]
        );
    }
    if let Some(&(_, known)) = KNOWN
        .iter()
        .find(|&&(offset, _)| Some(offset) == game_offset(address))
    {
        let _ = writeln!(report, "  known stop: {known}");
    }
    let _ = writeln!(report, "  {}", registers(&context));
    for (index, frame) in backtrace(context).iter().enumerate() {
        let _ = writeln!(report, "  #{index:<2} {}", place(*frame));
    }
    tracing::error!(target: "crash", "{}", report.trim_end());
    CONTINUE_SEARCH
}

/// The general registers, on one line.
fn registers(context: &CONTEXT) -> String {
    format!(
        "rax={:#x} rbx={:#x} rcx={:#x} rdx={:#x} rsi={:#x} rdi={:#x} rbp={:#x} rsp={:#x} r8={:#x} r9={:#x} r10={:#x} r11={:#x} r12={:#x} r13={:#x} r14={:#x} r15={:#x}",
        context.Rax,
        context.Rbx,
        context.Rcx,
        context.Rdx,
        context.Rsi,
        context.Rdi,
        context.Rbp,
        context.Rsp,
        context.R8,
        context.R9,
        context.R10,
        context.R11,
        context.R12,
        context.R13,
        context.R14,
        context.R15
    )
}

/// The return addresses of the faulting thread, walked with each module's
/// unwind data from the exception's context.
fn backtrace(mut context: CONTEXT) -> Vec<u64> {
    let mut frames = Vec::with_capacity(FRAMES);
    for _ in 0..FRAMES {
        let pc = context.Rip;
        if pc == 0 {
            break;
        }
        frames.push(pc);
        let mut image_base = 0_u64;
        let entry = unsafe { RtlLookupFunctionEntry(pc, &raw mut image_base, None) };
        if entry.is_null() {
            let rsp = context.Rsp;
            if rsp == 0 {
                break;
            }
            context.Rip = unsafe { (rsp as *const u64).read_unaligned() };
            context.Rsp = rsp + 8;
        } else {
            let mut handler_data: *mut c_void = std::ptr::null_mut();
            let mut establisher = 0_u64;
            let _ = unsafe {
                RtlVirtualUnwind(
                    UNW_FLAG_NHANDLER,
                    image_base,
                    pc,
                    entry,
                    &raw mut context,
                    &raw mut handler_data,
                    &raw mut establisher,
                    None,
                )
            };
        }
    }
    frames
}

/// The offset of `address` in the game's image, when it lies there.
fn game_offset(address: u64) -> Option<u64> {
    let (base, name) = module_of(address)?;
    name.to_ascii_lowercase()
        .ends_with("game_scarlett_master.exe")
        .then(|| address - base)
}

/// `module+offset` for `address`, or the bare address.
fn place(address: u64) -> String {
    match module_of(address) {
        Some((base, name)) => {
            let short = name.rsplit(['\\', '/']).next().unwrap_or(&name).to_owned();
            let short = if short.eq_ignore_ascii_case("game_scarlett_master.exe") {
                String::from("game")
            } else {
                short
            };
            format!("{short}+{:#x}", address - base)
        }
        None => format!("{address:#x}"),
    }
}

/// The base and file name of the module holding `address`.
fn module_of(address: u64) -> Option<(u64, String)> {
    let mut module = HMODULE::default();
    let flags =
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    let pointer = PCWSTR(address as *const u16);
    unsafe { GetModuleHandleExW(flags, pointer, &raw mut module) }.ok()?;
    let mut name = [0_u16; 260];
    let length = unsafe { GetModuleFileNameW(Some(module), &mut name) };
    let length = usize::try_from(length).unwrap_or(0).min(name.len());
    Some((
        module.0.addr() as u64,
        String::from_utf16_lossy(&name[..length]),
    ))
}

#[cfg(test)]
mod tests {
    use super::{module_of, place};

    /// Addresses in a loaded module are named by module and offset.
    #[test]
    fn places() {
        let here = places as fn() as usize as u64;
        let (base, name) = module_of(here).unwrap();
        assert!(here >= base);
        assert_ne!(name, String::new());
        assert!(place(here).contains('+'));
        assert!(place(0x10).starts_with("0x"));
    }
}
