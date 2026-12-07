//! Spec 08 cases 8.1 to 8.4 and 8.7: private data per object and id,
//! forgotten before the object is freed; ids from their fields; every
//! object its own `IUnknown`; the device's children's way back to it.

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Graphics::Direct3D12::ID3D12Heap;
use windows::core::{GUID, Interface};

use super::{Bare, ask, method};
use crate::device;
use crate::object::{
    self, Answers, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, Kind, MORE_DATA, NOT_FOUND, Object,
    S_FALSE, S_OK, Table, UNKNOWN, unwritten_slots,
};

/// The id P of these tests.
const P: GUID = GUID::from_u128(0x3c9e_1d24_7a5b_4f60_9e2d_81b4_c7a0_6f53);

/// The id Q of these tests.
const Q: GUID = GUID::from_u128(0x0f11_2233_4455_4677_8899_aabb_ccdd_eeff);

/// The id the tests' children answer to.
const CHILD_ID: GUID = GUID::from_u128(0x6a7b_8c9d_0e1f_4a2b_8c3d_4e5f_6a7b_8c9d);

/// Objects of the tests' own: device children of the fence kind.
#[derive(Debug)]
struct Child;

impl Answers for Child {
    const KIND: Kind = Kind::Fence;
    const IDS: &'static [GUID] = &[CHILD_ID];
}

/// The children's table, `GetDevice` at slot 7.
static CHILD_TABLE: Table = Table({
    let mut slots = object::table(
        unwritten_slots!(Kind::Fence),
        object::query::<Child> as *const (),
        object::release::<Child> as *const (),
    );
    slots[7] = object::get_device::<Child> as *const ();
    slots
});

/// Objects whose state, when dropped, notes how many private-data
/// entries their object still had.
#[derive(Debug)]
struct Marked;

impl Answers for Marked {
    const KIND: Kind = Kind::Heap;
    const IDS: &'static [GUID] = &[];
}

impl Drop for Marked {
    /// Notes the entries left for the object this state belongs to, which
    /// starts at the 16-byte header before it.
    fn drop(&mut self) {
        let address = std::ptr::from_ref(self).addr() - 16;
        STILL_KEPT.store(object::private_entries(address), Ordering::SeqCst);
    }
}

/// The entries the last dropped [`Marked`] object still had.
static STILL_KEPT: AtomicUsize = AtomicUsize::new(usize::MAX);

/// The marked objects' table.
static MARKED_TABLE: Table = Table(object::table(
    unwritten_slots!(Kind::Heap),
    object::query::<Marked> as *const (),
    object::release::<Marked> as *const (),
));

/// A new child with the title's one reference.
fn child() -> *mut c_void {
    let made = Object::boxed(&CHILD_TABLE, Child);
    let mut out = std::ptr::null_mut();
    assert_eq!(
        unsafe { object::give::<Child>(made, &CHILD_ID, &raw mut out) },
        S_OK
    );
    assert_eq!(out, made);
    made
}

/// Sets `bytes` as `id` on `object`, or removes the entry for `None`.
fn set(object: *mut c_void, id: &GUID, bytes: Option<&[u8]>) -> i32 {
    let (size, data) = bytes.map_or((0, std::ptr::null()), |bytes| {
        (u32::try_from(bytes.len()).unwrap(), bytes.as_ptr().cast())
    });
    unsafe { object::set_private_data(object, id, size, data) }
}

/// Gets `id` from `object` into room for `room` bytes, or asks only for
/// its size with `None`: the result, the size said and the buffer.
fn get(object: *mut c_void, id: &GUID, room: Option<u32>) -> (i32, u32, Vec<u8>) {
    let mut buffer = vec![0x5A_u8; 8];
    let mut size = room.unwrap_or(0);
    let data = room.map_or(std::ptr::null_mut(), |_| buffer.as_mut_ptr().cast());
    let result = unsafe { object::get_private_data(object, id, &raw mut size, data) };
    (result, size, buffer)
}

