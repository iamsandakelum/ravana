//! Crash reports. Ravana's vectored handler sits last in the chain, so the
//! write tracking and the instruction emulation take their faults first;
//! it reports the exceptions that end runs as they are first seen, on
//! standard error and in the log. The platform's unhandled-exception
//! filter, kept in front of any filter the title installs, has the full
//! report written to the crash log too, with the title's last lines of
//! debug output. A report names the exception and where it happened, what
//! lies at a faulting address, the type a C++ throw threw, the bytes of an
//! illegal instruction, the registers and the frames, every address as
//! module and offset, and the known stops of the supported build by what
//! they mean, the game's own assertions among them. From main's
//! `crash.rs`.

use std::ffi::c_void;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::Win32::System::Diagnostics::Debug::{
    AddVectoredExceptionHandler, CONTEXT, EXCEPTION_POINTERS, RtlLookupFunctionEntry,
    RtlVirtualUnwind, UNW_FLAG_NHANDLER,
};
use windows::Win32::System::Threading::GetCurrentThreadStackLimits;

/// Keep searching for a handler.
const CONTINUE_SEARCH: i32 = 0;

/// Frames walked at most.
pub(crate) const FRAMES: usize = 40;

/// Lines of the title's debug output kept for reports.
const OUTPUT_LINES: usize = 8;

/// First-chance reports made at most, so a title that handles its own
/// faults does not flood the log.
const FIRST_CHANCE_REPORTS: u32 = 8;

/// An access violation.
const ACCESS_VIOLATION: u32 = 0xC000_0005;

/// An illegal instruction.
const ILLEGAL_INSTRUCTION: u32 = 0xC000_001D;

/// A privileged instruction.
const PRIVILEGED_INSTRUCTION: u32 = 0xC000_0096;

/// An MSVC C++ throw.
const CPP_THROW: u32 = 0xE06D_7363;

/// The magic number of the C++ runtime's throws.
const CXX_EXCEPTION_MAGIC: usize = 0x1993_0520;

/// The exceptions that end runs, and what they are.
const ENDING: [(u32, &str); 6] = [
    (ACCESS_VIOLATION, "an access violation"),
    (ILLEGAL_INSTRUCTION, "an illegal instruction"),
    (PRIVILEGED_INSTRUCTION, "a privileged instruction"),
    (0xC000_0094, "an integer division by zero"),
    (0xC000_00FD, "a stack overflow"),
    (0x8000_0003, "a breakpoint (usually a failed assertion)"),
];

/// Known stops of the supported build, by offset in the title's
/// executable, the game's own assertions among them with the registers
/// that tell what they found.
const KNOWN: [(usize, &str); 13] = [
    (
        0x221_9650,
        "the game's main graphics heap had no room for a block: a Series S's 1,277 MiB filled by settings heavier than the console's, ray tracing among them (RAVANA_SERIES_S_POOL, on unless 0, gives it the Series X's 2,199 MiB), or a scene too large for the heap",
    ),
    (
        0x223_7178,
        "the game's package mounts failed: its first data archive is missing or from another package",
    ),
    (
        0x223_7320,
        "the game's package mounts failed: its first data archive is missing or from another package",
    ),
    (
        0x1CE_6E13,
        "the game's own data check failed: archives cut short or mismatched",
    ),
    (0x29D_EFB1, "damaged game files of the right size"),
    (
        0x1E6_C284,
        "the game's 6.5 GB heap was refused: its address window was full",
    ),
    (
        0x247_AF2D,
        "the game's UI pool had more than 2 MiB left after its UI targets: their size differs from the console's",
    ),
    (
        0x56A_2AFD,
        "the game's UI pool was too small for its UI targets and stage surfaces: their size differs from the one the pool was sized for",
    ),
    (
        0x23C_F683,
        "the game's hang watchdog: its main loop had not moved for 30 seconds",
    ),
    (
        0x3_1F50,
        "the game's own assertion: a per-frame graphics pool ran out of room at its top; r12 is the pool, r14 its bottom and its top in the high half, r15 the top asked for",
    ),
    (
        0x3_202C,
        "the game's own assertion: a per-frame graphics pool ran out of room at its bottom; r12 is the pool, r14 its bottom and its top in the high half, rsi the bottom asked for",
    ),
    (
        0x4DA_6315,
        "the game's own assertion: a resource's pointer lay outside its data blocks; rdx is the pointer, rax the blocks",
    ),
    (
        0x524_8F91,
        "the game's own assertion: a pool of the objects its worker threads take was full, its free list empty; rcx is the pool, eax the list's head, 0x1fffe when empty; RAVANA_POOL_ROOM, on unless 0, makes these pools twice as large",
    ),
];

