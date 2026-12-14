//! Allotments of streamed buffers: units taken first fit and given back
//! joined; on the card, an allotment made from memory of the tests' own
//! holds its bytes once sent, goes up again after a fill, and its units
//! serve a later making once its buffer object has ended and the card has
//! finished what was sent before, while the processor's reads at it read
//! the arena; the device's calls name an allotment only inside the making
//! of its buffer, at its bytes' address; and a buffer object made over
//! another's bytes shares its allotment; and a fill sends only the part
//! it wrote, so what the card wrote elsewhere in the allotment stays; the
//! card past four fifths of its budget, a new buffer of allotments lies
//! in the PC's memory the card reads; the upload memory of a send whose
//! copies were all dropped is cut again; and an allotment let go rests
//! behind submissions given a value before and not yet signalled; and a
//! staged view over a buffer let go stands no more; and with large buffers
//! reserved, only the tiles allotments reach have memory, mapped ahead of
//! their bytes and mapped to no memory once no allotment reaches them; and
//! a sender pass's send between submissions and a submission's after it
//! send every copy once, in order, each tile mapped once; and an allotment
//! the range has no room for is refused once a buffer made for it found
//! none.

use super::{
    SLOT, TESTED, UNIT, UNITS, answer, ended, filled, fullest, give_units, holds, make, making,
    named, of_object, send, send_early, share, system, to_let_go, whole,
};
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

/// Writes 16 bytes of `byte` into the buffer of `copy` at its title
/// address `at` on the card, as a shader would, and waits for the card.
fn card_writes(host: &crate::host::Host, copy: &crate::memory::copy::Copy, at: u64, byte: u8) {
    use crate::memory::factory::{Kind, make};
    let upload = make(host, Kind::Upload, 16).unwrap();
    let into = std::ptr::with_exposed_provenance_mut::<u8>(upload.cpu);
    unsafe { into.write_bytes(byte, 16) };
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list().CopyBufferRegion(
            &copy.shader_buffer().resource,
            at - copy.range().0,
            &upload.resource,
            0,
            16,
        );
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
}

/// Waits, five seconds at most, until the card on `host` has finished
/// every submission put on its queue so far, by any thread, as units let
/// go serve again only then: other tests' submissions may still be on the
/// card when this test's own have run.
fn settled(host: &crate::host::Host) {
    let put = crate::host::signalled();
    let waiting = std::time::Instant::now();
    while host.finished() < put && waiting.elapsed() < std::time::Duration::from_secs(5) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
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
    let mut read = [0_u8; 0x40];
    crate::memory::copy::read_title(usize::try_from(first + 0x20).unwrap(), &mut read);
    assert_eq!(read[..], pattern[0x20..0x60]);
    assert_eq!(of_object(0xA110_0001), Some(first));
    assert!(share(0xA110_0003, first));
    ended(0xA110_0001);
    assert_eq!(system(first), Some(memory));
    ended(0xA110_0003);
    assert_eq!(system(first), None);
    let _ = read_back(host, &answer(first, 16).unwrap(), first, 16);
    settled(host);
    let first = make(host, 0xA110_0001, memory, 0x3010).expect("no allotment made again");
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
    card_writes(host, &copy, first + 0x2000, 0x3C);
    assert!(ravana_sys::safe::write(memory + 0x180, &[0xDD; 0x10]));
    filled(memory + 0x180, 0x10);
    send(host);
    assert_eq!(read_back(host, &copy, first + 0x2000, 16), [0x3C; 16]);
    assert_eq!(read_back(host, &copy, first + 0x180, 16), [0xDD; 16]);
    ended(0xA110_0001);
    assert_eq!(system(first), None);
    let _ = read_back(host, &copy, first, 16);
    settled(host);
    let second = make(host, 0xA110_0002, memory, 0x100).expect("no second allotment");
    assert_eq!(second, first);
    super::close();
    TESTED.store(false, Ordering::Relaxed);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    let _ = unsafe { ravana_sys::vm::free(range, 0, 0x8000) };
}

