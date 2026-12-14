use std::path::Path;
use std::time::Duration;

use windows::Win32::Foundation::{GetLastError, HANDLE};
use windows::Win32::System::SystemInformation::GROUP_AFFINITY;
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentThread, GetProcessPriorityBoost,
};
use windows::core::BOOL;

use super::modules::{
    free_library, get_module_file_name_a, get_module_file_name_w, get_module_handle_a,
    get_module_handle_w, get_proc_address, load_library_a, load_library_ex_w, load_library_w,
};
use super::threads::{
    argc_address, argv_address, lifted, set_process_priority_boost, set_thread_affinity_mask,
    set_thread_group_affinity, set_thread_priority,
};
use crate::imports;
use crate::process::record::{self, LateLoad};

/// A NUL-terminated UTF-16 string.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A NUL-terminated narrow string.
fn narrow(text: &str) -> Vec<u8> {
    text.bytes().chain(std::iter::once(0)).collect()
}

/// The last error of this thread.
fn last_error() -> u32 {
    unsafe { GetLastError() }.0
}

/// The base the tests record `C:\title\Mapped.dll` at.
const MAPPED: usize = 0x7FF7_0000_0000;

/// The base the tests' late loader maps `late.dll` at.
const LATE: usize = 0x7FF7_1000_0000;

/// The tests' late loader: maps `late.dll`, fails `broken.dll`, declines
/// the rest.
fn late_loader(file: &str) -> LateLoad {
    match file.to_ascii_lowercase().as_str() {
        "late.dll" => LateLoad::Mapped(LATE),
        "broken.dll" => LateLoad::Failed(String::from("its entry point failed")),
        _ => LateLoad::NotTitle,
    }
}

/// Case 8.3.1: idle through lowest become below normal, and a thread that
/// asks for idle through the override reads below normal back.
#[test]
fn low_priorities_are_lifted() {
    let asked = [-15, -2, -1, 0, 1, 2, 15];
    let given: Vec<i32> = asked.iter().map(|&priority| lifted(priority)).collect();
    assert_eq!(given, vec![-1, -1, -1, 0, 1, 2, 15]);
    std::thread::spawn(|| {
        let thread = unsafe { GetCurrentThread() };
        assert_eq!(unsafe { set_thread_priority(thread, -15) }, 1);
        assert_eq!(ravana_sys::cpu::current_thread().priority, -1);
    })
    .join()
    .unwrap();
}

/// Whether the test `test` of this program passes when run alone in a
/// child process with the variables `variables` set; the child is ended
/// after 30 s.
fn passes_alone(test: &str, variables: &[(&str, &str)]) -> bool {
    let program = std::env::current_exe().unwrap();
    let mut child = std::process::Command::new(program)
        .args([test, "--exact", "--test-threads=1"])
        .envs(variables.iter().copied())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let began = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status.success();
        }
        if began.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// A group mask of the processors `mask` of group 0.
fn group_mask(mask: usize) -> GROUP_AFFINITY {
    GROUP_AFFINITY {
        Mask: mask,
        Group: 0,
        Reserved: [0; 3],
    }
}

/// The game's masks for its threads are not passed on: each call answers
/// with the mask the thread has, which stays as it was.
#[test]
fn thread_masks_are_not_passed_on() {
    std::thread::spawn(|| {
        let thread = unsafe { GetCurrentThread() };
        let whole = ravana_sys::cpu::current_thread().processors;
        let asked = group_mask(1);
        let mut previous = GROUP_AFFINITY::default();
        let answer =
            unsafe { set_thread_group_affinity(thread, &raw const asked, &raw mut previous) };
        assert_eq!(answer, 1);
        assert_eq!(previous.Mask as u64, whole);
        let answer =
            unsafe { set_thread_group_affinity(thread, &raw const asked, std::ptr::null_mut()) };
        assert_eq!(answer, 1);
        assert_eq!(unsafe { set_thread_affinity_mask(thread, 2) } as u64, whole);
        assert_eq!(ravana_sys::cpu::current_thread().processors, whole);
    })
    .join()
    .unwrap();
}

