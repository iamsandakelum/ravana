use std::ffi::{CStr, c_char, c_void};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

use super::{
    BLOB_NOT_FOUND, BUFFER_TOO_SMALL, BlobInfo, ContainerCallback, ContainerInfo, IID,
    INVALID_NAME, NO_ACCESS, OUT_OF_STORAGE, PROVIDER, PROVIDERS, QUOTA, QUOTA_EXCEEDED, Update,
    container_folder, containers, current, decode, delete_container, encode, manifest_bytes, named,
    room, submit, valid_name,
};
use crate::com::{E_INVALIDARG, S_OK};
use crate::process::record::{self, Record, storage_folder};
use crate::runtime::calls::{self, AsyncBlock};
use crate::runtime::{Object, find};
use crate::testing::serial;

/// Steps taken so far in this process.
static STEPS: AtomicUsize = AtomicUsize::new(0);

/// The step a child of case 8.6.14 ends itself at, from
/// `RAVANA_TEST_KILL_STEP`.
fn kill_step() -> Option<usize> {
    static KILL: OnceLock<Option<usize>> = OnceLock::new();
    *KILL.get_or_init(|| std::env::var("RAVANA_TEST_KILL_STEP").ok()?.parse().ok())
}

/// A step of a commit or a deletion: the child of case 8.6.14 ends here
/// when it is the step it was told.
pub(super) fn step() {
    if let Some(kill) = kill_step()
        && STEPS.fetch_add(1, Ordering::SeqCst) == kill
    {
        std::process::exit(3);
    }
}

/// A blob name and its bytes, as read back.
type Blobs = Vec<(String, Vec<u8>)>;

/// `pairs` as owned blobs.
fn blobs(pairs: &[(&str, &[u8])]) -> Blobs {
    pairs
        .iter()
        .map(|&(name, bytes)| (name.to_owned(), bytes.to_vec()))
        .collect()
}

/// Submits `changes` to the container `name` of the provider in
/// `provider`, giving `display` when there is one.
fn save(
    provider: &Path,
    name: &str,
    display: Option<&str>,
    changes: &[(&str, Option<&[u8]>)],
) -> Result<(), i32> {
    let changes = changes
        .iter()
        .map(|&(blob, data)| (blob.to_owned(), data.map(<[u8]>::to_vec)))
        .collect();
    submit(&Update {
        provider: provider.to_path_buf(),
        name: name.to_owned(),
        folder: provider.join(container_folder(name)),
        display: display.map(str::to_owned),
        changes: Mutex::new(changes),
    })
}

/// The display name and blobs, in their order, of the container `name`
/// in `provider`; `None` when it has none.
fn contents(provider: &Path, name: &str) -> Option<(String, Blobs)> {
    let version = named(&provider.join(container_folder(name)), name).unwrap()?;
    let read = version
        .blobs
        .iter()
        .enumerate()
        .map(|(index, blob)| {
            let bytes = fs::read(version.folder.join(index.to_string())).unwrap();
            (blob.clone(), bytes)
        })
        .collect();
    Some((version.display, read))
}

/// Case 8.6.13: the room an update needs, the quota less what is used
/// plus what it replaces, then the disk's free bytes.
#[test]
fn room_for_an_update() {
    let mib = 1 << 20;
    assert_eq!(room(2 * mib, 0, 0, mib), Err(OUT_OF_STORAGE));
    assert_eq!(
        room(2 * mib, 0, QUOTA - mib, 100 * mib),
        Err(QUOTA_EXCEEDED)
    );
    assert_eq!(room(mib, mib, QUOTA, 100 * mib), Ok(()));
    assert_eq!(room(mib, 0, 0, mib), Ok(()));
}

/// The child of case 8.6.14, run only with `RAVANA_TEST_KILL_STEP` set:
/// an update of the container `one` in `RAVANA_TEST_SAVES_DIR`, or its
/// deletion with `RAVANA_TEST_SAVES_DELETE=1`.
#[test]
fn kill_child() {
    let (Some(_), Some(provider)) = (kill_step(), std::env::var_os("RAVANA_TEST_SAVES_DIR")) else {
        return;
    };
    let provider = PathBuf::from(provider);
    if std::env::var("RAVANA_TEST_SAVES_DELETE").as_deref() == Ok("1") {
        delete_container(&provider.join(container_folder("one"))).unwrap();
    } else {
        let changes = [
            ("a", Some(b"new a".as_slice())),
            ("b", None),
            ("c", Some(b"new c".as_slice())),
        ];
        save(&provider, "one", Some("two"), &changes).unwrap();
    }
}

