//! Buffer objects with reservations and memory of the tests' own, far from
//! any other test's: the class decided as a buffer is made, its leaving,
//! and its copy sent up whole at first use and at a close, or with the
//! parts write locks reached alone, a close's upload handed to a helper.

use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{
    ASIDE_TESTED, CHECK_TESTED, COUNTS, Counted, Creating, Heap, Leave, Out, PARTS_TESTED, TESTED,
    WRITTEN_TESTED, buffer_released, closes_ahead, copy_for, create_ended, created, creating,
    cut_read, decide, destination, hear_borrowed_releases, holding, locked, mark_taken,
    meets_object, opened, our_write, registering, released, send, submitting, sweep_from,
    take_bytes, take_left, unlocking,
};
use crate::memory::finals::{Buffer, Lock};

/// The write-combined heap's flags and protection.
const COMBINED: (u64, u32) = (0x283, 0x2404);

/// One of the class's test flags raised for as long as it is held and
/// lowered when it goes, a failed test's too, so no other test runs with it.
struct Raised(&'static AtomicBool);

impl Raised {
    /// Raises `flag`.
    fn new(flag: &'static AtomicBool) -> Self {
        flag.store(true, Ordering::Relaxed);
        Self(flag)
    }
}

impl Drop for Raised {
    /// Lowers the flag.
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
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

/// A making bound `bind` that allocates its memory unless `borrowed`, a
/// member of the ring of buffer objects when `object_ring`.
const fn asked(bind: u16, borrowed: bool, object_ring: bool) -> Creating {
    Creating {
        bind,
        flags: 0,
        allocates: !borrowed,
        initial_data: false,
        ring: object_ring,
        object_ring,
        taken_ring: false,
    }
}

/// Makes `made` as `asking` says, the device making a resource over its
/// memory inside the making when `resource`: whether an object holds it.
fn make(asking: Creating, made: Buffer, resource: bool) -> bool {
    creating(asking);
    if resource {
        registering(
            u64::try_from(made.memory).unwrap(),
            u64::try_from(made.length).unwrap(),
        );
    }
    let object = created(made);
    create_ended();
    object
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

/// The rule: a buffer bound for a write of the card's, marked as read back
/// or lying outside both heaps is not of the class; one in the
/// write-combined heap or in coherent memory is, a member of the ring of
/// buffer objects judged without its copy-destination bit. An object is
/// registered as the device makes its resource inside the making, or at
/// the making's return when it makes none; memory handed to a making is
/// one only while nothing else holds it, the device made no resource there
/// and the releases of such buffers are heard, and only a buffer's release
/// takes it out again. A making over an object lets it go. An object takes
/// write locks open and closed, moving the count of locks opened, and
/// leaves the class at a read lock, a title copy into it or a write of
/// Ravana's; the release of its memory takes it out.
#[test]
fn the_class_is_decided_as_buffers_are_made() {
    TESTED.store(true, Ordering::Relaxed);
    let base = 0x7D_0000_0000_usize;
    let coherent = base + (16 << 20);
    ravana_watch::notices::reserved(base, 16 << 20, COMBINED);
    ravana_watch::notices::reserved(coherent, 16 << 20, (0x183, 0x2_2004));
    assert_eq!(decide(0x80, 4, (base, 64)), Err(Out::CardWrites));
    assert_eq!(decide(0x104, 4, (base, 64)), Err(Out::CardWrites));
    assert_eq!(decide(0x108, 4, (base, 64)), Err(Out::CardWrites));
    assert_eq!(decide(8, 4 | 0x10, (base, 64)), Err(Out::ReadBack));
    assert_eq!(decide(8, 4, (base - 64, 128)), Err(Out::Elsewhere));
    assert_eq!(decide(8, 4, (base, 64)), Ok(Heap::WriteCombined));
    assert_eq!(decide(8, 4, (coherent, 64)), Ok(Heap::Coherent));
    let first = buffer(base, 0x1000);
    assert!(make(asked(8, false, false), first, true));
    let object = holding(base, 16).unwrap();
    let before = opened();
    assert!(locked(&lock(first, 2)) && object.lock_open() && opened() > before);
    assert!(unlocking(&lock(first, 2)) && !object.lock_open());
    assert!(locked(&lock(first, 1)) && !object.in_class());
    assert!(!locked(&lock(first, 2)) && holding(base, 16).is_none());
    let ring = buffer(base + 0x1000, 0x1000);
    let _ = make(asked(0x108, false, false), ring, true);
    assert!(holding(ring.memory, 16).is_none());
    assert!(make(asked(0x108, false, true), ring, true));
    destination(u64::try_from(ring.memory).unwrap() + 8, 8);
    assert!(holding(ring.memory, 16).is_none());
    let unregistered = buffer(base + 0x2000, 0x1000);
    assert!(make(asked(8, false, false), unregistered, false));
    our_write(unregistered.memory + 0xFFF, 1);
    assert!(holding(unregistered.memory, 16).is_none());
    let over = buffer(base + 0x3000, 0x1000);
    assert!(make(asked(8, false, false), over, true));
    let _ = make(asked(0x80, false, false), over, true);
    assert!(holding(over.memory, 16).is_none());
    let handed = Buffer {
        flags: 0,
        ..buffer(base + 0x4000, 0x1000)
    };
    assert!(!make(asked(8, true, false), handed, false));
    hear_borrowed_releases();
    assert!(!make(asked(8, true, false), handed, true));
    let held = buffer(base + 0x5000, 0x1000);
    assert!(make(asked(8, false, false), held, true));
    let inside = Buffer {
        flags: 0,
        ..buffer(base + 0x5800, 0x100)
    };
    assert!(!make(asked(8, true, false), inside, false));
    assert!(make(asked(8, true, false), handed, false));
    released(handed.memory);
    assert!(holding(handed.memory, 16).is_some());
    buffer_released(handed);
    assert!(holding(handed.memory, 16).is_none());
    let shader = buffer(coherent, 0x1000);
    assert!(make(asked(8, false, false), shader, true));
    let object = holding(coherent, 16).unwrap();
    object.leave(Leave::ShaderWrites);
    assert!(!object.in_class() && holding(coherent, 16).is_none());
    let gone = buffer(coherent + 0x1000, 0x1000);
    assert!(make(asked(8, false, false), gone, false));
    released(gone.memory);
    assert!(holding(gone.memory, 16).is_none());
}

/// A range meets an object it shares a byte with, at either of the
/// object's ends or inside it, and none that only touches it or is empty;
/// once the object's memory is given back, none.
#[test]
fn ranges_meet_the_objects_they_share_a_byte_with() {
    TESTED.store(true, Ordering::Relaxed);
    let base = 0x7D_6000_0000_usize;
    ravana_watch::notices::reserved(base, 1 << 20, COMBINED);
    let object = buffer(base + 0x1000, 0x1000);
    assert!(make(asked(8, false, false), object, true));
    assert!(meets_object(base, base + 0x1001));
    assert!(meets_object(base + 0x1FFF, base + 0x3000));
    assert!(meets_object(base + 0x1800, base + 0x1810));
    assert!(!meets_object(base, base + 0x1000));
    assert!(!meets_object(base + 0x2000, base + 0x3000));
    assert!(!meets_object(base + 0x1800, base + 0x1800));
    released(object.memory);
    assert!(!meets_object(base, base + 0x3000));
}

/// A making of one class over another's buffer lets that one go: a take
/// over an object leaves only the take, and an object made again over the
/// take leaves only the object, so no stale copy of either stands in front
/// of the other's.
#[test]
fn makings_over_another_class_let_it_go() {
    TESTED.store(true, Ordering::Relaxed);
    crate::memory::taken::TESTED.set(true);
    let base = 0x7D_4000_0000_usize;
    ravana_watch::notices::reserved(base, 1 << 20, COMBINED);
    let at = u64::try_from(base).unwrap();
    let first = buffer(base, 0x1000);
    assert!(make(asked(8, false, false), first, true));
    assert!(holding(base, 16).is_some());
    assert!(make(asked(0x80, false, false), first, true));
    assert!(holding(base, 16).is_none());
    assert!(crate::memory::taken::meets(at, 16));
    assert!(make(asked(8, false, false), first, true));
    assert!(holding(base, 16).is_some());
    assert!(!crate::memory::taken::meets(at, 16));
    released(base);
    crate::memory::taken::TESTED.set(false);
}

/// On the card: an object's copy is made at its first use, the whole
/// object queued before the copy is handed out and sent up ahead of the
/// next lists, and sent up again whole at the close of a write lock, a
/// list that reads it under that lock noted once and asked to bring
/// nothing up; a list reads its bytes back each time. Once it leaves, its
/// copy is handed on for the slots made on it to be made again, and the
/// next ask finds no object.
#[test]
fn objects_go_up_whole_at_first_use_and_at_each_close() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    TESTED.store(true, Ordering::Relaxed);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 64 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1E_8000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement) else {
        return;
    };
    ravana_watch::notices::reserved(memory, size, COMBINED);
    assert!(ravana_sys::safe::write(memory, &vec![0x31; size]));
    let made = buffer(memory, 0x2000);
    assert!(make(asked(8, false, false), made, true));
    let at = u64::try_from(memory).unwrap();
    let copy = copy_for(host, at + 16, 64).unwrap();
    assert!(copy.is_fed() && copy.object().is_some());
    let found = crate::memory::table::find(host, at, 0x2000).unwrap();
    assert!(std::sync::Arc::ptr_eq(&copy, &found));
    send(host);
    let read = read_back(host, copy.shader_buffer(), 0x2000);
    assert!(read.iter().all(|&byte| byte == 0x31));
    assert!(locked(&lock(made, 2)));
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    list.refresh(&copy, at, 16);
    list.refresh(&copy, at + 32, 16);
    assert_eq!(list.open_uses().len(), 1);
    assert!(list.steps().is_empty());
    list.recycle();
    assert!(ravana_sys::safe::write(memory + 0x100, &[0x42; 0x100]));
    assert!(unlocking(&lock(made, 2)));
    send(host);
    let read = read_back(host, copy.shader_buffer(), 0x2000);
    assert!(read[..0x100].iter().all(|&byte| byte == 0x31));
    assert!(read[0x100..0x200].iter().all(|&byte| byte == 0x42));
    assert!(read[0x200..].iter().all(|&byte| byte == 0x31));
    let _ = take_left();
    copy.object().unwrap().leave(Leave::CopyDestination);
    let left = take_left();
    assert!(
        left.iter()
            .any(|known| std::sync::Arc::ptr_eq(known, &copy))
    );
    assert!(copy_for(host, at + 16, 64).is_none());
    released(memory);
}

/// The first `bytes` bytes of `buffer` on the card, a piece of a shelf's
/// buffer from its start there, read back by a list run at once.
fn read_back(
    host: &crate::host::Host,
    buffer: &crate::memory::factory::Buffer,
    bytes: u64,
) -> Vec<u8> {
    use crate::memory::factory::{Kind, make};
    let back = make(host, Kind::ReadBack, bytes).unwrap();
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&back.resource, 0, &buffer.resource, buffer.at, bytes);
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    let length = usize::try_from(bytes).unwrap();
    unsafe { std::slice::from_raw_parts(std::ptr::with_exposed_provenance::<u8>(back.cpu), length) }
        .to_vec()
}

