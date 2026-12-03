//! The title areas: the game's own title id, read from its manifest; which
//! runtime features exist; and game events, which go nowhere offline.

use std::ffi::{CStr, c_char, c_void};

use super::{Interface, Methods, Object, add_ref, methods, missing};
use crate::com::{E_FAIL, E_POINTER, Guid, S_OK};
use crate::process::record;

/// The title area's provider.
const TITLE_PROVIDER: Guid = Guid::new(
    0x973a_344e,
    0x24bf,
    0x4d0f,
    [0x84, 0x57, 0x56, 0xc5, 0x34, 0x89, 0x2b, 0x29],
);

/// The title area's interface id.
const TITLE_IID: Guid = Guid::new(
    0x2549_f142,
    0x6419,
    0x4a06,
    [0x97, 0xb5, 0x93, 0x1a, 0xab, 0x7c, 0x2f, 0x34],
);

/// The features area's provider and interface id.
const FEATURES: Guid = Guid::new(
    0x8836_fe87,
    0xedb9,
    0x4fe3,
    [0x8d, 0xad, 0x05, 0xf0, 0xd2, 0xcd, 0x5b, 0x40],
);

/// The events area's provider and interface id.
const EVENTS: Guid = Guid::new(
    0xbbfb_dcc7,
    0xbfe7,
    0x409b,
    [0xa5, 0xca, 0xed, 0xf0, 0x54, 0x96, 0x0b, 0x4d],
);

/// Runtime features by number (`XGameRuntimeFeature`) that are offered:
/// all from 0 to 20 but threads (17); not game streaming (21).
const OFFERED: [u32; 20] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 19, 20,
];

/// The title id of the title record; `None` until the record names one.
pub fn title() -> Option<u32> {
    let id = record::record().title_id;
    (id != 0).then_some(id)
}

/// The store id of the title record; empty until the record names one.
pub fn store_id() -> String {
    record::record().store_id
}

/// `XGameGetXboxTitleId(id out)`.
///
/// # Safety
///
/// `out` is null or room for an id.
unsafe extern "system" fn title_id(_this: *const Object, out: *mut u32) -> i32 {
    if out.is_null() {
        return E_POINTER;
    }
    let Some(id) = title() else {
        return E_FAIL;
    };
    unsafe { out.write_unaligned(id) };
    S_OK
}

/// `XGameRuntimeIsFeatureAvailable(feature)`.
extern "system" fn feature_available(_this: *const Object, feature: u32) -> bool {
    OFFERED.contains(&feature)
}

/// `XGameEventWrite(user, service configuration, session, name,
/// dimensions, measurements)`: dropped, its name in the debug log.
///
/// # Safety
///
/// `name` is null or a NUL-terminated string.
unsafe extern "system" fn write_event(
    _this: *const Object,
    _user: *const c_void,
    _configuration: *const c_char,
    _session: *const c_char,
    name: *const c_char,
    _dimensions: *const c_char,
    _measurements: *const c_char,
) -> i32 {
    if !name.is_null() {
        let name = unsafe { CStr::from_ptr(name) }.to_string_lossy();
        tracing::debug!(target: "runtime", %name, "game event dropped");
    }
    S_OK
}

/// The title area's methods.
static TITLE_METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    title_id as *const (),
]);

/// The features area's methods.
static FEATURES_METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    feature_available as *const (),
]);

/// The events area's methods.
static EVENTS_METHODS: Methods = methods([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    write_event as *const (),
]);

/// The title area's object.
static TITLE_OBJECT: Object = Object::new("title", &TITLE_METHODS);

/// The features area's object.
static FEATURES_OBJECT: Object = Object::new("features", &FEATURES_METHODS);

/// The events area's object.
static EVENTS_OBJECT: Object = Object::new("events", &EVENTS_METHODS);

/// The three areas' interfaces.
pub(super) static INTERFACES: &[Interface] = &[
    (TITLE_PROVIDER, TITLE_IID, &TITLE_OBJECT),
    (FEATURES, FEATURES, &FEATURES_OBJECT),
    (EVENTS, EVENTS, &EVENTS_OBJECT),
];

#[cfg(test)]
mod tests {
    use super::{feature_available, title_id, write_event};
    use crate::com::{E_FAIL, E_POINTER, S_OK};

    /// Features 0 to 16 and 18 to 20 are offered, app capture (1) among
    /// them; threads (17) and game streaming (21) are not.
    #[test]
    fn features() {
        let this = std::ptr::null();
        for feature in (0..=16).chain(18..=20) {
            assert!(feature_available(this, feature), "{feature}");
        }
        assert!(!feature_available(this, 17));
        assert!(!feature_available(this, 21));
        assert!(!feature_available(this, 99));
    }

    /// The title id needs room; without a manifest it is unknown.
    #[test]
    fn title_ids_and_events() {
        let this = std::ptr::null();
        assert_eq!(unsafe { title_id(this, std::ptr::null_mut()) }, E_POINTER);
        let mut id = 0;
        let result = unsafe { title_id(this, &raw mut id) };
        assert!(result == S_OK || result == E_FAIL);
        let null = std::ptr::null();
        assert_eq!(
            unsafe {
                write_event(
                    this,
                    std::ptr::null(),
                    null,
                    null,
                    c"start".as_ptr(),
                    null,
                    null,
                )
            },
            S_OK
        );
    }
}
