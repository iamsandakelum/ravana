use std::ffi::c_void;
use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, HANDLE};

use super::calls::{
    copy_file_2, create_directory_w, create_file_2, create_file_a, create_file_w,
    create_hard_link_w, create_symbolic_link_w, delete_file_a, delete_file_w,
    get_disk_free_space_w, get_file_attributes_a, get_file_attributes_w, get_temp_path_w,
    move_file_ex_w, remove_directory_w, set_file_attributes_w, volume_root, writes,
};
use super::crt::{
    fiopen_narrow, fiopen_wide, fopen, fopen_s, fsopen, mode_writes, open, remove, wchmod, wfopen,
    wfopen_s, wfsopen, wopen, wremove, wrename, wrmdir, wutime64,
};
use super::drives::{self, Access, HostPath};
use super::reads::{fread, no_access_reads, read_file};
use crate::ffi;
use crate::testing::{narrow, serial, text, wide};

/// `GENERIC_READ`.
const READ: u32 = 0x8000_0000;

/// `GENERIC_WRITE`.
const WRITE: u32 = 0x4000_0000;

/// `DELETE`.
const DELETE: u32 = 0x1_0000;

/// `CREATE_NEW`.
const CREATE_NEW: u32 = 1;

/// `CREATE_ALWAYS`.
const CREATE_ALWAYS: u32 = 2;

/// `OPEN_EXISTING`.
const OPEN_EXISTING: u32 = 3;

/// `OPEN_ALWAYS`.
const OPEN_ALWAYS: u32 = 4;

/// `FILE_FLAG_DELETE_ON_CLOSE`.
const DELETE_ON_CLOSE: u32 = 0x0400_0000;

/// `FILE_SHARE_READ`.
const SHARE_READ: u32 = 1;

/// `ERROR_ACCESS_DENIED`.
const ACCESS_DENIED: u32 = 5;

/// `EACCES`.
const EACCES: i32 = 13;

/// `ios_base::out`.
const OUT: i32 = 0x2;

/// `ios_base::app`.
const APPEND: i32 = 0x8;

/// `_SH_DENYNO`.
const DENY_NONE: i32 = 0x40;

/// UTF-16 of `text` without a NUL.
fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// The host form of the title path `path`, as text.
fn translated(path: &str) -> Option<String> {
    drives::translate(&units(path)).map(|host| text(&host))
}

/// `folder`'s root form, as text.
fn root(folder: &Path) -> String {
    text(&drives::root_form(folder))
}

/// The C runtime's function `name`.
fn ucrt(name: &str) -> usize {
    crate::host::procedure("ucrtbase.dll", name).unwrap()
}

/// Closes a C runtime stream.
fn close_stream(stream: *mut c_void) {
    assert!(!stream.is_null());
    let close = unsafe {
        std::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void) -> i32>(ucrt("fclose"))
    };
    assert_eq!(unsafe { close(stream) }, 0);
}

/// Closes a C runtime descriptor.
fn close_descriptor(descriptor: i32) {
    assert!(descriptor >= 0);
    let close =
        unsafe { std::mem::transmute::<usize, unsafe extern "C" fn(i32) -> i32>(ucrt("_close")) };
    assert_eq!(unsafe { close(descriptor) }, 0);
}

/// The C runtime's `errno`.
fn errno() -> i32 {
    let get =
        unsafe { std::mem::transmute::<usize, unsafe extern "C" fn() -> *mut i32>(ucrt("_errno")) };
    let slot = unsafe { get() };
    unsafe { slot.read() }
}

/// Moves a stream back to its start.
fn rewind(stream: *mut c_void) {
    let seek = unsafe {
        std::mem::transmute::<usize, unsafe extern "C" fn(*mut c_void, i32, i32) -> i32>(ucrt(
            "fseek",
        ))
    };
    assert_eq!(unsafe { seek(stream, 0, 0) }, 0);
}

/// Closes a handle that must be open.
fn close(handle: HANDLE) {
    assert!(!handle.is_invalid());
    unsafe { CloseHandle(handle) }.unwrap();
}

