//! Spec 05 cases 8.1 to 8.7, 8.10 and 8.62 to 8.72: title heaps, slot
//! records, the view table, copies, targets, root and command signatures
//! and samplers, with values of their own.

use std::ffi::c_void;
use std::sync::Arc;

use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_ROOT_SIGNATURE_DESC, D3D12_VERSIONED_ROOT_SIGNATURE_DESC, ID3D12CommandSignature,
    ID3D12DescriptorHeap, ID3D12Object, ID3D12Resource, ID3D12RootSignature,
    ID3D12RootSignatureDeserializer,
};
use windows::core::{GUID, Interface};

use super::{ask, method};
use crate::descriptor::copy::{many, poured};
use crate::descriptor::fit::fit as texture_fit;
use crate::descriptor::heap::{DescriptorHeap, create, follow, follow_range, gpu_table, heap_of};
use crate::descriptor::pc::{
    BufferView, CONSTANT_MARK, Held, SHADER_READ, TESTED, UNORDERED_ACCESS, constant_view,
    fallback_heaps, heaps_for, make_slot_at, placed_in_copy, readable, rebuild_slot, slot_word,
    stride_word, view_address, view_format, view_sizing,
};
use crate::descriptor::record::{
    self, DEPTH_TAG, Named, TARGET_TAG, VIEW_TAG, size_code, size_of_code,
};
use crate::descriptor::sampler::pc_sampler;
use crate::descriptor::scratch::Ring;
use crate::descriptor::signature::{
    CommandDescription, create_command_signature, create_deserializer, create_root_signature,
    layout, serialize, serialize_versioned, without_console_flags,
};
use crate::descriptor::table::{decode, encode, released};
use crate::descriptor::view::TitleView;
use crate::descriptor::write::{
    TargetRecord, console_sampler, constant, depth, placed_resource, render_target, sampler,
    shader_resource, target_record, unordered, view_at,
};
use crate::descriptor::{increment, increment_size};
use crate::list::host::{HostList, SLOT_BLOCK, Step};
use crate::object::{E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_POINTER, Object, S_FALSE, S_OK};
use crate::resource::copies::UNORDERED;
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::create_at;
use crate::resource::placed::{description_of, placed_texture};
use crate::resource::targets::Shape;
use crate::resource::tokens;

/// `GetCPUDescriptorHandleForHeapStart` and the GPU one: the start.
type Start = unsafe extern "system" fn(*mut c_void) -> usize;

/// A method taking only the object and giving a count.
type Count = unsafe extern "system" fn(*mut c_void) -> u32;

/// Releases the object at `this` once: the references left.
fn release(this: *mut c_void) -> u32 {
    let call: Count = unsafe { method(this, 0x10) };
    unsafe { call(this) }
}

/// A heap of `kind` with `count` slots and `flags`, the placement address
/// and size after the description, read through the probe: the result
/// and the heap.
pub(super) fn heap(kind: u32, count: u32, flags: u32, placement: (u64, u64)) -> (i32, *mut c_void) {
    ravana_sys::probe::install();
    let description = [
        u64::from(kind) | u64::from(count) << 32,
        u64::from(flags),
        placement.0,
        placement.1,
    ];
    let mut out = std::ptr::null_mut();
    let id = ID3D12DescriptorHeap::IID;
    let made = unsafe {
        create(
            std::ptr::null_mut(),
            description.as_ptr().cast(),
            &raw const id,
            &raw mut out,
        )
    };
    (made, out)
}

/// The CPU and GPU starts of the heap at `this`.
fn starts(this: *mut c_void) -> (usize, usize) {
    let cpu: Start = unsafe { method(this, 0x48) };
    let gpu: Start = unsafe { method(this, 0x50) };
    let cpu = unsafe { cpu(this) };
    let gpu = unsafe { gpu(this) };
    (cpu, gpu)
}

/// Case 8.1: an unplaced heap of 700 views starts on 64 bytes, its starts
/// alike, its last byte writable; kind 7 has no increment and no heap.
#[test]
fn heaps_of_their_own() {
    let (made, this) = heap(0, 700, 0, (0, 0));
    assert_eq!(made, S_OK);
    let (cpu, gpu) = starts(this);
    assert_eq!((cpu % 64, cpu), (0, gpu));
    assert_eq!(increment_size(std::ptr::null_mut(), 0), 32);
    let last = std::ptr::with_exposed_provenance_mut::<u8>(cpu + 699 * 32 + 31);
    unsafe { last.write_volatile(0x6D) };
    assert_eq!(unsafe { last.read_volatile() }, 0x6D);
    assert_eq!(increment(7), 0);
    assert_eq!(heap(7, 4, 0, (0, 0)).0, E_INVALIDARG);
    assert_eq!(release(this), 0);
    assert_eq!((increment(1), increment(2), increment(3)), (16, 128, 128));
}

/// Case 8.2: a placement of exactly 48 views' bytes puts the heap at the
/// title's address; a placement of another size gets memory of its own.
#[test]
fn placed_heaps() {
    let mut memory = vec![0_u64; 48 * 4];
    let at = memory.as_mut_ptr().expose_provenance();
    let (made, this) = heap(0, 48, 0, (at as u64, 48 * 32));
    assert_eq!(made, S_OK);
    assert_eq!(starts(this), (at, at));
    let (made, other) = heap(0, 48, 0, (at as u64, 9));
    assert_eq!(made, S_OK);
    assert_ne!(starts(other).0, at);
    assert_eq!(release(this), 0);
    assert_eq!(release(other), 0);
    assert_eq!(heap(0, 2, 0, (u64::MAX - 8, 64)).0, E_INVALIDARG);
}

/// Case 8.3: a constant view decodes to its address and size; a view of
/// nothing decodes as such and leaves the same bytes twice; a copy of two
/// one-slot ranges into a two-slot range carries both; a handle inside a
/// slot names nothing.
#[test]
fn records_at_handles() {
    let (_, this) = heap(0, 8, 0, (0, 0));
    let (start, _) = starts(this);
    let slot = |index: usize| start + index * 32;
    let description = [0x2000_u32, 3, 512, 0];
    unsafe { constant(std::ptr::null_mut(), &raw const description, slot(0)) };
    let expected = TitleView::Constant {
        address: 0x3_0000_2000,
        size: 512,
    };
    assert_eq!(unsafe { view_at(slot(0)) }, Some(expected.clone()));
    let nothing = std::ptr::null_mut();
    unsafe { shader_resource(nothing, nothing, std::ptr::null(), slot(1)) };
    unsafe { shader_resource(nothing, nothing, std::ptr::null(), slot(4)) };
    let bytes = |index: usize| unsafe {
        std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(slot(index)), 12)
            .to_vec()
    };
    assert_eq!(bytes(1), bytes(4));
    let empty = TitleView::Resource {
        resource: 0,
        description: None,
    };
    assert_eq!(unsafe { view_at(slot(1)) }, Some(empty.clone()));
    let destination_starts = [slot(2)];
    let destination_sizes = [2_u32];
    let source_starts = [slot(0), slot(1)];
    unsafe {
        many(
            nothing,
            1,
            destination_starts.as_ptr(),
            destination_sizes.as_ptr(),
            2,
            source_starts.as_ptr(),
            std::ptr::null(),
            0,
        );
    }
    assert_eq!(unsafe { view_at(slot(2)) }, Some(expected));
    assert_eq!(unsafe { view_at(slot(3)) }, Some(empty));
    assert_eq!(unsafe { view_at(slot(0) + 8) }, None);
    assert_eq!(release(this), 0);
}

/// Case 8.4: constant views of these addresses and sizes fit a record
/// and come back exactly; past 2^47, sizes that are no multiple of 256
/// past 16 KiB, and 4 MiB do not fit; other sizes or addresses give other
/// words.
#[test]
fn constant_records() {
    let addresses = [
        0,
        0x200,
        0x3104_0000,
        0xe_5a70_0000,
        0x6ffe_b23f_0000,
        (1 << 47) - 1,
    ];
    let sizes = [
        0,
        1,
        127,
        512,
        3_000,
        16_383,
        16_384,
        131_072,
        (4 << 20) - 512,
    ];
    let mut seen = std::collections::HashSet::new();
    for address in addresses {
        for size in sizes {
            let named = Named::Constant { address, size };
            let (i, g) = record::words(named).unwrap_or_default();
            assert_eq!(record::named(i, g), named, "{address:#x} {size}");
            assert!(seen.insert((i, g)));
        }
    }
    let too_far = Named::Constant {
        address: 1 << 47,
        size: 64,
    };
    assert_eq!(record::words(too_far), None);
    for size in [16_385, 4 << 20] {
        let named = Named::Constant {
            address: 0x400,
            size,
        };
        assert_eq!(record::words(named), None);
    }
    assert_eq!(size_code(20_480).map(size_of_code), Some(20_480));
}

/// A constant view is recognised from its record's words alone, with the
/// address and size that decoding gives. Records of other views name no
/// constant view.
#[test]
fn constant_views_told_from_their_words() {
    for (address, size) in [
        (0_u64, 0_u64),
        (0x200, 256),
        (0x6ffe_b23f_0000, 16_383),
        (0x4000, 131_072),
    ] {
        let (i, g) = record::words(Named::Constant { address, size }).unwrap_or_default();
        let told = record::named_constant(i, g);
        assert_eq!(told, Some((address, u32::try_from(size).unwrap())));
        assert_eq!(
            decode(i, g),
            told.map(|(address, size)| TitleView::Constant { address, size })
        );
    }
    for named in [
        Named::Entry {
            index: 7,
            generation: 3,
        },
        Named::Placed {
            address: 0x3_0000_0000,
            pattern: 5,
        },
        Named::Token {
            bits: 0x12_3400,
            pattern: 9,
        },
        Named::Nothing,
    ] {
        let (i, g) = record::words(named).unwrap_or_default();
        assert_eq!(record::named_constant(i, g), None, "{named:?}");
    }
}

