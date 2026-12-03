//! The store area, as an offline console answers it: the game's own
//! licence is local and active, a full copy owned outright; the player owns
//! no add-ons; and whatever needs the store service, such as the catalog,
//! purchases, consumables, updates and the player's store ids, fails with
//! the store's network error.

use std::ffi::{c_char, c_void};

use super::calls::{self, AsyncBlock};
use super::{
    Interface, Methods, Object, add_ref, identity, methods, missing, package, put, put_text, text,
    title, token,
};
use crate::com::{E_INVALIDARG, Guid, S_OK};

/// The area's provider.
const PROVIDER: Guid = Guid::new(
    0x0dd1_12ac,
    0x7c24,
    0x448c,
    [0xb9, 0x2b, 0x39, 0x60, 0xfb, 0x5b, 0xd3, 0x0c],
);

/// The area's interface id.
const IID: Guid = Guid::new(
    0xb09d_803c,
    0x2414,
    0x4a05,
    [0x82, 0xc6, 0x66, 0xdf, 0xdc, 0x9e, 0x9a, 0x44],
);

/// The interface id the game asks for durables' licences through: the same
/// methods.
const DURABLES_IID: Guid = Guid::new(
    0x2d42_fea5,
    0xe71d,
    0x4b76,
    [0x97, 0xcd, 0xc5, 0x0a, 0xfb, 0xb3, 0xae, 0x5d],
);

/// `E_GAMESTORE_NETWORK_ERROR`: the store service is out of reach.
const NETWORK_ERROR: i32 = 0x8924_5301_u32.cast_signed();

/// `E_ILLEGAL_METHOD_CALL`: there is no next page.
const NO_NEXT_PAGE: i32 = 0x8000_000E_u32.cast_signed();

/// The byte whose address is every store context: they hold nothing.
static CONTEXT: u8 = 0;

/// The byte whose address is every product query: they are all empty.
static QUERY: u8 = 0;

/// The byte whose address is a valid licence.
static VALID: u8 = 0;

/// The byte whose address is a licence that is not valid.
static INVALID: u8 = 0;

/// The identity of calls that fail offline.
static OFFLINE: u8 = 0;

/// The identity of product queries.
static QUERY_CALL: u8 = 0;

/// The identity of licence requests.
static LICENSE: u8 = 0;

/// The identity of game licence queries.
static GAME_LICENSE: u8 = 0;

/// `XStoreGameLicense`.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GameLicense {
    /// The SKU's store id, NUL-terminated.
    sku_store_id: [u8; 18],
    /// Whether the licence is active.
    is_active: bool,
    /// Whether a trial the player owns.
    is_trial_owned_by_this_user: bool,
    /// Whether a disc's licence.
    is_disc_license: bool,
    /// Whether a trial.
    is_trial: bool,
    /// A trial's seconds left.
    trial_seconds_remaining: u32,
    /// A trial's id, NUL-terminated.
    trial_unique_id: [u8; 64],
    /// When it expires; never.
    expiration: i64,
}

/// The address of `marker` as a handle.
fn handle(marker: &'static u8) -> *const c_void {
    std::ptr::from_ref(marker).cast()
}

/// Ends `block`'s call with the store's network error.
fn offline(block: *mut AsyncBlock, what: &str) -> i32 {
    tracing::info!(target: "runtime", what, "a store request needs the store service; Ravana stays offline");
    calls::finish(block, identity(&OFFLINE), Err(NETWORK_ERROR))
}

/// The game's licence: full, active, without expiry, for the SKU the
/// store gives a game first (`<store id>/0010`).
fn game_license() -> GameLicense {
    let mut sku = [0_u8; 18];
    let store_id = title::store_id();
    let store_id = store_id.as_str();
    let id = format!("{store_id}/0010");
    let length = id.len().min(sku.len() - 1);
    sku[..length].copy_from_slice(&id.as_bytes()[..length]);
    GameLicense {
        sku_store_id: sku,
        is_active: true,
        is_trial_owned_by_this_user: false,
        is_disc_license: false,
        is_trial: false,
        trial_seconds_remaining: 0,
        trial_unique_id: [0; 64],
        expiration: 0,
    }
}

/// The status of a call whose result has no data of its own: the result
/// functions of calls that fail offline.
///
/// # Safety
///
/// `block` is null or an async block.
unsafe extern "system" fn status(_this: *const Object, block: *mut AsyncBlock) -> i32 {
    unsafe { calls::status(std::ptr::null(), block, 0) }
}

