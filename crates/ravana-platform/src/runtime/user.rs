//! The user area: one offline local user, signed in, never a guest, an
//! adult with every privilege. Calls that need the online services, such
//! as tokens for them, fail as they do on a console that is offline.

use std::ffi::{CStr, c_char, c_void};

use super::calls::{self, AsyncBlock, Payload};
use super::{
    Interface, Methods, Object, add_ref, identity, methods, missing, put, put_text, token,
};
use crate::com::{E_INVALIDARG, Guid};

/// The area's provider, which is also the interface id the game asks for.
const PROVIDER: Guid = Guid::new(
    0x01ac_d177,
    0x91f9,
    0x4763,
    [0xa3, 0x8e, 0xcc, 0xbb, 0x55, 0xce, 0x32, 0xe0],
);

/// The area's interface id in the table both ids share.
const IID: Guid = Guid::new(
    0xeb9b_f948,
    0x18dc,
    0x4d82,
    [0xbb, 0xcc, 0x40, 0xe0, 0xa8, 0x09, 0xc4, 0xc0],
);

/// The devices area's provider.
const DEVICES_PROVIDER: Guid = Guid::new(
    0x7d82_4997,
    0x10dc,
    0x45ab,
    [0x86, 0xb7, 0x27, 0x37, 0x76, 0x7c, 0x0b, 0xf1],
);

/// The devices area's interface id.
const DEVICES_IID: Guid = Guid::new(
    0x0cc6_a956,
    0xe7e1,
    0x4fdf,
    [0x93, 0x41, 0x9d, 0x5d, 0xa6, 0x49, 0xeb, 0xc8],
);

/// The interface for reading a gamertag.
const GAMERTAG_IID: Guid = Guid::new(
    0xcef4_fac0,
    0x7676,
    0x4a94,
    [0xa1, 0x19, 0x4c, 0x43, 0xf9, 0xeb, 0x5b, 0x74],
);

/// `E_GAMEUSER_USER_NOT_FOUND`.
const USER_NOT_FOUND: i32 = 0x8924_5104_u32.cast_signed();

/// `E_GAMEUSER_FAILED_TO_GET_TOKEN`: tokens come from the online services.
const FAILED_TO_GET_TOKEN: i32 = 0x8924_5111_u32.cast_signed();

/// The user's id, the one the player's saves are kept under.
pub const XUID: u64 = 0x0009_0000_0000_0001;

/// The user's local id.
const LOCAL_ID: u64 = 1;

/// The gamertag of a user who names none.
const GAMERTAG: &str = "Player";

/// The longest gamertag, in characters.
const GAMERTAG_MOST: usize = 15;

/// `XUserGamertagComponent::ModernSuffix`: the user's gamertag has none.
const MODERN_SUFFIX: u32 = 2;

/// `XUserState::SignedIn`.
const SIGNED_IN: u32 = 0;

/// `XUserAgeGroup::Adult`.
const ADULT: u32 = 3;

/// The byte whose address is every handle to the user.
static USER: u8 = 0;

/// The identity of user additions.
static ADD: u8 = 0;

/// The identity of privilege resolutions.
static RESOLVE: u8 = 0;

/// The identity of token requests.
static TOKEN: u8 = 0;

/// The user's handle.
fn user() -> *const c_void {
    (&raw const USER).cast()
}

/// `XUserDuplicateHandle(user, handle out)`.
///
/// # Safety
///
/// `out` is null or room for a handle.
unsafe extern "system" fn duplicate(
    _this: *const Object,
    handle: *const c_void,
    out: *mut *const c_void,
) -> i32 {
    if handle != user() {
        return E_INVALIDARG;
    }
    unsafe { put(out, user()) }
}

/// `XUserCloseHandle(user)`: the user stays.
extern "system" fn close(_this: *const Object, _handle: *const c_void) {}

/// `XUserCompare(first, second)`: 0 for the same user, else 1.
extern "system" fn compare(
    _this: *const Object,
    first: *const c_void,
    second: *const c_void,
) -> i32 {
    i32::from(first != second)
}

/// The gamertag `asked` gives: its ASCII letters, digits and spaces, at
/// most 15, trimmed; `Player` when nothing is left.
fn gamertag_of(asked: &str) -> String {
    let kept: String = asked
        .chars()
        .filter(|character| character.is_ascii_alphanumeric() || *character == ' ')
        .take(GAMERTAG_MOST)
        .collect();
    let trimmed = kept.trim();
    if trimmed.is_empty() {
        String::from(GAMERTAG)
    } else {
        trimmed.to_owned()
    }
}