/// The words of a placed raw view of a buffer whose bytes nothing reads
/// hold `noise`, its first element `first`, 13 elements, at `address`;
/// words 12 to 15 hold `mark`.
fn raw_view(noise: u32, first: u32, address: u64, mark: u32) -> ([u32; 14], [u32; 16]) {
    let mut resource = [0_u32; 14];
    resource[0] = 1;
    resource[1] = noise;
    resource[4] = 4_096;
    resource[13] = noise.rotate_left(7);
    let mut view = [0_u32; 16];
    view[0] = 39;
    view[1] = 1;
    view[2] = 0x1688;
    view[3] = noise.rotate_left(3);
    view[4] = first;
    view[6] = 13;
    view[8] = 1;
    view[9] = noise.rotate_left(11);
    view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap_or(0);
    view[11] = u32::try_from(address >> 32).unwrap_or(0);
    view[12..16].copy_from_slice(&[mark, !mark, mark ^ 0x55, 3]);
    (resource, view)
}

/// Case 8.5: 300 placed raw views of one buffer, their unread bytes
/// varied and their first elements 0 to 5, all decode at the address of
/// their first element, from element 0, 13 elements over 52 bytes, with
/// clean padding, and share one pattern.
#[test]
fn placed_views_made_alike() {
    let base = 0x71_4000_0000_u64;
    let mut noise = 0x9E37_79B9_u32;
    let mut patterns = std::collections::HashSet::new();
    for index in 0..300_u32 {
        noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let first = index % 6;
        let (resource, view) = raw_view(noise, first, base, 0x5EED_0001);
        let (i, g) = encode(TitleView::Placed {
            unordered: false,
            resource,
            view,
        });
        let Named::Placed { address, pattern } = record::named(i, g) else {
            panic!("a placed view was not named whole");
        };
        assert_eq!(address, base + u64::from(first) * 4);
        patterns.insert(pattern);
        let Some(TitleView::Placed { resource, view, .. }) = decode(i, g) else {
            panic!("a placed view did not decode");
        };
        assert_eq!(
            (view[4], view[5], view[6], view[3], view[9]),
            (0, 0, 13, 0, 0)
        );
        assert_eq!(
            (resource[4], resource[5], resource[1], resource[13]),
            (52, 0, 0, 0)
        );
    }
    assert_eq!(patterns.len(), 1);
}

/// Case 8.6: constant views and placed views at new addresses are named
/// whole, the placed ones by one pattern; the unordered view of the same
/// is another pattern; a placed view at 2^40 is an entry; equal constant
/// views give equal words, other addresses other words.
#[test]
fn views_named_whole() {
    let mut placed = std::collections::HashSet::new();
    for index in 0..2_000_u64 {
        let words = encode(TitleView::Constant {
            address: 0x40_0000 + index * 256,
            size: 256,
        });
        assert!(matches!(
            record::named(words.0, words.1),
            Named::Constant { .. }
        ));
        let (resource, view) = raw_view(5, 0, 0x2_0000_0000 + index * 64, 0x5EED_0002);
        let (i, g) = encode(TitleView::Placed {
            unordered: false,
            resource,
            view,
        });
        let Named::Placed { pattern, .. } = record::named(i, g) else {
            panic!("a placed view was not named whole");
        };
        placed.insert(pattern);
    }
    assert_eq!(placed.len(), 1);
    let (resource, view) = raw_view(5, 0, 0x2_0000_0000, 0x5EED_0002);
    let unordered = encode(TitleView::Placed {
        unordered: true,
        resource,
        view,
    });
    let Named::Placed { pattern, .. } = record::named(unordered.0, unordered.1) else {
        panic!("a placed view was not named whole");
    };
    assert!(!placed.contains(&pattern));
    let (resource, view) = raw_view(5, 0, 1 << 40, 0x5EED_0002);
    let far = encode(TitleView::Placed {
        unordered: false,
        resource,
        view,
    });
    assert!(matches!(record::named(far.0, far.1), Named::Entry { .. }));
    let view = |address| TitleView::Constant { address, size: 64 };
    assert_eq!(encode(view(0x9000)), encode(view(0x9000)));
    assert_ne!(encode(view(0x9000)), encode(view(0x9100)));
}

/// Case 8.7: a view of a resource decodes until the resource goes, then
/// names nothing; a new view of the resource at the same address decodes,
/// in other words.
#[test]
fn views_of_resources_that_go() {
    let resource = 0x7E57_0000_0040_usize;
    let view = || TitleView::Resource {
        resource,
        description: Some([28, 4, 0x1688, 0, 0, 1, 0, 0, 0, 0]),
    };
    let old = encode(view());
    assert_eq!(decode(old.0, old.1), Some(view()));
    released(resource);
    assert_eq!(decode(old.0, old.1), None);
    let new = encode(view());
    assert_eq!(decode(new.0, new.1), Some(view()));
    assert_ne!(old, new);
}

/// Case 8.10: with two shader-visible heaps over the same memory, one of
/// three slots at its start and one of a slot 32 bytes in, a write of
/// three slots leaves the same pending slots as three writes of one.
#[test]
fn writes_wait_in_the_first_heap_holding_them() {
    let pending = |this: *mut c_void| unsafe { Object::<DescriptorHeap>::state(this) }.pending();
    let run = |whole: bool| {
        let mut memory = vec![0_u64; 16];
        let at = memory.as_mut_ptr().expose_provenance();
        let (_, wide) = heap(0, 3, 1, (at as u64, 96));
        let (_, narrow) = heap(0, 1, 1, (at as u64 + 32, 32));
        if whole {
            follow_range(at, 3, 32);
        } else {
            for slot in 0..3 {
                follow(at + slot * 32);
            }
        }
        let found = (pending(wide), pending(narrow));
        assert_eq!((release(wide), release(narrow)), (0, 0));
        found
    };
    assert_eq!(run(true), run(false));
    assert_eq!(run(true), (vec![0, 1, 2], Vec::new()));
}

/// Target records keep the resource and the description, flagged as
/// given, under the render-target or the depth tag.
#[test]
fn target_records() {
    let mut memory = [0_u64; 10];
    let at = memory.as_mut_ptr().expose_provenance();
    let resource = std::ptr::with_exposed_provenance_mut::<c_void>(0x5151_0000);
    let description = [10_u32, 4, 0, 0, 0, 0];
    unsafe { render_target(std::ptr::null_mut(), resource, &raw const description, at) };
    let expected = TargetRecord {
        tag: TARGET_TAG,
        described: 1,
        resource: 0x5151_0000,
        words: description,
    };
    assert_eq!(unsafe { target_record(at, TARGET_TAG) }, Some(expected));
    unsafe { depth(std::ptr::null_mut(), resource, std::ptr::null(), at) };
    assert_eq!(unsafe { target_record(at, TARGET_TAG) }, None);
    let record = unsafe { target_record(at, DEPTH_TAG) };
    assert_eq!(
        record.map(|record| (record.described, record.words)),
        Some((0, [0; 6]))
    );
    assert_eq!(unsafe { record::read(at, VIEW_TAG) }, None);
    let (resource, view) = raw_view(1, 0, 0x8000, 0x5EED_0003);
    let null = std::ptr::null_mut();
    unsafe { placed_resource(null, &raw const resource, &raw const view, at) };
    assert!(matches!(
        unsafe { view_at(at) },
        Some(TitleView::Placed { .. })
    ));
}

/// Cases 8.62 and 8.63: the descriptions' layouts, and the console's
/// flags cleared with everything else kept.
#[test]
fn root_signature_descriptions() {
    assert_eq!(size_of::<D3D12_ROOT_SIGNATURE_DESC>(), 40);
    assert_eq!(std::mem::offset_of!(D3D12_ROOT_SIGNATURE_DESC, Flags), 32);
    assert_eq!(size_of::<D3D12_VERSIONED_ROOT_SIGNATURE_DESC>(), 48);
    assert_eq!(
        std::mem::offset_of!(D3D12_VERSIONED_ROOT_SIGNATURE_DESC, Anonymous),
        8
    );
    let mut bytes = [0x3C_u8; 40];
    for (flags, kept) in [
        (0xAB00_0013_u32, 0x13_u32),
        (0x7, 0x7),
        (0, 0),
        (u32::MAX, 0x00FF_FFFF),
    ] {
        bytes[32..36].copy_from_slice(&flags.to_le_bytes());
        let cleared = without_console_flags(bytes, 32);
        assert_eq!(cleared[32..36], kept.to_le_bytes());
        assert_eq!(cleared[..32], bytes[..32]);
    }
}

/// Cases 8.64 and 8.65: no description, blob, size, id or out pointer is
/// invalid, and blob and errors are left alone.
#[test]
fn root_signature_functions_refuse() {
    let mut blob = std::ptr::dangling_mut::<c_void>();
    let mut errors = std::ptr::dangling_mut::<c_void>();
    let refused = unsafe { serialize(std::ptr::null(), 1, &raw mut blob, &raw mut errors) };
    assert_eq!(refused, E_INVALIDARG);
    let refused = unsafe { serialize_versioned(std::ptr::null(), &raw mut blob, &raw mut errors) };
    assert_eq!(refused, E_INVALIDARG);
    assert_eq!(
        (blob, errors),
        (std::ptr::dangling_mut(), std::ptr::dangling_mut())
    );
    let data = [1_u8; 16];
    let id = ID3D12RootSignatureDeserializer::IID;
    let mut out = std::ptr::null_mut();
    let calls = [
        unsafe { create_deserializer(std::ptr::null(), 16, &raw const id, &raw mut out) },
        unsafe { create_deserializer(data.as_ptr().cast(), 0, &raw const id, &raw mut out) },
        unsafe { create_deserializer(data.as_ptr().cast(), 16, std::ptr::null(), &raw mut out) },
        unsafe {
            create_deserializer(
                data.as_ptr().cast(),
                16,
                &raw const id,
                std::ptr::null_mut(),
            )
        },
    ];
    assert_eq!(calls, [E_INVALIDARG; 4]);
}

