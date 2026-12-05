//! Spec 05 3.20 on the card: a slot the texture pass makes for a texture
//! not filled yet shows the grey stand-in until the submission whose
//! lead-in records its first upload, or until the submission of the list
//! it waits for has run; a draw's own slots show the copy at once; the
//! texture slot a table made afresh reads stands in only for a copy made
//! within the last second.

use ravana_programs::native::ResourceKind;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, ID3D12DescriptorHeap,
};

use super::copy_slots::{pattern, release, title_texture};
use super::rounds::heap;
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::pc::{PcHeap, rebuild_slot};
use crate::descriptor::standin::{Until, after, set_on, show, swap};
use crate::descriptor::write::shader_resource;
use crate::draw::binder::{DESCRIPTOR_BYTES, Fresh, Heaps};
use crate::draw::plan::{Entry, SlotPlan};
use crate::draw::run::CardHeaps;
use crate::host::Host;
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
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

/// The bytes of a view heap's slot on `host`.
fn descriptor_size(host: &Host) -> usize {
    let size = unsafe {
        host.device()
            .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
    };
    usize::try_from(size).unwrap()
}

/// The `size` bytes a 2D shader view of the stand-in makes on `host`,
/// written into a heap of its own.
fn stand_in(host: &Host, size: usize) -> Vec<u8> {
    let device = host.device();
    let description = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: 1,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
        NodeMask: 0,
    };
    let staging: ID3D12DescriptorHeap =
        unsafe { device.CreateDescriptorHeap(&raw const description) }.unwrap();
    let spare = unsafe { staging.GetCPUDescriptorHandleForHeapStart() };
    assert!(show(
        device,
        spare,
        &[28, 4, 0x1688, 0, 0, u32::MAX, 0, 0, 0, 0]
    ));
    let at = std::ptr::with_exposed_provenance::<u8>(spare.ptr);
    unsafe { std::slice::from_raw_parts(at, size) }.to_vec()
}

/// Runs on `host` a submission of `list`.
fn run_list(host: &Host, list: HostList) {
    Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    }
    .run(host);
}

/// Runs on `host` a submission of one list, asking the upload of the title
/// texture at `upload` when it is not 0.
fn submit(host: &Host, upload: usize) {
    let mut list = HostList::fresh(host).unwrap();
    if upload != 0 {
        assert!(unsafe { ask_upload(&mut list, upload) });
    }
    assert!(list.close().is_ok());
    run_list(host, list);
}

/// The plan of a table of one shader view its program reads.
fn table_plan() -> SlotPlan {
    SlotPlan {
        slot: 1,
        cbv: false,
        uav: false,
        highest: 0,
        entries: vec![Entry {
            offset: 0,
            kind: ResourceKind::Srv,
        }],
        views: Vec::new(),
        descriptors: vec![(0, 0)],
    }
}

/// A shader view the texture pass makes of a texture before a lead-in
/// records its first upload shows the stand-in, the very descriptor a 2D
/// view of the stand-in makes; the submission whose lead-in records the
/// upload makes the slot again over the copy before its list runs. A view
/// of integers takes no stand-in.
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
    after(Until::List(u64::MAX), false, || {
        rebuild_slot(host, &card, title, 4, true);
    });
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

/// A draw's own slots show the copy of a texture not filled yet at once,
/// never the stand-in, as its list asks for the upload in its own
/// submission: the slot it reads at a dword of a table and the scratch
/// slot of a table made afresh. The texture slot that table reads is made
/// in place for programs that pick it by index and shows the stand-in, its
/// copy made a moment ago, until the submission fills it.
#[test]
fn draws_show_their_textures_at_once() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let _on = On::new();
    let size = descriptor_size(host);
    let stand_in = stand_in(host, size);
    let (made, views) = heap(0, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title: &'static DescriptorHeap = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let (memory, texture) = title_texture(&pattern(23));
    let (other_memory, other) = title_texture(&pattern(29));
    let read = title.handle(4).unwrap();
    let tabled = title.handle(6).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), read) };
    unsafe { shader_resource(std::ptr::null_mut(), other, std::ptr::null(), tabled) };
    let plan = table_plan();
    let table = Fresh {
        handle: tabled as u64,
        count: 1,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    let mut list = HostList::fresh(host).unwrap();
    let mut heaps = CardHeaps {
        host,
        list: &mut list,
        title: [views.expose_provenance(), 0],
    };
    heaps.ready(read as u64, 0, false);
    let scratch = heaps.fresh(&table).unwrap() / DESCRIPTOR_BYTES;
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
    let (other_copy, _) = unsafe { copy_of(other.expose_provenance(), Ask::Peek) }.unwrap();
    assert!(!copy.filled() && !other_copy.filled());
    assert_ne!(slot_bytes(&card, 4, size), stand_in);
    assert_ne!(slot_bytes(&card, scratch, size), stand_in);
    assert_eq!(slot_bytes(&card, 6, size), stand_in);
    assert!(list.close().is_ok());
    run_list(host, list);
    assert!(copy.filled() && other_copy.filled());
    assert_ne!(slot_bytes(&card, 6, size), stand_in);
    drop((copy, other_copy));
    assert_eq!(
        (release(views), release(texture), release(other)),
        (0, 0, 0)
    );
    drop((memory, other_memory));
}

/// A slot the texture pass makes shows the stand-in for a copy not filled
/// yet until the submission of the list it waits for has run, then its
/// copy, whatever that holds, at the next swap: a texture whose upload
/// never comes is not grey for good.
#[test]
fn stand_ins_wait_no_longer_than_their_list() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let _on = On::new();
    let size = descriptor_size(host);
    let stand_in = stand_in(host, size);
    let (made, views) = heap(0, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let (memory, texture) = title_texture(&pattern(37));
    let handle = title.handle(5).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), handle) };
    let mut list = HostList::fresh(host).unwrap();
    after(Until::List(list.number()), false, || {
        rebuild_slot(host, &card, title, 5, true);
    });
    assert_eq!(slot_bytes(&card, 5, size), stand_in);
    swap(host);
    assert_eq!(slot_bytes(&card, 5, size), stand_in);
    assert!(list.close().is_ok());
    run_list(host, list);
    swap(host);
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
    assert!(!copy.filled());
    assert_ne!(slot_bytes(&card, 5, size), stand_in);
    drop(copy);
    assert_eq!((release(views), release(texture)), (0, 0));
    drop(memory);
}

/// The texture slot a table made afresh reads shows the copy at once when
/// that was made more than a second before, filled or not.
#[test]
fn tables_show_older_copies_at_once() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let _on = On::new();
    let size = descriptor_size(host);
    let stand_in = stand_in(host, size);
    let (made, views) = heap(0, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let (memory, texture) = title_texture(&pattern(43));
    let handle = title.handle(7).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), handle) };
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Make) }.unwrap();
    let waited = std::time::Instant::now();
    while copy.fresh() && waited.elapsed() < std::time::Duration::from_secs(3) {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!copy.fresh() && !copy.filled());
    let plan = table_plan();
    let table = Fresh {
        handle: handle as u64,
        count: 1,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    let mut list = HostList::fresh(host).unwrap();
    let mut heaps = CardHeaps {
        host,
        list: &mut list,
        title: [views.expose_provenance(), 0],
    };
    assert!(heaps.fresh(&table).is_some());
    assert_ne!(slot_bytes(&card, 7, size), stand_in);
    drop(list);
    drop(copy);
    assert_eq!((release(views), release(texture)), (0, 0));
    drop(memory);
}