/// Sweeps from `memory` until `done` holds, five seconds at most: a sweep,
/// like a registration or a close, leaves bytes it cannot read in place
/// unjudged, as while another test changes the game's mappings, and the
/// object is read again by the next.
fn sweep_until(memory: usize, done: impl Fn() -> bool) {
    let began = std::time::Instant::now();
    loop {
        let _ = sweep_from(memory);
        if done() || began.elapsed() > std::time::Duration::from_secs(5) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// With the check: an object's bytes digested at its registration are
/// swept again; unchanged they count nothing, changed with no lock or
/// upload between they count once as a write outside the locks and are
/// known from then on, and a write under an open lock is not judged, its
/// close before the first use digesting the bytes again. It takes the
/// card's turn: a sweep digests every object of the class, and the card
/// tests' objects in mapped memory must not be swept under its count. A
/// sweep that must read the object is made again until it has, as one
/// beside another test's change of mapping reads nothing.
#[test]
fn the_sweep_finds_writes_with_no_event() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    TESTED.store(true, Ordering::Relaxed);
    let _check = Raised::new(&CHECK_TESTED);
    let size = 64 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1F_0000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement) else {
        return;
    };
    ravana_watch::notices::reserved(memory, size, COMBINED);
    assert!(ravana_sys::safe::write(memory, &vec![0x21; size]));
    let made = buffer(memory, 0x1000);
    assert!(make(asked(8, false, false), made, true));
    let unseen = || COUNTS[Counted::ChangedUnseen as usize].load(Ordering::Relaxed);
    let known = || {
        super::objects()
            .get(&memory)
            .is_some_and(|object| object.hash.load(Ordering::Acquire) != 0)
    };
    let before = unseen();
    sweep_until(memory, known);
    assert!(known());
    assert_eq!(unseen(), before);
    assert!(ravana_sys::safe::write(memory + 0x40, &[0x22; 0x10]));
    sweep_until(memory, || unseen() > before);
    let found = unseen();
    assert!(found > before);
    let _ = sweep_from(memory);
    assert_eq!(unseen(), found);
    assert!(locked(&lock(made, 2)));
    assert!(ravana_sys::safe::write(memory + 0x80, &[0x23; 0x10]));
    let _ = sweep_from(memory);
    assert!(unlocking(&lock(made, 2)));
    let _ = sweep_from(memory);
    assert_eq!(unseen(), found);
    released(memory);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, with uploads of the parts write locks reached: an object
/// goes up whole at its first use; then a write lock over a part of it,
/// closed, sends that part alone, so bytes changed outside it with no lock
/// stay on the card as they were; a list using it under a lock still open
/// over another part sends that part as it stands, and the lock's close
/// sends it again with what was written since.
#[test]
fn objects_send_up_only_the_parts_their_locks_reach() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    TESTED.store(true, Ordering::Relaxed);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 64 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1E_A000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement)
        .expect("the tests' memory could not be had");
    ravana_watch::notices::reserved(memory, size, COMBINED);
    assert!(ravana_sys::safe::write(memory, &vec![0x31; size]));
    let made = buffer(memory, 0x2000);
    assert!(make(asked(8, false, false), made, true));
    let at = u64::try_from(memory).unwrap();
    let copy = copy_for(host, at + 16, 64).unwrap();
    send(host);
    let parts = Raised::new(&PARTS_TESTED);
    let part = Lock {
        pointer: memory + 0x400,
        size: 0x200,
        mode: 2,
        buffer: Some(made),
    };
    assert!(locked(&part));
    assert!(ravana_sys::safe::write(memory + 0x400, &[0x55; 0x200]));
    assert!(ravana_sys::safe::write(memory + 0x1000, &[0x66; 0x100]));
    assert!(unlocking(&part));
    send(host);
    let read = read_back(host, copy.shader_buffer(), 0x2000);
    assert!(read[..0x400].iter().all(|&byte| byte == 0x31));
    assert!(read[0x400..0x600].iter().all(|&byte| byte == 0x55));
    assert!(read[0x1000..0x1100].iter().all(|&byte| byte == 0x31));
    let open = Lock {
        pointer: memory + 0x800,
        size: 0x100,
        mode: 5,
        buffer: Some(made),
    };
    assert!(locked(&open));
    assert!(ravana_sys::safe::write(memory + 0x800, &[0x77; 0x80]));
    submitting(&[copy.object().unwrap()]);
    send(host);
    let read = read_back(host, copy.shader_buffer(), 0x2000);
    assert!(read[0x800..0x880].iter().all(|&byte| byte == 0x77));
    assert!(read[0x880..0x900].iter().all(|&byte| byte == 0x31));
    assert!(read[0x1000..0x1100].iter().all(|&byte| byte == 0x31));
    assert!(ravana_sys::safe::write(memory + 0x880, &[0x78; 0x80]));
    assert!(unlocking(&open));
    send(host);
    let read = read_back(host, copy.shader_buffer(), 0x2000);
    assert!(read[0x880..0x900].iter().all(|&byte| byte == 0x78));
    drop(parts);
    released(memory);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// On the card, with uploads of the parts the write log found written: an