/// A device's call names an allotment only inside the making of its
/// buffer, and only at its bytes' address in the arena; a making inside
/// another gives the outer one back when it ends.
#[test]
fn device_calls_name_allotments_inside_their_making() {
    assert_eq!(named(0x5000), 0x5000);
    let inner = making(0x5000, 0x60_0000_0100, || {
        assert_eq!(named(0x5000), 0x60_0000_0100);
        assert_eq!(named(0x5100), 0x5100);
        making(0x7000, 0x60_0000_0200, || named(0x7000))
    });
    assert_eq!(inner, 0x60_0000_0200);
    assert_eq!(named(0x5000), 0x5000);
}

/// On the card, the card past four fifths of its budget: the buffer an
/// allotment's making needs is placed in the PC's memory the card reads,
/// counted there, and the card reads the allotment's bytes from it as
/// from one in its own memory.
#[test]
fn allotments_past_four_fifths_lie_in_the_pcs_memory() {
    use crate::resource::room::{keep, read};
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let reserved = ravana_sys::vm::Placement {
        lowest: 0x68_0000_0000,
        highest: (1 << 40) - 1,
        alignment: usize::try_from(SLOT).unwrap(),
        top_down: false,
    };
    let range_bytes = usize::try_from(2 * SLOT).unwrap();
    let range = ravana_sys::vm::allocate(None, range_bytes, 0x2000, 0x01, reserved)
        .expect("the tests' range of allotment addresses could not be reserved");
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_E800_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, 64 << 10, 0x3000, 0x04, placement)
        .expect("the tests' memory could not be had");
    let pattern: Vec<u8> = (0..0x1000_usize)
        .map(|at| u8::try_from(at % 241).unwrap())
        .collect();
    assert!(ravana_sys::safe::write(memory, &pattern));
    TESTED.store(true, Ordering::Relaxed);
    super::open(range, range_bytes);
    let gib = 1_u64 << 30;
    read((7 * gib, 0), (0, 0), false);
    keep(8 * gib, 0, 0, 0);
    let at = make(host, 0xA110_0011, memory, 0x1000).expect("no allotment was made");
    let in_pc = super::state()
        .as_ref()
        .is_some_and(|state| state.holders.values().all(|holder| holder.buffer.cpu != 0));
    read((0, 0), (0, 0), false);
    assert!(in_pc, "the allotment's buffer lies in the card's memory");
    send(host);
    let copy = answer(at, 16).expect("the allotment's address was not answered");
    assert_eq!(read_back(host, &copy, at, 0x1000), pattern);
    super::close();
    TESTED.store(false, Ordering::Relaxed);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    let _ = unsafe { ravana_sys::vm::free(range, 0, 0x8000) };
}

/// On the card: the copy queued at an allotment's making is dropped at the
/// next send once its buffer object has ended, so that send sends nothing,
/// and the upload memory the copy was cut from is noted taken by no send,
/// to be cut again once nothing waits in it, rather than kept for a send
/// that never comes. Nothing the test lets go was sent to the card.
#[test]
fn upload_memory_of_sends_that_sent_nothing_is_cut_again() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let reserved = ravana_sys::vm::Placement {
        lowest: 0x70_0000_0000,
        highest: (1 << 40) - 1,
        alignment: usize::try_from(SLOT).unwrap(),
        top_down: false,
    };
    let range_bytes = usize::try_from(2 * SLOT).unwrap();
    let range = ravana_sys::vm::allocate(None, range_bytes, 0x2000, 0x01, reserved)
        .expect("the tests' range of allotment addresses could not be reserved");
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_F000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, 64 << 10, 0x3000, 0x04, placement)
        .expect("the tests' memory could not be had");
    assert!(ravana_sys::safe::write(memory, &[0x77; 0x800]));
    TESTED.store(true, Ordering::Relaxed);
    super::open(range, range_bytes);
    let at = make(host, 0xA110_0021, memory, 0x800);
    ended(0xA110_0021);
    let gone = at.is_some_and(|at| system(at).is_none());
    send(host);
    let sent_in = super::state()
        .as_ref()
        .map_or_else(Vec::new, |state| state.arenas.sent_in());
    super::close();
    TESTED.store(false, Ordering::Relaxed);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    let _ = unsafe { ravana_sys::vm::free(range, 0, 0x8000) };
    assert!(gone, "no allotment was made, or it outlived its object");
    assert_eq!(sent_in, [0]);
}

