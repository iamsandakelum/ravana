//! How the game ends and what it says on the way: its debug output goes to
//! the log and to the crash report's note of what the title said last;
//! `exit`, `abort`, `terminate` and the end of the process log who called
//! them; and the unhandled-exception filter the game installs sits behind
//! Ravana's own, which reports the crash first.

use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Diagnostics::Debug::{
    EXCEPTION_POINTERS, LPTOP_LEVEL_EXCEPTION_FILTER, SetUnhandledExceptionFilter,
};
use windows::Win32::System::Threading::TerminateProcess;

use crate::{ffi, host, loader};

/// The filter the game last installed; 0 for none.
static TITLE_FILTER: AtomicUsize = AtomicUsize::new(0);

/// The current-process pseudo handle.
const CURRENT_PROCESS: isize = -1;

/// Gives the log's last lines a short while to reach its file, as the
/// process ends.
fn last_lines() {
    ravana_core::logging::flush(ravana_core::logging::LAST_LINES);
}

/// Hands the game's debug text to the log and to the crash report's note.
fn said(text: &str) {
    let text = text.trim_end();
    loader::title_output(text);
    tracing::info!(target: "title", "{text}");
}

/// `OutputDebugStringA`.
///
/// # Safety
///
/// `text` must be null or a NUL-terminated string.
pub unsafe extern "system" fn output_debug_string_a(text: *const c_char) {
    if let Some(text) = unsafe { ffi::narrow(text) } {
        said(&text);
    }
}

/// `OutputDebugStringW`.
///
/// # Safety
///
/// `text` must be null or a NUL-terminated UTF-16 string.
pub unsafe extern "system" fn output_debug_string_w(text: *const u16) {
    if let Some(text) = unsafe { ffi::wide(text) } {
        said(&text);
    }
}

/// The C runtime's function `name`, from the host's `ucrtbase.dll`.
fn runtime(name: &str) -> Option<usize> {
    host::procedure("ucrtbase.dll", name)
}

/// The C runtime's `abort`, which does not return; the process ends here
/// when it cannot be found.
fn crt_abort() -> ! {
    if let Some(address) = runtime("abort") {
        let abort: extern "C" fn() -> ! =
            unsafe { std::mem::transmute::<usize, extern "C" fn() -> !>(address) };
        abort();
    }
    std::process::abort()
}

/// `exit`: logs the code and who called, then the C runtime's.
pub extern "C" fn exit(code: i32) -> ! {
    tracing::warn!(code, callers = %ffi::callers(), "the game exits");
    last_lines();
    if let Some(address) = runtime("exit") {
        let exit: extern "C" fn(i32) -> ! =
            unsafe { std::mem::transmute::<usize, extern "C" fn(i32) -> !>(address) };
        exit(code);
    }
    std::process::exit(code)
}

/// `abort`: logs who called, then the C runtime's.
pub extern "C" fn abort() -> ! {
    tracing::error!(callers = %ffi::callers(), "the game aborts");
    last_lines();
    crt_abort()
}

/// `terminate` (C++): logs who called, then the C runtime's `abort`.
pub extern "C" fn terminate() -> ! {
    tracing::error!(callers = %ffi::callers(), "the game terminates");
    last_lines();
    crt_abort()
}

/// `_invalid_parameter_noinfo_noreturn`: logs who called, then the C
/// runtime's `abort`.
pub extern "C" fn invalid_parameter() -> ! {
    tracing::error!(callers = %ffi::callers(), "the game passed an invalid parameter");
    last_lines();
    crt_abort()
}

/// `TerminateProcess`: the game's end of its own process is logged with
/// who called.
///
/// # Safety
///
/// `process` must be a handle the game holds.
pub unsafe extern "system" fn terminate_process(process: HANDLE, code: u32) -> i32 {
    if process.0.addr() == CURRENT_PROCESS.cast_unsigned() {
        tracing::warn!(code, callers = %ffi::callers(), "the game ends its process");
        last_lines();
    }
    i32::from(unsafe { TerminateProcess(process, code) }.is_ok())
}

/// Ravana's filter: the crash report first, then the game's filter if it
/// installed one.
///
/// # Safety
///
/// Called by Windows with the exception's records.
unsafe extern "system" fn filter(pointers: *const EXCEPTION_POINTERS) -> i32 {
    loader::crash(pointers.addr());
    let title = TITLE_FILTER.load(Ordering::Acquire);
    if title == 0 {
        return 0;
    }
    let title = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*const EXCEPTION_POINTERS) -> i32>(
            title,
        )
    };
    unsafe { title(pointers) }
}

/// `SetUnhandledExceptionFilter`: Ravana's filter goes in with Windows
/// every time; the game's is kept behind it, and its previous one
/// returned.
///
/// # Safety
///
/// `title` must be null or a filter function of the game's.
pub unsafe extern "system" fn set_unhandled_exception_filter(title: *const c_void) -> usize {
    let ours: LPTOP_LEVEL_EXCEPTION_FILTER = Some(filter);
    unsafe { SetUnhandledExceptionFilter(ours) };
    TITLE_FILTER.swap(title.addr(), Ordering::AcqRel)
}
