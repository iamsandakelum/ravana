use std::ffi::c_void;
use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetProcessId;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, SC_CLOSE, SendMessageW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_SYSCOMMAND,
};
use windows::core::w;

use super::{
    CONSTRAINED, INVALID_PARAMETER, RELAUNCHED_FROM, Registration, Routine, SUSPEND, end,
    inheritable_self, on_end, register_constrained, register_suspend, relaunch, suspend_title,
    unregister_constrained, unregister_suspend, wait_for_the_one_replaced,
};

/// Held by each test that registers routines or reads the environment it
/// changes.
static LISTS: Mutex<()> = Mutex::new(());

/// What the routines of this process were called with, in order.
static HEARD: Mutex<Vec<(u8, u8)>> = Mutex::new(Vec::new());

/// The names of test routines, passed as their contexts.
static NAMES: [u8; 3] = *b"abc";

/// Takes [`LISTS`].
fn lists() -> MutexGuard<'static, ()> {
    LISTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The context naming routine `index`.
fn named(index: usize) -> *mut c_void {
    std::ptr::from_ref(&NAMES[index]).cast_mut().cast()
}

/// Notes its call: the name behind `context` and the flag.
unsafe extern "system" fn heard(flag: u8, context: *mut c_void) {
    let name = unsafe { context.cast::<u8>().read() };
    HEARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((name, flag));
}

/// A register call.
type Register = unsafe extern "system" fn(Option<Routine>, *mut c_void, *mut usize) -> u32;

/// The ids registered in `list`.
fn ids(list: &Mutex<Vec<Registration>>) -> Vec<usize> {
    super::lock(list).iter().map(|&(id, _, _)| id).collect()
}

/// Case 8.7.1: two registrations of each kind, the first unregistered,
/// leave the second; a null routine or a null id is refused.
#[test]
fn registrations() {
    let _lists = lists();
    let kinds: [(
        Register,
        extern "system" fn(usize),
        &Mutex<Vec<Registration>>,
    ); 2] = [
        (register_suspend, unregister_suspend, &SUSPEND),
        (register_constrained, unregister_constrained, &CONSTRAINED),
    ];
    for (register, unregister, list) in kinds {
        let (mut first, mut second) = (0, 0);
        assert_eq!(
            unsafe { register(Some(heard), named(0), &raw mut first) },
            0
        );
        assert_eq!(
            unsafe { register(Some(heard), named(1), &raw mut second) },
            0
        );
        assert!(first != 0 && second != 0 && first != second);
        unregister(first);
        assert!(ids(list).contains(&second));
        assert!(!ids(list).contains(&first));
        unregister(second);
        assert!(!ids(list).contains(&second));
        let refused = unsafe { register(None, named(0), &raw mut first) };
        assert_eq!(refused, INVALID_PARAMETER);
        let nowhere = unsafe { register(Some(heard), named(0), std::ptr::null_mut()) };
        assert_eq!(nowhere, INVALID_PARAMETER);
    }
}

/// Case 8.7.2: suspending runs the constrained-change routines first, in
/// registration order, then the suspend routines, each with flag 1.
#[test]
fn constrained_routines_run_first() {
    let _lists = lists();
    let (mut a, mut b, mut c) = (0, 0, 0);
    assert_eq!(
        unsafe { register_suspend(Some(heard), named(2), &raw mut c) },
        0
    );
    assert_eq!(
        unsafe { register_constrained(Some(heard), named(0), &raw mut a) },
        0
    );
    assert_eq!(
        unsafe { register_constrained(Some(heard), named(1), &raw mut b) },
        0
    );
    let constrained = super::lock(&CONSTRAINED).clone();
    let suspend = super::lock(&SUSPEND).clone();
    HEARD.lock().unwrap_or_else(PoisonError::into_inner).clear();
    suspend_title(&constrained, &suspend);
    let order = HEARD.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert_eq!(order, [(b'a', 1), (b'b', 1), (b'c', 1)]);
    unregister_constrained(a);
    unregister_constrained(b);
    unregister_suspend(c);
}

/// Appends `line` to the file `RAVANA_TEST_END_FILE` names.
fn write_line(line: &str) {
    let path = std::env::var_os("RAVANA_TEST_END_FILE").unwrap();
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(file, "{line}").unwrap();
}

/// A constrained routine of the children: notes its flag.
unsafe extern "system" fn constrained_noted(flag: u8, _context: *mut c_void) {
    write_line(&format!("constrained {flag}"));
}

/// A suspend routine of the children: notes its flag.
unsafe extern "system" fn suspend_noted(flag: u8, _context: *mut c_void) {
    write_line(&format!("suspend {flag}"));
}

/// A suspend routine of the children that never returns.
unsafe extern "system" fn suspend_stuck(_flag: u8, _context: *mut c_void) {
    write_line("stuck");
    loop {
        std::thread::park();
    }
}

/// The last step of the children.
fn last_noted() {
    write_line("last");
}

