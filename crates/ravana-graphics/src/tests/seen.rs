//! Staged slots a list readies once, `RAVANA_STAGED_SEEN`, on the card: a
//! buffer view past the mirrored slots readied from the view made into its
//! staged slot asks what readying its record asks, once a list until the
//! list writes the game's memory; two regions' slots of the same number
//! stand apart; a slot over a buffer object the processor writes, readied
//! once, has the object noted open once a write lock opens on it, with no
//! readying again; and with the check on, a slot found readied and readied
//! again asks nothing new.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use ravana_programs::native::ResourceKind;
use windows::Win32::Graphics::Direct3D12::{ID3D12DescriptorHeap, ID3D12Resource};
use windows::core::Interface;

use super::method;
use crate::descriptor::heap::{DescriptorHeap, create};
use crate::descriptor::pc::PcHeap;
use crate::descriptor::write::shader_resource;
use crate::draw::binder::{Fresh, Heaps};
use crate::draw::plan::{Entry, SlotPlan};
use crate::draw::run::CardHeaps;
use crate::draw::seen::{CHECKED, COUNTED_TESTED, DIFFERED, READIED};
use crate::host::Host;
use crate::list::host::{HostList, Step};
use crate::memory::finals::{Buffer, Lock};
use crate::memory::uploaded::{self, Creating};
use crate::object::{Object, S_OK};
use crate::resource::formats::ResourceDescription;
use crate::resource::objects::create_at;

/// A method taking only the object and giving a count.
type Count = unsafe extern "system" fn(*mut c_void) -> u32;

/// A typed view of 64 floats from a buffer's start.
const TYPED: [u32; 10] = [41, 1, 0x1688, 0, 0, 0, 64, 0, 0, 0];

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

/// A title buffer of `width` bytes over title memory at `start`.
fn buffer(start: u64, width: u64) -> *mut c_void {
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

/// The plan of a table of one shader-resource view.
fn plan() -> SlotPlan {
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

/// Writes a typed view of `object` into title slot `slot` of `views`: the
/// table of it, read through `plan`.
fn table_of(views: *mut c_void, slot: u32, object: *mut c_void, plan: &SlotPlan) -> Fresh<'_> {
    let state = unsafe { Object::<DescriptorHeap>::state(views) };
    let handle = state.handle(slot).unwrap();
    let typed = TYPED;
    unsafe { shader_resource(std::ptr::null_mut(), object, &raw const typed, handle) };
    Fresh {
        handle: handle as u64,
        count: 1,
        plan,
        selected: &[],
        stores: false,
    }
}

/// Has this test thread ready staged slots once when `seen`, checking those
/// found readied when `check`, its counts begun anew.
fn seeing(seen: bool, check: bool) {
    crate::draw::seen::TESTED.set((seen, check));
    COUNTED_TESTED.set([0; 3]);
}

/// The ranges `list` asks to bring up to date, in order.
fn refreshes(list: &HostList) -> Vec<(u64, u64)> {
    list.steps()
        .iter()
        .filter_map(|step| match *step {
            Step::Refresh { from, to, .. } => Some((from, to)),
            _ => None,
        })
        .collect()
}

/// A buffer view past the mirrored slots, read through a list, is readied
/// from its staged slot once a list with the slots readied once, again
/// once the list writes the game's memory and once in another list, and
/// asks the range of the copy its record would; without the switch no slot
/// is readied so, and the record asks the same.
#[test]
fn staged_slots_ready_once_a_list_as_their_records_would() {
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
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start, 8192);
    let plan = plan();
    let table = table_of(views, pc.sizing().mirrored + 40, object, &plan);
    let title_heaps = [views.expose_provenance(), 0];
    let mut seen = Vec::new();
    for on in [true, false] {
        seeing(on, false);
        let mut list = HostList::fresh(host).unwrap();
        let mut card = CardHeaps {
            host,
            list: &mut list,
            title: title_heaps,
        };
        let words = card.list(&table).unwrap();
        let first = COUNTED_TESTED.get()[READIED];
        card.list(&table).unwrap();
        let again = COUNTED_TESTED.get()[READIED];
        card.list.scratch.forget_fills();
        card.list(&table).unwrap();
        let written = COUNTED_TESTED.get()[READIED];
        let asked = refreshes(&list);
        assert!(list.reset().is_ok());
        let mut other = HostList::fresh(host).unwrap();
        CardHeaps {
            host,
            list: &mut other,
            title: title_heaps,
        }
        .list(&table)
        .unwrap();
        let elsewhere = COUNTED_TESTED.get()[READIED];
        assert!(other.reset().is_ok());
        seen.push((words[0], [first, again, written, elsewhere], asked));
    }
    seeing(false, false);
    let staged = pc.staged().is_some_and(|region| region.holds(seen[0].0));
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    assert!(staged, "the view was not staged");
    assert_eq!(seen[0].1, [1, 1, 2, 3]);
    assert_eq!(seen[1].1, [0, 0, 0, 0]);
    assert_eq!(seen[0].2.first(), Some(&(start, start + 256)));
    assert_eq!(seen[0].2, seen[1].2);
}

