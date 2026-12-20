//! Tables read through lists on the card, `RAVANA_TABLE_LISTS`: a table's
//! list names a title slot the PC heap mirrors where it lies, a constant
//! view in a scratch slot of the list's own, the null slot for a descriptor
//! of no record, and a view past the mirrored slots in the staged region,
//! made once and found by a second list; a staged view that ended waits for
//! every list that may have named it before its slot goes back; a call's
//! words go into the list's upload memory, the same words found again; the
//! check of a list's staged views keeps one as made afresh and lets one
//! that differs go; with `RAVANA_STAGED_MIRRORED`, a mirrored slot whose
//! card view was made from an older record is named by its record's staged
//! view, and the draw does not make the slot; with `RAVANA_STAGED_READY`, a
//! texture view past the mirrored slots is readied from what its staged
//! view kept, as from its decoded record, and so is a buffer view, its own
//! bytes asked in the copy its staged slot shows; with
//! `RAVANA_LISTS_BY_RECORDS`, a list is found by its records where the game
//! filled them anew while the moves it stands on stand, made again once the
//! answers moved or a staged view it names ended, never found elsewhere
//! where it names slots in place, one naming a texture's staged view found
//! until the texture's copy is taken out, and with the check on, made again
//! and compared, a difference counted and the one made again used, staged
//! views made again for the same records alike and the list made again
//! standing on its own views; and a table two programs read readies the
//! entries each reads, found by its records or at its place. With
//! `RAVANA_LISTS_BY_ADDRESS`, the constant buffers a program translated for
//! it reads as root constant views get the null slot in its lists, no view
//! staged for them, its lists kept apart from those of a program reading
//! them through views, and bind where their constants lie, in a fill, as
//! zeros for an entry naming none, or through a table of one view. With
//! `RAVANA_VIEWS_AHEAD`, a placed view of a buffer has its staged view made
//! at the write past the mirrored slots, or at the bind of a table its fill
//! was copied into, which the list then names, as the view it would have
//! made. With `RAVANA_RECORD_SLOTS`, a list names the staged slot it found
//! for a record again while the moves stand, the words the same as without.
//! In a process of its own, with `RAVANA_BUFFER_RECORDS`, a placed view of a
//! buffer whose record reads by address has no staged view made at the
//! write or at the bind of a table its fill was copied into, left to
//! records, and a list reading it through its record names the null slot;
//! one whose record does not is made at the write as before.

use std::ffi::c_void;
use std::sync::Arc;

use ravana_programs::native::ResourceKind;
use windows::Win32::Graphics::Direct3D12::{ID3D12DescriptorHeap, ID3D12Resource};
use windows::core::Interface;

use super::method;
use crate::descriptor::copy::simple;
use crate::descriptor::heap::{DescriptorHeap, create};
use crate::descriptor::pc::{PcHeap, Rests, SHADER_READ};
use crate::descriptor::record::{self, VIEW_TAG};
use crate::descriptor::write::{constant, placed_resource, shader_resource};
use crate::draw::binder::{Fresh, Heaps};
use crate::draw::lists::{HADS, Had};
use crate::draw::plan::{Entry, SlotPlan, TablePlan};
use crate::draw::run::CardHeaps;
use crate::draw::tables::{FreshKey, records_hash_at};
use crate::host::Host;
use crate::list::host::{HostList, Step};
use crate::object::{Object, S_OK};
use crate::resource::copies::{Ask, copy_of};
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::create_at;

/// A method taking only the object and giving a count.
pub(super) type Count = unsafe extern "system" fn(*mut c_void) -> u32;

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

/// A buffer of 8 KiB over title memory at `start`.
pub(super) fn buffer(start: u64) -> *mut c_void {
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
    let mut object = std::ptr::null_mut();
    let created = unsafe {
        create_at(
            std::ptr::null_mut(),
            start,
            &raw const description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut object,
        )
    };
    assert_eq!(created, S_OK);
    object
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
    let mut object = std::ptr::null_mut();
    let created = unsafe {
        create_at(
            std::ptr::null_mut(),
            address,
            &raw const description,
            0,
            std::ptr::null(),
            &ID3D12Resource::IID,
            &raw mut object,
        )
    };
    assert_eq!(created, S_OK);
    object
}

/// The plan of a table whose program reads `kinds`, a descriptor each.
fn plan_of(kinds: &[ResourceKind]) -> SlotPlan {
    let numbers = 0..u32::try_from(kinds.len()).unwrap();
    SlotPlan {
        slot: 1,
        cbv: kinds.contains(&ResourceKind::Cbv),
        uav: false,
        highest: 8 * (numbers.end - 1),
        entries: numbers
            .clone()
            .zip(kinds)
            .map(|(number, &kind)| Entry {
                offset: 8 * number,
                kind,
            })
            .collect(),
        views: Vec::new(),
        descriptors: numbers.zip(0..).collect(),
        given: Vec::new(),
        given_key: 0,
        listed: None,
        listed_key: 0,
        records: Vec::new(),
        images: Vec::new(),
    }
}

/// Writes into `state`'s title slots `shown` a typed view of the buffer
/// `object` over title memory at `start`, on 256 bytes, and into the slots
/// `constants` constant views of 256 bytes of it, the first at its start,
/// on 256 bytes, the second 16 bytes on, off them.
fn write_views(
    state: &DescriptorHeap,
    (object, start): (*mut c_void, u64),
    shown: [u32; 3],
    constants: [u32; 2],
) {
    let typed: [u32; 10] = [41, 1, 0x1688, 0, 0, 0, 64, 0, 0, 0];
    for slot in shown {
        let handle = state.handle(slot).unwrap();
        unsafe { shader_resource(std::ptr::null_mut(), object, &raw const typed, handle) };
    }
    for (slot, at) in constants.into_iter().zip([start, start + 16]) {
        let words = [
            u32::try_from(at & 0xFFFF_FFFF).unwrap(),
            u32::try_from(at >> 32).unwrap(),
            256,
            0,
        ];
        let handle = state.handle(slot).unwrap();
        unsafe { constant(std::ptr::null_mut(), &raw const words, handle) };
    }
}

/// 8 KiB of title memory on 256 bytes inside `backing`, 256 bytes more
/// than that: its start.
pub(super) fn on_256(backing: &[u8]) -> u64 {
    (backing.as_ptr().expose_provenance() as u64).next_multiple_of(256)
}

/// A title heap as large as the card's view heap on `host`, its card side
/// made with a staged region: the heap and its card side; none, the heap
/// let go, on a card that shows every title slot.
pub(super) fn large_heap(host: &Host) -> Option<(*mut c_void, Arc<PcHeap>)> {
    let count = host.views().views;
    let views = view_heap(count);
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    crate::descriptor::staged::TESTED.set(true);
    let pc = state.card_side();
    crate::descriptor::staged::TESTED.set(false);
    let pc = pc.filter(|pc| pc.sizing().mirrored < count && pc.staged().is_some());
    if pc.is_none() {
        let release: Count = unsafe { method(views, 0x10) };
        assert_eq!(unsafe { release(views) }, 0);
    }
    Some((views, pc?))
}

