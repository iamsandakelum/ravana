use std::path::Path;

use super::calls::AsyncBlock;
use super::storage::{FIRST_IID, PROVIDER, SECOND_IID, SpaceInfo, space, used};
use super::{
    E_FAIL, E_INVALIDARG, E_NOT_SUFFICIENT_BUFFER, E_NOTIMPL, Guid, NOT_SUPPORTED, Object, S_OK,
    find,
};
use crate::com::E_ABORT;
use crate::files::calls::get_file_attributes_ex_w;
use crate::process::record::{self, Record, data_root, storage_folder};
use crate::testing::{serial, wide};

/// The method at byte offset `offset` of `object`'s table, found as the
/// game finds it, through the object's first word.
fn method(object: &Object, offset: usize) -> usize {
    let table = unsafe { std::ptr::from_ref(object).cast::<*const usize>().read() };
    let slot = table.wrapping_add(offset / 8);
    unsafe { slot.read() }
}

/// Slot 0x18 of `object`: the path's size.
fn path_size(object: &Object, out: *mut usize) -> i32 {
    let call = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*const Object, *mut usize) -> i32>(
            method(object, 0x18),
        )
    };
    unsafe { call(object, out) }
}

/// Slot 0x20 of `object`: the path into a buffer.
fn path(object: &Object, size: usize, buffer: *mut u8, used: *mut usize) -> i32 {
    let call = unsafe {
        std::mem::transmute::<
            usize,
            unsafe extern "system" fn(*const Object, usize, *mut u8, *mut usize) -> i32,
        >(method(object, 0x20))
    };
    unsafe { call(object, size, buffer, used) }
}

/// Slot 0x28 of `object`: the room in storage.
fn space_info(object: &Object, out: *mut SpaceInfo) -> i32 {
    let call = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*const Object, *mut SpaceInfo) -> i32>(
            method(object, 0x28),
        )
    };
    unsafe { call(object, out) }
}

/// Slot 0x30 of `object`: a prompt for space.
fn prompt(object: &Object, bytes: u64, block: *mut AsyncBlock) -> i32 {
    let call = unsafe {
        std::mem::transmute::<
            usize,
            unsafe extern "system" fn(*const Object, u64, *mut AsyncBlock) -> i32,
        >(method(object, 0x30))
    };
    unsafe { call(object, bytes, block) }
}

/// Slot 0x38 of `object`: a prompt's result.
fn prompt_result(object: &Object, block: *mut AsyncBlock) -> i32 {
    let call = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*const Object, *mut AsyncBlock) -> i32>(
            method(object, 0x38),
        )
    };
    unsafe { call(object, block) }
}

/// Slot `offset` of `object` called with the object alone.
fn bare(object: &Object, offset: usize) -> i32 {
    let call = unsafe {
        std::mem::transmute::<usize, unsafe extern "system" fn(*const Object) -> i32>(method(
            object, offset,
        ))
    };
    unsafe { call(object) }
}