/// A result function with one more argument, answered by the call's status.
///
/// # Safety
///
/// `block` is null or an async block.
unsafe extern "system" fn status_of_one(
    _this: *const Object,
    block: *mut AsyncBlock,
    _out: *mut c_void,
) -> i32 {
    unsafe { calls::status(std::ptr::null(), block, 0) }
}

/// A result function with two more arguments, answered by the call's
/// status.
///
/// # Safety
///
/// `block` is null or an async block.
unsafe extern "system" fn status_of_two(
    _this: *const Object,
    block: *mut AsyncBlock,
    _size: usize,
    _out: *mut c_void,
) -> i32 {
    unsafe { calls::status(std::ptr::null(), block, 0) }
}

/// `XStoreCreateContext(user, context out)`.
///
/// # Safety
///
/// `out` is null or room for a handle.
unsafe extern "system" fn create_context(
    _this: *const Object,
    _user: *const c_void,
    out: *mut *const c_void,
) -> i32 {
    unsafe { put(out, handle(&CONTEXT)) }
}

/// Closing a context, a product query or a licence: they hold nothing.
extern "system" fn close(_this: *const Object, _handle: *const c_void) {}

/// `XStoreQueryAssociatedProductsAsync(context, kinds, page size, block)`:
/// the catalog needs the store service.
extern "system" fn associated_products_async(
    _this: *const Object,
    _context: *const c_void,
    _kinds: u32,
    _page: u32,
    block: *mut AsyncBlock,
) -> i32 {
    offline(block, "associated products")
}

/// `XStoreQueryEntitledProductsAsync(context, kinds, page size, block)`:
/// the player owns no add-ons, so the query is empty.
extern "system" fn entitled_products_async(
    _this: *const Object,
    _context: *const c_void,
    _kinds: u32,
    _page: u32,
    block: *mut AsyncBlock,
) -> i32 {
    calls::finish(
        block,
        identity(&QUERY_CALL),
        Ok(calls::payload(&handle(&QUERY))),
    )
}

/// The result of a product query: `(block, query out)`.
///
/// # Safety
///
/// `block` is null or an async block; `out` is null or room for a handle.
unsafe extern "system" fn query_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut *const c_void,
) -> i32 {
    unsafe { calls::take(block, identity(&QUERY_CALL), out) }
}

/// `XStoreEnumerateProductsQuery(query, context, callback)`: empty, so the
/// callback never runs.
extern "system" fn enumerate_products(
    _this: *const Object,
    _query: *const c_void,
    _context: *mut c_void,
    _callback: *const c_void,
) -> i32 {
    S_OK
}

/// `XStoreProductsQueryHasMorePages(query)`.
extern "system" fn has_more_pages(_this: *const Object, _query: *const c_void) -> bool {
    false
}

/// `XStoreProductsQueryNextPageAsync(query, block)`: there is none.
extern "system" fn next_page_async(
    _this: *const Object,
    _query: *const c_void,
    block: *mut AsyncBlock,
) -> i32 {
    calls::finish(block, identity(&QUERY_CALL), Err(NO_NEXT_PAGE))
}

/// Ends `block`'s call with a licence: valid when `owned`.
fn license(owned: bool, block: *mut AsyncBlock) -> i32 {
    let license = handle(if owned { &VALID } else { &INVALID });
    calls::finish(block, identity(&LICENSE), Ok(calls::payload(&license)))
}

/// `XStoreAcquireLicenseForPackageAsync(context, package, block)`: only
/// the game's own package is installed, so only its licence is valid.
///
/// # Safety
///
/// `package` is null or a NUL-terminated string; `block` is null or an
/// async block.
unsafe extern "system" fn license_for_package_async(
    _this: *const Object,
    _context: *const c_void,
    id: *const c_char,
    block: *mut AsyncBlock,
) -> i32 {
    let ours = unsafe { text(id) }.is_some_and(|id| package::is_identifier(&id));
    license(ours, block)
}

/// `XStoreAcquireLicenseForDurablesAsync(context, store id, block)`: the
/// player owns no durables.
extern "system" fn license_for_durables_async(
    _this: *const Object,
    _context: *const c_void,
    _store_id: *const c_char,
    block: *mut AsyncBlock,
) -> i32 {
    license(false, block)
}

