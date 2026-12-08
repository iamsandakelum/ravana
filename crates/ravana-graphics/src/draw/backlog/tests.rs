//! Spec 05 cases 32 to 42: serving order and census, backing off a slot
//! whose memory was not there, verdicts and rewrites, fingerprints and
//! waits, slots held for room, verdicts told in one batch, the shadow,
//! the dense invariants, the serving order at every limit, batched
//! writes and removals, and the frames to a slot's first look.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use super::{
    Backlog, Batch, Census, Due, Entry, FINGERPRINTED, PARTLY, Print, Shadow, Verdict, Waited,
    serve,
};

/// A backlog with a shadow of 64 slots.
fn backlog() -> Backlog {
    Backlog::new(Arc::new(Shadow::new(64)))
}

/// The slots `backlog` serves in `frame`, at most `most`.
fn served(backlog: &mut Backlog, frame: u64, most: usize) -> Vec<u32> {
    serve(backlog.scan(frame), most)
        .iter()
        .map(|due| due.slot)
        .collect()
}

/// The write `slot` is queued at.
fn write_of(backlog: &Backlog, slot: u32) -> u64 {
    backlog.write_of(slot).unwrap()
}

/// A print of `digest` from `memory`.
fn print(memory: u64, digest: u64) -> Print {
    Print {
        memory,
        bytes: 0x1_0000,
        digest,
        looks: 2,
        uploaded: 7,
    }
}

/// Everything a backlog knows, in a form two backlogs compare by.
#[derive(Debug, PartialEq, Eq)]
struct Known {
    /// The entries in their places.
    entries: Vec<Entry>,
    /// The prints, by slot.
    prints: Vec<(u32, Print)>,
    /// The bytes of partly uploaded slots, by slot.
    partly: Vec<(u32, u64)>,
    /// The writes slots were held at, by slot.
    held: Vec<(u32, u64)>,
    /// The last write number given.
    counter: u64,
}

/// The pairs of `map`, by key.
fn sorted<T: Copy, S>(map: &HashMap<u32, T, S>) -> Vec<(u32, T)> {
    let mut pairs: Vec<(u32, T)> = map.iter().map(|(&slot, &value)| (slot, value)).collect();
    pairs.sort_unstable_by_key(|&(slot, _)| slot);
    pairs
}

/// Everything `backlog` knows.
fn known(backlog: &Backlog) -> Known {
    Known {
        entries: backlog.entries.clone(),
        prints: sorted(&backlog.prints),
        partly: sorted(&backlog.partly),
        held: sorted(&backlog.held),
        counter: backlog.counter,
    }
}

/// Spec 05 case 40: entries and index agree; the shadow holds each
/// entry's write and 0 for the rest; the fingerprint flag goes with a
/// print and the partly flag with bytes; the scan's census is the census.
fn check(backlog: &mut Backlog, frame: u64) {
    assert_eq!(backlog.entries.len(), backlog.index.len());
    for (at, entry) in backlog.entries.iter().enumerate() {
        assert_eq!(backlog.index[&entry.slot], at);
        assert_eq!(backlog.shadow.write(entry.slot), Some(entry.write));
        assert_eq!(
            entry.flags & FINGERPRINTED != 0,
            backlog
                .prints
                .get(&entry.slot)
                .is_some_and(|print| print.digest != 0)
        );
        assert_eq!(
            entry.flags & PARTLY != 0,
            backlog
                .partly
                .get(&entry.slot)
                .is_some_and(|&bytes| bytes >= 1)
        );
    }
    for slot in 0..64 {
        if !backlog.queued(slot) {
            assert_eq!(backlog.shadow.write(slot), Some(0));
        }
    }
    assert!(backlog.prints.keys().all(|slot| backlog.queued(*slot)));
    assert!(backlog.partly.keys().all(|slot| backlog.queued(*slot)));
    assert_eq!(backlog.shadow.counter(), backlog.counter);
    let census = backlog.census(frame);
    assert_eq!(backlog.scan(frame).census, census);
}