/// On the card: an allotment let go while a submission given a value
/// before has not yet been signalled, as one published to be sent apart
/// is, rests until the card has finished that value, counted as behind: a
/// making meanwhile takes other units, and one made once a submission has
/// taken that value and the card has run it takes the same units again.
/// Nothing the test lets go was sent to the card.
#[test]
fn let_go_allotments_rest_behind_published_submissions() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let reserved = ravana_sys::vm::Placement {
        lowest: 0x78_0000_0000,
        highest: (1 << 40) - 1,
        alignment: usize::try_from(SLOT).unwrap(),
        top_down: false,
    };
    let range_bytes = usize::try_from(2 * SLOT).unwrap();
    let range = ravana_sys::vm::allocate(None, range_bytes, 0x2000, 0x01, reserved)
        .expect("the tests' range of allotment addresses could not be reserved");
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_F800_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, 64 << 10, 0x3000, 0x04, placement)
        .expect("the tests' memory could not be had");
    assert!(ravana_sys::safe::write(memory, &[0x66; 0x800]));
    TESTED.store(true, Ordering::Relaxed);
    super::open(range, range_bytes);
    let behind = || super::COUNTS[super::Counted::Behind as usize].load(Ordering::Relaxed);
    let first = make(host, 0xA110_0031, memory, 0x800);
    settled(host);
    let (before, ahead) = (behind(), host.number_ahead());
    ended(0xA110_0031);
    let resting = super::state()
        .as_ref()
        .and_then(|state| state.resting.back().map(|&(value, _)| value));
    let counted = behind().saturating_sub(before);
    let meanwhile = make(host, 0xA110_0032, memory, 0x800);
    let ran = crate::list::host::HostList::fresh(host).is_ok_and(|mut list| {
        let ran = list.close().is_ok() && host.run_now(&[list.command_list()]).is_ok();
        list.recycle();
        ran
    });
    let after = make(host, 0xA110_0033, memory, 0x800);
    super::close();
    TESTED.store(false, Ordering::Relaxed);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    let _ = unsafe { ravana_sys::vm::free(range, 0, 0x8000) };
    assert!(first.is_some() && meanwhile.is_some() && ran);
    assert_eq!(resting, Some(ahead));
    assert_eq!(counted, 1);
    assert_ne!(meanwhile, first);
    assert_eq!(after, first);
}

/// A large buffer is empty when one run holds all its units; an allotment
/// takes room in the card's buffers before the PC's, then in the one with
/// the fewest units free whose longest run holds it; of the empty buffers,
/// every one in the PC's memory goes and all but the lowest in the card's.
#[test]
fn emptied_buffers_go_and_the_fullest_is_cut_first() {
    assert!(whole(&BTreeMap::from([(0, UNITS)])));
    assert!(!whole(&BTreeMap::from([(1, UNITS - 1)])));
    assert!(!whole(&BTreeMap::from([(0, 10), (20, UNITS - 20)])));
    let holders = [
        (0, false, 100, 100),
        (1, true, 5_000, 4_000),
        (2, true, 300, 300),
        (3, true, 200, 50),
    ];
    assert_eq!(fullest(&holders, 64), Some(2));
    assert_eq!(fullest(&holders, 40), Some(3));
    assert_eq!(fullest(&holders, 1_000), Some(1));
    assert_eq!(fullest(&holders[..1], 64), Some(0));
    assert_eq!(fullest(&holders, 5_000), None);
    assert_eq!(
        to_let_go(&[(4, true), (2, false), (7, true), (3, true)]),
        vec![4, 2, 7]
    );
    assert_eq!(to_let_go(&[(5, false)]), vec![5]);
    assert_eq!(to_let_go(&[(6, true)]), Vec::<u32>::new());
}

