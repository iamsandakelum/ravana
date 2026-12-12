//! The check against a stand-in registry whose lists, lock words and
//! entries' registries lie where the game's do, a stand-in of the game's
//! walk at the join: a listed entry goes out as the walk takes it; an
//! entry the destructor took out comes back without the walk and without
//! touching the registry; one waiting on the lock while the destructor
//! takes it out comes back without the walk once it holds the lock; an
//! unsubscribe that read its registry before the destructor's turn and
//! waited out its lock leaves the arrays alone, where the game's own lock
//! and walk read them; two threads, one unsubscribing and one destroying,
//! never touch a freed array and lose no unsubscribe; and Windows unwinds
//! the check to its caller from every instruction.

use std::ffi::c_void;
use std::mem::{offset_of, size_of};
use std::os::windows::io::AsRawHandle;
use std::sync::atomic::{
    AtomicBool, AtomicI32, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering,
};
use std::sync::{Barrier, mpsc};
use std::time::Duration;

use ravana_sys::patch;
use ravana_title::hooks::{Unsubscribe, Unsubscribes};
use ravana_title::identity::KNOWN_BUILDS;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Diagnostics::Debug::{
    CONTEXT, RtlLookupFunctionEntry, RtlVirtualUnwind, UNW_FLAG_NHANDLER,
};

use super::{CHECK_BYTES, check_code, place_check};
use crate::crash::{FRAMES, Registers, own_stack};
use crate::stacks::frames_of;

/// Where a registry's counts are: the walks entered.
const WALKS: usize = 0;

/// See [`WALKS`]: what walks found wrong, their lock not held, their
/// entry not listed, or an array cleared or freed under them.
const FAULTS: usize = 1;

/// See [`WALKS`]: the records walks took out.
const RECORDS: usize = 2;

/// See [`WALKS`]: the marks walks keyed -1.
const MARKS: usize = 3;

/// Bytes of the stand-in join's code.
const JOIN_BYTES: u64 = 32;

/// Where in the check the lock is taken and waited on, past the compare
/// before it.
const TAKING: std::ops::Range<u64> = 0x07..0x2A;

/// What an unsubscribe calls with the registry and the entry.
type Core = extern "system" fn(usize, usize);

/// A record of a stand-in list's arrays: the key of the subscription it
/// belongs to, and whether its array was freed. A freed array is kept to
/// the test's end, so a walk that reads one counts a fault where the
/// game's would read freed memory.
#[derive(Debug, Default)]
#[repr(C)]
struct Record {
    /// The subscription's key.
    key: AtomicI32,
    /// Whether its array was freed.
    freed: AtomicBool,
}

/// One list of a stand-in registry, laid out as each of the game's: its
/// records, taken out with their subscription, its marks, keyed -1 when
/// theirs ends, the first entry listed, the next key and the lock word.
#[derive(Debug, Default)]
#[repr(C)]
struct List {
    /// The records' room.
    records_room: u32,
    /// The records in use.
    records_count: AtomicU32,
    /// The records.
    records: AtomicPtr<Record>,
    /// The marks' room.
    marks_room: u32,
    /// The marks in use.
    marks_count: AtomicU32,
    /// The marks.
    marks: AtomicPtr<Record>,
    /// The first entry listed.
    head: AtomicPtr<Entry>,
    /// The next subscription's key.
    next_key: AtomicI32,
    /// The lock word.
    lock: AtomicU32,
}

/// A stand-in registry: the test's counts where the game keeps its table
/// of methods and the words before the lists, then the two lists, at +0x20
/// and +0x50.
#[derive(Debug, Default)]
#[repr(C)]
struct Registry {
    /// The counts, by [`WALKS`], [`FAULTS`], [`RECORDS`] and [`MARKS`].
    counts: [AtomicU64; 4],
    /// The two lists.
    lists: [List; 2],
}

impl Registry {
    /// Adds `value` to the count `count`.
    fn add(&self, count: usize, value: u64) {
        if let Some(counted) = self.counts.get(count) {
            counted.fetch_add(value, Ordering::Relaxed);
        }
    }

