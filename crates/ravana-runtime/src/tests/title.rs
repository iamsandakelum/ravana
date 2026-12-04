//! Cases 8.2.7 to 8.2.10: a stand-in title library mapped, bound, attached
//! and told of threads; late loads; a library that is no image; and DLLs
//! that pass through never come from the current folder.

use std::ffi::{CString, c_void};
use std::path::{Path, PathBuf};

use ravana_platform::imports::{self, PassThrough, Provenance};
use ravana_platform::process::record::{self, LateLoad};
use windows::Win32::Foundation::{CloseHandle, HMODULE, WAIT_OBJECT_0};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_FLAGS, LoadLibraryExW};
use windows::Win32::System::Threading::{CreateThread, THREAD_CREATION_FLAGS, WaitForSingleObject};
use windows::core::{HSTRING, PCSTR};

use super::fixture::Title;
use crate::bind::{self, Symbol};
use crate::image::LoadedImage;
use crate::libraries::{self, Places};
use crate::notices;
use crate::stubs::{self, Policy};

/// A game folder and an images folder in a fresh temporary folder, with
/// stand-ins answering 0 for missing imports.
fn places() -> (tempfile::TempDir, Places) {
    let folder = tempfile::tempdir().unwrap();
    let game = folder.path().join("game");
    let images = folder.path().join("images");
    std::fs::create_dir(&game).unwrap();
    std::fs::create_dir(&images).unwrap();
    let places = Places {
        game,
        images,
        policy: Policy::ReturnZero,
    };
    (folder, places)
}

/// `title` written into the game folder as `name`.
fn put(places: &Places, name: &str, title: &Title) -> Vec<u8> {
    let bytes = title.bytes(name);
    std::fs::write(places.game.join(name), &bytes).unwrap();
    bytes
}

/// The prepared copy of `bytes` written into the images folder as `name`
/// and mapped; the image and its boot record.
fn map_prepared(
    places: &Places,
    name: &str,
    bytes: &[u8],
) -> (LoadedImage, ravana_loader::BootRecord) {
    let (copy, boot) = ravana_loader::prepare_library(bytes).unwrap();
    let path = places.images.join(name);
    std::fs::write(&path, copy).unwrap();
    let module = unsafe {
        LoadLibraryExW(
            &HSTRING::from(path.as_os_str()),
            None,
            LOAD_LIBRARY_FLAGS(0),
        )
    }
    .unwrap();
    record::set_image(module.0.addr(), &places.game.join(name));
    (LoadedImage::new(module.0.addr()), boot)
}

/// The address of export `name` of the module at `base`.
fn export(base: usize, name: &str) -> usize {
    let name = CString::new(name).unwrap();
    let module = HMODULE(std::ptr::with_exposed_provenance_mut(base));
    let found = unsafe { GetProcAddress(module, PCSTR(name.as_ptr().cast())) };
    found.map_or_else(
        || panic!("no export {name:?}"),
        |function| function as usize,
    )
}

/// Export `name` of the module at `base` as a function of type `F`.
///
/// # Safety
///
/// `F` must be a function pointer type the export has.
unsafe fn function<F: Copy>(base: usize, name: &str) -> F {
    let address = export(base, name);
    assert_eq!(size_of::<F>(), size_of::<usize>());
    unsafe { std::mem::transmute_copy::<usize, F>(&address) }
}

/// The four counters by reason at export `name` of the module at `base`.
fn counts(base: usize, name: &str) -> [u32; 4] {
    let at = std::ptr::with_exposed_provenance::<[u32; 4]>(export(base, name));
    unsafe { at.read_volatile() }
}

/// Both counters of the image at `base`: its entry point's and its TLS
/// callback's.
fn both(base: usize) -> ([u32; 4], [u32; 4]) {
    (counts(base, "MainCounts"), counts(base, "TlsCounts"))
}