/// The bytes the PC serializes for one root constant of three values at
/// `b0`, flags `0x0300_0002` given: the console's two bits cleared first.
fn serialized_constant() -> Vec<u8> {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_ROOT_CONSTANTS, D3D12_ROOT_PARAMETER, D3D12_ROOT_PARAMETER_0,
        D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS, D3D12_ROOT_SIGNATURE_FLAGS,
        D3D12_SHADER_VISIBILITY_ALL,
    };
    let constant = D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            Constants: D3D12_ROOT_CONSTANTS {
                ShaderRegister: 0,
                RegisterSpace: 0,
                Num32BitValues: 3,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let description = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: 1,
        pParameters: &raw const constant,
        NumStaticSamplers: 0,
        pStaticSamplers: std::ptr::null(),
        Flags: D3D12_ROOT_SIGNATURE_FLAGS(0x0300_0002),
    };
    let mut blob = std::ptr::null_mut();
    let mut errors = std::ptr::null_mut();
    let made = unsafe {
        serialize(
            (&raw const description).cast(),
            1,
            &raw mut blob,
            &raw mut errors,
        )
    };
    assert_eq!(made, S_OK);
    assert!(!blob.is_null());
    let blob = unsafe { ID3DBlob::from_raw(blob) };
    let pointer = unsafe { blob.GetBufferPointer() };
    let size = unsafe { blob.GetBufferSize() };
    unsafe { std::slice::from_raw_parts(pointer.cast::<u8>(), size) }.to_vec()
}

/// Case 8.67: the root signature at `signature` answers its interfaces
/// and refuses others, names itself, leaves slot 0x28 unwritten, refuses
/// `GetDevice` without an id and a query without an out pointer, and
/// goes with its last reference.
fn root_signature_object(signature: *mut c_void) {
    assert_eq!(ask(signature, 0, &ID3D12Object::IID), (S_OK, signature));
    assert_eq!(
        ask(signature, 0, &ID3D12DescriptorHeap::IID).0,
        E_NOINTERFACE
    );
    let set_name: unsafe extern "system" fn(*mut c_void, *const u16) -> i32 =
        unsafe { method(signature, 0x30) };
    let name = [0x52_u16, 0x53, 0];
    assert_eq!(unsafe { set_name(signature, name.as_ptr()) }, S_OK);
    let unwritten: super::Bare = unsafe { method(signature, 0x28) };
    assert_eq!(unsafe { unwritten() }, E_NOTIMPL);
    let device: super::Query = unsafe { method(signature, 0x38) };
    let mut out = std::ptr::dangling_mut();
    let asked = unsafe { device(signature, std::ptr::null(), &raw mut out) };
    assert_eq!(asked, E_NOINTERFACE);
    let query: super::Query = unsafe { method(signature, 0) };
    let id = ID3D12RootSignature::IID;
    let asked = unsafe { query(signature, &raw const id, std::ptr::null_mut()) };
    assert_eq!(asked, E_POINTER);
    assert_eq!(release(signature), 1);
    assert_eq!(release(signature), 0);
}

/// Cases 8.66 to 8.68: a root signature from the PC's serialization of
/// one root constant, its console flags cleared; refusals; the object;
/// the PC's deserializer reading our blob back and refusing a cut or
/// garbled one.
#[test]
fn root_signatures() {
    let bytes = serialized_constant();
    let id = ID3D12RootSignature::IID;
    let null = std::ptr::null_mut();
    let (pointer, length) = (bytes.as_ptr(), bytes.len());
    let mut signature = null;
    let made = unsafe {
        create_root_signature(null, 0, pointer, length, &raw const id, &raw mut signature)
    };
    assert_eq!(made, S_OK);
    root_signature_object(signature);
    let refusals = [
        unsafe {
            create_root_signature(
                null,
                0,
                std::ptr::null(),
                8,
                &raw const id,
                &raw mut signature,
            )
        },
        unsafe { create_root_signature(null, 0, pointer, 0, &raw const id, &raw mut signature) },
    ];
    assert_eq!(refusals, [E_INVALIDARG; 2]);
    let unknown = GUID::from_u128(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef);
    let mut out = std::ptr::dangling_mut();
    let made = unsafe {
        create_root_signature(null, 0, pointer, length, &raw const unknown, &raw mut out)
    };
    assert_eq!((made, out), (E_NOINTERFACE, null));
    let made =
        unsafe { create_root_signature(null, 0, pointer, length, &raw const id, null.cast()) };
    assert_eq!(made, S_FALSE);
    let reader = ID3D12RootSignatureDeserializer::IID;
    let mut deserializer = null;
    let read = unsafe {
        create_deserializer(
            pointer.cast(),
            length,
            &raw const reader,
            &raw mut deserializer,
        )
    };
    assert_eq!(read, S_OK);
    let deserializer = unsafe { ID3D12RootSignatureDeserializer::from_raw(deserializer) };
    let found = unsafe { deserializer.GetRootSignatureDesc() };
    let read_back = unsafe { &*found };
    assert_eq!((read_back.NumParameters, read_back.Flags.0), (1, 2));
    for garbled in [bytes[..length - 3].to_vec(), vec![0xEE_u8; 48]] {
        let mut out = null;
        let read = unsafe {
            create_deserializer(
                garbled.as_ptr().cast(),
                garbled.len(),
                &raw const reader,
                &raw mut out,
            )
        };
        assert!(read < 0, "{read:#x}");
    }
}

/// Case 8.69: a command signature needs a description and, with
/// arguments counted, the arguments; none counted gives an empty layout;
/// the arguments are copied when made; it counts its references as COM
/// does; no out pointer, no id.
#[test]
fn command_signatures() {
    let id = ID3D12CommandSignature::IID;
    let null = std::ptr::null_mut();
    let mut out = null;
    let none = unsafe {
        create_command_signature(null, std::ptr::null(), null, &raw const id, &raw mut out)
    };
    assert_eq!(none, E_INVALIDARG);
    let mut arguments = [[2_u32, 0, 0, 0], [6, 1, 4, 0]];
    let counted = CommandDescription {
        stride: 36,
        count: 2,
        arguments: std::ptr::null(),
        node_mask: 0,
    };
    let refused = unsafe {
        create_command_signature(null, &raw const counted, null, &raw const id, &raw mut out)
    };
    assert_eq!(refused, E_INVALIDARG);
    let empty = CommandDescription {
        count: 0,
        ..counted
    };
    assert_eq!(
        unsafe {
            create_command_signature(null, &raw const empty, null, &raw const id, &raw mut out)
        },
        S_OK
    );
    assert_eq!(
        unsafe { layout(out) }.map(|(stride, arguments)| (stride, arguments.len())),
        Some((36, 0))
    );
    assert_eq!(release(out), 0);
    let given = CommandDescription {
        arguments: arguments.as_ptr(),
        ..counted
    };
    assert_eq!(
        unsafe {
            create_command_signature(null, &raw const given, null, &raw const id, &raw mut out)
        },
        S_OK
    );
    arguments[1][2] = 9;
    assert_ne!(arguments[1], [6, 1, 4, 0]);
    assert_eq!(
        unsafe { layout(out) }.map(|(_, arguments)| arguments[1]),
        Some([6, 1, 4, 0])
    );
    assert_eq!(ask(out, 0, &id), (S_OK, out));
    assert_eq!((release(out), release(out)), (1, 0));
    assert_eq!(
        unsafe {
            create_command_signature(
                null,
                &raw const given,
                null,
                &raw const id,
                std::ptr::null_mut(),
            )
        },
        S_FALSE
    );
    let mut nothing = std::ptr::dangling_mut();
    let unasked = unsafe {
        create_command_signature(
            null,
            &raw const given,
            null,
            std::ptr::null(),
            &raw mut nothing,
        )
    };
    assert_eq!((unasked, nothing), (E_NOINTERFACE, null));
    assert_eq!(unsafe { layout(std::ptr::null()) }, None);
}

/// A console sampler description with the filters, mip filter, reduction,
/// address mode, levels and comparison given; the rest zero.
fn console(
    filters: (u32, u32, u32),
    reduction: u32,
    address: u32,
    levels: (f32, f32),
    comparison: u32,
) -> [u32; 27] {
    let mut words = [0_u32; 27];
    (words[1], words[2], words[3]) = filters;
    words[5] = reduction;
    words[6..9].copy_from_slice(&[address; 3]);
    words[9] = levels.0.to_bits();
    words[10] = levels.1.to_bits();
    words[13] = 9;
    words[16] = comparison;
    words
}