/// Case 8.6.14: an update and a deletion, each killed at every step in
/// turn, leave the whole old container or the whole new one, and both
/// happen.
#[test]
fn updates_are_all_or_nothing() {
    let program = std::env::current_exe().unwrap();
    let old = blobs(&[("a", b"old a"), ("b", b"old b")]);
    let new = blobs(&[("a", b"new a"), ("c", b"new c")]);
    for deleting in [false, true] {
        let (mut kept, mut replaced, mut finished) = (0, 0, false);
        for kill in 0..64 {
            let provider = tempfile::tempdir().unwrap();
            let first = [
                ("a", Some(b"old a".as_slice())),
                ("b", Some(b"old b".as_slice())),
            ];
            save(provider.path(), "one", Some("one"), &first).unwrap();
            let status = Command::new(&program)
                .args([
                    "runtime::saves::tests::kill_child",
                    "--exact",
                    "--test-threads=1",
                ])
                .env("RAVANA_TEST_KILL_STEP", kill.to_string())
                .env("RAVANA_TEST_SAVES_DIR", provider.path())
                .env("RAVANA_TEST_SAVES_DELETE", if deleting { "1" } else { "0" })
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .unwrap();
            assert!(
                status.success() || status.code() == Some(3),
                "step {kill}: {status}"
            );
            let left = contents(provider.path(), "one");
            assert_eq!(
                containers(provider.path()).len(),
                usize::from(left.is_some())
            );
            match left {
                Some((display, read)) if display == "one" => {
                    assert_eq!(read, old, "step {kill}");
                    kept += 1;
                }
                Some((display, read)) => {
                    assert!(!deleting, "step {kill}");
                    assert_eq!((display.as_str(), &read), ("two", &new), "step {kill}");
                    replaced += 1;
                }
                None => {
                    assert!(deleting, "step {kill} lost the container");
                    replaced += 1;
                }
            }
            if status.success() {
                finished = true;
                break;
            }
        }
        assert!(
            finished && kept > 0 && replaced > 0,
            "deleting {deleting}: {kept} kept, {replaced} replaced"
        );
    }
}

/// Case 8.6.15: a kept blob whose file has 1,024 links already is copied
/// into the new version, the old version's file goes, and the other links
/// keep the old bytes.
#[test]
fn kept_blobs_past_the_link_limit_are_copied() {
    let provider = tempfile::tempdir().unwrap();
    let first = [("keep", Some(b"kept bytes".as_slice()))];
    save(provider.path(), "save", None, &first).unwrap();
    let folder = provider.path().join(container_folder("save"));
    let kept = named(&folder, "save").unwrap().unwrap().folder.join("0");
    let links = tempfile::tempdir().unwrap();
    for link in 1..1024 {
        fs::hard_link(&kept, links.path().join(link.to_string())).unwrap();
    }
    assert!(fs::hard_link(&kept, links.path().join("1024")).is_err());
    save(
        provider.path(),
        "save",
        None,
        &[("more", Some(b"x".as_slice()))],
    )
    .unwrap();
    assert!(!kept.exists());
    let expected = blobs(&[("keep", b"kept bytes"), ("more", b"x")]);
    assert_eq!(contents(provider.path(), "save").unwrap().1, expected);
    assert_eq!(fs::read(links.path().join("7")).unwrap(), b"kept bytes");
    fs::write(links.path().join("7"), b"changed").unwrap();
    assert_eq!(contents(provider.path(), "save").unwrap().1, expected);
}