/// Spec 05 case 32: slots 10 to 17 written in frames 1 to 8 and slot 5 in
/// frame 9 are served 5, 10, 17, 11, 16, 12, 15, 13, 14; a limit of 2
/// gives two; the census at frame 9 counts 9 entries, 9 due, none waiting
/// for memory or partly, 8 frames oldest, none fingerprinted.
#[test]
fn serves_newest_and_oldest() {
    let mut backlog = backlog();
    for (frame, slot) in (1..=8).zip(10..=17) {
        backlog.write(slot, frame, 0, false);
    }
    backlog.write(5, 9, 0, false);
    check(&mut backlog, 9);
    assert_eq!(
        served(&mut backlog, 9, 64),
        [5, 10, 17, 11, 16, 12, 15, 13, 14]
    );
    assert_eq!(served(&mut backlog, 9, 2), [5, 10]);
    assert_eq!(
        backlog.census(9),
        Census {
            entries: 9,
            due: 9,
            waiting: 0,
            partly: 0,
            oldest: 8,
            fingerprinted: 0,
        }
    );
}

/// Spec 05 case 33: "not yet" with a most of 4 makes a slot due again
/// after 1, 2, 4 and 4 frames; due, it is served first, and it counts as
/// waiting for memory.
#[test]
fn backs_off() {
    let mut backlog = backlog();
    backlog.write(3, 1, 0, false);
    backlog.write(4, 1, 0, false);
    backlog.write(6, 1, 0, false);
    let write = write_of(&backlog, 3);
    let mut frame = 2;
    for wait in [1, 2, 4, 4] {
        backlog.tell(3, write, Verdict::NotYet { frame, most: 4 });
        check(&mut backlog, frame);
        assert!(!served(&mut backlog, frame + wait - 1, 64).contains(&3));
        assert_eq!(served(&mut backlog, frame + wait, 64)[0], 3);
        frame += wait;
    }
    assert_eq!(backlog.census(frame).waiting, 1);
}

/// Spec 05 case 34: finished takes a slot out; partly with 4,096 bytes
/// keeps the bytes and serves the slot first when due; a new write
/// forgets what was known and verdicts for the old write change nothing;
/// a "seen" write of a queued slot keeps its bytes and of an absent one
/// queues it; a write due at 16 is not due at 15.
#[test]
fn takes_verdicts() {
    let mut backlog = backlog();
    backlog.write(1, 1, 0, false);
    backlog.write(2, 1, 0, false);
    backlog.write(3, 2, 0, false);
    let one = write_of(&backlog, 1);
    backlog.tell(1, one, Verdict::Finished);
    assert!(!backlog.queued(1));
    let two = write_of(&backlog, 2);
    backlog.tell(
        2,
        two,
        Verdict::Partly {
            due: 4,
            mapped: 4096,
        },
    );
    check(&mut backlog, 3);
    assert_eq!(backlog.mapped(2), Some(4096));
    assert_eq!(served(&mut backlog, 3, 64), [3]);
    assert_eq!(served(&mut backlog, 4, 64), [2, 3]);
    backlog.write(2, 5, 0, true);
    assert_eq!(backlog.mapped(2), Some(4096));
    backlog.write(2, 5, 0, false);
    assert_eq!(backlog.mapped(2), None);
    backlog.tell(2, two, Verdict::Finished);
    backlog.tell(2, two, Verdict::NotYet { frame: 5, most: 4 });
    assert!(backlog.queued(2));
    assert_eq!(backlog.census(5).waiting, 0);
    backlog.write(9, 5, 0, true);
    assert!(backlog.queued(9));
    backlog.write(10, 5, 16, false);
    assert!(!served(&mut backlog, 15, 64).contains(&10));
    assert!(served(&mut backlog, 16, 64).contains(&10));
    check(&mut backlog, 16);
}

