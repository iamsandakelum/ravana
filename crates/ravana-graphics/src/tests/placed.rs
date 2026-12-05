//! Spec 04 3.4: the title's buffer copies done on the card at their place
//! in a list, with values of their own.

use std::sync::{Arc, PoisonError};

use crate::host::Host;
use crate::list::handoff::{Run, Side};
use crate::list::host::{HostList, Step};
use crate::list::placed;
use crate::memory::copy::Copy;
use crate::memory::factory::{self, Buffer, Kind};

/// Records on `list` a write of the four bytes at `at` of `values` into
/// title `address` of `copy`, as a shader's would be: on the card, in the
/// buffer shaders bind, declared written.
fn writes(
    host: &Host,
    list: &mut HostList,
    copy: &Arc<Copy>,
    address: u64,
    values: (&Buffer, u64),
) {
    list.declare_written(copy, address, 4);
    crate::list::barrier::everything(host.device(), list.list());
    let offset = address - copy.range().0;
    let (buffer, at) = values;
    unsafe {
        list.list().CopyBufferRegion(
            &copy.shader_buffer().resource,
            offset,
            &buffer.resource,
            at,
            4,
        );
    }
}

/// Records on `list` a read of `length` bytes at title `address` as
/// shaders see them there in `copy`, into `into` at `at`.
fn reads(
    host: &Host,
    list: &HostList,
    copy: &Copy,
    (address, length): (u64, u64),
    into: (&Buffer, u64),
) {
    crate::list::barrier::everything(host.device(), list.list());
    let offset = address - copy.range().0;
    let (buffer, at) = into;
    unsafe {
        list.list().CopyBufferRegion(
            &buffer.resource,
            at,
            &copy.shader_buffer().resource,
            offset,
            length,
        );
    }
}

/// `length` bytes of the processor-mapped `buffer` from `at`.
fn mapped(buffer: &Buffer, at: usize, length: usize) -> Vec<u8> {
    let start = std::ptr::with_exposed_provenance::<u8>(buffer.cpu + at);
    unsafe { std::slice::from_raw_parts(start, length) }.to_vec()
}

/// Four bytes of a little-endian `value` and then `fill` to 64 bytes.
fn led(value: u8, fill: u8) -> Vec<u8> {
    let mut bytes = vec![fill; 64];
    bytes[..4].copy_from_slice(&[value, 0, 0, 0]);
    bytes
}

/// On the card, spec 04 3.4 and its behaviour case 22 with values of our
/// own: in one list, two copies to the same bytes each read as they stand
/// in the list; a copy of what a shader wrote earlier in the list takes
/// what it wrote; a copy within one copy of title memory, of bytes a
/// shader wrote after a copy of zeros, goes through a buffer between;
/// title memory ends with the last of everything, and a copy into memory
/// no copy holds yet is left to the processor.
#[test]
fn copies_run_at_their_place_in_the_list() {
    let _turn = super::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let page: usize = 64 << 10;
    let mut sources = vec![0_u8; page];
    sources[..64].fill(0x5a);
    sources[256..320].fill(0x6b);
    sources[512..576].fill(0x7c);
    let target = vec![0x11_u8; page];
    let from = sources.as_ptr().expose_provenance() as u64;
    let to = target.as_ptr().expose_provenance() as u64;
    let (low, high) = (0x5150_0021_usize, 0x5150_0022_usize);
    crate::memory::table::register(from, page as u64, low);
    crate::memory::table::register(to, page as u64, high);
    let mut list = HostList::fresh(host).unwrap();
    assert!(list.find(host, from, 1024).is_some());
    assert!(list.find(host, to, 256).is_some());
    let source = crate::memory::table::existing(from, 1024).unwrap();
    let destination = crate::memory::table::existing(to, 256).unwrap();
    assert!(crate::memory::table::existing(0x1000, 16).is_none());
    let read = factory::make(host, Kind::ReadBack, 1024).unwrap();
    let values = factory::make(host, Kind::Upload, 1024).unwrap();
    for (at, value) in [(0, 9_u8), (256, 3), (512, 4)] {
        let place = std::ptr::with_exposed_provenance_mut::<u8>(values.cpu + at);
        unsafe { place.write(value) };
    }
    placed::copy(&mut list, to, from, 64);
    reads(host, &list, &destination, (to, 64), (&read, 0));
    placed::copy(&mut list, to, from + 256, 64);
    reads(host, &list, &destination, (to, 64), (&read, 64));
    writes(host, &mut list, &source, from + 512, (&values, 0));
    placed::copy(&mut list, to + 64, from + 512, 64);
    reads(host, &list, &destination, (to + 64, 64), (&read, 128));
    placed::copy(&mut list, to + 128, from + 768, 64);
    writes(host, &mut list, &destination, to + 128, (&values, 256));
    placed::copy(&mut list, to + 192, to + 128, 64);
    reads(host, &list, &destination, (to + 192, 64), (&read, 192));
    writes(host, &mut list, &source, from + 512, (&values, 512));
    placed::copy(&mut list, 0x1000, from, 16);
    let kinds: Vec<u8> = list
        .steps()
        .iter()
        .filter_map(|step| match step {
            Step::Placed(_) => Some(b'p'),
            Step::Copy { .. } => Some(b'c'),
            _ => None,
        })
        .collect();
    assert_eq!(kinds, b"pppppc");
    assert!(list.close().is_ok());
    let run = Run {
        sides: vec![Side {
            host: list,
            uploads: Vec::new(),
        }],
        order: vec![0],
    };
    run.run(host);
    assert_eq!(mapped(&read, 0, 64), [0x5a; 64]);
    assert_eq!(mapped(&read, 64, 64), [0x6b; 64]);
    assert_eq!(mapped(&read, 128, 64), led(9, 0x7c));
    assert_eq!(mapped(&read, 192, 64), led(3, 0));
    assert_eq!(target[..64], [0x6b; 64]);
    assert_eq!(target[64..128], led(9, 0x7c)[..]);
    assert_eq!(target[128..192], led(3, 0)[..]);
    assert_eq!(target[192..256], led(3, 0)[..]);
    assert_eq!(target[256..320], [0x11; 64]);
    assert_eq!(sources[512..576], led(4, 0x7c)[..]);
    crate::memory::table::unregister(from, low);
    crate::memory::table::unregister(to, high);
    drop((sources, target));
}