/// The value bound into the slot of `symbol` of `dll` in `image`.
fn bound(image: LoadedImage, directory: u32, dll: &str, symbol: &str) -> usize {
    let import = bind::imports_of(image, directory)
        .into_iter()
        .find(|import| import.dll == dll && import.symbol == Symbol::Name(symbol.to_owned()))
        .unwrap();
    usize::try_from(image.u64_at(import.slot)).unwrap()
}

/// `text` as UTF-16 with a NUL.
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// The pair `dll`, `symbol`, owned.
fn import(dll: &str, symbol: &str) -> (String, String) {
    (dll.to_owned(), symbol.to_owned())
}

/// The stand-in title of case 8.2.7: imports of a console DLL, a host
/// function Ravana overrides, a host function that passes through, one
/// nothing provides, an export of its own title library `helper`, and a
/// delay-loaded one.
fn stand_in(helper: &str) -> Title {
    Title {
        imports: vec![
            import("xgameruntime.dll", "XGameRuntimeInitialize"),
            import("kernel32.dll", "GetModuleHandleW"),
            import("kernel32.dll", "GetCurrentProcessId"),
            import("kernel32.dll", "RavanaNoSuchFunction"),
            import(helper, "HelperAnswer"),
        ],
        delayed: vec![import("rpcrt4.dll", "UuidFromStringA")],
        counting: true,
        ..Title::default()
    }
}

/// Calls each import of the stand-in at `base` through its export and
/// checks it reached what it was bound to.
fn calls_reach_their_functions(base: usize) {
    let runtime = imports::module_serving("xgameruntime.dll")
        .unwrap()
        .handle();
    let get_module: unsafe extern "system" fn(*const u16) -> usize =
        unsafe { function(base, "call_GetModuleHandleW") };
    assert_eq!(
        unsafe { get_module(wide("xgameruntime.dll").as_ptr()) },
        runtime
    );
    let process_id: unsafe extern "system" fn() -> u32 =
        unsafe { function(base, "call_GetCurrentProcessId") };
    assert_eq!(unsafe { process_id() }, std::process::id());
    let from_text: unsafe extern "system" fn(*const u8, *mut u8) -> i32 =
        unsafe { function(base, "call_UuidFromStringA") };
    let mut uuid = [0_u8; 16];
    let text = c"6c1e7a2d-93f4-4b0e-8d51-27a9e3c4f608";
    assert_eq!(
        unsafe { from_text(text.as_ptr().cast(), uuid.as_mut_ptr()) },
        0
    );
    assert_eq!(uuid[..4], [0x2d, 0x7a, 0x1e, 0x6c]);
    let missing: unsafe extern "system" fn() -> u64 =
        unsafe { function(base, "call_RavanaNoSuchFunction") };
    let before = stubs::calls();
    assert_eq!(unsafe { missing() }, 0);
    assert_eq!(stubs::calls(), before + 1);
    let answer: unsafe extern "system" fn() -> u32 = unsafe { function(base, "call_HelperAnswer") };
    assert_eq!(unsafe { answer() }, 0x5EED5);
}

/// A Rust thread and a raw thread started at the stand-in's `ThreadStart`
/// both reach the stand-in at `base`: both end there, only the raw one
/// starts there.
fn threads_reach_the_title(base: usize) {
    let (main, tls) = both(base);
    std::thread::spawn(|| std::hint::black_box(3))
        .join()
        .unwrap();
    let (main_after, tls_after) = both(base);
    assert_eq!((main_after[2], tls_after[2]), (main[2], tls[2]));
    assert!(main_after[3] > main[3] && tls_after[3] > tls[3]);
    let start: unsafe extern "system" fn(*mut c_void) -> u32 =
        unsafe { function(base, "ThreadStart") };
    let thread =
        unsafe { CreateThread(None, 0, Some(start), None, THREAD_CREATION_FLAGS(0), None) }
            .unwrap();
    assert_eq!(
        unsafe { WaitForSingleObject(thread, 10_000) },
        WAIT_OBJECT_0
    );
    let _ = unsafe { CloseHandle(thread) };
    let (main_raw, tls_raw) = both(base);
    assert_eq!((main_raw[2], tls_raw[2]), (main[2] + 1, tls[2] + 1));
    assert!(main_raw[3] > main_after[3] && tls_raw[3] > tls_after[3]);
}

