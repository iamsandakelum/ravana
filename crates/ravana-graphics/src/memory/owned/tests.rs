//! The alias pool as the card's, with reservations of the tests' own far
//! from any other test's: the pool found by its reservation, and a buffer
//! in it given the card's own copy, which lists ask nothing of; the title
//! memory copies stand for counted each byte once; and with the pool
//! shared, buffers over the same pages given copies over the same memory.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use super::{COUNTS, READ, TESTED, in_pool, note_read};
use crate::memory::taken::Reader;

/// The alias pool's flags and protection.
const POOL: (u64, u32) = (0x23, 0x2404);

/// A range lies in the pool when the smallest reservation holding all of it
/// has the pool's flags and protection; the streaming pager's pool, the
/// write-combined heap, a range crossing out of the pool, a commit of other
/// flags inside the pool and memory no reservation holds are not the pool.
/// The pool's reservations kept apart or not (`RAVANA_POOL_APART`), those
/// noted before they were kept apart and after, the answers are the same.
#[test]
fn the_pool_is_found_by_its_reservation() {
    let base = 0x7B_0000_0000_usize;
    for apart in [false, true] {
        crate::memory::census::force_pool_apart(Some(apart));
        ravana_watch::notices::reserved(base, 1 << 20, POOL);
        ravana_watch::notices::reserved(base + (2 << 20), 1 << 20, (0x23, 0x2004));
        ravana_watch::notices::reserved(base + (4 << 20), 1 << 20, (0x283, 0x2404));
        ravana_watch::notices::reserved(base + (8 << 20), 1 << 20, POOL);
        ravana_watch::notices::reserved(base + (8 << 20) + 0x1000, 0x1000, (0, 0x4));
        let at = u64::try_from(base).unwrap();
        assert!(in_pool(at, 0x1000));
        assert!(in_pool(at + 0xF_F000, 0x1000));
        assert!(!in_pool(at + 0xF_F000, 0x2000));
        assert!(!in_pool(at + (2 << 20), 0x1000));
        assert!(!in_pool(at + (4 << 20), 0x1000));
        assert!(!in_pool(at + (6 << 20), 0x1000));
        assert!(in_pool(at + (8 << 20), 0x1000));
        assert!(!in_pool(at + (8 << 20) + 0x1000, 0x100));
        assert!(in_pool(at + (8 << 20) + 0x2000, 0x100));
    }
    crate::memory::census::force_pool_apart(None);
}

/// On the card: a buffer the game made in the pool is given a copy in the
/// card's memory alone, which a list neither refreshes nor declares
/// written; a read of the pool's title memory is counted once a copy
/// stands.
#[test]
fn pool_buffers_are_the_cards() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    TESTED.set(true);
    let Some(host) = crate::host::host() else {
        return;
    };
    let base = 0x7B_4000_0000_usize;
    ravana_watch::notices::reserved(base, 16 << 20, POOL);
    let at = u64::try_from(base).unwrap();
    crate::memory::table::register(at + 0x1_0000, 0x2_0000, 0x7B40);
    let copy = crate::memory::table::find(host, at + 0x1_0100, 0x40).unwrap();
    assert!(copy.is_fed() && copy.object().is_none());
    assert_eq!(copy.range(), (at + 0x1_0000, 0x2_0000));
    let again = crate::memory::table::find(host, at + 0x2_0000, 0x10).unwrap();
    assert!(std::sync::Arc::ptr_eq(&copy, &again));
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    list.refresh(&copy, at + 0x1_0000, 0x100);
    list.declare_written(&copy, at + 0x1_0000, 0x100);
    assert!(list.steps().is_empty() && list.declared().is_empty());
    assert!(list.read_back().is_empty());
    list.recycle();
    let fills = COUNTS[READ + Reader::Fill as usize].load(Ordering::Relaxed);
    note_read(Reader::Fill, at + 0x1_0000, 8);
    note_read(Reader::Fill, at + (32 << 20), 8);
    assert_eq!(
        COUNTS[READ + Reader::Fill as usize].load(Ordering::Relaxed),
        fills + 1
    );
    crate::memory::table::unregister(at + 0x1_0000, 0x7B40);
}

/// Ranges cover each byte once whatever their order: ranges apart add up,
/// a range inside another adds nothing, and overlapping ones add what lies
/// past the reach before them.
#[test]
fn ranges_cover_each_byte_once() {
    assert_eq!(super::covered(&mut []), 0);
    assert_eq!(super::covered(&mut [(0x100, 0x200), (0x300, 0x380)]), 0x180);
    assert_eq!(super::covered(&mut [(0x100, 0x400), (0x200, 0x300)]), 0x300);
    assert_eq!(
        super::covered(&mut [(0x200, 0x500), (0x100, 0x300), (0x480, 0x600)]),
        0x500
    );
}

