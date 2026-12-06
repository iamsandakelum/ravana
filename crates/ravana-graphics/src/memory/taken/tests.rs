//! Buffers taken as the card's, with reservations and memory of the tests'
//! own, far from any other test's: the rule, the takes made as buffers are
//! made, given back and released, and their copies sent up from initial
//! data and at each close.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use super::{
    COUNTS, Counted, OUT, Out, READ, Reader, TESTED, copy_for, decide, locked, meets, note_read,
    on_whole_pages, released, unlocking,
};
use crate::memory::finals::{Buffer, Lock};
use crate::memory::uploaded::{Creating, create_ended, created, creating, registering};

/// The write-combined heap's flags and protection.
const COMBINED: (u64, u32) = (0x283, 0x2404);

/// A making bound `bind` of memory flags `flags`, allocating its memory,
/// with initial data when `initial`, a ring member as `ring` says, the
/// ring one the card writes when `card_ring`.
const fn asked(bind: u16, flags: u16, initial: bool, (ring, card_ring): (bool, bool)) -> Creating {
    Creating {
        bind,
        flags,
        allocates: true,
        initial_data: initial,
        ring,
        object_ring: false,
        taken_ring: ring && card_ring,
    }
}

/// A buffer of `length` bytes at `memory` whose making allocated it.
const fn buffer(memory: usize, length: usize) -> Buffer {
    Buffer {
        flags: 4,
        memory,
        length,
    }
}

/// A lock of `mode` over the whole of `on`.
const fn lock(on: Buffer, mode: u8) -> Lock {
    Lock {
        pointer: on.memory,
        size: on.length,
        mode,
        buffer: Some(on),
    }
}

/// Makes `made` as `asking` says, the device making a resource over its
/// memory inside the making: whether a take or an object holds it.
fn make(asking: Creating, made: Buffer) -> bool {
    creating(asking);
    registering(
        u64::try_from(made.memory).unwrap(),
        u64::try_from(made.length).unwrap(),
    );
    let held = created(made);
    create_ended();
    held
}

/// The count at `at` of [`COUNTS`] now.
fn counted(at: usize) -> u64 {
    COUNTS[at].load(Ordering::Relaxed)
}

/// The rule: a buffer bound for a write of the card's, exactly a copy's
/// destination or unordered access, of processor kind 0 or 1, no texture,
/// not marked as read back, all in the write-combined heap and no ring's
/// member unless a maker of card-written rings makes it, is taken; a
/// member of the ring of buffer objects is judged without its
/// copy-destination bit, and memory handed to its making is never taken.
#[test]
fn the_rule_takes_buffers_the_card_writes() {
    let heap = Some(COMBINED);
    let plain = (false, false);
    assert_eq!(decide(asked(0x80, 0, false, plain), heap), Ok(()));
    assert_eq!(decide(asked(0x88, 1, false, plain), heap), Ok(()));
    assert_eq!(decide(asked(0x104, 0, false, plain), heap), Ok(()));
    assert_eq!(decide(asked(0x108, 0, false, plain), heap), Ok(()));
    assert_eq!(
        decide(asked(8, 0, false, plain), heap),
        Err(Out::NotCardWritten)
    );
    let mut object_ring = asked(0x108, 0, false, (true, false));
    object_ring.object_ring = true;
    assert_eq!(decide(object_ring, heap), Err(Out::NotCardWritten));
    assert_eq!(
        decide(asked(0x80, 2, false, plain), heap),
        Err(Out::ProcessorKind)
    );
    assert_eq!(
        decide(asked(0x80, 0x980, false, plain), heap),
        Err(Out::Texture)
    );
    assert_eq!(
        decide(asked(0x80, 0x10, false, plain), heap),
        Err(Out::ReadBack)
    );
    assert_eq!(
        decide(asked(0x80, 0, false, plain), None),
        Err(Out::Elsewhere)
    );
    assert_eq!(
        decide(asked(0x80, 0, false, plain), Some((0x183, 0x2_2004))),
        Err(Out::Elsewhere)
    );
    assert_eq!(
        decide(asked(0x88, 0, false, (true, false)), heap),
        Err(Out::Ring)
    );
    assert_eq!(decide(asked(0x88, 0, false, (true, true)), heap), Ok(()));
    let mut handed = asked(0x80, 0, false, plain);
    handed.allocates = false;
    assert_eq!(decide(handed, heap), Err(Out::Borrowed));
}

/// Only buffers on whole 64 KiB pages are taken: one off a page or ending
/// inside one is not.
#[test]
fn takes_lie_on_whole_pages() {
    let page = 64 << 10;
    assert!(on_whole_pages(0, page));
    assert!(on_whole_pages(3 * page, 2 * page));
    assert!(!on_whole_pages(page + 0x1000, page));
    assert!(!on_whole_pages(page, page + 0x100));
    assert!(!on_whole_pages(page, 0x2000));
}