/// What the known stop at `offset` in the title's executable means, if it
/// is one.
pub(crate) fn known_stop(offset: usize) -> Option<&'static str> {
    KNOWN
        .iter()
        .find(|&&(known, _)| known == offset)
        .map(|&(_, meaning)| meaning)
}

/// `MEM_FREE`.
const FREE: u32 = 0x1_0000;

/// `MEM_RESERVE`.
const RESERVED: u32 = 0x2000;

/// `MEM_IMAGE`.
const IMAGE: u32 = 0x100_0000;

/// `PAGE_GUARD`.
const GUARD: u32 = 0x100;

/// The crash log, once known.
static LOG: OnceLock<PathBuf> = OnceLock::new();

/// The title's last lines of debug output.
static OUTPUT: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// First-chance reports made so far.
static FIRST_CHANCE: AtomicU32 = AtomicU32::new(0);

/// Puts the reporter in place: the crash log at `log`, the vectored
/// handler last in the chain, the platform's filter in front of the
/// title's, and a panic hook that notes panics in the crash log.
pub(crate) fn install(log: PathBuf) {
    let _ = LOG.set(log);
    if unsafe { AddVectoredExceptionHandler(0, Some(first_chance)) }.is_null() {
        tracing::warn!(target: "crash", "the crash reporter is not in place");
    }
    let _ =
        unsafe { ravana_platform::kernel::exits::set_unhandled_exception_filter(std::ptr::null()) };
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("without a name");
        note(&format!("Ravana: thread {name} panicked: {info}"));
    }));
}

/// Keeps `line` of the title's debug output for reports.
pub(crate) fn title_output(line: &str) {
    let mut lines = OUTPUT.lock().unwrap_or_else(PoisonError::into_inner);
    if lines.len() == OUTPUT_LINES {
        lines.remove(0);
    }
    lines.push(line.trim_end().to_owned());
}

/// The title's last lines of debug output, as report lines; none when
/// another thread holds them.
fn output_lines() -> String {
    let Ok(lines) = OUTPUT.try_lock() else {
        return String::new();
    };
    lines.iter().fold(String::new(), |mut text, line| {
        let _ = writeln!(text, "  the title's last output: {line}");
        text
    })
}

/// A failure that is no exception: `text` on standard error and in the
/// crash log, with the title's last output.
pub(crate) fn note(text: &str) {
    let report = format!("{text}\n{}", output_lines());
    let _ = writeln!(std::io::stderr(), "{}", report.trim_end());
    append(&report);
}

/// Appends `report` to the crash log under a line that dates it and names
/// the process.
fn append(report: &str) {
    let Some(path) = LOG.get() else {
        return;
    };
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    else {
        return;
    };
    let _ = writeln!(
        file,
        "crash in process {} at {seconds} s past the Unix epoch\n{}",
        std::process::id(),
        report.trim_end()
    );
}

/// The vectored handler: a report of the exceptions that end runs, on
/// standard error and in the log, as they are first seen; the search
/// always goes on.
///
/// # Safety
///
/// Called by Windows with the exception's records.
unsafe extern "system" fn first_chance(pointers: *mut EXCEPTION_POINTERS) -> i32 {
    let Some(report) = (unsafe { report(pointers, true) }) else {
        return CONTINUE_SEARCH;
    };
    if FIRST_CHANCE.fetch_add(1, Ordering::Relaxed) < FIRST_CHANCE_REPORTS {
        let _ = writeln!(std::io::stderr(), "{}", report.trim_end());
        tracing::error!(target: "crash", "{}", report.trim_end());
    }
    CONTINUE_SEARCH
}