/// Case 8.6.16: names encode without a dot, slash or space and decode
/// back; container names follow the public rules; containers and blobs
/// whose names differ only in case, name devices or run long store and
/// read back exactly, and list by exact name.
#[test]
fn names() {
    for name in ["Save_1", "slot/2", "a.b c%", "été"] {
        let encoded = encode(name);
        assert!(!encoded.contains(['.', '/', ' ']), "{encoded}");
        assert_eq!(decode(&encoded).as_deref(), Some(name));
    }
    assert_eq!(decode("x.new"), None);
    let longest = "a".repeat(256);
    for name in ["Profile/Slot_1", "a/b/Save-2.sav", "x", longest.as_str()] {
        assert!(valid_name(name), "{name}");
    }
    let too_long = "a".repeat(257);
    for name in [
        "a b",
        "",
        "a/",
        "a.",
        "a..b",
        "a.b/c",
        "a-b/c",
        too_long.as_str(),
    ] {
        assert!(!valid_name(name), "{name}");
    }
    let long = "n".repeat(300);
    let blob_names = [
        "A",
        "a",
        "CON",
        "nul.txt",
        "x/y:z*?\"<>|",
        long.as_str(),
        "end. ",
    ];
    let changes: Vec<(&str, Option<&[u8]>)> = blob_names
        .iter()
        .map(|&name| (name, Some(name.as_bytes())))
        .collect();
    let provider = tempfile::tempdir().unwrap();
    for name in ["Save", "save", "SAVE/CON.x"] {
        save(provider.path(), name, Some(name), &changes).unwrap();
    }
    let listed: Vec<String> = containers(provider.path())
        .into_iter()
        .map(|version| version.name)
        .collect();
    assert_eq!(listed, ["SAVE/CON.x", "Save", "save"]);
    let mut expected: Blobs = blob_names
        .iter()
        .map(|&name| (name.to_owned(), name.as_bytes().to_vec()))
        .collect();
    expected.sort();
    for name in ["Save", "save", "SAVE/CON.x"] {
        let (display, read) = contents(provider.path(), name).unwrap();
        assert_eq!(display, name);
        assert_eq!(read, expected);
    }
}

/// The folders and manifests of the reference layout, as the fixture of
/// saves in the older layout holds them.
#[test]
fn the_reference_layout() {
    assert_eq!(container_folder("Player"), "Player~333dc56ddffd8ea0");
    assert_eq!(
        container_folder("SettingsProfileSettings"),
        "SettingsProfileSettings~0b4e25fca06268d0"
    );
    let mut expected = Vec::new();
    for text in ["Player", "Player", "Save Game Data", "Save Game Header"] {
        expected.extend([u8::try_from(text.len()).unwrap(), 0, 0, 0]);
        expected.extend(text.as_bytes());
    }
    assert_eq!(expected.len(), 58);
    let names = [
        String::from("Save Game Data"),
        String::from("Save Game Header"),
    ];
    assert_eq!(manifest_bytes("Player", "Player", &names), expected);
    let cut = container_folder(&"a".repeat(300));
    assert_eq!(cut.len(), 117);
    assert!(cut.starts_with(&"a".repeat(100)));
}

/// Case 8.6.17: a container of the old layout becomes version 1, its
/// leftover of an unfinished write left out, and the old folder goes.
#[test]
fn the_old_layout_moves() {
    let provider = tempfile::tempdir().unwrap();
    let old = provider.path().join("Player");
    fs::create_dir(&old).unwrap();
    fs::write(old.join("Save%20Game%20Data"), b"data").unwrap();
    fs::write(old.join("Save%20Game%20Header"), b"header").unwrap();
    fs::write(old.join("Save%20Game%20Data.new"), b"half").unwrap();
    fs::write(old.join(".display"), b"Chapter 1").unwrap();
    let listed = containers(provider.path());
    assert_eq!(listed.len(), 1);
    assert!(!old.exists());
    assert!(
        provider
            .path()
            .join(container_folder("Player"))
            .join("v1")
            .is_dir()
    );
    let (display, read) = contents(provider.path(), "Player").unwrap();
    assert_eq!(display, "Chapter 1");
    let expected = blobs(&[("Save Game Data", b"data"), ("Save Game Header", b"header")]);
    assert_eq!(read, expected);
}

/// Case 8.6.20: folders that are no versions beside `v1` are never read,
/// counted or removed.
#[test]
fn folders_that_are_no_versions() {
    let provider = tempfile::tempdir().unwrap();
    save(
        provider.path(),
        "save",
        None,
        &[("blob", Some(b"one".as_slice()))],
    )
    .unwrap();
    let folder = provider.path().join(container_folder("save"));
    let others = ["v01", "v001", "v+1", "v0", "v02"];
    for name in others {
        fs::create_dir(folder.join(name)).unwrap();
    }
    assert_eq!(
        contents(provider.path(), "save").unwrap().1,
        blobs(&[("blob", b"one")])
    );
    save(
        provider.path(),
        "save",
        None,
        &[("blob", Some(b"two".as_slice()))],
    )
    .unwrap();
    assert!(folder.join("v2").is_dir());
    assert!(!folder.join("v1").exists());
    for name in others {
        assert!(folder.join(name).is_dir(), "{name}");
    }
    assert_eq!(
        contents(provider.path(), "save").unwrap().1,
        blobs(&[("blob", b"two")])
    );
}

