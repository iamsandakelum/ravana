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
//! bytes asked in the copy its staged slot shows.

use std::ffi::c_void;
use std::sync::Arc;

use ravana_programs::native::ResourceKind;
use windows::Win32::Graphics::Direct3D12::{ID3D12DescriptorHeap, ID3D12Resource};
use windows::core::Interface;

use super::method;
use crate::descriptor::heap::{DescriptorHeap, create};
use crate::descriptor::pc::{PcHeap, SHADER_READ};
use crate::descriptor::record::{self, VIEW_TAG};
use crate::descriptor::write::{constant, shader_resource};
use crate::draw::binder::{Fresh, Heaps};
use crate::draw::plan::{Entry, SlotPlan};
use crate::draw::run::CardHeaps;
use crate::host::Host;
use crate::list::host::{HostList, Step};
use crate::object::{Object, S_OK};
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::create_at;

/// A method taking only the object and giving a count.
type Count = unsafe extern "system" fn(*mut c_void) -> u32;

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
fn on_256(backing: &[u8]) -> u64 {
    (backing.as_ptr().expose_provenance() as u64).next_multiple_of(256)
}

/// A title heap as large as the card's view heap on `host`, its card side
/// made with a staged region: the heap and its card side; none, the heap
/// let go, on a card that shows every title slot.
fn large_heap(host: &Host) -> Option<(*mut c_void, Arc<PcHeap>)> {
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
        unsafe { crate::descriptor::copy::simple(std::ptr::null_mut(), 2, to, from, 0) };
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
