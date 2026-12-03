use std::ffi::{c_char, c_void};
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

/// The object answering `provider` and `iid`, given by their fields.
fn area(provider: (u32, u16, u16, [u8; 8]), iid: (u32, u16, u16, [u8; 8])) -> &'static Object {
    let provider = Guid::new(provider.0, provider.1, provider.2, provider.3);
    let iid = Guid::new(iid.0, iid.1, iid.2, iid.3);
    find(provider, iid).unwrap()
}

/// The user area's provider.
const USER: (u32, u16, u16, [u8; 8]) = (
    0x01ac_d177,
    0x91f9,
    0x4763,
    [0xa3, 0x8e, 0xcc, 0xbb, 0x55, 0xce, 0x32, 0xe0],
);

/// The networking area's provider.
const NETWORKING: (u32, u16, u16, [u8; 8]) = (
    0x37e5_6907,
    0x2f10,
    0x41e8,
    [0xb7, 0x2f, 0x36, 0xed, 0xb1, 0x85, 0x33, 0x1a],
);

/// A gamertag call: (object, user, component, size, buffer, used).
type Gamertag =
    unsafe extern "system" fn(*const Object, *const c_void, u32, usize, *mut u8, *mut usize) -> i32;

/// A registration: (object, queue, context, callback, token out).
type Register = unsafe extern "system" fn(
    *const Object,
    *const c_void,
    *mut c_void,
    *const c_void,
    *mut u64,
) -> i32;

/// An unregistration: (object, token, wait).
type Unregister = unsafe extern "system" fn(*const Object, u64, u8) -> bool;

/// A find for a device: (object, device, user out).
type FindForDevice =
    unsafe extern "system" fn(*const Object, *const c_void, *mut *const c_void) -> i32;

/// Slot `offset` of `object` as `F`.
fn slot<F: Copy>(object: &Object, offset: usize) -> F {
    let address = method(object, offset);
    assert_eq!(size_of::<F>(), size_of::<usize>());
    unsafe { std::mem::transmute_copy::<usize, F>(&address) }
}

/// Registering at `offset` on `object` gives a token other than 0, and
/// unregistering at the next slot is done.
fn registers(object: &Object, offset: usize) {
    let register: Register = slot(object, offset);
    let unregister: Unregister = slot(object, offset + 8);
    let none = std::ptr::null();
    let mut token = 0_u64;
    assert_eq!(
        unsafe { register(object, none, std::ptr::null_mut(), none, &raw mut token) },
        S_OK
    );
    assert_ne!(token, 0);
    assert!(unsafe { unregister(object, token, 1) });
}

/// Case 8.6.4 in part: the gamertag through the user area's slot 0x78 and
/// the gamertag object's 0x18 alike, for a null user too: components 0, 1
/// and 3 the gamertag, 2 empty. Both of the user area's ids give it, and
/// its devices object finds no user for a device.
#[test]
fn user_areas() {
    let user_object = area(
        USER,
        (
            0xeb9b_f948,
            0x18dc,
            0x4d82,
            [0xbb, 0xcc, 0x40, 0xe0, 0xa8, 0x09, 0xc4, 0xc0],
        ),
    );
    assert!(std::ptr::eq(user_object, area(USER, USER)));
    let gamertag_object = area(
        USER,
        (
            0xcef4_fac0,
            0x7676,
            0x4a94,
            [0xa1, 0x19, 0x4c, 0x43, 0xf9, 0xeb, 0x5b, 0x74],
        ),
    );
    let expected =
        std::env::var("RAVANA_GAMERTAG").map_or_else(|_| String::from("Player"), |_| String::new());
    for (object, offset) in [(user_object, 0x78), (gamertag_object, 0x18)] {
        let gamertag: Gamertag = slot(object, offset);
        for component in [0, 1, 2, 3] {
            let mut buffer = [0xff_u8; 16];
            let mut used = 0_usize;
            let code = unsafe {
                gamertag(
                    object,
                    std::ptr::null(),
                    component,
                    16,
                    buffer.as_mut_ptr(),
                    &raw mut used,
                )
            };
            assert_eq!(code, S_OK);
            let text = String::from_utf8(buffer[..used - 1].to_vec()).unwrap();
            if component == 2 {
                assert_eq!(text, "");
            } else if !expected.is_empty() {
                assert_eq!(text, expected);
            }
        }
    }
    let devices = area(
        (
            0x7d82_4997,
            0x10dc,
            0x45ab,
            [0x86, 0xb7, 0x27, 0x37, 0x76, 0x7c, 0x0b, 0xf1],
        ),
        (
            0x0cc6_a956,
            0xe7e1,
            0x4fdf,
            [0x93, 0x41, 0x9d, 0x5d, 0xa6, 0x49, 0xeb, 0xc8],
        ),
    );
    let find_for_device: FindForDevice = slot(devices, 0x18);
    let mut found = std::ptr::null();
    let code = unsafe { find_for_device(devices, std::ptr::null(), &raw mut found) };
    assert_eq!(code, 0x8924_5104_u32.cast_signed());
    registers(devices, 0x20);
}

/// Both of the system area's ids give the same object.
#[test]
fn system_area_ids() {
    let provider = (
        0xe349_bd1a,
        0xfc20,
        0x4e40,
        [0xb9, 0x9c, 0x41, 0x78, 0xcc, 0x6b, 0x40, 0x9f],
    );
    let older = area(
        provider,
        (
            0x6fd7_1f09,
            0x7513,
            0x49f0,
            [0x89, 0xbc, 0xbf, 0xaf, 0x5d, 0xf6, 0xf8, 0x52],
        ),
    );
    let newer = area(
        provider,
        (
            0x1861_cf2e,
            0xe18b,
            0x4834,
            [0xa9, 0xf5, 0xb4, 0xa4, 0xe6, 0xef, 0xb4, 0xcf],
        ),
    );
    assert!(std::ptr::eq(older, newer));
}

