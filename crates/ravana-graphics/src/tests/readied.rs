//! Views a list readies once, standing on what they rest on alone with
//! `RAVANA_READY_STANDS`, on the card: a buffer view through a move of the
//! memory table's answers over other memory, readied again at a move over
//! its own; a texture's view through an event that makes slots again but
//! touches no copy it rests on, readied again once its copy is taken out;
//! and a constant view over a buffer object the processor writes, and a
//! table of a buffer view over one, readied again once a write lock opens
//! on the object, so the open object goes up ahead of the list. Without
//! the switch, any move of the answers or any such event readies every
//! view again. A table made afresh that two programs read readies the
//! entries each reads.

use std::ffi::c_void;
use std::sync::atomic::Ordering;

use ravana_programs::native::ResourceKind;
use windows::Win32::Graphics::Direct3D12::{ID3D12DescriptorHeap, ID3D12Resource};
use windows::core::Interface;

use super::method;
use crate::descriptor::heap::{DescriptorHeap, create};
use crate::descriptor::pc::Rests;
use crate::descriptor::record::{self, VIEW_TAG};
use crate::descriptor::write::{constant, shader_resource};
use crate::draw::binder::{Fresh, Heaps};
use crate::draw::plan::{Entry, SlotPlan};
use crate::draw::run::CardHeaps;
use crate::draw::tables::{FreshKey, records_hash_at};
use crate::host::Host;
use crate::list::host::HostList;
use crate::memory::finals::{Buffer, Lock};
use crate::memory::table::answers_moved_over;
use crate::memory::uploaded::{self, Creating};
use crate::object::{Object, S_OK};
use crate::resource::copies::{Ask, copy_of};
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::create_at;

/// A method taking only the object and giving a count.
type Count = unsafe extern "system" fn(*mut c_void) -> u32;

/// Title memory far from any other test's, which only the moves of the
/// memory table's answers these tests make reach.
const FAR: u64 = 0x7E5C_4000_0000;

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

/// A title object of `description` at `address`.
fn object_at(address: u64, description: &ResourceDescription) -> *mut c_void {
    let mut object = std::ptr::null_mut();
    let created = unsafe {
        create_at(
            std::ptr::null_mut(),
            address,
            description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut object,
        )
    };
    assert_eq!(created, S_OK);
    object
}

/// A buffer of 8 KiB over title memory at `start`.
fn buffer(start: u64) -> *mut c_void {
    let description = ResourceDescription {
        dimension: 1,
        width: 8192,
        height: 1,
        depth_or_array: 1,
        mips: 1,
        samples: 1,
        layout: 1,
        ..ResourceDescription::default()
    };
    object_at(start, &description)
}

/// A title texture of 64 by 32 texels in 8-bit RGBA at `address`, one
/// level, that the title fills.
fn texture(address: u64) -> *mut c_void {
    let description = ResourceDescription {
        dimension: 3,
        width: 64,
        height: 32,
        depth_or_array: 1,
        mips: 1,
        format: 28,
        samples: 1,
        ..ResourceDescription::default()
    };
    object_at(address, &description)
}

/// The plan of a table of one descriptor its program reads as `kind`.
fn plan_of(kind: ResourceKind) -> SlotPlan {
    SlotPlan {
        slot: 1,
        cbv: kind == ResourceKind::Cbv,
        uav: kind == ResourceKind::Uav,
        highest: 0,
        entries: vec![Entry { offset: 0, kind }],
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

/// The record at `handle`, as a list's readied views know it.
fn key_at(handle: usize) -> u64 {
    unsafe { record::read(handle, VIEW_TAG) }.map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i))
}

/// Has this test thread bind as play binds, views readied once and records
/// read once, by kind, the memory table's answers trusted by their regions,
/// the views standing alone when `alone`; or, `off`, none of it.
fn binding(alone: bool, off: bool) {
    crate::draw::tables::READY_TESTED.set(!off);
    crate::draw::tables::RECORDS_TESTED.set(!off);
    crate::draw::tables::KIND_TESTED.set(!off);
    crate::draw::tables::STANDS_TESTED.set(alone && !off);
    crate::memory::table::BY_REGION_TESTED.set((!off, false));
}

/// Binds `table`, read through title heaps `title`, on a new list on
/// `host`: the list, its view of the table made afresh and readied.
fn bound(host: &Host, title: [usize; 2], table: &Fresh<'_>) -> HostList {
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title,
    };
    assert!(card.fresh(table).is_some());
    list
}