    /// The count `count`.
    fn count(&self, count: usize) -> u64 {
        self.counts[count].load(Ordering::Relaxed)
    }
}

/// A stand-in entry: its link and its registry where the game's lie, its
/// key, and the test's marks of what took it out.
#[derive(Debug, Default)]
#[repr(C)]
struct Entry {
    /// The next entry listed.
    next: AtomicPtr<Entry>,
    /// The registry it is listed in, or 0.
    registry: AtomicUsize,
    /// Its subscription's key, or -1.
    key: AtomicI32,
    /// Whether a walk took it out.
    walked: AtomicBool,
    /// Whether the destructor's turn took it out.
    detached: AtomicBool,
}

/// A stand-in registry with its entries, all subscribed to one list, and
/// the arrays its lists point into, kept to the end.
#[derive(Debug)]
struct StandIn {
    /// The registry.
    registry: Box<Registry>,
    /// The entries.
    entries: Box<[Entry]>,
    /// The lists' arrays.
    arrays: Vec<Box<[Record]>>,
}

impl StandIn {
    /// A registry whose list `list` has `count` entries subscribed, each
    /// with a record and a mark of its key, as the game's subscribe lists
    /// them; the other list's arrays have the same room, unused.
    fn new(count: usize, list: usize) -> Self {
        let mut registry = Box::<Registry>::default();
        let room = u32::try_from(count).unwrap();
        let mut arrays = Vec::new();
        for target in &mut registry.lists {
            let mut records: Box<[Record]> = (0..count).map(|_| Record::default()).collect();
            let mut marks: Box<[Record]> = (0..count).map(|_| Record::default()).collect();
            target.records_room = room;
            target.marks_room = room;
            target
                .records
                .store(records.as_mut_ptr(), Ordering::Release);
            target.marks.store(marks.as_mut_ptr(), Ordering::Release);
            arrays.extend([records, marks]);
        }
        let entries = (0..count).map(|_| Entry::default()).collect();
        let stand_in = Self {
            registry,
            entries,
            arrays,
        };
        for index in 0..count {
            stand_in.subscribe(list, index);
        }
        stand_in
    }

    /// Lists entry `index` in list `list` as the game's subscribe does,
    /// its registry named and its key the list's next, with a record and a
    /// mark of that key.
    fn subscribe(&self, list: usize, index: usize) {
        let target = &self.registry.lists[list];
        let entry = &self.entries[index];
        let key = target.next_key.fetch_add(1, Ordering::Relaxed);
        entry
            .registry
            .store(address(&*self.registry), Ordering::Release);
        entry.key.store(key, Ordering::Release);
        entry
            .next
            .store(target.head.load(Ordering::Acquire), Ordering::Release);
        target
            .head
            .store(std::ptr::from_ref(entry).cast_mut(), Ordering::Release);
        for (count, array) in [
            (&target.records_count, &target.records),
            (&target.marks_count, &target.marks),
        ] {
            let at = count.fetch_add(1, Ordering::AcqRel);
            let record = record_at(array.load(Ordering::Acquire), at).unwrap();
            record.key.store(key, Ordering::Release);
        }
    }

    /// The entries list `list` holds, by index, first to last.
    fn listed(&self, list: usize) -> Vec<usize> {
        let mut found = Vec::new();
        let mut node = self.registry.lists[list].head.load(Ordering::Acquire);
        while let Some(entry) = unsafe { node.as_ref() } {
            found.push(
                self.entries
                    .iter()
                    .position(|other| std::ptr::eq(other, entry))
                    .unwrap(),
            );
            node = entry.next.load(Ordering::Acquire);
        }
        found
    }

    /// The keys of list `list`'s records in use, then of its marks.
    fn keys(&self, list: usize) -> (Vec<i32>, Vec<i32>) {
        let target = &self.registry.lists[list];
        let read = |count: &AtomicU32, array: &AtomicPtr<Record>| {
            (0..count.load(Ordering::Acquire))
                .map(|index| {
                    record_at(array.load(Ordering::Acquire), index)
                        .unwrap()
                        .key
                        .load(Ordering::Acquire)
                })
                .collect()
        };
        (
            read(&target.records_count, &target.records),
            read(&target.marks_count, &target.marks),
        )
    }

