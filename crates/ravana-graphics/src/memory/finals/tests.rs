//! Final ranges with addresses of our own, far from any other test's: made
//! in place of those they overlap, ended by range, by origin and by
//! Ravana's own writes, and taken by a copy once a generation.

use super::{
    Class, Ended, Held, end, end_origin, finals, in_class, make, overlapping, read_parts, refresh,
    renew, touches, written,
};

/// The first address these tests use.
const BASE: usize = 0x7E_0000_0000;

/// A final range over others takes their place; one ended by a range it
/// shares a byte with is gone whole, by its origin too, and so where
/// Ravana writes.
#[test]
fn final_ranges_come_and_go() {
    let class = Class::WriteCombined;
    let first = make(class, (BASE, BASE + 0x1000), BASE);
    let second = make(class, (BASE + 0x1000, BASE + 0x2000), BASE);
    assert!(second > first);
    assert!(touches(BASE, BASE + 1) && in_class(class, BASE + 0x1FFF));
    assert!(!in_class(class, BASE + 0x2000));
    make(class, (BASE + 0x800, BASE + 0x1800), BASE + 0x800);
    assert!(!in_class(class, BASE) && in_class(class, BASE + 0x800));
    assert!(!in_class(class, BASE + 0x1800));
    end(BASE + 0x17FF, BASE + 0x1800, Ended::LockOpened);
    assert!(!in_class(class, BASE + 0x800));
    make(class, (BASE + 0x3000, BASE + 0x3100), BASE + 0x3000);
    make(class, (BASE + 0x3100, BASE + 0x3200), BASE + 0x3000);
    make(class, (BASE + 0x3200, BASE + 0x3300), BASE + 0x3200);
    end_origin(class, BASE + 0x3000, Ended::Released);
    assert!(!in_class(class, BASE + 0x3000) && !in_class(class, BASE + 0x3100));
    assert!(in_class(class, BASE + 0x3200));
    written(BASE + 0x32F0, 16, true);
    assert!(!in_class(class, BASE + 0x3200));
}

/// A copy takes the parts of a final range it does not hold at its
/// generation and leaves the rest to its caller as plain ranges; asked
/// again it takes nothing of it, and once a new generation stands there it
/// takes it again.
#[test]
fn copies_take_final_ranges_once_a_generation() {
    let class = Class::WriteCombined;
    let base = BASE + 0x10_0000;
    make(class, (base + 0x100, base + 0x200), base + 0x100);
    let held = Held::new();
    let mut taken = Vec::new();
    let mut take = |from: usize, to: usize| {
        taken.push((from, to));
        u64::try_from(to - from).unwrap()
    };
    let (plain, bytes) = refresh(&held, (base, base + 0x180), &mut take).unwrap();
    assert_eq!(plain, [(base, base + 0x100)]);
    assert_eq!(bytes, 0x80);
    let (plain, bytes) = refresh(&held, (base + 0x80, base + 0x300), &mut take).unwrap();
    assert_eq!(
        plain,
        [(base + 0x80, base + 0x100), (base + 0x200, base + 0x300)]
    );
    assert_eq!(bytes, 0x80);
    assert_eq!(
        refresh(&held, (base + 0x100, base + 0x200), &mut take)
            .unwrap()
            .1,
        0
    );
    make(class, (base + 0x100, base + 0x200), base + 0x100);
    assert_eq!(
        refresh(&held, (base + 0x100, base + 0x200), &mut take)
            .unwrap()
            .1,
        0x100
    );
    assert!(refresh(&held, (base + 0x400, base + 0x500), &mut take).is_none());
    drop(take);
    assert_eq!(
        taken,
        [
            (base + 0x100, base + 0x180),
            (base + 0x180, base + 0x200),
            (base + 0x100, base + 0x200)
        ]
    );
}