/// The child of [`masks_pass_with_the_switch_off`], run only with
/// `RAVANA_TITLE_AFFINITIES=0`: the game's masks reach Windows as it asks.
#[test]
fn masks_passed_child() {
    if std::env::var("RAVANA_TITLE_AFFINITIES").as_deref() != Ok("0") {
        return;
    }
    let thread = unsafe { GetCurrentThread() };
    let asked = group_mask(1);
    let mut previous = GROUP_AFFINITY::default();
    let answer = unsafe { set_thread_group_affinity(thread, &raw const asked, &raw mut previous) };
    assert_eq!(answer, 1);
    assert_ne!(previous.Mask, 0);
    assert_eq!(ravana_sys::cpu::current_thread().processors, 1);
    assert_eq!(unsafe { set_thread_affinity_mask(thread, 3) }, 1);
    assert_eq!(ravana_sys::cpu::current_thread().processors, 3);
}

/// With `RAVANA_TITLE_AFFINITIES=0` the game's masks reach Windows as
/// before.
#[test]
fn masks_pass_with_the_switch_off() {
    assert!(passes_alone(
        "kernel::tests::masks_passed_child",
        &[("RAVANA_TITLE_AFFINITIES", "0")]
    ));
}

/// Whether the process has wake boosts.
fn process_boosts() -> bool {
    let mut disabled = BOOL::default();
    let process = unsafe { GetCurrentProcess() };
    unsafe { GetProcessPriorityBoost(process, &raw mut disabled) }.unwrap();
    !disabled.as_bool()
}

/// The calling thread's wake boosts.
fn own_boosts() -> Option<bool> {
    ravana_sys::cpu::thread_boosts(unsafe { GetCurrentThread() })
}

/// The game's turning off of wake boosts reaches its own live threads and
/// those it starts after, and turning them on gives them back; the process
/// and a thread of Ravana's keep theirs. The compatibility layer keeps no
/// wake boosts to turn off, so there it is not asked.
#[test]
fn the_games_boosts_stay_its_own() {
    if ravana_sys::layer::layered() {
        return;
    }
    let (to_game, game_waits) = std::sync::mpsc::channel::<()>();
    let (told, heard) = std::sync::mpsc::channel::<Option<bool>>();
    let game = std::thread::spawn(move || {
        super::placing::started();
        told.send(None).unwrap();
        game_waits.recv().unwrap();
        told.send(own_boosts()).unwrap();
        game_waits.recv().unwrap();
        told.send(own_boosts()).unwrap();
        super::placing::ended();
    });
    assert_eq!(heard.recv().unwrap(), None);
    let process = unsafe { GetCurrentProcess() };
    assert_eq!(unsafe { set_process_priority_boost(process, 1) }, 1);
    to_game.send(()).unwrap();
    assert_eq!(heard.recv().unwrap(), Some(false));
    assert!(process_boosts());
    assert_eq!(std::thread::spawn(own_boosts).join().unwrap(), Some(true));
    let later = std::thread::spawn(|| {
        super::placing::started();
        let boosts = own_boosts();
        super::placing::ended();
        boosts
    });
    assert_eq!(later.join().unwrap(), Some(false));
    assert_eq!(unsafe { set_process_priority_boost(process, 0) }, 1);
    to_game.send(()).unwrap();
    assert_eq!(heard.recv().unwrap(), Some(true));
    game.join().unwrap();
}

/// The child of [`boosts_pass_with_the_switch_off`], run only with
/// `RAVANA_KEEP_BOOSTS=0`: the game's call turns the process's boosts off;
/// not under the compatibility layer, which keeps none.
#[test]
fn boosts_passed_child() {
    if std::env::var("RAVANA_KEEP_BOOSTS").as_deref() != Ok("0") || ravana_sys::layer::layered() {
        return;
    }
    let process = unsafe { GetCurrentProcess() };
    assert_eq!(unsafe { set_process_priority_boost(process, 1) }, 1);
    assert!(!process_boosts());
}

/// With `RAVANA_KEEP_BOOSTS=0` the game turns the whole process's wake
/// boosts off, as before.
#[test]
fn boosts_pass_with_the_switch_off() {
    assert!(passes_alone(
        "kernel::tests::boosts_passed_child",
        &[("RAVANA_KEEP_BOOSTS", "0")]
    ));
}

