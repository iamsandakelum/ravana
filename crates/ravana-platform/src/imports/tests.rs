use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::Duration;

use ravana_core::graphics::RayTracing;

use super::{PassThrough, Provenance, classify, modules, resolve, table};
use crate::host;

/// Case 12 of spec 15, the table's part: where ray tracing runs off or on
/// the card's own cores the `bvh` module serves the console's structure
/// builder, so its library is never mapped; in software none serves it
/// and the library maps.
#[test]
fn the_builder_is_served_unless_in_software() {
    for (rays, served) in [
        (RayTracing::Off, Some("bvh")),
        (RayTracing::Hardware, Some("bvh")),
        (RayTracing::Software, None),
    ] {
        let modules = modules(rays);
        let serving = modules
            .iter()
            .find(|module| module.serves("XboxBvhBuilder.dll"))
            .map(|module| module.name);
        assert_eq!(serving, served, "{rays}");
    }
}

/// Cases 8.1.2 and 8.1.3: a DLL nothing serves is missing with no list;
/// with the default list a Windows API set passes through, while a console
/// library nobody implements and nobody passes stays missing.
#[test]
fn passes_through_only_listed_dlls() {
    assert_eq!(
        classify(
            "api-ms-win-core-synch-l1-1-0.dll",
            "Sleep",
            PassThrough::Strict
        ),
        Provenance::Missing
    );
    assert_eq!(
        classify(
            "api-ms-win-core-synch-l1-2-0.dll",
            "Sleep",
            PassThrough::Default
        ),
        Provenance::Host
    );
    assert_eq!(
        classify("xmem.dll", "XMemSetAllocationHooks", PassThrough::Default),
        Provenance::Missing
    );
}

/// The game's waits on one object are Ravana's, asked before they block,
/// while its other waits stay Windows' own.
#[test]
fn single_object_waits_are_answered() {
    for symbol in ["WaitForSingleObject", "WaitForSingleObjectEx"] {
        assert_eq!(
            classify(
                "api-ms-win-core-synch-l1-1-0.dll",
                symbol,
                PassThrough::Default
            ),
            Provenance::Ravana
        );
    }
    for symbol in ["Sleep", "WaitForMultipleObjects"] {
        assert_eq!(
            classify(
                "api-ms-win-core-synch-l1-2-1.dll",
                symbol,
                PassThrough::Default
            ),
            Provenance::Host
        );
    }
}

/// Case 8.1.4: an override wins over Windows.
#[test]
fn overrides_win() {
    let (provenance, address) = resolve(
        "api-ms-win-core-libraryloader-l1-2-0.dll",
        "GetModuleHandleW",
        PassThrough::Default,
    );
    assert_eq!(provenance, Provenance::Ravana);
    assert_eq!(
        address,
        Some(crate::kernel::modules::get_module_handle_w as *const () as usize)
    );
}

/// The game's calls placing its threads on processors and turning its
/// wake boosts off are Ravana's, its reads of where they run and its hints
/// Windows' own.
#[test]
fn placement_calls_are_answered() {
    for (dll, symbol) in [
        (
            "api-ms-win-core-processtopology-l1-1-0.dll",
            "SetThreadGroupAffinity",
        ),
        (
            "api-ms-win-core-processtopology-obsolete-l1-1-0.dll",
            "SetThreadAffinityMask",
        ),
        ("kernel32.dll", "SetThreadAffinityMask"),
        (
            "api-ms-win-core-processthreads-l1-1-2.dll",
            "SetProcessPriorityBoost",
        ),
    ] {
        assert_eq!(
            classify(dll, symbol, PassThrough::Default),
            Provenance::Ravana,
            "{dll}!{symbol}"
        );
    }
    for (dll, symbol) in [
        (
            "api-ms-win-core-processtopology-l1-1-0.dll",
            "GetThreadGroupAffinity",
        ),
        (
            "api-ms-win-core-processthreads-l1-1-1.dll",
            "SetThreadIdealProcessorEx",
        ),
    ] {
        assert_eq!(
            classify(dll, symbol, PassThrough::Default),
            Provenance::Host,
            "{dll}!{symbol}"
        );
    }
}

/// Case 8.1.6: no module lists one export twice; DLL patterns match in any
/// case, by prefix where they end in `*`, and no further.
#[test]
fn modules_are_well_formed() {
    for module in table() {
        let mut names: Vec<&str> = module.exports.iter().map(|&(name, _)| name).collect();
        let count = names.len();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), count, "{}", module.name);
    }
    let kernel = table()
        .iter()
        .find(|module| module.name == "kernel")
        .unwrap();
    assert!(kernel.serves("API-MS-WIN-CORE-LIBRARYLOADER-L1-2-0.dll"));
    assert!(!kernel.serves("api-ms-win-core-file-l1-1-0.dll"));
}

/// Whether the child of case 8.1.7 is armed: set only in that child.
static ARMED: AtomicBool = AtomicBool::new(false);

/// 0 until thread B's callback starts, 1 once it lets thread A go, 2 once
/// its own lookup succeeded.
static STAGE: AtomicU8 = AtomicU8::new(0);

/// A TLS callback of the test program: armed, the first thread to start
/// after arming lets thread A go, sleeps 500 ms under Windows' loader lock
/// and looks a host function up.
///
/// # Safety
///
/// Called by Windows as threads start and end.
unsafe extern "system" fn on_thread(_module: *mut c_void, reason: u32, _reserved: *mut c_void) {
    const THREAD_ATTACH: u32 = 2;
    if reason != THREAD_ATTACH || !ARMED.swap(false, Ordering::SeqCst) {
        return;
    }
    STAGE.store(1, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(500));
    if host::procedure("kernel32.dll", "GetTickCount").is_some() {
        STAGE.store(2, Ordering::SeqCst);
    }
}

/// The test program's TLS callback, which Windows calls under its loader
/// lock as each thread starts.
#[used]
#[unsafe(link_section = ".CRT$XLB")]
static ON_THREAD: unsafe extern "system" fn(*mut c_void, u32, *mut c_void) = on_thread;

/// The child of case 8.1.7, run only with `RAVANA_TEST_LOADER_LOCK=1`:
/// thread A looks up a function of a DLL nothing loaded yet while thread
/// B's start, under the loader lock, looks up another; both succeed.
#[test]
fn loader_lock_child() {
    if std::env::var("RAVANA_TEST_LOADER_LOCK").as_deref() != Ok("1") {
        return;
    }
    let a = std::thread::spawn(|| {
        while STAGE.load(Ordering::SeqCst) == 0 {
            std::thread::yield_now();
        }
        host::procedure("cabinet.dll", "FDICreate").is_some()
    });
    std::thread::sleep(Duration::from_millis(50));
    ARMED.store(true, Ordering::SeqCst);
    let b = std::thread::spawn(|| STAGE.load(Ordering::SeqCst));
    assert!(a.join().unwrap());
    assert_eq!(b.join().unwrap(), 2);
}

/// Case 8.1.7: a lookup that loads a DLL and a lookup inside a thread's
/// TLS callback, under Windows' loader lock, do not deadlock; the child
/// running them is ended after 30 s if they do.
#[test]
fn lookups_never_deadlock_under_the_loader_lock() {
    let program = std::env::current_exe().unwrap();
    let mut child = std::process::Command::new(program)
        .args([
            "imports::tests::loader_lock_child",
            "--exact",
            "--test-threads=1",
        ])
        .env("RAVANA_TEST_LOADER_LOCK", "1")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let began = std::time::Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if began.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            break None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.is_some_and(|status| status.success()), "{status:?}");
}