/// The result of a licence request: `(block, licence out)`.
///
/// # Safety
///
/// `block` is null or an async block; `out` is null or room for a handle.
unsafe extern "system" fn license_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut *const c_void,
) -> i32 {
    unsafe { calls::take(block, identity(&LICENSE), out) }
}

/// `XStoreIsLicenseValid(licence)`.
extern "system" fn is_license_valid(_this: *const Object, license: *const c_void) -> bool {
    license == handle(&VALID)
}

/// `XStoreQueryGameLicenseAsync(context, block)`.
extern "system" fn game_license_async(
    _this: *const Object,
    _context: *const c_void,
    block: *mut AsyncBlock,
) -> i32 {
    calls::finish(
        block,
        identity(&GAME_LICENSE),
        Ok(calls::payload(&game_license())),
    )
}

/// `XStoreQueryGameLicenseResult(block, licence out)`.
///
/// # Safety
///
/// `block` is null or an async block; `out` is null or room for the
/// licence.
unsafe extern "system" fn game_license_result(
    _this: *const Object,
    block: *mut AsyncBlock,
    out: *mut GameLicense,
) -> i32 {
    unsafe { calls::take(block, identity(&GAME_LICENSE), out) }
}

/// `XStoreQueryConsumableBalanceRemainingAsync(context, store id, block)`.
extern "system" fn consumable_balance_async(
    _this: *const Object,
    _context: *const c_void,
    _store_id: *const c_char,
    block: *mut AsyncBlock,
) -> i32 {
    offline(block, "consumable balance")
}

/// `XStoreReportConsumableFulfillmentAsync(context, store id, quantity,
/// tracking id, block)`.
extern "system" fn consumable_fulfil_async(
    _this: *const Object,
    _context: *const c_void,
    _store_id: *const c_char,
    _quantity: u32,
    _tracking: *const c_void,
    block: *mut AsyncBlock,
) -> i32 {
    offline(block, "consumable fulfilment")
}

/// `XStoreGetUserCollectionsIdAsync` and `XStoreGetUserPurchaseIdAsync`
/// `(context, ticket, publisher user id, block)`.
extern "system" fn user_id_async(
    _this: *const Object,
    _context: *const c_void,
    _ticket: *const c_char,
    _publisher_user_id: *const c_char,
    block: *mut AsyncBlock,
) -> i32 {
    offline(block, "the player's store id")
}

/// `XStoreShowPurchaseUIAsync(context, store id, name, extended data,
/// block)`.
extern "system" fn purchase_ui_async(
    _this: *const Object,
    _context: *const c_void,
    _store_id: *const c_char,
    _name: *const c_char,
    _data: *const c_char,
    block: *mut AsyncBlock,
) -> i32 {
    offline(block, "purchase page")
}

/// `XStoreShowRedeemTokenUIAsync(context, token, allowed store ids,
/// count, no codes from files, block)`.
extern "system" fn redeem_ui_async(
    _this: *const Object,
    _context: *const c_void,
    _token: *const c_char,
    _allowed: *const *const c_char,
    _count: usize,
    _no_files: u8,
    block: *mut AsyncBlock,
) -> i32 {
    offline(block, "redeem page")
}

/// `XStoreQueryGameAndDlcPackageUpdatesAsync(context, block)`.
extern "system" fn updates_async(
    _this: *const Object,
    _context: *const c_void,
    block: *mut AsyncBlock,
) -> i32 {
    offline(block, "update check")
}

/// `XStoreDownloadAndInstallPackageUpdatesAsync` and
/// `XStoreDownloadAndInstallPackagesAsync(context, ids, count, block)`.
extern "system" fn install_async(
    _this: *const Object,
    _context: *const c_void,
    _ids: *const *const c_char,
    _count: usize,
    block: *mut AsyncBlock,
) -> i32 {
    offline(block, "download")
}

/// `XStoreQueryPackageIdentifier(store id, size, identifier out)`: the
/// game's own package by its store id; any other store id is
/// `E_INVALIDARG`, the documented answer.
///
/// # Safety
///
/// `store_id` is null or a NUL-terminated string; `buffer` is null or
/// `size` bytes.
unsafe extern "system" fn package_identifier(
    _this: *const Object,
    store_id: *const c_char,
    size: usize,
    buffer: *mut u8,
) -> i32 {
    let ours = Some(title::store_id()).filter(|id| !id.is_empty());
    let ours = ours.as_deref();
    let asked = unsafe { text(store_id) };
    if ours.is_none_or(str::is_empty) || asked.as_deref() != ours {
        return E_INVALIDARG;
    }
    unsafe { put_text(&package::identifier(), size, buffer, std::ptr::null_mut()) }
}