    /// Whether every array was freed.
    fn all_freed(&self) -> bool {
        self.arrays
            .iter()
            .flat_map(|array| array.iter())
            .all(|record| record.freed.load(Ordering::Acquire))
    }
}

/// The address of `value`, its provenance exposed for the code that is
/// handed it.
fn address<T>(value: &T) -> usize {
    std::ptr::from_ref(value).expose_provenance()
}

/// The record `index` of the array at `records`; none when the array is
/// cleared.
fn record_at<'a>(records: *mut Record, index: u32) -> Option<&'a Record> {
    let index = usize::try_from(index).ok()?;
    if records.is_null() {
        return None;
    }
    let at = unsafe { records.add(index) };
    unsafe { at.as_ref() }
}

/// Takes `entry` out of `list`'s chain; whether it was there.
fn unlink(list: &List, entry: *const Entry) -> bool {
    let mut link = &list.head;
    while let Some(listed) = unsafe { link.load(Ordering::Acquire).as_ref() } {
        if std::ptr::eq(listed, entry) {
            link.store(listed.next.load(Ordering::Acquire), Ordering::Release);
            return true;
        }
        link = &listed.next;
    }
    false
}

/// Takes the records keyed `key` out of `list`'s records as the game's
/// walk does, the count read once and the array afresh each turn, the last
/// record moved into a taken one's place; how many it took, or none when
/// it found the array cleared or freed under it.
fn take_records(list: &List, key: i32) -> Option<u64> {
    let mut count = list.records_count.load(Ordering::Acquire);
    let mut index = 0;
    let mut taken = 0;
    while index < count {
        let records = list.records.load(Ordering::Acquire);
        let record = record_at(records, index)?;
        if record.freed.load(Ordering::Acquire) {
            return None;
        }
        if record.key.load(Ordering::Acquire) == key {
            count -= 1;
            let moved = record_at(records, count)?;
            record
                .key
                .store(moved.key.load(Ordering::Acquire), Ordering::Release);
            list.records_count.store(count, Ordering::Release);
            taken += 1;
        } else {
            index += 1;
        }
    }
    Some(taken)
}

/// Keys -1 the marks of `list` keyed `key`, the count and the array read
/// once as the game's walk reads them; how many, or none when it found the
/// array cleared or freed under it.
fn key_marks(list: &List, key: i32) -> Option<u64> {
    let count = list.marks_count.load(Ordering::Acquire);
    let marks = list.marks.load(Ordering::Acquire);
    let mut keyed = 0;
    for index in 0..count {
        let mark = record_at(marks, index)?;
        if mark.freed.load(Ordering::Acquire) {
            return None;
        }
        if mark.key.load(Ordering::Acquire) == key {
            mark.key.store(-1, Ordering::Release);
            keyed += 1;
        }
    }
    Some(keyed)
}

/// The game's walk, standing in at the join with the lock of list `list`
/// taken: takes the entry at `entry` out of the list of the registry at
/// `registry`, its records out of the records and its marks keyed -1,
/// clears the entry's link and registry and gives the lock back, counting
/// what it finds wrong.
extern "system" fn walk(registry: usize, entry: usize, list: usize) {
    let Some(registry) =
        (unsafe { std::ptr::with_exposed_provenance::<Registry>(registry).as_ref() })
    else {
        return;
    };
    let at = std::ptr::with_exposed_provenance::<Entry>(entry);
    let (Some(entry), Some(list)) = (unsafe { at.as_ref() }, registry.lists.get(list)) else {
        registry.add(FAULTS, 1);
        return;
    };
    registry.add(WALKS, 1);
    let held = list.lock.load(Ordering::Acquire) == 1;
    let listed = unlink(list, at);
    let key = entry.key.load(Ordering::Acquire);
    let taken = take_records(list, key);
    let keyed = key_marks(list, key);
    registry.add(RECORDS, taken.unwrap_or(0));
    registry.add(MARKS, keyed.unwrap_or(0));
    let wrong = [held, listed, taken.is_some(), keyed.is_some()]
        .iter()
        .filter(|&&right| !right)
        .count();
    registry.add(FAULTS, u64::try_from(wrong).unwrap_or(u64::MAX));
    entry.walked.store(true, Ordering::Release);
    entry.next.store(std::ptr::null_mut(), Ordering::Release);
    entry.registry.store(0, Ordering::Release);
    list.lock.store(0, Ordering::Release);
}