/// A buffer view a list readied stands, with the views standing alone,
/// through a move of the memory table's answers over far memory, and is
/// readied again at a move over the buffer's own memory; the retries ride
/// out a move over a region hashed to the same place coming between.
/// Without the views standing alone, the move over far memory readies it
/// again.
#[test]
fn buffer_views_stand_through_moves_elsewhere() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let views = view_heap(16);
    let release: Count = unsafe { method(views, 0x10) };
    let Some(host) = crate::host::host() else {
        assert_eq!(unsafe { release(views) }, 0);
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = buffer(start);
    let typed: [u32; 10] = [41, 1, 0x1688, 0, 0, 0, 64, 0, 0, 0];
    let handle = state.handle(4).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), object, &raw const typed, handle) };
    let plan = plan_of(ResourceKind::Srv);
    let table = Fresh {
        handle: handle as u64,
        count: 1,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    let key = key_at(handle);
    let title_heaps = [views.expose_provenance(), 0];
    binding(true, false);
    let mut own_moved = None;
    let stood = (0..64).any(|_| {
        let mut list = bound(host, title_heaps, &table);
        let first = list.readied(key, false);
        answers_moved_over(FAR, 0x40);
        let after_far = list.readied(key, false);
        let standing = first == Some(Rests::Memory) && after_far == Some(Rests::Memory);
        if standing {
            answers_moved_over(start + 0x100, 0x40);
            own_moved = Some(list.readied(key, false));
        }
        standing
    });
    binding(false, false);
    let mut list = bound(host, title_heaps, &table);
    let before = list.readied(key, false);
    answers_moved_over(FAR, 0x40);
    let wiped = list.readied(key, false);
    drop(list);
    binding(false, true);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    assert!(
        stood,
        "a move over far memory readied the view again every time"
    );
    assert_eq!(
        own_moved,
        Some(None),
        "a move over its own memory left it readied"
    );
    assert_eq!(before, Some(Rests::Memory));
    assert_eq!(wiped, None);
}

/// A texture's view a list readied stands, with the views standing alone,
/// through an event that makes slots again but picks no copy, and is
/// readied again once its copy is taken out of its texture's slot. Without
/// the views standing alone, the event readies it again.
#[test]
fn texture_views_stand_while_their_copy_is_the_textures() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let views = view_heap(16);
    let release: Count = unsafe { method(views, 0x10) };
    let Some(host) = crate::host::host() else {
        assert_eq!(unsafe { release(views) }, 0);
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let object = texture(0x7743_0000_0000);
    let handle = state.handle(4).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), object, std::ptr::null(), handle) };
    let plan = plan_of(ResourceKind::Srv);
    let table = Fresh {
        handle: handle as u64,
        count: 1,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    let key = key_at(handle);
    let title_heaps = [views.expose_provenance(), 0];
    binding(false, false);
    let mut list = bound(host, title_heaps, &table);
    let before = list.readied(key, false);
    crate::descriptor::pc::remake_holding(host, |_| false);
    let wiped = list.readied(key, false);
    drop(list);
    binding(true, false);
    let mut list = bound(host, title_heaps, &table);
    let first = list.readied(key, false);
    crate::descriptor::pc::remake_holding(host, |_| false);
    let through_event = list.readied(key, false);
    let copy = unsafe { copy_of(object.expose_provenance(), Ask::Peek) }.map(|(copy, _)| copy);
    if let Some(copy) = &copy {
        copy.take_out();
    }
    let taken_out = list.readied(key, false);
    drop(list);
    drop(copy);
    binding(false, true);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    assert_eq!((before, wiped), (Some(Rests::Textures), None));
    assert_eq!(
        (first, through_event),
        (Some(Rests::Textures), Some(Rests::Textures))
    );
    assert_eq!(taken_out, None, "its copy taken out left it readied");
}

/// Write-combined memory of `size` bytes from `lowest` up, as the title
/// allocates it, marked so for the class of buffer objects.
fn combined_memory(lowest: usize, size: usize) -> Option<usize> {
    let placement = ravana_sys::vm::Placement {
        lowest,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement).ok()?;
    ravana_watch::notices::reserved(memory, size, (0x283, 0x2404));
    Some(memory)
}