/// On the card past four fifths of its budget: an allotment's buffer lies
/// in the PC's memory, and once its buffer object has ended and the card
/// has finished what was given a value before, the empty buffer is let go,
/// on the releasing thread once the allotments' lock is let go, the
/// ledger's count of the allotments' buffers in the PC's memory falling by
/// its 64 MiB as its last reference goes, within five seconds.
#[test]
fn an_emptied_buffer_in_the_pcs_memory_is_let_go() {
    use crate::resource::room::{keep, read};
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let reserved = ravana_sys::vm::Placement {
        lowest: 0x68_0000_0000,
        highest: (1 << 40) - 1,
        alignment: usize::try_from(SLOT).unwrap(),
        top_down: false,
    };
    let range_bytes = usize::try_from(2 * SLOT).unwrap();
    let range = ravana_sys::vm::allocate(None, range_bytes, 0x2000, 0x01, reserved)
        .expect("the tests' range of allotment addresses could not be reserved");
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_E800_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, 64 << 10, 0x3000, 0x04, placement)
        .expect("the tests' memory could not be had");
    TESTED.store(true, Ordering::Relaxed);
    super::open(range, range_bytes);
    let gib = 1_u64 << 30;
    read((7 * gib, 0), (0, 0), false);
    keep(8 * gib, 0, 0, 0);
    let object = 0xA110_0021;
    let made = make(host, object, memory, 0x1000);
    read((0, 0), (0, 0), false);
    let holders = || {
        super::state()
            .as_ref()
            .map_or(0, |state| state.holders.len())
    };
    let in_pc = super::state()
        .as_ref()
        .is_some_and(|state| state.holders.values().all(|holder| holder.buffer.cpu != 0));
    let held = holders();
    let before = crate::tests::host::pc_held_by("allotted");
    ended(object);
    settled(host);
    if let Some(state) = super::state().as_mut() {
        state.settle();
        drop(std::mem::take(&mut state.gone));
    }
    let waiting = std::time::Instant::now();
    let mut after = crate::tests::host::pc_held_by("allotted");
    while after + (48 << 20) > before && waiting.elapsed() < std::time::Duration::from_secs(5) {
        std::thread::sleep(std::time::Duration::from_millis(1));
        after = crate::tests::host::pc_held_by("allotted");
    }
    let left = holders();
    super::close();
    TESTED.store(false, Ordering::Relaxed);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    let _ = unsafe { ravana_sys::vm::free(range, 0, 0x8000) };
    assert!(made.is_some(), "no allotment was made");
    assert!(
        in_pc && held == 1,
        "the allotment's buffer lies in the card's memory"
    );
    assert_eq!(left, 0);
    assert!(
        after + (48 << 20) <= before,
        "allotments' buffers held {before} before, {after} after"
    );
}

/// A staged view over an allotment's buffer, made while that buffer's copy
/// answered its address, stands no more once the buffer is let go and its
/// slots answer no more: the let go moves the memory table's answers over
/// the buffer's slots, as the making of a buffer moves them over its own.
#[test]
fn staged_views_over_a_let_go_buffer_stand_no_more() {
    use crate::descriptor::pc::Held;
    use crate::descriptor::staged::{BY_REGION_TESTED, stands};
    use crate::memory::table::answers;
    use crate::resource::room::{keep, read};
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let reserved = ravana_sys::vm::Placement {
        lowest: 0x6A_0000_0000,
        highest: (1 << 40) - 1,
        alignment: usize::try_from(SLOT).unwrap(),
        top_down: false,
    };
    let range_bytes = usize::try_from(2 * SLOT).unwrap();
    let range = ravana_sys::vm::allocate(None, range_bytes, 0x2000, 0x01, reserved)
        .expect("the tests' range of allotment addresses could not be reserved");
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_EC00_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, 64 << 10, 0x3000, 0x04, placement)
        .expect("the tests' memory could not be had");
    TESTED.store(true, Ordering::Relaxed);
    BY_REGION_TESTED.set(true);
    super::open(range, range_bytes);
    let gib = 1_u64 << 30;
    read((7 * gib, 0), (0, 0), false);
    keep(8 * gib, 0, 0, 0);
    let object = 0xA110_0031;
    let made = make(host, object, memory, 0x1000);
    read((0, 0), (0, 0), false);
    let shown = made.and_then(|at| answer(at, 0x1000).map(|copy| (at, Held::Memory(copy))));
    let standing = |made_at: u64| {
        shown
            .as_ref()
            .is_some_and(|(at, held)| stands(Some(held), Some(made_at), answers(), (*at, 0x1000)))
    };
    let made_at = (0..64)
        .map(|_| answers())
        .find(|&made_at| standing(made_at));
    ended(object);
    settled(host);
    if let Some(state) = super::state().as_mut() {
        state.settle();
    }
    let after = made_at.is_some_and(standing);
    let gone = made.is_some_and(|at| answer(at, 0x1000).is_none());
    super::close();
    BY_REGION_TESTED.set(false);
    TESTED.store(false, Ordering::Relaxed);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    let _ = unsafe { ravana_sys::vm::free(range, 0, 0x8000) };
    assert!(shown.is_some(), "no allotment was made");
    assert!(
        made_at.is_some(),
        "a staged view over a live allotment stood no more"
    );
    assert!(gone, "the let go buffer still answers its slots");
    assert!(!after, "a staged view over a let go buffer still stands");
}

