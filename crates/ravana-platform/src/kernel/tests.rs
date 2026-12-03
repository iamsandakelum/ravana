use std::path::Path;

use windows::Win32::Foundation::{GetLastError, HANDLE};
use windows::Win32::System::Threading::GetCurrentThread;

use super::modules::{
    free_library, get_module_file_name_a, get_module_file_name_w, get_module_handle_a,
    get_module_handle_w, get_proc_address, load_library_a, load_library_ex_w, load_library_w,
};
use super::threads::{argc_address, argv_address, lifted, set_thread_priority};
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
