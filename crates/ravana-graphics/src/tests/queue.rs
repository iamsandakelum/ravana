//! Spec 08 cases 8.11 to 8.13 as far as queues go without fences: queues
//! made from either description, their list type where the title reads
//! it, their description, timestamp frequency and markers in both layouts,
//! their way back to the device, and the registry of kinds.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandQueue, ID3D12Device, ID3D12Fence, ID3D12Resource,
};
use windows::core::{GUID, Interface};

use super::{ask, method};
use crate::device;
use crate::object::{E_INVALIDARG, E_NOINTERFACE, S_OK};
use crate::queue::present::{self, PLANE_BYTES, Placement};
use crate::queue::{
    self, ConsoleDescription, Description, Present, TIMESTAMP_FREQUENCY, has_newer_layout,
    in_layout, presents, registry, slot,
};
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::{create_at, description_at, is_resource};

/// `Release`.
type Release = unsafe extern "system" fn(*mut c_void) -> u32;

/// `GetDesc`, which returns a structure.
type GetDesc = unsafe extern "system" fn(*mut Description, *mut c_void) -> *mut Description;

/// `GetTimestampFrequency`.
type Frequency = unsafe extern "system" fn(*mut c_void, *mut u64) -> i32;

/// A method that takes and gives nothing.
type Marker = unsafe extern "system" fn(*mut c_void);

/// The list type the title reads right after the queue's header.
fn list_type(queue: *mut c_void) -> u32 {
    let at = unsafe { queue.cast::<u32>().add(4) };
    unsafe { at.read() }
}

/// Releases the queue at `this` once: the references left.
fn release(this: *mut c_void) -> u32 {
    let call: Release = unsafe { method(this, 0x10) };
    unsafe { call(this) }
}

/// The method at old slot `old` of the queue at `this`, in its layout.
fn queue_method<F: Copy>(this: *mut c_void, old: usize) -> F {
    let newer = unsafe { has_newer_layout(this) };
    unsafe { method(this, in_layout(old, newer) * 8) }
}

/// A queue of `description` in the newer layout when `newer`.
fn made(description: Description, newer: bool) -> *mut c_void {
    let mut out = std::ptr::null_mut();
    let id = ID3D12CommandQueue::IID;
    assert_eq!(
        unsafe { queue::make(description, newer, &raw const id, &raw mut out) },
        S_OK
    );
    out
}

/// Case 8.13: in the newer layout `ExecuteCommandLists` keeps slot 10,
/// `Signal` moves from 14 to 16, `PresentX` from 30 to 32, and
/// `ExecuteCommandListsX` sits at 35; slots before `Signal` stay.
#[test]
fn the_layouts() {
    assert_eq!(
        (
            in_layout(slot::EXECUTE, false),
            in_layout(slot::EXECUTE, true)
        ),
        (10, 10)
    );
    assert_eq!(
        (
            in_layout(slot::SIGNAL, false),
            in_layout(slot::SIGNAL, true)
        ),
        (14, 16)
    );
    assert_eq!(
        (
            in_layout(slot::PRESENT, false),
            in_layout(slot::PRESENT, true)
        ),
        (30, 32)
    );
    assert_eq!(in_layout(slot::EXECUTE_X, true), 35);
    assert_eq!(in_layout(slot::END_EVENT, true), 13);
}