/// Spec 05 case 35: a fingerprinted slot and a slot whose memory was not
/// there count one each; the oldest wait is the second's, 15 frames at
/// frame 20, not the first's.
#[test]
fn counts_waits() {
    let mut backlog = backlog();
    backlog.write(1, 1, 0, false);
    backlog.write(2, 5, 0, false);
    let first = write_of(&backlog, 1);
    let second = write_of(&backlog, 2);
    backlog.tell(
        1,
        first,
        Verdict::Fingerprinted {
            due: 10,
            print: print(0x4000, 99),
        },
    );
    backlog.tell(2, second, Verdict::NotYet { frame: 6, most: 4 });
    let census = backlog.census(20);
    assert_eq!(
        (census.fingerprinted, census.waiting, census.oldest),
        (1, 1, 15)
    );
    check(&mut backlog, 20);
}

/// The pass's slots made at their first look count the frames from their
/// write to it as served, a slot made after an earlier look not among
/// them, and the waits taken start afresh; the verdicts are taken in after.
#[test]
fn counts_the_frames_to_a_first_look() {
    let mut backlog = backlog();
    backlog.write(1, 2, 0, false);
    backlog.write(2, 6, 0, false);
    let (first, second) = (write_of(&backlog, 1), write_of(&backlog, 2));
    backlog.tell(2, second, Verdict::NotYet { frame: 7, most: 4 });
    let finished = [
        (1, first, Verdict::Finished),
        (2, second, Verdict::Finished),
    ];
    backlog.tell_served(&finished, &[(1, first), (2, second)], 9);
    let [looked, later] = backlog.take_waited();
    assert_eq!((looked.count, looked.sum, looked.most), (1, 7, 7));
    assert_eq!((later.count, later.sum), (1, 3));
    assert_eq!(backlog.take_waited(), [Waited::default(); 2]);
    assert!(backlog.is_empty());
}

/// Spec 05 case 36: slots held for room are not handed out before their
/// frame, keep their place, are not waiting for memory, and are due at
/// once when there is room, only those still at the write they were held
/// at.
#[test]
fn holds_for_room() {
    let mut backlog = backlog();
    for slot in [7, 8, 9] {
        backlog.write(slot, 1, 0, false);
    }
    let seven = write_of(&backlog, 7);
    let eight = write_of(&backlog, 8);
    backlog.tell(7, seven, Verdict::NoRoom { due: 50 });
    backlog.tell(8, eight, Verdict::NoRoom { due: 50 });
    assert!(backlog.shadow.any_held());
    assert_eq!(served(&mut backlog, 10, 64), [9]);
    assert_eq!(backlog.census(10).waiting, 0);
    assert_eq!(backlog.entries[0].slot, 7);
    backlog.write(8, 11, 40, false);
    assert_eq!(backlog.room(12), 1);
    assert!(!backlog.shadow.any_held());
    assert_eq!(served(&mut backlog, 12, 64), [9, 7]);
    assert_eq!(served(&mut backlog, 40, 64), [8, 7, 9]);
    check(&mut backlog, 40);
}

/// Spec 05 case 37: due slots come with the print known of each, as asked
/// one by one; a limit of 1 gives one slot and its print.
#[test]
fn hands_out_prints() {
    let mut backlog = backlog();
    for slot in 0..6 {
        backlog.write(slot, 1, 0, false);
    }
    for slot in [1, 4] {
        let write = write_of(&backlog, slot);
        backlog.tell(
            slot,
            write,
            Verdict::Fingerprinted {
                due: 2,
                print: print(u64::from(slot) << 12, u64::from(slot) + 1),
            },
        );
    }
    let all = serve(backlog.scan(2), 64);
    for due in &all {
        assert_eq!(due.print, backlog.print(due.slot));
    }
    let one = serve(backlog.scan(2), 1);
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].print, backlog.print(one[0].slot));
    assert!(one[0].print.is_some());
}