/// The names in `folder`, sorted.
fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// `CreateFileW` through the override.
fn create_wide(path: &str, access: u32, disposition: u32, flags: u32) -> HANDLE {
    let name = wide(path);
    unsafe {
        create_file_w(
            name.as_ptr(),
            access,
            SHARE_READ,
            std::ptr::null(),
            disposition,
            flags,
            HANDLE::default(),
        )
    }
}

/// `CreateFileA` through the override.
fn create_narrow(path: &str, access: u32, disposition: u32) -> HANDLE {
    let name = narrow(path);
    unsafe {
        create_file_a(
            name.as_ptr().cast(),
            access,
            SHARE_READ,
            std::ptr::null(),
            disposition,
            0,
            HANDLE::default(),
        )
    }
}

/// `fopen` through the override.
fn open_narrow(path: &str, mode: &str) -> *mut c_void {
    let (name, mode) = (narrow(path), narrow(mode));
    unsafe { fopen(name.as_ptr().cast(), mode.as_ptr().cast()) }
}

/// `_wfopen` through the override.
fn open_wide(path: &str, mode: &str) -> *mut c_void {
    let (name, mode) = (wide(path), wide(mode));
    unsafe { wfopen(name.as_ptr(), mode.as_ptr()) }
}

/// Main's write test: reads are allowed, and anything that can change a
/// file is a write; likewise for the C runtime's modes. The game's file
/// imports bind to the overrides through every DLL that exports them.
#[test]
fn writes_and_modes() {
    for (dll, name) in [
        ("api-ms-win-core-file-l1-1-0.dll", "CreateFileW"),
        ("kernel32.dll", "ReadFile"),
        (
            "api-ms-win-core-processenvironment-l1-1-0.dll",
            "SetCurrentDirectoryA",
        ),
        ("api-ms-win-crt-stdio-l1-1-0.dll", "fopen"),
        ("api-ms-win-crt-filesystem-l1-1-0.dll", "_wchmod"),
        ("api-ms-win-crt-time-l1-1-0.dll", "_wutime64"),
        ("msvcp140.dll", "?_Fiopen@std@@YAPEAU_iobuf@@PEBDHH@Z"),
    ] {
        assert!(crate::imports::ravana(dll, name).is_some(), "{dll} {name}");
    }
    assert!(crate::imports::ravana("ucrtbase.dll", "printf").is_none());
    assert!(!writes(READ, OPEN_EXISTING, 0x80));
    assert!(!writes(READ, OPEN_ALWAYS, 0));
    assert!(writes(WRITE, OPEN_EXISTING, 0));
    assert!(writes(READ, CREATE_ALWAYS, 0));
    assert!(writes(READ, OPEN_EXISTING, DELETE_ON_CLOSE));
    assert!(writes(DELETE, OPEN_EXISTING, 0));
    assert!(!mode_writes(&units("rb")));
    assert!(mode_writes(&units("wb")));
    assert!(mode_writes(&units("a")));
    assert!(mode_writes(&units("r+b")));
}

/// Case 8.8.1: `ReadFile` of 10 bytes through the override fills the
/// buffer and reports 10; a read into a page Windows cannot write fails
/// with `ERROR_NOACCESS`, which is counted and left as the last error.
#[test]
fn read_file_fills_the_buffer() {
    let _serial = serial();
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("ten.bin");
    std::fs::write(&file, b"0123456789").unwrap();
    let handle = create_wide(&file.to_string_lossy(), READ, OPEN_EXISTING, 0);
    let mut buffer = [0_u8; 16];
    let mut read = 0_u32;
    let done = unsafe {
        read_file(
            handle,
            buffer.as_mut_ptr().cast(),
            10,
            &raw mut read,
            std::ptr::null_mut(),
        )
    };
    assert_eq!((done, read), (1, 10));
    assert_eq!(&buffer[..10], b"0123456789");
    close(handle);
    let page = ravana_sys::vm::allocate(
        None,
        4096,
        0x3000,
        0x02,
        ravana_sys::vm::Placement::ANYWHERE,
    )
    .unwrap();
    let handle = create_wide(&file.to_string_lossy(), READ, OPEN_EXISTING, 0);
    let before = no_access_reads();
    let done = unsafe {
        read_file(
            handle,
            std::ptr::with_exposed_provenance_mut(page),
            10,
            &raw mut read,
            std::ptr::null_mut(),
        )
    };
    assert_eq!((done, ffi::last_error()), (0, 998));
    assert_eq!(no_access_reads(), before + 1);
    close(handle);
    unsafe { ravana_sys::vm::free(page, 0, 0x8000) }.unwrap();
}