/// A title heap as large as the card's view heap: a table there over a
/// buffer view past the mirrored slots, a constant view whose constants lie
/// on 256 bytes, one off them and a slot with nothing names the buffer's
/// staged view, the first constant view's staged over the buffer's copy, a
/// scratch slot of the list's own the second's constants are filled for,
/// and the null slot; asked again by the list it is the same list, and a
/// second list names the same staged slots, the buffer's showing the view
/// the mirrored slots show of the same buffer, and a scratch slot of its own
/// for the constants off 256 bytes. A table in
/// the mirrored slots is named where it lies. Once the buffer's record is
/// ended, its staged slot waits for both lists and goes back when the
/// second ends. Each list's calls' words lie apart in its upload memory on
/// 16 bytes, the words of the call before found again. A card that shows
/// every title slot has no staged views, and the test ends there.
#[test]
fn lists_name_where_each_view_lies() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let past = pc.sizing().mirrored + 10;
    let null = host.views().null_slot();
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start);
    write_views(state, (object, start), [5, 6, past], [past + 1, past + 2]);
    let kinds = [
        ResourceKind::Srv,
        ResourceKind::Cbv,
        ResourceKind::Cbv,
        ResourceKind::Srv,
    ];
    let plan = plan_of(&kinds);
    let table = Fresh {
        handle: state.handle(past).unwrap() as u64,
        count: 4,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    let in_place_plan = plan_of(&kinds[..1]);
    let in_place = Fresh {
        handle: state.handle(5).unwrap() as u64,
        count: 1,
        plan: &in_place_plan,
        ..table
    };
    let title_heaps = [views.expose_provenance(), 0];
    let mut first = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut first,
        title: title_heaps,
    };
    let named = card.list(&table).unwrap();
    let again = card.list(&table).unwrap();
    let mirrored_words = card.list(&in_place).unwrap();
    let placed = card.place_lists(&named).unwrap();
    let same = card.place_lists(&named).unwrap();
    let other = card.place_lists(&mirrored_words).unwrap();
    let mut second = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut second,
        title: title_heaps,
    };
    let seconds = card.list(&table).unwrap();
    let region = pc.staged().unwrap();
    let standing = region.standing();
    let staged = region.holds(named[0]) && region.holds(named[1]);
    let own = pc.is_scratch(named[2]) && pc.is_scratch(seconds[2]);
    let key = unsafe { record::read(state.handle(past).unwrap(), VIEW_TAG) }
        .map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i));
    crate::descriptor::staged::end_key_everywhere(key);
    let both = region.waiting();
    assert!(first.reset().is_ok());
    let one = region.waiting();
    assert!(second.reset().is_ok());
    let none = region.waiting();
    drop((first, second));
    let strides = (pc.stride(named[0]), pc.stride(6));
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    assert!(staged && own);
    assert_eq!(named[3], null);
    assert_eq!(*named, *again);
    assert_eq!(*mirrored_words, [5]);
    assert_eq!(
        (seconds[0], seconds[1], seconds[3]),
        (named[0], named[1], null)
    );
    assert_ne!(seconds[2], named[2]);
    assert_eq!(standing, 2);
    assert_eq!((both, one, none), (1, 1, 0));
    assert_eq!(strides.0, strides.1);
    assert_ne!(strides.0, 0);
    assert_eq!(same, placed);
    assert_ne!(other, placed);
    assert_eq!(other % 16, 0);
}

/// Writes into `state`'s title slot `slot` a placed raw view of 16 dwords
/// at title `address`.
fn write_placed_raw(state: &DescriptorHeap, slot: u32, address: u64) {
    let mut resource = [0_u32; 14];
    resource[0] = 1;
    resource[4] = 64;
    let mut view = [0_u32; 16];
    view[..10].copy_from_slice(&[39, 1, 0x1688, 0, 0, 0, 16, 0, 1, 0]);
    view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(address >> 32).unwrap();
    let handle = state.handle(slot).unwrap();
    unsafe {
        placed_resource(
            std::ptr::null_mut(),
            &raw const resource,
            &raw const view,
            handle,
        );
    }
}

/// A title heap as large as the card's view heap, its table past the
/// mirrored slots over a typed view of a buffer, two constant views, a
/// placed raw view and a slot with nothing, its constant buffers read by a
/// program translated to read them as root constant views: its list names
/// the null slot for them and stages no view of them, the typed and placed
/// views staged as before; the same table read through views has a list of
/// its own on the same list, naming views of its constants. The constants
/// bind at a card address each, the slot with nothing at the 64 KiB of
/// zeros, and a table of their views takes slots of its own.
#[test]
fn constant_buffers_read_as_root_views_are_left_out_of_lists() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let past = pc.sizing().mirrored + 40;
    let null = host.views().null_slot();
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start);
    write_views(state, (object, start), [5, 6, past], [past + 1, past + 2]);
    write_placed_raw(state, past + 3, start + 512);
    let kinds = [
        ResourceKind::Srv,
        ResourceKind::Cbv,
        ResourceKind::Cbv,
        ResourceKind::Srv,
        ResourceKind::Cbv,
    ];
    let rooted = TablePlan {
        slots: vec![plan_of(&kinds)],
        order: Vec::new(),
    }
    .given(&[(1, 1), (1, 2), (1, 4)])
    .slots
    .swap_remove(0);
    let through_views = plan_of(&kinds);
    let table = Fresh {
        handle: state.handle(past).unwrap() as u64,
        count: 5,
        plan: &rooted,
        selected: &[],
        stores: false,
    };
    let viewed = Fresh {
        plan: &through_views,
        ..table
    };
    let region = pc.staged().unwrap();
    let before = region.standing();
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: [views.expose_provenance(), 0],
    };
    let named = card.list(&table).unwrap();
    let staged = region.standing() - before;
    let other = card.list(&viewed).unwrap();
    let bound = [1, 2, 4].map(|number| card.table_constants(Some(table.handle), number));
    let zeros = card.zeros();
    let tabled = card.constant_table(&[(Some(table.handle), 1), (Some(table.handle), 4)]);
    let held = region.holds(named[0]) && region.holds(named[3]);
    assert!(list.reset().is_ok());
    drop((list, pc));
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    assert_eq!((named[1], named[2], named[4]), (null, null, null));
    assert!(held);
    assert_eq!(staged, 2);
    assert_eq!((other[0], other[3]), (named[0], named[3]));
    assert!(other[1] != null && other[2] != null && other[1] != other[2]);
    assert!(bound[0].is_some() && bound[1].is_some() && bound[0] != bound[1]);
    assert_eq!(bound[2], zeros);
    assert!(zeros.is_some() && tabled.is_some());
}

/// With the check on, a list made over a staged view that stands finds it
/// as its view made afresh and keeps it; once the staged slot's stride word
/// is changed under it, the next list made finds the difference and lets
/// the view go, to wait for both lists that named it before its slot goes
/// back.
#[test]
fn checks_let_staged_views_that_differ_go() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let past = pc.sizing().mirrored + 10;
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start);
    write_views(state, (object, start), [5, 6, past], [past + 1, past + 2]);
    let plan = plan_of(&[ResourceKind::Srv]);
    let table = Fresh {
        handle: state.handle(past).unwrap() as u64,
        count: 1,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    let title_heaps = [views.expose_provenance(), 0];
    crate::descriptor::staged::CHECK_TESTED.set(true);
    let mut first = HostList::fresh(host).unwrap();
    let named = CardHeaps {
        host,
        list: &mut first,
        title: title_heaps,
    }
    .list(&table)
    .unwrap();
    let region = pc.staged().unwrap();
    let kept = (region.standing(), region.waiting());
    pc.set_stride(named[0], 0);
    let mut second = HostList::fresh(host).unwrap();
    let again = CardHeaps {
        host,
        list: &mut second,
        title: title_heaps,
    }
    .list(&table)
    .unwrap();
    crate::descriptor::staged::CHECK_TESTED.set(false);
    let let_go = (region.standing(), region.waiting());
    assert!(first.reset().is_ok() && second.reset().is_ok());
    let back = region.waiting();
    drop((first, second));
    drop(pc);
    let let_object_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_object_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    assert_eq!(kept, (1, 0));
    assert_eq!(again, named);
    assert_eq!(let_go, (0, 1));
    assert_eq!(back, 0);
}