/// The title's calls over write-combined memory: a write lock seen open
/// makes the locked part of its buffer final at its unlock, its last
/// opener's, and a later write lock ends it; a read lock, a texture, a
/// buffer on memory it did not allocate, or an unlock whose lock was not
/// seen makes nothing final; the release of its memory and a fresh
/// allocation over it end what is final there.
#[test]
fn locks_and_unlocks_make_buffers_final() {
    use super::{
        Buffer, INITIAL_TESTED, Lock, buffer_released, created, locked, released, unlocking,
    };
    let base = BASE + 0x20_0000;
    ravana_watch::notices::write_combined(base, 0x10_0000);
    let class = Class::WriteCombined;
    let buffer = Buffer {
        flags: 4,
        memory: base,
        length: 0x1000,
    };
    let lock = |mode, buffer: Buffer| Lock {
        pointer: buffer.memory,
        size: 0x1000,
        mode,
        buffer: Some(buffer),
    };
    locked(lock(2, buffer));
    unlocking(lock(2, buffer));
    assert!(in_class(class, base) && in_class(class, base + 0xFFF));
    locked(lock(1, buffer));
    assert!(in_class(class, base));
    locked(lock(2, buffer));
    assert!(!in_class(class, base));
    unlocking(lock(2, buffer));
    released(base, 0);
    assert!(!in_class(class, base));
    let other = Buffer {
        memory: base + 0x2000,
        ..buffer
    };
    unlocking(lock(2, other));
    assert!(!in_class(class, other.memory));
    for unfit in [
        Buffer {
            flags: 4 | 0x980,
            ..other
        },
        Buffer { flags: 0, ..other },
        Buffer { flags: 6, ..other },
    ] {
        locked(lock(2, unfit));
        unlocking(lock(2, unfit));
        assert!(!in_class(class, other.memory));
    }
    locked(lock(2, other));
    unlocking(lock(2, other));
    assert!(in_class(class, other.memory));
    created(other, false);
    assert!(!in_class(class, other.memory));
    created(other, true);
    assert!(!in_class(class, other.memory));
    INITIAL_TESTED.store(true, std::sync::atomic::Ordering::Relaxed);
    created(other, true);
    assert!(in_class(class, other.memory));
    locked(lock(2, other));
    assert!(!in_class(class, other.memory));
    unlocking(lock(2, other));
    created(
        Buffer {
            flags: 4 | 0x980,
            ..other
        },
        true,
    );
    assert!(!in_class(class, other.memory));
    locked(lock(2, other));
    unlocking(lock(2, other));
    buffer_released(Buffer { flags: 0, ..other });
    assert!(!in_class(class, other.memory));
}

/// With the check: a final range's bytes are digested at its first take;
/// when they change while final, the next time a copy passes over it finds
/// it, counts it and ends it, and a write lock opened over a range changed
/// since its first take counts it too.
#[test]
fn final_ranges_found_changed_end() {
    use super::{Buffer, CHANGED, CHECK_TESTED, COUNTS, Lock, locked};
    use std::sync::atomic::Ordering;
    CHECK_TESTED.store(true, Ordering::Relaxed);
    let size = 64 << 10;
    let placement = ravana_sys::vm::Placement::ANYWHERE;
    let Ok(memory) = ravana_sys::vm::allocate(None, size, 0x3000, 0x04, placement) else {
        return;
    };
    ravana_watch::notices::write_combined(memory, size);
    assert!(ravana_sys::safe::write(memory, &vec![7; size]));
    let class = Class::WriteCombined;
    let whole = |from: usize, to: usize| u64::try_from(to - from).unwrap();
    make(class, (memory, memory + 0x1000), memory);
    let held = Held::default();
    assert!(refresh(&held, (memory, memory + 0x1000), whole).is_some());
    assert!(in_class(class, memory));
    assert!(ravana_sys::safe::write(memory + 8, &[9; 8]));
    let changed = COUNTS[CHANGED].load(Ordering::Relaxed);
    let _ = refresh(&held, (memory, memory + 0x1000), whole);
    assert!(!in_class(class, memory));
    assert!(COUNTS[CHANGED].load(Ordering::Relaxed) > changed);
    let other = memory + 0x2000;
    make(class, (other, other + 0x1000), other);
    let taken = Held::default();
    assert!(refresh(&taken, (other, other + 0x1000), whole).is_some());
    assert!(ravana_sys::safe::write(other + 0x10, &[9; 8]));
    let changed = COUNTS[CHANGED].load(Ordering::Relaxed);
    locked(Lock {
        pointer: other,
        size: 0x1000,
        mode: 2,
        buffer: Some(Buffer {
            flags: 4,
            memory: other,
            length: 0x1000,
        }),
    });
    assert!(COUNTS[CHANGED].load(Ordering::Relaxed) > changed);
    assert!(!in_class(class, other));
    let _ = unsafe { ravana_sys::vm::free(memory, 0, 0x8000) };
}