/// Case 8.8.2: `fread` with an item size of 3 returns the whole items,
/// copies the partial last item's bytes too and nothing past the file's
/// end; then 1,000 bytes and 2^20 + 5 bytes come back in order.
#[test]
fn fread_reads_items_and_the_tail() {
    let _serial = serial();
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("items.bin");
    let size = 5 * (1 << 19) + 1;
    let data: Vec<u8> = (0..size)
        .map(|at| u8::try_from(at % 251).unwrap())
        .collect();
    std::fs::write(&file, &data).unwrap();
    let stream = open_wide(&file.to_string_lossy(), "rb");
    let mut buffer = vec![0xEE_u8; size + 4096];
    let items = unsafe { fread(buffer.as_mut_ptr().cast(), 3, buffer.len() / 3, stream) };
    assert_eq!(items, size / 3);
    assert_eq!(&buffer[..size], &data[..]);
    assert!(buffer[size..].iter().all(|&byte| byte == 0xEE));
    rewind(stream);
    let mut first = vec![0_u8; 1000];
    let mut second = vec![0_u8; (1 << 20) + 5];
    assert_eq!(
        unsafe { fread(first.as_mut_ptr().cast(), 1, first.len(), stream) },
        1000
    );
    assert_eq!(
        unsafe { fread(second.as_mut_ptr().cast(), 1, second.len(), stream) },
        second.len()
    );
    assert_eq!(&first[..], &data[..1000]);
    assert_eq!(&second[..], &data[1000..1000 + second.len()]);
    close_stream(stream);
}

/// Case 8.8.3: a folder mounted again keeps its letter; title paths on
/// the drive are rewritten in every spelling, others are not; fixed
/// letters replace one another and free-letter mounts never take them;
/// long paths take the long form, cleaned up, a share's too.
#[test]
fn drives_rewrite_title_paths() {
    let _serial = serial();
    let folder = tempfile::tempdir().unwrap();
    let package = tempfile::tempdir().unwrap();
    let letter = drives::mount(folder.path(), Access::Writable).unwrap();
    assert_eq!(drives::mount(folder.path(), Access::Writable), Some(letter));
    let base = root(folder.path());
    let lower = letter.to_ascii_lowercase();
    assert_eq!(
        translated(&format!("{letter}:/a/b.txt")),
        Some(format!("{base}/a/b.txt"))
    );
    assert_eq!(
        translated(&format!("{lower}:\\a")),
        Some(format!("{base}\\a"))
    );
    assert_eq!(translated(&format!("{letter}:")), Some(format!("{base}\\")));
    assert_eq!(
        translated(&format!("\\\\?\\{letter}:/a/b")),
        Some(format!("\\\\?\\{base}\\a\\b"))
    );
    assert_eq!(translated("C:\\Windows"), None);
    assert_eq!(translated("relative/path"), None);
    assert_eq!(translated(""), None);
    drives::mount_at('g', folder.path(), Access::ReadOnly);
    drives::mount_at('G', package.path(), Access::ReadOnly);
    let packaged = root(package.path());
    assert_eq!(
        translated("G:\\appdata0.rpf"),
        Some(format!("{packaged}\\appdata0.rpf"))
    );
    let other = tempfile::tempdir().unwrap();
    assert_ne!(drives::mount(other.path(), Access::Writable), Some('G'));
    let long = "d".repeat(250);
    assert_eq!(
        translated(&format!("G:/a/./b/../{long}//f")),
        Some(format!("\\\\?\\{packaged}\\a\\{long}\\f"))
    );
    assert_eq!(
        text(&drives::long_form(
            &units("\\\\server\\share\\"),
            &units("/x/../../y")
        )),
        "\\\\?\\UNC\\server\\share\\y"
    );
}