/// Two regions' staged slots of the same number, named by one list for two
/// tables in two heaps, are readied each once: the bits of one stand apart
/// from the other's.
#[test]
fn staged_slots_of_two_regions_stand_apart() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((first_views, first_pc)) = large_heap(host) else {
        return;
    };
    let Some((second_views, second_pc)) = large_heap(host) else {
        let release: Count = unsafe { method(first_views, 0x10) };
        assert_eq!(unsafe { release(first_views) }, 0);
        return;
    };
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start, 8192);
    let plan = plan();
    let first_table = table_of(first_views, first_pc.sizing().mirrored + 40, object, &plan);
    let second_table = table_of(
        second_views,
        second_pc.sizing().mirrored + 40,
        object,
        &plan,
    );
    seeing(true, false);
    let mut list = HostList::fresh(host).unwrap();
    let mut counts = Vec::new();
    let mut numbers = Vec::new();
    for _ in 0..2 {
        for (views, pc, table) in [
            (first_views, &first_pc, &first_table),
            (second_views, &second_pc, &second_table),
        ] {
            let words = CardHeaps {
                host,
                list: &mut list,
                title: [views.expose_provenance(), 0],
            }
            .list(table)
            .unwrap();
            counts.push(COUNTED_TESTED.get()[READIED]);
            numbers.push(
                pc.staged()
                    .filter(|region| region.holds(words[0]))
                    .map(|region| words[0] - region.span().0),
            );
        }
    }
    assert!(list.reset().is_ok());
    seeing(false, false);
    drop((first_pc, second_pc));
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    for views in [first_views, second_views] {
        let release: Count = unsafe { method(views, 0x10) };
        assert_eq!(unsafe { release(views) }, 0);
    }
    drop(title);
    assert!(numbers.iter().all(Option::is_some), "{numbers:?}");
    assert_eq!(numbers[0], numbers[1], "the slots' numbers differ");
    assert_eq!(counts, [1, 2, 2, 2]);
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
    let resource = buffer(
        u64::try_from(memory).unwrap(),
        u64::try_from(length).unwrap(),
    );
    let made = Buffer {
        flags: 4,
        memory,
        length,
    };
    let registered = uploaded::created(made);
    uploaded::create_ended();
    (resource, made, registered)
}

/// A staged slot over a buffer object the processor writes, readied once
/// while its lock is closed, has the object noted open at the list's next
/// read of the table once a write lock opens on it, with no readying of the
/// slot again; while the lock was closed nothing was noted.
#[test]
fn staged_slots_over_buffer_objects_note_them_open() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((views, pc)) = large_heap(host) else {
        return;
    };
    let release: Count = unsafe { method(views, 0x10) };
    let Some(memory) = combined_memory(0x1F_8000_0000, 64 << 10) else {
        assert_eq!(unsafe { release(views) }, 0);
        return;
    };
    uploaded::TESTED.store(true, Ordering::Relaxed);
    let (object, made, registered) = buffer_object(memory, 0x1000);
    let plan = plan();
    let table = table_of(views, pc.sizing().mirrored + 40, object, &plan);
    let lock = Lock {
        pointer: memory,
        size: 0x1000,
        mode: 2,
        buffer: Some(made),
    };
    seeing(true, false);
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: [views.expose_provenance(), 0],
    };
    let words = card.list(&table).unwrap();
    let closed = (card.list.open_uses().len(), COUNTED_TESTED.get()[READIED]);
    let opened = uploaded::locked(&lock);
    card.list(&table).unwrap();
    let open = (card.list.open_uses().len(), COUNTED_TESTED.get()[READIED]);
    let unlocked = uploaded::unlocking(&lock);
    assert!(list.reset().is_ok());
    seeing(false, false);
    let staged = pc.staged().is_some_and(|region| region.holds(words[0]));
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    uploaded::released(memory);
    uploaded::TESTED.store(false, Ordering::Relaxed);
    assert_eq!(unsafe { release(views) }, 0);
    assert!(registered && opened && unlocked && staged);
    assert_eq!((closed, open), ((0, 1), (1, 1)));
}

/// With the check on, a staged slot a list found readied is readied again
/// at each read and asks nothing new.
#[test]
fn staged_slots_found_readied_ask_nothing_new() {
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
    let title = vec![0_u8; 8192 + 256];
    let start = on_256(&title);
    let object = buffer(start, 8192);
    let plan = plan();
    let table = table_of(views, pc.sizing().mirrored + 40, object, &plan);
    seeing(true, true);
    let mut list = HostList::fresh(host).unwrap();
    let mut card = CardHeaps {
        host,
        list: &mut list,
        title: [views.expose_provenance(), 0],
    };
    for _ in 0..3 {
        card.list(&table).unwrap();
    }
    let counted = COUNTED_TESTED.get();
    assert!(list.reset().is_ok());
    seeing(false, false);
    drop(pc);
    let let_go: Count = unsafe { method(object, 0x10) };
    assert_eq!(unsafe { let_go(object) }, 0);
    assert_eq!(unsafe { release(views) }, 0);
    drop(title);
    assert_eq!(
        (counted[READIED], counted[CHECKED], counted[DIFFERED]),
        (1, 2, 0)
    );
}