/// A write the title's calls tell over final ranges gives those of its
/// class a new generation, in place and with their bounds, so a copy takes
/// their bytes again; a range of another class keeps its own, and a write
/// over nothing final gives none.
#[test]
fn renewed_ranges_are_taken_again() {
    let streamed = make(
        Class::Streamed,
        (0xD7_0000_0000, 0xD7_0000_1000),
        0xD7_0000_0000,
    );
    let combined = make(
        Class::WriteCombined,
        (0xD7_0000_2000, 0xD7_0000_3000),
        0xD7_0000_2000,
    );
    assert_eq!(renew(Class::Streamed, 0xD7_0000_0800, 0xD7_0000_2800), 1);
    let generation = |at: usize| {
        overlapping(&finals(), at, at + 1)
            .first()
            .map(|last| (last.start, last.end, last.generation))
    };
    let (start, stop, renewed) = generation(0xD7_0000_0000).unwrap();
    assert_eq!((start, stop), (0xD7_0000_0000, 0xD7_0000_1000));
    assert_ne!(renewed, streamed);
    assert_eq!(generation(0xD7_0000_2000).unwrap().2, combined);
    assert_eq!(renew(Class::Streamed, 0xD7_0000_5000, 0xD7_0000_6000), 0);
    end(0xD7_0000_0000, 0xD7_0000_3000, Ended::Released);
}

/// The parts outside final ranges a refresh brings up with the ranges its
/// lists read: only where a read holds them, a read over two parts cut to
/// each, one touching a part's end taking nothing of it, and none where no
/// read meets a part.
#[test]
fn reads_cut_the_parts_between_final_ranges() {
    let parts = [(0x1000, 0x2000), (0x3000, 0x5000), (0x8000, 0x9000)];
    let reads = [
        (0x0800, 0x1100),
        (0x1F00, 0x3400),
        (0x5000, 0x6000),
        (0x8800, 0x8900),
    ];
    assert_eq!(
        read_parts(&parts, &reads),
        [
            (0x1000, 0x1100),
            (0x1F00, 0x2000),
            (0x3000, 0x3400),
            (0x8800, 0x8900)
        ]
    );
    assert_eq!(read_parts(&parts, &[(0x6000, 0x7000)]), []);
    assert_eq!(read_parts(&parts, &[]), []);
    assert_eq!(read_parts(&[], &reads), []);
}

/// A copy's refresh forgets what it holds of ranges no longer final that
/// start inside the range it brings up, and keeps what it holds of the
/// ranges still final there and of every range outside.
#[test]
fn refreshes_forget_what_ended_inside_them() {
    let class = Class::WriteCombined;
    let base = BASE + 0x20_0000;
    make(class, (base, base + 0x100), base);
    make(class, (base + 0x200, base + 0x300), base + 0x200);
    make(class, (base + 0x400, base + 0x500), base + 0x400);
    let held = Held::new();
    let nothing = |_: usize, _: usize| 0;
    assert!(refresh(&held, (base, base + 0x500), nothing).is_some());
    assert_eq!(held.lock().len(), 3);
    end(base, base + 0x100, Ended::Released);
    end(base + 0x400, base + 0x500, Ended::Released);
    assert!(refresh(&held, (base, base + 0x300), nothing).is_some());
    let starts: Vec<usize> = held.lock().keys().copied().collect();
    assert_eq!(starts, [base + 0x200, base + 0x400]);
    end(base + 0x200, base + 0x300, Ended::Released);
}
