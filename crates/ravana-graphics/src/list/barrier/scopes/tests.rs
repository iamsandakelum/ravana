//! The title's barrier groups read for their scopes, and on the card
//! recorded as global barriers that order the work around them.

use std::sync::PoisonError;

use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList7;
use windows::core::Interface;

use super::{
    ACCESSES_KNOWN, FULL, MOST_MERGED, Read, Scope, TitleBuffer, TitleGroup, TitleTexture, merged,
    orders_arguments, read, record,
};
use crate::list::handoff::{Run, Side};
use crate::list::host::HostList;
use crate::memory::factory::{Kind, make};

/// A scope of `sync` and `access`.
const fn scope(sync: [u32; 2], access: [u32; 2]) -> Scope {
    Scope { sync, access }
}

/// Two calls merged keep both calls' scopes and, where the first call's
/// work after meets the second's work before, the scope from the first's
/// before to the second's after: compute writes then copies after, and
/// copies then pixel reads after, chain into compute writes then pixel
/// reads; a pixel scope after and a compute scope before do not chain, nor
/// do all shading and copies; all shading meets compute; a call holding a
/// full barrier makes the merge one full barrier, as do too many scopes.
#[test]
fn merged_calls_keep_their_chains() {
    let (compute, copy, pixel, shading) = (0x80, 0x200, 0x10, 0x1000);
    let (write, copy_source, read) = (0x10, 0x800, 0x80);
    let first = scope([compute, copy], [write, copy_source]);
    let second = scope([copy, pixel], [copy_source, read]);
    assert_eq!(
        merged(&[first], &[second]),
        [first, second, scope([compute, pixel], [write, read])]
    );
    let apart = scope([compute, pixel], [write, read]);
    let after_compute = scope([compute, copy], [write, copy_source]);
    assert_eq!(merged(&[apart], &[after_compute]), [apart, after_compute]);
    let shaded = scope([copy, shading], [copy_source, read]);
    assert_eq!(
        merged(&[shaded], &[after_compute]),
        [
            shaded,
            after_compute,
            scope([copy, copy], [copy_source, copy_source])
        ]
    );
    assert_eq!(
        merged(&[shaded], &[scope([copy, pixel], [copy_source, read])]).len(),
        2
    );
    assert_eq!(merged(&[first], &[first]), [first]);
    assert_eq!(merged(&[first], &[FULL, second]), [FULL]);
    assert_eq!(merged(&[FULL], &[second]), [FULL]);
    let syncs = [0x4, 0x8, 0x10, 0x20, 0x40, 0x80];
    let many: Vec<Scope> = syncs
        .iter()
        .flat_map(|&before| syncs.map(|after| scope([before, after], [0, 0])))
        .collect();
    assert!(many.len() > MOST_MERGED);
    assert_eq!(merged(&many, &[second]), [FULL]);
}

/// A scope orders the argument fetch after shaders' writes when it waits
/// for some work's unordered writes, or any access, and holds every stage
/// or the fetch after it, with any access or the argument read; one for
/// shaders' reads after, one after copies' writes alone, and one of no
/// work before do not, and of several one is enough.
#[test]
fn scopes_that_order_argument_fetches() {
    assert!(orders_arguments(&[FULL]));
    let fetch = scope([0x80, 0x800], [0x10, 0x200]);
    assert!(orders_arguments(&[fetch]));
    assert!(orders_arguments(&[scope([0x80, 0x1], [0x10, 0])]));
    let reads = scope([0x80, 0x80], [0x10, 0x80]);
    assert!(!orders_arguments(&[reads]));
    assert!(!orders_arguments(&[scope([0x200, 0x800], [0x400, 0x200])]));
    assert!(!orders_arguments(&[scope(
        [0, 0x800],
        [0x8000_0000, 0x200]
    )]));
    assert!(orders_arguments(&[reads, fetch]));
    assert!(!orders_arguments(&[]));
}

/// A buffer entry of `sync` and `access`.
const fn buffer(sync: [u32; 2], access: [u32; 2]) -> TitleBuffer {
    TitleBuffer {
        sync,
        access,
        resource: 0,
        offset: 0,
        size: u64::MAX,
    }
}

