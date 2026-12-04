//! Spec 06 3.20's heap buffer pass on the card: a view heap's buffer
//! slots, as the slots made tell them, have their copies' ranges asked of
//! the list once a frame.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::{ID3D12DescriptorHeap, ID3D12Resource};
use windows::core::Interface;

use crate::descriptor::heap::{DescriptorHeap, create};
use crate::descriptor::write::{shader_resource, view_at};
use crate::draw::heap_pass::{buffer_pass, forget_heap, slot_made};
use crate::list::host::{HostList, Step};
use crate::object::{Object, S_OK, release};
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::{Resource, create_at};

/// A shader-visible title view heap of `count` slots.
fn view_heap(count: u32) -> *mut c_void {
    ravana_sys::probe::install();
    let description = [u64::from(count) << 32, 1, 0, 0];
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
    assert_eq!(made, S_OK);
    out
}

/// A title buffer of `width` bytes at `address`.
fn buffer_at(address: u64, width: u64) -> *mut c_void {
    let description = ResourceDescription {
        dimension: 1,
        width,
        height: 1,
        depth_or_array: 1,
        mips: 1,
        samples: 1,
        layout: 1,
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

/// A slot showing a view of a buffer, told as the title made it, has its
/// buffer's range asked of the list by the pass, and a second pass in the
/// same frame asks nothing.
#[test]
fn sweeps_buffer_slots() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let views = view_heap(16);
    let Some(host) = crate::host::host() else {
        assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
        return;
    };
    let heap = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192];
    let start = title.as_ptr().expose_provenance() as u64;
    let buffer = buffer_at(start, 8192);
    let handle = heap.handle(2).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), buffer, std::ptr::null(), handle) };
    let view = unsafe { view_at(handle) };
    assert_eq!(slot_made(heap, 2, view.as_ref(), false).len(), 0);
    let mut list = HostList::fresh(host).unwrap();
    buffer_pass(host, &mut list, heap);
    let asked: Vec<(u64, u64)> = list
        .steps()
        .iter()
        .filter_map(|step| match *step {
            Step::Refresh { from, to, .. } => Some((from, to)),
            _ => None,
        })
        .collect();
    assert_eq!(asked, [(start, start + 8192)]);
    buffer_pass(host, &mut list, heap);
    assert_eq!(list.steps().len(), 1);
    drop(list);
    forget_heap(heap);
    assert_eq!(unsafe { release::<Resource>(buffer) }, 0);
    assert_eq!(unsafe { release::<DescriptorHeap>(views) }, 0);
    drop(title);
}