/// Copies `bytes` into `buffer` from its start on the card on `host`, in a
/// list of its own run to its end.
fn card_writes(host: &crate::host::Host, buffer: &crate::memory::factory::Buffer, bytes: &[u8]) {
    use crate::memory::factory::{Kind, make};
    let length = u64::try_from(bytes.len()).unwrap();
    let upload = make(host, Kind::Upload, length).unwrap();
    assert!(ravana_sys::safe::write(upload.cpu, bytes));
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&buffer.resource, buffer.at, &upload.resource, 0, length);
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
}

/// The first `length` bytes of `buffer`, read back from the card on
/// `host`.
fn card_reads(
    host: &crate::host::Host,
    buffer: &crate::memory::factory::Buffer,
    length: u64,
) -> Vec<u8> {
    use crate::memory::factory::{Kind, make};
    let back = make(host, Kind::ReadBack, length).unwrap();
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&back.resource, 0, &buffer.resource, buffer.at, length);
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    let read = std::ptr::with_exposed_provenance::<u8>(back.cpu);
    unsafe { std::slice::from_raw_parts(read, usize::try_from(length).unwrap()) }.to_vec()
}

/// On the card with the pool shared and its buffers members: two buffers
/// the game made over the same pages of one view of the pool get copies
/// placed in the pool's shared heap, so the bytes the card writes through
/// one's copy are read through the other's, as the game reads them through
/// the pool's memory; a third, over another page, lies apart and reads
/// none of them.
#[test]
fn pool_buffers_over_one_page_share_their_copies() {
    use crate::list::barrier::scopes::{self, SCOPES};
    use crate::resource::formats::{BUFFER, ResourceDescription};
    use crate::resource::shared;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    if !crate::list::barrier::takes_enhanced(host.device()) {
        return;
    }
    scopes::TESTED.store(SCOPES, Ordering::Relaxed);
    shared::TESTED.set(true);
    TESTED.set(true);
    let base = 0x7B_8000_0000_usize;
    let section = 0x00A5_0000_u64;
    ravana_watch::notices::reserved(base, 16 << 20, POOL);
    for (at, shown) in [(0, section), (4 << 20, section), (8 << 20, section + 1)] {
        ravana_watch::notices::view_mapped(base + at, 1 << 20, shown, 0);
    }
    let width = 64 << 10;
    let description = ResourceDescription {
        dimension: BUFFER,
        width,
        height: 1,
        depth_or_array: 1,
        mips: 1,
        samples: 1,
        layout: 1,
        flags: 4,
        ..ResourceDescription::default()
    };
    let addresses = [0, 4 << 20, 8 << 20].map(|at| u64::try_from(base + at).unwrap());
    let objects = [0x7B80_usize, 0x7B81, 0x7B82];
    for (&address, &object) in addresses.iter().zip(&objects) {
        crate::memory::table::register(address, width, object);
        shared::member(object, address, &description);
    }
    let copies = addresses.map(|address| crate::memory::table::find(host, address, width));
    let placed = copies.iter().all(|copy| {
        copy.as_ref()
            .is_some_and(|copy| copy.is_fed() && shared::placed(&copy.shader_buffer().resource))
    });
    let pattern: Vec<u8> = (0..4096_u32)
        .map(|at| u8::try_from(at % 251).unwrap() ^ 0x5A)
        .collect();
    let read = if let [Some(first), Some(second), Some(apart)] = &copies {
        card_writes(host, first.shader_buffer(), &pattern);
        Some((
            card_reads(host, second.shader_buffer(), 4096),
            card_reads(host, apart.shader_buffer(), 4096),
        ))
    } else {
        None
    };
    drop(copies);
    for (&address, &object) in addresses.iter().zip(&objects) {
        crate::memory::table::unregister(address, object);
        shared::gone(object, address);
    }
    ravana_watch::notices::unmapping(base, 16 << 20);
    ravana_watch::notices::freed(base, 16 << 20);
    TESTED.set(false);
    shared::TESTED.set(false);
    scopes::TESTED.store(0, Ordering::Relaxed);
    assert!(
        placed,
        "the pool's buffers were not placed in its shared heap"
    );
    let (through, apart) = read.expect("the pool's buffers had no copies");
    assert_eq!(
        through, pattern,
        "the bytes written through one copy were not read through the other"
    );
    assert_ne!(apart, pattern, "a buffer over another page read them");
}