/// The code standing in at the join: the stand-in walk of list `list`
/// called with the registry and the entry as the check left them, then the
/// pushed slot popped and the return made to the unsubscribe's caller, as
/// the game's walk ends.
fn join_code(list: usize) -> Option<Vec<u8>> {
    let list = u32::try_from(list).ok()?;
    let mut code = vec![0x48, 0x83, 0xEC, 0x20, 0x41, 0xB8];
    code.extend(list.to_le_bytes());
    code.extend([0x48, 0xB8]);
    code.extend((walk as *const () as u64).to_le_bytes());
    code.extend([0xFF, 0xD0, 0x48, 0x83, 0xC4, 0x20, 0x58, 0xC3]);
    Some(code)
}

/// A check as the runtime places it, for one list, going on to the
/// stand-in walk of that list and counting at a count of its own.
#[derive(Debug)]
struct Check {
    /// The check's address.
    code: u64,
    /// Its count of entries found gone.
    gone: &'static AtomicU64,
}

impl Check {
    /// The check in front of `unsubscribe`, an entry naming its registry
    /// `registry_at` bytes in.
    fn new(unsubscribe: Unsubscribe, registry_at: usize) -> Self {
        let site = walk as *const () as u64;
        let list = (unsubscribe.lock_at - offset_of!(Registry, lists) - offset_of!(List, lock))
            / size_of::<List>();
        let join = patch::place(site, JOIN_BYTES, |_| join_code(list)).unwrap();
        let gone: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(0)));
        let count = u64::try_from(address(gone)).unwrap();
        let code = place_check(site, unsubscribe, registry_at, join, count).unwrap();
        Self { code, gone }
    }

    /// The check, called as the unsubscribe.
    fn core(&self) -> Core {
        unsafe { std::mem::transmute::<u64, Core>(self.code) }
    }

    /// The entries it found gone.
    fn gone(&self) -> u64 {
        self.gone.load(Ordering::Acquire)
    }
}

/// The game's unsubscribe as its callers make it: the entry's registry
/// read without the lock and, when it names one, `core` called with it
/// after `pause` turns of waiting, then the registry cleared and the key
/// made -1; whether it named one.
fn unsubscribe(core: Core, entry: &Entry, pause: usize) -> bool {
    let registry = entry.registry.load(Ordering::Acquire);
    if registry == 0 {
        return false;
    }
    for _ in 0..pause {
        std::hint::spin_loop();
    }
    core(registry, address(entry));
    entry.registry.store(0, Ordering::Release);
    entry.key.store(-1, Ordering::Release);
    true
}

/// Takes the lock word of `list` as the game takes it: from 0 to 1,
/// waiting while it reads 1.
fn take(list: &List) {
    while list
        .lock
        .compare_exchange(0, 1, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        std::hint::spin_loop();
    }
}

/// The destructor's turn at `list`, its lock taken: every entry taken out,
/// marked so, its link and registry cleared and its key made -1, the list
/// emptied. The mark comes before the registry is cleared, so an
/// unsubscribe that reads the registry cleared sees the mark.
fn detach_held(list: &List) {
    let mut node = list.head.swap(std::ptr::null_mut(), Ordering::AcqRel);
    while let Some(entry) = unsafe { node.as_ref() } {
        node = entry.next.swap(std::ptr::null_mut(), Ordering::AcqRel);
        entry.detached.store(true, Ordering::Release);
        entry.key.store(-1, Ordering::Release);
        entry.registry.store(0, Ordering::Release);
    }
}