/// Staged views for mirrored slots, `RAVANA_STAGED_MIRRORED`: records copied
/// into mirrored slots, the copies left to the rounds, leave those slots'
/// card views made from older records. With the switch on, a list names the
/// records' staged views and the draw does not make the slots; with it off
/// the list names the slots and the draw makes them from their records; and
/// a list over slots whose card views are made from their records names the
/// slots with the switch on too. Unasked rounds are kept off meanwhile, as
/// one would make the copied slots from the copies' marks.
#[test]
fn mirrored_slots_on_older_records_name_staged_views() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let _calm = crate::descriptor::aside::hold_off();
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start);
    write_views(state, (object, start), [20, 21, 22], [23, 24]);
    crate::descriptor::copy::TESTED.set(true);
    for to in [40, 60] {
        let (to, from) = (state.handle(to).unwrap(), state.handle(20).unwrap());
        unsafe { simple(std::ptr::null_mut(), 2, to, from, 0) };
    }
    crate::descriptor::copy::TESTED.set(false);
    let plan = plan_of(&[ResourceKind::Srv, ResourceKind::Srv]);
    let table_at = |slot: u32| Fresh {
        handle: state.handle(slot).unwrap() as u64,
        count: 2,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    let key = |slot: u32| {
        unsafe { record::read(state.handle(slot).unwrap(), VIEW_TAG) }
            .map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i))
    };
    let title_heaps = [views.expose_provenance(), 0];
    let mut named = Vec::new();
    for (mirrored, slot) in [(true, 40), (false, 60), (true, 60)] {
        crate::descriptor::staged::MIRRORED_TESTED.set(mirrored);
        let mut list = HostList::fresh(host).unwrap();
        let words = CardHeaps {
            host,
            list: &mut list,
            title: title_heaps,
        }
        .list(&table_at(slot))
        .unwrap();
        named.push((words, pc.built_key(slot) == key(slot)));
        assert!(list.reset().is_ok());
    }
    crate::descriptor::staged::MIRRORED_TESTED.set(false);
    let region = pc.staged().unwrap();
    let staged = region.holds(named[0].0[0]) && region.holds(named[0].0[1]);
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    assert!(staged && !named[0].1);
    assert_eq!((&*named[1].0, named[1].1), (&[60, 61][..], true));
    assert_eq!((&*named[2].0, named[2].1), (&[60, 61][..], true));
}

/// A texture view past the mirrored slots readied from what its staged view
/// kept, `RAVANA_STAGED_READY`: the list names the view's staged slot, finds
/// the view kept for its record, asks the texture's upload once and wants
/// its copy in the shader-read states. A list with readying from staged
/// views off names the same slot, finds none, and readies the record from
/// its decoded words to the same upload and states.
#[test]
fn texture_views_are_readied_from_their_staged_views() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let past = pc.sizing().mirrored + 30;
    let object = texture(0x7741_0000_0000);
    let handle = state.handle(past).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), object, std::ptr::null(), handle) };
    let plan = plan_of(&[ResourceKind::Srv]);
    let table = Fresh {
        handle: handle as u64,
        count: 1,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    let key = unsafe { record::read(handle, VIEW_TAG) }
        .map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i));
    let title_heaps = [views.expose_provenance(), 0];
    let mut seen = Vec::new();
    for from_staged in [true, false] {
        crate::descriptor::staged::READY_TESTED.set(from_staged);
        let mut list = HostList::fresh(host).unwrap();
        let words = CardHeaps {
            host,
            list: &mut list,
            title: title_heaps,
        }
        .list(&table)
        .unwrap();
        let found = pc.staged().is_some_and(|region| {
            region
                .kept(key, &list.live, crate::memory::table::answers())
                .is_some()
        });
        let states: Vec<u32> = list.noted().iter().map(|noted| noted.start).collect();
        seen.push((words[0], found, list.uploads().len(), states));
        assert!(list.reset().is_ok());
    }
    crate::descriptor::staged::READY_TESTED.set(true);
    let staged = pc.staged().is_some_and(|region| region.holds(seen[0].0));
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    assert!(staged);
    assert_eq!(
        (seen[0].1, seen[0].2, &*seen[0].3),
        (true, 1, &[SHADER_READ][..])
    );
    assert_eq!((seen[1].0, seen[1].1), (seen[0].0, false));
    assert_eq!((seen[1].2, &seen[1].3), (seen[0].2, &seen[0].3));
}

/// A buffer view past the mirrored slots readied from what its staged view
/// kept, `RAVANA_STAGED_READY`: once a first list has made the copy of the
/// buffer's memory, a list names the view's staged slot, finds the view
/// kept for its record, and asks the view's bytes up to date in the copy
/// the slot shows. A list with readying from staged views off names the
/// same slot, finds none, and asks the same bytes from its decoded record.
/// Views stand by region, as they do in play.
#[test]
fn buffer_views_are_readied_from_their_staged_views() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let past = pc.sizing().mirrored + 40;
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start);
    let typed: [u32; 10] = [41, 1, 0x1688, 0, 0, 0, 64, 0, 0, 0];
    let handle = state.handle(past).unwrap();
    unsafe { shader_resource(std::ptr::null_mut(), object, &raw const typed, handle) };
    let plan = plan_of(&[ResourceKind::Srv]);
    let table = Fresh {
        handle: handle as u64,
        count: 1,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    let key = unsafe { record::read(handle, VIEW_TAG) }
        .map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i));
    let title_heaps = [views.expose_provenance(), 0];
    crate::descriptor::staged::BY_REGION_TESTED.set(true);
    let mut first = HostList::fresh(host).unwrap();
    let made = CardHeaps {
        host,
        list: &mut first,
        title: title_heaps,
    }
    .list(&table)
    .is_some();
    assert!(first.reset().is_ok());
    let mut seen = Vec::new();
    for from_staged in [true, false] {
        crate::descriptor::staged::READY_TESTED.set(from_staged);
        let mut list = HostList::fresh(host).unwrap();
        let words = CardHeaps {
            host,
            list: &mut list,
            title: title_heaps,
        }
        .list(&table)
        .unwrap();
        let answers = crate::memory::table::answers();
        let found = pc
            .staged()
            .is_some_and(|region| region.kept(key, &list.live, answers).is_some());
        let asked: Vec<(u64, u64)> = list
            .steps()
            .iter()
            .filter_map(|step| match *step {
                Step::Refresh { from, to, .. } => Some((from, to)),
                _ => None,
            })
            .collect();
        seen.push((words[0], found, asked));
        assert!(list.reset().is_ok());
    }
    crate::descriptor::staged::READY_TESTED.set(true);
    crate::descriptor::staged::BY_REGION_TESTED.set(false);
    let staged = pc.staged().is_some_and(|region| region.holds(seen[0].0));
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    assert!(made && staged);
    assert!(seen[0].1 && !seen[1].1);
    assert_eq!(seen[0].0, seen[1].0);
    assert_eq!(seen[0].2.first().map(|&(from, _)| from), Some(start));
    assert_eq!(seen[0].2, seen[1].2);
}