/// Case 8.8.4: a drive over the empty root is over the current directory.
#[test]
fn the_empty_root_is_the_current_directory() {
    let _serial = serial();
    let letter = drives::mount(Path::new(""), Access::Writable).unwrap();
    let expected = std::env::current_dir().unwrap().join("a.rpf");
    assert_eq!(
        translated(&format!("{letter}:\\a.rpf")),
        Some(expected.to_string_lossy().into_owned())
    );
}

/// Case 8.8.5: on a drive over a temporary folder, folders and files with
/// paths past Windows' plain limit are made, opened, deleted and removed
/// on the host.
#[test]
fn long_paths_work_on_the_host() {
    let _serial = serial();
    let folder = tempfile::tempdir().unwrap();
    let letter = drives::mount(folder.path(), Access::Writable).unwrap();
    let (a, b) = ("a".repeat(200), "b".repeat(100));
    let outer = wide(&format!("{letter}:/{a}"));
    let inner = wide(&format!("{letter}:/{a}/{b}"));
    assert_eq!(
        unsafe { create_directory_w(outer.as_ptr(), std::ptr::null()) },
        1
    );
    assert_eq!(
        unsafe { create_directory_w(inner.as_ptr(), std::ptr::null()) },
        1
    );
    let file = format!("{letter}:/{a}/{b}/../{b}/f.txt");
    close_stream(open_wide(&file, "w"));
    let on_host = folder.path().join(&a).join(&b).join("f.txt");
    assert!(on_host.exists());
    assert_eq!(unsafe { delete_file_w(wide(&file).as_ptr()) }, 1);
    assert!(!on_host.exists());
    assert_eq!(unsafe { remove_directory_w(inner.as_ptr()) }, 1);
    assert_eq!(unsafe { remove_directory_w(outer.as_ptr()) }, 1);
    assert_eq!(names(folder.path()), Vec::<String>::new());
}

/// Case 8.8.6: the wide, narrow and C++ openers, `remove`, `CreateFile2`,
/// attributes and descriptors on a drive, and `fopen` of a plain host
/// path, all land in the host folder.
#[test]
fn calls_land_in_the_host_folder() {
    let _serial = serial();
    let folder = tempfile::tempdir().unwrap();
    let letter = drives::mount(folder.path(), Access::Writable).unwrap();
    let on = |name: &str| folder.path().join(name);
    close(create_wide(
        &format!("{letter}:\\created.bin"),
        WRITE,
        CREATE_ALWAYS,
        0,
    ));
    assert!(on("created.bin").exists());
    close_stream(open_narrow(&format!("{letter}:/opened.txt"), "wb"));
    assert!(on("opened.txt").exists());
    let stream_name = narrow(&format!("{letter}:/stream.txt"));
    close_stream(unsafe { fiopen_narrow(stream_name.as_ptr().cast(), OUT, DENY_NONE) });
    assert!(on("stream.txt").exists());
    assert_eq!(unsafe { remove(stream_name.as_ptr().cast()) }, 0);
    assert!(!on("stream.txt").exists());
    let wide_name = wide(&format!("{letter}:/wide.txt"));
    close_stream(unsafe { fiopen_wide(wide_name.as_ptr(), OUT, DENY_NONE) });
    assert!(on("wide.txt").exists());
    let created = wide(&format!("{letter}:\\created.bin"));
    close(unsafe {
        create_file_2(
            created.as_ptr(),
            READ,
            SHARE_READ,
            OPEN_EXISTING,
            std::ptr::null(),
        )
    });
    assert_ne!(unsafe { get_file_attributes_w(created.as_ptr()) }, u32::MAX);
    let low = narrow(&format!("{letter}:/low.bin"));
    close_descriptor(unsafe { open(low.as_ptr().cast(), 0x1 | 0x100, 0x80) });
    assert!(on("low.bin").exists());
    close_stream(open_narrow(&on("plain.txt").to_string_lossy(), "wb"));
    assert!(on("plain.txt").exists());
}