/// `XStoreRegisterGameLicenseChanged` and
/// `XStoreRegisterPackageLicenseLost(handle, queue, context, callback,
/// token out)`: licences never change offline, so the callback never runs.
///
/// # Safety
///
/// `out` is null or room for a token.
unsafe extern "system" fn register(
    _this: *const Object,
    _handle: *const c_void,
    _queue: *const c_void,
    _context: *mut c_void,
    _callback: *const c_void,
    out: *mut u64,
) -> i32 {
    unsafe { put(out, token()) }
}

/// Unregistering either: `(handle, token, wait)`.
extern "system" fn unregister(
    _this: *const Object,
    _handle: *const c_void,
    _token: u64,
    _wait: u8,
) -> bool {
    true
}

/// `XStoreShowProductPageUIAsync(context, store id, block)`.
extern "system" fn product_page_ui_async(
    _this: *const Object,
    _context: *const c_void,
    _store_id: *const c_char,
    block: *mut AsyncBlock,
) -> i32 {
    offline(block, "product page")
}

/// The area's methods.
static METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    create_context as *const (),
    close as *const (),
    associated_products_async as *const (),
    query_result as *const (),
    missing::<7> as *const (),
    query_result as *const (),
    entitled_products_async as *const (),
    query_result as *const (),
    missing::<11> as *const (),
    query_result as *const (),
    missing::<13> as *const (),
    query_result as *const (),
    enumerate_products as *const (),
    has_more_pages as *const (),
    next_page_async as *const (),
    query_result as *const (),
    close as *const (),
    license_for_package_async as *const (),
    license_result as *const (),
    is_license_valid as *const (),
    close as *const (),
    missing::<24> as *const (),
    status_of_one as *const (),
    missing::<26> as *const (),
    status_of_one as *const (),
    game_license_async as *const (),
    game_license_result as *const (),
    missing::<30> as *const (),
    missing::<31> as *const (),
    missing::<32> as *const (),
    consumable_balance_async as *const (),
    status_of_one as *const (),
    consumable_fulfil_async as *const (),
    status_of_one as *const (),
    user_id_async as *const (),
    status_of_one as *const (),
    status_of_two as *const (),
    user_id_async as *const (),
    status_of_one as *const (),
    status_of_two as *const (),
    missing::<43> as *const (),
    missing::<44> as *const (),
    missing::<45> as *const (),
    missing::<46> as *const (),
    missing::<47> as *const (),
    missing::<48> as *const (),
    purchase_ui_async as *const (),
    status as *const (),
    missing::<51> as *const (),
    missing::<52> as *const (),
    redeem_ui_async as *const (),
    status as *const (),
    updates_async as *const (),
    status_of_one as *const (),
    status_of_two as *const (),
    missing::<58> as *const (),
    missing::<59> as *const (),
    install_async as *const (),
    status as *const (),
    install_async as *const (),
    status_of_one as *const (),
    status_of_two as *const (),
    package_identifier as *const (),
    register as *const (),
    unregister as *const (),
    register as *const (),
    unregister as *const (),
    missing::<70> as *const (),
    license_for_durables_async as *const (),
    license_result as *const (),
    missing::<73> as *const (),
    missing::<74> as *const (),
    product_page_ui_async as *const (),
    status as *const (),
]);

/// The area's object.
static OBJECT: Object = Object::new("store", &METHODS);

/// The area's interfaces: one table answers both.
pub(super) static INTERFACES: &[Interface] =
    &[(PROVIDER, IID, &OBJECT), (PROVIDER, DURABLES_IID, &OBJECT)];

#[cfg(test)]
mod tests {
    use super::super::calls::AsyncBlock;
    use super::{
        GameLicense, NETWORK_ERROR, consumable_balance_async, entitled_products_async,
        game_license_async, game_license_result, is_license_valid, license_for_durables_async,
        license_for_package_async, license_result, package_identifier, query_result, status_of_one,
        status_of_two, user_id_async,
    };
    use crate::com::{E_INVALIDARG, S_OK};
    use crate::process::record::{self, Record};
    use crate::testing::serial;