/// The child of the ending cases, run only with `RAVANA_TEST_END` set:
/// `close` closes a hooked window through its system menu; `stuck` ends
/// the title with a suspend routine that never returns and a "then" step.
/// Either way the process must end before the child gives up.
#[test]
fn ending_child() {
    let Ok(how) = std::env::var("RAVANA_TEST_END") else {
        return;
    };
    let mut id = 0;
    let routine = if how == "stuck" {
        suspend_stuck
    } else {
        suspend_noted
    };
    assert_eq!(
        unsafe { register_constrained(Some(constrained_noted), std::ptr::null_mut(), &raw mut id) },
        0
    );
    assert_eq!(
        unsafe { register_suspend(Some(routine), std::ptr::null_mut(), &raw mut id) },
        0
    );
    on_end(last_noted);
    if how == "close" {
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("title"),
                WINDOW_STYLE(0),
                0,
                0,
                16,
                16,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap();
        unsafe { crate::window::hook(window) };
        let close = WPARAM(usize::try_from(SC_CLOSE).unwrap());
        let _ = unsafe { SendMessageW(window, WM_SYSCOMMAND, Some(close), Some(LPARAM(0))) };
    } else {
        end(
            "a test ends the title",
            Some(Box::new(|| write_line("then"))),
        );
    }
    std::thread::sleep(Duration::from_secs(30));
    panic!("the title did not end");
}

/// Runs the ending child for `how` and returns its exit code, how long it
/// ran and the lines its routines wrote.
fn run_ending(how: &str) -> (Option<i32>, Duration, Vec<String>) {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("heard");
    let started = Instant::now();
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "lifecycle::tests::ending_child",
            "--exact",
            "--test-threads=1",
        ])
        .env("RAVANA_TEST_END", how)
        .env("RAVANA_TEST_END_FILE", &file)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    let lines = lines_of(&file);
    (status.code(), started.elapsed(), lines)
}

/// The lines of the file at `path`; none when it is not there.
fn lines_of(path: &Path) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Case 8.7.2 and the close handling, in a child: closing the title's
/// window from its system menu runs the constrained routine, then the
/// suspend routine, each with flag 1, then the last step, and ends the
/// process with code 0.
#[test]
fn closing_the_window_ends_the_title() {
    let (code, elapsed, lines) = run_ending("close");
    assert_eq!(code, Some(0));
    assert!(elapsed < Duration::from_secs(20), "{elapsed:?}");
    assert_eq!(lines, ["constrained 1", "suspend 1", "last"]);
}

/// A suspend routine that never returns holds the end back for the
/// console's second, no longer; the "then" step and the last step still
/// run, once.
#[test]
fn a_stuck_title_ends_after_a_second() {
    let (code, elapsed, lines) = run_ending("stuck");
    assert_eq!(code, Some(0));
    assert!(elapsed >= Duration::from_secs(1), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");
    assert_eq!(lines, ["constrained 1", "stuck", "then", "last"]);
}

/// The child of the relaunch case, run only with
/// `RAVANA_TEST_RELAUNCH_FILE` set: writes the id of the process the
/// inherited handle names.
#[test]
fn relaunched_child() {
    let Some(file) = std::env::var_os("RAVANA_TEST_RELAUNCH_FILE") else {
        return;
    };
    let number: usize = std::env::var(RELAUNCHED_FROM).unwrap().parse().unwrap();
    let handle = HANDLE(std::ptr::with_exposed_provenance_mut(number));
    let id = unsafe { GetProcessId(handle) };
    fs::write(file, id.to_string()).unwrap();
}

/// A relaunch starts Ravana again with the arguments given, and the new
/// process inherits a handle to this one under `RAVANA_RELAUNCHED_FROM`.
#[test]
fn relaunches_hand_this_process_over() {
    let _lists = lists();
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("relaunched");
    unsafe { std::env::set_var("RAVANA_TEST_RELAUNCH_FILE", &file) };
    let arguments = [
        "lifecycle::tests::relaunched_child",
        "--exact",
        "--test-threads=1",
    ];
    relaunch(&arguments.map(String::from));
    unsafe { std::env::remove_var("RAVANA_TEST_RELAUNCH_FILE") };
    let started = Instant::now();
    while !file.exists() && started.elapsed() < Duration::from_secs(30) {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        std::process::id().to_string()
    );
}

/// The hand-off of a relaunched process: the variable naming the process
/// it replaces goes, and a process already ended is not waited for.
#[test]
fn the_new_process_waits_for_the_old() {
    let _lists = lists();
    let handle = inheritable_self().unwrap();
    assert_eq!(
        unsafe { GetProcessId(HANDLE(std::ptr::with_exposed_provenance_mut(handle))) },
        std::process::id()
    );
    let mut child = Command::new("cmd")
        .args(["/c", "exit", "0"])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    child.wait().unwrap();
    let ended = inheritable_child(&child);
    unsafe { std::env::set_var(RELAUNCHED_FROM, ended.to_string()) };
    let started = Instant::now();
    wait_for_the_one_replaced();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(std::env::var_os(RELAUNCHED_FROM).is_none());
}

/// A handle of this process to the ended `child`, as a number.
fn inheritable_child(child: &std::process::Child) -> usize {
    use std::os::windows::io::AsRawHandle as _;
    let raw = child.as_raw_handle();
    let process = unsafe { windows::Win32::System::Threading::GetCurrentProcess() };
    let mut copy = HANDLE::default();
    unsafe {
        windows::Win32::Foundation::DuplicateHandle(
            process,
            HANDLE(raw),
            process,
            &raw mut copy,
            0,
            false,
            windows::Win32::Foundation::DUPLICATE_SAME_ACCESS,
        )
    }
    .unwrap();
    copy.0.addr()
}