/// The table of `plan`'s descriptors from title slot `slot` of `state`, for
/// a stage that does not store.
fn table_in<'a>(state: &DescriptorHeap, slot: u32, plan: &'a SlotPlan) -> Fresh<'a> {
    Fresh {
        handle: state.handle(slot).unwrap() as u64,
        count: plan.highest / 8 + 1,
        plan,
        selected: &[],
        stores: false,
    }
}

/// The key of the record in title slot `slot` of `state`, 0 for none.
fn key_at(state: &DescriptorHeap, slot: u32) -> u64 {
    unsafe { record::read(state.handle(slot).unwrap(), VIEW_TAG) }
        .map_or(0, |(i, g)| u64::from(g) << 32 | u64::from(i))
}

/// Copies the `count` records from title slot `from` of `state` to each of
/// `places`, as the game fills a table anew for a call, the copies left to
/// the rounds.
pub(super) fn fill_again(state: &DescriptorHeap, (from, count): (u32, u32), places: &[u32]) {
    crate::descriptor::copy::TESTED.set(true);
    for &to in places {
        let (to, from) = (state.handle(to).unwrap(), state.handle(from).unwrap());
        unsafe { simple(std::ptr::null_mut(), count, to, from, 0) };
    }
    crate::descriptor::copy::TESTED.set(false);
}

/// The lists of a table of a buffer view, a constant view on 256 bytes and
/// one off them, past the mirrored slots, filled anew at four more places,
/// `RAVANA_LISTS_BY_RECORDS`: with the switch on, the list at the second
/// place is the first's, its constants' scratch slot among its words, found
/// by its records with nothing made; once the memory table's answers move
/// over other memory, the third place's list is made again, its staged views
/// the same as they stand by region and its constants in a scratch slot of
/// their own, and the first place's list, made before the move, stands no
/// more and is the third's, found by its records; once the buffer view's
/// staged view ended by an event, the fourth place's list is made again and
/// names a new staged view. With the switch off, every place's list is made,
/// each with a scratch slot of its own, and the first place's list is found
/// at its place after the move as before, nothing counted.
#[test]
fn lists_are_found_by_their_records_while_their_moves_stand() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let past = pc.sizing().mirrored + 100;
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start);
    write_views(state, (object, start), [5, 6, past], [past + 1, past + 2]);
    fill_again(state, (past, 3), &[past + 8, past + 16, past + 24]);
    let plan = plan_of(&[ResourceKind::Srv, ResourceKind::Cbv, ResourceKind::Cbv]);
    let table_at = |slot: u32| Fresh {
        handle: state.handle(slot).unwrap() as u64,
        count: 3,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    let viewed = key_at(state, past);
    let title_heaps = [views.expose_provenance(), 0];
    crate::descriptor::staged::BY_REGION_TESTED.set(true);
    let mut seen = Vec::new();
    for found in [true, false] {
        crate::draw::lists::TESTED.set((found, false));
        crate::draw::lists::COUNTED_TESTED.set([0; HADS]);
        let mut list = HostList::fresh(host).unwrap();
        let mut card = CardHeaps {
            host,
            list: &mut list,
            title: title_heaps,
        };
        let made = card.list(&table_at(past)).unwrap();
        let elsewhere = card.list(&table_at(past + 8)).unwrap();
        crate::memory::table::answers_moved_over(0x7E5D_0000_0000, 0x40);
        let after_move = card.list(&table_at(past + 16)).unwrap();
        let at_place = card.list(&table_at(past)).unwrap();
        crate::descriptor::staged::end_key_everywhere(viewed);
        let after_end = card.list(&table_at(past + 24)).unwrap();
        let counted = crate::draw::lists::COUNTED_TESTED.get();
        seen.push((made, elsewhere, after_move, at_place, after_end, counted));
        assert!(list.reset().is_ok());
    }
    crate::draw::lists::TESTED.set((false, false));
    crate::descriptor::staged::BY_REGION_TESTED.set(false);
    let scratch = seen.iter().all(|(made, ..)| pc.is_scratch(made[2]));
    let region = pc.staged().unwrap();
    let staged = seen
        .iter()
        .all(|(made, ..)| region.holds(made[0]) && region.holds(made[1]));
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    assert!(scratch && staged);
    let (made, elsewhere, after_move, at_place, after_end, counted) = &seen[0];
    assert_eq!(**elsewhere, **made);
    assert_eq!((after_move[0], after_move[1]), (made[0], made[1]));
    assert_ne!(after_move[2], made[2]);
    assert_eq!(**at_place, **after_move);
    assert_ne!(after_end[0], made[0]);
    assert_eq!(after_end[1], made[1]);
    let mut had = [0; HADS];
    had[Had::ByRecords as usize] = 2;
    had[Had::Made as usize] = 3;
    assert_eq!(*counted, had);
    let (made, elsewhere, after_move, at_place, after_end, counted) = &seen[1];
    assert_eq!((elsewhere[0], elsewhere[1]), (made[0], made[1]));
    assert_ne!(elsewhere[2], made[2]);
    assert_ne!(after_move[2], elsewhere[2]);
    assert_eq!(**at_place, **made);
    assert_ne!(after_end[0], made[0]);
    assert_eq!(*counted, [0; HADS]);
}

/// The words of the lists one list makes of a table of a buffer view, a
/// constant view on 256 bytes and one off them, past the mirrored slots and
/// filled anew at four more places, each list made as it is not found by
/// its records, `RAVANA_RECORD_SLOTS` as `slots` says: at the first place,
/// the second, the third once the memory table's answers moved over other
/// memory, the fourth, and the fifth once the buffer view's staged view
/// ended by an event; with the staged slots this thread named again for
/// records. The staged views stand by region.
fn words_of_five_places(
    (host, views, state): (&'static Host, *mut c_void, &DescriptorHeap),
    past: u32,
    slots: bool,
) -> (Vec<Arc<[u32]>>, u64) {
    let plan = plan_of(&[ResourceKind::Srv, ResourceKind::Cbv, ResourceKind::Cbv]);
    let title_heaps = [views.expose_provenance(), 0];
    crate::descriptor::staged::BY_REGION_TESTED.set(true);
    crate::draw::lists::TESTED.set((false, false));
    crate::draw::lists::SLOTS_TESTED.set(slots);
    crate::draw::lists::NAMED_AGAIN_TESTED.set(0);
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: title_heaps,
    };
    let mut words = Vec::new();
    for (place, step) in [0, 8, 16, 24, 32].into_iter().enumerate() {
        match place {
            2 => crate::memory::table::answers_moved_over(0x7E5D_0000_0000, 0x40),
            4 => crate::descriptor::staged::end_key_everywhere(key_at(state, past)),
            _ => {}
        }
        words.push(card.list(&table_in(state, past + step, &plan)).unwrap());
    }
    let named = crate::draw::lists::NAMED_AGAIN_TESTED.get();
    assert!(list.reset().is_ok());
    crate::draw::lists::SLOTS_TESTED.set(false);
    crate::descriptor::staged::BY_REGION_TESTED.set(false);
    (words, named)
}