/// Cases 8.70 to 8.72 with values of their own: filters, comparisons,
/// levels of detail, address modes and bias, the bias read from word 12,
/// where the game's sampler builder puts it, and never from word 11.
#[test]
fn samplers() {
    let plain = pc_sampler(&console((1, 0, 2), 0, 3, (0.0, 640.0), 0), false);
    assert_eq!(
        (plain[0], plain[1], plain[6], f32::from_bits(plain[12])),
        (0x05, 3, 1, 640.0)
    );
    let compared = pc_sampler(&console((1, 0, 2), 0, 3, (0.0, 640.0), 6), false);
    assert_eq!((compared[0], compared[6]), (0x85, 6));
    let anisotropic = pc_sampler(&console((3, 2, 1), 0, 3, (0.0, 8.0), 0), false);
    assert_eq!((anisotropic[0], anisotropic[5]), (0x55, 9));
    let minimum = pc_sampler(&console((0, 0, 1), 1, 3, (0.0, 8.0), 4), false);
    assert_eq!((minimum[0] >> 7, minimum[6]), (2, 1));
    let levels = |mip: u32, least: f32, most: f32| {
        let words = pc_sampler(&console((0, 0, mip), 0, 3, (least, most), 0), false);
        (f32::from_bits(words[11]), f32::from_bits(words[12]))
    };
    assert_eq!(levels(0, 2.0, 7.0), (2.0, 2.0));
    assert_eq!(levels(1, f32::NAN, 6.0), (0.0, 6.0));
    assert_eq!(levels(1, f32::INFINITY, 6.0), (f32::MAX, f32::MAX));
    assert_eq!(levels(2, 6.0, 3.0), (6.0, 6.0));
    assert_eq!(levels(2, 1.5, f32::NAN), (1.5, 1.5));
    assert_eq!(
        levels(2, f32::NEG_INFINITY, f32::INFINITY),
        (f32::MIN, f32::MAX)
    );
    for (given, taken) in [(0, 3), (7, 3), (2, 2), (4, 4), (5, 5)] {
        assert_eq!(
            pc_sampler(&console((0, 0, 1), 0, given, (0.0, 1.0), 0), false)[1],
            taken
        );
    }
    let bias = |word: usize, value: f32| {
        let mut words = console((0, 0, 1), 0, 1, (0.0, 1.0), 0);
        words[word] = value.to_bits();
        f32::from_bits(pc_sampler(&words, false)[4])
    };
    assert_eq!(
        (
            bias(12, 30.0),
            bias(12, -30.0),
            bias(12, f32::NAN),
            bias(12, 2.5),
            bias(12, -1.75)
        ),
        (15.99, -16.0, 0.0, 2.5, -1.75)
    );
    assert_eq!((bias(11, -1.75), bias(11, 2.5)), (0.0, 0.0));
    assert_eq!(
        pc_sampler(&console((0, 0, 1), 0, 1, (0.0, 1.0), 42), false)[6],
        1
    );
}

/// A console sampler description as the game's sampler builder writes one
/// from a record's filter `flags` and `anisotropy`: bit 0 a linear mip
/// filter, bit 2 linear magnification, bit 4 linear minification, 0x40
/// anisotropic; magnification and minification bilinear 1 where linear,
/// anisotropic bilinear 3 where anisotropic and anisotropic point 2 else,
/// the mip filter linear 2 or point 1, the depth filter following
/// magnification, wrap on every axis, levels 0 to 12 and no comparison.
fn built(flags: u32, anisotropy: u32) -> [u32; 27] {
    let mut words = [0_u32; 27];
    let either = |bit: u32| {
        if flags & 0x40 != 0 {
            3
        } else {
            2 - (flags >> bit & 1)
        }
    };
    words[1] = either(2);
    words[2] = either(4);
    words[3] = 1 + (flags & 1);
    words[4] = 1 + (flags >> 2 & 1);
    words[6..9].copy_from_slice(&[1; 3]);
    words[10] = 12.0_f32.to_bits();
    words[13] = anisotropy & 0x1F;
    words[16] = 1;
    words
}

/// The game's samplers as its builder writes them: point records, with
/// no linear bit and an anisotropy of one, are point filters on every
/// axis and level; linear ones trilinear, anisotropic ones anisotropic at
/// their anisotropy; one linear only in minification blends only there;
/// and anisotropic point past one sample stays anisotropic.
#[test]
fn the_games_point_samplers_stay_point() {
    let point = pc_sampler(&built(0, 1), false);
    assert_eq!((point[0], point[5]), (0x00, 1));
    let none = pc_sampler(&built(0, 0), false);
    assert_eq!((none[0], none[5]), (0x00, 1));
    let trilinear = pc_sampler(&built(0x15, 1), false);
    assert_eq!((trilinear[0], trilinear[5]), (0x15, 1));
    let bilinear = pc_sampler(&built(0x14, 1), false);
    assert_eq!(bilinear[0], 0x14);
    let anisotropic = pc_sampler(&built(0x55, 8), false);
    assert_eq!((anisotropic[0], anisotropic[5]), (0x55, 8));
    let minified = pc_sampler(&built(0x11, 1), false);
    assert_eq!(minified[0], 0x11);
    let mut spread = built(0, 4);
    spread[3] = 2;
    assert_eq!(pc_sampler(&spread, false)[0..6], [0x55, 1, 1, 1, 0, 4]);
}

/// An anisotropic sampler whose mip filter is point or none keeps a point
/// mip filter where the card filters anisotropically with one, the game's
/// anisotropic records with no linear mip bit among them, and blends two
/// levels where it does not; one whose mip filter is linear blends two
/// either way, and plain filters keep their own. A border colour's parts
/// are held to 0 to 1, NaN taken as 0.
#[test]
fn anisotropic_samplers_keep_point_mips_where_the_card_does() {
    for (mip, kept, blended) in [(1, 0x54, 0x55), (0, 0x54, 0x55), (2, 0x55, 0x55)] {
        let words = console((3, 3, mip), 0, 3, (0.0, 8.0), 0);
        assert_eq!(pc_sampler(&words, true)[0], kept, "mip filter {mip}");
        assert_eq!(pc_sampler(&words, false)[0], blended, "mip filter {mip}");
    }
    assert_eq!(
        pc_sampler(&built(0x54, 8), true)[0..6],
        [0x54, 1, 1, 1, 0, 8]
    );
    assert_eq!(pc_sampler(&built(0x55, 8), true)[0], 0x55);
    assert_eq!(pc_sampler(&built(0x15, 1), true)[0], 0x15);
    assert_eq!(pc_sampler(&built(0, 1), true)[0], 0x00);
    let minimum = pc_sampler(&console((2, 2, 1), 1, 3, (0.0, 8.0), 0), true);
    assert_eq!(minimum[0], 0x154);
    let mut coloured = console((1, 1, 2), 0, 4, (0.0, 8.0), 0);
    for (at, value) in [(17, f32::NAN), (18, 2.0), (19, -1.0), (20, 0.5)] {
        coloured[at] = value.to_bits();
    }
    let made = pc_sampler(&coloured, true);
    let parts: Vec<f32> = made[7..11]
        .iter()
        .map(|&bits| f32::from_bits(bits))
        .collect();
    assert_eq!(parts, [0.0, 1.0, 0.0, 0.5]);
}

/// Pouring ranges: a source range split over two destination ranges, a
/// null range on each side passed over, and the copy ending when the
/// destinations run out.
#[test]
fn ranges_poured() {
    let destinations = [(0x1000, 2), (0, 5), (0x2000, 3)];
    let sources = [(0x3000, 4), (0, 2), (0x4000, 3)];
    let copies = poured(&destinations, &sources, 16);
    assert_eq!(
        copies,
        [
            (0x1000, 0x3000, 2),
            (0x2000, 0x3020, 2),
            (0x2020, 0x4000, 1)
        ]
    );
}

/// Spec 05 3.11.2's sizes with numbers of our own: a capped card keeps
/// 262,144 slots just below its null slot, the first a view of nothing
/// that ends the title slots and the rest scratch, and mirrors what is
/// left below them, cutting a larger title heap, a smaller one leaving
/// null slots between its own and the scratch; an uncapped card with twins
/// keeps up to 2^20 right past the title's slots in a heap of 2^22; an
/// asked scratch is held between 262,144 and half the views; without a
/// card all is mirrored.
#[test]
fn view_heaps_are_sized() {
    let capped = view_sizing(900_000, Some(999_999), false, None);
    assert_eq!(
        (
            capped.slots,
            capped.scratch,
            capped.mirrored,
            capped.cut,
            capped.ring
        ),
        (1_000_000, 262_143, 737_855, true, 737_856)
    );
    let small = view_sizing(40_000, Some(999_999), false, None);
    assert_eq!(
        (small.scratch, small.mirrored, small.cut, small.ring),
        (262_143, 40_000, false, 737_856)
    );
    let twins = view_sizing(700_000, Some(2_097_151), true, None);
    assert_eq!(
        (
            twins.slots,
            twins.scratch,
            twins.mirrored,
            twins.cut,
            twins.ring
        ),
        (4_194_304, 1_048_576, 700_000, false, 700_000)
    );
    assert_eq!(
        view_sizing(1_000, Some(999_999), false, Some(12_345)).scratch,
        262_143
    );
    let asked = view_sizing(1_000, Some(999_999), false, Some(600_001));
    assert_eq!((asked.scratch, asked.ring), (499_997, 500_002));
    let none = view_sizing(640, None, false, None);
    assert_eq!(
        (none.slots, none.mirrored, none.ring),
        (640 + 1_048_576, 640, 640)
    );
}

/// Translated programs are told the title slots a capped card's view heap
/// keeps for the title's own as the heap is laid out, with or without
/// scratch asked: the mirrored slots of a heap cut, and the slot of every
/// heap left a view of nothing before its first scratch slot, however
/// large its title heap, so no title slot below them is ever scratch; an
/// uncapped card's programs are told none.
#[test]
fn programs_are_told_the_title_slots_heaps_show() {
    use ravana_programs::emit::binding::title_slots;
    for asked in [None, Some(12_345), Some(393_216), Some(600_001)] {
        let shown = title_slots(999_999, asked);
        let cut = view_sizing(u32::MAX, Some(999_999), false, asked);
        assert!(cut.cut);
        assert_eq!((cut.mirrored, cut.ring), (shown, shown + 1), "{asked:?}");
        for count in [1_000, 40_000, 600_000, 737_855, 900_000] {
            let laid = view_sizing(count, Some(999_999), false, asked);
            assert_eq!(laid.ring, shown + 1, "{count} {asked:?}");
            assert_eq!(laid.ring + laid.scratch, 999_999, "{count} {asked:?}");
            assert!(laid.mirrored <= shown && laid.ring > shown);
        }
        for twins in [false, true] {
            assert_eq!(title_slots(2_097_151, asked), 0);
            let laid = view_sizing(40_000, Some(2_097_151), twins, asked);
            assert_eq!(laid.ring, laid.mirrored);
        }
    }
    assert_eq!(title_slots(999_999, None), 737_855);
    assert_eq!(title_slots(999_999, Some(393_216)), 606_783);
}