/// A buffer the card writes is taken as the device makes its resource
/// inside the making, and nothing else is made of it; one on part of a
/// page is not taken, counted with its bytes, and a ring member no maker
/// of card-written rings makes is not taken. A write lock's close
/// before its copy marks its bytes to go up, a read lock is counted, a
/// making over a take whose release was not heard gives the old one back,
/// counted as stale, a making that took a buffer and failed gives it back,
/// counted as failed, and its release gives the range back. A read of
/// title memory a take holds is counted by its reader.
#[test]
fn takes_are_made_as_buffers_are_made() {
    TESTED.set(true);
    let base = 0x7E_0000_0000_usize;
    ravana_watch::notices::reserved(base, 16 << 20, COMBINED);
    let page = 0x1_0000;
    let first = buffer(base, page);
    assert!(make(asked(0x80, 0, true, (false, false)), first));
    let at = u64::try_from(base).unwrap();
    assert!(meets(at + 0xFFFF, 1) && !meets(at + 0x1_0000, 16));
    let (parts, part_bytes) = (
        counted(OUT + Out::Pages as usize),
        counted(Counted::PagesBytes as usize),
    );
    assert!(!make(
        asked(0x80, 0, true, (false, false)),
        buffer(base + 8 * page, 0x2000)
    ));
    assert!(!meets(at + 0x8_0000, 16));
    assert!(counted(OUT + Out::Pages as usize) > parts);
    assert!(counted(Counted::PagesBytes as usize) >= part_bytes + 0x2000);
    let ring_out = counted(OUT + Out::Ring as usize);
    let member = buffer(base + page, page);
    let _ = make(asked(0x88, 0, false, (true, false)), member);
    assert!(!meets(at + 0x1_0000, 16));
    assert!(counted(OUT + Out::Ring as usize) > ring_out);
    let card_member = buffer(base + 2 * page, page);
    assert!(make(asked(0x88, 0, false, (true, true)), card_member));
    assert!(meets(at + 0x2_0000, 16));
    let before_use = counted(Counted::ClosesBeforeUse as usize);
    assert!(locked(&lock(first, 2)));
    assert!(unlocking(&lock(first, 2)));
    assert!(counted(Counted::ClosesBeforeUse as usize) > before_use);
    let read_locks = counted(Counted::ReadLocks as usize);
    assert!(locked(&lock(first, 1)));
    assert!(counted(Counted::ReadLocks as usize) > read_locks);
    let fills = counted(READ + Reader::Fill as usize);
    note_read(Reader::Fill, at + 8, 8);
    note_read(Reader::Fill, at + 0x1_0000, 8);
    assert_eq!(counted(READ + Reader::Fill as usize), fills + 1);
    let stale = counted(Counted::Stale as usize);
    assert!(make(asked(0x80, 0, false, (false, false)), first));
    assert!(counted(Counted::Stale as usize) > stale);
    let failed = counted(Counted::Failed as usize);
    creating(asked(0x80, 0, false, (false, false)));
    registering(at + 0x3_0000, 0x1_0000);
    assert!(meets(at + 0x3_0000, 16));
    create_ended();
    assert!(!meets(at + 0x3_0000, 16));
    assert!(counted(Counted::Failed as usize) > failed);
    released(base);
    released(base + 2 * page);
    assert!(!meets(at, 0x3_0000));
}

/// On the card: a take's copy is made at its first use, its initial data
/// queued before the copy is handed out and sent up ahead of the next
/// lists, and the table gives it for its whole page, as the directory of
/// pages read by address asks; a list asks nothing of it to bring up and
/// declares nothing of what its shaders write, which stays on the card;
/// the close of a write lock seen open sends the whole buffer up again,
/// and one not seen open sends nothing.
#[test]
fn taken_buffers_go_up_from_initial_data_and_at_each_close() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    TESTED.set(true);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 64 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1E_C000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement) else {
        return;
    };
    ravana_watch::notices::reserved(memory, size, COMBINED);
    assert!(ravana_sys::safe::write(memory, &vec![0x51; size]));
    let made = buffer(memory, size);
    assert!(make(asked(0x80, 0, true, (false, false)), made));
    let at = u64::try_from(memory).unwrap();
    let copy = copy_for(host, at + 16, 64).unwrap();
    assert!(copy.is_fed() && copy.object().is_none());
    let found = crate::memory::table::find(host, at, 0x2000).unwrap();
    assert!(std::sync::Arc::ptr_eq(&copy, &found));
    let page = crate::memory::table::find(host, at, crate::memory::address::PAGE).unwrap();
    assert!(std::sync::Arc::ptr_eq(&copy, &page));
    crate::memory::uploaded::send(host);
    let read = read_back(host, &copy.shader_buffer().resource, 0x2000);
    assert!(read.iter().all(|&byte| byte == 0x51));
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    list.refresh(&copy, at, 16);
    list.declare_written(&copy, at, 0x100);
    assert!(list.steps().is_empty() && list.declared().is_empty());
    list.recycle();
    assert!(ravana_sys::safe::write(memory + 0x100, &[0x62; 0x100]));
    assert!(unlocking(&lock(made, 2)));
    crate::memory::uploaded::send(host);
    let read = read_back(host, &copy.shader_buffer().resource, 0x2000);
    assert!(read.iter().all(|&byte| byte == 0x51));
    assert!(locked(&lock(made, 2)));
    assert!(unlocking(&lock(made, 2)));
    crate::memory::uploaded::send(host);
    let read = read_back(host, &copy.shader_buffer().resource, 0x2000);
    assert!(read[..0x100].iter().all(|&byte| byte == 0x51));
    assert!(read[0x100..0x200].iter().all(|&byte| byte == 0x62));
    assert!(read[0x200..].iter().all(|&byte| byte == 0x51));
    released(memory);
    assert!(copy_for(host, at + 16, 64).is_none());
}

/// The `bytes` bytes at the start of `resource` on the card, read back by
/// a list run at once.
fn read_back(
    host: &crate::host::Host,
    resource: &windows::Win32::Graphics::Direct3D12::ID3D12Resource,
    bytes: u64,
) -> Vec<u8> {
    use crate::memory::factory::{Kind, make};
    let back = make(host, Kind::ReadBack, bytes).unwrap();
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&back.resource, 0, resource, 0, bytes);
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    let length = usize::try_from(bytes).unwrap();
    unsafe { std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), length) }
        .to_vec()
}