/// The platform filter's report of an exception nothing handled, given
/// the address of its records: on standard error, in the log and in the
/// crash log, with the title's last output.
pub(crate) fn unhandled(pointers: usize) {
    let pointers = std::ptr::with_exposed_provenance_mut::<EXCEPTION_POINTERS>(pointers);
    if let Some(report) = unsafe { report(pointers, false) } {
        let report = format!("{report}{}", output_lines());
        let _ = writeln!(std::io::stderr(), "{}", report.trim_end());
        tracing::error!(target: "crash", "{}", report.trim_end());
        append(&report);
    }
    ravana_input::release_cursor();
}

/// The report of the exception at `pointers`: `None` when there is none,
/// or, with `ending_only`, when it is not one that ends runs.
///
/// # Safety
///
/// `pointers` must be null or Windows' records of an exception.
unsafe fn report(pointers: *mut EXCEPTION_POINTERS, ending_only: bool) -> Option<String> {
    let pointers = unsafe { pointers.as_ref() }?;
    let record = unsafe { pointers.ExceptionRecord.as_ref() }?;
    let context = unsafe { pointers.ContextRecord.as_ref() }?;
    let code = record.ExceptionCode.0.cast_unsigned();
    let meaning = ENDING
        .iter()
        .find(|&&(known, _)| known == code)
        .map(|&(_, meaning)| meaning);
    if ending_only && meaning.is_none() {
        return None;
    }
    let address = record.ExceptionAddress.addr();
    let count = usize::try_from(record.NumberParameters)
        .unwrap_or(0)
        .min(15);
    let parameters = &record.ExceptionInformation[..count];
    let what = meaning.unwrap_or("an exception");
    let mut text = if ending_only {
        format!(
            "Ravana saw {what} ({code:#010x}) at {}\n",
            place(address as u64)
        )
    } else {
        format!(
            "Ravana: nothing handled {what} ({code:#010x}) at {}\n",
            place(address as u64)
        )
    };
    details(&mut text, code, address, parameters);
    if let Some(known) = title_offset(address).and_then(known_stop) {
        let _ = writeln!(text, "  known stop: {known}");
    }
    let _ = writeln!(text, "  {}", registers(context));
    let mut start = *context;
    if let Some(caller) = lost_call(context) {
        let _ = writeln!(
            text,
            "  called from {} (the return address at rsp)",
            place(caller)
        );
        start.Rip = caller;
        start.Rsp += 8;
    }
    let mut frames = [0_u64; FRAMES];
    let count = walk(&start, own_stack(), &mut frames);
    for (index, &frame) in frames[..count].iter().enumerate() {
        let _ = writeln!(text, "  #{index:<2} {}", place(frame));
    }
    Some(text)
}

/// The return address on top of the stack when `context` stopped at 0 or
/// at memory that is not there: a call through a bad pointer runs no
/// instruction, so its caller's return address is still at `rsp`.
pub(crate) fn lost_call(context: &CONTEXT) -> Option<u64> {
    let rip = usize::try_from(context.Rip).ok()?;
    let there = rip != 0
        && ravana_sys::vm::query(rip).is_ok_and(|region| !matches!(region.state, FREE | RESERVED));
    if there {
        return None;
    }
    let rsp = usize::try_from(context.Rsp).ok()?;
    let mut word = [0_u8; 8];
    ravana_sys::safe::read(rsp, &mut word).then(|| u64::from_le_bytes(word))
}