/// With `RAVANA_RECORD_SLOTS`, a list names the staged slot it found for a
/// buffer view's record again for that record in the tables it makes
/// after, with no look at the staged region, while the moves stand: at the
/// second place; the region asked again once the memory table's answers
/// moved, the view standing by region in the same slot, then named again at
/// the fourth; and the region asked once the view ended, a new slot named.
/// A constant view is asked of the region at each place. Without the switch
/// the region is asked every time, and the lists' words are the same as
/// with it: the same staged slot at the first four places and another at
/// the fifth, the constants on 256 bytes in one staged slot and those off
/// them in a scratch slot of each list's own.
#[test]
fn lists_name_the_slot_found_for_a_record_again_while_the_moves_stand() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let past = pc.sizing().mirrored + 300;
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start);
    write_views(state, (object, start), [5, 6, past], [past + 1, past + 2]);
    fill_again(
        state,
        (past, 3),
        &[past + 8, past + 16, past + 24, past + 32],
    );
    let (named_words, named) = words_of_five_places((host, views, state), past, true);
    let (asked_words, asked) = words_of_five_places((host, views, state), past, false);
    let region = pc.staged().unwrap();
    let staged = [&named_words, &asked_words].iter().all(|words| {
        words
            .iter()
            .all(|list| region.holds(list[0]) && region.holds(list[1]) && pc.is_scratch(list[2]))
    });
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    assert!(staged);
    assert_eq!((named, asked), (2, 0));
    for words in [&named_words, &asked_words] {
        assert!(words[..4].iter().all(|list| list[0] == words[0][0]));
        assert_ne!(words[4][0], words[0][0]);
        assert!(words.iter().all(|list| list[1] == words[0][1]));
        assert!(words[1..].iter().all(|list| list[2] != words[0][2]));
    }
}

/// A list naming the mirrored slots where they lie, their card views made
/// from their records, is not found by its records elsewhere, with
/// `RAVANA_LISTS_BY_RECORDS`: where the game filled the same records anew,
/// whose card views show older records, the list is made again and names
/// the records' staged views.
#[test]
fn lists_naming_slots_in_place_are_made_again_elsewhere() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let _calm = crate::descriptor::aside::hold_off();
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start);
    write_views(state, (object, start), [20, 21, 22], [23, 24]);
    fill_again(state, (20, 2), &[40]);
    let buffers = plan_of(&[ResourceKind::Srv, ResourceKind::Srv]);
    let title_heaps = [views.expose_provenance(), 0];
    crate::descriptor::staged::MIRRORED_TESTED.set(true);
    crate::draw::lists::TESTED.set((true, false));
    crate::draw::lists::COUNTED_TESTED.set([0; HADS]);
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: title_heaps,
    };
    let in_place = card.list(&table_in(state, 20, &buffers)).unwrap();
    let filled_anew = card.list(&table_in(state, 40, &buffers)).unwrap();
    let counted = crate::draw::lists::COUNTED_TESTED.get();
    assert!(list.reset().is_ok());
    drop(list);
    crate::draw::lists::TESTED.set((false, false));
    crate::descriptor::staged::MIRRORED_TESTED.set(false);
    let region = pc.staged().unwrap();
    let staged = region.holds(filled_anew[0]) && region.holds(filled_anew[1]);
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    assert!(staged);
    assert_eq!(*in_place, [20, 21]);
    let mut had = [0; HADS];
    had[Had::Made as usize] = 2;
    assert_eq!(counted, had);
}

/// A list naming a texture's staged view, with constants beside it in a
/// scratch slot of the list's own, the constants in a buffer object so
/// making the list moves nothing, is found by its records where the game
/// filled them anew while the texture's copy stands, with
/// `RAVANA_LISTS_BY_RECORDS`; once that copy is taken out of the texture's
/// slot, which moves nothing a list's stamp counts, neither the list at a
/// new place nor the one at the first is found again: both are made again,
/// naming another slot for the texture and the constants alike.
#[test]
fn lists_naming_textures_are_found_by_their_records_until_a_texture_goes() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start);
    let past = pc.sizing().mirrored + 200;
    let picture = texture(0x7742_0000_0000);
    let texture_slot = state.handle(past).unwrap();
    let none = std::ptr::null_mut();
    unsafe { shader_resource(none, picture, std::ptr::null(), texture_slot) };
    let off_256 = [
        u32::try_from((start + 16) & 0xFFFF_FFFF).unwrap(),
        u32::try_from((start + 16) >> 32).unwrap(),
        256,
        0,
    ];
    let constants = state.handle(past + 1).unwrap();
    unsafe { constant(std::ptr::null_mut(), &raw const off_256, constants) };
    fill_again(state, (past, 2), &[past + 8, past + 16]);
    let pictures = plan_of(&[ResourceKind::Srv, ResourceKind::Cbv]);
    let title_heaps = [views.expose_provenance(), 0];
    crate::draw::lists::TESTED.set((true, false));
    crate::draw::lists::COUNTED_TESTED.set([0; HADS]);
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: title_heaps,
    };
    let made = card.list(&table_in(state, past, &pictures)).unwrap();
    let elsewhere = card.list(&table_in(state, past + 8, &pictures)).unwrap();
    let copy = unsafe { copy_of(picture.expose_provenance(), Ask::Peek) }.map(|(copy, _)| copy);
    if let Some(copy) = &copy {
        copy.take_out();
    }
    let after = card.list(&table_in(state, past + 16, &pictures)).unwrap();
    let at_place = card.list(&table_in(state, past, &pictures)).unwrap();
    let counted = crate::draw::lists::COUNTED_TESTED.get();
    assert!(list.reset().is_ok());
    drop(list);
    drop(copy);
    crate::draw::lists::TESTED.set((false, false));
    let staged = pc.staged().is_some_and(|region| region.holds(made[0]));
    let own = pc.is_scratch(made[1]);
    drop(pc);
    for made in [object, picture] {
        let let_go: Count = unsafe { method(made, 0x10) };
        assert_eq!(unsafe { let_go(made) }, 0);
    }
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    assert!(staged && own);
    assert_eq!(*elsewhere, *made);
    assert_ne!(after[0], made[0]);
    assert_ne!(after[1], made[1]);
    assert_ne!(at_place[1], made[1]);
    let mut had = [0; HADS];
    had[Had::ByRecords as usize] = 1;
    had[Had::Made as usize] = 3;
    had[Had::Moved as usize] = 1;
    assert_eq!(counted, had);
}

/// With `RAVANA_LISTS_BY_RECORDS_CHECK=1`, a list found by its records is
/// made again and compared: standing, the two name the same staged views
/// and constants in scratch slots of one stride word, no difference counted,
/// and the list found is used; once the found list's constants' slot shows
/// another stride word under it than a constant view's 0, the check counts
/// the difference and the list made again is used, its constants' slot of
/// stride word 0.
#[test]
fn lists_found_by_their_records_are_checked_against_lists_made_again() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let past = pc.sizing().mirrored + 300;
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start);
    write_views(state, (object, start), [5, 6, past], [past + 1, past + 2]);
    fill_again(state, (past, 3), &[past + 8, past + 16]);
    let plan = plan_of(&[ResourceKind::Srv, ResourceKind::Cbv, ResourceKind::Cbv]);
    let table_at = |slot: u32| Fresh {
        handle: state.handle(slot).unwrap() as u64,
        count: 3,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    let title_heaps = [views.expose_provenance(), 0];
    crate::descriptor::staged::BY_REGION_TESTED.set(true);
    crate::draw::lists::TESTED.set((true, true));
    crate::draw::lists::COUNTED_TESTED.set([0; HADS]);
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: title_heaps,
    };
    let made = card.list(&table_at(past)).unwrap();
    let checked = card.list(&table_at(past + 8)).unwrap();
    let standing = crate::draw::lists::COUNTED_TESTED.get();
    pc.set_stride(made[2], 7);
    let differing = card.list(&table_at(past + 16)).unwrap();
    let counted = crate::draw::lists::COUNTED_TESTED.get();
    assert!(list.reset().is_ok());
    drop(list);
    crate::draw::lists::TESTED.set((false, false));
    crate::descriptor::staged::BY_REGION_TESTED.set(false);
    let stride = pc.stride(differing[2]);
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    assert_eq!(*checked, *made);
    let mut had = [0; HADS];
    had[Had::Made as usize] = 1;
    had[Had::ByRecords as usize] = 1;
    had[Had::Checked as usize] = 1;
    assert_eq!(standing, had);
    assert_eq!((differing[0], differing[1]), (made[0], made[1]));
    assert_ne!(differing[2], made[2]);
    assert_eq!(stride, 0);
    had[Had::ByRecords as usize] = 2;
    had[Had::Checked as usize] = 2;
    had[Had::Differed as usize] = 1;
    assert_eq!(counted, had);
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