/// A texture entry of `sync` and `access` between `layout`s.
const fn texture(sync: [u32; 2], access: [u32; 2], layout: [u32; 2]) -> TitleTexture {
    TitleTexture {
        sync,
        access,
        layout,
        resource: 0,
        range: [u32::MAX, 0, 0, 0, 0, 0],
        flags: 0,
        pad: 0,
    }
}

/// A group of `kind` over `records`.
fn group<T>(kind: u32, records: &[T]) -> TitleGroup {
    TitleGroup {
        kind,
        count: u32::try_from(records.len()).unwrap(),
        records: records.as_ptr().expose_provenance(),
    }
}

/// Only the syncs and accesses the title's mappings give are known, no
/// access alone among them; draws' sync and stream output are not.
#[test]
fn only_the_titles_values_are_known() {
    assert!(scope([0x80, 0x10], [0x10, 0x80]).known());
    assert!(scope([0x1, 0x1000], [0x8000_0000, 0x400]).known());
    assert!(scope([0x1, 0x1], [0x1_0000, 0x2000]).known());
    assert!(!scope([0x2, 0x1], [0, 0]).known());
    assert!(!scope([0x1, 0x1], [0x100, 0]).known());
    assert!(!scope([0x1, 0x1], [0x8000_0080, 0]).known());
}

/// A global barrier takes any access before only with any after, never no
/// access, and a pair of texture accesses only where one layout allows
/// both; buffers' accesses always.
#[test]
fn global_barriers_take_pairs_one_layout_allows() {
    assert!(FULL.global_takes());
    assert!(scope([1, 1], [0x10, 0]).global_takes());
    assert!(!scope([1, 1], [0, 0x10]).global_takes());
    assert!(!scope([1, 1], [0x8000_0000, 0x80]).global_takes());
    assert!(scope([1, 1], [0x10, 0x80]).global_takes());
    assert!(scope([1, 1], [0x400, 0x800]).global_takes());
    assert!(!scope([1, 1], [0x8, 0x80]).global_takes());
    assert!(!scope([1, 1], [0x20, 0x80]).global_takes());
    assert!(scope([1, 1], [0x1, 0x2 | 0x4]).global_takes());
    assert!(!scope([1, 1], [0x20, 0]).global_takes());
    assert!(!scope([1, 1], [0x20, 0x1]).global_takes());
    assert!(!scope([1, 1], [0x20, 0x200]).global_takes());
    assert!(scope([1, 1], [0x20, 0x40]).global_takes());
    assert!(scope([1, 1], [0x20 | 0x40, 0x20]).global_takes());
    assert!(scope([1, 1], [0x40, 0x1]).global_takes());
}

/// An entry with a value the title's mappings do not give is a full
/// barrier; one whose sync before is none, an acquire, is dropped; a
/// release, its sync after none, is dropped where releases are not kept;
/// one ordering the argument fetch orders the clamp's read too; a pair no
/// global barrier takes keeps its syncs with any access; a scope is kept
/// once.
#[test]
fn entries_are_taken_by_their_values() {
    let mut read = Read::default();
    read.take_with(scope([0x2, 0x1], [0, 0]), false);
    read.take_with(scope([0, 0x80], [0x8000_0000, 0x10]), false);
    read.take_with(scope([0x80, 0], [0x10, 0x8000_0000]), false);
    read.take_with(scope([0x80, 0x800], [0x10, 0x200]), false);
    read.take_with(scope([0x40, 0x10], [0x8, 0x80]), false);
    read.take_with(scope([0x40, 0x10], [0x8, 0x80]), false);
    assert_eq!(
        read.kept,
        [
            FULL,
            scope([0x80, 0x800 | 0x80], [0x10, 0x200 | 0x80]),
            scope([0x40, 0x10], [0, 0]),
        ]
    );
    assert_eq!((read.full, read.dropped, read.any_access), (1, 2, 2));
    assert_eq!(read.released, 0);
}