/// object in write-watched memory goes up whole at its first use; then a
/// write lock over all of it, closed after a write into one 4 KiB part,
/// sends that part alone, so bytes its copy holds elsewhere that title
/// memory never had stay as they were; a close after writing nothing sends
/// nothing.
#[test]
fn objects_send_up_only_the_parts_the_log_found_written() {
    use crate::memory::factory::{Kind, make as make_buffer};
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    TESTED.store(true, Ordering::Relaxed);
    let Some(host) = crate::host::host() else {
        return;
    };
    let size = 64 << 10;
    let placement = ravana_sys::vm::Placement {
        lowest: 0x1E_9000_0000,
        highest: (1 << 37) - 1,
        alignment: 64 << 10,
        top_down: false,
    };
    let memory = ravana_sys::vm::allocate(None, size, 0x20_3000, 0x04, placement)
        .expect("the tests' memory could not be had");
    ravana_watch::notices::reserved(memory, size, COMBINED);
    assert!(ravana_sys::safe::write(memory, &vec![0x31; size]));
    let made = buffer(memory, 0x8000);
    assert!(make(asked(8, false, false), made, true));
    let written = Raised::new(&WRITTEN_TESTED);
    let at = u64::try_from(memory).unwrap();
    let copy = copy_for(host, at + 16, 64).unwrap();
    send(host);
    let marker = make_buffer(host, Kind::Upload, 16).unwrap();
    unsafe { std::ptr::with_exposed_provenance_mut::<u8>(marker.cpu).write_bytes(0x7E, 16) };
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list().CopyBufferRegion(
            &copy.shader_buffer().resource,
            copy.shader_buffer().at + 0x5000,
            &marker.resource,
            0,
            16,
        );
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    let whole = lock(made, 2);
    let uploaded = || COUNTS[Counted::UploadBytes as usize].load(Ordering::Relaxed);
    let before = uploaded();
    assert!(locked(&whole));
    assert!(ravana_sys::safe::write(memory + 0x2100, &[0x55; 0x80]));
    assert!(unlocking(&whole));
    assert_eq!(uploaded() - before, 0x1000);
    send(host);
    let read = read_back(host, copy.shader_buffer(), 0x8000);
    assert!(read[..0x2100].iter().all(|&byte| byte == 0x31));
    assert!(read[0x2100..0x2180].iter().all(|&byte| byte == 0x55));
    assert!(read[0x5000..0x5010].iter().all(|&byte| byte == 0x7E));
    let before = uploaded();
    assert!(locked(&whole));
    assert!(unlocking(&whole));
    assert_eq!(uploaded(), before);
    drop(written);
    released(memory);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// Memory of `size` bytes in the write-combined heap at this tests' own
/// placement from `lowest`, every byte `fill`; none where the system gives
/// none.
fn combined_memory(lowest: usize, size: usize, fill: u8) -> Option<usize> {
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

/// `length` bytes telling their places apart.
fn pattern(length: usize, seed: usize) -> Vec<u8> {
    (0..length)
        .map(|at| u8::try_from((at * 7 + seed) % 251).unwrap())
        .collect()
}

/// On the card, an object a list used while a write lock on it was open
/// goes up at its submission with its bytes as they are then, taken in
/// pieces of a megabyte on the helpers and this thread together: every
/// byte of a 3 MiB object written under the lock lands on its copy after
/// the send.
#[test]
fn open_uses_go_up_taken_on_the_helpers() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let _tested = Raised::new(&TESTED);
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 3 << 20;
    let Some(memory) = combined_memory(0x1E_A000_0000, 4 << 20, 0x31) else {
        return;
    };
    let made = buffer(memory, length);
    assert!(make(asked(8, false, false), made, true));
    let at = u64::try_from(memory).unwrap();
    let copy = copy_for(host, at, 64).unwrap();
    send(host);
    assert!(locked(&lock(made, 2)));
    let written = pattern(length, 5);
    assert!(ravana_sys::safe::write(memory, &written));
    submitting(&[copy.object().unwrap()]);
    send(host);
    let read = read_back(host, copy.shader_buffer(), u64::try_from(length).unwrap());
    assert!(read == written, "the bytes taken on the helpers differ");
    assert!(unlocking(&lock(made, 2)));
    released(memory);
}

/// On the card, the sender's pass sends an object's upload cut at the
/// close of a write lock with no submission: its bytes land on the copy,
/// and a submission's send right after finds nothing left to send.
#[test]
fn the_senders_pass_sends_uploads_between_submissions() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let _tested = Raised::new(&TESTED);
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 128 << 10;
    let Some(memory) = combined_memory(0x1E_C000_0000, 1 << 20, 0x31) else {
        return;
    };
    let made = buffer(memory, length);
    assert!(make(asked(8, false, false), made, true));
    let at = u64::try_from(memory).unwrap();
    let copy = copy_for(host, at, 64).unwrap();
    send(host);
    assert!(locked(&lock(made, 2)));
    let written = pattern(length, 3);
    assert!(ravana_sys::safe::write(memory, &written));
    assert!(unlocking(&lock(made, 2)));
    crate::memory::sender::pass(host);
    assert!(!super::send_queued(host));
    let read = read_back(host, copy.shader_buffer(), u64::try_from(length).unwrap());
    assert!(
        read == written,
        "the sender's pass did not send the close's upload"
    );
    released(memory);
}