/// Spec 05 case 38: verdicts told in one batch end as told one by one:
/// finished, finished partly, fingerprinted, not yet, no room, and a
/// finished for an old write that changes nothing.
#[test]
fn tells_in_batches() {
    let mut one = backlog();
    for slot in 0..8 {
        one.write(slot, 1, 0, false);
    }
    one.write(7, 2, 0, false);
    let mut all = backlog();
    for slot in 0..8 {
        all.write(slot, 1, 0, false);
    }
    all.write(7, 2, 0, false);
    let told = [
        (0, 1, Verdict::Finished),
        (1, 2, Verdict::Partly { due: 3, mapped: 0 }),
        (
            2,
            3,
            Verdict::Fingerprinted {
                due: 4,
                print: print(0x2000, 5),
            },
        ),
        (3, 4, Verdict::NotYet { frame: 2, most: 8 }),
        (4, 5, Verdict::NoRoom { due: 9 }),
        (7, 8, Verdict::Finished),
        (
            2,
            3,
            Verdict::Partly {
                due: 6,
                mapped: 512,
            },
        ),
    ];
    for &(slot, write, verdict) in &told {
        one.tell(slot, write, verdict);
    }
    all.tell_all(&told);
    assert_eq!(known(&one), known(&all));
    assert!(one.queued(7));
    assert_eq!(one.mapped(1), Some(1));
    assert_eq!(one.print(2).map(|print| print.digest), Some(5));
    check(&mut one, 9);
}

/// Spec 05 case 39: the shadow holds each slot's write; "seen" writes,
/// not yet, partly, fingerprinted and no room keep it; a removal clears
/// it; a change of memory renumbers it; past its size it does not know.
#[test]
fn shadows_writes() {
    let mut backlog = backlog();
    backlog.write(3, 1, 0, false);
    let write = write_of(&backlog, 3);
    assert_eq!(backlog.shadow.write(3), Some(write));
    backlog.write(3, 2, 0, true);
    backlog.tell(3, write, Verdict::NotYet { frame: 2, most: 4 });
    backlog.tell(3, write, Verdict::Partly { due: 3, mapped: 8 });
    backlog.tell(
        3,
        write,
        Verdict::Fingerprinted {
            due: 4,
            print: print(0, 1),
        },
    );
    backlog.tell(3, write, Verdict::NoRoom { due: 5 });
    assert_eq!(backlog.shadow.write(3), Some(write));
    backlog.memory_changed(3, 6, 9);
    let renumbered = write_of(&backlog, 3);
    assert!(renumbered > write);
    assert_eq!(backlog.shadow.write(3), Some(renumbered));
    assert_eq!(backlog.entries[0].due, 5);
    assert!(backlog.remove(3));
    assert_eq!(backlog.shadow.write(3), Some(0));
    backlog.write(100, 7, 0, false);
    assert_eq!(backlog.shadow.write(100), None);
    assert!(backlog.queued(100));
}

/// Spec 05 case 40: the invariants hold after every operation; partly
/// after fingerprinted keeps both; a print of 0 clears the flag; a change
/// of memory keeps the earlier due and the place.
#[test]
fn keeps_invariants() {
    let mut backlog = backlog();
    for slot in [5, 6, 7, 8] {
        backlog.write(slot, 1, 3, false);
        check(&mut backlog, 1);
    }
    let six = write_of(&backlog, 6);
    backlog.tell(
        6,
        six,
        Verdict::Fingerprinted {
            due: 2,
            print: print(0x8000, 77),
        },
    );
    check(&mut backlog, 2);
    backlog.tell(
        6,
        six,
        Verdict::Partly {
            due: 2,
            mapped: 100,
        },
    );
    check(&mut backlog, 2);
    let flags = backlog.entries[backlog.index[&6]].flags;
    assert_eq!(flags, FINGERPRINTED | PARTLY);
    backlog.tell(
        6,
        six,
        Verdict::Fingerprinted {
            due: 2,
            print: print(0x8000, 0),
        },
    );
    check(&mut backlog, 2);
    assert_eq!(backlog.entries[backlog.index[&6]].flags, 0);
    assert_eq!(backlog.print(6), None);
    let place = backlog.index[&7];
    backlog.memory_changed(7, 4, 10);
    check(&mut backlog, 4);
    assert_eq!(backlog.index[&7], place);
    assert_eq!(backlog.entries[place].due, 3);
    assert!(backlog.remove(5));
    check(&mut backlog, 4);
    assert!(!backlog.remove(5));
    backlog.memory_changed(5, 5, 6);
    check(&mut backlog, 5);
    assert_eq!(backlog.entries[backlog.index[&5]].due, 6);
}