/// The destructor's frees, without the locks, as the game's: the second
/// list's arrays first, its marks then its records, each count cleared,
/// the array freed and its pointer cleared.
fn free(registry: &Registry) {
    for list in registry.lists.iter().rev() {
        for (count, array, room) in [
            (&list.marks_count, &list.marks, list.marks_room),
            (&list.records_count, &list.records, list.records_room),
        ] {
            count.store(0, Ordering::Release);
            let records = array.load(Ordering::Acquire);
            for index in 0..room {
                record_at(records, index)
                    .unwrap()
                    .freed
                    .store(true, Ordering::Release);
            }
            array.store(std::ptr::null_mut(), Ordering::Release);
        }
    }
}

/// The game's destructor of `registry`: each list's turn under its lock,
/// the first list's first, then the frees.
fn destroy(registry: &Registry) {
    for list in &registry.lists {
        take(list);
        detach_held(list);
        list.lock.store(0, Ordering::Release);
    }
    free(registry);
}

/// The game's unsubscribe of the second list as it is, standing in: the
/// lock taken as the game takes it, then the walk.
extern "system" fn unchecked_second(registry: usize, entry: usize) {
    let at = std::ptr::with_exposed_provenance::<Registry>(registry);
    if let Some(list) = unsafe { at.as_ref() }.and_then(|registry| registry.lists.get(1)) {
        take(list);
    }
    walk(registry, entry, 1);
}

/// The known build's unsubscribes.
fn table() -> Unsubscribes {
    ravana_title::hooks::hooks(KNOWN_BUILDS[0].blake3)
        .unwrap()
        .unsubscribes
}

/// The stand-in lies as the game's registry and entry do: the lists 0x30
/// apart from +0x20, each lock word, head, record count and pointer and
/// mark count and pointer where the game keeps them, and the entry's
/// registry where the table says.
#[test]
fn the_stand_in_lies_as_the_game_s() {
    let table = table();
    let first = offset_of!(Registry, lists);
    let second = first + size_of::<List>();
    assert_eq!((first, second), (0x20, 0x50));
    assert_eq!(first + offset_of!(List, lock), table.first.lock_at);
    assert_eq!(second + offset_of!(List, lock), table.second.lock_at);
    let fields = [
        offset_of!(List, records_count),
        offset_of!(List, records),
        offset_of!(List, marks_count),
        offset_of!(List, marks),
        offset_of!(List, head),
    ];
    assert_eq!(fields.map(|at| second + at), [0x54, 0x58, 0x64, 0x68, 0x70]);
    assert_eq!(fields.map(|at| first + at), [0x24, 0x28, 0x34, 0x38, 0x40]);
    assert_eq!(offset_of!(Entry, registry), table.registry_at);
    assert_eq!(offset_of!(Entry, key), 0x10);
}

/// The check's code fills its room, names the join and the count where its
/// jumps and increment read them, the lock word where it takes, waits on
/// and gives back the lock, the entry's registry where it compares before
/// the lock, while waiting on it and under it, and refuses offsets a
/// byte's displacement cannot reach.
#[test]
fn the_check_names_its_join_and_count() {
    let code = check_code(0x7C, 8, 0x1122_3344_5566_7788, 0x99AA_BBCC_DDEE_FF00).unwrap();
    assert_eq!(u64::try_from(code.len()).unwrap(), CHECK_BYTES);
    assert_eq!(code[0x32..0x3A], 0x1122_3344_5566_7788_u64.to_le_bytes());
    assert_eq!(code[0x4A..0x52], 0x99AA_BBCC_DDEE_FF00_u64.to_le_bytes());
    assert_eq!([code[0x14], code[0x24], code[0x43]], [0x7C; 3]);
    assert_eq!([code[0x04], code[0x1F], code[0x2D]], [8; 3]);
    assert_eq!(check_code(0x80, 8, 0, 0), None);
    assert_eq!(check_code(0x7C, 0x80, 0, 0), None);
}

