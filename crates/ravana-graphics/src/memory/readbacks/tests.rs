//! Read-back objects with reservations and memory of the tests' own, far
//! from any other test's: the rule, the objects made as buffers are made,
//! locks counted and closes judged, given back and released, and spans
//! copied behind a submission and landed in title memory.

use std::sync::PoisonError;
use std::sync::atomic::Ordering;

use super::{
    COUNTS, Counted, TESTED, behind, copy_for, copy_holding, decide, declared, land, locked,
    released, unlocking,
};
use crate::memory::finals::{Buffer, Lock};
use crate::memory::uploaded::{Creating, create_ended, created, creating, registering};

/// The write-combined heap's flags and protection.
const COMBINED: (u64, u32) = (0x283, 0x2404);

/// A making bound `bind` of memory flags `flags`, allocating its memory.
const fn asked(bind: u16, flags: u16) -> Creating {
    Creating {
        bind,
        flags,
        allocates: true,
        initial_data: false,
        ring: true,
        object_ring: false,
        taken_ring: false,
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
/// memory inside the making: whether something holds it.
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

/// The count of `what` now.
fn counted(what: Counted) -> u64 {
    COUNTS[what as usize].load(Ordering::Relaxed)
}

/// 64 KiB of committed memory from `lowest` up, noted as the
/// write-combined heap and filled with `fill`; none when it cannot be had.
fn memory(lowest: usize, fill: u8) -> Option<usize> {
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let size = 64 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement).ok()?;
    ravana_watch::notices::reserved(memory, size, COMBINED);
    assert!(ravana_sys::safe::write(memory, &vec![fill; size]));
    Some(memory)
}

/// The rule: a buffer bound for unordered access, marked as read back, no
/// texture, allocated all in the write-combined heap or a reservation the
/// card reads coherently is a read-back object; without the mark or the
/// bind, a texture, in other memory or handed its memory it is not.
#[test]
fn the_rule_finds_read_back_objects() {
    let heap = Some(COMBINED);
    let coherent = Some((0x183, 0x2_2004));
    assert!(decide(asked(0x80, 0x10), heap));
    assert!(decide(asked(0x88, 0x13), coherent));
    assert!(!decide(asked(0x80, 0), heap));
    assert!(!decide(asked(8, 0x10), heap));
    assert!(!decide(asked(0x80, 0x10 | 0x980), heap));
    assert!(!decide(asked(0x80, 0x10), None));
    assert!(!decide(asked(0x80, 0x10), Some((0x23, 0x2404))));
    let mut handed = asked(0x80, 0x10);
    handed.allocates = false;
    assert!(!decide(handed, heap));
}

/// A read-back object is made as the device makes its resource inside the
/// making, and nothing else is made of it. A read lock before any copy is
/// counted as finding nothing and a lock that may write is counted; a
/// close finding title memory as the making left it changes nothing, and
/// a close of a read lock finding it changed counts a write of the
/// processor's. A making over the object lets it go, counted as stale, a
/// making that fails gives its object back, and the release lets it go.
#[test]
fn objects_are_made_as_buffers_are_made() {
    TESTED.set(true);
    let Some(base) = memory(0x1F_4000_0000, 0x44) else {
        return;
    };
    let first = buffer(base, 0x1000);
    assert!(make(asked(0x80, 0x10), first));
    let never = counted(Counted::ReadNever);
    assert!(locked(&lock(first, 1)));
    assert!(counted(Counted::ReadNever) > never);
    let write_locks = counted(Counted::WriteLocks);
    assert!(locked(&lock(first, 2)));
    assert!(counted(Counted::WriteLocks) > write_locks);
    let unchanged = counted(Counted::CloseUnchanged);
    assert!(unlocking(&lock(first, 2)));
    assert!(counted(Counted::CloseUnchanged) > unchanged);
    let writes = counted(Counted::CpuWrites);
    assert!(ravana_sys::safe::write(base + 8, &[0x55; 8]));
    assert!(unlocking(&lock(first, 1)));
    assert!(counted(Counted::CpuWrites) > writes);
    let stale = counted(Counted::Stale);
    assert!(make(asked(0x80, 0x10), first));
    assert!(counted(Counted::Stale) > stale);
    let failed = counted(Counted::Failed);
    let second = buffer(base + 0x1000, 0x1000);
    creating(asked(0x80, 0x10));
    registering(u64::try_from(second.memory).unwrap(), 0x1000);
    create_ended();
    assert!(counted(Counted::Failed) > failed);
    assert!(!locked(&lock(second, 1)));
    let gone = counted(Counted::Released);
    released(base);
    assert!(counted(Counted::Released) > gone);
    assert!(!locked(&lock(first, 1)));
}

/// On the card: an object's copy is made at its first use with its title
/// bytes; a span a list declares written is kept for the copy behind its
/// submission, copied and landed at the title address once run, where a
/// read lock then finds it current and a close finds title memory as the
/// landing left it; a write of the processor's under a read lock is found
/// at its close; a released object's copy is gone.
#[test]
fn spans_land_behind_their_submission() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    TESTED.set(true);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(memory) = memory(0x1F_0000_0000, 0x71) else {
        return;
    };
    let made = buffer(memory, 0x2000);
    assert!(make(asked(0x80, 0x10), made));
    let at = u64::try_from(memory).unwrap();
    let copy = copy_for(host, at, 0x2000).unwrap();
    assert!(copy.is_fed() && copy.object().is_none());
    let found = crate::memory::table::find(host, at + 16, 64).unwrap();
    assert!(std::sync::Arc::ptr_eq(&copy, &found));
    crate::memory::uploaded::send(host);
    assert!(ravana_sys::safe::write(memory, &[0x22; 0x100]));
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    list.declare_written(&copy, at + 0x40, 0x40);
    assert!(list.declared().is_empty() && list.read_back().len() == 1);
    list.recycle();
    let span = declared(&copy, at, 0x100).unwrap();
    let (back, landings, _) = behind(host, &[span], Vec::new()).unwrap();
    assert!(host.run_now(&[back.command_list()]).is_ok());
    back.recycle();
    land(landings);
    let mut title = vec![0_u8; 0x200];
    assert!(ravana_sys::safe::read(memory, &mut title));
    assert!(title.iter().all(|&byte| byte == 0x71));
    let current = counted(Counted::ReadCurrent);
    assert!(locked(&lock(made, 1)));
    assert!(counted(Counted::ReadCurrent) > current);
    let unchanged = counted(Counted::CloseUnchanged);
    assert!(unlocking(&lock(made, 1)));
    assert!(counted(Counted::CloseUnchanged) > unchanged);
    let writes = counted(Counted::CpuWrites);
    assert!(locked(&lock(made, 1)));
    assert!(ravana_sys::safe::write(memory + 0x10, &[0x33; 4]));
    assert!(unlocking(&lock(made, 1)));
    assert!(counted(Counted::CpuWrites) > writes);
    released(memory);
    assert!(copy_holding(at, 0x2000).is_none());
    assert!(copy_for(host, at, 0x2000).is_none());
}