/// A full serving order worked out alone: looked at before, newest write
/// first; then fresh, newest and oldest in turn.
fn full_order(backlog: &Backlog, frame: u64) -> Vec<u32> {
    let mut looked: Vec<(u64, u32)> = Vec::new();
    let mut fresh: Vec<(u64, u32)> = Vec::new();
    for entry in backlog.entries.iter().filter(|entry| entry.due <= frame) {
        if entry.looks > 0 || entry.flags & PARTLY != 0 {
            looked.push((entry.write, entry.slot));
        } else {
            fresh.push((entry.write, entry.slot));
        }
    }
    looked.sort_unstable_by(|a, b| b.cmp(a));
    fresh.sort_unstable();
    let mut order: Vec<u32> = looked.iter().map(|&(_, slot)| slot).collect();
    let (mut low, mut high) = (0, fresh.len());
    while low < high {
        high -= 1;
        order.push(fresh[high].1);
        if low < high {
            order.push(fresh[low].1);
            low += 1;
        }
    }
    order
}

/// The next of a run of pseudo-random numbers from `seed`.
fn next(seed: &mut u64) -> u64 {
    *seed = seed
        .wrapping_mul(6_364_136_223_846_793_005)
        .wrapping_add(1_442_695_040_888_963_407);
    *seed >> 33
}

/// Spec 05 case 41: the order served at every limit from 0 to 32 is the
/// full order cut there, for mixed, fresh-only and looked-at-only
/// backlogs.
#[test]
fn serves_at_every_limit() {
    let mut random = 41;
    for kind in 0..3 {
        let mut backlog = backlog();
        for slot in 0..40 {
            backlog.write(slot, next(&mut random) % 5, 0, false);
        }
        for slot in 0..40 {
            let looked = match kind {
                0 => next(&mut random).is_multiple_of(3),
                1 => false,
                _ => true,
            };
            if looked {
                let write = write_of(&backlog, slot);
                backlog.tell(slot, write, Verdict::NotYet { frame: 0, most: 1 });
            }
        }
        let full = full_order(&backlog, 10);
        assert_eq!(full.len(), 40);
        for most in 0..=32 {
            assert_eq!(served(&mut backlog, 10, most), full[..most]);
        }
    }
}

/// Spec 05 case 42: a batched removal for an old write leaves a newer
/// write; a hundred mixed writes and removals batched end with the same
/// order, knowledge, census, news and shadow as told one by one.
#[test]
fn batches_changes() {
    let batched = Mutex::new(backlog());
    {
        let mut batch = Batch::new(&batched);
        batch.write(4, 1, 0, false);
        batch.flush();
        let old = batched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write_of(4)
            .unwrap();
        batch.write(4, 2, 0, false);
        batch.remove_if(4, old);
    }
    assert!(
        batched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .queued(4)
    );
    let batched = Mutex::new(backlog());
    let mut plain = backlog();
    let mut random = 42;
    {
        let mut batch = Batch::new(&batched);
        for frame in 0..100 {
            let slot = u32::try_from(next(&mut random) % 24).unwrap();
            if next(&mut random).is_multiple_of(3) {
                let write = plain.write_of(slot).unwrap_or(1);
                plain.remove_if(slot, write);
                batch.remove_if(slot, write);
            } else {
                let seen = next(&mut random).is_multiple_of(4);
                plain.write(slot, frame, frame % 7, seen);
                batch.write(slot, frame, frame % 7, seen);
            }
        }
    }
    let mut batched = batched.into_inner().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(known(&batched), known(&plain));
    assert_eq!(batched.census(50), plain.census(50));
    assert_eq!(batched.news(), plain.news());
    for slot in 0..64 {
        assert_eq!(batched.shadow.write(slot), plain.shadow.write(slot));
    }
    check(&mut batched, 50);
    let due: Vec<Due> = serve(batched.scan(100), 64);
    let plain_due: Vec<Due> = serve(plain.scan(100), 64);
    assert_eq!(due, plain_due);
}