/// Case 8.8.7: an inner drive over a path on an outer drive is rewritten
/// once, never twice, so Windows finds no such drive; narrow calls agree
/// with wide ones, and the folder still holds only what it held.
#[test]
fn narrow_paths_are_rewritten_once() {
    let _serial = serial();
    let folder = tempfile::tempdir().unwrap();
    let outer = drives::mount(folder.path(), Access::Writable).unwrap();
    std::fs::create_dir(folder.path().join("inner")).unwrap();
    std::fs::write(folder.path().join("inner").join("present.txt"), b"here").unwrap();
    let inner = drives::mount(Path::new(&format!("{outer}:\\inner")), Access::Writable).unwrap();
    let present = format!("{inner}:/present.txt");
    assert_eq!(
        unsafe { get_file_attributes_w(wide(&present).as_ptr()) },
        u32::MAX
    );
    assert_eq!(
        unsafe { get_file_attributes_a(narrow(&present).as_ptr().cast()) },
        u32::MAX
    );
    assert!(create_narrow(&format!("{inner}:/made.bin"), WRITE, CREATE_ALWAYS).is_invalid());
    assert!(open_narrow(&format!("{inner}:/opened.txt"), "wb").is_null());
    let mut out = std::ptr::without_provenance_mut(1);
    let (name, mode) = (narrow(&format!("{inner}:/safe.txt")), narrow("wb"));
    assert_ne!(
        unsafe { fopen_s(&raw mut out, name.as_ptr().cast(), mode.as_ptr().cast()) },
        0
    );
    assert!(out.is_null());
    let stream = narrow(&format!("{inner}:/stream.txt"));
    assert!(unsafe { fiopen_narrow(stream.as_ptr().cast(), OUT, DENY_NONE) }.is_null());
    assert_eq!(names(&folder.path().join("inner")), ["present.txt"]);
}

/// Main's drive test, in the drive table: the package and scratch drives
/// map in every spelling; the game may write only under the scratch
/// drive, never in the game folder, another drive or a folder whose name
/// merely starts like the scratch folder's.
#[test]
fn only_writable_drives_take_writes() {
    let _serial = serial();
    drives::mount_at('G', Path::new("E:\\Games\\Title"), Access::ReadOnly);
    drives::mount_at('T', Path::new("C:\\Temp\\Ravana"), Access::Writable);
    assert_eq!(
        translated("G:\\x64\\data.rpf"),
        Some(String::from("E:\\Games\\Title\\x64\\data.rpf"))
    );
    assert_eq!(
        translated("g:/a/b"),
        Some(String::from("E:\\Games\\Title/a/b"))
    );
    assert_eq!(
        translated("\\\\?\\T:\\log.txt"),
        Some(String::from("\\\\?\\C:\\Temp\\Ravana\\log.txt"))
    );
    let protected = |path: &str| HostPath::new(&units(path)).protected();
    assert!(protected("G:\\save.dat"));
    assert!(protected("e:\\games\\title\\x.bin"));
    assert!(!protected("T:\\x.bin"));
    assert!(!protected("c:\\temp\\ravana\\x.bin"));
    assert!(!protected("\\\\?\\c:\\temp\\ravana\\x.bin"));
    assert!(protected("T:\\..\\x.bin"));
    assert!(protected("E:\\Games\\Title2\\x.bin"));
    assert!(protected("D:\\decorations\\presets\\x.bin"));
    assert!(protected("C:\\Temp\\Ravana2\\x.bin"));
}

/// The volume root of a rewritten lettered path, for `GetDiskFreeSpaceW`;
/// the call itself answers for a drive's root; `GetTempPathW` names the
/// scratch drive.
#[test]
fn volume_roots_and_the_scratch_drive() {
    let _serial = serial();
    let host = |path: &str, rewritten: bool| HostPath {
        wide: wide(path),
        rewritten,
    };
    assert_eq!(
        volume_root(&host("C:\\x\\y", true)),
        Some([0x43, 0x3A, 0x5C, 0])
    );
    assert_eq!(volume_root(&host("C:\\x\\y", false)), None);
    assert_eq!(volume_root(&host("\\\\?\\C:\\x", true)), None);
    let folder = tempfile::tempdir().unwrap();
    let letter = drives::mount(folder.path(), Access::Writable).unwrap();
    let name = wide(&format!("{letter}:\\sub\\"));
    let (mut sectors, mut bytes, mut free, mut clusters) = (0, 0, 0, 0);
    let done = unsafe {
        get_disk_free_space_w(
            name.as_ptr(),
            &raw mut sectors,
            &raw mut bytes,
            &raw mut free,
            &raw mut clusters,
        )
    };
    assert_eq!(done, 1);
    assert!(bytes > 0 && clusters > 0);
    let mut path = [0_u16; 8];
    assert_eq!(unsafe { get_temp_path_w(8, path.as_mut_ptr()) }, 3);
    assert_eq!(text(&path), "T:\\");
}

