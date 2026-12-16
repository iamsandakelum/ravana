//! Cases 8.4.1 to 8.4.5 and 8.4.7: a missing import that traps, ending the
//! other threads, unwinding a stack, what lies at an address, an
//! instruction's bytes, and stack reports.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use ravana_platform::loader;
use ravana_sys::vm::{self, Placement};
use windows::Win32::System::Diagnostics::Debug::{CONTEXT, RtlCaptureContext};
use windows::Win32::System::Threading::GetCurrentThreadId;

use crate::crash::{self, FRAMES, Registers};
use crate::stubs::{self, Policy};
use crate::{exit, stacks};

/// `MEM_COMMIT | MEM_RESERVE`.
const COMMIT_RESERVE: u32 = 0x3000;

/// `MEM_RESERVE`.
const RESERVE: u32 = 0x2000;

/// `MEM_RELEASE`.
const RELEASE: u32 = 0x8000;

/// The child of case 8.4.1, run only with `RAVANA_TEST_CRASH_LOG` set: a
/// call of a missing import under the trap policy, with the crash log
/// where the variable says.
#[test]
fn trap_child() {
    let Some(log) = std::env::var_os("RAVANA_TEST_CRASH_LOG") else {
        return;
    };
    crash::install(PathBuf::from(log));
    loader::install(loader::Hooks {
        stop_thread_notices: |_| false,
        title_output: crash::title_output,
        crash_note: crash::note,
        crash: crash::unhandled,
        heap_give_back: || {},
    });
    crash::title_output("the stand-in title's last words");
    let thunks = stubs::make(&[String::from("nowhere.dll!Absent")], Policy::Trap).unwrap();
    let call =
        unsafe { std::mem::transmute::<usize, unsafe extern "system" fn() -> u64>(thunks[0]) };
    let _ = unsafe { call() };
}

/// The game's own assertions the crash report names: its per-frame
/// graphics pool out of room at either side, a resource's pointer outside
/// its data blocks and a pool of its worker threads' objects full, each
/// where the game's executable holds an `int3`, read from the executable
/// in the game's folder `RAVANA_GAME_DIR` names where it is set.
#[test]
fn the_games_assertions_are_named() {
    let assertions = [
        (0x3_1F50, "per-frame graphics pool"),
        (0x3_202C, "per-frame graphics pool"),
        (0x4DA_6315, "outside its data blocks"),
        (0x524_8F91, "RAVANA_POOL_ROOM"),
    ];
    for (offset, named) in assertions {
        let known = crash::known_stop(offset).unwrap_or_default();
        assert!(known.contains(named), "{offset:#x}: {known}");
    }
    assert_eq!(crash::known_stop(0x3_1F51), None);
    let Some(game) = super::game_executable() else {
        return;
    };
    for (offset, _) in assertions {
        let rva = u32::try_from(offset).unwrap();
        assert_eq!(
            super::image_bytes(&game, rva, 1),
            Some(vec![0xCC]),
            "{offset:#x}"
        );
    }
}

/// Case 8.4.1, in a child: a call of a missing import under the trap
/// policy ends the process unsuccessfully, and the crash log names the
/// import, with the title's last output.
#[test]
fn a_trapped_missing_import_ends_the_process() {
    let folder = tempfile::tempdir().unwrap();
    let log = folder.path().join("crashes.log");
    let status = super::rerun("tests::crash::trap_child", folder.path())
        .env("RAVANA_TEST_CRASH_LOG", &log)
        .status()
        .unwrap();
    let code = status.code();
    assert_ne!(code, Some(0));
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(
        text.contains("Ravana: the title called nowhere.dll!Absent, which no module provides"),
        "{text}"
    );
    assert!(text.contains("the stand-in title's last words"), "{text}");
}

/// The child of case 8.4.2, run only with `RAVANA_TEST_ENDING_FILE` set:
/// ends every other thread but one, then writes whether a busy thread
/// stopped and the kept one goes on.
#[test]
fn ending_child() {
    static BUSY: AtomicU64 = AtomicU64::new(0);
    static KEPT: AtomicU64 = AtomicU64::new(0);
    static KEPT_ID: AtomicU32 = AtomicU32::new(0);
    let Some(file) = std::env::var_os("RAVANA_TEST_ENDING_FILE") else {
        return;
    };
    std::thread::spawn(|| {
        loop {
            BUSY.fetch_add(1, Ordering::Relaxed);
        }
    });
    std::thread::spawn(|| {
        KEPT_ID.store(unsafe { GetCurrentThreadId() }, Ordering::SeqCst);
        loop {
            KEPT.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(Duration::from_millis(1));
        }
    });
    while BUSY.load(Ordering::Relaxed) == 0 || KEPT.load(Ordering::Relaxed) == 0 {
        std::thread::yield_now();
    }
    exit::stop_every_other_thread(&[KEPT_ID.load(Ordering::SeqCst)]);
    let (busy, kept) = (BUSY.load(Ordering::Relaxed), KEPT.load(Ordering::Relaxed));
    std::thread::sleep(Duration::from_millis(300));
    let stopped = BUSY.load(Ordering::Relaxed) == busy;
    let going = KEPT.load(Ordering::Relaxed) > kept;
    std::fs::write(file, format!("busy stopped {stopped}, kept going {going}")).unwrap();
    std::process::exit(0);
}