/// The tiles of the reserved buffers of allotments: those an allotment
/// reaches, those with memory and those mapped, summed.
fn tile_figures() -> (u64, u64, u64) {
    super::state().as_ref().map_or((0, 0, 0), |state| {
        state
            .holders
            .values()
            .filter_map(|holder| holder.tiles.as_ref().map(super::tiles::Tiles::figures))
            .fold((0, 0, 0), |sum, one| {
                (sum.0 + one.0, sum.1 + one.1, sum.2 + one.2)
            })
    })
}

/// A range of two slots of allotment addresses for a test, from `lowest`
/// up, and `bytes` of the test's own memory, from `from` up: their
/// addresses.
fn test_memory(lowest: usize, from: usize, bytes: usize) -> (usize, usize) {
    let reserved = ravana_sys::vm::Placement {
        lowest,
        highest: (1 << 40) - 1,
        alignment: usize::try_from(SLOT).unwrap(),
        top_down: false,
    };
    let range = ravana_sys::vm::allocate(
        None,
        usize::try_from(2 * SLOT).unwrap(),
        0x2000,
        0x01,
        reserved,
    )
    .expect("the tests' range of allotment addresses could not be reserved");
    let placement = ravana_sys::vm::Placement {
        lowest: from,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, bytes, 0x3000, 0x04, placement)
        .expect("the tests' memory could not be had");
    (range, memory)
}