/// The child of [`title_threads_are_placed_by_the_plan`], run only with
/// `RAVANA_TEST_TITLE_CORES` set: after the plan, a thread of the game's
/// keeps to the plan's sets for the game's threads, ten or more on a
/// hybrid processor with twelve fast logical processors, or none with it
/// `0`, and a priority below normal lets it go; not under the
/// compatibility layer, which leaves the processors to Linux.
#[test]
fn title_cores_child() {
    if ravana_sys::layer::layered() {
        return;
    }
    let Ok(placed) = std::env::var("RAVANA_TEST_TITLE_CORES") else {
        return;
    };
    ravana_watch::plan_placement();
    super::placing::ready();
    let mut sets = if placed == "1" {
        ravana_watch::title_sets().to_vec()
    } else {
        Vec::new()
    };
    sets.sort_unstable();
    let hybrid = ravana_sys::cpu::core_layout().unwrap().is_hybrid();
    if placed == "1" && hybrid && ravana_sys::cpu::fast_sets().unwrap().len() >= 12 {
        assert!(sets.len() >= 10, "{sets:?}");
    }
    std::thread::spawn(move || {
        let thread = unsafe { GetCurrentThread() };
        super::placing::started();
        let mut kept = ravana_sys::cpu::current_thread_sets().unwrap();
        kept.sort_unstable();
        assert_eq!(kept, sets);
        assert_eq!(unsafe { set_thread_priority(thread, -15) }, 1);
        assert_eq!(
            ravana_sys::cpu::current_thread_sets().unwrap(),
            [] as [u32; 0]
        );
        super::placing::ended();
    })
    .join()
    .unwrap();
}

/// After the plan the game's threads are placed by their priority, and
/// with `RAVANA_TITLE_CORES=0` left where Windows puts them, as before;
/// each in a process of its own, as the plan is the whole process's.
#[test]
fn title_threads_are_placed_by_the_plan() {
    assert!(passes_alone(
        "kernel::tests::title_cores_child",
        &[("RAVANA_TEST_TITLE_CORES", "1")]
    ));
    assert!(passes_alone(
        "kernel::tests::title_cores_child",
        &[
            ("RAVANA_TEST_TITLE_CORES", "0"),
            ("RAVANA_TITLE_CORES", "0")
        ]
    ));
}

/// Cases 8.3.2 and 8.3.6: a title image's path is its original file,
/// copied by the path rule.
#[test]
fn title_image_paths() {
    let base = 0x7FF7_2000_0000;
    record::set_image(base, Path::new(r"C:\title\game.exe"));
    let mut buffer = [0_u16; 32];
    let length = unsafe { get_module_file_name_w(base, buffer.as_mut_ptr(), 32) };
    assert_eq!(length, 17);
    assert_eq!(
        String::from_utf16_lossy(&buffer[..18]),
        "C:\\title\\game.exe\0"
    );
    let mut bytes = [0xFF_u8; 4];
    assert_eq!(
        unsafe { get_module_file_name_a(base, bytes.as_mut_ptr(), 4) },
        4
    );
    assert_eq!(&bytes, b"C:\\\0");
    assert_eq!(
        unsafe { get_module_file_name_w(base, std::ptr::null_mut(), 0) },
        0
    );
    assert_eq!(last_error(), 122);
    assert_eq!(
        unsafe { get_module_file_name_a(base, std::ptr::null_mut(), 0) },
        0
    );
    assert_eq!(last_error(), 122);
    record::remove_image(base);
}