/// Where releases are kept, a release becomes a wait for its own stages'
/// work before all later work, with any access after, counted, while the
/// acquire after it, its sync before none, is still dropped: the order a
/// read of a texture and the next write of it had through the pair stays.
/// A release of depth writes, whose pair with any access after no global
/// barrier takes, waits with any access before too.
#[test]
fn releases_wait_for_their_stages() {
    let mut read = Read::default();
    read.take_with(scope([0x80, 0], [0x80, 0x8000_0000]), true);
    read.take_with(scope([0, 0x20], [0x8000_0000, 0x200]), true);
    read.take_with(scope([0x10 | 0x80, 0], [0x80, 0x8000_0000]), true);
    read.take_with(scope([0x20, 0], [0x20, 0x8000_0000]), true);
    assert_eq!(
        read.kept,
        [
            scope([0x80, 0x1], [0x80, 0]),
            scope([0x10 | 0x80, 0x1], [0x80, 0]),
            scope([0x20, 0x1], [0, 0]),
        ]
    );
    assert_eq!((read.released, read.dropped, read.any_access), (3, 1, 1));
}

/// Entries are counted by kind: a UAV write ordered without a layout
/// change, a texture layout change, and the title's own full barrier.
/// Other entries count as none of these.
#[test]
fn entries_are_counted_by_kind() {
    let buffers = [
        buffer([0x80, 0x80], [0x10, 0x10]),
        buffer([0x80, 0x80], [0x80, 0x10]),
        buffer([0x1, 0x1], [0, 0]),
    ];
    let textures = [
        texture([0x80, 0x10], [0x10, 0x80], [3, 6]),
        texture([0x80, 0x80], [0x10, 0x10], [3, 3]),
    ];
    let groups = [group(2, &buffers), group(1, &textures)];
    let read = unsafe { read(2, groups.as_ptr()) };
    assert_eq!((read.uav, read.transitions, read.full_entries), (2, 1, 1));
}

/// A call's groups: buffer and texture entries alike give their scopes, in
/// order; no groups, too many, a group of no records or of an unknown kind
/// is a full barrier.
#[test]
fn calls_read_their_groups() {
    let buffers = [
        buffer([0x80, 0x80], [0x10, 0x10]),
        buffer([0, 0x80], [0x8000_0000, 0x10]),
    ];
    let textures = [texture([0x80, 0x10], [0x10, 0x80], [3, 6])];
    let groups = [group(2, &buffers), group(1, &textures)];
    let read = unsafe { read(2, groups.as_ptr()) };
    assert_eq!(
        read.kept,
        [
            scope([0x80, 0x80], [0x10, 0x10]),
            scope([0x80, 0x10], [0x10, 0x80])
        ]
    );
    assert_eq!((read.dropped, read.textures, read.full), (1, 1, 0));
    assert_eq!(unsafe { super::read(1, std::ptr::null()) }.kept, [FULL]);
    assert_eq!(unsafe { super::read(257, groups.as_ptr()) }.kept, [FULL]);
    let empty = [group::<TitleBuffer>(2, &[])];
    assert_eq!(unsafe { super::read(1, empty.as_ptr()) }.kept, [FULL]);
    let other = [group(7, &buffers)];
    assert_eq!(unsafe { super::read(1, other.as_ptr()) }.kept, [FULL]);
}

