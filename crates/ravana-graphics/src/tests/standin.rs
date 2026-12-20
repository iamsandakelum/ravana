//! Spec 05 3.20 on the card: a slot the texture pass makes for a texture
//! whose copy is not on the card yet keeps what it showed, never a stand-in,
//! until the submission that ran the copy's first upload has finished or
//! its upload ahead of the lists has landed, when the thread that saw it
//! land makes it, or, showing nothing, until the submission whose lead-in
//! records that upload goes to the card; a draw's own slots show the copy
//! at once; the texture slot a table made afresh reads waits only for a
//! copy made within the last second or one whose first upload is on its
//! way, as does a slot the title writes over such a copy; a slot left
//! showing nothing for want of its texture's copy is noted blank until it
//! shows something.

use ravana_programs::native::ResourceKind;
use windows::Win32::Graphics::Direct3D12::D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;

use super::copy_slots::{pattern, release, title_texture};
use super::rounds::heap;
use crate::descriptor::heap::DescriptorHeap;
use crate::descriptor::pc::{PcHeap, rebuild_slot};
use crate::descriptor::standin::{
    blank_count, counts, hold_counts, holding, is_blank, met, set_on, swap,
};
use crate::descriptor::write::shader_resource;
use crate::draw::binder::{DESCRIPTOR_BYTES, Fresh, Heaps};
use crate::draw::plan::{Entry, SlotPlan};
use crate::draw::run::CardHeaps;
use crate::host::Host;
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::object::{Object, S_OK};
use crate::resource::copies::{Ask, ask_upload, ask_upload_ahead, copy_of, on_card};

/// The `size` bytes of PC slot `slot` of `card`.
fn slot_bytes(card: &PcHeap, slot: u32, size: usize) -> Vec<u8> {
    let at = std::ptr::with_exposed_provenance::<u8>(card.cpu(slot).ptr);
    unsafe { std::slice::from_raw_parts(at, size) }.to_vec()
}

/// The waits for copies on while it lives, off again when it goes.
pub(super) struct On;

impl On {
    /// Turns the waits on.
    pub(super) fn new() -> Self {
        set_on(true);
        Self
    }
}

impl Drop for On {
    /// Turns the waits off.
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
        given: Vec::new(),
        given_key: 0,
        listed: None,
        listed_key: 0,
        records: Vec::new(),
        images: Vec::new(),
    }
}

/// A slot the texture pass makes for a texture whose copy is not on the
/// card keeps the null the title's write left it, holds no copy, shows no
/// stand-in and counts none standing in, and is held, a swap leaving it
/// so; the submission whose lead-in records the copy's first upload makes
/// it over the copy as it goes to the card, its lists running behind that
/// lead-in.
#[test]
fn held_slots_keep_what_they_showed_until_on_the_card() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let _on = On::new();
    let size = descriptor_size(host);
    let (made, views) = heap(0, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let (memory, texture) = title_texture(&pattern(41));
    let handle = title.handle(4).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), handle) };
    let null = slot_bytes(&card, 4, size);
    let (shown, _) = counts();
    let [begun, ..] = hold_counts();
    holding(false, || rebuild_slot(host, &card, title, 4, true));
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
    assert!(!on_card(&copy));
    assert_eq!(slot_bytes(&card, 4, size), null);
    assert!(card.held_texture(4).is_none());
    assert_eq!((counts().0, hold_counts()[0]), (shown, begun + 1));
    swap(host);
    assert_eq!(slot_bytes(&card, 4, size), null);
    submit(host, texture.expose_provenance());
    assert_ne!(slot_bytes(&card, 4, size), null);
    assert!(on_card(&copy));
    assert!(
        card.held_texture(4)
            .is_some_and(|held| std::sync::Arc::ptr_eq(&held, &copy))
    );
    drop(copy);
    assert_eq!((release(views), release(texture)), (0, 0));
    drop(memory);
}

/// A draw's own slots show the copy of a texture not on the card yet at
/// once, as its list asks for the upload in its own submission: the slot
/// it reads at a dword of a table and the scratch slot of a table made
/// afresh. The texture slot that table reads, made in place for programs
/// that pick it by index, keeps the null the title's write left it, its
/// copy made a moment ago, until the submission has run and the copy is
/// on the card.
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
    let null = slot_bytes(&card, 6, size);
    assert_eq!(slot_bytes(&card, 4, size), null);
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
    assert!(!on_card(&copy) && !on_card(&other_copy));
    assert_ne!(slot_bytes(&card, 4, size), null);
    assert_ne!(slot_bytes(&card, scratch, size), null);
    assert_eq!(slot_bytes(&card, 6, size), null);
    assert!(list.close().is_ok());
    run_list(host, list);
    assert!(on_card(&copy) && on_card(&other_copy));
    swap(host);
    assert_ne!(slot_bytes(&card, 6, size), null);
    drop((copy, other_copy));
    assert_eq!(
        (release(views), release(texture), release(other)),
        (0, 0, 0)
    );
    drop((memory, other_memory));
}