/// The user's gamertag: `RAVANA_GAMERTAG` as [`gamertag_of`] keeps it,
/// read once.
fn user_gamertag() -> &'static str {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NAME.get_or_init(|| gamertag_of(&std::env::var("RAVANA_GAMERTAG").unwrap_or_default()))
}

/// `XUserGetMaxUsers(count out)`.
///
/// # Safety
///
/// `out` is null or room for a count.
unsafe extern "system" fn max_users(_this: *const Object, out: *mut u32) -> i32 {
    unsafe { put(out, 1) }
}

/// `XUserAddAsync(options, block)`: whatever the options, the user signs
/// in at once, silently.
///
/// # Safety
///
/// `block` is null or an async block.
unsafe extern "system" fn add_async(
    _this: *const Object,
    options: u32,
    block: *mut AsyncBlock,
) -> i32 {
    tracing::info!(target: "runtime", options, "the game signed in its user, offline");
    calls::finish(block, identity(&ADD), Ok(calls::payload(&user())))
}

/// `XUserAddResult(block, user out)`.
///
/// # Safety
///
/// `block` is null or an async block; `out` is null or room for a handle.
unsafe extern "system" fn add_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut *const c_void,
) -> i32 {
    unsafe { calls::take(block, identity(&ADD), out) }
}

/// `XUserGetLocalId(user, id out)`.
///
/// # Safety
///
/// `out` is null or room for an id.
unsafe extern "system" fn local_id(
    _this: *const Object,
    _handle: *const c_void,
    out: *mut u64,
) -> i32 {
    unsafe { put(out, LOCAL_ID) }
}

/// `XUserFindUserByLocalId(id, user out)`.
///
/// # Safety
///
/// `out` is null or room for a handle.
unsafe extern "system" fn find_by_local_id(
    _this: *const Object,
    id: u64,
    out: *mut *const c_void,
) -> i32 {
    if id != LOCAL_ID {
        return USER_NOT_FOUND;
    }
    unsafe { put(out, user()) }
}

/// `XUserGetId(user, id out)`.
///
/// # Safety
///
/// `out` is null or room for an id.
unsafe extern "system" fn id(_this: *const Object, _handle: *const c_void, out: *mut u64) -> i32 {
    unsafe { put(out, XUID) }
}

/// `XUserFindUserById(id, user out)`.
///
/// # Safety
///
/// `out` is null or room for a handle.
unsafe extern "system" fn find_by_id(
    _this: *const Object,
    id: u64,
    out: *mut *const c_void,
) -> i32 {
    if id != XUID {
        return USER_NOT_FOUND;
    }
    unsafe { put(out, user()) }
}

/// `XUserGetIsGuest(user, guest out)`.
///
/// # Safety
///
/// `out` is null or room for a flag.
unsafe extern "system" fn is_guest(
    _this: *const Object,
    _handle: *const c_void,
    out: *mut bool,
) -> i32 {
    unsafe { put(out, false) }
}

/// `XUserGetState(user, state out)`.
///
/// # Safety
///
/// `out` is null or room for a state.
unsafe extern "system" fn state(
    _this: *const Object,
    _handle: *const c_void,
    out: *mut u32,
) -> i32 {
    unsafe { put(out, SIGNED_IN) }
}

/// `XUserGetGamertag(user, component, size, buffer, used out)`: the modern
/// suffix is empty, and every other component the gamertag itself.
///
/// # Safety
///
/// `buffer` is null or `size` bytes; `used` is null or room for a size.
unsafe extern "system" fn gamertag(
    _this: *const Object,
    _handle: *const c_void,
    component: u32,
    size: usize,
    buffer: *mut u8,
    used: *mut usize,
) -> i32 {
    let text = if component == MODERN_SUFFIX {
        ""
    } else {
        user_gamertag()
    };
    unsafe { put_text(text, size, buffer, used) }
}

/// `XUserGetAgeGroup(user, group out)`.
///
/// # Safety
///
/// `out` is null or room for a group.
unsafe extern "system" fn age_group(
    _this: *const Object,
    _handle: *const c_void,
    out: *mut u32,
) -> i32 {
    unsafe { put(out, ADULT) }
}

/// `XUserCheckPrivilege(user, options, privilege, has out, reason out)`:
/// every privilege is the user's.
///
/// # Safety
///
/// `has` and `reason` are null or room for their values.
unsafe extern "system" fn check_privilege(
    _this: *const Object,
    _handle: *const c_void,
    _options: u32,
    _privilege: u32,
    has: *mut bool,
    reason: *mut u32,
) -> i32 {
    if !reason.is_null() {
        unsafe { reason.write_unaligned(0) };
    }
    unsafe { put(has, true) }
}