/// Where programs report their reads, a capped card's view heap keeps its
/// last scratch slot, the one below the null slot, for the view the
/// reports land in: the scratch starts where it did and ends a slot short,
/// the mirrored slots and the heap as they were.
#[test]
fn reports_take_the_slot_below_the_null_slot() {
    use ravana_programs::emit::binding::report_slot;
    for asked in [None, Some(393_216)] {
        let laid = view_sizing(900_000, Some(999_999), false, asked);
        let kept = laid.keeping_report();
        assert_eq!(
            (kept.slots, kept.mirrored, kept.cut, kept.ring),
            (laid.slots, laid.mirrored, laid.cut, laid.ring)
        );
        assert_eq!(laid.ring + laid.scratch, 999_999);
        assert_eq!(kept.ring + kept.scratch, report_slot(999_999));
    }
}

/// Where programs report their events, a view heap keeps the slot two
/// below its null slot for the view they land in, and the slot past it, on
/// a capped card or not and whatever else it keeps: the scratch starts
/// where it did and ends short of them, the mirrored slots and the heap as
/// they were; a heap whose scratch ends below them keeps it whole.
#[test]
fn events_take_the_slot_two_below_the_null_slot() {
    use ravana_programs::emit::binding::events_slot;
    for (null, twins) in [(999_999, false), (2_097_151, false), (2_097_151, true)] {
        for count in [1_000, 900_000, 2_000_000, u32::MAX] {
            let laid = view_sizing(count, Some(null), twins, None);
            let reported = laid.keeping_report();
            for (from, kept) in [
                (laid, laid.keeping_events(null)),
                (reported, reported.keeping_events(null)),
            ] {
                assert_eq!(
                    (kept.slots, kept.mirrored, kept.cut, kept.ring),
                    (laid.slots, laid.mirrored, laid.cut, laid.ring)
                );
                assert_eq!(
                    kept.ring + kept.scratch,
                    (from.ring + from.scratch).min(events_slot(null)),
                    "{null} {twins} {count}"
                );
            }
        }
    }
    let small = view_sizing(1_000, Some(2_097_151), false, None);
    assert_eq!(small.keeping_events(2_097_151), small);
}

/// A stride table holds a word for every index a program may read: 2^21
/// for a capped heap of a million slots, every slot of a larger heap.
#[test]
fn stride_tables_hold_every_index_read() {
    assert_eq!(crate::descriptor::pc::stride_bytes(1_000_000), 8 << 20);
    assert_eq!(crate::descriptor::pc::stride_bytes(4_194_304), 16 << 20);
}

/// Spec 05 3.25.1 and 3.25.2 on a ring of 64: runs come from the cursor
/// on, never wrap round the end, a run no free stretch holds is refused
/// and longer ones after it without a search, until slots come back.
#[test]
fn scratch_runs() {
    let mut ring = Ring::new(64);
    assert_eq!(ring.take(40), Some(0));
    assert_eq!(ring.take(20), Some(40));
    assert_eq!(ring.take(5), None);
    assert_eq!(ring.take(9), None);
    ring.give_back(10, 8);
    assert_eq!(ring.take(9), None);
    assert_eq!(ring.take(8), Some(10));
    ring.give_back(0, 10);
    ring.give_back(60, 4);
    assert_eq!(ring.take(14), None);
    assert_eq!(ring.take(4), Some(60));
    assert_eq!(ring.take(10), Some(0));
    assert_eq!(ring.take(0), None);
    assert_eq!(ring.take(65), None);
}

/// Spec 05 3.14.6 at its plainest: a view names the copy's own format, or
/// one of a typeless copy's family; a typed copy keeps its own; another
/// family is refused; the console's 16-bit depth formats are the PC's.
#[test]
fn view_formats() {
    assert_eq!(view_format(28, 0), Some(28));
    assert_eq!(view_format(28, 28), Some(28));
    assert_eq!(view_format(27, 29), Some(29));
    assert_eq!(view_format(28, 29), Some(28));
    assert_eq!(view_format(28, 41), None);
    assert_eq!(view_format(44, 119), Some(46));
    assert_eq!(view_format(27, 0), None);
    assert_eq!(view_format(27, 86), Some(28));
    assert_eq!(view_format(10, 67), Some(10));
    assert_eq!(view_format(27, 41), None);
}

/// On the card: a shader-visible sampler heap gets its card side at its
/// first asking, a sampler written before then made on it and one written
/// after made at once, a slot never written left null; a table's card
/// handle is its slot in the card side and none past the heap; a view
/// heap keeps scratch after its title slots, taken in runs a list carves
/// from a block of its own and given back when the list holding them is
/// reset.
#[test]
fn card_sides_of_heaps() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if crate::host::host().is_none() {
        return;
    }
    let (made, samplers) = heap(1, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let state = unsafe { Object::<DescriptorHeap>::state(samplers) };
    let before = console((1, 0, 2), 0, 3, (0.0, 6.0), 0);
    let start = state.start();
    unsafe { console_sampler(std::ptr::null_mut(), &raw const before, start + 3 * 16) };
    let Some(card) = state.card_side() else {
        panic!("no card side of a sampler heap");
    };
    assert_eq!(card.sizing().mirrored, 16);
    assert!(card.shows(3));
    let after = pc_sampler(&console((0, 0, 1), 0, 1, (0.0, 2.0), 0), false);
    unsafe { sampler(std::ptr::null_mut(), &raw const after, start + 5 * 16) };
    assert!(card.shows(5));
    assert!(!card.shows(0));
    assert_eq!(gpu_table((start + 5 * 16) as u64), Some(card.gpu(5)));
    assert_eq!(gpu_table((start + 16 * 16) as u64), None);
    let (made, views) = heap(0, 1_000, 1, (0, 0));
    assert_eq!(made, S_OK);
    let Some(view_card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        panic!("no card side of a view heap");
    };
    assert_eq!(view_card.sizing().mirrored, 1_000);
    let Some(host) = crate::host::host() else {
        return;
    };
    let mut list = HostList::fresh(host).unwrap();
    let first = list.take_slots(&view_card, 3).unwrap();
    assert!(first >= 1_000);
    let next = list.take_slots(&view_card, 2).unwrap();
    assert_eq!(next, first + 3);
    assert!(list.close().is_ok());
    assert!(list.reset().is_ok());
    assert_eq!(view_card.take(5), Some(first + SLOT_BLOCK));
    view_card.give_back(first + SLOT_BLOCK, 5);
    assert_eq!((release(samplers), release(views)), (0, 0));
}

/// A title resource at `address`: a buffer of `width` bytes for dimension
/// 1, else a 2D texture of 64 by 32 texels with `flags`.
fn resource_at(address: u64, dimension: u32, width: u64, flags: u32) -> *mut c_void {
    let buffer = dimension == 1;
    let description = ResourceDescription {
        dimension,
        width: if buffer { width } else { 64 },
        height: if buffer { 1 } else { 32 },
        depth_or_array: 1,
        mips: 1,
        format: if buffer { 0 } else { 28 },
        samples: 1,
        layout: u32::from(buffer),
        flags,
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
    out
}

/// On the card, spec 06 3.6.5 at its plainest: a constant view's range
/// and a buffer view's whole buffer are asked of one copy, joined; a
/// shader-resource view of a texture asks for its upload and wants its
/// copy in the shader-read states; an unordered view of another marks
/// its copy written and wants it in unordered access; an empty slot asks
/// nothing.
#[test]
fn views_made_readable() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (made, views) = heap(0, 8, 0, (0, 0));
    assert_eq!(made, S_OK);
    let Some(host) = crate::host::host() else {
        assert_eq!(release(views), 0);
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192];
    let start = title.as_ptr().expose_provenance() as u64;
    let buffer = resource_at(start, 1, 8192, 0);
    let read = resource_at(0x7740_0000_0000, 3, 0, 0);
    let written = resource_at(0x7740_0010_0000, 3, 0, UNORDERED);
    let handle = |slot: u32| state.handle(slot).unwrap();
    let null = std::ptr::null_mut();
    let words = [
        u32::try_from(start & 0xFFFF_FFFF).unwrap(),
        u32::try_from(start >> 32).unwrap(),
        256,
        0,
    ];
    unsafe { constant(null, &raw const words, handle(0)) };
    unsafe { shader_resource(null, read, std::ptr::null(), handle(1)) };
    unsafe { unordered(null, written, null, std::ptr::null(), handle(2)) };
    unsafe { shader_resource(null, buffer, std::ptr::null(), handle(3)) };
    let mut list = HostList::fresh(host).unwrap();
    for slot in 0..5 {
        readable(host, &mut list, state, slot, true);
    }
    let asked: Vec<(u64, u64)> = list
        .steps()
        .iter()
        .filter_map(|step| match *step {
            Step::Refresh { from, to, .. } => Some((from, to)),
            Step::Copy { .. } | Step::Expand(_) | Step::Fill { .. } | Step::Placed(_) => None,
        })
        .collect();
    assert_eq!(asked, [(start, start + 8192)]);
    assert_eq!(list.uploads().len(), 1);
    let states: Vec<(u32, bool)> = list
        .noted()
        .iter()
        .map(|noted| (noted.start, noted.copy.is_written()))
        .collect();
    assert_eq!(states, [(SHADER_READ, false), (UNORDERED_ACCESS, true)]);
    drop(list);
    for object in [buffer, read, written, views] {
        assert_eq!(release(object), 0);
    }
    drop(title);
}