/// Case 8.2.7: a stand-in title library, prepared and mapped with one
/// title library of its own beside it, binds one export of that library,
/// three of Ravana's functions (a console import, a host function Ravana
/// overrides, and a delay-loaded import), host functions, and one import
/// nothing provides; each call reaches what it was bound to, the missing
/// one answering 0 and counted; attaching runs its TLS callback and entry
/// point; a Rust thread and a raw thread both reach them; turning thread
/// notices off is refused for an image with static TLS and fails for one
/// that is no title image; detaching runs its detach code.
#[test]
fn a_stand_in_title_is_bound_attached_and_told_of_threads() {
    let (_folder, places) = places();
    let helper = Title {
        answers: vec![(String::from("HelperAnswer"), 0x5EED5)],
        ..Title::default()
    };
    put(&places, "helper_8207.dll", &helper);
    let bytes = put(&places, "standin_8207.dll", &stand_in("helper_8207.dll"));
    let (image, boot) = map_prepared(&places, "standin_8207.dll", &bytes);
    let base = image.base_address();
    let helpers = libraries::load(&places, image).unwrap();
    assert_eq!(helpers.len(), 1);
    assert_eq!(helpers[0].name, "helper_8207.dll");
    let report = bind::bind(
        image,
        boot.imports,
        &libraries::mapped(),
        Policy::ReturnZero,
    )
    .unwrap();
    assert_eq!(
        (report.ravana, report.game, report.missing),
        (3, 1, 1),
        "{report:?}"
    );
    assert!(report.host >= 1, "{report:?}");
    let console = imports::ravana("xgameruntime.dll", "XGameRuntimeInitialize").unwrap();
    let slot = bound(
        image,
        boot.imports,
        "xgameruntime.dll",
        "XGameRuntimeInitialize",
    );
    assert_eq!(slot, console);
    calls_reach_their_functions(base);
    assert_eq!(notices::quiet(helpers[0].base), Ok(true));
    for helper in &helpers {
        assert!(notices::process_attach(helper));
        notices::attached(helper.clone());
    }
    let record = libraries::attachment("standin_8207.dll", image).unwrap();
    assert!(notices::process_attach(&record));
    assert_eq!(both(base).0[1], 1);
    assert_eq!(both(base).1[1], 1);
    notices::attached(record);
    threads_reach_the_title(base);
    assert_eq!(notices::quiet(base), Ok(false));
    assert!(notices::quiet(0x10).is_err());
    let detached = notices::forget(base).unwrap();
    notices::process_detach(&detached, 0);
    assert_eq!((both(base).0[0], both(base).1[0]), (1, 1));
    assert!(notices::forget(helpers[0].base).unwrap().quiet);
}