/// `XUserResolvePrivilegeWithUiAsync(user, options, privilege, block)`:
/// there is nothing to resolve.
///
/// # Safety
///
/// `block` is null or an async block.
unsafe extern "system" fn resolve_privilege_async(
    _this: *const Object,
    _handle: *const c_void,
    _options: u32,
    _privilege: u32,
    block: *mut AsyncBlock,
) -> i32 {
    calls::finish(block, identity(&RESOLVE), Ok(Payload::default()))
}

/// `XUserResolvePrivilegeWithUiResult(block)`.
///
/// # Safety
///
/// `block` is null or an async block.
unsafe extern "system" fn resolve_result(_this: *const Object, block: *mut AsyncBlock) -> i32 {
    unsafe { calls::take(block, identity(&RESOLVE), std::ptr::null_mut::<()>()) }
}

/// `XUserGetTokenAndSignatureAsync(user, options, method, url, header
/// count, headers, body size, body, block)`: fails, as tokens come from
/// the online services.
///
/// # Safety
///
/// `url` is null or a NUL-terminated string; `block` is null or an async
/// block.
unsafe extern "system" fn token_async(
    _this: *const Object,
    _handle: *const c_void,
    _options: u32,
    _method: *const c_char,
    url: *const c_char,
    _header_count: usize,
    _headers: *const c_void,
    _body_size: usize,
    _body: *const c_void,
    block: *mut AsyncBlock,
) -> i32 {
    if !url.is_null() {
        let url = unsafe { CStr::from_ptr(url) }.to_string_lossy();
        tracing::debug!(target: "runtime", %url, "a token for the online services was refused");
    }
    calls::finish(block, identity(&TOKEN), Err(FAILED_TO_GET_TOKEN))
}

/// `XUserGetTokenAndSignatureResultSize(block, size out)`.
///
/// # Safety
///
/// `block` is null or an async block; `out` is null or room for a size.
unsafe extern "system" fn token_size(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut usize,
) -> i32 {
    unsafe { calls::result_size(std::ptr::null(), block, out) }
}

/// `XUserGetTokenAndSignatureResult(block, size, buffer, data out, used
/// out)`.
///
/// # Safety
///
/// `block` is null or an async block; `buffer` is null or `size` bytes;
/// `used` is null or room for a size.
unsafe extern "system" fn token_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    size: usize,
    buffer: *mut c_void,
    _data: *mut *const c_void,
    used: *mut usize,
) -> i32 {
    let identity = std::ptr::without_provenance(identity(&TOKEN));
    unsafe { calls::result(std::ptr::null(), block, identity, size, buffer, used) }
}

/// `XUserRegisterForChangeEvent(queue, context, callback, token out)`: the
/// user never changes, so the callback never runs.
///
/// # Safety
///
/// `out` is null or room for a token.
unsafe extern "system" fn register_changes(
    _this: *const Object,
    _queue: *const c_void,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> i32 {
    unsafe { put(out, token()) }
}

/// `XUserUnregisterForChangeEvent(token, wait)`.
extern "system" fn unregister_changes(_this: *const Object, _token: u64, _wait: u8) -> bool {
    true
}

/// `XUserFindForDevice(device, user out)`: no device belongs to the user.
extern "system" fn find_for_device(
    _this: *const Object,
    _device: *const c_void,
    _out: *mut *const c_void,
) -> i32 {
    USER_NOT_FOUND
}

/// The user area's methods.
static METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    duplicate as *const (),
    close as *const (),
    compare as *const (),
    max_users as *const (),
    add_async as *const (),
    add_result as *const (),
    local_id as *const (),
    find_by_local_id as *const (),
    id as *const (),
    find_by_id as *const (),
    is_guest as *const (),
    state as *const (),
    gamertag as *const (),
    missing::<16> as *const (),
    missing::<17> as *const (),
    missing::<18> as *const (),
    age_group as *const (),
    check_privilege as *const (),
    resolve_privilege_async as *const (),
    resolve_result as *const (),
    token_async as *const (),
    token_size as *const (),
    token_result as *const (),
    missing::<26> as *const (),
    missing::<27> as *const (),
    missing::<28> as *const (),
    missing::<29> as *const (),
    missing::<30> as *const (),
    missing::<31> as *const (),
    missing::<32> as *const (),
    register_changes as *const (),
    unregister_changes as *const (),
]);

/// The gamertag interface's methods.
static GAMERTAG_METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    gamertag as *const (),
]);

/// The devices area's methods.
static DEVICES_METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    find_for_device as *const (),
    register_changes as *const (),
    unregister_changes as *const (),
]);

/// The devices area's object.
static DEVICES_OBJECT: Object = Object::new("user devices", &DEVICES_METHODS);

/// The user area's object.
static OBJECT: Object = Object::new("user", &METHODS);

