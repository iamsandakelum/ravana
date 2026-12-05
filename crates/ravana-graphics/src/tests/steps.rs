//! Spec 03 3.6 and 3.13: what PC lists ask of title memory at
//! submission, with values of their own.

use std::sync::PoisonError;

use crate::list::handoff::{Run, Side};
use crate::list::host::{HostList, Step};
use crate::list::pending;

/// `bytes` bytes of the processor's side of `copy` from `offset` on.
fn held(copy: &crate::memory::copy::Copy, offset: usize, bytes: usize) -> Vec<u8> {
    let at = std::ptr::with_exposed_provenance::<u8>(copy.buffer().cpu + offset);
    unsafe { std::slice::from_raw_parts(at, bytes) }.to_vec()
}

/// Each step a list asked for as (to, from, bytes) for a title copy and
/// (0, from, to) for a refresh.
fn shape(list: &HostList) -> Vec<(u64, u64, u64)> {
    list.steps()
        .iter()
        .map(|step| match *step {
            Step::Refresh { from, to, .. } => (0, from, to),
            Step::Copy { to, from, length } => (to, from, length),
            Step::Expand(ref expansion) => (u64::MAX, expansion.from, 0),
            Step::Fill { from, length, .. } => (u64::MAX - 1, from, length),
            Step::Placed(ref placed) => (u64::MAX - 2, placed.from, placed.length),
        })
        .collect()
}

/// On the card: a find gives the card address in the copy of title
/// memory holding it and the rest of the copy; the refreshes a list asks
/// of one copy join until a title copy, done by the processor at
/// submission after the refreshes before it and before those after it,
/// which take what it wrote; a title copy from memory that is not
/// committed is left out.
#[test]
fn lists_bring_title_memory_up_at_submission() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let length: usize = 2 * (64 << 10);
    let mut title: Vec<u8> = (0..length)
        .map(|index| u8::try_from(index * 13 % 251).unwrap_or(0))
        .collect();
    title[4096..4352].fill(0);
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_0002_usize;
    crate::memory::table::register(start, length as u64, object);
    let mut list = HostList::fresh(host).unwrap();
    let (gpu, rest) = list.find(host, start + 4096, 256).unwrap();
    let copy = crate::memory::table::peek(start + 4096, 256).unwrap();
    assert_eq!(
        (gpu, rest),
        (copy.shader_buffer().gpu + 4096, length as u64 - 4096)
    );
    assert!(list.find(host, start + 4000, 16).is_some());
    list.defer_copy(start + 4096, start, 256);
    list.defer_copy(start + 8192, start, 0);
    assert!(list.find(host, start + 4096, 256).is_some());
    list.defer_copy(0x1000, start, 16);
    assert_eq!(
        shape(&list),
        [
            (0, start + 4000, start + 4352),
            (start + 4096, start, 256),
            (0, start + 4096, start + 4352),
            (0x1000, start, 16),
        ]
    );
    assert_eq!(list.prepare(), (352 + 256, 256));
    assert_eq!(title[4096..4352], title[..256]);
    title[4096..4352].fill(0);
    assert!(list.close().is_ok());
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    run.run(host);
    assert_eq!(title[4096..4352], title[..256]);
    assert_eq!(held(&copy, 4096, 256), title[..256]);
    assert_eq!(held(&copy, 4000, 96), title[4000..4096]);
    crate::memory::table::unregister(start, object);
}