/// Case 8.4.2, in a child: ending the other threads but a kept one stops a
/// busy thread, and the kept one goes on.
#[test]
fn ending_other_threads_keeps_the_one_asked_for() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("ended");
    let status = super::rerun("tests::crash::ending_child", folder.path())
        .env("RAVANA_TEST_ENDING_FILE", &file)
        .status()
        .unwrap();
    let code = status.code();
    assert_eq!(code, Some(0));
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(text, "busy stopped true, kept going true");
}

/// The frames of the calling thread from inside this function, by the
/// runtime's walk and by the system's.
#[inline(never)]
fn capture() -> (Vec<u64>, Vec<u64>) {
    let mut context = Registers(CONTEXT::default());
    unsafe { RtlCaptureContext(&raw mut context.0) };
    let mut frames = [0_u64; FRAMES];
    let count = crash::walk(&context.0, crash::own_stack(), &mut frames);
    let system = ravana_sys::process::return_addresses(0, 16)
        .into_iter()
        .map(|address| address as u64)
        .collect();
    (frames[..count].to_vec(), system)
}

/// The innermost helper.
#[inline(never)]
fn innermost() -> (Vec<u64>, Vec<u64>) {
    std::hint::black_box(capture())
}

/// The middle helper.
#[inline(never)]
fn middle() -> (Vec<u64>, Vec<u64>) {
    std::hint::black_box(innermost())
}

/// The outermost helper.
#[inline(never)]
fn outermost() -> (Vec<u64>, Vec<u64>) {
    std::hint::black_box(middle())
}

/// Case 8.4.3: unwinding from inside three nested helpers gives the
/// capturing function and the three helpers first, all different, and the
/// helpers' frames are the system's own, in the same order. (The capture
/// may sit in a wrapper of its own, one frame further in.)
#[test]
fn unwinding_three_nested_helpers() {
    ravana_sys::safe::install();
    let (frames, system) = outermost();
    assert!(frames.len() >= 5, "{frames:x?}");
    for (index, frame) in frames[..5].iter().enumerate() {
        assert!(!frames[..index].contains(frame), "{frames:x?}");
    }
    let shared: Vec<usize> = frames[..5]
        .iter()
        .filter_map(|frame| system.iter().position(|known| known == frame))
        .collect();
    assert!(shared.len() >= 3, "{frames:x?} against {system:x?}");
    assert!(
        shared.windows(2).all(|pair| pair[1] == pair[0] + 1),
        "{shared:?}"
    );
}

/// Case 8.4.4: what lies at an address, as reports say it: a reserved
/// page, read-only, guard and no-access pages, a released range, address
/// 0, the highest address and code in an image. A released page may be
/// taken again at once by another test's thread, so it is tried afresh a
/// few times.
#[test]
fn addresses_are_described() {
    ravana_sys::safe::install();
    let reserved = vm::allocate(None, 0x1000, RESERVE, 0x01, Placement::ANYWHERE).unwrap();
    assert_eq!(crash::describe(reserved), "reserved but not committed");
    let read_only = vm::allocate(None, 0x1000, COMMIT_RESERVE, 0x02, Placement::ANYWHERE).unwrap();
    assert_eq!(crash::describe(read_only), "PAGE_READONLY");
    let guard = vm::allocate(None, 0x1000, COMMIT_RESERVE, 0x104, Placement::ANYWHERE).unwrap();
    assert_eq!(crash::describe(guard), "guard-page protected");
    let no_access = vm::allocate(None, 0x1000, COMMIT_RESERVE, 0x01, Placement::ANYWHERE).unwrap();
    assert_eq!(crash::describe(no_access), "PAGE_NOACCESS");
    let released = (0..8).find_map(|_| {
        let page = vm::allocate(None, 0x1000, COMMIT_RESERVE, 0x04, Placement::ANYWHERE).unwrap();
        unsafe { vm::free(page, 0, RELEASE) }.unwrap();
        (crash::describe(page) == "unmapped").then_some(page)
    });
    assert!(
        released.is_some(),
        "a released page read as mapped eight times over: other threads took it each time"
    );
    assert_eq!(crash::describe(0), "unmapped");
    assert_eq!(crash::describe(usize::MAX), "beyond the address space");
    let code = crash::describe(addresses_are_described as *const () as usize);
    assert!(
        code.starts_with("PAGE_EXECUTE_READ inside ") && code.contains("+0x"),
        "{code}"
    );
    for (address, size) in [(reserved, 0), (read_only, 0), (guard, 0), (no_access, 0)] {
        unsafe { vm::free(address, size, RELEASE) }.unwrap();
    }
}