/// A constant view over a buffer object the processor writes, readied once
/// by a list, is readied again, with the views standing alone, at the
/// list's next read of it once a write lock opened on the object, so the
/// object, open now, is noted to go up ahead of the list; while the lock
/// was closed nothing was noted.
#[test]
fn views_of_buffer_objects_are_readied_again_once_a_lock_opens() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::safe::install();
    let views = view_heap(16);
    let release: Count = unsafe { method(views, 0x10) };
    let Some(host) = crate::host::host() else {
        assert_eq!(unsafe { release(views) }, 0);
        return;
    };
    let Some(memory) = combined_memory(0x1F_4000_0000, 64 << 10) else {
        assert_eq!(unsafe { release(views) }, 0);
        return;
    };
    uploaded::TESTED.store(true, Ordering::Relaxed);
    let made = Buffer {
        flags: 4,
        memory,
        length: 0x1000,
    };
    uploaded::creating(Creating {
        bind: 8,
        flags: 0,
        allocates: true,
        initial_data: false,
        ring: false,
        object_ring: false,
        taken_ring: false,
    });
    let at = u64::try_from(memory).unwrap();
    uploaded::registering(at, 0x1000);
    let registered = uploaded::created(made);
    uploaded::create_ended();
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let words = [
        u32::try_from(at & 0xFFFF_FFFF).unwrap(),
        u32::try_from(at >> 32).unwrap(),
        256,
        0,
    ];
    let handle = state.handle(2).unwrap();
    unsafe { constant(std::ptr::null_mut(), &raw const words, handle) };
    let lock = Lock {
        pointer: memory,
        size: 0x1000,
        mode: 2,
        buffer: Some(made),
    };
    binding(true, false);
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: [views.expose_provenance(), 0],
    };
    card.ready(handle as u64, 0, false);
    card.ready(handle as u64, 0, false);
    let closed = card.list.open_uses().len();
    let opened = uploaded::locked(&lock);
    card.ready(handle as u64, 0, false);
    let open = card.list.open_uses().len();
    let unlocked = uploaded::unlocking(&lock);
    drop(list);
    binding(false, true);
    uploaded::released(memory);
    uploaded::TESTED.store(false, Ordering::Relaxed);
    assert_eq!(unsafe { release(views) }, 0);
    assert!(registered && opened && unlocked);
    assert_eq!((closed, open), (0, 1));
}

/// A buffer object the processor writes over the write-combined `memory`,
/// `length` bytes, made as the title makes one, its title resource made
/// inside the object's making: the resource, the buffer made, and whether
/// the making registered the object.
fn buffer_object(memory: usize, length: usize) -> (*mut c_void, Buffer, bool) {
    uploaded::creating(Creating {
        bind: 8,
        flags: 0,
        allocates: true,
        initial_data: false,
        ring: false,
        object_ring: false,
        taken_ring: false,
    });
    let description = ResourceDescription {
        dimension: 1,
        width: u64::try_from(length).unwrap(),
        height: 1,
        depth_or_array: 1,
        mips: 1,
        samples: 1,
        layout: 1,
        ..ResourceDescription::default()
    };
    let resource = object_at(u64::try_from(memory).unwrap(), &description);
    let made = Buffer {
        flags: 4,
        memory,
        length,
    };
    let registered = uploaded::created(made);
    uploaded::create_ended();
    (resource, made, registered)
}

/// A table of a buffer view over a buffer object the processor writes,
/// its views readied once by a list, stands as a table while no write
/// lock opens; once one opens on the object, the list's next bind of the
/// table readies the view again, with the views standing alone, so the
/// object, open now, is noted to go up ahead of the list.
#[test]
fn tables_over_buffer_objects_are_readied_again_once_a_lock_opens() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::safe::install();
    let views = view_heap(16);
    let release: Count = unsafe { method(views, 0x10) };
    let Some(host) = crate::host::host() else {
        assert_eq!(unsafe { release(views) }, 0);
        return;
    };
    let Some(memory) = combined_memory(0x1F_6000_0000, 64 << 10) else {
        assert_eq!(unsafe { release(views) }, 0);
        return;
    };
    uploaded::TESTED.store(true, Ordering::Relaxed);
    let (object, made, registered) = buffer_object(memory, 0x1000);
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let typed: [u32; 10] = [41, 1, 0x1688, 0, 0, 0, 64, 0, 0, 0];
    let handle = state.handle(4).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), object, &raw const typed, handle) };
    let plan = plan_of(ResourceKind::Srv);
    let table = Fresh {
        handle: handle as u64,
        count: 1,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    let lock = Lock {
        pointer: memory,
        size: 0x1000,
        mode: 2,
        buffer: Some(made),
    };
    binding(true, false);
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: [views.expose_provenance(), 0],
    };
    let bound = card.fresh(&table).is_some() && card.fresh(&table).is_some();
    let closed = card.list.open_uses().len();
    let opened = uploaded::locked(&lock);
    let again = card.fresh(&table).is_some();
    let open = card.list.open_uses().len();
    let unlocked = uploaded::unlocking(&lock);
    drop(list);
    binding(false, true);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    uploaded::released(memory);
    uploaded::TESTED.store(false, Ordering::Relaxed);
    assert_eq!(unsafe { release(views) }, 0);
    assert!(registered && bound && again && opened && unlocked);
    assert_eq!((closed, open), (0, 1));
}