/// Cases 8.9.1 and 8.9.2: both interface ids give the storage object;
/// before the record names a folder its path calls are unsupported; then
/// the path is a drive's root, `X:\`, sized 4, fitting 4 bytes but not 3,
/// and files under it are found through the files override; the room
/// counts the folder's files against the quota.
#[test]
fn persistent_local_storage() {
    let _serial = serial();
    let object = find(PROVIDER, SECOND_IID).unwrap();
    assert!(std::ptr::eq(object, find(PROVIDER, FIRST_IID).unwrap()));
    assert_eq!(object.area(), "persistent local storage");
    assert!(find(PROVIDER, Guid::new(1, 2, 3, [4; 8])).is_none());
    assert_eq!(bare(object, 0), E_NOTIMPL);
    assert_eq!((bare(object, 0x08), bare(object, 0x10)), (1, 1));
    record::set_record(Record::default());
    let mut length = 0_usize;
    assert_eq!(path_size(object, &raw mut length), NOT_SUPPORTED);
    let mut buffer = [0_u8; 16];
    let mut taken = 0_usize;
    assert_eq!(
        path(object, 16, buffer.as_mut_ptr(), &raw mut taken),
        NOT_SUPPORTED
    );
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("save.dat"), [7_u8; 100]).unwrap();
    record::set_record(Record {
        title_id: 0x7952_987A,
        store_id: String::new(),
        storage: folder.path().to_path_buf(),
        quota: 1000,
    });
    assert_eq!(path_size(object, &raw mut length), S_OK);
    assert_eq!(length, 4);
    assert_eq!(path_size(object, std::ptr::null_mut()), E_INVALIDARG);
    assert_eq!(path(object, 4, buffer.as_mut_ptr(), &raw mut taken), S_OK);
    assert_eq!(taken, 4);
    assert_eq!(buffer[3], 0);
    let drive = String::from_utf8(buffer[..3].to_vec()).unwrap();
    assert!(drive.ends_with(":\\"));
    assert_eq!(path(object, 3, buffer.as_mut_ptr(), &raw mut taken), E_FAIL);
    assert_eq!(
        path(object, 16, std::ptr::null_mut(), &raw mut taken),
        E_NOT_SUFFICIENT_BUFFER
    );
    let file = wide(&format!("{drive}save.dat"));
    let mut attributes = [0_u8; 64];
    let found =
        unsafe { get_file_attributes_ex_w(file.as_ptr(), 0, attributes.as_mut_ptr().cast()) };
    assert_eq!(found, 1);
    let mut info = SpaceInfo {
        available_free: 0,
        total_free: 0,
        used: 0,
        total: 0,
    };
    assert_eq!(space_info(object, &raw mut info), S_OK);
    assert_eq!((info.used, info.total_free, info.total), (100, 900, 1000));
    assert!(info.available_free <= 900);
    assert_eq!(space_info(object, std::ptr::null_mut()), E_INVALIDARG);
    for (bytes, expected) in [(900, S_OK), (901, E_ABORT)] {
        let mut block = AsyncBlock::blank();
        assert_eq!(prompt(object, bytes, &raw mut block), S_OK);
        assert_eq!(
            unsafe { super::calls::status(std::ptr::null(), &raw mut block, 1) },
            expected
        );
        assert_eq!(prompt_result(object, &raw mut block), expected);
    }
    record::set_record(Record::default());
}

/// The room counts every file below the folder, nested ones too; a link
/// to a folder counts as itself, its folder not entered.
#[test]
fn room_follows_the_folder() {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("a"), [0_u8; 300]).unwrap();
    std::fs::create_dir(folder.path().join("deeper")).unwrap();
    std::fs::write(folder.path().join("deeper").join("b"), [0_u8; 200]).unwrap();
    assert_eq!(used(folder.path()), 500);
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::write(elsewhere.path().join("big"), [0_u8; 4096]).unwrap();
    if std::os::windows::fs::symlink_dir(elsewhere.path(), folder.path().join("link")).is_ok() {
        assert_eq!(used(folder.path()), 500);
    }
    let info = space(folder.path(), 1000);
    assert_eq!((info.used, info.total_free, info.total), (500, 500, 1000));
    assert!(info.available_free <= 500);
    assert_eq!(space(folder.path(), 100).total_free, 0);
}

/// Decision 6.1.23's folders: storage at `<root>\<TITLEID>\storage`, saves
/// beside it, and the root `RAVANA_SAVES` only when it is set and not
/// empty.
#[test]
fn storage_and_saves_folders() {
    let data = Path::new("C:\\Ravana\\data");
    let storage = storage_folder(data, 0x7952_987A);
    assert_eq!(storage, Path::new("C:\\Ravana\\data\\7952987A\\storage"));
    let record = Record {
        storage,
        ..Record::default()
    };
    assert_eq!(
        record.saves(),
        Path::new("C:\\Ravana\\data\\7952987A\\saves")
    );
    assert_eq!(data_root(None, data), data);
    assert_eq!(data_root(Some("".into()), data), data);
    assert_eq!(
        data_root(Some("D:\\run\\saves".into()), data),
        Path::new("D:\\run\\saves")
    );
    assert_eq!(
        storage_folder(data, 0xA),
        Path::new("C:\\Ravana\\data\\0000000A\\storage")
    );
}