    /// Case 8.6.5 in part: the result calls of offline calls answer the
    /// network error and leave the caller's outputs as they were; the
    /// licence of the game's own package is valid; the package identifier
    /// answers for the game's store id only.
    #[test]
    fn offline_results_and_the_own_package() {
        let _serial = serial();
        record::set_record(Record {
            title_id: 0x7952_987A,
            store_id: String::from("9NBLGGH4R315"),
            ..Record::default()
        });
        let this = std::ptr::null();
        let context = std::ptr::null();
        let mut balance = AsyncBlock::blank();
        let balance = &raw mut balance;
        assert_eq!(
            consumable_balance_async(this, context, c"9COINS".as_ptr(), balance),
            S_OK
        );
        let mut count = 7_u32;
        let counted = unsafe { status_of_one(this, balance, (&raw mut count).cast()) };
        assert_eq!((counted, count), (NETWORK_ERROR, 7));
        let mut collection = AsyncBlock::blank();
        let collection = &raw mut collection;
        assert_eq!(
            user_id_async(
                this,
                context,
                c"ticket".as_ptr(),
                c"user".as_ptr(),
                collection
            ),
            S_OK
        );
        let mut id = [3_u8; 4];
        let given = unsafe { status_of_two(this, collection, 4, id.as_mut_ptr().cast()) };
        assert_eq!((given, id), (NETWORK_ERROR, [3; 4]));
        let mut own = AsyncBlock::blank();
        let own = &raw mut own;
        let asked = unsafe { license_for_package_async(this, context, c"7952987A".as_ptr(), own) };
        assert_eq!(asked, S_OK);
        let mut license = std::ptr::null();
        assert_eq!(unsafe { license_result(this, own, &raw mut license) }, S_OK);
        assert!(is_license_valid(this, license));
        let mut identifier = [0_u8; 33];
        let found = unsafe {
            package_identifier(this, c"9NBLGGH4R315".as_ptr(), 33, identifier.as_mut_ptr())
        };
        assert_eq!(found, S_OK);
        assert_eq!(&identifier[..9], b"7952987A\0");
        let other =
            unsafe { package_identifier(this, c"9OTHER".as_ptr(), 33, identifier.as_mut_ptr()) };
        assert_eq!(other, E_INVALIDARG);
        record::set_record(Record::default());
        let none = unsafe { package_identifier(this, c"".as_ptr(), 33, identifier.as_mut_ptr()) };
        assert_eq!(none, E_INVALIDARG);
    }

    /// The game's licence is full and active; durables are not owned.
    #[test]
    fn licences() {
        let this = std::ptr::null();
        let context = std::ptr::null();
        let mut block = AsyncBlock::blank();
        let block = &raw mut block;
        assert_eq!(game_license_async(this, context, block), S_OK);
        let mut license = std::mem::MaybeUninit::<GameLicense>::zeroed();
        assert_eq!(
            unsafe { game_license_result(this, block, license.as_mut_ptr()) },
            S_OK
        );
        let license = unsafe { license.assume_init() };
        assert!(license.is_active && !license.is_trial);
        assert!(license.sku_store_id.contains(&b'/'));
        let mut durable = AsyncBlock::blank();
        let durable = &raw mut durable;
        assert_eq!(
            license_for_durables_async(this, context, c"9NONE".as_ptr(), durable),
            S_OK
        );
        let mut handle = std::ptr::null();
        assert_eq!(
            unsafe { license_result(this, durable, &raw mut handle) },
            S_OK
        );
        assert!(!is_license_valid(this, handle));
    }

    /// Owned products are none; the service is out of reach.
    #[test]
    fn products_and_the_service() {
        let this = std::ptr::null();
        let context = std::ptr::null();
        let mut block = AsyncBlock::blank();
        let block = &raw mut block;
        assert_eq!(entitled_products_async(this, context, 0, 25, block), S_OK);
        let mut query = std::ptr::null();
        assert_eq!(unsafe { query_result(this, block, &raw mut query) }, S_OK);
        assert!(!query.is_null());
        let mut balance = AsyncBlock::blank();
        let balance = &raw mut balance;
        assert_eq!(
            consumable_balance_async(this, context, c"9COINS".as_ptr(), balance),
            S_OK
        );
        assert_eq!(
            unsafe { status_of_one(this, balance, std::ptr::null_mut()) },
            NETWORK_ERROR
        );
    }
}