/// A view of memory whose readying asked no copy of it, as none was had,
/// rests on the memory table's answers anywhere and the slots events made
/// again, as every view did before, so it is readied again as often; one
/// whose readying asked a copy rests on its own memory.
#[test]
fn views_of_memory_with_no_copy_rest_as_before() {
    use crate::descriptor::view::TitleView;
    use crate::draw::tables::Rested;
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let title = vec![0_u8; 4096];
    let address = title.as_ptr().expose_provenance() as u64;
    let view = TitleView::Constant { address, size: 256 };
    binding(true, false);
    let mut list = HostList::fresh(host).unwrap();
    let readying = list.readying();
    let none = list.rested(readying, Rests::Memory, Some(&view));
    let readying = list.readying();
    let found = list.find(host, address, 256);
    let asked = list.rested(readying, Rests::Memory, Some(&view));
    drop(list);
    binding(false, true);
    drop(title);
    assert!(matches!(none, Rested::Events { .. }), "{none:?}");
    assert!(found.is_some());
    assert!(
        matches!(asked, Rested::Memory { span, opened: None, .. } if span == (address, 256)),
        "{asked:?}"
    );
}

/// The plan of a table of three descriptors whose program reads those
/// `read` names, a shader resource each.
fn plan_reading(read: &[u32]) -> SlotPlan {
    SlotPlan {
        slot: 1,
        cbv: false,
        uav: false,
        highest: 16,
        entries: read
            .iter()
            .map(|&number| Entry {
                offset: 8 * number,
                kind: ResourceKind::Srv,
            })
            .collect(),
        views: Vec::new(),
        descriptors: read.iter().copied().zip(0..).collect(),
        given: Vec::new(),
        given_key: 0,
        listed: None,
        listed_key: 0,
        records: Vec::new(),
        images: Vec::new(),
    }
}

/// Two programs read one table made afresh at one place, as one count, of
/// two buffer views with a texture's view between them: the first the
/// buffer views alone, then the second all three, or the first again with a
/// root constant picking the texture's view too. The second bind readies
/// the texture's view the first did not read, and the table's readying then
/// covers the three, so the first program's bind after readies nothing more
/// and leaves it as it was. Before, the second bind took the first's
/// readying for its own, and the texture's view was never readied.
#[test]
fn tables_made_afresh_ready_the_entries_each_program_reads() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let views = view_heap(16);
    let release: Count = unsafe { method(views, 0x10) };
    let Some(host) = crate::host::host() else {
        assert_eq!(unsafe { release(views) }, 0);
        return;
    };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192];
    let start = title.as_ptr().expose_provenance() as u64;
    let object = buffer(start);
    let picture = texture(0x7747_0000_0000);
    let typed: [u32; 10] = [41, 1, 0x1688, 0, 0, 0, 64, 0, 0, 0];
    let none = std::ptr::null_mut();
    for slot in [4, 6] {
        let handle = state.handle(slot).unwrap();
        unsafe { shader_resource(none, object, &raw const typed, handle) };
    }
    let pictured_at = state.handle(5).unwrap();
    unsafe { shader_resource(none, picture, std::ptr::null(), pictured_at) };
    let (first, second) = (plan_reading(&[0, 2]), plan_reading(&[0, 1, 2]));
    let handle = state.handle(4).unwrap();
    let table = |plan, selected| Fresh {
        handle: handle as u64,
        count: 3,
        plan,
        selected,
        stores: false,
    };
    let pictured = key_at(pictured_at);
    let title_heaps = [views.expose_provenance(), 0];
    binding(true, false);
    let picked = [1];
    let mut seen = Vec::new();
    for (plan, selected) in [(&second, &[][..]), (&first, &picked[..])] {
        let mut list = HostList::fresh(host).unwrap();
        let mut card = CardHeaps {
            host,
            list: &mut list,
            title: title_heaps,
        };
        let bound = card.fresh(&table(&first, &[])).is_some();
        let before = card.list.readied(pictured, false);
        let again = card.fresh(&table(plan, selected)).is_some();
        let after = card.list.readied(pictured, false);
        let key = FreshKey {
            handle: handle as u64,
            count: 3,
            hash: unsafe { records_hash_at(handle, 3) },
            written: card.list.scratch.written(),
        };
        let covered = card.list.tables.get(&key).and_then(|(.., ready)| ready);
        let third = card.fresh(&table(&first, &[])).is_some();
        let kept = card.list.tables.get(&key).and_then(|(.., ready)| ready);
        drop(list);
        seen.push((bound && again && third, (before, after), (covered, kept)));
    }
    binding(false, true);
    for made in [object, picture] {
        let let_go: Count = unsafe { method(made, 0x10) };
        assert_eq!(unsafe { let_go(made) }, 0);
    }
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    for (bound, (before, after), (covered, kept)) in seen {
        assert!(bound);
        assert_eq!(
            before, None,
            "the first program readied a view it does not read"
        );
        assert_eq!(
            after,
            Some(Rests::Textures),
            "the second program's texture view was not readied"
        );
        let covered = covered.unwrap();
        assert!((0..3).all(|number| covered.entries.covers(number)));
        assert_eq!(kept, Some(covered));
    }
}