/// A buffer view of `count` elements from `first` in `format` with
/// `stride`, raw when `raw`.
const fn buffer(format: u32, first: u64, count: u32, stride: u32, raw: bool) -> BufferView {
    BufferView {
        format,
        first,
        count,
        stride,
        raw,
    }
}

/// Spec 05 3.14.5 with values of our own: a structured view whose start
/// in the copy lies on 16 bytes over whole dwords is made raw, one that
/// does not keeps its stride and is refused off an element; typed and raw
/// views move their first element by the buffer's place in the copy; the
/// PC refuses raw views off 16 bytes, typeless and block formats, empty
/// views, strides past 2,048 and views past the copy's end.
#[test]
fn buffer_views_placed_in_copies() {
    let structured = buffer(0, 2, 10, 24, false);
    assert_eq!(
        placed_in_copy(structured, 32, 4096),
        Some(buffer(39, 20, 60, 0, true))
    );
    assert_eq!(placed_in_copy(structured, 8, 4096), None);
    assert_eq!(
        placed_in_copy(structured, 24, 4096),
        Some(buffer(0, 3, 10, 24, false))
    );
    let typed = buffer(41, 3, 5, 0, false);
    assert_eq!(
        placed_in_copy(typed, 64, 4096),
        Some(buffer(41, 19, 5, 0, false))
    );
    assert_eq!(placed_in_copy(typed, 64, 90), None);
    assert_eq!(placed_in_copy(typed, 6, 4096), None);
    let raw = buffer(39, 4, 8, 0, true);
    assert_eq!(
        placed_in_copy(raw, 16, 4096),
        Some(buffer(39, 8, 8, 0, true))
    );
    assert_eq!(placed_in_copy(raw, 4, 4096), None);
    assert_eq!(placed_in_copy(buffer(27, 0, 4, 0, false), 0, 4096), None);
    assert_eq!(placed_in_copy(buffer(71, 0, 4, 0, false), 0, 4096), None);
    assert_eq!(placed_in_copy(buffer(41, 0, 0, 0, false), 0, 4096), None);
    assert_eq!(
        placed_in_copy(buffer(0, 1, 2, 2052, false), 0, 1 << 20),
        None
    );
}

/// A buffer view's fields come from a shader-resource view's union at
/// word 4 and an unordered view's at word 2, and go back the same way, an
/// unordered view's counter cleared.
#[test]
fn buffer_view_words() {
    let shader = [41, 1, 0x1688, 0, 3, 1, 5, 0, 0, 0];
    assert_eq!(
        BufferView::of(&shader, false),
        buffer(41, (1 << 32) + 3, 5, 0, false)
    );
    let mut unordered = [0, 1, 7, 0, 9, 16, 0x40, 0, 0, 0];
    let view = BufferView::of(&unordered, true);
    assert_eq!(view, buffer(0, 7, 9, 16, false));
    buffer(39, 12, 36, 0, true).write(&mut unordered, true);
    assert_eq!(unordered, [39, 1, 12, 0, 36, 0, 0, 0, 1, 0]);
}

/// On the card: a shader-visible view heap's card side shows a structured
/// view of a buffer object made raw and a typed one, and a placed raw view
/// of the buffer's memory, while a typeless typed view of it stays null.
#[test]
fn buffer_views_on_the_card() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (made, views) = heap(0, 8, 1, (0, 0));
    assert_eq!(made, S_OK);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        assert_eq!(release(views), 0);
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = resource_at(start, 1, 8192, 0);
    let handle = |slot: u32| state.handle(slot).unwrap();
    let null = std::ptr::null_mut();
    let structured: [u32; 10] = [0, 1, 0x1688, 0, 4, 0, 32, 16, 0, 0];
    let typed: [u32; 10] = [41, 1, 0x1688, 0, 0, 0, 64, 0, 0, 0];
    let typeless: [u32; 10] = [27, 1, 0x1688, 0, 0, 0, 64, 0, 0, 0];
    unsafe { shader_resource(null, object, &raw const structured, handle(0)) };
    unsafe { shader_resource(null, object, &raw const typed, handle(1)) };
    unsafe { shader_resource(null, object, &raw const typeless, handle(2)) };
    let mut placed_view = [0_u32; 16];
    placed_view[..10].copy_from_slice(&[39, 1, 0x1688, 0, 0, 0, 16, 0, 1, 0]);
    placed_view[10] = u32::try_from((start + 256) & 0xFFFF_FFFF).unwrap();
    placed_view[11] = u32::try_from((start + 256) >> 32).unwrap();
    let mut placed_buffer = [0_u32; 14];
    placed_buffer[0] = 1;
    placed_buffer[4] = 64;
    unsafe {
        placed_resource(
            null,
            &raw const placed_buffer,
            &raw const placed_view,
            handle(3),
        );
    };
    assert_eq!(
        (card.shows(0), card.shows(1), card.shows(2), card.shows(3)),
        (true, true, false, true)
    );
    assert_eq!(
        (
            card.stride(0),
            card.stride(1),
            card.stride(2),
            card.stride(3)
        ),
        (16, 4, 0, 1)
    );
    assert!(card.strides().is_some());
    drop(card);
    for made in [object, views] {
        assert_eq!(release(made), 0);
    }
    drop(title);
}

/// The 14 words of a 64 by 32 2D texture in 8-bit RGBA, one level.
fn texture_words() -> [u32; 14] {
    let mut words = [0_u32; 14];
    words[0] = 3;
    words[4] = 64;
    words[6] = 32;
    words[7] = 1 | 1 << 16;
    words[8] = 28;
    words[9] = 1;
    words
}

/// Spec 07 3.7: a placed texture's resource object is made once for its
/// address and description, the padding words left out of the key, and
/// another for another address; a buffer's description gives none; the
/// words read back as the description they hold.
#[test]
fn placed_textures_stand_once() {
    let mut words = texture_words();
    let description = description_of(&words);
    assert_eq!(
        (description.dimension, description.width, description.height),
        (3, 64, 32)
    );
    assert_eq!(
        (
            description.depth_or_array,
            description.mips,
            description.format
        ),
        (1, 1, 28)
    );
    let first = placed_texture(0x7750_0000_0000, &words).unwrap();
    words[1] = 0xDEAD;
    words[13] = 0xBEEF;
    assert_eq!(placed_texture(0x7750_0000_0000, &words), Some(first));
    let other = placed_texture(0x7750_0010_0000, &words).unwrap();
    assert_ne!(other, first);
    words[0] = 1;
    assert_eq!(placed_texture(0x7750_0020_0000, &words), None);
}

/// On the card: a placed view of a texture written into a shader-visible
/// heap shows the null until a draw asks for its slot, which makes the
/// texture's copy and the view.
#[test]
fn placed_texture_views_on_the_card() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (made, views) = heap(0, 4, 1, (0, 0));
    assert_eq!(made, S_OK);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        assert_eq!(release(views), 0);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let mut view = [0_u32; 16];
    view[..6].copy_from_slice(&[28, 4, 0x1688, 0, 0, 1]);
    view[10] = 0x0030_0000;
    view[11] = 0x7750;
    let words = texture_words();
    let handle = state.handle(1).unwrap();
    let null = std::ptr::null_mut();
    unsafe { placed_resource(null, &raw const words, &raw const view, handle) };
    assert!(!card.shows(1));
    rebuild_slot(host, &card, state, 1, true);
    assert!(card.shows(1));
    drop(card);
    assert_eq!(release(views), 0);
}

/// A shader-resource view of a buffer with `words` as its description.
fn buffer_of(words: [u32; 10]) -> TitleView {
    TitleView::Resource {
        resource: 0,
        description: Some(words),
    }
}

/// Spec 05 3.14.7 and its cases 16 and 27 with values of our own: typed
/// buffer views give their format's bytes, integer ones marked and signed
/// ones marked twice; structured views give their stride, raw views 1;
/// texture views, views without a description and constant views 0; a
/// placed unordered view of a buffer reads its fields from word 2.
#[test]
fn stride_words() {
    let typed = |format: u32| buffer_of([format, 1, 0x1688, 0, 0, 0, 4, 0, 0, 0]);
    assert_eq!(stride_word(Some(&typed(12))), 8 | 1 << 31);
    assert_eq!(stride_word(Some(&typed(59))), 2 | 1 << 31 | 1 << 30);
    assert_eq!(stride_word(Some(&typed(10))), 8);
    let structured = buffer_of([0, 1, 0x1688, 0, 0, 0, 4, 24, 0, 0]);
    assert_eq!(stride_word(Some(&structured)), 24);
    let raw = buffer_of([39, 1, 0x1688, 0, 0, 0, 4, 0, 1, 0]);
    assert_eq!(stride_word(Some(&raw)), 1);
    let texture = buffer_of([28, 4, 0x1688, 0, 0, 1, 0, 0, 0, 0]);
    assert_eq!(stride_word(Some(&texture)), 0);
    let whole = TitleView::Resource {
        resource: 0,
        description: None,
    };
    assert_eq!(stride_word(Some(&whole)), 0);
    let constant = TitleView::Constant {
        address: 0x1000,
        size: 256,
    };
    assert_eq!(stride_word(Some(&constant)), 0);
    assert_eq!(stride_word(None), 0);
    let mut resource = [0_u32; 14];
    resource[0] = 1;
    let mut view = [0_u32; 16];
    view[..6].copy_from_slice(&[12, 1, 0, 0, 4, 0]);
    let placed = TitleView::Placed {
        unordered: true,
        resource,
        view,
    };
    assert_eq!(stride_word(Some(&placed)), 8 | 1 << 31);
}