/// A listed entry goes out as the game's walk takes it: out of its list,
/// its record out of the records, its mark keyed -1, its link and registry
/// cleared, the lock given back, nothing counted gone; the entries around
/// it stay listed with theirs. For both lists.
#[test]
fn listed_entries_go_out_as_the_walk_takes_them() {
    let table = table();
    for (list, (_, function)) in table.functions().into_iter().enumerate() {
        let check = Check::new(function, table.registry_at);
        let stand_in = StandIn::new(4, list);
        assert_eq!(stand_in.listed(list), [3, 2, 1, 0]);
        for index in [1, 3] {
            assert!(unsubscribe(check.core(), &stand_in.entries[index], 0));
        }
        let registry = &stand_in.registry;
        assert_eq!(registry.count(WALKS), 2);
        assert_eq!(registry.count(FAULTS), 0);
        assert_eq!((registry.count(RECORDS), registry.count(MARKS)), (2, 2));
        assert_eq!(check.gone(), 0);
        assert_eq!(registry.lists[list].lock.load(Ordering::Acquire), 0);
        assert_eq!(stand_in.listed(list), [2, 0]);
        assert_eq!(stand_in.keys(list), (vec![0, 2], vec![0, -1, 2, -1]));
        for index in [1, 3] {
            let entry = &stand_in.entries[index];
            assert!(entry.walked.load(Ordering::Acquire));
            assert!(entry.next.load(Ordering::Acquire).is_null());
            assert_eq!(entry.registry.load(Ordering::Acquire), 0);
            assert_eq!(entry.key.load(Ordering::Acquire), -1);
        }
    }
}

/// An entry the destructor's turn took out after its unsubscribe read the
/// registry comes back from the check without the walk and without
/// touching the registry: its lock word, left holding a value nothing
/// writes there, holds it still, and the arrays are as they were; the
/// entry is counted gone. For both lists.
#[test]
fn a_detached_entry_comes_back_without_touching_the_registry() {
    let table = table();
    for (list, (_, function)) in table.functions().into_iter().enumerate() {
        let check = Check::new(function, table.registry_at);
        let stand_in = StandIn::new(3, list);
        let entry = &stand_in.entries[1];
        let registry = entry.registry.load(Ordering::Acquire);
        let target = &stand_in.registry.lists[list];
        take(target);
        detach_held(target);
        target.lock.store(2, Ordering::Release);
        check.core()(registry, address(entry));
        assert_eq!(stand_in.registry.count(WALKS), 0);
        assert_eq!(check.gone(), 1);
        assert_eq!(target.lock.load(Ordering::Acquire), 2);
        assert_eq!(stand_in.keys(list), (vec![0, 1, 2], vec![0, 1, 2]));
        assert!(entry.detached.load(Ordering::Acquire));
        assert!(!entry.walked.load(Ordering::Acquire));
    }
}

/// An unsubscribe that finds its entry still named and waits on the lock
/// the destructor holds, seen waiting there, comes back without the walk
/// once the destructor has taken the entry out and given the lock back,
/// the lock word left free, and the entry is counted gone. A walk of its
/// stack while it waits, a crash report's, passes through the check to its
/// caller in this program.
#[test]
fn a_waiting_unsubscribe_finds_its_entry_gone_under_the_lock() {
    let table = table();
    let check = Check::new(table.second, table.registry_at);
    let stand_in = StandIn::new(3, 1);
    let entry = &stand_in.entries[1];
    let target = &stand_in.registry.lists[1];
    let registry = entry.registry.load(Ordering::Acquire);
    take(target);
    let core = check.core();
    let at = address(entry);
    let (send, given) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        send.send(own_stack()).unwrap();
        core(registry, at);
    });
    let stack = given.recv().unwrap();
    let thread = HANDLE(waiter.as_raw_handle());
    let mut frames = [0_u64; FRAMES];
    while !TAKING.contains(&frames[0].wrapping_sub(check.code)) {
        std::thread::yield_now();
        frames = [0; FRAMES];
        frames_of(thread, stack, &mut frames);
    }
    let caller = ravana_sys::process::module_at(usize::try_from(frames[1]).unwrap());
    let this = ravana_sys::process::module_at(walk as *const () as usize);
    assert_eq!(caller.map(|(_, base)| base), this.map(|(_, base)| base));
    detach_held(target);
    target.lock.store(0, Ordering::Release);
    waiter.join().unwrap();
    assert_eq!(stand_in.registry.count(WALKS), 0);
    assert_eq!(check.gone(), 1);
    assert_eq!(target.lock.load(Ordering::Acquire), 0);
    assert_eq!(stand_in.keys(1), (vec![0, 1, 2], vec![0, 1, 2]));
}