/// Case 8.11's queue part and both layouts: a copy queue reads its type
/// at 0x10, gives its description back with the pointer it was given,
/// counts time at 100 MHz, takes markers, answers its own ids and finds
/// its device; its last release lets it go and forgets its kind.
#[test]
fn queues_in_both_layouts() {
    let description = Description {
        list_type: 3,
        priority: 100,
        flags: 1,
        node_mask: 0,
    };
    for newer in [false, true] {
        let queue = made(description, newer);
        assert_eq!(unsafe { has_newer_layout(queue) }, newer);
        assert_eq!(list_type(queue), 3);
        assert_eq!(registry::kind(queue.addr()), Some(3));
        let get_desc: GetDesc = queue_method(queue, slot::GET_DESC);
        let mut given = Description::default();
        assert_eq!(unsafe { get_desc(&raw mut given, queue) }, &raw mut given);
        assert_eq!(given, description);
        let frequency: Frequency = queue_method(queue, slot::TIMESTAMP_FREQUENCY);
        let mut ticks = 0_u64;
        assert_eq!(unsafe { frequency(queue, &raw mut ticks) }, S_OK);
        assert_eq!(ticks, TIMESTAMP_FREQUENCY);
        assert_eq!(
            unsafe { frequency(queue, std::ptr::null_mut()) },
            E_INVALIDARG
        );
        for marker in [slot::SET_MARKER, slot::BEGIN_EVENT, slot::END_EVENT] {
            let call: Marker = queue_method(queue, marker);
            unsafe { call(queue) };
        }
        assert_eq!(ask(queue, 0, &ID3D12CommandQueue::IID), (S_OK, queue));
        assert_eq!(
            ask(queue, 0, &ID3D12Fence::IID),
            (E_NOINTERFACE, std::ptr::null_mut())
        );
        assert_eq!(
            ask(queue, 0x38, &ID3D12Device::IID),
            (S_OK, device::address())
        );
        assert_eq!(release(queue), 1);
        assert_eq!(release(queue), 0);
        assert_eq!(registry::kind(queue.addr()), None);
    }
}

/// Case 8.12: the console's description makes a queue of its list type
/// with priority 0 and node mask 1; no description is invalid, from
/// either entry point.
#[test]
fn queues_from_the_console_description() {
    let console = ConsoleDescription {
        list_type: 2,
        flags: 0,
        pipe: 2,
        queue: 1,
    };
    let id = ID3D12CommandQueue::IID;
    let mut out = std::ptr::null_mut();
    let result = unsafe {
        queue::create_x(
            std::ptr::null_mut(),
            &raw const console,
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!(result, S_OK);
    assert_eq!(list_type(out), 2);
    let get_desc: GetDesc = queue_method(out, slot::GET_DESC);
    let mut given = Description::default();
    unsafe { get_desc(&raw mut given, out) };
    let expected = Description {
        list_type: 2,
        priority: 0,
        flags: 0,
        node_mask: 1,
    };
    assert_eq!(given, expected);
    assert_eq!(release(out), 0);
    let none = unsafe {
        queue::create_x(
            std::ptr::null_mut(),
            std::ptr::null(),
            &raw const id,
            &raw mut out,
        )
    };
    let plain = unsafe {
        queue::create(
            std::ptr::null_mut(),
            std::ptr::null(),
            &raw const id,
            &raw mut out,
        )
    };
    assert_eq!((none, plain), (E_INVALIDARG, E_INVALIDARG));
}

/// A queue asked for by an id it does not have is not made, and none is
/// noted; one made through the device's own entry is.
#[test]
fn queues_through_the_device() {
    let description = Description {
        list_type: 0,
        ..Description::default()
    };
    let mut out = std::ptr::dangling_mut::<c_void>();
    let unknown = GUID::from_u128(0x0bad_cafe_0000_4000_8000_0000_0000_0001);
    let refused = unsafe {
        queue::create(
            std::ptr::null_mut(),
            &raw const description,
            &raw const unknown,
            &raw mut out,
        )
    };
    assert_eq!((refused, out), (E_NOINTERFACE, std::ptr::null_mut()));
    let id = ID3D12CommandQueue::IID;
    let create: unsafe extern "system" fn(
        *mut c_void,
        *const Description,
        *const GUID,
        *mut *mut c_void,
    ) -> i32 = unsafe { method(device::address(), 0x40) };
    assert_eq!(
        unsafe {
            create(
                device::address(),
                &raw const description,
                &raw const id,
                &raw mut out,
            )
        },
        S_OK
    );
    assert_eq!(registry::kind(out.addr()), Some(0));
    assert_eq!(release(out), 0);
}

/// The registry keeps one entry an address, the newest.
#[test]
fn the_registry_of_kinds() {
    let address = 0x7FFF_0000_1230;
    registry::note(address, 2);
    registry::note(address, 3);
    assert_eq!(registry::kind(address), Some(3));
    registry::forget(address);
    assert_eq!(registry::kind(address), None);
}

/// `PresentX` at the newer layout's 0x100 succeeds and counts the
/// present.
#[test]
fn presents_are_counted() {
    let queue = made(Description::default(), true);
    let present: unsafe extern "system" fn(*mut c_void, u32, *const c_void, *const c_void) -> i32 =
        unsafe { method(queue, 0x100) };
    let before = presents();
    assert_eq!(
        unsafe { present(queue, 0, std::ptr::null(), std::ptr::null()) },
        S_OK
    );
    assert!(presents() > before);
}

/// A plane entry's prefix: the frame token, the resource count, four
/// unused bytes and the pointer to the resource pointers, padded to a
/// whole entry.
fn plane_entry(count: u32, resources: *const usize) -> [u8; PLANE_BYTES] {
    let mut entry = [0_u8; PLANE_BYTES];
    entry[..8].copy_from_slice(&0x5EED_u64.to_le_bytes());
    entry[8..12].copy_from_slice(&count.to_le_bytes());
    entry[16..24].copy_from_slice(&(resources.expose_provenance() as u64).to_le_bytes());
    entry
}

/// `entry` with the pointers after its prefix set: to its source
/// rectangles `sources` and to its place on the screen `place`.
fn placed(
    mut entry: [u8; PLANE_BYTES],
    sources: *const [i32; 4],
    place: *const [f32; 4],
) -> [u8; PLANE_BYTES] {
    entry[24..32].copy_from_slice(&(sources.expose_provenance() as u64).to_le_bytes());
    entry[32..40].copy_from_slice(&(place.expose_provenance() as u64).to_le_bytes());
    entry
}

/// A 2D texture of `width` by 48 texels at `address`, made through the
/// resource-at-address creator.
fn texture_at(address: u64, width: u64) -> usize {
    let description = ResourceDescription {
        dimension: 3,
        width,
        height: 48,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        ..ResourceDescription::default()
    };
    let mut out = std::ptr::null_mut();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            address,
            &raw const description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut out,
        )
    };
    assert_eq!(made, S_OK);
    out.expose_provenance()
}