/// Has this test thread ready views as play readies them when `on`: once
/// while what they rest on stands, standing alone and by kind, records read
/// once, staged slots readied once, and the memory table's answers and
/// staged views trusted by their regions; else none of it.
pub(super) fn readying(on: bool) {
    crate::draw::tables::READY_TESTED.set(on);
    crate::draw::tables::RECORDS_TESTED.set(on);
    crate::draw::tables::KIND_TESTED.set(on);
    crate::draw::tables::STANDS_TESTED.set(on);
    crate::draw::seen::TESTED.set((on, false));
    crate::memory::table::BY_REGION_TESTED.set((on, false));
    crate::descriptor::staged::BY_REGION_TESTED.set(on);
}

/// The key `list` holds the list of the table of `count` descriptors from
/// title slot `slot` of `state` under, at its place.
fn list_key(state: &DescriptorHeap, (slot, count): (u32, u32), list: &HostList) -> FreshKey {
    let start = state.handle(slot).unwrap();
    FreshKey {
        handle: start as u64,
        count,
        hash: unsafe { records_hash_at(start, count) },
        written: list.scratch.written(),
    }
}

/// Two programs read one table of two buffer views with a texture's view
/// between them, at the same count: the first the buffer views alone, the
/// second all three. The second's bind readies the texture's view the first
/// did not read, its list found by its records where the game filled them
/// anew or at its place with `RAVANA_LISTS_BY_RECORDS`, and at its place
/// without; the list's readying then covers all three, and the first
/// program's bind after, at a third place found by its records or at the
/// same place, readies nothing more and leaves it as it was. Before, the
/// second bind took the first's readying for its own, and the texture's
/// view was never readied.
#[test]
fn lists_ready_the_entries_each_program_reads() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let past = pc.sizing().mirrored + 400;
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start);
    let picture = texture(0x7746_0000_0000);
    let typed: [u32; 10] = [41, 1, 0x1688, 0, 0, 0, 64, 0, 0, 0];
    let none = std::ptr::null_mut();
    for slot in [past, past + 2] {
        let handle = state.handle(slot).unwrap();
        unsafe { shader_resource(none, object, &raw const typed, handle) };
    }
    let pictured_at = state.handle(past + 1).unwrap();
    unsafe { shader_resource(none, picture, std::ptr::null(), pictured_at) };
    fill_again(state, (past, 3), &[past + 8, past + 16]);
    let (first, second) = (plan_reading(&[0, 2]), plan_reading(&[0, 1, 2]));
    let pictured = key_at(state, past + 1);
    let title_heaps = [views.expose_provenance(), 0];
    readying(true);
    let mut seen = Vec::new();
    for (by_records, again) in [(true, past + 8), (true, past), (false, past)] {
        crate::draw::lists::TESTED.set((by_records, false));
        crate::draw::lists::COUNTED_TESTED.set([0; HADS]);
        let mut list = HostList::fresh(host).unwrap();
        let mut card = CardHeaps {
            host,
            list: &mut list,
            title: title_heaps,
        };
        let bound = card.list(&table_in(state, past, &first)).is_some();
        let before = card.list.readied(pictured, false);
        let found = card.list(&table_in(state, again, &second)).is_some();
        let after = card.list.readied(pictured, false);
        let key = list_key(state, (past, 3), card.list);
        let covered = card.list.listed.get(&key).and_then(|(_, ready)| ready);
        let third_at = if by_records { past + 16 } else { past };
        let third = card.list(&table_in(state, third_at, &first)).is_some();
        let kept = card.list.listed.get(&key).and_then(|(_, ready)| ready);
        let counted = crate::draw::lists::COUNTED_TESTED.get();
        assert!(list.reset().is_ok());
        seen.push((
            bound && found && third,
            (before, after),
            (covered, kept),
            counted,
        ));
    }
    crate::draw::lists::TESTED.set((false, false));
    readying(false);
    drop(pc);
    for made in [object, picture] {
        let let_go: Count = unsafe { method(made, 0x10) };
        assert_eq!(unsafe { let_go(made) }, 0);
    }
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    for (bound, (before, after), (covered, kept), _) in &seen {
        assert!(*bound);
        assert_eq!(
            *before, None,
            "the first program readied a view it does not read"
        );
        assert_eq!(
            *after,
            Some(Rests::Textures),
            "the second program's texture view was not readied"
        );
        let covered = covered.unwrap();
        assert!((0..3).all(|number| covered.entries.covers(number)));
        assert_eq!(*kept, Some(covered));
    }
    let mut had = [0; HADS];
    had[Had::Made as usize] = 1;
    had[Had::ByRecords as usize] = 2;
    assert_eq!(seen[0].3, had);
    had[Had::AtPlace as usize] = 1;
    had[Had::ByRecords as usize] = 1;
    assert_eq!(seen[1].3, had);
    assert_eq!(seen[2].3, [0; HADS]);
}

/// With `RAVANA_LISTS_BY_RECORDS_CHECK=1`, a list found by its records whose
/// staged views ended idle, the list naming them still, names the same
/// views as the list made again for the check, whose staged views of the
/// same records at the same card addresses lie in other slots: no
/// difference is counted and the list found is used. Once its constants'
/// slot of its own is noted as made for other constants, of the same
/// stride word, the check counts the difference and the list made again
/// is used.
#[test]
fn checked_lists_tell_views_alike_from_views_that_differ() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let past = pc.sizing().mirrored + 500;
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start);
    write_views(state, (object, start), [5, 6, past], [past + 1, past + 2]);
    fill_again(state, (past, 3), &[past + 8, past + 16]);
    let plan = plan_of(&[ResourceKind::Srv, ResourceKind::Cbv, ResourceKind::Cbv]);
    let title_heaps = [views.expose_provenance(), 0];
    crate::descriptor::staged::BY_REGION_TESTED.set(true);
    crate::draw::lists::TESTED.set((true, true));
    crate::draw::lists::COUNTED_TESTED.set([0; HADS]);
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: title_heaps,
    };
    let made = card.list(&table_in(state, past, &plan)).unwrap();
    let region = pc.staged().unwrap();
    region.sweep_idle(u64::MAX);
    let alike = card.list(&table_in(state, past + 8, &plan)).unwrap();
    let standing = crate::draw::lists::COUNTED_TESTED.get();
    card.list.listed.made_for(made[2], Some((start + 512, 256)));
    let differing = card.list(&table_in(state, past + 16, &plan)).unwrap();
    let counted = crate::draw::lists::COUNTED_TESTED.get();
    assert!(list.reset().is_ok());
    drop(list);
    crate::draw::lists::TESTED.set((false, false));
    crate::descriptor::staged::BY_REGION_TESTED.set(false);
    let staged = region.holds(made[0]) && region.holds(made[1]);
    let strides = (pc.stride(made[2]), pc.stride(differing[2]));
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    assert!(staged);
    assert_eq!(
        strides.0, strides.1,
        "the constants' slots differ by stride"
    );
    assert_eq!(*alike, *made);
    let mut had = [0; HADS];
    had[Had::Made as usize] = 1;
    had[Had::ByRecords as usize] = 1;
    had[Had::Checked as usize] = 1;
    assert_eq!(standing, had);
    assert_ne!((differing[0], differing[1]), (made[0], made[1]));
    assert_ne!(differing[2], made[2]);
    had[Had::ByRecords as usize] = 2;
    had[Had::Checked as usize] = 2;
    had[Had::Differed as usize] = 1;
    assert_eq!(counted, had);
}