/// Waits, five seconds at most, until the copy queue has run every send
/// so far.
fn copies_run() {
    let waiting = std::time::Instant::now();
    while crate::memory::copy_queue::finished() < crate::memory::copy_queue::sent()
        && waiting.elapsed() < std::time::Duration::from_secs(5)
    {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// On the card with large buffers reserved: an allotment's buffer is
/// reserved and the tile its units reach takes memory as it is made,
/// mapped on the copy queue ahead of its bytes, which the card then holds;
/// a second allotment reaching on into the next tile maps that one too.
/// Once both have ended and the card has finished what read them, their
/// tiles are mapped to no memory at the next send past the idle time, the
/// card reading zeros there, and the heap's tiles are free again once the
/// copy queue has run that send.
#[test]
fn reserved_buffers_map_tiles_only_where_allotments_lie() {
    use super::tiles::{HEAP_TILES, IDLE_TESTED, TESTED as TILES_TESTED, on};
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    TILES_TESTED.store(true, Ordering::Relaxed);
    if !on(host) {
        TILES_TESTED.store(false, Ordering::Relaxed);
        return;
    }
    let (range, memory) = test_memory(0x7C_0000_0000, 0x1F_F400_0000, 128 << 10);
    let pattern: Vec<u8> = (0..0x1_4000_usize)
        .map(|at| u8::try_from(at % 251).unwrap())
        .collect();
    assert!(ravana_sys::safe::write(memory, &pattern));
    TESTED.store(true, Ordering::Relaxed);
    super::open(range, usize::try_from(2 * SLOT).unwrap());
    let first = make(host, 0xA110_0041, memory, 0x3010);
    let second = make(host, 0xA110_0042, memory + 0x4000, 0x1_0000);
    let reserved_only = super::state().as_ref().is_some_and(|state| {
        !state.holders.is_empty() && state.holders.values().all(|holder| holder.tiles.is_some())
    });
    let made = tile_figures();
    send(host);
    let sent = tile_figures();
    let copy = first.and_then(|at| answer(at, 16));
    let read = |at: Option<u64>, bytes: u64| {
        copy.as_ref()
            .zip(at)
            .map(|(copy, at)| read_back(host, copy, at, bytes))
    };
    let held = (read(first, 0x3010), read(second, 0x1_0000));
    ended(0xA110_0041);
    ended(0xA110_0042);
    let _ = read(first, 16);
    settled(host);
    IDLE_TESTED.store(0, Ordering::Relaxed);
    if let Some(state) = super::state().as_mut() {
        state.settle();
    }
    send(host);
    let unmapped = tile_figures();
    let zeros = (read(second, 64), read(second.map(|at| at + 0xD000), 64));
    copies_run();
    let pool = super::state().as_mut().map(|state| {
        state.settle();
        (state.pool.heaps(), state.pool.free())
    });
    super::close();
    IDLE_TESTED.store(u64::MAX, Ordering::Relaxed);
    TILES_TESTED.store(false, Ordering::Relaxed);
    TESTED.store(false, Ordering::Relaxed);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    let _ = unsafe { ravana_sys::vm::free(range, 0, 0x8000) };
    assert!(reserved_only, "the allotments' buffer was not reserved");
    assert_eq!(
        made,
        (2, 2, 0),
        "tiles reached, with memory, mapped before the send"
    );
    assert_eq!(
        sent,
        (2, 2, 2),
        "tiles reached, with memory, mapped after the send"
    );
    assert_eq!(held.0.as_deref(), Some(&pattern[..0x3010]));
    assert_eq!(held.1.as_deref(), Some(&pattern[0x4000..0x1_4000]));
    assert_eq!(unmapped, (0, 0, 0), "tiles left mapped once idle");
    let zero =
        |bytes: Option<Vec<u8>>| bytes.is_some_and(|bytes| bytes.iter().all(|&byte| byte == 0));
    assert!(
        zero(zeros.0) && zero(zeros.1),
        "a tile let go still reads its bytes"
    );
    assert_eq!(pool, Some((1, HEAP_TILES)));
}

/// On the card with large buffers reserved and no heap of tiles yet: the
/// making of an allotment reaching more tiles than a heap holds returns,
/// on a thread of its own and within half a minute, with every tile it
/// reaches given memory from the heaps made for it, as many as its tiles
/// fill, and none let go; its bytes then go up with them mapped.
#[test]
fn an_allotment_wider_than_a_heap_is_made() {
    use super::tiles::{HEAP_TILES, TESTED as TILES_TESTED, TILE, on};
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    TILES_TESTED.store(true, Ordering::Relaxed);
    if !on(host) {
        TILES_TESTED.store(false, Ordering::Relaxed);
        return;
    }
    let tiles = u64::from(HEAP_TILES) + 9;
    let used = usize::try_from(tiles * TILE).unwrap();
    let (range, memory) = test_memory(0x7D_0000_0000, 0x1F_E000_0000, used);
    let pattern: Vec<u8> = (0..used)
        .map(|at| u8::try_from(at % 253).unwrap())
        .collect();
    assert!(ravana_sys::safe::write(memory, &pattern));
    TESTED.store(true, Ordering::Relaxed);
    super::open(range, usize::try_from(2 * SLOT).unwrap());
    let (told, heard) = std::sync::mpsc::channel();
    let making = std::thread::spawn(move || {
        let _ = told.send(make(host, 0xA110_0061, memory, used));
    });
    let made = heard
        .recv_timeout(std::time::Duration::from_secs(30))
        .ok()
        .flatten();
    let figures = tile_figures();
    let heaps = super::state().as_ref().map(|state| state.pool.heaps());
    send(host);
    let ends = made
        .and_then(|at| answer(at, 16).map(|copy| (at, copy)))
        .map(|(at, copy)| {
            let last = u64::try_from(used).unwrap() - 64;
            (
                read_back(host, &copy, at, 64),
                read_back(host, &copy, at + last, 64),
            )
        });
    if made.is_some() {
        let _ = making.join();
        ended(0xA110_0061);
    }
    super::close();
    TILES_TESTED.store(false, Ordering::Relaxed);
    TESTED.store(false, Ordering::Relaxed);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    let _ = unsafe { ravana_sys::vm::free(range, 0, 0x8000) };
    assert!(
        made.is_some(),
        "the making of a wide allotment never returned"
    );
    assert_eq!(
        figures,
        (tiles, tiles, 0),
        "tiles reached, with memory, mapped before the send"
    );
    assert_eq!(heaps, Some(tiles.div_ceil(u64::from(HEAP_TILES))));
    let last = used - 64;
    assert_eq!(
        ends,
        Some((pattern[..64].to_vec(), pattern[last..].to_vec())),
        "the wide allotment's first and last bytes on the card"
    );
}

/// An allotment wanting more slots than the range holds is refused once
/// the buffer made for it finds no run of free slots there, where the
/// making made and dropped buffers for ever.
#[test]
fn an_allotment_the_range_has_no_room_for_is_refused() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    let used = usize::try_from(2 * SLOT).unwrap();
    let (range, memory) = test_memory(0x7D_0000_0000, 0x1F_E000_0000, used);
    TESTED.store(true, Ordering::Relaxed);
    super::open(range, usize::try_from(2 * SLOT).unwrap());
    let (told, heard) = std::sync::mpsc::channel();
    let making = std::thread::spawn(move || {
        let _ = told.send(make(host, 0xA110_0071, memory, used));
    });
    let made = heard.recv_timeout(std::time::Duration::from_secs(30));
    super::close();
    TESTED.store(false, Ordering::Relaxed);
    if made.is_ok() {
        let _ = making.join();
    }
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    let _ = unsafe { ravana_sys::vm::free(range, 0, 0x8000) };
    assert_eq!(
        made,
        Ok(None),
        "the making of an allotment wider than the range"
    );
}

/// Marks the copy queued numbered `number`, or the last queued where none
/// is given, as taken or as still being taken, `taken`, as the thread
/// taking its bytes would leave it, a send waiting for it told: its
/// number, none where no such copy is queued.
fn mark_queued(number: Option<u64>, taken: bool) -> Option<u64> {
    let mut held = super::state();
    let state = held.as_mut()?;
    let queued = match number {
        Some(number) => state
            .queued
            .iter_mut()
            .find(|queued| queued.number == number),
        None => state.queued.last_mut(),
    }?;
    queued.taken = taken;
    let number = queued.number;
    drop(held);
    super::TAKEN.notify_all();
    Some(number)
}

/// A sender pass's send between submissions on `host`, made on a thread of
/// its own: whether it sent anything, an error where it did not end within
/// twenty seconds, as one waiting for a lock or for bytes would not.
fn early_on_its_own(
    host: &'static crate::host::Host,
) -> Result<bool, std::sync::mpsc::RecvTimeoutError> {
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tell.send(send_early(host));
    });
    told.recv_timeout(std::time::Duration::from_secs(20))
}

