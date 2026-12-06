//! Spec 06 3.6.2 step 3 on the card: a table holding a constant buffer
//! off 256 bytes made afresh in scratch slots of the view heap's PC heap,
//! its constants filled into the list's scratch at submission, found
//! again by its records until the list writes title memory; and spec 05
//! 3.16 through such a table: only the entries its program reads leave
//! the pick backlog.

use std::ffi::c_void;

use ravana_programs::native::ResourceKind;
use windows::Win32::Graphics::Direct3D12::ID3D12DescriptorHeap;
use windows::core::Interface;

use super::method;
use crate::descriptor::heap::{DescriptorHeap, create, heap_of};
use crate::descriptor::view::TitleView;
use crate::descriptor::write::constant;
use crate::draw::binder::{DESCRIPTOR_BYTES, Fresh, Heaps};
use crate::draw::heap_pass::{forget_heap, slot_made, state_of};
use crate::draw::plan::{Entry, SlotPlan};
use crate::draw::run::CardHeaps;
use crate::list::host::{HostList, Step};
use crate::object::{Object, S_OK};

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

/// A shader-resource view of a placed 2D texture of 64 by 32 texels of
/// eight-bit RGBA at `address`.
fn placed(address: u64) -> TitleView {
    let mut resource = [0; 14];
    resource[0] = 3;
    resource[4] = 64;
    resource[6] = 32;
    resource[7] = 1 | 1 << 16;
    resource[8] = 28;
    resource[9] = 1;
    let mut view = [0; 16];
    view[10] = u32::try_from(address & 0xFFFF_FFFF).unwrap();
    view[11] = u32::try_from(address >> 32).unwrap();
    TitleView::Placed {
        unordered: false,
        resource,
        view,
    }
}

/// Whether `slot` of `heap` waits in its pick backlog.
fn queued(heap: &DescriptorHeap, slot: u32) -> bool {
    state_of(heap).unwrap().backlog.lock().unwrap().queued(slot)
}

/// The fills a list asked for: title address, processor address, bytes.
fn fills(list: &HostList) -> Vec<(u64, usize, u64)> {
    list.steps()
        .iter()
        .filter_map(|step| match *step {
            Step::Fill { from, into, length } => Some((from, into, length)),
            _ => None,
        })
        .collect()
}

/// A table of a constant buffer 16 bytes into title memory and a slot
/// with nothing in it is made in two scratch slots, its constants filled
/// at submission, and the list notes them as its root slot's for the
/// bind; asked again it is the same table; after the list wrote title
/// memory it is made again, with its own fill.
#[test]
fn makes_tables_afresh_on_the_card() {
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
    let mut title: Vec<u8> = (0..1024_u32)
        .map(|index| u8::try_from(index % 251).unwrap_or(0))
        .collect();
    let start = title.as_mut_ptr().expose_provenance() as u64 + 16;
    let words = [
        u32::try_from(start & 0xFFFF_FFFF).unwrap(),
        u32::try_from(start >> 32).unwrap(),
        256,
        0,
    ];
    let first_handle = state.handle(2).unwrap();
    unsafe { constant(std::ptr::null_mut(), &raw const words, first_handle) };
    let plan = SlotPlan {
        slot: 1,
        cbv: true,
        uav: false,
        highest: 8,
        entries: vec![
            Entry {
                offset: 0,
                kind: ResourceKind::Cbv,
            },
            Entry {
                offset: 8,
                kind: ResourceKind::Srv,
            },
        ],
        views: Vec::new(),
        descriptors: vec![(0, 0), (1, 1)],
    };
    let table = Fresh {
        handle: first_handle as u64,
        count: 2,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    let title_heaps = [views.expose_provenance(), 0];
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: title_heaps,
    };
    let offset = card.fresh(&table).unwrap();
    assert_eq!(card.fresh(&table), Some(offset));
    assert_eq!(
        card.list.tables.taken(1),
        Some((offset / DESCRIPTOR_BYTES, 2))
    );
    let pc = unsafe { heap_of(title_heaps[0]) }.unwrap();
    assert!(offset / DESCRIPTOR_BYTES >= pc.sizing().mirrored);
    assert_eq!(pc.stride(offset / DESCRIPTOR_BYTES), 0);
    let made = fills(&list);
    assert_eq!(made.len(), 1);
    assert_eq!((made[0].0, made[0].2), (start, 256));
    list.defer_copy(start + 512, start + 256, 16);
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: title_heaps,
    };
    let again = card.fresh(&table).unwrap();
    assert_ne!(again, offset);
    let made = fills(&list);
    assert_eq!(made.len(), 2);
    list.prepare();
    for &(from, into, length) in &made {
        let source = usize::try_from(from - (start - 16)).unwrap();
        let length = usize::try_from(length).unwrap();
        let filled = unsafe {
            std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(into), length)
        };
        assert_eq!(filled, &title[source..source + length]);
    }
    drop(list);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
}

/// Two title slots showing textures wait in the pick backlog; a table
/// over both whose program reads only the first takes that one out, as
/// the draw brings its texture up to date, and leaves the second for the
/// texture pass, as another program may pick it by index; the same table
/// with the second picked by a root constant takes it out too. Each time
/// the list's held changes to the backlog are applied before it is read.
#[test]
fn tables_take_out_only_what_they_read() {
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
    forget_heap(state);
    slot_made(state, 4, Some(&placed(0x3_0000_0000)), false);
    slot_made(state, 5, Some(&placed(0x3_0010_0000)), false);
    assert!(queued(state, 4) && queued(state, 5));
    let plan = SlotPlan {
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
    };
    let table = Fresh {
        handle: state.handle(4).unwrap() as u64,
        count: 2,
        plan: &plan,
        selected: &[],
        stores: false,
    };
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: [views.expose_provenance(), 0],
    };
    assert!(card.fresh(&table).is_some());
    card.list.apply_backlog();
    assert!(!queued(state, 4));
    assert!(queued(state, 5));
    let picked = Fresh {
        selected: &[1],
        ..table
    };
    assert!(card.fresh(&picked).is_some());
    card.list.apply_backlog();
    assert!(!queued(state, 5));
    drop(list);
    forget_heap(state);
    assert_eq!(unsafe { release(views) }, 0);
}