/// With `RAVANA_LISTS_BY_RECORDS_CHECK=1`, the list made again for a list
/// found by its records that differs from it stands at its place on its own
/// staged views: a found list kept as naming no texture's view, as one made
/// while its texture's view showed none, gives way to a list made again
/// naming the texture's staged view, which stands at its place as one that
/// does, for its texture to be looked at before it is found again.
#[test]
fn lists_made_again_by_the_check_stand_on_their_own_views() {
    use crate::draw::lists::{Moves, RecordsKey, Standing, Stood};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start);
    let past = pc.sizing().mirrored + 600;
    let picture = texture(0x7748_0000_0000);
    let none = std::ptr::null_mut();
    unsafe { shader_resource(none, picture, std::ptr::null(), state.handle(past).unwrap()) };
    let off_256 = [
        u32::try_from((start + 16) & 0xFFFF_FFFF).unwrap(),
        u32::try_from((start + 16) >> 32).unwrap(),
        256,
        0,
    ];
    let constants = state.handle(past + 1).unwrap();
    unsafe { constant(none, &raw const off_256, constants) };
    fill_again(state, (past, 2), &[past + 8]);
    let pictures = plan_of(&[ResourceKind::Srv, ResourceKind::Cbv]);
    let title_heaps = [views.expose_provenance(), 0];
    crate::draw::lists::TESTED.set((true, true));
    crate::draw::lists::COUNTED_TESTED.set([0; HADS]);
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: title_heaps,
    };
    let made = card.list(&table_in(state, past, &pictures)).unwrap();
    let key = list_key(state, (past, 2), card.list);
    let records = RecordsKey {
        heap: std::ptr::from_ref(&*pc).addr(),
        count: 2,
        hash: key.hash,
        written: key.written,
    };
    let keys = Box::from([key_at(state, past), key_at(state, past + 1)].as_slice());
    let blind = Stood {
        at: Moves::now(),
        textures: false,
        records: Some((records, keys)),
    };
    card.list.listed.insert(key, Arc::clone(&made), Some(blind));
    pc.set_stride(made[1], 7);
    let again = card.list(&table_in(state, past + 8, &pictures)).unwrap();
    let at_place = list_key(state, (past + 8, 2), card.list);
    let textures = match card.list.listed.standing(&at_place, Moves::now()) {
        Standing::Stands(_, _, textures) => Some(textures),
        Standing::Moved | Standing::Absent => None,
    };
    let counted = crate::draw::lists::COUNTED_TESTED.get();
    assert!(list.reset().is_ok());
    drop(list);
    crate::draw::lists::TESTED.set((false, false));
    let staged = pc.staged().is_some_and(|region| region.holds(made[0]));
    drop(pc);
    for made in [object, picture] {
        let let_go: Count = unsafe { method(made, 0x10) };
        assert_eq!(unsafe { let_go(made) }, 0);
    }
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    assert!(staged);
    assert_eq!(again[0], made[0]);
    assert_ne!(again[1], made[1]);
    let mut had = [0; HADS];
    had[Had::Made as usize] = 1;
    had[Had::ByRecords as usize] = 1;
    had[Had::Checked as usize] = 1;
    had[Had::Differed as usize] = 1;
    assert_eq!(counted, had);
    assert_eq!(
        textures,
        Some(true),
        "the list made again stands as naming no texture's view"
    );
}

/// A placed raw view of a buffer's memory written past the mirrored slots
/// of a large heap, `RAVANA_VIEWS_AHEAD` off, then on, then on with
/// `RAVANA_VIEWS_APART`, each view's record ended before the next: off, the
/// write stages nothing and the list's bind makes the view; on, the write
/// makes it, or the views' own thread once handed it, and the bind makes
/// none, naming the view made for the write. Every list names a staged
/// slot of the same stride and readies the same bytes of the buffer's
/// copy.
#[test]
fn views_of_placed_buffers_made_at_the_write_are_those_lists_name() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let Some(start) = low_title() else {
        assert_eq!(unsafe { release(views) }, 0);
        return;
    };
    let object = buffer(start);
    let plan = plan_of(&[ResourceKind::Srv]);
    let title_heaps = [views.expose_provenance(), 0];
    let past = pc.sizing().mirrored + 50;
    let region = pc.staged().unwrap();
    let mut seen = Vec::new();
    for (ahead, apart, slot) in [
        (false, false, past),
        (true, false, past + 1),
        (true, true, past + 2),
    ] {
        crate::descriptor::staged::ahead::TESTED.set(ahead);
        crate::descriptor::staged::ahead::apart::TESTED.set(apart);
        let before = region.standing();
        write_placed_raw(state, slot, start);
        crate::descriptor::staged::ahead::apart::drained();
        let at_write = region.standing() - before;
        let table = table_in(state, slot, &plan);
        let mut list = HostList::fresh(host).unwrap();
        let words = CardHeaps {
            host,
            list: &mut list,
            title: title_heaps,
        }
        .list(&table)
        .unwrap();
        let after_bind = region.standing() - before;
        let asked: Vec<(u64, u64)> = list
            .steps()
            .iter()
            .filter_map(|step| match *step {
                Step::Refresh { from, to, .. } => Some((from, to)),
                _ => None,
            })
            .collect();
        seen.push((
            (at_write, after_bind),
            region.holds(words[0]),
            pc.stride(words[0]),
            asked,
        ));
        assert!(list.reset().is_ok());
        crate::descriptor::staged::end_key_everywhere(key_at(state, slot));
    }
    crate::descriptor::staged::ahead::TESTED.set(false);
    crate::descriptor::staged::ahead::apart::TESTED.set(false);
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    let freed = usize::try_from(start).unwrap();
    assert!(unsafe { ravana_sys::vm::free(freed, 0, 0x8000) }.is_ok());
    assert_eq!(seen[0].0, (0, 1));
    assert_eq!(seen[1].0, (1, 1));
    assert_eq!(seen[2].0, (1, 1));
    assert!(seen.iter().all(|(_, held, _, _)| *held));
    assert_ne!(seen[0].2, 0);
    assert!(seen.iter().all(|(_, _, stride, _)| *stride == seen[0].2));
    assert_eq!(seen[0].3.first().map(|&(from, _)| from), Some(start));
    assert!(seen.iter().all(|(_, _, _, asked)| *asked == seen[0].3));
}

/// The layout of a filled table of one slot, as the game's runtime gives a
/// fill's layout: its slot count at byte 8.
static ONE_SLOT: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0];