/// On the card, with the sender doing all of the sending: a submission
/// promised the sender's next pass sends nothing itself, the close's
/// upload left queued, and a list put on the host's queue after the
/// promise waits there for the pass, made on another thread only once that
/// queue was told to wait for it, the upload's bytes landing before the
/// list reads them.
#[test]
fn lists_wait_for_the_senders_promised_pass() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let _tested = Raised::new(&TESTED);
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 128 << 10;
    let Some(memory) = combined_memory(0x1E_D000_0000, 1 << 20, 0x31) else {
        return;
    };
    let made = buffer(memory, length);
    assert!(make(asked(8, false, false), made, true));
    let at = u64::try_from(memory).unwrap();
    let copy = copy_for(host, at, 64).unwrap();
    send(host);
    assert!(locked(&lock(made, 2)));
    let written = pattern(length, 11);
    assert!(ravana_sys::safe::write(memory, &written));
    assert!(unlocking(&lock(made, 2)));
    let aside = Raised::new(&crate::memory::sender::ASIDE_TESTED);
    super::ahead();
    assert!(super::QUEUED.load(Ordering::Acquire));
    let promised = crate::memory::sender::promise(host).unwrap();
    let (read, told) = std::thread::scope(|scope| {
        let passer = scope.spawn(|| {
            let began = std::time::Instant::now();
            while crate::memory::copy_queue::waited() < promised
                && began.elapsed() < std::time::Duration::from_secs(20)
            {
                std::thread::yield_now();
            }
            let told = crate::memory::copy_queue::waited() >= promised;
            crate::memory::sender::pass(host);
            told
        });
        let read = read_back(host, copy.shader_buffer(), u64::try_from(length).unwrap());
        (read, passer.join().unwrap())
    });
    drop(aside);
    assert!(told, "the host's queue was not told to wait for the pass");
    assert!(!super::QUEUED.load(Ordering::Acquire));
    assert!(
        read == written,
        "the promised pass did not send the close's upload"
    );
    assert!(crate::memory::copy_queue::finished() >= promised);
    released(memory);
}

