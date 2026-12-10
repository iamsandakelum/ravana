//! A tag a host object holds as private data, which runs a function once
//! the last reference to the object, and so to the tag, goes: the way
//! back for memory a host object was cut from. The runtime lets go of a
//! host object only once nothing holds it, no list among them, so what the
//! function gives back is free of the object by then.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Graphics::Direct3D12::ID3D12Object;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

/// What a tag runs when it goes.
pub type Then = Box<dyn FnOnce() + Send>;

/// The methods of `IUnknown`, in their order.
#[repr(C)]
#[derive(Debug)]
struct Methods {
    /// `QueryInterface`.
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    /// `AddRef`.
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    /// `Release`.
    release: unsafe extern "system" fn(*mut c_void) -> u32,
}

/// The methods every [`Tag`] has.
static METHODS: Methods = Methods {
    query,
    add_ref,
    release,
};

/// A tag: its methods, the references to it and what it runs at the last.
#[repr(C)]
struct Tag {
    /// Its methods.
    methods: &'static Methods,
    /// The references to it.
    references: AtomicU32,
    /// What it runs when the last reference goes; none once disarmed.
    then: Option<Then>,
}

/// `QueryInterface` of a [`Tag`]: itself as `IUnknown`, nothing else.
///
/// # Safety
///
/// `this` is a live [`Tag`]; `iid` and `out` are null or valid.
unsafe extern "system" fn query(
    this: *mut c_void,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> HRESULT {
    const E_POINTER: HRESULT = HRESULT(0x8000_4003_u32.cast_signed());
    const E_NOINTERFACE: HRESULT = HRESULT(0x8000_4002_u32.cast_signed());
    if out.is_null() {
        return E_POINTER;
    }
    let asks_unknown = unsafe { iid.as_ref() }.is_some_and(|iid| *iid == IUnknown::IID);
    if asks_unknown {
        unsafe { add_ref(this) };
        unsafe { out.write(this) };
        return HRESULT(0);
    }
    unsafe { out.write(std::ptr::null_mut()) };
    E_NOINTERFACE
}

/// `AddRef` of a [`Tag`].
///
/// # Safety
///
/// `this` is a live [`Tag`].
unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
    let tag = unsafe { &*this.cast::<Tag>() };
    tag.references.fetch_add(1, Ordering::Relaxed) + 1
}

/// `Release` of a [`Tag`]: at the last, what it runs, run, and the tag
/// freed.
///
/// # Safety
///
/// `this` is a live [`Tag`] made by [`hold`].
unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    let tag = unsafe { &*this.cast::<Tag>() };
    let left = tag.references.fetch_sub(1, Ordering::AcqRel) - 1;
    if left == 0 {
        let gone = unsafe { Box::from_raw(this.cast::<Tag>()) };
        if let Some(then) = gone.then {
            then();
        }
    }
    left
}

/// Makes `object`, a resource, heap or other object of the device, run
/// `then` once the last reference to it goes, through a tag set as its
/// private data under `key`: whether the object took the tag, `then`
/// dropped unrun when it did not.
pub fn hold(object: &ID3D12Object, key: &GUID, then: Then) -> bool {
    let made = Box::into_raw(Box::new(Tag {
        methods: &METHODS,
        references: AtomicU32::new(1),
        then: Some(then),
    }));
    let tag = unsafe { IUnknown::from_raw(made.cast()) };
    let held = unsafe { object.SetPrivateDataInterface(key, &tag) }.is_ok();
    if !held {
        let unrun = unsafe { (*made).then.take() };
        drop(unrun);
    }
    drop(tag);
    held
}
