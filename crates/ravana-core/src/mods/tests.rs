//! The mods folders' order, the files a folder holds, and the order and
//! outcome of loading them: names an earlier folder held skipped, a plugin
//! host's `.asi` files left to it once it loads, and loaded without it
//! where it fails; files known by their names' lengths and hashes.

use std::path::{Path, PathBuf};

use super::{
    EXTENDER_LOADER, Event, Known, extender_with, files, folders, load_with_hosts, name, planned,
};

/// A plugin host for these tests, `testhost.dll`.
const TEST_HOST: Known = Known {
    length: 12,
    hash: 0x65d5_2308_4f28_58b5,
};

/// A script extender's core for these tests, `testcore.dll`.
const TEST_CORE: Known = Known {
    length: 12,
    hash: 0xe53f_ae73_f01c_d2f4,
};

/// The events of loading `folders`, each a list of file paths, with the
/// test host, where the files named in `fail` fail with error 126.
fn run(folders: &[&[&str]], fail: &[&str]) -> Vec<Event> {
    let folders: Vec<Vec<PathBuf>> = folders
        .iter()
        .map(|files| files.iter().map(PathBuf::from).collect())
        .collect();
    let mut events = Vec::new();
    load_with_hosts(
        folders,
        &[TEST_HOST],
        |path| {
            if fail.iter().any(|failing| Path::new(failing) == path) {
                Err(126)
            } else {
                Ok(())
            }
        },
        |event| events.push(event),
    );
    events
}

/// `path` loaded.
fn loaded(path: &str) -> Event {
    Event::Loaded(PathBuf::from(path))
}

/// A folder of this test's own under the system's temporary folder,
/// emptied.
fn scratch(label: &str) -> PathBuf {
    let folder = std::env::temp_dir().join(format!("ravana-mods-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

/// A known file matches its own name in lower case and no other.
#[test]
fn known_files_go_by_their_names_hashes() {
    assert!(TEST_HOST.is("testhost.dll"));
    assert!(!TEST_HOST.is("testhost.asi"));
    assert!(!TEST_HOST.is("testhosts.dll"));
    assert!(TEST_CORE.is("testcore.dll"));
}

/// The extra folder goes first, then the one beside `ravana.exe`, then the
/// home's; a folder named twice is searched once.
#[test]
fn folders_go_extra_beside_then_home() {
    let home = Path::new("C:/home");
    let program = Path::new("C:/games/ravana");
    assert_eq!(
        folders(Some(PathBuf::from("D:/extra")), Some(program), home),
        [
            PathBuf::from("D:/extra"),
            program.join("mods"),
            home.join("mods")
        ]
    );
    assert_eq!(folders(None, None, home), [home.join("mods")]);
    assert_eq!(
        folders(Some(home.join("MODS")), None, home),
        [home.join("MODS")]
    );
}

/// Each file loads in the order given; a name an earlier folder held is
/// skipped, whatever its case.
#[test]
fn earlier_folders_win_by_name() {
    assert_eq!(
        run(
            &[&["D:/extra/b.asi"], &["C:/mods/a.dll", "C:/mods/B.asi"]],
            &[]
        ),
        [
            loaded("D:/extra/b.asi"),
            loaded("C:/mods/a.dll"),
            Event::Skipped(PathBuf::from("C:/mods/B.asi")),
        ]
    );
}

/// A file Windows refuses is told with its error, and the others still
/// load.
#[test]
fn a_refused_file_leaves_the_others() {
    assert_eq!(
        run(&[&["C:/mods/a.dll", "C:/mods/b.asi"]], &["C:/mods/a.dll"]),
        [
            Event::Failed(PathBuf::from("C:/mods/a.dll"), 126),
            loaded("C:/mods/b.asi"),
        ]
    );
}

/// A plugin host loads before the files beside it, its `.asi` files are
/// left to it, and the folder's other `.dll` files load as before.
#[test]
fn a_host_takes_the_asi_files_beside_it() {
    assert_eq!(
        run(
            &[&["C:/mods/a.asi", "C:/mods/b.dll", "C:/mods/TestHost.dll"]],
            &[]
        ),
        [
            loaded("C:/mods/TestHost.dll"),
            loaded("C:/mods/b.dll"),
            Event::LeftToHost {
                file: PathBuf::from("C:/mods/a.asi"),
                host: PathBuf::from("C:/mods/TestHost.dll"),
            },
        ]
    );
}

/// Where the host fails, the `.asi` files beside it load as without it;
/// a host in another folder takes none of this folder's files.
#[test]
fn a_failed_host_leaves_its_files_to_load() {
    assert_eq!(
        run(
            &[
                &["C:/mods/a.asi", "C:/mods/testhost.dll"],
                &["D:/more/c.asi"]
            ],
            &["C:/mods/testhost.dll"]
        ),
        [
            Event::Failed(PathBuf::from("C:/mods/testhost.dll"), 126),
            loaded("C:/mods/a.asi"),
            loaded("D:/more/c.asi"),
        ]
    );
}

/// A folder holds its `.dll` and `.asi` files, sorted by name, and no
/// other file or folder; an absent folder holds none; what it comes to
/// before a start lists each file to load.
#[test]
fn folders_hold_their_mod_files() {
    let folder = scratch("files");
    for file in ["b.ASI", "a.dll", "notes.txt", "c.dll.off"] {
        std::fs::write(folder.join(file), b"").unwrap();
    }
    std::fs::create_dir_all(folder.join("d.dll")).unwrap();
    let names: Vec<String> = files(&folder).iter().map(|path| name(path)).collect();
    assert_eq!(names, ["a.dll", "b.ASI"]);
    assert_eq!(files(&folder.join("absent")), Vec::<PathBuf>::new());
    assert_eq!(
        planned(std::slice::from_ref(&folder)),
        [
            Event::Loaded(folder.join("a.dll")),
            Event::Loaded(folder.join("b.ASI")),
        ]
    );
    let _ = std::fs::remove_dir_all(&folder);
}

/// The extender starts through its loader only where both its core and
/// the loader lie beside `ravana.exe`.
#[test]
fn the_extender_needs_its_core_and_loader() {
    let folder = scratch("extender");
    assert_eq!(extender_with(&folder, TEST_CORE), None);
    std::fs::write(folder.join(EXTENDER_LOADER), b"").unwrap();
    assert_eq!(extender_with(&folder, TEST_CORE), None);
    std::fs::write(folder.join("TestCore.dll"), b"").unwrap();
    assert_eq!(
        extender_with(&folder, TEST_CORE),
        Some(folder.join(EXTENDER_LOADER))
    );
    let _ = std::fs::remove_dir_all(&folder);
}