/// On the card, a send waits for the bytes of an upload cut before it that
/// another thread is still taking, its lock let go meanwhile: the bytes
/// that thread takes after the send began are the ones that land.
#[test]
fn sends_wait_for_bytes_still_being_taken() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    let _tested = Raised::new(&TESTED);
    let Some(host) = crate::host::host() else {
        return;
    };
    let length = 256 << 10;
    let Some(memory) = combined_memory(0x1E_B000_0000, 1 << 20, 0x31) else {
        return;
    };
    let made = buffer(memory, length);
    assert!(make(asked(8, false, false), made, true));
    let at = u64::try_from(memory).unwrap();
    let copy = copy_for(host, at, 64).unwrap();
    send(host);
    let cut = cut_read(memory, length, (&copy, 0)).unwrap();
    let late = pattern(length, 9);
    assert!(ravana_sys::safe::write(memory, &late));
    let taker = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(60));
        take_bytes(&cut, 0, cut.length);
        mark_taken(&[cut]);
    });
    let began = std::time::Instant::now();
    send(host);
    let waited = began.elapsed();
    taker.join().unwrap();
    assert!(waited >= std::time::Duration::from_millis(30), "{waited:?}");
    let read = read_back(host, copy.shader_buffer(), u64::try_from(length).unwrap());
    assert!(read == late, "the send did not wait for the late bytes");
    released(memory);
}