/// Case 8.6.21: an unreadable newer version, an empty folder, a file or a
/// broken manifest, leaves the save read from `v1`, `v1` kept, and the
/// next update in `v3`.
#[test]
fn unreadable_newer_versions() {
    for broken in 0..3 {
        let provider = tempfile::tempdir().unwrap();
        save(
            provider.path(),
            "save",
            None,
            &[("blob", Some(b"one".as_slice()))],
        )
        .unwrap();
        let folder = provider.path().join(container_folder("save"));
        let newer = folder.join("v2");
        match broken {
            0 => fs::create_dir(&newer).unwrap(),
            1 => fs::write(&newer, b"v2").unwrap(),
            _ => {
                fs::create_dir(&newer).unwrap();
                fs::write(newer.join("manifest"), [9, 0, 0, 0, b'x']).unwrap();
            }
        }
        assert_eq!(
            contents(provider.path(), "save").unwrap().1,
            blobs(&[("blob", b"one")])
        );
        assert!(folder.join("v1").is_dir());
        save(
            provider.path(),
            "save",
            None,
            &[("blob", Some(b"two".as_slice()))],
        )
        .unwrap();
        assert!(folder.join("v3").is_dir(), "case {broken}");
        assert_eq!(
            contents(provider.path(), "save").unwrap().1,
            blobs(&[("blob", b"two")])
        );
    }
}

/// Case 8.6.22: with no readable version at all, reads and updates fail
/// with no access, `v1`'s blob stays and no `v2` appears.
#[test]
fn no_readable_version() {
    let provider = tempfile::tempdir().unwrap();
    save(
        provider.path(),
        "save",
        None,
        &[("blob", Some(b"one".as_slice()))],
    )
    .unwrap();
    let folder = provider.path().join(container_folder("save"));
    fs::write(folder.join("v1").join("manifest"), b"junk").unwrap();
    assert!(current(&folder).is_err());
    let container = super::Container {
        provider: provider.path().to_path_buf(),
        name: String::from("save"),
        folder: folder.clone(),
    };
    assert_eq!(super::read(&container, None, 0), Err(NO_ACCESS));
    let update = [("blob", Some(b"two".as_slice()))];
    assert_eq!(save(provider.path(), "save", None, &update), Err(NO_ACCESS));
    assert_eq!(fs::read(folder.join("v1").join("0")).unwrap(), b"one");
    assert!(!folder.join("v2").exists());
}

/// The function at byte offset `offset` of the area's table, found as the
/// game finds it, through the object's first word.
fn slot<F: Copy>(offset: usize) -> F {
    let table = unsafe { std::ptr::from_ref(area()).cast::<*const usize>().read() };
    let address = unsafe { table.wrapping_add(offset / 8).read() };
    assert_eq!(size_of::<F>(), size_of::<usize>());
    unsafe { std::mem::transmute_copy::<usize, F>(&address) }
}

/// The area's object, found by its second interface id.
fn area() -> &'static Object {
    find(PROVIDER, IID).unwrap()
}

/// Slots 0x20 and 0x28 begun and taken.
type Initialize = unsafe extern "system" fn(
    *const Object,
    *const c_void,
    *const c_char,
    u8,
    *mut AsyncBlock,
) -> i32;

/// A result call handing out a handle.
type HandleOut = unsafe extern "system" fn(*const Object, *mut AsyncBlock, *mut *mut c_void) -> i32;

/// A result call with nothing to hand out.
type Done = unsafe extern "system" fn(*const Object, *mut AsyncBlock) -> i32;

/// A call on a handle begun on an async block.
type Begin = unsafe extern "system" fn(*const Object, *const c_void, *mut AsyncBlock) -> i32;

/// A call on a handle and a name making a handle.
type Create =
    unsafe extern "system" fn(*const Object, *const c_void, *const c_char, *mut *mut c_void) -> i32;

/// A close call.
type Close = extern "system" fn(*const Object, *const c_void);

/// The status of the call on `block`.
fn status(block: &mut AsyncBlock) -> i32 {
    unsafe { calls::status(std::ptr::null(), block, 1) }
}