/// Case 8.1: private data is kept per object and id; its size comes back
/// without a buffer; room too small is refused with the size said and the
/// buffer untouched; a set without data removes the entry; an entry of no
/// bytes is still an entry; the last release leaves other objects'
/// entries alone.
#[test]
fn private_data_is_kept_per_object_and_id() {
    let (x, y) = (child(), child());
    assert_eq!(set(x, &P, Some(b"xy")), S_OK);
    assert_eq!(set(x, &Q, Some(b"")), S_OK);
    assert_eq!(set(y, &P, Some(b"z")), S_OK);
    assert_eq!(set(x, &P, Some(b"wxyz")), S_OK);
    assert_eq!(unsafe { object::add_ref(x) }, 2);
    assert_eq!(unsafe { object::release::<Child>(x) }, 1);
    let (result, size, _) = get(x, &P, None);
    assert_eq!((result, size), (S_OK, 4));
    let (result, size, untouched) = get(x, &P, Some(2));
    assert_eq!((result, size), (MORE_DATA, 4));
    assert_eq!(untouched, vec![0x5A; 8]);
    let (result, size, read) = get(x, &P, Some(4));
    assert_eq!((result, size, &read[..4]), (S_OK, 4, &b"wxyz"[..]));
    assert_eq!(set(x, &P, None), S_OK);
    let (result, size, _) = get(x, &P, Some(4));
    assert_eq!((result, size), (NOT_FOUND, 0));
    let (result, size, _) = get(x, &Q, Some(4));
    assert_eq!((result, size), (S_OK, 0));
    assert_eq!(unsafe { object::release::<Child>(x) }, 0);
    let (result, size, read) = get(y, &P, Some(1));
    assert_eq!((result, size, read[0]), (S_OK, 1, b'z'));
    assert_eq!(
        unsafe { object::set_private_data(y, std::ptr::null(), 0, std::ptr::null()) },
        E_INVALIDARG
    );
    let no_size =
        unsafe { object::get_private_data(y, &P, std::ptr::null_mut(), std::ptr::null_mut()) };
    assert_eq!(no_size, E_INVALIDARG);
    assert_eq!(unsafe { object::release::<Child>(y) }, 0);
}

/// Case 8.2: the last release removes the object's entries, whatever
/// their ids, the lowest and the highest included, before its memory is
/// freed; a release with no reference left changes nothing.
#[test]
fn the_last_release_forgets_private_data_first() {
    let made = Object::boxed(&MARKED_TABLE, Marked);
    let mut out = std::ptr::null_mut();
    assert_eq!(
        unsafe { object::give::<Marked>(made, &UNKNOWN, &raw mut out) },
        S_OK
    );
    for id in [GUID::zeroed(), Q, GUID::from_u128(u128::MAX)] {
        assert_eq!(set(made, &id, Some(b"kept")), S_OK);
    }
    assert_eq!(object::private_entries(made.addr()), 3);
    assert_eq!(unsafe { object::release::<Marked>(made) }, 0);
    assert_eq!(STILL_KEPT.load(Ordering::SeqCst), 0);
}

/// Objects whose state counts its drops.
#[derive(Debug)]
struct Counted;

impl Answers for Counted {
    const KIND: Kind = Kind::Heap;
    const IDS: &'static [GUID] = &[];
}

impl Drop for Counted {
    /// Counts the drop.
    fn drop(&mut self) {
        DROPS.fetch_add(1, Ordering::SeqCst);
    }
}

/// The drops of [`Counted`] states.
static DROPS: AtomicUsize = AtomicUsize::new(0);

/// The counted objects' table.
static COUNTED_TABLE: Table = Table(object::table(
    unwritten_slots!(Kind::Heap),
    object::query::<Counted> as *const (),
    object::release::<Counted> as *const (),
));

/// A last release that keeps the object leaves it whole, its state not
/// dropped and its private data and table where they were, marked let go:
/// a reference taken or given back after that leaves its count; one that
/// does not keep it drops its state and forgets its private data. A
/// release of an object holding no reference changes nothing either.
#[test]
fn a_kept_object_stays_whole() {
    let made = Object::boxed(&COUNTED_TABLE, Counted);
    let before = DROPS.load(Ordering::SeqCst);
    assert_eq!(unsafe { object::release::<Counted>(made) }, 0);
    assert_eq!(DROPS.load(Ordering::SeqCst), before);
    let mut out = std::ptr::null_mut();
    assert_eq!(
        unsafe { object::give::<Counted>(made, &UNKNOWN, &raw mut out) },
        S_OK
    );
    assert_eq!(set(made, &P, Some(b"whole")), S_OK);
    unsafe { object::let_go::<Counted>(made, true) };
    assert_eq!(DROPS.load(Ordering::SeqCst), before);
    assert_eq!(object::private_entries(made.addr()), 1);
    let words = unsafe { made.cast::<[u32; 4]>().read() };
    assert_eq!(words[2] & object::LET_GO, object::LET_GO);
    assert_eq!(unsafe { object::add_ref(made) }, 0);
    assert_eq!(unsafe { object::release::<Counted>(made) }, 0);
    assert_eq!(unsafe { made.cast::<[u32; 4]>().read() }[3], 1);
    assert_eq!(DROPS.load(Ordering::SeqCst), before);
    let table = unsafe { made.cast::<*const ()>().read() };
    assert_eq!(table, COUNTED_TABLE.0.as_ptr().cast());
    unsafe { object::let_go::<Counted>(made, false) };
    assert_eq!(DROPS.load(Ordering::SeqCst), before + 1);
    assert_eq!(object::private_entries(made.addr()), 0);
}

