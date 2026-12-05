//! Spec 05 3.20 on the card: a slot of a texture not filled yet shows the
//! grey stand-in, and its copy from the submission whose lead-in records
//! its first upload on, scratch slots of tables made afresh too.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, ID3D12DescriptorHeap,
};

use super::copy_slots::{pattern, release, title_texture};
use super::rounds::heap;
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::pc::{PcHeap, make_slot_at, rebuild_slot};
use crate::descriptor::standin::{set_on, show, take_noted};
use crate::descriptor::write::shader_resource;
use crate::host::Host;
use crate::list::handoff::{Run, Side};
use crate::list::host::{HostList, Standing};
use crate::object::{Object, S_OK};
use crate::resource::copies::{Ask, ask_upload, copy_of};

/// The `size` bytes of PC slot `slot` of `card`.
fn slot_bytes(card: &PcHeap, slot: u32, size: usize) -> Vec<u8> {
    let at = std::ptr::with_exposed_provenance::<u8>(card.cpu(slot).ptr);
    unsafe { std::slice::from_raw_parts(at, size) }.to_vec()
}

/// Stand-ins on while it lives, off again when it goes.
pub(super) struct On;

impl On {
    /// Turns stand-ins on.
    pub(super) fn new() -> Self {
        set_on(true);
        Self
    }
}

impl Drop for On {
    /// Turns stand-ins off.
    fn drop(&mut self) {
        set_on(false);
    }
}

/// Runs on `host` a submission of one list, asking the upload of the title
/// texture at `upload` when it is not 0.
fn submit(host: &Host, upload: usize) {
    let mut list = HostList::fresh(host).unwrap();
    if upload != 0 {
        assert!(unsafe { ask_upload(&mut list, upload) });
    }
    assert!(list.close().is_ok());
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
}

/// A shader view of a texture whose copy is made for a draw before a
/// lead-in records its first upload shows the stand-in, the very
/// descriptor a 2D view of the stand-in makes; the submission whose
/// lead-in records the upload makes the slot again over the copy before
/// its list runs. A view of integers takes no stand-in.
#[test]
fn slots_stand_in_until_filled() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let _on = On::new();
    let device = host.device();
    let size =
        unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) };
    let size = usize::try_from(size).unwrap();
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: 1,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
        NodeMask: 0,
    };
    let staging: ID3D12DescriptorHeap =
        unsafe { device.CreateDescriptorHeap(&raw const description) }.unwrap();
    let spare = unsafe { staging.GetCPUDescriptorHandleForHeapStart() };
    let plain = [28, 4, 0x1688, 0, 0, u32::MAX, 0, 0, 0, 0];
    assert!(show(device, spare, &plain));
    let at = std::ptr::with_exposed_provenance::<u8>(spare.ptr);
    let stand_in = unsafe { std::slice::from_raw_parts(at, size) }.to_vec();
    assert!(!show(device, spare, &[42, 4, 0x1688, 0, 0, 1, 0, 0, 0, 0]));
    let (made, views) = heap(0, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let (memory, texture) = title_texture(&pattern(41));
    let handle = title.handle(4).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), handle) };
    rebuild_slot(host, &card, title, 4, true);
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
    assert_eq!(copy.uploaded_in(), 0);
    assert_eq!(slot_bytes(&card, 4, size), stand_in);
    submit(host, texture.expose_provenance());
    assert_ne!(copy.uploaded_in(), 0);
    assert_ne!(slot_bytes(&card, 4, size), stand_in);
    drop(copy);
    assert_eq!((release(views), release(texture)), (0, 0));
    drop(memory);
}

/// A scratch slot of a table made afresh that showed the stand-in, noted
/// on its list, shows it until that list's submission, whose lead-in
/// records the copy's first upload and which makes the slot again over
/// the copy before the list runs.
#[test]
fn fresh_slots_stand_in_until_filled() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let _on = On::new();
    let size = unsafe {
        host.device()
            .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
    };
    let size = usize::try_from(size).unwrap();
    let (made, views) = heap(0, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title: &'static DescriptorHeap = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let (memory, texture) = title_texture(&pattern(23));
    let handle = title.handle(6).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), handle) };
    let scratch = card.take(1).unwrap();
    take_noted();
    make_slot_at(host, &card, title, 6, scratch, true);
    let copy = take_noted().unwrap();
    let standing = slot_bytes(&card, scratch, size);
    let mut list = HostList::fresh(host).unwrap();
    list.note_standing(Standing {
        pc: std::sync::Arc::clone(&card),
        heap: title,
        title_slot: 6,
        pc_slot: scratch,
        copy: copy.clone(),
    });
    assert!(unsafe { ask_upload(&mut list, texture.expose_provenance()) });
    assert!(list.close().is_ok());
    assert_eq!(slot_bytes(&card, scratch, size), standing);
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
    assert!(copy.upgrade().is_some_and(|copy| copy.filled()));
    assert_ne!(slot_bytes(&card, scratch, size), standing);
    card.give_back(scratch, 1);
    drop(card);
    assert_eq!((release(views), release(texture)), (0, 0));
    drop(memory);
}