/// Opens the provider of `configuration` through slots 0x20 and 0x28:
/// the status and the handle.
fn open_provider(configuration: Option<&CStr>) -> (i32, *mut c_void) {
    let initialize: Initialize = slot(0x20);
    let taken: HandleOut = slot(0x28);
    let mut block = AsyncBlock::blank();
    let id = configuration.map_or(std::ptr::null(), CStr::as_ptr);
    let begun = unsafe { initialize(area(), std::ptr::null(), id, 0, &raw mut block) };
    assert_eq!(begun, S_OK);
    let mut provider = std::ptr::null_mut();
    let code = unsafe { taken(area(), &raw mut block, &raw mut provider) };
    assert_eq!(code, status(&mut block));
    (code, provider)
}

/// What container callbacks heard: name, display name, blob count and
/// total size of each.
type Heard = Vec<(String, String, u32, u64)>;

/// Notes the container in the `Heard` behind `context`.
unsafe extern "system" fn hear(info: *const ContainerInfo, context: *mut c_void) -> u8 {
    let info = unsafe { &*info };
    let heard = unsafe { &mut *context.cast::<Heard>() };
    let name = unsafe { CStr::from_ptr(info.name) }
        .to_string_lossy()
        .into_owned();
    let display = unsafe { CStr::from_ptr(info.display) }
        .to_string_lossy()
        .into_owned();
    heard.push((name, display, info.blob_count, info.total_size));
    1
}

/// Notes a blob's name and size in the list behind `context`.
unsafe extern "system" fn hear_blob(info: *const BlobInfo, context: *mut c_void) -> u8 {
    let info = unsafe { &*info };
    let heard = unsafe { &mut *context.cast::<Vec<(String, u32)>>() };
    let name = unsafe { CStr::from_ptr(info.name) }
        .to_string_lossy()
        .into_owned();
    heard.push((name, info.size));
    1
}

/// The containers of `provider`, through slot 0x70.
fn enumerate(provider: *const c_void) -> Heard {
    type Enumerate = unsafe extern "system" fn(
        *const Object,
        *const c_void,
        *mut c_void,
        Option<ContainerCallback>,
    ) -> i32;
    let enumerate: Enumerate = slot(0x70);
    let mut heard = Heard::new();
    let context = (&raw mut heard).cast();
    assert_eq!(
        unsafe { enumerate(area(), provider, context, Some(hear)) },
        S_OK
    );
    heard
}

/// The blobs laid out in `buffer` by a read of `count`.
fn laid_out(buffer: *const u8, count: u32) -> Blobs {
    (0..usize::try_from(count).unwrap())
        .map(|index| {
            let entry = buffer.wrapping_add(index * 24);
            let name = unsafe { entry.cast::<*const c_char>().read_unaligned() };
            let length = unsafe { entry.wrapping_add(8).cast::<u32>().read_unaligned() };
            let data = unsafe { entry.wrapping_add(16).cast::<*const u8>().read_unaligned() };
            let name = unsafe { CStr::from_ptr(name) }
                .to_string_lossy()
                .into_owned();
            let length = usize::try_from(length).unwrap();
            (
                name,
                unsafe { std::slice::from_raw_parts(data, length) }.to_vec(),
            )
        })
        .collect()
}

/// Sets the title record to keep its storage, and so its saves, under
/// `root`.
fn keep_under(root: &Path) {
    record::set_record(Record {
        title_id: 0x7952_987A,
        store_id: String::new(),
        storage: storage_folder(root, 0x7952_987A),
        quota: 0,
    });
}

/// Case 8.6.18, through the area: before the title record names its
/// storage a provider is no access; then a missing and an empty
/// configuration id open the same `default` provider, and opening it
/// leaves another configuration's saves where they are.
#[test]
fn configurations_keep_apart() {
    let _serial = serial();
    record::set_record(Record::default());
    assert_eq!(open_provider(None).0, NO_ACCESS);
    let root = tempfile::tempdir().unwrap();
    let user = root
        .path()
        .join("7952987A")
        .join("saves")
        .join("0009000000000001");
    let other = user.join("00000000-0000-0000-0000-00007952987a");
    save(
        &other,
        "Player",
        Some("Player"),
        &[("data", Some(b"story".as_slice()))],
    )
    .unwrap();
    keep_under(root.path());
    let close: Close = slot(0x30);
    for configuration in [None, Some(c"")] {
        let (code, provider) = open_provider(configuration);
        assert_eq!(code, S_OK);
        assert_eq!(
            PROVIDERS.get(provider).unwrap().folder,
            user.join("default")
        );
        assert_eq!(enumerate(provider), Heard::new());
        close(area(), provider);
        assert!(PROVIDERS.get(provider).is_none());
    }
    assert_eq!(
        contents(&other, "Player").unwrap().1,
        blobs(&[("data", b"story")])
    );
    assert_eq!(fs::read_dir(&user).unwrap().count(), 2);
    record::set_record(Record::default());
}