/// On the card: bytes copied into a buffer of the card's, then the title's
/// groups recorded as global barriers, of every kind of entry, a target's
/// read after its writes and a copy's read after its write among them,
/// then the buffer copied out: the list closes, the bytes come out as they
/// went in, and the debug layer, when it is on, says nothing.
#[test]
fn scopes_order_the_card_s_work() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::list::barrier::takes_enhanced(host.device()) {
        return;
    }
    let bytes: Vec<u8> = (0..256_u32)
        .map(|at| u8::try_from(at * 5 % 251).unwrap())
        .collect();
    let upload = make(host, Kind::Upload, 256).unwrap();
    assert!(ravana_sys::safe::write(upload.cpu, &bytes));
    let card = make(host, Kind::Unordered, 256).unwrap();
    let back = make(host, Kind::ReadBack, 256).unwrap();
    let mut list = HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&card.resource, 0, &upload.resource, 0, 256);
    }
    let buffers = [
        buffer([0x200, 0x200], [0x400, 0x800]),
        buffer([0x80, 0x800], [0x10, 0x200]),
        buffer([0, 0x80], [0x8000_0000, 0x10]),
    ];
    let textures = [
        texture([0x40, 0x10], [0x8, 0x80], [2, 6]),
        texture([0x20, 0x1000], [0x20, 0x80], [4, 6]),
        texture([0x80, 0x80], [0x10, 0x10], [3, 3]),
    ];
    let groups = [group(2, &buffers), group(1, &textures)];
    let read = unsafe { read(2, groups.as_ptr()) };
    let newer = list.list().cast::<ID3D12GraphicsCommandList7>().unwrap();
    record(&newer, &read.kept);
    unsafe {
        list.list()
            .CopyBufferRegion(&back.resource, 0, &card.resource, 0, 256);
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
    let out = unsafe {
        std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), 256)
    };
    assert_eq!(out, bytes.as_slice());
    assert_eq!(crate::removal::layer_messages(host.device()), None);
}

/// On the card: a title list given groups of every kind of entry, a cache
/// action and a wait for earlier work, with the title's scopes, records
/// them and closes, and the debug layer, when it is on, says nothing.
#[test]
fn title_lists_take_their_groups_and_syncs() {
    use std::ffi::c_void;

    use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

    use crate::list::barrier::{barrier_groups, sync_cache, sync_wait};
    use crate::list::object::{List, close, make_list};
    use crate::object::{S_OK, release};

    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::list::barrier::takes_enhanced(host.device()) {
        return;
    }
    super::TESTED.store(super::SCOPES, std::sync::atomic::Ordering::Relaxed);
    let mut list: *mut c_void = std::ptr::null_mut();
    let id = ID3D12GraphicsCommandList::IID;
    assert_eq!(
        unsafe { make_list(0, true, &raw const id, &raw mut list) },
        S_OK
    );
    let buffers = [
        buffer([0x80, 0x1000], [0x10, 0x80]),
        buffer([0x80, 0x800], [0x10, 0x200]),
    ];
    let textures = [
        texture([0x40, 0x10], [0x8, 0x80], [2, 6]),
        texture([0x80, 0x80], [0x10, 0x10], [3, 3]),
    ];
    let groups = [group(2, &buffers), group(1, &textures)];
    unsafe { barrier_groups(list, 2, groups.as_ptr()) };
    assert_eq!(unsafe { sync_cache(list, 0, 0, 0, 0) }, 0);
    assert_eq!(unsafe { sync_wait(list, 0, 0, 0, 0) }, 0);
    assert_eq!(unsafe { close(list) }, S_OK);
    assert_eq!(crate::removal::layer_messages(host.device()), None);
    assert_eq!(unsafe { release::<List>(list) }, 0);
    super::TESTED.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// On the card: the scope kept from an entry of every pair of single
/// accesses the title's mappings give, any access and no access, and from
/// a release of each, recorded alone as a global barrier, closes its list:
/// one pair the runtime refuses fails the whole list at its close, as a
/// release of depth writes kept with any access after did.
#[test]
fn every_scope_kept_is_one_the_card_takes() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::list::barrier::takes_enhanced(host.device()) {
        return;
    }
    let accesses: Vec<u32> = (0..32)
        .map(|bit| 1_u32 << bit)
        .filter(|access| access & ACCESSES_KNOWN != 0)
        .chain([0, 0x8000_0000])
        .collect();
    let mut read = Read::default();
    for &before in &accesses {
        read.take_with(scope([0x1, 0], [before, 0x8000_0000]), true);
        for &after in &accesses {
            read.take_with(scope([0x1, 0x1], [before, after]), true);
        }
    }
    let refused: Vec<Scope> = read
        .kept
        .iter()
        .copied()
        .filter(|&kept| {
            let mut list = HostList::fresh(host).unwrap();
            let newer = list.list().cast::<ID3D12GraphicsCommandList7>().unwrap();
            record(&newer, &[kept]);
            list.close().is_err()
        })
        .collect();
    assert!(read.kept.len() > accesses.len());
    assert_eq!(refused, []);
}