/// On the card, large buffers reserved where the device can: a sender
/// pass's send between submissions sends nothing while another thread
/// holds the allotments' lock, never waiting for it, and else at once the
/// copies whose bytes are in, in the order cut up to the first a thread is
/// still taking, with the tile mappings due; a second finds nothing ready
/// past that copy and leaves the mapping due since to the submission's
/// send, which sends the rest. Every copy goes once, in the order cut, the
/// pass's under a lower value of the copy queue's fence than the
/// submission's, each tile an allotment reaches is mapped once, the host's
/// queue is told to wait for a value covering both, and the card holds
/// every allotment's bytes.
#[test]
fn a_senders_send_and_a_submissions_send_every_copy_once_in_order() {
    use super::tiles::TESTED as TILES_TESTED;
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let Some(host) = crate::host::host() else {
        return;
    };
    TILES_TESTED.store(true, Ordering::Relaxed);
    let (range, memory) = test_memory(0x7E_0000_0000, 0x1F_F600_0000, 256 << 10);
    let pattern: Vec<u8> = (0..0x3_0000_usize)
        .map(|at| u8::try_from(at % 253).unwrap())
        .collect();
    assert!(ravana_sys::safe::write(memory, &pattern));
    TESTED.store(true, Ordering::Relaxed);
    super::open(range, usize::try_from(2 * SLOT).unwrap());
    super::SENT_TESTED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    let parts = [
        (0, 0x3010),
        (0x4000, 0x1_0000),
        (0x1_8000, 0x2000),
        (0x2_0000, 0x1_0000),
    ];
    let make_part = |index: usize| {
        let (from, bytes) = parts[index];
        make(host, 0xA110_0051 + index, memory + from, bytes)
    };
    let mut made: Vec<Option<u64>> = (0..3).map(make_part).collect();
    let reserved = super::state().as_ref().is_some_and(|state| {
        !state.holders.is_empty() && state.holders.values().all(|holder| holder.tiles.is_some())
    });
    let waiting = mark_queued(None, false);
    let held = super::state();
    let while_held = early_on_its_own(host);
    drop(held);
    let first = early_on_its_own(host);
    made.push(make_part(3));
    let second = early_on_its_own(host);
    mark_queued(waiting, true);
    send(host);
    let sends = std::mem::take(
        &mut *super::SENT_TESTED
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    let figures = tile_figures();
    let held_bytes: Vec<Option<Vec<u8>>> = made
        .iter()
        .zip(parts)
        .map(|(&at, (_, bytes))| {
            let at = at?;
            let copy = answer(at, 16)?;
            Some(read_back(host, &copy, at, u64::try_from(bytes).unwrap()))
        })
        .collect();
    let told = crate::memory::copy_queue::waited();
    super::close();
    TILES_TESTED.store(false, Ordering::Relaxed);
    TESTED.store(false, Ordering::Relaxed);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
    let _ = unsafe { ravana_sys::vm::free(range, 0, 0x8000) };
    assert_eq!(
        while_held,
        Ok(false),
        "a pass waited for the allotments' lock, or sent while another thread held it"
    );
    assert_eq!(
        first,
        Ok(true),
        "a pass sent nothing, or waited for bytes still being taken"
    );
    assert_eq!(
        second,
        Ok(false),
        "a pass sent past a copy still being taken"
    );
    let number = waiting.expect("no copy was queued");
    assert_sent_in_order(&sends, number, reserved, told);
    assert_eq!(figures, if reserved { (3, 3, 3) } else { (0, 0, 0) });
    for ((held, (from, bytes)), index) in held_bytes.iter().zip(parts).zip(0..) {
        assert_eq!(
            held.as_deref(),
            Some(&pattern[from..from + bytes]),
            "allotment {index}"
        );
    }
}

/// Asserts that `sends`, a sender pass's send and a submission's, sent the
/// copies numbered `number - 2` and `number - 1`, then `number` and
/// `number + 1`, with two tile mappings then one where the buffer is
/// `reserved`, the pass's value below the submission's, and that the host's
/// queue was `told` a value covering both.
fn assert_sent_in_order(sends: &[(u64, Vec<u64>, usize)], number: u64, reserved: bool, told: u64) {
    let (mappings_first, mappings_then) = if reserved { (2, 1) } else { (0, 0) };
    assert_eq!(sends.len(), 2, "sends: {sends:?}");
    assert_eq!(sends[0].1, [number - 2, number - 1]);
    assert_eq!(sends[1].1, [number, number + 1]);
    assert_eq!((sends[0].2, sends[1].2), (mappings_first, mappings_then));
    assert!(
        0 < sends[0].0 && sends[0].0 < sends[1].0,
        "values {} then {}",
        sends[0].0,
        sends[1].0
    );
    assert!(
        told >= sends[1].0,
        "the host's queue was told {told}, the submission's send gave {}",
        sends[1].0
    );
}