/// On the card, spec 01 3.8 step 8: two lists of one submission asking
/// for the same range of a copy of memory nothing watches bring it up
/// once, where each list took it whole; a title copy in the later list
/// brings up first what is pending, and the refresh asked after it takes
/// what it wrote.
#[test]
fn a_submission_brings_a_copy_up_once() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let length: usize = 2 * (64 << 10);
    let mut title: Vec<u8> = (0..length)
        .map(|index| u8::try_from(index * 7 % 241).unwrap_or(0))
        .collect();
    title[8192..8448].fill(0);
    let start = title.as_ptr().expose_provenance() as u64;
    let object = 0x5150_0003_usize;
    crate::memory::table::register(start, length as u64, object);
    let mut first = HostList::fresh(host).unwrap();
    let mut second = HostList::fresh(host).unwrap();
    assert!(first.find(host, start + 8192, 256).is_some());
    assert!(second.find(host, start + 8192, 256).is_some());
    let copy = crate::memory::table::peek(start + 8192, 256).unwrap();
    assert_eq!(pending::prepare(&[&first, &second]), (256, 0));
    let mut third = HostList::fresh(host).unwrap();
    let mut fourth = HostList::fresh(host).unwrap();
    assert!(third.find(host, start + 8192, 256).is_some());
    fourth.defer_copy(start + 8192, start, 256);
    assert!(fourth.find(host, start + 8192, 256).is_some());
    assert_eq!(pending::prepare(&[&third, &fourth]), (512, 256));
    assert_eq!(title[8192..8448], title[..256]);
    assert_eq!(held(&copy, 8192, 256), title[..256]);
    crate::memory::table::unregister(start, object);
}

/// On the card, spec 01 3.8 step 6.1: a submission asks the write log
/// about one span per copy across its lists, from the lowest address its
/// refreshes ask for to the highest end, copies in the order they first
/// come; once a refresh has found that nothing watches a copy's memory,
/// the copy is left out.
#[test]
fn a_submission_asks_one_span_a_copy() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let half: usize = 64 << 10;
    let title = vec![1_u8; 2 * half];
    let start = title.as_ptr().expose_provenance() as u64;
    let (low, high) = (0x5150_0004_usize, 0x5150_0005_usize);
    crate::memory::table::register(start, half as u64, low);
    crate::memory::table::register(start + half as u64, half as u64, high);
    let mut first = HostList::fresh(host).unwrap();
    let mut second = HostList::fresh(host).unwrap();
    assert!(first.find(host, start + 100, 50).is_some());
    assert!(first.find(host, start + 65_546, 20).is_some());
    assert!(second.find(host, start + 9_000, 100).is_some());
    let at = |offset: u64| usize::try_from(start + offset).unwrap();
    assert_eq!(
        pending::asked(&[&first, &second]),
        [(at(100), at(9_100)), (at(65_546), at(65_566))]
    );
    assert_eq!(pending::prepare(&[&first, &second]).1, 0);
    assert_eq!(
        pending::asked(&[&first, &second]),
        [] as [(usize, usize); 0]
    );
    drop((first, second));
    crate::memory::table::unregister(start, low);
    crate::memory::table::unregister(start + half as u64, high);
    drop(title);
}

/// Spec 03 3.6's upload buckets with values of our own: at least 64 KiB,
/// powers of two up to 16 MiB, none above.
#[test]
fn upload_buckets() {
    use crate::memory::factory::bucket;
    assert_eq!(bucket(1), Some(64 << 10));
    assert_eq!(bucket(65_537), Some(128 << 10));
    assert_eq!(bucket(16 << 20), Some(16 << 20));
    assert_eq!(bucket((16 << 20) + 1), None);
}

/// On the card: an upload buffer given back is taken again for a size of
/// its bucket, and one above 16 MiB is made at its own size.
#[test]
fn upload_buffers_come_again() {
    use crate::memory::factory::{give_back, upload};
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let Some(host) = crate::host::host() else {
        return;
    };
    let first = upload(host, 100 << 10).unwrap();
    assert_eq!(first.size, 128 << 10);
    let resource = first.resource.clone();
    give_back(first);
    let again = upload(host, 70 << 10).unwrap();
    assert_eq!(again.resource, resource);
    let large = upload(host, (16 << 20) + 4096).unwrap();
    assert_eq!(large.size, (16 << 20) + 4096);
}