/// On the card, the copies of two objects behind one submission land side
/// by side on the landing helpers: each object's title memory then holds
/// what its copy held, a read lock finds it current, a close finds title
/// memory as its landing left it, and the submission is counted as landed
/// side by side.
#[test]
fn copies_land_side_by_side() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    TESTED.set(true);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(memory) = memory(0x1F_1000_0000, 0x5C) else {
        return;
    };
    let objects = [buffer(memory, 0x2000), buffer(memory + 0x8000, 0x2000)];
    let mut spans = Vec::new();
    for made in objects {
        assert!(make(asked(0x80, 0x10), made));
        let at = u64::try_from(made.memory).unwrap();
        let copy = copy_for(host, at, 0x2000).unwrap();
        crate::memory::uploaded::send(host);
        assert!(ravana_sys::safe::write(made.memory, &[0x22; 0x100]));
        spans.push(declared(&copy, at, 0x100).unwrap());
    }
    let (back, landings, _) = behind(host, &spans, Vec::new()).unwrap();
    assert!(host.run_now(&[back.command_list()]).is_ok());
    back.recycle();
    let wide = counted(Counted::WideLandings);
    super::WIDE_TESTED.store(2, Ordering::Relaxed);
    land(landings);
    super::WIDE_TESTED.store(0, Ordering::Relaxed);
    let landed_wide = counted(Counted::WideLandings) > wide;
    let mut held = Vec::new();
    for made in objects {
        let mut title = vec![0_u8; 0x100];
        assert!(ravana_sys::safe::read(made.memory, &mut title));
        let current = counted(Counted::ReadCurrent);
        assert!(locked(&lock(made, 1)));
        let read_current = counted(Counted::ReadCurrent) > current;
        let unchanged = counted(Counted::CloseUnchanged);
        assert!(unlocking(&lock(made, 1)));
        let closed_unchanged = counted(Counted::CloseUnchanged) > unchanged;
        held.push((title, read_current, closed_unchanged));
        released(made.memory);
    }
    assert!(landed_wide, "the copies did not land side by side");
    for (title, read_current, closed_unchanged) in held {
        assert!(title.iter().all(|&byte| byte == 0x5C));
        assert!(read_current && closed_unchanged);
    }
}

/// On the card, the whole span of an object copied behind a submission
/// lands, the title memory written over meanwhile: with light landings its
/// digest is taken of the bytes landed, without them read in place, and
/// either way its title memory then holds what its copy held and a close
/// finds it as the landing left it.
#[test]
fn whole_landings_digest_what_they_land() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    TESTED.set(true);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(memory) = memory(0x1F_2000_0000, 0x3A) else {
        return;
    };
    let mut outcomes = Vec::new();
    for (light, offset) in [(2_u8, 0_usize), (1, 0x8000)] {
        let made = buffer(memory + offset, 0x2000);
        assert!(make(asked(0x80, 0x10), made));
        let at = u64::try_from(made.memory).unwrap();
        let copy = copy_for(host, at, 0x2000).unwrap();
        crate::memory::uploaded::send(host);
        assert!(ravana_sys::safe::write(made.memory, &[0x22; 0x2000]));
        let span = declared(&copy, at, 0x2000).unwrap();
        let (back, landings, _) = behind(host, &[span], Vec::new()).unwrap();
        assert!(host.run_now(&[back.command_list()]).is_ok());
        back.recycle();
        let digested = counted(Counted::DigestLanded);
        super::LIGHT_TESTED.store(light, Ordering::Relaxed);
        land(landings);
        super::LIGHT_TESTED.store(0, Ordering::Relaxed);
        let from_landed = counted(Counted::DigestLanded) > digested;
        let mut title = vec![0_u8; 0x2000];
        assert!(ravana_sys::safe::read(made.memory, &mut title));
        let unchanged = counted(Counted::CloseUnchanged);
        assert!(locked(&lock(made, 1)));
        assert!(unlocking(&lock(made, 1)));
        let closed_unchanged = counted(Counted::CloseUnchanged) > unchanged;
        released(made.memory);
        outcomes.push((light, title, from_landed, closed_unchanged));
    }
    for (light, title, from_landed, closed_unchanged) in outcomes {
        assert!(title.iter().all(|&byte| byte == 0x3A), "light {light}");
        assert_eq!(from_landed, light == 2, "light {light}");
        assert!(closed_unchanged, "light {light}");
    }
}
