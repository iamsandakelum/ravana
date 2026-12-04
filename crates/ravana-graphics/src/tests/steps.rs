//! Spec 03 3.6 and 3.13: what PC lists ask of title memory at
//! submission, with values of their own.

use std::sync::PoisonError;

use crate::list::handoff::{Run, Side};
use crate::list::host::{HostList, Step};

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