/// A slot the texture pass makes keeps what it showed while the copy's
/// first upload goes ahead of the lists on the copy queue, and is made
/// over the copy by the thread that saw that upload land, the copy then on
/// the card with no submission of the lists' run and no swap asked.
#[test]
fn holds_end_once_the_upload_ahead_has_landed() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let _on = On::new();
    let size = descriptor_size(host);
    let (made, views) = heap(0, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let (memory, texture) = title_texture(&pattern(37));
    let handle = title.handle(5).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), handle) };
    let null = slot_bytes(&card, 5, size);
    holding(false, || rebuild_slot(host, &card, title, 5, true));
    assert_eq!(slot_bytes(&card, 5, size), null);
    let mut asking = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload_ahead(&mut asking, texture.expose_provenance()) });
    assert!(asking.uploads().is_empty());
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
    crate::resource::ahead::wait_for(&copy);
    asking.recycle();
    assert!(copy.filled() && on_card(&copy));
    let made = (0..2_000).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(1));
        slot_bytes(&card, 5, size) != null
    });
    assert!(made);
    drop(copy);
    assert_eq!((release(views), release(texture)), (0, 0));
    drop(memory);
}

/// A view the title writes of a texture whose copy's first upload is on its
/// way, asked of a list not run yet, keeps the slot as it was, held, never
/// the copy unfilled; once that list's submission has run the next swap
/// makes it over the copy.
#[test]
fn title_writes_wait_for_copies_on_their_way() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let _on = On::new();
    let (made, views) = heap(0, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let (memory, texture) = title_texture(&pattern(31));
    let mut list = HostList::fresh(host).unwrap();
    assert!(unsafe { ask_upload(&mut list, texture.expose_provenance()) });
    let (copy, _) = unsafe { copy_of(texture.expose_provenance(), Ask::Peek) }.unwrap();
    assert!(!on_card(&copy));
    let [begun, ..] = hold_counts();
    let handle = title.handle(3).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), handle) };
    assert!(card.held_texture(3).is_none());
    assert_eq!(hold_counts()[0], begun + 1);
    assert!(list.close().is_ok());
    run_list(host, list);
    assert!(on_card(&copy));
    swap(host);
    assert!(
        card.held_texture(3)
            .is_some_and(|held| std::sync::Arc::ptr_eq(&held, &copy))
    );
    drop(copy);
    assert_eq!((release(views), release(texture)), (0, 0));
    drop(memory);
}

/// The texture slot a table made afresh reads shows the copy at once when
/// that was made more than a second before and no upload of it was asked,
/// filled or not.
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
    let (made, views) = heap(0, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let (memory, texture) = title_texture(&pattern(43));
    let handle = title.handle(7).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), handle) };
    let null = slot_bytes(&card, 7, size);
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
    assert_ne!(slot_bytes(&card, 7, size), null);
    drop(list);
    drop(copy);
    assert_eq!((release(views), release(texture)), (0, 0));
    drop(memory);
}

/// A slot left showing nothing for want of its texture's copy is noted
/// blank, as a submission going to the card counts it: the title's write
/// of a texture no copy is made of yet leaves the null, and the texture
/// pass's making keeps it while the copy goes up; the submission whose
/// lead-in records the copy's first upload shows it there as it goes to
/// the card, and the slot is blank no more, nor counted as one that
/// submission met.
#[test]
fn slots_showing_nothing_for_a_copy_are_noted_blank() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let _on = On::new();
    let size = descriptor_size(host);
    let (made, views) = heap(0, 16, 1, (0, 0));
    assert_eq!(made, S_OK);
    let title = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(card) = title.card_side() else {
        panic!("no card side of a view heap");
    };
    let (memory, texture) = title_texture(&pattern(43));
    let handle = title.handle(7).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), texture, std::ptr::null(), handle) };
    assert!(is_blank(handle));
    let null = slot_bytes(&card, 7, size);
    holding(false, || rebuild_slot(host, &card, title, 7, true));
    assert!(is_blank(handle));
    assert_eq!(slot_bytes(&card, 7, size), null);
    let (others, before) = (blank_count().saturating_sub(1), met());
    submit(host, texture.expose_provenance());
    assert_ne!(slot_bytes(&card, 7, size), null);
    assert!(!is_blank(handle));
    assert!(met().saturating_sub(before) <= u64::try_from(others).unwrap());
    assert_eq!((release(views), release(texture)), (0, 0));
    drop(memory);
}