/// Case 8.3: an id made from its fields lies in memory with the first
/// three fields little-endian, and its text gives those fields back.
#[test]
fn ids_lie_as_the_platform_lays_them() {
    let id = GUID::from_values(
        0x3c9e_1d24,
        0x7a5b,
        0x4f60,
        [0x9e, 0x2d, 0x81, 0xb4, 0xc7, 0xa0, 0x6f, 0x53],
    );
    let bytes = unsafe { std::ptr::from_ref(&id).cast::<[u8; 16]>().read() };
    assert_eq!(bytes[..8], [0x24, 0x1d, 0x9e, 0x3c, 0x5b, 0x7a, 0x60, 0x4f]);
    assert_eq!(object::id_bytes(&id), bytes);
    assert_eq!(object::id_text(&id), "3c9e1d24-7a5b-4f60-9e2d-81b4c7a06f53");
    assert_eq!(id, P);
}

/// Case 8.4: every object answers `IUnknown` with itself, the DXGI device
/// with the graphics device; a child asked for an id nobody has answers
/// `E_NOINTERFACE` with null written. Giving a new object for an id it
/// does not have, or to nowhere, drops it.
#[test]
fn every_object_is_its_own_unknown() {
    let made = child();
    assert_eq!(ask(made, 0, &UNKNOWN), (S_OK, made));
    assert_eq!(ask(made, 0, &CHILD_ID), (S_OK, made));
    assert_eq!(ask(made, 0, &Q), (E_NOINTERFACE, std::ptr::null_mut()));
    assert_eq!(
        ask(device::address(), 0, &UNKNOWN),
        (S_OK, device::address())
    );
    assert_eq!(
        ask(crate::dxgi::device(), 0, &UNKNOWN),
        (S_OK, device::address())
    );
    assert_eq!(unsafe { object::release::<Child>(made) }, 2);
    assert_eq!(unsafe { object::release::<Child>(made) }, 1);
    assert_eq!(unsafe { object::release::<Child>(made) }, 0);
    let mut out = std::ptr::dangling_mut::<c_void>();
    let refused = Object::boxed(&CHILD_TABLE, Child);
    assert_eq!(
        unsafe { object::give::<Child>(refused, &Q, &raw mut out) },
        E_NOINTERFACE
    );
    assert!(out.is_null());
    let nowhere = Object::boxed(&CHILD_TABLE, Child);
    assert_eq!(
        unsafe { object::give::<Child>(nowhere, &CHILD_ID, std::ptr::null_mut()) },
        S_FALSE
    );
}

/// Case 8.7: a child's `GetDevice` gives the device for `IUnknown`, the
/// device's id and every level it answers to, and nothing for another
/// interface; the DXGI device's query gives the device for those ids too.
/// The child's unwritten slots fail, its private data that is an
/// interface among them.
#[test]
fn children_find_their_device() {
    let made = child();
    for id in std::iter::once(UNKNOWN).chain(device::IDS) {
        assert_eq!(ask(made, 0x38, &id), (S_OK, device::address()));
        assert_eq!(
            ask(crate::dxgi::device(), 0, &id),
            (S_OK, device::address())
        );
    }
    assert_eq!(
        ask(made, 0x38, &ID3D12Heap::IID),
        (E_NOINTERFACE, std::ptr::null_mut())
    );
    for offset in [0x28, 0x40, 0x4F8] {
        let unwritten: Bare = unsafe { method(made, offset) };
        assert_eq!(unsafe { unwritten() }, E_NOTIMPL);
    }
    assert_eq!(unsafe { object::release::<Child>(made) }, 0);
}

/// Every method table the title can reach holds a method or the warning
/// stub in each of its 160 slots, never null: a call the title makes at
/// any slot lands in Ravana's code.
#[test]
fn no_slot_is_empty() {
    let tables: [(&str, &Table); 20] = [
        ("device", &device::TABLE),
        ("DXGI device", &crate::dxgi::DEVICE_TABLE),
        ("adapter", &crate::dxgi::ADAPTER_TABLE),
        ("factory", &crate::dxgi::FACTORY_TABLE),
        ("output", &crate::dxgi::OUTPUT_TABLE),
        ("fence", &crate::fence::TABLE),
        ("allocator", &crate::list::methods::ALLOCATOR),
        ("query heap", &crate::list::methods::QUERY_HEAP),
        ("list, older layout", &crate::list::methods::OLDER),
        ("list, newer layout", &crate::list::methods::NEWER),
        ("queue, older layout", &crate::queue::OLD),
        ("queue, newer layout", &crate::queue::NEWER),
        ("heap", &crate::resource::objects::HEAP_TABLE),
        ("resource", &crate::resource::objects::RESOURCE_TABLE),
        ("descriptor heap", &crate::descriptor::heap::TABLE),
        ("root signature", &crate::descriptor::signature::ROOT_TABLE),
        (
            "command signature",
            &crate::descriptor::signature::COMMAND_TABLE,
        ),
        ("pipeline", &crate::pipeline::TABLE),
        ("texture computer", &crate::xg::TABLE),
        ("blob", &crate::pipeline::scratch::TABLE),
    ];
    for (name, table) in tables {
        assert_eq!(table.0.len(), object::SLOTS, "{name}");
        for (slot, entry) in table.0.iter().enumerate() {
            assert!(!entry.is_null(), "{name}: slot {slot:#x} is empty");
        }
    }
}