/// Every call that could change `path`, a protected file, is refused: the
/// Windows ones with `ERROR_ACCESS_DENIED`, the C runtime ones with
/// `EACCES`.
fn refused_everywhere(path: &str) {
    let denied = |what: &str| assert_eq!(ffi::last_error(), ACCESS_DENIED, "{what} {path}");
    let refused = |what: &str| assert_eq!(errno(), EACCES, "{what} {path}");
    for (access, disposition, flags) in [
        (WRITE, OPEN_EXISTING, 0),
        (READ, CREATE_ALWAYS, 0),
        (READ, CREATE_NEW, 0),
        (DELETE, OPEN_EXISTING, 0),
        (READ, OPEN_EXISTING, DELETE_ON_CLOSE),
    ] {
        assert!(create_wide(path, access, disposition, flags).is_invalid());
        denied("CreateFileW");
    }
    assert!(create_narrow(path, WRITE, OPEN_ALWAYS).is_invalid());
    denied("CreateFileA");
    let (name, bytes) = (wide(path), narrow(path));
    let created =
        unsafe { create_file_2(name.as_ptr(), WRITE, 0, OPEN_EXISTING, std::ptr::null()) };
    assert!(created.is_invalid());
    denied("CreateFile2");
    assert_eq!(unsafe { delete_file_w(name.as_ptr()) }, 0);
    denied("DeleteFileW");
    assert_eq!(unsafe { delete_file_a(bytes.as_ptr().cast()) }, 0);
    denied("DeleteFileA");
    assert_eq!(unsafe { set_file_attributes_w(name.as_ptr(), 1) }, 0);
    denied("SetFileAttributesW");
    assert_eq!(
        unsafe { move_file_ex_w(name.as_ptr(), std::ptr::null(), 4) },
        0
    );
    denied("MoveFileExW");
    for mode in ["wb", "a", "r+"] {
        assert!(open_narrow(path, mode).is_null());
        refused("fopen");
        assert!(open_wide(path, mode).is_null());
        refused("_wfopen");
    }
    let (write, append) = (narrow("w"), wide("a"));
    let mut out = std::ptr::null_mut();
    assert_eq!(
        unsafe { fopen_s(&raw mut out, bytes.as_ptr().cast(), write.as_ptr().cast()) },
        EACCES
    );
    assert_eq!(
        unsafe { wfopen_s(&raw mut out, name.as_ptr(), append.as_ptr()) },
        EACCES
    );
    assert!(out.is_null());
    assert!(unsafe { fsopen(bytes.as_ptr().cast(), write.as_ptr().cast(), DENY_NONE) }.is_null());
    refused("_fsopen");
    assert!(unsafe { wfsopen(name.as_ptr(), append.as_ptr(), DENY_NONE) }.is_null());
    refused("_wfsopen");
    assert_eq!(unsafe { open(bytes.as_ptr().cast(), 0x1, 0) }, -1);
    refused("_open");
    assert_eq!(unsafe { wopen(name.as_ptr(), 0x2, 0) }, -1);
    refused("_wopen");
    assert_eq!(unsafe { remove(bytes.as_ptr().cast()) }, -1);
    refused("remove");
    assert_eq!(unsafe { wremove(name.as_ptr()) }, -1);
    refused("_wremove");
    let renamed = wide("T:\\renamed.bin");
    assert_eq!(unsafe { wrename(name.as_ptr(), renamed.as_ptr()) }, -1);
    refused("_wrename");
    assert_eq!(unsafe { wchmod(name.as_ptr(), 0x100) }, -1);
    refused("_wchmod");
    assert_eq!(unsafe { wutime64(name.as_ptr(), std::ptr::null_mut()) }, -1);
    refused("_wutime64");
    assert!(unsafe { fiopen_narrow(bytes.as_ptr().cast(), OUT, DENY_NONE) }.is_null());
    refused("narrow _Fiopen");
    assert!(unsafe { fiopen_wide(name.as_ptr(), APPEND, DENY_NONE) }.is_null());
    refused("wide _Fiopen");
}