/// Case 8.3.3: the title's arguments follow the program name, then a null
/// pointer; the count's address is the same every call.
#[test]
fn argument_list() {
    record::set_arguments(vec![String::from("-skipToIIS"), String::from("-x=1")]);
    let count = argc_address();
    assert_eq!(count, argc_address());
    assert_eq!(unsafe { count.read() }, 3);
    let array = unsafe { argv_address().read() };
    let texts: Vec<String> = (0..3)
        .map(|index| {
            let pointer = unsafe { array.wrapping_add(index).read() };
            unsafe { std::ffi::CStr::from_ptr(pointer) }
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(&texts[1..], ["-skipToIIS", "-x=1"]);
    assert!(texts[0].to_ascii_lowercase().ends_with(".exe"));
    assert!(unsafe { array.wrapping_add(3).read() }.is_null());
}

/// Case 8.3.4: Ravana's functions come from Ravana, by name and by
/// ordinal, and Windows' from Windows; libraries off the list are refused
/// with error 126; listed ones load.
#[test]
fn refuses_libraries_off_the_list() {
    let kernel = unsafe { load_library_w(wide("kernel32").as_ptr()) };
    assert_ne!(kernel, 0);
    let tick = unsafe { get_proc_address(kernel, narrow("GetTickCount").as_ptr().cast()) };
    assert_eq!(
        Some(tick),
        ravana_sys::library::procedure(kernel, "GetTickCount")
    );
    let create = unsafe { get_proc_address(kernel, narrow("CreateFileW").as_ptr().cast()) };
    assert_eq!(Some(create), imports::ravana("kernel32.dll", "CreateFileW"));
    let sockets = unsafe { load_library_w(wide("ws2_32.dll").as_ptr()) };
    assert_ne!(sockets, 0);
    let fourth = std::ptr::without_provenance::<std::ffi::c_char>(4);
    let connect = unsafe { get_proc_address(sockets, fourth) };
    assert_eq!(Some(connect), imports::ravana("ws2_32.dll", "connect"));
    assert_ne!(
        Some(connect),
        ravana_sys::library::procedure(sockets, "connect")
    );
    assert_eq!(unsafe { load_library_w(wide("wininet.dll").as_ptr()) }, 0);
    let urlmon = narrow(r"C:\Windows\System32\urlmon");
    assert_eq!(unsafe { load_library_a(urlmon.as_ptr().cast()) }, 0);
    assert_eq!(
        unsafe { get_module_handle_w(wide("WININET.DLL").as_ptr()) },
        0
    );
    assert_eq!(last_error(), 126);
}

/// Cases 8.3.5 and 8.3.7: title images by name and path, late loads that
/// map, fail and decline, data-file loads that never map, and pseudo
/// modules with their exports.
#[test]
fn title_images_late_loads_and_pseudo_modules() {
    record::set_image(MAPPED, Path::new(r"C:\title\Mapped.dll"));
    record::set_late_loader(late_loader);
    assert_eq!(
        unsafe { get_module_handle_w(wide("MAPPED").as_ptr()) },
        MAPPED
    );
    let sub = narrow(r"sub\mapped.dll");
    assert_eq!(unsafe { get_module_handle_a(sub.as_ptr().cast()) }, MAPPED);
    assert_eq!(
        unsafe { load_library_w(wide("mapped.dll").as_ptr()) },
        MAPPED
    );
    assert_eq!(unsafe { free_library(MAPPED) }, 1);
    assert_eq!(unsafe { get_module_handle_w(wide("late.dll").as_ptr()) }, 0);
    assert_eq!(
        unsafe { load_library_a(narrow("late").as_ptr().cast()) },
        LATE
    );
    assert_eq!(
        unsafe { load_library_a(narrow("broken.dll").as_ptr().cast()) },
        0
    );
    let data = unsafe { load_library_ex_w(wide("late.dll").as_ptr(), HANDLE::default(), 0x2) };
    assert_ne!(data, LATE);
    let pseudo = unsafe { load_library_a(narrow("xgameruntime.dll").as_ptr().cast()) };
    assert_ne!(pseudo, 0);
    assert_eq!(
        unsafe { get_module_handle_w(wide("XGameRuntime.dll").as_ptr()) },
        pseudo
    );
    assert_eq!(
        unsafe { get_proc_address(pseudo, std::ptr::without_provenance(4)) },
        0
    );
    let unknown = narrow("NoSuchExportAnywhere");
    assert_eq!(
        unsafe { get_proc_address(pseudo, unknown.as_ptr().cast()) },
        0
    );
    assert_eq!(unsafe { free_library(pseudo) }, 1);
    record::remove_image(MAPPED);
}