/// Case 8.2.8: a late load names the file in any case and maps it with the
/// title library it needs, both bound, and it starts; loading it again
/// finds it mapped; an absent file and a file the rule for title libraries
/// turns away map nothing; a library whose entry point refuses to start is
/// taken away again.
#[test]
fn late_loads_map_title_libraries() {
    let (_folder, places) = places();
    let dependency = Title {
        answers: vec![(String::from("DependencyAnswer"), 0xD1)],
        ..Title::default()
    };
    put(&places, "dependency_8208.dll", &dependency);
    let late = Title {
        imports: vec![(
            String::from("dependency_8208.dll"),
            String::from("DependencyAnswer"),
        )],
        answers: vec![(String::from("LateAnswer"), 0x1A7E)],
        counting: true,
        ..Title::default()
    };
    put(&places, "Later_8208.Dll", &late);
    let LateLoad::Mapped(base) = libraries::load_late_from(&places, "LATER_8208.DLL") else {
        panic!("not mapped");
    };
    let answer = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn() -> u32>(export(base, "LateAnswer"))
    };
    assert_eq!(unsafe { answer() }, 0x1A7E);
    let through = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn() -> u32>(export(
            base,
            "call_DependencyAnswer",
        ))
    };
    assert_eq!(unsafe { through() }, 0xD1);
    assert_eq!(counts(base, "MainCounts")[1], 1);
    assert_eq!(
        record::image_path(base),
        Some(places.game.join("Later_8208.Dll"))
    );
    assert_eq!(
        libraries::load_late_from(&places, "later_8208.dll"),
        LateLoad::Mapped(base)
    );
    assert_eq!(
        libraries::load_late_from(&places, "absent_8208.dll"),
        LateLoad::NotTitle
    );
    std::fs::write(places.game.join("msvcp140_8208.dll"), b"MZ").unwrap();
    assert_eq!(
        libraries::load_late_from(&places, "msvcp140_8208.dll"),
        LateLoad::NotTitle
    );
    assert!(!places.images.join("msvcp140_8208.dll").exists());
    let refusing = Title {
        counting: true,
        refuses: true,
        ..Title::default()
    };
    put(&places, "refusing_8208.dll", &refusing);
    let outcome = libraries::load_late_from(&places, "refusing_8208.dll");
    assert!(
        matches!(outcome, LateLoad::Failed(ref why) if why.contains("refusing_8208.dll")),
        "{outcome:?}"
    );
    assert!(
        !libraries::mapped()
            .iter()
            .any(|(name, _)| name == "refusing_8208.dll")
    );
    let detached = notices::forget(base).unwrap();
    notices::process_detach(&detached, 0);
}

/// Case 8.2.9: a title library that is no PE image fails its late load
/// with a message that names it.
#[test]
fn a_library_that_is_no_image_is_named() {
    let (_folder, places) = places();
    std::fs::write(places.game.join("damaged_8209.dll"), b"MZ but nothing more").unwrap();
    let outcome = libraries::load_late_from(&places, "damaged_8209.dll");
    assert!(
        matches!(outcome, LateLoad::Failed(ref why) if why.contains("damaged_8209.dll")),
        "{outcome:?}"
    );
}

/// The file the child of case 8.2.10 looks for.
const PASS_THROUGH_COPY: &str = "msvcp140_ravana_check.dll";

/// The child of case 8.2.10, run only with `RAVANA_TEST_CURRENT_FOLDER`
/// set, in a folder holding a copy of a Windows DLL under a name the
/// pass-through list lets through: nothing of it is found.
#[test]
fn pass_through_child() {
    if std::env::var_os("RAVANA_TEST_CURRENT_FOLDER").is_none() {
        return;
    }
    assert!(Path::new(PASS_THROUGH_COPY).is_file());
    assert!(imports::passes_through(PASS_THROUGH_COPY));
    let found = imports::resolve(
        PASS_THROUGH_COPY,
        "GetFileVersionInfoSizeW",
        PassThrough::Default,
    );
    assert_eq!(found, (Provenance::Missing, None));
}

/// Case 8.2.10: DLLs that pass through come from Windows' own folder only,
/// never from the current folder.
#[test]
fn pass_through_never_loads_from_the_current_folder() {
    let folder = tempfile::tempdir().unwrap();
    let system =
        std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    std::fs::copy(
        system.join("System32").join("version.dll"),
        folder.path().join(PASS_THROUGH_COPY),
    )
    .unwrap();
    let status = super::rerun("tests::title::pass_through_child", folder.path())
        .env("RAVANA_TEST_CURRENT_FOLDER", "1")
        .status()
        .unwrap();
    let code = status.code();
    assert_eq!(code, Some(0));
}