/// No call can write into the game folder, however its files are named:
/// through the package drive, its host path plain or verbatim, or a way
/// round from the scratch drive; nor can folders, moves, copies and links
/// change it. Reads still work, and so do writes on the scratch drive.
#[test]
fn no_call_changes_the_game_folder() {
    let _serial = serial();
    let game = tempfile::tempdir().unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let data = game.path().join("data.bin");
    std::fs::write(&data, b"game").unwrap();
    std::fs::write(scratch.path().join("mine.bin"), b"mine").unwrap();
    let modified = std::fs::metadata(&data).unwrap().modified().unwrap();
    drives::mount_at('G', game.path(), Access::ReadOnly);
    drives::mount_at('T', scratch.path(), Access::Writable);
    let host = data.to_string_lossy().into_owned();
    let game_name = game
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    for path in [
        String::from("G:\\data.bin"),
        String::from("g:/data.bin"),
        String::from("\\\\?\\G:\\data.bin"),
        host.clone(),
        format!("\\\\?\\{host}"),
        format!("T:\\..\\{game_name}\\data.bin"),
    ] {
        refused_everywhere(&path);
    }
    let denied = |what: &str| assert_eq!(ffi::last_error(), ACCESS_DENIED, "{what}");
    let sub = wide("G:\\sub");
    assert_eq!(
        unsafe { create_directory_w(sub.as_ptr(), std::ptr::null()) },
        0
    );
    denied("CreateDirectoryW");
    let package_root = wide("G:\\");
    assert_eq!(unsafe { remove_directory_w(package_root.as_ptr()) }, 0);
    denied("RemoveDirectoryW");
    assert_eq!(unsafe { wrmdir(package_root.as_ptr()) }, -1);
    assert_eq!(errno(), EACCES);
    let (data_name, mine, moved) = (
        wide("G:\\data.bin"),
        wide("T:\\mine.bin"),
        wide("T:\\moved.bin"),
    );
    assert_eq!(
        unsafe { move_file_ex_w(data_name.as_ptr(), moved.as_ptr(), 0) },
        0
    );
    denied("MoveFileExW out");
    let into = wide("G:\\mine.bin");
    assert_eq!(
        unsafe { move_file_ex_w(mine.as_ptr(), into.as_ptr(), 0) },
        0
    );
    denied("MoveFileExW in");
    let copy = wide("G:\\copy.bin");
    assert_eq!(
        unsafe { copy_file_2(mine.as_ptr(), copy.as_ptr(), std::ptr::null_mut()) },
        0x8007_0005_u32.cast_signed()
    );
    let link = wide("T:\\link.bin");
    assert_eq!(
        unsafe { create_hard_link_w(link.as_ptr(), data_name.as_ptr(), std::ptr::null()) },
        0
    );
    denied("CreateHardLinkW");
    let (symbolic, target) = (wide("T:\\into"), wide(&game.path().to_string_lossy()));
    assert_eq!(
        unsafe { create_symbolic_link_w(symbolic.as_ptr(), target.as_ptr(), 3) },
        0
    );
    denied("CreateSymbolicLinkW");
    let around = wide(&format!("..\\{game_name}"));
    assert_eq!(
        unsafe { create_symbolic_link_w(symbolic.as_ptr(), around.as_ptr(), 3) },
        0
    );
    denied("CreateSymbolicLinkW relative");
    close(create_wide("G:\\data.bin", READ, OPEN_ALWAYS, 0));
    close_stream(open_narrow("G:/data.bin", "rb"));
    let made = create_wide("T:\\new.bin", WRITE, CREATE_NEW, 0);
    close(made);
    assert_eq!(unsafe { delete_file_w(wide("T:\\new.bin").as_ptr()) }, 1);
    assert_eq!(names(game.path()), ["data.bin"]);
    assert_eq!(std::fs::read(&data).unwrap(), b"game");
    let after = std::fs::metadata(&data).unwrap();
    assert_eq!(after.modified().unwrap(), modified);
    assert!(!after.permissions().readonly());
    assert_eq!(names(scratch.path()), ["mine.bin"]);
}