/// Spec 08 3.9's planes as the output is given them: the base is the
/// first entry's first resource and the overlay the second entry's when it
/// is one of Ravana's resources and not the base; no planes, a count of 0,
/// a null pointer, something not a resource or the base again give none,
/// and a resource's description is read where it is one.
#[test]
fn presents_give_the_output_their_planes() {
    ravana_sys::probe::install();
    let base = texture_at(0x7700_0000_0000, 96);
    let overlay = texture_at(0x7700_0010_0000, 80);
    let stranger = 0x4242_u64;
    let firsts = [base, overlay, (&raw const stranger).expose_provenance()];
    let mut entries = [0_u8; 2 * PLANE_BYTES];
    entries[..PLANE_BYTES].copy_from_slice(&plane_entry(1, &raw const firsts[0]));
    entries[PLANE_BYTES..].copy_from_slice(&plane_entry(2, &raw const firsts[1]));
    let at = entries.as_ptr().expose_provenance();
    let both = present::read(9, 2, at, 0x1234);
    assert_eq!(
        both,
        Present {
            frame: 9,
            base: Some(base),
            overlay: Some(overlay),
            parameters: 0x1234,
            placements: [Placement::NONE; 2],
        }
    );
    assert_eq!(present::read(9, 1, at, 0).overlay, None);
    assert_eq!(present::read(9, 0, at, 0).base, None);
    assert_eq!(present::read(9, 2, 0, 0).base, None);
    entries[PLANE_BYTES..].copy_from_slice(&plane_entry(1, &raw const firsts[0]));
    assert_eq!(present::read(9, 2, at, 0).overlay, None);
    entries[PLANE_BYTES..].copy_from_slice(&plane_entry(1, &raw const firsts[2]));
    assert_eq!(present::read(9, 2, at, 0).overlay, None);
    entries[..PLANE_BYTES].copy_from_slice(&plane_entry(0, &raw const firsts[0]));
    assert_eq!(present::read(9, 2, at, 0).base, None);
    entries[..PLANE_BYTES].copy_from_slice(&plane_entry(1, std::ptr::null()));
    assert_eq!(present::read(9, 1, at, 0).base, None);
    let described = unsafe { description_at(overlay) };
    assert_eq!(
        described.map(|found| (found.width, found.height, found.format)),
        Some((80, 48, 28))
    );
    assert_eq!(unsafe { description_at(firsts[2]) }, None);
    assert!(!is_resource(0));
    for resource in [base, overlay] {
        assert_eq!(release(std::ptr::with_exposed_provenance_mut(resource)), 0);
    }
}

