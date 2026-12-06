//! Allotments of streamed buffers: units taken first fit and given back
//! joined; on the card, an allotment made from memory of the tests' own
//! holds its bytes once sent, goes up again after a fill, and its units
//! serve a later making once its buffer object has ended and the card has
//! finished what was sent before.

use super::{SLOT, TESTED, UNIT, answer, ended, filled, give_units, holds, make, send, system};
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

/// Units are taken from the first run long enough, the rest of it left;
/// given back, they join the runs they touch on either side.
#[test]
fn units_are_taken_first_fit_and_joined_again() {
    let mut free = BTreeMap::from([(0, 4), (10, 20)]);
    assert_eq!(super::take_units(&mut free, 6), Some(10));
    assert_eq!(free, BTreeMap::from([(0, 4), (16, 14)]));
    assert_eq!(super::take_units(&mut free, 4), Some(0));
    assert_eq!(super::take_units(&mut free, 15), None);
    give_units(&mut free, 0, 4);
    give_units(&mut free, 10, 6);
    assert_eq!(free, BTreeMap::from([(0, 4), (10, 20)]));
    give_units(&mut free, 4, 6);
    assert_eq!(free, BTreeMap::from([(0, 30)]));
}

/// `bytes` bytes of the buffer of `copy` at its title address `at`, read
/// back from the card on `host`.
fn read_back(
    host: &crate::host::Host,
    copy: &crate::memory::copy::Copy,
    at: u64,
    bytes: u64,
) -> Vec<u8> {
    use crate::memory::factory::{Kind, make};
    let back = make(host, Kind::ReadBack, bytes).unwrap();
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list().CopyBufferRegion(
            &back.resource,
            0,
            &copy.shader_buffer().resource,
            at - copy.range().0,
            bytes,
        );
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    let length = usize::try_from(bytes).unwrap();
    unsafe { std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), length) }
        .to_vec()
}

/// On the card: an allotment made from 0x3010 bytes of the tests' own
/// memory lies in the reserved range, on 256 bytes, its address answered
/// by its buffer's copy and its bytes found in the memory it was made
/// from; sent ahead of a submission, the card holds those bytes and zeros
/// up to the next 256. A fill over its bytes sends them again, so the card
/// holds the new ones. Once its buffer object has ended and the card has
/// finished what was sent before, its units serve the next making, of
/// another object.
#[test]
fn allotments_hold_their_bytes_and_serve_again_once_ended() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let reserved = ravana_sys::vm::Placement {
        lowest: 0x60_0000_0000,
        highest: (1 << 40) - 1,
        alignment: usize::try_from(SLOT).unwrap(),
        top_down: false,
    };
    let range_bytes = usize::try_from(4 * SLOT).unwrap();
    let range = ravana_sys::vm::allocate(None, range_bytes, 0x2000, 0x01, reserved)
        .expect("the tests' range of allotment addresses could not be reserved");
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_D000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, 64 << 10, 0x3000, 0x04, placement)
        .expect("the tests' memory could not be had");
    let pattern: Vec<u8> = (0..0x3010_usize)
        .map(|at| u8::try_from(at % 251).unwrap())
        .collect();
    assert!(ravana_sys::safe::write(memory, &pattern));
    TESTED.store(true, Ordering::Relaxed);
    super::open(range, range_bytes);
    let first = make(host, 0xA110_0001, memory, 0x3010).expect("no allotment was made");
    assert!(holds(first) && first.is_multiple_of(UNIT));
    assert_eq!(system(first + 0x20), Some(memory + 0x20));
    let copy = answer(first, 16).expect("the allotment's address was not answered");
    assert!(copy.range().0 <= first && first + 0x3100 <= copy.range().0 + copy.range().1);
    send(host);
    let held = read_back(host, &copy, first, 0x3100);
    assert_eq!(held[..0x3010], pattern[..]);
    assert!(held[0x3010..].iter().all(|&byte| byte == 0));
    assert!(ravana_sys::safe::write(memory + 0x100, &[0xEE; 0x40]));
    filled(memory + 0x100, 0x40);
    send(host);
    let again = read_back(host, &copy, first + 0xF0, 0x60);
    assert_eq!(again[..0x10], pattern[0xF0..0x100]);
    assert_eq!(again[0x10..0x50], [0xEE; 0x40]);
    assert_eq!(again[0x50..], pattern[0x140..0x150]);
    ended(0xA110_0001);
    assert_eq!(system(first), None);
    let _ = read_back(host, &copy, first, 16);
    let second = make(host, 0xA110_0002, memory, 0x100).expect("no second allotment");
    assert_eq!(second, first);
    super::close();
    TESTED.store(false, Ordering::Relaxed);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    let _ = unsafe { ravana_sys::vm::free(range, 0, 0x8000) };
}