/// A batch holding a slot's removal takes the same removal again as
/// nothing more, applying nothing before it goes, and a different change
/// for a slot applies what it held first.
#[test]
fn batches_take_the_same_change_once() {
    let batched = Mutex::new(backlog());
    let found = {
        let mut queued = batched.lock().unwrap_or_else(PoisonError::into_inner);
        for slot in [3, 5] {
            queued.write(slot, 1, 0, false);
        }
        [write_of(&queued, 3), write_of(&queued, 5)]
    };
    let queued_now = |slot: u32| {
        batched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .queued(slot)
    };
    {
        let mut batch = Batch::new(&batched);
        batch.remove_if(3, found[0]);
        batch.remove_if(3, found[0]);
        assert!(queued_now(3));
        batch.remove_if(5, found[1]);
        batch.write(5, 2, 0, false);
        assert!(!queued_now(3));
        assert!(!queued_now(5));
    }
    assert!(!queued_now(3));
    assert!(queued_now(5));
}

/// A slot marked taken at the write it is queued at counts as not queued
/// at once, its shadow saying 0, while one marked at a write it was
/// written again past stays queued; the next look takes the marked one out
/// and serves the other; a slot past the shadow is not marked.
#[test]
fn marked_slots_go_at_the_next_look() {
    let shadow = Arc::new(Shadow::new(64));
    let mut marked = Backlog::new(Arc::clone(&shadow));
    marked.write(3, 1, 0, false);
    marked.write(5, 1, 0, false);
    let (three, five) = (write_of(&marked, 3), write_of(&marked, 5));
    assert!(shadow.mark_taken(3, three));
    assert!(!marked.queued(3));
    assert_eq!(shadow.untaken(3), Some(0));
    marked.write(5, 2, 0, false);
    assert!(shadow.mark_taken(5, five));
    assert!(marked.queued(5));
    assert_eq!(marked.census(10).entries, 1);
    assert_eq!(served(&mut marked, 10, 8), [5]);
    assert_eq!(marked.len(), 1);
    assert!(!shadow.mark_taken(64, three));
}

/// A batch takes a slot out while it is still at the write it was found
/// queued at, leaves one written again since, and takes one out whatever
/// its write when told to.
#[test]
fn batches_take_out_slots_found_queued() {
    let batched = Mutex::new(backlog());
    let found = {
        let mut queued = batched.lock().unwrap_or_else(PoisonError::into_inner);
        for slot in [3, 5, 7] {
            queued.write(slot, 1, 0, false);
        }
        [write_of(&queued, 3), write_of(&queued, 5)]
    };
    {
        let mut batch = Batch::new(&batched);
        batch.remove_if(3, found[0]);
        batch.remove_if(5, found[1]);
        batch.remove(7);
        batched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write(5, 2, 0, false);
    }
    let queued = batched.lock().unwrap_or_else(PoisonError::into_inner);
    assert!(!queued.queued(3));
    assert!(queued.queued(5));
    assert!(!queued.queued(7));
}

/// The shadow agrees with the backlog held for a slot queued, one marked
/// taken and one not queued; a shadow out of step with the backlog does
/// not.
#[test]
fn shadow_agrees_with_the_backlog_held() {
    let shadow = Arc::new(Shadow::new(64));
    let mut held = Backlog::new(Arc::clone(&shadow));
    held.write(3, 10, 0, false);
    held.write(4, 10, 0, false);
    assert!(held.agrees(3) && held.agrees(4) && held.agrees(5));
    let write = shadow.write(4).unwrap();
    assert!(shadow.mark_taken(4, write));
    assert!(held.agrees(4) && !held.queued(4));
    shadow.set(5, write + 100);
    assert!(!held.agrees(5));
    assert!(held.agrees(1000));
}