/// The gamertag interface's object.
static GAMERTAG_OBJECT: Object = Object::new("user gamertag", &GAMERTAG_METHODS);

/// The area's interfaces.
pub(super) static INTERFACES: &[Interface] = &[
    (PROVIDER, IID, &OBJECT),
    (PROVIDER, PROVIDER, &OBJECT),
    (PROVIDER, GAMERTAG_IID, &GAMERTAG_OBJECT),
    (DEVICES_PROVIDER, DEVICES_IID, &DEVICES_OBJECT),
];

#[cfg(test)]
mod tests {
    use super::super::calls::AsyncBlock;
    use super::{
        FAILED_TO_GET_TOKEN, USER_NOT_FOUND, XUID, add_async, add_result, check_privilege, compare,
        find_by_id, find_by_local_id, gamertag, gamertag_of, resolve_privilege_async,
        resolve_result, token_async, token_result, token_size, user,
    };
    use crate::com::S_OK;

    /// Adding the user completes at once with its handle, which its ids
    /// find.
    #[test]
    fn the_user_signs_in() {
        let this = std::ptr::null();
        let mut block = AsyncBlock::blank();
        let block = &raw mut block;
        assert_eq!(unsafe { add_async(this, 0, block) }, S_OK);
        let mut handle = std::ptr::null();
        assert_eq!(unsafe { add_result(this, block, &raw mut handle) }, S_OK);
        assert_eq!(handle, user());
        let mut found = std::ptr::null();
        assert_eq!(unsafe { find_by_id(this, XUID, &raw mut found) }, S_OK);
        assert_eq!(compare(this, handle, found), 0);
        assert_eq!(
            unsafe { find_by_local_id(this, 7, &raw mut found) },
            USER_NOT_FOUND
        );
    }

    /// `RAVANA_GAMERTAG` keeps its ASCII letters, digits and spaces, at
    /// most 15, trimmed; nothing left gives `Player`.
    #[test]
    fn gamertags_are_kept_plain() {
        assert_eq!(gamertag_of(""), "Player");
        assert_eq!(gamertag_of("  !!  "), "Player");
        assert_eq!(gamertag_of(" Ab_c!d 12 "), "Abcd 12");
        assert_eq!(gamertag_of("abcdefghij klmnopq"), "abcdefghij klmn");
        assert_eq!(gamertag_of("étoile"), "toile");
    }

    /// Two handles to the same user compare 0, any other pair 1.
    #[test]
    fn compare_is_zero_or_one() {
        let this = std::ptr::null();
        let other = std::ptr::dangling::<std::ffi::c_void>();
        assert_eq!(compare(this, user(), user()), 0);
        assert_eq!(compare(this, user(), other), 1);
        assert_eq!(compare(this, other, user()), 1);
    }

    /// The gamertag has no suffix; every privilege is granted, nothing
    /// needs resolving, and tokens fail offline.
    #[test]
    fn privileges_and_tokens() {
        let this = std::ptr::null();
        let mut name = [0xff_u8; 16];
        let mut used = 0;
        assert_eq!(
            unsafe { gamertag(this, user(), 0, 16, name.as_mut_ptr(), &raw mut used) },
            S_OK
        );
        assert_eq!(&name[..used], b"Player\0");
        assert_eq!(
            unsafe { gamertag(this, user(), 2, 16, name.as_mut_ptr(), &raw mut used) },
            S_OK
        );
        assert_eq!(used, 1);
        let (mut has, mut reason) = (false, 9_u32);
        assert_eq!(
            unsafe { check_privilege(this, user(), 0, 254, &raw mut has, &raw mut reason) },
            S_OK
        );
        assert!(has && reason == 0);
        let mut block = AsyncBlock::blank();
        let block = &raw mut block;
        assert_eq!(
            unsafe { resolve_privilege_async(this, user(), 0, 254, block) },
            S_OK
        );
        assert_eq!(unsafe { resolve_result(this, block) }, S_OK);
        let mut request = AsyncBlock::blank();
        let request = &raw mut request;
        let null = std::ptr::null::<std::ffi::c_void>();
        assert_eq!(
            unsafe {
                token_async(
                    this,
                    user(),
                    0,
                    null.cast(),
                    null.cast(),
                    0,
                    null,
                    0,
                    null,
                    request,
                )
            },
            S_OK
        );
        let mut size = 0;
        assert_eq!(
            unsafe { token_size(this, request, &raw mut size) },
            FAILED_TO_GET_TOKEN
        );
        let none = std::ptr::null_mut();
        assert_eq!(
            unsafe { token_result(this, request, 0, none, none.cast(), none.cast()) },
            FAILED_TO_GET_TOKEN
        );
    }
}