/// Slot 0xc8: a blob to write.
type WriteBlob =
    unsafe extern "system" fn(*const Object, *const c_void, *const c_char, *const u8, u32) -> i32;

/// Slot 0xd0: a blob to delete.
type DeleteBlob = unsafe extern "system" fn(*const Object, *const c_void, *const c_char) -> i32;

/// Slot 0x68: a container's information.
type ContainerAbout = unsafe extern "system" fn(
    *const Object,
    *const c_void,
    *const c_char,
    *mut c_void,
    Option<ContainerCallback>,
) -> i32;

/// Slot 0x98: a container's blobs.
type EnumerateBlobs = unsafe extern "system" fn(
    *const Object,
    *const c_void,
    *const c_char,
    *mut c_void,
    Option<super::BlobCallback>,
) -> i32;

/// Slot 0xa0: blobs read at once.
type ReadNow = unsafe extern "system" fn(
    *const Object,
    *const c_void,
    *const *const c_char,
    *mut u32,
    usize,
    *mut u8,
) -> i32;

/// Slot 0xa8: blobs read on an async block.
type ReadBegin = unsafe extern "system" fn(
    *const Object,
    *const c_void,
    *const *const c_char,
    u32,
    *mut AsyncBlock,
) -> i32;

/// Slot 0xb0: the blobs an async read gave.
type ReadOut =
    unsafe extern "system" fn(*const Object, *mut AsyncBlock, usize, *mut u8, *mut u32) -> i32;

/// Slot 0x48: the room left.
type QuotaOut = unsafe extern "system" fn(*const Object, *mut AsyncBlock, *mut i64) -> i32;

/// Slot 0x58: a container deleted on an async block.
type DeleteBegin =
    unsafe extern "system" fn(*const Object, *const c_void, *const c_char, *mut AsyncBlock) -> i32;

/// The container `name` of `provider`, through slot 0x80: the status and
/// the handle.
fn container_of(provider: *const c_void, name: &CStr) -> (i32, *mut c_void) {
    let create: Create = slot(0x80);
    let mut container = std::ptr::null_mut();
    let code = unsafe { create(area(), provider, name.as_ptr(), &raw mut container) };
    (code, container)
}

/// Saves `Slot_1` of `provider` through the area: display name
/// `Chapter 1`, `world` and `player.dat` written, `gone` written and then
/// deleted; refused names and data on the way.
fn save_slot_1(provider: *const c_void) {
    let this = area();
    assert_eq!(container_of(provider, c"bad name").0, INVALID_NAME);
    let (made, container) = container_of(provider, c"Slot_1");
    assert_eq!(made, S_OK);
    let create_update: Create = slot(0xb8);
    let write_blob: WriteBlob = slot(0xc8);
    let delete_blob: DeleteBlob = slot(0xd0);
    let submit_async: Begin = slot(0xe0);
    let submit_result: Done = slot(0xe8);
    let mut update = std::ptr::null_mut();
    let display = c"Chapter 1".as_ptr();
    assert_eq!(
        unsafe { create_update(this, container, display, &raw mut update) },
        S_OK
    );
    let writes = [
        (c"world", b"hello".as_slice()),
        (c"player.dat", b"xy"),
        (c"gone", b"zzz"),
    ];
    for (name, data) in writes {
        let size = u32::try_from(data.len()).unwrap();
        let written = unsafe { write_blob(this, update, name.as_ptr(), data.as_ptr(), size) };
        assert_eq!(written, S_OK);
    }
    let empty = unsafe { write_blob(this, update, c"".as_ptr(), std::ptr::null(), 0) };
    assert_eq!(empty, E_INVALIDARG);
    let nothing = unsafe { write_blob(this, update, c"x".as_ptr(), std::ptr::null(), 1) };
    assert_eq!(nothing, E_INVALIDARG);
    assert_eq!(unsafe { delete_blob(this, update, c"gone".as_ptr()) }, S_OK);
    let mut block = AsyncBlock::blank();
    assert_eq!(unsafe { submit_async(this, update, &raw mut block) }, S_OK);
    assert_eq!(status(&mut block), S_OK);
    assert_eq!(unsafe { submit_result(this, &raw mut block) }, S_OK);
    let close_update: Close = slot(0xc0);
    let close_container: Close = slot(0x88);
    close_update(this, update);
    close_container(this, container);
}