/// A constant buffer's slot is marked where constant buffers are marked,
/// with no stride and no integer format, and 0 where they are not; any
/// other view's word is its stride word either way.
#[test]
fn constant_slots_are_marked() {
    let constant = TitleView::Constant {
        address: 0x1000,
        size: 256,
    };
    assert_eq!(slot_word(Some(&constant), true), CONSTANT_MARK);
    assert_eq!(slot_word(Some(&constant), false), 0);
    assert_eq!(CONSTANT_MARK & (((1 << 30) - 1) | (1 << 31)), 0);
    let typed = buffer_of([12, 1, 0x1688, 0, 0, 0, 4, 0, 0, 0]);
    assert_eq!(slot_word(Some(&typed), true), stride_word(Some(&typed)));
    let texture = buffer_of([28, 4, 0x1688, 0, 0, 1, 0, 0, 0, 0]);
    assert_eq!(slot_word(Some(&texture), true), 0);
    assert_eq!(slot_word(None, true), 0);
}

/// Words of a placed raw view of 16 dwords at `address`, and of the
/// buffer it lies in.
fn placed_raw(address: u64) -> ([u32; 14], [u32; 16]) {
    let mut resource = [0_u32; 14];
    resource[0] = 1;
    resource[4] = 64;
    let mut view = [0_u32; 16];
    view[..10].copy_from_slice(&[39, 1, 0x1688, 0, 0, 0, 16, 0, 1, 0]);
    view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(address >> 32).unwrap();
    (resource, view)
}

/// The readers the binder's fresh tables use, with values of our own: a
/// constant view gives its address and bytes; a typed buffer view gives
/// its buffer's start and its first element's bytes, a placed buffer
/// view its address; an empty slot gives neither.
#[test]
fn view_addresses() {
    let (made, views) = heap(0, 8, 0, (0, 0));
    assert_eq!(made, S_OK);
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let handle = |slot: u32| state.handle(slot).unwrap();
    let null = std::ptr::null_mut();
    let start = 0x7760_0000_0000_u64;
    let object = resource_at(start, 1, 8192, 0);
    let words = [0x4000_u32, 0x77, 512, 0];
    unsafe { constant(null, &raw const words, handle(0)) };
    let typed: [u32; 10] = [41, 1, 0x1688, 0, 6, 0, 4, 0, 0, 0];
    unsafe { shader_resource(null, object, &raw const typed, handle(1)) };
    let (resource, view) = placed_raw(start + 256);
    unsafe { placed_resource(null, &raw const resource, &raw const view, handle(2)) };
    assert_eq!(
        unsafe { constant_view(handle(0)) },
        Some((0x77_0000_4000, 512))
    );
    assert_eq!(unsafe { constant_view(handle(1)) }, None);
    assert_eq!(unsafe { view_address(handle(0)) }, Some(0x77_0000_4000));
    assert_eq!(unsafe { view_address(handle(1)) }, Some(start + 24));
    assert_eq!(unsafe { view_address(handle(2)) }, Some(start + 256));
    assert_eq!(unsafe { view_address(handle(3)) }, None);
    let structure: [u32; 10] = [0, 11, 0x1688, 0, 0x5000, 0x77, 0, 0, 0, 0];
    unsafe { shader_resource(null, null, &raw const structure, handle(4)) };
    assert_eq!(unsafe { view_address(handle(4)) }, Some(0x77_0000_5000));
    for made in [object, views] {
        assert_eq!(release(made), 0);
    }
}

/// On the card: the view of a title slot is made into a scratch slot of
/// the card side with its stride word, as an entry of a fresh table is;
/// an empty title slot gives the null and a word of 0.
#[test]
fn views_made_into_other_slots() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (made, views) = heap(0, 8, 1, (0, 0));
    assert_eq!(made, S_OK);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        assert_eq!(release(views), 0);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = resource_at(start, 1, 8192, 0);
    let typed: [u32; 10] = [41, 1, 0x1688, 0, 0, 0, 64, 0, 0, 0];
    let handle = state.handle(2).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), object, &raw const typed, handle) };
    let scratch = card.take(1).unwrap();
    assert!(make_slot_at(host, &card, state, 2, scratch, true).0);
    assert_eq!(card.stride(scratch), 4);
    assert!(!make_slot_at(host, &card, state, 5, scratch, true).0);
    assert_eq!(card.stride(scratch), 0);
    card.give_back(scratch, 1);
    drop(card);
    for made in [object, views] {
        assert_eq!(release(made), 0);
    }
    drop(title);
}

/// On the card: what a view made into a list's scratch slot keeps alive
/// goes to that list, never into the heap's own holds, and the list keeps
/// it past the slot's give-back until its reset; something the heap was
/// given to hold for a scratch slot goes with the slot when it comes back.
#[test]
fn scratch_views_are_kept_by_their_list() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (made, views) = heap(0, 8, 1, (0, 0));
    assert_eq!(made, S_OK);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        assert_eq!(release(views), 0);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = resource_at(start, 1, 8192, 0);
    let typed: [u32; 10] = [41, 1, 0x1688, 0, 0, 0, 64, 0, 0, 0];
    let handle = state.handle(2).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), object, &raw const typed, handle) };
    let mut list = HostList::fresh(host).unwrap();
    let slot = list.take_slots(&card, 1).unwrap();
    let (made_view, shown) = make_slot_at(host, &card, state, 2, slot, true);
    let copy = match &shown {
        Some(Held::Memory(copy)) => Some(Arc::clone(copy)),
        _ => None,
    };
    list.keep_shown(shown);
    let in_heap = card.holds(slot);
    let counted = copy.as_ref().map(Arc::strong_count);
    assert!(list.close().is_ok());
    list.let_slots_go();
    let back = card.scratch_held();
    let kept_past_back = (list.shown_kept(), copy.as_ref().map(Arc::strong_count));
    assert!(list.reset().is_ok());
    let kept_past_reset = (list.shown_kept(), copy.as_ref().map(Arc::strong_count));
    let other = card.take(1).unwrap();
    card.hold(other, copy.clone().map(Held::Memory));
    let held_here = card.holds(other);
    card.give_back(other, 1);
    let let_go = !card.holds(other);
    drop(list);
    drop(copy);
    drop(card);
    for made in [object, views] {
        assert_eq!(release(made), 0);
    }
    drop(title);
    assert!(made_view);
    assert!(!in_heap);
    let counted = counted.expect("a buffer view keeps its copy alive");
    assert_eq!(back, (0, 0));
    assert_eq!(kept_past_back, (1, Some(counted)));
    assert_eq!(kept_past_reset, (0, Some(counted - 1)));
    assert!(held_here && let_go);
}

/// On the card, spec 05 3.26.2 step 2: with no title heaps the fallback
/// heaps are bound, one shader-visible descriptor each; a view heap with
/// its card side takes the views' place and is kept by the list while the
/// samplers' fallback stays.
#[test]
fn heaps_bound_with_fallbacks() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (made, views) = heap(0, 8, 1, (0, 0));
    assert_eq!(made, S_OK);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        assert_eq!(release(views), 0);
        return;
    };
    let Some(host) = crate::host::host() else {
        return;
    };
    let [view_fallback, sampler_fallback] = fallback_heaps(host).unwrap().clone();
    for fallback in [&view_fallback, &sampler_fallback] {
        let description = unsafe { fallback.GetDesc() };
        assert_eq!(description.NumDescriptors, 1);
        assert_eq!(description.Flags.0, 1);
    }
    let mut list = HostList::fresh(host).unwrap();
    let none = heaps_for(host, &mut list, [0, 0]).unwrap();
    assert!(none[0] == view_fallback && none[1] == sampler_fallback);
    let before = Arc::strong_count(&card);
    let bound = heaps_for(host, &mut list, [views.expose_provenance(), 0]).unwrap();
    assert!(bound[0] == *card.heap() && bound[1] == sampler_fallback);
    assert_eq!(Arc::strong_count(&card), before + 1);
    drop(list);
    assert_eq!(Arc::strong_count(&card), before);
    drop(card);
    assert_eq!(release(views), 0);
}

/// On the card, spec 05 3.27.1: a constant view near the end of a buffer
/// object is found in that object's copy by its own bytes, not by the
/// 256 bytes it is rounded to, so its card address lies on 256 bytes and
/// the slot shows it.
#[test]
fn constant_views_find_their_buffers() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (made, views) = heap(0, 8, 1, (0, 0));
    assert_eq!(made, S_OK);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        assert_eq!(release(views), 0);
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192];
    let base = title.as_ptr().expose_provenance().next_multiple_of(256) + 16;
    let start = base as u64;
    let object = resource_at(start, 1, 3900, 0);
    let address = start + 3840;
    let words = [
        u32::try_from(address & 0xFFFF_FFFF).unwrap(),
        u32::try_from(address >> 32).unwrap(),
        32,
        0,
    ];
    let null = std::ptr::null_mut();
    unsafe { constant(null, &raw const words, state.handle(1).unwrap()) };
    assert!(card.shows(1));
    drop(card);
    for made in [object, views] {
        assert_eq!(release(made), 0);
    }
    drop(title);
}