/// Adds what the exception `code` at `address` with `parameters` says
/// beyond its kind: the address an access touched and what lies there, a
/// C++ throw's type, an illegal instruction's bytes.
fn details(text: &mut String, code: u32, address: usize, parameters: &[usize]) {
    if code == ACCESS_VIOLATION
        && let [action, target, ..] = *parameters
    {
        let action = match action {
            0 => "reading",
            1 => "writing",
            _ => "executing",
        };
        let _ = writeln!(text, "  while {action} {target:#x}: {}", describe(target));
    }
    if code == CPP_THROW
        && let Some(thrown) = thrown(parameters)
    {
        let _ = writeln!(text, "  a C++ throw of {thrown}");
    }
    if code == ILLEGAL_INSTRUCTION || code == PRIVILEGED_INSTRUCTION {
        let _ = writeln!(text, "  its bytes: {}", instruction_bytes(address));
    }
}

/// The general registers of `context`, on one line.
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

/// What lies at `address`, as `VirtualQuery` says.
pub(crate) fn describe(address: usize) -> String {
    let Ok(region) = ravana_sys::vm::query(address) else {
        return String::from("beyond the address space");
    };
    if region.state == FREE {
        return String::from("unmapped");
    }
    if region.state == RESERVED {
        return String::from("reserved but not committed");
    }
    let what = if region.protect & GUARD != 0 {
        String::from("guard-page protected")
    } else {
        match region.protect {
            0x01 => String::from("PAGE_NOACCESS"),
            0x02 => String::from("PAGE_READONLY"),
            0x04 => String::from("PAGE_READWRITE"),
            0x08 => String::from("PAGE_WRITECOPY"),
            0x10 => String::from("PAGE_EXECUTE"),
            0x20 => String::from("PAGE_EXECUTE_READ"),
            0x40 => String::from("PAGE_EXECUTE_READWRITE"),
            0x80 => String::from("PAGE_EXECUTE_WRITECOPY"),
            protect => format!("page protection {protect:#x}"),
        }
    };
    if region.kind == IMAGE {
        return format!("{what} inside {}", place(address as u64));
    }
    what
}

/// The bytes of the instruction at `address` in hex: up to 15 of them,
/// none past its page, as the next page may not be there; the `rdpru`
/// instruction is named.
pub(crate) fn instruction_bytes(address: usize) -> String {
    let length = (0x1000 - (address & 0xFFF)).min(15);
    let mut bytes = [0_u8; 15];
    if !ravana_sys::safe::read(address, &mut bytes[..length]) {
        return String::from("unreadable");
    }
    let mut text = bytes[..length]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ");
    if bytes[..length].starts_with(&[0x0F, 0x01, 0xFD]) {
        text.push_str(", the rdpru instruction");
    }
    text
}

/// The 32-bit value at `at`, when it can be read.
fn read_i32(at: usize) -> Option<i32> {
    let mut bytes = [0_u8; 4];
    ravana_sys::safe::read(at, &mut bytes).then(|| i32::from_le_bytes(bytes))
}

/// The text at `at`, at most `N` bytes up to a NUL, when it can be read.
fn read_text<const N: usize>(at: usize) -> Option<String> {
    let mut bytes = [0_u8; N];
    if !ravana_sys::safe::read(at, &mut bytes) {
        return None;
    }
    let end = bytes.iter().position(|&byte| byte == 0).unwrap_or(N);
    Some(String::from_utf8_lossy(&bytes[..end]).into_owned())
}

/// `base` plus the RVA read at `at`.
fn rva_at(base: usize, at: usize) -> Option<usize> {
    base.checked_add(usize::try_from(read_i32(at)?).ok()?)
}