/// An unsubscribe waiting on the lock the destructor holds comes back as
/// soon as the destructor's turn takes its entry out, the lock still held:
/// without the walk and without touching the lock word, which lies in the
/// registry the destructor frees once it gives the lock back; the entry is
/// counted gone.
#[test]
fn a_waiting_unsubscribe_leaves_the_lock_alone_once_its_entry_is_out() {
    let table = table();
    let check = Check::new(table.second, table.registry_at);
    let stand_in = StandIn::new(3, 1);
    let entry = &stand_in.entries[1];
    let target = &stand_in.registry.lists[1];
    let registry = entry.registry.load(Ordering::Acquire);
    take(target);
    let core = check.core();
    let at = address(entry);
    let (send, given) = mpsc::channel();
    let (done, finished) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        send.send(own_stack()).unwrap();
        core(registry, at);
        done.send(()).unwrap();
    });
    let stack = given.recv().unwrap();
    let thread = HANDLE(waiter.as_raw_handle());
    let mut frames = [0_u64; FRAMES];
    while !TAKING.contains(&frames[0].wrapping_sub(check.code)) {
        std::thread::yield_now();
        frames = [0; FRAMES];
        frames_of(thread, stack, &mut frames);
    }
    detach_held(target);
    let left = finished.recv_timeout(Duration::from_secs(10));
    let held = target.lock.load(Ordering::Acquire);
    target.lock.store(0, Ordering::Release);
    waiter.join().unwrap();
    assert!(left.is_ok());
    assert_eq!(held, 1);
    assert_eq!(stand_in.registry.count(WALKS), 0);
    assert_eq!(check.gone(), 1);
    assert_eq!(stand_in.keys(1), (vec![0, 1, 2], vec![0, 1, 2]));
}

/// The stop's own order with `core` as the second list's unsubscribe of
/// an entry of an eight-entry registry: the unsubscribe reads the entry's
/// registry, the destructor takes the list's lock, the unsubscribe waits
/// on it, the destructor takes the list out, gives the lock back and frees
/// every array at once. The walks entered and the faults they found.
fn race(core: Core) -> (u64, u64) {
    let stand_in = StandIn::new(8, 1);
    let entry = &stand_in.entries[3];
    let target = &stand_in.registry.lists[1];
    let read = Barrier::new(2);
    let locked = Barrier::new(2);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let registry = entry.registry.load(Ordering::Acquire);
            read.wait();
            locked.wait();
            core(registry, address(entry));
        });
        read.wait();
        take(target);
        locked.wait();
        std::thread::sleep(Duration::from_millis(50));
        detach_held(target);
        target.lock.store(0, Ordering::Release);
        free(&stand_in.registry);
    });
    assert!(stand_in.all_freed());
    (
        stand_in.registry.count(WALKS),
        stand_in.registry.count(FAULTS),
    )
}

/// In the stop's own order the check finds the entry gone and leaves the
/// arrays alone, while the game's own lock and walk, standing in, walk a
/// list the entry has left and arrays being freed.
#[test]
fn an_unsubscribe_waiting_out_the_destructor_leaves_the_arrays_alone() {
    let table = table();
    let check = Check::new(table.second, table.registry_at);
    assert_eq!(race(check.core()), (0, 0));
    assert_eq!(check.gone(), 1);
    let (walks, faults) = race(unchecked_second);
    assert_eq!(walks, 1);
    assert!(faults > 0);
}