/// Case 8.4.5: an instruction's bytes are shown up to 15, never past its
/// page when the next is not readable; `rdpru` is named.
#[test]
fn instruction_bytes_stop_at_the_page() {
    ravana_sys::safe::install();
    let base = vm::allocate(None, 0x2000, COMMIT_RESERVE, 0x04, Placement::ANYWHERE).unwrap();
    unsafe { vm::protect(base + 0x1000, 0x1000, 0x01) }.unwrap();
    let write = |at: usize, bytes: &[u8]| {
        let target = std::ptr::with_exposed_provenance_mut::<u8>(at);
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), target, bytes.len()) };
    };
    let long: Vec<u8> = (0x31..0x41).collect();
    write(base + 0x100, &long);
    let shown = crash::instruction_bytes(base + 0x100);
    assert_eq!(shown, "31 32 33 34 35 36 37 38 39 3a 3b 3c 3d 3e 3f");
    write(base + 0xFFD, &[0x66, 0x0F, 0x38]);
    assert_eq!(crash::instruction_bytes(base + 0xFFD), "66 0f 38");
    write(base + 0x200, &[0x0F, 0x01, 0xFD, 0xC3]);
    assert!(crash::instruction_bytes(base + 0x200).ends_with("rdpru instruction"));
    unsafe { vm::free(base, 0, RELEASE) }.unwrap();
}

/// A thread that waits a few calls deep: it sends its id, then waits for
/// the word to end; its id.
#[inline(never)]
fn waiting(sender: &mpsc::Sender<u32>, stop: &mpsc::Receiver<()>) -> u32 {
    std::hint::black_box(waiting_deeper(sender, stop))
}

/// One call deeper; the thread's id.
#[inline(never)]
fn waiting_deeper(sender: &mpsc::Sender<u32>, stop: &mpsc::Receiver<()>) -> u32 {
    let id = unsafe { GetCurrentThreadId() };
    sender.send(id).unwrap();
    let _ = stop.recv();
    std::hint::black_box(id)
}

/// Case 8.4.7: the times `RAVANA_STACKS` asks for are read in order, a
/// negative one meaning at once and the others that are no duration
/// dropped; another thread's stack unwinds to three frames or more, with
/// its start routine named.
#[test]
fn stack_reports() {
    assert_eq!(
        stacks::schedule_of("12, 3.5,abc,-7,inf,NaN,1e30"),
        [
            Duration::ZERO,
            Duration::from_millis(3500),
            Duration::from_secs(12)
        ]
    );
    assert_eq!(stacks::schedule_of(""), Vec::<Duration>::new());
    ravana_sys::safe::install();
    let (sender, ids) = mpsc::channel();
    let (stopper, stop) = mpsc::channel();
    let thread = std::thread::spawn(move || waiting(&sender, &stop));
    let id = ids.recv().unwrap();
    std::thread::sleep(Duration::from_millis(50));
    let mut frames = [0_u64; FRAMES];
    let line = stacks::thread_report(id, &mut frames).unwrap();
    stopper.send(()).unwrap();
    thread.join().unwrap();
    let (head, places) = line.split_once(": ").unwrap();
    assert!(places.split(" < ").count() >= 3, "{line}");
    assert!(head.contains(" from ") && head.contains("+0x"), "{line}");
}

/// A stop at address 0 or at memory that is not there names the caller
/// from the return address on top of the stack; a stop in code does not.
#[test]
fn lost_calls_name_their_caller() {
    let pushed = [0x7FF6_1234_5678_u64, 0];
    let mut context = CONTEXT {
        Rsp: pushed.as_ptr().expose_provenance() as u64,
        ..CONTEXT::default()
    };
    assert_eq!(crash::lost_call(&context), Some(0x7FF6_1234_5678));
    context.Rip = 0x10;
    assert_eq!(crash::lost_call(&context), Some(0x7FF6_1234_5678));
    context.Rip = crash::lost_call as *const () as u64;
    assert_eq!(crash::lost_call(&context), None);
}