/// Shader and unordered views fit their copies, with shapes of our own:
/// levels and slices past the copy's are cut and a first one past them
/// refused; a 2D view of an array becomes its first slice, its later
/// words moved along; cubes need six slices a cube; a stencil read takes
/// the second plane and other views the first; kinds of another
/// dimension or samples, and unordered cubes, are refused.
#[test]
fn texture_views_fit_their_shapes() {
    let flat = Shape {
        dimension: 3,
        samples: 1,
        slices: 1,
        levels: 4,
    };
    let array = Shape { slices: 6, ..flat };
    let cubes = Shape { slices: 12, ..flat };
    let sampled = Shape {
        samples: 4,
        levels: 1,
        ..flat
    };
    let volume = Shape {
        dimension: 4,
        slices: 8,
        ..flat
    };
    let all = u32::MAX;
    let one = 0x3F80_0000;
    let shader = |words: [u32; 8]| {
        let mut full = [0_u32; 10];
        full[..2].copy_from_slice(&words[..2]);
        full[2] = 0x1688;
        full[4..10].copy_from_slice(&words[2..]);
        full
    };
    let viewed = |words: [u32; 8], shape: Shape| texture_fit(shader(words), shape, false);
    assert_eq!(
        viewed([28, 4, 1, all, 0, 0, 0, 0], flat),
        Some(shader([28, 4, 1, all, 0, 0, 0, 0]))
    );
    assert_eq!(
        viewed([28, 4, 2, 5, 0, 0, 0, 0], flat),
        Some(shader([28, 4, 2, 2, 0, 0, 0, 0]))
    );
    assert_eq!(viewed([28, 4, 4, all, 0, 0, 0, 0], flat), None);
    assert_eq!(
        viewed([28, 4, 1, all, 0, one, 0, 0], array),
        Some(shader([28, 5, 1, all, 0, 1, 0, one]))
    );
    assert_eq!(
        viewed([28, 5, 0, all, 4, 10, 0, 0], array),
        Some(shader([28, 5, 0, all, 4, 2, 0, 0]))
    );
    assert_eq!(
        viewed([47, 4, 0, all, 0, 0, 0, 0], flat),
        Some(shader([47, 4, 0, all, 1, 0, 0, 0]))
    );
    assert_eq!(
        viewed([28, 4, 0, all, 1, 0, 0, 0], flat),
        Some(shader([28, 4, 0, all, 0, 0, 0, 0]))
    );
    assert_eq!(
        viewed([28, 9, 0, all, 0, 0, 0, 0], cubes),
        Some(shader([28, 9, 0, all, 0, 0, 0, 0]))
    );
    assert_eq!(viewed([28, 9, 0, all, 0, 0, 0, 0], flat), None);
    assert_eq!(
        viewed([28, 10, 0, all, 6, 0, 0, 0], cubes),
        Some(shader([28, 10, 0, all, 6, 1, 0, 0]))
    );
    assert_eq!(viewed([28, 10, 0, all, 12, 1, 0, 0], cubes), None);
    assert_eq!(
        viewed([28, 8, 0, all, 0, 0, 0, 0], volume),
        Some(shader([28, 8, 0, all, 0, 0, 0, 0]))
    );
    assert_eq!(viewed([28, 4, 0, all, 0, 0, 0, 0], volume), None);
    assert_eq!(
        viewed([28, 6, 0, 0, 0, 0, 0, 0], sampled),
        Some(shader([28, 6, 0, 0, 0, 0, 0, 0]))
    );
    assert_eq!(viewed([28, 6, 0, 0, 0, 0, 0, 0], flat), None);
    assert_eq!(viewed([28, 4, 0, all, 0, 0, 0, 0], sampled), None);
    let written = |words: [u32; 6]| {
        let mut full = [0_u32; 10];
        full[..6].copy_from_slice(&words);
        full
    };
    let unordered = |words: [u32; 6], shape: Shape| texture_fit(written(words), shape, true);
    assert_eq!(
        unordered([28, 4, 1, 1, 0, 0], flat),
        Some(written([28, 4, 1, 0, 0, 0]))
    );
    assert_eq!(
        unordered([28, 4, 2, 0, 0, 0], array),
        Some(written([28, 5, 2, 0, 1, 0]))
    );
    assert_eq!(unordered([28, 4, 4, 0, 0, 0], flat), None);
    assert_eq!(
        unordered([28, 8, 1, 2, all, 0], volume),
        Some(written([28, 8, 1, 2, all, 0]))
    );
    assert_eq!(
        unordered([28, 8, 1, 2, 9, 0], volume),
        Some(written([28, 8, 1, 2, 2, 0]))
    );
    assert_eq!(unordered([28, 9, 0, 0, 0, 0], cubes), None);
}

/// Spec 05's marks, with values of their own: a round asked and not begun
/// yet begins after now and needs no asking; once the round asked last
/// has begun, the next one is asked.
#[test]
fn marks_name_a_round_that_begins_after_now() {
    use crate::descriptor::aside::round_after;
    assert_eq!(round_after(5, 3), (5, false));
    assert_eq!(round_after(5, 5), (6, true));
    assert_eq!(round_after(0, 0), (1, true));
}

/// A constant view views at most 64 KiB, rounded up to 256 bytes, and
/// nothing for a view of none.
#[test]
fn constant_views_view_whole_256s() {
    use crate::descriptor::pc::constant_bytes;
    assert_eq!(constant_bytes(0), 0);
    assert_eq!(constant_bytes(1), 256);
    assert_eq!(constant_bytes(300), 512);
    assert_eq!(constant_bytes(65_536), 65_536);
    assert_eq!(constant_bytes(70_000), 65_536);
}

/// A view of a token's texture is named whole under the last kind, by the
/// token's 40 bits a record carries and its pattern's number, both back
/// from its words; a payload of 0 there is still nothing, and bits past 40,
/// no bits at all or a pattern past the last name nothing.
#[test]
fn token_records_round_trip() {
    let named = Named::Token {
        bits: 5 << 24 | 0x12_3456,
        pattern: 77,
    };
    let (i, g) = record::words(named).unwrap();
    assert_eq!(g >> 30, 3);
    assert_eq!(record::named(i, g), named);
    assert_eq!(record::named(0, 3 << 30), Named::Nothing);
    assert_eq!(record::words(Named::Nothing), Some((0, 3 << 30)));
    let past = Named::Token {
        bits: 1 << 40,
        pattern: 0,
    };
    assert_eq!(record::words(past), None);
    let none = Named::Token {
        bits: 0,
        pattern: 3,
    };
    assert_eq!(record::words(none), None);
    let last = Named::Token {
        bits: 1 << 24,
        pattern: record::MOST_PATTERNS,
    };
    assert_eq!(record::words(last), None);
}

/// A placed view the title writes with a token where its address goes
/// becomes a record of the token's view, whatever `RAVANA_VIEW_INLINE`
/// says, decoded with the token whole in its address words again, and is
/// no texture event; the device's object asked for at a token is none,
/// with success.
#[test]
fn token_views_are_recorded_whole() {
    crate::resource::events::TESTED.set(true);
    let token = tokens::TOKEN_BIT | 3 << 24 | 9;
    let mut resource = [0_u32; 14];
    resource[0] = 3;
    resource[4] = 64;
    resource[6] = 64;
    resource[7] = 1 | 7 << 16;
    resource[8] = 28;
    resource[9] = 1;
    let mut view = [0_u32; 16];
    view[0] = 28;
    view[1] = 4;
    view[2] = 0x1688;
    view[4] = 2;
    view[5] = u32::MAX;
    view[10] = u32::try_from(token & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(token >> 32).unwrap();
    let mut slot = [0_u32; 8];
    let handle = slot.as_mut_ptr().expose_provenance();
    unsafe {
        placed_resource(
            std::ptr::null_mut(),
            &raw const resource,
            &raw const view,
            handle,
        );
    }
    let (i, g) = unsafe { record::read(handle, VIEW_TAG) }.unwrap();
    let Named::Token { bits, .. } = record::named(i, g) else {
        panic!("not a token's record");
    };
    assert_eq!(tokens::from_record(bits), token);
    let Some(TitleView::Placed { view: back, .. }) = decode(i, g) else {
        panic!("no view");
    };
    assert_eq!(u64::from(back[11]) << 32 | u64::from(back[10]), token);
    assert_eq!(back[4], 2);
    let written = TitleView::Placed {
        unordered: false,
        resource,
        view,
    };
    assert!(!crate::resource::events::takes(&written));
    assert_eq!(placed_texture(token, &resource), None);
    let description = description_of(&resource);
    let mut object = std::ptr::dangling_mut::<c_void>();
    let made = unsafe {
        create_at(
            std::ptr::null_mut(),
            token,
            &raw const description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut object,
        )
    };
    assert_eq!(made, S_OK);
    assert!(object.is_null());
}

/// Spec 05 3.12 step 7.3 with views of buffer memory left to the draws on
/// this thread: a structured buffer view and a constant view written into
/// a view heap with a card side, not for a draw, are not made, the buffer
/// view's slot holding no stride word; made for a draw, both show and the
/// buffer view's stride word is written.
#[test]
fn buffer_views_left_to_draws() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let (made, views) = heap(0, 8, 1, (0, 0));
    assert_eq!(made, S_OK);
    let Some(card) = (unsafe { heap_of(views.expose_provenance()) }) else {
        assert_eq!(release(views), 0);
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let handle = |slot: u32| state.handle(slot).unwrap();
    let title = vec![0_u8; 8192];
    let start = title.as_ptr().expose_provenance() as u64;
    let buffer = resource_at(start, 1, 8192, 0);
    let constants = vec![0_u8; 8192];
    let base = (constants.as_ptr().expose_provenance().next_multiple_of(256) + 16) as u64;
    let held = resource_at(base, 1, 3900, 0);
    let address = base + 3840;
    let words = [
        u32::try_from(address & 0xFFFF_FFFF).unwrap(),
        u32::try_from(address >> 32).unwrap(),
        32,
        0,
    ];
    let structured: [u32; 10] = [0, 1, 0x1688, 0, 4, 0, 32, 16, 0, 0];
    let null = std::ptr::null_mut();
    TESTED.set(true);
    unsafe { shader_resource(null, buffer, &raw const structured, handle(0)) };
    unsafe { constant(null, &raw const words, handle(1)) };
    TESTED.set(false);
    assert!(!card.shows(0) && !card.shows(1));
    assert_eq!(card.stride(0), 0);
    rebuild_slot(host, &card, state, 0, true);
    rebuild_slot(host, &card, state, 1, true);
    assert!(card.shows(0) && card.shows(1));
    assert_eq!(card.stride(0), 16);
    drop(card);
    for made in [buffer, held, views] {
        assert_eq!(release(made), 0);
    }
    drop((title, constants));
}