/// Two threads, one unsubscribing every entry of a 64-entry registry in
/// turn through the check and one destroying the registry part way
/// through, over 200 rounds and on until the check has found an entry
/// gone: no walk finds its lock not held, its entry not listed or an array
/// freed under it; each unsubscribe returns with its entry out of the
/// list, by its own walk or by the destructor's turn and never both; and
/// the entries the check found gone are those it was called for and did
/// not walk.
#[test]
fn unsubscribes_racing_the_destructor_never_touch_freed_arrays() {
    let table = table();
    let check = Check::new(table.second, table.registry_at);
    let mut rounds = 0_usize;
    while rounds < 200 || (check.gone() == 0 && rounds < 20_000) {
        let stand_in = StandIn::new(64, 1);
        let start = Barrier::new(2);
        let before = check.gone();
        let called = std::thread::scope(|scope| {
            let unsubscriber = scope.spawn(|| {
                start.wait();
                let mut called = 0_u64;
                for (index, entry) in stand_in.entries.iter().enumerate() {
                    called += u64::from(unsubscribe(check.core(), entry, index % 8 * 16));
                    assert!(
                        entry.walked.load(Ordering::Acquire)
                            || entry.detached.load(Ordering::Acquire)
                    );
                }
                called
            });
            start.wait();
            for _ in 0..rounds % 97 * 8 {
                std::hint::spin_loop();
            }
            destroy(&stand_in.registry);
            unsubscriber.join().unwrap()
        });
        let registry = &stand_in.registry;
        assert_eq!(registry.count(FAULTS), 0);
        let walked = stand_in
            .entries
            .iter()
            .filter(|entry| entry.walked.load(Ordering::Acquire))
            .count();
        for entry in &stand_in.entries {
            assert_ne!(
                entry.walked.load(Ordering::Acquire),
                entry.detached.load(Ordering::Acquire)
            );
            assert!(entry.next.load(Ordering::Acquire).is_null());
            assert_eq!(entry.registry.load(Ordering::Acquire), 0);
            assert_eq!(entry.key.load(Ordering::Acquire), -1);
        }
        assert_eq!(registry.count(WALKS), u64::try_from(walked).unwrap());
        assert_eq!(check.gone() - before, called - registry.count(WALKS));
        assert!(stand_in.all_freed());
        rounds += 1;
    }
    assert!(check.gone() > 0);
}

/// The registers after Windows unwinds code at `at` from `offset` into it,
/// with the stack at `stack`: where it returns to, and how far up the
/// stack that is.
fn unwound(at: u64, offset: u64, stack: &[u64]) -> (u64, u64) {
    let mut base = 0_u64;
    let entry = unsafe { RtlLookupFunctionEntry(at + offset, &raw mut base, None) };
    assert!(!entry.is_null());
    let mut registers = Registers(CONTEXT::default());
    registers.0.Rip = at + offset;
    registers.0.Rsp = u64::try_from(address(&stack[0])).unwrap();
    let mut handler: *mut c_void = std::ptr::null_mut();
    let mut establisher = 0_u64;
    let _ = unsafe {
        RtlVirtualUnwind(
            UNW_FLAG_NHANDLER,
            base,
            at + offset,
            entry,
            &raw mut registers.0,
            &raw mut handler,
            &raw mut establisher,
            None,
        )
    };
    (
        registers.0.Rip,
        registers.0.Rsp - u64::try_from(address(&stack[0])).unwrap(),
    )
}

/// Windows unwinds the check to its caller from each of its instructions:
/// before its push, inside its frame on the way to the join and back, on
/// the jump to the join, and in its epilogue.
#[test]
fn the_check_unwinds_to_its_caller_from_every_instruction() {
    const STARTS: [u64; 25] = [
        0x00, 0x01, 0x05, 0x07, 0x0D, 0x0F, 0x15, 0x18, 0x1A, 0x1C, 0x20, 0x22, 0x26, 0x28, 0x2A,
        0x2E, 0x30, 0x3A, 0x3D, 0x3F, 0x41, 0x48, 0x52, 0x56, 0x57,
    ];
    const RETURN: u64 = 0x0123_4567;
    let table = table();
    let check = Check::new(table.second, table.registry_at);
    for offset in STARTS {
        let framed = offset != 0x00 && offset != 0x57;
        let stack = if framed {
            [0x7777, RETURN, 0]
        } else {
            [RETURN, 0, 0]
        };
        let rise = if framed { 16 } else { 8 };
        assert_eq!(
            unwound(check.code, offset, &stack),
            (RETURN, rise),
            "{offset:#x}"
        );
    }
}