/// `Slot_1` of `provider` as the area tells of it: listed alone with its
/// display name, 2 blobs and 7 bytes, and its information given once;
/// a missing container is no error and an invalid name is refused.
fn check_listing(provider: *const c_void) {
    let expected = (String::from("Slot_1"), String::from("Chapter 1"), 2, 7);
    assert_eq!(enumerate(provider), std::slice::from_ref(&expected));
    let about: ContainerAbout = slot(0x68);
    let mut heard = Heard::new();
    let context = (&raw mut heard).cast();
    for (name, code) in [(c"Slot_1", S_OK), (c"Other", S_OK), (c"a b", INVALID_NAME)] {
        let told = unsafe { about(area(), provider, name.as_ptr(), context, Some(hear)) };
        assert_eq!(told, code);
    }
    assert_eq!(heard, [expected]);
}

/// The blobs of `Slot_1` in `container` as the area gives them: listed
/// all or by prefix, read on an async block and at once, short buffers
/// refused, a missing blob not found.
fn check_blobs(container: *const c_void) {
    let this = area();
    let enumerate_blobs: EnumerateBlobs = slot(0x98);
    let mut found: Vec<(String, u32)> = Vec::new();
    let context = (&raw mut found).cast();
    for prefix in [std::ptr::null(), c"pl".as_ptr()] {
        let told = unsafe { enumerate_blobs(this, container, prefix, context, Some(hear_blob)) };
        assert_eq!(told, S_OK);
    }
    let sizes = [("player.dat", 2), ("world", 5), ("player.dat", 2)];
    let sizes: Vec<(String, u32)> = sizes
        .iter()
        .map(|&(name, size)| (name.to_owned(), size))
        .collect();
    assert_eq!(found, sizes);
    let read_async: ReadBegin = slot(0xa8);
    let read_result: ReadOut = slot(0xb0);
    let names = [c"world".as_ptr(), c"player.dat".as_ptr()];
    let mut block = AsyncBlock::blank();
    let begun = unsafe { read_async(this, container, names.as_ptr(), 2, &raw mut block) };
    assert_eq!(begun, S_OK);
    let mut size = 0_usize;
    let measured = unsafe { calls::result_size(this, &raw mut block, &raw mut size) };
    assert_eq!(measured, S_OK);
    assert_eq!(size, 2 * 24 + "world\0hello".len() + "player.dat\0xy".len());
    let mut buffer = [0_u64; 16];
    let out = buffer.as_mut_ptr().cast::<u8>();
    let mut count = 0_u32;
    let small = unsafe { read_result(this, &raw mut block, 8, out, &raw mut count) };
    assert_eq!(small, BUFFER_TOO_SMALL);
    let taken = unsafe { read_result(this, &raw mut block, 128, out, &raw mut count) };
    assert_eq!(taken, S_OK);
    assert_eq!(count, 2);
    let expected = blobs(&[("world", b"hello"), ("player.dat", b"xy")]);
    assert_eq!(laid_out(out, count), expected);
    let read_blobs: ReadNow = slot(0xa0);
    let missing = [c"missing".as_ptr()];
    let mut asked = 1_u32;
    let lost = unsafe { read_blobs(this, container, missing.as_ptr(), &raw mut asked, 128, out) };
    assert_eq!(lost, BLOB_NOT_FOUND);
    let mut asked = 2_u32;
    let tight = unsafe { read_blobs(this, container, names.as_ptr(), &raw mut asked, 8, out) };
    assert_eq!(tight, BUFFER_TOO_SMALL);
    let fits = unsafe { read_blobs(this, container, names.as_ptr(), &raw mut asked, 128, out) };
    assert_eq!(fits, S_OK);
    assert_eq!(laid_out(out, asked), expected);
}