/// The decorated name of the type a C++ throw with `parameters` threw,
/// with an integer's value or a standard exception's message.
fn thrown(parameters: &[usize]) -> Option<String> {
    let [magic, object, info, base, ..] = *parameters else {
        return None;
    };
    if magic != CXX_EXCEPTION_MAGIC || info == 0 {
        return None;
    }
    let types = rva_at(base, info + 12)?;
    let count = usize::try_from(read_i32(types)?).ok()?.min(16);
    let names: Vec<String> = (0..count)
        .map_while(|index| {
            let catchable = rva_at(base, types + 4 + index * 4)?;
            let descriptor = rva_at(base, catchable + 4)?;
            read_text::<128>(descriptor + 16)
        })
        .collect();
    let first = names.first()?.clone();
    if [".H", ".I", ".J", ".K"].contains(&first.as_str())
        && object != 0
        && let Some(value) = read_i32(object)
    {
        return Some(format!("{first} carrying {:#010x}", value.cast_unsigned()));
    }
    let standard = names.iter().any(|name| name == ".?AVexception@std@@");
    if standard && object != 0 {
        let mut pointer = [0_u8; 8];
        if ravana_sys::safe::read(object + 8, &mut pointer) {
            let message = usize::from_le_bytes(pointer);
            if message != 0
                && let Some(message) = read_text::<200>(message)
            {
                return Some(format!("{first} saying \"{message}\""));
            }
        }
    }
    Some(first)
}

/// The calling thread's stack: its lowest and highest addresses.
pub(crate) fn own_stack() -> (usize, usize) {
    let (mut low, mut high) = (0_usize, 0_usize);
    unsafe { GetCurrentThreadStackLimits(&raw mut low, &raw mut high) };
    (low, high)
}

/// A thread's registers on sixteen bytes, as Windows reads, captures and
/// unwinds them: the record alone is laid out on eight, and Windows'
/// calls that fill it store its vector registers as aligned, refusing or
/// faulting on a record that is not.
#[repr(C, align(16))]
pub(crate) struct Registers(pub(crate) CONTEXT);

/// Walks the stack of `context` within `stack` (its lowest and highest
/// addresses) into `frames` without allocating, as it may walk a frozen
/// thread that holds the heap's lock; the number of frames found. A
/// function without unwind data returns to the word at `rsp`. The
/// registers are unwound in a record of their own on sixteen bytes,
/// [`Registers`].
pub(crate) fn walk(context: &CONTEXT, stack: (usize, usize), frames: &mut [u64; FRAMES]) -> usize {
    let (low, high) = stack;
    let mut registers = Registers(*context);
    let mut count = 0;
    for slot in frames.iter_mut() {
        let pc = registers.0.Rip;
        if pc == 0 {
            break;
        }
        *slot = pc;
        count += 1;
        let mut image_base = 0_u64;
        let entry = unsafe { RtlLookupFunctionEntry(pc, &raw mut image_base, None) };
        if entry.is_null() {
            let Ok(rsp) = usize::try_from(registers.0.Rsp) else {
                break;
            };
            let mut word = [0_u8; 8];
            if rsp < low || rsp >= high || !ravana_sys::safe::read(rsp, &mut word) {
                break;
            }
            registers.0.Rip = u64::from_le_bytes(word);
            registers.0.Rsp += 8;
        } else {
            let mut handler_data: *mut c_void = std::ptr::null_mut();
            let mut establisher = 0_u64;
            let _ = unsafe {
                RtlVirtualUnwind(
                    UNW_FLAG_NHANDLER,
                    image_base,
                    pc,
                    entry,
                    &raw mut registers.0,
                    &raw mut handler_data,
                    &raw mut establisher,
                    None,
                )
            };
        }
        let rsp = usize::try_from(registers.0.Rsp).unwrap_or(0);
        if rsp < low || rsp >= high {
            break;
        }
    }
    count
}

/// The offset of `address` in the title's executable, when it lies there.
fn title_offset(address: usize) -> Option<usize> {
    let base = ravana_platform::process::record::main_image();
    let (name, module) = ravana_sys::process::module_at(address)?;
    let _ = name;
    (base != 0 && module == base).then(|| address - base)
}

/// `module+offset` for `address`, or the bare address.
pub(crate) fn place(address: u64) -> String {
    let found = usize::try_from(address)
        .ok()
        .and_then(|at| Some((at, ravana_sys::process::module_at(at)?)));
    match found {
        Some((at, (name, base))) => format!("{name}+{:#x}", at - base),
        None => format!("{address:#x}"),
    }
}