/// With closes handed aside, a write lock's close lists its object and a
/// helper takes its upload: the closes ahead of a submission's sends take
/// it where no helper has, so the send carries what was written under the
/// lock; a lock on the object takes a close still waiting first, so what
/// the game writes under the new lock reaches the copy only at that lock's
/// own close; and the release of the object's memory leaves no close
/// waiting.
#[test]
fn closes_aside_land_before_the_next_lock_and_the_sends() {
    let _turn = crate::tests::host::CARD
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    ravana_sys::probe::install();
    ravana_sys::safe::install();
    TESTED.store(true, Ordering::Relaxed);
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some(memory) = combined_memory(0x1F_3000_0000, 64 << 10, 0x31) else {
        return;
    };
    let made = buffer(memory, 0x2000);
    assert!(make(asked(8, false, false), made, true));
    let at = u64::try_from(memory).unwrap();
    let copy = copy_for(host, at + 16, 64).unwrap();
    send(host);
    let object = copy.object().unwrap();
    let aside = Raised::new(&ASIDE_TESTED);
    let read = || read_back(host, copy.shader_buffer(), 0x2000);
    assert!(locked(&lock(made, 2)));
    assert!(ravana_sys::safe::write(memory + 0x100, &[0x42; 0x100]));
    assert!(unlocking(&lock(made, 2)));
    closes_ahead();
    assert!(!super::closing::waits(&object));
    send(host);
    let first = read();
    assert!(first[..0x100].iter().all(|&byte| byte == 0x31));
    assert!(first[0x100..0x200].iter().all(|&byte| byte == 0x42));
    assert!(locked(&lock(made, 2)));
    assert!(ravana_sys::safe::write(memory + 0x300, &[0x43; 0x100]));
    assert!(unlocking(&lock(made, 2)));
    assert!(locked(&lock(made, 2)));
    assert!(!super::closing::waits(&object));
    assert!(ravana_sys::safe::write(memory + 0x300, &[0x44; 0x100]));
    send(host);
    assert!(read()[0x300..0x400].iter().all(|&byte| byte == 0x43));
    assert!(unlocking(&lock(made, 2)));
    closes_ahead();
    send(host);
    assert!(read()[0x300..0x400].iter().all(|&byte| byte == 0x44));
    assert!(locked(&lock(made, 2)));
    assert!(unlocking(&lock(made, 2)));
    released(memory);
    assert!(!super::closing::waits(&object));
    drop(aside);
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// A small object's copy is a piece of the objects' shelf whose bytes past
/// the object's end go up as zeros, whatever the piece held before: a
/// constant view rounded up past the object's end reads zeros there, as it
/// did in a buffer of the copy's own.
#[test]
fn a_piece_past_its_object_reads_zeros() {
    let Some(host) = crate::host::host() else {
        return;
    };
    let Some((buffer, _)) = super::SHELF.cut(host, 100) else {
        return;
    };
    assert_eq!(buffer.size, 256);
    let upload = crate::memory::factory::Kind::Upload;
    let junk = crate::memory::factory::make(host, upload, 256).unwrap();
    unsafe { std::ptr::with_exposed_provenance_mut::<u8>(junk.cpu).write_bytes(0xA5, 256) };
    let mut list = crate::list::host::HostList::fresh(host).unwrap();
    unsafe {
        list.list()
            .CopyBufferRegion(&buffer.resource, buffer.at, &junk.resource, 0, 256);
    }
    assert!(list.close().is_ok());
    assert!(host.run_now(&[list.command_list()]).is_ok());
    list.recycle();
    let copy = std::sync::Arc::new_cyclic(|myself| {
        let object = std::sync::Weak::new();
        crate::memory::copy::Copy::uploaded(0x7F00_0000, 100, buffer, object, myself.clone())
    });
    assert!(super::zero_tail(&copy, 100));
    send(host);
    let read = read_back(host, copy.shader_buffer(), 256);
    assert!(read[..100].iter().all(|&byte| byte == 0xA5));
    assert!(read[100..].iter().all(|&byte| byte == 0));
}