/// Case 8.6.9 in part: the networking area answers at its provider's own
/// id too; the port's change registrations give tokens; the security
/// information of a UTF-16 address completes unreachable.
#[test]
fn networking_area() {
    type Security = unsafe extern "system" fn(*const Object, *const u16, *mut AsyncBlock) -> i32;
    let networking = area(NETWORKING, NETWORKING);
    let newer = area(
        NETWORKING,
        (
            0xbf23_46b2,
            0x39af,
            0x4658,
            [0xb5, 0xea, 0x44, 0x71, 0x3c, 0x7e, 0x83, 0xb3],
        ),
    );
    assert!(std::ptr::eq(networking, newer));
    registers(networking, 0x30);
    registers(networking, 0x80);
    let security: Security = slot(networking, 0x58);
    let address = wide("https://example.com/");
    let mut block = AsyncBlock::blank();
    assert_eq!(
        unsafe { security(networking, address.as_ptr(), &raw mut block) },
        S_OK
    );
    let status = unsafe { super::calls::status(std::ptr::null(), &raw mut block, 1) };
    assert_eq!(status, 0x8007_04CF_u32.cast_signed());
}

/// The store's report of a consumable's fulfilment fails as the store is
/// out of reach.
#[test]
fn store_fulfilment() {
    type Fulfil = unsafe extern "system" fn(
        *const Object,
        *const c_void,
        *const c_char,
        u32,
        *const c_void,
        *mut AsyncBlock,
    ) -> i32;
    let store = area(
        (
            0x0dd1_12ac,
            0x7c24,
            0x448c,
            [0xb9, 0x2b, 0x39, 0x60, 0xfb, 0x5b, 0xd3, 0x0c],
        ),
        (
            0xb09d_803c,
            0x2414,
            0x4a05,
            [0x82, 0xc6, 0x66, 0xdf, 0xdc, 0x9e, 0x9a, 0x44],
        ),
    );
    let fulfil: Fulfil = slot(store, 0x118);
    let mut block = AsyncBlock::blank();
    let none = std::ptr::null();
    assert_eq!(
        unsafe {
            fulfil(
                store,
                none,
                c"9NBLGGH4R315".as_ptr(),
                1,
                none,
                &raw mut block,
            )
        },
        S_OK
    );
    let status = unsafe { super::calls::status(std::ptr::null(), &raw mut block, 1) };
    assert_eq!(status, 0x8924_5301_u32.cast_signed());
}

/// Case 8.6.1: the runtime DLL as the title's stub finds it: a pseudo
/// handle from `LoadLibraryExA` with the System32 flag, its six exports by
/// name and nothing else, by name or ordinal; `InitializeApiImplEx`
/// succeeds; an unknown area leaves the out value as it was; the handle
/// frees; `kernel32.dll` still comes from Windows.
#[test]
fn the_stub_path() {
    use crate::kernel::modules::{free_library, get_proc_address, load_library_ex_a};
    type InitializeEx = unsafe extern "system" fn(u64, u64, u64) -> i32;
    type Query = unsafe extern "system" fn(*const Guid, *const Guid, *mut *const Object) -> i32;
    let none = windows::Win32::Foundation::HANDLE::default();
    let handle = unsafe { load_library_ex_a(c"xgameruntime.dll".as_ptr(), none, 0x800) };
    assert_ne!(handle, 0);
    for name in [
        c"InitializeApiImpl",
        c"InitializeApiImplEx",
        c"InitializeApiImplEx2",
        c"QueryApiImpl",
        c"UninitializeApiImpl",
        c"XErrorReport",
    ] {
        assert_ne!(
            unsafe { get_proc_address(handle, name.as_ptr()) },
            0,
            "{name:?}"
        );
    }
    assert_eq!(unsafe { get_proc_address(handle, c"Unknown".as_ptr()) }, 0);
    let ordinal = std::ptr::without_provenance::<c_char>(1);
    assert_eq!(unsafe { get_proc_address(handle, ordinal) }, 0);
    let address = unsafe { get_proc_address(handle, c"InitializeApiImplEx".as_ptr()) };
    let initialize = unsafe { std::mem::transmute::<usize, InitializeEx>(address) };
    assert_eq!(unsafe { initialize(1, 2, 2) }, S_OK);
    let address = unsafe { get_proc_address(handle, c"QueryApiImpl".as_ptr()) };
    let query = unsafe { std::mem::transmute::<usize, Query>(address) };
    let unknown = Guid::new(1, 2, 3, [4; 8]);
    let preset = std::ptr::without_provenance::<Object>(0x77);
    let mut out = preset;
    let refused = unsafe { query(&raw const unknown, &raw const unknown, &raw mut out) };
    assert_eq!(refused, NOT_SUPPORTED);
    assert_eq!(out, preset);
    assert_eq!(unsafe { free_library(handle) }, 1);
    let kernel = unsafe { crate::kernel::modules::load_library_w(wide("kernel32.dll").as_ptr()) };
    assert_ne!(kernel, 0);
    assert_ne!(
        unsafe { get_proc_address(kernel, c"GetTickCount".as_ptr()) },
        0
    );
}