/// Where each plane is shown, read from the pointers after a retail
/// entry's prefix: a source rectangle and a place that make sense read as
/// given, the second plane's from its own entry; a null pointer, a rectangle with no area, starting below 0
/// or past a texture's longest side, a place outside the screen, with no
/// area or not a number, a pointer that cannot be read and a plane not
/// presented read as none given.
#[test]
fn presents_give_where_their_planes_are_shown() {
    let firsts = [0x1000_usize, 0x2000];
    let scene = [0_i32, 0, 3440, 1440];
    let whole = [0.0_f32, 0.0, 1.0, 1.0];
    let interface = [0_i32, 0, 3840, 2160];
    let centred = [0.125_f32, 0.0, 0.875, 1.0];
    let mut entries = [0_u8; 2 * PLANE_BYTES];
    let first = plane_entry(1, &raw const firsts[0]);
    let second = plane_entry(1, &raw const firsts[1]);
    entries[..PLANE_BYTES].copy_from_slice(&placed(first, &raw const scene, &raw const whole));
    entries[PLANE_BYTES..].copy_from_slice(&placed(
        second,
        &raw const interface,
        &raw const centred,
    ));
    let at = entries.as_ptr().expose_provenance();
    let both = present::read(9, 2, at, 0);
    let given = [
        Placement {
            source: Some(scene),
            place: Some(whole),
        },
        Placement {
            source: Some(interface),
            place: Some(centred),
        },
    ];
    assert_eq!(both.placements, given);
    assert_eq!(
        present::read(9, 1, at, 0).placements,
        [given[0], Placement::NONE]
    );
    assert_eq!(present::read(9, 2, 0, 0).placements, [Placement::NONE; 2]);
    for wrong in [
        [0, 0, 0, 1440],
        [-1, 0, 10, 10],
        [0, 0, 16_385, 10],
        [10, 0, 5, 10],
    ] {
        entries[..PLANE_BYTES].copy_from_slice(&placed(first, &raw const wrong, &raw const whole));
        let read = present::read(9, 1, at, 0).placements[0];
        assert_eq!((read.source, read.place), (None, Some(whole)), "{wrong:?}");
    }
    for wrong in [
        [0.0, 0.0, 1.5, 1.0],
        [-0.1, 0.0, 1.0, 1.0],
        [0.5, 0.0, 0.5, 1.0],
        [f32::NAN, 0.0, 1.0, 1.0],
    ] {
        entries[..PLANE_BYTES].copy_from_slice(&placed(first, &raw const scene, &raw const wrong));
        let read = present::read(9, 1, at, 0).placements[0];
        assert_eq!((read.source, read.place), (Some(scene), None), "{wrong:?}");
    }
    let unreadable = std::ptr::without_provenance::<[i32; 4]>(0x10);
    entries[..PLANE_BYTES].copy_from_slice(&placed(first, unreadable, std::ptr::null()));
    assert_eq!(present::read(9, 1, at, 0).placements[0], Placement::NONE);
}

/// The title presents frames, as staging's budget asks, only with two
/// presents or more so far and the last within the last 100 ms: not
/// before any present or after one alone, nor once 100 ms have passed
/// since the last.
#[test]
fn presenting_frames() {
    use crate::queue::presenting_at;
    assert!(!presenting_at(0, 0, 0));
    assert!(!presenting_at(1, 500, 520));
    assert!(presenting_at(2, 500, 520));
    assert!(presenting_at(90, 500, 600));
    assert!(!presenting_at(90, 500, 601));
}