/// Case 8.6.19: a save made, listed, read, measured and deleted through
/// the area's slots, as the game calls them.
#[test]
fn saves_through_the_area() {
    let _serial = serial();
    let root = tempfile::tempdir().unwrap();
    keep_under(root.path());
    let this = area();
    let close_provider: Close = slot(0x30);
    let (_, provider) = open_provider(Some(c"config"));
    save_slot_1(provider);
    close_provider(this, provider);
    let (_, provider) = open_provider(Some(c"config"));
    check_listing(provider);
    let (made, container) = container_of(provider, c"Slot_1");
    assert_eq!(made, S_OK);
    check_blobs(container);
    let quota: Begin = slot(0x40);
    let quota_result: QuotaOut = slot(0x48);
    let mut block = AsyncBlock::blank();
    assert_eq!(unsafe { quota(this, provider, &raw mut block) }, S_OK);
    let mut left = 0_i64;
    assert_eq!(
        unsafe { quota_result(this, &raw mut block, &raw mut left) },
        S_OK
    );
    assert!(
        left > 0 && left <= i64::try_from(QUOTA - 7).unwrap(),
        "{left}"
    );
    let delete: DeleteBegin = slot(0x58);
    let deleted: Done = slot(0x60);
    let mut block = AsyncBlock::blank();
    let bad = unsafe { delete(this, provider, c"a..b".as_ptr(), &raw mut block) };
    assert_eq!(bad, INVALID_NAME);
    let gone = unsafe { delete(this, provider, c"Slot_1".as_ptr(), &raw mut block) };
    assert_eq!(gone, S_OK);
    assert_eq!(unsafe { deleted(this, &raw mut block) }, S_OK);
    assert_eq!(enumerate(provider), Heard::new());
    let close_container: Close = slot(0x88);
    close_container(this, container);
    close_provider(this, provider);
    assert!(PROVIDERS.get(provider).is_none());
    record::set_record(Record::default());
}

/// Copies the folder `from` with everything in it to `to`.
fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_folder(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

/// The fixture of saves in the older layout, when
/// `RAVANA_TEST_SAVES_FIXTURE` names its folder, reads back through the
/// area from a copy: its two containers list with their blobs' sizes and
/// each blob reads as the fixture holds it. The fixture itself is only
/// read.
#[test]
fn the_story_fixture_reads_back() {
    let Some(fixture) = std::env::var_os("RAVANA_TEST_SAVES_FIXTURE") else {
        return;
    };
    let _serial = serial();
    let configuration = "00000000-0000-0000-0000-00007952987a";
    let fixture = PathBuf::from(fixture);
    let saves = fixture.join("7952987A").join("saves");
    let held = saves.join("0009000000000001").join(configuration);
    let root = tempfile::tempdir().unwrap();
    copy_folder(&fixture.join("7952987A"), &root.path().join("7952987A"));
    keep_under(root.path());
    let (code, provider) = open_provider(Some(c"00000000-0000-0000-0000-00007952987a"));
    assert_eq!(code, S_OK);
    let listed = enumerate(provider);
    let names: Vec<&str> = listed.iter().map(|(name, ..)| name.as_str()).collect();
    assert_eq!(names, ["Player", "SettingsProfileSettings"]);
    let close_container: Close = slot(0x88);
    let read_blobs: ReadNow = slot(0xa0);
    for (name, _, count, size) in &listed {
        let version = held.join(container_folder(name)).join("v1");
        let files: Vec<Vec<u8>> = (0..*count)
            .map(|index| fs::read(version.join(index.to_string())).unwrap())
            .collect();
        let total: usize = files.iter().map(Vec::len).sum();
        assert_eq!(*size, u64::try_from(total).unwrap());
        let text = std::ffi::CString::new(name.as_str()).unwrap();
        let (made, container) = container_of(provider, &text);
        assert_eq!(made, S_OK);
        let mut buffer = vec![0_u64; 4096];
        let mut read = 0_u32;
        let out = buffer.as_mut_ptr().cast::<u8>();
        let all = std::ptr::null();
        let code = unsafe { read_blobs(area(), container, all, &raw mut read, 32768, out) };
        assert_eq!(code, S_OK);
        let read = laid_out(out, read);
        let expected = ["Save Game Data", "Save Game Header"];
        let read_names: Vec<&str> = read.iter().map(|(blob, _)| blob.as_str()).collect();
        assert_eq!(read_names, expected);
        let read_bytes: Vec<Vec<u8>> = read.into_iter().map(|(_, bytes)| bytes).collect();
        assert_eq!(read_bytes, files);
        close_container(area(), container);
    }
    let close_provider: Close = slot(0x30);
    close_provider(area(), provider);
    record::set_record(Record::default());
}