/// A placed raw view of a buffer's memory written into a heap no list
/// reads and copied into a slot of a large heap, as the game's runtime
/// fills a table, the table bound with its fill noted, `RAVANA_VIEWS_AHEAD`
/// off, then on into a mirrored slot, then on with `RAVANA_VIEWS_APART`
/// into a slot past the mirrored ones, each view's record ended before the
/// next: off, the bind stages nothing and the list makes the view; on, the
/// bind makes it, or the views' own thread once handed it, and the list
/// names it, making none. Every list names a staged slot of the same
/// stride and readies the same bytes of the buffer's copy.
#[test]
fn views_of_placed_buffers_in_filled_tables_are_made_at_their_bind() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let source = cpu_heap(1);
    let source_state = unsafe { Object::<DescriptorHeap>::state(source) };
    let Some(start) = low_title() else {
        assert_eq!(unsafe { release(views) }, 0);
        return;
    };
    let object = buffer(start);
    let plan = plan_of(&[ResourceKind::Srv]);
    let title_heaps = [views.expose_provenance(), 0];
    let region = pc.staged().unwrap();
    let layout = ONE_SLOT.as_ptr().expose_provenance() as u64;
    crate::descriptor::staged::MIRRORED_TESTED.set(true);
    let past = pc.sizing().mirrored + 50;
    let mut seen = Vec::new();
    for (ahead, apart, slot) in [(false, false, 5), (true, false, 6), (true, true, past)] {
        crate::descriptor::staged::ahead::TESTED.set(ahead);
        crate::descriptor::staged::ahead::apart::TESTED.set(apart);
        let before = region.standing();
        write_placed_raw(source_state, 0, start);
        let at = state.handle(slot).unwrap();
        let from = source_state.handle(0).unwrap();
        unsafe { simple(std::ptr::null_mut(), 1, at, from, 0) };
        crate::descriptor::staged::ahead::table_bound(at as u64, layout);
        crate::descriptor::staged::ahead::apart::drained();
        let at_bind = region.standing() - before;
        let table = table_in(state, slot, &plan);
        let mut list = HostList::fresh(host).unwrap();
        let words = CardHeaps {
            host,
            list: &mut list,
            title: title_heaps,
        }
        .list(&table)
        .unwrap();
        let after_list = region.standing() - before;
        let asked: Vec<(u64, u64)> = list
            .steps()
            .iter()
            .filter_map(|step| match *step {
                Step::Refresh { from, to, .. } => Some((from, to)),
                _ => None,
            })
            .collect();
        seen.push((
            (at_bind, after_list),
            region.holds(words[0]),
            pc.stride(words[0]),
            asked,
        ));
        assert!(list.reset().is_ok());
        crate::descriptor::staged::end_key_everywhere(key_at(state, slot));
    }
    crate::descriptor::staged::ahead::TESTED.set(false);
    crate::descriptor::staged::ahead::apart::TESTED.set(false);
    crate::descriptor::staged::MIRRORED_TESTED.set(false);
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(source) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    let freed = usize::try_from(start).unwrap();
    assert!(unsafe { ravana_sys::vm::free(freed, 0, 0x8000) }.is_ok());
    assert_eq!(seen[0].0, (0, 1));
    assert_eq!(seen[1].0, (1, 1));
    assert_eq!(seen[2].0, (1, 1));
    assert!(seen.iter().all(|(_, held, _, _)| *held));
    assert_ne!(seen[0].2, 0);
    assert!(seen.iter().all(|(_, _, stride, _)| *stride == seen[0].2));
    assert_eq!(seen[0].3.first().map(|&(from, _)| from), Some(start));
    assert!(seen.iter().all(|(_, _, _, asked)| *asked == seen[0].3));
}

/// A title view heap of `count` slots no shader sees.
fn cpu_heap(count: u32) -> *mut c_void {
    ravana_sys::probe::install();
    let description = [u64::from(count) << 32, 0, 0, 0];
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

/// 64 KiB of written-watched title memory below 2^40, where the game's
/// memory lies, so a placed view of it is named by a record of its address
/// as the game's are: its start; none where Windows gives none there.
fn low_title() -> Option<u64> {
    let placement = ravana_sys::vm::Placement {
        lowest: 0x21_0000_0000,
        highest: (1 << 40) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let start = ravana_sys::vm::allocate(None, 64 << 10, 0x20_3000, 0x04, placement).ok()?;
    u64::try_from(start).ok()
}

/// The child test of views left to records, in a process of its own.
const LEFT_CHILD: &str = "tests::table_lists::left_to_records_child";

/// In a process of its own: views of placed buffers read by address are
/// left to records, [`left_to_records_child`].
#[test]
fn views_read_by_address_are_left_to_records() {
    crate::tests::in_own_process(LEFT_CHILD);
}

/// The body of [`views_read_by_address_are_left_to_records`], records read
/// and `RAVANA_VIEWS_AHEAD` on, past the mirrored slots of a large heap: a
/// placed raw view of the fed heap written there has no staged view made at
/// the write, and neither has one written into a heap no list reads and
/// copied there at the bind of the table its fill noted, each counted as
/// left to records; a placed raw view of memory the address map has not
/// placed has its staged view made at the write as before. A list reading
/// the three through their records names the null slot for the first two
/// and the staged view of the third, making none.
#[test]
fn left_to_records_child() {
    if !crate::tests::own_process(LEFT_CHILD) {
        return;
    }
    let Some((_turn, host)) = super::records::begin_records() else {
        return;
    };
    let Some(fed) = super::records::fed_heap(host, 0x1E_8000_0000, |_| {}) else {
        return;
    };
    crate::memory::address::pass(host);
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let source = cpu_heap(1);
    let source_state = unsafe { Object::<DescriptorHeap>::state(source) };
    let Some(start) = low_title() else {
        assert_eq!(unsafe { release(views) }, 0);
        return;
    };
    let region = pc.staged().unwrap();
    let past = pc.sizing().mirrored + 50;
    let _ = crate::draw::records::take_counts();
    crate::descriptor::staged::ahead::TESTED.set(true);
    let before = region.standing();
    super::records::placed_raw(state, past, fed + 0x100, 64);
    let at_write = region.standing() - before;
    super::records::placed_raw(source_state, 0, fed + 0x200, 64);
    let at = state.handle(past + 1).unwrap();
    let from = source_state.handle(0).unwrap();
    unsafe { simple(std::ptr::null_mut(), 1, at, from, 0) };
    let layout = ONE_SLOT.as_ptr().expose_provenance() as u64;
    crate::descriptor::staged::ahead::table_bound(at as u64, layout);
    let at_bind = region.standing() - before - at_write;
    super::records::placed_raw(state, past + 2, start, 64);
    let inexact = region.standing() - before - at_write - at_bind;
    crate::descriptor::staged::ahead::TESTED.set(false);
    let kinds = [past, past + 1, past + 2].map(|slot| super::records::read_by_address(state, slot));
    let plan = TablePlan {
        slots: vec![plan_of(&[ResourceKind::Srv; 3])],
        order: Vec::new(),
    }
    .records(&[(1, 0), (1, 1), (1, 2)])
    .slots
    .swap_remove(0);
    let table = table_in(state, past, &plan);
    let mut list = HostList::fresh(host).unwrap();
    let words = CardHeaps {
        host,
        list: &mut list,
        title: [views.expose_provenance(), 0],
    }
    .list(&table)
    .unwrap();
    let after_list = region.standing() - before;
    let staged = region.holds(words[2]);
    let counted = crate::draw::records::take_counts();
    assert!(list.reset().is_ok());
    drop((list, pc));
    assert_eq!(unsafe { release(source) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    let freed = usize::try_from(start).unwrap();
    assert!(unsafe { ravana_sys::vm::free(freed, 0, 0x8000) }.is_ok());
    assert_eq!(kinds, [true, true, false]);
    assert_eq!((at_write, at_bind, inexact, after_list), (0, 0, 1, 1));
    let null = host.views().null_slot();
    assert_eq!((words[0], words[1]), (null, null));
    assert!(staged);
    assert_eq!(counted, [0, 0, 2, 1, 3]);
}
